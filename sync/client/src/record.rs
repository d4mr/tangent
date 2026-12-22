//! Sections 4 and 8: what a record is.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::crypto::{DoesNotOpen, Master, digest, open, random, seal_with};
use crate::wire::{Blob, Bytes, Record};

/// The newest format of a record that this crate reads, and the one it writes.
pub const FORMAT: u32 = 1;
pub const MAX_SEALED: usize = 256 * 1024;

/// What an item is. The same key means the same item on every device.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Key {
    pub kind: String,
    pub profile: String,
    pub name: String,
}

impl Key {
    pub fn new(kind: &str, profile: &str, name: &str) -> Self {
        Self { kind: kind.into(), profile: profile.into(), name: name.into() }
    }

    /// A name with several parts (section 8).
    pub fn of(kind: &str, profile: &str, parts: &[&str]) -> Self {
        Self::new(kind, profile, &parts.join("\n"))
    }

    pub fn part(&self, i: usize) -> &str {
        self.name.split('\n').nth(i).unwrap_or("")
    }

    pub fn id(&self, master: &Master) -> Bytes<16> {
        Bytes(digest(&master.ids(), &[&self.kind, &self.profile, &self.name]))
    }
}

/// How long the server keeps a record of this kind, in days. 0 is for ever.
pub fn days(kind: &str) -> u16 {
    match kind {
        "visit" | "visits-deleted" | "tabs" | "archived" => 90,
        "cookie" | "sign-in" | "sign-in-joined" | "sign-in-ended" | "form" => 400,
        _ => 0,
    }
}

/// Whether an earlier version of it can be brought back (5.4, 5.7). Nobody goes back to the name that a device had.
pub fn lasts(kind: &str) -> bool {
    days(kind) == 0 && kind != "device"
}

/// Once deleted, these never come back (5.3).
pub fn stays_deleted(kind: &str) -> bool {
    matches!(kind, "profile" | "space")
}

/// A new random ID, as records write it.
pub fn new_id() -> String {
    id_text(Bytes(random()))
}

pub(crate) fn id_text(id: Bytes<16>) -> String {
    let hex = id.hex();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// Whether the value is one thing, so that an edit replaces all of it, even if it's a list or has fields itself (8.4).
pub fn whole(kind: &str) -> bool {
    matches!(kind, "setting" | "site-setting" | "tabs" | "archived" | "word" | "extension-sites")
}

/// Whether a browser comes with this search engine. Chromium's are called the same everywhere, so nobody chose to add one.
pub fn is_built_in(search: &str) -> bool {
    ["485bf7d3-0215-45af-87dc-538868", "ec205736-edd7-4022-a9a3-b431fc"].iter().any(|start| search.starts_with(start))
}

/// Was this visit removed by one of the `visits-deleted` records (8.3)?
pub fn visit_deleted(visit: &Contents, deletions: &[Contents]) -> bool {
    let Some(value) = &visit.value else { return true };
    let at = value["at"].as_i64().unwrap_or(visit.time);
    deletions.iter().any(|d| {
        let Some(v) = &d.value else { return false };
        let page = v["url"].is_null() || v["url"].is_string() && v["url"] == value["url"];
        page && match (&v["from"], &v["to"]) {
            (Value::Null, Value::Null) => !v["url"].is_null() && at <= d.time,
            (from, to) => from.as_i64().zip(to.as_i64()).is_some_and(|(from, to)| (from..=to).contains(&at)),
        }
    })
}

/// A record before encryption (4.1). `rest` holds fields that a newer app added, which must survive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contents {
    #[serde(flatten)]
    pub key: Key,
    pub time: i64,
    /// Higher if older apps would misread the value (8.5).
    #[serde(default = "first", skip_serializing_if = "is_first")]
    pub format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// Where a deleted item was, so that what it contained can still be placed (8.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Contents {
    pub fn new(key: Key, time: i64, value: Value) -> Self {
        Self { key, time, format: FORMAT, value: Some(value), deleted: false, parent: None, rest: Map::new() }
    }

    /// Nobody can misread one.
    pub fn deletion(key: Key, time: i64, parent: Option<String>) -> Self {
        Self { key, time, format: first(), value: None, deleted: true, parent, rest: Map::new() }
    }

    /// Has it ended by itself? The server counts from when it stored the record, so it always ends here first.
    pub fn ended(&self, now: i64) -> bool {
        let days = days(&self.key.kind);
        days != 0 && self.time + days as i64 * 86_400_000 <= now
    }

    pub fn seal(&self, account: &[u8; 16], master: &Master) -> Record {
        self.seal_with(account, master, random())
    }

    pub(crate) fn seal_with(&self, account: &[u8; 16], master: &Master, nonce: [u8; 12]) -> Record {
        let (id, days) = (self.key.id(master), days(&self.key.kind));
        let mut text = serde_json::to_vec(self).expect("contents always serialise");
        text.resize(padded(text.len()), b' ');
        let sealed = seal_with(&master.record(&id.0), nonce, &context(account, &id, days), &text);
        Record { id, days, sealed: Blob(sealed) }
    }

    pub fn open(record: &Record, account: &[u8; 16], master: &Master) -> Result<Contents, DoesNotOpen> {
        let text = open(&master.record(&record.id.0), &context(account, &record.id, record.days), &record.sealed.0)?;
        let contents: Contents = serde_json::from_slice(&text).map_err(|_| DoesNotOpen)?;
        let whole = contents.deleted != contents.value.is_some() && contents.key.id(master) == record.id;
        whole.then_some(contents).ok_or(DoesNotOpen)
    }
}

