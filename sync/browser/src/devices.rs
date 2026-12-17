//! Only the owning device publishes its tabs. Never treat a suspended space
//! as an empty one, or write another device's tabs into the local strip.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error, Key};
use tangent_sync_chromium::Bridge;

use crate::network::VERSION;

pub fn publish(
    engine: &mut Engine,
    bridge: &Bridge,
    snapshot: &Value,
    spaces: &[(String, Value)],
    now: i64,
) -> Result<(), Error> {
    let device = engine.session().device.id.text();
    let key = Key::new("device", "", &device);
    let info = json!({"title":"Tangent on Mac","platform":"macos","version":VERSION.trim()});
    if engine.get(&key)?.and_then(|r| r.value).as_ref() != Some(&info) {
        engine.edit(key, info, now)?;
    }
    for (local, row) in spaces {
        let Some(tabs) = snapshot["tabs"].get(local).and_then(Value::as_array) else {
            continue;
        };
        let Some(profile) = row["profile"].as_str() else {
            continue;
        };
        let (Some(home), Some(space)) = (
            bridge.shared(engine, "profile", profile)?,
            bridge.shared(engine, "space", local)?,
        ) else {
            continue;
        };
        let key = Key::new("tabs", &home, &format!("{device}\n{space}"));
        let value = json!({"tabs":tabs});
        if engine.get(&key)?.and_then(|r| r.value).as_ref() != Some(&value)
            && serde_json::to_vec(&value).is_ok_and(|v| v.len() < 240 * 1024)
        {
            engine.replace(key, value, now)?;
        }
    }
    Ok(())
}

/// A device is established this long after it first signed in (section 6.1).
pub const ESTABLISHED: i64 = 7 * 24 * 60 * 60 * 1000;

/// The computer's name, as the server takes it: 1 to 100 characters, none of
/// them invisible or private.
pub fn name(computer: &str) -> String {
    let hidden = |c: &char| {
        c.is_control()
            || matches!(*c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{e000}'..='\u{f8ff}'
                | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..)
    };
    let mut name = String::new();
    let mut units = 0;
    for c in computer.chars().filter(|c| !hidden(c)) {
        // The server counts as JavaScript does.
        units += c.len_utf16();
        if units > 100 {
            break;
        }
        name.push(c);
    }
    match name.trim() {
        "" => "Tangent on Mac".into(),
        name => name.into(),
    }
}

// Read the current account records on demand, not on every browser tick.
pub fn list(engine: &mut Engine, mut devices: Vec<Value>) -> Result<Value, Error> {
    for profile in engine.list("profile", "")? {
        let home = &profile.key.name;
        let records = engine.list("tabs", home)?;
        for record in records {
            let Some(device) = devices
                .iter_mut()
                .find(|d| d["id"] == record.key.part(0) && d["current"] == false)
            else {
                continue;
            };
            let Some(space) = engine
                .get(&Key::new("space", "", record.key.part(1)))?
                .and_then(|s| s.value)
                .filter(|s| s["profile"] == *home)
            else {
                continue;
            };
            let Some(value) = record.value else { continue };
            for tab in value["tabs"].as_array().into_iter().flatten() {
                let Some(url) = tab["url"]
                    .as_str()
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                else {
                    continue;
                };
                device["tabs"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"space":space["title"],"title":tab["title"],"url":url}));
            }
        }
        engine.applied(&engine.arrived(&["tabs"], home)?)?;
    }
    engine.applied(&engine.arrived(&["device"], "")?)?;
    Ok(json!({"devices":devices}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_name_is_one_the_server_takes() {
        assert_eq!(name(" Ada’s MacBook Pro \n"), "Ada’s MacBook Pro");
        // The joined emoji falls apart, and Apple's logo is a private character.
        assert_eq!(name("\u{f8ff} 👩\u{200d}💻 आदा"), "👩💻 आदा");
        for empty in ["", " \t", "\u{200b}\u{202e}"] {
            assert_eq!(name(empty), "Tangent on Mac");
        }
        for long in ["x".repeat(300), "🙂".repeat(300)] {
            assert_eq!(name(&long).encode_utf16().count(), 100);
        }
    }
}
