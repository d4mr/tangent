//! The chrome→host wire contract.
//!
//! Every event the chrome can send to the browser is a [`HostEvent`] variant,
//! serialized once, as `{"type":"snake_case_name", ...fields}`, at the single
//! choke point ([`BrowserFrame::emit`]). The C++ side
//! (`TangentBrowserView::OnGpuiEvent`) dispatches on the `type` string.
//!
//! Adding a chrome→host message is: add a variant here, add a handler to the
//! C++ dispatch table. Field names are part of the contract; renaming one is
//! an ABI change and needs both sides.

use serde::Serialize;

use crate::state::{SavedKey, SavedTarget, TabKey, TabTarget};

/// A displayed tab row's authority identity for the native selection menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TabMenuTarget {
    Live { target: TabTarget },
    Saved { target: SavedTarget },
}

/// Where a dropped item lands: in front of the sibling this names, or at the
/// end when it is `None`. On the wire it is that sibling's UUID or `null`.
///
/// Never an index: the host executes the command later, against its own model,
/// and by then another tab, a synced row or a rebind may have shifted it. The
/// host resolves an anchor when the mutation runs and refuses one that is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertBefore(Option<uuid::Uuid>);

impl InsertBefore {
    pub const APPEND: Self = Self(None);

    pub fn tab(anchor: Option<&TabKey>) -> Self {
        Self(anchor.map(TabKey::uuid))
    }

    pub fn saved(anchor: Option<&SavedKey>) -> Self {
        Self(anchor.map(SavedKey::uuid))
    }

    pub fn sibling(anchor: Option<uuid::Uuid>) -> Self {
        Self(anchor)
    }

    pub fn space(anchor: Option<uuid::Uuid>) -> Self {
        Self(anchor)
    }
}

impl Serialize for InsertBefore {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Some(uuid) => serializer.serialize_str(&uuid.to_string()),
            None => serializer.serialize_none(),
        }
    }
}

/// Which side of the anchor a tab joining a split takes. On the wire:
/// `"left"` or `"right"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitSide {
    Left,
    Right,
}

impl SplitSide {
    pub fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// What a [`HostEvent::SiteControl`] asks Chromium to do. On the wire:
/// `{"kind":"permission","row":2}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SiteControlAction {
    /// Flip permission row `row` of the session's last push the way the stock
    /// Page Info toggle does (`PageInfoUI::ToggleBetweenAllowAndBlock`).
    Permission { row: usize },
    /// Block (or allow) third-party cookies on this site.
    ThirdPartyCookies { blocked: bool },
    /// Open Chromium's settings page for this site.
    SiteSettings,
}

/// Trackpad haptic patterns (`NSHapticFeedbackManager` on the host side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HapticPattern {
    Alignment,
    LevelChange,
    Generic,
}

/// One window-drag dead zone: a rect of chrome where no interactive element
/// paints, so a mouse-down there should move the WINDOW. Coordinates are
/// view-local logical points with a TOP-LEFT origin, the exact space
/// `window_handle_mouse` receives and the same top-down convention the host's
/// sidebar resize zone uses (`SetSidebarResizeZoneGpuiMac`), so the host NSView
/// compares them against `bounds.height - local.y` without further conversion.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DragZone {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Which page a page-info request is about, when the sender names one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PageInfoSubject {
    /// The page the window's own top bar names. It stays the window's page
    /// while a Peek is attached, which is exactly when it differs from the
    /// page the viewport's commands route to.
    Window,
}

/// A downloads control. The host executes one only while the row's pushed
/// actions carry its bit (`TANGENT_DOWNLOAD_ACTION_*`), re-checked against
/// the live download when the event arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadCommand {
    Pause,
    Resume,
    Cancel,
    /// Download the same URL again (a cancelled download, or an interrupted
    /// one that cannot resume).
    Retry,
    /// Answer a held download's warning: take the file.
    Keep,
    /// Answer a held download's warning: delete the file.
    Discard,
}

