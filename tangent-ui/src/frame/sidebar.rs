//! The sidebar's state: [`SidebarState`] (what the drawn sidebar projects and
//! the row, library and rename paths it presses), plus the root-owned machinery
//! (Cmd+S collapse and the resize drag) that stays on [`BrowserFrame`] because
//! it moves the window-level layout.

use super::*;
use crate::host_event::HostEvent;

pub(crate) const MEDIA_CHIP_HEIGHT: f32 = 42.0;

/// The inline rename field's name.
pub(crate) const RENAME_LABEL: &str = "Rename";

/// What the Secant rename field asks of the rename.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RenamePress {
    /// The field's text is now this.
    Edit(String),
    /// Enter: the rename commits with the text.
    Commit,
    /// Escape: it closes unchanged.
    Cancel,
}

/// The sidebar: favorites grid, space header + saved rows, reading list, the
/// Today tab list, the spaces rail with the downloads control, the library
/// beneath, and the downloads hover sheet.
pub(super) struct SidebarState {
    /// Shared per-window state — read for tabs/saved/spaces/downloads and the
    /// host-seeded rename buffers; written for the Library open/close state
    /// (which drives `effective_sidebar_width`). Never the root entity
    /// handle: the root may update this view, never the reverse.
    pub(super) state: Rc<RefCell<WindowState>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    pub(super) bridge: HostBridge,
    /// Reading List section collapsed (per-session, default expanded).
    pub(super) rl_collapsed: bool,
    /// Reading List overflow expanded past the 6-row cap (per-session).
    pub(super) rl_show_all: bool,
    /// The open Downloads library panel's search state. Nothing host-side
    /// writes it and only this view reads it.
    pub(super) downloads_panel: Option<crate::state::DownloadsPanel>,
    /// Root-written mirrors, refreshed (dedup) every root render: the active
    /// space's brightened seed accent (split-pair rail — the accent math
    /// lives on the root, `BrowserFrame::active_space_accent` in
    /// theme_picker.rs) and the palette's mode (New Tab button active state —
    /// the palette is a sibling entity only the root can read).
    space_accent: Option<crate::ui_types::Hsla>,
    palette_mode: PaletteMode,
    /// The root-owned continuous space-swipe machine's shared cell (
    /// frame/swipe.rs). This view only READS it — `anchor` +
    /// `display_progress()` — to render the sliding two-column sheet and the
    /// rail's activity blend; the machine (begin/move/release/settle/commit)
    /// stays on the root. `None` = no gesture live (steady state renders
    /// exactly one column at offset 0). `pub(super)` for the rail's activity
    /// blend (spaces.rs).
    pub(super) swipe_ui: swipe::SwipeUi,
    /// Counts each fresh Library search (an opening, a section switch).
    pub(super) lib_search_fresh: u64,
    /// The inline rename's text, as the Secant field last reported it. The
    /// host seeds [`WindowState::rename`]; this takes the seed once.
    rename_text: String,
    /// The rename last loaded into `rename_text`.
    rename_loaded: Option<crate::state::Rename>,
    /// Draft-only profile dropdown; selecting a row edits the root-owned
    /// command buffer and never touches a catalog projection.
    pub(super) draft_profile_menu: crate::frame::anim::Presence,
    /// Counts the resets of the scroll region: a chrome with its own scroll
    /// offset starts again from the top on each.
    scroll_visit: u64,
    /// The space the scroll offset currently belongs to; a space switch
    /// resets the region to the top (matching the neighbor-column preview a
    /// swipe showed).
    scroll_space: Option<uuid::Uuid>,
    /// Paint-derived scroll facts: (content exists above the viewport,
    /// content exists below), written by the scroll region's paint probe from
    /// the handle's offset/extent — layout-accurate, no polling. Render reads
    /// this to drive the two hairline indicators; the probe requests one
    /// animation frame when the pair changes so the flip is picked up even
    /// when nothing else notifies.
    hairline_targets: Rc<std::cell::Cell<(bool, bool)>>,
    /// Hairline fade state (target visibility + flip Instant): a hairline
    /// eases its opacity toward its target over ~120ms — top under the space
    /// header, bottom above the spaces rail.
    hairline_top: (bool, std::time::Instant),
    hairline_bottom: (bool, std::time::Instant),
    /// The OUTGOING space of a live discrete space-switch slide (rail click /
    /// keyboard switch — any non-swipe switch the host confirmed by arming
    /// `WindowState::space_slide`). Captured from `scroll_space` (the last
    /// rendered space) the frame the active id changes; cleared when the root
    /// drains the slide. Presentation only — the sheet replays the swipe's
    /// two-column slide between this space's column and the new active one.
    slide_from: Option<uuid::Uuid>,
    /// The neighbouring spaces' lists that stand beside this one while
    /// fingers rest on the pad: a swipe then moves a list that is built.
    /// Written by the swipe machine alone (`BrowserFrame::stand_ahead`).
    pub(super) ahead: Option<Ahead>,
}

