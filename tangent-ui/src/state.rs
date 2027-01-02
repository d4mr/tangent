//! Browser state.
//!
//! Spaces are process-global projections; tabs are per-window profile unions. A
//! window is a viewport with its own active tab, palette, and geometry. All
//! state lives in thread-locals because the FFI surface and the chrome run on
//! the host's main thread.

use std::cell::RefCell;
use std::ffi::{c_char, c_void};
use std::rc::Rc;
use std::sync::Arc;

use crate::ui_types::{Bounds, Hsla, Pixels, PngImage, point, px, size};
use objc2_core_foundation::CFRetained;
use objc2_core_video::CVPixelBuffer;
use serde::ser::{Serialize, SerializeStruct, Serializer};
use uuid::Uuid;

use crate::theme::{INCOGNITO_PRESET, SpaceTheme};

/// Chromium's `security_state::SecurityLevel` for one page's visible navigation
/// entry, exactly as `SecurityStateTabHelper` reports it. A host fact: the
/// chrome never derives it, and the top bar's marker is a projection of it
/// together with the URL it was reported for (frame/page_identity.rs).
///
/// It always crosses the FFI in the same call as that URL, so the two cannot
/// describe different pages: a lock next to another page's address is the one
/// failure this indicator must never have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SecurityLevel {
    /// Neither secure nor insecure (`NONE`): internal pages, files,
    /// about:blank, localhost, and anything the host could not classify.
    #[default]
    Neutral,
    /// HTTPS with a valid certificate (`SECURE`).
    Secure,
    /// Shown as not secure (`WARNING`): HTTP, data:, or HTTPS that ran
    /// insecure content.
    Warning,
    /// A serious problem (`DANGEROUS`): certificate errors, malware,
    /// phishing.
    Dangerous,
}

impl SecurityLevel {
    /// Decode the host's raw `security_state::SecurityLevel` value.
    ///
    /// The numbering is Chromium's own (3, 5, 6; the gaps are retired
    /// levels). A value this build does not know is external input, not a
    /// programmer bug, so it decodes to [`SecurityLevel::Neutral`]: an
    /// unrecognised level must never earn a lock.
    pub fn from_host(raw: u8) -> Self {
        match raw {
            3 => Self::Secure,
            5 => Self::Dangerous,
            6 => Self::Warning,
            _ => Self::Neutral,
        }
    }
}

/// A host-pushed PNG, owned once at ingress (`copy_png`): a render hands out
/// the same `Arc` and never hashes or copies. The decode caches key on that
/// allocation, and the bytes stay readable through `.bytes()`.
pub type Png = Arc<PngImage>;

/// Chromium runtime profile identity. Regular profiles use their directory
/// key; OTR profiles use the process-local runtime token supplied by Chromium.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProfileKey(Arc<str>);

impl ProfileKey {
    /// `None` for an empty key. Host input is hostile: ingress rejects the one
    /// malformed row or command and keeps the rest, never panics on it.
    pub(crate) fn parse(value: impl Into<Arc<str>>) -> Option<Self> {
        let value = value.into();
        (!value.is_empty()).then_some(Self(value))
    }

    #[cfg(test)]
    pub(crate) fn new(value: impl Into<Arc<str>>) -> Self {
        Self::parse(value).expect("test profile key must not be empty")
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The only key by which a live tab may be indexed or compared.
///
/// The profile is a primitive fact of the live Chromium tab instance.
/// Chromium's identity authority is `(Profile, TangentTabId)`, and a tab in the
/// per-profile FAVORITES host has no space at all. `Space.profile_id` is a
/// separate WorkspaceState binding; using it to reconstruct a live tab's
/// profile would both infer across authorities and fail for those favorites.
/// Consequently the host pushes the primitive profile fact on `TabInfo`, and
/// this field is Rust's sole path to a live tab's profile.
///
/// `uuid()` is only for labels and for the FFI, once this complete target is
/// held. Comparing its result is a bug: compare `TabKey` values instead.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TabTarget {
    profile: ProfileKey,
    tab_id: Uuid,
}

impl TabTarget {
    /// `None` for a nil UUID (see [`ProfileKey::parse`]).
    pub(crate) fn parse(profile: ProfileKey, id: Uuid) -> Option<Self> {
        (!id.is_nil()).then_some(Self {
            profile,
            tab_id: id,
        })
    }

    #[cfg(test)]
    pub(crate) fn new(profile: ProfileKey, id: Uuid) -> Self {
        Self::parse(profile, id).expect("test tab UUID must not be nil")
    }

    pub(crate) fn uuid(&self) -> Uuid {
        self.tab_id
    }

    pub(crate) fn profile_key(&self) -> &str {
        self.profile.as_str()
    }
}

impl Serialize for TabTarget {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut target = serializer.serialize_struct("TabTarget", 2)?;
        target.serialize_field("profile_key", self.profile.as_str())?;
        target.serialize_field("tab_id", &self.tab_id.to_string())?;
        target.end()
    }
}

/// Compatibility name for projection indexes. It is the exact same complete
/// command target, so a live-tab key cannot be converted into a UUID-only
/// command by changing types.
pub type TabKey = TabTarget;

/// The only key by which a BookmarkModel saved row may be indexed or compared.
/// Bookmark node ids are profile-scoped too: sync/import can reproduce the
/// same UUID in two profile domains, and a window's saved-row push is a union.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SavedKey {
    profile: ProfileKey,
    id: Uuid,
}

impl SavedKey {
    /// Production keys come only from a [`SavedTarget`]; tests build
    /// them directly.
    #[cfg(test)]
    pub(crate) fn new(profile: ProfileKey, id: Uuid) -> Self {
        assert!(!id.is_nil(), "test saved UUID must not be nil");
        Self { profile, id }
    }

    /// UUID access is only for rendering/FFI projection. A host command must
    /// first construct [`SavedTarget`] with the row's captured owning space.
    pub(crate) fn uuid(&self) -> Uuid {
        self.id
    }
}

/// Immutable authority target for a BookmarkModel row or folder. The space
/// binding is captured with the row's owning profile so a deferred command
/// cannot follow the viewport across a switch or profile rebind.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SavedTarget {
    profile: ProfileKey,
    space_id: Uuid,
    saved_id: Uuid,
}

impl SavedTarget {
    /// `None` when either UUID is nil (see [`ProfileKey::parse`]).
    pub(crate) fn parse(profile: ProfileKey, space_id: Uuid, saved_id: Uuid) -> Option<Self> {
        (!space_id.is_nil() && !saved_id.is_nil()).then_some(Self {
            profile,
            space_id,
            saved_id,
        })
    }

    #[cfg(test)]
    pub(crate) fn new(profile: ProfileKey, space_id: Uuid, saved_id: Uuid) -> Self {
        Self::parse(profile, space_id, saved_id).expect("test saved target UUIDs must not be nil")
    }

    pub(crate) fn key(&self) -> SavedKey {
        // Both parts were validated when this target was parsed.
        SavedKey {
            profile: self.profile.clone(),
            id: self.saved_id,
        }
    }

    pub(crate) fn space_uuid(&self) -> Uuid {
        self.space_id
    }

    pub(crate) fn matches_key(&self, key: &SavedKey) -> bool {
        self.profile == key.profile && self.saved_id == key.id
    }
}

impl Serialize for SavedTarget {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut target = serializer.serialize_struct("SavedTarget", 3)?;
        target.serialize_field("profile_key", self.profile.as_str())?;
        target.serialize_field("space_id", &self.space_id.to_string())?;
        target.serialize_field("saved_id", &self.saved_id.to_string())?;
        target.end()
    }
}

/// One endpoint of the discrete space-sheet slide. The create-Space draft is
/// presented as a virtual space column, so it travels on the same clock and
/// through the same render path as committed spaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpaceSlideSurface {
    Space,
    Draft,
}

/// Root-owned discrete presentation transition. `direction` follows rail
/// order: +1 enters from the right, -1 enters from the left.
#[derive(Clone, Copy, Debug)]
pub struct SpaceSlide {
    pub direction: f32,
    pub started: std::time::Instant,
    pub from: SpaceSlideSurface,
    pub to: SpaceSlideSurface,
}

impl SpaceSlide {
    pub fn new(direction: f32, from: SpaceSlideSurface, to: SpaceSlideSurface) -> Self {
        Self {
            direction,
            started: std::time::Instant::now(),
            from,
            to,
        }
    }
}

/// Event callback: window identity travels through `user_data` so the host
/// can route events without global lookups. Events are JSON strings; the
/// contract is documented in the FFI header.
pub type EventCallback = extern "C" fn(user_data: *mut c_void, event_json: *const c_char);

/// Places the page: the island and, in it, each pane's page and docked
/// DevTools (`crate::devtools_dock`). Called on every viewport geometry
/// delivery; `layout` is valid for the call only.
pub type PageLayoutCallback =
    extern "C" fn(user_data: *mut c_void, layout: *const crate::PageLayoutInfo);

/// `(x, y, width, height, corner_radius)` in window space -- the shape every
/// viewport geometry report carries across the FFI.
pub type ViewportRect = (i32, i32, i32, i32, i32);

/// Reports unconditional chrome-owned Peek geometry for this viewport.
pub type PeekBoundsCallback = extern "C" fn(
    user_data: *mut c_void,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    corner_radius: i32,
);

/// The Peek's live presentation facts, as one render computed them and as
/// last delivered to the host (`WindowState::report_peek_presentation`).
/// Compared whole: the report fires when any field changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeekPresentationReport {
    pub recede: f32,
    pub scrim_argb: u32,
    /// The Peek page's currently presented rect, or `None` for no Peek page.
    pub presented: Option<(i32, i32, i32, i32)>,
    /// The link snapshot's opacity over it (0 = none).
    pub snapshot_alpha: f32,
    /// The opaque plate under the page / snapshot this tick
    /// (`frame::peek_plate_color`, packed `0xAARRGGBB`).
    pub plate_argb: u32,
}

/// One captured web-content frame (an IOSurface-backed CVPixelBuffer), where
/// its page belongs in the window, and which part of the buffer holds it. All
/// three are host facts about this one frame and cross the FFI in one call,
/// so a frame is never placed or sized by another frame's facts.
#[derive(Clone)]
pub struct ContentFrame {
    pub buffer: CFRetained<CVPixelBuffer>,
    /// The captured page view's rect in the window, in points, top-down, at
    /// the size the page had when this frame was captured. It is the island
    /// only while nothing shares it: docked DevTools and a split's other pane
    /// take part of the island, and a frame painted across the whole island
    /// stretches the page.
    pub bounds: Bounds<Pixels>,
    /// The part of the buffer the page fills, in buffer pixels. The buffer
    /// keeps its pinned size while the page resizes, and viz letterboxes a
    /// page of another size inside it, so this is the whole buffer only once
    /// the two agree.
    pub content: Bounds<f32>,
}

impl ContentFrame {
    /// The host's facts as a frame, or `None` when no pixel can land: a page
    /// rect that is not finite or is empty, or a content rect that is empty or
    /// leaves the buffer.
    pub fn new(
        buffer: CFRetained<CVPixelBuffer>,
        (x, y, width, height): (f64, f64, f64, f64),
        (content_x, content_y, content_width, content_height): (i32, i32, i32, i32),
    ) -> Option<Self> {
        let finite = [x, y, width, height].iter().all(|value| value.is_finite());
        if !finite || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let buffer_width = objc2_core_video::CVPixelBufferGetWidth(&buffer) as i64;
        let buffer_height = objc2_core_video::CVPixelBufferGetHeight(&buffer) as i64;
        let (content_x, content_y) = (i64::from(content_x), i64::from(content_y));
        let (content_width, content_height) = (i64::from(content_width), i64::from(content_height));
        let inside = content_x >= 0
            && content_y >= 0
            && content_width > 0
            && content_height > 0
            && content_x + content_width <= buffer_width
            && content_y + content_height <= buffer_height;
        inside.then(|| Self {
            buffer,
            bounds: Bounds::new(
                point(px(x as f32), px(y as f32)),
                size(px(width as f32), px(height as f32)),
            ),
            content: Bounds::new(
                point(content_x as f32, content_y as f32),
                size(content_width as f32, content_height as f32),
            ),
        })
    }

    /// Where the whole buffer paints so that its content lands exactly on
    /// `target`. Painted clipped to `target`, so letterbox bars stay outside.
    pub fn buffer_bounds(&self, target: Bounds<Pixels>) -> Bounds<Pixels> {
        let scale_x = f32::from(target.size.width) / self.content.size.width;
        let scale_y = f32::from(target.size.height) / self.content.size.height;
        let buffer_width = objc2_core_video::CVPixelBufferGetWidth(&self.buffer) as f32;
        let buffer_height = objc2_core_video::CVPixelBufferGetHeight(&self.buffer) as f32;
        Bounds::new(
            point(
                target.origin.x - px(self.content.origin.x * scale_x),
                target.origin.y - px(self.content.origin.y * scale_y),
            ),
            size(px(buffer_width * scale_x), px(buffer_height * scale_y)),
        )
    }
}

/// Matches `TangentPeekPresentationCallback`: the Peek's LIVE presentation
/// facts for the host's native layer effects. The chrome owns the clocks and
/// reports; the host applies and never interprets.
pub type PeekPresentationCallback = extern "C" fn(
    user_data: *mut c_void,
    recede: f32,
    scrim_argb: u32,
    reveal_x: i32,
    reveal_y: i32,
    reveal_width: i32,
    reveal_height: i32,
    snapshot_alpha: f32,
    plate_argb: u32,
);

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub key: TabKey,
    pub title: String,
    pub url: String,
    /// Favicon PNG bytes, pushed as a bitmap over FFI: the chrome never fetches
    /// one itself. None when the host has no favicon yet.
    pub favicon_png: Option<Png>,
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
    /// The space this tab belongs to. `WindowState::tabs` holds the union of
    /// the displayed profile's spaces' tabs; renders filter by this (see
    /// [`WindowState::tabs_for_space`]).
    pub space_id: Uuid,
    /// `TANGENT_TAB_CAPTURE_*` bits (host: `MediaStreamCaptureIndicator`).
    /// Carried as a fact; no surface draws it yet.
    pub capture_flags: u8,
    /// The tab's own navigation history (its NavigationController): a split
    /// pane's bar reads its own tab's, never the window's.
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// The tab's own visible security level, for its pane's marker.
    pub security_level: SecurityLevel,
    /// The tab's own page colour, for its pane's bar cap (`None`: unknown).
    pub url_bar_color: Option<crate::ui_types::Hsla>,
    /// The host split this tab is in stacks its panes (TabStripModel's
    /// `SplitTabLayout::kStacked`); false outside a split. The sidebar's
    /// indicator turns into a short horizontal bar for it.
    pub split_stacked: bool,
    /// True when another Tangent window currently displays this live tab.
    pub in_other_window: bool,
}

/// A split's layout axis: the host model's fact, projected; never decided here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitLayout {
    SideBySide,
    Stacked,
}

impl SplitLayout {
    /// The wire value of `TangentSavedTabInfo::split_layout`: 0 is an
    /// ordinary folder (and any unknown value reads as one).
    pub fn from_host(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::SideBySide),
            2 => Some(Self::Stacked),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::SideBySide => "side_by_side",
            Self::Stacked => "stacked",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    /// Until the host binds, an empty tab projection says nothing about the session.
    pub host_bound: bool,
    pub id: Uuid,
    pub name: String,
    pub icon: String,
    /// The Chrome profile this space's tabs live in. Profiles are fully
    /// isolated (storage, cookies, extensions, sync) at the Chrome layer;
    /// a space is pinned to exactly one profile at a time.
    pub profile_id: String,
    /// The space's look: 1-3 seed colors + grain + appearance. The window
    /// chrome re-derives its whole [`crate::theme::Theme`] from the ACTIVE
    /// space's `theme` at render time, so switching spaces retints the frame.
    /// Defaults to [`SpaceTheme::default_dark`] when the host pushes no colors.
    pub theme: SpaceTheme,
}

/// A tab saved in a profile's BookmarkModel: listed, not loaded. Each window
/// receives a multi-profile union for swipe neighbors; the sidebar filters it
/// by `space_id`.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedTab {
    /// The row's complete identity: owning profile, owning space, row UUID,
    /// validated at ingress, so a row cannot exist without one.
    pub target: SavedTarget,
    pub title: String,
    pub url: String,
    /// Decoded favicon PNG bytes pushed over FFI (None when the host has none).
    pub favicon_png: Option<Png>,
    /// The durable tab identity this row binds, when it has one. Rows created
    /// for a URL that was never live carry `None`.
    ///
    /// This is the ONLY live-state binding the host pushes for a saved row.
    /// "Loaded" and "active" are derived from it against `tabs` /
    /// `active_tab_id` ([`WindowState::saved_is_loaded`],
    /// [`WindowState::saved_is_active`]) rather than shipped: shipping them
    /// would make them a CACHE of two authorities, and every mutation of either
    /// would have to re-push both projections. The profile half comes from this
    /// row's BookmarkModel owner in the SAME push, not from the separately
    /// published space catalog. A rebind may put those two projections at
    /// different revisions; joining through space would temporarily reinterpret
    /// an old row in the new profile domain.
    pub tab_key: Option<TabKey>,
    /// Persistent presentation stratum. Favorites remain here while unloaded;
    /// non-favorites render in the Saved section.
    pub is_favorite: bool,
    /// Ordinal among the space's favorites, assigned by the host's single
    /// SavedTabGroup walk (SyncSavedTabsToGpui). THE favorites order:
    /// renders sort by this and nothing else.
    pub favorite_index: u32,
    /// Optional BookmarkNode `tangent.icon` value for folder rows. It uses
    /// the same persisted grammar as space icons (emoji or `phosphor:*`).
    pub icon: String,
    /// This row is a BookmarkModel FOLDER inside the space folder (its `id`
    /// is the folder node's uuid; `url` is empty). The host emits the space
    /// walk depth-first, so a folder row is immediately followed by its
    /// subtree. Favorites rows are never folders.
    pub is_folder: bool,
    /// Nesting depth within the space folder: 0 = a direct child of the
    /// space folder. Combined with the flat depth-first push order this
    /// fully encodes the tree (parent = nearest preceding row one level up).
    pub depth: u8,
    /// Pushed row-domain Peek facts. Rust never correlates a separate Peek
    /// list with favourites to derive these values.
    pub has_peek: bool,
    pub peek_is_loading: bool,
    pub peek_favicon_png: Option<Png>,
    /// Folder rows only: `Some` when this folder is a saved split (the host
    /// read its split meta-info and found exactly two URL rows). A malformed
    /// folder arrives as `None` and renders as an ordinary folder.
    pub split_layout: Option<SplitLayout>,
    /// Local profile preference projected with the row. Unknown means closed.
    pub folder_open: bool,
}

impl SavedTab {
    pub(crate) fn target(&self) -> SavedTarget {
        self.target.clone()
    }

    pub(crate) fn key(&self) -> SavedKey {
        self.target.key()
    }

    pub(crate) fn space_id(&self) -> Uuid {
        self.target.space_uuid()
    }
}

/// Complete disposable overlay snapshot for this viewport.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeekSnapshot {
    pub generation: u64,
    pub anchor: TabTarget,
    pub peek_tab_id: Uuid,
    pub title: String,
    pub url: String,
    pub favicon_png: Option<Png>,
    pub is_loading: bool,
    pub is_audible: bool,
    pub is_muted: bool,
    /// The Peek's OWN navigation history, for its bar.
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// The clicked element's rect in window-logical px: where this Peek grows
    /// from. `None` when the host had no element to report, in which case the
    /// Peek grows from its own settled rect.
    pub origin: Option<ViewportRect>,
    /// Still OPENING: no native page is attached below the card's page area
    /// yet, so the frame paints an opaque placeholder there.
    pub is_opening: bool,
    /// The Peek PAGE's strip colour (host-derived exactly like
    /// [`WindowState::url_bar_color`]; `None` = unknown -> neutral
    /// viewport-top tone). The Peek bar is the page card's cap.
    pub strip_color: Option<Hsla>,
    /// PNG of the clicked LINK element's pixels at mouse-down: the card's first
    /// frame, painted darkened and scaled to the card's width, then faded out,
    /// by the frame only while [`Self::is_opening`] (no native Peek page exists
    /// yet), and by the host's Peek page LAYER at the frame's reported alpha
    /// from the attach on. `None` when the host had none (no link under the
    /// click, or the capture had not landed for this projection yet). When
    /// present, [`Self::origin`] is that element's rect.
    pub origin_snapshot: Option<Png>,
    /// The security level Chromium reports for the Peek page at [`Self::url`],
    /// pushed in the same struct so the two always describe one page.
    pub security_level: SecurityLevel,
}

/// One visible row of a space's Saved section after applying the profile's
/// folder preferences: an index into `WindowState::saved_tabs` plus the
/// tree facts renders and the drag machine both need. Produced by
/// [`WindowState::visible_saved_rows`] — the ONE place the flat depth-first
/// projection is turned into the on-screen row list, so the sidebar's rows
/// and the keyboard's order can never disagree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleSavedRow {
    /// Index into `WindowState::saved_tabs`.
    pub index: usize,
    pub depth: u8,
    pub is_folder: bool,
    /// Folder rows only: this folder reads closed. Its own disclosure is
    /// closed, or (a split tile excepted) it stands inside something closed.
    pub collapsed: bool,
    /// It stands inside a closed folder or the closed section, and shows
    /// only because it is an open tab or leads to one.
    pub in_closed: bool,
    /// Folder rows only: descendant URL-row count (the count badge).
    pub child_count: usize,
    /// A well-formed saved split: a folder
    /// the host tagged with a layout that holds two to four URL rows.
    /// Its rows are the tile's panes, never rows of their own, so they are
    /// not in the visible list. Anything else tagged is an ordinary folder.
    pub split: Option<SavedSplitRows>,
}

/// A saved split's rows, in pane order (indices into
/// `WindowState::saved_tabs`), and its stored layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSplitRows {
    pub layout: SplitLayout,
    pub panes: Vec<usize>,
}

/// A place between the Saved rows, named by a row on screen. A closed folder
/// or section shows only some of its rows, so a place is never an index: the
/// drop is resolved against the whole tree ([`WindowState::saved_slot_target`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SavedSlot {
    /// In front of everything in the space.
    Top,
    /// Directly in front of this row, in its folder.
    Before(SavedKey),
    /// Directly behind this row, in its folder.
    After(SavedKey),
    /// Behind everything in the space.
    End,
}

/// Where a Saved-section drop lands: a BookmarkModel parent (None = the space
/// folder itself) and the child of that parent it lands in front of (None =
/// append). Identities, not an index, because the host executes the drop
/// against its own model later. Produced by [`WindowState::saved_slot_target`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedDropTarget {
    pub parent_folder: Option<SavedKey>,
    pub before: Option<SavedKey>,
}

/// One favorites-grid tile identity, in render order — the merged view of
/// live pinned tabs and persistent favorite rows the sidebar's grid shows.
/// Shared by the grid render and the drag machine's reorder slot math
/// ([`WindowState::favorite_tiles`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FavoriteTile {
    /// A live pinned tab (no durable saved row) — not reorderable.
    Live(TabKey),
    /// A persistent favorite row (BookmarkModel Favorites folder child);
    /// the payload is the saved id.
    Saved(SavedKey),
}

/// One addressable position in a window's displayed tab order
/// ([`WindowState::visible_tabs`]) — what Cmd+1..9 selects and Ctrl+Tab steps.
///
/// Deliberately its own type rather than a reuse of [`FavoriteTile`]: that
/// names a position in the favourites GRID, this names a position in the whole
/// displayed list (grid, Saved, Today). They coincide for the grid's prefix and
/// must not be conflated where they stop coinciding.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VisibleTab {
    /// A live tab — pinned (grid) or ordinary (Today).
    Live(TabKey),
    /// A persistent row, a favourite or a Saved row. It may have no live
    /// instance, in which case selecting it materializes the row rather than
    /// activating a WebContents.
    Saved(SavedKey),
}

impl From<FavoriteTile> for VisibleTab {
    fn from(tile: FavoriteTile) -> Self {
        match tile {
            FavoriteTile::Live(key) => VisibleTab::Live(key),
            FavoriteTile::Saved(key) => VisibleTab::Saved(key),
        }
    }
}

/// An extension toolbar action to surface in the URL strip.
/// `icon_png` is the rasterized action icon (None -> puzzle-piece glyph);
/// `badge` reflects the active tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionAction {
    pub id: String,
    pub title: String,
    pub icon_png: Option<Png>,
    pub badge: String,
    /// Chromium ToolbarActionsModel pin state. Pinned actions also render in
    /// the URL strip; the extensions menu remains the complete action list.
    pub pinned: bool,
}

/// An installed extension for the displayed space's profile, powering Tangent's
/// native Secant-rendered `tangent://extensions` page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon_png: Option<Png>,
    pub enabled: bool,
    pub pinned: bool,
    pub can_pin: bool,
    pub is_unpacked: bool,
    pub can_disable: bool,
    pub can_uninstall: bool,
}

/// One search engine option for the displayed space's profile, backed by
/// Chromium's `TemplateURLService`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct SearchEngineOption {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url_hint: String,
    pub is_default: bool,
    pub is_custom: bool,
}

/// One filter list entry projected from bundled uBlock Origin (`getLists`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct AdblockFilterList {
    pub key: String,
    pub title: String,
    pub group: String,
    pub support_url: String,
    pub enabled: bool,
    pub is_custom: bool,
    pub entry_count: i32,
    pub entry_used_count: i32,
}

/// Unix seconds as Chromium writes them: a JSON number with a fraction.
fn whole_seconds<'de, D: serde::Deserializer<'de>>(from: D) -> Result<i64, D::Error> {
    <f64 as serde::Deserialize>::deserialize(from).map(|seconds| seconds as i64)
}

/// Active-profile bundled uBlock Origin settings snapshot projected from
/// Chromium's ExtensionRegistry/ToolbarActionsModel and uBlock Origin's own
/// `vAPI.messaging` (`UBlockBridge`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct AdblockSettingsSnapshot {
    pub installed: bool,
    pub enabled: bool,
    pub ready: bool,
    pub bundled_available: bool,
    pub extension_id: String,
    pub version: String,
    pub incognito_enabled: bool,
    pub pinned_to_toolbar: bool,

    pub collapse_blocked: bool,
    pub show_icon_badge: bool,
    pub context_menu_enabled: bool,
    pub cloud_storage_enabled: bool,
    pub cloud_storage_supported: bool,
    pub ui_theme: String,
    pub ui_accent_custom: bool,
    pub ui_accent_custom0: String,
    pub color_blind_friendly: bool,
    pub tooltips_disabled: bool,
    pub advanced_user_enabled: bool,

    pub privacy_settings_supported: bool,
    pub prefetching_disabled: bool,
    pub hyperlink_auditing_disabled: bool,
    pub webrtc_ip_address_hidden: bool,
    pub can_leak_local_ip_addresses: bool,
    pub no_csp_reports: bool,
    pub cname_uncloak_supported: bool,
    pub cname_uncloak_enabled: bool,

    pub no_cosmetic_filtering: bool,
    pub no_large_media: bool,
    pub large_media_size: i32,
    pub no_remote_fonts: bool,
    pub no_scripting: bool,

    pub auto_update: bool,
    pub suspend_until_lists_are_loaded: bool,
    pub parse_cosmetic_filters: bool,
    pub ignore_generic_cosmetic_filters: bool,
    pub is_updating: bool,
    /// How the last list update ended: "updated", "current", "failed", or
    /// empty when none has ended yet.
    pub update_outcome: String,
    /// When it ended, in Unix seconds.
    #[serde(deserialize_with = "whole_seconds")]
    pub update_finished: i64,
    /// When the newest list in use was written; 0 when none was downloaded.
    #[serde(deserialize_with = "whole_seconds")]
    pub lists_updated: i64,
    pub net_filter_count: i32,
    pub cosmetic_filter_count: i32,
    pub storage_used_bytes: u64,
    pub filter_lists: Vec<AdblockFilterList>,
    pub trusted_sites: Vec<String>,
}

impl Default for AdblockSettingsSnapshot {
    fn default() -> Self {
        Self {
            installed: cfg!(test),
            enabled: cfg!(test),
            ready: cfg!(test),
            bundled_available: true,
            extension_id: "fkgkibajhfbepljeaefdnfnegdcjomkh".into(),
            version: if cfg!(test) {
                "1.77.4".into()
            } else {
                String::new()
            },
            incognito_enabled: true,
            pinned_to_toolbar: true,
            collapse_blocked: true,
            show_icon_badge: true,
            context_menu_enabled: true,
            cloud_storage_enabled: false,
            cloud_storage_supported: false,
            ui_theme: "auto".into(),
            ui_accent_custom: false,
            ui_accent_custom0: "#aca0f7".into(),
            color_blind_friendly: false,
            tooltips_disabled: false,
            advanced_user_enabled: false,
            privacy_settings_supported: true,
            prefetching_disabled: false,
            hyperlink_auditing_disabled: true,
            webrtc_ip_address_hidden: false,
            can_leak_local_ip_addresses: false,
            no_csp_reports: false,
            cname_uncloak_supported: false,
            cname_uncloak_enabled: true,
            no_cosmetic_filtering: false,
            no_large_media: false,
            large_media_size: 50,
            no_remote_fonts: false,
            no_scripting: false,
            auto_update: true,
            suspend_until_lists_are_loaded: true,
            parse_cosmetic_filters: true,
            ignore_generic_cosmetic_filters: false,
            is_updating: false,
            update_outcome: String::new(),
            update_finished: 0,
            lists_updated: 0,
            net_filter_count: if cfg!(test) { 112_450 } else { 0 },
            cosmetic_filter_count: if cfg!(test) { 48_320 } else { 0 },
            storage_used_bytes: 0,
            filter_lists: if cfg!(test) {
                vec![
                    AdblockFilterList {
                        key: "ublock-filters".into(),
                        title: "uBlock filters – Ads".into(),
                        group: "default".into(),
                        support_url: String::new(),
                        enabled: true,
                        is_custom: false,
                        entry_count: 42_000,
                        entry_used_count: 41_900,
                    },
                    AdblockFilterList {
                        key: "easylist".into(),
                        title: "EasyList".into(),
                        group: "ads".into(),
                        support_url: String::new(),
                        enabled: true,
                        is_custom: false,
                        entry_count: 68_000,
                        entry_used_count: 67_850,
                    },
                    AdblockFilterList {
                        key: "easyprivacy".into(),
                        title: "EasyPrivacy".into(),
                        group: "privacy".into(),
                        support_url: String::new(),
                        enabled: true,
                        is_custom: false,
                        entry_count: 51_000,
                        entry_used_count: 50_900,
                    },
                    AdblockFilterList {
                        key: "ublock-annoyances-cookies".into(),
                        title: "uBlock filters – Cookie Notices".into(),
                        group: "annoyances".into(),
                        support_url: String::new(),
                        enabled: false,
                        is_custom: false,
                        entry_count: 14_500,
                        entry_used_count: 0,
                    },
                ]
            } else {
                Vec::new()
            },
            trusted_sites: if cfg!(test) {
                vec![
                    "chrome-extension-scheme".into(),
                    "moz-extension-scheme".into(),
                ]
            } else {
                Vec::new()
            },
        }
    }
}