/// Where a host-drawn bubble hangs from: window-local logical points with a
/// TOP-LEFT origin.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct AnchorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Theme appearance on the wire: `0` dark, `1` light (host registry format).
fn appearance_code<S: serde::Serializer>(
    appearance: &crate::theme::Appearance,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u8(match appearance {
        crate::theme::Appearance::Light => 1,
        crate::theme::Appearance::Dark => 0,
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostEvent {
    // --- Owned surfaces ---
    /// The user answered a surface. `id` is the host's u64 surface id as a
    /// decimal string: the host's JSON reader holds numbers as int/double,
    /// and an id must round-trip exactly.
    SurfaceAction {
        id: String,
        action: crate::surfaces::SurfaceAction,
        /// The chosen items' keys, decimal like `id`; non-empty exactly for
        /// [`crate::surfaces::SurfaceAction::Choose`].
        #[serde(skip_serializing_if = "Vec::is_empty")]
        choices: Vec<String>,
        /// What the user typed; set exactly for
        /// [`crate::surfaces::SurfaceAction::SignIn`]. Never logged.
        #[serde(skip_serializing_if = "Option::is_none")]
        credentials: Option<crate::surfaces::Credentials>,
        /// What the user typed into the find field; set exactly for
        /// [`crate::surfaces::SurfaceAction::Find`]. Never logged.
        #[serde(skip_serializing_if = "Option::is_none")]
        query: Option<String>,
    },
    /// Rects over web content that the chrome paints interactive controls in
    /// and must receive presses for (a surface card). Same coordinate space as
    /// [`DragZone`]. Emitted only on change; empty clears.
    InputClaims {
        zones: Vec<DragZone>,
    },
    // --- Docked DevTools (crate::devtools_dock) ---
    /// The user finished changing the window's DevTools split (released the
    /// divider, or chose a side). The host saves it as the profile's split
    /// (`tangent.devtools_dock`), which new windows restore.
    DevtoolsDockCommitted {
        side: crate::devtools_dock::DockSide,
        width: f32,
        height: f32,
    },
    /// The divider of `pane` was right-clicked: the host shows the native
    /// dock menu at the pointer, `side` checked. A side choice comes back
    /// through `window_choose_devtools_dock_side`.
    DevtoolsDockMenu {
        pane: u32,
        side: crate::devtools_dock::DockSide,
    },
    // --- Downloads ---
    DownloadsClosed,
    DownloadsCommand {
        id: u32,
        command: DownloadCommand,
    },
    DownloadsContextRequested {
        id: u32,
    },
    DownloadsOpen {
        id: u32,
    },
    UpdateNotice {
        build: String,
        action: String,
    },
    DownloadsOpened,
    DownloadsQuery {
        query: String,
    },
    /// The Media tiles in view that have no picture yet; the host answers
    /// through `window_set_media_pictures`.
    DownloadsPictures {
        ids: Vec<u32>,
    },
    DownloadsRemove {
        id: u32,
    },
    /// Push the next page of the current Library query.
    DownloadsShowMore,

    // --- Extensions ---
    ExtensionActionClicked {
        id: String,
    },
    /// Where the open extension popup's page goes (frame/extension_popup.rs):
    /// its painted rect, window-local logical points with a TOP-LEFT origin,
    /// and its corner radius. Sent when it changes.
    ExtensionPopupPlaced {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
    },
    /// An outside click (or any other close of the transient UI) closed the
    /// extension popup, shown or loading.
    ExtensionPopupDismissed,
    /// The user closed the active extension side panel card.
    ExtensionSidePanelClosed,
    /// The user drag-resized the extension side panel card to `width` points.
    ExtensionSidePanelResized {
        width: f32,
    },
    ExtensionContextRequested {
        id: String,
    },
    ExtensionPinToggled {
        id: String,
    },
    ExtensionSetEnabled {
        id: String,
        enabled: bool,
    },
    ExtensionReload {
        id: String,
    },
    ExtensionRemove {
        id: String,
    },
    ExtensionsSetDeveloperMode {
        enabled: bool,
    },
    ExtensionsLoadUnpacked,
    ExtensionsUpdateAll,
    ExtensionsManage,

    // --- General ---
    /// A Chromium command id from the command table (`commands::Route::
    /// Browser`): the host runs it through its one command funnel on the
    /// displayed page's owner, as the command's menu item would.
    BrowserCommand {
        command: i32,
    },
    Haptic {
        pattern: HapticPattern,
    },
    MediaControl {
        target: TabTarget,
        control: &'static str,
    },
    MediaSeek {
        target: TabTarget,
        position_ms: u64,
    },
    MediaTabSelected {
        target: TabTarget,
    },
    ToggleFrameRateMonitor,
    PipToggle,
    TranslatePage {
        #[serde(skip_serializing_if = "Option::is_none")]
        receipt: Option<String>,
        refresh: bool,
    },
    /// Signed inset in points. Positive opens the left side, negative the right.
    SplitPreview {
        offset: i32,
    },
    ZoomReset,

    // --- History ---
    /// The tab the last query was for is gone.
    HistoryClosed,
    /// Removes every visit to `urls`, and to the pages of the archived `tabs`,
    /// which go too.
    HistoryDelete {
        urls: Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tabs: Vec<String>,
        generation: u64,
    },
    /// Opens `url`, or brings back the archived tab `archived` names.
    HistoryOpen {
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<String>,
    },
    /// Run the History search. `generation` is echoed on the results push
    /// (`window_set_history`); a push for any other generation
    /// is stale and dropped. `target` is the tab that shows History: the query
    /// is its profile's, and lasts until the next one or `HistoryClosed`.
    /// With `more`, it asks for the next older page of that same query
    /// instead; on the wire the key is present only then.
    HistoryQuery {
        target: TabTarget,
        text: String,
        generation: u64,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        more: bool,
        /// Only archived tabs, which the archive answers and not history.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        archived: bool,
    },
    /// Whether the results of `generation` are seen from their top. New
    /// visits are added at once then, and otherwise once they are again, so
    /// that nothing moves under what someone scrolled to.
    HistoryFollow {
        generation: u64,
        following: bool,
    },

    // --- Navigation ---
    Navigate {
        target: &'static str,
        input: String,
    },
    /// Launch a visual search for the image currently on the system pasteboard
    /// using the configured search engine (or Google Lens fallback).
    SearchClipboardImage {
        target: &'static str,
    },
    /// The nav verbs act on `target` when set: a split pane's own bar acts on
    /// its tab without activating the pane first. Absent, the window's shown
    /// (active) tab. On the wire the key is present only when set.
    NavBack {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<TabTarget>,
    },
    NavHistory {
        target: TabTarget,
        forward: bool,
        request: i32,
        dark: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        entry_id: Option<i32>,
    },
    NavForward {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<TabTarget>,
    },
    /// Reload, always. The bar sends [`HostEvent::NavStop`] when it shows
    /// the stop X, so the host never re-decides the verb from its own
    /// loading state, which the button may not have seen yet.
    NavReload {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<TabTarget>,
    },
    NavStop {
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<TabTarget>,
    },

    // --- Chrome keyboard focus ---
    /// Escape handed keyboard focus from a chrome control back to the page:
    /// the host stops forwarding keys and focuses the web contents.
    ChromeFocusReleased,

    // --- Keyboard ---
    /// Whether this window's keys go to the chrome: true while any surface that
    /// takes typing is open. The only grab/release signal.
    KeyboardClaimChanged {
        claimed: bool,
        /// A docked search field owns typing without capturing page clicks or scrolls.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        keyboard_only: bool,
    },

    // --- Palette ---
    PaletteClosed,
    /// Run omnibox autocomplete. `generation` is echoed on every results
    /// push (`window_set_palette_suggestions`); a push for any
    /// other generation is stale and dropped.
    PaletteQuery {
        input: String,
        generation: u64,
    },
    PaletteSuggestionChosen {
        url: String,
        target: &'static str,
    },

    // --- Peek ---
    PeekDismissed {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    PeekPromoted {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    /// The Peek card's "Open in Split": promote the peeked page and make it the
    /// trailing pane of a split with the tab the space shows behind the Peek's
    /// anchor. The same flat identity as promote.
    PeekOpenedInSplit {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    /// The Peek's own bar navigated its own history. These carry the complete
    /// Peek identity for the same reason dismiss and promote do: a command
    /// emitted by a viewport that has since parked or lost the claim is stale
    /// and must be rejected, not applied to whatever is displayed now.
    PeekNavBack {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    PeekNavForward {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    PeekNavReload {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },
    PeekNavStop {
        generation: u64,
        profile_key: String,
        anchor_tab_id: String,
        peek_tab_id: String,
    },

    // --- Reading list ---
    ReadingListAdd,
    ReadingListMarkRead {
        url: String,
        read: bool,
    },
    ReadingListOpen {
        url: String,
    },
    ReadingListRemove {
        url: String,
    },

    // --- Saved tabs ---
    /// Reorder within the profile's Favorites folder (BookmarkModel child
    /// order is THE favorites order): in front of the favourite
    /// `before_saved_id` names, or last when it is `null`. Insertion points
    /// on this wire are identities, never indices (see [`InsertBefore`]).
    FavoriteReordered {
        target: SavedTarget,
        before_saved_id: InsertBefore,
    },
    /// Open the host-owned native context menu for an exact BookmarkModel
    /// folder authority target. The native menu is posted and can outlive the
    /// viewport's current space, so UUID-only routing is forbidden here.
    SavedFolderContextRequested {
        target: SavedTarget,
    },
    /// Open the host-owned native context menu for an exact saved URL row.
    SavedTabContextRequested {
        target: SavedTarget,
    },
    /// Commit a folder icon chosen from the shared emoji/Phosphor picker.
    SavedFolderIconChanged {
        target: SavedTarget,
        value: String,
    },
    /// The user answered question `id` in Tangent's alert
    /// (`window_confirm`): `confirmed` when they went ahead
    /// (Remove, Reload, Close Window, OK). `checked` is the alert's checkbox
    /// and `text` its field (a page's prompt), set only when confirmed.
    /// `text` is never logged.
    ConfirmAnswered {
        id: u32,
        confirmed: bool,
        checked: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// The user confirmed deleting a saved folder and everything inside it,
    /// in Tangent's alert (`window_confirm_saved_folder_delete`).
    SavedFolderDeleteConfirmed {
        target: SavedTarget,
    },
    /// The host toggles its current profile preference and republishes the
    /// rows. With `reveal` it opens the folder and every folder around it
    /// instead: the press was on a folder shown inside a closed one.
    SavedFolderToggled {
        target: SavedTarget,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        reveal: bool,
    },
    /// Commit of the inline saved-folder rename. The retained target carries
    /// the folder node UUID and its immutable profile/space authority scope.
    SavedFolderRenamed {
        target: SavedTarget,
        name: String,
    },
    /// Commit of the shared inline editor for a saved URL row. The complete
    /// target is retained from editor open through this deferred mutation.
    SavedTabRenamed {
        target: SavedTarget,
        name: String,
    },
    /// Focus the current materialization or create one from the persistent
    /// saved-tab identity. The fully qualified target is the whole authority
    /// reference: the host resolves the saved row itself and uses the row's own
    /// URL (copied URLs are never command authority).
    SavedTabActivated {
        target: SavedTarget,
    },
    SavedTabFavoriteChanged {
        target: SavedTarget,
        favorite: bool,
        before_saved_id: InsertBefore,
    },
    /// Move a saved row within the space's tree: into folder `folder_id`
    /// (`""` = the space folder root), in front of its child
    /// `before_saved_id` (`null` = append). Also the folder-aware sibling
    /// reorder.
    SavedTabMovedToFolder {
        target: SavedTarget,
        folder_id: String,
        before_saved_id: InsertBefore,
    },
    SavedTabRemoved {
        target: SavedTarget,
    },
    SavedTabUnloaded {
        target: SavedTarget,
    },

    // --- Sidebar / transient chrome ---
    /// The user let go of the sidebar's edge at `width` points.
    SidebarResizeEnded {
        width: f32,
    },
    SidebarResizeStarted,
    /// The frontmost floating glass panel. Geometry is window-local logical
    /// points with a TOP-LEFT origin, matching [`DragZone`] and the host's
    /// sidebar resize-zone convention. A hidden push carries zeros.
    SiteMenuGlass {
        visible: bool,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        corner_radius: f32,
    },
    /// Live interpolated behind-window backdrop parameters (`translucency` and
    /// continuous `light_weight` in `0.0..=1.0`: `0.0` dark clamp, `1.0` light
    /// clamp) so space swipes and color travels never snap on release/commit.
    ThemeBackdrop {
        translucency: f32,
        light_weight: f32,
    },
    /// Open Chromium's page info. The site menu's tile sends neither field:
    /// the page the viewport's commands route to, hung under the site-menu
    /// button. The window bar's security marker names the window's own page
    /// and hangs the bubble from itself.
    SiteSettingsRequested {
        #[serde(skip_serializing_if = "Option::is_none")]
        page: Option<PageInfoSubject>,
        #[serde(skip_serializing_if = "Option::is_none")]
        anchor: Option<AnchorRect>,
    },
    /// The site menu opened: start a Chromium PageInfo session for the page
    /// the viewport's commands route to (an attached Peek first). Its facts
    /// come back through `window_set_site_controls` carrying
    /// this `generation`; the session ends with the menu
    /// (`TransientUiClosed`).
    SiteControlsOpened {
        generation: u64,
    },
    /// One write from the site menu, through Chromium's own gateway for it.
    /// The host refuses it unless `generation` is its current session's.
    SiteControl {
        generation: u64,
        control: SiteControlAction,
    },
    /// Move this tab to a content engine (`PageEngine::wire`): the site
    /// menu's way back to Chromium.
    PageEngineRequested {
        target: TabTarget,
        engine: u8,
    },
    /// Always (or no longer) open this menu's WebKit page's origin in WebKit.
    /// The host refuses it unless `generation` is its current session's.
    WebkitOriginRemembered {
        generation: u64,
        remember: bool,
    },
    TransientUiClosed,
    TransientUiOpened,

    // --- Spaces ---
    /// Submit one hostile create-space seed. The host revalidates every field
    /// and performs one atomic catalog+viewport coordinator operation.
    SpaceCreateSubmitted {
        generation: u64,
        name: String,
        icon: String,
        profile_key: String,
        colors: Vec<String>,
        grain: f32,
        #[serde(serialize_with = "appearance_code")]
        appearance: crate::theme::Appearance,
        translucency: f32,
    },
    /// Best-effort cancellation of an in-flight matching generation. Editing
    /// drafts never emit this because they have no host-side state.
    SpaceCreateCancelled {
        generation: u64,
    },
    /// Keyboard/mouse routing lifecycle plus the opaque generation used to
    /// reject late profile-creation callbacks. Carries no draft fields.
    SpaceDraftClosed,
    SpaceDraftOpened {
        generation: u64,
    },
    /// Name-only Chromium profile creation. Exactly one target is populated.
    ProfileCreateRequested {
        generation: u64,
        name: String,
        draft_generation: Option<u64>,
        rebind_space_id: Option<String>,
    },
    ProfileCreationSheetClosed,
    ProfileCreationSheetOpened,
    /// Standalone profile creation from Settings → Profiles.
    ProfileCreate {
        name: String,
    },
    /// Rename an existing Chromium profile from Settings → Profiles.
    ProfileRename {
        profile_key: String,
        name: String,
    },
    /// Delete an unused non-default Chromium profile from Settings → Profiles.
    ProfileDelete {
        profile_key: String,
    },
    /// Rebind an existing durable Space to another profile from Settings → Profiles.
    SpaceProfileSet {
        space_id: String,
        profile_key: String,
    },
    SpaceIconChanged {
        space_id: String,
        value: String,
    },
    SpaceMenuRequested {
        space_id: String,
    },
    SpaceRenamed {
        space_id: String,
        name: String,
    },
    /// `space_id` lands in front of the anchor, or last among the durable
    /// spaces. The host refuses an anchor that has vanished.
    SpaceReordered {
        space_id: String,
        before_space_id: InsertBefore,
    },
    SpaceSelected {
        space_id: String,
    },
    /// `import_only`: an import opened from Settings, not first setup.
    OnboardingPresented {
        import_only: bool,
    },
    OnboardingImport {
        request: crate::onboarding::transfer::Request,
    },
    OnboardingFinished {
        skipped: bool,
        search: Option<crate::onboarding::SearchChoice>,
        import_only: bool,
    },
    SpaceThemeChanged {
        space_id: String,
        /// Seed colors as `"#rrggbb"` strings.
        colors: Vec<String>,
        grain: f32,
        #[serde(serialize_with = "appearance_code")]
        appearance: crate::theme::Appearance,
        translucency: f32,
    },

    // --- Window ---
    /// The window-drag dead zones changed (frame/drag_regions.rs; pushed only
    /// on change). The host stores the rects on the chrome's NSView, which
    /// claims them in hitTest and starts a native window drag
    /// (`performWindowDragWithEvent:`) on mouse-down. An empty list clears
    /// every zone (fullscreen, overlays open, layout mid-animation).
    WindowDragZones {
        zones: Vec<DragZone>,
    },

    // --- Splits ---
    /// `target` joins the viewport's single tab in a split. `side`, when
    /// set, is the side of the shown tab `target` takes; absent keeps tab
    /// order (the tab higher in the list is the left pane). When
    /// `place_at_target` is true (a sidebar drag dropped onto `target`), the
    /// formed split stays at `target`'s position in the strip instead of
    /// pulling `target` to the dragged tab's old slot.
    SplitCreate {
        target: TabTarget,
        #[serde(skip_serializing_if = "Option::is_none")]
        side: Option<SplitSide>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        place_at_target: bool,
    },
    SplitClose {
        target: TabTarget,
    },
    /// A divider drag was released (or a key nudged it, or a double-click
    /// reset it): the split `target` is a pane of takes `ratio`, pane 0's
    /// share. Sent once per gesture; the host's pane facts answer it.
    SplitRatioCommitted {
        target: TabTarget,
        ratio: f32,
    },
    /// Exchange the panes of the split `target` is a pane of; sizes follow
    /// the tabs.
    SplitSwap {
        target: TabTarget,
    },
    /// Dragging one child never reorders its containing split. The expected
    /// partner lets the host refuse a stale drag after a pane replacement.
    SplitPaneDropped {
        target: TabTarget,
        partner_id: String,
        swap: bool,
        before_tab_id: InsertBefore,
    },
    SavedSplitPaneDropped {
        target: SavedTarget,
        pane_id: String,
        partner_id: String,
        swap: bool,
        folder_id: String,
        before_saved_id: InsertBefore,
    },
    /// Open `input` (a URL or a search, classified as the address bar does)
    /// in a new tab as the `side` pane of a split with `target`, the shown
    /// single tab, in one transaction.
    SplitOpenUrl {
        target: TabTarget,
        input: String,
        side: SplitSide,
    },
    /// Lay the split `target` is a pane of out as `layout`.
    SplitSetLayout {
        target: TabTarget,
        layout: crate::state::SplitLayout,
    },
    /// `replacement`, a tab in no split, takes the place of the pane `target`;
    /// the replaced tab stays open.
    SplitReplacePane {
        target: TabTarget,
        replacement: TabTarget,
        /// Edge drops insert on this side. A center drop replaces the pane.
        #[serde(skip_serializing_if = "Option::is_none")]
        side: Option<SplitSide>,
    },
    /// Save the split `target` is a pane of as one Saved item, in front of
    /// the space-root row `before_saved_id` (`null` = append).
    SplitSave {
        target: TabTarget,
        before_saved_id: InsertBefore,
    },
    /// Unsave the saved split `target` (its folder): all rows become a
    /// live split in Today and the folder goes.
    SavedSplitUnsaved {
        target: SavedTarget,
    },
    /// `tab`, a Today tab in no split, dropped on the saved row `target`:
    /// the two become a saved split in the row's place, `tab` taking `side`.
    SavedSplitCreated {
        target: SavedTarget,
        tab: TabTarget,
        side: SplitSide,
    },
    /// Cmd-click on a LOADED favourite tile: the instance leaves the
    /// favourites host and becomes an ordinary tab in the space, keeping its
    /// page state. The tile stays in the grid, unbound, so the next click on
    /// it opens a fresh instance. Not removal and not unfavouriting — the
    /// durable row does not move.
    FavoriteDemoted {
        target: TabTarget,
    },

    // --- Tabs ---
    TabClosed {
        target: TabTarget,
    },
    TabContextRequested {
        target: TabTarget,
    },
    /// An ordered pair from a row or page drop, including a durable source.
    SidebarSplitRequested {
        space_id: String,
        targets: [TabMenuTarget; 2],
    },
    MultiTabContextRequested {
        space_id: String,
        targets: Vec<TabMenuTarget>,
        below: Vec<TabMenuTarget>,
    },
    TabMuteToggled {
        target: TabTarget,
    },
    /// Explicit target state: a toggle read back at the host could promote a
    /// tab the gesture meant to demote.
    TabFavoriteSet {
        target: TabTarget,
        favorite: bool,
        before_saved_id: InsertBefore,
    },
    TabRenamed {
        target: TabTarget,
        name: String,
    },
    /// Move the tab in front of the Today row `before_tab_id` names (a tab
    /// of the same host), or to the end of the host's model when `null`.
    TabReordered {
        target: TabTarget,
        before_tab_id: InsertBefore,
    },
    /// Save the tab as a row of its space's folder (or inside `folder_id`),
    /// in front of the sibling row `before_saved_id` names (`null` = append).
    TabSaveRequested {
        target: TabTarget,
        before_saved_id: InsertBefore,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_id: Option<String>,
    },
    TabSelected {
        target: TabTarget,
    },
    SpacesOverviewOpened,
    /// An overview drop pins both space bindings through host preparation.
    TabMovedToSpace {
        source_space_id: String,
        row: TabMenuTarget,
        destination_profile: String,
        before: InsertBefore,
        space_id: String,
    },
    /// Mutate one Chromium-backed setting for the displayed space's profile
    /// (default search engine, search suggestions, startup, downloads, default
    /// zoom, memory saver, hardware acceleration, privacy & autofill).
    BrowserSettingAction {
        key: String,
        value: String,
    },
}

impl HostEvent {
    /// Serialize for the wire. Infallible in practice: every field type here
    /// serializes without error; a failure is a programming bug worth a loud
    /// log, never a crash.
    pub fn to_json(&self) -> Option<String> {
        match serde_json::to_string(self) {
            Ok(json) => Some(json),
            Err(error) => {
                log::error!("HostEvent serialization failed: {error} ({self:?})");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_target() -> TabTarget {
        TabTarget::new(
            crate::state::ProfileKey::new("Profile 1"),
            uuid::Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
        )
    }

    fn saved_target() -> SavedTarget {
        SavedTarget::new(
            crate::state::ProfileKey::new("Profile 1"),
            uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
            uuid::Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap(),
        )
    }

    /// The host parses `id` and `command` by these exact spellings.
    #[test]
    fn a_download_command_names_the_download_and_the_command() {
        let wire = |command| {
            HostEvent::DownloadsCommand { id: 7, command }
                .to_json()
                .unwrap()
        };
        assert_eq!(
            wire(DownloadCommand::Pause),
            r#"{"type":"downloads_command","id":7,"command":"pause"}"#
        );
        assert_eq!(
            wire(DownloadCommand::Resume),
            r#"{"type":"downloads_command","id":7,"command":"resume"}"#
        );
        assert_eq!(
            wire(DownloadCommand::Cancel),
            r#"{"type":"downloads_command","id":7,"command":"cancel"}"#
        );
        assert_eq!(
            wire(DownloadCommand::Retry),
            r#"{"type":"downloads_command","id":7,"command":"retry"}"#
        );
        assert_eq!(
            wire(DownloadCommand::Keep),
            r#"{"type":"downloads_command","id":7,"command":"keep"}"#
        );
        assert_eq!(
            wire(DownloadCommand::Discard),
            r#"{"type":"downloads_command","id":7,"command":"discard"}"#
        );
        assert_eq!(
            HostEvent::DownloadsShowMore.to_json().unwrap(),
            r#"{"type":"downloads_show_more"}"#
        );
        assert_eq!(
            HostEvent::HistoryQuery {
                target: tab_target(),
                text: "a".into(),
                generation: 2,
                more: false,
                archived: false
            }
            .to_json()
            .unwrap(),
            r#"{"type":"history_query","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"text":"a","generation":2}"#,
            "a first page is the event it always was"
        );
        assert_eq!(
            HostEvent::HistoryQuery {
                target: tab_target(),
                text: "a".into(),
                generation: 2,
                more: true,
                archived: false
            }
            .to_json()
            .unwrap(),
            r#"{"type":"history_query","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"text":"a","generation":2,"more":true}"#
        );
    }

    #[test]
    fn page_info_from_the_menu_keeps_its_bare_wire_shape() {
        assert_eq!(
            HostEvent::SiteSettingsRequested {
                page: None,
                anchor: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"site_settings_requested"}"#
        );
    }

    #[test]
    fn page_info_from_the_security_marker_names_the_window_page_and_its_anchor() {
        assert_eq!(
            HostEvent::SiteSettingsRequested {
                page: Some(PageInfoSubject::Window),
                anchor: Some(AnchorRect {
                    x: 412.0,
                    y: 9.0,
                    w: 18.0,
                    h: 18.0,
                }),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"site_settings_requested","page":"window","anchor":{"x":412.0,"y":9.0,"w":18.0,"h":18.0}}"#
        );
    }

    #[test]
    fn wire_format_matches_host_contract() {
        assert_eq!(
            HostEvent::TabSelected {
                target: tab_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"tab_selected","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}}"#
        );
        assert_eq!(
            HostEvent::TabMovedToSpace {
                source_space_id: "33333333-3333-4333-8333-333333333333".into(),
                row: TabMenuTarget::Live {
                    target: tab_target()
                },
                destination_profile: "Default".into(),
                before: InsertBefore::APPEND,
                space_id: "22222222-2222-4222-8222-222222222222".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"tab_moved_to_space","source_space_id":"33333333-3333-4333-8333-333333333333","row":{"kind":"live","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}},"destination_profile":"Default","before":null,"space_id":"22222222-2222-4222-8222-222222222222"}"#
        );
        // Insertion points are anchors: the sibling's UUID, or an explicit null
        // for an append. The host refuses a missing field.
        assert_eq!(
            HostEvent::TabReordered {
                target: tab_target(),
                before_tab_id: InsertBefore::tab(Some(&tab_target())),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"tab_reordered","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"before_tab_id":"11111111-1111-4111-8111-111111111111"}"#
        );
        let anchor = uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap();
        assert_eq!(
            HostEvent::SpaceReordered {
                space_id: "11111111-1111-4111-8111-111111111111".into(),
                before_space_id: InsertBefore::space(Some(anchor)),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"space_reordered","space_id":"11111111-1111-4111-8111-111111111111","before_space_id":"22222222-2222-4222-8222-222222222222"}"#
        );
        assert_eq!(
            HostEvent::SpaceReordered {
                space_id: "11111111-1111-4111-8111-111111111111".into(),
                before_space_id: InsertBefore::APPEND,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"space_reordered","space_id":"11111111-1111-4111-8111-111111111111","before_space_id":null}"#
        );
        assert_eq!(
            HostEvent::SplitCreate {
                target: tab_target(),
                side: None,
                place_at_target: false,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_create","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}}"#
        );
        assert_eq!(
            HostEvent::SplitCreate {
                target: tab_target(),
                side: Some(SplitSide::Left),
                place_at_target: false,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_create","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"side":"left"}"#
        );
        assert_eq!(
            HostEvent::SplitCreate {
                target: tab_target(),
                side: Some(SplitSide::Right),
                place_at_target: true,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_create","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"side":"right","place_at_target":true}"#
        );
        assert_eq!(
            HostEvent::SplitRatioCommitted {
                target: tab_target(),
                ratio: 0.25,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_ratio_committed","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"ratio":0.25}"#
        );
        assert_eq!(
            HostEvent::SplitSwap {
                target: tab_target()
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_swap","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}}"#
        );
        assert_eq!(
            HostEvent::SplitOpenUrl {
                target: tab_target(),
                input: "rust lang".into(),
                side: SplitSide::Right,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_open_url","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"input":"rust lang","side":"right"}"#
        );
        assert_eq!(
            HostEvent::SplitSetLayout {
                target: tab_target(),
                layout: crate::state::SplitLayout::Stacked,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_set_layout","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"layout":"stacked"}"#
        );
        assert_eq!(
            HostEvent::SplitSetLayout {
                target: tab_target(),
                layout: crate::state::SplitLayout::SideBySide,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_set_layout","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"layout":"side_by_side"}"#
        );
        assert_eq!(
            HostEvent::SplitReplacePane {
                target: tab_target(),
                side: None,
                replacement: TabTarget::new(
                    crate::state::ProfileKey::new("Profile 1"),
                    uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
                ),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_replace_pane","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"replacement":{"profile_key":"Profile 1","tab_id":"22222222-2222-4222-8222-222222222222"}}"#
        );
        assert_eq!(
            HostEvent::SplitSave {
                target: tab_target(),
                before_saved_id: InsertBefore::APPEND,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"split_save","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"before_saved_id":null}"#
        );
        assert_eq!(
            HostEvent::NavBack {
                target: Some(tab_target()),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"nav_back","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}}"#
        );
        assert_eq!(
            HostEvent::TabSaveRequested {
                target: tab_target(),
                before_saved_id: InsertBefore::APPEND,
                folder_id: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"tab_save_requested","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"before_saved_id":null}"#
        );
        assert_eq!(
            HostEvent::Haptic {
                pattern: HapticPattern::LevelChange
            }
            .to_json()
            .unwrap(),
            r#"{"type":"haptic","pattern":"level_change"}"#
        );
        assert_eq!(
            HostEvent::PaletteClosed.to_json().unwrap(),
            r#"{"type":"palette_closed"}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "18446744073709551615".into(),
                action: crate::surfaces::SurfaceAction::AllowOnce,
                choices: vec![],
                credentials: None,
                query: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"18446744073709551615","action":"allow_once"}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "9".into(),
                action: crate::surfaces::SurfaceAction::Choose,
                choices: vec!["18446744073709551615".into(), "2".into()],
                credentials: None,
                query: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"9","action":"choose","choices":["18446744073709551615","2"]}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "9".into(),
                action: crate::surfaces::SurfaceAction::OpenSettings,
                choices: vec![],
                credentials: None,
                query: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"9","action":"open_settings"}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "9".into(),
                action: crate::surfaces::SurfaceAction::SignIn,
                choices: vec![],
                credentials: Some(crate::surfaces::Credentials {
                    username: "ada".into(),
                    password: "p\"w".into(),
                }),
                query: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"9","action":"sign_in","credentials":{"username":"ada","password":"p\"w"}}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "9".into(),
                action: crate::surfaces::SurfaceAction::Find,
                choices: vec![],
                credentials: None,
                query: Some("app\"le".into()),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"9","action":"find","query":"app\"le"}"#
        );
        assert_eq!(
            HostEvent::SurfaceAction {
                id: "9".into(),
                action: crate::surfaces::SurfaceAction::FindPrevious,
                choices: vec![],
                credentials: None,
                query: None,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"surface_action","id":"9","action":"find_previous"}"#
        );
        // A chip's bubble: the host's wire names.
        for (action, wire) in [
            (crate::surfaces::SurfaceAction::Open, "open"),
            (crate::surfaces::SurfaceAction::Close, "close"),
            (crate::surfaces::SurfaceAction::Done, "done"),
        ] {
            assert_eq!(
                HostEvent::SurfaceAction {
                    id: "9".into(),
                    action,
                    choices: vec![],
                    credentials: None,
                    query: None
                }
                .to_json()
                .unwrap(),
                format!(r#"{{"type":"surface_action","id":"9","action":"{wire}"}}"#)
            );
        }
        assert_eq!(
            HostEvent::InputClaims {
                zones: vec![DragZone {
                    x: 1.0,
                    y: 2.0,
                    w: 3.0,
                    h: 4.0
                }],
            }
            .to_json()
            .unwrap(),
            r#"{"type":"input_claims","zones":[{"x":1.0,"y":2.0,"w":3.0,"h":4.0}]}"#
        );
        assert_eq!(
            HostEvent::SavedTabActivated {
                target: saved_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_activated","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"}}"#
        );
        assert_eq!(
            HostEvent::FavoriteReordered {
                target: saved_target(),
                before_saved_id: InsertBefore::saved(Some(&saved_target().key())),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"favorite_reordered","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"before_saved_id":"33333333-3333-4333-8333-333333333333"}"#
        );
        assert_eq!(
            HostEvent::SavedFolderContextRequested {
                target: saved_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_context_requested","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"}}"#
        );
        assert_eq!(
            HostEvent::SavedSplitUnsaved {
                target: saved_target()
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_split_unsaved","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"}}"#
        );
        assert_eq!(
            HostEvent::SavedSplitCreated {
                target: saved_target(),
                tab: tab_target(),
                side: SplitSide::Left,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_split_created","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"tab":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"side":"left"}"#
        );
        assert_eq!(
            HostEvent::SavedTabContextRequested {
                target: saved_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_context_requested","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"}}"#
        );
        assert_eq!(
            HostEvent::SavedFolderIconChanged {
                target: saved_target(),
                value: "phosphor:folder".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_icon_changed","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"value":"phosphor:folder"}"#
        );
        assert_eq!(
            HostEvent::ConfirmAnswered {
                id: 7,
                confirmed: true,
                checked: false,
                text: None
            }
            .to_json()
            .unwrap(),
            r#"{"type":"confirm_answered","id":7,"confirmed":true,"checked":false}"#
        );
        assert_eq!(
            HostEvent::ConfirmAnswered {
                id: 7,
                confirmed: true,
                checked: false,
                text: Some("A\"da".into())
            }
            .to_json()
            .unwrap(),
            r#"{"type":"confirm_answered","id":7,"confirmed":true,"checked":false,"text":"A\"da"}"#
        );
        assert_eq!(
            HostEvent::SavedFolderDeleteConfirmed {
                target: saved_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_delete_confirmed","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"}}"#
        );
        assert_eq!(
            HostEvent::SavedFolderRenamed {
                target: saved_target(),
                name: "Research".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_renamed","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"name":"Research"}"#
        );
        assert_eq!(
            HostEvent::SavedTabRenamed {
                target: saved_target(),
                name: "Renamed row".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_renamed","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"name":"Renamed row"}"#
        );
        assert_eq!(
            HostEvent::SavedTabMovedToFolder {
                target: saved_target(),
                folder_id: "f1".into(),
                before_saved_id: InsertBefore::APPEND,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_moved_to_folder","target":{"profile_key":"Profile 1","space_id":"22222222-2222-4222-8222-222222222222","saved_id":"33333333-3333-4333-8333-333333333333"},"folder_id":"f1","before_saved_id":null}"#
        );
        assert_eq!(
            HostEvent::WindowDragZones {
                zones: vec![DragZone {
                    x: 110.0,
                    y: 0.0,
                    w: 84.0,
                    h: 36.0,
                }],
            }
            .to_json()
            .unwrap(),
            r#"{"type":"window_drag_zones","zones":[{"x":110.0,"y":0.0,"w":84.0,"h":36.0}]}"#
        );
        assert_eq!(
            HostEvent::SiteMenuGlass {
                visible: true,
                x: 400.0,
                y: 96.0,
                w: 560.0,
                h: 320.0,
                corner_radius: 16.0,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"site_menu_glass","visible":true,"x":400.0,"y":96.0,"w":560.0,"h":320.0,"corner_radius":16.0}"#
        );
        // The Peek and demotion events, exactly as C++ reads them: the peek
        // commands are FLAT top-level fields (ParsePeekCommandTarget),
        // favorite_demoted is a NESTED tab target (ParseTabTarget).
        assert_eq!(
            HostEvent::PeekNavBack {
                generation: 9,
                profile_key: "Profile 1".into(),
                anchor_tab_id: "11111111-1111-4111-8111-111111111111".into(),
                peek_tab_id: "44444444-4444-4444-8444-444444444444".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"peek_nav_back","generation":9,"profile_key":"Profile 1","anchor_tab_id":"11111111-1111-4111-8111-111111111111","peek_tab_id":"44444444-4444-4444-8444-444444444444"}"#
        );
        assert_eq!(
            HostEvent::PeekOpenedInSplit {
                generation: 9,
                profile_key: "Profile 1".into(),
                anchor_tab_id: "11111111-1111-4111-8111-111111111111".into(),
                peek_tab_id: "44444444-4444-4444-8444-444444444444".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"peek_opened_in_split","generation":9,"profile_key":"Profile 1","anchor_tab_id":"11111111-1111-4111-8111-111111111111","peek_tab_id":"44444444-4444-4444-8444-444444444444"}"#
        );
        assert_eq!(
            HostEvent::PeekNavForward {
                generation: 9,
                profile_key: "Profile 1".into(),
                anchor_tab_id: "11111111-1111-4111-8111-111111111111".into(),
                peek_tab_id: "44444444-4444-4444-8444-444444444444".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"peek_nav_forward","generation":9,"profile_key":"Profile 1","anchor_tab_id":"11111111-1111-4111-8111-111111111111","peek_tab_id":"44444444-4444-4444-8444-444444444444"}"#
        );
        assert_eq!(
            HostEvent::PeekNavReload {
                generation: 9,
                profile_key: "Profile 1".into(),
                anchor_tab_id: "11111111-1111-4111-8111-111111111111".into(),
                peek_tab_id: "44444444-4444-4444-8444-444444444444".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"peek_nav_reload","generation":9,"profile_key":"Profile 1","anchor_tab_id":"11111111-1111-4111-8111-111111111111","peek_tab_id":"44444444-4444-4444-8444-444444444444"}"#
        );
        assert_eq!(
            HostEvent::PeekNavStop {
                generation: 9,
                profile_key: "Profile 1".into(),
                anchor_tab_id: "11111111-1111-4111-8111-111111111111".into(),
                peek_tab_id: "44444444-4444-4444-8444-444444444444".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"peek_nav_stop","generation":9,"profile_key":"Profile 1","anchor_tab_id":"11111111-1111-4111-8111-111111111111","peek_tab_id":"44444444-4444-4444-8444-444444444444"}"#
        );
        assert_eq!(
            HostEvent::NavStop { target: None }.to_json().unwrap(),
            r#"{"type":"nav_stop"}"#
        );
        assert_eq!(
            HostEvent::FavoriteDemoted {
                target: tab_target(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"favorite_demoted","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"}}"#
        );
        assert_eq!(
            HostEvent::KeyboardClaimChanged {
                claimed: true,
                keyboard_only: false
            }
            .to_json()
            .unwrap(),
            r#"{"type":"keyboard_claim_changed","claimed":true}"#
        );
        assert_eq!(
            HostEvent::SpaceThemeChanged {
                space_id: "s".into(),
                colors: vec!["#aabbcc".into()],
                grain: 0.5,
                appearance: crate::theme::Appearance::Dark,
                translucency: 0.4,
            }
            .to_json()
            .unwrap(),
            r##"{"type":"space_theme_changed","space_id":"s","colors":["#aabbcc"],"grain":0.5,"appearance":0,"translucency":0.4}"##
        );
    }

    #[test]
    fn media_commands_carry_the_profile_namespace_of_the_projected_tab() {
        let json = HostEvent::MediaControl {
            target: tab_target(),
            control: "pause",
        }
        .to_json()
        .unwrap();
        assert_eq!(
            json,
            r#"{"type":"media_control","target":{"profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111"},"control":"pause"}"#
        );
    }
}
