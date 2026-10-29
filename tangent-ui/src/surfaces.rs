//! Owned surfaces: the facts Chromium publishes about prompts, bars and
//! dialogs on the tabs a window displays.
//!
//! This module is the model only. The host pushes the complete list for the
//! window on every change (`tangent_gpui_window_set_surfaces`), so nothing here
//! is ever patched incrementally; `frame::surfaces` renders it and answers with
//! [`crate::host_event::HostEvent::SurfaceAction`].

use serde::Serialize;

/// Process-unique surface id minted by the host. Echoed back verbatim; never
/// interpreted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceId(pub u64);

/// Which presentation of the window the surface's tab occupies
/// (`TANGENT_SURFACE_PANE_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    /// The only pane, or the leading pane of a split.
    Leading,
    /// The trailing pane of a split.
    Trailing,
    /// The attached Peek's page. That page is a native layer above the whole
    /// overlay, so its surfaces render in the Peek card's chrome, never over
    /// the page; the host sends only the kinds the card draws (a find bar).
    Peek,
}

/// `tangent::surfaces::PermissionKind` on the wire. Values are append-only on
/// both sides; an unknown value is `Other` so a newer host never breaks an
/// older chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionKind {
    Other,
    Camera,
    Microphone,
    CameraPanTiltZoom,
    Geolocation,
    Notifications,
    Clipboard,
    MidiSysex,
    StorageAccess,
    WindowManagement,
    LocalFonts,
    IdleDetection,
    MultipleDownloads,
    ProtocolHandler,
    LocalNetwork,
    KeyboardLock,
    PointerLock,
    Vr,
    Ar,
    HandTracking,
    FileSystemAccess,
    Sensors,
    WebAppInstallation,
    CapturedSurfaceControl,
    IdentityProvider,
}

impl PermissionKind {
    /// Every kind in wire order: index = the C++ enum's value
    /// (tangent_surface.h). tests/surface_kinds.rs proves the two agree.
    pub const WIRE_ORDER: [PermissionKind; 25] = {
        use PermissionKind::*;
        [
            Other,
            Camera,
            Microphone,
            CameraPanTiltZoom,
            Geolocation,
            Notifications,
            Clipboard,
            MidiSysex,
            StorageAccess,
            WindowManagement,
            LocalFonts,
            IdleDetection,
            MultipleDownloads,
            ProtocolHandler,
            LocalNetwork,
            KeyboardLock,
            PointerLock,
            Vr,
            Ar,
            HandTracking,
            FileSystemAccess,
            Sensors,
            WebAppInstallation,
            CapturedSurfaceControl,
            IdentityProvider,
        ]
    };

