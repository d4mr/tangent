//! Extension calls Tangent refused, as the user hears about them.
//!
//! The host reports every refusal as one fact ([`ExtensionRefusal`]): which
//! extension, which API, what it asked for (exactly as sent), and which
//! refusal. Everything else is decided here;
//! `extension_refusal_alert` presents the notice as a native sheet and the
//! feedback form is a card in that window's surfaces layer
//! (`frame/surfaces.rs`):
//!
//! - **Which refusals are shown.** [`RefusalKind::shown`] is the one table.
//!   Refusals the user would notice (a window that never opens, a split that
//!   never forms) get an alert; internal ones stay silent.
//! - **How often.** One alert per extension per API per session. Repeats while
//!   the alert or its form is up coalesce into it; once the user has
//!   answered it, that extension and API stay quiet for the rest of the
//!   session.
//! - **Feedback.** [Send Feedback…] opens a form whose [`FeedbackReport`]
//!   holds exactly what it shows (the user's two answers and the context
//!   block) and nothing else, its arguments reduced so that it never carries
//!   a path, a query or a home folder ([`reduced_arguments`]). Nothing is
//!   sent anywhere: [`ExtensionRefusals::save`] writes the report to a local
//!   file, and only when the user clicks Save Report.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Which refusal the host made. `TANGENT_EXTENSION_REFUSED_*` in
/// tangent_gpui.h; the codes are the wire, the names are Rust's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefusalKind {
    /// windows.create of a normal window: it would be a new space.
    NewWindow,
    /// windows.create with incognito: true from a regular profile.
    IncognitoWindow,
    /// windows.create of a popup holding an existing tab.
    PopupTakesTab,
    /// A split of two tabs.
    Split,
    /// Selecting more than one tab.
    MultiSelection,
    /// Tab groups.
    Groups,
    /// Inserting a tab from outside, or detaching one.
    Insertion,
    /// Discarding the tab a window shows.
    DisplayedDiscard,
    /// A change Tangent's favorites or Peek do not take.
    FavoriteOrPeek,
    /// Moving a tab where Tangent cannot put it.
    Move,
    /// The tab or window could not be resolved.
    Unresolved,
}

impl RefusalKind {
    /// `TANGENT_EXTENSION_REFUSED_*` in tangent_gpui.h.
    pub fn from_wire(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::NewWindow,
            2 => Self::IncognitoWindow,
            3 => Self::PopupTakesTab,
            4 => Self::Split,
            5 => Self::MultiSelection,
            6 => Self::Groups,
            7 => Self::Insertion,
            8 => Self::DisplayedDiscard,
            9 => Self::FavoriteOrPeek,
            10 => Self::Move,
            11 => Self::Unresolved,
            _ => return None,
        })
    }

    /// The classification table: whether the user sees this refusal. Shown
    /// refusals are the ones the user would notice as "nothing happened"
    /// after asking an extension for something: a window, a split, a
    /// multi-tab selection. The rest are internal (an extension's
    /// bookkeeping against a hidden host) and stay silent.
    pub fn shown(self) -> bool {
        match self {
            Self::NewWindow
            | Self::IncognitoWindow
            | Self::PopupTakesTab
            | Self::Split
            | Self::MultiSelection => true,
            Self::Groups
            | Self::Insertion
            | Self::DisplayedDiscard
            | Self::FavoriteOrPeek
            | Self::Move
            | Self::Unresolved => false,
        }
    }

    /// What the extension tried, as the end of "<Extension> tried to …".
    /// Only shown kinds are ever asked.
    pub fn attempt(self) -> &'static str {
        match self {
            Self::NewWindow => "open a new window",
            Self::IncognitoWindow => "open an Incognito window",
            Self::PopupTakesTab => "move a tab into a popup window",
            Self::Split => "show two tabs side by side",
            Self::MultiSelection => "select several tabs at once",
            Self::Groups => "group tabs",
            Self::Insertion => "move a tab between windows",
            Self::DisplayedDiscard => "unload the tab you are looking at",
            Self::FavoriteOrPeek => "change a favorite or Peek tab",
            Self::Move => "move a tab",
            Self::Unresolved => "change a tab",
        }
    }
}

