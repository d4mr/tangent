//! Section 5: syncing.
//!
//! Everything the device must remember is in one SQLite database, and each change to it is one
//! transaction. So the process can end at any moment, and [`Engine::open`] continues from there.
//! Contents stay sealed on disk with the same key as on the server.

use std::collections::{BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account::Session;
use crate::crypto::Master;
use crate::join;
use crate::record::{Contents, FORMAT, Key, MAX_SEALED, days};
use crate::wire::{Blob, Bytes, Error, Page, Record, Transport, Upload, call};

const DAY: i64 = 86_400_000;
const MONTH: i64 = 30 * DAY;
/// Sealed bytes in one upload. As base64 with its JSON this stays below the server's 1 MiB.
const UPLOAD: usize = 700 * 1024;
/// Asking about every small clean-up would teach people to click it away.
const MANY: i64 = 20;

#[derive(Debug, PartialEq)]
pub enum Progress {
    /// Nothing left to send or fetch.
    Idle,
    /// Something was done. Call again.
    More,
    /// Sending would delete more than half of these. Ask the person, then pass `deletes_confirmed`.
    AskAboutDeletes { kind: String, deleting: i64, left: i64 },
}

/// What this device wants. Everything else stays untouched on the server. Profiles, spaces and items always arrive,
/// because one can move into a profile that's left out or out of it. The browser doesn't show those of such a profile.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Choice {
    pub kinds: BTreeSet<String>,
    pub without_profiles: BTreeSet<String>,
}

impl Choice {
    fn wants(&self, key: &Key) -> bool {
        self.kinds.contains(&key.kind) && !self.without_profiles.contains(&key.profile)
    }
}

pub struct Engine {
    db: Connection,
    session: Session,
    choice: Choice,
    /// The newest record format this app reads, and the one it writes.
    pub format: u32,
    /// Whether this is the newest app there is. Then a record with a higher format is just unreadable.
    pub up_to_date: bool,
}

struct Own {
    time: i64,
    waiting: bool,
    sealed: Vec<u8>,
}

