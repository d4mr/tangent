//! The engine can be waiting for the network when a cookie changes. The
//! listener must not wait for that thread or depend on its in-memory queue.
//! It can only append sealed events, never edit an account record.
use super::*;
use crate::crypto::{Secret, open, seal};
use rusqlite::{Connection, OpenFlags};
use std::collections::btree_map::Entry as MapEntry;
use std::sync::mpsc::{Sender, channel};

/// Events that a replay commits at once, and sites that a complete read does.
/// The disk is told to write its cache for each commit, so one per event kept
/// it busy. The listener waits for its next append meanwhile, so it isn't all
/// of them after a long gap.
pub(super) const TOGETHER: usize = 256;

type Job = Box<dyn FnOnce(Result<&Writer, Error>) + Send>;

#[derive(Clone)]
pub(crate) struct Queue(Sender<Option<(String, Job)>>);

impl Queue {
    // One FIFO per account. No database handle is opened or dropped by the UI.
    pub(crate) fn start(journal: Journal) -> Option<(Self, impl FnOnce() + Send)> {
        let (send, receive) = channel::<Option<(String, Job)>>();
        let thread = std::thread::Builder::new().name("cookie journal".into()).spawn(move || {
            let mut writers = BTreeMap::new();
            while let Ok(Some((local, job))) = receive.recv() {
                let writer = match writers.entry(local) {
                    MapEntry::Occupied(e) => Ok(e.into_mut()),
                    MapEntry::Vacant(e) => journal.writer(e.key()).map(|w| e.insert(w)),
                };
                job(writer.map(|w| &*w));
            }
        }).ok()?;
        Some((Self(send.clone()), move || {
            let _ = send.send(None);
            thread.join().expect("cookie journal worker");
        }))
    }

    pub(crate) fn post(&self, local: String, job: Job) -> bool {
        self.0.send(Some((local, job))).is_ok()
    }
}

#[derive(Clone)]
pub struct Journal {
    path: Option<String>,
    key: Secret,
}

pub struct Writer {
    db: Connection,
    local: String,
    key: Secret,
}

impl Journal {
    pub(crate) fn forget_profile(tx: &rusqlite::Connection, profile: &str) -> Result<(), Error> {
        tx.execute("DELETE FROM cookie_events WHERE local IN (SELECT local FROM cookie_profiles WHERE profile = ?)", [profile])?;
        tx.execute("DELETE FROM cookie_profiles WHERE profile = ?", [profile])?;
        tx.execute("DELETE FROM cookie_observations WHERE profile = ?", [profile])?;
        tx.execute("DELETE FROM sites WHERE profile = ?", [profile])?;
        Ok(())
    }

    // An opt-out may be followed by another opt-in without ever opening
    // a listener. Discard old events in the same transaction as the choice.
    pub(crate) fn discard_excluded(tx: &rusqlite::Transaction, key: &Secret, choice: &crate::Choice) -> Result<(), Error> {
        if !choice.kinds.contains("cookie") {
            tx.execute("DELETE FROM cookie_events", [])?;
        } else if !choice.without_sites.is_empty() {
            let mut rows = tx.prepare("SELECT number, local, coalesce(profile, local), sealed FROM cookie_events LEFT JOIN cookie_profiles USING(local)")?;
            let mut rows = rows.query([])?;
            let mut discard = Vec::new();
            while let Some(row) = rows.next()? {
                let local: String = row.get(1)?;
                let profile: String = row.get(2)?;
                let event = read(key, &local, &row.get::<_, Vec<u8>>(3)?)?;
                if !choice.wants(&Key::new("cookie", &profile, &event.site)) {
                    discard.push(row.get::<_, i64>(0)?);
                }
            }
            for number in discard {
                tx.execute("DELETE FROM cookie_events WHERE number = ?", [number])?;
            }
        }
        Ok(())
    }

    pub fn new(engine: &Engine) -> Self {
        Self { path: engine.db().path().filter(|s| !s.is_empty()).map(String::from), key: engine.cookie_key() }
    }

