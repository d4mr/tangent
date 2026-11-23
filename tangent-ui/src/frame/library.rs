//! The Library — a [`SidebarView`] surface (E5a) that replaces the sidebar
//! with its sections (Media / Downloads / Spaces) — plus the
//! bottom-left button that opens it and the root-side `open_library`
//! delegate (opening the library must displace the HISTORY panel, a sibling
//! entity only the root can reach). Spaces is the root's full-window overview
//! (frame/library_overview.rs).
//!
//! The search state lives on the view (`SidebarView::downloads_panel`); the
//! library open/close state stays in [`WindowState`] because
//! `effective_sidebar_width` (state.rs) reads it: the panel is
//! `max(sidebar_width, LIBRARY_MIN_WIDTH)` wide and EASES between the
//! sidebar's width and that target on the strip slide's clock, reflowing the
//! island smoothly. A collapsed sidebar expands from its 8px edge.

use super::*;
use crate::host_event::{DownloadCommand, HostEvent};
use crate::state::{DownloadKind, DownloadRow, DownloadState, DownloadsPanel, LibrarySection};
use gpui::{Hsla, StyledImage};

impl BrowserFrame {
    pub(super) fn open_library(
        &mut self,
        section: LibrarySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history_panel
            .update(cx, |panel, cx| panel.force_close(cx));
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.open_library(section, window, cx));
        // The panel width eases from the sidebar's width to
        // max(sidebar_width, LIBRARY_MIN_WIDTH) — the root's positioned
        // wrapper must repaint now, not on the next push.
        cx.notify();
    }
}

impl SidebarView {
    /// Immediate foreign displacement for the create-Space command. The FTUX
    /// must use the ordinary sidebar width, not Library's animated
    /// projection, and no downloads input may keep the host keyboard grab.
    pub(super) fn force_close_library_for_space_draft(&mut self, cx: &mut Context<Self>) {
        let was_open = {
            let mut state = self.state.borrow_mut();
            state.library.take().is_some()
        };
        self.downloads_panel = None;
        if was_open {
            self.bridge.emit(HostEvent::DownloadsClosed);
            // The state borrow is gone before this host callback can re-enter.
            WindowState::report_viewport_geometry(&self.state);
            cx.notify();
        }
    }

    pub(super) fn render_downloads_control(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = self.theme.borrow().clone();
        Some(
            div()
                .id("downloads-zone")
                .group("downloads-zone")
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .cursor_pointer()
                .role(gpui::Role::Button)
                .aria_label(LIBRARY_BUTTON_LABEL)
                .child(crate::squircle::hover_plate("downloads-zone", theme.radius.md, Some(theme.surface_hover), None))
                .on_mouse_down(
                    MouseButton::Left,
                    // Routed through the root: opening the library first
                    // displaces the history panel (a sibling entity).
                    cx.listener(|_, _, _, cx| {
                        cx.emit(SidebarEvent::OpenLibrary(LibrarySection::Downloads))
                    }),
                )
                .child(
                    crate::icons::icon(crate::icons::SQUARE_LIBRARY, px(16.0), theme.text_secondary)
                        .group_hover("downloads-zone", |s| s.text_color(theme.text_primary)),
                )
                .into_any_element(),
        )
    }

