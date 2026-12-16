//! The model snapshot is input, never a deletion log. An absent row can be
//! caused by startup, policy or interrupted storage. Only acknowledge effects
//! after the browser reads them back from the owning model.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error};
use tangent_sync_chromium::{Bridge, settings};

use crate::network::now;

type Entries = Vec<(String, Value)>;

pub struct Catalog {
    bridge: Bridge,
    bookmarks: std::collections::HashMap<String, crate::bookmarks::Bookmarks>,
    pending: Vec<Receipt>,
}

struct Receipt {
    profile: String,
    part: String,
    name: String,
    local: String,
    time: i64,
    expected: Value,
}

fn entries(snapshot: &Value, part: &str) -> Result<Entries, Error> {
    serde_json::from_value(snapshot[part].clone()).map_err(|_| Error::Broken("invalid catalog"))
}

impl Catalog {
    pub fn open(engine: &mut Engine, version: &str) -> Result<Self, Error> {
        let device = engine.session().device.id.text();
        // Only an interrupted remote creation may create an already mapped ID.
        // A previously stored row that goes missing needs a user decision.
        engine.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_creating(
                part TEXT, local TEXT, PRIMARY KEY(part, local)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS browser_bookmarks(
                profile TEXT PRIMARY KEY, number INTEGER NOT NULL, positions TEXT NOT NULL
             ) WITHOUT ROWID",
        )?;
        Ok(Self {
            bridge: Bridge::open(engine, &device, version)?,
            pending: vec![],
            bookmarks: Default::default(),
        })
    }

    pub fn exchange(&mut self, engine: &mut Engine, snapshot: &Value) -> Result<Value, Error> {
        let profiles = entries(snapshot, "profile")?;
        let spaces = entries(snapshot, "space")?;
        if profiles.is_empty() {
            return Err(Error::Broken("no regular profiles"));
        }
        let find = |part: &str, local: &str| {
            let rows = if part == "profile" {
                &profiles
            } else {
                &spaces
            };
            rows.iter().find(|(id, _)| id == local).map(|(_, v)| v)
        };
        {
            let mut clear = engine
                .db()
                .prepare_cached("DELETE FROM browser_creating WHERE part = ? AND local = ?")?;
            for (part, rows) in [("profile", &profiles), ("space", &spaces)] {
                for (id, _) in rows {
                    clear.execute([part, id])?;
                }
            }
        }
        let prefs = &snapshot["prefs"];
        let bridge = &mut self.bridge;
        for r in self.pending.drain(..) {
            let stored = if r.part == "setting" {
                prefs[&r.profile].get(&r.local) == Some(&r.expected)
            } else {
                find(&r.part, &r.local) == Some(&r.expected)
            };
            if stored {
                let local = if r.part == "setting" {
                    &r.name
                } else {
                    &r.local
                };
                bridge.taken(engine, &r.profile, &r.part, &r.name, local, Some(r.time))?;
            }
        }
        let at = now();
        bridge.offer(engine, "", "profile", profiles.clone(), at)?;
        bridge.offer(engine, "", "space", spaces.clone(), at)?;
        if !bridge.joined(engine, "", "profile")? {
            return join(bridge, engine, &[""], at);
        }

        let mut actions = vec![];
        let mut deferred = false;
        for part in ["profile", "space"] {
            for given in bridge.take(engine, "", part)? {
                let Some(value) = &given.value else {
                    // Never destroy a profile or a space with open tabs on a timer.
                    deferred = true;
                    continue;
                };
                let Some(title) = value["title"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 256)
                else {
                    deferred = true;
                    continue;
                };
                let local = given.local.clone().unwrap_or_else(|| given.name.clone());
                let expected = if part == "profile" {
                    json!({"title":title})
                } else {
                    json!({"title":title, "profile":value["profile"], "icon":value["icon"].as_str().unwrap_or("")})
                };
                let current = find(part, &local);
                if given.local.is_none() && current.is_some() {
                    deferred = true;
                    continue;
                }
                if current == Some(&expected) {
                    bridge.taken(engine, "", part, &given.name, &local, Some(given.time))?;
                    continue;
                }
                if given.local.is_none() {
                    engine.db().execute(
                        "INSERT OR IGNORE INTO browser_creating VALUES (?, ?)",
                        [part, &local],
                    )?;
                    bridge.taken(engine, "", part, &given.name, &local, None)?;
                } else if current.is_none() && !engine.db().query_row(
                    "SELECT EXISTS(SELECT 1 FROM browser_creating WHERE part = ? AND local = ?)",
                    [part, &local],
                    |row| row.get::<_, bool>(0),
                )? {
                    deferred = true;
                    continue;
                }
                actions.push(json!({"part":part, "id":local, "value":expected}));
                self.pending.push(Receipt {
                    profile: String::new(),
                    part: part.into(),
                    name: given.name,
                    local,
                    time: given.time,
                    expected,
                });
            }
        }

        let mut joining = vec![];
        let mut observed = vec![];
        for (id, _) in &profiles {
            let Some(values) = prefs[id].as_object() else {
                continue;
            };
            let offered = values
                .iter()
                .filter_map(|(key, v)| settings::to_record(key, v))
                .collect();
            bridge.offer(engine, id, "setting", offered, at)?;
            let mut needs_join = !bridge.joined(engine, id, "setting")?;
            if let Some(model) = snapshot["bookmarks"].get(id) {
                use crate::bookmarks::Outcome;
                match self.bookmarks.entry(id.clone()).or_default().exchange(
                    bridge,
                    engine,
                    id,
                    model,
                    at,
                    &mut actions,
                )? {
                    Outcome::Joining => needs_join = true,
                    Outcome::Observed => observed.push(id),
                    Outcome::Retry => deferred = true,
                }
            }
            if needs_join {
                joining.push(id.as_str());
                continue;
            }
            for given in bridge.take(engine, id, "setting")? {
                // Accept only preferences the profile explicitly offered and only
                // with their registered type. A remote name is never a pref path.
                let mapped = given
                    .value
                    .as_ref()
                    .and_then(|v| settings::to_pref(&given.name, v, None));
                let Some((local, expected)) =
                    mapped.filter(|(p, v)| values.contains_key(p) && v.is_boolean())
                else {
                    bridge.passed(engine, id, "setting", &given)?;
                    continue;
                };
                if values[&local] == expected {
                    bridge.taken(
                        engine,
                        id,
                        "setting",
                        &given.name,
                        &given.name,
                        Some(given.time),
                    )?;
                    continue;
                }
                actions.push(json!({"part":"setting","id":id,"key":local,"value":expected}));
                self.pending.push(Receipt {
                    profile: id.clone(),
                    part: "setting".into(),
                    name: given.name,
                    local,
                    time: given.time,
                    expected,
                });
            }
        }
        if !joining.is_empty() {
            join(bridge, engine, &joining, at)?;
        }
        let order = bridge.order(engine, "space")?;
        Ok(
            json!({"actions":actions,"order":order,"deferred":deferred,"observedBookmarks":observed}),
        )
    }
}

fn join(
    bridge: &mut Bridge,
    engine: &mut Engine,
    profiles: &[&str],
    at: i64,
) -> Result<Value, Error> {
    match bridge.join(engine, profiles, at) {
        Ok(()) | Err(Error::Broken("finish syncing first")) => Ok(json!({"joining":true})),
        Err(error) => Err(error),
    }
}
