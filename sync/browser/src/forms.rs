//! Stored autocomplete suggestions only. A field and its value form the
//! encrypted record key. Do not persist either in a browser mapping table.
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tangent_sync::{Engine, Error, Key};

const RETENTION: i64 = 400 * 86_400_000;

fn valid(name: &str) -> bool {
    let Some((field, value)) = name.split_once('\n') else {
        return false;
    };
    matches!(
        field,
        "name"
            | "given-name"
            | "family-name"
            | "first_name"
            | "last_name"
            | "organization"
            | "company"
            | "city"
            | "state"
            | "country"
            | "postal-code"
            | "zip"
            | "street-address"
            | "address"
            | "email"
            | "tel"
            | "phone"
    ) && !value.is_empty()
        && value.len() <= 1024
        && !value.chars().any(char::is_control)
}

pub fn exchange(
    engine: &mut Engine,
    local: &str,
    shared: &str,
    model: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<(), Error> {
    let incoming = engine.arrived(&["form"], shared)?;
    let Some(values) = model["rows"].as_object() else {
        if !incoming.is_empty() {
            actions.push(json!({"part":"form","id":local,"refresh":true}));
        }
        return Ok(());
    };
    let mut remove = Vec::new();
    let mut set = json!({});
    let mut confirmed = Vec::new();
    let mut names: BTreeSet<_> = values.keys().map(String::as_str).collect();
    let removed: BTreeSet<_> = model["removed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    names.extend(&removed);
    names.extend(incoming.iter().map(|r| r.key.name.as_str()));
    for name in names {
        let key = Key::new("form", shared, name);
        let record = engine.get(&key)?;
        if !valid(name) {
            confirmed.extend(record);
            continue;
        }
        let here = values.get(name).and_then(Value::as_i64);
        let there = record
            .as_ref()
            .and_then(|r| r.value.as_ref())
            .and_then(|v| v["used"].as_i64())
            .filter(|v| (now - RETENTION..=now).contains(v))
            .map(|v| v / 1000 * 1000);
        let deletion = record.as_ref().filter(|r| r.deleted).map(|r| r.time);
        if removed.contains(name) && here.is_none() && there.is_some() {
            engine.delete(key, now)?;
        } else if let Some(at) = here
            && deletion.is_some_and(|when| when >= at)
        {
            remove.push(name);
        } else if let Some(at) = here
            && (now - RETENTION..=now).contains(&at)
            && Some(at) > there
        {
            // Its 400 days count from when it was used, and so does which is later.
            engine.edit(key, json!({"used":at}), at)?;
        } else if there > here {
            set[name] = json!(there);
        } else {
            confirmed.extend(record);
        }
    }
    if !confirmed.is_empty() {
        engine.applied(&confirmed)?;
    }
    if !remove.is_empty() || set != json!({}) || !removed.is_empty() {
        actions.push(json!({"part":"form","id":local,"set":set,"remove":remove}));
    }
    Ok(())
}

#[test]
fn only_known_contact_fields() {
    assert!(valid("city\nBergen"));
    for key in [
        "password\nsample",
        "token\nsample",
        "email\na\nb",
        "tel\n",
        "unknown\nvalue",
    ] {
        assert!(!valid(key));
    }
}