/// Active-profile Chromium settings snapshot pushed via
/// `tangent_gpui_window_set_browser_settings_json` for `tangent://settings`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct BrowserSettingsSnapshot {
    /// The profile these settings belong to. An Incognito window's are the
    /// regular profile's.
    pub profile_key: String,
    pub search_engines: Vec<SearchEngineOption>,
    pub default_search_engine_id: String,
    pub search_suggest_enabled: bool,
    pub search_suggest_available: bool,
    pub is_default_browser: bool,
    pub startup_mode: String,
    pub download_dir: String,
    pub prompt_for_download: bool,
    pub default_zoom_percent: i32,
    pub memory_saver_enabled: bool,
    pub hardware_acceleration: bool,
    /// Hours a tab may go unused before it is archived; 0 is Never, -1 not
    /// known yet. The host owns the default.
    pub archive_after_hours: i32,
    #[serde(default)]
    pub webkit_origins: Vec<String>,
    pub https_only_mode: bool,
    /// Warnings before listed sites, for this profile. None in a build with no
    /// server to ask: there is nothing to switch.
    #[serde(default)]
    pub safe_browsing: Option<bool>,
    /// An extension or a policy decides, not the person.
    #[serde(default)]
    pub safe_browsing_locked: bool,
    pub do_not_track: bool,
    pub global_privacy_control: bool,
    pub fingerprinting_protection: bool,
    pub strip_tracking_params: bool,
    pub block_privacy_sandbox: bool,
    pub webrtc_prevent_local_ip_leak: bool,
    pub webkit_content_blocking: bool,
    pub block_third_party_cookies: bool,
    /// What Chromium uses right now: `automatic`, `secure` or `off`.
    pub dns_over_https_mode: String,
    /// The server in use; empty unless the mode is `secure`.
    pub dns_over_https_templates: String,
    /// A policy, a managed Mac or parental controls decide, not the person.
    #[serde(default)]
    pub dns_over_https_locked: bool,
    /// The last text this window sent that isn't a DNS server.
    #[serde(default)]
    pub dns_over_https_refused: String,
    pub component_updater_proxy_url: String,
    pub extension_update_proxy_url: String,
    pub offer_save_passwords: bool,
    pub autofill_addresses: bool,
    pub autofill_payments: bool,
    /// Crash reports, for every profile alike; `None` in a build that has
    /// nowhere to send them.
    pub crash_reports: Option<CrashReports>,
    #[serde(default)]
    pub adblock: AdblockSettingsSnapshot,
}

/// What Crashpad's database on this Mac says, as the host last read it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(default)]
pub struct CrashReports {
    /// "Send crash reports": every report goes without a question.
    pub always_send: bool,
    /// Tangent's own crashes nobody has answered for.
    pub unanswered: u32,
    /// The last answer could not be carried out: the card says so and stays.
    pub answer_failed: bool,
    /// The last change of "Send crash reports" could not be written.
    pub setting_failed: bool,
}

impl CrashReports {
    /// Whether the card asks, in every window until one of them answers.
    pub fn asks(&self) -> bool {
        self.unanswered > 0 && !self.always_send
    }
}

impl Default for BrowserSettingsSnapshot {
    fn default() -> Self {
        Self {
            profile_key: String::new(),
            // Only the host knows this profile's engines. Never flash Google
            // as the default while a different profile is loading.
            #[cfg(not(test))]
            search_engines: Vec::new(),
            #[cfg(test)]
            search_engines: [
                ("google", "Google", "google.com"),
                ("duckduckgo", "DuckDuckGo", "duckduckgo.com"),
                ("kagi", "Kagi", "kagi.com"),
                ("perplexity", "Perplexity", "perplexity.ai"),
                ("brave", "Brave Search", "search.brave.com"),
                ("bing", "Bing", "bing.com"),
                ("ecosia", "Ecosia", "ecosia.org"),
                ("startpage", "Startpage", "startpage.com"),
                ("qwant", "Qwant", "qwant.com"),
                ("yahoo", "Yahoo", "yahoo.com"),
            ]
            .into_iter()
            .map(|(slug, name, domain)| SearchEngineOption {
                id: format!("curated:{slug}"),
                name: name.into(),
                keyword: domain.into(),
                url_hint: domain.into(),
                is_default: slug == "google",
                is_custom: false,
            })
            .collect(),
            default_search_engine_id: if cfg!(test) {
                "curated:google".into()
            } else {
                String::new()
            },
            search_suggest_enabled: false,
            search_suggest_available: cfg!(test),
            is_default_browser: false,
            startup_mode: "restore".into(),
            download_dir: "~/Downloads".into(),
            prompt_for_download: false,
            default_zoom_percent: 100,
            memory_saver_enabled: false,
            hardware_acceleration: true,
            archive_after_hours: -1,
            webkit_origins: Vec::new(),
            https_only_mode: true,
            safe_browsing: None,
            safe_browsing_locked: false,
            do_not_track: false,
            global_privacy_control: true,
            fingerprinting_protection: true,
            strip_tracking_params: true,
            block_privacy_sandbox: true,
            webrtc_prevent_local_ip_leak: true,
            webkit_content_blocking: true,
            block_third_party_cookies: true,
            dns_over_https_mode: "automatic".into(),
            dns_over_https_templates: String::new(),
            dns_over_https_locked: false,
            dns_over_https_refused: String::new(),
            component_updater_proxy_url: String::new(),
            extension_update_proxy_url: String::new(),
            offer_save_passwords: true,
            autofill_addresses: true,
            autofill_payments: true,
            crash_reports: None,
            adblock: AdblockSettingsSnapshot::default(),
        }
    }
}

/// Chromium's third-party-cookie control for one site
/// (`CookieControlsState`), or none shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiteCookies {
    Hidden,
    Blocked,
    Allowed,
}

/// One permission row of the site menu: Chromium's PageInfo row, its strings
/// verbatim. `on` is Chromium's toggle reading of the setting; only a
/// `settable` row can be toggled, and toggling asks Chromium for its own
/// "other state".
#[derive(Clone, Debug, PartialEq)]
pub struct SitePermission {
    pub kind: crate::surfaces::PermissionKind,
    pub title: String,
    pub state: String,
    pub on: bool,
    pub settable: bool,
    pub in_use: bool,
}

/// Which engine draws the page a window shows (a page that needs Apple FairPlay
/// plays in WebKit, in the same tab). The host owns the fact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageEngine {
    #[default]
    Chromium,
    WebKit,
}

impl PageEngine {
    /// The wire value in `HostEvent::PageEngineRequested`.
    pub fn wire(self) -> u8 {
        match self {
            PageEngine::Chromium => 0,
            PageEngine::WebKit => 1,
        }
    }

    /// Host input is hostile: an unknown value is the ordinary engine.
    pub fn from_host(value: u8) -> Self {
        if value == PageEngine::WebKit.wire() {
            PageEngine::WebKit
        } else {
            PageEngine::Chromium
        }
    }
}

/// The site menu's per-page facts (host-pushed; see
/// [`WindowState::site_controls`]). Every field is Chromium's.
#[derive(Clone, Debug, PartialEq)]
pub struct SiteControls {
    pub generation: u64,
    pub site: String,
    pub security_level: SecurityLevel,
    pub cookies: SiteCookies,
    pub cookies_enforced: bool,
    /// Sites allowed to use cookies on this page; `None` until counted.
    pub cookie_sites_allowed: Option<u32>,
    /// A WebKit page's origin always opens in WebKit.
    pub engine_remembered: bool,
    /// A WebKit page that can go back to Chromium.
    pub engine_switchable: bool,
    pub permissions: Vec<SitePermission>,
}

/// An entry in the profile's Reading List (Chromium's synced ReadingListModel,
/// bridged over FFI). Newest-first as pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingListEntry {
    pub url: String,
    pub title: String,
    pub is_read: bool,
}

/// One entry in the History browse panel (Chromium's per-profile HistoryService,
/// pushed newest-first for the current query). `host` is pre-split by the host.
#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub host: String,
    /// When it was visited, or archived for a row of [`HistoryView::Archived`].
    pub visit_time_unix_sec: i64,
    pub archived: Option<ArchivedMark>,
}

/// The visit's tab was archived, and a press on the row brings it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivedMark {
    /// The archive record's id.
    pub id: String,
    pub unix_sec: i64,
}

/// What a History page lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryView {
    #[default]
    All,
    /// Only tabs that were archived, newest archived first.
    Archived,
}

/// A row by what it stands for: visits arrive above it while it is armed.
#[derive(Clone, Copy, Debug)]
pub struct ArmedVisit {
    pub id: u64,
    /// Where it was, for when it is gone.
    pub index: usize,
}

/// One download (per-profile DownloadManager): a Library row, or an entry of
/// the in-flight set. `kind` is the host's human-readable label ("Zip
/// Archive", "PDF", ...); `id` is the stable DownloadItem id echoed back in
/// open/remove/command events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadRow {
    pub filename: String,
    pub kind: String,
    pub host: String,
    pub time_unix_sec: i64,
    pub id: u32,
    /// The file's picture or icon (80px PNG), None until the host has made it.
    pub icon_png: Option<Png>,
    pub received_bytes: i64,
    /// Expected size; `None` when the host does not know it.
    pub total_bytes: Option<i64>,
    pub state: DownloadState,
    /// The commands the host accepts for this download right now. Controls
    /// are drawn from this alone; the host refuses anything else.
    pub actions: DownloadActions,
    /// Why a held download waits, in Chromium's words; empty for any other.
    pub reason: String,
}

impl DownloadRow {
    /// Completion as `0.0..=1.0`, or `None` when the size is unknown.
    pub fn fraction(&self) -> Option<f32> {
        self.total_bytes
            .map(|total| (self.received_bytes as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }

    /// The command each control would send, in the order controls are drawn.
    pub fn commands(&self) -> impl Iterator<Item = crate::host_event::DownloadCommand> + '_ {
        use crate::host_event::DownloadCommand as C;
        [C::Pause, C::Resume, C::Retry, C::Cancel]
            .into_iter()
            .filter(|command| self.actions.allows(*command))
    }

    /// The answers a held download's warning takes, Chromium's preferred one
    /// first. Empty when it isn't held, or can only be answered on its page.
    pub fn answers(&self) -> Vec<crate::host_event::DownloadCommand> {
        use crate::host_event::DownloadCommand as C;
        [C::Discard, C::Keep]
            .into_iter()
            .filter(|command| self.actions.allows(*command))
            .collect()
    }

    /// Whether the row may leave the list. A download that offers Cancel is
    /// still running: removing it would cancel it unasked. The host applies
    /// the same rule to `downloads_remove`.
    pub fn removable(&self) -> bool {
        !self.actions.cancel
    }
}

/// A download's host state (`TANGENT_DOWNLOAD_STATE_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Held,
    InProgress,
    Paused,
    Complete,
    Cancelled,
    Interrupted,
}

/// The commands the host accepts for one download (`TANGENT_DOWNLOAD_ACTION_*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DownloadActions {
    pub pause: bool,
    pub resume: bool,
    pub cancel: bool,
    pub retry: bool,
    pub keep: bool,
    pub discard: bool,
}

impl DownloadActions {
    pub fn allows(self, command: crate::host_event::DownloadCommand) -> bool {
        use crate::host_event::DownloadCommand as C;
        match command {
            C::Pause => self.pause,
            C::Resume => self.resume,
            C::Cancel => self.cancel,
            C::Retry => self.retry,
            C::Keep => self.keep,
            C::Discard => self.discard,
        }
    }
}

/// Which catalog the space identity picker is browsing. Icons are the default:
/// they are cross-platform, monochrome, and visually consistent in the rail.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IconPickerTab {
    Icons,
    Emoji,
}

/// Durable target selected by the shared emoji/Phosphor picker.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum IconPickerTarget {
    Space(Uuid),
    SavedFolder(SavedTarget),
    /// Ephemeral create-space command state. It has no durable id and icon
    /// choices must never cross the host boundary.
    Draft,
}

/// One regular Chromium profile available to space creation/rebinding.
/// Host-pushed display projection only; profile identity remains Chromium's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileOption {
    pub key: String,
    pub name: String,
}

/// Why a profile deletion the user asked for was cancelled. The host
/// carries the fact; this crate owns the wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileDeletionRefusal {
    /// No surviving profile could be loaded or created to take the spaces.
    NoProfileForSpaces,
    /// A space bound to the profile could not move. Its move left it, its
    /// tabs and its saved folder on the profile, so nothing was deleted.
    SpaceCouldNotMove,
    WindowCouldNotMove,
    DeletionInProgress,
}

impl ProfileDeletionRefusal {
    /// `TANGENT_PROFILE_DELETION_REFUSED_*` in the FFI header.
    pub fn from_wire(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::NoProfileForSpaces),
            2 => Some(Self::SpaceCouldNotMove),
            3 => Some(Self::WindowCouldNotMove),
            4 => Some(Self::DeletionInProgress),
            _ => None,
        }
    }
}

/// The latest cancelled profile deletion. `generation` rises with every
/// cancellation, so each one is shown once, even for the same profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileDeletionRefused {
    pub profile_key: String,
    pub reason: ProfileDeletionRefusal,
    pub generation: u64,
}

/// The notice for a cancelled deletion. It names the profile by its display
/// name while the profile list still has it, which it should: the profile
/// was not deleted.
pub fn profile_deletion_refused_message(
    refused: &ProfileDeletionRefused,
    profiles: &[ProfileOption],
) -> String {
    let name = profiles
        .iter()
        .find(|profile| profile.key == refused.profile_key)
        .map_or_else(
            || "the profile".to_string(),
            |profile| format!("“{}”", profile.name),
        );
    match refused.reason {
        ProfileDeletionRefusal::NoProfileForSpaces => {
            format!("Didn’t delete {name}: no other profile could take its spaces")
        }
        ProfileDeletionRefusal::WindowCouldNotMove => {
            format!("Couldn’t keep a window open, so {name} wasn’t deleted")
        }
        ProfileDeletionRefusal::DeletionInProgress => {
            format!("Try deleting {name} again when the other profile finishes deleting")
        }
        ProfileDeletionRefusal::SpaceCouldNotMove => {
            format!("Didn’t delete {name}: one of its spaces couldn’t move")
        }
    }
}

/// A command that asked for a page of Settings, numbered so each asking is
/// shown once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsVisit {
    pub serial: u64,
    pub section: crate::commands::SettingsSection,
    /// It was for the row about archiving unused tabs, which comes into sight.
    pub archive_row: bool,
}

/// Which surface the Library (the view that replaces the sidebar) is showing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LibrarySection {
    Media,
    Downloads,
    Spaces,
}

/// The Library panel's minimum width: room for the rail plus a download's whole
/// name at body size. The panel opens at `max(sidebar_width,
/// LIBRARY_MIN_WIDTH)`, never narrower than this and never narrower than the
/// sidebar.
pub const LIBRARY_MIN_WIDTH: f32 = 340.0;

/// The Library replaces the sidebar. Only the frame tick reads its clock.
/// Both the reveal and the page edge interpolate from the last drawn frame,
/// including when the user reverses a slide before it finishes.
#[derive(Clone, Debug)]
pub struct LibraryState {
    pub section: LibrarySection,
    /// Section under the full-window Spaces overview.
    pub return_section: LibrarySection,
    open: bool,
    clock: crate::frame::anim::AnimClock,
    from_width: f32,
    from_reveal: f32,
    eased: f32,
}

impl LibraryState {
    pub fn opening(section: LibrarySection, width: f32, previous: Option<&Self>) -> Self {
        let mut clock = crate::frame::anim::AnimClock::new();
        clock.start();
        Self {
            section,
            return_section: match previous.filter(|lib| lib.is_open()) {
                Some(lib) if lib.section == LibrarySection::Spaces => lib.return_section,
                Some(lib) => lib.section,
                None => LibrarySection::Downloads,
            },
            open: true,
            clock,
            from_width: width,
            from_reveal: previous.map_or(0.0, Self::reveal),
            eased: 0.0,
        }
    }

    pub fn close(&mut self, width: f32) {
        if self.open {
            self.from_reveal = self.reveal();
            self.from_width = width;
            self.open = false;
            self.eased = 0.0;
            self.clock.start();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn is_moving(&self) -> bool {
        self.clock.is_running()
    }

    #[cfg(test)]
    pub(crate) fn sample_at(&mut self, progress: f32) {
        self.clock.test_progress = Some(progress);
    }

    pub fn reveal(&self) -> f32 {
        let target = if self.open { 1.0 } else { 0.0 };
        self.from_reveal + (target - self.from_reveal) * self.eased
    }

    pub fn advance(&mut self) {
        if self.is_moving() {
            let t = self.clock.progress(crate::frame::anim::PANEL_ENTER_MS);
            self.eased = crate::frame::eased_out_cubic(t);
            if t >= 1.0 {
                self.clock.finish();
            }
        }
    }
}

/// The open Downloads library panel's live state (its own search field).
#[derive(Clone, Debug, Default)]
pub struct DownloadsPanel {
    pub input: String,
    /// 0 = nothing armed; 1.. = 1-based index into the section's visible
    /// items (Downloads rows, Media tiles).
    pub selection: usize,
    /// The kind filter in force; `None` shows every download.
    pub kind: Option<DownloadKind>,
}

/// How many Media tiles keep their picture. More than are ever in view: a
/// tile that lost its picture asks for it when it is built again.
pub const MEDIA_PICTURES: usize = 96;

/// What a Media tile has to show.
#[derive(Clone, Debug, PartialEq)]
pub enum MediaPicture {
    /// The host was not asked yet.
    Unasked,
    /// Asked: it is being made, or the file has none.
    Waiting,
    Ready(Png),
}

/// The pictures for Library > Media. Only tiles in view ask for theirs, so
/// neither the host nor this window holds one for every download. Oldest
/// question first, at most [`MEDIA_PICTURES`].
#[derive(Default)]
pub struct MediaPictures(std::collections::VecDeque<(u32, Option<Png>)>);

impl MediaPictures {
    pub fn of(&self, id: u32) -> MediaPicture {
        match self.0.iter().find(|(asked, _)| *asked == id) {
            None => MediaPicture::Unasked,
            Some((_, None)) => MediaPicture::Waiting,
            Some((_, Some(png))) => MediaPicture::Ready(png.clone()),
        }
    }

    /// Notes these tiles as asked for; returns those that were not yet.
    pub fn ask(&mut self, ids: &[u32]) -> Vec<u32> {
        let mut new = Vec::new();
        for id in ids.iter().take(MEDIA_PICTURES) {
            if self.of(*id) == MediaPicture::Unasked {
                self.0.push_back((*id, None));
                new.push(*id);
            }
        }
        self.0.drain(..self.0.len().saturating_sub(MEDIA_PICTURES));
        new
    }

    /// The host's pictures. One nobody waits for any more is dropped.
    pub fn answer(&mut self, pictures: Vec<(u32, Png)>) -> bool {
        let mut changed = false;
        for (id, png) in pictures {
            if let Some((_, held)) = self.0.iter_mut().find(|(asked, _)| *asked == id) {
                *held = Some(png);
                changed = true;
            }
        }
        changed
    }

    pub fn forget(&mut self) -> bool {
        let changed = !self.0.is_empty();
        self.0.clear();
        changed
    }
}

/// What a download is, for its thumbnail, its colour and the Library's kind
/// chips. Read from the file name's extension first (the host's label is
/// mime-derived and vaguer), then from the host's label.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum DownloadKind {
    Image,
    Video,
    Audio,
    Pdf,
    Document,
    Archive,
    App,
    Other,
}

impl DownloadKind {
    pub fn of(row: &DownloadRow) -> Self {
        Self::classify(&row.filename, &row.kind)
    }

    fn classify(filename: &str, host_label: &str) -> Self {
        let ext = filename
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        Self::from_token(&ext)
            .or_else(|| Self::from_token(&host_label.to_ascii_lowercase()))
            .unwrap_or(Self::Other)
    }

    fn from_token(token: &str) -> Option<Self> {
        Some(match token {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "heif" | "avif" | "svg" | "bmp"
            | "tif" | "tiff" | "ico" | "image" => Self::Image,
            "mp4" | "mov" | "m4v" | "mkv" | "webm" | "avi" | "video" | "movie" => Self::Video,
            "mp3" | "wav" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "aiff" | "audio" => {
                Self::Audio
            }
            "pdf" => Self::Pdf,
            "doc" | "docx" | "pages" | "txt" | "md" | "rtf" | "csv" | "tsv" | "xls" | "xlsx"
            | "numbers" | "key" | "ppt" | "pptx" | "json" | "html" | "text" | "document" => {
                Self::Document
            }
            "zip" | "rar" | "7z" | "gz" | "tgz" | "tar" | "xz" | "bz2" | "zip archive" => {
                Self::Archive
            }
            "dmg" | "pkg" | "app" | "iso" | "exe" | "msi" | "disk image" => Self::App,
            _ => return None,
        })
    }

    /// Images and video: what the Media section shows.
    pub fn is_media(self) -> bool {
        matches!(self, Self::Image | Self::Video)
    }

    /// The kind chip's word.
    pub fn plural(self) -> &'static str {
        match self {
            Self::Image => "Images",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Pdf => "PDFs",
            Self::Document => "Documents",
            Self::Archive => "Archives",
            Self::App => "Apps",
            Self::Other => "Other",
        }
    }

    /// Chip order: the order people look for things in.
    pub const ALL: [DownloadKind; 8] = [
        Self::Pdf,
        Self::Image,
        Self::Document,
        Self::Video,
        Self::Audio,
        Self::Archive,
        Self::App,
        Self::Other,
    ];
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

/// One omnibox autocomplete row shown in the command palette: history, search
/// suggestion, or URL completion. The host runs a Chromium
/// `AutocompleteController` on each `palette_query` and pushes the top matches
/// via `window_set_palette_suggestions`; the frame renders these below the
/// typed-input row. Cleared (pushed empty) when the palette closes. Choosing a
/// row emits `palette_suggestion_chosen` with its `url`.
#[derive(Clone, Debug)]
pub struct PaletteSuggestion {
    /// Display title (page title for url/history, query text for search).
    pub title: String,
    /// Exact destination URL to navigate to when chosen.
    pub url: String,
    pub kind: PaletteSuggestionKind,
}

/// Latest controllable media session across Tangent's permanent tab hosts.
/// Chromium remains authoritative; this is a per-window read-only projection.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaStatus {
    pub key: TabKey,
    /// None when the session has no unambiguous player to mute.
    pub player_muted: Option<bool>,
    pub title: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub artwork_png: Option<Png>,
    /// Total duration in milliseconds (`0` for live/indeterminate streams).
    pub duration_ms: u64,
    /// Last reported playback position in milliseconds.
    pub position_ms: u64,
    /// Playback rate (typically `1.0` while playing, `0.0` while paused).
    pub playback_rate: f64,
    /// Monotonic instant when `position_ms` was captured for live interpolation.
    pub position_updated_at: Option<std::time::Instant>,
}

/// Projection for a RemoteActive presentation. The tab's live contents is
/// attached to another viewport; the chrome owns this window's empty island.
#[derive(Clone, Debug, PartialEq)]
pub struct RemoteActiveOverlay {
    pub target: TabTarget,
    pub title: String,
    pub favicon_png: Option<Png>,
    pub snapshot_png: Option<Png>,
}

/// Active `chrome.sidePanel` card docked on the right side of the island,
/// separated from the page card(s) by an 8pt native space-frame gap.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionSidePanelState {
    pub extension_id: String,
    pub title: String,
    pub icon_png: Option<Png>,
    pub width: f32,
}

/// The global browser model shared by all windows: the space list (all
/// profiles) and cross-window UI flags. Tabs, saved tabs, and the active space
/// are PER-WINDOW (see [`WindowState`]): windows can host different profiles.
pub struct BrowserState {
    pub spaces: Vec<Space>,
    /// Sorted regular profiles, excluding omitted/locked entries.
    pub profiles: Vec<ProfileOption>,
    /// Chromium's validated initial/last-used regular profile key.
    pub default_profile_key: String,
    /// The latest profile deletion the host cancelled, shown once per
    /// generation by every window's top bar.
    pub profile_deletion_refused: Option<ProfileDeletionRefused>,
    /// True once the "Drag to add Favorites" empty-state card was dismissed
    /// (persisted via `ui_prefs`; still re-appears as a drop target during a drag).
    pub favorites_hint_dismissed: bool,
    /// Extension calls Tangent refused and what the user has been told
    ///: the one writer of which refusal alerts exist. Which window
    /// holds each is [`WindowState::extension_alerts`].
    pub extension_refusals: crate::extension_refusals::ExtensionRefusals,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            spaces: Vec::new(),
            profiles: Vec::new(),
            default_profile_key: String::new(),
            profile_deletion_refused: None,
            favorites_hint_dismissed: ui_prefs::read_bool(PREF_FAVORITES_HINT_DISMISSED),
            extension_refusals: Default::default(),
        }
    }
}

thread_local! {
    pub static BROWSER: RefCell<BrowserState> = RefCell::new(BrowserState::default());
}

/// One transfer can produce a warning release and a later completion.
/// These are presentation times only. The row still owns the status.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DownloadArrival {
    pub id: u32,
    pub started: f64,
    pub after_hold: bool,
    pub completed: Option<f64>,
}

impl WindowState {
    fn was_held(&self, id: u32) -> bool {
        self.active_downloads
            .iter()
            .any(|old| old.id == id && old.state == DownloadState::Held)
    }

    /// A validated file can still have bytes to receive. Start the flight
    /// when Chromium releases the hold, even if completion is minutes away.
    pub fn set_active_downloads(&mut self, rows: Vec<DownloadRow>, now: f64) -> bool {
        if self.active_downloads == rows {
            return false;
        }
        if self.library.is_none()
            && let Some(released) = rows
                .iter()
                .find(|row| row.state == DownloadState::InProgress && self.was_held(row.id))
        {
            self.download_arrival = Some(DownloadArrival {
                id: released.id,
                started: now,
                after_hold: true,
                completed: None,
            });
        }
        self.active_downloads = rows;
        true
    }

    pub fn set_recent_downloads(&mut self, rows: Vec<DownloadRow>, completed_id: u32, now: f64) {
        if completed_id != 0 && self.library.is_none() && rows.iter().any(|r| r.id == completed_id)
        {
            // Don't launch a second flight if Keep already started one.
            if let Some(arrival) = self
                .download_arrival
                .as_mut()
                .filter(|a| a.id == completed_id)
            {
                arrival.completed = Some(now);
            } else {
                self.download_arrival = Some(DownloadArrival {
                    id: completed_id,
                    started: now,
                    after_hold: self.was_held(completed_id),
                    completed: Some(now),
                });
            }
        } else if self.download_arrival.is_some_and(|a| {
            !rows
                .iter()
                .chain(&self.active_downloads)
                .any(|r| r.id == a.id)
        }) {
            self.download_arrival = None;
        }
        self.recent_downloads = rows;
    }

    /// The two pushes can cross at completion. Never give one file two
    /// slots or open a partial file from the tray.
    pub fn tray_downloads(&self) -> Vec<DownloadRow> {
        self.active_downloads
            .iter()
            .filter(|live| !self.recent_downloads.iter().any(|done| done.id == live.id))
            .chain(&self.recent_downloads)
            .cloned()
            .collect()
    }

    /// The refusal alerts this window holds, oldest first.
    pub fn extension_alerts(&self) -> &[crate::extension_refusals::AlertId] {
        &self.extension_alerts
    }

    /// This window now holds `id`: its notice is presented here.
    pub fn hold_extension_alert(&mut self, id: crate::extension_refusals::AlertId) {
        if !self.extension_alerts.contains(&id) {
            self.extension_alerts.push(id);
        }
    }

    /// The user answered `id` ([OK], [Cancel], [Done]), or the window holding
    /// it is going away: the window lets go of it, and the alert settles.
    pub fn settle_extension_alert(&mut self, id: crate::extension_refusals::AlertId) {
        self.extension_alerts.retain(|held| *held != id);
        BROWSER.with(|browser| browser.borrow_mut().extension_refusals.dismiss(id));
    }

    /// The notice was never shown (no window would take the sheet): the
    /// window lets go of it, and the alert goes without settling.
    pub fn drop_unshown_extension_alert(&mut self, id: crate::extension_refusals::AlertId) {
        self.extension_alerts.retain(|held| *held != id);
        BROWSER.with(|browser| browser.borrow_mut().extension_refusals.forget_unshown(id));
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteMode {
    Closed,
    Navigate,
    NewTab,
    /// "Split with…": the shown tab's possible partners; choosing one splits
    /// the two. Never opened by the host.
    SplitWith,
}

/// Which theme-picker control the pointer is currently dragging. Drives the
/// window-level mouse-move/up listeners (mirrors `sidebar_resizing`), so a
/// drag that travels over the web-content region keeps updating the value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PickerDrag {
    /// The colour disc (angle -> hue, radius -> chroma).
    ColorField,
    /// The depth wave (x -> lightness within the appearance's band).
    Depth,
    /// The rotating texture knob. `angular` when the grab started on the
    /// ring (pointer angle drives the value); otherwise vertical drag-to-
    /// rotate (1 degree per 1.2 px).
    Knob { angular: bool },
    /// The single Glass slider (x -> translucency; ABI mirror fields follow).
    Translucency,
}

/// A window's privacy boundary. `Refusing` is an Incognito window before
/// the host commits its ephemeral space; `Sealed` holds that space. The seal
/// only tightens: nothing returns a window to `Open`.
#[derive(Clone, Debug, Default)]
pub enum Seal {
    #[default]
    Open,
    Refusing,
    Sealed(Space),
}

impl Seal {
    /// Whether durable surfaces (saved rows, favourites, the reading list,
    /// the library, the catalog) are refused in this window.
    pub fn refuses_durable(&self) -> bool {
        !matches!(self, Seal::Open)
    }

