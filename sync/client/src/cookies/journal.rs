//! The engine can be waiting for the network when a cookie changes. The
//! listener must not wait for that thread or depend on its in-memory queue.
//! It can only append sealed events, never edit an account record.
use super::*;
use crate::crypto::{Secret, open, seal};
use rusqlite::{Connection, OpenFlags};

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
    pub(crate) fn forget_profile(tx: &rusqlite::Transaction, profile: &str) -> Result<(), Error> {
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
        db.execute_batch("PRAGMA synchronous = FULL; PRAGMA fullfsync = ON; PRAGMA secure_delete = ON;")?;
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
        let key = self.engine.cookie_key();
        loop {
            let row: Option<(i64, Vec<u8>)> = self.engine.db().query_row(
                "SELECT number, sealed FROM cookie_events WHERE local = ? AND number <= ? ORDER BY number LIMIT 1",
                params![local, through], |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            let Some((number, data)) = row else { return Ok(touched) };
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
    }
}
