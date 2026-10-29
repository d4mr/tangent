//! The Library — a [`SidebarView`] surface (E5a) that replaces the sidebar
//! with its sections (Media / Downloads / Spaces) — plus the bottom-left
//! downloads chip and its hover sheet, and the root-side `open_library`
//! delegate (opening the library must displace the HISTORY panel, a sibling
//! entity only the root can reach). Spaces is the root's full-window overview
//! (frame/library_overview.rs).
//!
//! The search state lives on the view (`SidebarView::downloads_panel`); the
//! library open/close state stays in [`WindowState`] because
//! `effective_sidebar_width` (state.rs) reads it — the library panel is
//! `max(sidebar_width, LIBRARY_MIN_WIDTH)` wide, and opening/closing EASES the panel width
//! between the sidebar's width and that target on the same clock as the
//! strip slide, reflowing the island smoothly (the collapse mechanism). A
//! collapsed/auto-hidden sidebar expands from its 8px edge to the full panel
//! width for it.

use super::anim::{LAYOUT_SPRING, Spring};
use super::*;
use crate::host_event::HostEvent;
use crate::state::{DownloadKind, DownloadRow, LibrarySection};
use gpui::{Hsla, SharedString, StyledImage};

/// The hover-exit grace window for the downloads chip/sheet pair: how long
/// after the pointer leaves both zones the sheet stays alive (covering the
/// 2-4px gap between them). This is the `dl_hover_gone` [`Transient`]'s TTL,
/// so every reader — sheet visibility AND `drag_zone_suppressed` — shares
/// the one bound by construction (reading the old bare tombstone unbounded
/// latched the window-drag zones off for the rest of the session after a
/// single pass over the chip).
pub(super) const DL_HOVER_GRACE: std::time::Duration = std::time::Duration::from_millis(220);