/// Which neighbours' lists stand ready for a swipe.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ahead {
    /// Where the fingers have moved so far: 1 to the next space, -1 to the
    /// one before, 0 not yet known.
    pub(super) side: f32,
    /// How many stand there. Each frame builds one at most.
    pub(super) columns: usize,
}

impl BrowserFrame {
    pub(super) fn animate_sidebar_width(&mut self, from: f32, to: f32) {
        if (from - to).abs() < 0.5 || super::anim::reduce_motion() {
            self.state.borrow_mut().sidebar_transition_width = None;
            self.sidebar_width_ease = None;
            self.sidebar_clock.finish();
            WindowState::report_viewport_geometry(&self.state);
            return;
        }
        self.state.borrow_mut().sidebar_transition_width = Some(px(from));
        WindowState::report_viewport_geometry(&self.state);
        self.sidebar_width_ease = Some((from, to));
        self.sidebar_clock.start();
    }

    pub(super) fn toggle_sidebar_animated(&mut self) {
        let (persist_autohide, from, to) = {
            let mut state = self.state.borrow_mut();
            let from = f32::from(state.effective_sidebar_width());
            if state.sidebar_collapsed {
                state.sidebar_collapsed = false;
                let to = if state.sidebar_autohide && !state.sidebar_peek {
                    crate::state::COLLAPSED_SIDEBAR_EDGE
                } else {
                    f32::from(state.sidebar_width)
                };
                (None, from, to)
            } else if state.sidebar_autohide {
                if state.sidebar_peek {
                    // Currently peeked open in Auto-Hide: retract back into Auto-Hide.
                    state.sidebar_peek = false;
                    (None, from, crate::state::COLLAPSED_SIDEBAR_EDGE)
                } else {
                    // Hidden in Auto-Hide: ⌘S / Show Sidebar pins the sidebar back open.
                    state.sidebar_autohide = false;
                    (Some(false), from, f32::from(state.sidebar_width))
                }
            } else {
                state.sidebar_collapsed = true;
                // Collapsed reserves the 8px frame edge (symmetric island
                // insets) — the collapsed value of effective_sidebar_width.
                (None, from, crate::state::COLLAPSED_SIDEBAR_EDGE)
            }
        };
        if let Some(enabled) = persist_autohide {
            crate::state::persist_sidebar_autohide(enabled);
        }
        self.animate_sidebar_width(from, to);
    }

    pub(super) fn toggle_sidebar_autohide_animated(&mut self) {
        let (enabled, from, to) = {
            let mut state = self.state.borrow_mut();
            let from = f32::from(state.effective_sidebar_width());
            state.sidebar_autohide = !state.sidebar_autohide;
            if state.sidebar_autohide {
                state.sidebar_peek = false;
            }
            let to = if state.sidebar_collapsed || (state.sidebar_autohide && !state.sidebar_peek) {
                crate::state::COLLAPSED_SIDEBAR_EDGE
            } else {
                f32::from(state.sidebar_width)
            };
            (state.sidebar_autohide, from, to)
        };
        crate::state::persist_sidebar_autohide(enabled);
        self.animate_sidebar_width(from, to);
    }

    /// One frame of the Cmd+S collapse ease. Returns whether it is still
    /// moving.
    pub(super) fn advance_sidebar_width(&mut self) -> bool {
        let Some((from, to)) = self.sidebar_width_ease else {
            return false;
        };
        let t = self.sidebar_clock.progress(super::anim::LAYOUT_MS);
        let width = from + (to - from) * eased_out_cubic(t);
        self.state.borrow_mut().sidebar_transition_width = (t < 1.0).then_some(px(width.max(0.0)));
        if t >= 1.0 {
            self.sidebar_width_ease = None;
            self.sidebar_clock.finish();
        }
        t < 1.0
    }

