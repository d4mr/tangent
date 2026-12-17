//! What Tangent's own bridges store, as records (section 8). An entry has a name and a JSON value. Its name is the kind of the record and what
//! Chromium calls the thing, joined by a line break:
//!
//! - `setting` and the preference, or `zoom` for the default one
//! - `site-setting`, the setting and the host
//! - `permission`, Chromium's name for it, and both patterns as Chromium writes them
//! - `extension-sites` and the extension's ID: the sites where it may always run, if it has to wait for a click on all others
//! - `visits-deleted` and a random ID
//! - `card` or `iban` and its ID. Which address goes with a card is an ID too, see bridge.rs
//! - `space` or `profile` and its ID. A space names its profile by ID. What an entry doesn't mention stays as it is in the account, and `null`
//!   removes it
//!
//! The browser says what it has and takes what it's given. What both mean in the account is decided here.

use serde_json::{Map, Value, json};
use tangent_sync::Key;
use tangent_sync::record::whole;
use url::Url;

use crate::settings;
use crate::types::{is_extension, is_id};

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
        "extension-sites" => true,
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
        "extension-sites" => (rest.to_string(), sites(rest, value)?),
        "visits-deleted" => (rest.to_string(), deletion(value)?),
        "card" | "iban" => (rest.to_string(), payment(kind, rest, value)?),
        "space" | "profile" => (rest.to_string(), place(kind, value)?),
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
        "extension-sites" => sites(rest, value)?,
        "visits-deleted" => deletion(value)?,
        "card" | "iban" | "space" | "profile" => {
            let here = matches!(kind, "space" | "profile");
            let mut value = if here { place(kind, value)? } else { payment(kind, rest, value)? };
            let fields = value.as_object_mut()?;
            fields.retain(|_, v| !v.is_null());
            if here {
                fields.entry("title").or_insert(json!(""));
            }
            value
        }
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

/// In order, so that the same sites are the same value.
fn sites(extension: &str, value: &Value) -> Option<Value> {
    let all = value.as_array().filter(|_| is_extension(extension))?;
    let mut all = all.iter().map(|s| s.as_str().filter(|s| !s.is_empty())).collect::<Option<Vec<_>>>()?;
    all.sort();
    all.dedup();
    Some(json!(all))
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

/// Only what's listed here leaves the browser, so never a security code. What's missing is `null`.
fn payment(kind: &str, name: &str, value: &Value) -> Option<Value> {
    let fields: &[&str] = if kind == "card" { &["number", "holder", "month", "year", "nickname", "address"] } else { &["iban", "nickname"] };
    let value = value.as_object().filter(|_| is_id(name))?;
    let mut all = Map::new();
    for field in fields {
        let said = value.get(*field).filter(|v| !v.is_null() && *v != "");
        let fits = said.is_none_or(|v| match *field {
            "number" => v.as_str().is_some_and(|n| (12..=19).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())),
            "iban" => v.as_str().is_some_and(|n| (15..=34).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())),
            "month" => v.as_u64().is_some_and(|m| (1..=12).contains(&m)),
            "year" => v.as_u64().is_some_and(|y| (1000..=9999).contains(&y)),
            "address" => v.as_str().is_some_and(is_id),
            _ => v.is_string(),
        });
        if !fits {
            return None;
        }
        all.insert((*field).into(), said.cloned().unwrap_or_default());
    }
    (!all[fields[0]].is_null()).then_some(Value::Object(all))
}

/// A space or a profile. An empty text is the same as none, except that a title can be empty.
fn place(kind: &str, value: &Value) -> Option<Value> {
    const LONGEST: usize = 1024; // as in workspace_state.h
    let fields: &[&str] = if kind == "space" { &["profile", "title", "icon", "theme", "order"] } else { &["title", "icon", "color", "order"] };
    let (value, mut all) = (value.as_object()?, Map::new());
    for field in fields {
        let Some(said) = value.get(*field) else { continue };
        let fits = match *field {
            "theme" => is_theme(said),
            "color" => is_color(said),
            "order" => said.as_str().is_some_and(|o| !o.ends_with('0') && o.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))),
            _ if said.is_null() || said.as_str().is_some_and(|t| t.len() <= LONGEST) => true,
            _ => return None,
        };
        if *field == "title" {
            all.insert((*field).into(), json!(said.as_str().unwrap_or("")));
        } else if said.is_null() || said == "" {
            all.insert((*field).into(), Value::Null);
        } else if fits {
            all.insert((*field).into(), said.clone());
        } // It can do without a theme, a color or an order.
    }
    (kind == "profile" || all.get("profile").is_some_and(Value::is_string)).then_some(Value::Object(all))
}

