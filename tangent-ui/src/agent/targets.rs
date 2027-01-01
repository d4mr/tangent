//! Browser-level CDP mapped onto Tangent's tab model.
//!
//! The endpoint owns no tab fact. C++ pushes the workspace authority's tabs
//! as [`TabFact`]s; this module decides what a client may see of them and
//! how browser-level commands become gateway calls. Everything here is pure,
//! so the endpoint's state machine and the tests share it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::classify::Refusal;

/// Every held tab renders unthrottled, so one client holds at most this many at
/// once.
pub const HOLD_CAP: usize = 8;

/// The size an agent tab renders at when it was never displayed.
pub const DEFAULT_FLOOR: (u32, u32) = (1280, 800);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabKind {
    /// A tab in a space: the only kind agents see.
    Ordinary,
    /// Peek's contents: owned by an overlay, not a tab.
    Peek,
    /// A Tangent-owned surface's contents (auth dialog, chooser).
    Surface,
}

/// One tab, as the workspace authority reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TabFact {
    /// Tangent's tab id: stable across a profile rebind.
    pub tab_id: String,
    pub space_id: String,
    pub profile: String,
    /// The `DevToolsAgentHost` id of the tab's current `WebContents`. A
    /// rebind recreates the contents, so this changes while `tab_id` stays.
    pub target_id: String,
    pub url: String,
    pub title: String,
    pub kind: TabKind,
    /// The content size the tab last displayed at, if it ever did.
    #[serde(default)]
    pub displayed_size: Option<(u32, u32)>,
}

impl TabFact {
    pub fn floor(&self) -> (u32, u32) {
        self.displayed_size
            .filter(|(w, h)| *w > 0 && *h > 0)
            .unwrap_or(DEFAULT_FLOOR)
    }
}

/// The tabs one grant may see: ordinary tabs of its one profile. Peek
/// contents, owned surfaces and every other profile are invisible.
pub fn visible<'a>(tabs: &'a [TabFact], profile: &'a str) -> impl Iterator<Item = &'a TabFact> {
    tabs.iter()
        .filter(move |t| t.kind == TabKind::Ordinary && t.profile == profile)
}

pub fn find_visible<'a>(
    tabs: &'a [TabFact],
    profile: &'a str,
    target_id: &str,
) -> Option<&'a TabFact> {
    visible(tabs, profile).find(|t| t.target_id == target_id)
}

/// The one browser context a client sees. Its id is synthetic: the real
/// profile path never reaches a client.
pub const BROWSER_CONTEXT_ID: &str = "tangent-profile";

pub fn target_info(tab: &TabFact, attached: bool) -> Value {
    json!({
        "targetId": tab.target_id,
        "type": "page",
        "title": tab.title,
        "url": tab.url,
        "attached": attached,
        "canAccessOpener": false,
        "browserContextId": BROWSER_CONTEXT_ID,
        "tangent": { "tab_id": tab.tab_id, "space_id": tab.space_id },
    })
}

pub fn browser_target_info() -> Value {
    json!({
        "targetId": "browser",
        "type": "browser",
        "title": "",
        "url": "",
        "attached": true,
        "canAccessOpener": false,
    })
}

/// A synthetic window per space: the internal host's id never leaks. The
/// id is a stable hash of the space id, positive and within `i32`.
pub fn window_for(tab: &TabFact) -> Value {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in tab.space_id.bytes() {
        hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
    }
    let (width, height) = tab.floor();
    json!({
        "windowId": (hash & 0x3fff_ffff) + 1,
        "bounds": { "left": 0, "top": 0, "width": width, "height": height,
                    "windowState": "normal" },
    })
}

pub struct Version<'a> {
    pub product: &'a str,
    pub revision: &'a str,
    pub user_agent: &'a str,
    pub js_version: &'a str,
}

pub fn version(v: &Version<'_>) -> Value {
    json!({
        "protocolVersion": "1.3",
        "product": v.product,
        "revision": v.revision,
        "userAgent": v.user_agent,
        "jsVersion": v.js_version,
    })
}