fn first() -> u32 {
    1
}

fn is_first(format: &u32) -> bool {
    *format == 1
}

fn context(account: &[u8; 16], id: &Bytes<16>, days: u16) -> Vec<u8> {
    [b"tangent-sync/1/record", &account[..], &id.0, &days.to_be_bytes()].concat()
}

/// Sizes say less about contents when there are only a few of them.
fn padded(len: usize) -> usize {
    if len <= 4096 { len.max(128).next_power_of_two() } else { len.next_multiple_of(4096) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Contents {
        Contents::new(Key::new("password", "p", "https://example.com ada"), 1_765_843_200_000, json!({"user": "ada"}))
    }

    #[test]
    fn a_record_opens_only_as_itself() {
        let (account, master) = ([1; 16], Master::new(1));
        let record = sample().seal(&account, &master);
        assert_eq!(Contents::open(&record, &account, &master), Ok(sample()));
        assert!(Contents::open(&record, &[2; 16], &master).is_err());
        assert!(Contents::open(&record, &account, &Master::new(1)).is_err());
        assert!(Contents::open(&Record { days: 90, ..record.clone() }, &account, &master).is_err());
        let other = Contents { key: Key::new("password", "p", "https://bank.example ada"), ..sample() }.seal(&account, &master);
        assert!(Contents::open(&Record { id: other.id, ..record.clone() }, &account, &master).is_err());
        assert!(Contents::open(&Record { sealed: other.sealed, ..record }, &account, &master).is_err());
    }

    #[test]
    fn names_cannot_run_into_each_other() {
        let master = Master::new(1);
        let id = |a, b, c| Key::new(a, b, c).id(&master);
        assert_ne!(id("ab", "c", "d"), id("a", "bc", "d"));
        assert_ne!(id("a", "bc", "d"), id("a", "b", "cd"));
    }

    #[test]
    fn fields_from_a_newer_app_survive() {
        let (account, master) = ([1; 16], Master::new(1));
        let text = json!({"kind": "item", "profile": "p", "name": "n", "time": 5, "value": {"new": [1]}, "pinned_by": "x"});
        let contents: Contents = serde_json::from_value(text.clone()).unwrap();
        let back = Contents::open(&contents.seal(&account, &master), &account, &master).unwrap();
        assert_eq!(serde_json::to_value(back).unwrap(), text);
    }

    #[test]
    fn deleted_visits_stay_deleted() {
        let visit = |url: &str, at: i64| Contents::new(Key::new("visit", "p", "1"), at, json!({"url": url, "at": at}));
        let deletions = [json!({"url": "https://a.example/"}), json!({"from": 10, "to": 20})].map(|v| Contents::new(Key::new("visits-deleted", "p", "2"), 50, v));
        assert!(visit_deleted(&visit("https://a.example/", 50), &deletions));
        assert!(!visit_deleted(&visit("https://a.example/", 51), &deletions));
        assert!(visit_deleted(&visit("https://b.example/", 10), &deletions));
        assert!(!visit_deleted(&visit("https://b.example/", 21), &deletions));
        assert!(!visit_deleted(&visit("", 21), &deletions));

        // One page in a range leaves its other visits, and the other pages.
        let only = |v: Value| [Contents::new(Key::new("visits-deleted", "p", "2"), 50, v)];
        let both = only(json!({"url": "https://a.example/", "from": 10, "to": 20}));
        let gone = |url: &str, at: i64, deletions: &[Contents]| visit_deleted(&visit(url, at), deletions);
        assert_eq!([9, 10, 20, 21].map(|at| gone("https://a.example/", at, &both)), [false, true, true, false]);
        assert!(!gone("https://b.example/", 15, &both));
        for bad in [json!({}), json!({"from": 10}), json!({"url": "https://a.example/", "to": 20}), json!({"url": 5, "from": 10, "to": 20}), json!(true)] {
            assert!(!gone("https://a.example/", 15, &only(bad)));
        }
    }

    #[test]
    fn sizes_are_padded() {
        assert_eq!([0, 1, 128, 129, 4096, 4097, 8193].map(padded), [128, 128, 128, 256, 4096, 8192, 12288]);
    }
}
