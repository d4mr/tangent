//! Local address profiles only. The engine handles the Chromium field mapping
//! and encrypted record. Persist just a progress number after model readback.
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use std::collections::HashMap;
use tangent_sync::{Engine, Error};
use tangent_sync_chromium::{Bridge, Entity, Type, types};

const KIND: Type = Type::Addresses;

#[derive(Default)]
pub struct Addresses {
    started: bool,
    seen: HashMap<String, [u8; 32]>,
    pending: Option<(i64, Value)>,
}

fn save(engine: &Engine, profile: &str, number: i64) -> Result<(), Error> {
    engine.db().execute(
        "INSERT OR REPLACE INTO browser_addresses VALUES(?,?)",
        params![profile, number],
    )?;
    Ok(())
}

impl Addresses {
    pub fn exchange(
        &mut self,
        bridge: &mut Bridge,
        engine: &mut Engine,
        profile: &str,
        model: &Value,
        at: i64,
        actions: &mut Vec<Value>,
    ) -> Result<bool, Error> {
        let Some(rows) = model["rows"].as_object() else {
            return Ok(false);
        };
        if !self.started {
            let stored = engine
                .db()
                .query_row(
                    "SELECT number FROM browser_addresses WHERE profile=?",
                    [profile],
                    |r| r.get(0),
                )
                .optional()?;
            bridge.start(engine, profile, KIND, stored)?;
            self.started = true;
        }
        if let Some((number, batch)) = self.pending.take() {
            let applied = batch.as_object().unwrap().iter().all(|(id, value)| {
                if value.is_null() {
                    return !rows.contains_key(id);
                }
                rows.get(id)
                    .is_some_and(|row| value.as_object().unwrap().iter().all(|(k, v)| row[k] == *v))
            });
            if !applied {
                // A concurrent edit can invalidate a batch. Reconcile from the
                // last confirmed cursor instead of applying stale values.
                self.started = false;
                self.seen.clear();
                return Ok(false);
            }
            save(engine, profile, number)?;
            self.seen.clear();
        }

        let mut changes = Vec::new();
        let mut next = HashMap::new();
        for (id, row) in rows {
            let digest = types::digest(row);
            if self.seen.get(id) != Some(&digest) {
                let contents =
                    types::write(KIND, id, row).ok_or(Error::Broken("invalid address"))?;
                changes.push(Entity {
                    hash: KIND.hash(id),
                    contents,
                    ..Default::default()
                });
            }
            next.insert(id.clone(), digest);
        }
        let removed = model["removed"].as_array();
        for id in removed.into_iter().flatten().filter_map(Value::as_str) {
            if !rows.contains_key(id) {
                changes.push(Entity {
                    hash: KIND.hash(id),
                    deleted: true,
                    ..Default::default()
                });
            }
        }
        let joined = bridge.joined(engine, profile, "address")?;
        if !changes.is_empty() || !joined {
            let committed = bridge.commit(engine, profile, KIND, changes, at)?;
            if !committed.later.is_empty() {
                return Ok(false);
            }
            if joined {
                save(engine, profile, committed.number)?;
            }
        }
        self.seen = next;
        if !joined {
            return Ok(true);
        }
        if removed.is_some_and(|v| !v.is_empty()) {
            actions.push(json!({"part":"observedAddresses","id":profile}));
        }
        let updates = bridge.updates(engine, profile, KIND)?;
        if let Some(number) = updates.number {
            let mut batch = json!({});
            let by_hash: HashMap<_, _> = rows.keys().map(|id| (KIND.hash(id), id)).collect();
            for update in updates.entities {
                if update.deleted {
                    if let Some(id) = by_hash.get(&update.hash) {
                        batch[*id] = Value::Null;
                    }
                } else if let Some(id) = update.contents.text(15) {
                    let mut row = types::read(KIND, &update.contents);
                    row.as_object_mut()
                        .unwrap()
                        .retain(|key, v| key != "x-chromium" && v.is_string());
                    if row.as_object().is_some_and(|o| !o.is_empty()) && rows.get(id) != Some(&row)
                    {
                        batch[id] = row;
                    }
                }
            }
            if batch == json!({}) {
                save(engine, profile, number)?;
            } else {
                actions.push(json!({"part":"address","id":profile,"rows":batch}));
                self.pending = Some((number, batch));
            }
        }
        Ok(false)
    }
}