    pub fn from_wire(value: u32) -> Self {
        Self::WIRE_ORDER
            .get(value as usize)
            .copied()
            .unwrap_or(PermissionKind::Other)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionRequest {
    pub kind: PermissionKind,
    /// Chromium's localized name, used only when `kind` is `Other`.
    pub chromium_name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionPrompt {
    /// Security-formatted by Chromium. Rendered verbatim, never truncated from
    /// the left (the registrable domain is at the end).
    pub origin: String,
    /// Set only when the request is embedded under a different top-level site.
    pub embedding_origin: Option<String>,
    pub requests: Vec<PermissionRequest>,
    pub allow_once_available: bool,
    pub quiet: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionPermission {
    /// Chromium's permission message, verbatim.
    pub message: String,
    /// Chromium's detail lines under it (e.g. the hosts it covers).
    pub details: Vec<String>,
}

/// An extension install / re-enable / permissions-increase prompt. Every
/// string is Chromium's: it alone computes permission messages and the
/// per-prompt-type title and button labels.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtensionInstall {
    pub name: String,
    pub title: String,
    pub permissions: Vec<ExtensionPermission>,
    /// `None` when the prompt offers no accept (it can only be closed).
    pub accept_label: Option<String>,
    pub abort_label: String,
    pub icon_png: Option<crate::state::Png>,
}

impl ExtensionInstall {
    /// The answers this prompt offers, primary first.
    pub fn actions(&self) -> Vec<SurfaceAction> {
        match self.accept_label {
            Some(_) => vec![SurfaceAction::Allow, SurfaceAction::Deny],
            None => vec![SurfaceAction::Deny],
        }
    }
}

/// One device a chooser lists.
#[derive(Clone, Debug, PartialEq)]
pub struct ChooserOption {
    /// The host's stable key for this option, echoed back in
    /// [`SurfaceAction::Choose`]. A key that has vanished is rejected there,
    /// so a list that changes under the pointer never picks the wrong device.
    pub key: u64,
    pub label: String,
    pub connected: bool,
    pub paired: bool,
    /// 0..=4 bars, for choosers that show signal (Web Bluetooth).
    pub signal: Option<u8>,
}

/// Chromium's explanation of why nothing can be listed, and the label of the
/// action that fixes it ([`SurfaceAction::OpenSettings`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdapterNote {
    pub message: String,
    pub link: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChooserAdapter {
    Ready,
    /// The radio is off (Bluetooth).
    Off(AdapterNote),
    /// macOS has not granted Tangent the radio (Bluetooth).
    Unauthorized(AdapterNote),
}

/// A WebUSB / Web Bluetooth / WebHID / Web Serial chooser. The strings are
/// Chromium's; the title embeds the security-formatted requesting origin.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChooser {
    pub title: String,
    pub options: Vec<ChooserOption>,
    pub empty_text: String,
    pub ok_label: String,
    pub cancel_label: String,
    pub multiple: bool,
    /// False for a list that only informs (nothing in it can be chosen).
    pub choosable: bool,
    /// The OK answer ([`SurfaceAction::Allow`]) needs no choice.
    pub ok_without_choice: bool,
    pub rescan: bool,
    /// Enumeration is still running: an empty list reads "looking", not
    /// "none found". Display only.
    pub searching: bool,
    pub adapter: ChooserAdapter,
}

impl DeviceChooser {
    /// Whether the options can be chosen right now. Mirrors the host's own
    /// acceptance rule (a running scan does not close it); the host still
    /// decides.
    pub fn can_choose(&self) -> bool {
        self.choosable && self.adapter == ChooserAdapter::Ready
    }

    /// Whether a rescan would be accepted right now.
    pub fn can_rescan(&self) -> bool {
        self.rescan && !self.searching && self.adapter == ChooserAdapter::Ready
    }
}

/// The password manager's saved credential for an auth challenge, by
/// username only: the password stays with the host, and choosing `key`
/// ([`SurfaceAction::Choose`]) signs in with it.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedCredential {
    pub key: u64,
    pub username: String,
}

/// An HTTP auth challenge from a server or a proxy.
#[derive(Clone, Debug, PartialEq)]
pub struct HttpAuth {
    /// The challenger, security-formatted by Chromium: the server's origin,
    /// or the proxy with its scheme. Rendered verbatim, wrapped whole.
    pub origin: String,
    pub proxy: bool,
    /// Credentials would travel in the clear (Chromium's judgment).
    pub not_private: bool,
    pub saved: Option<SavedCredential>,
}

/// One of Chromium's buttons on a download warning: choosing `key`
/// ([`SurfaceAction::Choose`]) runs the command behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadAction {
    pub key: u64,
    pub label: String,
    /// Chromium's emphasised button.
    pub prominent: bool,
}

/// A download held for the user's decision: dangerous, suspicious or
/// insecure. Every word is Chromium's; it alone knows the verdict.
#[derive(Clone, Debug, PartialEq)]
pub struct DownloadWarning {
    pub file_name: String,
    pub summary: String,
    pub detail: Option<String>,
    /// Chromium's order, primary first. Never empty: a warning nobody can
    /// answer does not parse.
    pub actions: Vec<DownloadAction>,
    /// A deep scan is running.
    pub scanning: bool,
}

/// A confirm infobar: Chromium's message, link and button labels. A missing
/// label means that answer is not offered.
#[derive(Clone, Debug, PartialEq)]
pub struct InfoBar {
    pub title: Option<String>,
    pub message: String,
    /// [`SurfaceAction::FollowLink`].
    pub link: Option<String>,
    /// [`SurfaceAction::Allow`].
    pub ok_label: Option<String>,
    /// [`SurfaceAction::Deny`].
    pub cancel_label: Option<String>,
    /// [`SurfaceAction::Dismiss`].
    pub closeable: bool,
}

impl InfoBar {
    /// The buttons this infobar offers, OK first, with Chromium's labels.
    pub fn buttons(&self) -> Vec<(SurfaceAction, String)> {
        [(SurfaceAction::Allow, &self.ok_label), (SurfaceAction::Deny, &self.cancel_label)]
            .into_iter()
            .filter_map(|(action, label)| label.clone().map(|label| (action, label)))
            .collect()
    }
}

/// Chromium's result for the find text: the stock bar's "3/12".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FindResult {
    pub matches: u64,
    /// 1-based; 0 when no match is active.
    pub active: u64,
}