    /// Open the Library: the tab strip slides right to reveal it. The
    /// search field is seeded and focused — the host runs the initial
    /// enumeration on downloads_opened. Reached through the
    /// `BrowserFrame::open_library` delegate above.
    pub(super) fn open_library(
        &mut self,
        section: LibrarySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut s = self.state.borrow_mut();
            // The width ease starts from whatever the panel column measures
            // RIGHT NOW (the sidebar width, 8 when collapsed, or a mid-flight
            // value on a reopen during the close slide), so it never snaps.
            let from_width = f32::from(s.effective_sidebar_width());
            s.library = Some(crate::state::LibraryState {
                section,
                opened_at: std::time::Instant::now(),
                closing: None,
                reduce_motion: cx.reduce_motion(),
                from_width,
            });
        }
        self.downloads_panel = Some(DownloadsPanel::default());
        self.reset_downloads_search(section, window, cx);
        // First frame of the width ease; the root render re-reports every
        // frame while the slide runs, so the island reflow tracks it.
        WindowState::report_viewport_geometry(&self.state);
        self.bridge.emit(HostEvent::DownloadsOpened);
        cx.notify();
    }

    /// Switch the open Library to another section. A keyed switch (⌘1-3,
    /// a keyboard press on the rail) lands at once; a click slides the
    /// rail's plate there on the shared spring.
    pub(super) fn set_library_section(
        &mut self,
        section: LibrarySection,
        keyed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changed = {
            let mut s = self.state.borrow_mut();
            match s.library.as_mut() {
                Some(lib) if lib.section != section => {
                    lib.section = section;
                    true
                }
                _ => false,
            }
        };
        if !changed {
            return;
        }
        // A fresh search per section visit.
        if let Some(p) = self.downloads_panel.as_mut() {
            *p = DownloadsPanel::default();
        }
        self.lib_motion.filter = super::anim::Presence::default();
        self.lib_motion.list_scroll = gpui::ScrollHandle::new();
        if keyed {
            self.lib_motion.rail.jump(section_index(section));
        } else {
            self.lib_motion.rail.set_target(section_index(section));
            self.lib_motion.clock.start(cx, |view| {
                let reduced = view.lib_motion.clock.reduced();
                view.lib_motion.rail.step(std::time::Instant::now(), RAIL_SPRING, reduced)
            });
        }
        self.reset_downloads_search(section, window, cx);
        if section != LibrarySection::Spaces {
            // Re-run the unfiltered enumeration on re-entry.
            self.bridge.emit(HostEvent::DownloadsQuery {
                query: String::new(),
            });
        }
        cx.notify();
    }

    /// Close the Library: arm the reverse slide (the strip returns); keys go
    /// back to the page. The render drains `library` at slide end.
    pub(super) fn close_downloads_panel(&mut self, cx: &mut Context<Self>) {
        {
            let mut s = self.state.borrow_mut();
            if let Some(lib) = s.library.as_mut()
                && lib.closing.is_none()
            {
                lib.closing = Some(std::time::Instant::now());
                lib.reduce_motion = cx.reduce_motion();
            }
        }
        self.downloads_panel = None;
        self.bridge.emit(HostEvent::DownloadsClosed);
        cx.notify();
    }

    /// Empty the search field, and focus it where the section shows it.
    /// Spaces has no field: typed keys belong to the overview.
    fn reset_downloads_search(
        &mut self,
        section: LibrarySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lib_search_fresh += 1;
        self.downloads_search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            if section != LibrarySection::Spaces {
                search.focus(window, cx);
            }
        });
        if section == LibrarySection::Spaces {
            // The root, not nothing: with no focus GPUI's key dispatch stops
            // at its tree's root, short of the frame's key listener.
            cx.emit(SidebarEvent::FocusRoot);
        }
    }

    /// The search field's text changed: re-query the host.
    pub(super) fn downloads_search_changed(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(p) = self.downloads_panel.as_mut() else {
            return;
        };
        if p.input == query {
            return;
        }
        p.input = query.clone();
        p.selection = 0;
        self.bridge.emit(HostEvent::DownloadsQuery { query });
        cx.notify();
    }

    /// The section on screen, while the Library is open.
    fn library_section(&self) -> Option<LibrarySection> {
        self.state.borrow().library.as_ref().map(|lib| lib.section)
    }

    /// The items the open section lists, in screen order: what the keyboard
    /// arms and Enter opens. Downloads honours the kind filter; Media shows
    /// images and video.
    fn section_items(&self) -> Vec<DownloadRow> {
        let state = self.state.borrow();
        let rows = &state.downloads_list;
        match self.library_section() {
            Some(LibrarySection::Downloads) => {
                let kind = self.downloads_panel.as_ref().and_then(|p| p.kind);
                let settled = settled_downloads(rows, &state.active_downloads);
                visible_downloads(&settled, kind).cloned().collect()
            }
            Some(LibrarySection::Media) => media_rows(rows).cloned().collect(),
            _ => Vec::new(),
        }
    }

    /// Enter in the search field: open the armed item (the first one when
    /// none is armed) and close.
    pub(super) fn open_armed_download(&mut self, cx: &mut Context<Self>) {
        let selection = self.downloads_panel.as_ref().map_or(0, |p| p.selection);
        let items = self.section_items();
        if let Some(id) = armed_download_id(&items, selection) {
            self.open_download(id, cx);
        }
    }

    fn open_download(&mut self, id: u32, cx: &mut Context<Self>) {
        self.bridge.emit(HostEvent::DownloadsOpen { id });
        self.close_downloads_panel(cx);
    }

    pub(super) fn set_filter(&mut self, kind: Option<DownloadKind>, open: bool, cx: &mut Context<Self>) {
        if let Some(p) = self.downloads_panel.as_mut() {
            if p.kind != kind {
                p.selection = 0;
                self.lib_motion.list_scroll = gpui::ScrollHandle::new();
            }
            p.kind = kind;
            self.lib_motion.filter.set(open, cx, |sidebar: &Self| &sidebar.lib_motion.filter);
        }
        cx.notify();
    }

    /// Keystrokes while the Library is open: ⎋ closes (the filter menu
    /// first), ⌘1-3 switch sections, arrows arm an item (a grid moves in two
    /// dimensions), ⌘⌫ removes the armed download. Text editing and Enter
    /// belong to the search [`InputState`].
    pub(super) fn handle_downloads_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.downloads_key(&event.keystroke.key, event.keystroke.modifiers.platform, window, cx);
    }

    /// One key on the open Library: Escape, Cmd-1 to 3, the arrows and
    /// Cmd-Backspace.
    pub(super) fn downloads_key(&mut self, key: &str, platform: bool, window: &mut Window, cx: &mut Context<Self>) {
        if key == "escape" {
            match self.downloads_panel.as_ref().filter(|_| self.lib_motion.filter.is_open()) {
                Some(p) => self.set_filter(p.kind, false, cx),
                None => self.close_downloads_panel(cx),
            }
            return;
        }
        if platform {
            let section = match key {
                "1" => Some(LibrarySection::Media),
                "2" => Some(LibrarySection::Downloads),
                "3" => Some(LibrarySection::Spaces),
                _ => None,
            };
            if let Some(section) = section {
                self.set_library_section(section, true, window, cx);
                return;
            }
        }
        let Some(section) = self.library_section() else {
            return;
        };
        let items = self.section_items();
        let count = items.len();
        let columns = if section == LibrarySection::Media { MEDIA_COLUMNS } else { 1 } as isize;
        let Some(panel) = self.downloads_panel.as_mut() else {
            return;
        };
        let current = panel.selection;
        // Left/right move the caret while there is text to edit.
        let grid_keys = columns > 1 && panel.input.is_empty();
        let next = match key {
            "down" => step_selection(current, columns, count),
            "up" => step_selection(current, -columns, count),
            "right" if grid_keys => step_selection(current, 1, count),
            "left" if grid_keys => step_selection(current, -1, count),
            "backspace" if platform && current > 0 => {
                if let Some(row) = items.get(current - 1).filter(|row| row.removable()) {
                    self.bridge.emit(HostEvent::DownloadsRemove { id: row.id });
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        panel.selection = next;
        if next > 0 && section == LibrarySection::Downloads {
            // Bring the armed row into view; the list leads with the live
            // downloads and interleaves day headers, so map the row to its
            // child index.
            let kind = panel.kind;
            let child = {
                let state = self.state.borrow();
                let settled = settled_downloads(&state.downloads_list, &state.active_downloads);
                state.active_downloads.len() + list_child_index(&settled, kind, local_now(), next - 1)
            };
            self.lib_motion.list_scroll.scroll_to_item(child);
        }
        cx.notify();
    }

    /// The Library: it replaces the sidebar
    /// as the tab strip slides right. A rail of sections on the left, the
    /// section's content beside it, and a ← back button bottom-left that
    /// slides the strip home. Spaces is drawn by the root's overview layer
    /// over the whole window; the panel leaves that area empty.
    pub(super) fn render_library(
        &self,
        lib: &crate::state::LibraryState,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let content = match lib.section {
            LibrarySection::Downloads => self.render_library_downloads(theme, cx),
            LibrarySection::Media => self.render_library_media(theme, cx),
            LibrarySection::Spaces => div().into_any_element(),
        };
        let back = components::chrome_control(
            theme,
            div()
                .id("library-back")
                .group("library-back")
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .cursor_pointer()
                .child(crate::squircle::hover_plate("library-back", theme.radius.md, Some(theme.surface_hover), None))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_downloads_panel(cx)),
                ),
            components::activation(cx, |this, _, cx| this.close_downloads_panel(cx)),
        )
        .role(gpui::Role::Button)
        .aria_label(LIBRARY_BACK_LABEL)
        .child(crate::icons::icon(crate::icons::CHEVRON_LEFT, px(16.0), theme.text_secondary));

        div()
            .id("library-panel")
            .role(gpui::Role::Group)
            .aria_label(LIBRARY_LABEL)
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .pt(px(TRAFFIC_LIGHTS_CLEAR))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .child(self.render_library_rail(lib.section, theme, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .pr(theme.space.lg)
                            .child(content),
                    ),
            )
            .child(div().flex().items_center().h(px(40.0)).px(theme.space.lg).child(back))
            .into_any_element()
    }

    /// The section rail: glyph-over-caption items with ONE selection plate
    /// that slides between them on the shared spring (a second click
    /// mid-slide bends the motion). Glyph and caption share one ink.
    fn render_library_rail(
        &self,
        section: LibrarySection,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let plate_y = self.lib_motion.rail.value() * (RAIL_ITEM_H + RAIL_GAP);
        let items = [
            (LibrarySection::Media, "Media", "images"),
            (LibrarySection::Downloads, "Downloads", "arrow-circle-down"),
            (LibrarySection::Spaces, "Spaces", "squares-four"),
        ];
        div()
            .id("library-rail")
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(RAIL_GAP))
            .w(px(LIBRARY_RAIL_W))
            .px(px(RAIL_INSET))
            .role(gpui::Role::TabList)
            .aria_label(LIBRARY_SECTIONS_LABEL)
            .child(
                div()
                    .absolute()
                    .left(px(RAIL_INSET))
                    .right(px(RAIL_INSET))
                    .top(px(plate_y))
                    .h(px(RAIL_ITEM_H))
                    .child(crate::squircle::plate(theme.radius.lg, Some(theme.surface_active), None)),
            )
            .children(items.into_iter().map(|(target, label, glyph)| {
                let selected = target == section;
                let ink = if selected { theme.text_primary } else { theme.text_muted };
                components::chrome_control(
                    theme,
                    div()
                        .id(ElementId::Name(format!("lib-nav-{label}").into()))
                        .group("lib-nav")
                        .relative()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(theme.space.sm)
                        .h(px(RAIL_ITEM_H))
                        .cursor_pointer()
                        .when(!selected, |el| {
                            el.child(crate::squircle::hover_plate("lib-nav", theme.radius.lg, Some(theme.surface_hover), None))
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                window.prevent_default();
                                this.set_library_section(target, false, window, cx);
                            }),
                        ),
                    components::activation(cx, move |this, window, cx| {
                        this.set_library_section(target, true, window, cx)
                    }),
                )
                .role(gpui::Role::Tab)
                .aria_label(label)
                .aria_selected(selected)
                .text_color(ink)
                .when(!selected, |el| el.group_hover("lib-nav", |s| s.text_color(theme.text_secondary)))
                .child(crate::icons::space_icon(glyph, px(18.0), ink).when(!selected, |g| {
                    g.group_hover("lib-nav", |s| s.text_color(theme.text_secondary))
                }))
                .child(
                    div()
                        .text_size(theme.text.caption)
                        .font_weight(if selected { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::MEDIUM })
                        .child(label),
                )
            }))
    }

    /// The search pill shared by Downloads and Media (one field; the host
    /// filters the one list both read), with a clear button while it has
    /// text and an optional control beside it.
    fn render_library_search(
        &self,
        trailing: Option<gpui::AnyElement>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let has_text = self
            .downloads_panel
            .as_ref()
            .is_some_and(|p| !p.input.is_empty());
        let field = components::compact_search_field(theme, "lib-search", &self.downloads_search)
            .flex_1()
            .min_w(px(0.0))
            .capture_action(cx.listener(
                |this, _: &gpui_component::input::DeleteToBeginningOfLine, window, cx| {
                    if this.downloads_panel.as_ref().is_some_and(|p| p.selection > 0) {
                        cx.stop_propagation();
                        this.downloads_key("backspace", true, window, cx);
                    }
                },
            ))
            .when(has_text, |pill| {
                pill.child(
                    components::row_control(theme, "lib-search-clear", crate::icons::X, theme.text_muted)
                        .role(gpui::Role::Button)
                        .aria_label(LIBRARY_CLEAR_LABEL)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.downloads_search
                                    .update(cx, |search, cx| search.set_value("", window, cx));
                                this.downloads_search_changed(String::new(), cx);
                            }),
                        ),
                )
            });
        div()
            .flex_none()
            .flex()
            .gap(theme.space.sm)
            .child(field)
            .children(trailing)
            .into_any_element()
    }

    /// The Filter pill beside search: names the kind in force and toggles
    /// the kind menu.
    fn render_filter_pill(&self, panel: &DownloadsPanel, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (kind, open) = (panel.kind, self.lib_motion.filter.is_open());
        let rest = if kind.is_some() || open { theme.surface_active } else { theme.input_bg };
        div()
            .id("lib-filter")
            .group("lib-filter")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme.space.sm)
            .h(px(components::BUTTON_HEIGHT))
            .px(theme.space.md + theme.space.xs)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(if kind.is_some() { theme.text_primary } else { theme.text_secondary })
            .child(crate::squircle::state_plate("lib-filter", theme.radius.md, Some(rest), Some(theme.surface_active)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_filter(kind, !open, cx);
                }),
            )
            .role(gpui::Role::Button)
            .aria_label(LIBRARY_FILTER_LABEL)
            .aria_expanded(open)
            .child(crate::icons::space_icon(
                "funnel",
                px(13.0),
                if kind.is_some() { theme.accent } else { theme.text_muted },
            ))
            .child(kind.map_or("Filter", DownloadKind::plural))
            .into_any_element()
    }

    /// The kind menu under the Filter pill, on the shared glass: "All", then
    /// every kind present with its count, the one in force checked. A click
    /// outside closes it.
    fn render_filter_menu(
        &self,
        counts: &[(DownloadKind, usize)],
        total: usize,
        current: Option<DownloadKind>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let entries = std::iter::once((None, total)).chain(counts.iter().map(|(k, n)| (Some(*k), *n)));
        let rows = entries.map(|(pick, n)| {
            let plate = match pick {
                Some(kind) => kind_plate(kind, 20.0, theme),
                None => glyph_plate("stack", (theme.surface_active, theme.text_secondary), 20.0),
            };
            div()
                .id(ElementId::Name(format!("lib-kind-{pick:?}").into()))
                .role(gpui::Role::MenuItem)
                .aria_label(pick.map_or(LIBRARY_ALL_KINDS, DownloadKind::plural))
                .aria_selected(current == pick)
                .group("lib-kind")
                .relative()
                .flex()
                .items_center()
                .gap(theme.space.md)
                .h(px(components::MENU_ROW_HEIGHT))
                .px(theme.space.sm)
                .cursor_pointer()
                .text_size(px(components::MENU_ROW_TEXT))
                .text_color(theme.text_primary)
                .child(crate::squircle::hover_plate("lib-kind", theme.radius.md, Some(theme.surface_hover), None))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.set_filter(pick, false, cx);
                    }),
                )
                .child(plate)
                .child(div().flex_1().child(pick.map_or(LIBRARY_ALL_KINDS, DownloadKind::plural)))
                .child(div().text_color(theme.text_muted).child(n.to_string()))
                .child(div().w(px(14.0)).flex_none().when(current == pick, |c| {
                    c.child(crate::icons::icon(crate::icons::CHECK, px(13.0), theme.accent))
                }))
        });
        // The catcher spans the section; the menu stops its own presses.
        let presence = &self.lib_motion.filter;
        let open = presence.is_open();
        components::dismiss_backdrop("lib-filter-dismiss")
            .when(open, |layer| {
                layer.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.set_filter(current, false, cx)),
                )
            })
            .child(components::presented(
                components::menu_surface(theme, &self.overlay_glass, theme.radius.panel)
                    .id("lib-filter-menu")
                    .role(gpui::Role::Menu)
                    .aria_label(LIBRARY_FILTER_LABEL)
                    .absolute()
                    // Under the pill, a small gap between.
                    .top(px(components::BUTTON_HEIGHT) + theme.space.sm)
                    .right_0()
                    .w(px(212.0))
                    .p(theme.space.xs)
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(rows)
                    // Leaving: a picture of itself, not a control.
                    .when(!open, |menu| menu.child(div().absolute().inset_0().occlude())),
                presence,
                components::PanelAnchor::Above,
            ))
            .into_any_element()
    }

    /// Library · Downloads: search and the kind filter, every live download
    /// with its controls, then rows grouped by day under quiet headers, then
    /// "Show more" while the host holds further pages.
    fn render_library_downloads(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (downloads, active) = {
            let state = self.state.borrow();
            (
                settled_downloads(&state.downloads_list, &state.active_downloads),
                state.active_downloads.clone(),
            )
        };
        let panel = self.downloads_panel.clone().unwrap_or_default();
        let now = local_now();

        // The filter offers only the kinds present, largest first: a kind
        // with nothing in it would be a dead end.
        let mut counts: Vec<(DownloadKind, usize)> = DownloadKind::ALL
            .iter()
            .map(|kind| (*kind, downloads.iter().filter(|r| DownloadKind::of(r) == *kind).count()))
            .filter(|(_, n)| *n > 0)
            .collect();
        counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let filterable = counts.len() > 1;
        let pill = filterable.then(|| self.render_filter_pill(&panel, theme, cx));
        let menu = (filterable && self.lib_motion.filter.is_mounted())
            .then(|| self.render_filter_menu(&counts, downloads.len(), panel.kind, theme, cx));

        // Every live download leads, above the day groups, inside the one
        // scroll so a long list of them can never push the rest out of reach.
        let mut children: Vec<gpui::AnyElement> = active
            .iter()
            .map(|row| self.render_live_download(row, theme, cx))
            .collect();
        let live_count = children.len();
        let mut last_group: Option<DayGroup> = None;
        for (ix, row) in visible_downloads(&downloads, panel.kind).enumerate() {
            let when = LocalTime::of(row.time_unix_sec);
            let group = DayGroup::of(&when, &now);
            if last_group != Some(group) {
                last_group = Some(group);
                children.push(group_header(group.label(&now), ix == 0 && live_count == 0, theme));
            }
            let armed = panel.selection == ix + 1;
            children.push(self.render_download_row(row, ix, armed, &when, &now, theme, cx));
        }
        children.extend(self.render_show_more(theme, cx));

        let body = if !children.is_empty() {
            div()
                .id("lib-dl-list")
                .flex_1()
                .min_h(px(0.0))
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&self.lib_motion.list_scroll)
                .pb(theme.space.md)
                .children(children)
                .into_any_element()
        } else if !panel.input.is_empty() {
            no_match_state(&panel.input, theme)
        } else {
            empty_state(
                [DownloadKind::Image, DownloadKind::Archive, DownloadKind::Pdf],
                "No downloads yet",
                "Anything you save from the web lands here, sorted by day and searchable.",
                theme,
            )
        };
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .relative()
            .child(self.render_library_search(pill, theme, cx))
            .child(body)
            .children(menu)
            .into_any_element()
    }

    /// One in-flight download: its transfer, its progress and the controls
    /// the host offers for it right now.
    fn render_live_download(
        &self,
        row: &DownloadRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let fill = if row.state == DownloadState::Paused { theme.text_muted } else { theme.accent };
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .mt(theme.space.md)
            .p(px(ALIGN_X))
            .rounded(theme.radius.lg)
            .bg(theme.surface_hover)
            .child(file_thumb(row.icon_png.clone(), DownloadKind::of(row), 32.0, theme))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(name_line(row.filename.clone(), theme))
                    .child(progress_track(row.fraction(), fill, theme))
                    .child(subtitle_line(download_status(row).unwrap_or_default(), theme)),
            )
            .child(self.render_download_controls(row, theme, cx))
            .into_any_element()
    }

    /// A button per command the host accepts for this download right now
    /// ([`DownloadRow::commands`]), and nothing else.
    fn render_download_controls(
        &self,
        row: &DownloadRow,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id = row.id;
        let mut controls = div().flex_none().flex().items_center().gap(px(2.0));
        for command in row.commands() {
            let verb = download_verb(command);
            let glyph = match command {
                DownloadCommand::Pause => crate::icons::PAUSE,
                DownloadCommand::Resume => crate::icons::PLAY,
                DownloadCommand::Retry => crate::icons::ROTATE_CW,
                DownloadCommand::Cancel => crate::icons::X,
            };
            let control = components::row_control(
                theme,
                ElementId::Name(format!("lib-dl-{id}-{verb}").into()),
                glyph,
                theme.text_secondary,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    // The row's own press opens the file.
                    cx.stop_propagation();
                    this.send_download_command(id, command, cx);
                }),
            );
            controls = controls.child(
                components::chrome_control(
                    theme,
                    control,
                    components::activation(cx, move |this, _, cx| {
                        this.send_download_command(id, command, cx)
                    }),
                )
                .role(gpui::Role::Button)
                .aria_label(format!("{verb} {}", row.filename)),
            );
        }
        controls.into_any_element()
    }

    fn send_download_command(&mut self, id: u32, command: DownloadCommand, cx: &mut Context<Self>) {
        self.bridge.emit(HostEvent::DownloadsCommand { id, command });
        cx.notify();
    }

    /// "Show more" while the host holds matches this window has no row for;
    /// the host owns the page size.
    fn render_show_more(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let label = {
            let state = self.state.borrow();
            show_more_label(state.downloads_list.len(), state.downloads_total)
        }?;
        let control = div()
            .id("lib-show-more")
            .group("lib-show-more")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .h(px(36.0))
            .mt(theme.space.xs)
            .cursor_pointer()
            .text_size(theme.text.url_text)
            .text_color(theme.text_secondary)
            .child(crate::squircle::hover_plate(
                "lib-show-more",
                theme.radius.md,
                Some(theme.surface_hover),
                None,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.show_more_downloads(cx)),
            );
        Some(
            components::chrome_control(
                theme,
                control,
                components::activation(cx, |this, _, cx| this.show_more_downloads(cx)),
            )
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .child(label)
            .into_any_element(),
        )
    }

    fn show_more_downloads(&mut self, cx: &mut Context<Self>) {
        self.bridge.emit(HostEvent::DownloadsShowMore);
        cx.notify();
    }

    /// One download: thumbnail, the name (middle-truncated so the extension
    /// survives), and "Kind · host" (the time, when there is no host), or how
    /// it ended when it did not finish. Its controls stay visible; hover
    /// reveals remove; press opens the file and closes the Library.
    #[allow(clippy::too_many_arguments)]
    fn render_download_row(
        &self,
        row: &DownloadRow,
        ix: usize,
        armed: bool,
        when: &LocalTime,
        now: &LocalTime,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = DownloadKind::of(row);
        let id = row.id;
        let host = row.host.trim_start_matches("www.");
        // The day header already says when; the time stands in only for a
        // download with no host to name.
        let place = if host.is_empty() { when.short_label(now) } else { host.to_string() };
        components::chrome_control(
            theme,
            components::sidebar_row(ElementId::Name(format!("lib-dl-{ix}").into()), theme, armed)
                .relative()
                .flex_none()
                .gap(px(10.0))
                .h(px(48.0))
                .mx(px(0.0))
                .px(px(ALIGN_X))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.open_download(id, cx)),
                ),
            components::activation(cx, move |this, _, cx| this.open_download(id, cx)),
        )
        .role(gpui::Role::Button)
        .aria_label(row.filename.clone())
        .child(file_thumb(row.icon_png.clone(), kind, 32.0, theme))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(name_line(row.filename.clone(), theme))
                .child(subtitle_line(
                    download_status(row)
                        .unwrap_or_else(|| format!("{} · {place}", kind_label(kind, &row.kind))),
                    theme,
                )),
        )
        .child(self.render_download_controls(row, theme, cx))
        .when(row.removable(), |el| {
            el.child(
                div()
                    .flex_none()
                    .invisible()
                    .group_hover(components::SIDEBAR_ROW_GROUP, |s| s.visible())
                    .child(
                        components::row_control(theme, "lib-dl-del", crate::icons::X, theme.text_muted)
                            .role(gpui::Role::Button)
                            .aria_label(format!("Remove {}", row.filename))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::DownloadsRemove { id });
                                    cx.notify();
                                }),
                            ),
                    ),
            )
        })
        .into_any_element()
    }

    /// Library · Media: images and video as a two-column grid of real
    /// thumbnails, newest first. Hover names the file; press opens it.
    fn render_library_media(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (media, panel_w) = {
            let state = self.state.borrow();
            (
                media_rows(&state.downloads_list).cloned().collect::<Vec<_>>(),
                f32::from(state.sidebar_width).max(crate::state::LIBRARY_MIN_WIDTH),
            )
        };
        let panel = self.downloads_panel.clone().unwrap_or_default();
        let gap = 8.0;
        let content_w = panel_w - LIBRARY_RAIL_W - f32::from(theme.space.lg);
        let tile = ((content_w - gap) / MEDIA_COLUMNS as f32).floor();
        let more = self.render_show_more(theme, cx);

        let body = if !media.is_empty() || more.is_some() {
            div()
                .id("lib-media-grid")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .py(theme.space.md)
                .child(div().flex().flex_wrap().gap(px(gap)).children(
                    media.iter().enumerate().map(|(ix, row)| {
                        media_tile(row, ix, tile, panel.selection == ix + 1, theme, cx)
                    }),
                ))
                .children(more)
                .into_any_element()
        } else if !panel.input.is_empty() {
            no_match_state(&panel.input, theme)
        } else {
            empty_state(
                [DownloadKind::Image, DownloadKind::Video, DownloadKind::Image],
                "No images or video yet",
                "Pictures and clips you download collect here as a contact sheet.",
                theme,
            )
        };
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .child(self.render_library_search(None, theme, cx))
            .child(body)
            .into_any_element()
    }
}

