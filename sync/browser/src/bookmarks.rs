//! BookmarkModel stores UUIDs and sibling order, but no Chromium Sync metadata.
//! Keep positions and a readback cursor per profile. Never infer a deletion from
//! a missing node. Only the model observer can report a local removal.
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
    // Stored only after native readback. On a crash start() replays the gap.
    waiting: Option<(i64, Rows, Positions)>,
    seen: HashMap<String, [u8; 32]>,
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

pub enum Outcome {
    Joining,
    Retry,
    Observed,
}

impl Bookmarks {
    fn save(&mut self, engine: &Engine, profile: &str, number: i64) -> Result<(), Error> {
        engine.db().execute(
            "INSERT OR REPLACE INTO browser_bookmarks VALUES (?, ?, ?)",
            params![profile, number, json!(self.positions).to_string()],
        )?;
        Ok(())
    }

    pub fn exchange(
        &mut self,
        bridge: &mut Bridge,
        engine: &mut Engine,
        profile: &str,
        model: &Value,
        at: i64,
        actions: &mut Vec<Value>,
    ) -> Result<Outcome, Error> {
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
        if !self.started {
            let stored: Option<(i64, String)> = engine
                .db()
                .query_row(
                    "SELECT number,positions FROM browser_bookmarks WHERE profile=?",
                    [profile],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let previous = stored.and_then(|(n, p)| serde_json::from_str(&p).ok().map(|p| (n, p)));
            if bridge.start(engine, profile, KIND, previous.as_ref().map(|r| r.0))? {
                self.positions = previous.unwrap().1;
            } else {
                self.positions.clear();
            }
            self.started = true;
        }
        if let Some((number, wanted, positions)) = self.waiting.take() {
            let receipt: Option<Vec<(String, Value)>> = model
                .get("receipt")
                .map(|r| serde_json::from_value(r.clone()))
                .transpose()
                .map_err(|_| Error::Broken("bookmark receipt"))?;
            let stored: Rows;
            let order;
            let (readback, siblings) = if let Some(receipt) = receipt {
                order = children(&receipt);
                stored = receipt.into_iter().collect();
                (&stored, &order)
            } else {
                (&rows, &groups)
            };
            let applied = wanted.iter().all(|(id, v)| {
                if v.is_null() {
                    !readback.contains_key(id)
                } else {
                    readback.get(id) == Some(v)
                }
            });
            if applied && ordered(&positions, readback) == *siblings {
                self.positions = positions;
                self.save(engine, profile, number)?;
                self.seen.clear();
            } else {
                // The batch may have been rejected because the model changed.
                // Reconcile the current rows with the last confirmed cursor.
                self.started = false;
                self.seen.clear();
                return Ok(Outcome::Retry);
            }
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
                let order = old(id).unwrap_or_else(|| {
                    if fresh {
                        return format!("{:016x}8", (i as u64 + 1) << 24);
                    }
                    let after = ids[i + 1..].iter().find_map(old);
                    between(last.as_deref(), after.as_deref())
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
            let done = bridge.commit(engine, profile, KIND, changes, at)?;
            if !done.later.is_empty() {
                self.started = false;
                self.seen.clear();
                return Ok(Outcome::Retry);
            }
            if joined {
                self.save(engine, profile, done.number)?;
            }
        }
        self.seen = next;
        if !joined {
            return Ok(Outcome::Joining);
        }
        bridge.folders(engine, profile, folders)?;
        let updates = bridge.updates(engine, profile, KIND)?;
        if updates.needs_favorites || !updates.needs_spaces.is_empty() {
            actions.push(json!({"part":"roots","id":profile,"favorites":updates.needs_favorites,"spaces":updates.needs_spaces}));
        }
        if let Some(number) = updates.number {
            let mut wanted = Rows::new();
            let mut positions = self.positions.clone();
            let by_hash: HashMap<_, _> = positions
                .keys()
                .map(|id| (KIND.hash(id), id.clone()))
                .collect();
            for change in updates.entities {
                if change.deleted {
                    if let Some(id) = by_hash.get(&change.hash) {
                        positions.remove(id);
                        rows.remove(id);
                        wanted.insert(id.clone(), Value::Null);
                    }
                } else {
                    let (id, value, order) = native(&change.contents)?;
                    positions.insert(
                        id.clone(),
                        (value["parent"].as_str().unwrap_or_default().into(), order),
                    );
                    rows.insert(id.clone(), value.clone());
                    wanted.insert(id, value);
                }
            }
            if wanted.is_empty() {
                self.save(engine, profile, number)?;
            } else {
                actions.push(json!({"part":"item","id":profile,"rows":wanted,"order":ordered(&positions,&rows)}));
                self.waiting = Some((number, wanted, positions));
            }
        }
        Ok(Outcome::Observed)
    }
}
