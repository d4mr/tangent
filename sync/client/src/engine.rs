//! Section 5: syncing.
//!
//! Everything the device must remember is in one SQLite database, and each change to it is one
//! transaction. So the process can end at any moment, and [`Engine::open`] continues from there.
//! Contents stay sealed on disk with the same key as on the server.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, Savepoint, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account::Session;
use crate::cookies;
use crate::crypto::{Local, Master};
use crate::join;
use crate::record::{Contents, FORMAT, Key, MAX_SEALED, days, is_built_in, lasts, new_id, stays_deleted, whole};
use crate::wire::{Blob, Bytes, Error, Page, Record, Transport, Upload, call};

const DAY: i64 = 86_400_000;
const MONTH: i64 = 30 * DAY;
/// Sealed bytes in one upload. As base64 with its JSON this stays below the server's 1 MiB.
const UPLOAD: usize = 700 * 1024;
/// What a newer app has written since then stays as it is, until this app can read it.
const TO_SEND: &str = "waiting AND id NOT IN (SELECT id FROM newer)";
/// Each device divides its time into parts this long, in milliseconds. History, forms and repeated changes of a cookie or of the open tabs wait for the end
/// of a part, and then go in one upload.
const PATIENCE: i64 = 300_000;
/// Cookies are recorded through a second connection, which gives up after five seconds. So long work stops writing once in a while. SQLite tries again
/// at least every 100 ms, and a shorter break could pass unnoticed.
const TURN: Duration = Duration::from_secs(1);
const BREAK: Duration = Duration::from_millis(120);

#[derive(Debug, PartialEq)]
pub enum Progress {
    /// Nothing left to send or fetch.
    Idle,
    /// Something was done. Call again.
    More,
    /// Sending would delete more than half of something for all devices. Nothing is sent until [`Engine::confirm_deletes`] or [`Engine::undo_deletes`].
    AskAboutDeletes(Question),
}

/// Deletions that need a yes. The question to the person has to name all of `counts`, because the answer is about all of it. After a new master key
/// an older question is about nothing any more, and there's a new one.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    pub counts: Vec<Deletes>,
    /// Which versions of which records. So a late answer can't be about anything else.
    deletions: Vec<(Bytes<16>, i64)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Deletes {
    pub kind: String,
    pub deleting: i64,
    pub left: i64,
}

/// What this device syncs, in every profile. Everything else stays untouched on the server, and nothing of it is sent from here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    /// Spaces only make sense with `profile`, and items with both.
    pub kinds: BTreeSet<String>,
    /// The sites in each profile whose cookies and sign-ins aren't shared (8.2).
    /// The reserved key '*' applies to every profile, including profiles created later.
    pub without_sites: BTreeMap<String, BTreeSet<String>>,
}

impl Choice {
    pub(crate) fn wants(&self, key: &Key) -> bool {
        let site = || cookies::KINDS.contains(&key.kind.as_str())
            && [key.profile.as_str(), "*"].iter().any(|p| self.without_sites.get(*p).is_some_and(|sites| sites.contains(key.part(0))));
        self.kinds.contains(&key.kind) && !site()
    }
}

pub struct Engine {
    db: Connection,
    session: Session,
    choice: Choice,
    /// The newest format of a record that this app reads, and the one it writes.
    pub format: u32,
    /// The deletions that the person agreed to.
    confirmed: HashSet<(Bytes<16>, i64)>,
    local: Local,
    pub(crate) patience: i64,
    /// What is changed meanwhile may wait that long, except deletions.
    pub(crate) unhurried: bool,
    /// Since when nobody else can write, in [`Engine::in_turns`].
    turn: Instant,
}

/// One item on its way to the server.
struct Sending {
    time: i64,
    /// For what can change all the time: whether this removes it.
    removes: Option<bool>,
    record: Record,
}

struct Own {
    time: i64,
    gone: bool,
    waiting: bool,
    sealed: Vec<u8>,
}

