//! Chrome storage.sync is a map of JSON values. Null is a value, while a
//! removal is a distinct operation. Only keyed fingerprints of browser
//! readbacks go in our table. The engine stores the actual records sealed.
use crate::receipts::{Receipt, Receipts};
use rusqlite::params;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use tangent_sync::{Engine, Error, Key};

const KIND: &str = "extension-data";

fn key(shared: &str, id: &str, name: &str) -> Option<Key> {
    let fits = !name.contains('\n') && name.len() <= 8192;
    fits.then(|| Key::of(KIND, shared, &[id, name]))
}

/// The ones whose data here was never compared with the account's. What they
/// have isn't an edit: after installing one, that's what it starts with.
fn unknown<'m>(
    engine: &Engine,
    shared: &str,
    extras: &Value,
    storage: &'m Map<String, Value>,
) -> Result<BTreeSet<&'m str>, Error> {
    let db = engine.db();
    let mut find = db.prepare_cached("SELECT id FROM browser_extensions WHERE profile = ?")?;
    let known = find.query_map([shared], |r| r.get(0))?;
    let mut known = known.collect::<Result<BTreeSet<String>, _>>()?;
    if let Some(installed) = extras["extension"].as_object() {
        for id in known.iter().filter(|id| !installed.contains_key(*id)) {
            db.execute(
                "DELETE FROM browser_extensions WHERE profile = ? AND id = ?",
                params![shared, id],
            )?;
        }
        known.retain(|id| installed.contains_key(id));
    }
    let new = storage.keys().filter(|id| !known.contains(*id));
    Ok(new.map(String::as_str).collect())
}

pub fn exchange(
    engine: &mut Engine,
    local: &str,
    shared: &str,
    extras: &Value,
    now: i64,
    actions: &mut Vec<Value>,
) -> Result<(), Error> {
    let Some(storage) = extras["storage"].as_object() else {
        return Ok(());
    };
    if !engine.choice().kinds.contains(KIND) {
        return Ok(());
    }
    Receipts::prepare(engine)?;
    let receipts = Receipts(KIND, shared);
    let new = unknown(engine, shared, extras, storage)?;
    let waits = !new.is_empty() && engine.must_read_everything(now)?;
    if !waits {
        let mut own = vec![];
        for id in &new {
            for (name, v) in storage[*id]["values"].as_object().into_iter().flatten() {
                if let Some(key) = key(shared, id, name) {
                    receipts.seen(engine, &key.name, &key.name, v)?;
                    own.push((key, json!({"data":v}), now));
                }
            }
        }
        if !own.is_empty() {
            engine.join(own, now)?;
        }
        for id in &new {
            engine.db().execute(
                "INSERT INTO browser_extensions VALUES (?, ?)",
                params![shared, id],
            )?;
        }
    }
    let incoming = engine.arrived(&[KIND], shared)?;
    let mut done = vec![];
    for (id, data) in storage {
        let Some(values) = data["values"].as_object() else {
            continue;
        };
        if id.len() != 32
            || !id.bytes().all(|b| (b'a'..=b'p').contains(&b))
            || waits && new.contains(id.as_str())
        {
            continue;
        }
        let removed = data["removed"].as_array().into_iter().flatten();
        let removed: BTreeSet<_> = removed.filter_map(Value::as_str).collect();
        let mut names: BTreeSet<_> = values.keys().map(String::as_str).collect();
        names.extend(&removed);
        names.extend(incoming.iter().filter_map(|record| {
            let (owner, name) = record.key.name.split_once('\n')?;
            (owner == id).then_some(name)
        }));
        let (mut set, mut remove) = (Map::new(), vec![]);
        for name in names {
            let Some(key) = key(shared, id, name) else {
                continue;
            };
            let (place, here) = (key.name.clone(), values.get(name));
            let record = engine.get(&key)?;
            let there = record.as_ref().and_then(|r| r.value.as_ref());
            let there = there.and_then(|v| v.get("data")).cloned();
            let receipt = receipts.get(engine, &place)?;
            let digest = Some(receipts.digest(engine, &place, here));
            let known = receipt.is_some();
            let Receipt { seen, given, .. } = receipt.unwrap_or_default();
            // What sync removes is reported like any other removal.
            let went = known && digest != given && removed.contains(name);
            if here == there.as_ref() {
                done.extend(record);
            } else if let Some(v) = here
                && (digest != seen && digest != given || record.is_none())
            {
                engine.replace(key, json!({"data":v}), now)?;
            } else if here.is_none() && went {
                engine.delete(key, now)?;
            } else {
                let fits = |v: &Value| v.to_string().len() + name.len() <= 8192;
                if there.as_ref().is_some_and(|v| !fits(v)) {
                    continue;
                }
                let given = Some(receipts.digest(engine, &place, there.as_ref()));
                let receipt = Receipt {
                    seen: digest,
                    given,
                    ..Default::default()
                };
                receipts.put(engine, &place, &receipt)?;
                match there {
                    Some(v) => _ = set.insert(name.to_owned(), v),
                    None => remove.push(name),
                }
                continue;
            }
            match here {
                Some(v) if digest != seen || given.is_some() => {
                    receipts.seen(engine, &place, &place, v)?;
                }
                None if known => receipts.forget(engine, &place)?,
                _ => (),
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