/// The tab's find in page, as Chromium's `FindBarController` drives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Find {
    /// The find text as Chromium last set it. The field is the user's: it
    /// takes this only when the card appears or `text_serial` changes.
    pub text: String,
    pub text_serial: u64,
    /// Focus requests since the card appeared (only ever the user's own
    /// command): the field takes focus when this rises.
    pub focus_serial: u64,
    /// `None` when Chromium has no result to show.
    pub result: Option<FindResult>,
    /// The result is final, so 0 matches means none.
    pub final_update: bool,
}

impl Find {
    /// Whether the result says there is nothing to step through (the stock
    /// bar disables its arrows then).
    pub fn no_match(&self) -> bool {
        self.final_update && self.result.is_some_and(|result| result.matches == 0)
    }
}

/// One of Chromium's buttons on the password prompt: choosing `key`
/// ([`SurfaceAction::Choose`]) runs the answer behind it.
#[derive(Clone, Debug, PartialEq)]
pub struct PasswordAction {
    pub key: u64,
    pub label: String,
    /// Chromium's emphasised button (save / update).
    pub prominent: bool,
}

/// The password manager's save / update prompt. Every word is Chromium's;
/// the password itself never crosses.
#[derive(Clone, Debug, PartialEq)]
pub struct PasswordSave {
    pub title: String,
    /// The site, security-formatted.
    pub origin: String,
    /// The username that would be saved, if the form had one.
    pub username: Option<String>,
    /// The identity provider of a federated credential.
    pub federation: Option<String>,
    /// Chromium's order, primary first. Never empty.
    pub actions: Vec<PasswordAction>,
}

/// A tab whose renderer is gone: Chromium's Sad Tab, in its words. It
/// answers [`SurfaceAction::Allow`] (reload) and
/// [`SurfaceAction::FollowLink`]; it has no dismiss.
#[derive(Clone, Debug, PartialEq)]
pub struct SadTab {
    pub title: String,
    pub message: String,
    /// Chromium's advice after a repeated crash, in order.
    pub advice: Vec<String>,
    pub error_code: String,
    pub button_label: String,
    pub link: String,
}

/// One entry of a chip's bubble (a blocked pop-up): choosing `key`
/// ([`SurfaceAction::Choose`]) runs Chromium's click on it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChipEntry {
    pub key: u64,
    pub title: String,
}

/// The allow / keep-blocking radio of a chip's bubble, in Chromium's words.
/// [`SurfaceAction::Allow`] / [`SurfaceAction::Deny`] select one; the
/// selection commits when the bubble closes.
#[derive(Clone, Debug, PartialEq)]
pub struct ChipChoice {
    pub allow_label: String,
    pub block_label: String,
    /// The allow choice is the site's setting now.
    pub allowed: bool,
    /// The allow choice is the one selected.
    pub allow_selected: bool,
    /// Policy can fix the setting: then neither answer is offered.
    pub modifiable: bool,
}

/// The bubble behind an open chip, as Chromium's model holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChipBubble {
    pub title: String,
    pub message: Option<String>,
    pub entries: Vec<ChipEntry>,
    pub choice: Option<ChipChoice>,
    /// [`SurfaceAction::OpenSettings`].
    pub manage: Option<String>,
    /// [`SurfaceAction::Done`].
    pub done: Option<String>,
}

/// A location-bar content-setting chip (blocked pop-ups) and, while it is
/// open, the bubble behind it. Every word is Chromium's. A closed chip
/// offers [`SurfaceAction::Open`]; an open one [`SurfaceAction::Close`]. No
/// dismiss: it goes when Chromium's icon would.
#[derive(Clone, Debug, PartialEq)]
pub struct ContentChip {
    pub blocked: bool,
    /// The chip's words.
    pub tooltip: String,
    pub bubble: Option<ChipBubble>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceFacts {
    Permission(PermissionPrompt),
    ExtensionInstall(ExtensionInstall),
    DeviceChooser(DeviceChooser),
    HttpAuth(HttpAuth),
    DownloadWarning(DownloadWarning),
    InfoBar(InfoBar),
    Find(Find),
    PasswordSave(PasswordSave),
    SadTab(SadTab),
    ContentChip(ContentChip),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub id: SurfaceId,
    pub pane: Pane,
    pub facts: SurfaceFacts,
}

/// The closed set of answers (`tangent::surfaces::SurfaceAction`). Each kind
/// offers a subset; the host rejects anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceAction {
    Allow,
    AllowOnce,
    Deny,
    Dismiss,
    /// Carries the chosen items' keys (the only action that does).
    Choose,
    Rescan,
    OpenSettings,
    /// Carries [`Credentials`] the user typed (the only action that does).
    SignIn,
    /// Follows the link the facts name (an infobar's, a sad tab's).
    FollowLink,
    /// Carries the find text the user typed (the only action that does).
    Find,
    FindNext,
    FindPrevious,
    /// Opens a closed chip into its bubble.
    Open,
    /// Closes a chip's bubble (its selection commits).
    Close,
    /// A chip bubble's Done: its own action, then the close.
    Done,
}

