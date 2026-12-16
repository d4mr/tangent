//! Chrome storage.sync is a map of JSON values. Null is a value, while a
//! removal is a distinct operation. Only keyed fingerprints of browser
//! readbacks go in our table. The engine stores the actual records sealed.
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tangent_sync::{Engine, Error, Key};

const KIND: &str = "extension-data";

pub fn exchange(
    engine: &mut Engine,
    local: &str,
    shared: &str,
    model: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<(), Error> {
    let Some(installed) = model.as_object() else {
        return Ok(());
    };
    let incoming = engine.arrived(&[KIND], shared)?;
    let mut done = Vec::new();
    for (id, data) in installed {
        let Some(values) = data["values"].as_object() else {
            continue;
        };
        if id.len() != 32 || !id.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
            continue;
        }
        let removed: BTreeSet<_> = data["removed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut names: BTreeSet<_> = values.keys().map(String::as_str).collect();
        names.extend(&removed);
        for record in &incoming {
            if let Some((owner, name)) = record.key.name.split_once('\n')
                && owner == id
            {
                names.insert(name);
            }
        }
        let mut set = serde_json::Map::new();
        let mut remove = Vec::new();
        for name in names {
            if name.contains('\n') || name.len() > 8192 {
                continue;
            }
            let key = Key::of(KIND, shared, &[id, name]);
            let record = engine.get(&key)?;
            let local_value = values.get(name);
            let remote = record
                .as_ref()
                .and_then(|r| r.value.as_ref())
                .and_then(|v| v.get("data"));
            let master = &engine.session().master;
            let identity = key.id(master).0;
            let current = local_value.map(|v| {
                Key::of(
                    "browser-storage-readback",
                    shared,
                    &[id, name, &v.to_string()],
                )
                .id(master)
                .0
            });
            let prior: Option<[u8; 16]> = engine
                .db()
                .query_row(
                    "SELECT digest FROM browser_storage WHERE id = ?",
                    [identity],
                    |row| row.get(0),
                )
                .optional()?;
            if local_value == remote {
                if let Some(r) = record {
                    done.push(r);
                }
            } else if local_value.is_none() && removed.contains(name) {
                engine.delete(key, now)?;
            } else if let Some(value) = local_value
                && (record.is_none() || (prior.is_some() && prior != current))
            {
                engine.replace(key, json!({"data":value}), now)?;
            } else {
                match remote {
                    Some(value) if value.to_string().len() + name.len() <= 8192 => {
                        set.insert(name.to_owned(), value.clone());
                    }
                    None if record.as_ref().is_some_and(|r| r.deleted) => remove.push(name),
                    _ => (),
                }
                continue;
            }
            if current != prior {
                if let Some(digest) = current {
                    engine.db().execute(
                        "INSERT OR REPLACE INTO browser_storage VALUES(?,?)",
                        params![identity, digest],
                    )?;
                } else {
                    engine
                        .db()
                        .execute("DELETE FROM browser_storage WHERE id = ?", [identity])?;
                }
            }
        }
        if !set.is_empty() || !remove.is_empty() || !removed.is_empty() {
            actions.push(
                json!({"part":"extension-data","id":local,"key":id,"set":set,"remove":remove}),
            );
        }
    }
    if !done.is_empty() {
        engine.applied(&done)?;
    }
    Ok(())
}
