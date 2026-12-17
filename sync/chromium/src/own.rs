//! What Tangent's own bridges store, as records (section 8). An entry has a name and a JSON value. Its name is the kind of the record and what
//! Chromium calls the thing, joined by a line break:
//!
//! - `setting` and the preference, or `zoom` for the default one
//! - `site-setting`, the setting and the host
//! - `permission`, Chromium's name for it, and both patterns as Chromium writes them
//! - `visits-deleted` and a random ID
//!
//! The browser says what it has and takes what it's given. What both mean in the account is decided here.

use serde_json::{Value, json};
use tangent_sync::Key;
use tangent_sync::record::whole;
use url::Url;

use crate::settings;

/// Names in the Permissions standard. Everything else that a site can be allowed gets `x-chromium.` in front of it.
const PERMISSIONS: &[(&str, &str)] = &[
    ("notifications", "notifications"), ("geolocation", "geolocation"), ("media-stream-camera", "camera"), ("media-stream-mic", "microphone"),
    ("midi-sysex", "midi"), ("clipboard", "clipboard-read"), ("idle-detection", "idle-detection"), ("local-fonts", "local-fonts"),
    ("window-placement", "window-management"), ("storage-access", "storage-access"), ("durable-storage", "persistent-storage"),
];
const OTHER: &str = "x-chromium.";

/// Chromium protects these against other programs and keeps them in `Secure Preferences` (`kTrackedPrefs`).
const PROTECTED: &[&str] = &[
    "startup", "x-chromium.session.startup_urls", "x-chromium.homepage", "x-chromium.homepage_is_newtabpage", "x-chromium.browser.show_home_button",
    "x-chromium.extensions.ui.developer_mode",
];

pub fn is_protected(key: &Key) -> bool {
    match key.kind.as_str() {
        "setting" => PROTECTED.contains(&key.name.as_str()),
        "permission" => matches!(
            key.name.split('\n').next(),
            Some("x-chromium.file-system-read-guard" | "x-chromium.file-system-write-guard" | "x-chromium.file-system-access-extended-permission")
        ),
        _ => false,
    }
}

/// A value that counts as one thing becomes one field, so that the rest of the bridge only has to know fields.
pub fn fields(kind: &str, value: Value) -> Value {
    if whole(kind) { json!({"": value}) } else { value }
}

/// The opposite.
pub fn value(kind: &str, mut fields: Value) -> Value {
    if whole(kind) { fields.get_mut("").map(Value::take).unwrap_or_default() } else { fields }
}

/// The record's kind and name, with the same line breaks, and its value. `None` if there's no record for it.
pub fn to_record(name: &str, value: &Value) -> Option<(String, Value)> {
    let (kind, rest) = name.split_once('\n')?;
    let (rest, value) = match kind {
        "setting" if rest == "zoom" => (rest.to_string(), json!(percent(value)?)),
        "setting" => settings::to_record(rest, value)?,
        "site-setting" => (rest.to_string(), site_setting(rest, value)?),
        "permission" => {
            let parts: Vec<&str> = rest.split('\n').collect();
            let [what, site, within] = parts[..] else { return None };
            let state = value["state"].as_str()?;
            let state = if matches!(state, "allow" | "ask" | "block") { state.to_string() } else { format!("{OTHER}{state}") };
            (format!("{}\n{}\n{}", permission(what), to_site(site), to_site(within)), json!({"state": state}))
        }
        "visits-deleted" => (rest.to_string(), deletion(value)?),
        _ => return None,
    };
    Some((format!("{kind}\n{rest}"), value))
}

/// The opposite. `None` if this version can't use it. After an update it's tried again.
pub fn to_entry(name: &str, value: &Value) -> Option<(String, Value)> {
    let (kind, rest) = name.split_once('\n')?;
    let value = match kind {
        "setting" if rest == "zoom" => json!(percent(value)?),
        "setting" => settings::to_pref(rest, value, None)?.1,
        "site-setting" => site_setting(rest, value)?,
        "permission" => {
            let state = value["state"].as_str()?;
            json!({"state": state.strip_prefix(OTHER).unwrap_or(state)})
        }
        "visits-deleted" => deletion(value)?,
        _ => return None,
    };
    Some((entry_name(name)?, value))
}

