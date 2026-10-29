//! Opens Tangent refused because they named no window.
//!
//! Stock Chromium code sometimes opens a page for a profile without naming a
//! window: an extension's options page, a page its background opens, the
//! Web Store's report page. The host routes every such open to the space a
//! window shows for that profile. When no window shows the profile, whether
//! the focused window should switch to it or a new window should open is a
//! product ruling not yet made, so the host opens nothing and reports the
//! fact here. This module owns what the user is told; the host shows nothing
//! itself.

use crate::alerts::{Alert, AlertStyle};
use crate::state::ProfileOption;

/// Why an open was refused (`TANGENT_OPEN_REFUSED_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenRefusalReason {
    NoWindowShowsProfile,
}

impl OpenRefusalReason {
    /// The wire code, or `None` for one this build does not know.
    pub fn from_wire(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::NoWindowShowsProfile),
            _ => None,
        }
    }
}

/// One refused open, as the host reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRefusal {
    pub reason: OpenRefusalReason,
    pub profile_key: String,
    /// As the host sent it; only its site is ever shown.
    pub url: String,
}

/// The site a URL belongs to, as the alert names it: its host, or its bare
/// scheme when it has none (`file:`, `about:`). Never a path or a query.
pub fn site(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(url) => match (url.scheme(), url.host_str()) {
            ("file", _) | (_, None) => format!("{}:", url.scheme()),
            (_, Some(host)) => host.to_string(),
        },
        Err(_) => "a page".into(),
    }
}

/// The alert for `refusal`. It names the profile by its display name while
/// the profile list has it. OK is its only answer; it decides nothing.
pub fn alert(refusal: &OpenRefusal, profiles: &[ProfileOption]) -> Alert {
    let profile = profiles
        .iter()
        .find(|profile| profile.key == refusal.profile_key)
        .map_or_else(|| "its profile".to_string(), |profile| format!("“{}”", profile.name));
    match refusal.reason {
        OpenRefusalReason::NoWindowShowsProfile => Alert {
            style: AlertStyle::Informational,
            title: format!("Tangent didn’t open {}", site(&refusal.url)),
            message: format!(
                "It was opened for {profile}, and no Tangent window is showing {profile}. \
                 Switch a window to one of its spaces and try again."
            ),
            buttons: vec!["OK".into()],
            destructive: false,
        },
    }
}

/// Shows `refusal` as a native sheet on the window the user is in. With no
/// window there is nowhere to show it; the host's log keeps it.
#[cfg(target_os = "macos")]
pub fn report(refusal: OpenRefusal) {
    use crate::state::BROWSER;
    let notice = BROWSER.with(|browser| alert(&refusal, &browser.borrow().profiles));
    let Some((_, entry)) = crate::frame::alert_window() else {
        return;
    };
    // Presented outside every borrow: attaching a sheet moves key status,
    // which reaches the host and can call back in.
    // SAFETY: the entry is live, so its host view is.
    unsafe {
        crate::alerts::present_sheet(entry.window.ns_view(), &notice, |_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(url: &str) -> OpenRefusal {
        OpenRefusal {
            reason: OpenRefusalReason::NoWindowShowsProfile,
            profile_key: "Profile 2".into(),
            url: url.into(),
        }
    }

    #[test]
    fn only_known_reasons_are_read() {
        assert_eq!(OpenRefusalReason::from_wire(1), Some(OpenRefusalReason::NoWindowShowsProfile));
        assert_eq!(OpenRefusalReason::from_wire(0), None);
        assert_eq!(OpenRefusalReason::from_wire(2), None);
    }

    #[test]
    fn the_alert_names_the_site_never_the_path_or_query() {
        let shown = alert(&refusal("https://user:pw@example.com:8443/a/b?q=secret#x"), &[]);
        assert_eq!(shown.title, "Tangent didn’t open example.com");
        assert!(!shown.message.contains("secret"));
        assert!(!shown.message.contains("/a/b"));
        assert_eq!(site("file:///Users/someone/notes.html"), "file:");
        assert_eq!(site("chrome-extension://abcdefgh/options.html"), "abcdefgh");
        assert_eq!(site("not a url"), "a page");
    }

    #[test]
    fn the_alert_names_the_profile_by_its_display_name() {
        let profiles = [ProfileOption { key: "Profile 2".into(), name: "Work".into() }];
        let shown = alert(&refusal("https://example.com/"), &profiles);
        assert!(shown.message.contains("“Work”"), "{}", shown.message);
        assert!(!shown.message.contains("Profile 2"));
        let unknown = alert(&refusal("https://example.com/"), &[]);
        assert!(unknown.message.contains("its profile"), "{}", unknown.message);
        assert_eq!(unknown.buttons, vec!["OK".to_string()]);
    }
}