impl Engine {
    /// Fails with `Broken` if the database belongs to a different account. Ask before mixing the two.
    pub fn open(mut db: Connection, session: Session, choice: Choice) -> Result<Engine, Error> {
        // Otherwise rebinding a part can recompile every cached lookup because of the partial index on items.
        db.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
        db.set_prepared_statement_cache_capacity(32);
        start_over_if_unknown(&mut db, &session)?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS items(
               id BLOB PRIMARY KEY, kind TEXT NOT NULL, profile TEXT NOT NULL,
               time INTEGER NOT NULL,      -- 0: was here before this device synced, and no download has compared it yet. -1: and it's a copy
               gone INTEGER NOT NULL,      -- a deletion
               waiting INTEGER NOT NULL,   -- must be sent
               fresh INTEGER NOT NULL,     -- the browser hasn't applied it yet
               sealed BLOB NOT NULL,
               home TEXT) WITHOUT ROWID;   -- whose a space or item was before it was deleted here
             CREATE INDEX IF NOT EXISTS by_kind ON items(kind, profile, gone, waiting);
             CREATE INDEX IF NOT EXISTS by_time ON items(kind, time);
             CREATE INDEX IF NOT EXISTS is_waiting ON items(time, id) WHERE waiting;
             CREATE INDEX IF NOT EXISTS is_new ON items(id) WHERE time <= 0;
             CREATE INDEX IF NOT EXISTS is_fresh ON items(profile, kind) WHERE fresh;
             -- A join can replace a deletion. Keep it only while that join can still be undone.
             CREATE TABLE IF NOT EXISTS before_join(
               id BLOB PRIMARY KEY, time INTEGER NOT NULL, waiting INTEGER NOT NULL, fresh INTEGER NOT NULL,
               sealed BLOB NOT NULL, home TEXT) WITHOUT ROWID;
             CREATE TEMP TRIGGER IF NOT EXISTS join_compared AFTER UPDATE OF time ON items WHEN old.time = 0 AND new.time <> 0
               BEGIN DELETE FROM before_join WHERE id = old.id; END;
             CREATE TEMP TRIGGER IF NOT EXISTS join_discarded AFTER DELETE ON items WHEN old.time = 0
               BEGIN DELETE FROM before_join WHERE id = old.id; END;
             -- INSERT OR REPLACE need not fire a delete trigger.
             CREATE TEMP TRIGGER IF NOT EXISTS join_replaced BEFORE INSERT ON items
               WHEN EXISTS (SELECT 1 FROM before_join WHERE id = new.id) AND (SELECT time FROM items WHERE id = new.id) = 0
               BEGIN DELETE FROM before_join WHERE id = new.id; END;
             CREATE TABLE IF NOT EXISTS newer(id BLOB PRIMARY KEY) WITHOUT ROWID;
             -- Waiting items that needn't be sent before `due`, by the server's clock. Every other waiting item is urgent.
             CREATE TABLE IF NOT EXISTS held(id BLOB PRIMARY KEY, due INTEGER NOT NULL) WITHOUT ROWID;
             -- Cookies and open tabs that this device sent just now, and whether that removed them.
             CREATE TABLE IF NOT EXISTS cookies_sent(id BLOB PRIMARY KEY, at INTEGER NOT NULL, removed INTEGER NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS lost(id BLOB PRIMARY KEY, sealed BLOB NOT NULL, at INTEGER NOT NULL) WITHOUT ROWID;
             -- What [`crate::Jar`] remembers about each site.
             CREATE TABLE IF NOT EXISTS sites(profile TEXT, site TEXT, sign_in TEXT, moved INTEGER NOT NULL, switching INTEGER NOT NULL, was TEXT,
               PRIMARY KEY(profile, site)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cookie_observations(profile TEXT, site TEXT, paused INTEGER NOT NULL, sealed BLOB NOT NULL,
               PRIMARY KEY(profile, site)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cookie_profiles(local TEXT PRIMARY KEY, profile TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS cookie_events(number INTEGER PRIMARY KEY AUTOINCREMENT, local TEXT NOT NULL, sealed BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS state(name TEXT PRIMARY KEY, value) WITHOUT ROWID;
             -- Each reader of the bookmark tree can finish at a different time. An empty name means the whole tree.
             CREATE TEMP TABLE IF NOT EXISTS tree_readers(profile TEXT PRIMARY KEY) WITHOUT ROWID;
             CREATE TEMP TABLE IF NOT EXISTS tree_changes(profile TEXT, name TEXT, PRIMARY KEY(profile, name)) WITHOUT ROWID;
             CREATE TEMP TRIGGER IF NOT EXISTS tree_removed AFTER DELETE ON items WHEN old.kind IN ('item','space','profile')
               BEGIN INSERT OR REPLACE INTO tree_changes SELECT profile, '' FROM tree_readers; END;",
        )?;
        let mut engine = Engine { db, session, choice, format: FORMAT, confirmed: HashSet::new(), local: Local::new(), patience: PATIENCE, unhurried: false, turn: Instant::now() };
        let account: Option<Vec<u8>> = engine.state("account")?;
        match account {
            Some(a) if a != engine.session.account.0 => return Err(OTHER_ACCOUNT),
            Some(_) => {
                engine.use_current_key()?;
                engine.open_local_key()?;
            }
            None => {
                let tx = engine.db.transaction()?;
                set(&tx, "account", &engine.session.account.0[..])?;
                set(&tx, LOCAL_KEY, engine.local.seal(&engine.session.account.0, &engine.session.master))?;
                set(&tx, "key", engine.session.master.number)?;
                set(&tx, "read everything", true)?;
                tx.commit()?;
            }
        }
        engine.remember_choice()?;
        Ok(engine)
    }

    /// The database alone holds everything that must survive.
    pub fn close(self) -> Connection {
        self.db
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    // ---- What the browser tells us ----

    /// The person changed an item. Fields of an object value that aren't mentioned are kept, and `null` removes one,
    /// so an app that doesn't know a field can't lose it.
    pub fn edit(&mut self, key: Key, value: Value, now: i64) -> Result<(), Error> {
        let extension = key.kind == "extension-data";
        self.change(key, now, |old| Change::Value(overlay(old.and_then(|c| c.value.clone()), value, extension)))
    }

    /// The same, but fields that aren't mentioned are gone. For values whose fields have no meaning here, like those of extensions.
    pub fn replace(&mut self, key: Key, value: Value, now: i64) -> Result<(), Error> {
        self.change(key, now, |_| Change::Value(value))
    }

    pub fn delete(&mut self, key: Key, now: i64) -> Result<(), Error> {
        self.change(key, now, deleted)
    }

    /// A change the browser recorded against the version it showed. Only that version sets a lower bound (5.2).
    /// `base` is its record time, or zero for a creation. `None`: nobody knows any more what it showed, so also not which fields were changed.
    /// Like data that never synced, it then replaces nothing the account has (5.5). Both browser clocks are local. Returns the time of the edit.
    pub fn recorded(&mut self, key: Key, value: Option<Value>, base: Option<i64>, edited: i64, now: i64) -> Result<i64, Error> {
        let time = self.corrected(edited.min(now))?.max(base.unwrap_or(0) + 1);
        if !self.choice.wants(&key) {
            return Ok(time);
        }
        let old = self.get(&key)?;
        let whole = whole(&key.kind);
        let extension = key.kind == "extension-data";
        let how = |old: Option<&Contents>| match value {
            Some(value) if whole => Change::Value(value),
            Some(value) => Change::Value(overlay(old.and_then(|c| c.value.clone()), value, extension)),
            None => deleted(old),
        };
        let new = self.at(key, time, old.as_ref(), how);
        let closed = self.is_closed(&new.key)?;
        let guess = base.is_none() && !new.deleted;
        if closed || old.as_ref().is_some_and(|c| guess && !c.deleted || !wins(&new.key.kind, (new.deleted, time), c)) {
            let now = self.corrected(now)?;
            let tx = self.db.savepoint()?;
            // Repeating an answer must not displace an earlier lost edit.
            if closed || old.as_ref().is_none_or(|c| c.value != new.value) {
                lose(&tx, &self.session, &new, now)?;
            }
            if !closed {
                tx.execute("UPDATE items SET fresh = 1 WHERE id = ?", [new.key.id(&self.session.master).0])?;
            }
            tx.commit()?;
        } else {
            self.save_change(old.filter(|c| !c.deleted), new, self.corrected(now)?)?;
        }
        Ok(time)
    }

    /// Saves these as new edits, in this order, as if another device had made them: they also arrive in this browser. `None` deletes. For what
    /// [`Engine::compare`] and [`Engine::lost_edits`] found. The person just asked for it, so a question about many deletions isn't needed.
    ///
    /// Returns what each is called now. A deleted profile or space comes back under a new ID, and what was in a deleted profile that doesn't
    /// come back goes to the first one (5.7).
    pub fn put_back(&mut self, chosen: Vec<(Key, Option<Value>)>, now: i64) -> Result<Vec<Key>, Error> {
        let mut new: HashMap<Key, String> = HashMap::new();
        for (key, _) in chosen.iter().filter(|(key, value)| value.is_some() && stays_deleted(&key.kind)) {
            if self.is_closed(key)? {
                new.insert(key.clone(), new_id());
            }
        }
        let order = |c: &Contents| (field(c, "order"), c.key.name.clone());
        let first = self.list("profile", "")?.into_iter().min_by_key(order).map(|c| c.key.name);
        let home = |profile: &str| -> Result<Option<String>, Error> {
            let key = Key::new("profile", "", profile);
            Ok(if let Some(id) = new.get(&key) { Some(id.clone()) } else if self.is_closed(&key)? { first.clone() } else { None })
        };
        let mut now = self.corrected(now)?;
        let (mut names, mut agreed) = (Vec::new(), Vec::new());
        let tx = self.db.unchecked_transaction()?;
        for (mut key, mut value) in chosen {
            let before = key.clone();
            if let Some(id) = new.get(&key) {
                key.name.clone_from(id);
            }
            if let Some(id) = home(&key.profile)? {
                key.profile = id;
            }
            if let Some(value) = value.as_mut().filter(|_| matches!(key.kind.as_str(), "space" | "item")) {
                if let Some(id) = value["profile"].as_str().map(&home).transpose()?.flatten() {
                    value["profile"] = json!(id);
                }
                let space = value["parent"].as_str().and_then(|p| p.strip_prefix("space:"));
                if let Some(id) = space.and_then(|s| new.get(&Key::new("space", "", s))) {
                    value["parent"] = json!(format!("space:{id}"));
                }
            }
            if self.can_write(&key)? {
                let version = self.version(key.clone(), now, |old| value.map_or_else(|| deleted(old), Change::Value))?;
                now = now.max(version.time) + 1;
                match put(&tx, &self.session, &version, true, true) {
                    Err(Error::TooLarge) => {
                        names.push(before); // it stays a lost edit
                        continue;
                    }
                    done => done?,
                }
                if version.deleted {
                    agreed.push((key.id(&self.session.master), version.time));
                }
            }
            if key != before {
                tx.execute("DELETE FROM lost WHERE id = ?", [before.id(&self.session.master).0])?; // it's back, under another name
            }
            names.push(key);
        }
        tx.commit()?;
        self.confirmed.extend(agreed);
        Ok(names)
    }

    fn change(&mut self, key: Key, now: i64, how: impl FnOnce(Option<&Contents>) -> Change) -> Result<(), Error> {
        if !self.choice.wants(&key) {
            return Ok(());
        }
        if self.is_closed(&key)? {
            // The browser hasn't learned yet that another device deleted this.
            let now = self.corrected(now)?;
            let new = self.version(key, now, how)?;
            let tx = self.db.savepoint()?;
            lose(&tx, &self.session, &new, now)?;
            return Ok(tx.commit()?);
        }
        let old = self.get(&key)?.filter(|c| !c.deleted);
        let now = self.corrected(now)?;
        let new = self.version(key, now, how)?;
        self.save_change(old, new, now)
    }

    fn save_change(&mut self, old: Option<Contents>, new: Contents, now: i64) -> Result<(), Error> {
        let around = old.map(|old| self.around(&old)).transpose()?.unwrap_or_default();
        let home = if new.deleted { self.home(&around)? } else { None };
        let in_itself = around.len() > 1 && around.last().is_some_and(|last| last.key == new.key);
        let id = new.key.id(&self.session.master);
        let due = self.may_wait(&id, &new, now)?;
        let tx = self.db.savepoint()?;
        // What the browser hasn't applied yet is still in the new version, next to this edit. If others had deleted this folder, what they had in it is in
        // it again. And if they had put folders into each other, they aren't any more.
        let arrived = tx.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id = ? AND (fresh OR gone))", [id.0], |r| r.get::<_, bool>(0))?;
        if !put_or_lose(&tx, &self.session, &new, now, true, !new.deleted && (arrived || in_itself))? {
            tx.commit()?;
            return Err(Error::TooLarge);
        }
        tx.execute("UPDATE items SET home = ? WHERE id = ?", params![home, id.0])?;
        hold(&tx, &id, due)?;
        Ok(tx.commit()?)
    }

    /// Until when this edit, which isn't stored yet, may wait for others, by the server's clock. `None`: it must go at once.
    ///
    /// Some sites change the same few cookies with every answer, and each new page changes the list of open tabs. So these go at once if this device
    /// hasn't sent them for a while, and then with [`Engine::next_part`], with the value they have by then. Removing one never waits, unless the others
    /// already have it as removed.
    fn may_wait(&self, id: &Bytes<16>, new: &Contents, now: i64) -> Result<Option<i64>, Error> {
        let row = |r: &rusqlite::Row| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<i64>>(1)?));
        let unsent = "SELECT waiting, due FROM items LEFT JOIN held USING(id) WHERE id = ?";
        let earlier = match self.db.prepare_cached(unsent)?.query_row([id.0], row).optional()? {
            Some((true, None)) => return Ok(None), // an urgent edit of it hasn't been sent yet
            Some((true, due)) => due,
            _ => None,
        };
        let due = if let Some(removes) = removes(new) {
            let row = |r: &rusqlite::Row| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?));
            let sent = self.db.prepare_cached("SELECT at, removed FROM cookies_sent WHERE id = ?")?.query_row([id.0], row).optional()?;
            sent.filter(|(at, removed)| now.abs_diff(*at) < self.patience as u64 && (*removed || !removes)).map(|_| self.next_part(now))
        } else {
            (self.unhurried && !new.deleted).then(|| self.next_part(now))
        };
        Ok(due.map(|due| earlier.map_or(due, |earlier| earlier.min(due))))
    }

    /// When the current part of this device's time ends. All that waits goes together then. Devices have different parts, so that they don't all come at once.
    fn next_part(&self, now: i64) -> i64 {
        let (length, id) = (self.patience.max(1), self.session.device.id.0);
        let start = i64::from(u32::from_le_bytes([id[0], id[1], id[2], id[3]]));
        now + length - (now - start).rem_euclid(length)
    }

    fn can_write(&self, key: &Key) -> Result<bool, Error> {
        Ok(self.choice.wants(key) && !self.is_closed(key)?)
    }

    /// Whose a space or item is, from [`Engine::around`]. Its key doesn't say that, only what it's in. `None`: that profile was deleted, so by now
    /// it's the first one's (8.1).
    fn home(&self, around: &[Contents]) -> Result<Option<String>, Error> {
        let Some(outermost) = around.last().filter(|c| matches!(c.key.kind.as_str(), "space" | "item")) else { return Ok(None) };
        let profile = field(outermost, "profile");
        Ok(if self.is_deleted_profile(&profile)? { None } else { Some(profile) })
    }

    /// This, what it's in, and so on. If others have put folders into each other, it ends with the first one that comes again.
    fn around(&self, c: &Contents) -> Result<Vec<Contents>, Error> {
        let (mut all, mut passed) = (vec![c.clone()], HashSet::new());
        while let Some(inner) = all.last().filter(|c| c.key.kind == "item" && passed.insert(c.key.name.clone())) {
            let parent = inner.parent.clone().unwrap_or_else(|| field(inner, "parent"));
            let Some((kind, name)) = parent.split_once(':') else { break };
            let Some(outer) = self.get(&Key::new(kind, "", name))? else { break };
            all.push(outer);
        }
        Ok(all)
    }

    /// Whether this can't change any more, because it's a deleted profile or space, or in a deleted profile (5.3).
    fn is_closed(&self, key: &Key) -> Result<bool, Error> {
        let gone = |key: &Key| Ok::<_, Error>(own(&self.db, &key.id(&self.session.master))?.is_some_and(|o| o.gone));
        Ok(stays_deleted(&key.kind) && gone(key)? || self.is_deleted_profile(&key.profile)?)
    }

