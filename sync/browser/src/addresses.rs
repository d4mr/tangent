//! Local address profiles only. The engine handles the Chromium field mapping
//! and encrypted record. Persist just a progress number after model readback.
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tangent_sync::{Engine, Error};
use tangent_sync_chromium::{Bridge, Entity, Type, types};

const KIND: Type = Type::Addresses;
type Rows = BTreeMap<String, Value>;

#[derive(Default)]
pub struct Addresses {
    started: bool,
    stored: Option<i64>,
    waiting: Option<Batch>,
    seen: HashMap<String, [u8; 32]>,
    // Those the browser can't store. Offered again when anything changes.
    declined: HashMap<String, Value>,
}

struct Batch {
    number: i64,
    wanted: Rows,
    before: Rows,
}

/// Chromium adds what follows from the rest, such as a given name.
fn holds(row: &Value, wanted: &Value) -> bool {
    let fields = wanted.as_object().into_iter().flatten();
    fields.into_iter().all(|(key, value)| row[key] == *value)
}

impl Addresses {
    fn save(&mut self, engine: &Engine, profile: &str, number: i64) -> Result<(), Error> {
        if self.stored != Some(number) {
            engine.db().execute(
                "INSERT OR REPLACE INTO browser_addresses VALUES(?,?)",
                params![profile, number],
            )?;
            self.stored = Some(number);
        }
        Ok(())
    }

    /// Takes over what the browser did with the last batch. An address that the
    /// person changed meanwhile keeps their change, which is sent next.
    fn settle(
        &mut self,
        bridge: &mut Bridge,
        engine: &mut Engine,
        profile: &str,
        batch: Batch,
        model: &Value,
        rows: &Rows,
    ) -> Result<(), Error> {
        let applied = model["number"].as_i64() == Some(batch.number);
        let mut refused = vec![];
        for (id, value) in batch.wanted {
            let now = rows.get(&id);
            let done = match now {
                Some(row) => !value.is_null() && holds(row, &value),
                None => value.is_null(),
            };
            if applied && done {
                continue;
            }
            refused.push(KIND.hash(&id));
            if applied && now == batch.before.get(&id) {
                self.declined.insert(id, value);
            }
        }
        bridge.refused(engine, profile, KIND, &refused)?;
        self.save(engine, profile, batch.number)?;
        self.seen.clear();
        Ok(())
    }

    /// Returns whether the profile waits to be joined.
    pub fn exchange(
        &mut self,
        bridge: &mut Bridge,
        engine: &mut Engine,
        profile: &str,
        model: &Value,
        at: i64,
        actions: &mut Vec<Value>,
    ) -> Result<bool, Error> {
        // Nothing while the browser is still reading or writing them.
        let Ok(rows) = serde_json::from_value::<Rows>(model["rows"].clone()) else {
            return Ok(false);
        };
        if !self.started {
            self.stored = engine
                .db()
                .query_row(
                    "SELECT number FROM browser_addresses WHERE profile=?",
                    [profile],
                    |r| r.get(0),
                )
                .optional()?;
            bridge.start(engine, profile, KIND, self.stored)?;
            self.started = true;
        }
        let batch = self.waiting.take();
        let settled = batch.is_some();
        if let Some(batch) = batch {
            self.settle(bridge, engine, profile, batch, model, &rows)?;
        }

        let mut changes = vec![];
        let mut next = HashMap::new();
        for (id, row) in &rows {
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
        let removed: Vec<&str> = model["removed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        for &id in removed.iter().filter(|id| !rows.contains_key(**id)) {
            changes.push(Entity {
                hash: KIND.hash(id),
                deleted: true,
                ..Default::default()
            });
        }
        let joined = bridge.joined(engine, profile, "address")?;
        if !changes.is_empty() || !joined {
            let committed = bridge.commit(engine, profile, KIND, changes, at)?;
            if !committed.later.is_empty() {
                return Ok(false);
            }
            if joined {
                if !settled {
                    self.declined.clear();
                }
                self.save(engine, profile, committed.number)?;
            }
        }
        let fewer = self.seen.is_empty() || self.seen.keys().any(|id| !rows.contains_key(id));
        self.seen = next;
        if !joined {
            return Ok(true);
        }
        if !removed.is_empty() {
            actions.push(json!({"part":"observedAddresses","id":profile}));
        }
        if fewer {
            let here: HashSet<String> = rows.keys().map(|id| KIND.hash(id)).collect();
            bridge.present(engine, profile, KIND, &here)?;
        }
        let updates = bridge.updates(engine, profile, KIND)?;
        let Some(number) = updates.number else {
            return Ok(false);
        };
        let by_hash: HashMap<_, _> = rows.keys().map(|id| (KIND.hash(id), id)).collect();
        let (mut wanted, mut refused) = (Rows::new(), vec![]);
        for update in updates.entities {
            let (id, row) = if update.deleted {
                let Some(id) = by_hash.get(&update.hash) else {
                    continue;
                };
                (id.to_string(), Value::Null)
            } else {
                let Some(id) = update.contents.text(15) else {
                    continue;
                };
                let mut row = types::read(KIND, &update.contents);
                let fields = row.as_object_mut().expect("read gives fields");
                fields.retain(|key, v| key != "x-chromium" && v.is_string());
                if fields.is_empty() || rows.get(id) == Some(&row) {
                    continue;
                }
                (id.to_string(), row)
            };
            if self.declined.get(&id) == Some(&row) {
                refused.push(update.hash);
            } else {
                wanted.insert(id, row);
            }
        }
        bridge.refused(engine, profile, KIND, &refused)?;
        if wanted.is_empty() {
            if refused.is_empty() {
                self.save(engine, profile, number)?;
            }
            return Ok(false);
        }
        self.declined.clear();
        actions.push(json!({"part":"address","id":profile,"number":number,"rows":wanted}));
        let before = rows
            .into_iter()
            .filter(|(id, _)| wanted.contains_key(id))
            .collect();
        self.waiting = Some(Batch {
            number,
            wanted,
            before,
        });
        Ok(false)
    }
}
