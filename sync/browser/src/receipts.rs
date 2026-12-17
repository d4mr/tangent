//! What's known about a record that this device has, by its local ID. Anything
//! that is neither `seen` nor `given` is an edit. Names and values are only here
//! as digests of this device, which a new master key doesn't change.
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use tangent_sync::{Engine, Error};

pub type Digest = [u8; 16];

#[derive(Default)]
pub struct Receipt {
    /// What it was when sync last looked.
    pub seen: Option<Digest>,
    /// What sync wrote since then. The browser may not have stored it.
    pub given: Option<Digest>,
}

/// Of one kind in one profile.
pub struct Receipts<'s>(pub &'static str, pub &'s str);

impl Receipts<'_> {
    pub fn prepare(engine: &Engine) -> Result<(), Error> {
        Ok(engine.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS browser_receipts(
            id BLOB PRIMARY KEY, name TEXT NOT NULL, seen BLOB, given BLOB
        ) WITHOUT ROWID;",
        )?)
    }
    fn key(&self, engine: &Engine, parts: &[&str]) -> Digest {
        engine.digest(&[&["browser-receipt", self.1, self.0], parts].concat())
    }
    /// `None`: that it isn't there.
    pub fn digest(&self, engine: &Engine, local: &str, v: Option<&Value>) -> Digest {
        let value = v.map_or("gone".into(), Value::to_string);
        self.key(engine, &[local, &value])
    }
    pub fn get(&self, engine: &Engine, local: &str) -> Result<Option<Receipt>, Error> {
        let id = self.key(engine, &[local]);
        let sql = "SELECT seen, given FROM browser_receipts WHERE id = ?";
        let mut find = engine.db().prepare_cached(sql)?;
        let row = find.query_row([id], |r| {
            Ok(Receipt {
                seen: r.get(0)?,
                given: r.get(1)?,
            })
        });
        Ok(row.optional()?)
    }
    pub fn put(&self, engine: &Engine, local: &str, receipt: &Receipt) -> Result<(), Error> {
        // Older databases require the unused name column.
        engine.db().execute(
            "INSERT OR REPLACE INTO browser_receipts(id, name, seen, given) VALUES (?, '', ?, ?)",
            params![
                self.key(engine, &[local]),
                receipt.seen,
                receipt.given
            ],
        )?;
        Ok(())
    }
    pub fn seen(&self, engine: &Engine, local: &str, v: &Value) -> Result<(), Error> {
        let receipt = Receipt {
            seen: Some(self.digest(engine, local, Some(v))),
            given: None,
        };
        self.put(engine, local, &receipt)
    }
    pub fn forget(&self, engine: &Engine, local: &str) -> Result<(), Error> {
        let id = self.key(engine, &[local]);
        engine
            .db()
            .execute("DELETE FROM browser_receipts WHERE id = ?", [id])?;
        Ok(())
    }
}
