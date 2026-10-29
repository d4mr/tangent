//! Sidebar chrome: the [`SidebarView`] child entity (rail + tab strip +
//! sections + library + account), plus the root-owned sidebar machinery
//! (Cmd+S collapse animation and the resize drag) that stays on
//! [`BrowserFrame`] because it moves the window-level layout.
//!
//! The sidebar is its own child entity (E5a of the entity split): it owns the
//! row arrival/departure animation state, the saved/reading-list
//! collapse flags, the Downloads panel search state, the downloads hover
//! sheet, the account popover latch, and its own caret-blink clock. Everything
//! it displays (tabs, saved tabs, spaces, reading list, downloads) is
//! host-pushed [`WindowState`]/`BROWSER` data read through the shared state
//! Rc. Host-bound clicks go straight out via the bridge; cross-region actions
//! (palette, library-displaces-history, the root drag machine)
//! are reached through [`SidebarEvent`]s the parent routes.
//!
//! T4: the strip renders as a horizontal SHEET of per-space columns
//! ([`SidebarView::render_space_column`]) clipped above a FIXED spaces rail.
//! Steady state is one column at offset 0; while the root's continuous
//! space-swipe (frame/swipe.rs, shared [`swipe::SwipeUi`] cell) is live, the
//! anchor's column tracks the finger 1:1 and the rail-order neighbor rides
//! in beside it, display-only ([`ColumnRole::Neighbor`]).

use super::*;
use crate::host_event::HostEvent;
use crate::theme::InkRole;
use crate::transient::Transient;

/// Events the sidebar emits to its parent frame (`cx.subscribe_in` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum SidebarEvent {
    /// The New Tab row was clicked: open the command palette (a sibling
    /// entity only the root can reach) in the given mode.
    OpenPalette(PaletteMode),
    /// The downloads chip was clicked: open the Library. Routed through the
    /// root because opening the library must FIRST displace the history
    /// panel (a sibling entity) — see `BrowserFrame::open_library`.
    OpenLibrary(crate::state::LibrarySection),
    /// A tab row was right-clicked. Routed through the root so
    /// `close_transient_ui` runs BEFORE the host event is queued — same
    /// relative order (TransientUiClosed then TabContextRequested) as when
    /// the row lived on the root.
    TabContextRequested {
        target: crate::state::TabTarget,
    },
    /// A row/tile mouse-down armed a drag candidate. The drag state machine
    /// (drag.rs) is root-owned — its window-level move/up listeners live on
    /// the root hitbox — so the rows hand the payload up and the parent calls
    /// `begin_tab_drag`. This view shares the machine's [`DragUi`] cell for
    /// the drop-zone probes and insert-line rendering.
    BeginTabDrag {
        identity: crate::state::DragIdentity,
        title: String,
        url: String,
        favicon_png: Option<std::sync::Arc<Vec<u8>>>,
        source: crate::state::DragSource,
        position: gpui::Point<gpui::Pixels>,
    },
    OpenSpaceDraft,
    CancelSpaceDraft,
    SubmitSpaceDraft,
    OpenDraftIconPicker,
    OpenDraftThemePicker,
    OpenNewProfile,
    RequestSpaceSwitch {
        space_id: uuid::Uuid,
        source: space_ftux::SpaceSwitchSource,
    },
}

impl gpui::EventEmitter<SidebarEvent> for SidebarView {}

/// The spaces rail's fixed height: it renders as an absolute bottom footer
/// (outside the swipe sheet) and the sheet's clip region ends exactly on it.
pub(super) const SPACES_RAIL_HEIGHT: f32 = 36.0;
pub(super) const MEDIA_CHIP_HEIGHT: f32 = 42.0;

/// Which part a space column plays in the swipe sheet ([`SidebarView`]'s
/// render): the anchor column keeps every behavior; the neighbor sliding in
/// under the finger is DISPLAY-ONLY — no drop-zone probes (they'd fight over
/// the shared [`DragUi`] bounds cells), no rename editors, and an event
/// shield over the column keeps its row listeners inert.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColumnRole {
    Active,
    Neighbor,
}

#[derive(Clone)]
enum FavoriteIdentity {
    Live(crate::state::TabKey),
    Saved(crate::state::SavedTarget),
}

/// One title-state gateway shared by every sidebar row stratum. Saved and
/// Today pass different lifecycle facts into it, but an equivalent row state
/// always receives the same semantic role.
fn row_title_role(is_active: bool, is_dormant: bool, viewed_elsewhere: bool) -> InkRole {
    if is_active {
        InkRole::RowTitleActive
    } else if viewed_elsewhere {
        InkRole::RowTitleViewedElsewhere
    } else if is_dormant {
        InkRole::RowTitleDormant
    } else {
        InkRole::RowTitleInactive
    }
}

#[derive(Clone)]
struct FavoriteItem {
    identity: FavoriteIdentity,
    title: String,
    url: String,
    favicon_png: Option<std::sync::Arc<Vec<u8>>>,
    is_loading: bool,
    is_active: bool,
    has_peek: bool,
    peek_is_loading: bool,
    peek_favicon_png: Option<std::sync::Arc<Vec<u8>>>,
    /// The live instance a cmd-click demotes: the row's bound tab, present
    /// only on the `Saved` stratum. A LOADED favourite is always a `Saved`
    /// tile (`today_tabs` filters row-bound tabs out of the `Live` stratum),
    /// so this is where the demotion gesture lives — a handler on the `Live`
    /// arm is unreachable for exactly the tiles that can demote.
    demote_target: Option<crate::state::TabKey>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeekBadgeVisual {
    Hidden,
    Loading,
    Favicon,
    Placeholder,
}

/// The durable row behind a favourite tile.
///
/// Only the `Saved` stratum HAS one. A `Live` tile is a pinned tab from
/// `today_tabs`, and the Today rule (`WindowState::today_tabs`) excludes
/// every row-bound tab from that list — so a `Live` tile's key appears in no
/// row's `tab_key` by construction. A LOADED favourite therefore renders as
/// a `Saved` tile carrying its row (and its Peek badge facts) directly; the
/// old `Live`-arm row lookup here answered a question whose premise the
/// stratum rule forbids, and always found nothing.
fn favorite_row<'a>(
    rows: &'a [crate::state::SavedTab],
    tile: &crate::state::FavoriteTile,
) -> Option<&'a crate::state::SavedTab> {
    match tile {
        crate::state::FavoriteTile::Live(_) => None,
        crate::state::FavoriteTile::Saved(key) => rows.iter().find(|row| &row.key == key),
    }
}

/// The favourite-demotion gesture: cmd-click on a favourite tile
/// whose row is BOUND to a live instance — necessarily a `Saved` tile —
/// demotes that instance to an ordinary tab. Returns the demote target when
/// THIS mouse-down is that gesture; `None` means the click proceeds as a
/// plain click (select for `Live`, drag-machine activate for `Saved`), which
/// is also what cmd-click on an UNLOADED favourite falls back to.
fn favorite_demote_target(
    favorite: &FavoriteItem,
    platform_modifier: bool,
) -> Option<crate::state::TabKey> {
    if platform_modifier {
        favorite.demote_target.clone()
    } else {
        None
    }
}

fn peek_badge_visual(favorite: &FavoriteItem) -> PeekBadgeVisual {
    if !favorite.has_peek {
        PeekBadgeVisual::Hidden
    } else if favorite.peek_is_loading {
        PeekBadgeVisual::Loading
    } else if favorite.peek_favicon_png.is_some() {
        PeekBadgeVisual::Favicon
    } else {
        PeekBadgeVisual::Placeholder
    }
}

// Palette and active border belong exclusively to the anchor tile favicon.
// Peek's independent page favicon is a badge input and may never tint either.
fn favorite_palette_png(favorite: &FavoriteItem) -> Option<&std::sync::Arc<Vec<u8>>> {
    favorite.favicon_png.as_ref()
}

/// The sidebar: favorites grid, space header + saved rows, reading list, the
/// Today tab list, the spaces rail with the downloads control, the library
/// beneath, and the downloads hover sheet.
pub(super) struct SidebarView {
    /// Shared per-window state — read for tabs/saved/spaces/downloads and the
    /// host-seeded rename buffers; written for the Library open/close state
    /// (which drives `effective_sidebar_width`). Never the root entity
    /// handle: the root may update this view, never the reverse.
    pub(super) state: Rc<RefCell<WindowState>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    pub(super) theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    pub(super) bridge: HostBridge,
    /// The root's tab-drag machine state (E5b, [`DragUi`]), shared so this
    /// view's drop-zone canvas probes can record their bounds and the row
    /// rendering can read the live drag / insert slots. The machine itself
    /// (begin/update/end/cancel) stays on the root — this view only writes
    /// the zone bounds (probe `try_borrow_mut`) and reads for display.
    drag_ui: Rc<RefCell<DragUi>>,
    /// Content-keyed favicon/thumbnail decode cache, shared with the root
    /// (`BrowserFrame::cached_image` serves menus.rs from the same cache).
    favicon_cache: FaviconCache,
    /// Favorites-tile palette cache, keyed by the decoded gpui
    /// `Image`'s content id (stable across host favicon re-pushes with
    /// identical bytes). Empty entries are favicons with no usable chromatic
    /// pixels — cached so they aren't rescanned every frame.
    /// Bounded the same way [`FaviconCache`] is.
    tile_palettes: std::collections::HashMap<u64, Vec<gpui::Hsla>>,
    /// Last window-local pointer position, written by the ROOT's mouse-move
    /// tap (the root hitbox spans the window; this view only covers the
    /// sidebar). The downloads hover pump reads it to EVICT the sheet when
    /// hover-false never fires.
    pub(super) last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    /// Current on/off phase of the rename/library-search carets this view
    /// renders. Starts (and rests) `true` so a caret is solid whenever the
    /// blink timer isn't running.
    pub(super) blink_on: bool,
    /// Drives this view's caret blink (530ms half-period), alive while a
    /// rename editor or the Downloads panel is open.
    blink_clock: AnimClock,
    /// Tab arrival: when a tab id first appears in this window's list,
    /// its birth Instant is recorded so the row grows 0→28 + fades in. Entries
    /// expire after the 140ms arrival; the whole map drives `list_clock`.
    row_born: std::collections::HashMap<crate::state::TabKey, std::time::Instant>,
    /// The tab ids seen last frame — the diff basis for `row_born`.
    known_tab_ids: std::collections::HashSet<crate::state::TabKey>,
    /// §3.1 tab departure: rows that just left, keyed by id — (death Instant,
    /// former index in the regular list, snapshot to draw). Expire after 100ms.
    row_dying: std::collections::HashMap<
        crate::state::TabKey,
        (std::time::Instant, usize, crate::state::Tab),
    >,
    /// Last frame's regular (non-pinned) rows — the departure snapshot basis.
    last_regular: Vec<crate::state::Tab>,
    /// True until the first render has seeded `known_tab_ids`, so the initial
    /// tab set doesn't cascade-animate on launch.
    tabs_seeded: bool,
    /// Shared 16ms notify loop while any row animation is live.
    list_clock: AnimClock,
    /// Cramped spaces-rail reveal state. Hover only changes the desired
    /// navigable entry; one shared clock drives the outgoing-icon ↔ dot ↔
    /// incoming-icon exchange for the whole run.
    pub(super) rail_reveal: spaces::RailRevealState,
    pub(super) rail_morph_clock: AnimClock,
    pub(super) saved_collapsed: bool,
    /// Saved-tabs reveal/collapse ease; direction is `saved_collapsed` at
    /// stamp time (the transition always animates TOWARD the current flag).
    saved_clock: AnimClock,
    /// Reading List section collapsed (per-session, default expanded).
    pub(super) rl_collapsed: bool,
    /// Reading List overflow expanded past the 6-row cap (per-session).
    pub(super) rl_show_all: bool,
    /// The open Downloads library panel's search state. Nothing host-side
    /// writes it and only this view reads it.
    pub(super) downloads_panel: Option<crate::state::DownloadsPanel>,
    /// Downloads hover-sheet entrance clock + its frame pump.
    pub(super) dl_hover_clock: AnimClock,
    /// Sheet visibility = chip-hover ∪ sheet-hover (+ a grace window when
    /// both go dark, so the pointer can cross the gap between them). All
    /// three are [`Transient`]s because their clear paths are
    /// event-dependent (hover-false can be skipped by a teleporting
    /// pointer — 37315f5's bug class): the zones are re-armed every hover
    /// pump tick that proves the pointer inside chip ∪ sheet, so their TTL
    /// only bounds a dead maintainer, and the gone-tombstone's TTL IS the
    /// exit grace (`library::DL_HOVER_GRACE`) — expiry is structural, no
    /// pump has to remember to drain it (the `dl_hover_gone` latch bug).
    pub(super) dl_zone_hover: Transient<()>,
    pub(super) dl_sheet_hover: Transient<()>,
    pub(super) dl_hover_gone: Transient<()>,
    /// Library enter/exit slide clock (the strip sliding over/off the
    /// library beneath); the exit drains `WindowState::library` at t=1.
    lib_clock: AnimClock,
    /// Root-written mirrors, refreshed (dedup) every root render: the active
    /// space's brightened seed accent (split-pair rail — the accent math
    /// lives on the root, `BrowserFrame::active_space_accent` in
    /// theme_picker.rs) and the palette's mode (New Tab button active state —
    /// the palette is a sibling entity only the root can read).
    space_accent: Option<gpui::Hsla>,
    palette_mode: PaletteMode,
    /// The root-owned continuous space-swipe machine's shared cell (
    /// frame/swipe.rs). This view only READS it — `anchor` +
    /// `display_progress()` — to render the sliding two-column sheet and the
    /// rail's activity blend; the machine (begin/move/release/settle/commit)
    /// stays on the root. `None` = no gesture live (steady state renders
    /// exactly one column at offset 0). `pub(super)` for the rail's activity
    /// blend (spaces.rs).
    pub(super) swipe_ui: swipe::SwipeUi,
    /// Read/edit handle to the root-owned draft controller.
    pub(super) space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Root-owned production input rendered in the draft name row.
    pub(super) space_name_input: Entity<InputState>,
    /// Draft-only profile dropdown; selecting a row edits the root-owned
    /// command buffer and never touches a catalog projection.
    pub(super) draft_profile_menu_open: bool,
    pub(super) illustration_hovered: bool,
    pub(super) illustration_hover_started: std::time::Instant,
    pub(super) illustration_clock: AnimClock,
    /// Scroll state of the ACTIVE column's mid region — everything between
    /// the fixed space-header row and the fixed spaces rail (saved rows,
    /// reading list, divider, New Tab, the Today list) scrolls as ONE
    /// region tracked here. Neighbor columns render the same region
    /// `overflow_hidden` (display-only, from the top); the handle stays with
    /// whichever column is Active.
    scroll_handle: gpui::ScrollHandle,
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
    /// Frame pump alive while either hairline fade is mid-flight.
    hairline_clock: AnimClock,
    /// The OUTGOING space of a live discrete space-switch slide (rail click /
    /// keyboard switch — any non-swipe switch the host confirmed by arming
    /// `WindowState::space_slide`). Captured from `scroll_space` (the last
    /// rendered space) the frame the active id changes; cleared when the root
    /// drains the slide. Presentation only — the sheet replays the swipe's
    /// two-column slide between this space's column and the new active one.
    slide_from: Option<uuid::Uuid>,
    /// The window-drag dead-zone probe cell (frame/drag_regions.rs), shared
    /// with the root: this view's first-content-top probe bounds drag zone 1
    /// (the sidebar's top area, up to the window top).
    drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
    /// Per-column theme override, `Some` only for the duration of one
    /// [`Self::render_space_column`] build (set on entry, cleared before the
    /// element is returned). Every column-scoped render helper reads its
    /// tokens through [`Self::theme_tokens`], so each sheet column carries
    /// ITS space's own ink — during a swipe (or the discrete slide replay)
    /// the source column keeps the source theme's text ramp at progress 0
    /// and the destination's ink rides in WITH its column, while the shared cell holds the progress-BLENDED frame
    /// theme for the chrome outside the sheet (backdrop, rail, root strips).
    column_theme: Option<Theme>,
}