/// The open Library as its panel shows it: the section, the strip's slide, the
/// search, the filter and the section's items in screen order, each already
/// worded (day headers, subtitles). The sidebar state stays the authority.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LibraryProjection {
    pub section: LibrarySection,
    /// How far the strip has slid off the panel, and the panel's width.
    pub shift: f32,
    pub panel_width: f32,
    /// Opening or open, not leaving: its parts take input.
    pub interactive: bool,
    /// Counts each fresh search (an opening, a section switch): the field
    /// starts empty and takes focus once for each.
    pub search_fresh: u64,
    pub input: String,
    /// The kind in force.
    pub kind: Option<DownloadKind>,
    /// The kinds to filter by, `None` (All) first, when more than one is
    /// present.
    pub filter: Option<Vec<Option<DownloadKind>>>,
    /// Every live download, above the day groups.
    pub live: Vec<LiveDownload>,
    pub items: Vec<LibraryItem>,
    /// "Show more", while the host holds matches this window has no row for.
    pub show_more: Option<String>,
    /// What an empty section says: a search with no match, or what the
    /// section is for (title, body, the fanned kinds).
    pub empty: Option<LibraryEmpty>,
}

#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryItem {
    /// A day header, and whether it is the first.
    Header(String, bool),
    /// A download row: id, name, subtitle, kind, armed, thumbnail, the
    /// commands the host accepts for it now, and whether it may be removed.
    Row {
        id: u32,
        filename: String,
        subtitle: String,
        kind: DownloadKind,
        armed: bool,
        icon: Option<crate::state::Png>,
        commands: Vec<DownloadCommand>,
        removable: bool,
    },
    /// A Media tile: id, name, kind, armed, thumbnail.
    Tile { id: u32, filename: String, kind: DownloadKind, armed: bool, icon: Option<crate::state::Png> },
}

