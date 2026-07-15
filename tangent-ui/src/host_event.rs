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

/// Trackpad haptic patterns (`NSHapticFeedbackManager` on the host side).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HapticPattern {
    Alignment,
    LevelChange,
    Generic,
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
        origin: String,
        css: String,
        enabled: bool,
    },
    BoostToggled {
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
    ExtensionsManage,

    // --- General ---
    GeneralCommand {
        command: &'static str,
    },
    Haptic {
        pattern: HapticPattern,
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

    // --- Notes ---
    NoteCreate,
    NoteDelete {
        id: String,
    },
    NoteFocusRequested,
    NoteOpen {
        id: String,
    },
    NoteSave {
        id: String,
        title: String,
        body: String,
    },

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
    /// Two shapes share this event: materialize-by-saved-id (`saved_id` +
    /// `url`) and activate-already-live (`tab_id`).
    SavedTabActivated {
        #[serde(skip_serializing_if = "Option::is_none")]
        saved_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tab_id: Option<String>,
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
    SiteMenuGlass {
        visible: bool,
    },
    SiteSettingsRequested,
    TransientUiClosed,
    TransientUiOpened,

    // --- Spaces ---
    SpaceCreateRequested,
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
    },

    // --- Splits ---
    SplitClose,
    SplitCreate {
        other: String,
    },

    // --- Tabs ---
    TabArchived {
        tab_id: String,
    },
    TabBringBack {
        tab_id: String,
    },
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
    TabReopenArchived {
        index: usize,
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
                saved_id: None,
                url: None,
                tab_id: Some("t1".into())
            }
            .to_json()
            .unwrap(),
            r#"{"type":"saved_tab_activated","tab_id":"t1"}"#
        );
        assert_eq!(
            HostEvent::SpaceThemeChanged {
                space_id: "s".into(),
                colors: vec!["#aabbcc".into()],
                grain: 0.5,
                appearance: crate::theme::Appearance::Dark,
            }
            .to_json()
            .unwrap(),
            r##"{"type":"space_theme_changed","space_id":"s","colors":["#aabbcc"],"grain":0.5,"appearance":0}"##
        );
    }
}