/// Hairline scroll-indicator fade duration.
const HAIRLINE_FADE_MS: f32 = 120.0;

impl BrowserFrame {
    pub(super) fn toggle_sidebar_animated(&mut self, cx: &mut Context<Self>) {
        let (from, to) = {
            let mut state = self.state.borrow_mut();
            let from = f32::from(state.effective_sidebar_width());
            let collapsing = !state.sidebar_collapsed;
            state.sidebar_collapsed = collapsing;
            let to = if collapsing {
                // Collapsed reserves the 8px frame edge (symmetric island
                // insets) — the collapsed value of effective_sidebar_width.
                8.0
            } else {
                f32::from(state.sidebar_width)
            };
            state.sidebar_transition_width = Some(px(from));
            (from, to)
        };
        WindowState::report_viewport_geometry(&self.state);

        self.sidebar_clock.start(cx, move |frame| {
            let t = frame.sidebar_clock.progress(190.0);
            let eased = eased_out_cubic(t);
            let width = from + (to - from) * eased;
            {
                let mut state = frame.state.borrow_mut();
                state.sidebar_transition_width = (t < 1.0).then_some(px(width.max(0.0)));
            }
            WindowState::report_viewport_geometry(&frame.state);
            t < 1.0
        });
        cx.notify();
    }

    pub(super) fn begin_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if state.sidebar_resizing {
                return;
            }
            state.sidebar_resizing = true;
        }
        // Tell the host: it lifts the content-bounds filter so drag moves that
        // travel over the web-content region still reach the chrome.
        self.emit(HostEvent::SidebarResizeStarted);
        cx.notify();
    }

    pub(super) fn update_sidebar_resize(&mut self, x: gpui::Pixels, cx: &mut Context<Self>) {
        let x: f32 = x.into();
        // Whole logical pixels, by rule: the island's left edge is
        // `sidebar_width + EDGE_PADDING` for the overlay's strip (painted at
        // the exact value) AND for the reported page rect (`content_hole_rect`
        // floors it). A fractional width from a sub-pixel mouse position would
        // put the strip up to a pixel RIGHT of the page's edge at rest; an
        // integer width makes the two one edge.
        let width = px(x.round().clamp(160.0, 420.0));
        let changed = {
            let mut state = self.state.borrow_mut();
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
            cx.notify();
        }
    }

    pub(super) fn end_sidebar_resize(&mut self, cx: &mut Context<Self>) {
        {
            let mut state = self.state.borrow_mut();
            if !state.sidebar_resizing {
                return;
            }
            state.sidebar_resizing = false;
        }
        self.emit(HostEvent::SidebarResizeEnded);
        WindowState::report_viewport_geometry(&self.state);
        cx.notify();
    }
}

