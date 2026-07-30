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

/// Exact GPUI→host JSON envelope bound enforced by
/// `tangent_gpui_event_router.h::kMaxGpuiEventBytes`.
pub const MAX_WIRE_BYTES: usize = 1024 * 1024;

/// Trackpad haptic patterns (`NSHapticFeedbackManager` on the host side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HapticPattern {
    Alignment,
    LevelChange,
    Generic,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DragZone {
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
    // --- Account ---
    AccountSettings,
    AccountSignin,

    // --- Boosts (per-site CSS) ---
    BoostDeleted {
        origin: String,
    },
    BoostEditorRequested,
    BoostSaved {
        generation: u64,
        origin: String,
        css: String,
        enabled: bool,
    },
    BoostToggled {
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        origin: String,
        enabled: bool,
    },

    // --- Downloads ---
    DownloadsClosed,
    DownloadsOpen {
        id: u32,
    },
    DownloadsOpened,
    DownloadsQuery {
        query: String,
    },
    DownloadsRemove {
        id: u32,
    },

    // --- Extensions ---
    ExtensionActionClicked {
        id: String,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    ExtensionContextRequested {
        id: String,
    },
    ExtensionPinToggled {
        id: String,
    },
    ExtensionsManage,

    // --- General ---
    GeneralCommand {
        command: &'static str,
    },
    Haptic {
        pattern: HapticPattern,
    },
    MediaControl {
        profile_key: String,
        tab_id: String,
        control: &'static str,
    },
    MediaTabSelected {
        profile_key: String,
        tab_id: String,
    },
    PipToggle,
    ReaderToggle,
    ZoomReset,

    // --- History ---
    HistoryClosed,
    HistoryDelete {
        url: String,
    },
    HistoryOpen {
        url: String,
    },
    HistoryOpened,
    HistoryQuery {
        text: String,
    },

    // --- Navigation ---
    Navigate {
        target: &'static str,
        input: String,
    },
    NavBack,
    NavForward,
    NavReload,

    // --- Palette ---
    PaletteClosed,
    PaletteOpened,
    PaletteQuery {
        input: String,
    },
    PaletteSuggestionChosen {
        url: String,
        target: &'static str,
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
    /// order is THE favorites order). `to_index` is the row's FINAL 0-based
    /// position among the folder's children after the move — the host's
    /// ReorderFavorite adjusts for the same-parent Move semantics.
    FavoriteReordered {
        saved_id: String,
        to_index: usize,
    },
    /// Create a BookmarkModel folder in the space's saved folder. The host
    /// defaults the name ("New Folder") and immediately seeds the inline
    /// rename editor via begin_saved_folder_rename.
    SavedFolderCreate {
        space_id: String,
    },
    /// Open the host-owned native context menu for a BookmarkModel folder.
    /// ID-only by design: the host resolves the authoritative node and anchors
    /// the menu at the live native cursor after the deferred dispatch.
    SavedFolderContextRequested {
        folder_id: String,
    },
    /// Commit a folder icon chosen from the shared emoji/Phosphor picker.
    SavedFolderIconChanged {
        folder_id: String,
        value: String,
    },
    /// Commit of the inline saved-folder rename (`folder_id` is the folder
    /// node's uuid — the same id its projection row carries).
    SavedFolderRenamed {
        folder_id: String,
        name: String,
    },
    /// Focus the current materialization or create one from the persistent
    /// saved-tab identity. The durable id is the whole payload: the host
    /// resolves the saved row itself and uses the row's own URL.
    SavedTabActivated {
        saved_id: String,
    },
    SavedTabFavoriteChanged {
        saved_id: String,
        favorite: bool,
    },
    /// Move a saved row within the space's tree: into folder `folder_id`
    /// (`""` = the space folder root) at insert-before position `index`
    /// among the target's current children (`u32::MAX` sentinel = append —
    /// the host's FindInt fails on it, same convention as
    /// [`Self::TabSaveRequested`]). Also the folder-aware sibling reorder.
    SavedTabMovedToFolder {
        saved_id: String,
        folder_id: String,
        index: usize,
    },
    SavedTabRemoved {
        saved_id: String,
    },
    SavedTabUnloaded {
        saved_id: String,
    },

    // --- Sidebar / transient chrome ---
    RenameEnded,
    SidebarResizeEnded,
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
    SiteSettingsRequested,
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
        sidebar_glass: f32,
        palette_glass: f32,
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
    SpaceIconChanged {
        space_id: String,
        value: String,
    },
    SpaceMenuRequested {
        space_id: String,
    },
    SpaceRenameRequested {
        space_id: String,
    },
    SpaceRenamed {
        space_id: String,
        name: String,
    },
    SpaceSelected {
        space_id: String,
    },
    SpaceThemeChanged {
        space_id: String,
        /// Seed colors as `"#rrggbb"` strings.
        colors: Vec<String>,
        grain: f32,
        #[serde(serialize_with = "appearance_code")]
        appearance: crate::theme::Appearance,
        translucency: f32,
        sidebar_glass: f32,
        palette_glass: f32,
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
    SplitClose,
    SplitCreate {
        other: String,
    },

    // --- Tabs ---
    TabClosed {
        tab_id: String,
    },
    TabContextRequested {
        tab_id: String,
        favorite: bool,
    },
    TabMuteToggled {
        tab_id: String,
    },
    TabPinToggled {
        tab_id: String,
    },
    TabRenameRequested {
        tab_id: String,
    },
    TabRenamed {
        tab_id: String,
        name: String,
    },
    /// `to_index` is a UNION-list index; the host maps it to the owning
    /// window's model index (patches/design.md).
    TabReordered {
        tab_id: String,
        to_index: usize,
    },
    TabSaveRequested {
        tab_id: String,
        index: usize,
    },
    TabSelected {
        tab_id: String,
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

    #[test]
    fn wire_format_matches_host_contract() {
        assert_eq!(
            HostEvent::TabSelected {
                tab_id: "abc".into()
            }
            .to_json()
            .unwrap(),
            r#"{"type":"tab_selected","tab_id":"abc"}"#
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
            HostEvent::SavedTabActivated {
                saved_id: "s1".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_activated","saved_id":"s1"}"#
        );
        assert_eq!(
            HostEvent::FavoriteReordered {
                saved_id: "s1".into(),
                to_index: 2,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"favorite_reordered","saved_id":"s1","to_index":2}"#
        );
        assert_eq!(
            HostEvent::SavedFolderCreate {
                space_id: "sp".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_create","space_id":"sp"}"#
        );
        assert_eq!(
            HostEvent::SavedFolderContextRequested {
                folder_id: "f1".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_context_requested","folder_id":"f1"}"#
        );
        assert_eq!(
            HostEvent::SavedFolderIconChanged {
                folder_id: "f1".into(),
                value: "phosphor:folder".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_icon_changed","folder_id":"f1","value":"phosphor:folder"}"#
        );
        assert_eq!(
            HostEvent::SavedFolderRenamed {
                folder_id: "f1".into(),
                name: "Research".into(),
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_folder_renamed","folder_id":"f1","name":"Research"}"#
        );
        assert_eq!(
            HostEvent::SavedTabMovedToFolder {
                saved_id: "s1".into(),
                folder_id: "f1".into(),
                index: 0,
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_moved_to_folder","saved_id":"s1","folder_id":"f1","index":0}"#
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
        assert_eq!(
            HostEvent::SpaceThemeChanged {
                space_id: "s".into(),
                colors: vec!["#aabbcc".into()],
                grain: 0.5,
                appearance: crate::theme::Appearance::Dark,
                translucency: 0.4,
                sidebar_glass: 0.7,
                palette_glass: 0.2,
            }
            .to_json()
            .unwrap(),
            r##"{"type":"space_theme_changed","space_id":"s","colors":["#aabbcc"],"grain":0.5,"appearance":0,"translucency":0.4,"sidebar_glass":0.7,"palette_glass":0.2}"##
        );
    }

    #[test]
    fn media_commands_carry_the_profile_namespace_of_the_projected_tab() {
        let json = HostEvent::MediaControl {
            profile_key: "Profile 1".into(),
            tab_id: "11111111-1111-4111-8111-111111111111".into(),
            control: "pause",
        }
        .to_json()
        .unwrap();
        assert_eq!(
            json,
            r#"{"type":"media_control","profile_key":"Profile 1","tab_id":"11111111-1111-4111-8111-111111111111","control":"pause"}"#
        );
    }
}