/// One in-flight download as the Secant panel shows it.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LiveDownload {
    pub id: u32,
    pub filename: String,
    pub kind: DownloadKind,
    pub fraction: Option<f32>,
    pub status: String,
    pub paused: bool,
    pub icon: Option<crate::state::Png>,
    pub commands: Vec<DownloadCommand>,
}

#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryEmpty {
    NoMatch(String),
    Nothing { kinds: [DownloadKind; 3], title: &'static str, body: &'static str },
}

/// A press, edit or key on the Library's panel.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LibraryPress {
    /// Back to tabs.
    Close,
    /// A rail section, by pointer.
    Section(LibrarySection),
    /// The search field holds this now.
    Search(String),
    /// Enter in the search field.
    OpenArmed,
    /// The kind to filter by, or `None` for all of them.
    Filter(Option<DownloadKind>),
    Open(u32),
    Remove(u32),
    /// A download control: what the host is asked to do with this download.
    Command(u32, DownloadCommand),
    /// The next page of rows.
    ShowMore,
    /// A key the panel routes (`downloads_key`).
    Key(String, bool),
}

#[cfg(feature = "secant-overlay")]
impl SidebarView {
    pub(crate) fn library_projection(&self) -> Option<LibraryProjection> {
        let state = self.state.borrow();
        let lib = state.library.clone()?;
        let panel_width = f32::from(state.sidebar_width).max(crate::state::LIBRARY_MIN_WIDTH);
        let e = eased_out_cubic(lib.leg_progress(anim::PANEL_ENTER_MS));
        let shift = panel_width * if lib.closing.is_some() { 1.0 - e } else { e };
        let panel = self.downloads_panel.clone().unwrap_or_default();
        // A live download is shown once, above the day groups, and the filter
        // counts only what settled.
        let downloads = settled_downloads(&state.downloads_list, &state.active_downloads);
        let show_more = show_more_label(state.downloads_list.len(), state.downloads_total);
        let now = local_now();
        let mut items = Vec::new();
        let mut filter = None;
        let mut live = Vec::new();
        let mut empty = None;
        match lib.section {
            LibrarySection::Downloads => {
                let mut counts: Vec<(DownloadKind, usize)> = DownloadKind::ALL
                    .iter()
                    .map(|kind| (*kind, downloads.iter().filter(|r| DownloadKind::of(r) == *kind).count()))
                    .filter(|(_, n)| *n > 0)
                    .collect();
                counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
                if counts.len() > 1 {
                    filter = Some(std::iter::once(None).chain(counts.iter().map(|(k, _)| Some(*k))).collect());
                }
                live = state
                    .active_downloads
                    .iter()
                    .map(|dl| LiveDownload {
                        id: dl.id,
                        filename: dl.filename.clone(),
                        kind: DownloadKind::of(dl),
                        fraction: dl.fraction(),
                        status: download_status(dl).unwrap_or_default(),
                        paused: dl.state == DownloadState::Paused,
                        icon: dl.icon_png.clone().filter(|_| DownloadKind::of(dl) == DownloadKind::Image),
                        commands: dl.commands().collect(),
                    })
                    .collect();
                let mut last_group = None;
                for (ix, row) in visible_downloads(&downloads, panel.kind).enumerate() {
                    let when = LocalTime::of(row.time_unix_sec);
                    let group = DayGroup::of(&when, &now);
                    if last_group != Some(group) {
                        last_group = Some(group);
                        items.push(LibraryItem::Header(group.label(&now), ix == 0 && live.is_empty()));
                    }
                    let kind = DownloadKind::of(row);
                    let host = row.host.trim_start_matches("www.");
                    let place = if host.is_empty() { when.short_label(&now) } else { host.to_string() };
                    items.push(LibraryItem::Row {
                        id: row.id,
                        filename: row.filename.clone(),
                        subtitle: download_status(row).unwrap_or_else(|| format!("{} · {place}", kind_label(kind, &row.kind))),
                        kind,
                        armed: panel.selection == ix + 1,
                        icon: row.icon_png.clone().filter(|_| kind == DownloadKind::Image),
                        commands: row.commands().collect(),
                        removable: row.removable(),
                    });
                }
                if items.is_empty() && live.is_empty() && show_more.is_none() {
                    empty = Some(if panel.input.is_empty() {
                        LibraryEmpty::Nothing {
                            kinds: [DownloadKind::Image, DownloadKind::Archive, DownloadKind::Pdf],
                            title: "No downloads yet",
                            body: "Anything you save from the web lands here, sorted by day and searchable.",
                        }
                    } else {
                        LibraryEmpty::NoMatch(format!("Nothing matches “{}”", panel.input.trim()))
                    });
                }
            }
            LibrarySection::Media => {
                for (ix, row) in media_rows(&state.downloads_list).enumerate() {
                    let kind = DownloadKind::of(row);
                    items.push(LibraryItem::Tile {
                        id: row.id,
                        filename: row.filename.clone(),
                        kind,
                        armed: panel.selection == ix + 1,
                        icon: row.icon_png.clone().filter(|_| kind == DownloadKind::Image),
                    });
                }
                if items.is_empty() && show_more.is_none() {
                    empty = Some(if panel.input.is_empty() {
                        LibraryEmpty::Nothing {
                            kinds: [DownloadKind::Image, DownloadKind::Video, DownloadKind::Image],
                            title: "No images or video yet",
                            body: "Pictures and clips you download collect here as a contact sheet.",
                        }
                    } else {
                        LibraryEmpty::NoMatch(format!("Nothing matches “{}”", panel.input.trim()))
                    });
                }
            }
            LibrarySection::Spaces => {}
        }
        Some(LibraryProjection {
            section: lib.section,
            shift,
            panel_width,
            interactive: lib.closing.is_none(),
            search_fresh: self.lib_search_fresh,
            input: panel.input,
            kind: panel.kind,
            filter,
            live,
            items,
            show_more: show_more.filter(|_| lib.section != LibrarySection::Spaces),
            empty,
        })
    }

