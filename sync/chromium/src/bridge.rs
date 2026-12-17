//! Keeps the browser's data and the records in step. Docs: docs/sync-protocol.md
//!
//! The browser has its own names for things, so `app_shown` remembers for each of them which record it is, and what the browser last showed
//! or was given. Comparing that with the records says what to give it next. Nothing here is lost if the process ends at any moment:
//!
//! - What Chromium's sync code was given has a number, which Chromium stores together with the data. After a crash it names the last number it
//!   stored, and everything after that is given again.
//! - Everywhere else the browser confirms what it has stored with [`Bridge::taken`].
//! - Both can repeat what they said before, and that changes nothing.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};
use tangent_sync::record::{is_built_in, visit_deleted};
use tangent_sync::tree::{Place, Shown, arrange, between};
use tangent_sync::wire::Bytes;
use tangent_sync::{Contents, Engine, Error, Key, new_id, shown as seen};

use crate::items::{self, Found, Item, Own};
use crate::position;
use crate::proto::Message;
use crate::types::{self, Type};

/// One entry of Chromium's data, as in `sync_pb.SyncEntity`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entity {
    pub hash: String,
    /// Only for Chromium's own folders.
    pub permanent: String,
    pub version: i64,
    pub deleted: bool,
    pub time: i64,
    /// What's inside the field of `EntitySpecifics` for its type.
    pub contents: Message,
}

impl Entity {
    pub fn read(t: Type, entity: &Message) -> Option<Entity> {
        let deleted = entity.number(18) == Some(1);
        let contents = entity.message(21).and_then(|all| all.message(t.field()));
        let contents = if t == Type::Passwords { contents.and_then(|c| c.message(2)) } else { contents };
        Some(Entity {
            hash: entity.text(23)?.into(),
            permanent: String::new(),
            version: entity.number(4).unwrap_or(0),
            deleted,
            time: entity.number(5).unwrap_or(0),
            contents: if deleted { Message::default() } else { contents? },
        })
    }

