//! Tabs and spaces are PROCESS-GLOBAL — every window renders the same set. A
//! window is just a viewport: it has its own active tab, palette, and
//! geometry. All state lives in thread-locals because the entire FFI surface
//! and GPUI itself run on the host's main thread.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::sync::Arc;

use gpui::{Bounds, Pixels, Point, px};
use uuid::Uuid;

use crate::theme::SpaceTheme;

/// Event callback: window identity travels through `user_data` so the host
/// can route events without global lookups. Events are JSON strings; the
/// contract is documented in include/tangent_gpui.h.
pub type EventCallback = extern "C" fn(user_data: *mut c_void, event_json: *const c_char);

/// Reports where web content should be positioned within a window.
pub type ContentBoundsCallback =
    extern "C" fn(user_data: *mut c_void, x: i32, y: i32, width: i32, height: i32, corner_radius: i32);

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: Uuid,
    pub title: String,
    pub url: String,
    pub favicon_url: Option<String>,
    /// Favicon PNG bytes, pushed as a bitmap over FFI: the chrome never fetches
    /// one itself. None when the host has no favicon yet.
    pub favicon_png: Option<Arc<Vec<u8>>>,
    pub is_pinned: bool,
    /// True while the tab's WebContents is loading (host `contents->IsLoading()`).
    pub is_loading: bool,
    /// True while the tab is producing audible sound
    /// (host `contents->IsCurrentlyAudible()`).
    pub is_audible: bool,
    /// True while the tab's audio is muted (host `contents->IsAudioMuted()`).
    pub is_muted: bool,
    /// Non-zero split group id shared by the two tabs of a side-by-side split
    /// (0 = not split). The sidebar draws same-group rows as a bracketed pair.
    pub split_group: u32,
    /// True when the tab shows the distilled reader view (chrome-distiller://).
    pub is_reader: bool,
}

#[derive(Clone, Debug)]
pub struct Space {
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    /// The Chrome profile this space's tabs live in. Profiles are fully
    /// isolated (storage, cookies, extensions, sync) at the Chrome layer;
    /// a space is pinned to exactly one profile at a time.
    pub profile_id: String,
    pub profile_name: String,
    /// The space's look: 1-4 seed colors + grain + appearance. The window
    /// chrome re-derives its whole [`crate::theme::Theme`] from the ACTIVE
    /// space's `theme` at render time, so switching spaces retints the frame.
    /// Defaults to [`SpaceTheme::default_dark`] when the host pushes no colors.
    pub theme: SpaceTheme,
}

#[derive(Clone, Debug)]
pub struct SavedTab {
    pub id: Uuid,
    pub title: String,
    pub url: String,
    /// Decoded favicon PNG bytes pushed over FFI (None when the host has none).
    pub favicon_png: Option<Arc<Vec<u8>>>,
    pub space_id: Uuid,
    pub is_loaded: bool,
    /// The materialization is the window's current active tab.
    pub is_active: bool,
}

#[derive(Clone, Debug)]
pub struct BoostEditor {
    pub origin: String,
    pub css: String,
    pub enabled: bool,
    /// The css as seeded by the host — Save is inert while `css == seeded_css`
    /// (nothing to persist).
    pub seeded_css: String,
    /// When the panel opened; drives the 140ms open bloom.
    pub opened_at: std::time::Instant,
    /// Set on Save; the button reads "Saved" for 800ms, then reverts. The page
    /// updating live is the real confirmation — this is just closure.
    pub saved_flash: Option<std::time::Instant>,
}

/// An extension toolbar action to surface in the URL strip.
/// `icon_png` is the rasterized action icon (None -> puzzle-piece glyph);
/// `badge`/`has_popup` reflect the active tab.
#[derive(Clone, Debug)]
pub struct ExtensionAction {
    pub id: String,
    pub title: String,
    pub icon_png: Option<Arc<Vec<u8>>>,
    pub badge: String,
    pub has_popup: bool,
}

#[derive(Clone, Debug)]
pub struct ArchivedTab {
    pub title: String,
    pub url: String,
    pub favicon_png: Option<Arc<Vec<u8>>>,
}

/// An entry in the profile's Reading List (Chromium's synced ReadingListModel,
/// bridged over FFI). Newest-first as pushed.
#[derive(Clone, Debug)]
pub struct ReadingListEntry {
    pub url: String,
    pub title: String,
    pub is_read: bool,
    pub added_time_unix_sec: i64,
}