impl SidebarView {
    // The child-entity constructor convention: state + theme + bridge plus
    // every shared cell this region actually needs;
    // the drag-regions cell tipped it over clippy's default arity.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        favicon_cache: FaviconCache,
        last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
        drag_ui: Rc<RefCell<DragUi>>,
        swipe_ui: swipe::SwipeUi,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        space_name_input: Entity<InputState>,
    ) -> Self {
        SidebarView {
            state,
            theme,
            bridge,
            drag_ui,
            favicon_cache,
            tile_palettes: std::collections::HashMap::new(),
            last_mouse,
            blink_on: true,
            blink_clock: AnimClock::new(),
            row_born: std::collections::HashMap::new(),
            known_tab_ids: std::collections::HashSet::new(),
            row_dying: std::collections::HashMap::new(),
            last_regular: Vec::new(),
            tabs_seeded: false,
            list_clock: AnimClock::new(),
            rail_reveal: spaces::RailRevealState::default(),
            rail_morph_clock: AnimClock::new(),
            saved_collapsed: false,
            saved_clock: AnimClock::new(),
            rl_collapsed: false,
            rl_show_all: false,
            downloads_panel: None,
            dl_hover_clock: AnimClock::new(),
            dl_zone_hover: Transient::new(library::DL_HOVER_HOLD),
            dl_sheet_hover: Transient::new(library::DL_HOVER_HOLD),
            dl_hover_gone: Transient::new(library::DL_HOVER_GRACE),
            lib_clock: AnimClock::new(),
            space_accent: None,
            palette_mode: PaletteMode::Closed,
            swipe_ui,
            space_draft,
            space_name_input,
            draft_profile_menu_open: false,
            illustration_hovered: false,
            // The first render is the settled, partially fanned rest state.
            // Hover transitions stamp `now`; seeding the clock in the past
            // prevents a cold draft from flashing the fully open pose.
            illustration_hover_started: std::time::Instant::now()
                - std::time::Duration::from_millis(220),
            illustration_clock: AnimClock::new(),
            scroll_handle: gpui::ScrollHandle::new(),
            scroll_space: None,
            hairline_targets: Rc::new(std::cell::Cell::new((false, false))),
            hairline_top: (false, std::time::Instant::now()),
            hairline_bottom: (false, std::time::Instant::now()),
            hairline_clock: AnimClock::new(),
            slide_from: None,
            drag_regions,
            column_theme: None,
        }
    }

    /// Sidebar-scoped transient surfaces that must outrank the window-drag
    /// zones (frame/drag_regions.rs): while any is up, the root pushes the
    /// zones empty so a host-claimed rect can never steal its clicks.
    ///
    /// INVARIANT (idioms.md "Transient UI state"): every term of this
    /// predicate — like every term of the root's `zones_enabled`
    /// expression — must be either derived from live layout/state-machine
    /// facts (an open panel the user explicitly closes, a latch with a
    /// dismiss backdrop) or a [`Transient`] read through
    /// `is_live()`/`get()`. A bare stored `bool`/`Option` whose clear rides
    /// an event that can be skipped is a review rejection: one missed
    /// hover-false here latched the tombstone `Some` and pushed every
    /// window-drag zone empty for the rest of the session
    /// (the `dl_hover_gone` bug; before it, 37315f5).
    pub(super) fn drag_zone_suppressed(&self) -> bool {
        // `downloads_panel` is an explicit open/close state machine (user
        // click to open, Esc/close to drain). The three hover terms are
        // Transients: TTL-bounded by construction.
        self.downloads_panel.is_some()
            || self.dl_zone_hover.is_live()
            || self.dl_sheet_hover.is_live()
            || self.dl_hover_gone.is_live()
    }

    /// The tokens for the surface being rendered RIGHT NOW: the per-column
    /// theme while a space column is being built (`column_theme`, set by
    /// [`Self::render_space_column`] — each swipe/slide column renders with
    /// its OWN space's ink), the root-written shared cell — which is the
    /// progress-blended frame theme mid-transition — everywhere else.
    pub(super) fn theme_tokens(&self) -> Theme {
        self.column_theme
            .clone()
            .unwrap_or_else(|| self.theme.borrow().clone())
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
        accent: Option<gpui::Hsla>,
        palette_mode: PaletteMode,
        cx: &mut Context<Self>,
    ) {
        if self.space_accent != accent || self.palette_mode != palette_mode {
            self.space_accent = accent;
            self.palette_mode = palette_mode;
            cx.notify();
        }
    }

    /// (Re)spawn this view's caret-blink loop: toggles roughly twice a second
    /// while a rename editor or the Downloads panel is open, then rests
    /// solid.
    fn ensure_caret_blink(&mut self, cx: &mut Context<Self>) {
        if self.blink_clock.is_running() {
            return;
        }
        self.blink_clock.start_every(530, cx, |view| {
            let caret_visible = view.downloads_panel.is_some() || {
                let s = view.state.borrow();
                s.rename_space.is_some() || s.rename_tab.is_some() || s.rename_saved.is_some()
            };
            if !caret_visible {
                view.blink_on = true;
                return false;
            }
            view.blink_on = !view.blink_on;
            true
        });
    }

    pub(super) fn toggle_saved_tabs(&mut self, cx: &mut Context<Self>) {
        self.saved_collapsed = !self.saved_collapsed;
        self.saved_clock
            .start(cx, |view| view.saved_clock.progress(170.0) < 1.0);
        cx.notify();
    }

    /// Keystrokes while an inline space rename is active. Enter commits, Escape
    /// cancels; both tear down via `end_rename`. Plain characters + Backspace
    /// edit the live buffer. (The rename buffers live in [`WindowState`] —
    /// they are host-seeded via FFI; the root routes keys here.)
    pub(super) fn handle_rename_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        self.blink_on = true;
        match keystroke.key.as_str() {
            "escape" => self.end_rename(false, cx),
            "enter" => self.end_rename(true, cx),
            "backspace" => {
                {
                    let mut state = self.state.borrow_mut();
                    if let Some((_, buf)) = state.rename_space.as_mut() {
                        buf.pop();
                    } else if let Some((_, buf)) = state.rename_tab.as_mut() {
                        buf.pop();
                    } else if let Some((_, buf, _)) = state.rename_saved.as_mut() {
                        buf.pop();
                    }
                }
                cx.notify();
            }
            _ => {
                // Chords are commands, not text.
                if modifiers.platform || modifiers.control {
                    return;
                }
                if let Some(key_char) = &keystroke.key_char {
                    {
                        let mut state = self.state.borrow_mut();
                        if let Some((_, buf)) = state.rename_space.as_mut() {
                            buf.push_str(key_char);
                        } else if let Some((_, buf)) = state.rename_tab.as_mut() {
                            buf.push_str(key_char);
                        } else if let Some((_, buf, _)) = state.rename_saved.as_mut() {
                            buf.push_str(key_char);
                        }
                    }
                    cx.notify();
                }
            }
        }
    }

    /// Tear down the inline rename (space or tab). On commit with a non-empty
    /// name, emit `space_renamed` / `tab_renamed` (host applies it). Always emit
    /// `rename_ended` so the host hands key focus back to the web contents.
    pub(super) fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let (space, tab, saved) = {
            let mut state = self.state.borrow_mut();
            (
                state.rename_space.take(),
                state.rename_tab.take(),
                state.rename_saved.take(),
            )
        };
        if commit {
            if let Some((id, name)) = &space {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    self.bridge.emit(HostEvent::SpaceRenamed {
                        space_id: id.to_string(),
                        name: trimmed.to_string(),
                    });
                }
            } else if let Some((id, name)) = &tab {
                // A tab rename commits even when empty: clearing the custom
                // title restores the page's real title (host erases the entry).
                self.bridge.emit(HostEvent::TabRenamed {
                    target: id.clone(),
                    name: name.trim().to_string(),
                });
            } else if let Some((id, name, is_folder)) = &saved {
                // Saved-row names never commit empty; Escape/empty keeps the
                // BookmarkModel title unchanged.
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    self.bridge.emit(if *is_folder {
                        HostEvent::SavedFolderRenamed {
                            target: id.clone(),
                            name: trimmed.to_string(),
                        }
                    } else {
                        HostEvent::SavedTabRenamed {
                            target: id.clone(),
                            name: trimmed.to_string(),
                        }
                    });
                }
            }
        }
        self.bridge.emit(HostEvent::RenameEnded);
        cx.notify();
    }

    /// Records a drop zone's window-space bounds into the shared [`DragUi`]
    /// cell each paint so the ROOT's window-level drag handlers (drag.rs) can
    /// map an absolute pointer position onto the probed region. Parent must
    /// be `relative()`; the probe overlays it. `try_borrow_mut` because paint
    /// can run while a render helper still holds the cell's borrow. Zones:
    /// 1 = favorites grid, 2 = saved rows, 3 = Today tab list, 4 = the fixed
    /// space-header row (the "drop under the space name" half of the saved
    /// target), 5 = the scroll viewport (clips zone 2/3 hit-tests in
    /// drag.rs — those zones live in scroll-content space).
    pub(super) fn drop_zone_probe(&self, zone: u8) -> impl IntoElement + use<> {
        let drag_ui = self.drag_ui.clone();
        gpui::canvas(
            move |bounds, _window, _cx| {
                if let Ok(mut ui) = drag_ui.try_borrow_mut() {
                    match zone {
                        1 => ui.favorites_zone_bounds = Some(bounds),
                        2 => ui.saved_zone_bounds = Some(bounds),
                        4 => ui.saved_header_bounds = Some(bounds),
                        5 => ui.scroll_viewport_bounds = Some(bounds),
                        _ => ui.today_zone_bounds = Some(bounds),
                    }
                }
            },
            |_bounds, _prepaint, _window, _cx| {},
        )
        .absolute()
        .inset_0()
    }

    /// The scroll region's paint probe: derives the hairline-indicator facts
    /// (content above the viewport / content below) from the scroll handle
    /// AFTER layout has clamped the offset and measured the extent, writes
    /// them into the shared cell, and requests exactly one animation frame on
    /// a change so render picks the flip up — event-driven, no polling. Must
    /// be a LATER sibling of the tracked scroll container (prepaint runs in
    /// child order, so the handle's `max_offset` is current by this paint).
    fn hairline_probe(&self) -> impl IntoElement + use<> {
        let handle = self.scroll_handle.clone();
        let targets = self.hairline_targets.clone();
        gpui::canvas(
            |_bounds, _window, _cx| {},
            move |_bounds, _prepaint, window, _cx| {
                let scrolled: f32 = -f32::from(handle.offset().y);
                let extent: f32 = handle.max_offset().y.into();
                let pair = (scrolled > 0.5, extent - scrolled > 0.5);
                if targets.get() != pair {
                    targets.set(pair);
                    window.request_animation_frame();
                }
            },
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn render_new_tab_button(
        &self,
        palette_mode: PaletteMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let is_active = palette_mode == PaletteMode::NewTab;

        let mut button = div()
            .id("new-tab")
            .role(gpui::Role::Button)
            .aria_label("New Tab")
            .flex_none()
            .flex()
            .items_center()
            .h(theme.metrics.sidebar_row_height)
            // Plate edges on the shared sidebar gutter line, content topped
            // back up to the column's md inset — same geometry as
            // components::sidebar_row.
            .mx(components::sidebar_gutter_inset(&theme))
            .px(theme.space.md - components::sidebar_gutter_inset(&theme))
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.sidebar_row)
            .text_color(theme.ink(InkRole::SecondaryChrome))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.emit(SidebarEvent::OpenPalette(PaletteMode::NewTab));
                }),
            );
        button = components::chrome_control(
            button,
            components::activation(cx, |_, _, cx| {
                cx.emit(SidebarEvent::OpenPalette(PaletteMode::NewTab))
            }),
        );

        if is_active {
            button = button
                .bg(theme.surface_active)
                .text_color(theme.ink(InkRole::RowTitleActive));
        } else {
            button = button.hover(|s| {
                s.bg(theme.surface_hover)
                    .text_color(theme.ink(InkRole::RowTitleInactive))
            });
        }

        button
            // md gap after the 16px glyph slot: the label starts on the same
            // vertical axis as the tab-row titles (favicon slot 16 + mr md).
            .gap(theme.space.md)
            .child(crate::icons::icon(
                crate::icons::PLUS,
                px(16.0),
                if is_active {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
            ))
            .child("New Tab")
    }

    /// A cached gpui Image for host-pushed PNG bytes (favicons, file icons,
    /// media thumbnails) — the shared [`FaviconCache`].
    pub(super) fn cached_image(&self, png: &std::sync::Arc<Vec<u8>>) -> std::sync::Arc<Image> {
        self.favicon_cache.get_or_insert(png)
    }

    /// A tab's leading favicon slot — thin adapter over
    /// [`components::FaviconSlot`]: resolves the host-pushed PNG through the
    /// shared decode cache and derives the per-tab loader-animation id; the
    /// component owns the rendering.
    pub(super) fn render_favicon_slot(
        &self,
        tab: &crate::state::Tab,
        gutter: bool,
    ) -> gpui::AnyElement {
        let image = if tab.is_loading {
            // Loading wins over a cached favicon; skip the cache lookup.
            None
        } else {
            tab.favicon_png.as_ref().map(|png| self.cached_image(png))
        };
        let theme = self.theme_tokens();
        components::FaviconSlot::new(
            &theme,
            ElementId::Name(format!("favicon-loader-{}", tab.key.uuid()).into()),
        )
        .image(image)
        .loading(tab.is_loading)
        .gutter(gutter)
        .into_any_element()
    }

    /// The leading slot shows the SPACE'S ICON, becoming a chevron only while
    /// the row is hovered — except when the saved section is collapsed WITH
    /// saved tabs in it, where the chevron affordance stays put.
    pub(super) fn render_space_header(
        &self,
        space: &crate::state::Space,
        role: ColumnRole,
        sealed: bool,
        has_saved: bool,
        drag_highlight: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let collapsed = self.saved_collapsed;
        let show_identity = !collapsed || !has_saved;
        let menu_space_id = space.id.to_string();
        let chevron = crate::icons::icon(
            if collapsed {
                crate::icons::CHEVRON_RIGHT
            } else {
                crate::icons::CHEVRON_DOWN
            },
            px(13.0),
            theme.text_muted,
        );
        div()
            .id("space-header")
            .group("space-header")
            .relative()
            .flex()
            .items_center()
            // Collapsible header: transparent at rest; hover alone reveals the
            // row affordance so it cannot read as another selected tab.
            .h(px(34.0))
            .px(theme.space.md)
            .rounded(theme.radius.md)
            .when(!sealed, |el| el.cursor_pointer())
            // A dragged tab hovering the saved target lights the whole row
            // (the rows half lights in the scroll region beneath).
            .when(drag_highlight, |el| el.bg(theme.surface_active))
            .when(!sealed, |el| {
                el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_saved_tabs(cx);
                    }),
                )
            })
            // Right-click anywhere on the row = the ellipsis menu (same host
            // event, so items and anchoring are identical by construction).
            .when(!sealed, |el| {
                el.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, _| {
                        this.bridge.emit(HostEvent::SpaceMenuRequested {
                            space_id: menu_space_id.clone(),
                        });
                    }),
                )
            })
            .text_size(theme.text.space_title)
            .text_color(theme.text_primary)
            // Hover plate as an INSET layer (first child paints beneath the
            // content): its edges sit on the shared sidebar gutter line
            // (components::sidebar_gutter_inset), not the full row.
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(components::sidebar_gutter_inset(&theme))
                    .right(components::sidebar_gutter_inset(&theme))
                    .rounded(theme.radius.md)
                    .invisible()
                    .group_hover("space-header", |s| s.visible())
                    .bg(theme.surface_hover),
            )
            .child({
                // Leading slot: 16px (row-favicon geometry — its center sits
                // on the same axis as the tab rows' favicons) + md gutter so
                // the space name aligns with the row titles beneath.
                let slot = div()
                    .size(px(16.0))
                    .mr(theme.space.md)
                    .flex()
                    .items_center()
                    .justify_center();
                if show_identity {
                    // Icon at rest, chevron only under the pointer.
                    let icon_value = if space.icon.trim().is_empty() {
                        crate::space_icon::default_emoji(&space.id).to_string()
                    } else {
                        space.icon.clone()
                    };
                    slot.relative()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .group_hover("space-header", |s| s.invisible())
                                .child(crate::space_icon::render(
                                    &icon_value,
                                    px(14.0),
                                    theme.text_secondary,
                                )),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .invisible()
                                .group_hover("space-header", |s| s.visible())
                                .child(chevron),
                        )
                } else {
                    slot.child(chevron)
                }
            })
            .child({
                // Inline rename: show an editable field (buffer + caret) in
                // place of the name when this space is the rename target.
                // Neighbor columns are display-only — never an editor.
                let renaming = if role == ColumnRole::Active {
                    self.state
                        .borrow()
                        .rename_space
                        .as_ref()
                        .filter(|(id, _)| *id == space.id)
                        .map(|(_, buf)| buf.clone())
                } else {
                    None
                };
                if let Some(buf) = renaming {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .child(buf)
                        .child(
                            // Blinking caret, matching the palette's.
                            div()
                                .w(px(1.5))
                                .h(px(14.0))
                                .ml(px(1.0))
                                .bg(if self.blink_on {
                                    theme.text_primary
                                } else {
                                    theme.text_primary.alpha(0.0)
                                }),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .overflow_hidden()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(space.name.clone())
                        .into_any_element()
                }
            })
            // Native macOS space menu, revealed only when the header is
            // hovered. A Lucide glyph stays optically centered unlike a text
            // ellipsis, whose font baseline sat visibly low.
            .child({
                let space_id = space.id.to_string();
                div()
                    .id("space-menu-dots")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(20.0))
                    .ml(theme.space.sm)
                    .rounded(theme.radius.sm)
                    .text_color(theme.text_muted)
                    .invisible()
                    .group_hover("space-header", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.bridge.emit(HostEvent::SpaceMenuRequested {
                                space_id: space_id.clone(),
                            });
                        }),
                    )
                    .child(crate::icons::icon(
                        crate::icons::MORE_HORIZONTAL,
                        px(15.0),
                        theme.text_muted,
                    ))
            })
    }

    pub(super) fn render_favorites_card(
        &self,
        hovered: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let mut card = div()
            .relative()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .pt(px(18.0))
            .pb(px(16.0))
            .px(theme.space.md)
            .rounded(theme.radius.md)
            .border_1()
            // Star badge: a quiet filled circle, the card's one bright note.
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .rounded_full()
                    .mb(px(8.0))
                    .bg(theme.surface_active)
                    .child(crate::icons::icon(
                        crate::icons::STAR,
                        px(14.0),
                        if hovered {
                            theme.text_muted
                        } else {
                            theme.text_primary
                        },
                    )),
            )
            .child(
                div()
                    .text_size(theme.text.sidebar_row)
                    .text_color(if hovered {
                        theme.text_muted
                    } else {
                        theme.text_primary
                    })
                    .child("Drag to add Favorites"),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .text_size(theme.text.section_header)
                    .text_color(theme.text_muted)
                    .max_w(px(160.0))
                    .child("Favorites keep your most used sites and apps close"),
            )
            // Dismiss ✕, top-right: the row-control grammar (18px box, 13px
            // glyph). Sets the process-level hint flag — after this, the card
            // only materializes mid-drag as the live drop target.
            .child(
                div()
                    .id("favorites-card-dismiss")
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .rounded(theme.radius.sm)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            BROWSER.with(|browser| {
                                browser.borrow_mut().favorites_hint_dismissed = true;
                            });
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(
                        crate::icons::X,
                        px(13.0),
                        theme.text_muted,
                    )),
            );
        if hovered {
            // Armed drop target: solid border, copy recedes, plate lights.
            card = card.bg(theme.surface_hover).border_color(theme.text_muted);
        } else {
            card = card.border_dashed().border_color(theme.border);
        }
        card
    }

    /// The insertion-slot indicator shown between Today rows while a dragged
    /// tab hovers the list — [`components::insert_line`].
    pub(super) fn render_insert_line(&self) -> impl IntoElement + use<> {
        components::insert_line(&self.theme_tokens())
    }

    /// One saved-tab row: favicon + title; click opens/focuses the URL. Saved
    /// tabs are "listed, not loaded" so there's no active/loading treatment.
    pub(super) fn render_saved_tab_row(
        &self,
        saved: &crate::state::SavedTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let title = if saved.title.is_empty() {
            saved.url.clone()
        } else {
            saved.title.clone()
        };
        let url = saved.url.clone();

        let favicon_slot = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(16.0))
            .mr(theme.space.md);
        // Favicon, derived: the live instance's icon when the row is loaded,
        // the host's URL-keyed bytes otherwise. See
        // `WindowState::saved_favicon` -- a row saved while its page was still
        // loading has no cached bytes and never gains any.
        let row_favicon = self.state.borrow().saved_favicon(saved);
        let favicon: gpui::AnyElement = if let Some(png) = &row_favicon {
            let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
            favicon_slot
                .child(img(image).size(px(16.0)).rounded(theme.radius.xs))
                .into_any_element()
        } else {
            favicon_slot
                .child(crate::icons::icon(
                    crate::icons::GLOBE,
                    px(14.0),
                    theme.text_muted,
                ))
                .into_any_element()
        };

        let saved_for_drag = saved.clone();
        // Derived, not pushed: "loaded" is this row's durable binding resolved
        // against the live tab list, and "active" resolves it against what
        // THIS window displays. Both read the same state every other section
        // reads, so a bookmark change and a tab change are equally visible.
        let (is_loaded, is_active) = {
            let state = self.state.borrow();
            (state.saved_is_loaded(saved), state.saved_is_active(saved))
        };
        let control_id = saved.target();
        let context_id = control_id.clone();
        let mut row = components::sidebar_row(
            ElementId::Name(format!("saved-{}", saved.key.uuid()).into()),
            &theme,
            is_active,
        )
        // The row's group comes from `sidebar_row` (SIDEBAR_ROW_GROUP): its
        // squircle hover plate keys off it, and the hover control below
        // shares it. Setting a per-caller group here would REPLACE it.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |_, event: &gpui::MouseDownEvent, _, cx| {
                // Arm a drag candidate only; ACTIVATION happens on click-up in
                // `end_tab_drag` (so dragging a saved tab out doesn't also
                // open it). Dragging out of the saved area unsaves. The drag
                // machine is root-owned — hand the payload up.
                cx.emit(SidebarEvent::BeginTabDrag {
                    identity: crate::state::DragIdentity::Saved(saved_for_drag.target()),
                    title: saved_for_drag.title.clone(),
                    url: url.clone(),
                    favicon_png: row_favicon.clone(),
                    source: crate::state::DragSource::Saved,
                    position: event.position,
                });
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.bridge.emit(HostEvent::SavedTabContextRequested {
                    target: context_id.clone(),
                });
            }),
        )
        .child(favicon);
        let renaming = self
            .state
            .borrow()
            .rename_saved
            .as_ref()
            .filter(|(target, _, is_folder)| !*is_folder && target.matches_key(&saved.key))
            .map(|(_, buf, _)| buf.clone());
        if let Some(buf) = renaming {
            row = row.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_color(theme.text_primary)
                    .child(buf)
                    .child(
                        div()
                            .w(px(1.5))
                            .h(px(13.0))
                            .ml(px(1.0))
                            .bg(if self.blink_on {
                                theme.text_primary
                            } else {
                                theme.text_primary.alpha(0.0)
                            }),
                    ),
            );
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(is_active, !is_loaded, false)))
                    .child(title),
            );
        }
        // Hover control: "−" unloads a LOADED saved tab (closes its contents,
        // the row stays); "✕" removes an UNLOADED one from saved.
        row = row.child(
            div()
                .id(ElementId::Name(
                    format!("saved-ctl-{}", control_id.uuid()).into(),
                ))
                .group("saved-ctl")
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.0))
                .ml(theme.space.sm)
                .rounded(theme.radius.sm)
                .invisible()
                .group_hover(components::SIDEBAR_ROW_GROUP, |s| s.visible())
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let event = if is_loaded {
                            HostEvent::SavedTabUnloaded {
                                target: control_id.clone(),
                            }
                        } else {
                            HostEvent::SavedTabRemoved {
                                target: control_id.clone(),
                            }
                        };
                        this.bridge.emit(event);
                    }),
                )
                .child(
                    crate::icons::icon(
                        if is_loaded {
                            crate::icons::MINUS
                        } else {
                            crate::icons::X
                        },
                        px(13.0),
                        theme.text_muted,
                    )
                    .group_hover("saved-ctl", |s| s.text_color(theme.text_primary)),
                ),
        );
        row
    }

    /// One saved-section FOLDER row: chevron + name + descendant count, on
    /// the shared [`components::sidebar_row`] geometry. Click toggles this
    /// window's collapse of the folder (GPUI-local per-window state —
    /// `WindowState::collapsed_saved_folders`; this view is its only
    /// WRITER, the root drag machine reads it through the shared
    /// `visible_saved_rows` walk). While a Saved/SavedFavorite drag hovers
    /// the row's middle band (`DragUi::saved_folder_target`) the row lights
    /// with the selected plate — the drop moves the dragged row INTO it.
    pub(super) fn render_saved_folder_row(
        &self,
        folder: &crate::state::SavedTab,
        collapsed: bool,
        child_count: usize,
        drop_target: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let folder_id = folder.key.clone();
        let folder_label = folder_id.uuid();
        let collapse_folder_id = folder_id.clone();
        let context_folder_id = folder.target();
        let title = if folder.title.is_empty() {
            "New Folder".to_string()
        } else {
            folder.title.clone()
        };
        let mut row = components::sidebar_row(
            ElementId::Name(format!("saved-folder-{folder_label}").into()),
            &theme,
            // The drop-target highlight reuses the selected plate — the same
            // "this is where it lands" light the saved zone uses.
            drop_target,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| {
                {
                    let mut state = this.state.borrow_mut();
                    if !state.collapsed_saved_folders.remove(&collapse_folder_id) {
                        state
                            .collapsed_saved_folders
                            .insert(collapse_folder_id.clone());
                    }
                }
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.bridge.emit(HostEvent::SavedFolderContextRequested {
                    target: context_folder_id.clone(),
                });
            }),
        )
        // Leading slot: chevron on the row-favicon axis (16px + md gutter),
        // pointing right when collapsed — the "there's more here" tell.
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .mr(theme.space.md)
                .child(crate::icons::icon(
                    if collapsed {
                        crate::icons::CHEVRON_RIGHT
                    } else {
                        crate::icons::CHEVRON_DOWN
                    },
                    px(13.0),
                    theme.text_muted,
                )),
        );
        if !folder.icon.is_empty() {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .mr(theme.space.md)
                    .child(crate::space_icon::render(
                        &folder.icon,
                        px(16.0),
                        theme.text_secondary,
                    )),
            );
        }
        // Name, or the inline rename editor (buffer + caret) when this
        // folder is the rename target — the same machinery as tab renames,
        // seeded host-side by begin_saved_folder_rename after New Folder.
        let renaming = self
            .state
            .borrow()
            .rename_saved
            .as_ref()
            .filter(|(target, _, is_folder)| *is_folder && target.matches_key(&folder_id))
            .map(|(_, buf, _)| buf.clone());
        if let Some(buf) = renaming {
            row = row.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_color(theme.text_primary)
                    .child(buf)
                    .child(
                        div()
                            .w(px(1.5))
                            .h(px(13.0))
                            .ml(px(1.0))
                            .bg(if self.blink_on {
                                theme.text_primary
                            } else {
                                theme.text_primary.alpha(0.0)
                            }),
                    ),
            );
        } else {
            row = row.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(drop_target, false, false)))
                    .child(title),
            );
        }
        // Trailing descendant count, quiet — the collapse affordance's scale.
        if child_count > 0 {
            row = row.child(
                div()
                    .ml(theme.space.sm)
                    .text_size(theme.text.section_header)
                    .text_color(theme.text_muted)
                    .child(child_count.to_string()),
            );
        }
        row
    }

    /// The split-pair wrapper: the two same-group rows
    /// render inside one plate (`input_bg`) with a single accent rail spanning
    /// both — one space-colored object, not two accented rows. A seam-centered
    /// unsplit button appears on pair hover: a button ON the join reads
    /// "break this join".
    pub(super) fn render_split_pair(
        &self,
        group: u32,
        target: crate::state::TabTarget,
        top: gpui::AnyElement,
        bottom: gpui::AnyElement,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme_tokens();
        let accent = self.space_accent.unwrap_or(theme.text_secondary);
        let _ = group; // Phase-2 host contract will carry this in tab_unsplit.
        div()
            .id(ElementId::Name(format!("split-pair-{group}").into()))
            .group("split-pair")
            .relative()
            .flex()
            .flex_col()
            // The pair plate is a painted surface: its edges sit on the
            // shared sidebar gutter line like every other plate.
            .mx(components::sidebar_gutter_inset(&theme))
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            // 2px rail + 4px gap: the rows sit right of the bracket.
            .pl(px(6.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.0))
                    .bottom(px(4.0))
                    .w(px(2.0))
                    .rounded_full()
                    .bg(accent),
            )
            .child(top)
            // 1px seam shows the plate between the rows.
            .child(div().h(px(1.0)))
            .child(bottom)
            // Unsplit control straddling the seam at the right edge; punch-out
            // ring (badge grammar) so it reads die-cut from the rows beneath.
            .child(
                div()
                    .id(ElementId::Name(format!("pair-unsplit-{group}").into()))
                    .absolute()
                    .right(px(6.0))
                    .top(px(19.5))
                    .size(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme.radius.sm)
                    .bg(theme.palette_bg)
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .invisible()
                    .group_hover("split-pair", |s| s.visible())
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            // Phase-1 host verb (dissolve, keep both tabs);
                            // becomes tab_unsplit{group} with the Phase-2
                            // host contract.
                            this.bridge.emit(HostEvent::SplitClose {
                                target: target.clone(),
                            });
                            cx.notify();
                        }),
                    )
                    .child(crate::icons::icon(
                        crate::icons::SPLIT,
                        px(13.0),
                        theme.text_muted,
                    )),
            )
            .into_any_element()
    }

    pub(super) fn render_tab(
        &self,
        tab: &crate::state::Tab,
        active_tab_id: Option<&crate::state::TabKey>,
        viewed_elsewhere: bool,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let is_active = Some(&tab.key) == active_tab_id;
        let close_id = tab.key.clone();
        let title = tab.title.clone();
        let tab_for_drag = tab.clone();
        let select_key = tab.key.clone();

        let mut tab_element = components::chrome_control(
            components::sidebar_row(
                ElementId::Name(format!("tab-{}", tab.key.uuid()).into()),
                &theme,
                is_active,
            )
            .role(gpui::Role::Tab)
            .aria_label(title.clone())
            .aria_selected(is_active),
            components::activation(cx, move |this, _, _| {
                this.bridge.emit(HostEvent::TabSelected {
                    target: select_key.clone(),
                })
            }),
        )
        // Group comes from `sidebar_row` (SIDEBAR_ROW_GROUP) — the squircle
        // hover plate and the close control both key off it.
        .justify_between()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                // Select immediately on press (snappy, and independent
                // of the drag machinery), then arm a drag candidate:
                // it only becomes a drag past the movement threshold.
                this.bridge.emit(HostEvent::TabSelected {
                    target: tab_for_drag.key.clone(),
                });
                cx.emit(SidebarEvent::BeginTabDrag {
                    identity: crate::state::DragIdentity::Live(tab_for_drag.key.clone()),
                    title: tab_for_drag.title.clone(),
                    url: tab_for_drag.url.clone(),
                    favicon_png: tab_for_drag.favicon_png.clone(),
                    source: crate::state::DragSource::List,
                    position: event.position,
                });
                cx.notify();
            }),
        );
        // Right-click a row: open the tab context menu (Split / Rename / Copy /
        // Close) anchored at the cursor. The menu rows carry the actions;
        // right-click no longer directly splits. Routed through the root so
        // close_transient_ui runs first (menus are root-owned).
        {
            let menu_tab_id = tab.key.clone();
            tab_element = tab_element.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, _, _, cx| {
                    cx.emit(SidebarEvent::TabContextRequested {
                        target: menu_tab_id.clone(),
                    });
                }),
            );
        }
        // Split members carry no per-row treatment: the Today loop fuses the
        // two contiguous same-group rows inside render_split_pair's plate+rail
        // wrapper — the PAIR is the accented object.
        let _ = ix;
        // The selected row fill is sufficient. The former colored leading
        // rail competed with favicons and looked like a stray drag marker.

        tab_element = tab_element.child(self.render_favicon_slot(tab, true));
        // Title, or an inline editable field + caret when this tab is being
        // renamed (mirrors the space-header rename editor).
        let renaming_tab = self
            .state
            .borrow()
            .rename_tab
            .as_ref()
            .filter(|(key, _)| key == &tab.key)
            .map(|(_, buf)| buf.clone());
        if let Some(buf) = renaming_tab {
            tab_element = tab_element.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .text_color(theme.ink(InkRole::RowTitleActive))
                    .child(buf)
                    .child(
                        div()
                            .w(px(1.5))
                            .h(px(13.0))
                            .ml(px(1.0))
                            .bg(if self.blink_on {
                                theme.text_primary
                            } else {
                                theme.text_primary.alpha(0.0)
                            }),
                    ),
            );
        } else {
            tab_element = tab_element.child(
                div()
                    .flex_1()
                    .truncate()
                    .text_color(theme.ink(row_title_role(is_active, false, viewed_elsewhere)))
                    .child(title),
            );
        }
        if viewed_elsewhere && !is_active {
            // Compact icon indicator (no wrapping text): this tab is the active
            // tab of another window.
            tab_element = tab_element.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .child(crate::icons::icon(
                        crate::icons::EXTERNAL,
                        px(13.0),
                        theme.text_muted,
                    )),
            );
        }
        // Audio indicator: persistent (not hover-gated) speaker for an audible
        // tab, slashed speaker for a muted one. Click toggles mute; it must
        // stop_propagation on mouse_down so the row's select+drag-arm handler
        // (also on mouse_down) does not fire — same guard the close button uses.
        if tab.is_audible || tab.is_muted {
            let mute_id = tab.key.clone();
            let a11y_mute_id = tab.key.clone();
            let audio_icon = if tab.is_muted {
                crate::icons::VOLUME_X
            } else {
                crate::icons::VOLUME_2
            };
            tab_element = tab_element.child(
                div()
                    .id(ElementId::Name(
                        format!("tab-audio-{}", tab.key.uuid()).into(),
                    ))
                    .role(gpui::Role::Button)
                    .aria_label(if tab.is_muted {
                        format!("Unmute {}", tab.title)
                    } else {
                        format!("Mute {}", tab.title)
                    })
                    .on_a11y_action(
                        gpui::AccessibleAction::Click,
                        components::a11y_press(cx, move |this, _, _| {
                            this.bridge.emit(HostEvent::TabMuteToggled {
                                target: a11y_mute_id.clone(),
                            });
                        }),
                    )
                    .group("tab-audio-ctl")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(16.0))
                    .ml(theme.space.sm)
                    .rounded(theme.radius.sm)
                    .hover(|s| s.bg(theme.surface_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.bridge.emit(HostEvent::TabMuteToggled {
                                target: mute_id.clone(),
                            });
                        }),
                    )
                    .child(
                        crate::icons::icon(audio_icon, px(13.0), theme.text_muted)
                            .group_hover("tab-audio-ctl", |s| s.text_color(theme.text_primary)),
                    ),
            );
        }
        tab_element.child(
            div()
                .id(ElementId::Name(
                    format!("tab-close-{}", tab.key.uuid()).into(),
                ))
                // Not a keyboard stop of its own: the row is. A screen reader
                // still reaches and presses it.
                .role(gpui::Role::Button)
                .aria_label(format!("Close {}", tab.title))
                .on_a11y_action(gpui::AccessibleAction::Click, {
                    let close_id = close_id.clone();
                    components::a11y_press(cx, move |this, _, _| {
                        this.bridge.emit(HostEvent::TabClosed {
                            target: close_id.clone(),
                        });
                    })
                })
                .group("tab-close-ctl")
                .flex()
                .items_center()
                .justify_center()
                // P1-5: 18px box + 13px glyph so the hover pill has inset
                // breathing room instead of clipping the strokes.
                .size(px(18.0))
                .ml(theme.space.sm)
                .rounded(theme.radius.sm)
                .opacity(0.0)
                .group_hover(components::SIDEBAR_ROW_GROUP, |s| s.opacity(1.0))
                .hover(|s| s.bg(theme.surface_hover))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.bridge.emit(HostEvent::TabClosed {
                            target: close_id.clone(),
                        });
                    }),
                )
                .child(
                    crate::icons::icon(crate::icons::X, px(13.0), theme.text_muted)
                        .group_hover("tab-close-ctl", |s| s.text_color(theme.text_primary)),
                ),
        )
    }

    fn render_favorite_tab(
        &self,
        favorite: &FavoriteItem,
        palette: &[gpui::Hsla],
        // Reorder-preview placeholder: this cell shows where the dragged
        // tile lands; it renders dimmed under the tile ghost.
        preview: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let is_active = favorite.is_active;
        // The grid sits at the very top of the sidebar, so the surface under
        // the tiles is the space gradient's FIRST stop (frame_base averages
        // the whole sweep and can land on the wrong side of mid-luminance
        // for a strongly vertical gradient).
        let backdrop = theme
            .frame_stops
            .first()
            .copied()
            .unwrap_or(theme.frame_base);
        let style = components::favorite_tile_style(&theme, backdrop, palette);
        let identity = favorite.identity.clone();
        let click_identity = identity.clone();
        let favicon_identity = identity.clone();
        let live_tab_target = match &identity {
            FavoriteIdentity::Live(key) => Some(key.clone()),
            FavoriteIdentity::Saved(_) => None,
        };
        let favorite_for_drag = favorite.clone();
        let badge_visual = peek_badge_visual(favorite);
        let peek_badge = (badge_visual != PeekBadgeVisual::Hidden).then(|| {
            let image = (badge_visual == PeekBadgeVisual::Favicon)
                .then(|| {
                    favorite
                        .peek_favicon_png
                        .as_ref()
                        .map(|png| self.cached_image(png))
                })
                .flatten();
            div()
                .absolute()
                .top(px(-4.0))
                .right(px(-4.0))
                .size(px(20.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme.palette_bg)
                .border_1()
                .border_color(theme.border)
                .child(
                    components::FaviconSlot::new(
                        &theme,
                        ElementId::Name(format!("peek-loader-{}", favorite.title).into()),
                    )
                    .image(image)
                    .loading(badge_visual == PeekBadgeVisual::Loading)
                    .gutter(false),
                )
        });
        let tile = div()
            .id(ElementId::Name(
                match &identity {
                    FavoriteIdentity::Live(key) => format!("pinned-{}", key.uuid()),
                    FavoriteIdentity::Saved(key) => {
                        format!("saved-favorite-{}", key.uuid())
                    }
                }
                .into(),
            ))
            .group("favorite-tile")
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(components::FAVORITE_TILE_HEIGHT))
            .rounded(px(components::FAVORITE_TILE_RADIUS))
            // The plate is a squircle path (crate::squircle), not a quad bg.
            // Active tab rests one alpha step up; hover meets it there and
            // both read on light and dark fills (the steps are alpha-only,
            // so the lighten/darken direction is preserved). Hover REPLACES
            // the rest fill (visibility swap), never stacks on it.
            .map(|tile| {
                let radius = px(components::FAVORITE_TILE_RADIUS);
                let tile = if is_active {
                    tile.child(crate::squircle::plate(
                        radius,
                        Some(style.fill_active),
                        None,
                    ))
                } else {
                    tile.child(crate::squircle::rest_plate(
                        "favorite-tile",
                        radius,
                        Some(style.fill),
                        None,
                    ))
                    .child(crate::squircle::hover_plate(
                        "favorite-tile",
                        radius,
                        Some(style.fill_hover),
                        None,
                    ))
                };
                // The favicon-derived stroke is the ACTIVE indicator, and the
                // only outline a tile ever wears. Achromatic favicons have no
                // usable border stops, so active falls back to the ring
                // color (favicon-normalized, else accent): an active tile is
                // never outline-less.
                if !is_active {
                    tile
                } else if style.border_colors.is_empty() {
                    tile.child(crate::squircle::palette_stroke(
                        radius,
                        px(components::FAVORITE_TILE_BORDER_WIDTH),
                        vec![style.ring],
                    ))
                } else {
                    tile.child(crate::squircle::palette_stroke(
                        radius,
                        px(components::FAVORITE_TILE_BORDER_WIDTH),
                        style.border_colors.clone(),
                    ))
                }
            })
            // No `.active()` pressed fill, same rationale as sidebar_row:
            // activating a tile hands focus to the web contents, so the
            // mouse-up that clears the pressed state may never reach GPUI
            // and the fill would stick.
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    // Cmd-click DEMOTES a loaded favourite: the instance
                    // becomes an ordinary tab in the space with its page
                    // state intact, and the tile stays put, unbound. Only a
                    // BOUND row can demote (`favorite_demote_target`), and a
                    // loaded favourite is always a Saved tile — the gesture
                    // must therefore return BEFORE the drag machine arms:
                    // its click-up completes SavedFavorite clicks as
                    // activate with no modifier check (frame/drag.rs), which
                    // would reopen the instance this event just moved.
                    if let Some(target) =
                        favorite_demote_target(&favorite_for_drag, event.modifiers.platform)
                    {
                        this.bridge.emit(HostEvent::FavoriteDemoted { target });
                        cx.notify();
                        return;
                    }
                    if let FavoriteIdentity::Live(tab_key) = &click_identity {
                        // Plain click (cmd or not — a Live tile has nothing
                        // to demote): select the pinned tab.
                        this.bridge.emit(HostEvent::TabSelected {
                            target: tab_key.clone(),
                        });
                    }
                    let identity = match &favorite_for_drag.identity {
                        FavoriteIdentity::Live(key) => {
                            crate::state::DragIdentity::Live(key.clone())
                        }
                        FavoriteIdentity::Saved(key) => {
                            crate::state::DragIdentity::Saved(key.clone())
                        }
                    };
                    cx.emit(SidebarEvent::BeginTabDrag {
                        identity,
                        title: favorite_for_drag.title.clone(),
                        url: favorite_for_drag.url.clone(),
                        favicon_png: favorite_for_drag.favicon_png.clone(),
                        source: match &favorite_for_drag.identity {
                            FavoriteIdentity::Live(_) => crate::state::DragSource::Favorites,
                            FavoriteIdentity::Saved(_) => crate::state::DragSource::SavedFavorite,
                        },
                        position: event.position,
                    });
                    cx.notify();
                }),
            )
            .when_some(live_tab_target, |tile, target| {
                tile.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.bridge.emit(HostEvent::TabContextRequested {
                            target: target.clone(),
                        });
                    }),
                )
            })
            // Tile: centered, no row gutter.
            .child({
                let image = if favorite.is_loading {
                    None
                } else {
                    favorite
                        .favicon_png
                        .as_ref()
                        .map(|png| self.cached_image(png))
                };
                components::FaviconSlot::new(
                    &theme,
                    ElementId::Name(
                        match &favicon_identity {
                            FavoriteIdentity::Live(key) => {
                                format!("favicon-loader-{}", key.uuid())
                            }
                            FavoriteIdentity::Saved(key) => {
                                format!("saved-favorite-loader-{}", key.uuid())
                            }
                        }
                        .into(),
                    ),
                )
                .image(image)
                .loading(favorite.is_loading)
                .gutter(false)
            })
            .children(peek_badge);
        // Wrapper: spacing-only. It keeps the historical gap + border
        // GEOMETRY (so the cell metrics never changed) but the border no
        // longer paints for any state — the active indicator is the tile's
        // own favicon stroke above, and painting here too was the doubled
        // outline. `flex_1` is what stretches each cell to fill its row (the
        // grid fill contract).
        div()
            .flex_1()
            .min_w(px(0.0))
            .p(px(components::FAVORITE_RING_GAP))
            .border(px(components::FAVORITE_RING_WIDTH))
            .rounded(px(components::FAVORITE_RING_RADIUS))
            .border_color(gpui::transparent_black())
            .when(preview, |cell| cell.opacity(0.35))
            .child(tile)
    }
}