    /// A press at window `x` on the sidebar's edge starts its drag, from the
    /// edge shown: the handle is wider than the edge, and the edge must not
    /// jump to the pointer.
    pub(super) fn begin_sidebar_resize(&mut self, x: f32) {
        {
            let mut state = self.state.borrow_mut();
            if state.sidebar_resizing {
                return;
            }
            state.sidebar_grab = x - f32::from(state.effective_sidebar_width());
            state.sidebar_resizing = true;
        }
        // Tell the host: it lifts the content-bounds filter so drag moves that
        // travel over the web-content region still reach the chrome.
        self.emit(HostEvent::SidebarResizeStarted);
    }

    pub(super) fn update_sidebar_resize(&mut self, x: crate::ui_types::Pixels) {
        let x: f32 = x.into();
        // Whole logical pixels, by rule: the island's left edge is
        // `sidebar_width + EDGE_PADDING` for the overlay's strip (painted at
        // the exact value) AND for the reported page rect (`content_hole_rect`
        // floors it). A fractional width from a sub-pixel mouse position would
        // put the strip up to a pixel RIGHT of the page's edge at rest; an
        // integer width makes the two one edge.
        let changed = {
            let mut state = self.state.borrow_mut();
            let width = px((x - state.sidebar_grab).round().clamp(160.0, 420.0));
            if !state.sidebar_resizing || state.sidebar_width == width {
                false
            } else {
                state.sidebar_width = width;
                true
            }
        };
        if changed {
            // borrow_mut dropped above; the bounds callback re-enters the
            // host (relayout), which must not observe a live mutable borrow.
            WindowState::report_viewport_geometry(&self.state);
        }
    }

    pub(super) fn end_sidebar_resize(&mut self) {
        let width = {
            let mut state = self.state.borrow_mut();
            if !state.sidebar_resizing {
                return;
            }
            state.sidebar_resizing = false;
            state.sidebar_width.into()
        };
        self.emit(HostEvent::SidebarResizeEnded { width });
        WindowState::report_viewport_geometry(&self.state);
    }
}

/// A space on its way out: it, its direction, and how far it has got.
type PassingSpace = (crate::state::Space, f32, f32);