/// A validated `Target.createTarget`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateSpec {
    pub url: String,
}

pub fn validate_create(params: &Map<String, Value>) -> Result<CreateSpec, Refusal> {
    let flag = |name: &str| params.get(name).and_then(Value::as_bool).unwrap_or(false);
    if flag("hidden") || flag("newWindow") || flag("forTab") {
        return Err(Refusal::HiddenOrWindowTarget);
    }
    match params.get("browserContextId") {
        None | Some(Value::Null) => {}
        Some(Value::String(id)) if id == BROWSER_CONTEXT_ID => {}
        Some(_) => return Err(Refusal::BrowserContexts),
    }
    let url = match params.get("url") {
        None | Some(Value::Null) => "about:blank".to_string(),
        Some(Value::String(url)) if url.is_empty() => "about:blank".to_string(),
        Some(Value::String(url)) => url.clone(),
        Some(_) => return Err(Refusal::Unclassified),
    };
    Ok(CreateSpec { url })
}

/// Flat sessions only: the default for `attachToTarget` and `setAutoAttach`
/// is non-flat, which routes through `sendMessageToTarget`.
pub fn require_flat(params: &Map<String, Value>) -> Result<(), Refusal> {
    match params.get("flatten").and_then(Value::as_bool) {
        Some(true) => Ok(()),
        _ => Err(Refusal::NonFlatSession),
    }
}

/// What changed between two fact snapshots, as one client sees it.
#[derive(Debug, Default, PartialEq)]
pub struct Discovery {
    pub created: Vec<Value>,
    pub destroyed: Vec<String>,
    pub changed: Vec<Value>,
}

pub fn discover(
    old: &[TabFact],
    new: &[TabFact],
    profile: &str,
    attached: &BTreeSet<String>,
) -> Discovery {
    let old: BTreeMap<&str, &TabFact> = visible(old, profile)
        .map(|t| (t.target_id.as_str(), t))
        .collect();
    let new: BTreeMap<&str, &TabFact> = visible(new, profile)
        .map(|t| (t.target_id.as_str(), t))
        .collect();
    let mut out = Discovery::default();
    for (id, tab) in &new {
        let info = || target_info(tab, attached.contains(*id));
        match old.get(id) {
            None => out.created.push(info()),
            Some(before) if before.url != tab.url || before.title != tab.title => {
                out.changed.push(info())
            }
            _ => {}
        }
    }
    for id in old.keys() {
        if !new.contains_key(id) {
            out.destroyed.push((*id).to_string());
        }
    }
    out
}

/// What happens to one attached session when facts change.
#[derive(Debug, PartialEq, Eq)]
pub enum Rebind {
    /// Same contents, still visible: nothing to do.
    Keep,
    /// The tab's contents were recreated and it is still in the
    /// granted profile: detach the old target, attach the new one.
    Reattach { target_id: String },
    /// The tab left the grant (another profile, or it became invisible) or
    /// its contents were recreated elsewhere: detach and stay detached.
    /// A grant never follows a tab into a profile it does not name.
    Detach,
    /// The tab is gone; Chromium's `AgentHostClosed` reports the detach.
    Gone,
}

