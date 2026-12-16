//! The model snapshot is input, never a deletion log. An absent row can be
//! caused by startup, policy or interrupted storage. Only acknowledge effects
//! after the browser reads them back from the owning model.
use serde_json::{Value, json};
use tangent_sync::{Engine, Error};
use tangent_sync_chromium::{Bridge, settings};

use crate::network::now;
use crate::protected;
use std::sync::{Arc, Mutex};

type Entries = Vec<(String, Value)>;

pub struct Catalog {
    pub(crate) stores: Option<Arc<Mutex<dyn protected::Stores>>>,
    bridge: Bridge,
    addresses: std::collections::HashMap<String, crate::addresses::Addresses>,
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

// Accept only themes which can round-trip through WorkspaceState.
fn theme(value: &Value) -> Option<Value> {
    let colors = value["colors"].as_array()?;
    if colors.len() > 3
        || colors.iter().any(|v| {
            !v.as_str().is_some_and(|s| {
                s.len() == 7
                    && s.starts_with('#')
                    && s.bytes()
                        .skip(1)
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        })
    {
        return None;
    }
    let appearance = value["appearance"]
        .as_str()
        .filter(|s| matches!(*s, "light" | "dark"))?;
    let percent = |key: &str| value[key].as_u64().filter(|n| *n <= 100);
    Some(
        json!({"colors":colors,"appearance":appearance,"grain":percent("grain")?,"translucency":percent("translucency")?}),
    )
}

// These two settings belong to profile services, not PrefService.
fn offer_setting(name: &str, value: &Value) -> Option<(String, Value)> {
    match name {
        "zoom" | "default-search" => Some((name.to_owned(), value.clone())),
        _ => settings::to_record(name, value),
    }
}

fn setting(
    name: &str,
    value: &Value,
    local: &serde_json::Map<String, Value>,
) -> Option<(String, Value)> {
    if name == "zoom" {
        return (local.get(name)?.is_u64()
            && value.as_u64().is_some_and(|z| (50..=200).contains(&z)))
        .then(|| (name.to_owned(), value.clone()));
    }
    if name == "default-search" {
        let domain = value.as_str()?;
        return (local.get(name)?.is_string()
            && !domain.is_empty()
            && domain.len() <= 253
            && domain.bytes().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'-')
            }))
        .then(|| (name.to_owned(), value.clone()));
    }
    let (pref, _) = settings::to_pref(name, value, None)?;
    let current = local.get(&pref)?;
    let (pref, next) = settings::to_pref(name, value, Some(current))?;
    let allowed = match pref.as_str() {
        "session.restore_on_startup" | "profile.cookie_controls_mode" => {
            current.is_i64() && next.is_i64()
        }
        "intl.selected_languages" => {
            current.is_string()
                && next.as_str().is_some_and(|s| {
                    s.len() <= 1024
                        && s.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b','))
                })
        }
        _ => current.is_boolean() && next.is_boolean(),
    };
    allowed.then_some((pref, next))
}