    pub fn writer(&self, local: &str) -> Result<Writer, Error> {
        let path = self.path.as_ref().ok_or(Error::Broken("cookie recording needs a persistent account"))?;
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // In WAL mode NORMAL retains commits across application crashes.
        // Power loss may lose a recent event, just as for a listener gap.
        db.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA fullfsync = OFF; PRAGMA secure_delete = ON;")?;
        Ok(Writer { db, local: local.to_owned(), key: self.key.clone() })
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    site: String,
    event: Event,
    at: i64,
}

fn context(local: &str) -> Vec<u8> {
    json!(["listener", local]).to_string().into_bytes()
}

fn read(key: &Secret, local: &str, data: &[u8]) -> Result<Entry, Error> {
    let invalid = || Error::Broken("unreadable cookie event");
    let text = open(key, &context(local), data).map_err(|_| invalid())?;
    serde_json::from_slice(&text).map_err(|_| invalid())
}

impl Writer {
    pub fn append(&self, site: String, event: Event, at: i64) -> Result<i64, Error> {
        let text = serde_json::to_vec(&Entry { site, event, at }).map_err(|_| Error::Broken("cookie event"))?;
        let sealed = seal(&self.key, &context(&self.local), &text);
        Ok(self.db.query_row("INSERT INTO cookie_events(local, sealed) VALUES (?, ?) RETURNING number", params![self.local, sealed], |r| r.get(0))?)
    }

    pub fn through(&self) -> Result<i64, Error> {
        Ok(self.db.query_row("SELECT coalesce(max(number), 0) FROM cookie_events WHERE local = ?", [&self.local], |r| r.get(0))?)
    }
}

impl Jar<'_> {
    /// Consume exactly the prefix covered by the browser's barrier. Entries
    /// arriving during a read or a write belong to the next barrier.
    pub fn replay(&mut self, local: &str, through: i64, blocked: &BTreeSet<String>) -> Result<BTreeSet<String>, Error> {
        let known: Option<String> = self.engine.db().query_row("SELECT profile FROM cookie_profiles WHERE local = ?", [local], |r| r.get(0)).optional()?;
        match known {
            Some(profile) if profile != self.profile => return Err(Error::Broken("cookie profile changed")),
            None => {
                self.engine.db().execute("INSERT INTO cookie_profiles VALUES (?, ?)", [local, self.profile])?;
            }
            _ => {}
        }
        let mut touched = BTreeSet::new();
        loop {
            let events = self.engine.db().prepare(
                "SELECT number, sealed FROM cookie_events WHERE local = ? AND number <= ? ORDER BY number LIMIT ?",
            )?.query_map(params![local, through, TOGETHER], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<Vec<(i64, Vec<u8>)>, _>>()?;
            if events.is_empty() { return Ok(touched); }
            self.at_once(|jar| jar.replay_these(local, events, blocked, &mut touched))?;
        }
    }

    /// One commit for the events or sites that `work` goes through.
    pub(super) fn at_once(&mut self, work: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        // Now, not at the first write: an append in between would refuse it.
        self.engine.db().execute_batch("BEGIN IMMEDIATE")?;
        let done = work(self);
        // One that failed undid only itself. Those before it stay.
        let saved = self.engine.db().execute_batch("COMMIT");
        if saved.is_err() { let _ = self.engine.db().execute_batch("ROLLBACK"); }
        done?;
        Ok(saved?)
    }

    fn replay_these(&mut self, local: &str, events: Vec<(i64, Vec<u8>)>, blocked: &BTreeSet<String>, touched: &mut BTreeSet<String>) -> Result<(), Error> {
        let key = self.engine.cookie_key();
        for (number, data) in events {
            let Entry { site, event, at } = read(&key, local, &data)?;
            if !blocked.contains(&site) && self.is_shared(&site) {
                let mut jar = Jar::new(self.engine, self.profile);
                jar.event = Some(number);
                jar.record(&site, event, at)?;
                touched.insert(site);
            }
            // Paused and excluded sites have no transition to commit.
            self.engine.db().execute("DELETE FROM cookie_events WHERE number = ?", [number])?;
        }
        Ok(())
    }
}