impl SidebarState {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        bridge: HostBridge,
        swipe_ui: swipe::SwipeUi,
    ) -> Self {
        SidebarState {
            state,
            bridge,
            rl_collapsed: false,
            rl_show_all: false,
            downloads_panel: None,
            space_accent: None,
            palette_mode: PaletteMode::Closed,
            swipe_ui,
            lib_search_fresh: 0,
            rename_text: String::new(),
            rename_loaded: None,
            draft_profile_menu: crate::frame::anim::Presence::default(),
            scroll_visit: 0,
            scroll_space: None,
            hairline_targets: Rc::new(std::cell::Cell::new((false, false))),
            hairline_top: (false, std::time::Instant::now()),
            hairline_bottom: (false, std::time::Instant::now()),
            slide_from: None,
            ahead: None,
        }
    }

    /// Sidebar-scoped transient surfaces that must outrank the window-drag
    /// zones (frame/drag_regions.rs): while any is up, the root pushes the
    /// zones empty so a host-claimed rect can never steal its clicks.
    ///
    /// INVARIANT: every term of this predicate — like every term of the root's
    /// `zones_enabled` expression — must be either derived from live
    /// layout/state-machine facts (an open panel the user explicitly closes, a
    /// latch with a dismiss backdrop) or a `Transient` read through
    /// `is_live()`/`get()`. A bare stored `bool`/`Option` whose clear rides an
    /// event that can be skipped could stay `Some` and push every window-drag
    /// zone empty for the rest of the session.
    pub(super) fn drag_zone_suppressed(&self) -> bool {
        // `downloads_panel` is an explicit open/close state machine (user
        // click to open, Esc/close to drain).
        self.downloads_panel.is_some()
    }

    /// Whether the Downloads library panel is open (the root's on_key_down
    /// routes keys here while it is).
    pub(super) fn downloads_panel_open(&self) -> bool {
        self.downloads_panel.is_some()
    }

    /// Root-written display mirrors (dedups, so the root may write
    /// unconditionally every render).
    pub(super) fn set_root_mirrors(
        &mut self,
        accent: Option<crate::ui_types::Hsla>,
        palette_mode: PaletteMode,
    ) {
        if self.space_accent != accent || self.palette_mode != palette_mode {
            self.space_accent = accent;
            self.palette_mode = palette_mode;
        }
    }

    /// Follow the window's active space: the slide's outgoing column, and
    /// the scroll region back at the top.
    fn follow_active_space(
        &mut self,
        active_space_id: Option<uuid::Uuid>,
        space_slide: Option<crate::state::SpaceSlide>,
    ) {
        // A space switch resets the scroll region to the top — matching the
        // from-the-top preview a swipe's neighbor column showed — and settles
        // the hairline fades instantly (the next paint probe re-derives their
        // targets for the new content).
        if self.scroll_space != active_space_id {
            // The space we were showing is the slide's outgoing column —
            // but only when a slide is actually armed (a swipe commit
            // suppresses the arm and must not replay).
            self.slide_from = if space_slide.is_some_and(|slide| {
                slide.from == crate::state::SpaceSlideSurface::Space
                    && slide.to == crate::state::SpaceSlideSurface::Space
            }) {
                self.scroll_space
            } else {
                None
            };
            self.scroll_space = active_space_id;
            self.scroll_visit += 1;
            self.hairline_targets.set((false, false));
            let settled = std::time::Instant::now()
                - std::time::Duration::from_millis(super::anim::FADE_MS as u64 + 30);
            self.hairline_top = (false, settled);
            self.hairline_bottom = (false, settled);
        }
        if !space_slide.is_some_and(|slide| {
            slide.from == crate::state::SpaceSlideSurface::Space
                && slide.to == crate::state::SpaceSlideSurface::Space
        }) {
            self.slide_from = None;
        }
    }

    /// The slides showing this frame. The discrete one's columns are
    /// (outgoing space, direction, eased progress): None once drained, when
    /// the outgoing space vanished from the registry, or while a swipe sheet
    /// is live (the gesture owns the sheet; the swipe-commit push never arms
    /// `space_slide` anyway). The draft one is a slide between a space and
    /// the new-space draft.
    fn resolve_slides(
        &self,
        spaces: &[crate::state::Space],
        active_space_id: Option<uuid::Uuid>,
        space_slide: Option<crate::state::SpaceSlide>,
        swipe_live: bool,
        reduce_motion: bool,
    ) -> (
        Option<PassingSpace>,
        Option<(crate::state::SpaceSlide, f32)>,
    ) {
        if swipe_live {
            return (None, None);
        }
        let discrete = space_slide.and_then(|slide| {
            if slide.from != crate::state::SpaceSlideSurface::Space
                || slide.to != crate::state::SpaceSlideSurface::Space
            {
                return None;
            }
            let dir = slide.direction;
            let started = slide.started;
            let from_id = self.slide_from?;
            if dir == 0.0 || Some(from_id) == active_space_id {
                return None;
            }
            let from_space = spaces.iter().find(|space| space.id == from_id).cloned()?;
            let t = super::motion_progress(started, super::SPACE_SLIDE_MS, reduce_motion);
            (t < 1.0).then(|| (from_space, dir, eased_out_cubic(t)))
        });
        let draft = space_slide.and_then(|slide| {
            if slide.from == slide.to {
                return None;
            }
            let t = super::motion_progress(slide.started, super::SPACE_SLIDE_MS, reduce_motion);
            (t < 1.0).then(|| (slide, eased_out_cubic(t)))
        });
        (discrete, draft)
    }

    /// How many times the scroll region has been reset.
    pub(super) fn scroll_visit(&self) -> u64 {
        self.scroll_visit
    }

    /// How the sheet of space columns stands this frame, for a chrome
    /// drawing it from the same facts this view's render reads.
    pub(super) fn sheet_motion(&self) -> Option<super::secant_sidebar::SheetMotion> {
        use super::secant_sidebar::SheetMotion;
        let swipe = self
            .swipe_ui
            .borrow()
            .as_ref()
            .map(|swipe| (swipe.anchor, swipe.display_progress()));
        if let Some((anchor, progress)) = swipe {
            return Some(SheetMotion::Swipe { anchor, progress });
        }
        let (spaces, active, slide) = {
            let state = self.state.borrow();
            (
                state.presented_spaces(),
                state.active_space_id,
                state.space_slide,
            )
        };
        let (discrete, draft) = self.resolve_slides(
            &spaces,
            active,
            slide,
            false,
            crate::frame::anim::reduce_motion(),
        );
        if let Some((slide, eased)) = draft {
            return Some(SheetMotion::Draft {
                to_draft: slide.to == crate::state::SpaceSlideSurface::Draft,
                direction: slide.direction,
                eased,
            });
        }
        discrete
            .map(|(from, direction, eased)| SheetMotion::Slide {
                from: from.id,
                direction,
                eased,
            })
            .or_else(|| {
                self.ahead.map(|ahead| SheetMotion::Ahead {
                    side: ahead.side,
                    columns: ahead.columns,
                })
            })
    }

    /// Stands one more list ready. Returns whether another is still due.
    pub(super) fn advance_ahead(&mut self) -> bool {
        let Some(ahead) = self.ahead.as_mut() else {
            return false;
        };
        let due = if ahead.side == 0.0 { 2 } else { 1 };
        ahead.columns = (ahead.columns + 1).min(due);
        ahead.columns < due
    }

    /// A sidebar panel's entry or exit still moves.
    pub(super) fn is_moving(&self) -> bool {
        self.draft_profile_menu.is_moving()
    }

    /// What the sidebar settles each frame: the active space it follows, a
    /// rename opening into the editor.
    pub(super) fn advance_unseen(&mut self) {
        let (active_space_id, space_slide) = {
            let state = self.state.borrow();
            (state.active_space_id, state.space_slide)
        };
        self.follow_active_space(active_space_id, space_slide);
        self.load_rename();
    }

    /// A newly opened rename's text is its seed (the Secant field selects it).
    fn load_rename(&mut self) {
        let current = self.state.borrow().rename().cloned();
        if current == self.rename_loaded {
            return;
        }
        self.rename_loaded = current.clone();
        if let Some(rename) = current {
            self.rename_text = rename.seed;
        }
    }

    /// The rename, as the Secant field asks: its text is the rename's, and it
    /// ends through [`Self::end_rename`].
    pub(super) fn rename_from_chrome(&mut self, press: RenamePress) {
        match press {
            RenamePress::Edit(text) => self.rename_text = text,
            RenamePress::Commit => self.end_rename(true),
            RenamePress::Cancel => self.end_rename(false),
        }
    }

    /// Tear down the inline rename. On commit, emit the target's typed rename
    /// event with the editor's text (the host applies it). Key routing
    /// follows the window's keyboard claim.
    pub(super) fn end_rename(&mut self, commit: bool) {
        let rename = self.state.borrow_mut().take_rename();
        self.rename_loaded = None;
        let trimmed = self.rename_text.trim().to_string();
        let event = match rename.map(|rename| rename.target) {
            Some(_) if !commit => None,
            None => None,
            Some(crate::state::RenameTarget::Space(id)) => {
                (!trimmed.is_empty()).then(|| HostEvent::SpaceRenamed {
                    space_id: id.to_string(),
                    name: trimmed,
                })
            }
            // A tab rename commits even when empty: clearing the custom title
            // restores the page's real title (host erases the entry).
            Some(crate::state::RenameTarget::Tab(target)) => Some(HostEvent::TabRenamed {
                target,
                name: trimmed,
            }),
            // A Today split folder rename is window-local; empty restores the
            // automatic joined pane title.
            Some(crate::state::RenameTarget::TodaySplit(group)) => {
                let mut state = self.state.borrow_mut();
                if trimmed.is_empty() {
                    state.today_split_names.remove(&group);
                } else {
                    state.today_split_names.insert(group, trimmed);
                }
                None
            }
            // Saved-row names never commit empty; Escape/empty keeps the
            // BookmarkModel title unchanged.
            Some(crate::state::RenameTarget::Saved { target, is_folder }) => (!trimmed.is_empty())
                .then_some(if is_folder {
                    HostEvent::SavedFolderRenamed {
                        target,
                        name: trimmed,
                    }
                } else {
                    HostEvent::SavedTabRenamed {
                        target,
                        name: trimmed,
                    }
                }),
        };
        if let Some(event) = event {
            self.bridge.emit(event);
        }
    }
}

#[cfg(test)]
mod drag_motion_tests;

#[cfg(test)]
mod split_tests;

#[cfg(test)]
mod folder_motion_tests;

#[cfg(test)]
mod open_in_closed_tests;

#[cfg(test)]
mod remembered_tests;