impl SidebarView {
    /// One space's full sidebar column — favorites grid, space header +
    /// saved rows, reading list, the divider, New Tab, and the Today
    /// list: everything that visually belongs to ONE space, the unit the
    /// swipe sheet slides. `space` is `None` only before the host has pushed
    /// any spaces (the column skeleton still renders, empty). The role
    /// decides interactivity: [`ColumnRole::Active`] keeps every behavior
    /// (drop-zone probes, drag arming, rename editors, row birth/death
    /// animation); [`ColumnRole::Neighbor`] is display-only — no probes
    /// (they would fight over the shared [`DragUi`] bounds cells; the zone
    /// bounds in the cell are the active column's), no rename editors, and
    /// the sheet's event shield keeps its listeners inert.
    fn render_space_column(
        &mut self,
        space: Option<&crate::state::Space>,
        role: ColumnRole,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // Per-column ink: the column renders with ITS
        // space's resolved theme, not the shared cell — mid-swipe the shared
        // cell holds the progress-BLENDED frame theme, and a column adopting
        // it used to re-ink the still-source-colored tab area with the
        // destination's text ramp the moment the fingers touched down. The
        // override feeds every column-scoped helper via `theme_tokens` and
        // is cleared before the element is returned (the build below is
        // eager, so all reads happen under it). Steady state — one column,
        // the active space, no transition — resolves to exactly the tokens
        // the shared cell carries.
        self.column_theme = space.map(|space| Theme::resolve(&space.theme));
        let theme = self.theme_tokens();
        let interactive = role == ColumnRole::Active;
        let sealed = self.state.borrow().durable_surfaces_refused;
        let bar_height = theme.metrics.top_bar_height;
        let space_id = space.map(|space| space.id);

        // Per-column data: THIS space's rows out of the profile-union pools
        // (T1's space tagging); the reading list is per-profile and renders
        // unfiltered in every column.
        let (active_tab_id, tabs, saved_tabs, visible_saved, sidebar_width) = {
            let state = self.state.borrow();
            let tabs: Vec<crate::state::Tab> = space_id
                .map(|id| state.today_tabs(id).cloned().collect())
                .unwrap_or_default();
            // The Saved section's on-screen rows: the folder-collapse-aware
            // walk shared with the drag machine (state.rs), paired with row
            // clones for rendering.
            let visible_saved: Vec<(crate::state::VisibleSavedRow, crate::state::SavedTab)> =
                if sealed {
                    Vec::new()
                } else {
                    space_id
                        .map(|id| {
                            state
                                .visible_saved_rows(id)
                                .into_iter()
                                .map(|row| (row, state.saved_tabs[row.index].clone()))
                                .collect()
                        })
                        .unwrap_or_default()
                };
            (
                state.active_tab_id.clone(),
                tabs,
                if sealed {
                    Vec::new()
                } else {
                    state.saved_tabs.clone()
                },
                visible_saved,
                // The PERSISTED width, never the effective/transition width:
                // the column lays out at full width inside the root's
                // animated clip (frame.rs) so a collapse slides it out
                // instead of reflowing it.
                state.sidebar_width,
            )
        };
        // Root-mirrored palette mode (the New Tab button's active state)
        // belongs to the window's REAL column; a display column is at rest.
        let palette_mode = if interactive {
            self.palette_mode
        } else {
            PaletteMode::Closed
        };
        let favorites_hint_dismissed =
            BROWSER.with(|browser| browser.borrow().favorites_hint_dismissed);

        // Hairline scroll indicators (Active column only): targets are the
        // paint probe's derived facts (content above / below the viewport);
        // a flip restamps the fade Instant and the ~120ms ease runs toward
        // the new target. The clock pumps frames only while a fade is
        // mid-flight — steady state costs nothing.
        let (hairline_top_alpha, hairline_bottom_alpha) = if interactive {
            let (top_target, bottom_target) = self.hairline_targets.get();
            let now = std::time::Instant::now();
            if top_target != self.hairline_top.0 {
                self.hairline_top = (top_target, now);
            }
            if bottom_target != self.hairline_bottom.0 {
                self.hairline_bottom = (bottom_target, now);
            }
            let reduce_motion = cx.reduce_motion();
            let fade = |(visible, since): (bool, std::time::Instant)| {
                let t = eased_out_cubic(super::motion_progress(
                    since,
                    HAIRLINE_FADE_MS,
                    reduce_motion,
                ));
                if visible { t } else { 1.0 - t }
            };
            let fading = |view: &SidebarView| {
                view.hairline_top.1.elapsed().as_millis() < HAIRLINE_FADE_MS as u128 + 20
                    || view.hairline_bottom.1.elapsed().as_millis() < HAIRLINE_FADE_MS as u128 + 20
            };
            if fading(self) {
                self.hairline_clock
                    .ensure_running(cx, move |view| fading(view));
            }
            (fade(self.hairline_top), fade(self.hairline_bottom))
        } else {
            (0.0, 0.0)
        };

        // Zone-hover flags for the live drag (bounds are last paint's — one
        // frame of lag is imperceptible). The drag itself is root-owned; its
        // state lives in the shared [`DragUi`] cell. A Neighbor column never
        // reads it: the zone bounds in the cell are the active column's.
        let (
            dragging_regular,
            drag_over_favorites,
            drag_over_saved,
            (drag_insert_slot, saved_insert_slot),
            (saved_folder_target, favorite_preview),
        ) = if interactive {
            let ui = self.drag_ui.borrow();
            match ui.tab_drag.as_ref().filter(|drag| drag.active) {
                Some(drag) => (
                    drag.source == crate::state::DragSource::List,
                    ui.favorites_zone_bounds
                        .is_some_and(|bounds| bounds.contains(&drag.position)),
                    // The saved target is the fixed header ∪ the rows zone;
                    // the rows live in scroll-content space, so their hit is
                    // clipped by the scroll viewport — mirrors drag.rs.
                    ui.saved_header_bounds
                        .is_some_and(|bounds| bounds.contains(&drag.position))
                        || (ui
                            .saved_zone_bounds
                            .is_some_and(|bounds| bounds.contains(&drag.position))
                            && ui
                                .scroll_viewport_bounds
                                .is_none_or(|viewport| viewport.contains(&drag.position))),
                    (ui.drag_insert_slot, ui.saved_insert_slot),
                    (
                        ui.saved_folder_target.clone(),
                        // Favorites reorder preview: (dragged tile id,
                        // place-at slot) while a favorite tile drags inside
                        // its zone — the grid renders the dragged tile AT
                        // the slot, dimmed, so the tiles reflow live to the
                        // committed arrangement.
                        ui.favorite_insert_slot.map(|slot| {
                            let identity = match &drag.identity {
                                crate::state::DragIdentity::Live(key) => {
                                    crate::state::FavoriteTile::Live(key.clone())
                                }
                                crate::state::DragIdentity::Saved(key) => {
                                    crate::state::FavoriteTile::Saved(key.key())
                                }
                            };
                            (identity, slot)
                        }),
                    ),
                ),
                None => (false, false, false, (None, None), (None, None)),
            }
        } else {
            (false, false, false, (None, None), (None, None))
        };
        let own_state = Rc::as_ptr(&self.state);
        let other_active_tabs: Vec<crate::state::TabKey> = WINDOWS.with(|windows| {
            windows
                .borrow()
                .entries()
                .filter(|entry| !std::ptr::eq(Rc::as_ptr(&entry.state), own_state))
                .filter_map(|entry| {
                    entry
                        .state
                        .try_borrow()
                        .ok()
                        .and_then(|s| s.active_tab_id.clone())
                })
                .collect()
        });

        // Persistent tabs have two presentation strata. `is_favorite` rows
        // stay in the Favorite grid even with no WebContents; the Saved
        // section renders `visible_saved` (the folder-aware walk above).
        let saved_favorites: Vec<crate::state::SavedTab> = saved_tabs
            .into_iter()
            .filter(|saved| Some(saved.space_id) == space_id && saved.is_favorite)
            .collect();
        let saved_visibility = {
            let t = self.saved_clock.progress(170.0);
            if t < 1.0 {
                let eased = eased_out_cubic(t);
                if self.saved_collapsed {
                    1.0 - eased
                } else {
                    eased
                }
            } else if self.saved_collapsed {
                0.0
            } else {
                1.0
            }
        };

        // Favourites are durable rows only: a host-pinned tab is an
        // ordinary row, so no Live tile is ever built and `pinned` stays empty.
        let (pinned, regular): (Vec<&crate::state::Tab>, Vec<_>) =
            (Vec::new(), tabs.iter().collect());
        // ONE merge. [`WindowState::favorite_tiles`] is the authority on grid
        // order. This was a second hand-maintained copy of that walk, carrying
        // a comment asking the two to stay in lockstep; a rule with two
        // implementations is a rule that eventually disagrees with itself.
        // Now the grid render, the drag machine's reorder slots, and the
        // visible order Cmd+1..9 addresses all index the SAME list, so they
        // cannot drift. This render only attaches presentation to each
        // identity the authority yields.
        //
        // A sealed (Incognito) window has no favourites grid at all, so the
        // walk is skipped rather than filtered: `favorite_tiles` reads the
        // durable rows, which a sealed window must not surface.
        let mut favorites: Vec<FavoriteItem> = {
            let state = self.state.borrow();
            let tiles = if sealed {
                Vec::new()
            } else {
                space_id
                    .map(|id| state.favorite_tiles(id))
                    .unwrap_or_default()
            };
            tiles
                .into_iter()
                .filter_map(|tile| {
                    // One row lookup for both strata: the Peek badge lives on
                    // the row domain regardless of whether the instance is
                    // loaded.
                    let row = favorite_row(&saved_favorites, &tile);
                    match tile {
                        crate::state::FavoriteTile::Live(key) => {
                            let tab = pinned.iter().find(|tab| tab.key == key)?;
                            Some(FavoriteItem {
                                is_active: Some(&tab.key) == active_tab_id.as_ref(),
                                identity: FavoriteIdentity::Live(key),
                                title: tab.title.clone(),
                                url: tab.url.clone(),
                                favicon_png: tab.favicon_png.clone(),
                                is_loading: tab.is_loading,
                                has_peek: row.is_some_and(|row| row.has_peek),
                                peek_is_loading: row.is_some_and(|row| row.peek_is_loading),
                                peek_favicon_png: row.and_then(|row| row.peek_favicon_png.clone()),
                                // A Live tile is row-unbound by the Today
                                // rule: nothing to demote.
                                demote_target: None,
                            })
                        }
                        crate::state::FavoriteTile::Saved(_) => {
                            let saved = row?;
                            Some(FavoriteItem {
                                identity: FavoriteIdentity::Saved(saved.target()),
                                title: saved.title.clone(),
                                url: saved.url.clone(),
                                // Bound row ⇒ cmd-click demotes this exact
                                // live instance.
                                demote_target: saved.tab_key.clone(),
                                // Same derivation as the Saved rows: a favourite
                                // promoted while its page was still loading has no
                                // cached bytes for its URL, and the icon that
                                // arrives afterwards arrives on the LIVE instance.
                                favicon_png: state.saved_favicon(saved),
                                is_loading: false,
                                // A tile is lit when THIS window displays the
                                // instance its row binds. Derived from the same two
                                // facts the Saved rows use; the host no longer
                                // computes a per-tile `is_active`.
                                is_active: crate::state::saved_row_is_active(
                                    saved,
                                    active_tab_id.as_ref(),
                                ),
                                has_peek: saved.has_peek,
                                peek_is_loading: saved.peek_is_loading,
                                peek_favicon_png: saved.peek_favicon_png.clone(),
                            })
                        }
                    }
                })
                .collect()
        };
        // Live reorder preview (favorites drag-reorder): while a favorite
        // tile drags inside its zone, render the dragged tile AT the preview
        // slot, dimmed — the other tiles reflow to exactly the arrangement
        // the drop commits (the Today list's reorder feel, in grid form).
        let mut favorite_preview_ix: Option<usize> = None;
        if let Some((drag_id, slot)) = favorite_preview
            && let Some(cur) =
                favorites
                    .iter()
                    .position(|favorite| match (&favorite.identity, &drag_id) {
                        (
                            FavoriteIdentity::Live(key),
                            crate::state::FavoriteTile::Live(drag_key),
                        ) => key == drag_key,
                        (
                            FavoriteIdentity::Saved(id),
                            crate::state::FavoriteTile::Saved(drag_id),
                        ) => id.matches_key(drag_id),
                        _ => false,
                    })
        {
            let item = favorites.remove(cur);
            let at = slot.min(favorites.len());
            favorites.insert(at, item);
            favorite_preview_ix = Some(at);
        }
        // Favorite-tile palette pass: resolve each pinned favicon's 1..=4
        // dominant colors once, cached by decoded-image content id (the cache
        // is shared across columns — identical favicons resolve once).
        // `use_render_image` rides the same asset decode the tiles' img()
        // elements use; a favicon still decoding contributes no palette THIS
        // frame — use_asset notifies this view when the decode lands, and
        // the next render picks the color up.
        let tile_palettes: Vec<Vec<gpui::Hsla>> = {
            let mut palettes = Vec::with_capacity(favorites.len());
            for favorite in &favorites {
                let mut palette = Vec::new();
                if let Some(png) = favorite_palette_png(favorite) {
                    let image = self.favicon_cache.get_or_insert(png);
                    let image_id = image.id();
                    if let Some(cached) = self.tile_palettes.get(&image_id) {
                        palette.clone_from(cached);
                    } else {
                        if let Some(decoded) = image.use_render_image(window, cx) {
                            palette = components::favicon_palette(&decoded);
                            if self.tile_palettes.len() > 256 {
                                self.tile_palettes.clear();
                            }
                            self.tile_palettes.insert(image_id, palette.clone());
                        }
                    }
                }
                palettes.push(palette);
            }
            palettes
        };
        let favorites_card =
            !sealed && favorites.is_empty() && (!favorites_hint_dismissed || dragging_regular);
        let show_favorites = !favorites.is_empty() || favorites_card;

        let column = div()
            .size_full()
            .flex()
            .flex_col()
            .pt(bar_height)
            .px(theme.space.md)
            // Drag-zone probe (Active column only, like the drop-zone
            // probes): a zero-height in-flow marker whose top edge is where
            // the sidebar's first content element (favorites grid or space
            // header) begins — the bottom of window-drag zone 1.
            .when(interactive, |col| {
                col.child(drag_regions::drag_region_flow_probe(
                    self.drag_regions.clone(),
                    drag_regions::DragProbe::SidebarContentTop,
                ))
            })
            .when(show_favorites, |sidebar| {
                let hovered = drag_over_favorites && dragging_regular;
                let mut zone = div()
                    .relative()
                    .mb(theme.space.md)
                    .rounded(theme.radius.md)
                    .when(interactive, |zone| zone.child(self.drop_zone_probe(1)));
                if favorites.is_empty() {
                    zone = zone.child(self.render_favorites_card(hovered, cx));
                } else {
                    let gap = f32::from(theme.space.xs);
                    let inset = components::sidebar_gutter_inset(&theme);
                    let available = f32::from(sidebar_width)
                        - 2.0 * f32::from(theme.space.md)
                        - 2.0 * f32::from(inset);
                    let row_sizes =
                        components::favorites_grid_rows(favorites.len(), available, gap);
                    let mut tiles = favorites.iter().zip(tile_palettes.iter()).enumerate();
                    let mut grid = div()
                        .flex()
                        .flex_col()
                        .gap(theme.space.xs)
                        .p(inset)
                        .rounded(theme.radius.md)
                        .children(row_sizes.into_iter().map(|row_len| {
                            div().flex().gap(theme.space.xs).children(
                                tiles
                                    .by_ref()
                                    .take(row_len)
                                    .map(|(ix, (favorite, palette))| {
                                        self.render_favorite_tab(
                                            favorite,
                                            palette,
                                            favorite_preview_ix == Some(ix),
                                            cx,
                                        )
                                    }),
                            )
                        }));
                    // No armed outline on the grid: it simply
                    // lights up under the dragged tab.
                    if hovered {
                        grid = grid.bg(theme.surface_active);
                    }
                    zone = zone.child(grid);
                }
                sidebar.child(zone)
            })
            // Space header (FIXED chrome, like the favorites grid above it):
            // dropping a tab on it saves the tab (zone 4 — the saved rows,
            // zone 2, live at the top of the scroll region beneath).
            .when_some(space.cloned(), |col, space| {
                col.child(
                    div()
                        .relative()
                        .when(interactive, |el| el.child(self.drop_zone_probe(4)))
                        .child(self.render_space_header(
                            &space,
                            role,
                            sealed,
                            !visible_saved.is_empty(),
                            drag_over_saved && dragging_regular,
                            cx,
                        )),
                )
            })
            // THE SCROLL REGION: everything between the fixed space header
            // and the fixed spaces rail — saved rows, reading list,
            // divider, New Tab, Today list — scrolls as ONE surface. The
            // outer wrapper is the viewport (relative, for the hairline
            // indicators and the paint probes); the inner stateful column
            // owns the scroll, tracked by `scroll_handle` on the Active
            // column. While the swipe sheet is live the region keeps its
            // tracked offset but drops to overflow_hidden so wheel deltas
            // cannot scroll a column riding under the finger; a Neighbor
            // column is display-only and always overflow_hidden (top).
            .child({
                let swipe_live = self.swipe_ui.borrow().is_some();
                let scroll = div()
                    .id("space-scroll")
                    .size_full()
                    .flex()
                    .flex_col()
                    .map(|scroll| {
                        if interactive {
                            let scroll = scroll.track_scroll(&self.scroll_handle);
                            if swipe_live {
                                scroll.overflow_hidden()
                            } else {
                                scroll.overflow_y_scroll()
                            }
                        } else {
                            scroll.overflow_hidden()
                        }
                    })
                    .when_some(
                        (!sealed).then(|| space.cloned()).flatten(),
                        |col, _space| {
                            let mut rows: Vec<gpui::AnyElement> = Vec::new();
                            // One house-grid step of plate inset per folder
                            // depth; the row plates (and their gutter geometry)
                            // shift right whole, keeping the shared gutter line
                            // per level.
                            let indent_step = f32::from(theme.space.md);
                            for (ix, (fact, saved_tab)) in visible_saved.iter().enumerate() {
                                if saved_insert_slot == Some(ix) {
                                    rows.push(self.render_insert_line().into_any_element());
                                }
                                let row: gpui::AnyElement = if fact.is_folder {
                                    self.render_saved_folder_row(
                                        saved_tab,
                                        fact.collapsed,
                                        fact.child_count,
                                        saved_folder_target.as_ref().is_some_and(|target| {
                                            target.matches_key(&saved_tab.key)
                                        }),
                                        cx,
                                    )
                                    .into_any_element()
                                } else {
                                    self.render_saved_tab_row(saved_tab, cx).into_any_element()
                                };
                                if fact.depth > 0 {
                                    rows.push(
                                        div()
                                            .pl(px(fact.depth as f32 * indent_step))
                                            .child(row)
                                            .into_any_element(),
                                    );
                                } else {
                                    rows.push(row);
                                }
                            }
                            if saved_insert_slot == Some(visible_saved.len()) {
                                rows.push(self.render_insert_line().into_any_element());
                            }
                            // No trailing padding on the zone: the divider's own
                            // symmetric my(sm) is the ONLY spacing above the HR,
                            // so the last-row→HR distance equals the HR→New Tab
                            // distance in every state (expanded, collapsed,
                            // empty) instead of stacking a zone pad on top.
                            let mut zone = div()
                                .relative()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .rounded(theme.radius.md)
                                .when(interactive, |el| el.child(self.drop_zone_probe(2)))
                                .child({
                                    let visibility = if dragging_regular {
                                        1.0
                                    } else {
                                        saved_visibility
                                    };
                                    let row_height = f32::from(theme.metrics.sidebar_row_height);
                                    div()
                                        .flex()
                                        .flex_col()
                                        .h(px(row_height * visible_saved.len() as f32 * visibility))
                                        .opacity(visibility)
                                        .overflow_hidden()
                                        .children(rows)
                                });
                            if drag_over_saved && dragging_regular {
                                zone = zone.bg(theme.surface_active);
                            }
                            col.child(zone)
                        },
                    )
                    .when(!sealed, |col| {
                        col.child(self.render_reading_list_section(cx))
                    })
                    .child(
                        div()
                            .flex_none()
                            .h(px(1.0))
                            .mx(components::sidebar_gutter_inset(&theme))
                            .my(theme.space.sm)
                            .bg(theme.border),
                    )
                    .child(self.render_new_tab_button(palette_mode, cx))
                    .child(self.render_today_list(
                        &regular,
                        active_tab_id.as_ref(),
                        &other_active_tabs,
                        drag_insert_slot,
                        interactive,
                        cx,
                    ));
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(scroll)
                    .when(interactive, |el| {
                        // Viewport probe (drop-zone clipping) + the hairline
                        // probe — both AFTER the scroll child so its prepaint
                        // has already clamped the offset / measured the
                        // extent this frame.
                        el.child(self.drop_zone_probe(5))
                            .child(self.hairline_probe())
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(1.0))
                                    .bg(theme.border)
                                    .opacity(hairline_top_alpha),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left_0()
                                    .right_0()
                                    .h(px(1.0))
                                    .bg(theme.border)
                                    .opacity(hairline_bottom_alpha),
                            )
                    })
            });
        // The column's element tree is fully built; drop the per-column
        // override so any later render work reads the shared cell again.
        self.column_theme = None;
        column
    }

    /// The Today (ephemeral) tab list: the regular rows with split pairs
    /// fused, arrival/departure row animation, and the drag insertion line.
    /// Lives at the bottom of the scroll region.
    fn render_today_list(
        &self,
        regular: &[&crate::state::Tab],
        active_tab_id: Option<&crate::state::TabKey>,
        other_active_tabs: &[crate::state::TabKey],
        drag_insert_slot: Option<usize>,
        interactive: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let reduce_motion = cx.reduce_motion();
        {
            // Today list. While a List drag hovers it, a
            // thin line marks the insertion slot.
            // Split members render ADJACENT (registry
            // order doesn't track the native tab-strip
            // reorder): the group's second member is
            // pulled up under the first.
            let regular: Vec<&crate::state::Tab> = {
                let mut ordered = Vec::with_capacity(regular.len());
                let mut used: std::collections::HashSet<crate::state::TabKey> =
                    std::collections::HashSet::new();
                for tab in regular.iter().copied() {
                    if used.contains(&tab.key) {
                        continue;
                    }
                    used.insert(tab.key.clone());
                    ordered.push(tab);
                    if tab.split_group != 0
                        && let Some(partner) = regular.iter().copied().find(|t| {
                            t.split_group == tab.split_group
                                && t.key != tab.key
                                && !used.contains(&t.key)
                        })
                    {
                        used.insert(partner.key.clone());
                        ordered.push(partner);
                    }
                }
                ordered
            };
            let mut rows: Vec<gpui::AnyElement> = Vec::new();
            // §3.1 departures: rows that just closed
            // collapse shut at their former index — the
            // reverse of the arrival breathe (100ms
            // EASE_IN_CUBIC, ink leads out).
            let mut dying: Vec<(usize, f32, crate::state::Tab)> = self
                .row_dying
                .values()
                .map(|(died, ix, tab)| {
                    let t = super::motion_progress(*died, 100.0, reduce_motion);
                    (*ix, t, tab.clone())
                })
                .collect();
            dying.sort_by_key(|(ix, _, _)| *ix);
            let row_h = f32::from(theme.metrics.sidebar_row_height);
            let push_ghost = |rows: &mut Vec<gpui::AnyElement>, t: f32, tab: &crate::state::Tab| {
                let e = t * t * t;
                let op = (1.0 - t / 0.4).clamp(0.0, 1.0);
                rows.push(
                    div()
                        .h(px(row_h * (1.0 - e)))
                        .overflow_hidden()
                        .opacity(op)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(row_h))
                                // Same CONTENT inset as the live rows
                                // (their mx gutter + px sums to md)
                                // so the ghost never shifts during
                                // its collapse.
                                .px(theme.space.md)
                                .text_size(theme.text.sidebar_row)
                                .text_color(theme.ink(InkRole::RowTitleInactive))
                                .child(self.render_favicon_slot(tab, true))
                                .child(
                                    div()
                                        .flex_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(tab.title.clone()),
                                ),
                        )
                        .into_any_element(),
                );
            };
            let mut skip_next = false;
            for (ix, tab) in regular.iter().enumerate() {
                while dying.first().is_some_and(|(dix, _, _)| *dix <= ix) {
                    let (_, t, dead) = dying.remove(0);
                    push_ghost(&mut rows, t, &dead);
                }
                if skip_next {
                    skip_next = false;
                    continue;
                }
                if drag_insert_slot == Some(ix) {
                    rows.push(self.render_insert_line().into_any_element());
                }
                let viewed_elsewhere = other_active_tabs.contains(&tab.key);
                // Split pair: two contiguous same-group
                // rows fuse into one plate+rail object; the
                // top row is the LEFT pane.
                if tab.split_group != 0
                    && regular
                        .get(ix + 1)
                        .is_some_and(|next| next.split_group == tab.split_group)
                {
                    let next = regular[ix + 1];
                    let top = self
                        .render_tab(tab, active_tab_id, viewed_elsewhere, ix, cx)
                        .into_any_element();
                    let bottom_viewed = other_active_tabs.contains(&next.key);
                    let bottom = self
                        .render_tab(next, active_tab_id, bottom_viewed, ix + 1, cx)
                        .into_any_element();
                    rows.push(self.render_split_pair(
                        tab.split_group,
                        tab.key.clone(),
                        top,
                        bottom,
                        cx,
                    ));
                    skip_next = true;
                    continue;
                }
                let row = self
                    .render_tab(tab, active_tab_id, viewed_elsewhere, ix, cx)
                    .into_any_element();
                // §3.1: a freshly-arrived row breathes open —
                // height 0→28 (eased), ink fades in on the
                // back 60% so structure leads, title follows.
                let born = self
                    .row_born
                    .get(&tab.key)
                    .map(|born| super::motion_progress(*born, 140.0, reduce_motion));
                match born {
                    Some(t) if t < 1.0 => {
                        let e = eased_out_cubic(t);
                        let row_h = f32::from(theme.metrics.sidebar_row_height);
                        let op = ((e - 0.4) / 0.6).clamp(0.0, 1.0);
                        rows.push(
                            div()
                                .h(px(row_h * e))
                                .overflow_hidden()
                                .opacity(op)
                                .child(row)
                                .into_any_element(),
                        );
                    }
                    _ => rows.push(row),
                }
            }
            for (_, t, dead) in dying {
                push_ghost(&mut rows, t, &dead);
            }
            if drag_insert_slot == Some(regular.len()) {
                rows.push(self.render_insert_line().into_any_element());
            }
            // Content-sized inside the scroll region (flex_none: scroll
            // children must never compress to fit the viewport). Drops in
            // the empty run beneath the last row still append — drag.rs
            // treats everything below the zone's top, clipped by the
            // scroll viewport, as the Today target.
            div()
                .id("tab-list")
                .role(gpui::Role::TabList)
                .aria_label("Tabs")
                .relative()
                .flex_none()
                .flex()
                .flex_col()
                // Leading pad = the list's own inter-row gap: New Tab is
                // a row of this list rhythm-wise, so its distance to the
                // first tab row equals the tab rows' spacing (the HR's
                // my(sm) above New Tab is the section break).
                .pt(px(1.0))
                .gap(px(1.0))
                .when(interactive, |el| el.child(self.drop_zone_probe(3)))
                .children(rows)
        }
    }
}