/// TTL for the ACTIVE hover zones (`dl_zone_hover`/`dl_sheet_hover`). These
/// are actively-maintained states: the hover pump re-arms them every 16ms
/// tick that proves the pointer inside chip ∪ sheet, so this TTL never ends
/// a real hover — it only bounds the dead-maintainer case (pump stopped, or
/// hover-false skipped with no position evidence), where the old bare bools
/// could latch the sheet visible and the drag zones suppressed forever.
/// 400ms = comfortably above any real pump hiccup, still one blink to
/// recover.
pub(super) const DL_HOVER_HOLD: std::time::Duration = std::time::Duration::from_millis(400);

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
    /// must use the ordinary sidebar width, not Library's animated 300px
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
        let theme = &theme;
        // Icon bob on sheet arrival (a 3px dip settling home).
        let icon_lift = self
            .dl_hover_clock
            .started()
            .filter(|_| self.dl_zone_hover.is_live() || self.dl_sheet_hover.is_live())
            .map(|_| 3.0 * (1.0 - eased_out_cubic(self.dl_hover_clock.progress(200.0))))
            .unwrap_or(0.0);
        Some(
            div()
                .id("downloads-zone")
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.0))
                .rounded(theme.radius.md)
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_hover))
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_dl_hover_zone(*hovered, false, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _, _, cx| {
                        // Routed through the root: opening the library first
                        // displaces the history panel (a sibling entity).
                        cx.emit(SidebarEvent::OpenLibrary(LibrarySection::Downloads));
                    }),
                )
                .child(
                    div()
                        .relative()
                        .top(px(-icon_lift))
                        .child(crate::icons::icon(
                            crate::icons::SQUARE_LIBRARY,
                            px(16.0),
                            theme.text_secondary,
                        )),
                )
                .into_any_element(),
        )
    }

    /// The sheet's hit rect (top y, sidebar width) — shared by the renderer
    /// and the pump's eviction check so they can never disagree.
    pub(super) fn dl_sheet_geometry(&self) -> (f32, f32) {
        let state = self.state.borrow();
        let sidebar_w = f32::from(state.effective_sidebar_width());
        let win_h = state.height as f32;
        let mut count = state.downloads_list.len().min(5);
        if state.download.is_some() {
            count += 1;
        }
        let sheet_h = 20.0 + count as f32 * 52.0 + 8.0;
        (win_h - 40.0 - sheet_h, sidebar_w)
    }

    /// Hover bookkeeping shared by the chip and the sheet: visibility is the
    /// union of both zones; when BOTH go dark the `DL_HOVER_GRACE` window
    /// keeps the sheet alive across the 2-4px gap between chip and sheet.
    ///
    /// All three flags are [`crate::transient::Transient`]s (sidebar.rs):
    /// hover-true arms, hover-false clears, and the pump below re-arms the
    /// zones while the tracked pointer is provably inside chip ∪ sheet — so
    /// a skipped hover-false (37315f5's teleporting-pointer class) is
    /// TTL-bounded instead of latching the sheet and the drag-zone
    /// suppression forever.
    pub(super) fn set_dl_hover_zone(
        &mut self,
        hovered: bool,
        is_sheet: bool,
        cx: &mut Context<Self>,
    ) {
        let was_visible = self.dl_zone_hover.is_live() || self.dl_sheet_hover.is_live();
        let zone = if is_sheet {
            &mut self.dl_sheet_hover
        } else {
            &mut self.dl_zone_hover
        };
        if hovered {
            zone.arm(());
        } else {
            zone.clear();
        }
        let now_visible = self.dl_zone_hover.is_live() || self.dl_sheet_hover.is_live();
        if now_visible {
            self.dl_hover_gone.clear();
            if !was_visible && self.dl_hover_clock.started().is_none() {
                self.dl_hover_clock.stamp(cx);
            }
            // Pump frames for the entrance, to keep the live zones armed,
            // and to fire the grace-expiry re-render after the pointer
            // leaves both zones.
            self.dl_hover_clock.ensure_running(cx, |frame| {
                // Eviction: hover-false can be skipped entirely when the
                // pointer exits fast — if the tracked position is outside
                // chip ∪ sheet, force the zones dark ourselves. Inside, the
                // position is positive evidence the hover is real: re-arm
                // the live zones so an actively-maintained hover never
                // expires under a resting pointer (the TTL only bounds the
                // no-evidence case).
                if (frame.dl_zone_hover.is_live() || frame.dl_sheet_hover.is_live())
                    && let Some(pos) = frame.last_mouse.get()
                {
                    let (sheet_top, sidebar_w) = frame.dl_sheet_geometry();
                    let x = f32::from(pos.x);
                    let y = f32::from(pos.y);
                    let inside = x >= 0.0 && x <= sidebar_w && y >= sheet_top - 8.0;
                    if !inside {
                        frame.dl_zone_hover.clear();
                        frame.dl_sheet_hover.clear();
                        frame.dl_hover_gone.arm(());
                    } else {
                        if frame.dl_zone_hover.is_live() {
                            frame.dl_zone_hover.arm(());
                        }
                        if frame.dl_sheet_hover.is_live() {
                            frame.dl_sheet_hover.arm(());
                        }
                    }
                }
                let hovering = frame.dl_zone_hover.is_live() || frame.dl_sheet_hover.is_live();
                let grace = frame.dl_hover_gone.is_live();
                if !hovering && !grace {
                    // The tombstone already expired structurally (its TTL is
                    // the grace); drain the slot and park the clock. Unlike
                    // the old bare `Option<Instant>`, forgetting this drain
                    // could no longer latch `drag_zone_suppressed()`.
                    let _ = frame.dl_hover_gone.take_expired();
                    frame.dl_hover_clock.clear_stamp();
                }
                hovering || grace
            });
        } else if was_visible {
            self.dl_hover_gone.arm(());
        }
        if !now_visible && !self.dl_hover_gone.is_live() {
            self.dl_hover_clock.clear_stamp();
        }
        cx.notify();
    }

    pub(super) fn render_downloads_sheet(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        // Visibility = live zones ∪ live exit-grace tombstone. The grace is
        // the tombstone's own TTL (`DL_HOVER_GRACE`), so this can never
        // disagree with `drag_zone_suppressed` again (it briefly did: 180ms
        // here vs 220ms there).
        let hovering = self.dl_zone_hover.is_live() || self.dl_sheet_hover.is_live();
        let grace = self.dl_hover_gone.is_live();
        if !hovering && !grace {
            return None;
        }
        let (active, persisted, sidebar_w, win_h) = {
            let state = self.state.borrow();
            (
                state.download.clone(),
                state.downloads_list.clone(),
                f32::from(state.effective_sidebar_width()),
                state.height as f32,
            )
        };
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let age_label = |sec: i64| -> String {
            match sec.max(0) {
                s if s < 60 => "just now".to_string(),
                s if s < 3600 => {
                    let m = s / 60;
                    format!("{m} minute{} ago", if m == 1 { "" } else { "s" })
                }
                s if s < 86_400 => {
                    let h = s / 3600;
                    format!("{h} hour{} ago", if h == 1 { "" } else { "s" })
                }
                s => {
                    let d = s / 86_400;
                    format!("{d} day{} ago", if d == 1 { "" } else { "s" })
                }
            }
        };
        // (thumb, name, subtitle, open-id) — newest first, live download leads.
        type DownloadSheetEntry = (Option<crate::state::Png>, String, String, Option<u32>);
        let mut entries: Vec<DownloadSheetEntry> = Vec::new();
        if let Some(dl) = &active {
            let status = if dl.state == 1 {
                "Done".to_string()
            } else if dl.progress >= 0.0 {
                format!("{}%", (dl.progress * 100.0) as i32)
            } else {
                "downloading…".to_string()
            };
            entries.push((None, dl.filename.clone(), status, None));
        }
        for row in persisted.iter().take(5) {
            if active.as_ref().is_some_and(|a| a.filename == row.filename) {
                continue;
            }
            entries.push((
                row.icon_png.clone(),
                row.filename.clone(),
                age_label(now_unix - row.time_unix_sec),
                Some(row.id),
            ));
        }
        if entries.is_empty() {
            return None;
        }
        let elapsed = self.dl_hover_clock.elapsed_ms().unwrap_or(400.0);
        let count = entries.len() as f32;
        let rail_clear = 40.0;
        let sheet_h = 20.0 + count * 52.0 + 8.0;
        let sheet_top = win_h - rail_clear - sheet_h;

        Some(
            div()
                .id("downloads-sheet")
                .absolute()
                .left(px(8.0))
                .right(px(8.0))
                .bottom(px(rail_clear))
                .h(px(sheet_h))
                .overflow_hidden()
                .rounded(theme.radius.md)
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    this.set_dl_hover_zone(*hovered, true, cx);
                }))
                // Background continuity: the sidebar backdrop re-rendered at
                // the sidebar's exact geometry, shifted so this clip shows
                // the very slice the sheet sits over — gradient AND grain
                // line up, so the sheet has no visible edge, only its items.
                .child(
                    div()
                        .absolute()
                        .left(px(-8.0))
                        .top(px(-sheet_top))
                        .w(px(sidebar_w))
                        .h(px(win_h))
                        .child(components::space_backdrop(theme)),
                )
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .flex()
                        .flex_col_reverse()
                        .pb(theme.space.sm)
                        .px(theme.space.sm)
                        .children(entries.iter().enumerate().map(
                            |(ix, (png, name, sub, open_id))| {
                                // Staggered rise from the rail; older rows dim
                                // toward the sheet's top (reference image 2).
                                let t = ((elapsed - ix as f32 * 35.0) / 160.0).clamp(0.0, 1.0);
                                let e = eased_out_cubic(t);
                                let depth_dim = match ix {
                                    0..=2 => 1.0,
                                    3 => 0.75,
                                    4 => 0.5,
                                    _ => 0.3,
                                };
                                let thumb = file_thumb(
                                    png.clone(),
                                    DownloadKind::of_name(name),
                                    34.0,
                                    theme,
                                );
                                let open_id = *open_id;
                                div()
                                    .id(ElementId::Name(format!("dl-sheet-{ix}").into()))
                                    .flex()
                                    .items_center()
                                    .gap(theme.space.md)
                                    .h(px(52.0))
                                    .px(theme.space.sm)
                                    .rounded(theme.radius.sm)
                                    .relative()
                                    .top(px(16.0 * (1.0 - e)))
                                    .opacity(e * depth_dim)
                                    .when(open_id.is_some(), |row| {
                                        row.cursor_pointer()
                                            .hover(|s| s.bg(theme.surface_hover))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(id) = open_id {
                                                        this.bridge
                                                            .emit(HostEvent::DownloadsOpen { id });
                                                    }
                                                    cx.notify();
                                                }),
                                            )
                                    })
                                    .child(thumb)
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .overflow_hidden()
                                                    .whitespace_nowrap()
                                                    .text_size(theme.text.sidebar_row)
                                                    .text_color(theme.text_primary)
                                                    .child(name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(theme.text.section_header)
                                                    .text_color(theme.text_muted)
                                                    .child(sub.clone()),
                                            ),
                                    )
                            },
                        )),
                )
                .into_any_element(),
        )
    }
    /// Open the Library: the tab strip slides right to reveal it. The
    /// search field is seeded and focused — the host runs the initial
    /// enumeration on downloads_opened. Reached through the
    /// `BrowserFrame::open_library` delegate above (which displaces the
    /// history panel first).
    pub(super) fn open_library(
        &mut self,
        section: LibrarySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        {
            let mut s = self.state.borrow_mut();
            // The width ease's starting point is whatever the panel column
            // measures RIGHT NOW — the plain sidebar width normally, 8 for a
            // collapsed/auto-hidden sidebar, or a mid-flight value on a
            // reopen during the close slide — so the width never snaps.
            let from_width = f32::from(s.effective_sidebar_width());
            s.library = Some(crate::state::LibraryState {
                section,
                opened_at: std::time::Instant::now(),
                closing: None,
                reduce_motion: cx.reduce_motion(),
                from_width,
            });
        }
        self.downloads_panel = Some(crate::state::DownloadsPanel::default());
        // The rail's plate starts under the section it opened on; only a
        // section CHANGE slides it.
        self.lib_motion.rail.jump(section_index(section));
        self.begin_content_entrance(cx);
        self.reset_downloads_search(section, window, cx);
        // First frame of the width ease (≈ from_width); the root render
        // re-reports every frame while the open/close slide runs, so the
        // island reflow tracks the eased width continuously.
        WindowState::report_viewport_geometry(&self.state);
        self.bridge.emit(HostEvent::DownloadsOpened);
        cx.notify();
    }

    /// Switch the open Library to another section (rail click, ⌘1-3). A
    /// keyed switch lands at once: motion on a shortcut only slows it down.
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
            *p = crate::state::DownloadsPanel::default();
        }
        self.lib_motion.list_scroll = gpui::ScrollHandle::new();
        if keyed {
            self.lib_motion.rail.jump(section_index(section));
            self.lib_motion.entrance.clear_stamp();
        } else {
            self.lib_motion.rail.set_target(section_index(section));
            self.begin_content_entrance(cx);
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

    /// Stamp the content entrance (the empty-state composition and the first
    /// rows rising in) and pump frames for it and the rail's spring. One
    /// loop drives both; it stops when the spring rests and the stagger has
    /// played.
    fn begin_content_entrance(&mut self, cx: &mut Context<Self>) {
        self.lib_motion.entrance.stamp(cx);
        self.lib_motion.entrance.ensure_running(cx, |view| {
            let reduced = view.lib_motion.entrance.reduced();
            let moving = view.lib_motion.rail.step(std::time::Instant::now(), RAIL_SPRING, reduced);
            let entering = view
                .lib_motion
                .entrance
                .elapsed_ms()
                .is_some_and(|ms| ms < ENTRANCE_MS);
            moving || entering
        });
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
    fn reset_downloads_search(
        &mut self,
        section: LibrarySection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.downloads_search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            if section != LibrarySection::Spaces {
                search.focus(window, cx);
            }
        });
        // Spaces has no field: typed keys belong to the overview, not to a
        // hidden downloads query.
        if section == LibrarySection::Spaces {
            window.blur(cx);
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
    /// arms and Enter opens. Downloads honours the kind chip; Media shows
    /// images and video.
    fn section_items(&self) -> Vec<DownloadRow> {
        let state = self.state.borrow();
        let rows = &state.downloads_list;
        match self.library_section() {
            Some(LibrarySection::Downloads) => {
                let kind = self.downloads_panel.as_ref().and_then(|p| p.kind);
                visible_downloads(rows, kind).cloned().collect()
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
            self.bridge.emit(HostEvent::DownloadsOpen { id });
            self.close_downloads_panel(cx);
        }
    }

    /// Keystrokes while the Library is open: ⎋ closes, ⌘1-3 switch
    /// sections, arrows arm an item (a grid moves in two dimensions), ⌘⌫
    /// removes the armed download. Text editing and Enter belong to the
    /// search [`InputState`].
    pub(super) fn handle_downloads_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.as_str();
        if key == "escape" {
            if let Some(p) = self.downloads_panel.as_mut().filter(|p| p.filter_open) {
                p.filter_open = false;
                cx.notify();
            } else {
                self.close_downloads_panel(cx);
            }
            return;
        }
        if keystroke.modifiers.platform {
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
        let query_empty = self
            .downloads_panel
            .as_ref()
            .is_none_or(|p| p.input.is_empty());
        let columns = if section == LibrarySection::Media {
            MEDIA_COLUMNS
        } else {
            1
        };
        let Some(panel) = self.downloads_panel.as_mut() else {
            return;
        };
        let current = panel.selection;
        let next = match key {
            "down" => step_selection(current, columns as isize, count),
            "up" => step_selection(current, -(columns as isize), count),
            // Left/right move the caret while there is text to edit.
            "right" if columns > 1 && query_empty => step_selection(current, 1, count),
            "left" if columns > 1 && query_empty => step_selection(current, -1, count),
            "backspace" if keystroke.modifiers.platform && current > 0 => {
                if let Some(id) = armed_download_id(&items, current) {
                    self.bridge.emit(HostEvent::DownloadsRemove { id });
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        panel.selection = next;
        if next > 0 && section == LibrarySection::Downloads {
            // Bring the armed row into view; the list's children interleave
            // day headers, so map the row to its child index.
            let kind = panel.kind;
            let now = local_now();
            let child = list_child_index(&self.state.borrow().downloads_list, kind, now, next - 1);
            self.lib_motion.list_scroll.scroll_to_item(child);
        }
        cx.notify();
    }

    /// The Library: opened from the
    /// bottom-left chip, it replaces the sidebar — the tab strip slides right
    /// to reveal it. A rail of sections on the left (its selection plate
    /// slides on a spring), the section's content beside it, and a ← back
    /// button bottom-left that slides the strip home. Spaces is drawn by the
    /// root's overview layer over the whole window
    /// (frame/library_overview.rs); the panel leaves that area empty.
    pub(super) fn render_library(
        &self,
        lib: &crate::state::LibraryState,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let section = lib.section;

        let content: gpui::AnyElement = match section {
            LibrarySection::Downloads => self.render_library_downloads(theme, cx),
            LibrarySection::Media => self.render_library_media(theme, cx),
            LibrarySection::Spaces => div().flex_1().into_any_element(),
        };

        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            // Clear the traffic lights.
            .pt(px(TRAFFIC_LIGHTS_CLEAR))
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .child(self.render_library_rail(section, theme, cx))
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
            // Bottom bar: ← back home (the strip slides back over).
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(40.0))
                    .px(theme.space.lg)
                    .child(
                        components::chrome_control(
                            theme,
                            div()
                                .id("library-back")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(28.0))
                                .rounded(theme.radius.md)
                                .cursor_pointer()
                                .hover(|s| s.bg(theme.surface_hover))
                                .active(|s| s.bg(theme.surface_active))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.close_downloads_panel(cx)),
                                ),
                            components::activation(cx, |this, _, cx| {
                                this.close_downloads_panel(cx)
                            }),
                        )
                        .role(gpui::Role::Button)
                        .aria_label("Back to tabs")
                        .child(crate::icons::icon(
                            crate::icons::CHEVRON_LEFT,
                            px(16.0),
                            theme.text_secondary,
                        )),
                    ),
            )
            .into_any_element()
    }

    /// The section rail: glyph-over-caption items with ONE selection plate
    /// that slides between them on a spring (it carries its velocity when a
    /// second click lands mid-slide). The selected glyph takes the accent.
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
            (LibrarySection::Spaces, "Spaces", "columns"),
        ];
        div()
            .id("library-rail")
            .relative()
            .flex_none()
            .w(px(LIBRARY_RAIL_W))
            .pt(theme.space.md)
            .px(px(RAIL_INSET))
            .role(gpui::Role::TabList)
            .aria_label("Library")
            .child(
                div()
                    .absolute()
                    .left(px(RAIL_INSET))
                    .right(px(RAIL_INSET))
                    .top(theme.space.md + px(plate_y))
                    .h(px(RAIL_ITEM_H))
                    .rounded(px(10.0))
                    .bg(theme.surface_active),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(RAIL_GAP))
                    .children(items.into_iter().map(|(target, label, glyph)| {
                        let selected = target == section;
                        let ink = if selected {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        };
                        components::chrome_control(
                            theme,
                            div()
                                .id(ElementId::Name(format!("lib-nav-{label}").into()))
                                .group("lib-nav")
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(3.0))
                                .h(px(RAIL_ITEM_H))
                                .rounded(px(10.0))
                                .cursor_pointer()
                                .when(!selected, |el| {
                                    el.hover(|s| s.bg(theme.surface_hover))
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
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
                        .child(
                            crate::icons::space_icon(
                                glyph,
                                px(18.0),
                                if selected { theme.accent } else { ink },
                            )
                            .when(!selected, |g| {
                                g.group_hover("lib-nav", |s| s.text_color(theme.text_secondary))
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(if selected {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::MEDIUM
                                })
                                .text_color(ink)
                                .child(label),
                        )
                    })),
            )
    }

    /// The search pill shared by Downloads and Media (one field; the host
    /// filters the one list both read). A clear button appears with text.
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
        let field = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(theme.space.md)
            .h(px(32.0))
            .px(px(ALIGN_X))
            .rounded(px(9.0))
            .bg(theme.input_bg)
            .overflow_hidden()
            .child(crate::icons::icon(
                crate::icons::SEARCH,
                px(13.0),
                theme.text_muted,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .text_size(px(12.5))
                    .text_color(theme.text_primary)
                    .child(crate::components::caret_follows_text())
                    .child(
                        gpui_component::input::Input::new(&self.downloads_search)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
            )
            .when(has_text, |pill| {
                pill.child(
                    components::row_control(theme, "lib-search-clear", crate::icons::X, theme.text_muted)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.downloads_search
                                    .update(cx, |search, cx| search.set_value("", window, cx));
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

    /// The Filter pill beside search: names the kind in force, opens the
    /// kind menu.
    fn render_filter_pill(&self, panel: &crate::state::DownloadsPanel, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let label = panel.kind.map_or("Filter", |kind| kind.plural());
        let on = panel.kind.is_some() || panel.filter_open;
        div()
            .id("lib-filter")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .cursor_pointer()
            .text_size(px(12.0))
            .font_weight(gpui::FontWeight::MEDIUM)
            .bg(if on { theme.surface_active } else { theme.input_bg })
            .text_color(if panel.kind.is_some() { theme.text_primary } else { theme.text_secondary })
            .hover(|s| s.bg(theme.surface_hover))
            .active(|s| s.bg(theme.surface_active))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(p) = this.downloads_panel.as_mut() {
                        p.filter_open = !p.filter_open;
                    }
                    cx.notify();
                }),
            )
            .role(gpui::Role::Button)
            .aria_label("Filter downloads")
            .child(crate::icons::space_icon(
                "funnel",
                px(13.0),
                if panel.kind.is_some() { theme.accent } else { theme.text_muted },
            ))
            .child(label)
            .into_any_element()
    }

    /// The kind menu under the Filter pill, on the shared glass: every kind
    /// present with its count, the one in force checked. A click outside
    /// closes it.
    fn render_filter_menu(
        &self,
        counts: &[(DownloadKind, usize)],
        total: usize,
        current: Option<DownloadKind>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let row = |id: SharedString,
                   plate: gpui::Div,
                   label: &'static str,
                   n: usize,
                   pick: Option<DownloadKind>,
                   cx: &mut Context<Self>| {
            div()
                .id(ElementId::Name(id))
                .flex()
                .items_center()
                .gap(theme.space.md)
                .h(px(32.0))
                .px(theme.space.sm)
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(theme.text_primary)
                .hover(|s| s.bg(theme.surface_hover))
                .active(|s| s.bg(theme.surface_active))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(p) = this.downloads_panel.as_mut() {
                            p.kind = pick;
                            p.selection = 0;
                            p.filter_open = false;
                        }
                        this.lib_motion.list_scroll = gpui::ScrollHandle::new();
                        cx.notify();
                    }),
                )
                .child(plate)
                .child(div().flex_1().child(label))
                .child(div().text_color(theme.text_muted).child(n.to_string()))
                .child(
                    div().w(px(14.0)).flex_none().when(current == pick, |c| {
                        c.child(crate::icons::icon(crate::icons::CHECK, px(13.0), theme.accent))
                    }),
                )
        };
        let all_plate = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(20.0))
            .rounded(px(5.5))
            .bg(theme.surface_active)
            .child(crate::icons::space_icon("stack", px(11.0), theme.text_secondary));
        let menu = components::menu_surface(theme)
            .id("lib-filter-menu")
            .absolute()
            .top(px(38.0))
            .right_0()
            .w(px(212.0))
            .p(theme.space.xs)
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(row("lib-kind-all".into(), all_plate, "All downloads", total, None, cx))
            .child(div().h(px(1.0)).mx(theme.space.sm).my(theme.space.xs).bg(theme.border))
            .children(counts.iter().map(|(kind, n)| {
                row(
                    format!("lib-kind-{kind:?}").into(),
                    kind_plate(*kind, 20.0, theme),
                    kind.plural(),
                    *n,
                    Some(*kind),
                    cx,
                )
            }));
        // The catcher spans the section; the menu stops its own presses.
        components::dismiss_backdrop("lib-filter-dismiss")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.downloads_panel.as_mut() {
                        p.filter_open = false;
                    }
                    cx.notify();
                }),
            )
            .child(menu)
            .into_any_element()
    }

    /// Library · Downloads: search, kind chips for the kinds actually present,
    /// the live download, then day-grouped rows with real file thumbnails.
    fn render_library_downloads(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (downloads, active) = {
            let state = self.state.borrow();
            (state.downloads_list.clone(), state.download.clone())
        };
        let panel = self.downloads_panel.clone().unwrap_or_default();
        let now = local_now();
        let entrance_ms = self.lib_motion.entrance.elapsed_ms().unwrap_or(f32::INFINITY);

        // The filter offers only the kinds present, largest first: a kind
        // with nothing in it would be a dead end.
        let mut counts: Vec<(DownloadKind, usize)> = DownloadKind::ALL
            .iter()
            .map(|kind| {
                let n = downloads.iter().filter(|r| DownloadKind::of(r) == *kind).count();
                (*kind, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
        counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let filterable = counts.len() > 1;
        let pill = filterable.then(|| self.render_filter_pill(&panel, theme, cx));
        let menu = (filterable && panel.filter_open)
            .then(|| self.render_filter_menu(&counts, downloads.len(), panel.kind, theme, cx));

        // The live download leads, above the day groups.
        let live = active.filter(|dl| dl.state != 1).map(|dl| {
            let fraction = (dl.progress >= 0.0).then_some(dl.progress.clamp(0.0, 1.0));
            let kind = DownloadKind::of_name(&dl.filename);
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .mt(theme.space.md)
                .p(px(ALIGN_X))
                .rounded(px(10.0))
                .bg(theme.surface_hover)
                .child(file_thumb(None, kind, 32.0, theme))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis_middle()
                                .text_size(px(12.5))
                                .text_color(theme.text_primary)
                                .child(dl.filename.clone()),
                        )
                        .child(progress_track(fraction, theme))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(match fraction {
                                    Some(f) => format!("{}%", (f * 100.0).round() as i32),
                                    None => "Downloading…".to_string(),
                                }),
                        ),
                )
        });

        // Day-grouped rows.
        let visible: Vec<&DownloadRow> = visible_downloads(&downloads, panel.kind).collect();
        let mut children: Vec<gpui::AnyElement> = Vec::new();
        let mut last_group: Option<DayGroup> = None;
        for (ix, row) in visible.iter().enumerate() {
            let when = LocalTime::of(row.time_unix_sec);
            let group = DayGroup::of(&when, &now);
            if last_group != Some(group) {
                last_group = Some(group);
                children.push(group_header(group.label(&now), ix == 0, theme));
            }
            let armed = panel.selection == ix + 1;
            let rise = entrance(entrance_ms, ix);
            children.push(self.render_download_row(row, ix, armed, rise, &when, &now, &panel.input, theme, cx));
        }

        let empty = visible.is_empty() && live.is_none();
        div()
            .flex_1()
            .min_h(px(0.0))
            .flex()
            .flex_col()
            .relative()
            .child(self.render_library_search(pill, theme, cx))
            .children(live)
            .when(empty, |c| {
                c.child(if panel.input.is_empty() {
                    downloads_empty_state(theme, entrance_ms)
                } else {
                    no_match_state(&panel.input, theme, cx)
                })
            })
            .when(!empty, |c| {
                c.child(
                    div()
                        .id("lib-dl-list")
                        .flex_1()
                        .min_h(px(0.0))
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .track_scroll(&self.lib_motion.list_scroll)
                        .pb(theme.space.md)
                        .children(children),
                )
            })
            .children(menu)
            .into_any_element()
    }

    /// One download: thumbnail, the name (middle-truncated so the extension
    /// survives, the query highlighted), and "Kind · host" (the time, when there is no host). Hover
    /// reveals remove; press opens the file and closes the Library.
    #[allow(clippy::too_many_arguments)]
    fn render_download_row(
        &self,
        row: &DownloadRow,
        ix: usize,
        armed: bool,
        rise: f32,
        when: &LocalTime,
        now: &LocalTime,
        query: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let kind = DownloadKind::of(row);
        let id_open = row.id;
        let id_remove = row.id;
        let host = row.host.trim_start_matches("www.").to_string();
        // The day header already says when; the time stands in only for a
        // download with no host to name.
        let mut subtitle = kind_label(kind, &row.kind);
        subtitle.push_str(" · ");
        if host.is_empty() {
            subtitle.push_str(&when.short_label(now));
        } else {
            subtitle.push_str(&host);
        }
        components::chrome_control(
            theme,
            div()
                .id(ElementId::Name(format!("lib-dl-{ix}").into()))
                .group("dl-row")
                .relative()
                .top(px(6.0 * (1.0 - rise)))
                .opacity(rise)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(48.0))
                .px(px(ALIGN_X))
                .rounded(px(10.0))
                .cursor_pointer()
                .when(armed, |r| r.bg(theme.surface_active))
                .when(!armed, |r| {
                    r.hover(|s| s.bg(theme.surface_hover))
                        .active(|s| s.bg(theme.surface_active))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.bridge.emit(HostEvent::DownloadsOpen { id: id_open });
                        this.close_downloads_panel(cx);
                    }),
                ),
            components::activation(cx, move |this, _, cx| {
                this.bridge.emit(HostEvent::DownloadsOpen { id: id_open });
                this.close_downloads_panel(cx);
            }),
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
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_middle()
                        .text_size(px(12.5))
                        .text_color(theme.text_primary)
                        .child(highlighted(&row.filename, query, theme)),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(subtitle),
                ),
        )
        .child(
            div()
                .flex_none()
                .invisible()
                .group_hover("dl-row", |s| s.visible())
                .child(
                    components::row_control(theme, "lib-dl-del", crate::icons::X, theme.text_muted)
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.bridge
                                    .emit(HostEvent::DownloadsRemove { id: id_remove });
                                cx.notify();
                            }),
                        ),
                ),
        )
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
        let entrance_ms = self.lib_motion.entrance.elapsed_ms().unwrap_or(f32::INFINITY);
        let gap = 8.0;
        let content_w = panel_w - LIBRARY_RAIL_W - f32::from(theme.space.lg);
        let tile = ((content_w - gap) / MEDIA_COLUMNS as f32).floor();

        let body = if media.is_empty() {
            if panel.input.is_empty() {
                media_empty_state(theme, entrance_ms)
            } else {
                no_match_state(&panel.input, theme, cx)
            }
        } else {
            div()
                .id("lib-media-grid")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .pt(theme.space.md)
                .pb(theme.space.md)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(gap))
                        .children(media.iter().enumerate().map(|(ix, row)| {
                            let armed = panel.selection == ix + 1;
                            let rise = entrance(entrance_ms, ix);
                            media_tile(row, ix, tile, armed, rise, theme, cx)
                        })),
                )
                .into_any_element()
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