pub fn rebind(tab_id: &str, target_id: &str, new: &[TabFact], profile: &str) -> Rebind {
    let Some(tab) = new.iter().find(|t| t.tab_id == tab_id) else {
        return Rebind::Gone;
    };
    let still_granted = tab.kind == TabKind::Ordinary && tab.profile == profile;
    match (tab.target_id == target_id, still_granted) {
        (true, true) => Rebind::Keep,
        (false, true) => Rebind::Reattach {
            target_id: tab.target_id.clone(),
        },
        (_, false) => Rebind::Detach,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn tab(tab_id: &str, target: &str, profile: &str, kind: TabKind) -> TabFact {
        TabFact {
            tab_id: tab_id.into(),
            space_id: "space-1".into(),
            profile: profile.into(),
            target_id: target.into(),
            url: format!("https://{tab_id}.test/"),
            title: tab_id.into(),
            kind,
            displayed_size: None,
        }
    }

    #[test]
    fn clients_see_only_ordinary_tabs_of_their_profile() {
        let tabs = vec![
            tab("a", "T-a", "work", TabKind::Ordinary),
            tab("b", "T-b", "home", TabKind::Ordinary),
            tab("c", "T-c", "work", TabKind::Peek),
            tab("d", "T-d", "work", TabKind::Surface),
        ];
        let seen: Vec<_> = visible(&tabs, "work").map(|t| t.tab_id.as_str()).collect();
        assert_eq!(seen, ["a"]);
        assert!(find_visible(&tabs, "work", "T-b").is_none());
        assert!(find_visible(&tabs, "work", "T-c").is_none());
    }

    #[test]
    fn create_refuses_hidden_window_and_foreign_contexts() {
        let p = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(
            validate_create(&p(json!({"url": "https://x.test"})))
                .unwrap()
                .url,
            "https://x.test"
        );
        assert_eq!(validate_create(&p(json!({}))).unwrap().url, "about:blank");
        for bad in [
            json!({"hidden": true}),
            json!({"newWindow": true}),
            json!({"forTab": true}),
        ] {
            assert_eq!(validate_create(&p(bad)), Err(Refusal::HiddenOrWindowTarget));
        }
        assert_eq!(
            validate_create(&p(json!({"browserContextId": "other"}))),
            Err(Refusal::BrowserContexts)
        );
        assert!(validate_create(&p(json!({"browserContextId": BROWSER_CONTEXT_ID}))).is_ok());
    }

    #[test]
    fn rebind_into_an_ungranted_profile_detaches_for_good() {
        let before = vec![tab("a", "T1", "work", TabKind::Ordinary)];
        assert_eq!(rebind("a", "T1", &before, "work"), Rebind::Keep);
        let moved = vec![tab("a", "T2", "home", TabKind::Ordinary)];
        assert_eq!(rebind("a", "T1", &moved, "work"), Rebind::Detach);
        let recreated = vec![tab("a", "T2", "work", TabKind::Ordinary)];
        assert_eq!(
            rebind("a", "T1", &recreated, "work"),
            Rebind::Reattach {
                target_id: "T2".into()
            }
        );
        assert_eq!(rebind("a", "T1", &[], "work"), Rebind::Gone);
    }

    #[test]
    fn discovery_reports_created_destroyed_and_changed_within_the_grant() {
        let old = vec![
            tab("a", "T-a", "work", TabKind::Ordinary),
            tab("b", "T-b", "work", TabKind::Ordinary),
        ];
        let mut changed = tab("a", "T-a", "work", TabKind::Ordinary);
        changed.url = "https://moved.test/".into();
        let new = vec![
            changed,
            tab("c", "T-c", "work", TabKind::Ordinary),
            tab("z", "T-z", "home", TabKind::Ordinary),
        ];
        let d = discover(&old, &new, "work", &BTreeSet::new());
        assert_eq!(d.created.len(), 1);
        assert_eq!(d.created[0]["targetId"], "T-c");
        assert_eq!(d.destroyed, vec!["T-b".to_string()]);
        assert_eq!(d.changed[0]["url"], "https://moved.test/");
    }

    #[test]
    fn synthetic_windows_are_stable_per_space_and_never_zero() {
        let a = tab("a", "T-a", "work", TabKind::Ordinary);
        let mut b = tab("b", "T-b", "work", TabKind::Ordinary);
        assert_eq!(window_for(&a)["windowId"], window_for(&b)["windowId"]);
        b.space_id = "space-2".into();
        assert_ne!(window_for(&a)["windowId"], window_for(&b)["windowId"]);
        assert!(window_for(&a)["windowId"].as_u64().unwrap() > 0);
        assert_eq!(window_for(&a)["bounds"]["width"], 1280);
    }
}