/// The sheet's positioned slot for one space column: sidebar-width, full
/// sheet height, keyed by space id so interior element state survives the
/// display-to-interactive handoff when a committed neighbor becomes the
/// active column.
fn column_slot(space_id: uuid::Uuid, width: gpui::Pixels, left: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(ElementId::Name(format!("space-col-{space_id}").into()))
        .absolute()
        .top_0()
        .bottom_0()
        .w(width)
        .left(px(left))
}

fn draft_column_slot(width: gpui::Pixels, left: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id("space-draft-col")
        .absolute()
        .top_0()
        .bottom_0()
        .w(width)
        .left(px(left))
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reduce_motion = cx.reduce_motion();
        // (The library exit-slide drain runs at the top of the ROOT render —
        // the root paints every window redraw, while this view unmounts
        // whenever the sidebar hides. By the time this render runs, a
        // finished exit has already been drained; `lib_shift` below only ever
        // sees t < 1.)

        // Scoped borrows, cloned out: no RefCell borrow may live across the
        // listeners built below. This is the SHARED (root-written,
        // progress-blended mid-transition) theme — right for everything
        // outside the sheet's columns: backdrop, rail, the library-slide
        // card. The columns themselves re-resolve per space inside
        // `render_space_column` (per-column ink).
        let theme = self.theme.borrow().clone();
        // For slicing the window-space frame gradient (the library-slide
        // card below; the sidebar view spans the full window height, so its
        // own backdrop needs no slicing).
        let viewport_height = window.viewport_size().height;

        // The active space is PER-WINDOW (windows can host different
        // profiles); only the space list is global. Everything column-scoped
        // — tabs, saved, drag-zone flags, favorite tints — is read
        // inside [`Self::render_space_column`], once per column the sheet
        // shows this frame.
        let (active_space_id, sidebar_width, sealed_space, durable_surfaces_refused) = {
            let state = self.state.borrow();
            // Persisted width, not effective: the view fills the root's
            // fixed full-width wrapper inside the animated collapse clip
            // (slide, never squish — frame.rs), so column layout must not
            // track the transition width.
            (
                state.active_space_id,
                state.sidebar_width,
                state.sealed_space.clone(),
                state.durable_surfaces_refused,
            )
        };
        let sealed = durable_surfaces_refused;
        let spaces = if sealed {
            sealed_space.into_iter().collect()
        } else {
            BROWSER.with(|browser| browser.borrow().spaces.clone())
        };
        let (draft_presentation, draft_command_open) = {
            let controller = self.space_draft.borrow();
            (controller.presentation(), controller.is_open())
        };
        let draft_presented = draft_presentation.is_some();
        self.sync_space_rail_reveal(
            &spaces,
            active_space_id,
            draft_presented,
            f32::from(sidebar_width),
            &theme,
            cx,
        );

        // Discrete space-switch slide: the host's active-space push armed
        // `WindowState::space_slide` with the rail-order direction (lib.rs);
        // the root's shared clock paces it and drains it at t>=1
        // (frame.rs, SPACE_SLIDE_MS). This view replays the swipe sheet's
        // two-column slide from it — pure presentation, the switch itself
        // already committed through the normal SpaceSelected/service path
        // before the push arrived.
        let space_slide = self.state.borrow().space_slide;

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
            self.scroll_handle.set_offset(gpui::Point::default());
            self.hairline_targets.set((false, false));
            let settled = std::time::Instant::now()
                - std::time::Duration::from_millis(HAIRLINE_FADE_MS as u64 + 30);
            self.hairline_top = (false, settled);
            self.hairline_bottom = (false, settled);
        }

        // Swipe-sheet snapshot: anchor + display progress, under a scoped
        // borrow. The machine (begin/move/release/settle/commit) lives on
        // the root — frame/swipe.rs; this view only reads the shared cell to
        // place the sheet's columns and blend the rail.
        let sheet_swipe: Option<(uuid::Uuid, f32)> = self
            .swipe_ui
            .borrow()
            .as_ref()
            .map(|swipe| (swipe.anchor, swipe.display_progress()));
        let swipe_live = sheet_swipe.is_some();

        // Resolve the discrete slide's columns for this frame: (outgoing
        // space, direction, eased progress). None once drained, when the
        // outgoing space vanished from the registry, or while a swipe sheet
        // is live (the gesture owns the sheet; the swipe-commit push never
        // arms `space_slide` anyway).
        if !space_slide.is_some_and(|slide| {
            slide.from == crate::state::SpaceSlideSurface::Space
                && slide.to == crate::state::SpaceSlideSurface::Space
        }) {
            self.slide_from = None;
        }
        let discrete_slide: Option<(crate::state::Space, f32, f32)> = if swipe_live {
            None
        } else {
            space_slide.and_then(|slide| {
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
            })
        };
        let draft_slide = if swipe_live {
            None
        } else {
            space_slide.and_then(|slide| {
                if slide.from == slide.to {
                    return None;
                }
                let t = super::motion_progress(slide.started, super::SPACE_SLIDE_MS, reduce_motion);
                (t < 1.0).then(|| (slide, eased_out_cubic(t)))
            })
        };

        // §3.1 tab arrival: diff this frame's tab ids against last frame's to
        // find fresh arrivals, and stamp each with a birth Instant so its row
        // grows in. The first render only *seeds* the id set (no cascade on
        // launch); a burst of >8 arrivals (session restore) also seeds silently.
        if swipe_live || discrete_slide.is_some() {
            // T4 §5: while the swipe sheet (or the discrete slide replaying
            // it) is live the diff pass is suppressed — the sheet moves whole
            // columns, and a committed switch must not replay arrival
            // cascades over rows already on screen. Dropping the seeded flag
            // makes the first post-slide render re-seed `known_tab_ids` from
            // the current tabs silently.
            self.row_born.clear();
            self.row_dying.clear();
            self.tabs_seeded = false;
        } else {
            let tabs: Vec<crate::state::Tab> = {
                let state = self.state.borrow();
                active_space_id
                    .map(|id| state.today_tabs(id).cloned().collect())
                    .unwrap_or_default()
            };
            let now = std::time::Instant::now();
            let current: std::collections::HashSet<crate::state::TabKey> =
                tabs.iter().map(|t| t.key.clone()).collect();
            if self.tabs_seeded {
                let arrivals: Vec<crate::state::TabKey> = current
                    .iter()
                    .filter(|id| !self.known_tab_ids.contains(id))
                    .cloned()
                    .collect();
                if arrivals.len() <= 8 {
                    for id in arrivals {
                        self.row_born.insert(id, now);
                    }
                }
                // Departure twins: ids gone from the push collapse shut in
                // place from a last-frame snapshot (same burst guard — a
                // space switch must not play a cascade of funerals).
                let departures: Vec<crate::state::TabKey> = self
                    .known_tab_ids
                    .iter()
                    .filter(|id| !current.contains(id))
                    .cloned()
                    .collect();
                if departures.len() <= 8 {
                    for id in departures {
                        if let Some((ix, tab)) = self
                            .last_regular
                            .iter()
                            .enumerate()
                            .find(|(_, t)| t.key == id)
                            .map(|(ix, t)| (ix, t.clone()))
                        {
                            self.row_dying.insert(id, (now, ix, tab));
                        }
                    }
                }
            } else {
                self.tabs_seeded = true;
            }
            self.row_born
                .retain(|id, born| current.contains(id) && born.elapsed().as_millis() < 140);
            self.row_dying
                .retain(|_, (died, _, _)| died.elapsed().as_millis() < 100);
            self.last_regular = tabs.to_vec();
            self.known_tab_ids = current;
        }
        if !self.row_born.is_empty() || !self.row_dying.is_empty() {
            self.list_clock.ensure_running(cx, |view| {
                !view.row_born.is_empty() || !view.row_dying.is_empty()
            });
        } else {
            self.list_clock.stop();
        }

        // Caret blink: keep the loop alive while a caret surface (rename
        // editor / Downloads search) is up. Renames are host-seeded straight
        // into WindowState (FFI), so render is the reliable arming point.
        {
            let renaming = {
                let s = self.state.borrow();
                s.rename_space.is_some() || s.rename_tab.is_some() || s.rename_saved.is_some()
            };
            if renaming || self.downloads_panel.is_some() {
                self.ensure_caret_blink(cx);
            }
        }

        // Library slide clock: while the enter/exit slide runs, keep frames
        // coming; the exit is drained at t=1 by the ROOT render (see the note
        // at the top of this render).
        {
            let animating = {
                let s = self.state.borrow();
                match s.library.as_ref() {
                    Some(lib) => match lib.closing {
                        // The shift computation drains at t>=1; stay live a
                        // beat past 160 so that frame definitely renders.
                        Some(_) => lib.leg_progress(170.0) < 1.0,
                        None => lib.leg_progress(160.0) < 1.0,
                    },
                    None => false,
                }
            };
            if !animating {
                self.lib_clock.stop();
            } else {
                self.lib_clock.ensure_running(cx, |view| {
                    view.state
                        .borrow()
                        .library
                        .as_ref()
                        .map(|lib| lib.leg_progress(170.0) < 1.0)
                        .unwrap_or(false)
                });
            }
        }

        // Cloned out (not borrowed inline): the chain below takes `&mut
        // self` for the column renders, so no state Ref may span it.
        let library = self.state.borrow().library.clone();
        let media = self.state.borrow().media.clone();
        let fixed_footer_height = if sealed { 0.0 } else { SPACES_RAIL_HEIGHT }
            + if media.is_some() && !draft_presented {
                MEDIA_CHIP_HEIGHT
            } else {
                0.0
            };

        div()
            .id("sidebar-view")
            .role(gpui::Role::Navigation)
            .aria_label("Sidebar")
            // The second keyboard group, after the top bar's toolbar.
            .tab_group()
            .tab_index(1)
            .tab_stop(false)
            .relative()
            .size_full()
            // Grain backdrop, behind everything. The frame GRADIENT under
            // the sidebar is the underlay's full-window fill
            // — painting it here too would double its alpha — so the
            // sidebar column adds only its own material over it: the grain
            // overlay, the one thing the sidebar paints that the frame
            // elsewhere does not. During a swipe the underlay already paints
            // the BLENDED theme (the root morphs the frame theme in
            // |progress| and writes the shared cell both surfaces read), so
            // the sheet's columns ride over a continuously-correct fill.
            .child(div().absolute().inset_0().when(theme.grain > 0.0, |el| {
                el.child(components::grain_overlay(&theme))
            }))
            .when_some(library, |el, lib| el.child(self.render_library(&lib, cx)))
            // Chrome layer, above the backdrop: the swipe sheet (the
            // space column(s)) over a FIXED spaces rail. The library
            // enter/exit adds its rightward translate to the whole layer,
            // exactly as it shifted the old single column.
            .child({
                let lib_shift: f32 = {
                    let s = self.state.borrow();
                    // The LIBRARY panel width (>= LIBRARY_MIN_WIDTH), which
                    // is also this view's laid-out width while the library
                    // exists (the root's inner wrapper widens to it —
                    // frame.rs): the strip must slide the full layer width
                    // to clear the clip, and the slide rides the same
                    // LIBRARY_SLIDE_MS clock as the width ease in
                    // `effective_sidebar_width`, so strip exit and island
                    // reflow arrive together.
                    let w = f32::from(s.sidebar_width).max(crate::state::LIBRARY_MIN_WIDTH);
                    let slide_ms = crate::state::LIBRARY_SLIDE_MS;
                    match s.library.as_ref() {
                        Some(lib) => match lib.closing {
                            // t>=1 never renders: the root's top-of-
                            // render drain removed it already.
                            Some(_) => {
                                let t = lib.leg_progress(slide_ms);
                                // Strip arrives back: ease-out of the
                                // return leg.
                                w * (1.0 - eased_out_cubic(t))
                            }
                            None => {
                                let t = lib.leg_progress(slide_ms);
                                w * eased_out_cubic(t)
                            }
                        },
                        None => 0.0,
                    }
                };
                let w = f32::from(sidebar_width);

                // The sheet: the space column(s), clipped above the rail.
                // Steady state (no swipe) is exactly one column at offset 0
                // — zero cost. While a swipe is live the LEFT column is the
                // swipe's ANCHOR space — which may differ from
                // active_space_id once a commit lands mid-settle; keying the
                // sheet off the anchor is what makes that handoff jump-free
                // — and the rail-order neighbor in the gesture's direction
                // rides in at one sidebar-width offset.
                let mut sheet = div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top_0()
                    .bottom(px(fixed_footer_height))
                    .overflow_hidden();
                if let Some((slide, eased)) = draft_slide {
                    let active_space = spaces
                        .iter()
                        .find(|space| Some(space.id) == active_space_id)
                        .cloned();
                    match (slide.from, slide.to, draft_presentation.clone()) {
                        (
                            crate::state::SpaceSlideSurface::Space,
                            crate::state::SpaceSlideSurface::Draft,
                            Some(presentation),
                        ) => {
                            let outgoing: gpui::AnyElement = self
                                .render_space_column(
                                    active_space.as_ref(),
                                    ColumnRole::Neighbor,
                                    window,
                                    cx,
                                )
                                .into_any_element();
                            sheet = sheet.child(
                                column_slot(
                                    active_space_id.unwrap_or_else(uuid::Uuid::nil),
                                    sidebar_width,
                                    -slide.direction * eased * w,
                                )
                                .child(outgoing)
                                .child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                            cx.stop_propagation()
                                        }),
                                ),
                            );
                            sheet = sheet.child(
                                draft_column_slot(
                                    sidebar_width,
                                    slide.direction * (1.0 - eased) * w,
                                )
                                .child(self.render_space_draft(
                                    presentation,
                                    draft_command_open,
                                    cx,
                                )),
                            );
                        }
                        (
                            crate::state::SpaceSlideSurface::Draft,
                            crate::state::SpaceSlideSurface::Space,
                            Some(presentation),
                        ) => {
                            sheet = sheet.child(
                                draft_column_slot(sidebar_width, -slide.direction * eased * w)
                                    .child(self.render_space_draft(presentation, false, cx))
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                                cx.stop_propagation()
                                            }),
                                    ),
                            );
                            sheet = sheet.child(
                                column_slot(
                                    active_space_id.unwrap_or_else(uuid::Uuid::nil),
                                    sidebar_width,
                                    slide.direction * (1.0 - eased) * w,
                                )
                                .child(self.render_space_column(
                                    active_space.as_ref(),
                                    ColumnRole::Active,
                                    window,
                                    cx,
                                )),
                            );
                        }
                        _ => {}
                    }
                } else if let Some(presentation) = draft_presentation.clone() {
                    sheet =
                        sheet.child(self.render_space_draft(presentation, draft_command_open, cx));
                } else {
                    let swipe_columns = sheet_swipe.and_then(|(anchor_id, p)| {
                        let pos = spaces.iter().position(|space| space.id == anchor_id)?;
                        let sign: f32 = if p >= 0.0 { 1.0 } else { -1.0 };
                        let neighbor = if sign > 0.0 {
                            spaces.get(pos + 1)
                        } else {
                            pos.checked_sub(1).and_then(|i| spaces.get(i))
                        };
                        Some((spaces[pos].clone(), p, sign, neighbor.cloned()))
                    });
                    match swipe_columns {
                        Some((anchor, p, sign, neighbor)) => {
                            sheet =
                                sheet.child(column_slot(anchor.id, sidebar_width, -p * w).child(
                                    self.render_space_column(
                                        Some(&anchor),
                                        ColumnRole::Active,
                                        window,
                                        cx,
                                    ),
                                ));
                            if let Some(neighbor) = neighbor {
                                // Cross-profile neighbors render the SAME column
                                // as same-profile ones: the host pushes every
                                // loaded profile's rows space-tagged (spec rule
                                // 9), so tabs/favorites/saved appear mid-drag. A
                                // genuinely unloaded profile simply has no rows
                                // yet — the column degrades to header + empty
                                // sections (identity) on its own.
                                let column: gpui::AnyElement = self
                                    .render_space_column(
                                        Some(&neighbor),
                                        ColumnRole::Neighbor,
                                        window,
                                        cx,
                                    )
                                    .into_any_element();
                                sheet = sheet.child(
                                    column_slot(neighbor.id, sidebar_width, (sign - p) * w)
                                        .child(column)
                                        // Event shield: painted last in the
                                        // column, so its stop_propagation runs
                                        // before any row listener beneath — the
                                        // display column is inert. Deliberately
                                        // NOT occlude(): an opaque hitbox would
                                        // also swallow the root wrapper's swipe
                                        // scroll stream mid-gesture.
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_mouse_down(MouseButton::Right, |_, _, cx| {
                                                    cx.stop_propagation()
                                                }),
                                        ),
                                );
                            }
                        }
                        None => {
                            let active_space = spaces
                                .iter()
                                .find(|space| Some(space.id) == active_space_id)
                                .cloned();
                            match discrete_slide {
                                // Discrete switch mid-slide: the SAME two-column
                                // sheet a swipe renders, on the shared eased
                                // clock — outgoing column exits opposite the
                                // travel direction, the new active column rides
                                // in from the target's side (dir = rail order,
                                // +1 when the target sits right of the outgoing
                                // space — matching the swipe's offset math).
                                Some((from_space, dir, eased)) => {
                                    let outgoing: gpui::AnyElement = self
                                        .render_space_column(
                                            Some(&from_space),
                                            ColumnRole::Neighbor,
                                            window,
                                            cx,
                                        )
                                        .into_any_element();
                                    sheet = sheet.child(
                                        column_slot(from_space.id, sidebar_width, -dir * eased * w)
                                            .child(outgoing)
                                            // Same event shield as the swipe's
                                            // display column: the outgoing rows
                                            // are inert for the slide's 200ms.
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    ),
                                            ),
                                    );
                                    sheet = sheet.child(
                                        column_slot(
                                            active_space_id.unwrap_or_else(uuid::Uuid::nil),
                                            sidebar_width,
                                            dir * (1.0 - eased) * w,
                                        )
                                        .child(
                                            self.render_space_column(
                                                active_space.as_ref(),
                                                ColumnRole::Active,
                                                window,
                                                cx,
                                            ),
                                        ),
                                    );
                                }
                                None => {
                                    sheet = sheet.child(
                                        column_slot(
                                            active_space_id.unwrap_or_else(uuid::Uuid::nil),
                                            sidebar_width,
                                            0.0,
                                        )
                                        .child(
                                            self.render_space_column(
                                                active_space.as_ref(),
                                                ColumnRole::Active,
                                                window,
                                                cx,
                                            ),
                                        ),
                                    );
                                }
                            }
                        }
                    }
                }

                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(lib_shift))
                    // FIXED at the sidebar's persisted width, never stretched
                    // to the view wrapper: while the library exists the
                    // wrapper widens to the library's panel width (>=
                    // LIBRARY_MIN_WIDTH — frame.rs), and an inset_0 layer
                    // would re-center the rail / re-lay the columns against
                    // that wider box, snapping them at the open/close
                    // boundary frames. A fixed-width card keeps every chrome
                    // pixel identical and lets the slide alone move it; the
                    // slide distance (lib_shift's `w`, the panel width) is
                    // always >= this width plus the clip growth, so the
                    // card's right edge never uncovers the clip mid-slide.
                    .w(sidebar_width)
                    // While the library is beneath, the strip is an
                    // opaque card sliding over it (else the rows
                    // ghost against the library). The card's fill is
                    // the full-height window-space gradient slice
                    // (solid themes: frame_base, as before) so the
                    // slide doesn't flatten the space gradient; the
                    // slide is horizontal and the gradient vertical,
                    // so the moving card stays color-aligned.
                    .when(lib_shift > 0.0, |el| {
                        el.child(div().absolute().inset_0().flex().flex_col().children(
                            super::frame_fill_children(
                                &theme,
                                px(0.0),
                                viewport_height,
                                viewport_height,
                            ),
                        ))
                    })
                    .child(sheet)
                    // Media chip + spaces rail: a FIXED footer outside the sheet —
                    // the columns slide, navigation holds still. Its active
                    // indicator blends with the swipe's progress
                    // (render_spaces_rail reads the same cell).
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .px(theme.space.md)
                            .children(
                                media
                                    .as_ref()
                                    .filter(|_| !draft_presented)
                                    .map(|media| self.render_media_chip(media, cx)),
                            )
                            .when(!sealed, |footer| {
                                footer.child(self.render_spaces_rail(&spaces, active_space_id, cx))
                            }),
                    )
            })
            // Downloads hover sheet: sidebar-level so it occludes the
            // strip rows and stays interactive under the pointer.
            .children(self.render_downloads_sheet(cx))
    }
}