fn is_color(value: &Value) -> bool {
    let digits = value.as_str().and_then(|c| c.strip_prefix('#'));
    digits.is_some_and(|d| d.len() == 6 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

fn is_theme(theme: &Value) -> bool {
    let percent = |field: &str| theme[field].as_u64().is_some_and(|n| n <= 100);
    theme["colors"].as_array().is_some_and(|all| all.len() <= 3 && all.iter().all(is_color))
        && matches!(theme["appearance"].as_str(), Some("light" | "dark"))
        && percent("grain")
        && percent("translucency")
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
            ("extension-sites\nabcdefghijklmnopabcdefghijklmnop", json!(["https://a.example/*", "https://b.example/*"]),
             "extension-sites\nabcdefghijklmnopabcdefghijklmnop", json!(["https://a.example/*", "https://b.example/*"])),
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
            ("word\ntangent", json!(true)), ("setting", json!(true)), ("extension-sites\nmine", json!([])),
            ("extension-sites\nabcdefghijklmnopabcdefghijklmnop", json!("https://a.example/*")), ("extension-sites\nabcdefghijklmnopabcdefghijklmnop", json!([1])),
        ] {
            assert_eq!(to_entry(name, &value), None, "{name} {value}");
        }
    }

    #[test]
    fn cards_and_ibans() {
        let name = |kind: &str| format!("{kind}\n20000000-0000-4000-8000-000000000002");
        let address = "20000000-0000-4000-8000-000000000003";
        let card = json!({"number": "4242424242424242", "holder": "Ada", "month": 1, "year": 2030, "nickname": "Work", "address": address});
        assert_eq!(to_record(&name("card"), &card), Some((name("card"), card.clone())));
        assert_eq!(to_entry(&name("card"), &card), Some((name("card"), card)));
        // What's gone is said, so that an edit removes it. The browser is given only what there is.
        let (here, record) = (json!({"iban": "GB82WEST12345698765432"}), json!({"iban": "GB82WEST12345698765432", "nickname": null}));
        assert_eq!(to_record(&name("iban"), &here), Some((name("iban"), record.clone())));
        assert_eq!(to_entry(&name("iban"), &record), Some((name("iban"), here)));
        let empty = json!({"number": "424242424242", "holder": "", "x-color": "red", "cvc": "123"});
        assert_eq!(to_entry(&name("card"), &empty).unwrap().1, json!({"number": "424242424242"}));
        assert!(to_record(&name("card"), &empty).unwrap().1.get("cvc").is_none());
        for (name, value) in [
            (name("card"), json!({})), (name("card"), json!("4242424242424242")), (name("card"), json!({"number": 4_242_424_242_424_242_u64})),
            (name("card"), json!({"number": "4242 4242 4242 4242"})), (name("card"), json!({"number": "42424242424"})),
            (name("card"), json!({"number": "4242424242424242", "month": 13})), (name("card"), json!({"number": "4242424242424242", "year": 30})),
            (name("card"), json!({"number": "4242424242424242", "month": "1"})), (name("card"), json!({"number": "4242424242424242", "address": "home"})),
            (name("card"), json!({"number": "4242424242424242", "holder": 5})), (name("iban"), json!({"iban": "gb82west12345698765432"})),
            (name("iban"), json!({"iban": "GB82"})), ("card\nmine".into(), json!({"number": "4242424242424242"})),
        ] {
            assert_eq!(to_record(&name, &value), None, "{name} {value}");
            assert_eq!(to_entry(&name, &value), None, "{name} {value}");
        }
    }

    #[test]
    fn spaces_and_profiles() {
        let theme = json!({"colors": ["#010abc"], "grain": 15, "appearance": "dark", "translucency": 40});
        let space = json!({"profile": "p", "title": "Home", "icon": "🌱", "theme": theme, "order": "8"});
        assert_eq!(to_record("space\ns", &space), Some(("space\ns".into(), space.clone())));
        assert_eq!(to_entry("space\ns", &space), Some(("space\ns".into(), space)));
        let profile = json!({"title": "Work", "icon": "📚", "color": "#010abc", "order": "48"});
        assert_eq!(to_record("profile\np", &profile), Some(("profile\np".into(), profile.clone())));
        // What isn't mentioned stays as it is. Nothing is something to remove.
        assert_eq!(to_record("profile\np", &json!({"title": "Work", "icon": "", "theme": theme})).unwrap().1, json!({"title": "Work", "icon": null}));
        assert_eq!(to_entry("profile\np", &json!({"title": "Work", "icon": null})).unwrap().1, json!({"title": "Work"}));
        // A name can be empty.
        let nameless = json!({"profile": "p", "title": ""});
        assert_eq!((to_record("space\ns", &nameless), to_entry("space\ns", &nameless)), (Some(("space\ns".into(), nameless.clone())), Some(("space\ns".into(), nameless.clone()))));
        assert_eq!(to_entry("space\ns", &json!({"profile": "p"})).unwrap().1, nameless);
        // Both can do without what this version can't use.
        for (field, bad) in [
            ("order", json!("80")), ("order", json!("x")), ("order", json!(5)), ("theme", json!("dark")), ("theme", json!({"colors": []})),
            ("theme", json!({"colors": ["red"], "grain": 15, "appearance": "dark", "translucency": 40})),
            ("theme", json!({"colors": [], "grain": 101, "appearance": "dark", "translucency": 40})),
        ] {
            assert_eq!(to_entry("space\ns", &json!({"profile": "p", "title": "Home", field: bad})).unwrap().1, json!({"profile": "p", "title": "Home"}), "{field} {bad}");
        }
        assert_eq!(to_entry("profile\np", &json!({"title": "Work", "color": "#01ABCD"})).unwrap().1, json!({"title": "Work"}));
        for (name, bad) in [
            ("space\ns", json!({"title": "Home"})), ("space\ns", json!({"profile": null, "title": "Home"})), ("space\ns", json!({"profile": "", "title": "Home"})), ("profile\np", json!("Work")), ("profile\np", json!({"title": "long".repeat(300)})), ("profile\np", json!({"title": "Work", "icon": 5})),
        ] {
            assert_eq!(to_record(name, &bad), None, "{name} {bad}");
            assert_eq!(to_entry(name, &bad), None, "{name} {bad}");
        }
    }

    #[test]
    fn the_same_sites_are_the_same_value() {
        let name = "extension-sites\nabcdefghijklmnopabcdefghijklmnop";
        let sites = |all: Value| to_record(name, &all).unwrap().1;
        assert_eq!(sites(json!(["b", "a", "b"])), sites(json!(["a", "b"])));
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