    /// One press, edit or key on the Library's panel.
    pub(crate) fn library_from_chrome(&mut self, press: LibraryPress, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            LibraryPress::Close => self.close_downloads_panel(cx),
            LibraryPress::Section(section) => self.set_library_section(section, false, window, cx),
            LibraryPress::Search(query) => self.downloads_search_changed(query, cx),
            LibraryPress::OpenArmed => self.open_armed_download(cx),
            LibraryPress::Filter(kind, open) => self.set_filter(kind, open, cx),
            LibraryPress::Open(id) => self.open_download(id, cx),
            LibraryPress::Remove(id) => {
                self.bridge.emit(HostEvent::DownloadsRemove { id });
                cx.notify();
            }
            LibraryPress::Command(id, command) => self.send_download_command(id, command, cx),
            LibraryPress::ShowMore => self.show_more_downloads(cx),
            LibraryPress::Key(key, platform) => self.downloads_key(&key, platform, window, cx),
        }
    }
}

/// (plate, ink) for a kind, for the Secant panel.
#[cfg(feature = "secant-overlay")]
pub(crate) fn kind_look(kind: DownloadKind, theme: &Theme) -> (Hsla, Hsla) {
    kind_colors(kind, theme)
}

/// The Library's own motion state, on the sidebar view.
pub(super) struct LibraryMotion {
    /// The rail's selection plate, in item units (0 = Media).
    rail: Spring,
    /// Ticks `rail` while it slides.
    clock: AnimClock,
    /// The Downloads list's scroll, so the keyboard can bring a row into view.
    list_scroll: gpui::ScrollHandle,
    /// Whether the kind menu is open, with its entry and exit.
    pub(super) filter: super::anim::Presence,
}