/// The Library's own motion state, on the sidebar view.
pub(super) struct LibraryMotion {
    /// The rail's selection plate, in item units (0 = Media).
    rail: Spring,
    /// Content entrance: stamped on open and on every section change; also
    /// the loop that ticks `rail`.
    entrance: AnimClock,
    /// The Downloads list's scroll, so the keyboard can bring a row into view.
    list_scroll: gpui::ScrollHandle,
}

impl Default for LibraryMotion {
    fn default() -> Self {
        LibraryMotion {
            rail: Spring::at(1.0),
            entrance: AnimClock::new(),
            list_scroll: gpui::ScrollHandle::new(),
        }
    }
}

/// The rail's width: the overview layer starts at its right edge.
pub(super) const LIBRARY_RAIL_W: f32 = 72.0;
/// The panel's top inset, clearing the traffic lights.
pub(super) const TRAFFIC_LIGHTS_CLEAR: f32 = 40.0;
const RAIL_INSET: f32 = 8.0;
/// The rail plate travels in item units.
const RAIL_SPRING: super::anim::SpringConfig = LAYOUT_SPRING.rest(0.002);
const RAIL_ITEM_H: f32 = 50.0;
const RAIL_GAP: f32 = 4.0;
const MEDIA_COLUMNS: usize = 2;
/// The content column's one inner edge: the search glyph, day headers and
/// row thumbnails all start on it.
const ALIGN_X: f32 = 8.0;
/// How long the content entrance plays (stagger included).
const ENTRANCE_MS: f32 = 520.0;

