//! What's known about a record that this device has, by its local ID. Anything
//! that is neither `seen` nor `given` is an edit. Names and values are only here
//! as keyed digests.
use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use tangent_sync::{Engine, Error, Key};

pub type Digest = [u8; 16];

#[derive(Default)]
pub struct Receipt {
    /// Its ID in the account, or empty if that's the same one. The account may
    /// already have had the same card, or Chromium gave an IBAN another one.
    pub name: String,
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
        let parts = [&[self.0], parts].concat();
        Key::of("browser-receipt", self.1, &parts)
            .id(&engine.session().master)
            .0
    }
    /// `None`: that it isn't there.
    pub fn digest(&self, engine: &Engine, local: &str, v: Option<&Value>) -> Digest {
        let value = v.map_or("gone".into(), Value::to_string);
        self.key(engine, &[local, &value])
    }
    pub fn get(&self, engine: &Engine, local: &str) -> Result<Option<Receipt>, Error> {
        let id = self.key(engine, &[local]);
        let sql = "SELECT name, seen, given FROM browser_receipts WHERE id = ?";
        let mut find = engine.db().prepare_cached(sql)?;
        let row = find.query_row([id], |r| {
            Ok(Receipt {
                name: r.get(0)?,
                seen: r.get(1)?,
                given: r.get(2)?,
            })
        });
        Ok(row.optional()?)
    }
    pub fn put(&self, engine: &Engine, local: &str, receipt: &Receipt) -> Result<(), Error> {
        // The name of a password says which one it is.
        let name = Some(receipt.name.as_str()).filter(|name| *name != local);
        engine.db().execute(
            "INSERT OR REPLACE INTO browser_receipts VALUES (?, ?, ?, ?)",
            params![
                self.key(engine, &[local]),
                name.unwrap_or_default(),
                receipt.seen,
                receipt.given
            ],
        )?;
        Ok(())
    }
    pub fn seen(&self, engine: &Engine, local: &str, name: &str, v: &Value) -> Result<(), Error> {
        let receipt = Receipt {
            name: name.into(),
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