    fn is_deleted_profile(&self, name: &str) -> Result<bool, Error> {
        Ok(!name.is_empty() && self.is_closed(&Key::new("profile", "", name))?)
    }

    fn deleted_profiles(&self) -> Result<HashSet<String>, Error> {
        Ok(self.select("kind = 'profile' AND gone", [])?.into_iter().map(|c| c.key.name).collect())
    }

    /// Makes one write to the disk out of many edits, which would each wait for it. After an error, none of them is stored. `edits` can only call what
    /// an edit by itself needs, and [`Engine::applied`].
    pub fn together<T>(&mut self, edits: impl FnOnce(&mut Engine) -> Result<T, Error>) -> Result<T, Error> {
        self.db.execute_batch("BEGIN")?;
        let done = edits(self).and_then(|result| {
            self.db.execute_batch("COMMIT")?;
            Ok(result)
        });
        self.finish(done)
    }

    /// For work that can take long. It first reads what it needs, and calls [`Engine::take_turn`] before it writes and then often. After an error, only
    /// what was done since the last turn began is certain not to be stored.
    pub fn in_turns<T>(&mut self, edits: impl FnOnce(&mut Engine) -> Result<T, Error>) -> Result<T, Error> {
        let done = edits(self).and_then(|result| {
            if !self.db.is_autocommit() {
                self.db.execute_batch("COMMIT")?;
            }
            Ok(result)
        });
        self.finish(done)
    }

    fn finish<T>(&mut self, done: Result<T, Error>) -> Result<T, Error> {
        if done.is_err() && !self.db.is_autocommit() {
            self.db.execute_batch("ROLLBACK")?;
        }
        if matches!(done, Err(Error::Unreadable)) {
            self.read_everything()?; // the rollback also undid the request from unseal
        }
        done
    }

    /// Only where the process could end without harm. If this turn was long, it stores everything up to here and lets others write.
    pub fn take_turn(&mut self) -> Result<(), Error> {
        if !self.db.is_autocommit() {
            if self.turn.elapsed() < TURN {
                return Ok(());
            }
            self.db.execute_batch("COMMIT")?;
            std::thread::sleep(BREAK);
        }
        // Now, not at the first write: if a cookie came in after something was read, SQLite would refuse that.
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        self.turn = Instant::now();
        Ok(())
    }

    /// Several edits and `also` in one transaction. They're sent in this order, so nobody sees a later one without the earlier ones.
    pub(crate) fn edit_together(
        &mut self,
        edits: Vec<(Key, Value)>,
        now: i64,
        also: impl FnOnce(&Connection) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let start = self.corrected(now)?;
        let mut now = start;
        let mut new = Vec::new();
        for (key, value) in edits {
            if !self.can_write(&key)? {
                continue;
            }
            let version = self.version(key, now, |_| Change::Value(value))?;
            now = now.max(version.time) + 1;
            let id = version.key.id(&self.session.master);
            new.push((self.may_wait(&id, &version, start)?, id, version));
        }
        let tx = self.db.savepoint()?;
        for (due, id, version) in &new {
            put(&tx, &self.session, version, true, false)?;
            hold(&tx, id, *due)?;
        }
        also(&tx)?;
        Ok(tx.commit()?)
    }