fn section_index(section: LibrarySection) -> f32 {
    match section {
        LibrarySection::Media => 0.0,
        LibrarySection::Downloads => 1.0,
        LibrarySection::Spaces => 2.0,
    }
}

/// Item `ix`'s entrance (0 → 1): the first rows rise in 22ms apart, ease-out;
/// anything past the eighth is simply there.
fn entrance(elapsed_ms: f32, ix: usize) -> f32 {
    if ix >= 8 {
        return 1.0;
    }
    eased_out_cubic((elapsed_ms - 40.0 - ix as f32 * 22.0) / 240.0)
}

/// Move a 1-based selection by `delta` within `count` items. From nothing
/// armed, any move arms the first item.
fn step_selection(current: usize, delta: isize, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    if current == 0 {
        return 1;
    }
    let next = current as isize + delta;
    next.clamp(1, count as isize) as usize
}

/// A day header: the group's name and how many files are in it.
fn group_header(label: String, first: bool, theme: &Theme) -> gpui::AnyElement {
    div()
        .flex_none()
        .flex()
        .items_end()
        .h(px(if first { 30.0 } else { 38.0 }))
        .pb(px(6.0))
        .px(px(ALIGN_X))
        .text_size(px(11.0))
        .child(
            div()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme.text_secondary)
                .child(label),
        )
        .into_any_element()
}