    /// The one space a sealed window presents.
    pub fn space(&self) -> Option<&Space> {
        match self {
            Seal::Sealed(space) => Some(space),
            Seal::Open | Seal::Refusing => None,
        }
    }
}

/// The sidebar's width when collapsed or auto-hidden: the frame's edge strip.
pub(crate) const COLLAPSED_SIDEBAR_EDGE: f32 = 8.0;

/// Per-window viewport state.
pub struct WindowState {
    /// This window has presented the catalog-unavailable alert
    /// (`window_catalog_unavailable`); it presents it once.
    pub catalog_alert_presented: bool,
    /// Whether this window refuses Tangent's durable surfaces, and the one
    /// space it presents once sealed. Only ever tightens.
    pub seal: Seal,
    /// The theme this window's picker is showing for one space before the
    /// host commits it. Never written into [`BROWSER`]: the catalog is the
    /// host's projection, so another window, and this one once the edit is
    /// committed, dropped or rejected, sees only committed themes.
    /// Read only through [`Self::presented_spaces`].
    pub space_theme_preview: Option<SpaceThemePreview>,
    /// This window's tab pool: the union of the displayed profile's spaces'
    /// resolved tabs, space-tagged (pushed by the host per-window). Render
    /// sites filter to the active space via [`Self::tabs_for_space`]; the
    /// space swipe renders neighbor space columns from the same list.
    pub tabs: Vec<Tab>,
    /// Saved tabs for this window's profile (all its spaces; the sidebar
    /// filters to `active_space_id`).
    pub saved_tabs: Vec<SavedTab>,
    /// Invalidates folder searches even when all changed children are collapsed.
    pub saved_revision: u64,
    /// Extension toolbar actions for this window's active tab (host-pushed).
    pub extension_actions: Vec<ExtensionAction>,
    pub installed_extensions: Vec<InstalledExtension>,
    pub extensions_developer_mode: bool,
    /// Host-pushed Chromium settings snapshot for the displayed space's profile.
    pub(crate) saved_data: Option<Rc<crate::frame::secant_saved_data::Model>>,
    pub browser_settings: BrowserSettingsSnapshot,
    /// Live owned surfaces on the tabs this window displays (host-pushed as a
    /// complete list).
    pub surfaces: Vec<crate::surfaces::Surface>,
    /// The extension refusal alerts this window holds: their native
    /// notice is on this window, or their feedback form is a card here.
    /// Written only by [`WindowState::hold_extension_alert`] and
    /// [`WindowState::settle_extension_alert`].
    extension_alerts: Vec<crate::extension_refusals::AlertId>,
    /// Zoom percent of the page this viewport shows (host-pushed). 100 =
    /// default (no indicator).
    pub zoom_percent: i32,
    /// Opaque document receipt and whether the translated page is a Peek.
    pub translation: Option<(String, bool)>,
    pub(crate) translation_completed_at: Option<f64>,
    pub(crate) translation_panel: Option<crate::frame::translation::Panel>,
    /// Whether that page is the attached Peek's (host-pushed with the
    /// percent): its indicator is then the Peek bar's, and the window bar,
    /// whose page is behind the Peek, shows none.
    pub zoom_on_peek: bool,
    /// Which engine draws the page this viewport shows (host-pushed).
    pub page_engine: PageEngine,
    /// Whether the floating "About Tangent" frosted modal is open.
    pub about_open: bool,
    /// Whether the full-window Tangent Settings frosted modal is open.
    pub settings_open: bool,
    /// The Settings page a command last asked for. The page shown afterwards
    /// is the settings rail's.
    pub settings_visit: Option<SettingsVisit>,
    /// The site menu's facts for the page it opened on: one Chromium
    /// PageInfo session, pushed whole on every change while the menu is open
    /// and kept after it closes so the closing motion shows what it showed.
    /// The menu renders only facts carrying its own opening's generation.
    pub site_controls: Option<SiteControls>,
    /// Site-controls sessions the host has ended under an open menu (the
    /// page changed): a count, so the menu can tell one ended during its
    /// opening.
    pub site_controls_ended: u64,
    /// Local hour (0–23) for the empty-state greeting, pushed by the host on
    /// each state push. 255 = unset → the greeting falls back to "Good evening".
    pub local_hour: u8,
    pub update_notice: Option<UpdateNotice>,
    /// The profile's Reading List entries (newest-first), pushed by the host's
    /// ReadingListBridge. Rendered as a collapsible sidebar section.
    pub reading_list: Vec<ReadingListEntry>,
    /// The last-pushed History result set (newest-first) + the open browse panel.
    pub history: Vec<HistoryEntry>,
    /// Start of local today (unix secs), for the panel's TODAY/YESTERDAY/date
    /// grouping without timezone logic here.
    pub history_midnight_unix_sec: i64,
    /// The host holds older visits for the current History query.
    pub history_has_more: bool,
    pub history_loading: bool,
    /// The list of archived tabs can't be read; nothing is archived meanwhile.
    pub history_archive_unreadable: bool,
    /// Downloads library (host pushes newest-first for the current query, one
    /// or more pages of it).
    pub downloads_list: Vec<DownloadRow>,
    /// The pictures of the Media tiles that were in view.
    pub media_pictures: MediaPictures,
    /// How many downloads match the Library query; more than
    /// `downloads_list.len()` while the host holds further pages.
    pub downloads_total: usize,
    /// What the host last couldn't do for this window, until it is pressed.
    pub host_notice: Option<String>,
    /// Every visible transfer (including paused and held), newest
    /// first, unfiltered. The Library leads with these.
    pub active_downloads: Vec<DownloadRow>,
    /// Most recent completed files for the Library button, even with the panel closed.
    pub recent_downloads: Vec<DownloadRow>,
    /// Per-window motion only. The referenced row supplies the current status.
    pub download_arrival: Option<DownloadArrival>,
    /// The Library view (sidebar-replacing): `Some` while open/animating.
    pub library: Option<LibraryState>,
    /// The space this window is showing.
    pub active_space_id: Option<Uuid>,
    selected_tabs: std::collections::HashSet<VisibleTab>,
    selection_anchor: Option<VisibleTab>,
    /// Live sidebar slide on a space switch or draft presentation. Direction
    /// is +1.0 when the destination enters from the right, -1.0 from the
    /// left. Cleared by the root when the shared ease completes.
    pub space_slide: Option<SpaceSlide>,
    /// Write-through MIRROR maintained by the root's space-swipe machine
    /// (frame/swipe.rs) — its ONLY writer. Set to the swipe's commit target
    /// right before the `SpaceSelected` emit; the foreign reader is the
    /// `window_set_active_space` FFI setter, which `take()`s a
    /// matching flag and skips arming `space_slide` (the swipe already moved
    /// the sheet continuously — rail clicks still arm the discrete slide).
    /// Every swipe teardown path clears it, so it can never outlive the
    /// gesture that wrote it.
    pub suppress_space_slide_for: Option<Uuid>,
    pub active_tab_id: Option<TabKey>,
    /// Loading state of the WebContents this viewport actually displays.
    /// This is intentionally independent of `tabs`: a displayed favorite
    /// lives in the profile favorites host and has no Today-row projection.
    pub displayed_is_loading: bool,
    /// Monotonic load-start epoch. Unlike the boolean, this preserves a
    /// start+finish pair that arrives between two paints so animations still
    /// run once for every displayed load.
    pub displayed_loading_generation: u64,
    /// Monotonic epoch for loading starts whose primary-main-frame navigation
    /// was authoritatively classified as a reload by Chromium.
    pub displayed_reload_generation: u64,
    pub url_text: String,
    /// The security level Chromium reports for the page at `url_text`. Only
    /// `window_set_page` writes either field, and it writes both.
    pub security_level: SecurityLevel,
    /// Whether the active tab can navigate back/forward (host-pushed; the
    /// nav cluster dims and ignores clicks when false).
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub(crate) back_history: crate::frame::secant_back_history::BackHistory,
    /// Page theme color (<meta name=theme-color>) tinting the URL strip so it
    /// reads as the top of the page; None -> neutral viewport-top tone.
    pub url_bar_color: Option<Hsla>,
    /// Omnibox autocomplete rows for the current palette input (history +
    /// search suggestions + URL completion), pushed by the host on each
    /// `palette_query`. Empty while the palette is closed or the input is
    /// empty. Rendered below the open-tab matches by the frame.
    pub palette_suggestions: Vec<PaletteSuggestion>,
    /// The generation of the last `palette_query` sent; only its results are
    /// accepted. Advanced only by [`Self::next_palette_query`].
    pub palette_query_generation: u64,
    /// The generation of the last `history_query` sent (see above). Advanced
    /// only by [`Self::next_history_query`].
    pub history_query_generation: u64,
    /// The window's one inline editor: a rename or the icon picker. One field,
    /// so two editors can never be open at once; opening one closes the other.
    /// Read through [`Self::rename`] and [`Self::icon_picker_target`].
    pub editor: Option<Editor>,
    /// Today split groups collapsed into their minimal folder header (per-window
    /// UI state; default expanded).
    pub collapsed_today_splits: std::collections::HashSet<u32>,
    /// User-renamed titles for Today split groups (per-window UI state; empty
    /// or absent falls back to joined pane titles).
    pub today_split_names: std::collections::HashMap<u32, String>,
    /// The space header has folded this window's Saved rows. Per-window UI
    /// state independent of the profile’s folder preferences. The
    /// host never writes it.
    pub saved_section_collapsed: bool,
    /// The icon picker's search text, while [`Self::editor`] holds it.
    pub icon_picker_query: String,
    pub icon_picker_tab: IconPickerTab,
    /// Unicode's nine user-facing emoji groups, in emoji-test ordering.
    pub icon_picker_emoji_group: u8,
    pub sidebar_width: Pixels,
    /// Temporary effective width while the sidebar eases between expanded and
    /// collapsed. `sidebar_width` remains the user's persisted expanded width.
    pub sidebar_transition_width: Option<Pixels>,
    /// Cmd+S collapses the sidebar; content reflows to full width.
    pub sidebar_collapsed: bool,
    /// Auto-hide mode: the sidebar is out of the content flow (content
    /// full width) and slides in as a floating OVERLAY only while the left
    /// edge is hovered (`sidebar_peek`). Distinct from `sidebar_collapsed`
    /// (fully gone). Toggled by the sidebar pin control.
    pub sidebar_autohide: bool,
    /// True while an auto-hidden sidebar is hover-revealed (floating overlay).
    pub sidebar_peek: bool,
    /// Sidebar URL bar mode: hides the main frame's top URL bar on single-tab
    /// pages and places navigation controls + the address capsule inside the
    /// sidebar header instead.
    pub sidebar_url_bar: bool,
    /// True when the Site Menu popover was opened by clicking the Lock / site
    /// security marker rather than the 3-dots/sliders button, so its beak
    /// points directly at the lock icon.
    pub site_menu_from_lock: bool,
    /// True while the user drags the sidebar's right-edge resize handle.
    /// Mirrored to the host via sidebar_resize_started/_ended events so it
    /// keeps forwarding drag moves that cross the web-content region.
    pub sidebar_resizing: bool,
    /// How far right of the sidebar's shown edge that drag took hold: the
    /// edge keeps this distance to the pointer.
    pub sidebar_grab: f32,
    /// Checked layout effect held for the complete create-Space command.
    ///
    /// The draft controller owns whether the command is open. This lease is
    /// the content-layout receipt it acquires at open and releases at close:
    /// while present, the draft's owning sidebar surface uses the persisted
    /// expanded width even when the underlying user preference is collapsed,
    /// auto-hidden, peeked, or the displayed page is in HTML5 fullscreen.
    /// Those four facts are never mutated, so releasing the lease restores
    /// their exact prior values rather than reconstructing an "opposite"
    /// command.
    /// A flag, never a captured width: the width is `sidebar_width`'s one fact.
    /// A snapshot of it would go stale on a resize mid-draft and leave the
    /// draft under its own clip.
    space_draft_layout_lease: bool,
    /// Set when this viewport's committed presentation is RemoteActive. The
    /// frame renders a bring-it-here card over the empty content island.
    pub ghost: Option<RemoteActiveOverlay>,
    /// Set when a `chrome.sidePanel` extension card is docked on the right of
    /// the island (same split-card framing as Split Tabs).
    pub extension_side_panel: Option<ExtensionSidePanelState>,
    /// Retained panel metadata while the extension side panel slides closed.
    pub extension_side_panel_closing: Option<ExtensionSidePanelState>,
    /// Animated reveal progress of the extension side panel (`0.0` = closed,
    /// `1.0` = fully open). Drives `page_rect()`, underlay, header, and the
    /// native WebView clip container in lockstep.
    pub extension_side_panel_progress: f32,
    /// In-flight slide animation `(from_progress, to_progress, started_at)`.
    pub extension_side_panel_anim: Option<(f32, f32, std::time::Instant)>,
    /// True while a user-initiated close animation is running; when progress
    /// hits `0.0`, the frame emits `HostEvent::ExtensionSidePanelClosed` so
    /// Chromium tears down the side-panel WebView cleanly.
    pub extension_side_panel_pending_close: bool,
    /// Active drag of the 8pt gap divider between the page and extension side
    /// panel: `(anchor_x, start_width)`.
    pub extension_side_panel_drag: Option<(f32, f32)>,
    /// The Peek this viewport shows, Opening or attached. A parked Peek is
    /// absent while its row badges remain. Written by
    /// [`WindowState::set_peek`].
    pub peek: Option<PeekSnapshot>,
    /// The generation of the last Peek this window saw OPENING. A Peek that
    /// first arrives here Live was opened earlier and parked, or in another
    /// window: it is placed, not opened, and has no opening motion.
    pub(crate) peek_opened: u64,
    /// How far the content island has receded to sit a Peek above it: 0.0 is
    /// flush with the frame gutters, 1.0 is fully receded. The frame's Peek
    /// clock writes it; `content_island_rect` is the only reader. It is
    /// presentation state in the same sense as `sidebar_transition_width` —
    /// an in-flight animation value, not a host-pushed fact.
    pub peek_recede: f32,
    /// True when this window has zero tabs under the no-NTP model (host pushes
    /// it via `window_set_empty`). The Landing page reads it;
    /// the modal palette remains an independent transient surface.
    pub empty_state: bool,
    /// HTML5 fullscreen on the active/transplanted tab: the chrome hides
    /// (overlay and underlay) and the reported content rect fills the whole
    /// window.
    pub fullscreen: bool,
    /// macOS native window fullscreen (`NSWindowStyleMaskFullScreen`): browser
    /// chrome stays visible, while the window's traffic lights move into
    /// AppKit's auto-hiding menu bar so the sidebar header reclaims their room.
    pub window_fullscreen: bool,
    /// Mini-player directly above the fixed spaces rail.
    pub media: Option<MediaStatus>,
    pub width: f64,
    pub height: f64,
    /// Latest captured web-content frame, streamed by the host while a glass
    /// overlay needs live page pixels to blur. `None` whenever capture is
    /// idle.
    pub content_frame: Option<ContentFrame>,
    pub user_data: *mut c_void,
    pub event_callback: Option<EventCallback>,
    pub page_layout_callback: Option<PageLayoutCallback>,
    pub peek_bounds_callback: Option<PeekBoundsCallback>,
    /// Live Peek presentation reporter (recede / scrim / reveal). Installed by
    /// the host; fired from the frame's animation ticks.
    pub peek_presentation_callback: Option<PeekPresentationCallback>,
    pub content_bounds_report_pending: bool,
    /// The docked DevTools split. Written only by
    /// [`WindowState::commit_devtools_dock`].
    pub devtools_dock: crate::devtools_dock::DevToolsDock,
    /// The host's pane facts: split ratio and which panes have DevTools.
    pub page_panes: crate::devtools_dock::PaneFacts,
    /// The live divider drag, if any.
    pub divider_drag: Option<crate::devtools_dock::DividerDrag>,
    /// The split divider's in-flight ratio: a live drag, or a released ratio (a
    /// drag, a nudge, a reset) awaiting the host's pane facts. Never a second
    /// copy of the committed ratio: the host's facts arriving, or changing
    /// under it, drop it.
    pub split_drag: Option<crate::devtools_dock::SplitDrag>,
    /// Presentation only. Never changes page_rect(), hit testing or split membership.
    pub split_preview: i32,
    /// A [`crate::frame::HostCall::ViewportGeometry`] for this window is
    /// queued; another report before it is delivered coalesces into it.
    pub viewport_geometry_queued: bool,
    /// Last actual delivery, never a prediction about a queued host call.
    delivered_layout: Option<crate::PageLayoutInfo>,
    /// True when the OS / Chromium native theme is in dark appearance (matches
    /// Chromium DevTools' default surface color when following system theme).
    pub system_dark: bool,
}

/// What an inline rename edits.
#[derive(Clone, Debug, PartialEq)]
pub enum RenameTarget {
    Space(Uuid),
    Tab(TabKey),
    /// A Today split group's minimal folder header.
    TodaySplit(u32),
    /// A saved row: the exact durable target, and whether it is a folder.
    Saved {
        target: SavedTarget,
        is_folder: bool,
    },
}

/// The one inline editor a window can have open (see
/// [`WindowState::editor`]).
#[derive(Clone, Debug, PartialEq)]
pub enum Editor {
    /// An inline rename the host began: what it edits and its seed. Enter
    /// commits the typed rename event, Escape cancels; the live text is the
    /// sidebar's rename editor's.
    Rename(Rename),
    /// The searchable curated icon picker, opened by a native space/folder
    /// menu or the space draft.
    IconPicker(IconPickerTarget),
}

/// An open inline rename (see [`WindowState::rename`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Rename {
    pub target: RenameTarget,
    /// The name the editor opened with.
    pub seed: String,
}

impl Rename {
    pub fn is_space(&self, id: Uuid) -> bool {
        self.target == RenameTarget::Space(id)
    }

    pub fn is_tab(&self, key: &TabKey) -> bool {
        matches!(&self.target, RenameTarget::Tab(tab) if tab == key)
    }

    pub fn is_today_split(&self, group: u32) -> bool {
        self.target == RenameTarget::TodaySplit(group)
    }

    pub fn is_saved(&self, key: &SavedKey, folder: bool) -> bool {
        matches!(&self.target, RenameTarget::Saved { target, is_folder }
            if *is_folder == folder && target.matches_key(key))
    }
}

/// An uncommitted space theme edit, local to the window whose picker made it.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceThemePreview {
    pub space_id: Uuid,
    pub theme: SpaceTheme,
}

impl WindowState {
    pub fn new(
        width: f64,
        height: f64,
        user_data: *mut c_void,
        event_callback: Option<EventCallback>,
        page_layout_callback: Option<PageLayoutCallback>,
    ) -> Self {
        Self {
            catalog_alert_presented: false,
            seal: Seal::Open,
            tabs: Vec::new(),
            saved_tabs: Vec::new(),
            saved_revision: 0,
            extension_actions: Vec::new(),
            installed_extensions: Vec::new(),
            extensions_developer_mode: false,
            saved_data: None,
            browser_settings: BrowserSettingsSnapshot::default(),
            surfaces: Vec::new(),
            extension_alerts: Vec::new(),
            zoom_percent: 100,
            translation: None,
            translation_panel: None,
            translation_completed_at: None,
            zoom_on_peek: false,
            page_engine: PageEngine::Chromium,
            about_open: false,
            settings_open: false,
            settings_visit: None,
            site_controls: None,
            site_controls_ended: 0,
            update_notice: None,
            local_hour: 255,
            reading_list: Vec::new(),
            history: Vec::new(),
            history_midnight_unix_sec: 0,
            history_has_more: false,
            history_loading: false,
            history_archive_unreadable: false,
            downloads_list: Vec::new(),
            media_pictures: MediaPictures::default(),
            downloads_total: 0,
            host_notice: None,
            active_downloads: Vec::new(),
            recent_downloads: Vec::new(),
            download_arrival: None,
            library: None,
            active_space_id: None,
            selected_tabs: Default::default(),
            selection_anchor: None,
            space_slide: None,
            suppress_space_slide_for: None,
            active_tab_id: None,
            displayed_is_loading: false,
            displayed_loading_generation: 0,
            displayed_reload_generation: 0,
            url_text: String::new(),
            security_level: SecurityLevel::Neutral,
            can_go_back: false,
            can_go_forward: false,
            back_history: Default::default(),
            url_bar_color: None,
            palette_suggestions: Vec::new(),
            palette_query_generation: 0,
            history_query_generation: 0,
            editor: None,
            collapsed_today_splits: std::collections::HashSet::new(),
            today_split_names: std::collections::HashMap::new(),
            saved_section_collapsed: false,
            icon_picker_query: String::new(),
            icon_picker_tab: IconPickerTab::Icons,
            icon_picker_emoji_group: 0,
            sidebar_width: px(200.0),
            sidebar_transition_width: None,
            sidebar_collapsed: false,
            sidebar_autohide: ui_prefs::read_bool(PREF_SIDEBAR_AUTOHIDE),
            sidebar_peek: false,
            sidebar_url_bar: ui_prefs::read_bool(PREF_SIDEBAR_URL_BAR),
            site_menu_from_lock: false,
            sidebar_resizing: false,
            sidebar_grab: 0.0,
            space_draft_layout_lease: false,
            ghost: None,
            extension_side_panel: None,
            extension_side_panel_closing: None,
            extension_side_panel_progress: 0.0,
            extension_side_panel_anim: None,
            extension_side_panel_pending_close: false,
            extension_side_panel_drag: None,
            peek: None,
            peek_opened: 0,
            peek_recede: 0.0,
            empty_state: false,
            fullscreen: false,
            window_fullscreen: false,
            media: None,
            width,
            height,
            content_frame: None,
            user_data,
            event_callback,
            page_layout_callback,
            peek_bounds_callback: None,
            peek_presentation_callback: None,
            content_bounds_report_pending: false,
            devtools_dock: Default::default(),
            page_panes: Default::default(),
            divider_drag: None,
            split_drag: None,
            split_preview: 0,
            viewport_geometry_queued: false,
            delivered_layout: None,
            system_dark: true,
            space_theme_preview: None,
        }
    }

    /// Refuse durable surfaces from the first frame, before the host has
    /// committed the ephemeral space. A window already sealed stays sealed.
    pub(crate) fn prepare_incognito_boundary(&mut self) {
        if !self.seal.refuses_durable() {
            self.seal = Seal::Refusing;
        }
        // Live tabs from OTHER profiles are discarded here as well, not just
        // durable rows. The host resolves no foreign profile for a sealed
        // viewport (`LoadedSpaceProfiles`), so nothing should arrive, but a
        // push can already be in flight when the seal lands. A sealed window
        // keeps only what its OWN ephemeral space owns.
        self.tabs.clear();
        self.saved_tabs.clear();
        self.clear_tab_selection();
        self.reading_list.clear();
        self.library = None;
        self.space_slide = None;
        self.suppress_space_slide_for = None;
    }

    /// Commit the one-space incognito projection and atomically discard every
    /// durable-only surface that may have been pushed before the seal arrived.
    /// Unconditional: [`Self::seal_to_space`] is the gateway that decides.
    pub(crate) fn install_incognito_seal(&mut self, id: Uuid) {
        self.prepare_incognito_boundary();
        self.seal = Seal::Sealed(Space {
            host_bound: true,
            id,
            name: "Incognito".to_string(),
            icon: "phosphor:detective".to_string(),
            profile_id: String::new(),
            theme: INCOGNITO_PRESET.space_theme(),
        });
        self.active_space_id = Some(id);
    }

    /// The host's seal: commit a window created sealed to its ephemeral
    /// space. The boundary is a creation-time fact (`prepare_incognito_boundary`
    /// runs in `frame::create_window`), so a window created open refuses the
    /// seal, a sealed window keeps its one space, and nothing unseals a
    /// window. Re-sealing to the same space is a no-op, so the host may repeat
    /// it on every space-state sync without clearing the window's own tabs.
    pub(crate) fn seal_to_space(&mut self, id: Uuid) -> bool {
        match &self.seal {
            Seal::Open => false,
            Seal::Sealed(sealed) => sealed.id == id,
            Seal::Refusing => {
                self.install_incognito_seal(id);
                true
            }
        }
    }

    /// The single ingress policy for host-pushed rows backed by Tangent's
    /// durable authorities. A sealed window cannot acquire such a projection
    /// after startup races or delayed observer callbacks.
    pub(crate) fn durable_only_rows<T>(&self, rows: Vec<T>) -> Vec<T> {
        if self.seal.refuses_durable() {
            Vec::new()
        } else {
            rows
        }
    }

    /// Ingress policy for host-pushed LIVE tabs in a sealed window: keep only
    /// the ones belonging to the space this window actually presents.
    ///
    /// Distinct from [`Self::durable_only_rows`], which refuses a whole class
    /// outright. A sealed window does have live tabs -- its own -- so this
    /// filters by ownership rather than rejecting the surface.
    pub(crate) fn sealed_tabs_only(&self, tabs: Vec<Tab>) -> Vec<Tab> {
        if self.seal.refuses_durable() {
            let sealed_id = self.seal.space().map(|space| space.id);
            tabs.into_iter()
                .filter(|tab| Some(tab.space_id) == sealed_id)
                .collect()
        } else {
            tabs
        }
    }

    /// Start a palette query: its generation. The previous query's rows go now,
    /// and its late pushes are refused.
    pub fn next_palette_query(&mut self) -> u64 {
        self.palette_suggestions.clear();
        self.palette_query_generation += 1;
        self.palette_query_generation
    }

    /// Start a History query (see [`Self::next_palette_query`]).
    pub fn next_history_query(&mut self) -> u64 {
        self.history.clear();
        self.history_has_more = false;
        self.history_loading = true;
        self.history_query_generation += 1;
        self.history_query_generation
    }

    pub fn rename(&self) -> Option<&Rename> {
        match &self.editor {
            Some(Editor::Rename(rename)) => Some(rename),
            _ => None,
        }
    }

    pub fn icon_picker_target(&self) -> Option<&IconPickerTarget> {
        match &self.editor {
            Some(Editor::IconPicker(target)) => Some(target),
            _ => None,
        }
    }

    /// Open a rename, closing any other editor.
    pub fn begin_rename(&mut self, rename: Rename) {
        self.editor = Some(Editor::Rename(rename));
    }

    /// Open the icon picker, closing any other editor.
    pub fn open_icon_picker(&mut self, target: IconPickerTarget) {
        self.editor = Some(Editor::IconPicker(target));
    }

    /// Close the rename, if that is the open editor.
    pub fn take_rename(&mut self) -> Option<Rename> {
        match self.editor.take() {
            Some(Editor::Rename(rename)) => Some(rename),
            other => {
                self.editor = other;
                None
            }
        }
    }

    /// Close the icon picker, if that is the open editor.
    pub fn take_icon_picker(&mut self) -> Option<IconPickerTarget> {
        match self.editor.take() {
            Some(Editor::IconPicker(target)) => Some(target),
            other => {
                self.editor = other;
                None
            }
        }
    }

    /// The spaces this window presents, in rail order: its sealed space when
    /// durable surfaces are refused, else the host's catalog, with this
    /// window's picker preview applied either way. The one read path for space
    /// themes, so no surface can show another window's uncommitted edit or miss
    /// this window's own.
    pub fn presented_spaces(&self) -> Vec<Space> {
        let mut spaces: Vec<Space> = if self.seal.refuses_durable() {
            self.seal.space().into_iter().cloned().collect()
        } else {
            BROWSER.with(|browser| browser.borrow().spaces.clone())
        };
        if let Some(preview) = &self.space_theme_preview
            && let Some(space) = spaces.iter_mut().find(|space| space.id == preview.space_id)
        {
            space.theme = preview.theme.clone();
        }
        spaces
    }

    /// One presented space (see [`Self::presented_spaces`]).
    pub fn presented_space(&self, id: Uuid) -> Option<Space> {
        self.presented_spaces()
            .into_iter()
            .find(|space| space.id == id)
    }

    /// Drop the picker preview once the host's catalog has settled it: the
    /// space is gone, or its pushed theme is the previewed one (committed).
    /// A push that disagrees leaves an open picker's edit on screen; closing
    /// the picker drops it, so a rejected edit reverts there.
    pub fn settle_space_theme_preview(&mut self, catalog: &[Space]) {
        let Some(preview) = &self.space_theme_preview else {
            return;
        };
        let settled = catalog
            .iter()
            .find(|space| space.id == preview.space_id)
            .is_none_or(|space| {
                space.theme.approx_eq(&preview.theme)
                    && (space.theme.translucency - preview.theme.translucency).abs() < 0.02
            });
        if settled {
            self.space_theme_preview = None;
        }
    }