/// What the browser calls a record. `None` if it can't have a name here.
pub fn entry_name(name: &str) -> Option<String> {
    let (kind, rest) = name.split_once('\n')?;
    let rest = match kind {
        "setting" if rest == "zoom" => rest.to_string(),
        "setting" => settings::pref(rest)?,
        "permission" => {
            let parts: Vec<&str> = rest.split('\n').collect();
            let [what, site, within] = parts[..] else { return None };
            let known = PERMISSIONS.iter().find(|p| p.1 == what).map(|p| p.0);
            // A name that the table has may not come in the other way. Two records would be one permission then.
            let what = known.or_else(|| what.strip_prefix(OTHER).filter(|w| permission(w) == what))?;
            format!("{what}\n{}\n{}", from_site(site), from_site(within))
        }
        _ => rest.to_string(),
    };
    Some(format!("{kind}\n{rest}"))
}

fn permission(what: &str) -> String {
    PERMISSIONS.iter().find(|p| p.0 == what).map_or_else(|| format!("{OTHER}{what}"), |p| p.1.to_string())
}

/// Chromium writes the port of every origin, and leaves out one that can be any.
fn to_site(pattern: &str) -> String {
    let Some((scheme, default, host)) = origin(pattern) else { return pattern.into() };
    match host.strip_suffix(default) {
        Some(host) => format!("{scheme}{host}"),
        None if has_port(host) => pattern.into(),
        None => format!("{pattern}:*"),
    }
}

fn from_site(site: &str) -> String {
    let Some((_, default, host)) = origin(site) else { return site.into() };
    match site.strip_suffix(":*") {
        Some(any) => any.into(),
        None if has_port(host) => site.into(),
        None => format!("{site}{default}"),
    }
}

fn origin(pattern: &str) -> Option<(&'static str, &'static str, &str)> {
    [("https://", ":443"), ("http://", ":80")].into_iter().find_map(|(scheme, port)| Some((scheme, port, pattern.strip_prefix(scheme)?)))
}

/// An IPv6 address has colons of its own, inside brackets.
fn has_port(host: &str) -> bool {
    host.rsplit(']').next().is_some_and(|end| end.contains(':'))
}

fn percent(value: &Value) -> Option<u64> {
    value.as_u64().filter(|p| (25..=500).contains(p))
}

fn site_setting(name: &str, value: &Value) -> Option<Value> {
    let (what, host) = name.split_once('\n').filter(|(_, host)| !host.is_empty() && !host.contains('\n'))?;
    match what {
        "zoom" => percent(value).map(|p| json!(p)),
        "engine" => value.as_str().filter(|v| matches!(*v, "chromium" | "webkit")).map(|v| json!(v)),
        "translate" => value.as_str().filter(|v| matches!(*v, "always" | "never")).map(|v| json!(v)),
        _ => None,
    }
    .filter(|_| !host.contains('/'))
}