/// A 3px progress track; `None` is an indeterminate stub.
fn progress_track(fraction: Option<f32>, theme: &Theme) -> impl IntoElement {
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
                .bg(theme.accent)
                .w(gpui::relative(fraction.unwrap_or(0.18))),
        )
}

/// The filename with the search query's first match drawn in the accent.
fn highlighted(name: &str, query: &str, theme: &Theme) -> gpui::AnyElement {
    let q = query.trim();
    let found = (!q.is_empty())
        .then(|| name.to_lowercase().find(&q.to_lowercase()))
        .flatten()
        .filter(|&at| name.is_char_boundary(at) && name.is_char_boundary(at + q.len()));
    match found {
        Some(at) => {
            let runs = vec![
                gpui::TextRun {
                    len: at,
                    ..text_run(theme.text_primary)
                },
                gpui::TextRun {
                    len: q.len(),
                    ..text_run(theme.accent)
                },
                gpui::TextRun {
                    len: name.len() - at - q.len(),
                    ..text_run(theme.text_primary)
                },
            ];
            gpui::StyledText::new(name.to_string())
                .with_runs(runs.into_iter().filter(|r| r.len > 0).collect())
                .into_any_element()
        }
        None => name.to_string().into_any_element(),
    }
}

fn text_run(color: Hsla) -> gpui::TextRun {
    gpui::TextRun {
        len: 0,
        font: gpui::font(".SystemUIFont"),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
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

/// A file's thumbnail at `size`: the host's real rendering (an image's own
/// pixels, or the system's icon for its type) when pushed, else a typed
/// glyph plate in the kind's colour.
fn file_thumb(png: Option<crate::state::Png>, kind: DownloadKind, size: f32, theme: &Theme) -> gpui::AnyElement {
    // The host renders a real thumbnail only for images. For anything else
    // it sends a 32px generic type icon, which is soft at 2x, so the plate
    // draws instead.
    match png.filter(|_| kind == DownloadKind::Image) {
        Some(png) => div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size))
            .child(
                img(png)
                    .size(px(size))
                    .object_fit(gpui::ObjectFit::Contain)
                    .rounded(px(size * 0.16)),
            )
            .into_any_element(),
        None => kind_plate(kind, size, theme).into_any_element(),
    }
}