#[cfg(test)]
mod row_title_role_tests {
    use super::{
        FavoriteIdentity, FavoriteItem, InkRole, PeekBadgeVisual, favorite_palette_png,
        favorite_row, peek_badge_visual, row_title_role,
    };
    use std::sync::Arc;

    #[test]
    fn row_title_role_ranks_active_over_viewed_elsewhere_over_dormant() {
        assert_eq!(
            row_title_role(true, true, true),
            InkRole::RowTitleActive,
            "active wins over every recessive state"
        );
        assert_eq!(
            row_title_role(false, false, true),
            InkRole::RowTitleViewedElsewhere
        );
        assert_eq!(row_title_role(false, true, false), InkRole::RowTitleDormant);

        // A loaded Saved row and an inactive Today row present the SAME three
        // facts, so they land on the same role. The old body proved this by
        // calling this pure function twice with identical arguments and
        // asserting the results matched -- a tautology. That Saved and Today
        // agree is structural: there is one gateway, and both call it. What is
        // worth asserting is the role that gateway returns.
        assert_eq!(
            row_title_role(false, false, false),
            InkRole::RowTitleInactive
        );
    }

    /// A LOADED favourite renders as a `Saved` tile — through the REAL
    /// tile-building path (`WindowState::favorite_tiles`) — and its Peek
    /// badge facts and demote target flow on that stratum.
    ///
    /// This replaces a test that fed `favorite_row` a hand-built
    /// `FavoriteTile::Live(bound_key)`, a tile the production path can never
    /// yield: `today_tabs` excludes every row-bound tab, so a loaded
    /// favourite's `Live` stratum does not exist.
    #[test]
    fn a_loaded_favourite_is_a_saved_tile_whose_badge_and_demote_facts_flow() {
        let profile = crate::state::ProfileKey::new("Default");
        let space = uuid::Uuid::from_u128(10);
        let live_tab = crate::state::TabKey::new(profile.clone(), uuid::Uuid::from_u128(1));
        let mut state =
            crate::state::WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        // The favourite's live instance lives in the profile's favourites
        // host; the host pushes those tabs under the NIL space id.
        state.tabs.push(crate::state::Tab {
            key: live_tab.clone(),
            title: "Anchor".into(),
            url: "https://anchor.example".into(),
            favicon_png: None,
            is_pinned: false,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            is_reader: false,
            space_id: uuid::Uuid::nil(),
        });
        let loaded = crate::state::SavedTab {
            key: crate::state::SavedKey::new(profile.clone(), uuid::Uuid::from_u128(100)),
            title: "Anchor".into(),
            url: "https://anchor.example".into(),
            favicon_png: None,
            space_id: space,
            tab_key: Some(live_tab.clone()),
            is_favorite: true,
            favorite_index: 0,
            icon: String::new(),
            is_folder: false,
            depth: 0,
            has_peek: true,
            peek_is_loading: false,
            peek_favicon_png: None,
        };
        let mut unloaded = loaded.clone();
        unloaded.key = crate::state::SavedKey::new(profile, uuid::Uuid::from_u128(200));
        unloaded.tab_key = None;
        unloaded.has_peek = false;
        unloaded.favorite_index = 1;
        state.saved_tabs.push(loaded.clone());
        state.saved_tabs.push(unloaded.clone());

        // THE stratum rule, at the production gateway: both favourites are
        // Saved tiles, and no Live tile exists for the bound instance.
        let tiles = state.favorite_tiles(space);
        assert_eq!(tiles.len(), 2);
        assert!(
            tiles
                .iter()
                .all(|tile| !matches!(tile, crate::state::FavoriteTile::Live(_))),
            "a loaded favourite must never surface on the Live stratum: {tiles:?}"
        );
        assert!(matches!(&tiles[0], crate::state::FavoriteTile::Saved(key) if key == &loaded.key));

        // Badge facts flow on the row the tile resolves...
        let row = favorite_row(&state.saved_tabs, &tiles[0])
            .expect("a loaded favourite resolves its durable row");
        assert!(
            row.has_peek,
            "the badge fact must survive the anchor being loaded"
        );
        // ...and the demotion gesture targets exactly the bound instance.
        assert_eq!(row.tab_key.as_ref(), Some(&live_tab));
        let row = favorite_row(&state.saved_tabs, &tiles[1])
            .expect("an unloaded favourite resolves by row key");
        assert!(row.tab_key.is_none() && !row.has_peek);

        // And the Live arm is dead BY RULE, not by luck: even handed the
        // bound key directly, there is no row lookup on that stratum.
        assert!(
            favorite_row(
                &state.saved_tabs,
                &crate::state::FavoriteTile::Live(live_tab)
            )
            .is_none()
        );
    }

