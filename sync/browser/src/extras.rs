//! Profile-owned models outside PrefService. Remote values have to fit the
//! native model, and only an explicit local reset produces a deletion.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error, Key};
use tangent_sync_chromium::Bridge;

pub fn zoom(value: &Value) -> bool {
    value.as_u64().is_some_and(|v| (25..=500).contains(&v))
}

fn text(value: &Value, max: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| !s.trim().is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

fn supported(part: &str, key: &str, value: Option<&Value>) -> bool {
    match part {
        "word" => {
            !key.is_empty()
                && key.len() <= 99
                && !key.chars().any(char::is_control)
                && value.is_none_or(|v| v == true)
        }
        "site-setting/zoom" => {
            key.strip_prefix("zoom\n").is_some_and(|host| {
                !host.is_empty()
                    && host.len() <= 253
                    && host
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            }) && value.is_none_or(zoom)
        }
        "search" => value.is_none_or(|v| {
            text(&v["keyword"], 256)
                && text(&v["title"], 256)
                && text(&v["url"], 8192)
                && v["url"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("https://") && s.contains("{searchTerms}"))
        }),
        "permission" => {
            let mut fields = key.split('\n');
            matches!(
                fields.next(),
                Some("notifications" | "camera" | "microphone")
            ) && fields
                .next()
                .is_some_and(|s| s.starts_with("https://") && s.len() <= 2048)
                && fields.next() == Some("*")
                && fields.next().is_none()
                && value.is_none_or(|v| matches!(v["state"].as_str(), Some("allow" | "block")))
        }
        "extension" => {
            key.len() == 32
                && key.bytes().all(|b| matches!(b, b'a'..=b'p'))
                && value.is_none_or(|v| v["store"] == "chrome")
        }
        _ => false,
    }
}

fn version(value: &Value) -> Option<Vec<u32>> {
    let parts = value["version"].as_str()?.split('.');
    parts.map(|p| p.parse().ok()).collect()
}

pub fn exchange(
    bridge: &mut Bridge,
    engine: &mut Engine,
    profile: &str,
    model: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<bool, Error> {
    let mut join = false;
    for part in [
        "word",
        "extension",
        "site-setting/zoom",
        "permission",
        "search",
    ] {
        let Some(entries) = model[part].as_object() else {
            continue;
        };
        let removed = model["removed"][part].as_array();
        for name in removed.into_iter().flatten().filter_map(Value::as_str) {
            if !entries.contains_key(name) && supported(part, name, None) {
                bridge.removed(engine, profile, part, name, now)?;
            }
        }
        let mut offered: Vec<(String, Value)> = entries
            .iter()
            .filter(|(k, v)| supported(part, k, Some(v)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if part == "extension"
            && let Some(shared) = bridge.shared(engine, "profile", profile)?
        {
            // Devices update at different times. The newest version counts, so
            // a device that is behind never takes it back.
            for (id, own) in &mut offered {
                let key = Key::new("extension", &shared, id);
                if let Some(theirs) = engine.get(&key)?.and_then(|r| r.value)
                    && version(&theirs) > version(own)
                {
                    own["version"] = theirs["version"].clone();
                }
            }
        }
        bridge.offer(engine, profile, part, offered, now)?;
        if !bridge.joined(engine, profile, part)? {
            join = true;
            continue;
        }
        if removed.is_some_and(|a| !a.is_empty()) {
            actions.push(json!({"part":"observedExtra","id":profile,"key":part}));
        }
        for given in bridge.take(engine, profile, part)? {
            let key = given.local.as_ref().unwrap_or(&given.name);
            let current = entries.get(key);
            if !supported(part, key, given.value.as_ref()) {
                bridge.passed(engine, profile, part, &given)?;
                continue;
            }
            let desired = match (part, given.value.as_ref()) {
                ("extension", Some(remote)) => {
                    // The browser gets a new one from the store by its ID, and
                    // only then offers the fields that can be changed here.
                    let mut next = current
                        .cloned()
                        .unwrap_or(json!({"store":"chrome","version":remote["version"]}));
                    for field in ["pinned", "enabled"] {
                        if next[field].is_boolean() && remote[field].is_boolean() {
                            next[field] = remote[field].clone();
                        }
                    }
                    Some(next)
                }
                ("search", Some(v)) => {
                    Some(json!({"title":v["title"],"keyword":v["keyword"],"url":v["url"]}))
                }
                ("permission", Some(v)) => Some(json!({"state":v["state"]})),
                _ => given.value.clone(),
            };
            if current == desired.as_ref() {
                bridge.taken(engine, profile, part, &given.name, key, Some(given.time))?;
            } else {
                if given.local.is_none() {
                    bridge.taken(engine, profile, part, &given.name, key, None)?;
                }
                actions.push(json!({"part":part,"id":profile,"key":key,"value":desired}));
            }
        }
    }
    Ok(join)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unrepresentable_site_values() {
        let host = "zoom\nexample.org";
        assert!(supported("site-setting/zoom", host, Some(&json!(125))));
        assert!(!supported("site-setting/zoom", host, Some(&json!(501))));
        assert!(!supported(
            "site-setting/zoom",
            "zoom\nexample.org/path",
            None
        ));
        assert!(!supported(
            "permission",
            "camera\n*\n*",
            Some(&json!({"state":"allow"}))
        ));
        assert!(!supported(
            "permission",
            "usb\nhttps://example.org\n*",
            None
        ));
        let id = "abcdefghijklmnopabcdefghijklmnop";
        assert!(supported("extension", id, None));
        assert!(supported("extension", id, Some(&json!({"store":"chrome"}))));
        assert!(!supported("extension", id, Some(&json!({"store":"else"}))));
        assert!(!supported("extension", "../../evil", None));
        let is = |v: &str| version(&json!({"version":v}));
        assert!(is("1.10") > is("1.9.5") && is("1.0") > is("") && is("") == None);
        assert!(!supported(
            "search",
            "id",
            Some(&json!({"keyword":"q","title":"Q","url":"file:///{searchTerms}"}))
        ));
    }
}