impl Default for LibraryMotion {
    fn default() -> Self {
        LibraryMotion {
            rail: Spring::at(1.0),
            clock: AnimClock::new(),
            list_scroll: gpui::ScrollHandle::new(),
            filter: super::anim::Presence::default(),
        }
    }
}

/// The Library's words, shared with the Secant panel: what each part shows
/// and what assistive technology calls it.
pub(crate) const LIBRARY_LABEL: &str = "Library";
pub(crate) const LIBRARY_BUTTON_LABEL: &str = "Downloads";
pub(crate) const LIBRARY_SECTIONS_LABEL: &str = "Library sections";
pub(crate) const LIBRARY_BACK_LABEL: &str = "Back to tabs";
pub(crate) const LIBRARY_CLEAR_LABEL: &str = "Clear search";
pub(crate) const LIBRARY_SEARCH_PLACEHOLDER: &str = "Search";

/// The panel's top inset, clearing the traffic lights.
pub(super) const TRAFFIC_LIGHTS_CLEAR: f32 = 40.0;
/// The rail's side inset, on the grid.
pub(super) const RAIL_INSET: f32 = 8.0;
const RAIL_ITEM_H: f32 = 52.0;
const RAIL_GAP: f32 = 4.0;
/// The rail plate travels in item units, so it rests much closer in.
const RAIL_SPRING: SpringConfig = SpringConfig { rest: 0.002, ..LAYOUT_SPRING };
const MEDIA_COLUMNS: usize = 2;
/// The content column's one inner edge: the search glyph, day headers and
/// row thumbnails all start on it.
const ALIGN_X: f32 = 8.0;
/// A kind plate's corner, as a share of its size.
const KIND_PLATE_ROUNDING: f32 = 0.28;
/// The empty state's fanned plates and the frame around each.
const FAN_PLATE: f32 = 50.0;
const FAN_PAD: f32 = 3.0;

/// Move a 1-based selection by `delta` within `count` items. From nothing
/// armed, any move arms the first item.
fn step_selection(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    if current == 0 {
        return 1;
    }
    (current as isize + delta).clamp(1, count as isize) as usize
}

