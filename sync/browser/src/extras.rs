//! Profile-owned dictionary and installed extension settings. A remote
//! extension record alone is never authority to install code on this Mac.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error};
use tangent_sync_chromium::Bridge;

pub fn exchange(
    bridge: &mut Bridge,
    engine: &mut Engine,
    profile: &str,
    model: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<bool, Error> {
    let mut join = false;
    for part in ["word", "extension"] {
        let Some(entries) = model[part].as_object() else {
            continue;
        };
        if part == "word" {
            for name in model["removedWords"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if !entries.contains_key(name) {
                    bridge.removed(engine, profile, part, name, now)?;
                }
            }
        }
        bridge.offer(
            engine,
            profile,
            part,
            entries
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            now,
        )?;
        if !bridge.joined(engine, profile, part)? {
            join = true;
            continue;
        }
        if part == "word"
            && model["removedWords"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        {
            actions.push(json!({"part":"observedWords","id":profile}));
        }
        for given in bridge.take(engine, profile, part)? {
            let key = given.local.as_ref().unwrap_or(&given.name);
            let current = entries.get(key);
            let desired = if part == "word" {
                if key.is_empty()
                    || key.len() > 99
                    || key.chars().any(char::is_control)
                    || given.value.as_ref().is_some_and(|v| v != true)
                {
                    bridge.passed(engine, profile, part, &given)?;
                    continue;
                }
                given.value.clone()
            } else {
                let Some(existing) = current else {
                    bridge.passed(engine, profile, part, &given)?;
                    continue;
                };
                let Some(remote) = given.value.as_ref().filter(|v| v["store"] == "chrome") else {
                    bridge.passed(engine, profile, part, &given)?;
                    continue;
                };
                let mut next = existing.clone();
                for field in ["pinned", "enabled"] {
                    if existing[field].is_boolean() && remote[field].is_boolean() {
                        next[field] = remote[field].clone();
                    }
                }
                Some(next)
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
