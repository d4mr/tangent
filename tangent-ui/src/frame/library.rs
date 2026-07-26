//! Library and downloads panels — [`SidebarView`] surfaces (E5a), plus the
//! root-side `open_library` delegate (opening the library must displace the
//! HISTORY panel, a sibling entity only the root can reach).
//!
//! The Downloads panel's search state lives on the view
//! (`SidebarView::downloads_panel`); the library open/close state stays in
//! [`WindowState`] because `effective_sidebar_width` (state.rs) reads it —
//! the library panel is `max(sidebar_width, LIBRARY_MIN_WIDTH)` wide, and opening/closing
//! EASES the panel width between the sidebar's width and that target on the
//! same clock as the strip slide, reflowing the island smoothly (the
//! collapse mechanism). A collapsed/auto-hidden sidebar expands from its
//! 8px edge to the full panel width for it.

use super::*;
use crate::host_event::HostEvent;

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
        section: crate::state::LibrarySection,
        cx: &mut Context<Self>,
    ) {
        self.history_panel
            .update(cx, |panel, cx| panel.force_close(cx));
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.open_library(section, cx));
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
    pub(super) fn force_close_library_for_space_draft(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let was_open = {
            let mut state = self.state.borrow_mut();
            state.library.take().is_some()
        };
        self.downloads_panel = None;
        if was_open {
            self.bridge.emit(HostEvent::DownloadsClosed);
            // The state borrow is gone before this host callback can re-enter.
            WindowState::report_content_bounds(&self.state);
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
            .map(|since| {
                let t = (since.elapsed().as_secs_f32() * 1000.0 / 200.0).clamp(0.0, 1.0);
                3.0 * (1.0 - eased_out_cubic(t))
            })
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
                        cx.emit(SidebarEvent::OpenLibrary(
                            crate::state::LibrarySection::Downloads,
                        ));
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
                self.dl_hover_clock.stamp();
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
                if frame.dl_zone_hover.is_live() || frame.dl_sheet_hover.is_live() {
                    if let Some(pos) = frame.last_mouse.get() {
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
        type DownloadSheetEntry = (Option<std::sync::Arc<Vec<u8>>>, String, String, Option<u32>);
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
        let elapsed = self
            .dl_hover_clock
            .started()
            .map(|since| since.elapsed().as_secs_f32() * 1000.0)
            .unwrap_or(400.0);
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
                                let thumb: gpui::AnyElement = match png {
                                    Some(png) => {
                                        let image = self.cached_image(png);
                                        img(image)
                                            .size(px(34.0))
                                            .rounded(theme.radius.sm)
                                            .into_any_element()
                                    }
                                    None => div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(34.0))
                                        .rounded(theme.radius.sm)
                                        .bg(theme.surface_hover)
                                        .child(crate::icons::icon(
                                            crate::icons::DOWNLOAD,
                                            px(15.0),
                                            theme.text_secondary,
                                        ))
                                        .into_any_element(),
                                };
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
    /// Downloads section seeds its search state and grabs keys — the host
    /// runs the initial enumeration on downloads_opened. Reached through the
    /// `BrowserFrame::open_library` delegate above (which displaces the
    /// history panel first — the old silent `history_panel = None` clear
    /// moved there).
    pub(super) fn open_library(
        &mut self,
        section: crate::state::LibrarySection,
        cx: &mut Context<Self>,
    ) {
        {
            let mut s = self.state.borrow_mut();
            s.boost_editor = None;
            // The width ease's starting point is whatever the panel column
            // measures RIGHT NOW — the plain sidebar width normally, 8 for a
            // collapsed/auto-hidden sidebar, or a mid-flight value on a
            // reopen during the close slide — so the width never snaps.
            let from_width = f32::from(s.effective_sidebar_width());
            s.library = Some(crate::state::LibraryState {
                section,
                opened_at: std::time::Instant::now(),
                closing: None,
                from_width,
            });
        }
        self.downloads_panel = Some(crate::state::DownloadsPanel {
            input: String::new(),
            cursor: 0,
            select_all: false,
            selection: 0,
            opened_at: std::time::Instant::now(),
            kind_filter: 0,
            filter_open: false,
        });
        self.blink_on = true;
        // First frame of the width ease (≈ from_width); the root render
        // re-reports every frame while the open/close slide runs, so the
        // island reflow tracks the eased width continuously.
        WindowState::report_content_bounds(&self.state);
        self.bridge.emit(HostEvent::DownloadsOpened);
        cx.notify();
    }

    /// Switch the open Library to another section (nav-rail click).
    pub(super) fn set_library_section(
        &mut self,
        section: crate::state::LibrarySection,
        cx: &mut Context<Self>,
    ) {
        {
            let mut s = self.state.borrow_mut();
            if let Some(lib) = s.library.as_mut() {
                lib.section = section;
            }
        }
        // Fresh search per section visit (only Downloads consumes it).
        if let Some(p) = self.downloads_panel.as_mut() {
            p.input.clear();
            p.cursor = 0;
            p.selection = 0;
        }
        if section == crate::state::LibrarySection::Downloads {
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
            if let Some(lib) = s.library.as_mut() {
                if lib.closing.is_none() {
                    lib.closing = Some(std::time::Instant::now());
                }
            }
        }
        self.downloads_panel = None;
        self.bridge.emit(HostEvent::DownloadsClosed);
        cx.notify();
    }

    /// Keystrokes while the Downloads panel is open: edit the search field
    /// (emit downloads_query on change), ↑↓ arm a row, ↵ opens it, ⎋ closes.
    pub(super) fn handle_downloads_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        let mut query_changed = false;
        match keystroke.key.as_str() {
            "escape" => {
                self.close_downloads_panel(cx);
                return;
            }
            "down" => {
                let n = self.state.borrow().downloads_list.len();
                if let Some(p) = self.downloads_panel.as_mut() {
                    p.selection = (p.selection + 1).min(n);
                }
            }
            "up" => {
                if let Some(p) = self.downloads_panel.as_mut() {
                    p.selection = p.selection.saturating_sub(1);
                }
            }
            "enter" | "return" => {
                let target = self.downloads_panel.as_ref().and_then(|p| {
                    let sel = if p.selection == 0 { 1 } else { p.selection };
                    self.state
                        .borrow()
                        .downloads_list
                        .get(sel - 1)
                        .map(|row| row.id)
                });
                if let Some(id) = target {
                    self.bridge.emit(HostEvent::DownloadsOpen { id });
                    self.close_downloads_panel(cx);
                    return;
                }
            }
            "backspace" => {
                if let Some(p) = self.downloads_panel.as_mut() {
                    p.input.pop();
                    p.cursor = p.input.len();
                    p.selection = 0;
                    query_changed = true;
                }
            }
            _ => {
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    if let Some(p) = self.downloads_panel.as_mut() {
                        p.input.push_str(key_char);
                        p.cursor = p.input.len();
                        p.selection = 0;
                        query_changed = true;
                    }
                }
            }
        }
        if query_changed {
            let text = self
                .downloads_panel
                .as_ref()
                .map(|p| p.input.clone())
                .unwrap_or_default();
            self.bridge.emit(HostEvent::DownloadsQuery { query: text });
        }
        cx.notify();
    }

    /// The Library: opened from the
    /// bottom-left chip, it replaces the sidebar — the tab strip slides right
    /// to reveal it. Left icon nav (Media / Downloads / Spaces / Boosts,
    /// labels under icons), content per section, and a ← back button
    /// bottom-left that slides the strip home.
    pub(super) fn render_library(
        &self,
        lib: &crate::state::LibraryState,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        use crate::state::LibrarySection as S;
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let section = lib.section;
        let panel = self.downloads_panel.clone();

        // ---- left icon nav ------------------------------------------------
        // Icon-over-caption rhythm mirrors `components::menu_action_tile`
        // (the house shape for this pattern): 15px glyph over a
        // `section_header` caption with a `space.xs` gap, on a
        // `MENU_TILE_H` plate.
        let nav_item = |label: &'static str,
                        glyph: &'static str,
                        target: S,
                        current: S,
                        theme: &Theme,
                        cx: &mut Context<Self>| {
            let selected = target == current;
            div()
                .id(ElementId::Name(format!("lib-nav-{label}").into()))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme.space.xs)
                .w(px(56.0))
                .h(px(components::MENU_TILE_H))
                .rounded(theme.radius.md)
                .cursor_pointer()
                .when(selected, |el| el.bg(theme.surface_active))
                .when(!selected, |el| el.hover(|s| s.bg(theme.surface_hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.set_library_section(target, cx);
                    }),
                )
                .child(crate::icons::icon(
                    glyph,
                    px(15.0),
                    if selected {
                        theme.accent
                    } else {
                        theme.text_muted
                    },
                ))
                .child(
                    div()
                        .text_size(theme.text.section_header)
                        .text_color(if selected {
                            theme.text_primary
                        } else {
                            theme.text_muted
                        })
                        .child(label),
                )
        };
        let nav = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme.space.xs)
            .pt(theme.space.md)
            .px(theme.space.sm)
            .child(nav_item(
                "Media",
                crate::icons::EXTERNAL,
                S::Media,
                section,
                theme,
                cx,
            ))
            .child(nav_item(
                "Downloads",
                crate::icons::DOWNLOAD,
                S::Downloads,
                section,
                theme,
                cx,
            ))
            .child(nav_item(
                "Spaces",
                crate::icons::PANEL_LEFT,
                S::Spaces,
                section,
                theme,
                cx,
            ))
            .child(nav_item(
                "Boosts",
                crate::icons::SLIDERS,
                S::Boosts,
                section,
                theme,
                cx,
            ));

        // ---- section content ---------------------------------------------
        let content: gpui::AnyElement = match section {
            S::Downloads => self.render_library_downloads(panel.as_ref(), cx),
            S::Spaces => self.render_library_spaces(cx),
            S::Boosts => self.render_library_boosts(cx),
            S::Media => self.render_library_media(cx),
        };

        // ---- frame --------------------------------------------------------
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            // Clear the traffic lights.
            .pt(px(38.0))
            .child(
                div().flex_1().flex().overflow_hidden().child(nav).child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .pl(theme.space.sm)
                        .pr(theme.space.md)
                        .child(content),
                ),
            )
            // Bottom bar: ← back home (the strip slides back over).
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(36.0))
                    .px(theme.space.md)
                    .child(
                        div()
                            .id("library-back")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(28.0))
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.close_downloads_panel(cx)),
                            )
                            .child(crate::icons::icon(
                                crate::icons::CHEVRON_LEFT,
                                px(16.0),
                                theme.text_secondary,
                            )),
                    ),
            )
            .into_any_element()
    }

    /// Library · Downloads: search pill + Filter chip + age-grouped two-line
    /// rows (filename / "kind from host"), hover ✕ remove, click opens.
    pub(super) fn render_library_downloads(
        &self,
        panel: Option<&crate::state::DownloadsPanel>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let downloads = self.state.borrow().downloads_list.clone();
        let input = panel.map(|p| p.input.clone()).unwrap_or_default();
        let selection = panel.map(|p| p.selection).unwrap_or(0);
        let caret_on = self.blink_on;
        let now_unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let search_row =
            div()
                .flex()
                .items_center()
                .gap(theme.space.sm)
                .h(px(44.0))
                .child(
                    // min_w(0) + overflow_hidden: the pill yields to the
                    // Filter chip at narrow widths and its text truncates
                    // instead of painting past the rounded edge.
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(theme.metrics.sidebar_row_height)
                        .px(theme.space.md)
                        .rounded(theme.radius.full)
                        .bg(theme.input_bg)
                        .overflow_hidden()
                        .child(crate::icons::icon(
                            crate::icons::SEARCH,
                            px(13.0),
                            theme.text_muted,
                        ))
                        .child(if input.is_empty() {
                            div()
                                .min_w(px(0.0))
                                .flex()
                                .items_center()
                                .text_size(theme.text.sidebar_row)
                                .text_color(theme.text_muted)
                                .child(
                                    div().flex_none().w(px(2.0)).h(px(13.0)).rounded(px(1.0)).bg(
                                        if caret_on {
                                            theme.text_primary
                                        } else {
                                            theme.text_primary.alpha(0.0)
                                        },
                                    ),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child("Search Downloads…"),
                                )
                        } else {
                            div()
                                .min_w(px(0.0))
                                .flex()
                                .items_center()
                                .text_size(theme.text.sidebar_row)
                                .text_color(theme.text_primary)
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(input.clone()),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .w(px(2.0))
                                        .h(px(13.0))
                                        .ml(px(1.0))
                                        .rounded(px(1.0))
                                        .bg(if caret_on {
                                            theme.text_primary
                                        } else {
                                            theme.text_primary.alpha(0.0)
                                        }),
                                )
                        }),
                )
                // Filter chip: click opens a kind menu; an active filter tints
                // the chip and shows its name.
                .child({
                    let kind_filter = panel.map(|p| p.kind_filter).unwrap_or(0);
                    let filter_open = panel.map(|p| p.filter_open).unwrap_or(false);
                    let label = kind_filter_label(kind_filter);
                    let active = kind_filter != 0;
                    let mut chip = div()
                        .id("lib-filter")
                        .relative()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(theme.metrics.sidebar_row_height)
                        .px(theme.space.md)
                        .rounded(theme.radius.full)
                        .cursor_pointer()
                        .whitespace_nowrap()
                        .text_size(theme.text.sidebar_row)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if let Some(p) = this.downloads_panel.as_mut() {
                                    p.filter_open = !p.filter_open;
                                }
                                cx.notify();
                            }),
                        )
                        .child(crate::icons::icon(
                            crate::icons::SLIDERS,
                            px(12.0),
                            if active {
                                theme.on_accent
                            } else {
                                theme.text_secondary
                            },
                        ))
                        .child(label.to_string());
                    if active {
                        chip = chip.bg(theme.accent).text_color(theme.on_accent);
                    } else {
                        chip = chip.bg(theme.input_bg).text_color(theme.text_secondary);
                    }
                    if filter_open {
                        chip = chip.child(
                            components::menu_surface(theme)
                                .absolute()
                                .top(px(34.0))
                                .right_0()
                                .w(px(130.0))
                                .flex()
                                .flex_col()
                                .p(theme.space.xs)
                                .children((0u8..=5).map(|k| {
                                    let selected = k == kind_filter;
                                    div()
                                        .id(ElementId::Name(format!("lib-filter-{k}").into()))
                                        .flex()
                                        .items_center()
                                        .h(px(components::MENU_ROW_HEIGHT))
                                        .px(theme.space.md)
                                        .rounded(theme.radius.sm)
                                        .text_size(px(components::MENU_ROW_TEXT))
                                        .cursor_pointer()
                                        .text_color(if selected {
                                            theme.text_primary
                                        } else {
                                            theme.text_secondary
                                        })
                                        .when(selected, |el| el.bg(theme.surface_active))
                                        .when(!selected, |el| {
                                            el.hover(|s| s.bg(theme.surface_hover))
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if let Some(p) = this.downloads_panel.as_mut() {
                                                    p.kind_filter = k;
                                                    p.filter_open = false;
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(kind_filter_label(k))
                                })),
                        );
                    }
                    chip
                });

        // Age-grouped rows.
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut last_bucket: i64 = -999;
        let kind_filter = panel.map(|p| p.kind_filter).unwrap_or(0);
        for (ix, row_data) in downloads.iter().enumerate() {
            if !kind_matches_filter(&row_data.kind, kind_filter) {
                continue;
            }
            let age = (now_unix - row_data.time_unix_sec).max(0);
            let (bucket, label) = match age {
                a if a < 86_400 => (0, "Today".to_string()),
                a if a < 2 * 86_400 => (1, "Yesterday".to_string()),
                a if a < 7 * 86_400 => (2, "This week".to_string()),
                a if a < 30 * 86_400 => (3, "This month".to_string()),
                a => {
                    let months = a / (30 * 86_400);
                    (3 + months, format!("{months} months ago"))
                }
            };
            if bucket != last_bucket {
                last_bucket = bucket;
                rows.push(
                    div()
                        .pt(theme.space.sm)
                        .pb(theme.space.xs)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(label)
                        .into_any_element(),
                );
            }
            let armed = selection == ix + 1;
            let id_open = row_data.id;
            let id_remove = row_data.id;
            let subtitle = if row_data.host.is_empty() {
                row_data.kind.clone()
            } else {
                format!("{} from {}", row_data.kind, row_data.host)
            };
            let mono = row_data
                .kind
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            let mut row = div()
                .id(ElementId::Name(format!("lib-dl-{ix}").into()))
                .group("dl-row")
                .flex()
                .items_center()
                .h(px(46.0))
                .px(px(6.0))
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(theme.text.sidebar_row)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        // A stray click under the open filter menu dismisses
                        // the menu; it must not open a file.
                        if let Some(p) = this.downloads_panel.as_mut() {
                            if p.filter_open {
                                p.filter_open = false;
                                cx.notify();
                                return;
                            }
                        }
                        this.bridge.emit(HostEvent::DownloadsOpen { id: id_open });
                        this.close_downloads_panel(cx);
                    }),
                )
                .child({
                    // Real file-type icon (NSWorkspace render) when the host
                    // pushed one; kind monogram otherwise.
                    let slot = div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(28.0))
                        .mr(theme.space.md);
                    if let Some(png) = &row_data.icon_png {
                        let image = self.cached_image(png);
                        slot.child(img(image).size(px(26.0)))
                    } else {
                        slot.rounded(theme.radius.sm)
                            .bg(theme.surface_hover)
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(mono)
                    }
                })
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
                                .text_color(theme.text_primary)
                                .child(row_data.filename.clone()),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(theme.space.sm)
                        .flex()
                        .items_center()
                        .invisible()
                        .group_hover("dl-row", |s| s.visible())
                        .child(
                            div()
                                .id("lib-dl-del")
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.sm)
                                .hover(|s| s.bg(theme.surface_hover))
                                .child(crate::icons::icon(
                                    crate::icons::X,
                                    px(13.0),
                                    theme.text_muted,
                                ))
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
                );
            if armed {
                row = row.bg(theme.surface_active);
            } else {
                row = row.hover(|s| s.bg(theme.surface_hover));
            }
            rows.push(row.into_any_element());
        }

        let empty = downloads.is_empty();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(search_row)
            .when(empty, |c| {
                c.child(library_empty_state(
                    theme,
                    if input.is_empty() {
                        "Files you download will appear here"
                    } else {
                        "No matching downloads"
                    },
                ))
            })
            .children(rows)
            .into_any_element()
    }

    /// Library · Media: a thumbnail grid of downloaded images and video —
    /// the host renders real 96px thumbnails for image files into icon_png.
    /// Click opens the file. (v2 grows into page-media capture.)
    pub(super) fn render_library_media(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let media: Vec<crate::state::DownloadRow> = self
            .state
            .borrow()
            .downloads_list
            .iter()
            .filter(|row| {
                let k = row.kind.to_ascii_lowercase();
                kind_matches_filter(&row.kind, 1)
                    || k == "video"
                    || ["mp4", "mov", "mkv", "webm"].contains(&k.as_str())
            })
            .cloned()
            .collect();
        if media.is_empty() {
            return library_empty_state(theme, "Images and video you download will appear here");
        }
        div()
            .flex_1()
            .flex()
            .flex_wrap()
            .content_start()
            .gap(theme.space.sm)
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(media.iter().enumerate().map(|(ix, row)| {
                let id_open = row.id;
                let tile = div()
                    .id(ElementId::Name(format!("lib-media-{ix}").into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(72.0))
                    .rounded(theme.radius.md)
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
                    );
                if let Some(png) = &row.icon_png {
                    let image = self.cached_image(png);
                    tile.child(img(image).size(px(72.0)).rounded(theme.radius.md))
                } else {
                    tile.child(crate::icons::icon(
                        crate::icons::DOWNLOAD,
                        px(20.0),
                        theme.text_muted,
                    ))
                }
            }))
            .into_any_element()
    }

    /// Library · Boosts: one row per boosted site — origin + css preview,
    /// CHECK toggle (boost_toggled) and hover ✕ (boost_deleted).
    pub(super) fn render_library_boosts(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let boosts = self.state.borrow().boosts_list.clone();
        if boosts.is_empty() {
            return library_empty_state(theme, "Sites you Boost will appear here");
        }
        div()
            .flex_1()
            .flex()
            .flex_col()
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(boosts.iter().enumerate().map(|(ix, boost)| {
                let origin_toggle = boost.origin.clone();
                let origin_delete = boost.origin.clone();
                let enabled = boost.enabled;
                div()
                    .id(ElementId::Name(format!("lib-boost-{ix}").into()))
                    .group("boost-row")
                    .flex()
                    .items_center()
                    .h(px(46.0))
                    .px(px(6.0))
                    .rounded(theme.radius.sm)
                    .text_size(theme.text.sidebar_row)
                    .hover(|s| s.bg(theme.surface_hover))
                    // Toggle: the row's leading control, boost-editor grammar.
                    .child(
                        div()
                            .id(ElementId::Name(format!("lib-boost-tgl-{ix}").into()))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(18.0))
                            .mr(theme.space.md)
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .child(crate::icons::icon(
                                crate::icons::CHECK,
                                px(13.0),
                                if enabled {
                                    theme.accent
                                } else {
                                    theme.text_muted
                                },
                            ))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.bridge.emit(HostEvent::BoostToggled {
                                        origin: origin_toggle.clone(),
                                        enabled: !enabled,
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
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
                                    .text_color(if enabled {
                                        theme.text_primary
                                    } else {
                                        theme.text_muted
                                    })
                                    .child(boost.origin.clone()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(theme.text.section_header)
                                    .text_color(theme.text_muted)
                                    .child(boost.css_preview.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .ml(theme.space.sm)
                            .flex()
                            .items_center()
                            .invisible()
                            .group_hover("boost-row", |s| s.visible())
                            .child(
                                div()
                                    .id(ElementId::Name(format!("lib-boost-del-{ix}").into()))
                                    .size(px(18.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(theme.radius.sm)
                                    .cursor_pointer()
                                    .hover(|s| s.bg(theme.surface_hover))
                                    .child(crate::icons::icon(
                                        crate::icons::X,
                                        px(13.0),
                                        theme.text_muted,
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.bridge.emit(HostEvent::BoostDeleted {
                                                origin: origin_delete.clone(),
                                            });
                                            cx.notify();
                                        }),
                                    ),
                            ),
                    )
            }))
            .into_any_element()
    }

    /// Library · Spaces: one row per space (icon + name); click switches and
    /// closes the library.
    pub(super) fn render_library_spaces(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme.borrow().clone();
        let theme = &theme;
        let spaces = BROWSER.with(|browser| browser.borrow().spaces.clone());
        div()
            .flex_1()
            .flex()
            .flex_col()
            .pt(theme.space.sm)
            .overflow_hidden()
            .children(spaces.iter().map(|space| {
                let space_uuid = space.id;
                let icon = if space.icon.trim().is_empty() {
                    "\u{1FA90}".to_string()
                } else {
                    space.icon.clone()
                };
                div()
                    .id(ElementId::Name(format!("lib-space-{}", space.id).into()))
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
                    .h(theme.metrics.sidebar_row_height)
                    .px(px(6.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .text_size(theme.text.sidebar_row)
                    .text_color(theme.text_secondary)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.emit(SidebarEvent::RequestSpaceSwitch {
                                space_id: space_uuid,
                                source: space_ftux::SpaceSwitchSource::Library,
                            });
                            this.close_downloads_panel(cx);
                        }),
                    )
                    .child(crate::space_icon::render(
                        &icon,
                        px(15.0),
                        theme.text_secondary,
                    ))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(space.name.clone()),
                    )
            }))
            .into_any_element()
    }
}

/// A library section's centered empty state: muted ink at the house menu
/// text size ([`components::MENU_ROW_TEXT`], 13px), center-aligned and
/// wrapping INSIDE the panel width — never clipped at its edge.
fn library_empty_state(theme: &Theme, message: &'static str) -> gpui::AnyElement {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .px(theme.space.lg)
        .child(
            div()
                .w_full()
                .text_center()
                .text_size(px(components::MENU_ROW_TEXT))
                .text_color(theme.text_muted)
                .child(message),
        )
        .into_any_element()
}

/// Filter-chip labels for the Library's kind buckets.
fn kind_filter_label(k: u8) -> &'static str {
    match k {
        1 => "Images",
        2 => "Documents",
        3 => "Archives",
        4 => "Media",
        5 => "Other",
        _ => "Filter",
    }
}