    pub fn write(&self, t: Type) -> Message {
        let mut entity = Message::default();
        entity.add(1, if self.permanent.is_empty() { &self.hash } else { &self.permanent }.as_str());
        entity.add(4, self.version);
        entity.add(5, self.time);
        entity.add(6, self.time);
        if !self.permanent.is_empty() {
            entity.add(10, self.permanent.as_str());
        }
        entity.add(18, self.deleted);
        let (mut contents, mut all) = (self.contents.clone(), Message::default());
        if !self.deleted {
            if t == Type::Passwords {
                let mut password = Message::default();
                password.add(2, contents);
                contents = password;
            }
            all.add(t.field(), contents);
        }
        entity.add(21, all);
        if !self.hash.is_empty() {
            entity.add(23, self.hash.as_str());
        }
        entity
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Committed {
    /// Chromium stores it with the data.
    pub number: i64,
    /// These can't be stored yet. Chromium offers them again.
    pub later: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Updates {
    /// `None`: there's nothing to do.
    pub number: Option<i64>,
    pub entities: Vec<Entity>,
    /// The browser has to make the folder for favorites, or for these spaces. Then there is more to give.
    pub needs_favorites: bool,
    pub needs_spaces: Vec<String>,
    replaced: HashMap<String, Option<Known>>,
}

/// Something from another device for the parts of the browser that Chromium's sync code doesn't cover.
#[derive(Debug, Clone, PartialEq)]
pub struct Given {
    pub name: String,
    /// What it's called here, if it's here.
    pub local: Option<String>,
    /// `None`: it was deleted.
    pub value: Option<Value>,
    /// For [`Bridge::taken`].
    pub time: i64,
}

/// What was staged until [`Bridge::join`].
#[derive(Default)]
struct Staged {
    chromium: BTreeMap<(String, Type), BTreeMap<String, (Message, i64)>>,
    plain: BTreeMap<(String, String), Vec<(String, Value)>>,
}

pub struct Bridge {
    device: String,
    staged: Staged,
    /// Where each space was when this profile last took bookmark updates.
    places: HashMap<String, Vec<[String; 3]>>,
    /// What [`Bridge::take`] gave: profile, part and name, with the time and value of the record.
    given: HashMap<[String; 3], Contents>,
    /// The order that the browser was told.
    ordered: HashMap<String, Vec<String>>,
    /// Types that went on from a stored number: that number, and which version each change names that was waiting in the browser.
    resumed: HashMap<(String, Type), (i64, HashMap<String, i64>)>,
    /// The last number that each profile's bookmarks were given, and with which entries.
    last_items: HashMap<String, (i64, Vec<String>)>,
    /// What each entry of the last [`Bridge::updates`] replaced, for [`Bridge::refused`].
    replaced: HashMap<(String, Type), HashMap<String, Option<Known>>>,
    /// What the account calls the profile that each type belongs to, since the type was started or since there's a name.
    homes: HashMap<(String, Type), String>,
}

#[derive(Debug, Clone, PartialEq)]
struct Known {
    local: String,
    name: String,
    digest: Option<Vec<u8>>,
    called: String,
    tab: Option<String>,
    number: i64,
}

impl Known {
    /// Of two with the same name, the one that stands for the record. See also [`Bridge::by_name`].
    fn is_rather_than(&self, other: &Known) -> bool {
        let rank = |k: &Known| (k.digest.as_deref() != Some(GONE), k.number);
        rank(self) > rank(other)
    }
}

/// In place of a part: whether the history that's here was compared with the account's. If there's nothing, [`Bridge::add_visits`] comes first.
const HISTORY: &str = "history";
/// Everything that's here is in the table, so what the account has from this device beyond that was lost here.
const LISTED: i64 = 0;
const COMPARED: i64 = 1;

/// Instead of a digest. `None` there means that it has to be given again.
const GONE: &[u8] = &[0];
const OWN: &[u8] = &[1];
const TAKEN: &[u8] = &[2];
/// The browser has a name for it and is about to make it.
const ANNOUNCED: &[u8] = &[3];
/// This version of the browser can't use what the account has. What the browser has itself follows.
const PASSED: u8 = 4;

const DEFAULT_SEARCH: &str = "setting\ndefault-search";

/// The field of a record that names one in another store.
fn names_other(t: Type, name: &str) -> Option<(&'static str, Type)> {
    match t {
        Type::Payments => Some(("address", Type::Addresses)),
        Type::Preferences if name == DEFAULT_SEARCH => Some(("", Type::SearchEngines)),
        Type::Spaces => Some(("profile", Type::Profiles)),
        _ => None,
    }
}

/// What Chromium calls this device. It drops what it knows about syncing a store when that changes, so it belongs to this database and not to a
/// sign-in.
pub fn cache_guid(engine: &Engine) -> String {
    Bytes(engine.digest(&["chromium-cache-guid"])).text()
}

impl Bridge {
    /// `version` is the browser's. After an update it's given what the one before had no use for.
    pub fn open(engine: &mut Engine, device: &str, version: &str) -> Result<Bridge, Error> {
        engine.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS app_shown(
               profile TEXT NOT NULL, part TEXT NOT NULL,
               local TEXT NOT NULL,    -- what the browser calls it
               name TEXT NOT NULL,     -- what records call it
               digest BLOB,            -- for the parts of the browser without sync code of their own: the whole value
               number INTEGER NOT NULL,
               called TEXT NOT NULL,   -- the ID in the browser, where `local` is only a hash of it
               tab TEXT,               -- of an item. Or what the browser calls a card's address or the default search engine, until the record names it
               PRIMARY KEY(profile, part, local)) WITHOUT ROWID;
             -- What an entry was in each version that the browser's next change of it can name.
             CREATE TABLE IF NOT EXISTS app_bases(
               profile TEXT, part TEXT, local TEXT, version INTEGER, digest BLOB NOT NULL, time INTEGER NOT NULL,
               PRIMARY KEY(profile, part, local, version)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS item_names ON app_shown(name) WHERE part = 'item';
             CREATE INDEX IF NOT EXISTS app_by_name ON app_shown(profile, part, name);
             CREATE INDEX IF NOT EXISTS app_again ON app_shown(profile, part) WHERE digest IS NULL;
             -- Items that got another ID when they were joined. Moving a space copies them to another profile with the ID they have here.
             CREATE TABLE IF NOT EXISTS app_renamed(local TEXT PRIMARY KEY, name TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS app_joined(profile TEXT, part TEXT, number INTEGER, PRIMARY KEY(profile, part)) WITHOUT ROWID;
             -- The last number each type was told. If the browser has a higher one, this database isn't the one that gave it.
             CREATE TABLE IF NOT EXISTS app_told(profile TEXT, part TEXT, number INTEGER NOT NULL, PRIMARY KEY(profile, part)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS app_order(part TEXT PRIMARY KEY, locals TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS app_number(one INTEGER PRIMARY KEY CHECK(one = 1), number INTEGER NOT NULL, version TEXT NOT NULL);
             INSERT OR IGNORE INTO app_number VALUES (1, 0, '');
             -- The types of the whole browser that were started since this database was opened. After a crash the rows of the others may say too much.
             CREATE TEMP TABLE IF NOT EXISTS app_started(part TEXT PRIMARY KEY) WITHOUT ROWID;
             -- A store can need an update even when the record didn't change, as after a refused update.
             CREATE TEMP TRIGGER IF NOT EXISTS app_show_item AFTER INSERT ON app_shown WHEN new.part = 'item'
               BEGIN INSERT OR REPLACE INTO tree_changes VALUES (new.profile, new.name); END;
             CREATE TEMP TRIGGER IF NOT EXISTS app_doubt_item AFTER UPDATE OF digest ON app_shown WHEN new.part = 'item'
               BEGIN INSERT OR REPLACE INTO tree_changes VALUES (new.profile, new.name); END;
             CREATE TEMP TRIGGER IF NOT EXISTS app_forget_item AFTER DELETE ON app_shown WHEN old.part = 'item'
               BEGIN INSERT OR REPLACE INTO tree_changes VALUES (old.profile, old.name); END;",
        )?;
        let bridge = Bridge { device: device.into(), staged: Staged::default(), places: HashMap::new(), given: HashMap::new(), ordered: HashMap::new(), resumed: HashMap::new(), last_items: HashMap::new(), replaced: HashMap::new(), homes: HashMap::new() };
        if engine.db().execute("UPDATE app_number SET version = ?1 WHERE version <> ?1", [version])? > 0 {
            bridge.give_passed(engine)?;
            for kind in ["profile", "space"] {
                engine.arrive_again(kind, "")?;
            }
            for profile in bridge.all(engine, "", "profile", false)? {
                // There may be some that the version before couldn't use.
                for kind in [Type::Preferences, Type::ProtectedPreferences, Type::Payments, Type::Extensions, Type::Words, Type::SearchEngines].iter().flat_map(|t| t.kinds()) {
                    engine.arrive_again(kind, &profile.name)?;
                }
            }
        }
        Ok(bridge)
    }

    fn give_passed(&self, engine: &mut Engine) -> Result<(), Error> {
        let passed: Vec<(String, String, String, String)> = {
            let mut find = engine.db().prepare("SELECT profile, part, local, name FROM app_shown WHERE substr(digest, 1, 1) = ?")?;
            find.query_map([[PASSED]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
        };
        for (profile, part, local, name) in passed {
            let shared = self.shared(engine, "profile", &profile)?.unwrap_or_default();
            engine.arrive_again_one(&Key::new(kind(&part), &shared, &name))?;
            self.show(engine, &profile, &part, &local, &name, Some(ANNOUNCED), 0, &local, None)?;
        }
        Ok(())
    }

    // ---- Joining (5.5) ----

    /// Whether the browser's own data was already compared with the account's. If not, it's collected until [`Bridge::join`].
    pub fn joined(&self, engine: &Engine, profile: &str, part: &str) -> Result<bool, Error> {
        Ok(matches!(part, "tabs" | "device") || self.join_number(engine, profile, part)?.is_some())
    }

    fn join_number(&self, engine: &Engine, profile: &str, part: &str) -> Result<Option<i64>, Error> {
        if part.starts_with("visit") {
            return Ok(Some(0)); // can't be on two devices already
        }
        let mut find = engine.db().prepare_cached("SELECT number FROM app_joined WHERE profile = ? AND part = ?")?;
        Ok(find.query_row([profile, part], |r| r.get(0)).optional()?)
    }

    /// Puts what was collected in these profiles next to what the account has. Fails with `Broken` as long as the first sync isn't finished.
    pub fn join(&mut self, engine: &mut Engine, profiles: &[&str], now: i64) -> Result<(), Error> {
        struct Mine {
            profile: String,
            store: Option<Type>,
            part: String,
            local: String,
            called: String,
            tab: Option<String>,
            digest: Vec<u8>,
            version: i64,
        }
        let number = self.next(engine)?;
        let (mut mine, mut own, mut done) = (Vec::new(), Vec::new(), Vec::new());
        for profile in profiles {
            for ((of, t), entities) in &self.staged.chromium {
                if of != profile {
                    continue;
                }
                done.push((of.clone(), t.part().to_string()));
                let Some(shared) = self.shared(engine, "profile", of)? else { return Err(Error::Broken("join the profiles first")) };
                arrive_in(&mut self.homes, engine, of, *t, &shared)?;
                let part = t.part().to_string();
                if *t == Type::Bookmarks {
                    let found: Vec<_> = entities.iter().filter_map(|(hash, (m, _))| Some((hash, items::read(m)?))).collect();
                    let items = found.iter().filter_map(|(_, f)| if let Found::Item(item) = f { Some(item) } else { None });
                    let waits = self.without_space(engine, of, items)?; // the person has just deleted that space
                    for (hash, found) in found {
                        let Found::Item(item) = found else { continue };
                        let Some(parent) = self.parent(engine, of, &item.parent)?.filter(|_| !waits.contains(&item.id)) else { continue };
                        let digest = types::marks(engine, &items::shown(&item.value, &item.parent, &item.position));
                        let mut value = item.value;
                        (value["parent"], value["order"], value["profile"]) = (json!(parent), json!(position::to_order(&item.position)), json!(shared));
                        own.push((Key::new("item", "", &self.item_name(engine, &item.id)?), without_nulls(value), now));
                        mine.push(Mine { profile: of.clone(), store: Some(*t), part: part.clone(), local: hash.clone(), called: item.id, tab: item.tab, digest, version: entities[hash].1 });
                    }
                } else {
                    for (hash, (m, version)) in entities {
                        let Some(name) = types::name(*t, m, &self.device) else { continue };
                        let mut value = without_nulls(types::read(*t, m));
                        let digest = types::marks(engine, &types::core(*t, &value));
                        let other = names_other(*t, &name).filter(|(_, to)| *to != Type::Profiles).and_then(|(field, _)| value[field].as_str()).map(String::from);
                        self.name_other(engine, of, *t, &name, &mut value)?;
                        let time = value["used"].as_i64().unwrap_or(now);
                        // A space or profile that was here before keeps its name, also when only this file was lost.
                        let before = if t.of_all() { self.shared(engine, t.part(), &name)? } else { None };
                        let key = t.key(&shared, before.as_ref().unwrap_or(&name));
                        let value = t.unwrap(value, &key);
                        own.push((key, value, time));
                        mine.push(Mine { profile: of.clone(), store: Some(*t), part: part.clone(), local: hash.clone(), called: name, tab: other, digest, version: *version });
                    }
                }
            }
            for ((of, part), entries) in &self.staged.plain {
                if of != profile {
                    continue;
                }
                done.push((of.clone(), part.clone()));
                let Some(entries) = self.translate(engine, of, part, entries.clone())? else { return Err(Error::Broken("join the profiles first")) };
                let shared = self.shared(engine, "profile", of)?.unwrap_or_default();
                engine.arrive_again(kind(part), &shared)?; // another profile here may have had it before
                let mut last = None;
                if ordered(part) {
                    self.save_order(engine, part, &entries)?;
                }
                for (local, value) in entries {
                    let (digest, mut value) = (value.to_string().into_bytes(), without_nulls(value));
                    if ordered(part) {
                        value["order"] = json!(between(last.as_deref(), None));
                        last = value["order"].as_str().map(String::from);
                    }
                    own.push((Key::new(kind(part), &shared, &self.new_name(part, &local)), value, now));
                    mine.push(Mine { profile: of.clone(), store: None, part: part.clone(), called: local.clone(), local, tab: None, digest, version: 0 });
                }
            }
        }
        engine.join_with(own, now, |tx, names| {
            for (mine, (key, _)) in mine.iter().zip(names).filter(|(m, _)| m.store == Some(Type::Profiles)) {
                let mut find = tx.prepare("SELECT name FROM app_shown WHERE profile = '' AND part = ? AND called = ?")?;
                let before: Option<String> = find.query_row([&mine.part, &mine.called], |r| r.get(0)).optional()?;
                if before.is_some_and(|b| b != key.name) {
                    forget_profile(tx, &mine.called)?; // nothing in it has a record in this one yet
                }
            }
            for (mine, (key, time)) in mine.iter().zip(names) {
                let Some(time) = time else { continue }; // it has no record
                let name = mine.store.map_or_else(|| key.name.clone(), |t| t.name(key));
                if mine.store.is_some_and(Type::of_all) {
                    // Of one that's gone, or what this one was before.
                    tx.execute("DELETE FROM app_shown WHERE profile = '' AND part = ? AND (called = ? OR name = ?)", [&mine.part, &mine.called, &name])?;
                }
                show(tx, &mine.profile, &mine.part, &mine.local, &name, Some(&mine.digest), number, &mine.called, mine.tab.as_deref())?;
                if mine.version > 0 {
                    remember(tx, &mine.profile, &mine.part, &mine.local, mine.version, &mine.digest, *time)?;
                }
                if mine.part == "item" && mine.called != key.name {
                    tx.execute("INSERT OR REPLACE INTO app_renamed VALUES (?, ?)", [&mine.called, &key.name])?;
                }
            }
            for (profile, part) in done {
                tx.execute("INSERT OR REPLACE INTO app_joined VALUES (?, ?, ?)", params![profile, part, number])?;
            }
            Ok(())
        })?;
        self.staged.chromium.retain(|(p, _), _| !profiles.contains(&p.as_str()));
        self.staged.plain.retain(|(p, _), _| !profiles.contains(&p.as_str()));
        Ok(())
    }

    // ---- Types that Chromium's own sync code looks after ----

    /// Chromium starts a type. `stored` is the last number that it stored with its data. Returns whether it can go on from there. If not, it
    /// must forget what it knows about syncing this type, take [`Bridge::first`] and then commit everything it has. That's also so if this
    /// database is older than the browser's data or new, because then it doesn't know what the browser has.
    pub fn start(&mut self, engine: &mut Engine, profile: &str, t: Type, stored: Option<i64>) -> Result<bool, Error> {
        let (part, place) = (t.part(), (profile.to_string(), t));
        if t.of_all() {
            engine.db().execute("INSERT OR IGNORE INTO app_started VALUES (?)", [part])?;
        }
        let shared = self.shared(engine, "profile", profile)?;
        match &shared {
            Some(shared) => self.homes.insert(place.clone(), shared.clone()),
            None => self.homes.remove(&place),
        };
        let told = self.told(engine, profile, part)?;
        if stored > told {
            engine.read_everything()?; // what this database knows of the account is just as old
        }
        self.staged.chromium.remove(&place);
        // What it stored before joining was finished says nothing about what came out of that.
        let joined = self.join_number(engine, profile, part)?;
        let complete = !self.lacks_records(engine, profile, t)?;
        let Some(stored) = stored.filter(|n| complete && Some(*n) <= told && joined.is_some_and(|j| j <= *n)) else {
            self.homes.remove(&place);
            if let Some(shared) = shared {
                arrive_in(&mut self.homes, engine, profile, t, &shared)?;
                let mut names: Vec<String> = self.all(engine, profile, part, false)?.into_iter().map(|k| k.name).collect();
                let of = if t == Type::Bookmarks { "" } else { &shared };
                if t == Type::Bookmarks {
                    // A folder stays if something is in it by now, and so does what has moved to another profile with its space.
                    let (items, shown) = (engine.list(part, "")?, arrangement(engine)?);
                    let used: HashSet<&str> = items.iter().filter_map(|c| c.value.as_ref()?["parent"].as_str()?.strip_prefix("item:")).collect();
                    let homes = homes(&shown);
                    names.retain(|n| !used.contains(n.as_str()) && !is_elsewhere(&homes, n, &shared));
                }
                let keys: Vec<Key> = names.iter().map(|n| t.key(of, n)).collect();
                engine.unjoin(&keys)?;
                self.wait_for_lost(engine, profile, &shared, t)?;
            }
            engine.db().execute("DELETE FROM app_joined WHERE profile = ? AND part = ?", [profile, part])?;
            if t == Type::Visits {
                engine.db().execute("DELETE FROM app_joined WHERE profile = ? AND part = ?", [profile, HISTORY])?;
            }
            if t.of_all() {
                // What's in a profile still goes to the one it belonged to.
                engine.db().execute("UPDATE app_shown SET digest = ? WHERE profile = ? AND part = ?", params![GONE, profile, part])?;
            } else {
                engine.db().execute("DELETE FROM app_shown WHERE profile = ? AND part = ?", [profile, part])?;
            }
            engine.db().execute("DELETE FROM app_bases WHERE profile = ? AND part = ?", [profile, part])?;
            engine.db().execute("DELETE FROM app_told WHERE profile = ? AND part = ?", [profile, part])?;
            self.resumed.remove(&place);
            self.places.remove(profile);
            self.staged.chromium.insert(place, BTreeMap::new());
            return Ok(false);
        };
        self.tell(engine, profile, part, stored)?;
        self.resumed.insert(place, (stored, HashMap::new()));
        self.places.remove(profile);
        // The browser never stored what came after that number.
        engine.db().execute("DELETE FROM app_bases WHERE profile = ? AND part = ? AND version > ?", params![profile, part, stored])?;
        if t == Type::Bookmarks {
            let last = self.all(engine, profile, part, false)?.into_iter().filter(|k| k.number == stored).map(|k| k.local).collect();
            self.last_items.insert(profile.into(), (stored, last));
        }
        let here = params![profile, part, stored, GONE, t.of_all()];
        // What it has stored needs no row, unless an earlier crash lost it and it hasn't been given again yet. A profile or space can be here for
        // a while after its entry is gone, and what's in it still has to find the account's name.
        engine.db().execute(
            "DELETE FROM app_shown WHERE profile = ?1 AND part = ?2 AND number <= ?3 AND NOT ?5 AND
             ((digest = ?4 AND NOT EXISTS (SELECT 1 FROM app_bases b WHERE b.profile = ?1 AND b.part = ?2 AND b.local = app_shown.local))
               OR (?2 LIKE 'visit%' AND digest NOT NULL))",
            here,
        )?;
        engine.db().execute("UPDATE app_shown SET digest = NULL WHERE profile = ?1 AND part = ?2 AND number > ?3", params![profile, part, stored])?;
        Ok(true)
    }

    /// Forgets the versions that no change can name any more. The browser stored everything up to this number, except that an entry with a change of
    /// its own keeps the version it was changed in. All of those were just committed.
    fn forget_bases(&self, engine: &Engine, profile: &str, t: Type, number: i64, named: &HashMap<String, i64>) -> Result<(), Error> {
        let part = t.part();
        let mut waiting: Vec<String> = named.keys().cloned().collect();
        if t == Type::Bookmarks {
            // After a move, the source can restart with the removal stored before the destination
            // has committed its copy. Keep the last base until that happens or the account deletes it.
            let mut find = engine.db().prepare(
                "SELECT local, name FROM app_shown AS old WHERE profile = ?1 AND part = 'item' AND digest = ?2 AND number <= ?3
                 AND NOT EXISTS (SELECT 1 FROM app_shown AS other WHERE other.part = 'item' AND other.name = old.name
                     AND other.profile <> ?1 AND other.digest <> ?2)"
            )?;
            let rows = find.query_map(params![profile, GONE, number], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (local, name) = row?;
                if engine.get(&Key::new(part, "", &name))?.is_some_and(|c| !c.deleted) {
                    waiting.push(local);
                }
            }
        }
        let waiting = json!(waiting).to_string();
        let tx = engine.db().unchecked_transaction()?;
        for (hash, version) in named {
            tx.execute(
                "DELETE FROM app_bases WHERE profile = ? AND part = ? AND local = ? AND version <= ? AND version <> ?",
                params![profile, part, hash, number, version],
            )?;
        }
        tx.execute(
            "DELETE FROM app_shown WHERE profile = ? AND part = ? AND number <= ? AND digest = ? AND local NOT IN (SELECT value FROM json_each(?)) AND NOT ?",
            params![profile, part, number, GONE, waiting, t.of_all()],
        )?;
        tx.execute(
            "DELETE FROM app_bases AS old WHERE profile = ?1 AND part = ?2 AND version <= ?3 AND
             (version < (SELECT max(version) FROM app_bases WHERE profile = ?1 AND part = ?2 AND local = old.local AND version <= ?3)
               OR NOT EXISTS (SELECT 1 FROM app_shown WHERE profile = ?1 AND part = ?2 AND local = old.local))",
            params![profile, part, number],
        )?;
        Ok(tx.commit()?)
    }

    /// Whether something that's here has no record at all, not even a deletion. The device couldn't read it any more before it was sent, or this
    /// kind of data was turned off for a while.
    fn lacks_records(&self, engine: &Engine, profile: &str, t: Type) -> Result<bool, Error> {
        let part = t.part();
        if matches!(t, Type::Visits | Type::VisitDeletions) {
            return Ok(false); // they end by themselves, and what's stored isn't remembered
        }
        let shared = if t == Type::Bookmarks { Some(String::new()) } else { self.shared(engine, "profile", profile)? };
        let Some(shared) = shared else { return Ok(false) };
        for known in self.all(engine, profile, part, false)? {
            if known.digest.as_deref() != Some(GONE) && !known.name.starts_with('=') && !engine.has(&t.key(&shared, &known.name))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn own_folders(&self, engine: &Engine, profile: &str) -> Result<Vec<Known>, Error> {
        let mut find = engine.db().prepare_cached(&format!("{KNOWN} AND name GLOB '=*'"))?;
        Ok(find.query_map([profile, Type::Bookmarks.part()], known)?.collect::<Result<_, _>>()?)
    }

    /// Which of Tangent's own folders there are right now. Say it before [`Bridge::updates`] of bookmarks. Chromium doesn't report a folder that
    /// was made and removed again, or one that was lost in a crash.
    pub fn folders(&self, engine: &Engine, profile: &str, folders: Vec<Message>) -> Result<(), Error> {
        let part = Type::Bookmarks.part();
        let known = self.own_folders(engine, profile)?.into_iter().map(|k| (k.name, k.called));
        let here = folders.iter().filter_map(items::read).filter_map(|f| if let Found::Own { id, what } = f { Some((own_name(&what), id)) } else { None });
        if known.collect::<HashSet<_>>() == here.collect::<HashSet<_>>() {
            return Ok(());
        }
        engine.db().execute("DELETE FROM app_shown WHERE profile = ? AND part = ? AND name LIKE '=%'", [profile, part])?;
        for folder in folders {
            if let Some(Found::Own { id, what }) = items::read(&folder) {
                self.show(engine, profile, part, &Type::Bookmarks.hash(&id), &own_name(&what), Some(OWN), 0, &id, None)?;
            }
        }
        Ok(())
    }

    /// What a type gets first. It's empty apart from the folders that Chromium always has. Everything else follows once it has told what
    /// it has itself. That way Chromium never decides between its data and the account's.
    pub fn first(&self, t: Type) -> Vec<Entity> {
        let folders: &[&str] = if t == Type::Bookmarks { &items::PERMANENT } else { &[] };
        folders.iter().map(|name| Entity { permanent: (*name).into(), version: 1, ..Entity::default() }).collect()
    }

    /// Changes made in the browser. They're stored when this returns. Before each [`Bridge::updates`], commit until there are none left.
    pub fn commit(&mut self, engine: &mut Engine, profile: &str, t: Type, entities: Vec<Entity>, now: i64) -> Result<Committed, Error> {
        if !self.joined(engine, profile, t.part())? {
            let number = self.next(engine)?;
            let later = self.stage(engine, profile, t, entities, number)?;
            return Ok(Committed { number, later });
        }
        if let Some((_, named)) = self.resumed.get_mut(&(profile.to_string(), t)) {
            for entity in &entities {
                named.entry(entity.hash.clone()).or_insert(entity.version);
            }
        }
        let Some(shared) = self.shared(engine, "profile", profile)? else {
            return Ok(Committed { number: self.next(engine)?, later: entities.into_iter().map(|e| e.hash).collect() });
        };
        arrive_in(&mut self.homes, engine, profile, t, &shared)?;
        if t == Type::Bookmarks {
            self.doubt_last_updates(engine, profile, &entities)?;
        }
        let store = |engine: &mut Engine| self.store_changes(engine, profile, &shared, t, entities, now);
        if matches!(t, Type::Bookmarks | Type::Passwords) {
            engine.together(store)
        } else {
            store(engine)
        }
    }

    fn store_changes(&self, engine: &mut Engine, profile: &str, shared: &str, t: Type, entities: Vec<Entity>, now: i64) -> Result<Committed, Error> {
        let number = self.next(engine)?;
        let mut waits = Vec::new();
        for entity in entities.iter().filter(|e| t == Type::Spaces && !e.deleted) {
            if !self.knows_profile(engine, &entity.contents)? {
                waits.push(entity.hash.clone());
            }
        }
        let entities: Vec<Entity> = entities.into_iter().filter(|e| !waits.contains(&e.hash)).collect();
        let later = match t {
            Type::Bookmarks => self.commit_items(engine, profile, shared, entities, number, now)?,
            Type::VisitDeletions => {
                // The browser forgets one when it's stored here. That doesn't take it back.
                for entity in entities.iter().filter(|e| !e.deleted) {
                    let value = types::read(t, &entity.contents);
                    let Some(name) = types::name(t, &entity.contents, "").filter(|n| types::write(t, n, &value).is_some()) else { continue };
                    // The page may have been opened again since then.
                    self.delete_visits(engine, shared, &name, value, entity.time.min(now))?;
                    // If history is older after a crash, it gets its own deletion back.
                    self.show(engine, profile, t.part(), &entity.hash, &name, Some(TAKEN), number, &name, None)?;
                }
                Vec::new()
            }
            Type::Visits => {
                for entity in self.without_deleted(engine, shared, entities)? {
                    self.commit_one(engine, profile, shared, t, entity, number, now)?;
                }
                Vec::new()
            }
            _ => {
                // An address that was deleted for being the same as another one can come together with that one.
                let (gone, here): (Vec<_>, Vec<_>) = entities.into_iter().partition(|e| e.deleted && t == Type::Addresses);
                for entity in here.into_iter().chain(gone) {
                    self.commit_one(engine, profile, shared, t, entity, number, now)?;
                }
                waits
            }
        };
        self.tell(engine, profile, t.part(), number)?;
        Ok(Committed { number, later })
    }

    /// Collects these for [`Bridge::join`]. Returns what's in a space that isn't known yet. The browser has to offer that again, because joining
    /// can't say where it is.
    fn stage(&mut self, engine: &Engine, profile: &str, t: Type, entities: Vec<Entity>, number: i64) -> Result<Vec<String>, Error> {
        let mut later = Vec::new();
        if t == Type::Bookmarks {
            if !self.joined(engine, "", "space")? {
                return Err(Error::Broken("join the spaces first"));
            }
            let mut items = Vec::new();
            for entity in &entities {
                match items::read(&entity.contents).filter(|_| !entity.deleted) {
                    Some(Found::Own { id, what }) => self.show(engine, profile, t.part(), &entity.hash, &own_name(&what), Some(OWN), number, &id, None)?,
                    Some(Found::Item(item)) => items.push((&entity.hash, item)),
                    None => self.forget(engine, profile, t.part(), &entity.hash)?,
                }
            }
            let waits = self.without_space(engine, profile, items.iter().map(|(_, item)| item))?;
            later = items.iter().filter(|(_, item)| waits.contains(&item.id)).map(|(hash, _)| (*hash).clone()).collect();
        }
        let all = self.staged.chromium.entry((profile.into(), t)).or_default();
        for entity in entities.into_iter().filter(|e| !later.contains(&e.hash)) {
            if entity.deleted {
                all.remove(&entity.hash);
            } else {
                let version = if entity.version == 0 { 0 } else { number };
                all.insert(entity.hash, (entity.contents, version));
            }
        }
        Ok(later)
    }

    fn commit_one(&self, engine: &mut Engine, profile: &str, shared: &str, t: Type, entity: Entity, number: i64, now: i64) -> Result<(), Error> {
        let part = t.part();
        let mut known = self.known(engine, profile, part, &entity.hash)?;
        if entity.version == 0 && t != Type::Visits && !entity.deleted && known.as_ref().is_some_and(|k| k.digest.is_none()) {
            return Ok(()); // only snapshots have no base version
        }
        let (before, mut replaces) = base(engine.db(), profile, part, &entity, known.as_ref())?;
        let mut time = replaces.unwrap_or(0);
        if entity.deleted {
            let Some(mut known) = known else { return Ok(()) };
            if t == Type::Addresses && let Some((twin, stays)) = self.twin(engine, profile, shared, &known)? {
                if twin.key.name != known.name {
                    (known.name, replaces) = (twin.key.name, Some(twin.time));
                }
                for card in engine.list("card", shared)? {
                    if card.value.as_ref().is_some_and(|v| v["address"] == *known.name) {
                        self.set_other(engine, profile, Type::Payments, &card, json!({"address": stays}))?;
                    }
                }
            }
            let key = t.key(shared, &known.name);
            if entity.version == 0 {
                self.delete(engine, key, now)?;
            } else {
                if t.of_all() {
                    self.empty(engine, part, &known.name, &|engine, item| engine.recorded(item, None, None, entity.time, now).map(drop))?;
                }
                time = engine.recorded(key, None, replaces, entity.time, now)?;
                remember(engine.db(), profile, part, &entity.hash, number, GONE, time)?;
                if t == Type::Profiles {
                    forget_profile(engine.db(), &known.called)?;
                }
            }
            // After a crash it may be there again.
            return self.show(engine, profile, part, &entity.hash, &known.name, Some(GONE), number, &known.called, None);
        }
        // Only history that was uploaded later can be from another device.
        let here = ["".into(), self.before(), cache_guid(engine)];
        let device = entity.contents.text(2).filter(|d| t == Type::Visits && !here.iter().any(|h| h == d)).unwrap_or(&self.device);
        let Some(called) = types::name(t, &entity.contents, device) else { return Ok(()) };
        // Two devices can each have a visit at the same microsecond, which is all that Chromium tells them apart by.
        if let Some(row) = known.as_ref().filter(|_| t == Type::Visits)
            && engine.get(&Key::new(part, shared, &row.name))?.and_then(|c| c.value).is_some_and(|v| v["device"].as_str().is_some_and(|d| d != device))
        {
            known = None;
        }
        let mut name = known.as_ref().map_or(called.clone(), |k| k.name.clone());
        // An edit of one that another device has deleted meanwhile stays a lost edit.
        if t.of_all() && known.as_ref().is_none_or(|k| entity.version == -1 && k.digest.as_deref() == Some(GONE)) {
            name = self.free_name(engine, part, name)?;
            if t == Type::Profiles && known.as_ref().is_some_and(|k| k.name != name) {
                forget_profile(engine.db(), &called)?; // nothing in it has a record in this one yet
            }
        }
        let mut value = types::read(t, &entity.contents);
        if t == Type::Visits {
            value["device"] = json!(device);
        }
        // A deletion after a crash names only the hash, even if the creation's answer never arrived.
        if known.is_none() && entity.version == -1 && t != Type::Visits {
            self.show(engine, profile, part, &entity.hash, &name, None, number, &called, None)?;
        }
        let key = t.key(shared, &name);
        let old = engine.get(&key)?;
        let mut edit = types::changed(engine, &before, &types::core(t, &value), &value);
        let mut record = value.clone();
        let mut other = self.name_other(engine, profile, t, &name, &mut record)?;
        if let Some((field, _)) = names_other(t, &name).filter(|(field, _)| edit.get(field).is_some()) {
            edit[field] = record[field].clone();
        } else {
            other = other.filter(|o| known.as_ref().is_some_and(|k| k.tab.as_ref() == Some(o))); // it still waits
        }
        if t == Type::Forms && entity.version != 0 && let Some(old) = old.as_ref().filter(|c| !c.deleted) && !only_news(engine, old, &value, &mut edit, now)? {
            replaces = Some(old.time); // the last use is no later than the account's, so it can't say when this was
        }
        let old = old.and_then(|c| c.value).map(|v| t.wrap(v, &key));
        let differs = |old: &Value| types::core(t, &over(old, &edit)) != types::core(t, old);
        let theirs = t == Type::Visits && device != self.device && old.is_some(); // only that device knows more about it
        if !theirs && edit != json!({}) && (entity.version != 0 || old.as_ref().is_none_or(differs)) {
            types::send_along(t, old.as_ref(), &value, &mut edit);
            let fields = if old.is_some() { edit } else { record };
            let edited = value["used"].as_i64().filter(|_| t == Type::Forms).unwrap_or(entity.time);
            let Some(saved) = self.save(engine, profile, t, &entity, &key, fields, (&before, replaces), (number, edited, now))? else { return Ok(()) };
            time = saved;
        }
        let mut stored = engine.get(&key)?.and_then(|c| c.value).map_or(json!({}), |v| t.wrap(v, &key));
        self.local_other(engine, profile, t, &name, &mut stored, &mut other)?;
        let mut shown = over(&stored, &value);
        if t == Type::Forms && stored["used"].as_i64() < value["used"].as_i64() {
            shown["used"] = stored["used"].clone(); // Chromium would keep its own
        }
        let shown = types::core(t, &shown);
        if shown != types::core(t, &stored) {
            engine.arrive_again_one(&key)?; // others changed something else in it
        }
        let marks = types::marks(engine, &shown);
        if entity.version != 0 && t != Type::Visits {
            remember(engine.db(), profile, part, &entity.hash, number, &marks, time)?;
        }
        self.show(engine, profile, part, &entity.hash, &name, Some(&marks), number, &called, other.as_deref())
    }

    /// An address was deleted here, and another one here says the same. Chromium does that by itself when both meet, and picks one by what they're
    /// called in this browser. Another browser may pick the other one, and then both would be gone. So the record with the lower name is the
    /// one that goes (protocol 8). If that's the other one, they trade records here. Returns the one to delete, and the name of the one that stays.
    fn twin(&self, engine: &Engine, profile: &str, shared: &str, known: &Known) -> Result<Option<(Contents, String)>, Error> {
        let part = Type::Addresses.part();
        let live = |name: &str| Ok::<_, Error>(engine.get(&Key::new(part, shared, name))?.and_then(|c| Some((c.value.clone()?, c))));
        let Some((value, record)) = live(&known.name)? else { return Ok(None) };
        let mut others = self.all(engine, profile, part, false)?;
        others.retain(|k| k.name != known.name);
        others.sort_by(|a, b| a.name.cmp(&b.name));
        for twin in others {
            let Some((other, lower)) = live(&twin.name)? else { continue };
            let digest = types::marks(engine, &types::core(Type::Addresses, &other));
            if seen(part, &other) != seen(part, &value) || twin.digest.as_ref() != Some(&digest) {
                continue;
            }
            if twin.name > known.name {
                return Ok(Some((record, twin.name)));
            }
            let tx = engine.db().unchecked_transaction()?;
            let rename = |local: &str, name: &str| tx.execute("UPDATE app_shown SET name = ? WHERE profile = ? AND part = ? AND local = ?", [name, profile, part, local]);
            rename(&twin.local, &known.name)?;
            rename(&known.local, &twin.name)?;
            // What's changed there next replaces that record now.
            tx.execute("UPDATE app_bases SET time = ? WHERE profile = ? AND part = ? AND local = ? AND digest = ?", params![record.time, profile, part, twin.local, digest])?;
            tx.commit()?;
            return Ok(Some((lower, known.name.clone())));
        }
        Ok(None)
    }

    // A card names its billing address, and a setting the default search engine. The browser calls both something else. Each of these is stored and
    // joined on its own, so either can come first. Nothing waits for what it names. That may never come, if a policy or the person has turned it off.

    /// Puts the account's name for what this names in place of the browser's. If there's none yet, a card goes without an address, and the setting
    /// goes as it is. Then this returns the browser's name.
    fn name_other(&self, engine: &Engine, profile: &str, t: Type, name: &str, value: &mut Value) -> Result<Option<String>, Error> {
        let Some((field, to)) = names_other(t, name) else { return Ok(None) };
        let Some(local) = value[field].as_str().map(String::from) else { return Ok(None) };
        if to == Type::Profiles {
            value[field] = json!(self.shared(engine, "profile", &local)?.ok_or(Error::Broken("join the profiles first"))?);
            return Ok(None);
        }
        let known = self.known(engine, profile, to.part(), &to.hash(&local))?;
        if let Some(known) = known.filter(|k| k.digest.as_deref() != Some(GONE)) {
            value[field] = json!(known.name);
            return Ok(None);
        }
        if to == Type::SearchEngines {
            return Ok(Some(local));
        }
        if let Value::Object(fields) = value {
            fields.remove(field);
        }
        Ok(Some(local))
    }

    /// The opposite, for a record. `waits` is the browser's name for what the record should name. Once it does that, the record counts.
    fn local_other(&self, engine: &Engine, profile: &str, t: Type, name: &str, value: &mut Value, waits: &mut Option<String>) -> Result<(), Error> {
        let (Some((field, to)), Value::Object(fields)) = (names_other(t, name), value) else { return Ok(()) };
        let local = match fields.get(field).and_then(Value::as_str) {
            Some(named) if to == Type::Profiles => {
                // If that one was deleted, it belongs to the first (8.1).
                let home = if engine.get(&Key::new("profile", "", named))?.is_some_and(|p| !p.deleted) { named.to_string() } else { first_profile(engine)? };
                self.by_name(engine, "", "profile", &home)?.filter(|k| k.digest.as_deref().is_some_and(|d| d != GONE)).map(|k| k.called)
            }
            Some(named) if to != Type::SearchEngines || waits.as_deref() != Some(named) => {
                *waits = None;
                let here = self.by_name(engine, profile, to.part(), named)?.filter(|k| k.digest.as_deref() != Some(GONE));
                here.map(|k| k.called).or_else(|| Some(named.to_string()).filter(|n| is_built_in(n)))
            }
            _ => waits.clone(),
        };
        match local {
            Some(local) => fields.insert(field.into(), json!(local)),
            None => fields.remove(field),
        };
        Ok(())
    }

    /// Some addresses, search engines or profiles may be new, gone or have a name now. What waited for one names it, and what looks different in the
    /// browser is given again.
    fn match_others(&self, engine: &mut Engine, profile: &str, shared: &str, t: Type) -> Result<(), Error> {
        for mut record in naming(engine, shared, t)? {
            let name = t.name(&record.key);
            let Some((field, to)) = names_other(t, &name) else { continue };
            let here = self.by_name(engine, profile, t.part(), &name)?.filter(|k| k.digest.as_deref() != Some(GONE));
            let mut waits = here.as_ref().and_then(|k| k.tab.clone());
            if let Some(local) = &waits {
                let value = t.wrap(record.value.clone().unwrap_or_default(), &record.key);
                let mut named = json!({field: local});
                // With a record of its own, even a deletion, that's the account's name and not the browser's.
                let untranslated = value[field] == **local && !engine.has(&to.key(shared, local))?;
                if (value[field].is_null() || untranslated) && self.name_other(engine, profile, t, &name, &mut named)?.is_none() {
                    if named[field] != value[field] {
                        self.set_other(engine, profile, t, &record, named)?;
                        record = engine.get(&record.key)?.unwrap_or(record);
                    }
                    waits = None;
                }
            }
            let mut value = t.wrap(record.value.unwrap_or_default(), &record.key);
            self.local_other(engine, profile, t, &name, &mut value, &mut waits)?;
            // A card is given even without its address. A new default waits for its engine, even if it replaces an old one.
            let mut give = here.is_none() && t != Type::Payments;
            if let Some(here) = here {
                if waits != here.tab {
                    engine.db().execute("UPDATE app_shown SET tab = NULL WHERE profile = ? AND part = ? AND local = ?", [profile, t.part(), &here.local])?;
                }
                if here.digest.is_some_and(|d| d != types::marks(engine, &types::core(t, &value))) {
                    give = true;
                }
            }
            if give && types::write(t, &name, &value).is_some() {
                engine.arrive_again_one(&record.key)?;
            }
        }
        Ok(())
    }

    /// Addresses or search engines are about to join again. One that was lost before it was sent can get another name then. What names it waits for
    /// that, as if it had come first.
    fn wait_for_lost(&self, engine: &mut Engine, profile: &str, shared: &str, lost: Type) -> Result<(), Error> {
        let t = match lost {
            Type::Addresses => Type::Payments,
            Type::SearchEngines => Type::Preferences,
            _ => return Ok(()),
        };
        for record in naming(engine, shared, t)? {
            let name = t.name(&record.key);
            let Some((field, _)) = names_other(t, &name) else { continue };
            let value = t.wrap(record.value.clone().unwrap_or_default(), &record.key);
            let Some(named) = value[field].as_str().filter(|n| !is_built_in(n)) else { continue };
            let Some(here) = self.by_name(engine, profile, lost.part(), named)?.filter(|k| k.digest.as_deref() != Some(GONE)) else { continue };
            if engine.has(&lost.key(shared, named))? {
                continue;
            }
            let untranslated = if lost == Type::SearchEngines { json!(here.called) } else { Value::Null }; // as in `name_other`
            if value[field] != untranslated {
                self.set_other(engine, profile, t, &record, json!({field: untranslated}))?;
            }
            engine.db().execute("UPDATE app_shown SET tab = ? WHERE profile = ? AND part = ? AND name = ?", [&here.called, profile, t.part(), &name])?;
        }
        Ok(())
    }

    /// Nobody decides this now. So it's no later than the last edit of the record, and an edit that isn't here yet still counts.
    fn set_other(&self, engine: &mut Engine, profile: &str, t: Type, record: &Contents, fields: Value) -> Result<(), Error> {
        let time = match engine.recorded(record.key.clone(), Some(t.unwrap(fields, &record.key)), Some(record.time), 0, record.time) {
            Err(Error::TooLarge) => return Ok(()), // it goes without
            time => time?,
        };
        engine.db().execute(
            "UPDATE app_bases SET time = ?1 WHERE profile = ?2 AND part = ?3 AND time = ?4 AND
             local = (SELECT local FROM app_shown WHERE profile = ?2 AND part = ?3 AND name = ?5)",
            params![time, profile, t.part(), record.time, t.name(&record.key)],
        )?;
        Ok(())
    }

    /// Returns the time of the edit. `None`: a record can't hold it. Then it stays as it is in the browser, the account keeps what it has, and the
    /// next change here is compared with what this one was compared with.
    #[allow(clippy::too_many_arguments)]
    fn save(
        &self, engine: &mut Engine, profile: &str, t: Type, entity: &Entity, key: &Key, fields: Value, (before, replaces): (&[u8], Option<i64>),
        (number, edited, now): (i64, i64, i64),
    ) -> Result<Option<i64>, Error> {
        let fields = t.unwrap(fields, key);
        let saved = if entity.version == 0 {
            engine.edit(key.clone(), fields, now).map(|()| 0)
        } else {
            engine.recorded(key.clone(), Some(fields), replaces, edited, now)
        };
        if saved != Err(Error::TooLarge) {
            return saved.map(Some);
        }
        if !engine.has(key)? {
            self.forget(engine, profile, t.part(), &entity.hash)?;
        }
        if let Some(time) = replaces.filter(|_| entity.version != 0) {
            remember(engine.db(), profile, t.part(), &entity.hash, number, before, time)?;
        }
        Ok(None)
    }

    /// What the browser must change. Once it has done that, it stores the number.
    pub fn updates(&mut self, engine: &mut Engine, profile: &str, t: Type) -> Result<Updates, Error> {
        let part = t.part();
        if t == Type::Visits && self.wants_visits(engine, profile)? {
            return Ok(Updates::default());
        }
        let joined = self.join_number(engine, profile, part)?;
        let Some(shared) = self.shared(engine, "profile", profile)?.filter(|_| joined.is_some()) else { return Ok(Updates::default()) };
        arrive_in(&mut self.homes, engine, profile, t, &shared)?;
        let place = (profile.to_string(), t);
        if let Some((number, named)) = self.resumed.remove(&place) {
            self.forget_bases(engine, profile, t, number, &named)?;
        }
        let mut updates = if t == Type::Bookmarks {
            let updates = self.update_items(engine, profile, &shared)?;
            // With nothing to commit since the ones before, those are all in the browser.
            self.last_items.remove(profile);
            if let Some(number) = updates.number {
                self.last_items.insert(profile.into(), (number, updates.entities.iter().map(|e| e.hash.clone()).collect()));
            }
            updates
        } else {
            if matches!(t, Type::Payments | Type::Preferences | Type::Spaces) {
                self.match_others(engine, profile, &shared, t)?;
            }
            let updates = self.update_others(engine, profile, &shared, t)?;
            match t {
                Type::Addresses => self.match_others(engine, profile, &shared, Type::Payments)?,
                Type::SearchEngines => self.match_others(engine, profile, &shared, Type::Preferences)?,
                Type::Profiles => self.match_others(engine, profile, &shared, Type::Spaces)?,
                _ => {}
            }
            updates
        };
        if updates.number.is_some() {
            self.replaced.insert(place, std::mem::take(&mut updates.replaced));
        }
        // After joining it's told a number even if nothing changes, or it would have to join again next time.
        if updates.entities.is_empty() && self.told(engine, profile, part)? >= joined {
            updates.number = None;
        } else if let Some(number) = updates.number {
            self.tell(engine, profile, part, number)?;
        }
        Ok(updates)
    }

    /// Whether [`Bridge::updates`] has something from other devices to give.
    pub fn has_arrived(&self, engine: &Engine, profile: &str, t: Type) -> Result<bool, Error> {
        let Some(shared) = self.shared(engine, "profile", profile)? else { return Ok(false) };
        let of = if t == Type::Bookmarks { "" } else { &shared };
        if t.kinds().len() > 1 {
            return Ok(engine.arrived(t.kinds(), of)?.iter().any(|c| t.holds(&c.key)));
        }
        engine.has_arrived_for(t.part(), of)
    }

    fn update_others(&self, engine: &mut Engine, profile: &str, shared: &str, t: Type) -> Result<Updates, Error> {
        let part = t.part();
        let (mut arrived, again) = (engine.arrived(t.kinds(), shared)?, self.all(engine, profile, part, true)?);
        arrived.retain(|c| t.holds(&c.key));
        let number = self.next(engine)?;
        let mut todo: BTreeMap<String, Option<Contents>> = BTreeMap::new();
        for known in again {
            let contents = engine.get(&t.key(shared, &known.name))?;
            todo.insert(known.name, contents);
        }
        todo.extend(arrived.iter().map(|c| (t.name(&c.key), Some(c.clone()))));
        let deletions = if t == Type::Visits && !todo.is_empty() { engine.list(Type::VisitDeletions.part(), shared)? } else { Vec::new() };

        let listed = t == Type::Visits && self.join_number(engine, profile, HISTORY)? == Some(LISTED);
        if listed {
            self.history(engine, profile, COMPARED)?;
        }

        let (mut entities, mut replaced) = (Vec::new(), HashMap::new());
        for (name, contents) in todo {
            let known = self.by_name(engine, profile, part, &name)?;
            let time = contents.as_ref().map_or(0, |c| c.time);
            let value = contents.as_ref().filter(|c| t != Type::Visits || !visit_deleted(c, &deletions)).and_then(|c| Some(t.wrap(c.value.clone()?, &c.key)));
            let Some(mut value) = value else {
                if let Some(known) = known.filter(|k| k.digest.as_deref() != Some(GONE)) {
                    // `visits-deleted` removes visits. Chromium ends if it's told to delete one.
                    if t == Type::Visits {
                        self.forget(engine, profile, part, &known.local)?;
                        continue;
                    }
                    if contents.is_none() {
                        continue; // only a deletion deletes, and [`Bridge::start`] offers this one again
                    }
                    self.show(engine, profile, part, &known.local, &name, Some(GONE), number, &known.called, None)?;
                    replaced.insert(known.local.clone(), Some(known.clone()));
                    entities.push(Entity { hash: known.local, version: number, deleted: true, time, ..Entity::default() });
                }
                continue;
            };
            let origin = value["device"].clone();
            if t == Type::Visits && origin == self.device {
                if known.as_ref().map_or(!listed, |k| k.digest.is_some()) {
                    continue;
                }
                // It was lost in a crash. Chromium only takes visits from other devices.
                value["device"] = json!(self.before());
            }
            let mut other = known.as_ref().and_then(|k| k.tab.clone());
            self.local_other(engine, profile, t, &name, &mut value, &mut other)?;
            let digest = types::marks(engine, &types::core(t, &value));
            if known.as_ref().is_some_and(|k| k.digest.as_deref() == Some(&digest)) {
                continue;
            }
            let mut called = known.as_ref().map_or_else(|| name.clone(), |k| k.called.clone());
            // Two addresses can have traded records, and then someone brings back the one that went. Its ID is in use here, but any other will do.
            let in_use = |k: Known| k.name != name && k.digest.as_deref() != Some(GONE);
            if matches!(t, Type::Addresses | Type::Payments | Type::SearchEngines | Type::Spaces | Type::Profiles) && known.is_none() && self.known(engine, profile, part, &t.hash(&name))?.is_some_and(in_use) {
                let key = t.key(shared, &name);
                called = t.name(&Key { name: types::id_from(&[&key.name, "another"]), ..key });
            }
            let Some(mut contents) = types::write(t, &called, &value) else { continue };
            let mut hash = t.hash(&types::tag(t, &called, &contents));
            if t == Type::Visits {
                // Another device can have one at the same microsecond. Then this one goes next to it, in the same millisecond.
                let at = contents.number(1).unwrap_or(0);
                for i in 1..1000 {
                    let other = match &known {
                        Some(k) => k.local != hash,
                        None => match self.known(engine, profile, part, &hash)? {
                            Some(k) => engine.get(&Key::new(part, shared, &k.name))?.and_then(|c| c.value).is_some_and(|v| v["device"] != origin),
                            None => false,
                        },
                    };
                    if !other {
                        break;
                    }
                    contents.set(1, at - at % 1000 + (at + i) % 1000);
                    hash = t.hash(&types::tag(t, &called, &contents));
                }
            }
            let hash = known.as_ref().map_or(hash, |k| k.local.clone());
            // Two records can be the same thing to Chromium. It keeps the first.
            let here = self.known(engine, profile, part, &hash)?;
            if here.as_ref().is_some_and(|k| k.name != name && k.digest.as_deref() != Some(GONE)) {
                continue;
            }
            if t != Type::Visits && t != Type::VisitDeletions {
                remember(engine.db(), profile, part, &hash, number, &digest, time)?;
            }
            self.show(engine, profile, part, &hash, &name, Some(&digest), number, &called, other.as_deref())?;
            replaced.insert(hash.clone(), here);
            entities.push(Entity { hash, version: number, time, contents, ..Entity::default() });
        }
        // Chromium must not take an address for the same as one that goes with it. But a new profile comes before the last other one goes.
        entities.sort_by_key(|e| e.deleted == t.of_all());
        engine.applied(&arrived)?;
        Ok(Updates { number: Some(number), entities, replaced, ..Updates::default() })
    }

    /// Instead of storing these of the last [`Bridge::updates`], the browser left them as they are, because the person just changed them. What
    /// they changed counts as that, and the rest is given again.
    pub fn refused(&mut self, engine: &mut Engine, profile: &str, t: Type, hashes: &[String]) -> Result<(), Error> {
        let part = t.part();
        // Snapshot callers never name a server version.
        engine.db().execute("DELETE FROM app_bases WHERE profile = ? AND part = ?", [profile, part])?;
        let Some(replaced) = self.replaced.get(&(profile.to_string(), t)) else { return Ok(()) };
        for hash in hashes {
            let Some(before) = replaced.get(hash) else { continue };
            let Some(now) = self.known(engine, profile, part, hash)? else { continue };
            match before {
                Some(k) => self.show(engine, profile, part, hash, &k.name, k.digest.as_deref(), k.number, &k.called, k.tab.as_deref())?,
                None => self.forget(engine, profile, part, hash)?,
            }
            if t != Type::Bookmarks && let Some(shared) = self.shared(engine, "profile", profile)? {
                engine.arrive_again_one(&t.key(&shared, &now.name))?;
            }
        }
        Ok(())
    }

    /// Everything the browser has of a type right now. What's missing without having been removed was lost, and is given again.
    pub fn present(&self, engine: &Engine, profile: &str, t: Type, hashes: &HashSet<String>) -> Result<(), Error> {
        for known in self.all(engine, profile, t.part(), false)? {
            let lost = known.digest.as_deref().is_some_and(|d| !matches!(d, GONE | OWN)) && !hashes.contains(&known.local);
            if lost {
                self.show(engine, profile, t.part(), &known.local, &known.name, None, known.number, &known.called, known.tab.as_deref())?;
            }
        }
        Ok(())
    }

    /// Whether history waits for [`Bridge::add_visits`]. Chromium doesn't offer visits from before it started this type.
    pub fn wants_visits(&self, engine: &Engine, profile: &str) -> Result<bool, Error> {
        Ok(self.shared(engine, "profile", profile)?.is_some() && self.join_number(engine, profile, HISTORY)?.is_none())
    }

    fn history(&self, engine: &Engine, profile: &str, state: i64) -> Result<(), Error> {
        engine.db().execute("INSERT OR REPLACE INTO app_joined VALUES (?, ?, ?)", params![profile, HISTORY, state])?;
        Ok(())
    }

    /// All visits that Chromium has stored since it stored a number for this type, of at least the last 90 days and also those from other devices.
    /// Fails with `Broken` as long as the account wasn't read, because it can have deleted some of them.
    pub fn add_visits(&mut self, engine: &mut Engine, profile: &str, visits: Vec<Message>, now: i64) -> Result<(), Error> {
        self.add_visit_page(engine, profile, visits, now, true)
    }

    // An interrupted listing must be requested again, including after a restart.
    pub(crate) fn add_visit_page(&mut self, engine: &mut Engine, profile: &str, visits: Vec<Message>, now: i64, last: bool) -> Result<(), Error> {
        let Some(shared) = self.shared(engine, "profile", profile)? else { return Ok(()) };
        if engine.must_read_everything(now)? {
            return Err(Error::Broken("finish syncing first"));
        }
        let t = Type::Visits;
        arrive_in(&mut self.homes, engine, profile, t, &shared)?;
        let recent = visits.into_iter().filter(|m| m.number(1).is_some_and(|at| types::to_ms(at) > now - 90 * 86_400_000));
        let entities = recent.map(|contents| Entity { hash: t.hash(&types::tag(t, "", &contents)), contents, ..Entity::default() }).collect();
        let entities = self.without_deleted(engine, &shared, entities)?;
        engine.together(|engine| entities.into_iter().try_for_each(|e| self.commit_one(engine, profile, &shared, t, e, 0, now)))?;
        if last { self.history(engine, profile, LISTED)?; }
        Ok(())
    }

    /// Chromium only takes visits from other devices. So this is what it calls this one when it gets back a visit that it has lost.
    fn before(&self) -> String {
        types::id_from(&[&self.device, "before"])
    }

    /// Visits can be read in the browser just before someone deletes them. Those aren't sent any more.
    fn without_deleted(&self, engine: &Engine, shared: &str, mut visits: Vec<Entity>) -> Result<Vec<Entity>, Error> {
        let deletions = engine.list(Type::VisitDeletions.part(), shared)?;
        if !deletions.is_empty() {
            let key = Key::new(Type::Visits.part(), shared, "");
            visits.retain(|e| e.deleted || !visit_deleted(&Contents::new(key.clone(), e.time, types::read(Type::Visits, &e.contents)), &deletions));
        }
        Ok(visits)
    }

    fn delete_visits(&self, engine: &mut Engine, shared: &str, name: &str, value: Value, now: i64) -> Result<(), Error> {
        let key = Type::VisitDeletions.key(shared, name);
        if engine.get(&key)?.is_some() {
            return Ok(());
        }
        engine.edit(key.clone(), value, now)?;
        let deletion: Vec<Contents> = engine.get(&key)?.into_iter().collect();
        engine.applied(&deletion)?;
        for visit in engine.list(Type::Visits.part(), shared)? {
            if visit_deleted(&visit, &deletion) {
                engine.delete(visit.key, now)?;
            }
        }
        Ok(())
    }

    // ---- Bookmarks ----

    /// Chromium leaves an entry with an unsent change as it is, and then also what depends on it: a folder that goes but has something new in it, or
    /// what belongs in a folder that the person has just deleted. Nothing tells which those are. So if something was changed here since the last
    /// updates, perhaps just before they arrived, all of them are given again. A change to what they brought was made after that.
    fn doubt_last_updates(&mut self, engine: &Engine, profile: &str, entities: &[Entity]) -> Result<(), Error> {
        let Some((number, hashes)) = self.last_items.remove(profile) else { return Ok(()) };
        if entities.iter().all(|e| matches!(e.version, v if v == 0 || v == number)) {
            return Ok(()); // 0 is for snapshots, which have `refused`
        }
        let tx = engine.db().unchecked_transaction()?;
        for hash in hashes {
            tx.execute("UPDATE app_shown SET digest = NULL WHERE profile = ? AND part = ? AND local = ?", [profile, Type::Bookmarks.part(), &hash])?;
        }
        Ok(tx.commit()?)
    }

    fn commit_items(&self, engine: &mut Engine, profile: &str, shared: &str, entities: Vec<Entity>, number: i64, now: i64) -> Result<Vec<String>, Error> {
        let part = Type::Bookmarks.part();
        let (mut found, mut gone, mut later) = (Vec::new(), Vec::new(), Vec::new());
        for entity in entities {
            let known = self.known(engine, profile, part, &entity.hash)?;
            if entity.version == 0 && !entity.deleted && known.as_ref().is_some_and(|k| k.digest.is_none()) {
                continue; // as in `commit_one`
            }
            if entity.deleted {
                if let Some(known) = known {
                    if known.name.starts_with('=') {
                        self.forget(engine, profile, part, &entity.hash)?;
                    } else {
                        self.show(engine, profile, part, &entity.hash, &known.name, Some(GONE), number, &known.called, known.tab.as_deref())?;
                        gone.push((known.name, entity));
                    }
                }
                continue;
            }
            match items::read(&entity.contents) {
                Some(Found::Own { id, what }) => self.show(engine, profile, part, &entity.hash, &own_name(&what), Some(OWN), number, &id, None)?,
                Some(Found::Item(item)) => found.push((entity, item)),
                None => {}
            }
        }
        let waits = self.without_space(engine, profile, found.iter().map(|(_, item)| item))?;
        for (entity, item) in found {
            let hash = entity.hash.clone();
            let known = self.known(engine, profile, part, &hash)?;
            // A rejoin in another profile can have given the UUID a new record since it left this one.
            let current = known.as_ref().filter(|k| entity.version != -1 || k.digest.as_deref() != Some(GONE));
            let name = if let Some(k) = current { k.name.clone() } else { self.item_name(engine, &item.id)? };
            let Some(parent) = self.parent(engine, profile, &item.parent)?.filter(|_| !waits.contains(&item.id)) else {
                later.push(hash);
                continue;
            };
            if known.is_none() && entity.version == -1 {
                self.show(engine, profile, part, &hash, &name, None, number, &item.id, item.tab.as_deref())?;
            }
            let key = Key::new(part, "", &name);
            let old = engine.get(&key)?.and_then(|c| c.value);
            let old_order = old.as_ref().and_then(|o| o["order"].as_str()).filter(|o| position::from_order(o, &name) == item.position);
            let order = old_order.map_or_else(|| position::to_order(&item.position), String::from);
            let here = items::shown(&item.value, &item.parent, &item.position);
            let mut value = item.value;
            (value["parent"], value["order"], value["profile"]) = (json!(parent), json!(order), json!(shared));
            // CopySpaceFolderTo keeps each UUID. Chromium calls the copy new, even if we just recorded the removal
            // in the other profile. Use that UUID's last non-deletion there, including its time, for any edits it carries.
            let copied = if entity.version == -1 && old.is_some() {
                engine.db().prepare_cached(
                    "SELECT b.digest, b.time FROM app_shown s JOIN app_bases b USING(profile, part, local)
                     WHERE s.part = 'item' AND s.name = ? AND s.local = ? AND s.profile <> ? AND b.digest <> ? ORDER BY b.version DESC LIMIT 1"
                )?.query_row(params![name, hash, profile, GONE], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))).optional()?
            } else {
                None
            };
            let moved = copied.is_some();
            let (before, replaces) = match copied {
                Some((digest, time)) => (digest, Some(time)),
                None => base(engine.db(), profile, part, &entity, known.as_ref())?,
            };
            let mut time = replaces.unwrap_or(0);
            let mut edit = types::changed(engine, &before, &here, &value);
            // Chromium assigns positions again while copying. The space move doesn't reorder its contents (8.1).
            if moved && edit.get("parent").is_none() && let Some(fields) = edit.as_object_mut() {
                fields.remove("order");
            }
            // For an item in a space or folder the profile only says where it belongs if that folder is gone.
            if edit.get("parent").is_some() && !parent.contains(':') {
                edit["profile"] = json!(shared);
            }
            let differs = |old: &Value| {
                let new = over(old, &edit);
                ["parent", "order", "profile"].iter().any(|f| old[f] != new[f]) || items::core(old) != items::core(&new)
            };
            if edit != json!({}) && (entity.version != 0 || old.as_ref().is_none_or(differs)) {
                types::send_along(Type::Bookmarks, old.as_ref(), &value, &mut edit);
                let fields = if old.is_some() { edit } else { value.clone() };
                let Some(saved) = self.save(engine, profile, Type::Bookmarks, &entity, &key, fields, (&before, replaces), (number, entity.time, now))? else { continue };
                time = saved;
            }
            let stored = engine.get(&key)?.and_then(|c| c.value).unwrap_or(json!({}));
            let marks = types::marks(engine, &items::shown(&over(&stored, &value), &item.parent, &item.position));
            if entity.version != 0 {
                remember(engine.db(), profile, part, &hash, number, &marks, time)?;
            }
            self.show(engine, profile, part, &hash, &name, Some(&marks), number, &item.id, item.tab.as_deref())?;
        }
        if !gone.is_empty() {
            // Moving a space to another profile removes its items here, too. Then they're still somewhere else.
            let shown = arrangement(engine)?;
            let homes = homes(&shown);
            for (name, entity) in gone {
                let twice = self.by_name(engine, profile, part, &name)?.is_some_and(|k| k.digest.as_deref() != Some(GONE));
                if twice || is_elsewhere(&homes, &name, shared) {
                    continue;
                }
                // Nobody can delete a space's own folder. If it's gone and the space isn't, then it was moved and the account doesn't know yet, or the
                // browser ended in the middle of that. So what was in it wasn't deleted.
                if let Some(Some(space)) = homes.get(name.as_str()).map(|home| home.1) && !self.has_folder(engine, profile, space)? {
                    engine.db().execute("UPDATE app_shown SET digest = NULL WHERE profile = ? AND part = ? AND local = ?", [profile, part, &entity.hash])?;
                    continue;
                }
                let key = Key::new(part, "", &name);
                if entity.version == 0 {
                    self.delete(engine, key, now)?;
                } else {
                    let (_, replaces) = base(engine.db(), profile, part, &entity, None)?;
                    let time = engine.recorded(key, None, replaces, entity.time, now)?;
                    remember(engine.db(), profile, part, &entity.hash, number, GONE, time)?;
                }
            }
        }
        Ok(later)
    }

    /// Whether this profile has the folder of a space.
    fn has_folder(&self, engine: &Engine, profile: &str, space: &str) -> Result<bool, Error> {
        let Some(space) = self.by_name(engine, "", Type::Spaces.part(), space)? else { return Ok(false) };
        Ok(self.by_name(engine, profile, Type::Bookmarks.part(), &own_name(&Own::Space(space.called)))?.is_some())
    }

    /// Just the links that changed and the paths to them. Include deleted parents and stop at a cycle, so the same
    /// arrangement rules apply as for the whole tree. A changed folder can affect any descendant.
    fn changed_items(&self, engine: &Engine, profile: &str, arrived: &[Contents]) -> Result<Option<(Vec<Contents>, Vec<Known>)>, Error> {
        let part = Type::Bookmarks.part();
        let mut find = engine.db().prepare_cached("SELECT name FROM tree_changes WHERE profile = ?")?;
        let mut todo = find.query_map([profile], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        if !self.places.contains_key(profile) || todo.iter().any(|n| n.is_empty() || n.starts_with('=')) || self.spaces_changed(engine, profile)? {
            return Ok(None);
        }
        todo.extend(arrived.iter().map(|c| c.key.name.clone()));
        let mut records = Vec::new();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut find = engine.db().prepare_cached(&format!("{KNOWN} AND name = ?"))?;
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(c) = engine.get(&Key::new(part, "", &name))? else { continue };
            let parent = c.parent.as_deref().or_else(|| c.value.as_ref()?["parent"].as_str());
            if let Some(folder) = parent.and_then(|p| p.strip_prefix("item:")) {
                todo.push(folder.into());
            }
            rows.extend(find.query_map([profile, part, &name], known)?.collect::<Result<Vec<_>, _>>()?);
            records.push(c);
        }
        if !records.is_empty() {
            rows.extend(self.own_folders(engine, profile)?);
        }
        Ok(Some((records, rows)))
    }

    fn update_items(&mut self, engine: &mut Engine, profile: &str, shared: &str) -> Result<Updates, Error> {
        // Without any profile in the account nothing belongs anywhere, and it would all go.
        if no_profile(engine)? {
            return Ok(Updates::default());
        }
        let part = Type::Bookmarks.part();
        let arrived = engine.arrived(&[part], "")?;
        let (records, rows) = match self.changed_items(engine, profile, &arrived)? {
            Some((records, _)) if records.is_empty() && arrived.is_empty() => return Ok(Updates::default()),
            Some(changes) => changes,
            None => (engine.list_with_deletions(part, "")?, self.all(engine, profile, part, false)?),
        };
        let number = self.next(engine)?;
        let shown = arrange(&engine.list("profile", "")?, &engine.list("space", "")?, &records);
        let records: HashMap<String, Contents> = records.into_iter().map(|c| (c.key.name.clone(), c)).collect();
        // An item that came back with its space can be here twice: as it was called here before and as it was in the other profile.
        let mut spare = Vec::new();
        let mut known: HashMap<String, Known> = HashMap::new();
        for mut row in rows {
            if let Some(other) = known.get_mut(&row.name) {
                if row.is_rather_than(other) {
                    std::mem::swap(&mut row, other);
                }
                spare.push(row);
            } else {
                known.insert(row.name.clone(), row);
            }
        }

        let mut updates = Updates { number: Some(number), ..Updates::default() };
        let mut open = vec![(Place::Bar(shared.into()), items::BAR.to_string()), (Place::Bookmarks(shared.into()), items::OTHER.to_string())];
        // What belongs in a folder that isn't here yet stays where it is until then.
        let mut waits = Vec::new();
        let favorites = Place::Favorites(shared.into());
        match known.get(&own_name(&Own::Favorites)) {
            Some(folder) => open.push((favorites, folder.called.clone())),
            None => {
                updates.needs_favorites = shown.items.contains_key(&favorites);
                waits.push(favorites);
            }
        }
        for space in shown.spaces.get(shared).into_iter().flatten() {
            let place = Place::Space(space.clone());
            let here = self.by_name(engine, "", "space", space)?.map(|k| k.called);
            match here.as_ref().and_then(|here| known.get(&own_name(&Own::Space(here.clone())))) {
                Some(folder) => open.push((place, folder.called.clone())),
                None => {
                    updates.needs_spaces.extend(here.filter(|_| shown.items.contains_key(&place)));
                    waits.push(place);
                }
            }
        }

        let mut wanted = HashSet::new();
        while let Some(place) = waits.pop() {
            for name in shown.items.get(&place).into_iter().flatten() {
                wanted.insert(name.clone());
                waits.push(Place::Folder(name.clone()));
            }
        }
        while let Some((place, parent)) = open.pop() {
            for name in shown.items.get(&place).into_iter().flatten() {
                let Some(record) = records.get(name) else { continue };
                let Some(value) = &record.value else { continue };
                let row = known.get(name);
                wanted.insert(name.clone());
                // Its folder was made here and comes next.
                let unknown = value["parent"].as_str().and_then(|p| p.strip_prefix("item:")).is_some_and(|folder| !records.contains_key(folder));
                // A join can give this UUID to a different record. Its live tab stays with that record.
                let local;
                let id = if let Some(row) = row {
                    row.called.as_str()
                } else if self.item_name(engine, name)? != *name {
                    local = new_id();
                    engine.db().execute("INSERT INTO app_renamed VALUES (?, ?)", [&local, name])?;
                    &local
                } else {
                    name
                };
                if unknown && row.is_some() {
                    continue;
                }
                open.push((Place::Folder(name.clone()), id.to_string()));
                let order = value["order"].as_str().unwrap_or("");
                let position = position::from_order(order, name);
                let digest = types::marks(engine, &items::shown(value, &parent, &position));
                if row.is_some_and(|k| k.digest.as_deref() == Some(&digest)) {
                    continue;
                }
                let tab = row.and_then(|k| k.tab.clone());
                let item = Item { id: id.into(), parent: parent.clone(), position, value: value.clone(), tab };
                let Some(contents) = items::write(&item).filter(|_| types::is_id(id)) else { continue };
                let hash = Type::Bookmarks.hash(id);
                remember(engine.db(), profile, part, &hash, number, &digest, record.time)?;
                self.show(engine, profile, part, &hash, name, Some(&digest), number, id, item.tab.as_deref())?;
                updates.replaced.insert(hash.clone(), row.cloned());
                updates.entities.push(Entity { hash, version: number, time: record.time, contents, ..Entity::default() });
            }
        }
        // Only a deletion deletes, or another place. One without a record is offered again by [`Bridge::start`].
        let unwanted = known.values().filter(|k| !wanted.contains(&k.name));
        for known in unwanted.chain(&spare) {
            let name = &known.name;
            if records.contains_key(name) && !matches!(known.digest.as_deref(), Some(GONE | OWN)) && !name.starts_with('=') {
                self.show(engine, profile, part, &known.local, name, Some(GONE), number, &known.called, known.tab.as_deref())?;
                updates.replaced.insert(known.local.clone(), Some(known.clone()));
                let time = records.get(name).map_or(0, |r| r.time);
                updates.entities.push(Entity { hash: known.local.clone(), version: number, deleted: true, time, ..Entity::default() });
            }
        }
        engine.applied(&arrived)?;
        self.places.insert(profile.into(), self.places(engine)?.unwrap_or_default());
        engine.db().execute("INSERT OR IGNORE INTO tree_readers VALUES (?)", [profile])?;
        engine.db().execute("DELETE FROM tree_changes WHERE profile = ?", [profile])?;
        Ok(updates)
    }

    /// What an item's `parent` is called in records. `None`: it's in a space that isn't known yet.
    fn parent(&self, engine: &Engine, profile: &str, id: &str) -> Result<Option<String>, Error> {
        if let Some(place) = items::permanent(id) {
            return Ok(Some(place.into()));
        }
        let known = self.known(engine, profile, Type::Bookmarks.part(), &Type::Bookmarks.hash(id))?;
        let name = if let Some(known) = known { known.name } else { self.item_name(engine, id)? };
        Ok(match name.strip_prefix('=') {
            None => Some(format!("item:{name}")),
            Some("root") => Some("bookmarks".into()),
            Some("favorites") => Some("favorites".into()),
            Some(space) => self.shared(engine, "space", space.trim_start_matches("space:"))?.map(|s| format!("space:{s}")),
        })
    }

    /// Those that can't be sent yet, because their space isn't known, with everything inside.
    fn without_space<'i>(&self, engine: &Engine, profile: &str, items: impl Iterator<Item = &'i Item> + Clone) -> Result<HashSet<String>, Error> {
        let mut waits = HashSet::new();
        loop {
            let count = waits.len();
            for item in items.clone() {
                if waits.contains(&item.parent) || self.parent(engine, profile, &item.parent)?.is_none() {
                    waits.insert(item.id.clone());
                }
            }
            if waits.len() == count {
                return Ok(waits);
            }
        }
    }

    /// What an item is called in records that wasn't in this profile before.
    fn item_name(&self, engine: &Engine, id: &str) -> Result<String, Error> {
        let mut find = engine.db().prepare_cached("SELECT name FROM app_renamed WHERE local = ?")?;
        Ok(find.query_row([id], |r| r.get(0)).optional()?.unwrap_or(id.into()))
    }

    // ---- Everything else ----

    /// Everything the browser has of one part, such as all search engines of a profile. A part is a kind, or a kind and the first part of its
    /// names, like `site-setting/zoom`. An entry that can't be read is `null`. If one is missing without [`Bridge::removed`], it was lost: after an
    /// update, or because a file was damaged. Both are given again, and nobody else notices. A field that this browser knows and that isn't
    /// set is `null`. For profiles and spaces the order counts.
    ///
    /// This compares with what the browser showed before, not with the records, because it may not know yet what other devices changed.
    pub fn offer(&mut self, engine: &mut Engine, profile: &str, part: &str, mut entries: Vec<(String, Value)>, now: i64) -> Result<(), Error> {
        entries.retain(|(_, value)| !value.is_null());
        if !self.joined(engine, profile, part)? {
            self.staged.plain.insert((profile.into(), part.into()), entries);
            return Ok(());
        }
        let shared = self.shared(engine, "profile", profile)?;
        let Some((shared, entries)) = shared.zip(self.translate(engine, profile, part, entries)?) else { return Ok(()) };
        let mut known: HashMap<String, Known> = self.all(engine, profile, part, false)?.into_iter().map(|k| (k.local.clone(), k)).collect();
        let arrived: HashSet<String> = engine.arrived(&[kind(part)], &shared)?.into_iter().map(|c| c.key.name).collect();
        let key = |name: &str| Key::new(kind(part), &shared, name);
        let orders = if ordered(part) { Some(self.orders(engine, part, &entries, &known)?) } else { None };
        for (i, (local, value)) in entries.iter().enumerate() {
            let row = known.remove(local);
            let name = match &row {
                Some(known) => known.name.clone(),
                None if matches!(part, "profile" | "space") => self.free_name(engine, part, local.clone())?,
                None => self.new_name(part, local),
            };
            let differs = |old: &Value| if whole(part) { old != value } else { changed_fields(Some(old), value) != json!({}) };
            let record = engine.get(&key(&name))?;
            // Without any record, not even a deletion, it's new to the account. The device couldn't read it any more before it was sent.
            let new = record.is_none() && !engine.must_read_everything(now)?;
            let last = row.as_ref().filter(|_| !new).and_then(|k| k.digest.as_deref());
            let place = [profile, part, &name].map(String::from);
            let given = self.given.get(&place).and_then(|g| g.value.as_ref());
            // The browser is still making it, and doesn't have all of it at once.
            let unfinished = last == Some(ANNOUNCED) && (given.is_none() || matches!(part, "profile" | "space" | "extension"));
            let last: Option<Value> = last.and_then(|l| serde_json::from_slice(l.strip_prefix(&[PASSED]).unwrap_or(l)).ok());
            let shown = unfinished || last.as_ref().is_some_and(|l| !differs(l));
            // Only what is neither as it was nor as it was given is an edit. By now, the account may have something newer than what was given.
            let old = || last.iter().chain(given);
            let mut edit = match (whole(part), old().any(|o| !differs(o))) {
                _ if unfinished => json!({}),
                (true, false) => value.clone(),
                (true, true) => json!({}),
                (false, _) => old().fold(value.clone(), |edit, old| changed_fields(Some(old), &edit)),
            };
            let same = edit == json!({});
            if !shown {
                self.given.remove(&place); // it has it, or the person chose something else
            }
            let record = record.and_then(|c| c.value);
            if !same && !whole(part) && record.is_none() {
                edit = value.clone(); // another device deleted the rest of it
            }
            // If another device deleted it and nothing changed here, it stays deleted.
            if let Some(orders) = &orders && record.as_ref().map_or(!same, |r| r["order"] != orders[i]) {
                edit["order"] = json!(orders[i]);
            }
            if !shown && record.as_ref().is_some_and(|r| !differs(r)) {
                if row.is_some() && arrived.contains(&name) {
                    continue; // It has just been given this, and may not have stored it yet.
                }
            } else if whole(part) && !same {
                match engine.replace(key(&name), edit, now) {
                    Err(Error::TooLarge) => continue,
                    done => done?,
                }
            } else if edit != json!({}) && !whole(part) {
                match engine.edit(key(&name), edit, now) {
                    Err(Error::TooLarge) => continue,
                    done => done?,
                }
                let stored = engine.get(&key(&name))?.and_then(|c| c.value);
                if stored.as_ref().is_none_or(differs) {
                    engine.arrive_again_one(&key(&name))?;
                }
            }
            if !shown {
                self.show(engine, profile, part, local, &name, Some(value.to_string().as_bytes()), 0, local, None)?;
            }
        }
        if ordered(part) {
            self.save_order(engine, part, &entries)?;
        }
        for (local, missing) in known {
            let key = key(&missing.name);
            if engine.get(&key)?.is_none_or(|c| c.deleted) {
                if !arrived.contains(&missing.name) {
                    self.forget(engine, profile, part, &local)?;
                }
            } else if !missing.digest.as_deref().is_some_and(|d| d == ANNOUNCED || d[0] == PASSED) {
                engine.arrive_again_one(&key)?;
                self.show(engine, profile, part, &local, &missing.name, Some(ANNOUNCED), 0, &local, None)?;
            }
        }
        Ok(())
    }

    /// The person, a site or the browser itself deleted this. It's the only thing that deletes anything: what's just missing in
    /// [`Bridge::offer`] was lost, and is given again.
    pub fn removed(&mut self, engine: &mut Engine, profile: &str, part: &str, local: &str, now: i64) -> Result<(), Error> {
        let shared = self.shared(engine, "profile", profile)?;
        let Some((shared, gone)) = shared.zip(self.known(engine, profile, part, local)?.map(|k| k.name)) else { return Ok(()) };
        let key = Key::new(kind(part), &shared, &gone);
        self.given.remove(&[profile, part, &gone].map(String::from));
        if engine.get(&key)?.is_none_or(|c| c.deleted) {
            return Ok(()); // another device did, and the browser has just followed
        }
        self.empty(engine, part, &gone, &|engine, item| self.delete(engine, item, now))?;
        self.delete(engine, key, now)?;
        self.forget(engine, profile, part, local)?;
        if part == "profile" {
            forget_profile(engine.db(), local)?;
        }
        Ok(())
    }

    /// What's in a profile or space goes with it, but not a profile's spaces. Another device may have just moved one into it.
    fn empty(&self, engine: &mut Engine, part: &str, name: &str, delete: &dyn Fn(&mut Engine, Key) -> Result<(), Error>) -> Result<(), Error> {
        let mut open = match part {
            "profile" => vec![Place::Favorites(name.into()), Place::Bar(name.into()), Place::Bookmarks(name.into())],
            "space" => vec![Place::Space(name.into())],
            _ => return Ok(()),
        };
        let shown = arrangement(engine)?;
        while let Some(place) = open.pop() {
            for item in shown.items.get(&place).into_iter().flatten() {
                open.push(Place::Folder(item.clone()));
                delete(engine, Key::new("item", "", item))?;
            }
        }
        Ok(())
    }

    /// What came from other devices. The browser offers its own first, changes what's in here, and confirms each with [`Bridge::taken`].
    ///
    /// What was deleted comes last, so that a new profile is there before the last other one goes. If there's no new one, the browser makes one
    /// and moves the spaces there.
    pub fn take(&mut self, engine: &Engine, profile: &str, part: &str) -> Result<Vec<Given>, Error> {
        if !self.joined(engine, profile, part)? {
            return Ok(Vec::new());
        }
        let shared = self.shared(engine, "profile", profile)?.unwrap_or_default();
        let mut given = Vec::new();
        for record in engine.arrived(&[kind(part)], &shared)? {
            if part.split_once('/').is_some_and(|(_, first)| record.key.part(0) != first) {
                continue;
            }
            let (mut value, name) = (record.value.clone(), record.key.name.clone());
            if part == "space" && let Some(value) = &mut value {
                // It waits until its profile is here. If that was deleted, it belongs to the first one (8.1).
                let Some(mut home) = value["profile"].as_str().map(String::from) else { continue };
                if engine.get(&Key::new("profile", "", &home))?.is_some_and(|p| p.deleted) {
                    home = first_profile(engine)?;
                }
                let Some(profile) = self.by_name(engine, "", "profile", &home)? else { continue };
                value["profile"] = json!(profile.local);
            }
            let local = self.by_name(engine, profile, part, &name)?.map(|k| k.local);
            let time = record.time;
            self.given.insert([profile, part, &name].map(String::from), record);
            given.push(Given { name, local, value, time });
        }
        given.sort_by_key(|g| g.value.is_none());
        Ok(given)
    }

    /// The browser has stored something it was given, and calls it `local`. Without a `time` this only says what it will be called, so
    /// that the browser can say so before it makes it.
    pub fn taken(&mut self, engine: &mut Engine, profile: &str, part: &str, name: &str, local: &str, time: Option<i64>) -> Result<(), Error> {
        let Some(time) = time else {
            return if self.known(engine, profile, part, local)?.is_none() {
                self.show(engine, profile, part, local, name, Some(ANNOUNCED), 0, local, None)
            } else {
                Ok(())
            };
        };
        let Some(given) = self.given.remove(&[profile, part, name].map(String::from)) else { return Ok(()) };
        if time != given.time {
            return Ok(());
        }
        if let Some(value) = &given.value {
            self.show(engine, profile, part, local, name, Some(value.to_string().as_bytes()), 0, local, None)?;
        } else {
            self.forget(engine, profile, part, local)?;
            if part == "profile" {
                forget_profile(engine.db(), local)?;
            }
        }
        engine.applied(&[given])
    }

    /// Instead of [`Bridge::taken`]: this version of the browser doesn't know this setting, or can't use such a value. It stays in the account
    /// and in the browser as it is, and an update of the browser is given it again.
    pub fn passed(&mut self, engine: &mut Engine, profile: &str, part: &str, given: &Given) -> Result<(), Error> {
        let record = self.given.remove(&[profile, part, &given.name].map(String::from));
        let local = given.local.as_deref().unwrap_or(&given.name);
        if given.value.is_some() {
            let before = self.known(engine, profile, part, local)?.and_then(|k| k.digest).filter(|d| d != ANNOUNCED).unwrap_or_default();
            let digest: Vec<u8> = if before.first() == Some(&PASSED) { before } else { [&[PASSED], &before[..]].concat() };
            self.show(engine, profile, part, local, &given.name, Some(&digest), 0, local, None)?;
        } else {
            self.forget(engine, profile, part, local)?;
        }
        if let Some(record) = record {
            engine.applied(&[record])?;
        }
        Ok(())
    }

    /// All profiles or spaces that are here, in the account's order. The browser then shows them like that.
    pub fn order(&mut self, engine: &Engine, part: &str) -> Result<Vec<String>, Error> {
        let mut all = engine.list(part, "")?;
        all.sort_by_cached_key(|c| (c.value.as_ref().and_then(|v| v["order"].as_str()).unwrap_or("").to_string(), c.key.name.clone()));
        let here = all.iter().map(|c| self.by_name(engine, "", part, &c.key.name));
        let order: Vec<String> = here.filter_map(|k| k.map(|k| k.map(|k| k.local)).transpose()).collect::<Result<_, _>>()?;
        self.ordered.insert(part.into(), order.clone());
        Ok(order)
    }

    /// The order of each entry. As long as the person didn't move any, those that exist keep theirs.
    fn orders(&self, engine: &Engine, part: &str, entries: &[(String, Value)], known: &HashMap<String, Known>) -> Result<Vec<String>, Error> {
        let mut old = Vec::new();
        for (local, _) in entries {
            let record = known.get(local).map(|k| engine.get(&Key::new(part, "", &k.name))).transpose()?.flatten();
            old.push(record.and_then(|r| Some((r.value?["order"].as_str()?.to_string(), r.key.name))));
        }
        let saved: Option<String> = engine.db().query_row("SELECT locals FROM app_order WHERE part = ?", [part], |r| r.get(0)).optional()?;
        let saved: Vec<String> = saved.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let now: Vec<&String> = entries.iter().map(|e| &e.0).collect();
        let unmoved = |before: &[String]| {
            let of = |list: &mut dyn Iterator<Item = &String>, other: &dyn Fn(&String) -> bool| list.filter(|l| other(l)).cloned().collect::<Vec<_>>();
            of(&mut before.iter(), &|l| now.contains(&l)) == of(&mut now.iter().copied(), &|l| before.contains(l))
        };
        if !unmoved(&saved) && !self.ordered.get(part).is_some_and(|told| unmoved(told)) {
            return Ok(in_order(old.into_iter().zip(entries).map(|(o, (local, _))| o.map_or((None, local.clone()), |(order, name)| (Some(order), name))).collect()));
        }
        let mut all: Vec<String> = old.iter().flatten().map(|o| o.0.clone()).collect();
        let mut orders: Vec<String> = Vec::new();
        for order in old {
            orders.push(order.map(|o| o.0).unwrap_or_else(|| {
                let last = orders.last().map(String::as_str);
                let next = all.iter().map(String::as_str).filter(|o| last.is_none_or(|l| l < *o)).min();
                between(last, next)
            }));
            all.extend(orders.last().cloned());
        }
        Ok(orders)
    }

    fn save_order(&self, engine: &Engine, part: &str, entries: &[(String, Value)]) -> Result<(), Error> {
        let locals = json!(entries.iter().map(|e| &e.0).collect::<Vec<_>>()).to_string();
        engine.db().execute("INSERT OR REPLACE INTO app_order SELECT ?1, ?2 WHERE NOT EXISTS(SELECT 1 FROM app_order WHERE part = ?1 AND locals = ?2)", [part, &locals])?;
        Ok(())
    }

    /// The account's ID of a profile or space. What belongs to no profile belongs to `""` there, too.
    pub fn shared(&self, engine: &Engine, part: &str, local: &str) -> Result<Option<String>, Error> {
        if local.is_empty() {
            return Ok(Some(String::new()));
        }
        let mut find = engine.db().prepare_cached("SELECT name FROM app_shown WHERE profile = '' AND part = ? AND called = ?")?;
        Ok(find.query_row([part, local], |r| r.get(0)).optional()?)
    }

    /// Whether this has to wait: the account has no name yet for its profile or for that of a space, or nobody knows yet which profiles are here.
    pub fn waits(&self, engine: &Engine, profile: &str, t: Type) -> Result<bool, Error> {
        if t != Type::Spaces {
            // Where a bookmark is decides whether the account has it already, and that can be in a space.
            let spaces = || Ok::<_, Error>(self.is_current(engine, Type::Spaces)? && self.places(engine)?.is_some());
            return Ok(self.shared(engine, "profile", profile)?.is_none() || t == Type::Bookmarks && !spaces()?);
        }
        if !self.is_current(engine, Type::Profiles)? {
            return Ok(true);
        }
        for (space, _) in self.staged.chromium.get(&(String::new(), t)).into_iter().flat_map(BTreeMap::values) {
            if !self.knows_profile(engine, space)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether it's known which profiles or spaces the browser really has. After a crash that's only so once it has said how far it had stored them.
    fn is_current(&self, engine: &Engine, t: Type) -> Result<bool, Error> {
        let started: bool = engine.db().query_row("SELECT EXISTS(SELECT 1 FROM app_started WHERE part = ?)", [t.part()], |r| r.get(0))?;
        Ok(started && self.joined(engine, "", t.part())?)
    }

    /// The account's ID of each space that's here, and the browser's IDs of the space and its profile. `None` as long as another device has moved one
    /// and the browser hasn't. It moves the bookmarks along with the space, and can't if they're in the other profile already. The profile is empty
    /// while the account has none at all: then each space stays where it is until this browser has made a new one.
    fn places(&self, engine: &Engine) -> Result<Option<Vec<[String; 3]>>, Error> {
        let (t, mut places, homeless) = (Type::Spaces, Vec::new(), no_profile(engine)?);
        for space in engine.list(t.part(), "")? {
            let Some(here) = self.by_name(engine, "", t.part(), &space.key.name)?.filter(|k| k.digest.as_deref() != Some(GONE)) else { continue };
            if homeless {
                places.push([here.name, here.called, String::new()]);
                continue;
            }
            let mut value = space.value.unwrap_or_default();
            self.local_other(engine, "", t, &here.name, &mut value, &mut None)?;
            let (Some(home), Some(digest)) = (value["profile"].as_str(), here.digest) else { return Ok(None) };
            if !types::says(engine, &digest, "profile", &value["profile"]) {
                return Ok(None);
            }
            places.push([here.name, here.called, home.into()]);
        }
        Ok(Some(places))
    }

    /// Whether a space came, went or moved since this profile's bookmarks were last compared. Then others belong here, even if no bookmark changed.
    pub fn spaces_changed(&self, engine: &Engine, profile: &str) -> Result<bool, Error> {
        let Some(before) = self.places.get(profile) else { return Ok(false) };
        Ok(self.places(engine)?.is_some_and(|now| now != *before))
    }

    /// Whether the account has a name for the profile of this space.
    fn knows_profile(&self, engine: &Engine, space: &Message) -> Result<bool, Error> {
        let value = types::read(Type::Spaces, space);
        value["profile"].as_str().map_or(Ok(true), |p| Ok(self.shared(engine, "profile", p)?.is_some()))
    }

    /// Whether the profile is another one in the account than it was for this type. The only profile goes on as a new one if another device deletes
    /// it, and one can be joined again. Then what's in it is all new to the account, and the type has to be started again.
    pub fn moved(&self, engine: &Engine, profile: &str, t: Type) -> Result<bool, Error> {
        let now = self.shared(engine, "profile", profile)?;
        Ok(now.is_some() && self.homes.get(&(profile.into(), t)).is_some_and(|home| Some(home) != now.as_ref()))
    }

    /// The browser has carried out that another device deleted this profile, so nothing about what was in it has to stay here.
    pub fn forget_deleted(&self, engine: &Engine, profile: &str) -> Result<(), Error> {
        let known = self.known(engine, "", Type::Profiles.part(), &Type::Profiles.hash(&types::tag(Type::Profiles, profile, &Message::default())))?;
        if known.is_some_and(|k| k.digest.as_deref() == Some(GONE)) { forget_profile(engine.db(), profile) } else { Ok(()) }
    }

    /// Puts shared IDs where the browser has its own. `None` if one of them isn't known yet.
    fn translate(&self, engine: &Engine, profile: &str, part: &str, mut entries: Vec<(String, Value)>) -> Result<Option<Vec<(String, Value)>>, Error> {
        for (local, value) in &mut entries {
            match part {
                "space" => {
                    let home = value["profile"].as_str().unwrap_or("").to_string();
                    let staged = || self.staged.plain.get(&(profile.to_string(), "profile".to_string())).map(|all| all.iter().any(|p| p.0 == home));
                    value["profile"] = match self.shared(engine, "profile", &home)? {
                        Some(shared) => json!(shared),
                        None if staged() == Some(true) => json!(home),
                        None => return Ok(None),
                    };
                }
                "tabs" => {
                    let Some(space) = self.shared(engine, "space", local)? else { return Ok(None) };
                    *local = space;
                }
                _ => {}
            }
        }
        Ok(Some(entries))
    }

    /// What a record is called that this device makes.
    fn new_name(&self, part: &str, local: &str) -> String {
        match part {
            "tabs" => format!("{}\n{local}", self.device),
            // The same each time, in case this is interrupted.
            "card" | "iban" | "search" if !types::is_id(local) => types::id_from(&[&self.device, part, local]),
            _ => local.into(),
        }
    }

    /// The ID of a deleted profile or space is never used again.
    fn free_name(&self, engine: &Engine, part: &str, name: String) -> Result<String, Error> {
        let mut name = if types::is_id(&name) { name } else { types::id_from(&[&self.device, part, &name]) };
        while engine.get(&Key::new(part, "", &name))?.is_some_and(|c| c.deleted) {
            name = types::id_from(&[&self.device, part, &name]);
        }
        Ok(name)
    }

    fn delete(&self, engine: &mut Engine, key: Key, now: i64) -> Result<(), Error> {
        if engine.get(&key)?.is_some_and(|c| !c.deleted) { engine.delete(key, now) } else { Ok(()) }
    }

    // ---- The table ----

    fn next(&self, engine: &Engine) -> Result<i64, Error> {
        Ok(engine.db().query_row("UPDATE app_number SET number = number + 1 RETURNING number", [], |r| r.get(0))?)
    }

    fn told(&self, engine: &Engine, profile: &str, part: &str) -> Result<Option<i64>, Error> {
        let mut find = engine.db().prepare_cached("SELECT number FROM app_told WHERE profile = ? AND part = ?")?;
        Ok(find.query_row([profile, part], |r| r.get(0)).optional()?)
    }

    fn tell(&self, engine: &Engine, profile: &str, part: &str, number: i64) -> Result<(), Error> {
        engine.db().execute("INSERT OR REPLACE INTO app_told VALUES (?, ?, ?)", params![profile, part, number])?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // the columns
    fn show(
        &self, engine: &Engine, profile: &str, part: &str, local: &str, name: &str, digest: Option<&[u8]>, number: i64, called: &str, tab: Option<&str>,
    ) -> Result<(), Error> {
        show(engine.db(), profile, part, local, name, digest, number, called, tab)
    }

    fn forget(&self, engine: &Engine, profile: &str, part: &str, local: &str) -> Result<(), Error> {
        engine.db().execute("DELETE FROM app_shown WHERE profile = ? AND part = ? AND local = ?", [profile, part, local])?;
        Ok(())
    }

    fn known(&self, engine: &Engine, profile: &str, part: &str, local: &str) -> Result<Option<Known>, Error> {
        let mut find = engine.db().prepare_cached(&format!("{KNOWN} AND local = ?"))?;
        Ok(find.query_row([profile, part, local], known).optional()?)
    }

    fn by_name(&self, engine: &Engine, profile: &str, part: &str, name: &str) -> Result<Option<Known>, Error> {
        let mut find = engine.db().prepare_cached(&format!("{KNOWN} AND name = ? ORDER BY digest IS ?, number DESC LIMIT 1"))?;
        Ok(find.query_row(params![profile, part, name, GONE], known).optional()?)
    }

    fn all(&self, engine: &Engine, profile: &str, part: &str, only_again: bool) -> Result<Vec<Known>, Error> {
        let mut find = engine.db().prepare_cached(&format!("{KNOWN} AND (digest IS NULL OR NOT ?)"))?;
        Ok(find.query_map(params![profile, part, only_again], known)?.collect::<Result<_, _>>()?)
    }
}

/// A type belongs to this profile of the account from now on. Another profile here may have been that one before, and what it had already is new to
/// this one.
fn arrive_in(homes: &mut HashMap<(String, Type), String>, engine: &mut Engine, profile: &str, t: Type, shared: &str) -> Result<(), Error> {
    if let Entry::Vacant(home) = homes.entry((profile.into(), t)) {
        for kind in t.kinds() {
            engine.arrive_again(kind, shared)?;
        }
        home.insert(shared.into());
    }
    Ok(())
}

fn forget_profile(db: &Connection, local: &str) -> Result<(), Error> {
    for table in ["app_shown", "app_joined", "app_bases", "app_told", "tree_readers", "tree_changes"] {
        db.execute(&format!("DELETE FROM {table} WHERE profile = ?"), [local])?;
    }
    Ok(())
}

fn remember(db: &Connection, profile: &str, part: &str, local: &str, version: i64, digest: &[u8], time: i64) -> Result<(), Error> {
    db.execute("INSERT OR REPLACE INTO app_bases VALUES (?, ?, ?, ?, ?, ?)", params![profile, part, local, version, digest, time])?;
    Ok(())
}

/// What an entry was when the browser changed it, and the time of that record: 0 if there was none. `None`: nobody knows any more, because the
/// browser's file came from a backup.
fn base(db: &Connection, profile: &str, part: &str, entity: &Entity, known: Option<&Known>) -> Result<(Vec<u8>, Option<i64>), Error> {
    if entity.version == 0 || part == "visit" {
        return Ok((known.and_then(|k| k.digest.clone()).unwrap_or_default(), Some(0)));
    }
    if entity.version == -1 {
        return Ok((Vec::new(), Some(0)));
    }
    let mut find = db.prepare_cached("SELECT digest, time FROM app_bases WHERE profile = ? AND part = ? AND local = ? AND version = ?")?;
    Ok(find.query_row(params![profile, part, entity.hash, entity.version], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.unwrap_or_default())
}

#[allow(clippy::too_many_arguments)] // the columns
fn show(
    db: &Connection, profile: &str, part: &str, local: &str, name: &str, digest: Option<&[u8]>, number: i64, called: &str, tab: Option<&str>,
) -> Result<(), Error> {
    let mut put = db.prepare_cached("INSERT OR REPLACE INTO app_shown VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?;
    put.execute(params![profile, part, local, name, digest, number, called, tab])?;
    Ok(())
}

const KNOWN: &str = "SELECT local, name, digest, called, tab, number FROM app_shown WHERE profile = ? AND part = ?";

fn known(row: &Row) -> rusqlite::Result<Known> {
    Ok(Known { local: row.get(0)?, name: row.get(1)?, digest: row.get(2)?, called: row.get(3)?, tab: row.get(4)?, number: row.get(5)? })
}

fn own_name(what: &Own) -> String {
    match what {
        Own::Root => "=root".into(),
        Own::Favorites => "=favorites".into(),
        Own::Space(id) => format!("=space:{id}"),
    }
}

fn kind(part: &str) -> &str {
    part.split('/').next().unwrap_or(part)
}

fn ordered(part: &str) -> bool {
    matches!(part, "profile" | "space")
}

/// The browser's value is all there is, instead of some fields of it.
fn whole(part: &str) -> bool {
    tangent_sync::record::whole(kind(part))
}

/// The records that can name an address, a search engine or a profile.
fn naming(engine: &Engine, shared: &str, t: Type) -> Result<Vec<Contents>, Error> {
    Ok(match t {
        Type::Payments => engine.list("card", shared)?,
        Type::Spaces => engine.list("space", "")?,
        _ => engine.get(&t.key(shared, DEFAULT_SEARCH))?.into_iter().filter(|c| !c.deleted).collect(),
    })
}

/// Whether the account has no profile as far as this browser knows. Another device deleted the only one that this one hadn't, and the new one isn't
/// made yet (5.3).
fn no_profile(engine: &Engine) -> Result<bool, Error> {
    Ok(engine.list("profile", "")?.is_empty())
}

fn first_profile(engine: &Engine) -> Result<String, Error> {
    Ok(arrange(&engine.list("profile", "")?, &[], &[]).profiles.into_iter().next().unwrap_or_default())
}

fn arrangement(engine: &Engine) -> Result<Shown, Error> {
    Ok(arrange(&engine.list("profile", "")?, &engine.list("space", "")?, &engine.list_with_deletions("item", "")?))
}

/// The profile that each item is shown in, and the space if it's in one.
fn homes(shown: &Shown) -> HashMap<&str, (&str, Option<&str>)> {
    let spaces: HashMap<&str, &str> = shown.spaces.iter().flat_map(|(p, all)| all.iter().map(move |s| (s.as_str(), p.as_str()))).collect();
    let mut homes = HashMap::new();
    let mut open: Vec<(&Place, (&str, Option<&str>))> = Vec::new();
    for place in shown.items.keys() {
        match place {
            Place::Favorites(p) | Place::Bar(p) | Place::Bookmarks(p) => open.push((place, (p, None))),
            Place::Space(s) => open.extend(spaces.get(s.as_str()).map(|p| (place, (*p, Some(s.as_str()))))),
            Place::Folder(_) => {}
        }
    }
    while let Some((place, home)) = open.pop() {
        for name in shown.items.get(place).into_iter().flatten() {
            homes.insert(name.as_str(), home);
            open.extend(shown.items.get_key_value(&Place::Folder(name.clone())).map(|(p, _)| (p, home)));
        }
    }
    homes
}

/// Whether an item is in another profile. While the account has none, everything stays where it is.
fn is_elsewhere(homes: &HashMap<&str, (&str, Option<&str>)>, item: &str, shared: &str) -> bool {
    homes.get(item).is_some_and(|home| !home.0.is_empty() && home.0 != shared)
}

/// Chromium keeps the earliest first and the latest last use that it knows of a form entry, whatever it's given, and then offers that as a
/// change. So this leaves only those in `edit` that the account doesn't know. Returns whether the last use is one of them.
fn only_news(engine: &Engine, old: &Contents, value: &Value, edit: &mut Value, now: i64) -> Result<bool, Error> {
    let first = |v: &Value| v["x-chromium-first"].as_i64().or(v["used"].as_i64());
    let used = value["used"].as_i64().map_or(Ok(0), |used| engine.corrected(used.min(now)))?;
    if let (Some(old_value), Value::Object(fields)) = (&old.value, edit) {
        if let Some(previous) = first(old_value) && first(value) >= Some(previous) {
            // A single use stands for both dates until we replace it with a later one.
            if used > old.time && old_value["x-chromium-first"].is_null() && fields.contains_key("used") {
                fields.insert("x-chromium-first".into(), json!(previous));
            } else {
                fields.remove("x-chromium-first");
            }
        }
        if used <= old.time {
            fields.remove("used");
        }
    }
    Ok(used > old.time)
}

/// Those fields of `new` that differ from `old`. `null` is the same as a missing one.
fn changed_fields(old: Option<&Value>, new: &Value) -> Value {
    let mut changed = new.clone();
    if let (Some(old), Value::Object(fields)) = (old, &mut changed) {
        fields.retain(|name, v| old.get(name).unwrap_or(&Value::Null) != v);
    }
    changed
}

/// What `old` becomes by this edit.
fn over(old: &Value, edit: &Value) -> Value {
    let (mut new, Value::Object(edit)) = (old.clone(), edit) else { return edit.clone() };
    if let Value::Object(fields) = &mut new {
        for (name, value) in edit {
            if value.is_null() { fields.remove(name) } else { fields.insert(name.clone(), value.clone()) };
        }
    }
    new
}

fn without_nulls(mut value: Value) -> Value {
    if let Value::Object(fields) = &mut value {
        fields.retain(|_, v| !v.is_null());
    }
    value
}

/// Takes the order and ID of each space or profile, as the person arranged them. Gives all of them an order that sorts like that, and changes as few
/// as possible of those that exist. Two with the same order are sorted by ID.
pub fn in_order(old: Vec<(Option<String>, String)>) -> Vec<String> {
    // The longest run that's already in order. There are only a few spaces, so the simple way is enough.
    let mut best: Vec<(usize, Option<usize>)> = Vec::new();
    for (i, entry) in old.iter().enumerate() {
        let before = (0..i).filter(|j| entry.0.is_some() && old[*j].0.is_some() && old[*j] < *entry).max_by_key(|j| best[*j].0);
        best.push((before.map_or(0, |j| best[j].0) + usize::from(entry.0.is_some()), before));
    }
    let mut keep = HashSet::new();
    let mut at = (0..old.len()).filter(|i| old[*i].0.is_some()).max_by_key(|i| best[*i].0);
    while let Some(i) = at {
        keep.insert(i);
        at = best[i].1;
    }
    let mut new: Vec<(String, &String)> = Vec::new();
    for (i, (order, id)) in old.iter().enumerate() {
        if let Some(order) = order.clone().filter(|o| keep.contains(&i) && new.last().is_none_or(|last| *last < (o.clone(), id))) {
            new.push((order, id));
            continue;
        }
        let last = new.last().map(|l| l.0.as_str());
        let next = (i + 1..old.len()).filter(|j| keep.contains(j)).filter_map(|j| old[j].0.as_deref()).find(|n| last.is_none_or(|l| l < *n));
        new.push((own_order(last, next, id), id));
    }
    new.into_iter().map(|n| n.0).collect()
}

/// An order between these two that no other device chooses at the same time for something else. IDs can be different on each device, so two with the
/// same order could be sorted differently.
fn own_order(last: Option<&str>, next: Option<&str>, id: &str) -> String {
    let mut order = between(last, next);
    while next.is_some_and(|n| n.starts_with(&order)) {
        order = between(Some(&order), next);
    }
    let digits: String = id.chars().filter(char::is_ascii_hexdigit).take(8).map(|c| c.to_ascii_lowercase()).collect();
    order + digits.trim_end_matches('0')
}

/// For those who make a new one and need an ID for it.
pub fn new_local_id() -> String {
    new_id()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_moved_gets_a_new_order() {
        let order = |all: &[Option<&str>]| in_order(all.iter().enumerate().map(|(i, o)| (o.map(String::from), format!("{i}5c0"))).collect());
        assert_eq!(order(&[Some("1"), Some("2"), Some("3")]), ["1", "2", "3"]);
        let moved = order(&[Some("3"), Some("1"), Some("2")]);
        assert_eq!(moved[1..], ["1", "2"]);
        assert_eq!(order(&[Some("5"), Some("5"), Some("7")]), ["5", "5", "7"], "they're sorted by ID");
        for all in [&[None, None, None][..], &[Some("5"), None, Some("5"), Some("1")], &[Some("9"), Some("8"), Some("7")], &[None, Some("88"), None, Some("88888"), None, Some("8888805")], &[]] {
            let new = order(all);
            assert!(new.len() == all.len() && new.is_sorted_by(|a, b| a < b), "{new:?}");
            assert!(new.iter().all(|o| !o.ends_with('0')), "{new:?}");
        }
        // Two devices put something in the same place.
        let between = |id: &str| in_order(vec![(Some("4".into()), "a".into()), (None, id.into()), (Some("5".into()), "b".into())])[1].clone();
        assert_ne!(between("10000000-0000-4000-8000-000000000001"), between("20000000-0000-4000-8000-000000000001"));
        assert_eq!(between("10000000-0000-4000-8000-000000000001"), "481");
    }
}
