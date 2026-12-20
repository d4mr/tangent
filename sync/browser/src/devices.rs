//! Only the owning device publishes its tabs. Never treat a suspended space
//! as an empty one, or write another device's tabs into the local strip.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error, Key};

use crate::network::VERSION;

pub fn publish(engine: &mut Engine, now: i64) -> Result<(), Error> {
    let device = engine.session().device.id.text();
    let key = Key::new("device", "", &device);
    let info = json!({"title":"Tangent on Mac","platform":"macos","version":VERSION.trim()});
    if engine.get(&key)?.and_then(|r| r.value).as_ref() != Some(&info) {
        engine.edit(key, info, now)?;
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

// Both the sheet and the sidebar read the same account records. Only the
// sidebar needs joined local bindings. The sheet can list an unloaded space.
pub fn list(engine: &mut Engine, mut devices: Vec<Value>, sidebar: bool) -> Result<Value, Error> {
    let mut groups = Vec::new();
    let places = if sidebar {
        let device = engine.session().device.id.text();
        let bridge = tangent_sync_chromium::Bridge::open(engine, &device, &tangent_sync_chromium::build())?;
        bridge.tab_spaces(engine)?
    } else {
        Vec::new()
    };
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
            if !sidebar {
                append_pages(&value, &space["title"], device["tabs"].as_array_mut().unwrap());
                continue;
            }
            let Some([_, local, profile]) = places.iter().find(|p| p[0] == record.key.part(1)) else { continue };
            if profile.is_empty() { continue; }
            let mut pages = Vec::new();
            append_pages(&value, &Value::Null, &mut pages);
            if !pages.is_empty() {
                groups.push(json!({"device":device["id"], "name":device["name"],
                    "space":local, "profile":profile, "pages":pages}));
            }
        }
        engine.applied(&engine.arrived(&["tabs"], home)?)?;
    }
    engine.applied(&engine.arrived(&["device"], "")?)?;
    if sidebar {
        Ok(json!({"groups":groups}))
    } else {
        Ok(json!({"devices":devices}))
    }
}

// The device list opens one URL at a time. Keep both members of a split in
// strip order and check each address independently, including older records.
fn append_pages(value: &Value, space: &Value, pages: &mut Vec<Value>) {
    for row in value["tabs"].as_array().into_iter().flatten() {
        let group = row["tabs"].as_array().map_or(std::slice::from_ref(row), Vec::as_slice);
        for page in group {
            let Some(url) = page["url"].as_str().filter(|u| tangent_sync_chromium::tabs::shareable(u)) else {
                continue;
            };
            let title = page["label"].as_str().filter(|s| !s.is_empty()).or_else(|| page["title"].as_str());
            let mut row = json!({"space":space,"title":title.unwrap_or(""),"url":url});
            if let Some(icon) = page["favicon"].as_str().filter(|s| s.len() <= 5462) {
                row["favicon"] = json!(icon);
            }
            pages.push(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_split_opens_as_individual_safe_pages() {
        let mut pages = Vec::new();
        append_pages(&json!({"tabs":[
            {"split":"stacked","tabs":[
                {"url":"https://one.test/","label":"Read","title":"One"},
                {"url":"http://two.test/","title":"Two"},
                {"url":"https://name:password@hidden.test/"}
            ]},
            {"url":"https://user@hidden.test/"},
            {"url":"file:///local"},
            {"url":"https://three.test/","title":"Three"}
        ]}), &json!("Work"), &mut pages);
        assert_eq!(pages, [
            json!({"url":"https://one.test/","title":"Read","space":"Work"}),
            json!({"url":"http://two.test/","title":"Two","space":"Work"}),
            json!({"url":"https://three.test/","title":"Three","space":"Work"}),
        ]);
    }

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
