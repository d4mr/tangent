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

mod rows;

/// Events the sidebar emits to its parent frame (subscribed in
/// `BrowserFrame::subscribe_to_children`, held in `_subscriptions`).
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
        favicon_png: Option<crate::state::Png>,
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
    favicon_png: Option<crate::state::Png>,
    is_loading: bool,
    is_active: bool,
    has_peek: bool,
    peek_is_loading: bool,
    peek_favicon_png: Option<crate::state::Png>,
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
        crate::state::FavoriteTile::Saved(key) => rows.iter().find(|row| &row.key() == key),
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
fn favorite_palette_png(favorite: &FavoriteItem) -> Option<&crate::state::Png> {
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
    /// Favorites-tile palette cache, keyed by the decoded gpui
    /// `Image`'s content id (stable across host favicon re-pushes with
    /// identical bytes). Empty entries are favicons with no usable chromatic
    /// pixels — cached so they aren't rescanned every frame.
    /// Cleared when it passes 256 entries.
    tile_palettes: std::collections::HashMap<u64, Vec<gpui::Hsla>>,
    /// Last window-local pointer position, written by the ROOT's mouse-move
    /// tap (the root hitbox spans the window; this view only covers the
    /// sidebar). The downloads hover pump reads it to EVICT the sheet when
    /// hover-false never fires.
    pub(super) last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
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
    /// The Library's Downloads search field. Its `Change` is the one
    /// query source.
    pub(super) downloads_search: Entity<InputState>,
    _downloads_search_subscription: gpui::Subscription,
    /// The inline rename editor, shared by every rename target. The
    /// host seeds [`WindowState::rename`]; render loads the seed here once.
    rename_input: Entity<InputState>,
    /// The rename last loaded into `rename_input`.
    rename_loaded: Option<crate::state::Rename>,
    _rename_subscription: gpui::Subscription,
    /// Draft-only profile dropdown; selecting a row edits the root-owned
    /// command buffer and never touches a catalog projection.
    pub(super) draft_profile_menu_open: bool,
    pub(super) illustration_hovered: bool,
    pub(super) illustration_hover_started: std::time::Instant,
    pub(super) illustration_clock: AnimClock,
    /// The illustration's centre card pop (scale, 1 at rest) and the
    /// icon+theme identity it last showed — an edit to either pops it.
    pub(super) illustration_pop: Spring,
    pub(super) illustration_card: Option<(Option<u64>, String)>,
    /// The draft's profile-info glyph is under the pointer (its explanation
    /// shows, row-wide, above the profile row).
    pub(super) draft_profile_info_hovered: bool,
    /// The empty Favorites zone's height (px) while it springs open for a
    /// drag and shut after it; 0 at rest.
    favorites_reveal: Spring,
    /// The room each Today insertion slot has opened (px), one spring per
    /// slot (`len` = after the last row): the slot a drag hovers springs
    /// open to a row's pitch and the others close, so neighbours make way
    /// and follow the pointer mid-flight instead of a line jumping.
    today_gaps: Vec<Spring>,
    /// The Today row a drag lifted, and how far its seat has closed (px of
    /// pitch): the row folds into the ghost when it is picked up and opens
    /// again if the drag is cancelled.
    today_lift: (Option<crate::state::TabKey>, Spring),
    /// A dropped row settling from where its ghost was let go into its
    /// slot: the row's offset (px) from its place, springing to 0.
    today_settle: Option<(crate::state::TabKey, Spring)>,
    /// How open each saved folder is (0..=100), springing toward this
    /// window's collapse state so a folder's rows unfold and fold rather
    /// than pop, and its chevron turns with them.
    folder_open: std::collections::HashMap<crate::state::SavedKey, Spring>,
    /// Frame pump for the sidebar's springs ([`Self::pump_springs`]).
    motion_clock: AnimClock,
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

/// How many empty slots the Favorites zone offers a drag (fewer where the
/// sidebar is too narrow to fit them in one row).
const EMPTY_FAVORITE_SLOTS: usize = 4;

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
        last_mouse: Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
        drag_ui: Rc<RefCell<DragUi>>,
        swipe_ui: swipe::SwipeUi,
        drag_regions: Rc<RefCell<drag_regions::DragRegionUi>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
        space_name_input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let downloads_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search Downloads…"));
        let downloads_search_subscription = cx.subscribe(
            &downloads_search,
            |this: &mut SidebarView, input, event, cx| match event {
                gpui_component::input::InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.downloads_search_changed(query, cx);
                }
                gpui_component::input::InputEvent::PressEnter { .. } => {
                    this.open_armed_download(cx)
                }
                _ => {}
            },
        );
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let rename_subscription = cx.subscribe(
            &rename_input,
            |this: &mut SidebarView, _input, event, cx| match event {
                gpui_component::input::InputEvent::PressEnter { .. } => this.end_rename(true, cx),
                gpui_component::input::InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        SidebarView {
            state,
            theme,
            bridge,
            drag_ui,
            tile_palettes: std::collections::HashMap::new(),
            last_mouse,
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
            downloads_search,
            _downloads_search_subscription: downloads_search_subscription,
            rename_input,
            rename_loaded: None,
            _rename_subscription: rename_subscription,
            draft_profile_menu_open: false,
            illustration_hovered: false,
            // The first render is the settled, partially fanned rest state.
            // Hover transitions stamp `now`; seeding the clock in the past
            // prevents a cold draft from flashing the fully open pose.
            illustration_hover_started: std::time::Instant::now()
                - std::time::Duration::from_millis(220),
            illustration_clock: AnimClock::new(),
            illustration_pop: Spring::at(1.0),
            illustration_card: None,
            draft_profile_info_hovered: false,
            favorites_reveal: Spring::at(0.0),
            today_gaps: Vec::new(),
            today_lift: (None, Spring::at(0.0)),
            today_settle: None,
            folder_open: std::collections::HashMap::new(),
            motion_clock: AnimClock::new(),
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

    pub(super) fn toggle_saved_tabs(&mut self, cx: &mut Context<Self>) {
        self.saved_collapsed = !self.saved_collapsed;
        self.saved_clock
            .start(cx, |view| view.saved_clock.progress(170.0) < 1.0);
        cx.notify();
    }

    /// Keystrokes while an inline rename is active: Escape cancels. Text
    /// editing and Enter (commit) belong to the rename [`InputState`].
    pub(super) fn handle_rename_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.end_rename(false, cx);
        }
    }

    /// Load a newly opened rename into the editor: its seed, selected, with
    /// focus. Runs from render, so the input work is deferred past the draw.
    fn load_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.state.borrow().rename().cloned();
        if current == self.rename_loaded {
            return;
        }
        self.rename_loaded = current.clone();
        let Some(rename) = current else {
            return;
        };
        let input = self.rename_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| {
                input.set_value(rename.seed, window, cx);
                input.focus(window, cx);
            });
            window.dispatch_action(Box::new(gpui_component::input::SelectAll), cx);
        });
    }

    /// The inline editor for a row whose rename is open.
    fn rename_editor(&self, color: gpui::Hsla) -> gpui::AnyElement {
        div()
            .flex_1()
            .min_w_0()
            .text_color(color)
            .child(crate::components::caret_follows_text())
            .child(
                gpui_component::input::Input::new(&self.rename_input)
                    .appearance(false)
                    .bordered(false)
                    .focus_bordered(false)
                    .w_full(),
            )
            .into_any_element()
    }

    /// A row's title, or the inline editor while that row's rename is open.
    fn row_title(
        &self,
        renaming: bool,
        editor_ink: gpui::Hsla,
        title_ink: gpui::Hsla,
        title: impl IntoElement,
    ) -> gpui::AnyElement {
        if renaming {
            return self.rename_editor(editor_ink);
        }
        div()
            .flex_1()
            .truncate()
            .text_color(title_ink)
            .child(title)
            .into_any_element()
    }

    /// Tear down the inline rename. On commit, emit the target's typed rename
    /// event with the editor's text (the host applies it). Key routing
    /// follows the window's keyboard claim.
    pub(super) fn end_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let rename = self.state.borrow_mut().take_rename();
        self.rename_loaded = None;
        let name = self.rename_input.read(cx).value().to_string();
        let trimmed = name.trim().to_string();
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
        cx.notify();
    }

    /// Records a drop zone's window-space bounds into the shared [`DragUi`]
    /// cell each paint so the ROOT's window-level drag handlers (drag.rs) can
    /// map an absolute pointer position onto the probed region. Parent must
    /// be `relative()`; the probe overlays it. The root clears the cell's
    /// [`super::drag::PaintedZones`] every render, so only zones painted this
    /// frame can be hit.
    pub(super) fn drop_zone_probe(&self, zone: super::drag::ZoneProbe) -> impl IntoElement + use<> {
        let drag_ui = self.drag_ui.clone();
        gpui::canvas(
            move |bounds, _window, _cx| match drag_ui.try_borrow_mut() {
                Ok(mut ui) => ui.zones.record(zone, bounds),
                Err(_) => log::warn!("drop_zone_probe: drag cell busy; {zone:?} not recorded"),
            },
            |_bounds, _prepaint, _window, _cx| {},
        )
        .absolute()
        .inset_0()
    }

    /// Wrap one list row with a paint probe recording its bounds, the only
    /// geometry the drag's insertion slots are computed from. `indices` are
    /// the list positions the element shows (two for a split pair).
    /// `displaced` takes back what drag motion moved: the probe records
    /// where the row sits with every gap shut and the lifted row in its
    /// seat, so the room a slot opens can never move the slot.
    fn probed_row(
        &self,
        list: super::drag::RowList,
        indices: std::ops::Range<usize>,
        displaced: f32,
        row: gpui::AnyElement,
    ) -> gpui::AnyElement {
        let drag_ui = self.drag_ui.clone();
        let first = indices.start;
        div()
            .relative()
            .debug_selector(move || format!("{list:?}-row-{first}"))
            .child(row)
            .child(
                gpui::canvas(
                    move |bounds, _window, _cx| match drag_ui.try_borrow_mut() {
                        Ok(mut ui) => {
                            let mut bounds = bounds;
                            bounds.origin.y -= px(displaced);
                            for ix in indices.clone() {
                                ui.zones.record_row(list, ix, bounds);
                            }
                        }
                        Err(_) => {
                            log::warn!("probed_row: drag cell busy; {list:?} row not recorded")
                        }
                    },
                    |_bounds, _prepaint, _window, _cx| {},
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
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
            &theme,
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
                let renaming = role == ColumnRole::Active
                    && self
                        .state
                        .borrow()
                        .rename()
                        .is_some_and(|rename| rename.is_space(space.id));
                if renaming {
                    div()
                        .flex_1()
                        .flex()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(self.rename_editor(theme.text_primary))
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

    /// The empty Favorites zone's full height (one row of slots plus the
    /// grid's padding), the reveal spring's target.
    fn favorite_slots_height(&self) -> f32 {
        let theme = self.theme_tokens();
        components::FAVORITE_TILE_HEIGHT
            + 2.0 * (components::FAVORITE_RING_GAP + components::FAVORITE_RING_WIDTH)
            + 2.0 * f32::from(components::sidebar_gutter_inset(&theme))
    }

    /// Keep frames coming while any sidebar spring is moving; the springs
    /// step in render, so the pump only has to notify.
    fn pump_springs(&mut self, cx: &mut Context<Self>) {
        if self.springs_moving() {
            self.motion_clock
                .ensure_running(cx, |view| view.springs_moving());
        }
    }

    fn springs_moving(&self) -> bool {
        !self.favorites_reveal.is_at_rest()
            || !self.today_lift.1.is_at_rest()
            || self.today_settle.is_some()
            || self.folder_open.values().any(|open| !open.is_at_rest())
            || self.today_gaps.iter().any(|gap| !gap.is_at_rest())
    }

    /// The Favorites zone while it is empty: nothing at rest (an empty
    /// grid is onboarding filler, the heaviest object a sidebar could carry
    /// for no information). While a tab drag is live it grows in as one row
    /// of faint tile-shaped slots, the shape the dragged tab is about to
    /// take, and lights when the drag is over it. `reveal` (0..1) is the
    /// zone's spring; it is clipped to its height so the rows below slide
    /// instead of jumping.
    pub(super) fn render_favorite_slots(
        &self,
        hovered: bool,
        reveal: f32,
        sidebar_width: gpui::Pixels,
    ) -> impl IntoElement + use<> {
        let theme = self.theme_tokens();
        let gap = f32::from(theme.space.xs);
        let inset = components::sidebar_gutter_inset(&theme);
        let available = f32::from(sidebar_width)
            - 2.0 * f32::from(theme.space.md)
            - 2.0 * f32::from(inset);
        let columns = components::favorites_grid_rows(EMPTY_FAVORITE_SLOTS, available, gap)
            .first()
            .copied()
            .unwrap_or(1);
        let radius = px(components::FAVORITE_TILE_RADIUS);
        let fill = if hovered {
            theme.surface_active
        } else {
            theme.surface_hover
        };
        div()
            .h(px(self.favorite_slots_height() * reveal))
            .overflow_hidden()
            .opacity(reveal)
            .child(
                div()
                    .flex()
                    .gap(theme.space.xs)
                    .p(inset)
                    .children((0..columns).map(|_| {
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .p(px(components::FAVORITE_RING_GAP + components::FAVORITE_RING_WIDTH))
                            .child(
                                div()
                                    .relative()
                                    .h(px(components::FAVORITE_TILE_HEIGHT))
                                    .child(crate::squircle::plate(radius, Some(fill), None)),
                            )
                    })),
            )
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
        let sealed = self.state.borrow().seal.refuses_durable();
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
        // Folder motion (Active column only): each visible folder's spring
        // follows its collapse; one that has just closed keeps the run it is
        // folding away, read from the same walk with that folder open.
        let mut folding: std::collections::HashMap<
            crate::state::SavedKey,
            Vec<(crate::state::VisibleSavedRow, crate::state::SavedTab)>,
        > = std::collections::HashMap::new();
        if interactive {
            let now = std::time::Instant::now();
            for (fact, folder) in visible_saved.iter().filter(|(fact, _)| fact.is_folder) {
                let open = if fact.collapsed { 0.0 } else { 100.0 };
                let spring = self
                    .folder_open
                    .entry(folder.key())
                    .or_insert_with(|| Spring::at(open));
                spring.set_target(open);
                spring.step(now, LAYOUT_SPRING, cx.reduce_motion());
                if fact.collapsed && spring.value() > 0.0 {
                    let state = self.state.borrow();
                    let run = space_id
                        .map(|id| {
                            state
                                .saved_folder_run(id, &folder.key())
                                .into_iter()
                                .map(|row| (row, state.saved_tabs[row.index].clone()))
                                .collect()
                        })
                        .unwrap_or_default();
                    folding.insert(folder.key(), run);
                }
            }
            self.pump_springs(cx);
        }
        // 0..=1 per folder; a display column (no springs) shows each at rest.
        let openness: std::collections::HashMap<crate::state::SavedKey, f32> = self
            .folder_open
            .iter()
            .map(|(key, open)| (key.clone(), open.value() / 100.0))
            .collect();
        let openness = |fact: &crate::state::VisibleSavedRow, folder: &crate::state::SavedTab| {
            openness
                .get(&folder.key())
                .copied()
                .filter(|_| interactive)
                .unwrap_or(if fact.collapsed { 0.0 } else { 1.0 })
        };
        // Root-mirrored palette mode (the New Tab button's active state)
        // belongs to the window's REAL column; a display column is at rest.
        let palette_mode = if interactive {
            self.palette_mode
        } else {
            PaletteMode::Closed
        };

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
                    // The hover fact the drag's last move computed, so the
                    // highlight is the zone the drop will act on.
                    ui.drag_hover_zone == super::drag::DropZone::Favorites,
                    ui.drag_hover_zone == super::drag::DropZone::Saved,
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
            .filter(|saved| Some(saved.space_id()) == space_id && saved.is_favorite)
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
                    let image = png.clone();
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
        // Favorites zone: the grid when there are favourites; otherwise
        // nothing, until a tab drag heads for it — then empty slots spring
        // open as the drop target (the Active column's spring; a display
        // column never drags). Only once the pointer is up at the space
        // header or the zone itself: opening for every drag would push the
        // list down under a pointer that is reordering it.
        let slots_reveal = if interactive {
            let full = self.favorite_slots_height();
            let heading_for_favorites = drag_over_favorites || {
                let ui = self.drag_ui.borrow();
                ui.tab_drag
                    .as_ref()
                    .zip(ui.zones.saved_header_bounds())
                    .is_some_and(|(drag, header)| drag.position.y <= header.bottom())
            };
            let wanted =
                !sealed && favorites.is_empty() && dragging_regular && heading_for_favorites;
            self.favorites_reveal
                .set_target(if wanted { full } else { 0.0 });
            self.favorites_reveal.step(
                std::time::Instant::now(),
                LAYOUT_SPRING,
                cx.reduce_motion(),
            );
            self.pump_springs(cx);
            (self.favorites_reveal.value() / full).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let show_favorites = !favorites.is_empty() || slots_reveal > 0.0;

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
                    .mb(if favorites.is_empty() {
                        theme.space.md * slots_reveal
                    } else {
                        theme.space.md
                    })
                    .rounded(theme.radius.md)
                    .when(interactive, |zone| {
                        zone.child(self.drop_zone_probe(super::drag::ZoneProbe::Favorites))
                    });
                if favorites.is_empty() {
                    zone = zone.child(self.render_favorite_slots(
                        hovered,
                        slots_reveal,
                        sidebar_width,
                    ));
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
                        .when(interactive, |el| {
                            el.child(self.drop_zone_probe(super::drag::ZoneProbe::SavedHeader))
                        })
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
                            let row_h = f32::from(theme.metrics.sidebar_row_height);
                            let entry = |this: &Self,
                                         fact: &crate::state::VisibleSavedRow,
                                         saved_tab: &crate::state::SavedTab,
                                         cx: &mut Context<Self>|
                             -> gpui::AnyElement {
                                let row: gpui::AnyElement = if fact.is_folder {
                                    this.render_saved_folder_row(
                                        saved_tab,
                                        openness(fact, saved_tab),
                                        fact.child_count,
                                        saved_folder_target.as_ref().is_some_and(|target| {
                                            target.matches_key(&saved_tab.key())
                                        }),
                                        cx,
                                    )
                                    .into_any_element()
                                } else {
                                    this.render_saved_tab_row(saved_tab, cx).into_any_element()
                                };
                                if fact.depth > 0 {
                                    div()
                                        .pl(px(fact.depth as f32 * indent_step))
                                        .child(row)
                                        .into_any_element()
                                } else {
                                    row
                                }
                            };
                            // A folder's run mid-motion, clipped to how open
                            // the folder is so the rows below glide with it.
                            let unfolding = |run: Vec<gpui::AnyElement>, count: usize, open: f32| {
                                div()
                                    .flex_none()
                                    .flex()
                                    .flex_col()
                                    .h(px(count as f32 * row_h * open))
                                    .overflow_hidden()
                                    .opacity((open * 1.5).min(1.0))
                                    .children(run)
                                    .into_any_element()
                            };
                            let mut ix = 0;
                            while let Some((fact, saved_tab)) = visible_saved.get(ix) {
                                if saved_insert_slot == Some(ix) {
                                    rows.push(self.render_insert_line().into_any_element());
                                }
                                let row = entry(self, fact, saved_tab, cx);
                                rows.push(self.probed_row(
                                    super::drag::RowList::Saved,
                                    ix..ix + 1,
                                    0.0,
                                    row,
                                ));
                                ix += 1;
                                if !fact.is_folder {
                                    continue;
                                }
                                let open = openness(fact, saved_tab);
                                if !fact.collapsed && open < 1.0 {
                                    // Unfolding: its visible run follows it.
                                    let end = ix
                                        + visible_saved[ix..]
                                            .iter()
                                            .take_while(|(row, _)| row.depth > fact.depth)
                                            .count();
                                    let mut run = Vec::new();
                                    for (jx, (fact, saved_tab)) in
                                        visible_saved.iter().enumerate().take(end).skip(ix)
                                    {
                                        let row = entry(self, fact, saved_tab, cx);
                                        run.push(self.probed_row(
                                            super::drag::RowList::Saved,
                                            jx..jx + 1,
                                            0.0,
                                            row,
                                        ));
                                    }
                                    rows.push(unfolding(run, end - ix, open));
                                    ix = end;
                                } else if let Some(run) =
                                    folding.get(&saved_tab.key()).filter(|_| open > 0.0)
                                {
                                    // Folding: the run it hid, display-only
                                    // (no probes, so nothing drops on it).
                                    let count = run.len();
                                    let run = run
                                        .iter()
                                        .map(|(fact, saved_tab)| entry(self, fact, saved_tab, cx))
                                        .collect();
                                    rows.push(unfolding(run, count, open));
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
                                .when(interactive, |el| {
                                    el.child(
                                        self.drop_zone_probe(super::drag::ZoneProbe::SavedRows),
                                    )
                                })
                                .child({
                                    let visibility = if dragging_regular {
                                        1.0
                                    } else {
                                        saved_visibility
                                    };
                                    let row_height = f32::from(theme.metrics.sidebar_row_height);
                                    // Content-sized at rest, so a folder's
                                    // run can unfold inside it; the header's
                                    // collapse clips it to its share.
                                    div()
                                        .flex()
                                        .flex_col()
                                        .when(visibility < 1.0, |rows| {
                                            rows.h(px(row_height
                                                * visible_saved.len() as f32
                                                * visibility))
                                        })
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
                        el.child(self.drop_zone_probe(super::drag::ZoneProbe::ScrollViewport))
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
    /// fused, arrival/departure row animation, and the drag's motion (the
    /// hovered slot opening, the lifted row's seat folding). Lives at the
    /// bottom of the scroll region.
    fn render_today_list(
        &mut self,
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
            // Today list. Split members render ADJACENT (registry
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
            let row_h = f32::from(theme.metrics.sidebar_row_height);
            // A row and the list's 1px gap: the room a slot opens is exactly
            // one row, so the drop lands without the list moving again.
            let pitch = row_h + 1.0;
            let lifted = if interactive {
                self.drag_ui
                    .borrow()
                    .tab_drag
                    .as_ref()
                    .filter(|drag| drag.active && drag.source == crate::state::DragSource::List)
                    .and_then(|drag| match &drag.identity {
                        crate::state::DragIdentity::Live(key) => Some(key.clone()),
                        crate::state::DragIdentity::Saved(_) => None,
                    })
                    // A split member stays in its pair; only a lone row folds.
                    .filter(|key| {
                        regular
                            .iter()
                            .any(|tab| &tab.key == key && tab.split_group == 0)
                    })
            } else {
                None
            };
            // A dropped reorder (drag.rs `TodayLanding`): while the host has
            // not applied it, its room and seat hold; once the order shows
            // the move, the list (now in its new order) needs neither, so
            // both let go in the same frame and the row takes over from the
            // ghost, settling from where it was let go.
            let landing = if interactive {
                self.drag_ui.borrow().landing.clone()
            } else {
                None
            };
            let mut held: Option<(usize, crate::state::TabKey)> = None;
            match landing {
                Some(landing) if landing.applied => {
                    for gap in &mut self.today_gaps {
                        gap.jump(0.0);
                    }
                    self.today_lift = (None, Spring::at(0.0));
                    let mut settle = Spring::at(f32::from(landing.offset));
                    settle.set_target(0.0);
                    self.today_settle = Some((landing.key, settle));
                    self.drag_ui.borrow_mut().landing = None;
                }
                Some(landing) => held = Some((landing.slot, landing.key)),
                None => {}
            }
            let lifted = lifted.or_else(|| held.as_ref().map(|(_, key)| key.clone()));
            let room_slot = drag_insert_slot.or(held.as_ref().map(|(slot, _)| *slot));
            let now = std::time::Instant::now();
            self.today_gaps.resize(regular.len() + 1, Spring::at(0.0));
            for (slot, gap) in self.today_gaps.iter_mut().enumerate() {
                gap.set_target(if room_slot == Some(slot) { pitch } else { 0.0 });
                gap.step(now, LAYOUT_SPRING, reduce_motion);
            }
            if let Some((_, settle)) = self.today_settle.as_mut()
                && !settle.step(now, LAYOUT_SPRING, reduce_motion)
            {
                self.today_settle = None;
            }
            // The seat keeps folding (or reopening) for the row it belongs
            // to after the drag ends, until it is back at rest.
            if lifted.is_some() {
                self.today_lift.0 = lifted.clone();
            }
            self.today_lift
                .1
                .set_target(if lifted.is_some() { pitch } else { 0.0 });
            self.today_lift.1.step(now, LAYOUT_SPRING, reduce_motion);
            if self.today_lift.1.is_at_rest() && lifted.is_none() {
                self.today_lift.0 = None;
            }
            self.pump_springs(cx);
            let gaps: Vec<f32> = self.today_gaps.iter().map(Spring::value).collect();
            let (lifted, fold) = (self.today_lift.0.clone(), self.today_lift.1.value());
            let settle = self
                .today_settle
                .as_ref()
                .map(|(key, spring)| (key.clone(), spring.value()));
            // How far drag motion has displaced the next row from its rest
            // place: the room opened above it, less the seat folded above it.
            let mut displaced = 0.0;
            let gap_room = |slot: usize, displaced: &mut f32| {
                let room = gaps.get(slot).copied().unwrap_or(0.0);
                *displaced += room;
                // The list's own 1px gap already sits on either side of the
                // room; the spacer's -1px margin takes one back, so it adds
                // exactly `room`.
                (room > 0.0).then(|| {
                    div()
                        .relative()
                        .flex_none()
                        .h(px(room))
                        .mt(px(-1.0))
                        // The room the drag hovers: where a drop lands.
                        .when(drag_insert_slot == Some(slot), |room| {
                            room.child(self.drop_zone_probe(super::drag::ZoneProbe::TodayRoom))
                        })
                        .into_any_element()
                })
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
                                .child(components::FaviconSlot::for_tab(&theme, tab))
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
                rows.extend(gap_room(ix, &mut displaced));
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
                    let pair =
                        self.render_split_pair(tab.split_group, tab.key.clone(), top, bottom, cx);
                    rows.push(self.probed_row(
                        super::drag::RowList::Today,
                        ix..ix + 2,
                        displaced,
                        pair,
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
                let folded = (lifted.as_ref() == Some(&tab.key) && fold > 0.0).then_some(fold);
                match (folded, born) {
                    // The lifted row's seat: it folds shut as the row rises
                    // into the ghost (contributing `pitch - fold`, the -k
                    // margin taking back the list gap with it), and reopens
                    // the same way when a drag is cancelled.
                    (Some(fold), _) => {
                        let k = fold / pitch;
                        let row = self.probed_row(
                            super::drag::RowList::Today,
                            ix..ix + 1,
                            displaced - k,
                            row,
                        );
                        rows.push(
                            div()
                                .flex_none()
                                .h(px(row_h * (1.0 - k)))
                                .mt(px(-k))
                                .overflow_hidden()
                                .opacity(1.0 - k)
                                .child(row)
                                .into_any_element(),
                        );
                        displaced -= fold;
                    }
                    (None, Some(t)) if t < 1.0 => {
                        let e = eased_out_cubic(t);
                        let op = ((e - 0.4) / 0.6).clamp(0.0, 1.0);
                        let row = div()
                            .h(px(row_h * e))
                            .overflow_hidden()
                            .opacity(op)
                            .child(row)
                            .into_any_element();
                        rows.push(self.probed_row(
                            super::drag::RowList::Today,
                            ix..ix + 1,
                            displaced,
                            row,
                        ));
                    }
                    _ => match settle.as_ref().filter(|(key, _)| key == &tab.key) {
                        // The landed row rides its settle offset; layout
                        // (and so every other row) is already final.
                        Some((_, offset)) => rows.push(
                            div()
                                .relative()
                                .top(px(*offset))
                                .child(self.probed_row(
                                    super::drag::RowList::Today,
                                    ix..ix + 1,
                                    displaced + offset,
                                    row,
                                ))
                                .into_any_element(),
                        ),
                        None => rows.push(self.probed_row(
                            super::drag::RowList::Today,
                            ix..ix + 1,
                            displaced,
                            row,
                        )),
                    },
                }
            }
            for (_, t, dead) in dying {
                push_ghost(&mut rows, t, &dead);
            }
            rows.extend(gap_room(regular.len(), &mut displaced));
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
                .when(interactive, |el| {
                    el.child(self.drop_zone_probe(super::drag::ZoneProbe::Today))
                })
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
        let (active_space_id, sidebar_width, spaces, durable_surfaces_refused) = {
            let state = self.state.borrow();
            // Persisted width, not effective: the view fills the root's
            // fixed full-width wrapper inside the animated collapse clip
            // (slide, never squish — frame.rs), so column layout must not
            // track the transition width.
            (
                state.active_space_id,
                state.sidebar_width,
                state.presented_spaces(),
                state.seal.refuses_durable(),
            )
        };
        let sealed = durable_surfaces_refused;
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

        // Renames are host-seeded straight into WindowState (FFI), so render
        // is the reliable point to load one into the editor.
        self.load_rename(window, cx);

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
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            is_reader: false,
            space_id: uuid::Uuid::nil(),
        });
        let loaded = crate::state::SavedTab {
            target: crate::state::SavedTarget::new(
                profile.clone(),
                space,
                uuid::Uuid::from_u128(100),
            ),
            title: "Anchor".into(),
            url: "https://anchor.example".into(),
            favicon_png: None,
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
        unloaded.target =
            crate::state::SavedTarget::new(profile, space, uuid::Uuid::from_u128(200));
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
        assert!(
            matches!(&tiles[0], crate::state::FavoriteTile::Saved(key) if key == &loaded.key())
        );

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
        let anchor_png = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            vec![1, 2, 3],
        ));
        let peek_png = Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            vec![9, 8, 7],
        ));
        let mut favorite = FavoriteItem {
            identity: FavoriteIdentity::Saved(crate::state::SavedTarget::new(
                crate::state::ProfileKey::new("Default"),
                uuid::Uuid::from_u128(1),
                uuid::Uuid::from_u128(2),
            )),
            title: "Anchor".into(),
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

#[cfg(test)]
mod drag_motion_tests {
    use super::super::drag::RowList;
    use super::super::test_window::{mount, tab, tick, with_frame};
    use crate::state::{DragIdentity, DragSource, TabKey};
    use gpui::{Bounds, Pixels, Point, TestAppContext, VisualTestContext, px};

    const ROWS: usize = 5;

    fn row(cx: &mut VisualTestContext, ix: usize) -> Bounds<Pixels> {
        cx.debug_bounds(Box::leak(format!("{:?}-row-{ix}", RowList::Today).into_boxed_str()))
            .unwrap_or_else(|| panic!("Today row {ix} was not painted"))
    }

    fn rows(cx: &mut VisualTestContext) -> Vec<Bounds<Pixels>> {
        (0..ROWS).map(|ix| row(cx, ix)).collect()
    }

    /// The slot each rest row centre answers, from the frame's drag cell.
    fn slots(cx: &mut VisualTestContext, at: &[Bounds<Pixels>]) -> Vec<usize> {
        let ys: Vec<Pixels> = at.iter().map(|b| b.center().y + px(1.0)).collect();
        let mut out = Vec::new();
        with_frame(cx, |frame, _, _| {
            let ui = frame.drag_ui.borrow();
            out = ys.iter().map(|y| ui.zones.today_slot(*y, ROWS)).collect();
        });
        out
    }

    fn key(n: usize) -> TabKey {
        tab(n).key
    }

    /// Pick up Today row `n` at its centre and carry it to `to`.
    fn drag(cx: &mut VisualTestContext, n: usize, from: Point<Pixels>, to: Point<Pixels>) {
        with_frame(cx, move |frame, _, cx| {
            frame.begin_tab_drag(
                DragIdentity::Live(key(n)),
                &format!("Tab {n}"),
                None,
                DragSource::List,
                from,
            );
            frame.update_tab_drag(to, cx);
        });
    }

    fn mounted(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let (cx, _) = mount(cx, |state| {
            state.tabs = (0..ROWS).map(tab).collect();
            state.active_tab_id = Some(key(0));
        });
        cx.update(|_, cx| cx.set_reduce_motion(true));
        tick(cx);
        cx
    }

    #[gpui::test]
    fn rows_make_room_where_the_drag_will_land(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        let rest = rows(cx);
        let rest_slots = slots(cx, &rest);
        let pitch = rest[1].top() - rest[0].top();

        // Row 3 carried above row 1: rows 1 and 2 step down a row to open
        // the slot, row 3's seat folds shut, row 4 is where it was.
        let above_row_1 = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
        drag(cx, 3, rest[3].center(), above_row_1);
        let carried = rows(cx);
        assert_eq!(carried[0].top(), rest[0].top());
        assert_eq!(carried[1].top(), rest[1].top() + pitch);
        assert_eq!(carried[2].top(), rest[2].top() + pitch);
        // Row 4 is where it was: the room opened above row 1 is exactly the
        // seat row 3 folded.
        assert_eq!(carried[4].top(), rest[4].top());
        // The room the slot opened never moves the slots themselves.
        assert_eq!(slots(cx, &rest), rest_slots);

        // Released there, the move names the row it lands in front of.
        with_frame(cx, move |frame, _, cx| frame.end_tab_drag(above_row_1, cx));
        let events = super::super::test_window::take_events();
        let reorder = events
            .iter()
            .find(|json| json.contains("tab_reordered"))
            .expect("the drop asks for a reorder");
        assert!(reorder.contains(&key(1).uuid().to_string()), "{reorder}");

        // Until the host applies it, the room and the folded seat hold: the
        // row never flashes back to where it was.
        tick(cx);
        assert_eq!(rows(cx), carried);

        // The host's order shows the move: the list lets go of both in the
        // same frame and the row is simply in its new place.
        host_moves(cx, 3, 1);
        assert_eq!(rows(cx), rest);
        with_frame(cx, |frame, _, _| assert!(frame.drag_ui.borrow().landing.is_none()));
    }

    /// The host applying a reorder: tab `n` moves in front of row `before`.
    fn host_moves(cx: &mut VisualTestContext, n: usize, before: usize) {
        with_frame(cx, move |frame, _, _| {
            let mut state = frame.state.borrow_mut();
            let moved = state.tabs.remove(n);
            state.tabs.insert(before, moved);
        });
    }

    #[gpui::test]
    fn the_dropped_row_settles_from_where_its_ghost_was_let_go(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let rest = rows(cx);
        // Let go 2px into row 1, holding row 3 by its centre: the ghost's
        // top is 12px above row 1's.
        let let_go = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
        drag(cx, 3, rest[3].center(), let_go);
        // Let the room open fully before the drop.
        for _ in 0..40 {
            tick(cx);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        with_frame(cx, move |frame, _, cx| frame.end_tab_drag(let_go, cx));
        host_moves(cx, 3, 1);
        let landed = row(cx, 1).top();
        assert!(
            landed < rest[1].top() && landed > rest[1].top() - px(12.0),
            "the landed row starts at {landed:?}, not between the ghost and its slot"
        );
    }

    #[gpui::test]
    fn a_reorder_the_host_never_applies_lets_go(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        let rest = rows(cx);
        let let_go = Point::new(rest[1].center().x, rest[1].top() + px(2.0));
        drag(cx, 3, rest[3].center(), let_go);
        with_frame(cx, move |frame, _, cx| frame.end_tab_drag(let_go, cx));
        assert_ne!(rows(cx), rest);
        cx.executor()
            .advance_clock(super::super::drag::LANDING_PATIENCE * 2);
        cx.run_until_parked();
        tick(cx);
        assert_eq!(rows(cx), rest);
    }

    #[gpui::test]
    fn a_cancelled_drag_puts_every_row_back(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        let rest = rows(cx);
        let below_row_4 = Point::new(rest[4].center().x, rest[4].bottom() - px(2.0));
        drag(cx, 0, rest[0].center(), below_row_4);
        // Row 0's seat folded: row 1 has risen into it.
        assert_eq!(rows(cx)[1].top(), rest[0].top());
        with_frame(cx, |frame, _, cx| frame.cancel_tab_drag(cx));
        assert_eq!(rows(cx), rest);
    }

    #[gpui::test]
    fn the_room_follows_the_pointer_mid_flight(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        cx.update(|_, cx| cx.set_reduce_motion(false));
        let rest = rows(cx);
        let pitch = f32::from(rest[1].top() - rest[0].top());
        drag(cx, 4, rest[4].center(), Point::new(rest[1].center().x, rest[1].top() + px(2.0)));
        let gap = |cx: &mut VisualTestContext, slot: usize| {
            let mut value = 0.0;
            with_frame(cx, |frame, _, cx| {
                value = frame.sidebar.read(cx).today_gaps[slot].value();
            });
            value
        };
        let opening = gap(cx, 1);
        assert!(opening > 0.0 && opening < pitch, "slot 1 is {opening}px open");
        // Retarget before it lands: slot 1 closes from where it is (no
        // snap) while slot 3 opens.
        with_frame(cx, move |frame, _, cx| {
            frame.update_tab_drag(Point::new(rest[3].center().x, rest[3].top() + px(2.0)), cx)
        });
        let (closing, next) = (gap(cx, 1), gap(cx, 3));
        assert!(closing > 0.0, "slot 1 snapped shut");
        assert!(next > 0.0, "slot 3 did not start opening");
    }
}

#[cfg(test)]
mod folder_motion_tests {
    use super::super::drag::RowList;
    use super::super::test_window::{SPACE, mount, tick, with_frame};
    use crate::state::{ProfileKey, SavedTab, SavedTarget};
    use gpui::{Bounds, Pixels, TestAppContext, VisualTestContext};
    use uuid::Uuid;

    fn saved(id: u128, is_folder: bool, depth: u8) -> SavedTab {
        SavedTab {
            target: SavedTarget::new(ProfileKey::new("Default"), SPACE, Uuid::from_u128(id)),
            title: format!("Saved {id}"),
            url: if is_folder { String::new() } else { format!("https://saved-{id}.example/") },
            favicon_png: None,
            tab_key: None,
            is_favorite: false,
            favorite_index: 0,
            icon: String::new(),
            is_folder,
            depth,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
        }
    }

    fn row(cx: &mut VisualTestContext, ix: usize) -> Bounds<Pixels> {
        cx.debug_bounds(Box::leak(format!("{:?}-row-{ix}", RowList::Saved).into_boxed_str()))
            .unwrap_or_else(|| panic!("saved row {ix} was not painted"))
    }

    /// A folder holding two rows, then a row after it.
    fn mounted(cx: &mut TestAppContext) -> &mut VisualTestContext {
        let (cx, _) = mount(cx, |state| {
            state.saved_tabs = vec![
                saved(100, true, 0),
                saved(101, false, 1),
                saved(102, false, 1),
                saved(103, false, 0),
            ];
        });
        tick(cx);
        cx
    }

    fn toggle(cx: &mut VisualTestContext) {
        with_frame(cx, |frame, _, _| {
            let mut state = frame.state.borrow_mut();
            let folder = state.saved_tabs[0].key();
            if !state.collapsed_saved_folders.remove(&folder) {
                state.collapsed_saved_folders.insert(folder);
            }
        });
    }

    fn settle(cx: &mut VisualTestContext) {
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(8));
            tick(cx);
        }
    }

    #[gpui::test]
    fn a_folder_folds_and_unfolds_its_rows_instead_of_popping(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        let open = [row(cx, 0), row(cx, 3)];
        let shut_at = open[0].bottom();

        // Closing: the row after the folder glides up, it does not jump.
        toggle(cx);
        let after = row(cx, 1).top();
        assert!(
            after > shut_at && after < open[1].top(),
            "mid-fold, the next row is at {after:?} (shut {shut_at:?}, open {:?})",
            open[1].top()
        );
        settle(cx);
        assert_eq!(row(cx, 1).top(), shut_at);

        // Opening: the same glide back down.
        toggle(cx);
        let after = row(cx, 3).top();
        assert!(after > shut_at && after < open[1].top(), "mid-unfold at {after:?}");
        settle(cx);
        assert_eq!(row(cx, 3).top(), open[1].top());
    }

    #[gpui::test]
    fn reduce_motion_folds_at_once(cx: &mut TestAppContext) {
        let cx = mounted(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        let shut_at = row(cx, 0).bottom();
        toggle(cx);
        assert_eq!(row(cx, 1).top(), shut_at);
    }
}