/// One refusal, as the host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionRefusal {
    pub kind: RefusalKind,
    pub extension_id: String,
    pub extension_name: String,
    pub extension_version: String,
    /// The extension API, e.g. `windows.create`.
    pub api: String,
    /// The call's arguments as JSON, exactly as the extension sent them. Only
    /// [`reduced_arguments`] of them ever reaches a report.
    pub arguments: String,
    pub tangent_version: String,
    /// Where this browser keeps its files (Chromium's user data dir); a
    /// report the user saves goes under it.
    pub user_data_dir: PathBuf,
}

/// Identifies an alert for the session. Never reused.
pub type AlertId = u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlertPhase {
    /// "<Extension> tried to …" / "Tangent doesn't support that yet."
    Notice,
    /// The feedback form is up.
    Form,
    /// The report was saved here; the card says so until the user is done.
    Saved(PathBuf),
    /// Saving failed; the form stays up, answers kept, with this message.
    SaveFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusalAlert {
    pub id: AlertId,
    /// The first refusal: what the alert and the form describe.
    pub refusal: ExtensionRefusal,
    pub phase: AlertPhase,
}

/// The notice's [Send Feedback…] answer (`alerts::present_sheet` index).
pub const SEND_FEEDBACK: usize = 1;

impl RefusalAlert {
    /// The native notice, "<Extension> tried to open a new window": [OK]
    /// (the default, index 0) and [Send Feedback…] ([`SEND_FEEDBACK`]).
    pub fn notice(&self) -> crate::alerts::Alert {
        crate::alerts::Alert {
            style: crate::alerts::AlertStyle::Informational,
            title: format!(
                "{} tried to {}",
                self.refusal.extension_name,
                self.refusal.kind.attempt()
            ),
            message: "Tangent doesn't support that yet.".into(),
            buttons: vec!["OK".into(), "Send Feedback…".into()],
            destructive: None,
            checkbox: None,
            input: None,
        }
    }
}

/// The session's refusal alerts: the only writer of which alerts exist.
#[derive(Debug, Default)]
pub struct ExtensionRefusals {
    alerts: Vec<RefusalAlert>,
    /// (extension id, api) pairs the user has answered this session.
    settled: HashSet<(String, String)>,
    next_id: AlertId,
}

impl ExtensionRefusals {
    /// Takes one refusal. Returns the new alert to show, or `None` when
    /// there is nothing to show: an internal refusal, a repeat of a call
    /// whose alert is up (it coalesces), or an extension and API the user
    /// has already answered this session.
    pub fn report(&mut self, refusal: ExtensionRefusal) -> Option<AlertId> {
        if !refusal.kind.shown() {
            return None;
        }
        let key = (refusal.extension_id.clone(), refusal.api.clone());
        if self.settled.contains(&key) {
            return None;
        }
        if self
            .alerts
            .iter()
            .any(|alert| alert.refusal.extension_id == key.0 && alert.refusal.api == key.1)
        {
            return None;
        }
        self.next_id += 1;
        self.alerts.push(RefusalAlert {
            id: self.next_id,
            refusal,
            phase: AlertPhase::Notice,
        });
        Some(self.next_id)
    }

    pub fn alerts(&self) -> &[RefusalAlert] {
        &self.alerts
    }

    pub fn alert(&self, id: AlertId) -> Option<&RefusalAlert> {
        self.alerts.iter().find(|alert| alert.id == id)
    }

    /// [OK], [Cancel], [Done], or the window holding the alert closing: the
    /// alert goes, and this extension and API stay quiet for the session. An
    /// unknown id is ignored.
    pub fn dismiss(&mut self, id: AlertId) {
        let Some(at) = self.alerts.iter().position(|alert| alert.id == id) else {
            return;
        };
        let alert = self.alerts.remove(at);
        self.settled
            .insert((alert.refusal.extension_id, alert.refusal.api));
    }

    /// The notice could not be shown (no window to attach it to): it goes
    /// without settling, so the next refusal of the same call shows a new
    /// one instead of coalescing into an alert nobody saw.
    pub fn forget_unshown(&mut self, id: AlertId) {
        self.alerts.retain(|alert| alert.id != id);
    }

    /// [Send Feedback…]: the form replaces the notice.
    pub fn open_form(&mut self, id: AlertId) {
        if let Some(alert) = self.alerts.iter_mut().find(|alert| alert.id == id)
            && alert.phase == AlertPhase::Notice
        {
            alert.phase = AlertPhase::Form;
        }
    }

    /// The report the form would save for these answers: exactly what
    /// [`submit`] writes.
    pub fn report_for(
        &self,
        id: AlertId,
        trying_to_do: &str,
        expected: &str,
    ) -> Option<FeedbackReport> {
        self.alert(id)
            .map(|alert| FeedbackReport::new(&alert.refusal, trying_to_do, expected))
    }

    /// The user's click on [Save Report], the only place a report is
    /// written: under `<user data dir>/Tangent/Feedback/`, and nothing is
    /// sent. A blank or failed save keeps the form up with the error; a
    /// saved one quiets this extension and API. Only an open form saves.
    pub fn save(&mut self, id: AlertId, trying_to_do: &str, expected: &str, now_ms: u128) {
        let Some(alert) = self.alerts.iter_mut().find(|alert| alert.id == id) else {
            return;
        };
        if !matches!(alert.phase, AlertPhase::Form | AlertPhase::SaveFailed(_)) {
            return;
        }
        let report = FeedbackReport::new(&alert.refusal, trying_to_do, expected);
        alert.phase = match write_report(&report, &alert.refusal.user_data_dir, now_ms) {
            Ok(path) => {
                self.settled.insert((
                    alert.refusal.extension_id.clone(),
                    alert.refusal.api.clone(),
                ));
                AlertPhase::Saved(path)
            }
            Err(error) => AlertPhase::SaveFailed(error),
        };
    }
}

/// What the user saves: their two answers and the form's context block, field
/// for field. Nothing else is ever added.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FeedbackReport {
    pub tangent_version: String,
    pub extension: FeedbackExtension,
    pub api: String,
    pub arguments: String,
    pub trying_to_do: String,
    pub expected: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FeedbackExtension {
    pub id: String,
    pub name: String,
    pub version: String,
}

impl FeedbackReport {
    fn new(refusal: &ExtensionRefusal, trying_to_do: &str, expected: &str) -> Self {
        Self {
            tangent_version: refusal.tangent_version.clone(),
            extension: FeedbackExtension {
                id: refusal.extension_id.clone(),
                name: refusal.extension_name.clone(),
                version: refusal.extension_version.clone(),
            },
            api: refusal.api.clone(),
            arguments: reduced_arguments(&refusal.arguments),
            trying_to_do: trying_to_do.trim().to_string(),
            expected: expected.trim().to_string(),
        }
    }

    /// The form's read-only context block: every field of the report except
    /// the two answers, which the user types above it.
    pub fn context_block(&self) -> String {
        format!(
            "Tangent {}\nExtension: {} {} ({})\nAPI: {}\nArguments: {}",
            self.tangent_version,
            self.extension.name,
            self.extension.version,
            self.extension.id,
            self.api,
            self.arguments,
        )
    }

    /// The exact text that is saved.
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a report of strings always serializes")
    }
}

