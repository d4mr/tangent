//! A space host publishes one record for this device. Only an explicit
//! space deletion or a committed profile move retires the previous record.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error, Key};
use url::Url;

use crate::Bridge;

pub fn shareable(url: &str) -> bool {
    url.len() <= 8192 && !url.chars().any(char::is_control) && Url::parse(url).is_ok_and(|u| {
        matches!(u.scheme(), "http" | "https") && u.has_host() && u.username().is_empty() && u.password().is_none()
    })
}

// Keep the pages and the user's labels first. Reserve space for the record
// envelope and padding. Normal profiles retain every icon. When even the
// small thumbnails do not fit, keep them in strip order within the budget.
fn fit(mut tabs: Vec<Value>) -> Result<Value, Error> {
    let mut icons = Vec::new();
    for tab in &mut tabs {
        for page in pages_mut(tab) {
            if !page["url"].as_str().is_some_and(shareable) {
                return Err(Error::Broken("invalid open tab address"));
            }
            icons.push(page.as_object_mut().unwrap().remove("favicon"));
        }
    }
    let mut value = json!({"tabs": tabs});
    let mut left = (248 * 1024usize).saturating_sub(value.to_string().len());
    for (tab, icon) in value["tabs"].as_array_mut().unwrap().iter_mut().flat_map(pages_mut).zip(icons) {
        if let Some(icon) = icon.and_then(|v| v.as_str().map(str::to_owned)) {
            let size = icon.len() + r#","favicon":"""#.len();
            if size <= left {
                tab["favicon"] = Value::String(icon);
                left -= size;
            }
        }
    }
    Ok(value)
}

fn pages_mut(tab: &mut Value) -> &mut [Value] {
    if tab["tabs"].is_array() { tab["tabs"].as_array_mut().unwrap() } else { std::slice::from_mut(tab) }
}

/// Called for a committed catalog change, including on startup. Never
/// interpret the absence of a loaded host or a mapping as a deletion.
pub fn retire(engine: &mut Engine, now: i64) -> Result<(), Error> {
    let device = engine.session().device.id.text();
    for profile in engine.list("profile", "")? {
        for record in engine.list("tabs", &profile.key.name)? {
            if record.key.part(0) != device { continue; }
            let Some(space) = engine.get(&Key::new("space", "", record.key.part(1)))? else { continue };
            if space.deleted || space.value.as_ref().and_then(|v| v["profile"].as_str()).is_some_and(|p| p != record.key.profile) {
                engine.delete(record.key, now)?;
            }
        }
    }
    Ok(())
}

/// False means the profile or space has not joined yet. The caller keeps
/// the latest list until its owner is known.
pub fn report(engine: &mut Engine, bridge: &Bridge, local: &str, space: &str, tabs: Vec<Value>, now: i64) -> Result<bool, Error> {
    let (Some(profile), Some(space)) = (bridge.shared(engine, "profile", local)?, bridge.shared(engine, "space", space)?) else { return Ok(false) };
    let Some(record) = engine.get(&Key::new("space", "", &space))? else { return Ok(false) };
    if record.deleted { return Ok(true); }
    if record.value.is_none_or(|v| v["profile"] != profile) { return Ok(false); }
    write(engine, &profile, &space, fit(tabs)?, now)?;
    Ok(true)
}

fn write(engine: &mut Engine, profile: &str, space: &str, value: Value, now: i64) -> Result<(), Error> {
    let device = engine.session().device.id.text();
    let key = Key::of("tabs", profile, &[&device, space]);
    if engine.get(&key)?.and_then(|r| r.value).as_ref() != Some(&value) {
        engine.replace(key, value, now)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tangent_sync::crypto::Master;
    use tangent_sync::wire::Bytes;
    use tangent_sync::{Choice, Device, Session};

    #[test]
    fn labels_and_split_views_survive_an_icon_budget() {
        let page = json!({"url":"https://example.test/", "title":"One", "label":"Read", "favicon":"x".repeat(5462)});
        let mut tabs = vec![page.clone(); 498];
        tabs.push(json!({"split":"stacked","share":3250,"tabs":[page,page]}));
        let value = fit(tabs).unwrap();
        assert!(value.to_string().len() <= 248 * 1024);
        assert!(value["tabs"][0]["favicon"].is_string());
        assert_eq!(value["tabs"][498]["tabs"][1]["label"], "Read");
        assert_eq!(value["tabs"][498]["share"], 3250);
        for url in ["file:///x", "https://user:secret@example.test/", "https://u@example.test/", &format!("https://e.test/{}", "a".repeat(8200))] {
            assert!(fit(vec![json!({"tabs":[{"url":url}]})]).is_err());
        }
    }

    #[test]
    fn only_moves_and_deletions_retire_our_own_tabs() {
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: vec![] };
        let choice = Choice { kinds: ["profile", "space", "tabs"].map(String::from).into(), ..Default::default() };
        let mut e = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
        let device = e.session().device.id.text();
        let key = |id: &str, space: &str| Key::of("tabs", "home", &[id, space]);
        let value = json!({"tabs":[{"url":"https://example.test/"}]});
        e.edit(Key::new("profile", "", "home"), json!({"title":"Home"}), 1).unwrap();
        for space in ["moved", "deleted", "unknown", "loaded"] {
            write(&mut e, "home", space, value.clone(), 2).unwrap();
            write(&mut e, "home", space, value.clone(), 4).unwrap();
            assert_eq!(e.get(&key(&device, space)).unwrap().unwrap().time, 2);
            e.replace(key("peer", space), value.clone(), 4).unwrap();
        }
        e.edit(Key::new("space", "", "moved"), json!({"profile":"work"}), 5).unwrap();
        e.edit(Key::new("space", "", "loaded"), json!({"profile":"home"}), 5).unwrap();
        e.delete(Key::new("space", "", "deleted"), 5).unwrap();
        retire(&mut e, 6).unwrap();
        for space in ["moved", "deleted", "unknown", "loaded"] {
            assert_eq!(e.get(&key(&device, space)).unwrap().unwrap().deleted, matches!(space, "moved" | "deleted"));
            assert_eq!(e.get(&key("peer", space)).unwrap().unwrap().value.as_ref(), Some(&value));
        }
    }
}