/// A day header: a quiet label that files sit under, never louder than
/// the names themselves.
fn group_header(label: String, first: bool, theme: &Theme) -> gpui::AnyElement {
    div()
        .flex_none()
        .flex()
        .items_end()
        .h(px(if first { 28.0 } else { 36.0 }))
        .pb(px(5.0))
        .px(px(ALIGN_X))
        .child(components::section_header(theme, label))
        .into_any_element()
}

/// A file name at row size, middle-truncated so its extension survives.
fn name_line(name: String, theme: &Theme) -> impl IntoElement {
    div()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis_middle()
        .text_size(px(components::MENU_ROW_TEXT))
        .text_color(theme.text_primary)
        .child(name)
}

fn subtitle_line(text: String, theme: &Theme) -> impl IntoElement {
    div()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(theme.text.url_text)
        .text_color(theme.text_muted)
        .child(text)
}

/// A 3px progress track in `fill`; `None` is an indeterminate stub.
fn progress_track(fraction: Option<f32>, fill: Hsla, theme: &Theme) -> impl IntoElement {
    div()
        .relative()
        .h(px(3.0))
        .w_full()
        .rounded(theme.radius.full)
        .bg(theme.surface_active)
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .rounded(theme.radius.full)
                .bg(fill)
                .w(gpui::relative(fraction.unwrap_or(0.18))),
        )
}

/// The subtitle's kind word: the host's label when it is a real word, else
/// the extension-derived kind.
fn kind_label(kind: DownloadKind, host_label: &str) -> String {
    match kind {
        DownloadKind::Pdf => "PDF".into(),
        DownloadKind::Image => "Image".into(),
        DownloadKind::Video => "Video".into(),
        DownloadKind::Audio => "Audio".into(),
        DownloadKind::Archive => "Archive".into(),
        DownloadKind::App => "Installer".into(),
        DownloadKind::Document | DownloadKind::Other if !host_label.is_empty() => {
            host_label.to_string()
        }
        DownloadKind::Document => "Document".into(),
        DownloadKind::Other => "File".into(),
    }
}

/// A file's thumbnail at `size`: an image's own pixels when the host sent
/// them, else its typed plate. The host renders a real thumbnail only for
/// images; for anything else it sends a 32px generic type icon, soft at 2x.
fn file_thumb(png: Option<crate::state::Png>, kind: DownloadKind, size: f32, theme: &Theme) -> gpui::AnyElement {
    match png.filter(|_| kind == DownloadKind::Image) {
        Some(png) => img(png)
            .flex_none()
            .size(px(size))
            .object_fit(gpui::ObjectFit::Contain)
            .rounded(px(size * 0.16))
            .into_any_element(),
        None => kind_plate(kind, size, theme).into_any_element(),
    }
}

/// A squircle plate in the kind's hue with its Phosphor glyph: the
/// thumbnail when the host has none, and the vocabulary of the empty states.
fn kind_plate(kind: DownloadKind, size: f32, theme: &Theme) -> gpui::Div {
    glyph_plate(kind_glyph(kind), kind_colors(kind, theme), size)
}

fn glyph_plate(glyph: &'static str, (plate, ink): (Hsla, Hsla), size: f32) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * KIND_PLATE_ROUNDING))
        .bg(plate)
        .child(crate::icons::space_icon(glyph, px(size * 0.52), ink))
}

fn kind_glyph(kind: DownloadKind) -> &'static str {
    match kind {
        DownloadKind::Image => "file-image",
        DownloadKind::Video => "file-video",
        DownloadKind::Audio => "file-audio",
        DownloadKind::Pdf => "file-pdf",
        DownloadKind::Document => "file-text",
        DownloadKind::Archive => "file-zip",
        DownloadKind::App => "package",
        DownloadKind::Other => "file",
    }
}

/// One Media tile: a photo fills it edge to edge, a contact sheet; video and
/// thumbnail-less files show their typed plate over their name. Hover lifts
/// a photo's name over a scrim; the armed tile wears an accent ring.
fn media_tile(
    row: &DownloadRow,
    ix: usize,
    tile: f32,
    armed: bool,
    theme: &Theme,
    cx: &mut Context<SidebarView>,
) -> gpui::AnyElement {
    let kind = DownloadKind::of(row);
    let id = row.id;
    let caption = |ink: Hsla| {
        div()
            .w_full()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis_middle()
            .text_center()
            .text_size(theme.text.caption)
            .text_color(ink)
            .child(row.filename.clone())
    };
    let (content, scrim) = match row.icon_png.clone().filter(|_| kind == DownloadKind::Image) {
        Some(png) => (
            // The tile's clip is rectangular: the photo carries its own corners.
            img(png).size_full().object_fit(gpui::ObjectFit::Cover).rounded(theme.radius.lg).into_any_element(),
            Some(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .rounded_b(theme.radius.lg)
                    .px(px(8.0))
                    .pt(px(14.0))
                    .pb(px(6.0))
                    .bg(gpui::linear_gradient(
                        180.0,
                        gpui::linear_color_stop(gpui::black().opacity(0.0), 0.0),
                        gpui::linear_color_stop(gpui::black().opacity(0.62), 1.0),
                    ))
                    .invisible()
                    .group_hover("media-tile", |s| s.visible())
                    .child(caption(gpui::white()).font_weight(gpui::FontWeight::MEDIUM)),
            ),
        ),
        None => (
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .px(px(10.0))
                .w_full()
                .child(kind_plate(kind, tile * 0.36, theme))
                .child(caption(theme.text_secondary))
                .into_any_element(),
            None,
        ),
    };
    components::chrome_control(
        theme,
        div()
            .id(ElementId::Name(format!("lib-media-{ix}").into()))
            .group("media-tile")
            .relative()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(tile))
            .rounded(theme.radius.lg)
            .bg(theme.surface_hover)
            .overflow_hidden()
            .cursor_pointer()
            .hover(|s| s.bg(theme.surface_active))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.open_download(id, cx)),
            ),
        components::activation(cx, move |this, _, cx| this.open_download(id, cx)),
    )
    .role(gpui::Role::Button)
    .aria_label(row.filename.clone())
    .child(content)
    .children(scrim)
    // The armed ring sits over the photo, so arming never moves it.
    .when(armed, |t| {
        t.child(div().absolute().inset_0().rounded(theme.radius.lg).border_2().border_color(theme.accent))
    })
    .into_any_element()
}

/// An empty section: a small fan of typed plates, then two lines that say
/// what this place is for.
fn empty_state(
    kinds: [DownloadKind; 3],
    title: &'static str,
    body: &'static str,
    theme: &Theme,
) -> gpui::AnyElement {
    let fan = [(-26.0, 10.0), (26.0, 10.0), (0.0, 0.0)];
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .px(theme.space.md)
        .pb(px(40.0))
        .child(div().relative().w(px(128.0)).h(px(96.0)).mb(px(12.0)).children(
            kinds.into_iter().zip(fan).map(|(kind, (dx, dy))| {
                div()
                    .absolute()
                    .left(px(36.0 + dx))
                    .top(px(14.0 + dy))
                    // Concentric with the plate it frames.
                    .rounded(px(FAN_PLATE * KIND_PLATE_ROUNDING + FAN_PAD))
                    .p(px(FAN_PAD))
                    .bg(kind_colors(kind, theme).0)
                    .shadow(theme.panel_shadow())
                    .child(kind_plate(kind, FAN_PLATE, theme))
            }),
        ))
        .child(
            div()
                .text_size(px(components::MENU_ROW_TEXT))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_primary)
                .child(title),
        )
        .child(
            div()
                .max_w(px(190.0))
                .text_center()
                .text_size(theme.text.url_text)
                .line_height(px(16.0))
                .text_color(theme.text_secondary)
                .child(body),
        )
        .into_any_element()
}