/// The call's arguments as a report holds them: every URL becomes its origin
/// (a URL with no host, or a `file:` URL, becomes its bare scheme), and every
/// other string that could name a file (one with a path separator, or one
/// starting with `~`) becomes `<path>`. So a report never carries a path, a
/// query, credentials or a home folder, and with it the user's account name.
/// Object keys are the API's own schema names and stay.
pub fn reduced_arguments(arguments: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(arguments) {
        Ok(value) => reduced(value).to_string(),
        Err(_) => "<unreadable>".into(),
    }
}

fn reduced(value: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(text) => Value::String(reduced_string(&text)),
        Value::Array(items) => Value::Array(items.into_iter().map(reduced).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, item)| (key, reduced(item)))
                .collect(),
        ),
        other => other,
    }
}

fn reduced_string(text: &str) -> String {
    if let Ok(url) = url::Url::parse(text) {
        return match (url.scheme(), url.host_str()) {
            ("file", _) | (_, None) => format!("{}:", url.scheme()),
            (scheme, Some(host)) => match url.port() {
                Some(port) => format!("{scheme}://{host}:{port}"),
                None => format!("{scheme}://{host}"),
            },
        };
    }
    if text.starts_with('~') || text.contains(['/', '\\']) {
        return "<path>".into();
    }
    text.into()
}