impl Catalog {
    pub fn open(engine: &mut Engine, version: &str) -> Result<Self, Error> {
        let device = engine.session().device.id.text();
        // Only an interrupted remote creation may create an already mapped ID.
        // A previously stored row that goes missing needs a user decision.
        engine.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_storage(
                id BLOB PRIMARY KEY, digest BLOB NOT NULL
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS browser_addresses(
                profile TEXT PRIMARY KEY, number INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS browser_creating(
                part TEXT, local TEXT, PRIMARY KEY(part, local)
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS browser_bookmarks(
                profile TEXT PRIMARY KEY, number INTEGER NOT NULL, positions TEXT NOT NULL
             ) WITHOUT ROWID",
        )?;
        Ok(Self {
            stores: None,
            bridge: Bridge::open(engine, &device, version)?,
            pending: vec![],
            addresses: Default::default(),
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
        // Only successful lifecycle operations can populate this log. A
        // missing profile during startup never counts as a local deletion.
        for part in ["space", "profile"] {
            for id in snapshot["removed"][part]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                if find(part, id).is_none() {
                    bridge.removed(engine, "", part, id, at)?;
                    if part == "profile" {
                        self.addresses.remove(id);
                        self.bookmarks.remove(id);
                    }
                }
            }
        }
        bridge.offer(engine, "", "profile", profiles.clone(), at)?;
        bridge.offer(engine, "", "space", spaces.clone(), at)?;
        if !bridge.joined(engine, "", "profile")? {
            return join(bridge, engine, &[""], at);
        }

        crate::devices::publish(engine, bridge, snapshot, &spaces, at)?;
        let mut actions = vec![];
        let mut deferred = false;
        let mut review = Vec::new();
        for part in ["profile", "space"] {
            for given in bridge.take(engine, "", part)? {
                let Some(value) = &given.value else {
                    // Wait for the user to remove it through the same local
                    // UI that checks open tabs, bindings and the last profile.
                    let id = given.local.as_deref().unwrap_or(&given.name);
                    if let Some(current) = find(part, id) {
                        review.push(json!({"part":part,"id":id,"title":current["title"]}));
                    } else {
                        bridge.taken(engine, "", part, &given.name, id, Some(given.time))?;
                    }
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
                let mut expected = if part == "profile" {
                    json!({"title":title})
                } else {
                    json!({"title":title, "profile":value["profile"], "icon":value["icon"].as_str().unwrap_or("")})
                };
                let current = find(part, &local);
                if part == "space" {
                    // Older peers may omit the theme. Keep the local choice.
                    if let Some(t) =
                        theme(&value["theme"]).or_else(|| current?.get("theme").cloned())
                    {
                        expected["theme"] = t;
                    }
                }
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

        if !review.is_empty() {
            // A profile deletion cascades into its records. Don't remove
            // children on this device before their owner is confirmed.
            return Ok(json!({"review":review,"actions":actions,"observedRemovals":true}));
        }
        let mut joining = vec![];
        let mut observed = vec![];
        let mut observed_forms = vec![];
        for (id, _) in &profiles {
            let Some(values) = prefs[id].as_object() else {
                continue;
            };
            if let Some(stores) = &self.stores
                && let Some(shared) = bridge.shared(engine, "profile", id)?
                && !engine.must_read_everything(at)?
            {
                stores.lock().unwrap().exchange(
                    id,
                    &mut protected::Profile {
                        engine,
                        shared: &shared,
                        now: at,
                    },
                )?;
            }
            if let Some(storage) = snapshot["extras"][id].get("storage")
                && let Some(shared) = bridge.shared(engine, "profile", id)?
            {
                crate::extension_storage::exchange(engine, id, &shared, storage, at, &mut actions)?;
            }
            if let Some(forms) = snapshot["forms"].get(id)
                && let Some(shared) = bridge.shared(engine, "profile", id)?
            {
                let before = actions.len();
                crate::forms::exchange(engine, id, &shared, forms, at, &mut actions)?;
                if actions.len() == before && forms["rows"].is_object() {
                    observed_forms.push(id);
                }
            }
            if let Some(history) = snapshot["history"].get(id)
                && let Some(shared) = bridge.shared(engine, "profile", id)?
            {
                crate::history::exchange(engine, id, &shared, history, at, &mut actions)?;
            }
            let offered = values
                .iter()
                .filter_map(|(key, v)| offer_setting(key, v))
                .collect();
            bridge.offer(engine, id, "setting", offered, at)?;
            let mut needs_join = !bridge.joined(engine, id, "setting")?;
            if let Some(model) = snapshot["addresses"].get(id) {
                needs_join |= self.addresses.entry(id.clone()).or_default().exchange(
                    bridge,
                    engine,
                    id,
                    model,
                    at,
                    &mut actions,
                )?;
            }
            if let Some(model) = snapshot["extras"].get(id) {
                needs_join |= crate::extras::exchange(bridge, engine, id, model, at, &mut actions)?;
            }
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
                    .and_then(|v| setting(&given.name, v, values));
                let Some((local, expected)) = mapped else {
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
            json!({"actions":actions,"order":order,"deferred":deferred,"observedBookmarks":observed,"observedForms":observed_forms,"observedRemovals":true}),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_round_trippable_settings() {
        let prefs = json!({"zoom":100,"default-search":"google.com","session.restore_on_startup":6,"intl.selected_languages":"en","enable_do_not_track":true});
        let prefs = prefs.as_object().unwrap();
        assert!(setting("zoom", &json!(150), prefs).is_some());
        assert!(setting("zoom", &json!(250), prefs).is_none());
        assert!(setting("default-search", &json!("duckduckgo.com"), prefs).is_some());
        assert!(setting("default-search", &json!("https://example.org"), prefs).is_none());
        assert_eq!(setting("startup", &json!("restore"), prefs).unwrap().1, 6);
        assert!(setting("startup", &json!("bad"), prefs).is_none());
        assert!(setting("languages", &json!(["en", "de-DE"]), prefs).is_some());
        assert!(setting("languages", &json!(["en,fr"]), prefs).is_none());
        assert!(setting("do-not-track", &json!(0), prefs).is_none());
        assert!(setting("https-only", &json!(true), prefs).is_none());
        let mut t = json!({"colors":["#010abc"],"grain":15,"appearance":"dark","translucency":40});
        assert_eq!(theme(&t), Some(t.clone()));
        t["grain"] = json!(101);
        assert!(theme(&t).is_none());
    }
}