/// Bucket membership for the Library's kind filter. Kind strings come from
/// the host's DownloadKindLabel (mime-derived labels with an uppercased
/// extension fallback), so match generously.
fn kind_matches_filter(kind: &str, filter: u8) -> bool {
    let k = kind.to_ascii_lowercase();
    match filter {
        0 => true,
        1 => {
            k == "image"
                || ["png", "jpg", "jpeg", "gif", "webp", "heic", "svg"].contains(&k.as_str())
        }
        2 => {
            k == "pdf"
                || k == "text"
                || [
                    "doc", "docx", "pages", "txt", "md", "csv", "xls", "xlsx", "key", "ppt", "pptx",
                ]
                .contains(&k.as_str())
        }
        3 => {
            k == "zip archive"
                || k == "disk image"
                || ["zip", "dmg", "rar", "7z", "gz", "tar", "xz"].contains(&k.as_str())
        }
        4 => {
            k == "audio"
                || k == "video"
                || ["mp3", "mp4", "mov", "mkv", "wav", "flac", "m4a", "webm"].contains(&k.as_str())
        }
        _ => {
            // Other = none of the above buckets.
            !(kind_matches_filter(kind, 1)
                || kind_matches_filter(kind, 2)
                || kind_matches_filter(kind, 3)
                || kind_matches_filter(kind, 4))
        }
    }
}