impl Engine {
    /// Fails with `Broken` if the database belongs to a different account. Ask before mixing the two.
    pub fn open(db: Connection, session: Session, choice: Choice) -> Result<Engine, Error> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS items(
               id BLOB PRIMARY KEY, kind TEXT NOT NULL, profile TEXT NOT NULL,
               time INTEGER NOT NULL,      -- 0: was here before this device ever synced
               gone INTEGER NOT NULL,      -- a deletion
               waiting INTEGER NOT NULL,   -- must be sent
               fresh INTEGER NOT NULL,     -- the browser hasn't applied it yet
               sealed BLOB NOT NULL) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS by_kind ON items(kind, profile, gone, waiting);
             CREATE INDEX IF NOT EXISTS by_time ON items(kind, time);
             CREATE INDEX IF NOT EXISTS is_waiting ON items(time, id) WHERE waiting;
             CREATE INDEX IF NOT EXISTS is_fresh ON items(profile, kind) WHERE fresh;
             CREATE TABLE IF NOT EXISTS newer(id BLOB PRIMARY KEY) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS lost(id BLOB NOT NULL, sealed BLOB NOT NULL, at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS state(name TEXT PRIMARY KEY, value) WITHOUT ROWID;",
        )?;
        let mut engine = Engine { db, session, choice, format: FORMAT, up_to_date: false };
        let account: Option<Vec<u8>> = engine.state("account")?;
        match account {
            Some(a) if a != engine.session.account.0 => return Err(Error::Broken("this data belongs to another account")),
            Some(_) => engine.use_current_key()?,
            None => {
                let tx = engine.db.transaction()?;
                set(&tx, "account", &engine.session.account.0[..])?;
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
        self.change(key, now, |old| Change::Value(overlay(old.and_then(|c| c.value.clone()), value)))
    }

    /// The same, but fields that aren't mentioned are gone. For values whose fields have no meaning here, like those of extensions.
    pub fn replace(&mut self, key: Key, value: Value, now: i64) -> Result<(), Error> {
        self.change(key, now, |_| Change::Value(value))
    }

    pub fn delete(&mut self, key: Key, now: i64) -> Result<(), Error> {
        self.change(key, now, |old| {
            let parent = |c: &Contents| c.value.as_ref()?.get("parent")?.as_str().map(String::from).or_else(|| c.parent.clone());
            Change::Deleted(old.and_then(parent))
        })
    }

    fn change(&mut self, key: Key, now: i64, how: impl FnOnce(Option<&Contents>) -> Change) -> Result<(), Error> {
        let new = self.version(key, self.corrected(now)?, how)?;
        let tx = self.db.transaction()?;
        put(&tx, &self.session, &new, true, false)?;
        Ok(tx.commit()?)
    }

    /// Several edits and `also` in one transaction. They're sent in this order, so nobody sees a later one without the earlier ones.
    pub(crate) fn edit_together(
        &mut self,
        edits: Vec<(Key, Value)>,
        now: i64,
        also: impl FnOnce(&Transaction) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut now = self.corrected(now)?;
        let mut new = Vec::new();
        for (key, value) in edits {
            let version = self.version(key, now, |_| Change::Value(value))?;
            now = now.max(version.time) + 1;
            new.push(version);
        }
        let tx = self.db.transaction()?;
        for version in &new {
            put(&tx, &self.session, version, true, false)?;
        }
        also(&tx)?;
        Ok(tx.commit()?)
    }

    /// The next version of an item (5.2).
    fn version(&self, key: Key, now: i64, how: impl FnOnce(Option<&Contents>) -> Change) -> Result<Contents, Error> {
        let old = self.get(&key)?;
        let time = now.max(old.as_ref().map_or(1, |c| c.time + 1));
        let mut new = match how(old.as_ref()) {
            Change::Value(v) => Contents::new(key, time, v),
            Change::Deleted(parent) => Contents::deletion(key, time, parent),
        };
        new.rest = old.map(|c| c.rest).unwrap_or_default();
        Ok(new)
    }

    /// This device's time by the server's clock.
    pub(crate) fn corrected(&self, now: i64) -> Result<i64, Error> {
        Ok(now + self.state::<i64>("clock")?.unwrap_or(0))
    }

    /// The app can keep tables of its own next to the engine's, so that all of it is removed together. Their names start with `app_`.
    pub fn db(&self) -> &Connection {
        &self.db
    }

    pub(crate) fn db_mut(&mut self) -> &mut Connection {
        &mut self.db
    }

    /// Data that was here before this device synced (5.5). It never replaces what the account has. Needs a finished
    /// full read. Returns what the account calls each of them, in the same order, so that the browser can take over the IDs.
    /// Every value that ends by itself comes with its own time, which says how long it still lives.
    pub fn join(&mut self, own: Vec<(Key, Value, i64)>, now: i64) -> Result<Vec<Key>, Error> {
        self.join_with(own, now, |_, _| Ok(()))
    }

    /// The app can remember those names in the same transaction.
    pub fn join_with(
        &mut self,
        own: Vec<(Key, Value, i64)>,
        now: i64,
        also: impl FnOnce(&Transaction, &[Key]) -> Result<(), Error>,
    ) -> Result<Vec<Key>, Error> {
        if self.must_read_everything(now)? {
            return Err(Error::Broken("finish syncing first"));
        }
        let account = self.select("NOT gone", [])?;
        let own = join::rename(own, &account);
        let mut new = Vec::new();
        for (key, value, time) in &own {
            if self.get(key)?.is_none_or(|c| c.deleted || days(&key.kind) == 0) {
                let time = if days(&key.kind) == 0 { 0 } else { (*time).max(1) };
                new.push(Contents::new(key.clone(), time, value.clone()));
            }
        }
        let tx = self.db.transaction()?;
        for c in &new {
            put(&tx, &self.session, c, c.time != 0, false)?;
        }
        // The next full read compares them with the account.
        set(&tx, "read everything", true)?;
        let names: Vec<Key> = own.into_iter().map(|(key, ..)| key).collect();
        also(&tx, &names)?;
        tx.commit()?;
        Ok(names)
    }

    /// Takes back [`Engine::join`] for what hasn't been compared with the account yet. The app is about to offer it again.
    pub fn unjoin(&mut self, keys: &[Key]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        for key in keys {
            tx.execute("DELETE FROM items WHERE id = ? AND time = 0", [key.id(&self.session.master).0])?;
        }
        Ok(tx.commit()?)
    }

    // ---- What the browser asks ----

    pub fn get(&self, key: &Key) -> Result<Option<Contents>, Error> {
        let id = key.id(&self.session.master);
        Ok(own(&self.db, &id)?.and_then(|o| self.unseal(&id, key.kind.as_str(), o.sealed)))
    }

    /// All items of a kind in a profile, without deleted ones.
    pub fn list(&self, kind: &str, profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("kind = ?1 AND profile = ?2 AND NOT gone", params![kind, profile])
    }

    /// Everything in a profile, of any kind.
    pub fn list_profile(&self, profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("profile = ?1 AND NOT gone", params![profile])
    }

    /// Deletions too, because folders need them (8.1).
    pub fn list_with_deletions(&self, kind: &str, profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("kind = ?1 AND profile = ?2", params![kind, profile])
    }

    /// What came from other devices and hasn't been applied in this profile yet. A profile that isn't loaded can wait.
    pub fn arrived(&self, kinds: &[&str], profile: &str) -> Result<Vec<Contents>, Error> {
        self.select("fresh AND profile = ?1 AND kind IN (SELECT value FROM json_each(?2))", params![profile, json!(kinds).to_string()])
    }

    pub fn has_arrived(&self) -> Result<bool, Error> {
        Ok(self.db.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE fresh)", [], |r| r.get(0))?)
    }

    /// The browser lost what it had of this kind, or of all kinds, so everything counts as arrived again.
    pub fn arrive_again(&mut self, kind: Option<&str>, profile: &str) -> Result<(), Error> {
        self.db.execute("UPDATE items SET fresh = 1 WHERE profile = ?1 AND (?2 IS NULL OR kind = ?2)", params![profile, kind])?;
        Ok(())
    }

    /// The browser shows something else than this record, for example because an edit was combined with one from another device.
    pub fn arrive_again_one(&mut self, key: &Key) -> Result<(), Error> {
        self.db.execute("UPDATE items SET fresh = 1 WHERE id = ?", [key.id(&self.session.master).0])?;
        Ok(())
    }

    /// This profile is gone, so nobody will show what still arrives in it.
    pub fn applied_all(&mut self, profile: &str) -> Result<(), Error> {
        self.db.execute("UPDATE items SET fresh = 0 WHERE fresh AND profile = ?", [profile])?;
        Ok(())
    }

    /// The browser now shows these. One that changed again meanwhile stays in the list.
    pub fn applied(&mut self, done: &[Contents]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        for c in done {
            tx.execute("UPDATE items SET fresh = 0 WHERE id = ? AND time = ?", params![c.key.id(&self.session.master).0, c.time])?;
        }
        Ok(tx.commit()?)
    }

    /// Edits made here that lost against a later one before they were ever sent (5.4), from the last 30 days.
    pub fn lost_edits(&self) -> Result<Vec<Contents>, Error> {
        let mut rows = self.db.prepare("SELECT id, sealed FROM lost ORDER BY at")?;
        let rows = rows.query_map([], |r| Ok((Bytes(r.get(0)?), r.get::<_, Vec<u8>>(1)?)))?;
        rows.filter_map(|r| r.map(|(id, sealed)| self.unseal_any(&id, sealed)).transpose()).map(|r| r.map_err(Error::from)).collect()
    }

    pub fn waiting(&self) -> Result<i64, Error> {
        Ok(self.db.query_row("SELECT count(*) FROM items WHERE waiting", [], |r| r.get(0))?)
    }

    /// Changes whenever there's something new to send.
    pub(crate) fn waiting_mark(&self) -> Result<(i64, Option<i64>), Error> {
        Ok(self.db.query_row("SELECT count(*), max(time) FROM items WHERE waiting", [], |r| Ok((r.get(0)?, r.get(1)?)))?)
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

    /// Signed in again, or the app was updated.
    pub fn read_everything(&mut self) -> Result<(), Error> {
        set(&self.db, "read everything", true)
    }

    // ---- Syncing ----

    /// Works until there is nothing left to do.
    pub fn sync(&mut self, net: &dyn Transport, deletes_confirmed: bool, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        loop {
            match self.step(net, deletes_confirmed, now)? {
                Progress::More => {}
                done => return Ok(done),
            }
        }
    }

    /// One round of the loop in 5.4.
    pub fn step(&mut self, net: &dyn Transport, deletes_confirmed: bool, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        self.tidy(now())?;
        let result = if self.must_read_everything(now())? {
            self.full_read(net, now)
        } else {
            self.download_then_upload(net, deletes_confirmed, now)
        };
        match result {
            Err(Error::StoreChanged) => self.read_everything().map(|_| Progress::More),
            Err(Error::Behind) => Ok(Progress::More),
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
        if self.must_read_everything(now)? || store != Some(m.store) || m.upload.n != position + 1 {
            return Ok(false);
        }
        let n = m.upload.n;
        self.take_uploads(&[m.upload], n, now)?;
        Ok(self.waiting()? == 0 && !self.must_read_everything(now)?)
    }

    pub(crate) fn must_read_everything(&self, now: i64) -> Result<bool, Error> {
        let marked = self.state::<bool>("read everything")?.unwrap_or(true);
        Ok(marked || now.abs_diff(self.state("read at")?.unwrap_or(0)) > MONTH as u64)
    }

    fn position(&self) -> Result<(Option<Bytes<16>>, u64), Error> {
        Ok((self.state("store")?.map(Bytes), self.state::<i64>("position")?.unwrap_or(0) as u64))
    }

    fn page(&self, net: &dyn Transport, store: Option<Bytes<16>>, after: u64, now: &dyn Fn() -> i64) -> Result<Page, Error> {
        let store = store.map(|s| format!("&store={}", s.text())).unwrap_or_default();
        let path = format!("/v1/records?after={after}{store}");
        let page: Page = call(net, "GET", &path, Some(&self.session.credential()), None)?;
        let ordered = page.uploads.iter().map(|u| u.n).is_sorted_by(|a, b| a < b);
        let inside = page.uploads.iter().all(|u| u.n > after && u.n <= page.last);
        if !ordered || !inside || (page.more && page.uploads.is_empty()) {
            return Err(Error::Broken("uploads are out of order"));
        }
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
            let contents = self.everything(&whole, &old)?;
            let new = self.write_store(net, &contents, &self.session.master, now)?;
            let switch = json!({"from": whole.store, "after": whole.last, "to": new.0, "last": new.1});
            call::<Value>(net, "POST", "/v1/stores/switch", Some(&self.session.credential()), Some(&switch))?;
            return Ok(Progress::More);
        }
        let now = now();
        let corrected = self.corrected(now)?;
        let taker = self.taker(corrected);
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM newer", [])?;
        for record in whole.records.values() {
            taker.take(&tx, record)?;
        }
        // Data that never synced and that the account doesn't have either (5.5).
        for id in ids(&tx, "time = 0")? {
            if !whole.records.contains_key(&id) {
                taker.join(&tx, &id, None)?;
            }
        }
        // What the server lacks was lost there, not deleted.
        for id in ids(&tx, "NOT waiting AND time != 0")? {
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

    fn download_then_upload(&mut self, net: &dyn Transport, deletes_confirmed: bool, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        let (store, mut position) = self.position()?;
        loop {
            let page = self.page(net, store, position, now)?;
            position = if page.more { page.uploads.last().map_or(position, |u| u.n) } else { page.last };
            self.take_uploads(&page.uploads, position, now())?;
            if !page.more {
                break;
            }
        }
        if self.must_read_everything(now())? {
            return Ok(Progress::More);
        }
        if !deletes_confirmed && let Some(ask) = self.many_deletes()? {
            return Ok(ask);
        }
        let batch = self.next_batch()?;
        if batch.is_empty() {
            return Ok(Progress::Idle);
        }
        let records: Vec<&Record> = batch.iter().map(|(_, r)| r).collect();
        let body = json!({"store": store, "key": self.session.master.number, "after": position, "records": records});
        #[derive(Deserialize)]
        struct Stored {
            n: u64,
        }
        let stored: Stored = call(net, "POST", "/v1/records", Some(&self.session.credential()), Some(&body))?;
        if stored.n != position + 1 {
            return Err(Error::Broken("an upload got a wrong number"));
        }
        let tx = self.db.transaction()?;
        for (time, record) in &batch {
            // An item that was edited while it was being sent keeps waiting.
            tx.execute("UPDATE items SET waiting = 0 WHERE id = ? AND time = ?", params![record.id.0, time])?;
        }
        set(&tx, "position", stored.n as i64)?;
        tx.commit()?;
        Ok(Progress::More)
    }

    fn take_uploads(&mut self, uploads: &[Upload], position: u64, now: i64) -> Result<(), Error> {
        let taker = self.taker(self.corrected(now)?);
        let tx = self.db.transaction()?;
        for record in uploads.iter().flat_map(|u| &u.records) {
            if taker.reads(record) && own(&tx, &record.id)?.is_some_and(|m| m.time == 0) {
                // Own data that never synced can only be compared with the whole account (5.5).
                set(&tx, "read everything", true)?;
                continue;
            }
            taker.take(&tx, record)?;
        }
        set(&tx, "position", position as i64)?;
        Ok(tx.commit()?)
    }

    fn next_batch(&self) -> Result<Vec<(i64, Record)>, Error> {
        let mut rows = self.db.prepare(
            "SELECT id, kind, time, sealed FROM items WHERE waiting AND id NOT IN (SELECT id FROM newer) ORDER BY time, id",
        )?;
        let mut rows = rows.query([])?;
        let (mut batch, mut size) = (Vec::new(), 0);
        while let Some(r) = rows.next()? {
            let (kind, sealed): (String, Vec<u8>) = (r.get(1)?, r.get(3)?);
            size += sealed.len() + 100;
            if size > UPLOAD && !batch.is_empty() {
                break;
            }
            batch.push((r.get(2)?, Record { id: Bytes(r.get(0)?), days: days(&kind), format: self.format, sealed: Blob(sealed) }));
        }
        Ok(batch)
    }

    fn many_deletes(&self) -> Result<Option<Progress>, Error> {
        let found = self.db.query_row(
            "SELECT kind, sum(gone AND waiting) AS deleting, sum(NOT gone) AS left FROM items
             WHERE kind IN ('item', 'password', 'space', 'profile') GROUP BY kind HAVING deleting >= ? AND deleting > left",
            [MANY],
            |r| Ok(Progress::AskAboutDeletes { kind: r.get(0)?, deleting: r.get(1)?, left: r.get(2)? }),
        );
        Ok(found.optional()?)
    }

    fn tidy(&mut self, now: i64) -> Result<(), Error> {
        let corrected = self.corrected(now)?;
        let tx = self.db.transaction()?;
        let kinds: Vec<String> = tx.prepare("SELECT DISTINCT kind FROM items")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        for kind in kinds.iter().filter(|k| days(k) != 0) {
            tx.execute("DELETE FROM items WHERE kind = ? AND time <= ?", params![kind, corrected - days(kind) as i64 * DAY])?;
        }
        tx.execute("DELETE FROM lost WHERE at < ?", [corrected - MONTH])?;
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
        if self.sync(net, false, now)? != Progress::Idle {
            return Err(Error::Broken("finish syncing first"));
        }
        let whole = self.whole_store(net, None, now)?;
        let contents = self.everything(&whole, &self.session.master)?;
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

    /// Every record of a store that opens, even of kinds this device doesn't know, with this device's later edits.
    fn everything(&self, whole: &Whole, key: &Master) -> Result<Vec<Contents>, Error> {
        if !self.up_to_date && whole.records.values().any(|r| r.format > self.format) {
            return Err(Error::Broken("update the app first"));
        }
        let mut all: HashMap<Key, Contents> = HashMap::new();
        let theirs = whole.records.values().filter(|r| r.format <= self.format);
        for c in theirs.filter_map(|r| Contents::open(r, &self.session.account.0, key).ok()) {
            all.insert(c.key.clone(), c);
        }
        for c in self.select("time != 0", [])? {
            if all.get(&c.key).is_none_or(|theirs| c.time > theirs.time) {
                all.insert(c.key.clone(), c);
            }
        }
        let mut all: Vec<Contents> = all.into_values().collect();
        all.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(all)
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
            let record = Record { format: self.format, ..c.seal(&self.session.account.0, key) };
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
        for table in ["items", "lost"] {
            let kind = if table == "items" { "kind" } else { "''" };
            let mut rows = tx.prepare(&format!("SELECT id, sealed, {kind} FROM {table}"))?;
            let rows: Vec<([u8; 16], Vec<u8>, String)> = rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            for (id, sealed, kind) in rows {
                let opened = [days(&kind), 0, 90, 400].into_iter().find_map(|days| {
                    let record = Record { id: Bytes(id), days, format: FORMAT, sealed: Blob(sealed.clone()) };
                    Contents::open(&record, &account, &old).ok()
                });
                let new = opened.ok_or(Error::Broken("this device's own data doesn't open"))?.seal(&account, &self.session.master);
                tx.execute(&format!("UPDATE {table} SET id = ?, sealed = ? WHERE id = ? AND sealed = ?"), params![new.id.0, new.sealed.0, id, sealed])?;
            }
        }
        set(&tx, "key", self.session.master.number)?;
        set(&tx, "read everything", true)?;
        Ok(tx.commit()?)
    }

    // ---- Small helpers ----

    fn taker(&self, now: i64) -> Taker {
        let blind_to_newer = self.up_to_date;
        Taker { session: self.session.clone(), choice: self.choice.clone(), format: self.format, blind_to_newer, now }
    }

    fn remember_choice(&mut self) -> Result<(), Error> {
        let new = json!([self.choice.kinds, self.choice.without_profiles]).to_string();
        let old: Option<String> = self.state("choice")?;
        if old.as_ref() == Some(&new) {
            return Ok(());
        }
        let tx = self.db.transaction()?;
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

    fn select(&self, filter: &str, params: impl rusqlite::Params) -> Result<Vec<Contents>, Error> {
        let mut rows = self.db.prepare(&format!("SELECT id, kind, sealed FROM items WHERE {filter} ORDER BY time, id"))?;
        let rows = rows.query_map(params, |r| Ok((Bytes(r.get(0)?), r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)))?;
        rows.filter_map(|r| r.map(|(id, kind, sealed)| self.unseal(&id, &kind, sealed)).transpose()).map(|r| r.map_err(Error::from)).collect()
    }

    fn unseal(&self, id: &Bytes<16>, kind: &str, sealed: Vec<u8>) -> Option<Contents> {
        let record = Record { id: *id, days: days(kind), format: FORMAT, sealed: Blob(sealed) };
        Contents::open(&record, &self.session.account.0, &self.session.master).ok()
    }

    fn unseal_any(&self, id: &Bytes<16>, sealed: Vec<u8>) -> Option<Contents> {
        ["item", "visit", "cookie"].into_iter().find_map(|kind| self.unseal(id, kind, sealed.clone()))
    }

    fn state<T: rusqlite::types::FromSql>(&self, name: &str) -> Result<Option<T>, Error> {
        Ok(self.db.query_row("SELECT value FROM state WHERE name = ?", [name], |r| r.get(0)).optional()?)
    }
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
    blind_to_newer: bool,
    now: i64,
}

impl Taker {
    fn reads(&self, record: &Record) -> bool {
        record.format <= self.format || self.blind_to_newer
    }

    fn take(&self, tx: &Transaction, record: &Record) -> Result<(), Error> {
        if !self.reads(record) {
            tx.execute("INSERT OR IGNORE INTO newer VALUES (?)", [record.id.0])?;
            return Ok(());
        }
        tx.execute("DELETE FROM newer WHERE id = ?", [record.id.0])?;
        let theirs = self.open(record);
        if own(tx, &record.id)?.is_some_and(|m| m.time == 0) {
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
            Some(m) if m.time > theirs.time => {
                tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [record.id.0])?;
                return Ok(());
            }
            _ if theirs.ended(self.now) => return Ok(()),
            Some(m) if m.sealed == record.sealed.0 => {
                tx.execute("UPDATE items SET waiting = 0 WHERE id = ?", [record.id.0])?;
                return Ok(());
            }
            Some(m) if m.waiting => {
                tx.execute("INSERT INTO lost VALUES (?, ?, ?)", params![record.id.0, m.sealed, self.now])?;
            }
            _ => {}
        }
        if record.days != days(&theirs.key.kind) {
            return put(tx, &self.session, &theirs, false, true); // the local copy is always sealed the usual way
        }
        put_sealed(tx, &theirs, record, false, true)
    }

    /// Own data that never synced, next to what the account has (5.5).
    fn join(&self, tx: &Transaction, id: &Bytes<16>, theirs: Option<&Contents>) -> Result<(), Error> {
        let Some(mine) = own(tx, id)?.and_then(|o| self.open_own(id, o.sealed)) else { return Ok(()) };
        // Their deletion can be dated in the future, by a device whose clock is wrong.
        let time = self.now.max(theirs.map_or(1, |t| t.time + 1));
        match theirs.and_then(|t| t.value.as_ref()) {
            None => {
                let fresh = tx.query_row("SELECT fresh FROM items WHERE id = ?", [id.0], |r| r.get(0))?; // the browser may have lost it since
                put(tx, &self.session, &Contents { time, ..mine }, true, fresh)
            }
            Some(value) if Some(value) == mine.value.as_ref() => Ok(()),
            Some(_) if matches!(mine.key.kind.as_str(), "password" | "card") => {
                put(tx, &self.session, &Contents { time, ..join::copy(mine) }, true, true)
            }
            Some(_) => Ok(()),
        }
    }

    fn open(&self, record: &Record) -> Option<Contents> {
        if record.format > self.format || record.sealed.0.len() > MAX_SEALED {
            return None;
        }
        Contents::open(record, &self.session.account.0, &self.session.master).ok()
    }

    fn open_own(&self, id: &Bytes<16>, sealed: Vec<u8>) -> Option<Contents> {
        self.open(&Record { id: *id, days: 0, format: FORMAT, sealed: Blob(sealed) })
    }
}

fn own(db: &Connection, id: &Bytes<16>) -> Result<Option<Own>, Error> {
    let row = |r: &rusqlite::Row| Ok(Own { time: r.get(0)?, waiting: r.get(1)?, sealed: r.get(2)? });
    Ok(db.query_row("SELECT time, waiting, sealed FROM items WHERE id = ?", [id.0], row).optional()?)
}

fn put(tx: &Transaction, session: &Session, c: &Contents, waiting: bool, fresh: bool) -> Result<(), Error> {
    let record = c.seal(&session.account.0, &session.master);
    if record.sealed.0.len() > MAX_SEALED {
        return Err(Error::Local("an item is too large to sync".into()));
    }
    put_sealed(tx, c, &record, waiting, fresh)
}

fn put_sealed(tx: &Transaction, c: &Contents, record: &Record, waiting: bool, fresh: bool) -> Result<(), Error> {
    tx.execute(
        "INSERT OR REPLACE INTO items(id, kind, profile, time, gone, waiting, fresh, sealed) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        params![record.id.0, c.key.kind, c.key.profile, c.time, c.deleted, waiting, fresh, record.sealed.0],
    )?;
    Ok(())
}

fn ids(tx: &Transaction, filter: &str) -> Result<Vec<Bytes<16>>, Error> {
    let mut rows = tx.prepare(&format!("SELECT id FROM items WHERE {filter}"))?;
    Ok(rows.query_map([], |r| Ok(Bytes(r.get(0)?)))?.collect::<Result<_, _>>()?)
}

fn set(db: &Connection, name: &str, value: impl rusqlite::ToSql) -> Result<(), Error> {
    db.execute("INSERT OR REPLACE INTO state VALUES (?, ?)", params![name, value])?;
    Ok(())
}

fn overlay(old: Option<Value>, new: Value) -> Value {
    match (old, new) {
        (old, Value::Object(new)) => {
            let mut old = if let Some(Value::Object(old)) = old { old } else { Default::default() };
            for (name, value) in new {
                if value.is_null() { old.remove(&name) } else { old.insert(name, value) };
            }
            Value::Object(old)
        }
        (_, new) => new,
    }
}