    /// A transaction of its own, or a part of the one that is open.
    pub(crate) fn savepoint(&mut self) -> Result<Savepoint<'_>, Error> {
        Ok(self.db.savepoint()?)
    }

    /// The next version of an item (5.2).
    fn version(&self, key: Key, now: i64, how: impl FnOnce(Option<&Contents>) -> Change) -> Result<Contents, Error> {
        let old = self.get(&key)?;
        let time = now.max(old.as_ref().map_or(1, |c| c.time + 1));
        Ok(self.at(key, time, old.as_ref(), how))
    }

    fn at(&self, key: Key, time: i64, old: Option<&Contents>, how: impl FnOnce(Option<&Contents>) -> Change) -> Contents {
        let mut new = match how(old) {
            Change::Value(v) => Contents { format: self.format, ..Contents::new(key, time, v) },
            Change::Deleted(parent) => Contents::deletion(key, time, parent),
        };
        new.rest = old.map(|c| c.rest.clone()).unwrap_or_default();
        new
    }

    /// This device's time by the server's clock.
    pub fn corrected(&self, now: i64) -> Result<i64, Error> {
        Ok(now + self.state::<i64>("clock")?.unwrap_or(0))
    }

    pub(crate) fn cookie_key(&self) -> crate::crypto::Secret {
        self.local.cookie_key()
    }

    pub(crate) fn fresh(&self, key: &Key) -> Result<bool, Error> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id = ? AND fresh)", [key.id(&self.session.master).0], |r| r.get(0))?)
    }

    /// The app can keep tables of its own next to the engine's, so that all of it is removed together. Their names start with `app_`.
    pub fn db(&self) -> &Connection {
        &self.db
    }

    /// For what an app remembers in those tables about names and values. Nobody can guess them from it, and it stays the same when the master key
    /// is replaced, unlike the ID of an item.
    pub fn digest(&self, parts: &[&str]) -> [u8; 16] {
        self.local.digest(parts)
    }

    /// Data that was here before this device synced (5.5). It never replaces what the account has. Needs a finished
    /// full read. Returns what the account calls each of them, in the same order, so that the browser can take over the IDs.
    /// Every value that ends by itself comes with its own time, which says how long it still lives.
    pub fn join(&mut self, own: Vec<(Key, Value, i64)>, now: i64) -> Result<Vec<Key>, Error> {
        let names = self.join_with(own, now, |_, _, _| Ok(()))?;
        Ok(names.into_iter().map(|(key, _)| key).collect())
    }

    /// The app can remember those names in the same transaction. With each comes the time of the record that has this value, which the next edit
    /// replaces, or 0 if the account has another value. `None`: a record can't hold it, so it's a lost edit.
    /// For each new card copy the app also needs the index of the card it came from, to attach its billing address.
    pub fn join_with(
        &mut self,
        own: Vec<(Key, Value, i64)>,
        now: i64,
        also: impl FnOnce(&Transaction, &[(Key, Option<i64>)], &[(usize, Key)]) -> Result<(), Error>,
    ) -> Result<Vec<(Key, Option<i64>)>, Error> {
        if self.must_read_everything(now)? {
            return Err(Error::Broken("finish syncing first"));
        }
        let account = self.select("kind IN (SELECT value FROM json_each(?))", [json!(join::KINDS).to_string()])?;
        let own = join::rename(own, &account, &self.session.master);
        let now = self.corrected(now)?;
        let (mut new, mut copies, mut lost, mut names, mut again) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (key, value, time) in own {
            let theirs = self.get(&key)?;
            let mut time = if days(&key.kind) == 0 { now.max(theirs.as_ref().map_or(1, |t| t.time + 1)) } else { time.max(1) };
            let mine = Contents::new(key.clone(), time, value);
            if !self.choice.wants(&key) {
                // It stays on this device.
            } else if self.is_closed(&key)? {
                lost.push(mine);
            } else {
                // Where the account has a version, that wins. Of a password or card this device's own is kept next to it.
                match theirs.as_ref() {
                    Some(theirs) if theirs.deleted => {
                        // A previous join can have saved this password before the browser stored the result.
                        let copy = if key.kind == "password" { self.matching_copy(&mine)? } else { None };
                        if copy.is_some() || key.kind == "search" && is_built_in(&key.name) {
                            time = theirs.time;
                            again.push(key.clone());
                            again.extend(copy);
                        } else {
                            new.push((names.len(), mine, true));
                        }
                    }
                    Some(theirs) if !differs(&mine, theirs) => time = theirs.time,
                    Some(_) if !copied(&key.kind) => {
                        time = 0;
                        lost.push(mine);
                    }
                    Some(_) => {
                        time = 0;
                        again.push(key.clone());
                        copies.push((names.len(), join::copy(mine, &self.session.master)));
                    }
                    None => new.push((names.len(), mine, false)),
                }
            }
            names.push((key, Some(time)));
        }
        let tx = self.db.transaction()?;
        for (i, c, replaces_deletion) in &new {
            let compared = days(&c.key.kind) != 0;
            let saved = *replaces_deletion && !compared
                && tx.execute(
                    "INSERT OR IGNORE INTO before_join SELECT id, time, waiting, fresh, sealed, home FROM items WHERE id = ? AND gone",
                    [c.key.id(&self.session.master).0],
                )? != 0;
            if !put_or_lose(&tx, &self.session, c, now, compared, false)? {
                if saved {
                    tx.execute("DELETE FROM before_join WHERE id = ?", [c.key.id(&self.session.master).0])?;
                }
                names[*i].1 = None;
            } else if !compared {
                tx.execute("UPDATE items SET time = 0 WHERE id = ?", [c.key.id(&self.session.master).0])?;
            }
        }
        let mut cards = Vec::new();
        for (i, c) in copies {
            let id = c.key.id(&self.session.master);
            if !has_copy(&tx, &self.session, &c, now)? && put_or_lose(&tx, &self.session, &c, now, false, true)? {
                tx.execute("UPDATE items SET time = -1 WHERE id = ?", [id.0])?;
                if c.key.kind == "card" {
                    cards.push((i, c.key));
                }
            }
        }
        for c in &lost {
            lose(&tx, &self.session, c, now)?;
        }
        for key in &again {
            tx.execute("UPDATE items SET fresh = 1 WHERE id = ?", [key.id(&self.session.master).0])?;
        }
        also(&tx, &names, &cards)?;
        tx.commit()?; // the next download compares them with what the account has by then
        Ok(names)
    }

    fn matching_copy(&self, mine: &Contents) -> Result<Option<Key>, Error> {
        let copy = join::copy(mine.clone(), &self.session.master);
        match self.get(&copy.key) {
            Ok(Some(saved)) if !differs(&copy, &saved) => Ok(Some(copy.key)),
            Ok(_) | Err(Error::Unreadable) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Takes back [`Engine::join`] for what hasn't been compared with the account yet. The app is about to offer it again.
    pub fn unjoin(&mut self, keys: &[Key]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        for key in keys {
            let id = key.id(&self.session.master);
            let restored = tx.execute(
                "UPDATE items SET (time, gone, waiting, fresh, sealed, home) = (b.time, 1, b.waiting, b.fresh, b.sealed, b.home)
                 FROM before_join b WHERE items.id = ? AND items.time = 0 AND b.id = items.id",
                [id.0],
            )?;
            if restored == 0 {
                tx.execute("DELETE FROM items WHERE id = ? AND time = 0", [id.0])?;
            } else if key.kind == "item" {
                tx.execute("INSERT OR REPLACE INTO tree_changes SELECT profile, '' FROM tree_readers", [])?;
            }
            // A copy has another name. What's joined together is of one kind and profile, so all of them go.
            tx.execute("DELETE FROM items WHERE kind = ? AND profile = ? AND time = -1", [&key.kind, &key.profile])?;
        }
        Ok(tx.commit()?)
    }

    // ---- What the browser asks ----

    /// `None` only says that there's no record of it. Something that was deleted has one.
    pub fn get(&self, key: &Key) -> Result<Option<Contents>, Error> {
        let id = key.id(&self.session.master);
        own(&self.db, &id)?.map(|o| self.unseal(&id, &key.kind, o.sealed)).transpose()
    }

    pub fn has(&self, key: &Key) -> Result<bool, Error> {
        Ok(own(&self.db, &key.id(&self.session.master))?.is_some())
    }

    /// All items of a kind in a profile, without deleted ones.
    pub fn list(&self, kind: &str, profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("kind = ?1 AND profile = ?2 AND NOT gone", params![kind, profile])
    }

    /// Deletions too, because folders need them (8.1).
    pub fn list_with_deletions(&self, kind: &str, profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("kind = ?1 AND profile = ?2", params![kind, profile])
    }

    /// What came from other devices and hasn't been applied in this profile yet. A profile that isn't loaded can wait.
    pub fn arrived(&self, kinds: &[&str], profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("fresh AND profile = ?1 AND kind IN (SELECT value FROM json_each(?2))", params![profile, json!(kinds).to_string()])
    }

    pub fn has_arrived_for(&self, kind: &str, profile: &str) -> Result<bool, Error> {
        Ok(self.db.prepare_cached("SELECT EXISTS(SELECT 1 FROM items WHERE fresh AND kind = ? AND profile = ?)")?.query_row([kind, profile], |r| r.get(0))?)
    }

    pub fn has_arrived(&self) -> Result<bool, Error> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE fresh)", [], |r| r.get(0))?)
    }

    /// The browser lost what it had of this kind, so everything counts as arrived again.
    pub fn arrive_again(&mut self, kind: &str, profile: &str) -> Result<(), Error> {
        if !self.is_deleted_profile(profile)? {
            self.db.execute("UPDATE items SET fresh = 1 WHERE profile = ? AND kind = ?", [profile, kind])?;
        }
        Ok(())
    }

    /// The browser shows something else than this record, for example because an edit was combined with one from another device.
    pub fn arrive_again_one(&mut self, key: &Key) -> Result<(), Error> {
        if !self.is_deleted_profile(&key.profile)? {
            self.db.execute("UPDATE items SET fresh = 1 WHERE id = ?", [key.id(&self.session.master).0])?;
        }
        Ok(())
    }

    /// The browser now shows these. One that changed again meanwhile stays in the list.
    pub fn applied(&mut self, done: &[Contents]) -> Result<(), Error> {
        let seen: Vec<_> = done.iter().map(|c| self.receipt(c)).collect();
        self.applied_with(&seen, |_| Ok(()))
    }

    // The account can win a tie after the browser took the previous value. A time alone can't confirm it.
    pub(crate) fn receipt(&self, c: &Contents) -> (Key, [u8; 16]) {
        (c.key.clone(), self.digest(&[&json!(c).to_string()]))
    }

    pub(crate) fn applied_with(&mut self, seen: &[(Key, [u8; 16])], also: impl FnOnce(&Connection) -> Result<(), Error>) -> Result<(), Error> {
        let mut same = Vec::new();
        for (key, digest) in seen {
            if self.get(key)?.is_some_and(|c| self.receipt(&c).1 == *digest) {
                same.push(key.id(&self.session.master));
            }
        }
        let tx = self.db.savepoint()?;
        for id in same {
            tx.execute("UPDATE items SET fresh = 0 WHERE id = ?", [id.0])?;
        }
        also(&tx)?;
        Ok(tx.commit()?)
    }

    /// What was only here and didn't make it into the account (5.4, 5.5), from the last 30 days: edits that lost before they were ever sent, that
    /// a record can't hold, or that were made in a profile another device had deleted, and what the account's version replaced when this device
    /// joined. Without those that the item has again by now.
    pub fn lost_edits(&self) -> Result<Vec<Contents>, Error> {
        let mut rows = self.db.prepare("SELECT id, sealed FROM lost ORDER BY at")?;
        let rows = rows.query_map([], |r| Ok((Bytes(r.get(0)?), r.get::<_, Vec<u8>>(1)?)))?;
        let mut lost = Vec::new();
        for row in rows {
            let (id, sealed) = row?;
            if let Some(edit) = open(&self.session, &id, "item", sealed)
                && self.get(&edit.key)?.is_none_or(|c| c.value != edit.value)
            {
                lost.push(edit);
            }
        }
        Ok(lost)
    }

    /// Has a newer app written the latest version of this?
    pub(crate) fn is_newer(&self, key: &Key) -> Result<bool, Error> {
        let id = key.id(&self.session.master);
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM newer WHERE id = ?)", [id.0], |r| r.get(0))?)
    }

    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    pub fn waiting(&self) -> Result<i64, Error> {
        Ok(self.waiting_mark()?.0)
    }

    /// Changes whenever there's something new to send.
    pub(crate) fn waiting_mark(&self) -> Result<(i64, Option<i64>), Error> {
        let new: i64 = self.db.query_row("SELECT count(*) FROM items INDEXED BY is_new WHERE time <= 0", [], |r| r.get(0))?;
        Ok(self.db.query_row("SELECT count(*), max(time) FROM items WHERE waiting", [], |r| Ok((new + r.get::<_, i64>(0)?, r.get(1)?)))?)
    }

    /// When something must be sent, by the server's clock. Zero is at once, and `None` never.
    pub(crate) fn next_due(&self) -> Result<Option<i64>, Error> {
        let new = "EXISTS(SELECT 1 FROM items INDEXED BY is_new WHERE time <= 0)";
        let urgent = format!("SELECT {new} OR EXISTS(SELECT 1 FROM items WHERE {TO_SEND} AND id NOT IN (SELECT id FROM held))");
        Ok(if self.db.prepare_cached(&urgent)?.query_row([], |r| r.get(0))? { Some(0) } else { self.held_until()? })
    }

    /// The same for what isn't urgent.
    pub(crate) fn held_until(&self) -> Result<Option<i64>, Error> {
        let due = format!("SELECT min(due) FROM held WHERE id IN (SELECT id FROM items WHERE {TO_SEND})");
        Ok(self.db.prepare_cached(&due)?.query_row([], |r| r.get(0))?)
    }

    /// How long that is from now, in milliseconds. A clock that was corrected must not hold anything back.
    pub(crate) fn until(&self, due: i64, now: i64) -> Result<i64, Error> {
        let wait = due - self.corrected(now)?;
        Ok(if (0..=2 * self.patience).contains(&wait) { wait } else { 0 })
    }

    pub(crate) fn is_due(&self, now: i64) -> Result<bool, Error> {
        Ok(match self.next_due()? {
            Some(due) => self.until(due, now)? == 0,
            None => false,
        })
    }

    /// Are there records that only a newer app can read?
    pub fn needs_update(&self) -> Result<bool, Error> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM newer)", [], |r| r.get(0))?)
    }

    /// Changes what this device syncs. What's no longer wanted is forgotten here and stays on the server.
    pub fn choose(&mut self, choice: Choice) -> Result<(), Error> {
        self.choice = choice;
        self.remember_choice()
    }

    /// The browser saves a new ID with each login. The device itself survives signing out.
    pub fn signed_in(&mut self, login: &str) -> Result<(), Error> {
        if self.state::<String>("login")?.as_deref() != Some(login) {
            self.read_everything()?;
            set(&self.db, "login", login)?;
        }
        Ok(())
    }

    /// Signed in again, or the app was updated.
    pub fn read_everything(&mut self) -> Result<(), Error> {
        set(&self.db, "read everything", true)
    }

    // ---- Syncing ----

    /// Works until there is nothing left to do.
    pub fn sync(&mut self, net: &dyn Transport, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        loop {
            match self.step(net, now)? {
                Progress::More => {}
                done => return Ok(done),
            }
        }
    }

    /// One round of the loop in 5.4. It sends everything that's waiting.
    pub fn step(&mut self, net: &dyn Transport, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        Ok(self.round(net, now, false, true)?.0)
    }

    /// The same for a device that decides itself when to send. `complete`: every upload so far has come over the socket, so it needn't look first. If
    /// that's wrong, the server says so and stores nothing. Without `all`, nothing is sent before something is due, and then all of it.
    ///
    /// Also returns whether the device now has every upload.
    pub(crate) fn round(&mut self, net: &dyn Transport, now: &dyn Fn() -> i64, complete: bool, all: bool) -> Result<(Progress, bool), Error> {
        self.tidy(now())?;
        let result = if self.must_read_everything(now())? {
            self.full_read(net, now).map(|progress| (progress, false))
        } else {
            match self.download_then_upload(net, now, complete, all) {
                Err(Error::Unreadable) => Ok((Progress::More, false)), // now it must read everything
                other => other.map(|progress| (progress, true)),
            }
        };
        match result {
            Err(Error::StoreChanged) => self.read_everything().map(|_| (Progress::More, false)),
            Err(Error::Behind) => Ok((Progress::More, false)),
            other => other,
        }
    }

    /// A message from the socket. `false` means there is more to fetch, so call [`Engine::sync`].
    pub fn received(&mut self, message: &[u8], now: i64) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Message {
            store: Bytes<16>,
            upload: Upload,
        }
        let Ok(m) = serde_json::from_slice::<Message>(message) else { return Ok(false) };
        let (store, position) = self.position()?;
        if self.must_read_everything(now)? || store != Some(m.store) || m.upload.n > position + 1 {
            return Ok(false);
        }
        if m.upload.n <= position {
            return Ok(true); // a download was faster
        }
        let n = m.upload.n;
        self.take_uploads(&[m.upload], n, now, true)?;
        Ok(!self.must_read_everything(now)?)
    }

    /// Until the next full read is done, this device may lack something that the account has.
    pub fn must_read_everything(&self, now: i64) -> Result<bool, Error> {
        let marked = self.state::<bool>("read everything")?.unwrap_or(true);
        Ok(marked || now.abs_diff(self.state("read at")?.unwrap_or(0)) > MONTH as u64)
    }

    fn position(&self) -> Result<(Option<Bytes<16>>, u64), Error> {
        Ok((self.state("store")?.map(Bytes), self.state::<i64>("position")?.unwrap_or(0) as u64))
    }

    fn page(&self, net: &dyn Transport, store: Option<Bytes<16>>, after: u64, now: &dyn Fn() -> i64) -> Result<Page, Error> {
        let page = page(net, &self.session, store, after)?;
        set(&self.db, "clock", page.now - now())?;
        Ok(page)
    }

    /// The whole store: its ID, key number, last upload, and the newest record of each ID.
    fn whole_store(&self, net: &dyn Transport, store: Option<Bytes<16>>, now: &dyn Fn() -> i64) -> Result<Whole, Error> {
        let mut page = self.page(net, store, 0, now)?;
        let mut whole = Whole { store: page.store, key: page.key, last: 0, records: HashMap::new() };
        loop {
            let end = page.uploads.last().map(|u| u.n);
            whole.records.extend(page.uploads.into_iter().flat_map(|u| u.records).map(|r| (r.id, r)));
            if !page.more {
                whole.last = page.last;
                return Ok(whole);
            }
            page = self.page(net, Some(whole.store), end.unwrap_or(0), now)?;
        }
    }

    fn full_read(&mut self, net: &dyn Transport, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        let whole = self.whole_store(net, None, now)?;
        if whole.key > self.session.master.number {
            return Err(Error::SignedOut); // the master key was replaced, and the password opens the new one
        }
        if whole.key < self.session.master.number {
            // An old backup came back (5.6). Put it under the current key, then read that.
            let old = self.session.old_key(whole.key).ok_or(Error::Broken("a backup's key is missing"))?.clone();
            let mut contents = self.everything(&whole, &old);
            if contents.is_empty() && !whole.records.is_empty() {
                // Nothing in the backup opens, and the server wouldn't take an empty store in its place.
                let had = self.rows("NOT waiting AND time > 0", [])?;
                contents = had.into_iter().filter_map(|(id, kind, sealed)| open(&self.session, &id, &kind, sealed)).collect();
                if contents.is_empty() {
                    return Err(Error::Later(None)); // until a device that has something comes by
                }
            }
            let new = self.write_store(net, &contents, &self.session.master, now)?;
            let switch = json!({"from": whole.store, "after": whole.last, "to": new.0, "last": new.1});
            call::<Value>(net, "POST", "/v1/stores/switch", Some(&self.session.credential()), Some(&switch))?;
            return Ok(Progress::More);
        }
        let now = now();
        let corrected = self.corrected(now)?;
        let tx = self.db.unchecked_transaction()?;
        drop_unreadable(&tx, &self.session)?;
        let mut taker = self.taker(corrected)?;
        tx.execute("DELETE FROM newer", [])?;
        for record in whole.records.values() {
            taker.take(&tx, record)?;
        }
        // Data that never synced and that the account doesn't have either (5.5).
        for id in ids(&tx, "time <= 0")? {
            if !whole.records.contains_key(&id) {
                taker.join(&tx, &id, None)?;
            }
        }
        taker.keep_copies(&tx)?;
        // What the server lacks was lost there, not deleted.
        for id in ids(&tx, "NOT waiting AND time > 0")? {
            if !whole.records.contains_key(&id) {
                tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [id.0])?;
            }
        }
        set(&tx, "store", &whole.store.0[..])?;
        set(&tx, "position", whole.last as i64)?;
        set(&tx, "read at", now)?;
        set(&tx, "read everything", false)?;
        tx.commit()?;
        Ok(Progress::More)
    }

    fn download_then_upload(&mut self, net: &dyn Transport, now: &dyn Fn() -> i64, complete: bool, all: bool) -> Result<Progress, Error> {
        let (store, mut position) = self.position()?;
        // Own data that never synced is compared with the account in a download.
        let mut look = !complete || self.db.query_row("SELECT EXISTS(SELECT 1 FROM items INDEXED BY is_new WHERE time <= 0)", [], |r| r.get(0))?;
        while look {
            let page = self.page(net, store, position, now)?;
            position = if page.more { page.uploads.last().map_or(position, |u| u.n) } else { page.last };
            self.take_uploads(&page.uploads, position, now(), !page.more)?;
            look = page.more;
        }
        if self.must_read_everything(now())? {
            return Ok(Progress::More);
        }
        if let Some(ask) = self.many_deletes()? {
            return Ok(Progress::AskAboutDeletes(ask));
        }
        let batch = self.next_batch(all, self.corrected(now())?)?;
        if batch.is_empty() {
            self.confirmed.clear();
            return Ok(Progress::Idle);
        }
        let records: Vec<&Record> = batch.iter().map(|s| &s.record).collect();
        let body = json!({"store": store, "key": self.session.master.number, "after": position, "records": records});
        #[derive(Deserialize)]
        struct Stored {
            n: u64,
        }
        let stored: Stored = call(net, "POST", "/v1/records", Some(&self.session.credential()), Some(&body))?;
        if stored.n != position + 1 {
            return Err(Error::Broken("an upload got a wrong number"));
        }
        let at = self.corrected(now())?;
        let tx = self.db.transaction()?;
        for Sending { time, removes, record } in &batch {
            // An item that was edited while it was being sent keeps waiting.
            tx.execute("UPDATE items SET waiting = 0 WHERE id = ? AND time = ?", params![record.id.0, time])?;
            tx.execute("DELETE FROM held WHERE id = ?", [record.id.0])?;
            if let Some(removed) = removes {
                tx.execute("INSERT OR REPLACE INTO cookies_sent VALUES (?, ?, ?)", params![record.id.0, at, removed])?;
            }
        }
        set(&tx, "position", stored.n as i64)?;
        tx.commit()?;
        // The server stored it right after the last upload that this device has. So there's nothing to fetch either.
        if self.next_due()?.is_some_and(|due| all || self.until(due, now()).is_ok_and(|wait| wait == 0)) {
            return Ok(Progress::More);
        }
        self.confirmed.clear();
        Ok(Progress::Idle)
    }

    /// `all`: nothing came after these when they were fetched.
    fn take_uploads(&mut self, uploads: &[Upload], position: u64, now: i64, all: bool) -> Result<(), Error> {
        // Own data that never synced is compared with the whole account (5.5). That's what's here already and the last version of what comes now.
        let compare = all && !self.state::<bool>("read everything")?.unwrap_or(true);
        let mut taker = self.taker(self.corrected(now)?)?;
        let tx = self.db.transaction()?;
        let records = || uploads.iter().flat_map(|u| &u.records);
        let last: HashMap<Bytes<16>, usize> = records().enumerate().map(|(i, r)| (r.id, i)).collect();
        for (i, record) in records().enumerate() {
            if own(&tx, &record.id)?.is_some_and(|m| m.time <= 0) && !taker.open(record).is_some_and(|c| taker.is_newer(&c)) {
                if !compare {
                    set(&tx, "read everything", true)?;
                }
                if !compare || last[&record.id] != i {
                    continue;
                }
            }
            taker.take(&tx, record)?;
        }
        if compare {
            for id in ids(&tx, "time <= 0 AND id NOT IN (SELECT id FROM newer)")? {
                taker.join(&tx, &id, None)?;
            }
            taker.keep_copies(&tx)?;
        }
        set(&tx, "position", position as i64)?;
        Ok(tx.commit()?)
    }

    /// `all`: also what could still wait.
    fn next_batch(&self, all: bool, now: i64) -> Result<Vec<Sending>, Error> {
        let (mut batch, mut size) = (Vec::new(), 0);
        // The same as in `until`. Nothing waits for a deleted profile or space, because it can be in there.
        let closes = format!("SELECT EXISTS(SELECT 1 FROM items WHERE {TO_SEND} AND gone AND kind IN ('space', 'profile'))");
        let all = all || self.db.query_row(&closes, [], |r| r.get(0))?;
        let waits = format!("{} AND id IN (SELECT id FROM held WHERE due > {now} AND due <= {})", !all, now.saturating_add(2 * self.patience));
        // A site can change several cookies when someone signs in. The others must never get only some of them.
        let mut sites = HashSet::new();
        if !all {
            let mut rows = self.db.prepare(&format!(
                "SELECT id, kind, sealed FROM items WHERE {TO_SEND} AND NOT ({waits}) AND kind IN (SELECT value FROM json_each(?))",
            ))?;
            let mut rows = rows.query([json!(cookies::KINDS).to_string()])?;
            while let Some(r) = rows.next()? {
                let key = self.unseal(&Bytes(r.get(0)?), &r.get::<_, String>(1)?, r.get(2)?)?.key;
                sites.insert((key.profile.clone(), key.part(0).to_string()));
            }
        }
        // Deleted spaces and profiles come after what was in them, and there must always be a profile (5.3).
        for part in [
            "NOT (gone AND kind IN ('space', 'profile'))",
            "gone AND kind = 'space'",
            "gone AND kind = 'profile' AND EXISTS(SELECT 1 FROM items WHERE kind = 'profile' AND NOT gone)",
        ] {
            let mut rows = self.db.prepare(&format!(
                "SELECT id, kind, time, sealed, {waits} FROM items WHERE {TO_SEND} AND {part} ORDER BY time, id",
            ))?;
            let mut rows = rows.query([])?;
            while let Some(r) = rows.next()? {
                let (id, kind, sealed): (_, String, Vec<u8>) = (Bytes(r.get(0)?), r.get(1)?, r.get(3)?);
                let contents = self.unseal(&id, &kind, sealed.clone())?; // what can't be read here can't be read anywhere
                if r.get(4)? && !(kind == "cookie" && sites.contains(&(contents.key.profile.clone(), contents.key.part(0).to_string()))) {
                    continue;
                }
                size += sealed.len() + 100;
                if size > UPLOAD && !batch.is_empty() {
                    return Ok(batch);
                }
                batch.push(Sending { time: r.get(2)?, removes: removes(&contents), record: Record { id, days: days(&kind), sealed: Blob(sealed) } });
            }
        }
        Ok(batch)
    }

    /// What nobody has agreed to yet, if it's many of something. What went with a deleted profile doesn't count.
    fn many_deletes(&self) -> Result<Option<Question>, Error> {
        let with_profile = json!(self.deleted_profiles()?).to_string();
        let mut rows = self.db.prepare(&format!(
            "SELECT id, time, kind FROM items WHERE gone AND {TO_SEND} AND ifnull(home, profile) NOT IN (SELECT value FROM json_each(?))",
        ))?;
        let mut rows = rows.query([&with_profile])?;
        let mut kinds: BTreeMap<String, i64> = BTreeMap::new();
        let mut deletions = Vec::new();
        while let Some(r) = rows.next()? {
            let (deletion, kind) = ((Bytes(r.get(0)?), r.get(1)?), r.get::<_, String>(2)?);
            if days(&kind) == 0 && !self.confirmed.contains(&deletion) {
                *kinds.entry(kind).or_default() += 1;
                deletions.push(deletion);
            }
        }
        let mut counts = Vec::new();
        for (kind, deleting) in kinds {
            let left = self.db.query_row("SELECT count(*) FROM items WHERE kind = ? AND NOT gone", [&kind], |r| r.get(0))?;
            counts.push(Deletes { kind, deleting, left });
        }
        Ok(counts.iter().any(many).then_some(Question { counts, deletions }))
    }

    /// The person said yes to this question. Anything deleted after it was asked needs another one.
    pub fn confirm_deletes(&mut self, question: Question) {
        self.confirmed.extend(question.deletions);
    }

    /// The person said no to this question. The next full read brings everything back from the account, for a profile also what went with it. What was
    /// sent since or deleted again after the question stays deleted, and so does what the account never had.
    pub fn undo_deletes(&mut self, question: Question) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        for (id, time) in question.deletions {
            let row = |r: &rusqlite::Row| r.get::<_, Vec<u8>>(0);
            let undo = "DELETE FROM items WHERE id = ? AND time = ? AND gone AND waiting RETURNING sealed";
            let Some(sealed) = tx.query_row(undo, params![id.0, time], row).optional()? else { continue };
            if let Some(profile) = open(&self.session, &id, "profile", sealed).filter(|c| c.key.kind == "profile") {
                tx.execute("DELETE FROM items WHERE (profile = ?1 OR home = ?1) AND gone AND waiting", [profile.key.name])?;
            }
        }
        set(&tx, "read everything", true)?;
        Ok(tx.commit()?)
    }

    fn tidy(&mut self, now: i64) -> Result<(), Error> {
        let corrected = self.corrected(now)?;
        let tx = self.db.transaction()?;
        let kinds: Vec<String> = tx.prepare("SELECT DISTINCT kind FROM items")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for kind in kinds.iter().filter(|k| days(k) != 0) {
            tx.execute("DELETE FROM items WHERE kind = ? AND time <= ?", params![kind, corrected - days(kind) as i64 * DAY])?;
        }
        tx.execute("DELETE FROM lost WHERE at < ?", [corrected - MONTH])?;
        tx.execute("DELETE FROM held WHERE id NOT IN (SELECT id FROM items WHERE waiting)", [])?;
        tx.execute("DELETE FROM cookies_sent WHERE abs(at - ?) >= ?", [corrected, self.patience])?;
        Ok(tx.commit()?)
    }

    // ---- Replacing the store (5.6) ----

    /// Everything under a new master key. `switch` gets the new session and the call that switches over. Returns the
    /// new session, which the host must save before it opens the engine again.
    pub fn replace_master_key(
        &mut self,
        net: &dyn Transport,
        now: &dyn Fn() -> i64,
        new_locks: impl FnOnce(&Session) -> Value,
    ) -> Result<Session, Error> {
        if self.sync(net, now)? != Progress::Idle {
            return Err(Error::Broken("finish syncing first"));
        }
        let whole = self.whole_store(net, None, now)?;
        let contents = self.everything(&whole, &self.session.master);
        let next = self.session.with_new_master();
        let new = self.write_store(net, &contents, &next.master, now)?;
        let mut switch = new_locks(&next);
        let parts = json!({"from": whole.store, "after": whole.last, "to": new.0, "last": new.1, "old_keys": next.sealed_old_keys()});
        switch.as_object_mut().expect("locks are an object").extend(parts.as_object().cloned().unwrap_or_default());
        call::<Value>(net, "POST", "/v1/stores/switch", Some(&self.session.credential()), Some(&switch))?;
        self.session = next.clone();
        self.use_current_key()?;
        Ok(next)
    }

    /// Every record of a store that opens, also of kinds and formats this device doesn't know. Nothing of its own: the full read after the switch
    /// finds what the store lacks, and sends it like any other change.
    fn everything(&self, whole: &Whole, key: &Master) -> Vec<Contents> {
        let mut all: Vec<Contents> = whole.records.values().filter_map(|r| Contents::open(r, &self.session.account.0, key).ok()).collect();
        all.sort_by(|a, b| a.key.cmp(&b.key));
        all
    }

    /// Writes a new store next to the old one and reads it back. Nothing uses it until the switch.
    fn write_store(&self, net: &dyn Transport, contents: &[Contents], key: &Master, now: &dyn Fn() -> i64) -> Result<(Bytes<16>, u64), Error> {
        #[derive(Deserialize)]
        struct New {
            store: Bytes<16>,
        }
        let credential = self.session.credential();
        let new: New = call(net, "POST", "/v1/stores", Some(&credential), Some(&json!({"key": key.number})))?;
        let (mut last, mut batch, mut size) = (0, Vec::new(), 0);
        let mut send = |batch: &mut Vec<Record>| -> Result<(), Error> {
            let body = json!({"store": new.store, "key": key.number, "after": last, "records": batch});
            call::<Value>(net, "POST", "/v1/records", Some(&credential), Some(&body))?;
            last += 1;
            batch.clear();
            Ok(())
        };
        for c in contents {
            let record = c.seal(&self.session.account.0, key);
            size += record.sealed.0.len() + 100;
            if size > UPLOAD && !batch.is_empty() {
                send(&mut batch)?;
                size = record.sealed.0.len() + 100;
            }
            batch.push(record);
        }
        if !batch.is_empty() {
            send(&mut batch)?;
        }
        let back = self.whole_store(net, Some(new.store), now)?;
        let same = |c: &Contents| {
            let record = back.records.get(&c.key.id(key));
            record.and_then(|r| Contents::open(r, &self.session.account.0, key).ok()).as_ref() == Some(c)
        };
        if back.records.len() != contents.len() || !contents.iter().all(same) {
            return Err(Error::Broken("the new store doesn't match"));
        }
        Ok((new.store, last))
    }

    /// Seals the local copy under the current master key, if it's still under an earlier one.
    fn use_current_key(&mut self) -> Result<(), Error> {
        let number: u32 = self.state("key")?.unwrap_or(1);
        if number == self.session.master.number {
            return Ok(());
        }
        let old = self.session.old_key(number).ok_or(Error::Broken("the key of this device's data is missing"))?.clone();
        let account = self.session.account.0;
        let tx = self.db.transaction()?;
        for table in ["items", "before_join", "lost"] {
            let kind = if table == "items" { "kind" } else { "''" };
            let mut rows = tx.prepare(&format!("SELECT id, sealed, {kind} FROM {table}"))?;
            let rows: Vec<([u8; 16], Vec<u8>, String)> = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            for (id, sealed, kind) in rows {
                let record = Record { id: Bytes(id), days: days(&kind), sealed: Blob(sealed.clone()) };
                let Some(new) = Contents::open(&record, &account, &old).ok().map(|c| c.seal(&account, &self.session.master)) else {
                    continue; // the full read drops it
                };
                tx.execute(&format!("UPDATE {table} SET id = ?, sealed = ? WHERE id = ? AND sealed = ?"), params![new.id.0, new.sealed.0, id, sealed])?;
            }
        }
        let local: Option<Vec<u8>> = tx.prepare_cached("SELECT value FROM state WHERE name = ?")?.query_row([LOCAL_KEY], |r| r.get(0)).optional()?;
        if let Some(local) = local.and_then(|sealed| Local::open(&account, &old, &sealed).ok()) {
            set(&tx, LOCAL_KEY, local.seal(&account, &self.session.master))?;
        }
        set(&tx, "key", self.session.master.number)?;
        set(&tx, "read everything", true)?;
        Ok(tx.commit()?)
    }

    /// If it's damaged, this device gets a new one. It then knows none of its digests any more, like a device that has just signed in.
    fn open_local_key(&mut self) -> Result<(), Error> {
        let (account, master) = (&self.session.account.0, &self.session.master);
        match self.state::<Vec<u8>>(LOCAL_KEY)?.and_then(|sealed| Local::open(account, master, &sealed).ok()) {
            Some(local) => self.local = local,
            None => set(&self.db, LOCAL_KEY, self.local.seal(account, master))?,
        }
        Ok(())
    }

    // ---- Small helpers ----

    fn taker(&self, now: i64) -> Result<Taker, Error> {
        let deleted_profiles = self.deleted_profiles()?;
        Ok(Taker { session: self.session.clone(), choice: self.choice.clone(), format: self.format, now, deleted_profiles, copies: Vec::new() })
    }

    fn remember_choice(&mut self) -> Result<(), Error> {
        let new = json!([self.choice.kinds, self.choice.without_sites]).to_string();
        let old: Option<String> = self.state("choice")?;
        if old.as_ref() == Some(&new) {
            return Ok(());
        }
        // Which site a record belongs to is only inside it. One that can't be read is never sent anyway.
        let of_sites = "(profile IN (SELECT key FROM json_each(?1)) OR EXISTS (SELECT 1 FROM json_each(?1) WHERE key = '*')) AND kind IN (SELECT value FROM json_each(?2))";
        let rows = self.rows(of_sites, [json!(self.choice.without_sites).to_string(), json!(cookies::KINDS).to_string()])?;
        let mut unwanted = Vec::new();
        for (id, kind, sealed) in rows {
            if open(&self.session, &id, &kind, sealed).is_some_and(|c| !self.choice.wants(&c.key)) {
                unwanted.push(id);
            }
        }
        let key = self.cookie_key();
        let tx = self.db.transaction()?;
        cookies::Journal::discard_excluded(&tx, &key, &self.choice)?;
        for id in unwanted {
            tx.execute("DELETE FROM items WHERE id = ?", [id.0])?;
        }
        let mut rows = tx.prepare("SELECT profile, site FROM sites UNION SELECT profile, site FROM cookie_observations")?;
        let sites: Vec<Key> = rows.query_map([], |r| Ok(Key { kind: "sign-in".into(), profile: r.get(0)?, name: r.get(1)? }))?.collect::<Result<_, _>>()?;
        drop(rows);
        for site in sites.iter().filter(|s| !self.choice.wants(s)) {
            // Someone else can be signed in there by the time it's shared again. Then it joins like a new one.
            tx.execute("DELETE FROM cookie_observations WHERE profile = ? AND site = ?", [&site.profile, &site.name])?;
            tx.execute("DELETE FROM sites WHERE profile = ? AND site = ?", [&site.profile, &site.name])?;
        }
        let mut rows = tx.prepare("SELECT DISTINCT kind, profile FROM items")?;
        let have: Vec<Key> = rows.query_map([], |r| Ok(Key { kind: r.get(0)?, profile: r.get(1)?, name: String::new() }))?.collect::<Result<_, _>>()?;
        drop(rows);
        for key in have.iter().filter(|k| !self.choice.wants(k)) {
            tx.execute("DELETE FROM items WHERE kind = ? AND profile = ?", [&key.kind, &key.profile])?;
        }
        set(&tx, "choice", new)?;
        set(&tx, "read everything", true)?;
        Ok(tx.commit()?)
    }

    pub(crate) fn select(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<Contents>, Error> {
        self.rows(filter, params)?.into_iter().map(|(id, kind, sealed)| self.unseal(&id, &kind, sealed)).collect()
    }

    fn rows(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<(Bytes<16>, String, Vec<u8>)>, Error> {
        let mut rows = self.db.prepare_cached(&format!("SELECT id, kind, sealed FROM items WHERE {filter} ORDER BY time, id"))?;
        Ok(rows.query_map(params, |r| Ok((Bytes(r.get(0)?), r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?)
    }

    /// What can't be read isn't missing, or it would look as if someone had deleted it. So whoever asks gets an error, and the next full read
    /// takes it from the account.
    fn unseal(&self, id: &Bytes<16>, kind: &str, sealed: Vec<u8>) -> Result<Contents, Error> {
        if let Some(contents) = open(&self.session, id, kind, sealed) {
            return Ok(contents);
        }
        set(&self.db, "read everything", true)?;
        Err(Error::Unreadable)
    }

    fn state<T: rusqlite::types::FromSql>(&self, name: &str) -> Result<Option<T>, Error> {
        Ok(self.db.prepare_cached("SELECT value FROM state WHERE name = ?")?.query_row([name], |r| r.get(0)).optional()?)
    }
}

/// In the table `state`.
const LOCAL_KEY: &str = "local key";

/// What the tables look like. Give it a new number with every change to them, also to those that a host adds to this database. Only a new table that
/// other versions can ignore, and that may start empty, needs none.
const LAYOUT: i64 = 5;

/// A database of another version of the app, older or newer, becomes that of a device that has just signed in. The account has what it had, and the
/// browser offers its own data again (5.5). Once people use this, an update also has to bring along what wasn't sent yet.
fn start_over_if_unknown(db: &mut Connection, session: &Session) -> Result<(), Error> {
    let tx = db.transaction()?;
    let names = "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
    let tables: Vec<String> = tx.prepare(names)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let layout: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if layout != LAYOUT && !tables.is_empty() {
        let account: Option<Vec<u8>> = tx.query_row("SELECT value FROM state WHERE name = 'account'", [], |r| r.get(0)).optional().unwrap_or(None);
        if account.is_some_and(|a| a != session.account.0) {
            return Err(OTHER_ACCOUNT);
        }
        for table in tables {
            tx.execute_batch(&format!("DROP TABLE \"{table}\""))?;
        }
    }
    tx.execute_batch(&format!("PRAGMA user_version = {LAYOUT}"))?;
    Ok(tx.commit()?)
}

enum Change {
    Value(Value),
    Deleted(Option<String>),
}

struct Whole {
    store: Bytes<16>,
    key: u32,
    last: u64,
    records: HashMap<Bytes<16>, Record>,
}

/// Merges one arriving record (5.3).
struct Taker {
    session: Session,
    choice: Choice,
    format: u32,
    now: i64,
    deleted_profiles: HashSet<String>,
    /// For [`Taker::keep_copies`].
    copies: Vec<Contents>,
}

impl Taker {
    fn is_newer(&self, theirs: &Contents) -> bool {
        theirs.format > self.format && self.choice.wants(&theirs.key)
    }

    fn take(&mut self, tx: &Transaction, record: &Record) -> Result<(), Error> {
        let theirs = self.open(record);
        if theirs.as_ref().is_some_and(|theirs| self.is_newer(theirs)) {
            tx.execute("INSERT OR IGNORE INTO newer VALUES (?)", [record.id.0])?;
            return Ok(());
        }
        tx.execute("DELETE FROM newer WHERE id = ?", [record.id.0])?;
        if own(tx, &record.id)?.is_some_and(|m| m.time <= 0) {
            self.join(tx, &record.id, theirs.as_ref())?;
        }
        let Some(theirs) = theirs else {
            tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [record.id.0])?;
            return Ok(());
        };
        if !self.choice.wants(&theirs.key) {
            return Ok(());
        }
        let mine = own(tx, &record.id)?;
        match &mine {
            Some(m) if wins(&theirs.key.kind, (m.gone, m.time), &theirs) => {
                tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [record.id.0])?;
                return Ok(());
            }
            _ if theirs.ended(self.now) => return Ok(()),
            Some(m) if m.sealed == record.sealed.0 => {
                tx.execute("UPDATE items SET waiting = 0 WHERE id = ?", [record.id.0])?;
                return Ok(());
            }
            Some(m) if m.waiting => {
                if let Some(mine) = open(&self.session, &record.id, &theirs.key.kind, m.sealed.clone()) {
                    lose(tx, &self.session, &mine, self.now)?;
                }
            }
            _ => {}
        }
        if self.deleted_profiles.contains(&theirs.key.profile) {
            return put(tx, &self.session, &gone_with_profile(&theirs), !theirs.deleted, false);
        }
        if theirs.deleted && theirs.key.kind == "profile" {
            let mut unsent = tx.prepare("SELECT id, kind, sealed FROM items WHERE profile = ? AND NOT gone AND (waiting OR time <= 0)")?;
            let unsent = unsent.query_map([&theirs.key.name], |r| Ok((Bytes(r.get(0)?), r.get::<_, String>(1)?, r.get(2)?)))?;
            for (id, kind, sealed) in unsent.collect::<Result<Vec<_>, _>>()? {
                if let Some(mine) = open(&self.session, &id, &kind, sealed) {
                    lose(tx, &self.session, &mine, self.now)?;
                }
            }
            self.deleted_profiles.insert(theirs.key.name.clone());
        }
        if record.days != days(&theirs.key.kind) {
            return put(tx, &self.session, &theirs, false, true); // the local copy is always sealed the usual way
        }
        put_sealed(tx, &self.session, &theirs, record, false, true)
    }

    /// Own data that never synced, next to what the account has (5.5).
    fn join(&mut self, tx: &Transaction, id: &Bytes<16>, theirs: Option<&Contents>) -> Result<(), Error> {
        // Only kinds that are kept for ever join like this.
        let Some(row) = own(tx, id)? else { return Ok(()) };
        let is_copy = row.time < 0;
        let Some(mine) = open(&self.session, id, "item", row.sealed) else {
            tx.execute("DELETE FROM items WHERE id = ?", [id.0])?; // only the browser has it now, and offers it again
            return Ok(());
        };
        if is_copy && theirs.is_some_and(|t| differs(&mine, t)) {
            return lose(tx, &self.session, &mine, self.now); // what someone has done with it since then stays
        }
        if stays_deleted(&mine.key.kind) && theirs.is_some_and(|t| t.deleted) {
            return Ok(()); // deleted after this device joined it
        }
        // It's an edit from when it was joined. What the person changed since then is later. Their deletion can be dated in the future, by a device
        // whose clock is wrong.
        let time = mine.time.max(theirs.map_or(1, |t| t.time + 1));
        // Joining already sealed this exact record. With nothing to merge, only its send status changes.
        // Rewriting it would also tell every bookmark reader that the entire tree had changed.
        if theirs.is_none() && time == mine.time {
            tx.prepare_cached("UPDATE items SET time = ?, waiting = 1 WHERE id = ?")?.execute(params![time, id.0])?;
            return Ok(());
        }
        match theirs.and_then(|t| t.value.as_ref()) {
            None => {
                let fresh = tx.query_row("SELECT fresh FROM items WHERE id = ?", [id.0], |r| r.get(0))?; // the browser may have lost it since
                // What others had in a folder that they deleted, and that is back now, is in it again.
                put(tx, &self.session, &Contents { time, ..mine }, true, fresh || theirs.is_some())
            }
            Some(_) if !theirs.is_some_and(|t| differs(&mine, t)) => Ok(()),
            Some(_) if copied(&mine.key.kind) => {
                self.copies.push(Contents { time, ..join::copy(mine, &self.session.master) });
                Ok(())
            }
            Some(_) => lose(tx, &self.session, &mine, self.now),
        }
    }

    /// Needs all that the account has. If the browser stopped before it stored what came out of joining, it joins again, and the copy is here
    /// already. What someone has done with it since then stays.
    fn keep_copies(&mut self, tx: &Transaction) -> Result<(), Error> {
        for mine in std::mem::take(&mut self.copies) {
            if !has_copy(tx, &self.session, &mine, self.now)? {
                put_or_lose(tx, &self.session, &mine, self.now, true, true)?;
            }
        }
        Ok(())
    }

    fn open(&self, record: &Record) -> Option<Contents> {
        if record.sealed.0.len() > MAX_SEALED {
            return None;
        }
        Contents::open(record, &self.session.account.0, &self.session.master).ok()
    }
}

/// Whether joining makes a second one of it, instead of keeping the device's own as a lost edit (5.5).
fn copied(kind: &str) -> bool {
    matches!(kind, "password" | "card")
}

/// Whether the account has this copy already. If someone changed or deleted it since then, the device's own becomes a lost edit.
fn has_copy(tx: &Transaction, session: &Session, mine: &Contents, now: i64) -> Result<bool, Error> {
    let id = mine.key.id(&session.master);
    let Some(there) = own(tx, &id)? else { return Ok(false) };
    if open(session, &id, &mine.key.kind, there.sealed).is_none_or(|there| differs(mine, &there)) {
        lose(tx, session, mine, now)?;
    }
    Ok(true)
}

fn differs(mine: &Contents, theirs: &Contents) -> bool {
    let shown = |c: &Contents| c.value.as_ref().map(|v| join::shown(&c.key.kind, v));
    shown(mine) != shown(theirs)
}

/// Keeps what would be lost otherwise (5.4), the latest of each item. Never what ends by itself, like what can't come back from the account either.
fn lose(tx: &Connection, session: &Session, c: &Contents, now: i64) -> Result<(), Error> {
    if c.deleted || !lasts(&c.key.kind) {
        return Ok(());
    }
    let record = c.seal(&session.account.0, &session.master);
    tx.execute("INSERT OR REPLACE INTO lost VALUES (?, ?, ?)", params![record.id.0, record.sealed.0, now])?;
    Ok(())
}

/// Whether this device's version of an item wins against one from the account (5.3).
fn wins(kind: &str, (gone, time): (bool, i64), theirs: &Contents) -> bool {
    if stays_deleted(kind) && gone != theirs.deleted { gone } else { time > theirs.time }
}

/// What becomes of a record in a deleted profile (5.3). The same on every device, so that only one has to send it.
fn gone_with_profile(c: &Contents) -> Contents {
    if c.deleted { c.clone() } else { Contents { rest: c.rest.clone(), ..Contents::deletion(c.key.clone(), c.time + 1, None) } }
}

/// One part of a download (7.3).
pub(crate) fn page(net: &dyn Transport, session: &Session, store: Option<Bytes<16>>, after: u64) -> Result<Page, Error> {
    let store = store.map(|s| format!("&store={}", s.text())).unwrap_or_default();
    let path = format!("/v1/records?after={after}{store}");
    let page: Page = call(net, "GET", &path, Some(&session.credential()), None)?;
    let ordered = page.uploads.iter().map(|u| u.n).is_sorted_by(|a, b| a < b);
    let inside = page.uploads.iter().all(|u| u.n > after && u.n <= page.last);
    if !ordered || !inside || (page.more && page.uploads.is_empty()) {
        return Err(Error::Broken("uploads are out of order"));
    }
    Ok(page)
}

/// For what a website or the browser can change all the time: whether this removes it.
fn removes(c: &Contents) -> Option<bool> {
    match c.key.kind.as_str() {
        "cookie" => Some(cookies::removes(c)),
        "tabs" => Some(c.deleted),
        _ => None,
    }
}

fn field(c: &Contents, name: &str) -> String {
    c.value.as_ref().and_then(|v| v[name].as_str()).unwrap_or("").into()
}

/// Whether to ask before deleting this many: it's more than what's left, and either nothing is left or it's not a small clean-up. Asking about
/// every one of those would teach people to click it away. But nobody has many profiles and spaces, and those never come back.
fn many(d: &Deletes) -> bool {
    let from = match d.kind.as_str() {
        "item" | "password" | "passkey" | "card" | "address" if d.left > 0 => 5,
        "item" | "password" | "passkey" | "card" | "address" | "space" | "profile" => 2,
        _ => return false,
    };
    d.deleting >= from && d.deleting > d.left
}

/// A deletion says where the item was.
fn deleted(old: Option<&Contents>) -> Change {
    let parent = |c: &Contents| c.value.as_ref()?.get("parent")?.as_str().map(String::from).or_else(|| c.parent.clone());
    Change::Deleted(old.and_then(parent))
}

fn own(db: &Connection, id: &Bytes<16>) -> Result<Option<Own>, Error> {
    let row = |r: &rusqlite::Row| Ok(Own { time: r.get(0)?, gone: r.get(1)?, waiting: r.get(2)?, sealed: r.get(3)? });
    Ok(db.prepare_cached("SELECT time, gone, waiting, sealed FROM items WHERE id = ?")?.query_row([id.0], row).optional()?)
}

/// Notes until when an edit that was just stored may wait. See [`Engine::may_wait`].
fn hold(tx: &Connection, id: &Bytes<16>, due: Option<i64>) -> Result<(), Error> {
    match due {
        Some(due) => tx.prepare_cached("INSERT OR REPLACE INTO held VALUES (?, ?)")?.execute(params![id.0, due])?,
        None => tx.prepare_cached("DELETE FROM held WHERE id = ?")?.execute([id.0])?,
    };
    Ok(())
}

/// What a record can't hold becomes a lost edit, so that it holds nothing else up. Returns whether it could.
fn put_or_lose(tx: &Connection, session: &Session, c: &Contents, now: i64, waiting: bool, fresh: bool) -> Result<bool, Error> {
    match put(tx, session, c, waiting, fresh) {
        Err(Error::TooLarge) => lose(tx, session, c, now).map(|()| false),
        done => done.map(|()| true),
    }
}

/// Every change to an item, from here or elsewhere, ends up in `put_sealed`.
fn put(tx: &Connection, session: &Session, c: &Contents, waiting: bool, fresh: bool) -> Result<(), Error> {
    let record = c.seal(&session.account.0, &session.master);
    if record.sealed.0.len() > MAX_SEALED {
        return Err(Error::TooLarge);
    }
    put_sealed(tx, session, c, &record, waiting, fresh)
}

fn put_sealed(tx: &Connection, session: &Session, c: &Contents, record: &Record, waiting: bool, fresh: bool) -> Result<(), Error> {
    // A link edited in place has no children. Adding or moving one can change how a tie with a sibling is shown (8.1).
    if matches!(c.key.kind.as_str(), "item" | "space" | "profile") {
        let link = c.key.kind == "item" && field(c, "type") == "link"
            && own(tx, &record.id)?.and_then(|row| open(session, &record.id, "item", row.sealed))
                .is_some_and(|old| ["type", "parent", "profile", "order"].iter().all(|f| field(&old, f) == field(c, f)));
        let name = if link { c.key.name.as_str() } else { "" };
        tx.execute("INSERT OR REPLACE INTO tree_changes SELECT profile, ? FROM tree_readers", [name])?;
    }
    if c.deleted && c.key.kind == "profile" {
        empty(tx, session, &c.key.name)?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO items(id, kind, profile, time, gone, waiting, fresh, sealed) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![record.id.0, c.key.kind, c.key.profile, c.time, c.deleted, waiting, fresh, record.sealed.0],
    )?;
    Ok(())
}

/// A deleted profile takes along what's in it (5.3). Nobody shows that any more.
fn empty(tx: &Connection, session: &Session, profile: &str) -> Result<(), Error> {
    tx.execute("DELETE FROM items WHERE profile = ? AND time <= 0", [profile])?; // the account may not even have it
    tx.execute("UPDATE items SET fresh = 0 WHERE profile = ? AND fresh", [profile])?;
    let mut rows = tx.prepare("SELECT id, kind, sealed FROM items WHERE profile = ? AND NOT gone")?;
    let rows: Vec<([u8; 16], String, Vec<u8>)> = rows.query_map([profile], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    for (id, kind, sealed) in rows {
        if let Some(c) = open(session, &Bytes(id), &kind, sealed) {
            put(tx, session, &gone_with_profile(&c), true, false)?;
        }
    }
    cookies::Journal::forget_profile(tx, profile)
}

/// Opens this device's own copy.
fn open(session: &Session, id: &Bytes<16>, kind: &str, sealed: Vec<u8>) -> Option<Contents> {
    let record = Record { id: *id, days: days(kind), sealed: Blob(sealed) };
    Contents::open(&record, &session.account.0, &session.master).ok()
}

/// Only in the same transaction as a full read, which brings back what the account has. The browser still has the rest, and offers it again.
fn drop_unreadable(tx: &Transaction, session: &Session) -> Result<(), Error> {
    let mut rows = tx.prepare("SELECT id, kind, sealed FROM items")?;
    let mut rows = rows.query([])?;
    let mut unreadable = Vec::new();
    while let Some(r) = rows.next()? {
        let id = Bytes(r.get(0)?);
        if open(session, &id, &r.get::<_, String>(1)?, r.get(2)?).is_none() {
            unreadable.push(id);
        }
    }
    for id in unreadable {
        tx.execute("DELETE FROM items WHERE id = ?", [id.0])?;
    }
    Ok(())
}

fn ids(tx: &Transaction, filter: &str) -> Result<Vec<Bytes<16>>, Error> {
    let mut rows = tx.prepare(&format!("SELECT id FROM items WHERE {filter}"))?;
    Ok(rows.query_map([], |r| Ok(Bytes(r.get(0)?)))?.collect::<Result<_, _>>()?)
}

const OTHER_ACCOUNT: Error = Error::Broken("this data belongs to another account");

fn set(db: &Connection, name: &str, value: impl rusqlite::ToSql) -> Result<(), Error> {
    db.execute("INSERT OR REPLACE INTO state VALUES (?, ?)", params![name, value])?;
    Ok(())
}

fn overlay(old: Option<Value>, new: Value, extension: bool) -> Value {
    match (old, new) {
        (old, Value::Object(new)) => {
            let mut old = if let Some(Value::Object(old)) = old { old } else { Default::default() };
            for (name, value) in new {
                if value.is_null() && !(extension && name == "data") { old.remove(&name) } else { old.insert(name, value) };
            }
            Value::Object(old)
        }
        (_, new) => new,
    }
}
