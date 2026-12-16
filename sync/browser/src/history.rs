//! HistoryService has local visit IDs. Match remote visits by URL and time,
//! and never interpret a truncated query as deletion.
use serde_json::{Value, json};
use std::collections::HashSet;
use tangent_sync::{Contents, Engine, Error, Key, record::visit_deleted};
use tangent_sync_chromium::types::id_from;

const WINDOW: i64 = 90 * 86_400_000;

fn entry(v: &Value) -> Option<(&str, i64)> {
    Some((v["url"].as_str()?, v["at"].as_i64()?))
}

pub fn exchange(
    engine: &mut Engine,
    local: &str,
    profile: &str,
    model: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<(), Error> {
    let incoming = engine.arrived(&["visit", "visits-deleted"], profile)?;
    let Some(rows) = model["rows"].as_array() else {
        if !incoming.is_empty() {
            actions.push(json!({"part":"history","id":local,"refresh":true}));
        }
        return Ok(());
    };
    let device = engine.session().device.id.text();
    let earliest = now - WINDOW;
    let mut deletes = engine.list("visits-deleted", profile)?;
    for event in model["removed"].as_array().into_iter().flatten() {
        let (Some(id), Some(when)) = (event["id"].as_str(), event["time"].as_i64()) else {
            continue;
        };
        let key = Key::new("visits-deleted", profile, id);
        if engine.get(&key)?.is_none() {
            engine.edit(key.clone(), event["value"].clone(), when.min(now))?;
            deletes.extend(engine.get(&key)?);
        }
    }
    let records = engine.list("visit", profile)?;
    let mut known = HashSet::new();
    for r in &records {
        if visit_deleted(r, &deletes) {
            engine.delete(r.key.clone(), now)?;
        } else if let Some(k) = r.value.as_ref().and_then(entry) {
            known.insert(k);
        }
    }
    let mut present = HashSet::new();
    let mut remove = vec![];
    for v in rows {
        let Some((url, at)) = entry(v) else { continue };
        if at < earliest || at > now {
            continue;
        }
        present.insert((url, at));
        let name = id_from(&["visit", &device, url, &at.to_string()]);
        let key = Key::new("visit", profile, &name);
        if !deletes.is_empty()
            && visit_deleted(&Contents::new(key.clone(), at, v.clone()), &deletes)
        {
            remove.push(json!({"url":url,"at":at}));
        } else if !known.contains(&(url, at)) && engine.get(&key)?.is_none() {
            engine.edit(
                key,
                json!({"url":url,"at":at,"title":v["title"],"device":device,"via":"other"}),
                now,
            )?;
        }
    }
    let mut done = vec![];
    let mut add = vec![];
    for r in incoming {
        if r.key.kind == "visits-deleted" && !remove.is_empty() {
            continue;
        }
        if r.key.kind == "visit"
            && !visit_deleted(&r, &deletes)
            && let Some(value) = &r.value
            && let Some((url, at)) = entry(value)
            && (earliest..=now).contains(&at)
            && (url.starts_with("https://") || url.starts_with("http://"))
            && !present.contains(&(url, at))
            && value["device"] != device
        {
            add.push(json!({"url":url,"at":at,"title":value["title"].as_str().unwrap_or("")}));
            continue;
        }
        done.push(r);
    }
    engine.applied(&done)?;
    actions.push(json!({"part":"history","id":local,"add":add,"remove":remove}));
    Ok(())
}