/// A squircle plate in the kind's hue with its Phosphor glyph: the
/// thumbnail when the host has none, and the vocabulary of the empty states.
fn kind_plate(kind: DownloadKind, size: f32, theme: &Theme) -> gpui::Div {
    let (plate, ink) = kind_colors(kind, theme);
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(size * 0.28))
        .bg(plate)
        .child(crate::icons::space_icon(kind_glyph(kind), px(size * 0.52), ink))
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

/// (plate, ink) for a kind: one OKLCH hue per kind, both colours at the same
/// fraction of their lightness's gamut chroma so every kind reads equally
/// loud. Dark themes get deep plates and light ink; light themes the reverse.
fn kind_colors(kind: DownloadKind, theme: &Theme) -> (Hsla, Hsla) {
    let hue = match kind {
        DownloadKind::Pdf => Some(25.0),
        DownloadKind::Image => Some(165.0),
        DownloadKind::Video => Some(305.0),
        DownloadKind::Audio => Some(350.0),
        DownloadKind::Document => Some(250.0),
        DownloadKind::Archive => Some(75.0),
        DownloadKind::App => Some(215.0),
        DownloadKind::Other => None,
    };
    let dark = theme.appearance.is_dark();
    // Light plates sit lower and richer than the pale paper themes they
    // land on (Linen's frame is near L 0.92), so the hue still reads.
    let (plate_l, plate_s, ink_l, ink_s) = if dark {
        (0.36, 0.55, 0.86, 0.62)
    } else {
        (0.87, 0.62, 0.47, 0.78)
    };
    match hue {
        Some(h) => (
            crate::oklch::constrain(plate_l, plate_s, h).to_hsla(),
            crate::oklch::constrain(ink_l, ink_s, h).to_hsla(),
        ),
        None => (theme.surface_active, theme.text_secondary),
    }
}

