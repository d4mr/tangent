//! BookmarkModel stores UUIDs and sibling order, but no Chromium Sync metadata.
//! Keep the account's positions per profile here. The number of the last change
//! is stored in the bookmark file itself, so an older or empty file is noticed
//! and gets back what it lost. Only the model observer can report a removal.
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tangent_sync::{Engine, Error, tree::between};
use tangent_sync_chromium::{Bridge, Entity, Message, Type, position, types};

const KIND: Type = Type::Bookmarks;
type Rows = BTreeMap<String, Value>;
type Positions = BTreeMap<String, (String, String)>;

#[derive(Default)]
pub struct Bookmarks {
    started: bool,
    waiting: Option<Batch>,
    seen: HashMap<String, [u8; 32]>,
    positions: Positions,
    // Rows that BookmarkModel can't store. Offered again when anything changes.
    declined: HashMap<String, [u8; 32]>,
}

struct Batch {
    number: i64,
    wanted: Rows,
    before: Rows,
    positions: Positions,
}

fn row(id: &str, value: &Value, order: &str) -> Result<Entity, Error> {
    let mut contents = Message::default();
    contents.add(10, id);
    contents.add(14, value["parent"].as_str().ok_or(Error::Broken("parent"))?);
    contents.add(11, value["title"].as_str().unwrap_or(""));
    if let Some(url) = value["url"].as_str() {
        contents.add(1, url);
        contents.add(15, 1);
    } else {
        contents.add(15, 2);
    }
    contents.add(16, position::write(position::from_order(order, id)));
    for (key, text) in value["meta"].as_object().into_iter().flatten() {
        let mut entry = Message::default();
        entry.add(1, key.as_str());
        entry.add(2, text.as_str().ok_or(Error::Broken("metadata"))?);
        contents.add(6, entry);
    }
    Ok(Entity {
        hash: KIND.hash(id),
        contents,
        ..Entity::default()
    })
}

fn native(m: &Message) -> Result<(String, Value, String), Error> {
    let bad = Error::Broken("invalid bookmark");
    let id = m.text(10).ok_or(Error::Broken("bookmark id"))?;
    let mut value = json!({"parent":m.text(14), "title":m.text(11).unwrap_or(""), "meta":{}});
    if let Some(url) = m.text(1) {
        value["url"] = json!(url);
    }
    for entry in m.messages(6) {
        if let (
            Some(key @ ("tangent.icon" | "tangent.split.layout" | "tangent.split.ratio")),
            Some(text),
        ) = (entry.text(1), entry.text(2))
        {
            value["meta"][key] = json!(text);
        }
    }
    let bytes = m.message(16).as_ref().and_then(position::read).ok_or(bad)?;
    Ok((id.into(), value, position::to_order(&bytes)))
}

fn ordered(positions: &Positions, rows: &Rows) -> BTreeMap<String, Vec<String>> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, (parent, _)) in positions {
        if rows.contains_key(id) {
            groups.entry(parent.clone()).or_default().push(id.clone());
        }
    }
    for ids in groups.values_mut() {
        ids.sort_by_key(|id| &positions[id].1);
    }
    groups
}

fn children(rows: &[(String, Value)]) -> BTreeMap<String, Vec<String>> {
    let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, row) in rows {
        if let Some(parent) = row["parent"].as_str() {
            result.entry(parent.into()).or_default().push(id.clone());
        }
    }
    result
}

impl Bookmarks {
    fn save(&self, engine: &Engine, profile: &str) -> Result<(), Error> {
        engine.db().execute(
            "INSERT OR REPLACE INTO browser_bookmarks VALUES (?, ?)",
            params![profile, json!(self.positions).to_string()],
        )?;
        Ok(())
    }