    pub fn tabs_for_space(&self, id: Uuid) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().filter(move |tab| tab.space_id == id)
    }

    /// **The Today rule.** A live tab appears under Today when it is in this
    /// space AND no durable row binds it. A saved tab may be materially live
    /// (that is what makes its row read "loaded"), but it renders in exactly
    /// one section, and that section is Saved.
    ///
    /// Derived here from the two projections, so removing a saved row brings
    /// the tab it freed back to Today without another push, and the drop table
    /// (`frame/drag.rs`) can hold its event sequences to the rule:
    /// "un-favourite, then activate" leaves the row, so the tab would land in
    /// Saved when the user aimed at Today.
    pub fn today_tabs(&self, id: Uuid) -> impl Iterator<Item = &Tab> {
        let bound: std::collections::HashSet<TabKey> = self
            .saved_tabs
            .iter()
            .filter_map(|row| row.tab_key.clone())
            .collect();
        self.tabs_for_space(id)
            .filter(move |tab| !bound.contains(&tab.key))
    }

    /// A live WebContents currently materializes this saved row; the `−`
    /// affordance unloads it.
    ///
    /// Favourite rows resolve here too: their live instance lives in the
    /// profile's favourites host, and those tabs are pushed with the nil space
    /// id, so they are in `tabs` without being in any space's list.
    pub fn saved_is_loaded(&self, row: &SavedTab) -> bool {
        row.tab_key
            .as_ref()
            .is_some_and(|bound| self.tabs.iter().any(|tab| &tab.key == bound))
    }

    /// The saved split folder `key` of space `id` is, whether or not a
    /// collapsed folder hides it here; `None` for any other row.
    pub fn saved_split(&self, id: Uuid, key: &SavedKey) -> Option<SavedSplitRows> {
        let flat: Vec<_> = space_saved_rows(&self.saved_tabs, id).collect();
        let at = flat
            .iter()
            .position(|(_, row)| row.target.matches_key(key))?;
        saved_split_rows(&flat, at)
    }

    /// What a saved split is called: its custom name, or a concise joined label
    /// from its panes' titles/hosts (an unnamed split's folder title is empty).
    pub fn saved_split_title(&self, folder: &SavedTab, split: &SavedSplitRows) -> String {
        if !folder.title.is_empty() {
            return folder.title.clone();
        }
        default_split_title(split.panes.iter().map(|&index| {
            (
                self.saved_tabs[index].title.as_str(),
                self.saved_tabs[index].url.as_str(),
            )
        }))
    }

    /// The tab this window presents: either its live displayed tab or, while
    /// another window holds the live WebContents, the RemoteActive tab shown
    /// behind the "Open in another window" overlay so it stays highlighted in
    /// the sidebar.
    pub fn presented_tab_key(&self) -> Option<&TabKey> {
        self.active_tab_id
            .as_ref()
            .or_else(|| self.ghost.as_ref().map(|g| &g.target))
    }

    pub fn saved_is_active(&self, row: &SavedTab) -> bool {
        saved_row_is_active(row, self.presented_tab_key())
    }

    /// The favicon a durable row should render: its LIVE instance's icon when
    /// it has one, otherwise the bytes the host cached for its URL.
    ///
    /// The row's own bytes come from a URL-keyed favicon lookup with no live
    /// contents, so a page that had not yet committed an icon when it was saved
    /// contributes nothing to that cache, and an icon that lands moments later
    /// lands on the WebContents only.
    ///
    /// So the tile asks the live tab, which is the authority for what the page
    /// is showing right now. The row's cached bytes are a fallback for rows
    /// with no instance, not a second source of truth.
    pub fn saved_favicon(&self, row: &SavedTab) -> Option<Png> {
        row.tab_key
            .as_ref()
            .and_then(|bound| self.tabs.iter().find(|tab| &tab.key == bound))
            .and_then(|tab| tab.favicon_png.clone())
            .or_else(|| row.favicon_png.clone())
    }

    /// The Saved section's on-screen rows for space `id`: the space's
    /// non-favorite rows in the host's flat depth-first order. A closed
    /// folder, or the closed section, keeps only its open tabs and the
    /// folders on the way to them. The sidebar, the keyboard's order and the
    /// drag machine all read this list.
    pub fn visible_saved_rows(&self, id: Uuid) -> Vec<VisibleSavedRow> {
        visible_saved_rows(&self.saved_tabs, id, self.saved_section_collapsed, |row| {
            self.saved_is_loaded(row)
        })
    }

    /// The same rows with the section itself taken as open: what the Library
    /// lists, and what opening the section would show.
    pub fn unfolded_saved_rows(&self, id: Uuid) -> Vec<VisibleSavedRow> {
        visible_saved_rows(&self.saved_tabs, id, false, |row| self.saved_is_loaded(row))
    }

    /// Only an on-screen header or standalone URL can host an inline editor.
    pub(crate) fn visible_saved_row(&self, key: &SavedKey) -> Option<&SavedTab> {
        self.shown_saved_row(key)
            .map(|row| &self.saved_tabs[row.index])
    }

    fn shown_saved_row(&self, key: &SavedKey) -> Option<VisibleSavedRow> {
        let space = self.active_space_id?;
        if self.seal.refuses_durable() {
            return None;
        }
        self.visible_saved_rows(space)
            .into_iter()
            .find(|row| self.saved_tabs[row.index].target.matches_key(key))
    }

    /// What a press on folder row `key` asks for: its target, and whether to
    /// reveal it (open it and all that is closed around it) or to toggle its
    /// own disclosure. A folder inside a closed one reads closed whatever its
    /// own disclosure says, so toggling that would show nothing. A split tile
    /// has a disclosure of its own that shows everywhere.
    pub(crate) fn saved_folder_press(&self, key: &SavedKey) -> Option<(SavedTarget, bool)> {
        let row = self.shown_saved_row(key).filter(|row| row.is_folder)?;
        Some((
            self.saved_tabs[row.index].target(),
            row.in_closed && row.split.is_none(),
        ))
    }

    /// A new folder can arrive while the whole section is folded. Reveal
    /// the section only for a row that opening it would show, and that isn't
    /// on screen already.
    pub(crate) fn begin_saved_rename(&mut self, target: SavedTarget, is_folder: bool) -> bool {
        if self.seal.refuses_durable() || self.active_space_id != Some(target.space_uuid()) {
            return false;
        }
        let find = |rows: Vec<VisibleSavedRow>| {
            rows.into_iter()
                .map(|row| &self.saved_tabs[row.index])
                .find(|row| row.target == target && row.is_folder == is_folder)
        };
        let shown = find(self.visible_saved_rows(target.space_uuid()));
        let reveal = shown.is_none();
        let Some(row) = shown.or_else(|| find(self.unfolded_saved_rows(target.space_uuid())))
        else {
            return false;
        };
        let seed = row.title.clone();
        if reveal {
            self.saved_section_collapsed = false;
        }
        self.begin_rename(Rename {
            target: RenameTarget::Saved { target, is_folder },
            seed,
        });
        true
    }

    pub(crate) fn prune_saved_rename(&mut self) {
        if let Some(Rename {
            target: RenameTarget::Saved { target, is_folder },
            ..
        }) = self.rename()
            && !self
                .visible_saved_row(&target.key())
                .is_some_and(|row| row.target == *target && row.is_folder == *is_folder)
        {
            self.take_rename();
        }
    }

    /// A saved folder's title and how many rows its subtree holds, read from
    /// this window's projection (the host pushes each space depth-first, so
    /// the subtree is the run of deeper rows after the folder). `None` when
    /// this window does not show that folder.
    pub fn saved_folder_contents(&self, target: &SavedTarget) -> Option<(String, usize)> {
        let index = self
            .saved_tabs
            .iter()
            .position(|row| row.is_folder && row.target == *target)?;
        let folder = &self.saved_tabs[index];
        let items = self.saved_subtree(folder, index).count();
        Some((folder.title.clone(), items))
    }

    fn saved_subtree<'a>(
        &'a self,
        folder: &'a SavedTab,
        index: usize,
    ) -> impl Iterator<Item = &'a SavedTab> {
        self.saved_tabs[index + 1..].iter().take_while(move |row| {
            row.space_id() == folder.space_id()
                && row.target.profile == folder.target.profile
                && !row.is_favorite
                && row.depth > folder.depth
        })
    }

    /// Includes nested links regardless of disclosure state, only in the displayed space.
    pub(crate) fn folder_links(&self, key: &SavedKey) -> Option<impl Iterator<Item = &SavedTab>> {
        let space = self.active_space_id?;
        let (index, folder) = self.saved_tabs.iter().enumerate().find(|(_, row)| {
            row.is_folder && row.space_id() == space && row.target.matches_key(key)
        })?;
        Some(
            self.saved_subtree(folder, index)
                .filter(|row| !row.is_folder),
        )
    }

    /// Resolve a place between the Saved rows to its BookmarkModel drop
    /// target. A row that is gone by then appends at the space root.
    pub fn saved_slot_target(&self, id: Uuid, slot: &SavedSlot) -> SavedDropTarget {
        saved_slot_target(&self.saved_tabs, id, slot)
    }

    /// Whether dropping `saved_id` at `target` leaves it where it is: the
    /// same parent, anchored on the row itself or on its next sibling (or
    /// appended when it is already last). Such a drop emits nothing.
    pub fn saved_drop_is_noop(
        &self,
        id: Uuid,
        saved_id: &SavedKey,
        target: &SavedDropTarget,
    ) -> bool {
        saved_drop_is_noop(&self.saved_tabs, id, saved_id, target)
    }

    /// The favorites grid's tile identities for space `id`, in render order:
    /// live pinned tabs with the persistent favorite rows merged in at their
    /// `favorite_index` ordinals — the exact merge the sidebar's grid
    /// renders, shared so the drag machine's reorder slots index the same
    /// list.
    pub fn favorite_tiles(&self, id: Uuid) -> Vec<FavoriteTile> {
        // Favourites are durable rows only. A tab pinned in the host model (an
        // extension's tabs.update) is an ordinary Today row: reading the pin
        // here would make it a second favourite authority, and dragging that
        // tile out of the grid would promote it to a durable favourite.
        let mut tiles: Vec<FavoriteTile> = Vec::new();
        let mut favorites: Vec<&SavedTab> = self
            .saved_tabs
            .iter()
            .filter(|saved| saved.space_id() == id && saved.is_favorite)
            .collect();
        favorites.sort_by_key(|saved| saved.favorite_index);
        for saved in favorites {
            let index = (saved.favorite_index as usize).min(tiles.len());
            tiles.insert(index, FavoriteTile::Saved(saved.key().clone()));
        }
        tiles
    }

    /// The window's displayed tab order for space `id`, exactly as the
    /// sidebar lays it out: the favourites grid ([`Self::favorite_tiles`]),
    /// the Saved section's on-screen rows (none in a sealed window), then
    /// Today. It is the one order: Cmd+1..9 address it, and Ctrl+Tab steps
    /// through its open entries ([`Self::tab_cycle`]).
    ///
    /// The host cannot compute it: its raw `TabStripModel` diverges the moment
    /// a favourite exists or any tab is saved-bound, the ordinary case. It
    /// forwards the bare ordinal and [`Self::visible_tab_selection`] answers
    /// it.
    pub fn visible_tabs(&self, id: Uuid) -> Vec<VisibleTab> {
        let mut visible: Vec<VisibleTab> = self
            .favorite_tiles(id)
            .into_iter()
            .map(VisibleTab::from)
            .collect();
        visible.extend(self.visible_saved_tabs(id));
        visible.extend(
            self.today_tabs(id)
                .map(|tab| VisibleTab::Live(tab.key.clone())),
        );
        visible
    }

    /// Keyboard navigation and range selection address the same Saved rows.
    fn visible_saved_tabs(&self, space: Uuid) -> Vec<VisibleTab> {
        let mut rows = Vec::new();
        if !self.seal.refuses_durable() {
            for row in self.visible_saved_rows(space) {
                if let Some(split) = row.split {
                    if !row.collapsed {
                        rows.extend(
                            split
                                .panes
                                .into_iter()
                                .map(|index| VisibleTab::Saved(self.saved_tabs[index].key())),
                        );
                    }
                } else if !row.is_folder {
                    rows.push(VisibleTab::Saved(self.saved_tabs[row.index].key()));
                }
            }
        }
        rows
    }

    /// Selectable rows, in sidebar order. Split headers and folders are controls;
    /// only their visible tab rows participate in a range.
    fn selection_sections(&self, space: Uuid) -> [Vec<VisibleTab>; 3] {
        let favorites = self
            .favorite_tiles(space)
            .into_iter()
            .map(VisibleTab::from)
            .collect();
        let rows = self.visible_saved_tabs(space);
        let today = self
            .today_tabs(space)
            .filter(|tab| {
                tab.split_group == 0 || !self.collapsed_today_splits.contains(&tab.split_group)
            })
            .map(|tab| VisibleTab::Live(tab.key.clone()))
            .collect();
        [favorites, rows, today]
    }

    fn selectable_tabs(&self, space: Uuid) -> impl Iterator<Item = VisibleTab> {
        self.selection_sections(space).into_iter().flatten()
    }

    pub(crate) fn tab_is_multi_selected(&self, tab: &VisibleTab) -> bool {
        self.selected_tabs.contains(tab)
    }

    pub(crate) fn has_tab_selection(&self) -> bool {
        !self.selected_tabs.is_empty()
    }

    pub(crate) fn clear_tab_selection(&mut self) {
        self.selection_anchor = None;
        self.selected_tabs.clear();
    }

    pub(crate) fn prune_tab_selection(&mut self) {
        if self.selected_tabs.is_empty() && self.selection_anchor.is_none() {
            return;
        }
        let Some(space) = self.active_space_id else {
            self.clear_tab_selection();
            return;
        };
        let rows: std::collections::HashSet<_> = self.selectable_tabs(space).collect();
        self.selected_tabs.retain(|tab| rows.contains(tab));
        if self
            .selection_anchor
            .as_ref()
            .is_some_and(|tab| !rows.contains(tab))
            || self.selected_tabs.is_empty()
        {
            self.selection_anchor = None;
        }
    }

    pub(crate) fn change_tab_selection(&mut self, clicked: &VisibleTab, toggle: bool) {
        self.prune_tab_selection();
        let Some(space) = self.active_space_id else {
            return;
        };
        // Favorites and Saved share a target type, but each has its own range.
        let Some((section, index)) =
            self.selection_sections(space)
                .into_iter()
                .find_map(|section| {
                    let index = section.iter().position(|row| row == clicked)?;
                    Some((section, index))
                })
        else {
            return;
        };
        let active = self
            .active_tab_id
            .as_ref()
            .and_then(|active| match clicked {
                VisibleTab::Live(_) => Some(VisibleTab::Live(active.clone())),
                VisibleTab::Saved(_) => self
                    .saved_tabs
                    .iter()
                    .find(|row| row.space_id() == space && row.tab_key.as_ref() == Some(active))
                    .map(|row| VisibleTab::Saved(row.key())),
            })
            .filter(|active| section.contains(active));

        if toggle {
            if self.selected_tabs.is_empty()
                && let Some(active) = active.as_ref().filter(|active| *active != clicked)
            {
                self.selected_tabs.insert(active.clone());
            }
            if !self.selected_tabs.remove(clicked) {
                self.selected_tabs.insert(clicked.clone());
            }
            self.selection_anchor = (!self.selected_tabs.is_empty()).then(|| clicked.clone());
        } else {
            let anchor = self
                .selection_anchor
                .as_ref()
                .filter(|anchor| section.contains(anchor))
                .or(active.as_ref())
                .unwrap_or(clicked);
            let start = section
                .iter()
                .position(|row| row == anchor)
                .unwrap_or(index);
            self.selection_anchor = Some(anchor.clone());
            self.selected_tabs = section[start.min(index)..=start.max(index)]
                .iter()
                .cloned()
                .collect();
        }
    }

    pub(crate) fn sidebar_target(
        &self,
        row: &VisibleTab,
    ) -> Option<crate::host_event::TabMenuTarget> {
        use crate::host_event::TabMenuTarget;
        let space = self.active_space_id?;
        match row {
            VisibleTab::Live(target) => Some(TabMenuTarget::Live {
                target: target.clone(),
            }),
            VisibleTab::Saved(key) => self
                .saved_tabs
                .iter()
                .find(|row| row.space_id() == space && row.key() == *key && !row.is_folder)
                .map(|row| TabMenuTarget::Saved {
                    target: row.target(),
                }),
        }
    }

    pub(crate) fn tab_selection_context(
        &mut self,
        clicked: &VisibleTab,
    ) -> Option<crate::host_event::HostEvent> {
        use crate::host_event::{HostEvent, TabMenuTarget};

        self.prune_tab_selection();
        if self.selected_tabs.len() < 2 || !self.selected_tabs.contains(clicked) {
            if !self.selected_tabs.contains(clicked) {
                self.clear_tab_selection();
            }
            return None;
        }
        let space = self.active_space_id?;
        let targets: Vec<_> = self
            .selectable_tabs(space)
            .filter(|row| self.selected_tabs.contains(row))
            .filter_map(|row| self.sidebar_target(&row))
            .collect();
        let today: Vec<_> = self.today_tabs(space).map(|tab| tab.key.clone()).collect();
        let below = today
            .iter()
            .rposition(|key| self.selected_tabs.contains(&VisibleTab::Live(key.clone())))
            .map_or_else(Vec::new, |bottom| {
                today[bottom + 1..]
                    .iter()
                    .cloned()
                    .map(|target| TabMenuTarget::Live { target })
                    .collect()
            });
        Some(HostEvent::MultiTabContextRequested {
            space_id: space.to_string(),
            targets,
            below,
        })
    }

    /// Resolve one Cmd+N ordinal against [`Self::visible_tabs`]. `index` is
    /// 0-based; a NEGATIVE index means the last visible tab, because Cmd+9
    /// selects the last tab rather than the ninth (native `SELECT_LAST_TAB`).
    /// Past the end is `None`: Cmd+N beyond the last tab is a no-op, again
    /// matching native.
    pub fn visible_tab_at(&self, id: Uuid, index: i32) -> Option<VisibleTab> {
        let visible = self.visible_tabs(id);
        match usize::try_from(index) {
            Ok(index) => visible.into_iter().nth(index),
            Err(_) => visible.into_iter().next_back(),
        }
    }

    /// The host event Cmd+N sends for the window's active space: the same
    /// event a click on that sidebar entry sends (select a live tab, activate
    /// a saved favourite). The host forwards only the command id
    /// (`window_run_command`) and never indexes a model.
    pub fn visible_tab_selection(&self, index: i32) -> Option<crate::host_event::HostEvent> {
        let space_id = self.active_space_id?;
        Some(match self.visible_tab_at(space_id, index)? {
            VisibleTab::Live(target) => crate::host_event::HostEvent::TabSelected { target },
            // The row's own captured target: `visible_tabs` lists only
            // rows of `space_id`, and the target is never rebuilt from a key.
            VisibleTab::Saved(key) => crate::host_event::HostEvent::SavedTabActivated {
                target: self
                    .saved_tabs
                    .iter()
                    .find(|row| row.space_id() == space_id && row.key() == key)?
                    .target(),
            },
        })
    }

    /// The displayed single page can be the source of a pair even if its
    /// live instance is owned by the profile's Favorites host.
    pub fn split_anchor(&self) -> Option<&Tab> {
        let (space, active) = (self.active_space_id?, self.active_tab_id.as_ref()?);
        let tab = self
            .tabs
            .iter()
            .find(|tab| &tab.key == active && tab.split_group == 0)?;
        (tab.space_id == space
            || self
                .saved_tabs
                .iter()
                .any(|row| row.space_id() == space && row.tab_key.as_ref() == Some(active)))
        .then_some(tab)
    }

    pub(crate) fn split_anchor_entry(&self) -> Option<VisibleTab> {
        let tab = self.split_anchor()?;
        let space = self.active_space_id?;
        let saved = self
            .saved_tabs
            .iter()
            .find(|row| row.space_id() == space && row.tab_key.as_ref() == Some(&tab.key));
        Some(match saved {
            Some(row) => VisibleTab::Saved(row.key()),
            None => VisibleTab::Live(tab.key.clone()),
        })
    }

    /// Folders and panes of existing splits are never standalone partners.
    pub(crate) fn saved_split_partners(&self) -> Vec<&SavedTab> {
        let Some(space) = self.active_space_id else {
            return Vec::new();
        };
        if self.seal.refuses_durable() || self.split_anchor().is_none() {
            return Vec::new();
        }
        let mut rows: Vec<_> = self
            .saved_tabs
            .iter()
            .filter(|row| row.space_id() == space && row.is_favorite)
            .collect();
        rows.sort_by_key(|row| row.favorite_index);
        rows.extend(
            self.visible_saved_rows(space)
                .into_iter()
                .filter(|row| !row.is_folder && row.split.is_none())
                .map(|row| &self.saved_tabs[row.index]),
        );
        rows.retain(|row| !self.saved_is_active(row));
        rows
    }

    pub fn split_partners(&self) -> Vec<&Tab> {
        let (Some(space), Some(anchor)) = (self.active_space_id, self.split_anchor()) else {
            return Vec::new();
        };
        self.today_tabs(space)
            .filter(|tab| tab.key != anchor.key && tab.split_group == 0)
            .collect()
    }

    pub(crate) fn can_add_split(&self) -> bool {
        !self.split_partners().is_empty() || !self.saved_split_partners().is_empty()
    }

    pub(crate) fn sidebar_split_event(
        &self,
        left: &VisibleTab,
        right: &VisibleTab,
    ) -> Option<crate::host_event::HostEvent> {
        if left == right {
            return None;
        }
        Some(crate::host_event::HostEvent::SidebarSplitRequested {
            space_id: self.active_space_id?.to_string(),
            targets: [self.sidebar_target(left)?, self.sidebar_target(right)?],
        })
    }

    /// The shown tab, when it is a pane of a split.
    pub fn split_shown(&self) -> Option<&Tab> {
        let active = self.active_tab_id.as_ref()?;
        self.tabs
            .iter()
            .find(|tab| &tab.key == active && tab.split_group != 0)
    }

    /// Focus advances through the ordered split, wrapping back to the first.
    pub fn split_other_pane(&self) -> Option<&Tab> {
        let panes = self.split_panes()?;
        let active = panes
            .iter()
            .position(|tab| Some(&tab.key) == self.active_tab_id.as_ref())?;
        Some(panes[(active + 1) % panes.len()])
    }

    /// The shown split's panes in their displayed order (leading first),
    /// or `None` when the shown tab is in no split.
    pub fn split_panes(&self) -> Option<Vec<&Tab>> {
        let shown = self.split_shown()?;
        let panes: Vec<_> = self
            .tabs
            .iter()
            .filter(|tab| tab.split_group == shown.split_group)
            .collect();
        (panes.len() == self.page_panes.count().max(2)).then_some(panes)
    }

    /// What the command bar offers before anything is typed: the open tabs of
    /// this window's other spaces, in rail order. Each stays in its own
    /// space; choosing one switches there.
    pub fn other_spaces_tabs(&self, limit: usize) -> Vec<Tab> {
        let Some(active) = self.active_space_id else {
            return Vec::new();
        };
        let spaces = self.presented_spaces();
        spaces
            .iter()
            .filter(|space| space.id != active)
            .flat_map(|space| self.today_tabs(space.id))
            .take(limit)
            .cloned()
            .collect()
    }

    /// Ctrl+1..9: the space this window's rail shows at `ordinal`. The rail
    /// order is [`Self::presented_spaces`], the one read path for spaces. A
    /// sealed window shows no rail and switches nowhere.
    pub fn space_at(&self, ordinal: crate::commands::Ordinal) -> Option<Uuid> {
        if self.seal.refuses_durable() {
            return None;
        }
        let spaces = self.presented_spaces();
        Some(spaces[ordinal.index_in(spaces.len())?].id)
    }

    /// Ctrl+Tab's ring for space `id`: [`Self::visible_tabs`] without the
    /// entries that have no open page, so stepping never loads one.
    pub fn tab_cycle(&self, id: Uuid) -> Vec<VisibleTab> {
        self.visible_tabs(id)
            .into_iter()
            .filter(|entry| match entry {
                VisibleTab::Live(_) => true,
                VisibleTab::Saved(key) => self
                    .saved_tabs
                    .iter()
                    .find(|row| row.space_id() == id && &row.key() == key)
                    .is_some_and(|row| self.saved_is_loaded(row)),
            })
            .collect()
    }

    /// The event Ctrl+Tab (`forward`) or Ctrl+Shift+Tab sends: the same one a
    /// click on the neighbouring ring entry sends, wrapping at the ends. From
    /// a tab outside the ring (Landing, a row in a collapsed folder) it
    /// starts at the first or the last. A ring of one is a no-op.
    pub fn tab_cycle_selection(&self, forward: bool) -> Option<crate::host_event::HostEvent> {
        let space_id = self.active_space_id?;
        let ring = self.tab_cycle(space_id);
        let row_of = |key: &SavedKey| {
            self.saved_tabs
                .iter()
                .find(|row| row.space_id() == space_id && &row.key() == key)
        };
        let shown = ring.iter().position(|entry| match entry {
            VisibleTab::Live(key) => self.active_tab_id.as_ref() == Some(key),
            VisibleTab::Saved(key) => row_of(key).is_some_and(|row| self.saved_is_active(row)),
        });
        let next = match shown {
            Some(_) if ring.len() < 2 => return None,
            Some(at) if forward => (at + 1) % ring.len(),
            Some(at) => (at + ring.len() - 1) % ring.len(),
            // A space without a tab has nothing to go to.
            None if ring.is_empty() => return None,
            None if forward => 0,
            None => ring.len() - 1,
        };
        Some(match &ring[next] {
            VisibleTab::Live(target) => crate::host_event::HostEvent::TabSelected {
                target: target.clone(),
            },
            // The row's own captured target, never rebuilt from a key.
            VisibleTab::Saved(key) => crate::host_event::HostEvent::SavedTabActivated {
                target: row_of(key)?.target(),
            },
        })
    }

    /// Width the CONTENT reserves for the sidebar. Cmd+S collapse = the 8px
    /// frame edge, so the collapsed island's left inset mirrors the right
    /// edge_padding (the host hides the traffic lights for any x <= 8 report:
    /// collapsed and auto-hidden as well as the x == 0 fullscreen case).
    /// Auto-hide = the same thin 8px peek edge (so the left-edge hot-zone stays
    /// in the frame region and receives hover), expanding to the full sidebar
    /// while peeked (content reflows right: the sidebar is fully interactive
    /// then, no mouse-intercept plumbing needed).
    pub fn effective_sidebar_width(&self) -> Pixels {
        if self.space_draft_layout_lease {
            return self.sidebar_width;
        }
        if let Some(width) = self.sidebar_transition_width {
            return px(f32::from(width).max(0.0).floor());
        }
        // The Library panel is at least [`LIBRARY_MIN_WIDTH`] wide but never
        // narrower than the sidebar it replaces. The native page uses whole
        // points. Quantize the shared edge here so the toolbar and handle use
        // exactly its x.
        if let Some(lib) = &self.library {
            let target = if lib.is_open() {
                f32::from(self.sidebar_width).max(LIBRARY_MIN_WIDTH)
            } else {
                f32::from(self.base_sidebar_width())
            };
            let width = lib.from_width + (target - lib.from_width) * lib.eased;
            return px(width.max(0.0).floor());
        }
        self.base_sidebar_width()
    }

    /// The sidebar width IGNORING the library: the collapse / auto-hide /
    /// expanded resolution alone. Split out so the library's closing ease
    /// knows the width it must land on before the drain removes it.
    fn base_sidebar_width(&self) -> Pixels {
        if self.sidebar_collapsed {
            // Matches the frame gutter ([`EDGE_PADDING`]).
            px(COLLAPSED_SIDEBAR_EDGE)
        } else if self.sidebar_autohide {
            if self.sidebar_peek {
                self.sidebar_width
            } else {
                px(COLLAPSED_SIDEBAR_EDGE)
            }
        } else {
            self.sidebar_width
        }
    }

    /// Whether the host's behind-window backdrop is its dark one. The host
    /// follows the displayed space's stored theme, which an unsaved picker
    /// preview or draft has not reached; with no space it stays dark.
    pub fn host_backdrop_is_dark(&self) -> bool {
        let Some(id) = self.active_space_id else {
            return true;
        };
        let appearance = if self.seal.refuses_durable() {
            self.seal
                .space()
                .filter(|space| space.id == id)
                .map(|space| space.theme.appearance)
        } else {
            BROWSER.with(|browser| {
                browser
                    .borrow()
                    .spaces
                    .iter()
                    .find(|space| space.id == id)
                    .map(|space| space.theme.appearance)
            })
        };
        appearance.is_none_or(crate::theme::Appearance::is_dark)
    }

    /// Acquire the create-Space command's layout lease. Idempotent so a
    /// duplicate open notification cannot overwrite the receipt.
    pub fn begin_space_draft_layout(&mut self) -> bool {
        !std::mem::replace(&mut self.space_draft_layout_lease, true)
    }

    /// Release the exact layout lease acquired by
    /// [`Self::begin_space_draft_layout`].
    pub fn end_space_draft_layout(&mut self) -> bool {
        std::mem::replace(&mut self.space_draft_layout_lease, false)
    }

    pub fn space_draft_layout_active(&self) -> bool {
        self.space_draft_layout_lease
    }

    /// HTML5 fullscreen normally hides all chrome. The create-Space layout
    /// lease deliberately overrides only that presentation choice: the page
    /// remains fullscreen-authoritative underneath, while the modal command
    /// renders above it.
    pub fn fullscreen_hides_chrome(&self) -> bool {
        self.fullscreen && !self.space_draft_layout_active()
    }

    /// Whether the main page island wears a top URL/navigation bar above web
    /// content. False in Sidebar URL Bar mode on single-tab pages; split views
    /// always keep per-pane bars so each pane stays individually addressable.
    pub fn has_top_bar(&self) -> bool {
        !self.sidebar_url_bar || self.split_panes().is_some()
    }

    /// THE page placement in window space (logical px): the whole window in
    /// chrome-hiding fullscreen, else ALWAYS the flush island. A Peek never
    /// moves it; the host shrinks the page by a native layer transform from the
    /// per-tick presentation report, so the placement stays one rect per
    /// viewport geometry.
    ///
    /// This is the full island content rect, before reserving space for an open
    /// extension side panel (also the compositor's outer island clip).
    pub fn full_island_rect(&self) -> (i32, i32, i32, i32) {
        if self.fullscreen_hides_chrome() {
            (0, 0, self.width as i32, self.height as i32)
        } else {
            let bar_h = if self.has_top_bar() {
                TOP_BAR_HEIGHT
            } else {
                0.0
            };
            content_hole_rect_with_bar(
                self.width as f32,
                self.height as f32,
                self.effective_sidebar_width().into(),
                bar_h,
            )
        }
    }

    /// Open, update, or smoothly close the extension side panel. Returns
    /// `true` if visible state or animation changed.
    pub fn set_extension_side_panel(&mut self, next: Option<ExtensionSidePanelState>) -> bool {
        let reduce_motion = crate::frame::anim::reduce_motion();
        match next {
            Some(panel) => {
                let same_open = self.extension_side_panel.as_ref() == Some(&panel)
                    && self.extension_side_panel_closing.is_none();
                if same_open {
                    return false;
                }
                let was_open = self.extension_side_panel.is_some();
                self.extension_side_panel_drag = None;
                self.extension_side_panel = Some(panel);
                self.extension_side_panel_closing = None;
                self.extension_side_panel_pending_close = false;
                if reduce_motion {
                    self.extension_side_panel_progress = 1.0;
                    self.extension_side_panel_anim = None;
                } else if !was_open || self.extension_side_panel_progress < 1.0 {
                    let from = self.extension_side_panel_progress.clamp(0.0, 1.0);
                    self.extension_side_panel_anim = Some((from, 1.0, std::time::Instant::now()));
                }
                true
            }
            None => {
                self.extension_side_panel_drag = None;
                let Some(prev) = self.extension_side_panel.take() else {
                    // Already closed or already sliding closed.
                    return false;
                };
                if reduce_motion || self.extension_side_panel_progress <= 0.001 {
                    self.extension_side_panel_closing = None;
                    self.extension_side_panel_progress = 0.0;
                    self.extension_side_panel_anim = None;
                    self.extension_side_panel_pending_close = false;
                } else {
                    let from = self.extension_side_panel_progress.clamp(0.0, 1.0);
                    self.extension_side_panel_closing = Some(prev);
                    self.extension_side_panel_anim = Some((from, 0.0, std::time::Instant::now()));
                    self.extension_side_panel_pending_close = true;
                }
                true
            }
        }
    }

    /// Active (open or mid-close) extension side panel metadata.
    pub fn active_extension_side_panel(&self) -> Option<&ExtensionSidePanelState> {
        self.extension_side_panel
            .as_ref()
            .or(self.extension_side_panel_closing.as_ref())
    }

    /// The native panel accepts whole points from 280 through 900. Keep
    /// 320 points for the page when the window is wide enough.
    fn panel_width_for(&self, width: f32) -> i32 {
        let span = self.full_island_rect().2;
        let max_width = (span - crate::devtools_dock::PANE_GAP - 320).clamp(280, 900);
        (width.round() as i32).clamp(280, max_width)
    }

    /// Commit a changed visible width only. The host needs its new content
    /// width before it places the page and native panel together.
    pub(crate) fn resize_extension_side_panel(state: &Rc<RefCell<Self>>, width: f32) {
        let width = {
            let mut state = state.borrow_mut();
            let Some((_, _, shown)) = state.extension_side_panel_metrics() else {
                return;
            };
            let width = state.panel_width_for(width);
            if width == shown || state.extension_side_panel_anim.is_some() {
                return;
            }
            let Some(panel) = &mut state.extension_side_panel else {
                return;
            };
            panel.width = width as f32;
            panel.width
        };
        crate::frame::HostBridge::for_window(state.clone())
            .emit(crate::host_event::HostEvent::ExtensionSidePanelResized { width });
        Self::report_viewport_geometry(state);
    }

    /// Animated extension side panel metrics: `(shown_width, gap, target_width)`.
    /// `shown_width + gap` eases smoothly from `0` to `target_width + PANE_GAP`
    /// with zero frame-1 jump, keeping the webpage, underlay, header, and
    /// native WebView clip container aligned to the exact pixel.
    pub fn extension_side_panel_metrics(&self) -> Option<(i32, i32, i32)> {
        if self.fullscreen_hides_chrome() {
            return None;
        }
        let panel = self.active_extension_side_panel()?;
        let gap_full = crate::devtools_dock::PANE_GAP;
        let target_w = self.panel_width_for(panel.width);
        let progress = self.extension_side_panel_progress.clamp(0.0, 1.0);
        let total = ((target_w + gap_full) as f32 * progress).round() as i32;
        if total <= 0 {
            return None;
        }
        let gap = total.min(gap_full);
        let shown_w = (total - gap).max(0);
        Some((shown_w, gap, target_w))
    }

    /// Clamped visible width in points of the open extension side panel, or
    /// `None` when closed or hidden by fullscreen.
    pub fn extension_side_panel_width(&self) -> Option<i32> {
        self.extension_side_panel_metrics()
            .and_then(|(shown_w, _, _)| (shown_w > 0).then_some(shown_w))
    }

    pub fn page_rect(&self) -> (i32, i32, i32, i32) {
        let (x, y, w, h) = self.full_island_rect();
        if let Some((shown_w, gap, _)) = self.extension_side_panel_metrics() {
            let page_w = (w - shown_w - gap).max(0);
            (x, y, page_w, h)
        } else {
            (x, y, w, h)
        }
    }

    /// THE geometry-report gateway. Both rectangles are functions of the same
    /// viewport inputs (size, sidebar width, fullscreen), so they are reported
    /// together: one without the other would leave the native Peek overlay
    /// sized for a sidebar width that no longer exists. Neither report holds a
    /// borrow across its host callback.
    pub fn report_viewport_geometry(state: &Rc<RefCell<Self>>) {
        crate::frame::call_host(crate::frame::HostCall::ViewportGeometry {
            state: Rc::downgrade(state),
        });
    }

    /// Deliver both viewport rects now, from current state. Only the host-call
    /// gateway calls this, when no borrow is live.
    pub(crate) fn deliver_viewport_geometry(state: &Rc<RefCell<Self>>) {
        Self::end_stale_divider_drag(state);
        {
            // A split drag the layout moved under (a resize, the split
            // gone) drops its ratio; nothing commits.
            let mut state = state.borrow_mut();
            let (island, panes) = (state.page_rect(), state.page_panes);
            if state
                .split_drag
                .is_some_and(|drag| !drag.fits(island, panes))
            {
                state.split_drag = None;
            }
        }
        Self::report_page_layout(state);
        Self::report_peek_bounds(state);
    }

    /// Each pane's page | divider | DevTools placement: a function of the
    /// page rect, the host's pane facts and the split fact.
    pub fn page_layout(&self) -> [crate::devtools_dock::PaneLayout; 4] {
        crate::devtools_dock::page_layout(
            self.page_rect(),
            self.shown_pane_facts(),
            self.devtools_dock,
        )
    }

    /// The pane facts the layout shows: the host's, with the split
    /// divider's in-flight ratio while it still belongs to them.
    pub fn shown_pane_facts(&self) -> crate::devtools_dock::PaneFacts {
        match self.split_drag {
            Some(drag) if drag.fits(self.page_rect(), self.page_panes) => {
                crate::devtools_dock::PaneFacts {
                    split_ratio: Some(drag.ratio),
                    ..self.page_panes
                }
            }
            _ => self.page_panes,
        }
    }

    /// The split's shown ratio (pane 0's share), as the layout clamps it;
    /// `None` without a split.
    pub fn shown_split_ratio(&self) -> Option<f32> {
        let facts = self.shown_pane_facts();
        Some(crate::devtools_dock::shown_ratio_on(
            facts.split_ratio?,
            self.page_rect(),
            facts.stacked,
        ))
    }

    /// Whether the shown split stacks its panes (the host model's layout);
    /// false without a split.
    pub fn split_stacked(&self) -> bool {
        self.page_panes.split_ratio.is_some() && self.page_panes.stacked
    }

    /// The split divider's rect, `None` without a split.
    pub fn split_divider(&self) -> Option<crate::devtools_dock::Rect> {
        if self.page_panes.count() > 2 {
            return None;
        }
        Some(crate::devtools_dock::split_divider_on(
            self.page_rect(),
            self.shown_split_ratio()?,
            self.split_stacked(),
        ))
    }

    /// If a visible pane is displaying Tangent's live Surface Gallery tab
    /// (`tangent://surfaces`), returns `(rect, has_top_bar)`.
    pub fn tangent_surfaces_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(is_tangent_surfaces_url)
    }

    pub fn tangent_saved_data_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(|url| saved_data_for_url(url).is_some())
    }

    /// The pane of the shown split that such a page is drawn in, with its
    /// rect: the active one if it shows one, else the first that does.
    fn secant_native_half(&self, matches_url: fn(&str) -> bool) -> Option<(&Tab, [f32; 4])> {
        if self.empty_state || self.fullscreen || self.space_draft_layout_active() {
            return None;
        }
        let panes = self.split_panes()?;
        let active_idx = panes
            .iter()
            .position(|pane| Some(&pane.key) == self.active_tab_id.as_ref())?;
        let layouts = self.page_layout();
        std::iter::once(active_idx)
            .chain((0..panes.len()).filter(|&i| i != active_idx))
            .find_map(|idx| {
                let layout = layouts[idx];
                (matches_url(&panes[idx].url) && layout.page_w > 0 && layout.page_h > 0).then_some(
                    (
                        panes[idx],
                        [
                            layout.page_x as f32,
                            layout.page_y as f32,
                            layout.page_w as f32,
                            layout.page_h as f32,
                        ],
                    ),
                )
            })
    }

    /// The tab a press on such a page selects: its pane's, when another pane
    /// of the split is the active one.
    pub(crate) fn inactive_native_half(&self, matches_url: fn(&str) -> bool) -> Option<&Tab> {
        let (pane, _) = self.secant_native_half(matches_url)?;
        (Some(&pane.key) != self.active_tab_id.as_ref()).then_some(pane)
    }

    fn secant_native_pane(&self, matches_url: fn(&str) -> bool) -> Option<([f32; 4], bool)> {
        if self.empty_state || self.fullscreen || self.space_draft_layout_active() {
            return None;
        }
        if self.split_panes().is_some() {
            return self
                .secant_native_half(matches_url)
                .map(|(_, rect)| (rect, true));
        }
        let active_matches = self
            .active_tab_id
            .as_ref()
            .and_then(|id| self.tabs.iter().find(|t| &t.key == id))
            .is_some_and(|t| matches_url(&t.url));
        if !active_matches {
            return None;
        }
        let sidebar_w: f32 = self.effective_sidebar_width().into();
        let (left, top, right, bottom) = island_edges(
            self.width as f32,
            self.height as f32,
            sidebar_w,
            self.peek_recede,
        );
        Some((
            [left, top, (right - left).max(0.0), (bottom - top).max(0.0)],
            false,
        ))
    }

    /// If a visible pane is displaying Tangent's own Secant-rendered
    /// `tangent://settings` tab, returns `(rect, has_top_bar)` where `rect`
    /// is `[x, y, width, height]` in window points:
    /// - Single tab: the full browser island (`has_top_bar = false`, URL bar skipped).
    /// - Split view: that pane's page rect under its split bar (`has_top_bar = true`).
    pub fn tangent_settings_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(is_tangent_settings_url)
    }

    /// If a visible pane is displaying Tangent's own Secant-rendered
    /// `tangent://history` tab, returns `(rect, has_top_bar)`.
    pub fn tangent_history_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(is_tangent_history_url)
    }

    /// The tab whose History page this window shows.
    pub(crate) fn shown_history_tab(&self) -> Option<&TabKey> {
        self.tangent_history_pane()?;
        match self.secant_native_half(is_tangent_history_url) {
            Some((tab, _)) => Some(&tab.key),
            None => self.active_tab_id.as_ref(),
        }
    }

    /// If a visible pane is displaying Tangent's own Secant-rendered
    /// `tangent://extensions` tab, returns `(rect, has_top_bar)`.
    pub fn tangent_extensions_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(is_tangent_extensions_url)
    }

    /// If a visible pane is displaying Tangent's own Secant-rendered
    /// `tangent://dev` UI Lab / Developer Inspector tab, returns `(rect, has_top_bar)`.
    pub fn tangent_dev_pane(&self) -> Option<([f32; 4], bool)> {
        self.secant_native_pane(is_tangent_dev_url)
    }

    /// Active pane bar's `(right, strip_top)` in window points: in a split,
    /// the active pane's card right edge and bar strip top (including a
    /// stacked lower pane's bar); otherwise the island's right and top edges.
    pub fn active_pane_bar_anchor(&self) -> (f32, f32) {
        let sidebar_width: f32 = self.effective_sidebar_width().into();
        let (_, top, right, _) = island_edges(
            self.width as f32,
            self.height as f32,
            sidebar_width,
            self.peek_recede,
        );
        if self.peek_recede == 0.0
            && !self.fullscreen_hides_chrome()
            && let Some(panes) = self.split_panes()
            && self.shown_split_ratio().is_some()
            && let Some(active) = panes
                .iter()
                .position(|pane| Some(&pane.key) == self.active_tab_id.as_ref())
        {
            let (x, y, w, _) = self.shown_pane_facts().rects(self.page_rect())[active];
            let strip_top = if self.split_stacked() && active > 0 {
                y as f32 - TOP_BAR_HEIGHT
            } else {
                top
            };
            return ((x + w) as f32, strip_top);
        }
        if !self.has_top_bar() {
            let w: f32 = self.sidebar_width.into();
            let bottom = crate::frame::secant_sidebar::SIDEBAR_URL_BAR_BOTTOM;
            return (
                (w - EDGE_PADDING).max(EDGE_PADDING),
                bottom - TOP_BAR_HEIGHT,
            );
        }
        (right, top)
    }

    /// The host answered with pane facts (`set_page_panes`, changed or
    /// not): a released split ratio was awaiting exactly that, and a live
    /// drag the facts changed under no longer belongs. Whether one dropped.
    pub fn answer_split_drag(&mut self, facts: crate::devtools_dock::PaneFacts) -> bool {
        let drop = self
            .split_drag
            .is_some_and(|drag| drag.released || !drag.fits(self.page_rect(), facts));
        if drop {
            self.split_drag = None;
        }
        drop
    }

    /// A press on the split divider at window point (`x`, `y`) starts a
    /// drag from the ratio shown, on the split's axis (y when stacked).
    /// Whether it began.
    pub fn begin_split_drag(&mut self, x: f32, y: f32) -> bool {
        let Some(ratio) = self.shown_split_ratio() else {
            return false;
        };
        if self.split_drag.is_some_and(|drag| !drag.released) {
            return false;
        }
        self.split_drag = Some(crate::devtools_dock::SplitDrag {
            island: self.page_rect(),
            facts: self.page_panes,
            origin: if self.split_stacked() { y } else { x },
            start_ratio: ratio,
            ratio,
            detent: None,
            released: false,
        });
        true
    }

    /// One pointer step of the live split drag, at window point (`x`, `y`);
    /// `snap` unless Command is held. Entering a detent taps. Whether it
    /// moved.
    pub fn step_split_drag(state: &Rc<RefCell<Self>>, x: f32, y: f32, snap: bool) -> bool {
        let tap = {
            let mut state = state.borrow_mut();
            let island = state.page_rect();
            let panes = state.page_panes;
            let Some(drag) = state
                .split_drag
                .as_mut()
                .filter(|drag| !drag.released && drag.fits(island, panes))
            else {
                return false;
            };
            let (ratio, detent) = drag.ratio_at(if drag.facts.stacked { y } else { x }, snap);
            let entered = detent.is_some() && detent != drag.detent;
            if drag.ratio == ratio && drag.detent == detent {
                return false;
            }
            drag.ratio = ratio;
            drag.detent = detent;
            entered
        };
        // Layout reports at once: no spring, no borrow across the host.
        Self::report_viewport_geometry(state);
        if tap {
            crate::frame::HostBridge::for_window(state.clone()).emit(
                crate::host_event::HostEvent::Haptic {
                    pattern: crate::host_event::HapticPattern::Alignment,
                },
            );
        }
        true
    }

    /// The split divider was released: what the drag reached is committed
    /// once (and shown until the host answers). An unmoved drag ends.
    pub fn end_split_drag(state: &Rc<RefCell<Self>>) {
        let reached = {
            let mut state = state.borrow_mut();
            match state.split_drag {
                Some(drag) if !drag.released && drag.ratio != drag.start_ratio => Some(drag.ratio),
                Some(drag) if !drag.released => {
                    state.split_drag = None;
                    None
                }
                _ => None,
            }
        };
        if let Some(ratio) = reached {
            Self::propose_split_ratio(state, ratio);
        }
    }

    /// THE split-ratio request (a drag's release, a keyboard nudge, a
    /// reset): clamp as the layout shows it, hold it in flight, and ask the
    /// host's one gateway (`split_ratio_committed`). The host's pane facts
    /// answer either way and drop the in-flight value. Whether it asked.
    pub fn propose_split_ratio(state: &Rc<RefCell<Self>>, ratio: f32) -> bool {
        let request = {
            let mut state = state.borrow_mut();
            let island = state.page_rect();
            let (Some(_), Some(target)) = (
                state.page_panes.split_ratio,
                state.split_shown().map(|tab| tab.key.clone()),
            ) else {
                return false;
            };
            if state.page_panes.count() != 2 || !ratio.is_finite() {
                return false;
            }
            let facts = state.page_panes;
            let ratio = crate::devtools_dock::shown_ratio_on(ratio, island, facts.stacked);
            let start = state.shown_split_ratio().unwrap_or(ratio);
            state.split_drag = Some(crate::devtools_dock::SplitDrag {
                island,
                facts,
                origin: 0.0,
                start_ratio: start,
                ratio,
                detent: None,
                released: true,
            });
            (target, ratio)
        };
        Self::report_viewport_geometry(state);
        let (target, ratio) = request;
        crate::frame::HostBridge::for_window(state.clone())
            .emit(crate::host_event::HostEvent::SplitRatioCommitted { target, ratio });
        true
    }

    /// Whether the live divider drag still belongs to the current layout
    /// (`DividerDrag::fits`); false without one.
    fn divider_drag_fits(&self) -> bool {
        self.divider_drag.is_some_and(|drag| {
            drag.pane < self.page_panes.count()
                && drag.fits(&self.page_layout()[drag.pane], self.devtools_dock.side)
        })
    }

    /// A press on pane `pane`'s divider at window point (`x`, `y`) starts a
    /// drag, from what is shown rather than the stored extent (a pane that
    /// clamped it would otherwise jump on the first step). Whether it began.
    pub fn begin_divider_drag(&mut self, pane: usize, x: f32, y: f32) -> bool {
        if pane >= self.page_panes.count() {
            return false;
        }
        let layout = self.page_layout()[pane];
        if self.divider_drag.is_some() || layout.divider().is_none() {
            return false;
        }
        let (origin, shown) = if layout.is_column() {
            (x, layout.devtools_w)
        } else {
            (y, layout.devtools_h)
        };
        self.divider_drag = Some(crate::devtools_dock::DividerDrag {
            pane,
            side: self.devtools_dock.side,
            origin,
            start_extent: shown as f32,
            span: layout.span(),
        });
        true
    }

    /// One pointer step of the live divider drag. Whether it committed.
    pub fn step_divider_drag(state: &Rc<RefCell<Self>>, x: f32, y: f32) -> bool {
        let next = {
            let state = state.borrow();
            let Some(drag) = state.divider_drag else {
                return false;
            };
            let along = if drag.side.is_column() { x } else { y };
            state.devtools_dock.with_extent(drag.extent_at(along))
        };
        // No borrow is held: the gateway reports geometry, which re-enters
        // the host.
        Self::commit_devtools_dock(state, crate::devtools_dock::DockCause::DragStep, next)
    }

    /// The divider was released: the drag ends, persisting what it reached.
    pub fn end_divider_drag(state: &Rc<RefCell<Self>>) {
        let dock = state.borrow().devtools_dock;
        Self::commit_devtools_dock(state, crate::devtools_dock::DockCause::DragEnd, dock);
    }

    /// A layout change that invalidates the live drag (its panel closed, a
    /// split or ratio change, a resize) ends it, persisting what it reached.
    fn end_stale_divider_drag(state: &Rc<RefCell<Self>>) {
        let stale = {
            let state = state.borrow();
            (state.divider_drag.is_some() && !state.divider_drag_fits())
                .then_some(state.devtools_dock)
        };
        if let Some(dock) = stale {
            Self::commit_devtools_dock(state, crate::devtools_dock::DockCause::DragEnd, dock);
        }
    }

    fn page_layout_info(&self) -> crate::PageLayoutInfo {
        let (island_x, island_y, island_w, island_h) = self.full_island_rect();
        crate::PageLayoutInfo {
            island_x,
            island_y,
            island_w,
            island_h,
            corner_radius: if self.fullscreen_hides_chrome() {
                0
            } else {
                ISLAND_RADIUS as i32
            },
            panes: self.page_layout(),
        }
    }

    /// Frame invariant: the page the host positions matches the chrome about
    /// to be painted. A queued report reads current state at delivery. Whether
    /// another frame is needed has no bearing on the current frame's layout.
    pub(crate) fn sync_frame_layout(state: &Rc<RefCell<Self>>) {
        let changed = {
            let s = state.borrow();
            s.page_layout_callback.is_some()
                && !s.viewport_geometry_queued
                && s.delivered_layout != Some(s.page_layout_info())
        };
        if changed {
            Self::report_viewport_geometry(state);
        }
    }

    fn report_page_layout(state: &Rc<RefCell<Self>>) {
        let (callback, user_data, layout) = {
            let mut s = state.borrow_mut();
            let Some(callback) = s.page_layout_callback else {
                return;
            };
            let layout = s.page_layout_info();
            // Record before calling out. A reentrant delivery takes precedence.
            s.delivered_layout = Some(layout);
            (callback, s.user_data, layout)
        };
        callback(user_data, &layout);
    }

    /// THE gateway for the docked DevTools split: validate, commit, report the
    /// new layout, and, for a user's finished change only, tell the host to
    /// persist it. A restore is the persisted value coming back, so it never
    /// echoes. Returns whether it committed.
    pub fn commit_devtools_dock(
        state: &Rc<RefCell<Self>>,
        cause: crate::devtools_dock::DockCause,
        next: crate::devtools_dock::DevToolsDock,
    ) -> bool {
        let Some(next) = next.validated() else {
            return false;
        };
        {
            use crate::devtools_dock::DockCause;
            let mut state = state.borrow_mut();
            match cause {
                // A drag step lands only while its drag fits the layout; a
                // release only while one is live.
                DockCause::DragStep if !state.divider_drag_fits() => return false,
                DockCause::DragEnd if state.divider_drag.is_none() => return false,
                DockCause::DragStep => {}
                // A release, a side change or a restore ends any drag.
                DockCause::DragEnd | DockCause::Side | DockCause::Restore => {
                    state.divider_drag = None
                }
            }
            // An unchanged value is no change; only a release persists it,
            // being the value its last step already committed.
            if state.devtools_dock == next && cause != DockCause::DragEnd {
                return true;
            }
            state.devtools_dock = next;
        }
        Self::report_viewport_geometry(state);
        if cause.persists() {
            crate::frame::HostBridge::for_window(state.clone()).emit(
                crate::host_event::HostEvent::DevtoolsDockCommitted {
                    side: next.side,
                    width: next.width,
                    height: next.height,
                },
            );
        }
        true
    }

    /// Emit the Peek's live presentation facts to the host through the
    /// host-call gateway. The CALLER (the frame's tick, which owns the recede
    /// and growth clocks) decides the values; delivery happens once the frame's
    /// borrow is released, still inside the same host tick. Returns whether a
    /// callback is installed (so the report will be delivered), so the caller's
    /// change detector only advances on a real delivery.
    pub fn report_peek_presentation(
        state: &Rc<RefCell<Self>>,
        report: PeekPresentationReport,
    ) -> bool {
        if state.borrow().peek_presentation_callback.is_none() {
            return false;
        }
        crate::frame::call_host(crate::frame::HostCall::PeekPresentation {
            state: Rc::downgrade(state),
            report,
        });
        true
    }

    pub(crate) fn deliver_peek_presentation(
        state: &Rc<RefCell<Self>>,
        report: PeekPresentationReport,
    ) {
        let payload = {
            let state = state.borrow();
            let Some(callback) = state.peek_presentation_callback else {
                return;
            };
            (callback, state.user_data)
        };
        let (callback, user_data) = payload;
        let (x, y, w, h) = report.presented.unwrap_or((0, 0, 0, 0));
        callback(
            user_data,
            report.recede.clamp(0.0, 1.0),
            report.scrim_argb,
            x,
            y,
            w,
            h,
            report.snapshot_alpha.clamp(0.0, 1.0),
            report.plate_argb,
        );
    }

    /// Report the unconditional chrome-owned viewport Peek rectangle without
    /// retaining a RefCell borrow across any host callback.
    fn report_peek_bounds(state: &Rc<RefCell<Self>>) {
        let payload = {
            let state = state.borrow();
            let Some(callback) = state.peek_bounds_callback else {
                return;
            };
            (callback, state.user_data, state.peek_overlay_rect())
        };
        let (callback, user_data, (x, y, width, height, corner_radius)) = payload;
        callback(user_data, x, y, width, height, corner_radius);
    }

    /// The Peek CARD: its chrome strip and its page, the rect the chrome paints
    /// and hit-tests. [`WindowState::peek_overlay_rect`] is the page part
    /// alone, the same chrome/page split the island already has, and for the
    /// same reason. A single rect serving both would put the native web view
    /// under the Peek's own chrome bar, hiding the top of every previewed page.
    ///
    /// A Peek spans the UNSHRUNK (flush) island, the frame's top gutter to its
    /// bottom gutter, at [`PEEK_WIDTH_FRACTION`] of the island's width, centred
    /// ([`island_edges`] at recede 0.0). That is the whole point of the recede:
    /// the ORIGINAL window shrinks so the Peek can stand at the original
    /// height, visibly a different thing from the window behind it. The
    /// window's receded strip passes under the card's bar and page; nothing of
    /// it shows because the Peek page is a native layer ABOVE the overlay and
    /// the card's bar is opaque overlay paint above the strip.
    ///
    /// This is always the SETTLED rect, never the in-flight one: reporting the
    /// growing rect would resize a live `WebContents` view on every frame of
    /// the open animation. The growth is the chrome's paint of the card plus
    /// the host's layer transform of the page (the presentation report).
    pub fn peek_card_rect(&self) -> ViewportRect {
        if self.fullscreen_hides_chrome() {
            let width = (self.width as f32 * PEEK_WIDTH_FRACTION).round() as i32;
            return (
                ((self.width as i32 - width) / 2).max(0),
                0,
                width,
                self.height as i32,
                ISLAND_RADIUS as i32,
            );
        }
        let (left, top, right, bottom) = island_edges(
            self.width as f32,
            self.height as f32,
            self.effective_sidebar_width().into(),
            0.0,
        );
        let island_width = (right - left).max(0.0);
        let width = (island_width * PEEK_WIDTH_FRACTION).round();
        (
            (left + (island_width - width) / 2.0).round() as i32,
            top.round() as i32,
            width as i32,
            (bottom - top).max(0.0).round() as i32,
            ISLAND_RADIUS as i32,
        )
    }

    /// One geometry source for both the chrome's paint and the native
    /// attachment: the Peek's PAGE rect, which is its card minus the bar
    /// painted across the top, [`PEEK_BAR_HEIGHT`]: the bare [`TOP_BAR_HEIGHT`]
    /// strip with NO frame gutter (the card's top edge IS its nav bar). A
    /// shorter inset here attaches the native view under the bar's bottom rows.
    ///
    /// This is always the SETTLED rect, never the in-flight one. An attached
    /// Peek is fully receded by definition, and reporting the growing rect
    /// would resize a live `WebContents` view on every frame of the open
    /// animation. The growth is paint over this rect instead.
    pub fn peek_overlay_rect(&self) -> ViewportRect {
        let chrome = self.peek_chrome_height();
        let (x, y, width, height, radius) = self.peek_card_rect();
        (x, y + chrome, width, (height - chrome).max(0), radius)
    }

    /// The settled Peek card's chrome above its page: the bar, and under it the
    /// Peek page's find bar while one is live ([`PEEK_FIND_ROW_HEIGHT`]). The
    /// page is a native layer above the overlay, so nothing the chrome paints
    /// can lie over it; a surface of the Peek's renders in this chrome and the
    /// page starts below it.
    pub fn peek_chrome_height(&self) -> i32 {
        let find_row = if self.peek_find().is_some() {
            PEEK_FIND_ROW_HEIGHT
        } else {
            0.0
        };
        let notice = if self.peek_notice().is_some() {
            PEEK_NOTICE_HEIGHT
        } else {
            0.0
        };
        (PEEK_BAR_HEIGHT + find_row + notice) as i32
    }

    /// Take the host's Peek for this viewport; whether anything changed.
    pub(crate) fn set_peek(&mut self, peek: Option<PeekSnapshot>) -> bool {
        if self.peek == peek {
            return false;
        }
        if let Some(opening) = peek.as_ref().filter(|peek| peek.is_opening) {
            self.peek_opened = opening.generation;
        }
        self.peek = peek;
        true
    }

    /// Whether the Peek over `anchor` still exists, shown here or not: its
    /// favourite's row says so. A Peek that left this viewport is PARKED
    /// while this holds, and has ended (dismissed, promoted, retired) once it
    /// doesn't. The host clears both in one publication.
    pub(crate) fn anchor_has_peek(&self, anchor: &TabKey) -> bool {
        self.saved_tabs
            .iter()
            .any(|row| row.has_peek && row.tab_key.as_ref() == Some(anchor))
    }

    pub fn peek_notice(&self) -> Option<(crate::surfaces::SurfaceId, &crate::surfaces::InfoBar)> {
        self.surfaces
            .iter()
            .find_map(|surface| match &surface.facts {
                crate::surfaces::SurfaceFacts::InfoBar(info)
                    if surface.pane == crate::surfaces::Pane::Peek =>
                {
                    Some((surface.id, info))
                }
                _ => None,
            })
    }

    /// The attached Peek page's find surface, while it has one.
    pub fn peek_find(&self) -> Option<(crate::surfaces::SurfaceId, &crate::surfaces::Find)> {
        self.surfaces
            .iter()
            .find_map(|surface| match &surface.facts {
                crate::surfaces::SurfaceFacts::Find(find)
                    if surface.pane == crate::surfaces::Pane::Peek =>
                {
                    Some((surface.id, find))
                }
                _ => None,
            })
    }

    /// True when a window-space point falls inside this viewport's Peek
    /// rectangle. Clicking an INERT AREA OUTSIDE a Peek dismisses it; a click
    /// inside is the Peek's own surface and must never dismiss it.
    pub fn point_is_inside_peek_overlay(&self, x: f32, y: f32) -> bool {
        let (left, top, width, height, _) = self.peek_card_rect();
        x >= left as f32
            && x < (left + width) as f32
            && y >= top as f32
            && y < (top + height) as f32
    }

    /// Drop callbacks before teardown so nothing re-enters a dying window.
    pub fn clear_callbacks(&mut self) {
        self.event_callback = None;
        self.page_layout_callback = None;
        self.peek_bounds_callback = None;
        self.peek_presentation_callback = None;
        self.peek = None;
        self.user_data = std::ptr::null_mut();
    }
}