    /// The demotion gesture's whole decision table: cmd-click on
    /// a BOUND favourite demotes its instance; everything else — plain
    /// click, unloaded row, Live stratum — falls through to the ordinary
    /// click path (select / drag-machine activate).
    #[test]
    fn cmd_click_demotes_exactly_the_bound_saved_favourite() {
        let profile = crate::state::ProfileKey::new("Default");
        let bound_key = crate::state::TabKey::new(profile.clone(), uuid::Uuid::from_u128(7));
        let mut favorite = FavoriteItem {
            identity: FavoriteIdentity::Saved(crate::state::SavedTarget::new(
                profile.clone(),
                uuid::Uuid::from_u128(1),
                uuid::Uuid::from_u128(2),
            )),
            title: "Anchor".into(),
            url: "https://anchor.example".into(),
            favicon_png: None,
            is_loading: false,
            is_active: false,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
            demote_target: Some(bound_key.clone()),
        };

        assert_eq!(
            super::favorite_demote_target(&favorite, true),
            Some(bound_key),
            "cmd-click on a bound Saved tile is the demote gesture"
        );
        assert_eq!(
            super::favorite_demote_target(&favorite, false),
            None,
            "a plain click must never demote"
        );

        favorite.demote_target = None; // unloaded: no instance to move
        assert_eq!(
            super::favorite_demote_target(&favorite, true),
            None,
            "cmd-click on an unloaded favourite behaves as a plain click"
        );

        favorite.identity =
            FavoriteIdentity::Live(crate::state::TabKey::new(profile, uuid::Uuid::from_u128(9)));
        assert_eq!(
            super::favorite_demote_target(&favorite, true),
            None,
            "the Live stratum carries no demote target by construction"
        );
    }