/// What the user typed into an auth card, on its way to the host. Never
/// logged: `Debug` withholds the password.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("password", &"<withheld>")
            .finish()
    }
}

impl HttpAuth {
    /// The answers this card offers besides typing: the saved credential's
    /// key when there is one.
    pub fn saved_choice(&self) -> Option<(SurfaceAction, Vec<u64>)> {
        self.saved
            .as_ref()
            .map(|saved| (SurfaceAction::Choose, vec![saved.key]))
    }
}

impl PermissionPrompt {
    /// The answers this prompt offers, primary first.
    pub fn actions(&self) -> Vec<SurfaceAction> {
        let mut actions = vec![SurfaceAction::Allow];
        if self.allow_once_available {
            actions.push(SurfaceAction::AllowOnce);
        }
        actions.push(SurfaceAction::Deny);
        actions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_permission_kind_is_other() {
        assert_eq!(PermissionKind::from_wire(0), PermissionKind::Other);
        assert_eq!(PermissionKind::from_wire(1), PermissionKind::Camera);
        assert_eq!(PermissionKind::from_wire(24), PermissionKind::IdentityProvider);
        assert_eq!(PermissionKind::from_wire(25), PermissionKind::Other);
        assert_eq!(PermissionKind::from_wire(u32::MAX), PermissionKind::Other);
    }

    #[test]
    fn credentials_never_print_their_password() {
        let credentials = Credentials { username: "ada".into(), password: "hunter2".into() };
        let printed = format!("{credentials:?}");
        assert!(printed.contains("ada"));
        assert!(!printed.contains("hunter2"), "{printed}");
    }

    #[test]
    fn an_infobar_offers_only_the_buttons_chromium_labels() {
        let mut infobar = InfoBar {
            title: None,
            message: "Restore pages?".into(),
            link: None,
            ok_label: Some("Restore".into()),
            cancel_label: None,
            closeable: true,
        };
        assert_eq!(infobar.buttons(), [(SurfaceAction::Allow, "Restore".to_string())]);
        infobar.cancel_label = Some("Not now".into());
        assert_eq!(
            infobar.buttons(),
            [
                (SurfaceAction::Allow, "Restore".to_string()),
                (SurfaceAction::Deny, "Not now".to_string()),
            ]
        );
        infobar.ok_label = None;
        infobar.cancel_label = None;
        assert!(infobar.buttons().is_empty());
    }

    #[test]
    fn only_a_final_empty_result_is_no_match() {
        let mut find = Find {
            text: "apple".into(),
            text_serial: 1,
            focus_serial: 1,
            result: None,
            final_update: false,
        };
        assert!(!find.no_match());
        find.result = Some(FindResult { matches: 0, active: 0 });
        assert!(!find.no_match(), "still scoping");
        find.final_update = true;
        assert!(find.no_match());
        find.result = Some(FindResult { matches: 3, active: 1 });
        assert!(!find.no_match());
    }

    #[test]
    fn a_saved_credential_is_chosen_by_its_key() {
        let mut auth = HttpAuth {
            origin: "http://a.test".into(),
            proxy: false,
            not_private: true,
            saved: None,
        };
        assert_eq!(auth.saved_choice(), None);
        auth.saved = Some(SavedCredential { key: 7, username: "ada".into() });
        assert_eq!(auth.saved_choice(), Some((SurfaceAction::Choose, vec![7])));
    }

    #[test]
    fn allow_once_is_offered_only_when_supported() {
        let mut prompt = PermissionPrompt {
            origin: "meet.example.com".into(),
            embedding_origin: None,
            requests: vec![],
            allow_once_available: false,
            quiet: false,
        };
        assert_eq!(prompt.actions(), [SurfaceAction::Allow, SurfaceAction::Deny]);
        prompt.allow_once_available = true;
        assert_eq!(
            prompt.actions(),
            [SurfaceAction::Allow, SurfaceAction::AllowOnce, SurfaceAction::Deny]
        );
    }
}