/// Writes `report` for [`ExtensionRefusals::save`]: the only I/O this module
/// does.
fn write_report(
    report: &FeedbackReport,
    user_data_dir: &Path,
    now_ms: u128,
) -> Result<PathBuf, String> {
    // A report with both answers blank is not saved.
    if report.trying_to_do.is_empty() && report.expected.is_empty() {
        return Err("Write what you were trying to do or what you expected.".to_string());
    }
    let dir = user_data_dir.join("Tangent").join("Feedback");
    std::fs::create_dir_all(&dir).map_err(|error| format!("Couldn't save the report: {error}"))?;
    let path = dir.join(format!("feedback-{now_ms}-{}.json", report.extension.id));
    std::fs::write(&path, report.to_json())
        .map_err(|error| format!("Couldn't save the report: {error}"))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(kind: RefusalKind, extension: &str, api: &str) -> ExtensionRefusal {
        ExtensionRefusal {
            kind,
            extension_id: extension.into(),
            extension_name: "Tab Saver".into(),
            extension_version: "2.4.1".into(),
            api: api.into(),
            arguments: r#"[{"url":"https://example.com"}]"#.into(),
            tangent_version: "0.9.0".into(),
            user_data_dir: PathBuf::from("/nonexistent"),
        }
    }

    fn new_id(reported: Option<AlertId>) -> AlertId {
        reported.expect("expected a new alert")
    }

    const EXT: &str = "abcdefghijklmnopabcdefghijklmnop";
    const OTHER: &str = "ponmlkjihgfedcbaponmlkjihgfedcba";

    fn scratch_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tangent-feedback-{name}-{}", std::process::id()))
    }

    #[test]
    fn a_shown_refusal_gets_one_native_notice() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        assert_eq!(refusals.alerts().len(), 1);
        let alert = refusals.alert(id).unwrap();
        assert_eq!(alert.phase, AlertPhase::Notice);
        assert_eq!(
            alert.notice(),
            crate::alerts::Alert {
                style: crate::alerts::AlertStyle::Informational,
                title: "Tab Saver tried to open a new window".into(),
                message: "Tangent doesn't support that yet.".into(),
                buttons: vec!["OK".into(), "Send Feedback…".into()],
                destructive: None,
                checkbox: None,
                input: None,
            }
        );
        assert_eq!(alert.notice().buttons[SEND_FEEDBACK], "Send Feedback…");
    }

    #[test]
    fn internal_refusals_stay_silent() {
        let mut refusals = ExtensionRefusals::default();
        for kind in [
            RefusalKind::Groups,
            RefusalKind::Insertion,
            RefusalKind::DisplayedDiscard,
            RefusalKind::FavoriteOrPeek,
            RefusalKind::Move,
            RefusalKind::Unresolved,
        ] {
            assert_eq!(
                refusals.report(refusal(kind, EXT, "tabs.x")),
                None,
                "{kind:?}"
            );
        }
        assert!(refusals.alerts().is_empty());
    }

    #[test]
    fn the_shown_kinds_are_the_noticed_ones() {
        let shown: Vec<RefusalKind> = (0..=255)
            .filter_map(RefusalKind::from_wire)
            .filter(|k| k.shown())
            .collect();
        assert_eq!(
            shown,
            vec![
                RefusalKind::NewWindow,
                RefusalKind::IncognitoWindow,
                RefusalKind::PopupTakesTab,
                RefusalKind::Split,
                RefusalKind::MultiSelection,
            ]
        );
    }

    #[test]
    fn unknown_wire_codes_are_dropped() {
        assert_eq!(RefusalKind::from_wire(0), None);
        assert_eq!(RefusalKind::from_wire(12), None);
        assert_eq!(RefusalKind::from_wire(255), None);
    }

    #[test]
    fn repeats_coalesce_into_the_alert_that_is_up() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        assert_eq!(
            refusals.report(refusal(RefusalKind::IncognitoWindow, EXT, "windows.create")),
            None,
            "one alert per extension per API"
        );
        // The form is the same alert: repeats still coalesce into it.
        refusals.open_form(id);
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        assert_eq!(refusals.alerts().len(), 1);
        assert_eq!(
            refusals.alert(id).unwrap().refusal.kind,
            RefusalKind::NewWindow,
            "the first refusal is described"
        );
    }

    #[test]
    fn other_extensions_and_apis_get_their_own_alerts() {
        let mut refusals = ExtensionRefusals::default();
        let a = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        let b = new_id(refusals.report(refusal(RefusalKind::NewWindow, OTHER, "windows.create")));
        let c =
            new_id(refusals.report(refusal(RefusalKind::MultiSelection, EXT, "tabs.highlight")));
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_eq!(refusals.alerts().len(), 3);
    }

    #[test]
    fn dismiss_quiets_that_extension_and_api_for_the_session() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        refusals.dismiss(id);
        assert!(refusals.alerts().is_empty());
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        assert!(refusals.alerts().is_empty());
        new_id(refusals.report(refusal(RefusalKind::NewWindow, OTHER, "windows.create")));
        new_id(refusals.report(refusal(RefusalKind::Split, EXT, "tabs.split")));
        refusals.dismiss(9999);
        assert_eq!(refusals.alerts().len(), 2);
    }

    #[test]
    fn an_alert_nobody_saw_does_not_quiet_the_call() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        refusals.forget_unshown(id);
        assert!(refusals.alerts().is_empty());
        let again = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        assert_ne!(again, id);
    }

    #[test]
    fn the_form_follows_the_notice() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::Split, EXT, "tabs.split")));
        refusals.open_form(id);
        assert_eq!(refusals.alert(id).unwrap().phase, AlertPhase::Form);
        assert_eq!(refusals.alerts().len(), 1);
    }

    #[test]
    fn the_report_holds_exactly_the_shown_fields() {
        let mut refusals = ExtensionRefusals::default();
        let id = new_id(refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")));
        let report = refusals
            .report_for(id, "  restore my session ", "a new window\n")
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "tangent_version": "0.9.0",
                "extension": {"id": EXT, "name": "Tab Saver", "version": "2.4.1"},
                "api": "windows.create",
                "arguments": r#"[{"url":"https://example.com"}]"#,
                "trying_to_do": "restore my session",
                "expected": "a new window",
            })
        );
        // The context block shows every saved value except the answers,
        // which the user typed into the two fields above it.
        assert_eq!(
            report.context_block(),
            format!(
                "Tangent 0.9.0\nExtension: Tab Saver 2.4.1 ({EXT})\nAPI: windows.create\nArguments: {}",
                r#"[{"url":"https://example.com"}]"#
            )
        );
        // Neither the refusal code nor the save location is saved.
        assert!(!report.to_json().contains("nonexistent"));
    }

    #[test]
    fn the_report_holds_no_absolute_path() {
        let mut refusals = ExtensionRefusals::default();
        let mut sent = refusal(RefusalKind::NewWindow, EXT, "windows.create");
        sent.user_data_dir = PathBuf::from("/Users/someone/Library/Application Support/Tangent");
        sent.arguments = r#"[{"url":[
            "https://someone:pw@example.com:8443/Users/someone/a?q=someone#x",
            "https://example.com/",
            "file:///Users/someone/Desktop/notes.html",
            "mailto:someone@example.com",
            "about:blank",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/vault.html"],
            "path":"/Users/someone/Downloads/notes.zip",
            "home":"~/Documents",
            "backslashed":"Users\\someone",
            "relative":"pages/vault.html",
            "type":"popup","focused":true,"tabId":7,"state":null}]"#
            .into();
        let id = new_id(refusals.report(sent));
        let report = refusals
            .report_for(id, "keep my notes", "a window")
            .unwrap();
        let arguments: serde_json::Value = serde_json::from_str(&report.arguments).unwrap();
        assert_eq!(
            arguments,
            serde_json::json!([{
                "url": [
                    "https://example.com:8443",
                    "https://example.com",
                    "file:",
                    "mailto:",
                    "about:",
                    "chrome-extension://abcdefghijklmnopabcdefghijklmnop",
                ],
                "path": "<path>",
                "home": "<path>",
                "backslashed": "<path>",
                "relative": "<path>",
                "type": "popup",
                "focused": true,
                "tabId": 7,
                "state": null,
            }])
        );
        // Neither the saved text nor what the form shows names the account,
        // its home folder or the user data dir.
        for shown in [report.to_json(), report.context_block()] {
            assert!(!shown.contains("someone"), "{shown}");
            assert!(!shown.contains("/Users"), "{shown}");
            assert!(!shown.contains("Library"), "{shown}");
            assert!(!shown.contains('~'), "{shown}");
        }
    }

    #[test]
    fn unreadable_arguments_are_named_not_passed_on() {
        assert_eq!(reduced_arguments("/Users/someone/x"), "<unreadable>");
        assert_eq!(reduced_arguments("[]"), "[]");
    }

    #[test]
    fn nothing_is_written_without_the_click() {
        let dir = scratch_dir("noclick");
        let mut refusals = ExtensionRefusals::default();
        let mut with_dir = refusal(RefusalKind::NewWindow, EXT, "windows.create");
        with_dir.user_data_dir = dir.clone();
        let id = new_id(refusals.report(with_dir.clone()));
        // A notice that is never answered with the form saves nothing.
        refusals.save(id, "restore my session", "a new window", 1);
        assert_eq!(refusals.alert(id).unwrap().phase, AlertPhase::Notice);
        refusals.open_form(id);
        refusals
            .report_for(id, "restore my session", "a new window")
            .unwrap();
        refusals.dismiss(id);
        refusals.save(id, "restore my session", "a new window", 1);
        assert!(!dir.exists());
    }

    #[test]
    fn save_writes_locally_and_quiets_the_api() {
        let dir = scratch_dir("save");
        let mut refusals = ExtensionRefusals::default();
        let mut with_dir = refusal(RefusalKind::NewWindow, EXT, "windows.create");
        with_dir.user_data_dir = dir.clone();
        let id = new_id(refusals.report(with_dir));
        refusals.open_form(id);
        let report = refusals.report_for(id, "restore my session", "").unwrap();
        refusals.save(id, "restore my session", "", 1_793_000_000_000);
        let AlertPhase::Saved(path) = refusals.alert(id).unwrap().phase.clone() else {
            panic!(
                "expected a saved report, got {:?}",
                refusals.alert(id).unwrap().phase
            );
        };
        assert!(path.starts_with(dir.join("Tangent").join("Feedback")));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), report.to_json());
        // A saved report is not saved again.
        refusals.save(id, "something else", "", 1_793_000_000_001);
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        // Answered: the extension and API stay quiet for the rest of the
        // session, and [Done] keeps them quiet.
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        refusals.dismiss(id);
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_blank_report_is_not_saved() {
        let dir = scratch_dir("blank");
        let mut refusals = ExtensionRefusals::default();
        let mut with_dir = refusal(RefusalKind::NewWindow, EXT, "windows.create");
        with_dir.user_data_dir = dir.clone();
        let id = new_id(refusals.report(with_dir));
        refusals.open_form(id);
        refusals.save(id, "  ", "\n", 1);
        assert!(matches!(
            refusals.alert(id).unwrap().phase,
            AlertPhase::SaveFailed(_)
        ));
        assert!(!dir.exists());
    }

    #[test]
    fn a_failed_save_keeps_the_form_and_can_be_retried() {
        // A file where the directory must go: create_dir_all fails.
        let blocker = scratch_dir("blocked");
        std::fs::write(&blocker, b"").unwrap();
        let mut refusals = ExtensionRefusals::default();
        let mut blocked = refusal(RefusalKind::NewWindow, EXT, "windows.create");
        blocked.user_data_dir = blocker.clone();
        let id = new_id(refusals.report(blocked));
        refusals.open_form(id);
        refusals.save(id, "restore my session", "", 1);
        let AlertPhase::SaveFailed(error) = refusals.alert(id).unwrap().phase.clone() else {
            panic!("expected a failed save");
        };
        assert!(error.starts_with("Couldn't save the report"), "{error}");
        // Not answered yet: the call still coalesces into the open form.
        assert_eq!(
            refusals.report(refusal(RefusalKind::NewWindow, EXT, "windows.create")),
            None
        );
        std::fs::remove_file(&blocker).unwrap();
        refusals.save(id, "restore my session", "", 2);
        assert!(matches!(
            refusals.alert(id).unwrap().phase,
            AlertPhase::Saved(_)
        ));
        std::fs::remove_dir_all(&blocker).unwrap();
    }
}