/// One entry in the History browse panel (Chromium's per-profile HistoryService,
/// pushed newest-first for the current query). `host` is pre-split by the host.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub host: String,
    pub visit_time_unix_sec: i64,
}

/// The open History browse panel's live state (its own search field).
#[derive(Clone, Debug)]
pub struct HistoryPanel {
    pub input: String,
    pub cursor: usize,
    pub select_all: bool,
    /// 0 = nothing armed; 1.. = 1-based row index (↑↓ navigation).
    pub selection: usize,
    pub opened_at: std::time::Instant,
}

/// One row in the Downloads library panel (per-profile DownloadManager,
/// pushed newest-first for the current query). `kind` is the host's
/// human-readable label ("Zip Archive", "PDF", ...); `id` is the stable
/// DownloadItem id echoed back in open/remove events.
#[derive(Clone, Debug)]
pub struct DownloadRow {
    pub filename: String,
    pub kind: String,
    pub host: String,
    pub path: String,
    pub time_unix_sec: i64,
    pub id: u32,
    /// The file's rendered type icon (32px PNG from NSWorkspace), None until
    /// the host push carries it.
    pub icon_png: Option<Arc<Vec<u8>>>,
}

/// One site Boost in the Library's Boosts section (host-pushed from the
/// BoostRegistry; `css_preview` is the first line, pre-truncated).
#[derive(Clone, Debug)]
pub struct BoostRow {
    pub origin: String,
    pub enabled: bool,
    pub css_preview: String,
}

/// Which surface the Library (the view that replaces the sidebar) is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibrarySection {
    Media,
    Downloads,
    Easels,
    Spaces,
    Boosts,
    ArchivedTabs,
}

#[derive(Clone, Debug)]
pub struct LibraryState {
    pub section: LibrarySection,
    pub opened_at: std::time::Instant,
    pub closing: Option<std::time::Instant>,
}

/// The open Downloads library panel's live state (its own search field).
#[derive(Clone, Debug)]
pub struct DownloadsPanel {
    pub input: String,
    pub cursor: usize,
    pub select_all: bool,
    /// 0 = nothing armed; 1.. = 1-based row index (↑↓ navigation).
    pub selection: usize,
    pub opened_at: std::time::Instant,
    /// Kind filter: 0=All 1=Images 2=Documents 3=Archives 4=Media 5=Other.
    pub kind_filter: u8,
    /// The Filter chip's menu is open.
    pub filter_open: bool,
}

/// The window profile's sync engine state (host pushes u8: 0=off 1=on 2=paused
/// 3=error). Only Paused/Error surface a tell on the rail chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SyncState {
    Off,
    On,
    Paused,
    Error,
}