#[cfg(test)]
mod sealed_window_tests {
    use super::*;

    #[test]
    fn incognito_seal_discards_every_surface_pushed_before_it() {
        // Every collection the seal clears is non-empty first, and the seal is
        // invoked once, through the real entry point.
        let mut state = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
        let foreign = ProfileKey::new("Other Profile");

        // A live tab from a FOREIGN profile, mid-flight when the seal lands.
        state.tabs.push(Tab {
            key: TabKey::new(foreign.clone(), Uuid::from_u128(0xA1)),
            title: "foreign live tab".into(),
            url: "https://foreign.test".into(),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            space_id: Uuid::from_u128(0xB1),
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: Default::default(),
            url_bar_color: None,
            split_stacked: false,
            in_other_window: false,
        });
        // A durable saved row -- the surface a sealed window must never show.
        state.saved_tabs.push(SavedTab {
            target: SavedTarget::new(
                foreign.clone(),
                Uuid::from_u128(0xB1),
                Uuid::from_u128(0xA2),
            ),
            title: "durable row".into(),
            url: "https://durable.test".into(),
            favicon_png: None,
            tab_key: None,
            is_favorite: true,
            favorite_index: 0,
            icon: String::new(),
            is_folder: false,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
            split_layout: None,
            folder_open: false,
        });
        state.reading_list.push(ReadingListEntry {
            url: "https://example.test".into(),
            title: "durable".into(),
            is_read: false,
        });
        state.library = Some(LibraryState::opening(LibrarySection::Spaces, 200.0, None));

        // If these were not seeded, the assertions below would hold for an
        // empty window and prove nothing.
        assert!(!state.tabs.is_empty());
        assert!(!state.saved_tabs.is_empty());
        assert!(!state.reading_list.is_empty());
        assert!(state.library.is_some());
        assert!(matches!(state.seal, Seal::Open));

        let space_id = Uuid::from_u128(42);
        state.install_incognito_seal(space_id);

        let sealed = state.seal.space().expect("seal installed");
        assert_eq!(sealed.id, space_id);
        assert_eq!(sealed.name, "Incognito");
        assert!(sealed.theme.approx_eq(&INCOGNITO_PRESET.space_theme()));
        assert_eq!(state.active_space_id, Some(space_id));
        assert!(state.seal.refuses_durable());

        // The load-bearing half: everything pushed before the seal is gone.
        assert!(
            state.tabs.is_empty(),
            "a foreign profile's live tab survived the seal"
        );
        assert!(
            state.saved_tabs.is_empty(),
            "a durable saved row survived the seal"
        );
        assert!(state.reading_list.is_empty());
        assert!(state.library.is_none());
        assert!(
            state.durable_only_rows(vec![1_u8]).is_empty(),
            "delayed durable projections remain structurally refused"
        );
    }
}

