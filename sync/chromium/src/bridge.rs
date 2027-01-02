//! Keeps the browser's data and the records in step. Docs: docs/sync-protocol.md
//!
//! The browser has its own names for things, so `app_shown` remembers for each of them which record it is, and what the browser last showed
//! or was given. Comparing that with the records says what to give it next. Each store saves a number together with its data.
//! After a crash it names the last number it stored, and everything after that is given again.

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
    /// Local commit only. No profile key means unknown. A key alone can certify an empty deletion.
    pub local: Vec<String>,
    /// Only for Chromium's own folders.
    pub permanent: String,
    pub version: i64,
    pub deleted: bool,
    pub time: i64,
    /// What's inside the field of `EntitySpecifics` for its type.
    pub contents: Message,
}

impl Entity {
    fn belongs_elsewhere(&self, profile: &str) -> bool {
        !self.deleted && self.local.first().is_some_and(|owner| owner != profile)
    }

    pub fn read(t: Type, entity: &Message) -> Option<Entity> {
        let deleted = entity.number(18) == Some(1);
        let contents = entity.message(21).and_then(|all| all.message(t.field()));
        let contents = if t == Type::Passwords { contents.and_then(|c| c.message(2)) } else { contents };
        Some(Entity {
            hash: entity.text(23)?.into(),
            local: entity.strings(50001)?,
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
}

/// Entries collected by each store until [`Bridge::join`].
type Staged = BTreeMap<(String, Type), BTreeMap<String, (Message, i64)>>;

#[derive(Clone)]
pub struct Bridge {
    device: String,
    staged: Staged,
    /// Where each space was when this profile last took bookmark updates.
    places: HashMap<String, Vec<[String; 3]>>,
    /// Types that went on from a stored number: that number, and which version each change names that was waiting in the browser.
    resumed: HashMap<(String, Type), (i64, HashMap<String, i64>)>,
    /// What the account calls the profile that each type belongs to, since the type was started or since there's a name.
    homes: HashMap<(String, Type), String>,
}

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
const RESTORE: &str = "tangent-restore:";
/// All pages have been read. History checks any remaining candidates for recovery before applying them.
const LISTED: i64 = 0;
const COMPARED: i64 = 1;

/// Instead of a digest. `None` there means that it has to be given again.
const GONE: &[u8] = &[0];
const OWN: &[u8] = &[1];
const TAKEN: &[u8] = &[2];

const DEFAULT_SEARCH: &str = "setting\ndefault-search";

fn references_to(t: Type) -> Option<Type> {
    match t {
        Type::Addresses => Some(Type::Payments),
        Type::SearchEngines => Some(Type::Preferences),
        _ => None,
    }
}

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
               digest BLOB,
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
             -- A URL removal and this device's visits share a wall clock.
             CREATE TABLE IF NOT EXISTS app_visit_cutoffs(
               profile TEXT, shared TEXT, device TEXT, name TEXT, cutoff INTEGER NOT NULL, time INTEGER NOT NULL,
               PRIMARY KEY(profile, shared, device, name)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS app_joined(profile TEXT, part TEXT, number INTEGER, PRIMARY KEY(profile, part)) WITHOUT ROWID;
             -- The last number each type was told. If the browser has a higher one, this database isn't the one that gave it.
             CREATE TABLE IF NOT EXISTS app_told(profile TEXT, part TEXT, number INTEGER NOT NULL, PRIMARY KEY(profile, part)) WITHOUT ROWID;
             -- A later batch of local changes may be stored before all the edits that preceded this delivery.
             -- First complete delivery since folder retirement got its own origin. Zero once proven durable.
             CREATE TABLE IF NOT EXISTS app_delivery(profile TEXT PRIMARY KEY, number INTEGER NOT NULL) WITHOUT ROWID;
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
        let bridge = Bridge { device: device.into(), staged: Staged::default(), places: HashMap::new(), resumed: HashMap::new(), homes: HashMap::new() };
        if engine.db().query_row("SELECT version <> ? FROM app_number", [version], |r| r.get::<_, bool>(0))? {
            engine.read_everything()?;
            for kind in ["profile", "space"] {
                engine.arrive_again(kind, "")?;
            }
            for profile in bridge.all(engine, "", "profile", false)? {
                // There may be some that the version before couldn't use.
                for kind in [Type::Preferences, Type::ProtectedPreferences, Type::Payments, Type::Extensions, Type::Words, Type::SearchEngines].iter().flat_map(|t| t.kinds()) {
                    engine.arrive_again(kind, &profile.name)?;
                }
            }
            engine.db().execute("UPDATE app_number SET version = ?", [version])?;
        }
        Ok(bridge)
    }

    // ---- Joining (5.5) ----

    /// Whether the browser's own data was already compared with the account's. If not, it's collected until [`Bridge::join`].
    pub fn joined(&self, engine: &Engine, profile: &str, part: &str) -> Result<bool, Error> {
        Ok(self.join_number(engine, profile, part)?.is_some())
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
            store: Type,
            local: String,
            called: String,
            tab: Option<String>,
            digest: Vec<u8>,
            version: i64,
        }
        let number = self.next(engine)?;
        let mut defaults = Vec::new();
        let (mut mine, mut own, mut done) = (Vec::new(), Vec::new(), Vec::new());
        for profile in profiles {
            for ((of, t), entities) in &self.staged {
                if of != profile {
                    continue;
                }
                done.push((of.clone(), t.part().to_string()));
                let Some(shared) = self.shared(engine, "profile", of)? else { return Err(Error::Broken("join the profiles first")) };
                arrive_in(&mut self.homes, engine, of, *t, &shared)?;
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
                        mine.push(Mine { profile: of.clone(), store: *t, local: hash.clone(), called: item.id, tab: item.tab, digest, version: entities[hash].1 });
                    }
                } else {
                    for (hash, (m, version)) in entities {
                        let Some(name) = types::name(*t, m, &self.device) else { continue };
                        let mut value = types::read(*t, m);
                        if *t != Type::ExtensionData {
                            value = without_nulls(value);
                        }
                        let digest = types::marks(engine, &types::core(*t, &value));
                        let other = value["address"].as_str().filter(|_| *t == Type::Payments).map(String::from);
                        let waits = self.name_other(engine, of, *t, &name, &mut value)?;
                        if *t == Type::Preferences && let Some(local) = waits {
                            // The account's setting wins a join. Without one, remember the local choice until its engine joins.
                            if !engine.has(&t.key(&shared, &name))? {
                                defaults.push((of, hash, local, digest, *version, engine.corrected(now)?));
                            }
                            continue;
                        }
                        let time = value["used"].as_i64().unwrap_or(now);
                        // A space or profile that was here before keeps its name, also when only this file was lost.
                        let before = if t.of_all() { self.shared(engine, t.part(), &name)? } else { None };
                        let key = t.key(&shared, before.as_ref().unwrap_or(&name));
                        let value = t.unwrap(value, &key);
                        own.push((key, value, time));
                        mine.push(Mine { profile: of.clone(), store: *t, local: hash.clone(), called: name, tab: other, digest, version: *version });
                    }
                }
            }
        }
        engine.join_with(own, now, |tx, names, cards| {
            for (of, hash, local, digest, version, at) in defaults {
                let part = Type::Preferences.part();
                show(tx, of, part, hash, DEFAULT_SEARCH, Some(&digest), version, DEFAULT_SEARCH, Some(&local))?;
                remember(tx, of, part, hash, version, &digest, at)?;
            }
            for (mine, (key, _)) in mine.iter().zip(names).filter(|(m, _)| m.store == Type::Profiles) {
                let mut find = tx.prepare("SELECT name FROM app_shown WHERE profile = '' AND part = ? AND called = ?")?;
                let before: Option<String> = find.query_row([mine.store.part(), &mine.called], |r| r.get(0)).optional()?;
                if before.is_some_and(|b| b != key.name) {
                    forget_profile(tx, &mine.called)?; // nothing in it has a record in this one yet
                }
            }
            // The local address belongs to the new copy. Give the copy as usual, even if the address store never starts.
            for (i, key) in cards {
                let card = &mine[*i];
                if let Some(address) = &card.tab {
                    let name = card.store.name(key);
                    show(tx, &card.profile, card.store.part(), &card.store.hash(&name), &name, None, number, &name, Some(address))?;
                }
            }
            for (mine, (key, time)) in mine.iter().zip(names) {
                let Some(time) = time else { continue }; // it has no record
                let name = mine.store.name(key);
                if mine.store.of_all() {
                    // Of one that's gone, or what this one was before.
                    tx.execute("DELETE FROM app_shown WHERE profile = '' AND part = ? AND (called = ? OR name = ?)", [mine.store.part(), &mine.called, &name])?;
                }
                let tab = mine.tab.as_deref().filter(|_| key.kind != "card" || *time != 0);
                show(tx, &mine.profile, mine.store.part(), &mine.local, &name, Some(&mine.digest), number, &mine.called, tab)?;
                remember(tx, &mine.profile, mine.store.part(), &mine.local, mine.version, &mine.digest, *time)?;
                if mine.store == Type::Bookmarks && mine.called != key.name {
                    tx.execute("INSERT OR REPLACE INTO app_renamed VALUES (?, ?)", [&mine.called, &key.name])?;
                } else if mine.store == Type::Bookmarks {
                    tx.execute("DELETE FROM app_renamed WHERE local = ?", [&mine.called])?;
                }
            }
            for (profile, part) in done {
                tx.execute("INSERT OR REPLACE INTO app_joined VALUES (?, ?, ?)", params![profile, part, number])?;
            }
            Ok(())
        })?;
        self.staged.retain(|(p, _), _| !profiles.contains(&p.as_str()));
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
        self.staged.remove(&place);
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
                // A setting already naming a joined engine needs that record even if its store starts over.
                if t == Type::SearchEngines && let Some(default) = engine.get(&Type::Preferences.key(&shared, DEFAULT_SEARCH))?.and_then(|c| c.value) {
                    names.retain(|n| default != **n);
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
            if t == Type::Bookmarks {
                engine.db().execute("DELETE FROM app_delivery WHERE profile = ?", [profile])?;
            }
            self.resumed.remove(&place);
            self.places.remove(profile);
            self.staged.insert(place, BTreeMap::new());
            return Ok(false);
        };
        self.tell(engine, profile, part, stored)?;
        self.resumed.insert(place, (stored, HashMap::new()));
        self.places.remove(profile);
        // The browser never stored what came after that number.
        engine.db().execute("DELETE FROM app_bases WHERE profile = ? AND part = ? AND version > ?", params![profile, part, stored])?;
        // The final page is durable, but comparison still needs every listed visit,
        // including those whose live commits were already confirmed.
        let comparing = t == Type::Visits && self.join_number(engine, profile, HISTORY)? == Some(LISTED);
        let here = params![profile, part, stored, GONE, t.of_all() || comparing];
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
        let waiting = json!(named.keys().collect::<Vec<_>>()).to_string();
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
               OR ((version = -1 OR NOT EXISTS (SELECT 1 FROM app_shown WHERE profile = ?1 AND part = ?2 AND local = old.local))
                   AND local NOT IN (SELECT value FROM json_each(?4))))",
            params![profile, part, number, waiting],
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
            if t == Type::Preferences && known.name == DEFAULT_SEARCH && known.tab.is_some() {
                continue; // no record until its engine has a name
            }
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
        if matches!(t, Type::Bookmarks | Type::Passwords | Type::VisitDeletions | Type::Profiles | Type::Spaces | Type::Addresses | Type::SearchEngines) {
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
                let mut deletions = Vec::new();
                let oldest = engine.corrected(now)? - i64::from(tangent_sync::record::days(t.part())) * 86_400_000;
                engine.db().execute("DELETE FROM app_visit_cutoffs WHERE time <= ?", [oldest])?;
                // The browser forgets one when it's stored here. That doesn't take it back.
                for entity in entities.iter().filter(|e| !e.deleted) {
                    let value = types::read(t, &entity.contents);
                    let Some(name) = types::name(t, &entity.contents, "").filter(|n| types::write(t, n, &value).is_some()) else { continue };
                    let key = t.key(shared, &name);
                    if engine.get(&key)?.is_none() {
                        let at = entity.time.min(now);
                        engine.edit(key.clone(), value, at)?;
                        if let Some(deletion) = engine.get(&key)? {
                            let mut local = deletion.clone();
                            if local.value.as_ref().is_some_and(|v| v["from"].is_null()) {
                                local.time = entity.time;
                                engine.db().execute("INSERT OR REPLACE INTO app_visit_cutoffs VALUES (?, ?, ?, ?, ?, ?)",
                                    params![profile, shared, self.device, name, local.time, deletion.time])?;
                            }
                            deletions.push((deletion, local, at));
                        }
                    }
                    // If history is older after a crash, it gets its own deletion back.
                    self.show(engine, profile, t.part(), &entity.hash, &name, Some(TAKEN), number, &name, None)?;
                }
                // Open each visit once for the whole selection. The page may have been opened again since its deletion.
                if !deletions.is_empty() {
                    for visit in engine.list(Type::Visits.part(), shared)? {
                        let own = visit.value.as_ref().is_some_and(|v| v["device"] == self.device);
                        if let Some((_, _, at)) = deletions.iter().find(|(remote, local, _)| {
                            visit_deleted(&visit, std::slice::from_ref(if own { local } else { remote }))
                        }) {
                            engine.delete(visit.key, *at)?;
                        }
                    }
                }
                Vec::new()
            }
            Type::Visits => {
                for entity in self.without_deleted(engine, profile, shared, entities)? {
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
        // Resolve waiting references in the same transaction as their local target.
        // A restart can lose either store before the next Updates.
        if let Some(owner) = references_to(t) && engine.db().prepare_cached(
            "SELECT 1 FROM app_shown WHERE profile = ? AND part = ? AND tab IS NOT NULL",
        )?.exists([profile, owner.part()])? {
            self.match_others(engine, profile, shared, owner)?;
        }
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
                if entity.belongs_elsewhere(profile) {
                    later.push(entity.hash.clone());
                    continue;
                }
                match items::read(&entity.contents).filter(|_| !entity.deleted) {
                    Some(Found::Own { id, what }) => self.show(engine, profile, t.part(), &entity.hash, &own_name(&what), Some(OWN), number, &id, None)?,
                    Some(Found::Item(item)) => items.push((&entity.hash, item)),
                    None => self.forget(engine, profile, t.part(), &entity.hash)?,
                }
            }
            let waits = self.without_space(engine, profile, items.iter().map(|(_, item)| item))?;
            later.extend(items.iter().filter(|(_, item)| waits.contains(&item.id)).map(|(hash, _)| (*hash).clone()));
        }
        let all = self.staged.entry((profile.into(), t)).or_default();
        for entity in entities.into_iter().filter(|e| !later.contains(&e.hash)) {
            if entity.deleted {
                all.remove(&entity.hash);
            } else {
                all.insert(entity.hash, (entity.contents, number));
            }
        }
        Ok(later)
    }

    fn commit_one(&self, engine: &mut Engine, profile: &str, shared: &str, t: Type, entity: Entity, number: i64, now: i64) -> Result<(), Error> {
        let part = t.part();
        let mut known = self.known(engine, profile, part, &entity.hash)?;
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
            if t.of_all() {
                self.empty(engine, part, &known.name, &entity, now)?;
            }
            time = engine.recorded(key, None, replaces, entity.time, now)?;
            remember(engine.db(), profile, part, &entity.hash, number, GONE, time)?;
            if t == Type::Profiles {
                forget_profile(engine.db(), &known.called)?;
            }
            // After a crash it may be there again.
            return self.show(engine, profile, part, &entity.hash, &known.name, Some(GONE), number, &known.called, None);
        }
        // Only history that was uploaded later can be from another device.
        let device = if t == Type::Visits { self.visit_device(engine, &entity.contents) } else { &self.device };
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
        if t == Type::Preferences && let Some(local) = other {
            let marks = types::marks(engine, &types::core(t, &value));
            let at = engine.corrected(entity.time.min(now))?.max(time + 1);
            remember(engine.db(), profile, part, &entity.hash, number, &marks, at)?;
            return self.show(engine, profile, part, &entity.hash, &name, Some(&marks), number, &called, Some(&local));
        }
        if t == Type::Forms && let Some(old) = old.as_ref().filter(|c| !c.deleted) && !only_news(engine, old, &value, &mut edit, now)? {
            replaces = Some(old.time); // the last use is no later than the account's, so it can't say when this was
        }
        // A merge can carry a use from a fast clock. Against a removal
        // only the time the processor recorded this Put can bring it back.
        let edited = value["used"].as_i64()
            .filter(|_| t == Type::Forms && !old.as_ref().is_some_and(|c| c.deleted))
            .unwrap_or(entity.time);
        let old = old.and_then(|c| c.value).map(|v| t.wrap(v, &key));
        let listed = t == Type::Visits && entity.version == 0; // from add_visit_page, including visits already here
        // A listing can recover a missing visit. Only a live update from
        // its origin can change an existing one.
        let existing_visit = t == Type::Visits && old.is_some() && (listed || device != self.device);
        if !existing_visit && edit != json!({}) {
            types::send_along(t, old.as_ref(), &value, &mut edit);
            let fields = if old.is_some() { edit } else { record };
            let Some(saved) = self.save(engine, profile, t, &entity, &key, fields, (&before, replaces), (number, edited, now))? else { return Ok(()) };
            time = saved;
        }
        let mut stored = engine.get(&key)?.and_then(|c| c.value).map_or(json!({}), |v| t.wrap(v, &key));
        self.local_other(engine, profile, t, &name, &mut stored, &mut other)?;
        let mut shown = if t == Type::ExtensionData { value.clone() } else { over(&stored, &value) };
        if t == Type::Forms && stored["used"].as_i64() < value["used"].as_i64() {
            shown["used"] = stored["used"].clone(); // Chromium would keep its own
            // WebData sends just one timestamp when the two coincide.
            if shown["x-chromium-first"] == shown["used"] {
                shown["x-chromium-first"] = Value::Null;
            }
        }
        let shown = types::core(t, &shown);
        if shown != types::core(t, &stored) {
            engine.arrive_again_one(&key)?; // others changed something else in it
        }
        let marks = types::marks(engine, &shown);
        if t != Type::Visits {
            remember(engine.db(), profile, part, &entity.hash, number, &marks, time)?;
        }
        // A visit offered before listing can still await confirmation afterwards.
        // Keep its receipt until History has stored that confirmation.
        let number = if listed { known.as_ref().map_or(number, |k| k.number) } else { number };
        self.show(engine, profile, part, &entity.hash, &name, Some(&marks), number, &called, other.as_deref())
    }

    /// An address was deleted here, and another one here says the same. Chromium does that by itself when both meet, and picks one by what they're
    /// called in this browser. Another browser may pick the other one, and then both would be gone. So the record with the lower name is the
    /// one that goes (protocol 8). If that's the other one, they trade records here. Returns the one to delete, and the name of the one that stays.
    fn twin(&self, engine: &Engine, profile: &str, shared: &str, known: &Known) -> Result<Option<(Contents, String)>, Error> {
        let part = Type::Addresses.part();
        let Some(record) = engine.get(&Key::new(part, shared, &known.name))? else { return Ok(None) };
        let Some(value) = &record.value else { return Ok(None) };
        let mut others = self.all(engine, profile, part, false)?;
        others.retain(|k| k.name != known.name);
        others.sort_by(|a, b| a.name.cmp(&b.name));
        let mut swap = None;
        for twin in others {
            let Some(lower) = engine.get(&Key::new(part, shared, &twin.name))? else { continue };
            // Chromium dropped the smaller local GUID. The account may already have
            // deleted the lower name or edited the higher one since it saw this pair.
            let paired = twin.name < known.name && twin.called > known.called
                && known.digest.as_deref().is_some_and(|d| d != GONE) && twin.digest == known.digest;
            if lower.deleted {
                if paired && swap.is_none() {
                    swap = Some((twin, lower));
                }
                continue; // prefer a live duplicate
            }
            let Some(other) = &lower.value else { continue };
            let digest = types::marks(engine, &types::core(Type::Addresses, other));
            if (!paired && seen(part, other) != seen(part, value)) || twin.digest.as_ref() != Some(&digest) {
                continue;
            }
            if twin.name > known.name {
                return Ok(Some((record, twin.name)));
            }
            swap = Some((twin, lower));
            break;
        }
        let Some((twin, lower)) = swap else { return Ok(None) };
        let tx = engine.db(); // inside the address commit
        let rename = |local: &str, name: &str| tx.execute("UPDATE app_shown SET name = ? WHERE profile = ? AND part = ? AND local = ?", [name, profile, part, local]);
        rename(&twin.local, &known.name)?;
        rename(&known.local, &twin.name)?;
        // What's changed there next replaces that record now.
        tx.execute("UPDATE app_bases SET time = ? WHERE profile = ? AND part = ? AND local = ? AND digest = ?", params![record.time, profile, part, twin.local, twin.digest])?;
        Ok(Some((lower, known.name.clone())))
    }

    // A card names its billing address, and a setting the default search engine. The browser calls both something else. Each of these is stored and
    // joined on its own, so either can come first. Neither store blocks the other, even if one is turned off.

    /// Puts the account's name for what this names in place of the browser's. If there's none yet, a card goes without an address, and the setting
    /// waits here. Then this returns the browser's name.
    fn name_other(&self, engine: &Engine, profile: &str, t: Type, name: &str, value: &mut Value) -> Result<Option<String>, Error> {
        let Some((field, to)) = names_other(t, name) else { return Ok(None) };
        let Some(local) = value[field].as_str().map(String::from) else { return Ok(None) };
        if to == Type::Profiles {
            value[field] = json!(self.shared(engine, "profile", &local)?.ok_or(Error::Broken("join the profiles first"))?);
            return Ok(None);
        }
        if to == Type::SearchEngines && is_built_in(&local) {
            return Ok(None); // Chromium assigns this name on every device (8)
        }
        let known = self.known(engine, profile, to.part(), &to.hash(&local))?;
        if let Some(known) = known.filter(|k| k.digest.as_deref() != Some(GONE))
            && let Some(shared) = self.shared(engine, "profile", profile)?
            && engine.has(&to.key(&shared, &known.name))? {
            value[field] = json!(known.name);
            return Ok(None);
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
            Some(named) => {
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
        if t == Type::Preferences && let Some(here) = self.by_name(engine, profile, t.part(), DEFAULT_SEARCH)?
            && let Some(local) = &here.tab {
            let key = t.key(shared, DEFAULT_SEARCH);
            let current = engine.get(&key)?;
            let at: Option<i64> = engine.db().prepare_cached(
                "SELECT time FROM app_bases WHERE profile = ? AND part = ? AND local = ? AND version = ?",
            )?.query_row(params![profile, t.part(), here.local, here.number], |r| r.get(0)).optional()?;
            // An older default stays in the account until the local edit can be named.
            // A more recent choice from another device takes precedence as usual.
            if let Some(at) = at && current.as_ref().is_none_or(|c| c.time <= at) {
                let mut named = json!({"": local});
                if self.name_other(engine, profile, t, DEFAULT_SEARCH, &mut named)?.is_some() {
                    // The person can select an engine as its deletion arrives. Chromium postpones
                    // removal until the valid account choice is given again. After a restart only
                    // the account still says that the engine was deleted.
                    let search = Type::SearchEngines;
                    let target = self.known(engine, profile, search.part(), &search.hash(local))?;
                    let name = target.as_ref().map_or(local.as_str(), |k| k.name.as_str());
                    let deleted = target.as_ref().is_some_and(|k| k.digest.as_deref() == Some(GONE))
                        || engine.get(&search.key(shared, name))?.is_some_and(|c| c.deleted);
                    // A choice of a deleted engine stands in for no other choice. Without one in the
                    // account it waits for the engine to come back, like one whose engine is new.
                    if !deleted || current.is_none() {
                        return Ok(());
                    }
                } else if let Some(old) = current.filter(|c| c.time == at) {
                    self.set_other(engine, profile, t, &old, named)?; // a lost engine got a new name
                } else {
                    let local_time = at - engine.corrected(0)?;
                    engine.recorded(key, Some(named[""].clone()), Some(0), local_time, local_time)?;
                }
            }
            engine.db().execute("UPDATE app_shown SET tab = NULL WHERE profile = ? AND part = ? AND local = ?", [profile, t.part(), &here.local])?;
        }
        for mut record in naming(engine, shared, t)? {
            let name = t.name(&record.key);
            let Some((field, _)) = names_other(t, &name) else { continue };
            let here = self.by_name(engine, profile, t.part(), &name)?.filter(|k| k.digest.as_deref() != Some(GONE));
            let mut waits = here.as_ref().and_then(|k| k.tab.clone());
            if let Some(local) = &waits {
                let value = t.wrap(record.value.clone().unwrap_or_default(), &record.key);
                let mut named = json!({field: local});
                if value[field].is_null() && self.name_other(engine, profile, t, &name, &mut named)?.is_none() {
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
        let Some(t) = references_to(lost) else { return Ok(()) };
        for record in naming(engine, shared, t)? {
            let name = t.name(&record.key);
            let Some((field, _)) = names_other(t, &name) else { continue };
            let value = t.wrap(record.value.clone().unwrap_or_default(), &record.key);
            let Some(named) = value[field].as_str().filter(|n| !is_built_in(n)) else { continue };
            let Some(here) = self.by_name(engine, profile, lost.part(), named)?.filter(|k| k.digest.as_deref() != Some(GONE)) else { continue };
            if engine.has(&lost.key(shared, named))? {
                continue;
            }
            if lost == Type::Addresses {
                self.set_other(engine, profile, t, &record, json!({field: Value::Null}))?;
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
        let saved = if t == Type::Visits && entity.version == 0 {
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
        if let Some(time) = replaces {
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
            // Chromium has now offered every pending batch since the preceding delivery.
            engine.db().execute("DELETE FROM app_delivery WHERE profile = ?", [profile])?;
            self.update_items(engine, profile, &shared)?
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
        let (account, local) = if t == Type::Visits && !todo.is_empty() {
            self.visit_deletions(engine, profile, shared)?
        } else { Default::default() };

        let listed = t == Type::Visits && self.join_number(engine, profile, HISTORY)? == Some(LISTED);

        let mut entities = Vec::new();
        let mut new_addresses = Vec::new();
        for (name, contents) in todo {
            let known = self.by_name(engine, profile, part, &name)?;
            if t == Type::Preferences && name == DEFAULT_SEARCH && known.as_ref().is_some_and(|k| k.tab.is_some()) {
                continue; // the older setting has not been replaced yet
            }
            let time = contents.as_ref().map_or(0, |c| c.time);
            let value = contents.as_ref().filter(|c| {
                t != Type::Visits || !visit_deleted(c, if c.value.as_ref().is_some_and(|v| v["device"] == self.device) { &local } else { &account })
            }).and_then(|c| Some(t.wrap(c.value.clone()?, &c.key)));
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
                    entities.push(Entity { hash: known.local, version: number, deleted: true, time, ..Entity::default() });
                }
                continue;
            };
            let origin = value["device"].clone();
            if t == Type::Visits && origin == self.device {
                if known.as_ref().map_or(!listed, |k| k.digest.is_some()) {
                    continue;
                }
                // History checks whether a visit missing from the listing
                // still exists before installing this local recovery.
                value["device"] = json!(format!("{RESTORE}{}", self.before()));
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
            if self.known(engine, profile, part, &hash)?.is_some_and(in_use) {
                continue;
            }
            if t != Type::Visits && t != Type::VisitDeletions {
                remember(engine.db(), profile, part, &hash, number, &digest, time)?;
            }
            // Only a local offer can resolve a pending local reference. An incoming record can reuse a lost GUID.
            if let Some(owner) = references_to(t) && known.as_ref().is_none_or(|k| k.digest.as_deref() == Some(GONE)) {
                engine.db().execute("UPDATE app_shown SET tab = NULL WHERE profile = ? AND part = ? AND tab = ?", [profile, owner.part(), &called])?;
            }
            self.show(engine, profile, part, &hash, &name, Some(&digest), number, &called, other.as_deref())?;
            let entity = Entity { hash, version: number, time, contents, ..Entity::default() };
            if t == Type::Addresses && known.as_ref().is_none_or(|k| k.digest.as_deref() == Some(GONE)) {
                new_addresses.push(entity);
            } else {
                entities.push(entity);
            }
        }
        // Chromium checks new addresses against the old values of rows it
        // hasn't processed yet. Remove or update those rows first.
        entities.sort_by_key(|e| e.deleted == t.of_all());
        entities.extend(new_addresses);
        // Until the last receipt is written, a restart must still compare the
        // listing. From here on each missed delivery has its own receipt.
        if listed {
            self.history(engine, profile, COMPARED)?;
        }
        engine.applied(&arrived)?;
        Ok(Updates { number: Some(number), entities, ..Updates::default() })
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
        let entities = self.without_deleted(engine, profile, &shared, entities)?;
        engine.together(|engine| entities.into_iter().try_for_each(|e| self.commit_one(engine, profile, &shared, t, e, 0, now)))?;
        if last { self.history(engine, profile, LISTED)?; }
        Ok(())
    }

    /// Chromium only takes visits from other devices. So this is what it calls this one when it gets back a visit that it has lost.
    fn before(&self) -> String {
        types::id_from(&[&self.device, "before"])
    }

    fn visit_device<'a>(&'a self, engine: &Engine, contents: &'a Message) -> &'a str {
        let here = ["".into(), self.before(), cache_guid(engine)];
        // Earlier History databases also contain the bare recovery name.
        contents.text(2).filter(|d| {
            !here.iter().any(|h| h == d) && d.strip_prefix(RESTORE) != Some(here[1].as_str())
        }).unwrap_or(&self.device)
    }

    // Only this device can use History's original cutoff, and only for
    // visits made on that clock. Peers see the unchanged account directive.
    fn visit_deletions(&self, engine: &Engine, profile: &str, shared: &str) -> Result<(Vec<Contents>, Vec<Contents>), Error> {
        let account = engine.list(Type::VisitDeletions.part(), shared)?;
        let mut local = account.clone();
        let mut find = engine.db().prepare_cached(
            "SELECT cutoff FROM app_visit_cutoffs WHERE profile = ? AND shared = ? AND device = ? AND name = ? AND time = ?"
        )?;
        for deletion in &mut local {
            let args = params![profile, shared, self.device, deletion.key.name, deletion.time];
            if let Some(cutoff) = find.query_row(args, |r| r.get(0)).optional()? {
                deletion.time = cutoff;
            }
        }
        Ok((account, local))
    }

    /// Visits can be read in the browser just before someone deletes them. Those aren't sent any more.
    fn without_deleted(&self, engine: &Engine, profile: &str, shared: &str, mut visits: Vec<Entity>) -> Result<Vec<Entity>, Error> {
        let (account, local) = self.visit_deletions(engine, profile, shared)?;
        if !account.is_empty() {
            let key = Key::new(Type::Visits.part(), shared, "");
            visits.retain(|e| e.deleted || !visit_deleted(
                &Contents::new(key.clone(), e.time, types::read(Type::Visits, &e.contents)),
                if self.visit_device(engine, &e.contents) == self.device { &local } else { &account },
            ));
        }
        Ok(visits)
    }

    // ---- Bookmarks ----

    /// Chromium leaves an entry with an unsent change as it is, and then also what depends on it: a folder that goes but has something new in it, or
    /// what belongs in a folder that the person has just deleted. Nothing tells which those are. So if something was changed here since the last
    /// updates, perhaps just before they arrived, all of them are given again. A change to what they brought was made after that.
    fn doubt_last_updates(&mut self, engine: &Engine, profile: &str, entities: &[Entity]) -> Result<(), Error> {
        let mut find = engine.db().prepare_cached("SELECT number FROM app_delivery WHERE profile = ?")?;
        let Some(number) = find.query_row([profile], |r| r.get::<_, i64>(0)).optional()? else { return Ok(()) };
        if entities.iter().all(|e| e.version >= number) {
            // Another batch can still contain an older change, for example a link waiting for its favicon.
            return Ok(());
        }
        let tx = engine.db().unchecked_transaction()?;
        tx.execute("UPDATE app_shown SET digest = NULL WHERE profile = ? AND part = 'item' AND number = ?", params![profile, number])?;
        tx.execute("DELETE FROM app_delivery WHERE profile = ?", [profile])?;
        tx.commit()?;
        Ok(())
    }

    fn commit_items(&self, engine: &mut Engine, profile: &str, shared: &str, entities: Vec<Entity>, number: i64, now: i64) -> Result<Vec<String>, Error> {
        let part = Type::Bookmarks.part();
        let (mut found, mut gone, mut later) = (Vec::new(), Vec::new(), Vec::new());
        for entity in entities {
            if entity.belongs_elsewhere(profile) {
                later.push(entity.hash);
                continue;
            }
            let known = self.known(engine, profile, part, &entity.hash)?;
            if entity.deleted {
                if let Some(known) = known {
                    if known.name.starts_with('=') {
                        self.forget(engine, profile, part, &entity.hash)?;
                    } else {
                        self.show(engine, profile, part, &entity.hash, &known.name, Some(GONE), number, &known.called, known.tab.as_deref())?;
                        // Removing a whole space folder only retires this local copy. The catalog
                        // records the move, or names exactly which links were in a deleted space.
                        if !entity.local.first().is_some_and(|origin| origin == "retired") {
                            gone.push((known.name, entity));
                        }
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
            // A rejoin elsewhere can rename a returning UUID. An uncertain row can be its old deletion.
            let current = known.as_ref().filter(|k| entity.version != -1 || k.digest.as_deref().is_some_and(|d| d != GONE));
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
            let (before, replaces) = base(engine.db(), profile, part, &entity, known.as_ref())?;
            let mut time = replaces.unwrap_or(0);
            let mut edit = types::changed(engine, &before, &here, &value);
            if replaces.is_none() && entity.version == -1 && let Some(old) = &old {
                // The profile of a link in a space follows the folder. Like joining, ignore a
                // generated position and creation date, but keep real differences in lost edits.
                if parent.contains(':') && old["parent"] == parent {
                    value["profile"] = old["profile"].clone();
                }
                if seen(part, old) == seen(part, &value) {
                    edit = json!({});
                }
            }
            // For an item in a space or folder the profile only says where it belongs if that folder is gone.
            if edit.get("parent").is_some() && !parent.contains(':') {
                edit["profile"] = json!(shared);
            }
            if edit != json!({}) {
                types::send_along(Type::Bookmarks, old.as_ref(), &value, &mut edit);
                let fields = if old.is_some() { edit } else { value.clone() };
                let Some(saved) = self.save(engine, profile, Type::Bookmarks, &entity, &key, fields, (&before, replaces), (number, entity.time, now))? else { continue };
                time = saved;
            }
            let stored = engine.get(&key)?.and_then(|c| c.value).unwrap_or(json!({}));
            let marks = types::marks(engine, &items::shown(&over(&stored, &value), &item.parent, &item.position));
            remember(engine.db(), profile, part, &hash, number, &marks, time)?;
            self.show(engine, profile, part, &hash, &name, Some(&marks), number, &item.id, item.tab.as_deref())?;
        }
        for (name, entity) in gone {
            let twice = self.by_name(engine, profile, part, &name)?.is_some_and(|k| k.digest.as_deref() != Some(GONE));
            if twice { continue; }
            let key = Key::new(part, "", &name);
            let (_, replaces) = base(engine.db(), profile, part, &entity, None)?;
            let time = engine.recorded(key, None, replaces, entity.time, now)?;
            remember(engine.db(), profile, part, &entity.hash, number, GONE, time)?;
        }
        Ok(later)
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
        let mut find = engine.db().prepare_cached(ITEM_BY_NAME)?;
        while let Some(name) = todo.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(c) = engine.get(&Key::new(part, "", &name))? else { continue };
            let parent = c.parent.as_deref().or_else(|| c.value.as_ref()?["parent"].as_str());
            if let Some(folder) = parent.and_then(|p| p.strip_prefix("item:")) {
                todo.push(folder.into());
            }
            for row in find.query_map([profile, &name], known)? {
                let row = row?;
                // Its position may include a tie-break that only the whole set of siblings can give it.
                if let Some(value) = &c.value && row.digest.as_deref() != Some(GONE) {
                    let position = position::from_order(value["order"].as_str().unwrap_or(""), &name);
                    if !row.digest.as_ref().is_some_and(|d| types::says(engine, d, "order", &json!(position))) {
                        return Ok(None);
                    }
                }
                rows.push(row);
            }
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

        engine.db().execute("INSERT INTO app_delivery VALUES (?, ?)", params![profile, number])?;
        let mut updates = Updates { number: Some(number), ..Updates::default() };
        let mut open = vec![(Place::Bar(shared.into()), items::BAR.to_string(), false), (Place::Bookmarks(shared.into()), items::OTHER.to_string(), false)];
        // What belongs in a folder that isn't here yet stays where it is until then.
        let mut waits = Vec::new();
        let favorites = Place::Favorites(shared.into());
        match known.get(&own_name(&Own::Favorites)) {
            Some(folder) => open.push((favorites, folder.called.clone(), false)),
            None => {
                updates.needs_favorites = shown.items.contains_key(&favorites);
                waits.push(favorites);
            }
        }
        for space in shown.spaces.get(shared).into_iter().flatten() {
            let place = Place::Space(space.clone());
            let here = self.by_name(engine, "", "space", space)?.map(|k| k.called);
            match here.as_ref().and_then(|here| known.get(&own_name(&Own::Space(here.clone())))) {
                Some(folder) => open.push((place, folder.called.clone(), false)),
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
        let mut waiting: Vec<_> = wanted.iter().filter_map(|name| known.get(name)).collect();
        // Chromium orders only the updates it receives. Without the unchanged folders
        // between two moves, it can try to put a folder inside itself before the other
        // move has lifted its new parent out. Keep each such path until first needed.
        let mut skipped = HashMap::new();
        while let Some((place, parent, below_update)) = open.pop() {
            let mut previous = Vec::new();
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
                let order = value["order"].as_str().unwrap_or("");
                // arrange breaks ties by account name. Chromium only compares position bytes.
                let mut position = position::from_order(order, name);
                if position <= previous {
                    position.clone_from(&previous);
                    position.push(1);
                }
                previous.clone_from(&position);
                let digest = types::marks(engine, &items::shown(value, &parent, &position));
                let changed = !row.is_some_and(|k| k.digest.as_deref() == Some(&digest));
                let folder = value["type"] == "folder";
                if folder {
                    open.push((Place::Folder(name.clone()), id.to_string(), below_update || changed));
                }
                if !changed && !(below_update && folder) {
                    continue;
                }
                let tab = row.and_then(|k| k.tab.clone());
                let item = Item { id: id.into(), parent: parent.clone(), position, value: value.clone(), tab };
                let update = (name, item, digest, record.time);
                if !changed {
                    skipped.insert(id.to_owned(), update);
                    continue;
                }
                let mut next = Some(update);
                while let Some((name, item, digest, time)) = next {
                    let id = &item.id;
                    let Some(contents) = items::write(&item).filter(|_| types::is_id(id)) else { break };
                    let hash = Type::Bookmarks.hash(id);
                    remember(engine.db(), profile, part, &hash, number, &digest, time)?;
                    self.show(engine, profile, part, &hash, name, Some(&digest), number, id, item.tab.as_deref())?;
                    updates.entities.push(Entity { hash, version: number, time, contents, ..Entity::default() });
                    next = skipped.remove(&item.parent);
                }
            }
        }
        // Only a deletion deletes, or another place. One without a record is offered again by [`Bridge::start`].
        let unwanted = known.values().filter(|k| !wanted.contains(&k.name));
        let mut remove: Vec<_> = unwanted.chain(&spare).filter(|k| {
            records.contains_key(&k.name) && !matches!(k.digest.as_deref(), Some(GONE | OWN)) && !k.name.starts_with('=')
        }).collect();
        // Chromium removes a folder recursively. Keep the local ancestors of a waiting
        // child until it can move out. Its account parent may already be different.
        if !waiting.is_empty() {
            let mut parents: HashMap<_, _> = remove.iter().map(|&k| (types::mark(engine, "parent", &json!(k.called)), k)).collect();
            while let Some(child) = waiting.pop() {
                if let Some(mark) = child.digest.as_deref().and_then(|d| types::field_mark(d, "parent"))
                    && let Some(parent) = parents.remove(mark)
                {
                    waiting.push(parent);
                }
            }
            remove = parents.into_values().collect();
        }
        for known in remove {
            let name = &known.name;
            self.show(engine, profile, part, &known.local, name, Some(GONE), number, &known.called, known.tab.as_deref())?;
            updates.entities.push(Entity { hash: known.local.clone(), version: number, deleted: true, time: records[name].time, ..Entity::default() });
        }
        engine.applied(&arrived)?;
        self.places.insert(profile.into(), self.places(engine)?.unwrap_or_default());
        engine.db().execute("INSERT OR IGNORE INTO tree_readers VALUES (?)", [profile])?;
        engine.db().execute("DELETE FROM tree_changes WHERE profile = ?", [profile])?;
        // The UI may still be waiting for the space. The next request must
        // check again even if no other bookmark changed in the meantime.
        if updates.needs_favorites || !updates.needs_spaces.is_empty() {
            engine.db().execute("INSERT INTO tree_changes VALUES (?, '')", [profile])?;
        }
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

    /// Only delete a bookmark removed with this catalog entry if the account still puts it there.
    fn empty(&self, engine: &mut Engine, part: &str, name: &str, deletion: &Entity, now: i64) -> Result<(), Error> {
        let Some((profile, ids)) = deletion.local.split_first() else { return Ok(()) };
        let mut removed = HashSet::new();
        for id in ids {
            if let Some(row) = self.known(engine, profile, "item", &Type::Bookmarks.hash(id))? {
                removed.insert(row.name);
            } else {
                // A space can be copied and deleted before the destination sends its first bookmark.
                removed.insert(self.item_name(engine, id)?);
            }
        }
        let mut open = match part {
            "profile" => vec![Place::Favorites(name.into()), Place::Bar(name.into()), Place::Bookmarks(name.into())],
            "space" => vec![Place::Space(name.into())],
            _ => return Ok(()),
        };
        let shown = arrangement(engine)?;
        while let Some(place) = open.pop() {
            for item in shown.items.get(&place).into_iter().flatten() {
                open.push(Place::Folder(item.clone()));
                if removed.contains(item) {
                    engine.recorded(Key::new("item", "", item), None, None, deletion.time, now)?;
                }
            }
        }
        Ok(())
    }

    /// Resolve just this report's binding. A space in the middle of a
    /// profile move must not hide the reports in unrelated spaces.
    pub fn tab_space(&self, engine: &Engine, space: &str, profile: &str) -> Result<Option<(String, String)>, Error> {
        let Some(here) = self.by_name(engine, "", "space", space)? else { return Ok(None) };
        let Some(home) = self.by_name(engine, "", "profile", profile)? else { return Ok(None) };
        let (Some(binding), Some(owner)) = (here.digest, home.digest) else { return Ok(None) };
        if binding == GONE || owner == GONE || !types::says(engine, &binding, "profile", &json!(home.called)) {
            return Ok(None);
        }
        Ok(Some((here.called, home.called)))
    }

    /// The account's ID of a profile or space. What belongs to no profile belongs to `""` there, too.
    pub fn shared(&self, engine: &Engine, part: &str, local: &str) -> Result<Option<String>, Error> {
        if local.is_empty() {
            return Ok(Some(String::new()));
        }
        let mut find = engine.db().prepare_cached("SELECT name FROM app_shown WHERE profile = '' AND part = ? AND called = ?")?;
        Ok(find.query_row([part, local], |r| r.get(0)).optional()?)
    }

    /// What the browser calls this profile or space of the account. `None`: the browser doesn't have it.
    pub fn local(&self, engine: &Engine, part: &str, shared: &str) -> Result<Option<String>, Error> {
        Ok(self.by_name(engine, "", part, shared)?.filter(|k| k.digest.as_deref() != Some(GONE)).map(|k| k.called).filter(|c| !c.is_empty()))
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
        for (space, _) in self.staged.get(&(String::new(), t)).into_iter().flat_map(BTreeMap::values) {
            if !self.knows_profile(engine, space)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether it's known which profiles or spaces the browser really has. After a crash that's only so once it has said how far it had stored them.
    fn is_current(&self, engine: &Engine, t: Type) -> Result<bool, Error> {
        let started: bool = engine.db().prepare_cached("SELECT EXISTS(SELECT 1 FROM app_started WHERE part = ?)")?.query_row([t.part()], |r| r.get(0))?;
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

    /// The profile recorder gives the list after offering its changes. This also retires stores
    /// left by a crash or an older sync database. Absence never deletes an account record.
    pub fn profiles(&self, engine: &Engine, present: &[String]) -> Result<(), Error> {
        if present.is_empty() || present.iter().any(|id| !types::is_id(id)) {
            return Ok(());
        }
        // Each table starts its index with profile. Seek between the names, including the
        // global store "", so an ordinary update doesn't scan every bookmark and version.
        static MISSING: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let queries = PROFILE_TABLES.map(|table| format!(
                "SELECT profile FROM gaps CROSS JOIN {table} WHERE profile > lo AND profile < hi"
            ));
            format!("WITH kept(id) AS (SELECT '' UNION SELECT value FROM json_each(?)),
                          gaps(lo, hi) AS (SELECT id, lead(id, 1, x'ff') OVER (ORDER BY id) FROM kept)
                     {}", queries.join(" UNION "))
        });
        let db = engine.db();
        let missing = db.prepare_cached(&MISSING)?.query_map([json!(present).to_string()], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if !missing.is_empty() {
            let tx = db.unchecked_transaction()?;
            for id in missing {
                forget_profile(&tx, &id)?;
            }
            tx.commit()?;
        }
        Ok(())
    }

    /// The browser has carried out that another device deleted this profile, so nothing about what was in it has to stay here.
    pub fn forget_deleted(&self, engine: &Engine, profile: &str) -> Result<(), Error> {
        let known = self.known(engine, "", Type::Profiles.part(), &Type::Profiles.hash(&types::tag(Type::Profiles, profile, &Message::default())))?;
        if known.is_some_and(|k| k.digest.as_deref() == Some(GONE)) {
            let tx = engine.db().unchecked_transaction()?;
            forget_profile(&tx, profile)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The ID of a deleted profile or space is never used again.
    fn free_name(&self, engine: &Engine, part: &str, name: String) -> Result<String, Error> {
        let mut name = if types::is_id(&name) { name } else { types::id_from(&[&self.device, part, &name]) };
        while engine.get(&Key::new(part, "", &name))?.is_some_and(|c| c.deleted) {
            name = types::id_from(&[&self.device, part, &name]);
        }
        Ok(name)
    }

    // ---- The table ----

    fn next(&self, engine: &Engine) -> Result<i64, Error> {
        Ok(engine.db().prepare_cached("UPDATE app_number SET number = number + 1 RETURNING number")?.query_row([], |r| r.get(0))?)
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
        const FIRST: &str = "ORDER BY digest IS ?, number DESC LIMIT 1";
        if part == Type::Bookmarks.part() {
            let mut find = engine.db().prepare_cached(&format!("{ITEM_BY_NAME} {FIRST}"))?;
            return Ok(find.query_row(params![profile, name, GONE], known).optional()?);
        }
        let mut find = engine.db().prepare_cached(&format!("{BY_NAME} {FIRST}"))?;
        Ok(find.query_row(params![profile, part, name, GONE], known).optional()?)
    }

    fn all(&self, engine: &Engine, profile: &str, part: &str, only_again: bool) -> Result<Vec<Known>, Error> {
        let mut find = engine.db().prepare_cached(if only_again { AGAIN } else { KNOWN })?;
        Ok(find.query_map([profile, part], known)?.collect::<Result<_, _>>()?)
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

pub const PROFILE_TABLES: [&str; 8] = ["app_visit_cutoffs", "app_shown", "app_joined", "app_bases", "app_told", "app_delivery", "tree_readers", "tree_changes"];

fn forget_profile(db: &Connection, local: &str) -> Result<(), Error> {
    for table in PROFILE_TABLES {
        db.execute(&format!("DELETE FROM {table} WHERE profile = ?"), [local])?;
    }
    Ok(())
}

/// The tracker keys immediately after CopySpaceFolderTo. A missing source means that the old profile's files are gone.
pub struct Copied {
    pub hash: String,
    pub source: Option<i64>,
    pub target: i64,
    pub position: Vec<u8>,
}

/// The destination bookmark file is saved. Before binding the space, carry exactly what each source edit was based on.
/// A return can revive a tombstone, so the destination key is not necessarily -1.
pub fn copied(engine: &Engine, from: &str, to: &str, rows: &[Copied]) -> Result<(), Error> {
    let tx = engine.db().unchecked_transaction()?;
    if !tx.prepare_cached("SELECT 1 FROM app_joined WHERE profile = ? AND part = 'item'")?.exists([to])? {
        return Ok(());
    }
    for row in rows {
        let prior = tx.prepare_cached(
            "SELECT digest, time FROM app_bases WHERE profile = ? AND part = 'item' AND local = ? AND version = ?"
        )?.query_row(params![from, row.hash, row.source], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))).optional()?;
        if let Some((mut marks, time)) = prior {
            types::copied_position(engine, &mut marks, &row.position);
            remember(&tx, to, "item", &row.hash, row.target, &marks, time)?;
        } else {
            tx.execute("DELETE FROM app_bases WHERE profile = ? AND part = 'item' AND local = ? AND version = ?",
                       params![to, row.hash, row.target])?;
        }
    }
    Ok(tx.commit()?)
}

fn remember(db: &Connection, profile: &str, part: &str, local: &str, version: i64, digest: &[u8], time: i64) -> Result<(), Error> {
    db.execute("INSERT OR REPLACE INTO app_bases VALUES (?, ?, ?, ?, ?, ?)", params![profile, part, local, version, digest, time])?;
    Ok(())
}

/// What an entry was when the browser changed it, and the time of that record: 0 if there was none. `None`: nobody knows any more, because the
/// browser's file came from a backup.
fn base(db: &Connection, profile: &str, part: &str, entity: &Entity, known: Option<&Known>) -> Result<(Vec<u8>, Option<i64>), Error> {
    if part == "visit" {
        return Ok((known.and_then(|k| k.digest.clone()).unwrap_or_default(), Some(0)));
    }
    if entity.version == -1 && part != "item" {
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

// A stable query plan can use item_names only when the predicate is explicit.
const ITEM_BY_NAME: &str = "SELECT local, name, digest, called, tab, number FROM app_shown WHERE profile = ? AND part = 'item' AND name = ?";
const KNOWN: &str = "SELECT local, name, digest, called, tab, number FROM app_shown WHERE profile = ? AND part = ?";
// By itself SQLite reads the whole part by its primary key. [`Bridge::open`] makes both indexes, and in both, rows that are otherwise equal come
// in the order of `local`, as in the table.
const BY_NAME: &str = "SELECT local, name, digest, called, tab, number FROM app_shown INDEXED BY app_by_name WHERE profile = ? AND part = ? AND name = ?";
const AGAIN: &str = "SELECT local, name, digest, called, tab, number FROM app_shown INDEXED BY app_again WHERE profile = ? AND part = ? AND digest IS NULL";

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
    use rusqlite::ffi;
    use tangent_sync::crypto::Master;
    use tangent_sync::{Choice, Device, Session};

    fn opened() -> (Engine, Bridge) {
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: vec![] };
        let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, Choice::default()).unwrap();
        let bridge = Bridge::open(&mut engine, "test", "1").unwrap();
        (engine, bridge)
    }

    /// What all statements of this connection have done so far.
    fn steps(db: &Connection) -> i64 {
        let mut all = 0;
        unsafe {
            let mut statement = ffi::sqlite3_next_stmt(db.handle(), std::ptr::null_mut());
            while !statement.is_null() {
                all += i64::from(ffi::sqlite3_stmt_status(statement, ffi::SQLITE_STMTSTATUS_VM_STEP, 0));
                statement = ffi::sqlite3_next_stmt(db.handle(), statement);
            }
        }
        all
    }

    #[test]
    fn finding_a_row_costs_the_same_among_many() {
        let work = |rows: usize| {
            let (engine, bridge) = opened();
            for part in ["visit", "password", "item"] {
                for i in 0..rows {
                    show(engine.db(), "home", part, &format!("{i:06}"), &format!("name {i}"), Some(&[2]), 1, "", None).unwrap();
                }
                show(engine.db(), "home", part, "again", "given again", None, 1, "", None).unwrap();
            }
            ["visit", "password", "item"].map(|part| {
                let start = steps(engine.db());
                assert_eq!(bridge.by_name(&engine, "home", part, "name 7").unwrap().unwrap().local, "000007");
                assert!(bridge.by_name(&engine, "home", part, "nothing").unwrap().is_none());
                let named = steps(engine.db());
                assert_eq!(bridge.all(&engine, "home", part, true).unwrap().len(), 1);
                [named - start, steps(engine.db()) - named]
            })
        };
        assert_eq!(work(30), work(3000));
    }

    #[test]
    fn an_index_finds_the_same_rows_in_the_same_order() {
        // As they were before they named an index.
        let by_name = format!("{KNOWN} AND name = ? ORDER BY digest IS ?, number DESC LIMIT 1");
        let again = format!("{KNOWN} AND (digest IS NULL OR NOT ?)");
        let row = |k: Known| (k.local, k.name, k.digest, k.called, k.tab, k.number);
        let mut seed = 1_u32;
        let mut roll = |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let (engine, bridge) = opened();
        let db = engine.db();
        for _ in 0..200 {
            db.execute("DELETE FROM app_shown", []).unwrap();
            // Few names, digests and numbers, so most rows share all three with others.
            for i in 0..60 {
                let (profile, part) = (["", "home"][roll(2) as usize], ["visit", "space"][roll(2) as usize]);
                let digest = [None, Some(GONE), Some(OWN), Some(&[7, 7][..])][roll(4) as usize];
                let tab = (roll(3) == 0).then_some("tab");
                show(db, profile, part, &format!("{:03}", roll(500)), &format!("name {}", roll(4)), digest, roll(3).into(), &format!("{i}"), tab).unwrap();
            }
            for (profile, part) in [("", "visit"), ("", "space"), ("home", "visit"), ("home", "space")] {
                for name in 0..5 {
                    let name = format!("name {name}");
                    let before = db.prepare(&by_name).unwrap().query_row(params![profile, part, name, GONE], known).optional().unwrap();
                    assert_eq!(bridge.by_name(&engine, profile, part, &name).unwrap().map(row), before.map(row));
                }
                for only_again in [false, true] {
                    let before: Vec<_> = db.prepare(&again).unwrap().query_map(params![profile, part, only_again], known).unwrap().map(|k| row(k.unwrap())).collect();
                    let now: Vec<_> = bridge.all(&engine, profile, part, only_again).unwrap().into_iter().map(row).collect();
                    assert_eq!(now, before);
                }
            }
        }
    }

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