impl SyncState {
    pub fn from_u8(n: u8) -> Self {
        match n {
            1 => SyncState::On,
            2 => SyncState::Paused,
            3 => SyncState::Error,
            _ => SyncState::Off,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Account {
    pub signed_in: bool,
    pub name: String,
    pub email: String,
    pub avatar_png: Option<Arc<Vec<u8>>>,
    pub sync_state: SyncState,
}

#[derive(Clone, Debug)]
pub struct Note {
    pub id: Uuid,
    pub title: String,
    pub body: String,
    pub updated_time_unix_sec: i64,
}

/// The open note capture panel's live state.
#[derive(Clone, Debug)]
pub struct NoteEditor {
    pub id: Uuid,
    /// Title '\n' body — one flat buffer; first line is the title.
    pub buffer: String,
    /// Last buffer sent via note_save — the dirty/pristine reconciliation point.
    pub flushed: String,
    /// When the panel opened; drives the 140ms open bloom.
    pub opened_at: std::time::Instant,
    /// Anchor for the 600ms autosave debounce (None = flushed/idle).
    pub last_edit: Option<std::time::Instant>,
    /// Set on flush; drives the 160ms identity-bar save pulse + "Saved" caption.
    pub save_pulse: Option<std::time::Instant>,
    /// Set on close; drives the 100ms exit before the state clears.
    pub closing: Option<std::time::Instant>,
}

/// What kind of omnibox match a [`PaletteSuggestion`] is (drives the row's
/// leading glyph). Maps the FFI `kind` byte: 0 url, 1 search, 2 history.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteSuggestionKind {
    /// A URL/navigation match (what-you-typed, navsuggest, URL completion).
    Url,
    /// A search suggestion (default-engine query).
    Search,
    /// A history match (a previously visited page).
    History,
}

impl PaletteSuggestionKind {
    pub fn from_u8(value: u8) -> Self {
        match value {
            1 => PaletteSuggestionKind::Search,
            2 => PaletteSuggestionKind::History,
            _ => PaletteSuggestionKind::Url,
        }
    }
}

#[derive(Clone, Debug)]
pub struct PaletteSuggestion {
    /// Display title (page title for url/history, query text for search).
    pub title: String,
    /// Exact destination URL to navigate to when chosen.
    pub url: String,
    pub kind: PaletteSuggestionKind,
}

#[derive(Clone, Debug)]
pub struct DownloadStatus {
    /// Display filename (host `DownloadItem::GetFileNameToReportUser()`); the
    /// pill clips it with `overflow_hidden`, matching tab-title truncation.
    pub filename: String,
    /// Completion fraction `0.0..=1.0`, or `-1.0` when indeterminate (the host
    /// couldn't determine the total size).
    pub progress: f32,
    /// 0 in-progress, 1 complete, 2 cancelled. (State 3 clears to `None` and
    /// never reaches here.)
    pub state: u8,
}

/// The global browser model shared by all windows: the space list (all
/// profiles) and cross-window UI flags. Tabs, saved tabs, and the active space
/// are PER-WINDOW (see [`WindowState`]): windows can host different profiles.
#[derive(Default)]
pub struct BrowserState {
    pub spaces: Vec<Space>,
    /// True once the "Drag to add Favorites" empty-state card was dismissed
    /// (session-scoped; it still re-appears as a drop target during a drag).
    pub favorites_hint_dismissed: bool,
}

thread_local! {
    pub static BROWSER: RefCell<BrowserState> = RefCell::new(BrowserState::default());
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteMode {
    Closed,
    Navigate,
    NewTab,
}

/// Which theme-picker control the pointer is currently dragging. Drives the
/// window-level mouse-move/up listeners (mirrors `sidebar_resizing`), so a
/// drag that travels over the web-content region keeps updating the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerDrag {
    /// The 2D hue/saturation field puck (x -> hue, y -> saturation).
    ColorField,
    /// The horizontal grain (film-noise) track (x -> 0..1).
    Grain,
    /// A gradient stop marker on the stop bar (the wrapped index selects which
    /// seed color). x -> the stop's offset (or shifts all stops when the
    /// move-together link is on).
    Stop(usize),
}

/// Where a drag gesture started; decides what dropping means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragSource {
    /// Ephemeral (Today) tab list: drop on Favorites pins, on the space
    /// header/saved area saves, within the list reorders.
    List,
    /// Favorites grid: dropping anywhere outside the grid unpins.
    Favorites,
    /// Saved-tabs list: a plain click opens; dragging out of the saved area
    /// removes the saved tab.
    Saved,
}

#[derive(Clone, Debug)]
pub struct TabDrag {
    /// Tab uuid for List/Favorites; the SavedTabGroupTab guid for Saved.
    pub tab_id: Uuid,
    pub title: String,
    pub url: String,
    pub favicon_png: Option<Arc<Vec<u8>>>,
    pub source: DragSource,
    pub started_at: gpui::Point<Pixels>,
    pub position: gpui::Point<Pixels>,
    /// Set once the pointer passes the threshold: the ghost renders and the
    /// drop zones arm.
    pub active: bool,
}

/// Per-window viewport state.
pub struct WindowState {
    /// This window's tab pool (the union of its profile's windows, pushed by
    /// the host per-window).
    pub tabs: Vec<Tab>,
    /// Saved tabs for this window's profile (all its spaces; the sidebar
    /// filters to `active_space_id`).
    pub saved_tabs: Vec<SavedTab>,
    /// Archived tabs for this window's active space (host-pushed), reopenable
    /// from the command palette.
    pub archived_tabs: Vec<ArchivedTab>,
    /// Extension toolbar actions for this window's active tab (host-pushed).
    pub extension_actions: Vec<ExtensionAction>,
    /// Active tab's zoom percent (host-pushed). 100 = default (no indicator).
    pub zoom_percent: i32,
    /// Local hour (0–23) for the empty-state greeting, pushed by the host on
    /// each state push. 255 = unset → the greeting falls back to "Good evening".
    pub local_hour: u8,
    /// The profile's Reading List entries (newest-first), pushed by the host's
    /// ReadingListBridge. Rendered as a collapsible sidebar section.
    pub reading_list: Vec<ReadingListEntry>,
    /// The active space's Notes (newest-created-first), host-filtered per space.
    pub notes: Vec<Note>,
    /// The open note capture panel, if any.
    pub note_editor: Option<NoteEditor>,
    /// The window profile's Google account (None = not yet pushed / loading).
    pub account: Option<Account>,
    /// The last-pushed History result set (newest-first) + the open browse panel.
    pub history: Vec<HistoryEntry>,
    /// Start of local today (unix secs) + today's packed yyyymmdd, for the
    /// panel's TODAY/YESTERDAY/date grouping without timezone logic in GPUI.
    pub history_midnight_unix_sec: i64,
    pub history_today_ymd: u32,
    pub history_panel: Option<HistoryPanel>,
    /// Downloads library (host pushes newest-first for the current query).
    pub downloads_list: Vec<DownloadRow>,
    pub downloads_panel: Option<DownloadsPanel>,
    /// The Library view (sidebar-replacing): `Some` while open/animating.
    pub library: Option<LibraryState>,
    /// Site boosts for the Library's Boosts section (host-pushed).
    pub boosts_list: Vec<BoostRow>,
    pub boost_editor: Option<BoostEditor>,
    /// The space this window is showing.
    pub active_space_id: Option<Uuid>,
    /// Live sidebar slide on a space switch: (direction, start). Direction is
    /// +1.0 when moving to a space RIGHTWARD in the rail (content slides in
    /// from the right), -1.0 leftward. Cleared when the ease completes.
    pub space_slide: Option<(f32, std::time::Instant)>,
    pub active_tab_id: Option<Uuid>,
    pub url_text: String,
    /// Whether the active tab can navigate back/forward (host-pushed; the
    /// nav cluster dims and ignores clicks when false).
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Page theme color (<meta name=theme-color>) tinting the URL strip so it
    /// reads as the top of the page; None -> neutral viewport-top tone.
    pub url_bar_color: Option<gpui::Hsla>,
    pub palette_mode: PaletteMode,
    pub palette_input: String,
    /// Byte offset of the insertion caret within `palette_input`
    /// (`0..=palette_input.len()`, always kept on a UTF-8 char boundary).
    pub palette_cursor: usize,
    /// True after cmd+a: the whole input is selected, so the next text input
    /// or deletion replaces all of it and the render draws a selection band.
    pub palette_select_all: bool,
    /// Which palette row is armed: 0 = the typed input's default action
    /// (navigate/search), 1..=N = the Nth tab suggestion (up/down arrows).
    pub palette_selection: usize,
    /// Omnibox autocomplete rows for the current palette input (history +
    /// search suggestions + URL completion), pushed by the host on each
    /// `palette_query`. Empty while the palette is closed or the input is
    /// empty. Rendered below the open-tab matches by the frame.
    pub palette_suggestions: Vec<PaletteSuggestion>,
    /// Inline space-rename editor: (space id, live edit buffer). Some while the
    /// user is renaming a space in the sidebar header — the host started it via
    /// begin_space_rename and routed keys to GPUI (like the palette). Enter
    /// commits (space_renamed), Escape cancels; both emit rename_ended.
    pub rename_space: Option<(Uuid, String)>,
    /// Inline tab-rename editor: (tab id, live edit buffer). Mirrors
    /// `rename_space` but for a sidebar tab row; seeded by begin_tab_rename.
    pub rename_tab: Option<(Uuid, String)>,
    /// Open tab context menu: (tab id, anchor position in window coords). Some
    /// while a right-click menu (Split / Rename / Copy / Close) is shown.
    pub tab_menu: Option<(Uuid, Point<Pixels>)>,
    pub sidebar_width: Pixels,
    /// Cmd+S collapses the sidebar; content reflows to full width.
    pub sidebar_collapsed: bool,
    /// Auto-hide mode: the sidebar is out of the content flow (content
    /// full width) and slides in as a floating OVERLAY only while the left
    /// edge is hovered (`sidebar_peek`). Distinct from `sidebar_collapsed`
    /// (fully gone). Toggled by the sidebar pin control.
    pub sidebar_autohide: bool,
    /// True while an auto-hidden sidebar is hover-revealed (floating overlay).
    pub sidebar_peek: bool,
    /// True while the user drags the sidebar's right-edge resize handle.
    /// Mirrored to the host via sidebar_resize_started/_ended events so it
    /// keeps forwarding drag moves that cross the web-content region.
    pub sidebar_resizing: bool,
    /// Set when another window took this window's last tab: (tab id, title).
    /// The frame renders a bring-back ghost in the content region.
    pub ghost: Option<(Uuid, String)>,
    /// True when this window has zero tabs under the no-NTP model (host pushes
    /// it via `tangent_gpui_window_set_empty`). Stored only — NOT yet rendered;
    /// a future empty-state surface reads it.
    pub empty_state: bool,
    /// HTML5 fullscreen on the active/transplanted tab: the chrome hides
    /// and the content hole fills the whole window.
    pub fullscreen: bool,
    pub theme_picker_open: bool,
    /// Current page of the picker's preset-swatch strip (paged by the </>
    /// arrows).
    pub theme_picker_page: usize,
    /// Which picker control is being dragged, if any. `Some` keeps the
    /// window-level move/up listeners live (like `sidebar_resizing`).
    pub picker_drag: Option<PickerDrag>,
    /// Window-space bounds of the hue/saturation field, captured each paint by
    /// a `canvas` probe so pointer positions can be mapped to hue/saturation.
    pub picker_field_bounds: Option<Bounds<Pixels>>,
    /// Window-space bounds of the grain track, captured the same way.
    pub picker_grain_bounds: Option<Bounds<Pixels>>,
    /// Window-space bounds of the gradient stop bar, captured the same way so
    /// stop drags (and empty-bar add clicks) map a pointer x to an offset.
    pub picker_stop_bar_bounds: Option<Bounds<Pixels>>,
    /// The preset hue the puck is currently snapped to, if any — used to fire
    /// the alignment haptic only on ENTERING a snap, not every move within it.
    pub picker_snapped_hue: Option<f32>,
    /// Which gradient stop the picker edits: the color field and remove control
    /// act on `seed_colors[picker_selected_stop]`.
    pub picker_selected_stop: usize,
    pub picker_link_stops: bool,
    /// Previous normalized pointer x during a stop drag, so link-mode moves
    /// apply an incremental delta rather than an absolute position.
    pub picker_stop_drag_prev: Option<f32>,
    /// The offset a dragged stop is currently snapped to (edge/neighbour), so
    /// the alignment haptic fires only on ENTERING a snap.
    pub picker_stop_snap: Option<f32>,
    /// A live tab drag gesture (drag-to-pin / drag-to-save), if any. `Some`
    /// keeps window-level move/up listeners live (like `sidebar_resizing`).
    pub tab_drag: Option<TabDrag>,
    /// Window-space bounds of the Favorites (pinned) grid drop zone, captured
    /// each paint by a `canvas` probe so drops can be hit-tested manually.
    pub favorites_zone_bounds: Option<Bounds<Pixels>>,
    /// Window-space bounds of the space-header + saved-tabs drop zone.
    pub saved_zone_bounds: Option<Bounds<Pixels>>,
    /// Window-space bounds of the ephemeral (Today) tab list.
    pub today_zone_bounds: Option<Bounds<Pixels>>,
    /// While a drag (any source) hovers the Today list: the insertion slot
    /// under the cursor (index into the regular-tab list; `len` = after the
    /// last row). Drives the insertion-line indicator and positioned drops.
    pub drag_insert_slot: Option<usize>,
    /// While a List drag hovers the saved area: the insertion slot within the
    /// saved rows (`len` = end). Drives the saved-side insertion line.
    pub saved_insert_slot: Option<usize>,
    /// Which drop zone the drag currently hovers (0 none / 1 favorites /
    /// 2 saved / 3 today-list) — haptics fire on transitions only.
    pub drag_hover_zone: u8,
    pub download: Option<DownloadStatus>,
    pub download_history: Vec<DownloadStatus>,
    pub width: f64,
    pub height: f64,
    pub user_data: *mut c_void,
    pub event_callback: Option<EventCallback>,
    pub content_bounds_callback: Option<ContentBoundsCallback>,
}

impl WindowState {
    pub fn new(
        width: f64,
        height: f64,
        user_data: *mut c_void,
        event_callback: Option<EventCallback>,
        content_bounds_callback: Option<ContentBoundsCallback>,
    ) -> Self {
        Self {
            tabs: Vec::new(),
            saved_tabs: Vec::new(),
            archived_tabs: Vec::new(),
            extension_actions: Vec::new(),
            zoom_percent: 100,
            local_hour: 255,
            reading_list: Vec::new(),
            notes: Vec::new(),
            note_editor: None,
            account: None,
            history: Vec::new(),
            history_midnight_unix_sec: 0,
            history_today_ymd: 0,
            history_panel: None,
            downloads_list: Vec::new(),
            downloads_panel: None,
            library: None,
            boosts_list: Vec::new(),
            boost_editor: None,
            active_space_id: None,
            space_slide: None,
            active_tab_id: None,
            url_text: String::new(),
            can_go_back: false,
            can_go_forward: false,
            url_bar_color: None,
            palette_mode: PaletteMode::Closed,
            palette_input: String::new(),
            palette_cursor: 0,
            palette_select_all: false,
            palette_selection: 0,
            palette_suggestions: Vec::new(),
            rename_space: None,
            rename_tab: None,
            tab_menu: None,
            sidebar_width: px(200.0),
            sidebar_collapsed: false,
            sidebar_autohide: false,
            sidebar_peek: false,
            sidebar_resizing: false,
            ghost: None,
            empty_state: false,
            fullscreen: false,
            theme_picker_open: false,
            theme_picker_page: 0,
            picker_drag: None,
            picker_field_bounds: None,
            picker_grain_bounds: None,
            picker_stop_bar_bounds: None,
            picker_snapped_hue: None,
            picker_selected_stop: 0,
            picker_link_stops: false,
            picker_stop_drag_prev: None,
            picker_stop_snap: None,
            tab_drag: None,
            favorites_zone_bounds: None,
            saved_zone_bounds: None,
            today_zone_bounds: None,
            drag_insert_slot: None,
            saved_insert_slot: None,
            drag_hover_zone: 0,
            download: None,
            download_history: Vec::new(),
            width,
            height,
            user_data,
            event_callback,
            content_bounds_callback,
        }
    }