/// Short label for one pane in an unnamed split folder's header: strips unread
/// count prefixes (`(3) `) and long taglines after common title delimiters (`:
/// `, ` — `, ` | `, ` · `, ` - `, `, `), falling back to the URL's clean host
/// when the title is empty.
pub fn short_split_label(title: &str, url: &str, max_chars: usize) -> String {
    let mut s = title.trim();
    // Strip leading notification badges like "(12) " or "[3] ".
    if let Some(rest) = s.strip_prefix('(')
        && let Some((badge, tail)) = rest.split_once(')')
        && !badge.is_empty()
        && badge.chars().all(|c| c.is_ascii_digit() || c == '+')
    {
        s = tail.trim_start();
    } else if let Some(rest) = s.strip_prefix('[')
        && let Some((badge, tail)) = rest.split_once(']')
        && !badge.is_empty()
        && badge.chars().all(|c| c.is_ascii_digit() || c == '+')
    {
        s = tail.trim_start();
    }
    // Pull the concise leading name before common site-name delimiters.
    for sep in [": ", " | ", " — ", " – ", " · ", " - ", ", "] {
        if let Some((head, _)) = s.split_once(sep) {
            let head = head.trim();
            if head.chars().count() >= 2 {
                s = head;
            }
        }
    }
    let fallback;
    if s.is_empty() {
        fallback = clean_host_label(url);
        s = fallback.as_str();
    }
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    // Truncate cleanly on a word boundary when possible.
    let mut cut: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    if let Some(space) = cut.rfind(' ')
        && space >= max_chars / 2
    {
        cut.truncate(space);
    }
    let cut = cut.trim_end_matches(|c: char| !c.is_alphanumeric());
    format!("{cut}…")
}

fn clean_host_label(url: &str) -> String {
    let rest = url
        .split_once("://")
        .map_or(url, |(_, after)| after)
        .split('/')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .trim_start_matches("www.");
    let label = rest.split('.').next().unwrap_or(rest);
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Tab".to_string(),
    }
}

/// Concise automatic title for an unnamed split folder (Today or Saved),
/// e.g. `"Gmail · Wikipedia"` or `"Docs · Mail · Notes"` / `"Docs · Mail +2"`.
pub fn default_split_title<'a>(panes: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    let panes: Vec<(&'a str, &'a str)> = panes.into_iter().collect();
    let max_each = if panes.len() <= 2 { 14 } else { 10 };
    if panes.len() > 3 {
        let head = panes
            .iter()
            .take(2)
            .map(|&(title, url)| short_split_label(title, url, max_each))
            .collect::<Vec<_>>()
            .join(" · ");
        return format!("{head} +{}", panes.len() - 2);
    }
    panes
        .iter()
        .map(|&(title, url)| short_split_label(title, url, max_each))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Flat-order iterator over space `id`'s Saved-section rows (non-favorite,
/// space-tagged), preserving the host's depth-first push order.
fn space_saved_rows(saved: &[SavedTab], id: Uuid) -> impl Iterator<Item = (usize, &SavedTab)> {
    saved
        .iter()
        .enumerate()
        .filter(move |(_, row)| row.space_id() == id && !row.is_favorite)
}

/// A saved row / favourite tile is ACTIVE when this window's displayed tab IS
/// the instance the row binds. Per-window by construction: `active_tab_id` is
/// the viewport's displayed tab, and two windows on one space can display
/// different tabs, so this is never a property of the row alone.
///
/// Free-standing because the Saved rows and the Favourites grid reach it from
/// different borrow positions; one function means they cannot drift into two
/// rules.
pub fn saved_row_is_active(row: &SavedTab, active_tab_id: Option<&TabKey>) -> bool {
    // Compare identities, not Options: an unbound row and a window displaying
    // nothing are two absences, not one tab.
    matches!((row.tab_key.as_ref(), active_tab_id), (Some(bound), Some(active)) if bound == active)
}

/// Pure core of [`WindowState::visible_saved_rows`] (unit-tested directly).
/// `section_closed` closes the whole list; `is_open` is whether a row is an
/// open tab.
fn visible_saved_rows(
    saved: &[SavedTab],
    id: Uuid,
    section_closed: bool,
    is_open: impl Fn(&SavedTab) -> bool,
) -> Vec<VisibleSavedRow> {
    let flat: Vec<(usize, &SavedTab)> = space_saved_rows(saved, id).collect();
    let leads = leads_to_open(&flat, is_open);
    let mut rows = Vec::with_capacity(flat.len());
    // The depth of the outermost closed folder around this row.
    let mut closed: Option<u8> = None;
    // While Some(d): inside a split tile at depth d, which draws its panes.
    let mut split_at: Option<u8> = None;
    for (flat_ix, (index, row)) in flat.iter().enumerate() {
        if split_at.is_some_and(|depth| row.depth > depth) {
            continue;
        }
        split_at = None;
        closed = closed.filter(|depth| row.depth > *depth);
        let in_closed = section_closed || closed.is_some();
        if in_closed && !leads[flat_ix] {
            continue;
        }
        let split = saved_split_rows(&flat, flat_ix);
        let shut = row.is_folder && !row.folder_open;
        if split.is_some() {
            split_at = Some(row.depth);
        } else if shut && closed.is_none() {
            closed = Some(row.depth);
        }
        let child_count = if row.is_folder {
            flat[flat_ix + 1..]
                .iter()
                .take_while(|(_, r)| r.depth > row.depth)
                .filter(|(_, r)| !r.is_folder)
                .count()
        } else {
            0
        };
        rows.push(VisibleSavedRow {
            index: *index,
            depth: row.depth,
            is_folder: row.is_folder,
            collapsed: shut || (row.is_folder && split.is_none() && in_closed),
            in_closed,
            child_count,
            split,
        });
    }
    rows
}

/// For each row of `flat`: it is an open tab, or a folder with one in it at
/// any depth.
fn leads_to_open(flat: &[(usize, &SavedTab)], is_open: impl Fn(&SavedTab) -> bool) -> Vec<bool> {
    let mut leads = vec![false; flat.len()];
    // The folders around the current row, outermost first.
    let mut around: Vec<usize> = Vec::new();
    for (at, (_, row)) in flat.iter().enumerate() {
        while around
            .last()
            .is_some_and(|&folder| flat[folder].1.depth >= row.depth)
        {
            around.pop();
        }
        if row.is_folder {
            around.push(at);
        } else if is_open(row) {
            leads[at] = true;
            // A marked folder's own folders are marked already.
            for &folder in around.iter().rev() {
                if std::mem::replace(&mut leads[folder], true) {
                    break;
                }
            }
        }
    }
    leads
}

/// Only direct URL children of a tagged folder form a split. Fall back to
/// a normal folder if the projection is incomplete or has extra children.
fn saved_split_rows(flat: &[(usize, &SavedTab)], at: usize) -> Option<SavedSplitRows> {
    let (_, folder) = flat[at];
    let layout = folder.split_layout.filter(|_| folder.is_folder)?;
    let mut panes = Vec::new();
    for &(index, row) in flat[at + 1..]
        .iter()
        .take_while(|(_, row)| row.depth > folder.depth)
    {
        if panes.len() == 4 || row.depth != folder.depth + 1 || row.is_folder || row.url.is_empty()
        {
            return None;
        }
        panes.push(index);
    }
    (panes.len() >= 2).then_some(SavedSplitRows { layout, panes })
}

/// Every space-tree row's BookmarkModel position, in flat order:
/// (row saved id, parent folder id or None = space root, sibling index among
/// the parent's children — folders and URL rows both count, matching the
/// model's child order).
fn saved_row_positions(saved: &[SavedTab], id: Uuid) -> Vec<(SavedKey, Option<SavedKey>, usize)> {
    let mut out = Vec::new();
    // Ancestor folder ids; len == current depth.
    let mut stack: Vec<SavedKey> = Vec::new();
    // Children counted so far per open parent (index-aligned with `stack`,
    // slot 0 = the space root).
    let mut counts: Vec<usize> = vec![0];
    for (_, row) in space_saved_rows(saved, id) {
        // Hostile-input guard: clamp a depth jump (a row deeper than
        // stack+1) to the current stack rather than panicking.
        while stack.len() > row.depth as usize {
            stack.pop();
            counts.pop();
        }
        let parent = stack.last().cloned();
        let sibling_ix = counts.last_mut().expect("root counter always present");
        out.push((row.key().clone(), parent, *sibling_ix));
        *sibling_ix += 1;
        if row.is_folder {
            stack.push(row.key().clone());
            counts.push(0);
        }
    }
    out
}

/// Pure core of [`WindowState::saved_slot_target`]. The anchor is always the
/// row's next neighbour in the whole tree, on screen or not.
fn saved_slot_target(saved: &[SavedTab], id: Uuid, slot: &SavedSlot) -> SavedDropTarget {
    let append = SavedDropTarget {
        parent_folder: None,
        before: None,
    };
    let positions = saved_row_positions(saved, id);
    let find = |key: &SavedKey| positions.iter().find(|(row, _, _)| row == key);
    match slot {
        SavedSlot::End => append,
        SavedSlot::Top => SavedDropTarget {
            before: positions.first().map(|(row, _, _)| row.clone()),
            ..append
        },
        SavedSlot::Before(key) => find(key).map_or(append, |(row, parent, _)| SavedDropTarget {
            parent_folder: parent.clone(),
            before: Some(row.clone()),
        }),
        SavedSlot::After(key) => find(key).map_or(append, |(_, parent, ix)| SavedDropTarget {
            parent_folder: parent.clone(),
            before: positions
                .iter()
                .find(|(_, other, at)| other == parent && *at == ix + 1)
                .map(|(row, _, _)| row.clone()),
        }),
    }
}

/// Pure core of [`WindowState::saved_drop_is_noop`].
fn saved_drop_is_noop(
    saved: &[SavedTab],
    id: Uuid,
    row: &SavedKey,
    target: &SavedDropTarget,
) -> bool {
    let positions = saved_row_positions(saved, id);
    let Some((_, parent, ix)) = positions.iter().find(|(key, _, _)| key == row) else {
        return false;
    };
    if *parent != target.parent_folder {
        return false;
    }
    let next_sibling = positions
        .iter()
        .find(|(_, other_parent, other_ix)| other_parent == parent && *other_ix == ix + 1)
        .map(|(key, _, _)| key);
    target.before.as_ref() == Some(row) || target.before.as_ref() == next_sibling
}

#[cfg(test)]
mod saved_tree_tests {
    use super::*;

    fn row(id: u128, space: Uuid, is_folder: bool, depth: u8) -> SavedTab {
        SavedTab {
            target: SavedTarget::new(ProfileKey::new("tree-profile"), space, Uuid::from_u128(id)),
            title: String::new(),
            url: String::new(),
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
            split_layout: None,
            folder_open: false,
        }
    }

    /// Fixture tree (flat depth-first, as the host pushes it):
    ///   1 url            (root)
    ///   2 folder         (root)
    ///   3   url          (in 2)
    ///   4   folder       (in 2)
    ///   5     url        (in 4)
    ///   6 url            (root)
    fn fixture(space: Uuid) -> Vec<SavedTab> {
        vec![
            row(1, space, false, 0),
            row(2, space, true, 0),
            row(3, space, false, 1),
            row(4, space, true, 1),
            row(5, space, false, 2),
            row(6, space, false, 0),
        ]
    }

    #[test]
    fn visible_rows_elide_collapsed_subtrees() {
        let space = Uuid::from_u128(99);
        let mut saved = fixture(space);
        saved[1].folder_open = true;
        saved[3].folder_open = true;
        let all = visible_saved_rows(&saved, space, false, |_| false);
        assert_eq!(all.len(), 6);
        assert_eq!(all[1].child_count, 2, "folder 2 counts url rows 3 and 5");
        assert_eq!(all[3].child_count, 1);

        saved[1].folder_open = false;
        let vis = visible_saved_rows(&saved, space, false, |_| false);
        let ids: Vec<u128> = vis
            .iter()
            .map(|r| saved[r.index].key().uuid().as_u128())
            .collect();
        assert_eq!(ids, vec![1, 2, 6]);
        assert!(vis[1].collapsed);
    }

    #[test]
    fn positions_track_bookmark_child_order() {
        let space = Uuid::from_u128(99);
        let saved = fixture(space);
        let positions = saved_row_positions(&saved, space);
        let by_id = |id: u128| {
            positions
                .iter()
                .find(|(row, _, _)| row.uuid().as_u128() == id)
                .map(|(_, parent, ix)| (parent.as_ref().map(SavedKey::uuid), *ix))
                .unwrap()
        };
        assert_eq!(by_id(1), (None, 0));
        assert_eq!(by_id(2), (None, 1));
        assert_eq!(by_id(3), (Some(Uuid::from_u128(2)), 0));
        assert_eq!(by_id(4), (Some(Uuid::from_u128(2)), 1));
        assert_eq!(by_id(5), (Some(Uuid::from_u128(4)), 0));
        assert_eq!(by_id(6), (None, 2));
    }

    #[test]
    fn slots_anchor_on_the_neighbour_in_the_whole_tree() {
        let space = Uuid::from_u128(99);
        let saved = fixture(space);
        let key = |id: u128| SavedKey::new(ProfileKey::new("tree-profile"), Uuid::from_u128(id));
        let target = |slot: SavedSlot| {
            let target = saved_slot_target(&saved, space, &slot);
            let id = |key: Option<SavedKey>| key.map(|key| key.uuid().as_u128());
            (id(target.parent_folder), id(target.before))
        };
        assert_eq!(target(SavedSlot::Top), (None, Some(1)));
        assert_eq!(target(SavedSlot::Before(key(1))), (None, Some(1)));
        assert_eq!(
            target(SavedSlot::Before(key(3))),
            (Some(2), Some(3)),
            "directly under folder 2's header"
        );
        assert_eq!(
            target(SavedSlot::Before(key(6))),
            (None, Some(6)),
            "after folder 2, at the root"
        );
        // Behind url 3 is in front of folder 4, which need not be on screen.
        assert_eq!(target(SavedSlot::After(key(3))), (Some(2), Some(4)));
        assert_eq!(
            target(SavedSlot::After(key(5))),
            (Some(4), None),
            "the last in its folder"
        );
        assert_eq!(target(SavedSlot::After(key(6))), (None, None));
        assert_eq!(target(SavedSlot::End), (None, None));
        assert_eq!(
            target(SavedSlot::Before(key(77))),
            (None, None),
            "a row that is gone"
        );
    }

    /// The rows on screen, as (id, reads closed, stands in something closed).
    fn shown(saved: &[SavedTab], section_closed: bool, open: &[u128]) -> Vec<(u128, bool, bool)> {
        let id = |row: &SavedTab| row.key().uuid().as_u128();
        visible_saved_rows(saved, Uuid::from_u128(99), section_closed, |row| {
            open.contains(&id(row))
        })
        .into_iter()
        .map(|row| (id(&saved[row.index]), row.collapsed, row.in_closed))
        .collect()
    }

    #[test]
    fn a_closed_folder_shows_its_open_tab_in_its_place() {
        let saved = fixture(Uuid::from_u128(99));
        assert_eq!(
            shown(&saved, false, &[]),
            [(1, false, false), (2, true, false), (6, false, false)]
        );
        assert_eq!(
            shown(&saved, false, &[3]),
            [
                (1, false, false),
                (2, true, false),
                (3, false, true),
                (6, false, false)
            ]
        );
        // Three levels: every folder on the way, no sibling.
        assert_eq!(
            shown(&saved, false, &[5]),
            [
                (1, false, false),
                (2, true, false),
                (4, true, true),
                (5, false, true),
                (6, false, false)
            ]
        );
    }

    #[test]
    fn a_folder_left_open_in_a_closed_one_shows_only_the_open_tab() {
        let space = Uuid::from_u128(99);
        let mut saved = fixture(space);
        saved.insert(5, row(7, space, false, 2));
        saved[3].folder_open = true;
        assert_eq!(
            shown(&saved, false, &[5]),
            [
                (1, false, false),
                (2, true, false),
                (4, true, true),
                (5, false, true),
                (6, false, false)
            ]
        );
        // Its parent open, it is an ordinary open folder.
        saved[1].folder_open = true;
        assert_eq!(
            shown(&saved, false, &[5])
                .iter()
                .map(|row| row.0)
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 7, 6]
        );
        assert!(
            shown(&saved, false, &[5])
                .iter()
                .all(|row| !row.1 && !row.2)
        );
    }

    #[test]
    fn open_tabs_in_different_branches_each_bring_their_folders() {
        let space = Uuid::from_u128(99);
        // 1 folder { 2 folder { 3, 4 }, 5 folder { 6 }, 7 folder { 8 folder { 9 } } }, 10
        let saved: Vec<_> = [
            (1, true, 0),
            (2, true, 1),
            (3, false, 2),
            (4, false, 2),
            (5, true, 1),
            (6, false, 2),
            (7, true, 1),
            (8, true, 2),
            (9, false, 3),
            (10, false, 0),
        ]
        .map(|(id, folder, depth)| row(id, space, folder, depth))
        .into();
        let ids = |open: &[u128]| {
            shown(&saved, false, open)
                .iter()
                .map(|row| row.0)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&[4, 9]), [1, 2, 4, 7, 8, 9, 10]);
        assert_eq!(ids(&[9]), [1, 7, 8, 9, 10], "the other one closed");
        assert_eq!(ids(&[]), [1, 10]);
    }

    #[test]
    fn the_closed_section_shows_open_tabs_and_their_folders() {
        let mut saved = fixture(Uuid::from_u128(99));
        for row in &mut saved {
            row.folder_open = row.is_folder;
        }
        assert_eq!(shown(&saved, true, &[]), []);
        assert_eq!(
            shown(&saved, true, &[5, 6]),
            [
                (2, true, true),
                (4, true, true),
                (5, false, true),
                (6, false, true)
            ]
        );
    }

    #[test]
    fn a_split_with_a_live_pane_shows_as_one_tile_in_a_closed_folder() {
        let mut saved = fixture(Uuid::from_u128(99));
        saved[3].split_layout = Some(SplitLayout::SideBySide);
        saved.insert(5, row(7, Uuid::from_u128(99), false, 2));
        for pane in &mut saved[4..6] {
            pane.url = "https://pane.example/".into();
        }
        let rows = shown(&saved, false, &[7]);
        assert_eq!(
            rows.iter().map(|row| row.0).collect::<Vec<_>>(),
            [1, 2, 4, 6]
        );
        assert!(rows[2].1, "its own disclosure is closed");
        saved[3].folder_open = true;
        assert!(
            !shown(&saved, false, &[7])[2].1,
            "and shows open where its folder is closed"
        );
        assert_eq!(shown(&saved, false, &[]).len(), 3);
    }

    #[test]
    fn a_drop_beside_itself_is_a_noop() {
        let space = Uuid::from_u128(99);
        let saved = fixture(space);
        let key = |id: u128| SavedKey::new(ProfileKey::new("tree-profile"), Uuid::from_u128(id));
        let noop = |row: u128, parent: Option<u128>, before: Option<u128>| {
            let target = SavedDropTarget {
                parent_folder: parent.map(key),
                before: before.map(key),
            };
            saved_drop_is_noop(&saved, space, &key(row), &target)
        };
        // In front of itself, or of its next sibling.
        assert!(noop(1, None, Some(1)));
        assert!(noop(1, None, Some(2)));
        assert!(noop(5, Some(4), None));
        // The last root row appended at the root stays put; url 1 does not.
        assert!(noop(6, None, None));
        assert!(!noop(1, None, None));
        // A different parent or a farther sibling is a real move.
        assert!(!noop(3, None, Some(6)));
        assert!(!noop(1, None, Some(6)));
    }
}

#[cfg(test)]
mod space_draft_layout_tests {
    use super::*;

    #[test]
    fn visible_lease_preserves_collapsed_autohide_peek_and_fullscreen_exactly() {
        for (collapsed, autohide, peek, fullscreen) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, true, true, false),
            (true, true, true, true),
        ] {
            let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
            state.sidebar_width = px(263.0);
            state.sidebar_collapsed = collapsed;
            state.sidebar_autohide = autohide;
            state.sidebar_peek = peek;
            state.fullscreen = fullscreen;
            let exact_before = (
                state.sidebar_collapsed,
                state.sidebar_autohide,
                state.sidebar_peek,
                state.fullscreen,
            );

            assert!(state.begin_space_draft_layout());
            assert_eq!(state.effective_sidebar_width(), px(263.0));
            assert!(!state.fullscreen_hides_chrome());
            assert!(!state.begin_space_draft_layout());

            assert!(state.end_space_draft_layout());
            assert_eq!(
                (
                    state.sidebar_collapsed,
                    state.sidebar_autohide,
                    state.sidebar_peek,
                    state.fullscreen,
                ),
                exact_before
            );
            assert_eq!(state.fullscreen_hides_chrome(), fullscreen);
            assert!(!state.end_space_draft_layout());
        }
    }
}

/// The integer web-content rect reported to the host (`SetGpuiPageLayout`), as
/// `(x, y, width, height)` in logical px: the page's PLACEMENT under the
/// overlay, the flush island below the top bar, always. `FrameMetrics` in
/// theme.rs reads the same [`TOP_BAR_HEIGHT`] / [`EDGE_PADDING`] constants, so
/// the paint and this report cannot disagree. C++ reads this and reflows.
///
/// A Peek never moves this rect. The recede is a presentation fact the host
/// applies as a native layer transform on the placed page, driven per tick by
/// `WindowState::report_peek_presentation`; threading it through here would
/// resize the native page view on every frame. One rect per viewport geometry.
///
/// Rounding rule: FLOOR the origin, CEIL the far edges, so the integer rect
/// always COVERS the frame's real (fractional) island rect. The page sits
/// between the underlay's frame fill and this overlay's chrome; the top edge's
/// floor is what tucks the page UNDER the opaque URL strip the overlay paints
/// above it, so no seam of underlay plate shows between strip and page on
/// fractional sidebar/window geometry. The same outward rounding on the other
/// three edges keeps the page flush to the plate's edges rather than a
/// sub-pixel inside them.
#[cfg(test)]
pub(crate) fn content_hole_rect(
    window_width: f32,
    window_height: f32,
    sidebar_width: f32,
) -> (i32, i32, i32, i32) {
    content_hole_rect_with_bar(window_width, window_height, sidebar_width, TOP_BAR_HEIGHT)
}

pub(crate) fn content_hole_rect_with_bar(
    window_width: f32,
    window_height: f32,
    sidebar_width: f32,
    top_bar_height: f32,
) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = island_edges(window_width, window_height, sidebar_width, 0.0);
    // When a top bar is present it sits at the island's top; in Sidebar URL
    // Bar mode `top_bar_height == 0.0` so the page fills the entire island.
    let content_top = (top + top_bar_height).floor();

    let x = left.floor();
    let right = right.ceil().max(x);
    let bottom = bottom.ceil().max(content_top);
    (
        x as i32,
        content_top as i32,
        (right - x) as i32,
        (bottom - content_top) as i32,
    )
}

const PREF_SIDEBAR_AUTOHIDE: &str = "TangentSidebarAutoHide";
const PREF_SIDEBAR_URL_BAR: &str = "TangentSidebarUrlBar";
const PREF_FAVORITES_HINT_DISMISSED: &str = "TangentFavoritesHintDismissed";

#[cfg(all(target_os = "macos", not(test)))]
mod ui_prefs {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;

    pub(crate) fn read_bool(key: &str) -> bool {
        unsafe {
            let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
            if defaults.is_null() {
                return false;
            }
            let ns_key = NSString::from_str(key);
            msg_send![defaults, boolForKey: &*ns_key]
        }
    }

    pub(crate) fn write_bool(key: &str, value: bool) {
        unsafe {
            let defaults: *mut AnyObject = msg_send![class!(NSUserDefaults), standardUserDefaults];
            if defaults.is_null() {
                return;
            }
            let ns_key = NSString::from_str(key);
            let _: () = msg_send![defaults, setBool: value, forKey: &*ns_key];
            let _: bool = msg_send![defaults, synchronize];
        }
    }
}

#[cfg(not(all(target_os = "macos", not(test))))]
mod ui_prefs {
    pub(crate) fn read_bool(_key: &str) -> bool {
        false
    }
    pub(crate) fn write_bool(_key: &str, _value: bool) {}
}

pub(crate) fn persist_sidebar_autohide(enabled: bool) {
    ui_prefs::write_bool(PREF_SIDEBAR_AUTOHIDE, enabled);
}

pub(crate) fn persist_sidebar_url_bar(enabled: bool) {
    ui_prefs::write_bool(PREF_SIDEBAR_URL_BAR, enabled);
}

pub(crate) fn favorites_hint_dismissed() -> bool {
    BROWSER.with(|b| b.borrow().favorites_hint_dismissed)
}

pub(crate) fn set_favorites_hint_dismissed(dismissed: bool) {
    BROWSER.with(|b| b.borrow_mut().favorites_hint_dismissed = dismissed);
    ui_prefs::write_bool(PREF_FAVORITES_HINT_DISMISSED, dismissed);
}

/// The top bar strip's height, in logical px.
///
/// One source of truth for every consumer: `FrameMetrics::top_bar_height`
/// (the overlay's window bar and the Peek card's bar), [`content_hole_rect`]
/// (the reported page placement's top), and [`PEEK_BAR_HEIGHT`].
pub(crate) const TOP_BAR_HEIGHT: f32 = 36.0;

/// The Peek card's bar height: the bare strip, NO frame gutter, exactly the
/// window strip's height; the card's top edge IS its nav bar. Every Peek-page
/// consumer subtracts exactly this from the card:
/// [`WindowState::peek_overlay_rect`] (the attached Peek page),
/// `frame::peek_presented_rect` (its presented rect) and the painted bar. A
/// drift here skews the Peek's page placement, presentation and paint together.
pub(crate) const PEEK_BAR_HEIGHT: f32 = TOP_BAR_HEIGHT;

/// The row under the Peek bar that holds the Peek page's find bar while one
/// is live ([`WindowState::peek_chrome_height`]): a find card's controls
/// (30px) with 5px above and below.
pub(crate) const PEEK_FIND_ROW_HEIGHT: f32 = 40.0;
pub(crate) const PEEK_NOTICE_HEIGHT: f32 = 108.0;

/// An address as the address field shows it: a page Tangent draws is a blank
/// tab to the engine.
pub(crate) fn shown_address(url: &str) -> String {
    match url.strip_prefix("about:blank#tangent-") {
        Some(page) => format!("tangent://{page}"),
        None => url.to_owned(),
    }
}