/// Only a full range is one. A part of it must not become a deletion of something else.
fn deletion(value: &Value) -> Option<Value> {
    let (url, from, to) = (&value["url"], &value["from"], &value["to"]);
    let url = if url.is_null() { None } else { Some(Url::parse(url.as_str()?).ok()?) };
    let range = if from.is_null() && to.is_null() { None } else { Some((from.as_i64()?, to.as_i64()?)) };
    match (url, range) {
        (Some(url), None) => Some(json!({"url": url.as_str()})),
        (None, Some((from, to))) => Some(json!({"from": from, "to": to})),
        (Some(url), Some((from, to))) => Some(json!({"url": url.as_str(), "from": from, "to": to})),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_system_restore_has_no_tracked_preference() {
        for (what, protected) in [
            ("file-system-read-guard", true), ("file-system-write-guard", true),
            ("file-system-access-extended-permission", true), ("file-system-access-restore-permission", false),
        ] {
            for site in ["*", "https://a.example"] {
                let key = Key::new("permission", "", &format!("x-chromium.{what}\n{site}\n*"));
                assert_eq!(is_protected(&key), protected, "{what}");
            }
        }
    }

    #[test]
    fn every_entry_comes_back_under_its_name() {
        let state = |s: &str| json!({"state": s});
        let all = [
            ("setting\nenable_do_not_track", json!(true), "setting\ndo-not-track", json!(true)),
            ("setting\nbookmark_bar.show_on_all_tabs", json!(true), "setting\nx-chromium.bookmark_bar.show_on_all_tabs", json!(true)),
            ("setting\nzoom", json!(110), "setting\nzoom", json!(110)),
            ("site-setting\nzoom\na.example", json!(125), "site-setting\nzoom\na.example", json!(125)),
            ("permission\nmedia-stream-camera\nhttps://a.example:443\n*", state("allow"), "permission\ncamera\nhttps://a.example\n*", state("allow")),
            ("permission\nnotifications\nhttp://a.example:80\n*", state("block"), "permission\nnotifications\nhttp://a.example\n*", state("block")),
            ("permission\nnotifications\n*\n*", state("ask"), "permission\nnotifications\n*\n*", state("ask")),
            ("permission\npopups\n[*.]a.example\n*", state("allow"), "permission\nx-chromium.popups\n[*.]a.example\n*", state("allow")),
            ("permission\ngeolocation\nhttps://a.example:8443\n*", state("allow"), "permission\ngeolocation\nhttps://a.example:8443\n*", state("allow")),
            ("permission\ngeolocation\nhttps://a.example\n*", state("allow"), "permission\ngeolocation\nhttps://a.example:*\n*", state("allow")),
            ("permission\ngeolocation\nhttps://[::1]:443\n*", state("allow"), "permission\ngeolocation\nhttps://[::1]\n*", state("allow")),
            ("permission\ngeolocation\nhttps://[::1]\n*", state("allow"), "permission\ngeolocation\nhttps://[::1]:*\n*", state("allow")),
            ("permission\nstorage-access\nhttps://a.example:443\nhttps://b.example:443", state("allow"),
             "permission\nstorage-access\nhttps://a.example\nhttps://b.example", state("allow")),
            ("permission\ncookies\nhttps://a.example:443\n*", state("session_only"),
             "permission\nx-chromium.cookies\nhttps://a.example\n*", state("x-chromium.session_only")),
            ("visits-deleted\none", json!({"from": 1, "to": 2}), "visits-deleted\none", json!({"from": 1, "to": 2})),
        ];
        for (name, here, record, value) in all {
            assert_eq!(to_record(name, &here), Some((record.into(), value.clone())));
            assert_eq!(to_entry(record, &value), Some((name.into(), here)));
            assert_eq!(entry_name(record).as_deref(), Some(name));
        }
    }

    #[test]
    fn what_it_cannot_use_is_refused() {
        for (name, value) in [
            ("setting\nzoom", json!(1000)), ("setting\nzoom", json!("big")), ("setting\nhttps-only", json!("yes")), ("setting\nx-tangent-devtools", json!(1)),
            ("site-setting\nzoom\na.example/path", json!(100)), ("site-setting\nzoom\n", json!(100)), ("site-setting\nzoom", json!(100)),
            ("site-setting\nnew\na.example", json!(1)), ("site-setting\nengine\na.example", json!("gecko")),
            ("permission\ncamera\nhttps://a.example", json!({"state": "allow"})), ("permission\ncamera\nhttps://a.example\n*", json!(true)),
            // One permission can't have two names.
            ("permission\nx-chromium.media-stream-camera\nhttps://a.example\n*", json!({"state": "allow"})),
            ("permission\nfrom-a-newer-app\nhttps://a.example\n*", json!({"state": "allow"})),
            ("word\ntangent", json!(true)), ("setting", json!(true)),
        ] {
            assert_eq!(to_entry(name, &value), None, "{name} {value}");
        }
    }

    #[test]
    fn deleting_history() {
        // Written in one way only, whatever else is in it.
        let given = json!({"url": "https://a.example", "from": 5000, "to": 9000, "x-other": 1});
        assert_eq!(to_entry("visits-deleted\none", &given).unwrap().1, json!({"url": "https://a.example/", "from": 5000, "to": 9000}));
        for bad in [json!({"from": 5000}), json!({"url": "https://a.example/", "to": 9000}), json!({"url": 5, "from": 5000, "to": 9000}), json!({}), json!(5), json!({"url": "no"})] {
            assert_eq!(to_entry("visits-deleted\none", &bad), None);
        }
    }
}