    pub fn send_event(&self, event_json: &str) {
        if let Some(callback) = self.event_callback {
            if let Ok(c_str) = CString::new(event_json) {
                callback(self.user_data, c_str.as_ptr());
            }
        }
    }

    /// Width the CONTENT reserves for the sidebar. Cmd+S collapse = 0.
    /// Auto-hide = a thin 8px peek edge (so the left-edge hot-zone stays in
    /// the frame region and receives hover), expanding to the full sidebar
    /// while peeked (content reflows right — the sidebar is fully interactive
    /// then, no mouse-intercept plumbing needed).
    pub fn effective_sidebar_width(&self) -> Pixels {
        if self.library.is_some() {
            let base = if self.sidebar_collapsed { px(0.0) } else { self.sidebar_width };
            return px(f32::from(base).max(300.0));
        }
        if self.sidebar_collapsed {
            px(0.0)
        } else if self.sidebar_autohide {
            if self.sidebar_peek { self.sidebar_width } else { px(8.0) }
        } else {
            self.sidebar_width
        }
    }

    pub fn report_content_bounds(&self) {
        if let Some(callback) = self.content_bounds_callback {
            if self.fullscreen {
                // Fullscreen: content fills the whole window, no chrome, no
                // rounded corners.
                callback(
                    self.user_data,
                    0,
                    0,
                    self.width as i32,
                    self.height as i32,
                    0,
                );
                return;
            }
            let sidebar_width: f32 = self.effective_sidebar_width().into();
            let top_bar_height = 36.0_f32;
            let edge_padding = 8.0_f32;
            let corner_radius = 10;
            // The strip is the island's top section: content starts below
            // frame gutter + strip.
            let content_top = edge_padding + top_bar_height;

            let width = (self.width as f32 - sidebar_width - edge_padding).max(0.0) as i32;
            let height = (self.height as f32 - content_top - edge_padding).max(0.0) as i32;
            callback(
                self.user_data,
                sidebar_width as i32,
                content_top as i32,
                width,
                height,
                corner_radius,
            );
        }
    }

    /// Drop callbacks before teardown so nothing re-enters a dying window.
    pub fn clear_callbacks(&mut self) {
        self.event_callback = None;
        self.content_bounds_callback = None;
        self.user_data = std::ptr::null_mut();
    }
}