/// One Media tile: a photo fills it; video and thumbnail-less files show
/// their typed plate over their name. Hover lifts a name caption over a
/// photo's scrim; the armed tile wears an accent ring.
fn media_tile(
    row: &DownloadRow,
    ix: usize,
    tile: f32,
    armed: bool,
    rise: f32,
    theme: &Theme,
    cx: &mut Context<SidebarView>,
) -> gpui::AnyElement {
    let kind = DownloadKind::of(row);
    let id_open = row.id;
    // A photo fills its tile edge to edge, a contact sheet; anything without
    // a thumbnail shows its plate and always says what it is.
    let photo = row.icon_png.clone().filter(|_| kind == DownloadKind::Image);
    let named = photo.is_none();
    let content: gpui::AnyElement = match photo {
        Some(png) => img(png)
            .size_full()
            .object_fit(gpui::ObjectFit::Cover)
            .rounded(px(12.0))
            .into_any_element(),
        None => div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .px(px(10.0))
            .w_full()
            .child(kind_plate(kind, tile * 0.36, theme))
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_center()
                    .text_size(px(10.5))
                    .text_color(theme.text_secondary)
                    .child(row.filename.clone()),
            )
            .into_any_element(),
    };
    components::chrome_control(
        theme,
        div()
            .id(ElementId::Name(format!("lib-media-{ix}").into()))
            .group("media-tile")
            .relative()
            .top(px(8.0 * (1.0 - rise)))
            .opacity(rise)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(tile))
            .rounded(px(12.0))
            .bg(theme.surface_hover)
            .overflow_hidden()
            .cursor_pointer()
            .hover(|s| s.bg(theme.surface_active))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.bridge.emit(HostEvent::DownloadsOpen { id: id_open });
                    this.close_downloads_panel(cx);
                }),
            ),
        components::activation(cx, move |this, _, cx| {
            this.bridge.emit(HostEvent::DownloadsOpen { id: id_open });
            this.close_downloads_panel(cx);
        }),
    )
    .role(gpui::Role::Button)
    .aria_label(row.filename.clone())
    .child(content)
    // The armed ring sits over the photo, so arming never moves it.
    .when(armed, |t| {
        t.child(
            div()
                .absolute()
                .inset_0()
                .rounded(px(12.0))
                .border_2()
                .border_color(theme.accent),
        )
    })
    .when(!named, |t| t.child(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .rounded_b(px(12.0))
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
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis_middle()
                    .text_size(px(10.5))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(gpui::white())
                    .child(row.filename.clone()),
            ),
    ))
    .into_any_element()
}

/// The empty Downloads section: a small fanned stack of typed file plates
/// rising into place, then two lines that say what this place is for.
fn downloads_empty_state(theme: &Theme, elapsed_ms: f32) -> gpui::AnyElement {
    let cards = [
        (DownloadKind::Image, -26.0, 10.0),
        (DownloadKind::Archive, 26.0, 10.0),
        (DownloadKind::Pdf, 0.0, 0.0),
    ];
    empty_composition(
        theme,
        elapsed_ms,
        cards.iter().enumerate().map(|(i, (kind, dx, dy))| {
            let e = eased_spring_out((elapsed_ms - 60.0 - i as f32 * 70.0) / 420.0);
            let (plate, _) = kind_colors(*kind, theme);
            div()
                .absolute()
                .left(px(36.0 + dx))
                .top(px(14.0 + dy + 18.0 * (1.0 - e)))
                .opacity(e.clamp(0.0, 1.0))
                .rounded(px(16.0))
                .p(px(3.0))
                .bg(plate)
                .shadow(card_shadow())
                .child(kind_plate(*kind, 50.0, theme))
                .into_any_element()
        }),
        "No downloads yet",
        "Anything you save from the web lands here, sorted by day and searchable.",
    )
}

/// The empty Media section: three tilted-feeling frames (offset, not
/// rotated) stacking into a little contact sheet.
fn media_empty_state(theme: &Theme, elapsed_ms: f32) -> gpui::AnyElement {
    let frames = [
        (DownloadKind::Video, -24.0, 12.0),
        (DownloadKind::Image, 24.0, 6.0),
        (DownloadKind::Image, 0.0, 0.0),
    ];
    empty_composition(
        theme,
        elapsed_ms,
        frames.iter().enumerate().map(|(i, (kind, dx, dy))| {
            let e = eased_spring_out((elapsed_ms - 60.0 - i as f32 * 70.0) / 420.0);
            div()
                .absolute()
                .left(px(34.0 + dx))
                .top(px(16.0 + dy + 18.0 * (1.0 - e)))
                .opacity(e.clamp(0.0, 1.0))
                .size(px(54.0))
                .p(px(4.0))
                .rounded(px(10.0))
                .bg(theme.text_primary.opacity(0.92))
                .shadow(card_shadow())
                .child(
                    div()
                        .size_full()
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(kind_colors(*kind, theme).0)
                        .child(crate::icons::space_icon(
                            if *kind == DownloadKind::Video { "film-strip" } else { "image" },
                            px(20.0),
                            kind_colors(*kind, theme).1,
                        )),
                )
                .into_any_element()
        }),
        "No images or video yet",
        "Pictures and clips you download collect here as a contact sheet.",
    )
}

/// Two soft shadows: a tight contact shadow and a wide ambient one.
fn card_shadow() -> Vec<gpui::BoxShadow> {
    vec![
        gpui::BoxShadow {
            color: gpui::black().opacity(0.18),
            offset: gpui::point(px(0.0), px(1.0)),
            blur_radius: px(2.0),
            spread_radius: px(0.0),
            inset: false,
        },
        gpui::BoxShadow {
            color: gpui::black().opacity(0.22),
            offset: gpui::point(px(0.0), px(10.0)),
            blur_radius: px(24.0),
            spread_radius: px(-6.0),
            inset: false,
        },
    ]
}