    /// Takes over what the browser did with the last batch. A row that the
    /// person changed meanwhile keeps their change, which is sent next.
    fn settle(
        &mut self,
        bridge: &mut Bridge,
        engine: &mut Engine,
        profile: &str,
        batch: Batch,
        model: &Value,
        rows: &[(String, Value)],
    ) -> Result<(), Error> {
        let applied = model["number"].as_i64() == Some(batch.number);
        let receipt: Option<Vec<(String, Value)>> = model
            .get("receipt")
            .map(|r| serde_json::from_value(r.clone()))
            .transpose()
            .map_err(|_| Error::Broken("bookmark receipt"))?;
        let entries = receipt.as_deref().unwrap_or(rows);
        let siblings = children(entries);
        let readback: Rows = entries.iter().cloned().collect();
        let mut positions = batch.positions;
        // Not the folders of spaces, which may have been made along with it.
        let moved: HashSet<String> = ordered(&positions, &readback)
            .into_iter()
            .filter(|(parent, ids)| {
                let here = siblings.get(parent).into_iter().flatten();
                !here.filter(|id| positions.contains_key(*id)).eq(ids)
            })
            .flat_map(|(_, ids)| ids)
            .collect();
        let mut refused = vec![];
        for (id, value) in &batch.wanted {
            let now = readback.get(id);
            let done = if value.is_null() {
                now.is_none()
            } else {
                now == Some(value) && !moved.contains(id)
            };
            if applied && done {
                continue;
            }
            refused.push(KIND.hash(id));
            if applied && now == batch.before.get(id) {
                let mark = types::digest(&json!([value, positions.get(id)]));
                self.declined.insert(id.clone(), mark);
            }
            match self.positions.get(id) {
                Some(old) => positions.insert(id.clone(), old.clone()),
                None => positions.remove(id),
            };
        }
        bridge.refused(engine, profile, KIND, &refused)?;
        self.positions = positions;
        self.save(engine, profile)?;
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
        let entries: Vec<(String, Value)> = serde_json::from_value(model["rows"].clone())
            .map_err(|_| Error::Broken("bookmark rows"))?;
        let mut rows: Rows = entries.iter().cloned().collect();
        if rows.len() != entries.len() {
            return Err(Error::Broken("duplicate bookmark"));
        }
        let groups = children(&entries);
        let removed: HashSet<&str> = model["removed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let mut number = model["number"].as_i64();
        if !self.started {
            let stored: Option<String> = engine
                .db()
                .query_row(
                    "SELECT positions FROM browser_bookmarks WHERE profile=?",
                    [profile],
                    |r| r.get(0),
                )
                .optional()?;
            self.positions = if bridge.start(engine, profile, KIND, number)? {
                stored
                    .and_then(|p| serde_json::from_str(&p).ok())
                    .unwrap_or_default()
            } else {
                Positions::new()
            };
            self.started = true;
        }
        let batch = self.waiting.take();
        let settled = batch.is_some();
        if let Some(batch) = batch {
            self.settle(bridge, engine, profile, batch, model, &entries)?;
        }
        let mut changes = vec![];
        let mut folders = vec![];
        let mut next = HashMap::new();
        for (parent, ids) in &groups {
            let fresh = ids.iter().all(|id| !self.positions.contains_key(id));
            let mut last: Option<String> = None;
            for (i, id) in ids.iter().enumerate() {
                let old = |id: &String| {
                    self.positions
                        .get(id)
                        .filter(|p| &p.0 == parent && last.as_ref().is_none_or(|l| l < &p.1))
                        .map(|p| p.1.clone())
                };
                // Remember the position that the account stores. Two devices
                // number their own rows alike, and the ID at its end decides.
                let order = old(id).unwrap_or_else(|| {
                    let order = if fresh {
                        format!("{:016x}8", (i as u64 + 1) << 24)
                    } else {
                        let after = ids[i + 1..].iter().find_map(old);
                        between(last.as_deref(), after.as_deref())
                    };
                    position::to_order(&position::from_order(&order, id))
                });
                self.positions
                    .insert(id.clone(), (parent.clone(), order.clone()));
                let value = &rows[id];
                let entity = row(id, value, &order)?;
                let mark = types::digest(&json!([value, order]));
                if ["tangent.root", "tangent.space_uuid", "tangent.favorites"]
                    .iter()
                    .any(|key| !value["meta"][key].is_null())
                {
                    folders.push(entity.contents.clone());
                }
                if self.seen.get(id) != Some(&mark) {
                    changes.push(entity);
                }
                next.insert(id.clone(), mark);
                last = Some(order);
            }
        }
        for &id in &removed {
            if !rows.contains_key(id) && self.positions.remove(id).is_some() {
                changes.push(Entity {
                    hash: KIND.hash(id),
                    deleted: true,
                    ..Entity::default()
                });
            }
        }
        let joined = bridge.joined(engine, profile, "item")?;
        if !changes.is_empty() || !joined {
            let count = changes.len();
            let done = bridge.commit(engine, profile, KIND, changes, at)?;
            // Those in a space that the account doesn't have yet come again.
            next.retain(|id, _| !done.later.contains(&KIND.hash(id)));
            if joined && done.later.len() < count {
                if !settled {
                    self.declined.clear();
                }
                self.save(engine, profile)?;
                number = Some(done.number);
            }
        }
        let fewer = self.seen.is_empty() || self.seen.keys().any(|id| !rows.contains_key(id));
        self.seen = next;
        if !joined {
            return Ok(true);
        }
        bridge.folders(engine, profile, folders)?;
        if fewer {
            let here = rows.keys().map(|id| KIND.hash(id)).collect();
            bridge.present(engine, profile, KIND, &here)?;
        }
        let updates = bridge.updates(engine, profile, KIND)?;
        if updates.needs_favorites || !updates.needs_spaces.is_empty() {
            actions.push(json!({"part":"roots","id":profile,"favorites":updates.needs_favorites,"spaces":updates.needs_spaces}));
        }
        if let Some(given) = updates.number {
            let mut positions = self.positions.clone();
            let (mut wanted, mut refused) = (Rows::new(), vec![]);
            let by_hash: HashMap<_, _> =
                rows.keys().map(|id| (KIND.hash(id), id.clone())).collect();
            for change in updates.entities {
                let (id, value, place) = if change.deleted {
                    let Some(id) = by_hash.get(&change.hash) else {
                        continue;
                    };
                    (id.clone(), Value::Null, None)
                } else {
                    let (id, value, order) = native(&change.contents)?;
                    let parent = value["parent"].as_str().unwrap_or_default().to_owned();
                    (id, value, Some((parent, order)))
                };
                let same = rows.get(&id) == Some(&value) && positions.get(&id) == place.as_ref();
                if !same && self.declined.get(&id) == Some(&types::digest(&json!([value, place]))) {
                    refused.push(change.hash);
                    continue;
                }
                match place {
                    Some(place) => positions.insert(id.clone(), place),
                    None => positions.remove(&id),
                };
                if !same {
                    wanted.insert(id, value);
                }
            }
            bridge.refused(engine, profile, KIND, &refused)?;
            if refused.is_empty() {
                number = Some(given);
            }
            if wanted.is_empty() {
                self.positions = positions;
                self.save(engine, profile)?;
            } else {
                let mut before = Rows::new();
                for (id, value) in &wanted {
                    let old = if value.is_null() {
                        rows.remove(id)
                    } else {
                        rows.insert(id.clone(), value.clone())
                    };
                    before.extend(old.map(|old| (id.clone(), old)));
                }
                self.declined.clear();
                actions.push(json!({"part":"item","id":profile,"number":given,"rows":wanted,"order":ordered(&positions,&rows)}));
                self.waiting = Some(Batch {
                    number: given,
                    wanted,
                    before,
                    positions,
                });
                return Ok(false);
            }
        }
        if number != model["number"].as_i64() {
            actions.push(json!({"part":"item","id":profile,"number":number,"rows":{},"order":{}}));
        }
        Ok(false)
    }
}