    #[test]
    fn peek_badge_is_distinct_and_never_supplies_the_tile_palette() {
        let anchor_png = Arc::new(vec![1, 2, 3]);
        let peek_png = Arc::new(vec![9, 8, 7]);
        let mut favorite = FavoriteItem {
            identity: FavoriteIdentity::Saved(crate::state::SavedTarget::new(
                crate::state::ProfileKey::new("Default"),
                uuid::Uuid::from_u128(1),
                uuid::Uuid::from_u128(2),
            )),
            title: "Anchor".into(),
            url: "https://anchor.example".into(),
            favicon_png: Some(anchor_png.clone()),
            is_loading: false,
            is_active: false,
            has_peek: true,
            peek_is_loading: false,
            peek_favicon_png: Some(peek_png),
            demote_target: None,
        };
        assert_eq!(peek_badge_visual(&favorite), PeekBadgeVisual::Favicon);
        assert_eq!(favorite_palette_png(&favorite), Some(&anchor_png));

        favorite.peek_favicon_png = None;
        assert_eq!(
            peek_badge_visual(&favorite),
            PeekBadgeVisual::Placeholder,
            "has_peek with no PNG remains a rendered badge"
        );
        favorite.has_peek = false;
        assert_eq!(peek_badge_visual(&favorite), PeekBadgeVisual::Hidden);
    }
}