/// An empty state's frame: a 128×96 stage for the composition, then a title
/// and one line of body, rising a beat after the art.
fn empty_composition(
    theme: &Theme,
    elapsed_ms: f32,
    art: impl Iterator<Item = gpui::AnyElement>,
    title: &'static str,
    body: &'static str,
) -> gpui::AnyElement {
    let words = eased_out_cubic((elapsed_ms - 220.0) / 260.0);
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px(theme.space.md)
        .pb(px(40.0))
        .child(div().relative().w(px(128.0)).h(px(96.0)).children(art))
        .child(
            div()
                .relative()
                .top(px(6.0 * (1.0 - words)))
                .opacity(words)
                .mt(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(190.0))
                        .text_center()
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(theme.text_secondary)
                        .child(body),
                ),
        )
        .into_any_element()
}

/// A search with no results: say what was searched, offer the way back.
fn no_match_state(query: &str, theme: &Theme, cx: &mut Context<SidebarView>) -> gpui::AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .pb(px(40.0))
        .child(
            div()
                .size(px(44.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.surface_hover)
                .child(crate::icons::space_icon("magnifying-glass", px(20.0), theme.text_muted)),
        )
        .child(
            div()
                .max_w(px(190.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.5))
                .text_color(theme.text_secondary)
                .child(format!("Nothing matches “{}”", query.trim())),
        )
        .child(
            div()
                .id("lib-clear-search")
                .px(px(10.0))
                .h(px(26.0))
                .flex()
                .items_center()
                .rounded(theme.radius.full)
                .text_size(px(11.5))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme.accent)
                .cursor_pointer()
                .hover(|s| s.bg(theme.surface_hover))
                .active(|s| s.bg(theme.surface_active))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.downloads_search
                            .update(cx, |search, cx| search.set_value("", window, cx));
                    }),
                )
                .child("Clear search"),
        )
        .into_any_element()
}

/// The download rows the Downloads section shows under the kind chip, in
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
        let age = now.day - self.day;
        if (0..7).contains(&age) {
            let h = match self.hour % 12 {
                0 => 12,
                h => h,
            };
            let meridiem = if self.hour < 12 { "AM" } else { "PM" };
            format!("{h}:{:02} {meridiem}", self.minute)
        } else if self.year == now.year {
            format!("{} {}", MONTHS[self.month as usize % 12].get(..3).unwrap_or(""), self.month_day)
        } else {
            format!(
                "{} {}, {}",
                MONTHS[self.month as usize % 12].get(..3).unwrap_or(""),
                self.month_day,
                self.year
            )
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
mod library_tests {
    use super::*;

    fn row(id: u32, filename: &str, kind: &str) -> DownloadRow {
        DownloadRow {
            filename: filename.into(),
            kind: kind.into(),
            host: String::new(),
            time_unix_sec: 0,
            id,
            icon_png: None,
        }
    }

    /// with a kind chip on, Enter on the first armed row opened
    /// `downloads_list[0]`, a PDF hidden by the filter.
    #[test]
    fn enter_opens_the_armed_row_of_the_filtered_list() {
        let rows = [
            row(1, "a.pdf", "PDF"),
            row(2, "b.png", "Image"),
            row(3, "c.zip", "Zip Archive"),
            row(4, "d.jpg", ""),
        ];
        let images: Vec<DownloadRow> = visible_downloads(&rows, Some(DownloadKind::Image))
            .cloned()
            .collect();
        assert_eq!(armed_download_id(&images, 0), Some(2));
        assert_eq!(armed_download_id(&images, 1), Some(2));
        assert_eq!(armed_download_id(&images, 2), Some(4));
        assert_eq!(armed_download_id(&images, 3), None);
        assert_eq!(visible_downloads(&rows, None).count(), 4);
        assert_eq!(media_rows(&rows).count(), 2);
    }

    #[test]
    fn the_extension_decides_the_kind_before_the_host_label() {
        assert_eq!(DownloadKind::of(&row(1, "form.pdf", "Document")), DownloadKind::Pdf);
        assert_eq!(DownloadKind::of(&row(1, "dia-1.54.2.dmg", "")), DownloadKind::App);
        assert_eq!(DownloadKind::of(&row(1, "clip.MP4", "")), DownloadKind::Video);
        assert_eq!(DownloadKind::of(&row(1, "noext", "Zip Archive")), DownloadKind::Archive);
        assert_eq!(DownloadKind::of(&row(1, "noext", "Download")), DownloadKind::Other);
    }

    #[test]
    fn grid_selection_moves_in_two_dimensions_and_stays_inside() {
        assert_eq!(step_selection(0, 2, 5), 1);
        assert_eq!(step_selection(1, 2, 5), 3);
        assert_eq!(step_selection(5, 2, 5), 5);
        assert_eq!(step_selection(2, -2, 5), 1);
        assert_eq!(step_selection(3, 1, 0), 0);
    }

    #[test]
    fn days_group_by_local_calendar_not_by_elapsed_hours() {
        let now = LocalTime {
            day: 100,
            year: 2026,
            month: 9,
            month_day: 30,
            weekday: 5,
            hour: 9,
            minute: 0,
        };
        let at = |day: i64, month: u32, year: i32| LocalTime {
            day,
            year,
            month,
            ..now
        };
        assert_eq!(DayGroup::of(&at(100, 9, 2026), &now), DayGroup::Today);
        assert_eq!(DayGroup::of(&at(99, 9, 2026), &now), DayGroup::Yesterday);
        assert!(matches!(DayGroup::of(&at(96, 9, 2026), &now), DayGroup::Weekday(_)));
        assert_eq!(DayGroup::of(&at(92, 9, 2026), &now), DayGroup::LastWeek);
        assert_eq!(DayGroup::of(&at(60, 7, 2026), &now).label(&now), "August");
        assert_eq!(DayGroup::of(&at(-200, 2, 2025), &now).label(&now), "March 2025");
    }

    #[test]
    fn list_child_index_counts_the_headers_above_a_row() {
        let now = local_now();
        let mut today = row(1, "a.pdf", "");
        today.time_unix_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let rows = [today.clone(), today.clone(), row(3, "old.pdf", "")];
        assert_eq!(list_child_index(&rows, None, now, 0), 1);
        assert_eq!(list_child_index(&rows, None, now, 1), 2);
        // A new group header precedes the old row.
        assert_eq!(list_child_index(&rows, None, now, 2), 4);
    }
}