/// True when `url` is Tangent's own Secant-rendered Settings tab
/// (`tangent://settings` or `chrome://settings`, with no subpath or query).
/// Subpaths like `chrome://settings/privacy` and
/// `chrome://settings/?chromium=1` continue rendering Chromium's stock WebUI.
pub(crate) fn is_tangent_settings_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("chrome://settings")
        || trimmed.eq_ignore_ascii_case("chrome://settings/")
        || trimmed.eq_ignore_ascii_case("tangent://settings")
        || trimmed.eq_ignore_ascii_case("tangent://settings/")
        || trimmed.eq_ignore_ascii_case("about:blank#tangent-settings")
}

/// True when `url` is Tangent's live interactive Surface Gallery tab
/// (`tangent://surfaces`), previewing every owned prompt surface at once.
pub(crate) fn is_tangent_surfaces_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("tangent://surfaces")
        || trimmed.eq_ignore_ascii_case("tangent://surfaces/")
        || trimmed.eq_ignore_ascii_case("about:blank#tangent-surfaces")
}

/// True when `url` is Tangent's own Secant-rendered Extensions tab
/// (`tangent://extensions` or bare `chrome://extensions`, with no subpath or
/// query). Subpaths/queries like `chrome://extensions/?id=<id>` (Details) and
/// `chrome://extensions/shortcuts` continue rendering Chromium's stock WebUI.
pub(crate) fn is_tangent_extensions_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("chrome://extensions")
        || trimmed.eq_ignore_ascii_case("chrome://extensions/")
        || trimmed.eq_ignore_ascii_case("tangent://extensions")
        || trimmed.eq_ignore_ascii_case("tangent://extensions/")
        || trimmed.eq_ignore_ascii_case("about:blank#tangent-extensions")
}

/// True when `url` is Tangent's own Secant-rendered History tab
/// (`tangent://history` or bare `chrome://history`, with no subpath or query).
/// `chrome://history/syncedTabs` and the like continue rendering Chromium's
/// stock WebUI.
pub(crate) fn is_tangent_history_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("chrome://history")
        || trimmed.eq_ignore_ascii_case("chrome://history/")
        || trimmed.eq_ignore_ascii_case("tangent://history")
        || trimmed.eq_ignore_ascii_case("tangent://history/")
        || trimmed.eq_ignore_ascii_case("about:blank#tangent-history")
}

/// True when `url` is Tangent's own Secant-rendered UI Lab / Dev Inspector tab
/// (`tangent://dev`).
pub(crate) fn is_tangent_dev_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.eq_ignore_ascii_case("tangent://dev")
        || trimmed.eq_ignore_ascii_case("tangent://dev/")
        || trimmed.eq_ignore_ascii_case("about:blank#tangent-dev")
}

pub(crate) fn saved_data_for_url(url: &str) -> Option<crate::commands::SavedData> {
    use crate::commands::SavedData;
    match url {
        "tangent://passwords" => Some(SavedData::Passwords),
        "tangent://addresses" => Some(SavedData::Addresses),
        "tangent://payments" => Some(SavedData::Payments),
        _ => None,
    }
}

/// True when `url` is any Secant-rendered native Tangent tab page.
pub(crate) fn is_secant_native_page_url(url: &str) -> bool {
    is_tangent_settings_url(url)
        || saved_data_for_url(url).is_some()
        || is_tangent_surfaces_url(url)
        || is_tangent_extensions_url(url)
        || is_tangent_history_url(url)
        || is_tangent_dev_url(url)
}

/// The frame gutter around the island, in logical px. Shared with
/// `FrameMetrics::edge_padding` for the same one-source reason as
/// [`TOP_BAR_HEIGHT`]: [`island_edges`] (the underlay's plate, the reported
/// placement, the Peek card) and the WINDOW bar's box (`EDGE_PADDING +
/// TOP_BAR_HEIGHT`, gutter + strip; the Peek bar has no gutter).
pub(crate) const EDGE_PADDING: f32 = 8.0;

/// The island's corner, in logical px: the page's native corner the host
/// rounds, the Peek card's, and every floating panel's
/// (`RadiusScale::panel`), so nested rounded rectangles never disagree.
pub(crate) const ISLAND_RADIUS: f32 = 10.0;

/// How far each island edge moves in at full Peek recede, in logical px.
///
/// The chrome (the overlay's strip, the underlay's plate) INSETS by this value
/// at the live recede; the host applies the matching scale, uniform about the
/// card's centre, as a layer transform on the placed page, so the three
/// coincide at every tick.
pub(crate) const PEEK_RECEDE_INSET: f32 = 9.0;

/// The share of the island's width a Peek occupies.
const PEEK_WIDTH_FRACTION: f32 = 0.813;

/// The island's own float rect as `(left, top, right, bottom)` at a given
/// recede (0.0 flush, 1.0 fully receded).
///
/// Every consumer derives from this one function, and the recede splits by
/// consumer, by rule: the CHROME (the overlay's URL strip and the underlay's
/// island plate) follows the LIVE recede; the REPORTED placement
/// ([`content_hole_rect`]) is pinned at recede 0 (the host transforms the
/// placed page by the live value from the per-tick presentation report, so the
/// page and the chrome coincide without a geometry republish); and the Peek
/// card is pinned at recede 0 too (it spans the UNSHRUNK island,
/// [`WindowState::peek_card_rect`]). The strip the page vacates while receded
/// is simply the underlay's frame fill showing.
pub(crate) fn island_edges(
    window_width: f32,
    window_height: f32,
    sidebar_width: f32,
    recede: f32,
) -> (f32, f32, f32, f32) {
    let inset = PEEK_RECEDE_INSET * recede.clamp(0.0, 1.0);
    (
        sidebar_width + inset,
        EDGE_PADDING + inset,
        window_width - EDGE_PADDING - inset,
        window_height - EDGE_PADDING - inset,
    )
}

#[cfg(test)]
mod content_hole_rect_tests {
    use super::content_hole_rect;

    /// Whole numbers in, the same whole numbers out.
    #[test]
    fn integer_inputs_are_exact() {
        let (x, y, w, h) = content_hole_rect(1440.0, 900.0, 240.0);
        assert_eq!((x, y, w, h), (240, 44, 1192, 848));
    }

    #[test]
    fn frameless_mode_reclaims_top_bar_height() {
        let (x, y, w, h) = super::content_hole_rect_with_bar(1440.0, 900.0, 240.0, 0.0);
        assert_eq!((x, y, w, h), (240, 8, 1192, 884));
    }

    /// A fractional sidebar width must never leave the reported rect short
    /// of the frame's island edges: the page tucks under the overlay's strip
    /// and meets the underlay plate's edges flush, never a sub-pixel inside
    /// them (a seam of plate between page and frame). The rect may overhang
    /// outward; it must never undershoot.
    #[test]
    fn fractional_sidebar_never_undershoots_the_island() {
        let (w_win, h_win) = (1440.0_f32, 900.0_f32);
        for sidebar in [160.25, 220.5, 239.75, 300.9] {
            let (x, y, w, h) = content_hole_rect(w_win, h_win, sidebar);
            // Covers the island's left/top edges...
            assert!(
                x as f32 <= sidebar,
                "sidebar {sidebar}: x {x} uncovers left"
            );
            assert_eq!(y, 44);
            // ...and reaches (at least) the frame gutters on the right and
            // bottom: right gutter starts at W - 8, bottom strip at H - 8.
            assert!(
                (x + w) as f32 >= w_win - 8.0,
                "sidebar {sidebar}: right edge {} short of {}",
                x + w,
                w_win - 8.0
            );
            assert!((y + h) as f32 >= h_win - 8.0);
        }
    }

    /// Fractional window sizes (scaled displays) round outward too.
    #[test]
    fn fractional_window_rounds_outward() {
        let (x, y, w, h) = content_hole_rect(1439.5, 899.5, 240.0);
        assert!((x + w) as f32 >= 1439.5 - 8.0);
        assert!((y + h) as f32 >= 899.5 - 8.0);
        assert_eq!((x, y), (240, 44));
    }

    /// Degenerate (tiny window): never negative.
    #[test]
    fn tiny_window_clamps_to_empty() {
        let (_, _, w, h) = content_hole_rect(10.0, 10.0, 240.0);
        assert!(w >= 0);
        assert!(h >= 0);
    }

    /// The recede moves all four island edges inward by the same amount, and
    /// nothing at all at rest. The left edge counts: it is the seam against the
    /// sidebar.
    #[test]
    fn recede_insets_every_island_edge_and_rest_insets_none() {
        use super::{PEEK_RECEDE_INSET, island_edges};
        let flush = island_edges(1440.0, 900.0, 240.0, 0.0);
        assert_eq!(flush, (240.0, 8.0, 1432.0, 892.0));

        let receded = island_edges(1440.0, 900.0, 240.0, 1.0);
        assert_eq!(
            receded,
            (
                240.0 + PEEK_RECEDE_INSET,
                8.0 + PEEK_RECEDE_INSET,
                1432.0 - PEEK_RECEDE_INSET,
                892.0 - PEEK_RECEDE_INSET,
            )
        );

        // Partway is partway, on every edge — otherwise the animation would
        // slide one edge while another jumped at the end.
        let half = island_edges(1440.0, 900.0, 240.0, 0.5);
        assert_eq!(half.0 - flush.0, PEEK_RECEDE_INSET / 2.0);
        assert_eq!(half.1 - flush.1, PEEK_RECEDE_INSET / 2.0);
        assert_eq!(flush.2 - half.2, PEEK_RECEDE_INSET / 2.0);
        assert_eq!(flush.3 - half.3, PEEK_RECEDE_INSET / 2.0);
    }

    /// The reported placement is recede-INVARIANT by rule (the recede is a
    /// native transform of the placed page), and because a receding island only
    /// moves INWARD, the pinned flush rect contains the underlay's plate (the
    /// chrome at the live recede) at every recede: the transformed page never
    /// has to reach outside its placement.
    #[test]
    fn the_reported_placement_contains_the_plate_at_every_recede() {
        use super::{TOP_BAR_HEIGHT, island_edges};
        let (w_win, h_win) = (1440.0_f32, 900.0_f32);
        for sidebar in [160.25_f32, 220.5, 239.75, 300.9] {
            let (x, y, w, h) = content_hole_rect(w_win, h_win, sidebar);
            for recede in [0.0_f32, 0.1, 0.37, 0.5, 0.9, 1.0] {
                let (left, top, right, bottom) = island_edges(w_win, h_win, sidebar, recede);
                assert!(
                    x as f32 <= left,
                    "sidebar {sidebar} recede {recede}: x {x} uncovers left {left}"
                );
                assert!(
                    y as f32 <= top + TOP_BAR_HEIGHT,
                    "sidebar {sidebar} recede {recede}: y {y} uncovers the strip seam"
                );
                assert!(
                    (x + w) as f32 >= right,
                    "sidebar {sidebar} recede {recede}: right {} short of {right}",
                    x + w
                );
                assert!(
                    (y + h) as f32 >= bottom,
                    "sidebar {sidebar} recede {recede}: bottom {} short of {bottom}",
                    y + h
                );
            }
        }
    }

    /// A recede out of range cannot inflate the island past its gutters or
    /// invert it — the clock that writes it may overshoot (the open animation
    /// is a spring, and springs overshoot).
    #[test]
    fn out_of_range_recede_clamps_instead_of_inverting() {
        use super::{PEEK_RECEDE_INSET, island_edges};
        assert_eq!(
            island_edges(1440.0, 900.0, 240.0, -0.4),
            island_edges(1440.0, 900.0, 240.0, 0.0)
        );
        assert_eq!(
            island_edges(1440.0, 900.0, 240.0, 1.6),
            island_edges(1440.0, 900.0, 240.0, 1.0)
        );
        // And the clamp is the only thing holding that: an unclamped 1.6 would
        // push each edge half again as far as the design allows.
        let over = 1.6_f32 * PEEK_RECEDE_INSET;
        assert!(over > PEEK_RECEDE_INSET);
    }
}

/// The Today/Saved sectioning rule.
#[cfg(test)]
mod today_section_tests {
    use super::*;

    fn space() -> Uuid {
        Uuid::from_u128(0xA)
    }

    fn other_space() -> Uuid {
        Uuid::from_u128(0xB)
    }

    fn same_profile_space() -> Uuid {
        Uuid::from_u128(0xC)
    }

    fn third_space() -> Uuid {
        Uuid::from_u128(0xD)
    }

    fn profile_a() -> ProfileKey {
        ProfileKey::new("Profile A")
    }

    fn profile_b() -> ProfileKey {
        ProfileKey::new("Profile B")
    }

    fn profile_c() -> ProfileKey {
        ProfileKey::new("Profile C")
    }

    fn tab(id: u128, space_id: Uuid) -> Tab {
        tab_in_profile(id, space_id, profile_a())
    }

    fn tab_in_profile(id: u128, space_id: Uuid, profile: ProfileKey) -> Tab {
        Tab {
            key: TabKey::new(profile, Uuid::from_u128(id)),
            title: String::new(),
            url: String::new(),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            space_id,
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: Default::default(),
            url_bar_color: None,
            split_stacked: false,
            in_other_window: false,
        }
    }

    fn row_in_profile(
        id: u128,
        space_id: Uuid,
        tab_id: Option<u128>,
        is_favorite: bool,
        profile: ProfileKey,
    ) -> SavedTab {
        SavedTab {
            target: SavedTarget::new(profile.clone(), space_id, Uuid::from_u128(id)),
            title: String::new(),
            url: String::new(),
            favicon_png: None,
            tab_key: tab_id.map(|id| TabKey::new(profile, Uuid::from_u128(id))),
            is_favorite,
            favorite_index: 0,
            icon: String::new(),
            is_folder: false,
            depth: 0,
            has_peek: false,
            peek_is_loading: false,
            peek_favicon_png: None,
            split_layout: None,
            folder_open: false,
        }
    }

    fn row(id: u128, space_id: Uuid, tab_id: Option<u128>, is_favorite: bool) -> SavedTab {
        row_in_profile(id, space_id, tab_id, is_favorite, profile_a())
    }

    fn window(tabs: Vec<Tab>, saved: Vec<SavedTab>) -> WindowState {
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces = vec![
                Space {
                    host_bound: true,
                    id: space(),
                    name: "A".into(),
                    icon: String::new(),
                    profile_id: "Profile A".into(),
                    theme: SpaceTheme::default_dark(),
                },
                Space {
                    host_bound: true,
                    id: third_space(),
                    name: "C".into(),
                    icon: String::new(),
                    profile_id: "Profile C".into(),
                    theme: SpaceTheme::default_dark(),
                },
                Space {
                    host_bound: true,
                    id: other_space(),
                    name: "B".into(),
                    icon: String::new(),
                    profile_id: "Profile B".into(),
                    theme: SpaceTheme::default_dark(),
                },
                Space {
                    host_bound: true,
                    id: same_profile_space(),
                    name: "A2".into(),
                    icon: String::new(),
                    profile_id: "Profile A".into(),
                    theme: SpaceTheme::default_dark(),
                },
            ];
        });
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.tabs = tabs;
        state.saved_tabs = saved;
        state.active_space_id = Some(space());
        state
    }

    fn today_ids(state: &WindowState) -> Vec<Uuid> {
        today_ids_for(state, space())
    }

    fn today_ids_for(state: &WindowState, space_id: Uuid) -> Vec<Uuid> {
        state
            .today_tabs(space_id)
            .map(|tab| tab.key.uuid())
            .collect()
    }

    /// Rail order is A, C, B, A2 with A active: C's tab, then B's, and never
    /// the active space's own.
    #[test]
    fn the_command_bar_offers_the_other_spaces_tabs_in_rail_order() {
        let state = window(
            vec![
                tab(1, space()),
                tab(2, other_space()),
                tab(3, third_space()),
            ],
            Vec::new(),
        );
        let ids: Vec<Uuid> = state
            .other_spaces_tabs(5)
            .iter()
            .map(|tab| tab.key.uuid())
            .collect();
        assert_eq!(ids, vec![Uuid::from_u128(3), Uuid::from_u128(2)]);
        assert_eq!(state.other_spaces_tabs(1).len(), 1);
    }

    #[test]
    fn a_live_tab_with_no_durable_row_is_in_today() {
        let state = window(vec![tab(1, space())], Vec::new());
        assert_eq!(today_ids(&state), vec![Uuid::from_u128(1)]);
    }

    #[test]
    fn a_live_tab_bound_to_a_saved_row_renders_only_under_saved() {
        // The rule itself. A saved tab may be materially live -- that is what
        // makes its row read "loaded" -- but it occupies exactly one section.
        let state = window(vec![tab(1, space())], vec![row(9, space(), Some(1), false)]);
        assert!(today_ids(&state).is_empty());
        assert!(state.saved_is_loaded(&state.saved_tabs[0]));
    }

    #[test]
    fn visible_order_is_the_sidebars_never_the_hosts_raw_model_order() {
        // Cmd+N follows the displayed order, not the space host's raw
        // TabStripModel.
        //
        // Host model order here is 1, 2, 3, 4. Tab 1 is bound to a Saved row,
        // so it shows in the Saved section and not in Today; tab 2 is a plain
        // Today row; two unloaded favourites hold grid slots 0 and 1. Displayed
        // order is therefore SIX entries that share no ordinal with the model's
        // four.
        let pinned = tab(2, space());
        let bound_row = row(10, space(), Some(1), false);
        let mut first_favorite = row(11, space(), None, true);
        first_favorite.favorite_index = 0;
        let mut second_favorite = row(12, space(), None, true);
        second_favorite.favorite_index = 1;

        let mut state = window(
            vec![tab(1, space()), pinned, tab(3, space()), tab(4, space())],
            vec![bound_row, first_favorite, second_favorite],
        );

        let live = |id: u128| VisibleTab::Live(TabKey::new(profile_a(), Uuid::from_u128(id)));
        let saved = |id: u128| VisibleTab::Saved(SavedKey::new(profile_a(), Uuid::from_u128(id)));

        assert_eq!(
            state.visible_tabs(space()),
            vec![saved(11), saved(12), saved(10), live(2), live(3), live(4)],
            "grid tiles (favourite_index order), the Saved section, then Today"
        );

        // NO ordinal agrees with the raw model, so an implementation that
        // followed model order would fail every one of these.
        for (index, model_tab) in [1_u128, 2, 3, 4].into_iter().enumerate() {
            assert_ne!(
                state.visible_tab_at(space(), index as i32),
                Some(live(model_tab)),
                "visible index {index} must not resolve to the model's tab at {index}"
            );
        }

        // Cmd+9 is the LAST visible tab, not the ninth; past the end is a no-op.
        assert_eq!(state.visible_tab_at(space(), -1), Some(live(4)));
        assert_eq!(state.visible_tab_at(space(), 6), None);

        // The host forwards the ordinal and Rust answers with the event a click
        // on that entry sends. Nothing else resolves Cmd+N.
        state.active_space_id = Some(space());
        let wire = |index: i32| {
            state
                .visible_tab_selection(index)
                .and_then(|event| event.to_json())
        };
        assert_eq!(
            wire(0),
            crate::host_event::HostEvent::SavedTabActivated {
                target: SavedTarget::parse(profile_a(), space(), Uuid::from_u128(11)).unwrap(),
            }
            .to_json()
        );
        assert_eq!(
            wire(3),
            crate::host_event::HostEvent::TabSelected {
                target: TabKey::new(profile_a(), Uuid::from_u128(2)),
            }
            .to_json()
        );
        assert_eq!(wire(6), None);
        state.active_space_id = None;
        assert!(state.visible_tab_selection(0).is_none());
    }

    /// Ctrl+1..9 address the rail, which shows the host catalog's order. The
    /// fixture's catalog is A, C, B, A2, so a sort by name or by id would pick
    /// B for Ctrl+2.
    #[test]
    fn ctrl_digits_select_spaces_in_rail_order() {
        use crate::commands::Ordinal;
        let mut state = window(Vec::new(), Vec::new());
        state.active_space_id = Some(space());
        assert_eq!(state.space_at(Ordinal::Nth(0)), Some(space()));
        assert_eq!(state.space_at(Ordinal::Nth(1)), Some(third_space()));
        assert_eq!(state.space_at(Ordinal::Nth(2)), Some(other_space()));
        assert_eq!(state.space_at(Ordinal::Nth(3)), Some(same_profile_space()));
        // Ctrl+9 is the last space, wherever it is; past the end is nothing.
        assert_eq!(state.space_at(Ordinal::Last), Some(same_profile_space()));
        assert_eq!(state.space_at(Ordinal::Nth(4)), None);

        // A sealed window has no rail, so no keyboard path out of its space.
        state.seal = Seal::Sealed(state.presented_space(space()).unwrap());
        assert_eq!(state.space_at(Ordinal::Nth(0)), None);
        assert_eq!(state.space_at(Ordinal::Last), None);
    }

    /// Ctrl+Tab steps through the sidebar's order, not the host's
    /// TabStripModel's. Host order here is 2, 1, 3, 4. Tab 1 is bound to a
    /// Saved row, so the sidebar shows it ABOVE Today; favourite 11's instance
    /// (tab 5) lives in the favourites host, which the space's strip never
    /// contains; favourite 12 has no instance at all.
    #[test]
    fn ctrl_tab_steps_through_the_displayed_order_not_the_host_order() {
        let saved_bound = row(10, space(), Some(1), false);
        let mut loaded_favorite = row(11, space(), Some(5), true);
        loaded_favorite.favorite_index = 0;
        let mut unloaded_favorite = row(12, space(), None, true);
        unloaded_favorite.favorite_index = 1;
        let mut state = window(
            vec![
                tab(2, space()),
                tab(1, space()),
                tab(3, space()),
                tab(4, space()),
                tab(5, Uuid::nil()),
            ],
            vec![saved_bound, loaded_favorite, unloaded_favorite],
        );
        state.active_space_id = Some(space());

        let live = |id: u128| VisibleTab::Live(TabKey::new(profile_a(), Uuid::from_u128(id)));
        let saved = |id: u128| VisibleTab::Saved(SavedKey::new(profile_a(), Uuid::from_u128(id)));
        assert_eq!(
            state.tab_cycle(space()),
            vec![saved(11), saved(10), live(2), live(3), live(4)],
            "grid, Saved, Today; the unloaded favourite is not open"
        );

        let select = |id: u128| {
            crate::host_event::HostEvent::TabSelected {
                target: TabKey::new(profile_a(), Uuid::from_u128(id)),
            }
            .to_json()
        };
        let activate = |id: u128| {
            crate::host_event::HostEvent::SavedTabActivated {
                target: SavedTarget::parse(profile_a(), space(), Uuid::from_u128(id)).unwrap(),
            }
            .to_json()
        };
        let step = |state: &WindowState, forward: bool| {
            state
                .tab_cycle_selection(forward)
                .and_then(|event| event.to_json())
        };

        // Showing tab 1 (the Saved row): the host would step to tab 3.
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(1)));
        assert_eq!(step(&state, true), select(2));
        assert_eq!(step(&state, false), activate(11));

        // The ends wrap through the grid, which the host never contains.
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(4)));
        assert_eq!(step(&state, true), activate(11));
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(5)));
        assert_eq!(step(&state, false), select(4));

        // From Landing: forward starts at the first, back at the last.
        state.active_tab_id = None;
        assert_eq!(step(&state, true), activate(11));
        assert_eq!(step(&state, false), select(4));

        state.active_space_id = None;
        assert!(state.tab_cycle_selection(true).is_none());
    }

    /// Cmd+1..9 and Ctrl+Tab share one displayed order, the Saved section
    /// included. Ctrl+Tab only drops the entries that have no open page.
    #[test]
    fn cmd_digits_and_ctrl_tab_walk_one_displayed_order() {
        let saved_bound = row(10, space(), Some(1), false);
        let mut loaded_favorite = row(11, space(), Some(5), true);
        loaded_favorite.favorite_index = 0;
        let mut unloaded_favorite = row(12, space(), None, true);
        unloaded_favorite.favorite_index = 1;
        let mut state = window(
            vec![
                tab(2, space()),
                tab(1, space()),
                tab(3, space()),
                tab(4, space()),
                tab(5, Uuid::nil()),
            ],
            vec![saved_bound, loaded_favorite, unloaded_favorite],
        );
        state.active_space_id = Some(space());

        let live = |id: u128| VisibleTab::Live(TabKey::new(profile_a(), Uuid::from_u128(id)));
        let saved = |id: u128| VisibleTab::Saved(SavedKey::new(profile_a(), Uuid::from_u128(id)));
        let displayed = vec![saved(11), saved(12), saved(10), live(2), live(3), live(4)];
        assert_eq!(state.visible_tabs(space()), displayed, "grid, Saved, Today");
        assert_eq!(
            state.tab_cycle(space()),
            vec![saved(11), saved(10), live(2), live(3), live(4)],
            "the same order without the favourite that has no open page"
        );
        // Cmd+3 is the Saved row the sidebar shows third.
        assert_eq!(state.visible_tab_at(space(), 2), Some(saved(10)));
    }

    #[test]
    fn ctrl_tab_with_one_open_tab_does_nothing() {
        let mut state = window(vec![tab(1, space())], Vec::new());
        state.active_space_id = Some(space());
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(1)));
        assert!(state.tab_cycle_selection(true).is_none());
        assert!(state.tab_cycle_selection(false).is_none());
    }

    /// The first entry of an empty ring ended the window's chrome.
    #[test]
    fn ctrl_tab_without_a_tab_does_nothing() {
        let mut state = window(Vec::new(), Vec::new());
        state.active_space_id = Some(space());
        assert!(state.tab_cycle_selection(true).is_none());
        assert!(state.tab_cycle_selection(false).is_none());
    }

    #[test]
    fn removing_the_row_returns_the_tab_to_today_with_no_second_push() {
        // Removing a saved row brings the tab it bound back to Today: Today is
        // derived from the same two lists, so there is no push to forget.
        let mut state = window(vec![tab(1, space())], vec![row(9, space(), Some(1), false)]);
        assert!(today_ids(&state).is_empty());
        state.saved_tabs.clear();
        assert_eq!(today_ids(&state), vec![Uuid::from_u128(1)]);
    }

    #[test]
    fn un_favouriting_alone_never_reaches_today() {
        // Un-favouriting only moves the row out of the Favorites folder into
        // the space's, so the row survives, and a surviving row means Saved. A
        // drop in Today must REMOVE the row.
        let mut state = window(vec![tab(1, space())], vec![row(9, space(), Some(1), true)]);
        state.saved_tabs[0].is_favorite = false;
        assert!(
            today_ids(&state).is_empty(),
            "clearing is_favorite must not be mistaken for reaching Today"
        );
    }

    #[test]
    fn a_favourites_host_instance_is_live_without_joining_any_space() {
        // Favourite instances live in the profile favourites host and are
        // pushed with the NIL space id, so they count as live for a row's
        // loaded state while belonging to no space's Today list.
        let state = window(
            vec![tab(1, Uuid::nil())],
            vec![row(9, space(), Some(1), true)],
        );
        assert!(today_ids(&state).is_empty());
        assert!(state.saved_is_loaded(&state.saved_tabs[0]));
    }

    #[test]
    fn an_unbound_row_is_never_loaded_or_active() {
        let mut state = window(vec![tab(1, space())], vec![row(9, space(), None, false)]);
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(1)));
        assert!(!state.saved_is_loaded(&state.saved_tabs[0]));
        assert!(!state.saved_is_active(&state.saved_tabs[0]));
    }

    /// With nothing displayed, no unbound row or tile is the active one.
    #[test]
    fn an_unbound_row_is_not_active_in_a_window_displaying_nothing() {
        let state = window(
            vec![],
            vec![row(9, space(), None, true), row(8, space(), None, false)],
        );
        assert!(state.active_tab_id.is_none());
        assert!(!state.saved_is_active(&state.saved_tabs[0]));
        assert!(!state.saved_is_active(&state.saved_tabs[1]));
    }

    #[test]
    fn active_follows_this_windows_displayed_tab_not_the_hosts() {
        // Per-window by construction: two windows on one space display
        // different tabs, and each derives its own highlight from its own
        // `active_tab_id`. The host pushes no per-row active bit at all.
        let mut state = window(
            vec![tab(1, space()), tab(2, space())],
            vec![
                row(9, space(), Some(1), false),
                row(8, space(), Some(2), false),
            ],
        );
        state.active_tab_id = Some(TabKey::new(profile_a(), Uuid::from_u128(2)));
        assert!(!state.saved_is_active(&state.saved_tabs[0]));
        assert!(state.saved_is_active(&state.saved_tabs[1]));
    }

    #[test]
    fn a_loaded_rows_icon_comes_from_its_live_instance() {
        // A tab favourited while still loading gets its icon. The row's own
        // bytes come from a URL-keyed lookup with no live contents, so a page
        // that had committed no icon yet contributed nothing; the icon that
        // lands moments later lands on the WebContents.
        let mut state = window(vec![tab(1, space())], vec![row(9, space(), Some(1), true)]);
        assert_eq!(state.saved_favicon(&state.saved_tabs[0]), None);

        let icon = Arc::new(crate::ui_types::PngImage::from_bytes(vec![1u8, 2, 3]));
        state.tabs[0].favicon_png = Some(icon.clone());
        assert_eq!(state.saved_favicon(&state.saved_tabs[0]), Some(icon));
    }

    #[test]
    fn an_unloaded_rows_icon_falls_back_to_its_cached_bytes() {
        // The row's bytes are the fallback for rows with NO live instance,
        // not a second source of truth for rows that have one.
        let cached = Arc::new(crate::ui_types::PngImage::from_bytes(vec![9u8]));
        let live = Arc::new(crate::ui_types::PngImage::from_bytes(vec![7u8]));
        let mut state = window(Vec::new(), vec![row(9, space(), Some(1), false)]);
        state.saved_tabs[0].favicon_png = Some(cached.clone());
        assert_eq!(state.saved_favicon(&state.saved_tabs[0]), Some(cached));

        let mut tab_one = tab(1, space());
        tab_one.favicon_png = Some(live.clone());
        state.tabs.push(tab_one);
        assert_eq!(state.saved_favicon(&state.saved_tabs[0]), Some(live));
    }

    #[test]
    fn a_row_in_another_space_still_holds_its_tab_out_of_this_today() {
        // Binding is by TAB identity, not by space. A row that moved to
        // another space's folder while its instance stayed put must not let
        // the tab reappear in two sections at once.
        let other = same_profile_space();
        let state = window(vec![tab(1, space())], vec![row(9, other, Some(1), false)]);
        assert!(today_ids(&state).is_empty());
    }

    #[test]
    fn equal_uuid_in_another_profile_does_not_change_today_membership() {
        let id = Uuid::from_u128(1);
        let domains = [
            (space(), profile_a()),
            (other_space(), profile_b()),
            (third_space(), profile_c()),
        ];
        for (live_space, live_profile) in &domains {
            for (row_space, row_profile) in &domains {
                let state = window(
                    vec![tab_in_profile(1, *live_space, live_profile.clone())],
                    vec![row_in_profile(
                        9,
                        *row_space,
                        Some(1),
                        false,
                        row_profile.clone(),
                    )],
                );
                let expected = if live_profile == row_profile {
                    Vec::new()
                } else {
                    vec![id]
                };
                assert_eq!(
                    today_ids_for(&state, *live_space),
                    expected,
                    "live={live_profile:?} row={row_profile:?}",
                );
            }
        }
    }

    #[test]
    fn equal_uuid_in_another_profile_does_not_make_saved_row_loaded() {
        let profiles = [profile_a(), profile_b(), profile_c()];
        for row_profile in &profiles {
            for live_profile in &profiles {
                let state = window(
                    vec![tab_in_profile(1, Uuid::nil(), live_profile.clone())],
                    vec![row_in_profile(
                        9,
                        space(),
                        Some(1),
                        false,
                        row_profile.clone(),
                    )],
                );
                assert_eq!(
                    state.saved_is_loaded(&state.saved_tabs[0]),
                    row_profile == live_profile,
                    "row={row_profile:?} live={live_profile:?}",
                );
            }
        }
    }

    #[test]
    fn equal_uuid_in_another_profile_cannot_supply_saved_favicon() {
        let profiles = [profile_a(), profile_b(), profile_c()];
        for (row_ix, row_profile) in profiles.iter().enumerate() {
            for (live_ix, live_profile) in profiles.iter().enumerate() {
                let cached = Arc::new(crate::ui_types::PngImage::from_bytes(vec![
                    0xA0 + row_ix as u8,
                ]));
                let live = Arc::new(crate::ui_types::PngImage::from_bytes(vec![
                    0xB0 + live_ix as u8,
                ]));
                let mut live_tab = tab_in_profile(1, Uuid::nil(), live_profile.clone());
                live_tab.favicon_png = Some(live.clone());
                let mut state = window(
                    vec![live_tab],
                    vec![row_in_profile(
                        9,
                        space(),
                        Some(1),
                        false,
                        row_profile.clone(),
                    )],
                );
                state.saved_tabs[0].favicon_png = Some(cached.clone());
                assert_eq!(
                    state.saved_favicon(&state.saved_tabs[0]),
                    Some(if row_profile == live_profile {
                        live
                    } else {
                        cached
                    }),
                    "row={row_profile:?} live={live_profile:?}",
                );
            }
        }
    }

    #[test]
    fn equal_uuid_active_in_another_profile_does_not_activate_saved_row() {
        let profiles = [profile_a(), profile_b(), profile_c()];
        for row_profile in &profiles {
            for active_profile in &profiles {
                let mut state = window(
                    Vec::new(),
                    vec![row_in_profile(
                        9,
                        space(),
                        Some(1),
                        false,
                        row_profile.clone(),
                    )],
                );
                state.active_tab_id = Some(TabKey::new(active_profile.clone(), Uuid::from_u128(1)));
                assert_eq!(
                    state.saved_is_active(&state.saved_tabs[0]),
                    row_profile == active_profile,
                    "row={row_profile:?} active={active_profile:?}",
                );
            }
        }
    }

    #[test]
    fn equal_uuid_favorites_host_instances_remain_profile_scoped() {
        let domains = [
            (
                space(),
                profile_a(),
                Arc::new(crate::ui_types::PngImage::from_bytes(vec![0xA])),
            ),
            (
                other_space(),
                profile_b(),
                Arc::new(crate::ui_types::PngImage::from_bytes(vec![0xB])),
            ),
            (
                third_space(),
                profile_c(),
                Arc::new(crate::ui_types::PngImage::from_bytes(vec![0xC])),
            ),
        ];
        let tabs = domains
            .iter()
            .rev()
            .map(|(_, profile, icon)| {
                let mut tab = tab_in_profile(1, Uuid::nil(), profile.clone());
                tab.favicon_png = Some(icon.clone());
                tab
            })
            .collect();
        let rows = domains
            .iter()
            .enumerate()
            .map(|(ix, (space_id, profile, _))| {
                row_in_profile(9 + ix as u128, *space_id, Some(1), true, profile.clone())
            })
            .collect();
        let state = window(tabs, rows);
        for (row, (_, _, icon)) in state.saved_tabs.iter().zip(domains.iter()) {
            assert_eq!(state.saved_favicon(row), Some(icon.clone()));
        }
    }

    #[test]
    fn saved_binding_does_not_join_a_different_space_projection_revision() {
        let mut state = window(
            vec![
                tab_in_profile(1, space(), profile_a()),
                tab_in_profile(1, other_space(), profile_b()),
            ],
            vec![row_in_profile(9, space(), Some(1), false, profile_a())],
        );
        BROWSER.with(|browser| {
            browser
                .borrow_mut()
                .spaces
                .iter_mut()
                .find(|candidate| candidate.id == space())
                .unwrap()
                .profile_id = "Profile B".into();
        });
        assert!(state.saved_is_loaded(&state.saved_tabs[0]));
        state.tabs.remove(0);
        assert!(!state.saved_is_loaded(&state.saved_tabs[0]));
    }

    #[test]
    fn equal_saved_folder_uuids_do_not_share_collapse_state_across_profiles() {
        let mut folder_a = row_in_profile(9, space(), None, false, profile_a());
        folder_a.is_folder = true;
        let mut folder_b = row_in_profile(9, other_space(), None, false, profile_b());
        folder_b.is_folder = true;
        folder_b.folder_open = true;
        let state = window(Vec::new(), vec![folder_a, folder_b]);
        assert!(state.visible_saved_rows(space())[0].collapsed);
        assert!(!state.visible_saved_rows(other_space())[0].collapsed);
    }

    #[test]
    fn a_folders_contents_are_the_deeper_rows_after_it_in_its_own_space() {
        let mut outer = row_in_profile(1, space(), None, false, profile_a());
        outer.is_folder = true;
        outer.title = "Outer".into();
        let mut inner = row_in_profile(2, space(), None, false, profile_a());
        inner.is_folder = true;
        inner.depth = 1;
        let mut leaf = row_in_profile(3, space(), None, false, profile_a());
        leaf.depth = 2;
        let sibling = row_in_profile(4, space(), None, false, profile_a());
        let mut elsewhere = row_in_profile(5, other_space(), None, false, profile_a());
        elsewhere.depth = 1;
        let state = window(Vec::new(), vec![outer, inner, leaf, sibling, elsewhere]);

        let target =
            |id: u128, space_id| SavedTarget::new(profile_a(), space_id, Uuid::from_u128(id));
        assert_eq!(
            state.saved_folder_contents(&target(1, space())),
            Some(("Outer".into(), 2))
        );
        assert_eq!(
            state
                .saved_folder_contents(&target(2, space()))
                .map(|c| c.1),
            Some(1)
        );
        // Not a folder, not this space, not this profile: nothing to confirm.
        assert_eq!(state.saved_folder_contents(&target(3, space())), None);
        assert_eq!(state.saved_folder_contents(&target(1, other_space())), None);
        assert_eq!(
            state.saved_folder_contents(&SavedTarget::new(
                profile_b(),
                space(),
                Uuid::from_u128(1)
            )),
            None
        );
    }
}

