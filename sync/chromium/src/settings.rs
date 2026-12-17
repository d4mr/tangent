//! Chromium's preferences as settings (section 8.4).
//!
//! The browser offers the preferences that Chromium itself would sync, and only accepts those. A record can come from any app, so a
//! value of the wrong type is refused here, and the browser calls [`crate::Bridge::passed`].

use serde_json::{Value, json};

/// Everything without a name of its own in the protocol.
const OTHER: &str = "x-chromium.";

enum How {
    Flag,
    /// The number for `true` or the first text, the one for the other, and further numbers that mean the same as the first.
    Number(i64, i64, &'static [i64]),
    /// Like `en-GB,en`.
    Tags,
    List,
    /// Which search engine, by its ID. The bridge puts the account's name for it there.
    Id,
}
use How::*;

const TABLE: &[(&str, &str, How)] = &[
    ("session.restore_on_startup", "startup", Number(1, 5, &[6])),
    ("profile.cookie_controls_mode", "block-third-party-cookies", Number(1, 2, &[])),
    ("search.suggest_enabled", "search-suggestions", Flag),
    ("download.prompt_for_download", "ask-where-to-save", Flag),
    ("https_only_mode_enabled", "https-only", Flag),
    ("enable_do_not_track", "do-not-track", Flag),
    ("credentials_enable_service", "offer-passwords", Flag),
    ("autofill.profile_enabled", "fill-addresses", Flag),
    ("autofill.credit_card_enabled", "fill-payments", Flag),
    ("browser.enable_spellchecking", "check-spelling", Flag),
    ("translate.enabled", "offer-translation", Flag),
    ("intl.selected_languages", "languages", Tags),
    ("spellcheck.dictionaries", "spelling-languages", List),
    ("extensions.pinned_extensions", "pinned-extensions", List),
    ("default_search_provider.guid", "default-search", Id),
];

/// Other records say these. Zoom isn't one of Chromium's preferences, and permissions have a record for each site.
const PERMISSIONS: &[&str] = &["profile.content_settings.", "profile.default_content_setting_values."];

fn is_elsewhere(pref: &str) -> bool {
    pref == "zoom" || PERMISSIONS.iter().any(|p| pref.starts_with(p))
}

/// The setting's name and value. `None` if the preference can't be read: offer it as `null`.
pub fn to_record(pref: &str, value: &Value) -> Option<(String, Value)> {
    if is_elsewhere(pref) || value.is_null() {
        return None;
    }
    let Some((_, name, how)) = TABLE.iter().find(|(p, _, _)| *p == pref) else { return Some((format!("{OTHER}{pref}"), value.clone())) };
    let value = match how {
        Flag => json!(value.as_bool()?),
        Number(yes, _, also) => {
            let n = value.as_i64()?;
            let is = n == *yes || also.contains(&n);
            if *name == "startup" { json!(if is { "restore" } else { "new" }) } else { json!(is) }
        }
        Tags => json!(value.as_str()?.split(',').map(str::trim).filter(|t| !t.is_empty()).collect::<Vec<_>>()),
        List => json!(texts(value)?),
        Id => json!(value.as_str().filter(|id| !id.is_empty())?),
    };
    Some((name.to_string(), value))
}

/// Chromium's name for a setting.
pub fn pref(name: &str) -> Option<String> {
    let named = |pref: &str| TABLE.iter().any(|(p, _, _)| *p == pref);
    match name.strip_prefix(OTHER) {
        Some(pref) => (!is_elsewhere(pref) && !named(pref)).then(|| pref.into()),
        None => TABLE.iter().find(|(_, n, _)| *n == name).map(|(p, _, _)| p.to_string()),
    }
}

/// The preference and its value. `now` is what it's set to here. Some values mean the same in a record, such as opening certain pages at
/// startup, and then this browser's stays. `None` if this browser can't use it.
pub fn to_pref(name: &str, value: &Value, now: Option<&Value>) -> Option<(String, Value)> {
    let pref = pref(name).filter(|_| !value.is_null())?;
    let Some((_, _, how)) = TABLE.iter().find(|(_, n, _)| *n == name) else { return Some((pref, value.clone())) };
    let new = match how {
        Flag => json!(value.as_bool()?),
        Number(yes, no, _) => {
            let is = match value.as_str() {
                Some("restore") if name == "startup" => true,
                Some("new") if name == "startup" => false,
                _ if name == "startup" => return None,
                _ => value.as_bool()?,
            };
            json!(if is { yes } else { no })
        }
        Tags => {
            let tags = texts(value)?;
            if tags.is_empty() || tags.iter().any(|t| t.is_empty() || t.contains(',')) {
                return None;
            }
            json!(tags.join(","))
        }
        List => json!(texts(value)?),
        Id => json!(value.as_str().filter(|id| !id.is_empty())?),
    };
    let same = now.filter(|now| to_record(&pref, now).is_some_and(|(_, v)| v == *value)).cloned();
    Some((pref, same.unwrap_or(new)))
}

fn texts(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_survive() {
        let all = [
            ("session.restore_on_startup", json!(1), "startup", json!("restore")),
            ("session.restore_on_startup", json!(5), "startup", json!("new")),
            ("profile.cookie_controls_mode", json!(1), "block-third-party-cookies", json!(true)),
            ("profile.cookie_controls_mode", json!(2), "block-third-party-cookies", json!(false)),
            ("translate.enabled", json!(false), "offer-translation", json!(false)),
            ("intl.selected_languages", json!("en-GB,en,hi"), "languages", json!(["en-GB", "en", "hi"])),
            ("spellcheck.dictionaries", json!(["en-GB"]), "spelling-languages", json!(["en-GB"])),
            ("extensions.pinned_extensions", json!(["b", "a"]), "pinned-extensions", json!(["b", "a"])),
            ("default_search_provider.guid", json!("a"), "default-search", json!("a")),
            ("bookmark_bar.show_on_all_tabs", json!(true), "x-chromium.bookmark_bar.show_on_all_tabs", json!(true)),
        ];
        for (pref, here, name, value) in all {
            assert_eq!(to_record(pref, &here), Some((name.into(), value.clone())));
            assert_eq!(to_pref(name, &value, None), Some((pref.into(), here)));
        }
    }

    #[test]
    fn what_means_the_same_stays() {
        // Opens certain pages at startup, and an older way to say that cookies are allowed.
        for (pref, here) in [("session.restore_on_startup", json!(4)), ("session.restore_on_startup", json!(6)), ("profile.cookie_controls_mode", json!(0))] {
            let (name, value) = to_record(pref, &here).unwrap();
            assert_eq!(to_pref(&name, &value, Some(&here)), Some((pref.into(), here)));
        }
        assert_eq!(to_pref("startup", &json!("restore"), Some(&json!(4))).unwrap().1, json!(1));
    }

    #[test]
    fn what_it_cannot_use_is_refused() {
        let bad = [
            ("startup", json!("sometimes")), ("startup", json!(true)), ("https-only", json!("yes")), ("languages", json!([])), ("languages", json!(["en,de"])),
            ("languages", json!("en")), ("spelling-languages", json!([1])), ("from-a-newer-app", json!(1)), ("x-tangent-devtools", json!(1)),
            // These have names of their own, and two records for one preference would fight.
            ("x-chromium.translate.enabled", json!(true)), ("x-chromium.default_search_provider.guid", json!("a")), ("x-chromium.a", Value::Null),
        ];
        for (name, value) in bad {
            assert_eq!(to_pref(name, &value, None), None, "{name} {value}");
        }
        assert_eq!(to_record("translate.enabled", &json!("yes")), None);
        assert_eq!(to_record("default_search_provider.guid", &json!("")), None); // nobody chose one
    }
}