/// A search with no results: say what was searched (the field's own ✕ is
/// the way back).
fn no_match_state(query: &str, theme: &Theme) -> gpui::AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .px(theme.space.md)
        .pb(px(40.0))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(theme.text.sidebar_row)
        .text_color(theme.text_muted)
        .child(format!("Nothing matches “{}”", query.trim()))
        .into_any_element()
}

/// The Library rows that are not in the in-flight set, in list order. The
/// active set is the one source of in-flight rows: the list's copy of one can
/// be a push behind, so it never doubles or stands in for the live row.
fn settled_downloads(listed: &[DownloadRow], active: &[DownloadRow]) -> Vec<DownloadRow> {
    listed
        .iter()
        .filter(|row| !active.iter().any(|live| live.id == row.id))
        .cloned()
        .collect()
}

/// What a download control is called.
pub(crate) fn download_verb(command: DownloadCommand) -> &'static str {
    match command {
        DownloadCommand::Pause => "Pause",
        DownloadCommand::Resume => "Resume",
        DownloadCommand::Retry => "Retry",
        DownloadCommand::Cancel => "Cancel",
    }
}

/// A download's status line, or `None` once it completed (the caller shows
/// its kind and origin instead).
fn download_status(row: &DownloadRow) -> Option<String> {
    let transfer = || match row.total_bytes {
        Some(total) => format!("{} of {}", format_bytes(row.received_bytes), format_bytes(total)),
        None => format_bytes(row.received_bytes),
    };
    match row.state {
        DownloadState::InProgress => Some(transfer()),
        DownloadState::Paused => Some(format!("Paused · {}", transfer())),
        DownloadState::Cancelled => Some("Cancelled".to_string()),
        DownloadState::Interrupted => Some("Failed".to_string()),
        DownloadState::Complete => None,
    }
}

/// Byte counts the way Finder shows them (decimal units, one decimal place
/// from KB up).
fn format_bytes(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000.0 {
        return format!("{bytes} B");
    }
    let mut value = bytes / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The Library's "Show more" label, or `None` when every match is listed.
fn show_more_label(listed: usize, total: usize) -> Option<String> {
    (total > listed).then(|| format!("Show more · {} not shown", total - listed))
}

/// The download rows the Downloads section shows under the kind filter, in
/// list order. The render and the keyboard both index this sequence, so the
/// armed row is the row on screen, never a hidden neighbour.
fn visible_downloads(
    rows: &[DownloadRow],
    kind: Option<DownloadKind>,
) -> impl Iterator<Item = &DownloadRow> {
    rows.iter()
        .filter(move |row| kind.is_none_or(|k| DownloadKind::of(row) == k))
}

/// The rows Media shows: images and video.
fn media_rows(rows: &[DownloadRow]) -> impl Iterator<Item = &DownloadRow> {
    rows.iter().filter(|row| DownloadKind::of(row).is_media())
}

/// The download Enter opens: the armed item (1-based selection), or the
/// first when none is armed.
fn armed_download_id(items: &[DownloadRow], selection: usize) -> Option<u32> {
    items.get(selection.max(1) - 1).map(|row| row.id)
}

/// The list child index of visible row `row_ix`: rows interleave with one
/// header per day group.
fn list_child_index(
    rows: &[DownloadRow],
    kind: Option<DownloadKind>,
    now: LocalTime,
    row_ix: usize,
) -> usize {
    let mut child = 0;
    let mut last = None;
    for (ix, row) in visible_downloads(rows, kind).enumerate() {
        let group = DayGroup::of(&LocalTime::of(row.time_unix_sec), &now);
        if last != Some(group) {
            last = Some(group);
            child += 1;
        }
        if ix == row_ix {
            return child;
        }
        child += 1;
    }
    child
}

/// A moment in local time: what grouping and labels need, from libc.
#[derive(Clone, Copy, Debug)]
struct LocalTime {
    /// Days since the epoch in local time (so midnight is local midnight).
    day: i64,
    year: i32,
    month: u32,
    month_day: u32,
    weekday: u32,
    hour: u32,
    minute: u32,
}

impl LocalTime {
    fn of(unix_sec: i64) -> Self {
        // SAFETY: `localtime_r` writes only into the `tm` it is given and
        // reads the `time_t` it is given; both live on this stack frame.
        let tm = unsafe {
            let t: libc::time_t = unix_sec as libc::time_t;
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            tm
        };
        LocalTime {
            day: (unix_sec + tm.tm_gmtoff as i64).div_euclid(86_400),
            year: tm.tm_year + 1900,
            month: tm.tm_mon as u32,
            month_day: tm.tm_mday as u32,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
        }
    }

    /// "2:14 PM" within the week, "Sep 12" before it, "Sep 12, 2024" in an
    /// earlier year.
    fn short_label(&self, now: &LocalTime) -> String {
        let month = MONTHS[self.month as usize % 12].get(..3).unwrap_or("");
        if (0..7).contains(&(now.day - self.day)) {
            let h = match self.hour % 12 { 0 => 12, h => h };
            let meridiem = if self.hour < 12 { "AM" } else { "PM" };
            format!("{h}:{:02} {meridiem}", self.minute)
        } else if self.year == now.year {
            format!("{month} {}", self.month_day)
        } else {
            format!("{month} {}, {}", self.month_day, self.year)
        }
    }
}

fn local_now() -> LocalTime {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    LocalTime::of(now)
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const WEEKDAYS: [&str; 7] = [
    "Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday",
];

/// The day groups of the Downloads list, nearest first: the last week by
/// name, then whole months.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DayGroup {
    Today,
    Yesterday,
    /// 2-6 days ago: named by weekday.
    Weekday(u32),
    LastWeek,
    Month { year: i32, month: u32 },
}

impl DayGroup {
    fn of(when: &LocalTime, now: &LocalTime) -> Self {
        match now.day - when.day {
            i64::MIN..=0 => DayGroup::Today,
            1 => DayGroup::Yesterday,
            2..=6 => DayGroup::Weekday(when.weekday),
            7..=13 => DayGroup::LastWeek,
            _ => DayGroup::Month {
                year: when.year,
                month: when.month,
            },
        }
    }

    fn label(&self, now: &LocalTime) -> String {
        match *self {
            DayGroup::Today => "Today".into(),
            DayGroup::Yesterday => "Yesterday".into(),
            DayGroup::Weekday(d) => WEEKDAYS[d as usize % 7].into(),
            DayGroup::LastWeek => "Last week".into(),
            DayGroup::Month { year, month } if year == now.year => {
                MONTHS[month as usize % 12].into()
            }
            DayGroup::Month { year, month } => format!("{} {year}", MONTHS[month as usize % 12]),
        }
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod library_tests;