/// The incognito seal, tested at its ingress rather than at its renders.
///
/// A sealed window's privacy boundary is not "nothing renders another profile's
/// tabs" (the sidebar filters by space, so that holds anyway). It is "another
/// profile's titles, URLs and favicon BYTES never enter this window's memory at
/// all". That is a property of what the setter accepts, so that is where it is
/// pinned.
#[cfg(test)]
mod incognito_seal_tests {
    use super::*;

    fn tab(id: u128, space_id: Uuid) -> Tab {
        Tab {
            key: TabKey::new(ProfileKey::new("sealed-profile"), Uuid::from_u128(id)),
            title: "secret".into(),
            url: "https://private.example/".into(),
            favicon_png: Some(Arc::new(crate::ui_types::PngImage::from_bytes(vec![
                1, 2, 3,
            ]))),
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 0,
            space_id,
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: Default::default(),
            url_bar_color: None,
            split_stacked: false,
            in_other_window: false,
        }
    }

    fn sealed_window() -> WindowState {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.install_incognito_seal(Uuid::from_u128(0xACE));
        state
    }

    /// A window as `frame::create_window` builds it for an Incognito profile.
    fn window_created_sealed() -> WindowState {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.prepare_incognito_boundary();
        state
    }

    #[test]
    fn a_window_created_open_refuses_a_seal() {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        assert!(!state.seal_to_space(Uuid::from_u128(0xACE)));
        assert!(matches!(state.seal, Seal::Open));
    }

    #[test]
    fn a_seal_is_one_way_and_fixed_to_its_space() {
        let mut state = window_created_sealed();
        // Before its space commits, the window already refuses durable rows.
        assert!(matches!(state.seal, Seal::Refusing));

        assert!(state.seal_to_space(Uuid::from_u128(0xACE)));
        state.tabs = vec![tab(1, Uuid::from_u128(0xACE))];
        // The host repeats the seal on every sync; that must not clear the
        // window's own tabs.
        assert!(state.seal_to_space(Uuid::from_u128(0xACE)));
        assert_eq!(state.tabs.len(), 1);
        // The sealed space is fixed for the window's lifetime.
        assert!(!state.seal_to_space(Uuid::from_u128(0xB0B)));
        assert_eq!(
            state.seal.space().map(|space| space.id),
            Some(Uuid::from_u128(0xACE))
        );
        assert!(state.seal.refuses_durable());
    }

    #[test]
    fn sealing_discards_live_tabs_already_pushed() {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.tabs = vec![tab(1, Uuid::from_u128(0xA))];
        state.install_incognito_seal(Uuid::from_u128(0xACE));
        assert!(
            state.tabs.is_empty(),
            "a push that landed before the seal must not survive it"
        );
    }

    #[test]
    fn a_sealed_window_accepts_only_its_own_spaces_tabs() {
        let state = sealed_window();
        let kept = state.sealed_tabs_only(vec![
            tab(1, Uuid::from_u128(0xACE)),
            tab(2, Uuid::from_u128(0xA)),
        ]);
        assert_eq!(kept.len(), 1, "a foreign profile's tab must be refused");
        assert_eq!(kept[0].key.uuid(), Uuid::from_u128(1));
    }

    #[test]
    fn an_unsealed_window_keeps_every_space_it_is_given() {
        // The filter is the SEAL's, not a general one: ordinary windows render
        // the swipe's cross-space neighbour columns from these very rows.
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        state.active_space_id = Some(Uuid::from_u128(0xA));
        let kept = state.sealed_tabs_only(vec![
            tab(1, Uuid::from_u128(0xA)),
            tab(2, Uuid::from_u128(0xB)),
        ]);
        assert_eq!(kept.len(), 2);
    }
}

#[cfg(test)]
pub(crate) mod peek_geometry_tests {
    use super::*;

    thread_local! {
        static REPORTS: RefCell<Vec<ViewportRect>> =
            const { RefCell::new(Vec::new()) };
    }

    extern "C" fn capture(
        _user_data: *mut c_void,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        radius: i32,
    ) {
        REPORTS.with(|reports| {
            reports.borrow_mut().push((x, y, width, height, radius));
        });
    }

    extern "C" fn capture_page(_user_data: *mut c_void, layout: *const crate::PageLayoutInfo) {
        // SAFETY: the reporter passes a pointer to a live local for the call.
        let layout = unsafe { &*layout };
        REPORTS.with(|reports| {
            reports.borrow_mut().push((
                layout.island_x,
                layout.island_y,
                layout.island_w,
                layout.island_h,
                layout.corner_radius,
            ));
        });
    }

    #[test]
    fn absent_peek_still_reports_viewport_geometry() {
        REPORTS.with(|reports| reports.borrow_mut().clear());
        let state = Rc::new(RefCell::new(WindowState::new(
            900.0,
            700.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        {
            let mut state = state.borrow_mut();
            assert!(state.peek.is_none());
            state.peek_bounds_callback = Some(capture);
        }

        WindowState::report_peek_bounds(&state);

        // The FLUSH island of a 900x700 window with the default sidebar is
        // (200, 8)-(892, 692); 81.3% of its 692px width is 563, centred at
        // 265. The card spans that island top-to-bottom, and what is REPORTED
        //      is the page rect below the card's own bar ([`PEEK_BAR_HEIGHT`] =
        //      the bare 36px strip, no gutter): top 8 + 36 = 44, height 684 -
        //      36 = 648.
        REPORTS.with(|reports| {
            assert_eq!(*reports.borrow(), vec![(265, 44, 563, 648, 10)]);
        });
    }

    /// A find surface on the attached Peek's page.
    pub(crate) fn peek_find_surface() -> crate::surfaces::Surface {
        crate::surfaces::Surface {
            id: crate::surfaces::SurfaceId(7),
            pane: crate::surfaces::Pane::Peek,
            facts: crate::surfaces::SurfaceFacts::Find(crate::surfaces::Find {
                text: String::new(),
                text_serial: 0,
                focus_serial: 1,
                result: None,
                final_update: false,
            }),
        }
    }

    /// The Peek page is a native layer above everything the chrome paints, so
    /// the Peek's find bar is a row of the card's own chrome under its bar, and
    /// the page starts below it. A find on a pane of the window behind the Peek
    /// moves nothing.
    #[test]
    fn a_peek_find_bar_is_card_chrome_the_page_starts_below() {
        let mut state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        let (_, card_y, _, card_h, _) = state.peek_card_rect();
        let (_, bare_y, _, bare_h, _) = state.peek_overlay_rect();

        let mut window_find = peek_find_surface();
        window_find.pane = crate::surfaces::Pane::Leading;
        state.surfaces = vec![window_find];
        assert_eq!(state.peek_overlay_rect().1, bare_y);
        assert!(state.peek_find().is_none());

        state.surfaces = vec![peek_find_surface()];
        let (_, page_y, _, page_h, _) = state.peek_overlay_rect();
        assert_eq!(
            page_y - card_y,
            (PEEK_BAR_HEIGHT + PEEK_FIND_ROW_HEIGHT) as i32
        );
        assert_eq!(page_y + page_h, card_y + card_h);
        assert_eq!(bare_h - page_h, PEEK_FIND_ROW_HEIGHT as i32);
        assert_eq!(
            state.peek_find().map(|(id, _)| id),
            Some(crate::surfaces::SurfaceId(7))
        );
    }

    #[test]
    fn the_reported_page_starts_below_the_chrome_the_card_paints() {
        let state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        let (card_x, card_y, card_w, card_h, card_r) = state.peek_card_rect();
        let (page_x, page_y, page_w, page_h, page_r) = state.peek_overlay_rect();

        assert_eq!((page_x, page_w, page_r), (card_x, card_w, card_r));
        assert_eq!(page_y - card_y, PEEK_BAR_HEIGHT as i32);
        assert_eq!(page_y + page_h, card_y + card_h);
        assert!(page_h < card_h);

        // And the dismiss hit test follows the CARD, not the page: a click on
        // the Peek's chrome strip is a click on the Peek.
        assert!(state.point_is_inside_peek_overlay(card_x as f32 + 1.0, card_y as f32 + 1.0));
    }

    /// The card spans the FLUSH (unshrunk) island, its top on the frame's top
    /// gutter and its bottom on the bottom gutter: the ORIGINAL window shrinks
    /// so the Peek can stand at the original height. The receded strip and the
    /// receded gutter both pass under the card; the Peek page is a native layer
    /// above the overlay, so nothing of them shows inside the card. The frame's
    /// own gutter (0..flush top) stays clear of the card: the loading pill
    /// lives there, fixed.
    #[test]
    fn the_card_spans_the_flush_island() {
        let state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        let (_, flush_top, _, flush_bottom) =
            island_edges(900.0, 700.0, state.effective_sidebar_width().into(), 0.0);
        let (_, receded_top, _, _) =
            island_edges(900.0, 700.0, state.effective_sidebar_width().into(), 1.0);
        let (_, card_y, _, card_h, _) = state.peek_card_rect();
        let (_, page_y, _, _, _) = state.peek_overlay_rect();

        assert_eq!(card_y as f32, flush_top);
        assert_eq!((card_y + card_h) as f32, flush_bottom);
        assert_eq!(page_y as f32, flush_top + TOP_BAR_HEIGHT);
        // The card stands ABOVE the receded strip's top: the window visibly
        // shrank under it (and the card's top never enters the frame gutter,
        // where the loading pill is).
        assert!((card_y as f32) < receded_top);
        assert!((card_y as f32) >= EDGE_PADDING);
    }

    /// Neither reported rect follows the recede, animated or snapped. The
    /// placement is the flush island and the Peek rect is pinned to the
    /// unshrunk island: the host transforms the placed page by the live value
    /// from the presentation report, so threading the recede through either
    /// report would resize a live `WebContents` view.
    #[test]
    fn neither_reported_rect_follows_the_in_flight_recede() {
        REPORTS.with(|reports| reports.borrow_mut().clear());
        let state = Rc::new(RefCell::new(WindowState::new(
            900.0,
            700.0,
            std::ptr::null_mut(),
            None,
            Some(capture_page),
        )));
        let settled = state.borrow().peek_overlay_rect();

        for recede in [0.0_f32, 0.25, 0.5, 1.0] {
            state.borrow_mut().peek_recede = recede;
            assert_eq!(
                state.borrow().peek_overlay_rect(),
                settled,
                "recede {recede} moved the settled Peek rect"
            );
            WindowState::report_page_layout(&state);
        }
        REPORTS.with(|reports| {
            let reports = reports.borrow();
            assert_eq!(reports.len(), 4);
            assert!(
                reports.iter().all(|report| report == &reports[0]),
                "the reported content placement moved with the recede: {reports:?}"
            );
        });

        // The recede proved inert for the REPORTS is NOT inert for the chrome
        // (the underlay plate, the overlay strip), so a recede that silently
        // stopped being read anywhere would not pass here.
        assert_ne!(
            island_edges(900.0, 700.0, 200.0, 1.0),
            island_edges(900.0, 700.0, 200.0, 0.0)
        );
    }

    // Clicking an inert area outside a Peek explicitly dismisses it; a click on
    // the Peek's own surface never does.
    #[test]
    fn only_points_outside_the_overlay_are_dismiss_clicks() {
        let state = WindowState::new(900.0, 700.0, std::ptr::null_mut(), None, None);
        // The CARD, not the reported page rect: the Peek's chrome strip is
        // part of the Peek, so a click there is not an outside click.
        let (left, top, width, height, _) = state.peek_card_rect();

        assert!(state.point_is_inside_peek_overlay(left as f32, top as f32));
        assert!(
            state
                .point_is_inside_peek_overlay((left + width / 2) as f32, (top + height / 2) as f32)
        );
        // Half-open on the far edges: the last inside pixel, then the first
        // outside one.
        assert!(
            state
                .point_is_inside_peek_overlay((left + width - 1) as f32, (top + height - 1) as f32)
        );
        assert!(!state.point_is_inside_peek_overlay((left + width) as f32, (top + height) as f32));
        assert!(!state.point_is_inside_peek_overlay((left - 1) as f32, top as f32));
        assert!(!state.point_is_inside_peek_overlay(left as f32, (top - 1) as f32));
        assert!(!state.point_is_inside_peek_overlay(0.0, 0.0));
    }
}

#[cfg(test)]
mod profile_deletion_refused_tests {
    use super::*;

    fn refused(reason: ProfileDeletionRefusal) -> ProfileDeletionRefused {
        ProfileDeletionRefused {
            profile_key: "Profile 2".into(),
            reason,
            generation: 1,
        }
    }

    #[test]
    fn the_notice_names_the_profile_that_survived() {
        let profiles = [ProfileOption {
            key: "Profile 2".into(),
            name: "Work".into(),
        }];
        assert_eq!(
            profile_deletion_refused_message(
                &refused(ProfileDeletionRefusal::SpaceCouldNotMove),
                &profiles
            ),
            "Didn’t delete “Work”: one of its spaces couldn’t move"
        );
        assert_eq!(
            profile_deletion_refused_message(
                &refused(ProfileDeletionRefusal::NoProfileForSpaces),
                &profiles
            ),
            "Didn’t delete “Work”: no other profile could take its spaces"
        );
        assert_eq!(
            profile_deletion_refused_message(
                &refused(ProfileDeletionRefusal::SpaceCouldNotMove),
                &[]
            ),
            "Didn’t delete the profile: one of its spaces couldn’t move"
        );
    }

    #[test]
    fn an_unknown_reason_is_not_a_refusal() {
        assert_eq!(
            ProfileDeletionRefusal::from_wire(1),
            Some(ProfileDeletionRefusal::NoProfileForSpaces)
        );
        assert_eq!(
            ProfileDeletionRefusal::from_wire(2),
            Some(ProfileDeletionRefusal::SpaceCouldNotMove)
        );
        assert_eq!(ProfileDeletionRefusal::from_wire(0), None);
        assert_eq!(
            ProfileDeletionRefusal::from_wire(3),
            Some(ProfileDeletionRefusal::WindowCouldNotMove)
        );
        assert_eq!(
            ProfileDeletionRefusal::from_wire(4),
            Some(ProfileDeletionRefusal::DeletionInProgress)
        );
        assert_eq!(ProfileDeletionRefusal::from_wire(5), None);
    }
}

#[cfg(test)]
mod space_theme_preview_tests {
    use super::*;
    use crate::theme::PRESETS;

    fn catalog_space(id: u128, theme: SpaceTheme) -> Space {
        Space {
            host_bound: true,
            id: Uuid::from_u128(id),
            name: format!("space {id}"),
            icon: String::new(),
            profile_id: "Default".into(),
            theme,
        }
    }

    fn theme_of(state: &WindowState, id: u128) -> SpaceTheme {
        state.presented_space(Uuid::from_u128(id)).unwrap().theme
    }

    /// An edit in the picker is one window's preview, never written into the
    /// global catalog, and settled only by the host's push.
    #[test]
    fn a_preview_is_this_windows_alone_until_the_host_commits_it() {
        let committed = PRESETS[0].space_theme();
        let edited = PRESETS[1].space_theme();
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces = vec![catalog_space(1, committed.clone())]
        });
        let mut editing = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
        let other = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
        editing.space_theme_preview = Some(SpaceThemePreview {
            space_id: Uuid::from_u128(1),
            theme: edited.clone(),
        });

        assert_eq!(theme_of(&editing, 1), edited);
        assert_eq!(theme_of(&other, 1), committed);
        assert!(BROWSER.with(|browser| browser.borrow().spaces[0].theme == committed));

        // A push that disagrees (an unrelated change, or a rejection) leaves
        // the open picker's edit on screen.
        editing.settle_space_theme_preview(&[catalog_space(1, committed.clone())]);
        assert_eq!(theme_of(&editing, 1), edited);

        // The committed push settles it.
        editing.settle_space_theme_preview(&[catalog_space(1, edited.clone())]);
        assert!(editing.space_theme_preview.is_none());

        // A preview of a space the host removed is dropped.
        editing.space_theme_preview = Some(SpaceThemePreview {
            space_id: Uuid::from_u128(1),
            theme: edited,
        });
        editing.settle_space_theme_preview(&[]);
        assert!(editing.space_theme_preview.is_none());
        BROWSER.with(|browser| browser.borrow_mut().spaces.clear());
    }

    /// A translucency-only edit is not committed by a push that differs only
    /// in translucency (`approx_eq` ignores it).
    #[test]
    fn a_translucency_edit_is_not_settled_by_the_old_translucency() {
        let committed = PRESETS[0].space_theme();
        let mut edited = committed.clone();
        edited.translucency = (committed.translucency + 0.5).min(1.0);
        if (edited.translucency - committed.translucency).abs() < 0.1 {
            edited.translucency = (committed.translucency - 0.5).max(0.0);
        }
        let mut editing = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
        editing.space_theme_preview = Some(SpaceThemePreview {
            space_id: Uuid::from_u128(1),
            theme: edited,
        });
        editing.settle_space_theme_preview(&[catalog_space(1, committed)]);
        assert!(editing.space_theme_preview.is_some());
    }
}

#[cfg(test)]
mod query_generation_tests {
    use super::*;

    /// Results carry their query's generation, so the rows of an earlier query
    /// are never shown, or selectable, after the input changed.
    #[test]
    fn a_new_query_drops_the_old_rows_and_names_the_generation_to_accept() {
        let mut state = WindowState::new(800.0, 600.0, std::ptr::null_mut(), None, None);
        let first = state.next_palette_query();
        state.palette_suggestions.push(PaletteSuggestion {
            title: "stale".into(),
            url: "https://stale.example".into(),
            kind: PaletteSuggestionKind::from_u8(0),
        });
        let second = state.next_palette_query();
        assert!(state.palette_suggestions.is_empty());
        assert_ne!(first, second);
        assert_eq!(state.palette_query_generation, second);

        let h1 = state.next_history_query();
        let h2 = state.next_history_query();
        assert_ne!(h1, h2);
        assert_eq!(state.history_query_generation, h2);
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;

    /// The rename and the icon picker share one slot: opening either closes the
    /// other, so two editors never claim keys at once.
    #[test]
    fn a_window_has_one_editor_at_a_time() {
        let mut state = WindowState::new(0.0, 0.0, std::ptr::null_mut(), None, None);
        let space = Uuid::from_u128(7);
        state.open_icon_picker(IconPickerTarget::Space(space));
        state.begin_rename(Rename {
            target: RenameTarget::Space(space),
            seed: "Work".into(),
        });
        assert!(state.icon_picker_target().is_none());
        assert!(state.rename().is_some_and(|rename| rename.is_space(space)));

        // Closing the picker cannot close a rename it does not hold.
        assert_eq!(state.take_icon_picker(), None);
        assert!(state.rename().is_some());
        assert!(state.take_rename().is_some());
        assert!(state.editor.is_none());
    }
}

#[cfg(test)]
mod divider_drag_tests {
    use super::*;
    use crate::devtools_dock::{DevToolsDock, DividerDrag, DockCause, PaneFacts};

    fn dragging() -> Rc<RefCell<WindowState>> {
        let state = Rc::new(RefCell::new(WindowState::new(
            1440.0,
            900.0,
            std::ptr::null_mut(),
            None,
            None,
        )));
        let mut window = state.borrow_mut();
        window.page_panes = PaneFacts {
            split_ratio: None,
            pane_count: 1,
            devtools: [true, false, false, false],
            stacked: false,
        };
        let layout = window.page_layout()[0];
        window.divider_drag = Some(DividerDrag {
            pane: 0,
            side: window.devtools_dock.side,
            origin: 0.0,
            start_extent: layout.devtools_w as f32,
            span: layout.span(),
        });
        drop(window);
        state
    }

    /// A drag belongs to the layout it started in: closing its panel or
    /// resizing the island ends it at the next delivery, and a step sent
    /// after that lands nowhere.
    #[test]
    fn a_layout_change_ends_the_divider_drag_it_invalidates() {
        let state = dragging();
        let dock = state.borrow().devtools_dock;
        assert!(WindowState::commit_devtools_dock(
            &state,
            DockCause::DragStep,
            dock.with_extent(500.0)
        ));

        state.borrow_mut().page_panes = PaneFacts::default();
        WindowState::deliver_viewport_geometry(&state);
        assert_eq!(state.borrow().divider_drag, None);
        assert!(!WindowState::commit_devtools_dock(
            &state,
            DockCause::DragStep,
            dock.with_extent(520.0)
        ));

        let state = dragging();
        state.borrow_mut().width = 1200.0;
        assert!(!WindowState::commit_devtools_dock(
            &state,
            DockCause::DragStep,
            dock.with_extent(500.0)
        ));
        WindowState::deliver_viewport_geometry(&state);
        assert_eq!(state.borrow().divider_drag, None);
    }

    thread_local! {
        static COMMITTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    extern "C" fn count_commits(_: *mut c_void, event_json: *const std::ffi::c_char) {
        let json = unsafe { std::ffi::CStr::from_ptr(event_json) }.to_string_lossy();
        if json.contains("devtools_dock_committed") {
            COMMITTED.with(|count| count.set(count.get() + 1));
        }
    }

    /// A frontend echoes the side the host pushed into it back as a request:
    /// choosing the side a window already has changes and persists nothing,
    /// so the echo ends there.
    #[test]
    fn choosing_the_current_side_persists_nothing() {
        use crate::devtools_dock::DockSide;
        let state = Rc::new(RefCell::new(WindowState::new(
            1440.0,
            900.0,
            std::ptr::null_mut(),
            Some(count_commits),
            None,
        )));
        let undocked = DevToolsDock {
            side: DockSide::Undocked,
            ..state.borrow().devtools_dock
        };
        assert!(WindowState::commit_devtools_dock(
            &state,
            DockCause::Side,
            undocked
        ));
        assert_eq!(COMMITTED.with(|count| count.get()), 1);
        assert!(WindowState::commit_devtools_dock(
            &state,
            DockCause::Side,
            undocked
        ));
        assert_eq!(COMMITTED.with(|count| count.get()), 1);
        assert_eq!(state.borrow().devtools_dock.side, DockSide::Undocked);
    }
}

/// A projection of the app's update driver. Only the driver can act on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Error,
    Available,
    Downloading(Option<u8>),
    Preparing,
    Restarting,
    WaitingForQuit,
    QuitRequested,
    RestartFailed,
    Ready,
    Installed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateNotice {
    pub phase: UpdatePhase,
    pub build: String,
    pub version: String,
    pub automatic_downloads: Option<bool>,
    pub sidebar_visible: bool,
    pub can_check: bool,
}
