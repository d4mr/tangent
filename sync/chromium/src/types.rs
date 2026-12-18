//! What Chromium calls its data, and the same as records (section 8). One table for each type says which field is which.
//!
//! Fields without a place in the protocol are kept in `x-chromium`, so that nothing is lost between two Chromium browsers.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use serde_json::{Map, Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use tangent_sync::{Engine, Key};
use url::Url;

use crate::own;
use crate::proto::Message;

/// What the browser stores together. The numbers are those of the fields in `sync_pb.EntitySpecifics`, or for a store with a bridge of our own
/// just its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u32)]
pub enum Type {
    Bookmarks = 32904,
    Passwords = 45873,
    Forms = 31729,
    Addresses = 63951,
    ExtensionData = 96159,
    Extensions = 48119,
    Words = 170_540,
    SearchEngines = 88610,
    Visits = 963_985,
    VisitDeletions = 150_251,
    /// Settings, zoom and permissions, as far as they're in the file `Preferences`.
    Preferences = 1,
    /// Those in `Secure Preferences`.
    ProtectedPreferences = 2,
    /// Cards and IBANs.
    Payments = 3,
    /// These two belong to the whole browser, so their profile is `""`.
    Spaces = 4,
    Profiles = 5,
}

impl Type {
    pub const ALL: [Type; 15] = [
        Type::Bookmarks, Type::Passwords, Type::Forms, Type::Addresses, Type::ExtensionData, Type::Extensions, Type::Words, Type::SearchEngines,
        Type::Visits, Type::VisitDeletions, Type::Preferences, Type::ProtectedPreferences, Type::Payments, Type::Spaces, Type::Profiles,
    ];

    pub fn from_number(number: u32) -> Option<Type> {
        Type::ALL.into_iter().find(|t| *t as u32 == number)
    }

    /// Whether the bridge for it is our own. Those all use Chromium's type for preferences, see own.rs.
    pub fn own(self) -> bool {
        matches!(self, Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles)
    }

    /// Whether it belongs to the whole browser and not to one profile.
    pub fn of_all(self) -> bool {
        matches!(self, Type::Spaces | Type::Profiles)
    }

    pub fn field(self) -> u32 {
        if self.own() { 37702 } else { self as u32 }
    }

    /// What it's called in our tables.
    pub fn part(self) -> &'static str {
        match self {
            Type::Preferences => "preferences",
            Type::ProtectedPreferences => "protected-preferences",
            Type::Payments => "payments",
            _ => self.kinds()[0],
        }
    }

    /// The records in it.
    pub fn kinds(self) -> &'static [&'static str] {
        match self {
            Type::Bookmarks => &["item"],
            Type::Passwords => &["password"],
            Type::Forms => &["form"],
            Type::Addresses => &["address"],
            Type::ExtensionData => &["extension-data"],
            Type::Extensions => &["extension"],
            Type::Words => &["word"],
            Type::SearchEngines => &["search"],
            Type::Visits => &["visit"],
            Type::VisitDeletions => &["visits-deleted"],
            Type::Preferences => &["setting", "site-setting", "permission"],
            Type::ProtectedPreferences => &["setting", "permission", "extension-sites"],
            Type::Payments => &["card", "iban"],
            Type::Spaces => &["space"],
            Type::Profiles => &["profile"],
        }
    }

    /// Whether a record of one of these kinds belongs in this store and not in another one.
    pub fn holds(self, key: &Key) -> bool {
        match self {
            Type::Preferences => !own::is_protected(key),
            Type::ProtectedPreferences => own::is_protected(key),
            _ => true,
        }
    }

    /// The record. In a store with several kinds, names start with the kind.
    pub fn key(self, profile: &str, name: &str) -> Key {
        match name.split_once('\n').filter(|_| self.kinds().len() > 1) {
            Some((kind, name)) => Key::new(kind, profile, name),
            None => Key::new(self.kinds()[0], profile, name),
        }
    }

    /// The opposite.
    pub fn name(self, key: &Key) -> String {
        if self.kinds().len() > 1 { format!("{}\n{}", key.kind, key.name) } else { key.name.clone() }
    }

    /// In a store of our own, a record's name with its kind.
    fn full_name(self, name: &str) -> String {
        let key = self.key("", name);
        format!("{}\n{}", key.kind, key.name)
    }

    /// A record's value as fields.
    pub fn wrap(self, value: Value, key: &Key) -> Value {
        own::fields(&key.kind, value)
    }

    /// The opposite.
    pub fn unwrap(self, fields: Value, key: &Key) -> Value {
        own::value(&key.kind, fields)
    }

    /// Chromium's `ClientTagHash`.
    pub fn hash(self, tag: &str) -> String {
        let mut empty = Message::default();
        empty.add(self.field(), "");
        STANDARD.encode(Sha1::new_with_prefix(empty.write()).chain_update(tag).finalize())
    }

    fn table(self) -> &'static Table {
        match self {
            Type::Bookmarks => &BOOKMARKS,
            Type::Passwords => &PASSWORDS,
            Type::Forms => &FORMS,
            Type::Addresses => &ADDRESSES,
            Type::Extensions => &EXTENSIONS,
            Type::SearchEngines => &SEARCH_ENGINES,
            Type::ExtensionData | Type::Words => &NOTHING,
            Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles => &NOTHING,
            Type::Visits => &VISITS,
        }
    }
}

enum How {
    Text,
    Flag,
    /// Microseconds since 1601 there, milliseconds since 1970 here.
    Time,
}
use How::{Flag, Text, Time};

struct Table {
    fields: &'static [(u32, &'static str, How)],
    /// Handled by code, or of no use on another device.
    dropped: &'static [u32],
    /// Changes all the time, like when something was last used. It's sent along with other changes, but isn't one itself. Otherwise
    /// merely using a password on a device that was offline would bring back the password it had.
    quiet: &'static [u32],
    /// Whether the rest describes the fields above, like how sure Chromium is of them. It's useless once another app changed those.
    depends: bool,
}

const NOTHING: Table = Table { fields: &[], dropped: &[], quiet: &[], depends: false };

/// All of these are handled in items.rs, except for the fields of the website's icon.
const BOOKMARKS: Table = Table { fields: &[(4, "added", Time)], dropped: &[1, 2, 3, 6, 10, 11, 14, 15, 16, 17], quiet: &[5], depends: false };

const PASSWORDS: Table = Table {
    fields: &[
        (2, "realm", Text), (3, "url", Text), (6, "user", Text), (5, "user_field", Text), (7, "password_field", Text), (8, "password", Text),
        (11, "added", Time), (12, "never", Flag),
    ],
    dropped: &[9, 10],
    quiet: &[14, 18, 28],
    depends: true,
};

const FORMS: Table = Table { fields: &[], dropped: &[1, 2, 3], quiet: &[], depends: false };

const ADDRESSES: Table = Table {
    fields: &[
        (21, "name", Text), (2, "given-name", Text), (3, "additional-name", Text), (4, "family-name", Text), (6, "organization", Text),
        (17, "street-address", Text), (19, "address-level3", Text), (9, "address-level2", Text), (10, "address-level1", Text),
        (11, "postal-code", Text), (12, "country", Text), (13, "tel", Text), (5, "email", Text),
    ],
    dropped: &[15],
    quiet: &[22, 23],
    depends: true,
};

/// Whether it's on, in incognito and on which sites is handled by code.
const EXTENSIONS: Table = Table { fields: &[(2, "version", Text)], dropped: &[1, 3, 4, 5, 12], quiet: &[], depends: false };
const WEB_STORE: &str = "https://clients2.google.com/service/update2/crx";

const SEARCH_ENGINES: Table =
    Table { fields: &[(1, "title", Text), (2, "keyword", Text), (4, "url", Text), (10, "suggest_url", Text)], dropped: &[18], quiet: &[], depends: false };

/// Without what Chromium notes for its own statistics.
const VISITS: Table = Table { fields: &[], dropped: &[2, 3, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 22, 23, 24, 25, 26], quiet: &[7], depends: false };

const REST: &str = "x-chromium";

/// A record's value for Chromium's fields. Those that aren't there are `null`, so that an edit removes them.
pub fn read(t: Type, m: &Message) -> Value {
    if t.own() {
        return entry(m).map(|(key, value)| own::fields(&key.kind, value)).unwrap_or_default();
    }
    if t == Type::Words {
        return own::fields("word", json!(true));
    }
    let table = t.table();
    let mut value = Map::new();
    let mut rest = m.clone();
    rest.remove(table.dropped);
    for (n, name, how) in table.fields {
        let found = match how {
            Text => m.text(*n).map(|t| json!(t)),
            Flag => m.number(*n).filter(|v| *v != 0).map(|_| json!(true)),
            Time => m.number(*n).filter(|v| *v > 0).map(|v| json!(to_ms(v))),
        };
        value.insert((*name).into(), found.unwrap_or_default());
        rest.remove(&[*n]);
    }
    match t {
        // Chromium can have several notes with names, but people only see the one without.
        Type::Passwords => {
            // Keep sub-millisecond precision alongside the portable time.
            if let Some(us) = m.number(11).filter(|us| us % 1000 != 0) {
                rest.add(11, us);
            }
            let mut notes = m.message(22).unwrap_or_default();
            let mut entries = notes.messages(1);
            let own = entries.iter_mut().find(|n| n.text(1).is_none());
            value.insert("note".into(), json!(own.map(|note| {
                let text = note.text(2).map(String::from);
                note.remove(&[2]);
                text
            })));
            notes.remove(&[1]);
            for note in entries {
                notes.add(1, note);
            }
            rest.remove(&[22]);
            if !notes.is_empty() {
                rest.add(22, notes);
            }
        }
        Type::Forms => {
            let times = m.numbers(3);
            let ms = |t: Option<&i64>| t.map(|t| json!(to_ms(*t))).unwrap_or_default();
            value.insert("used".into(), ms(times.iter().max()));
            value.insert("x-chromium-first".into(), ms(times.iter().min().filter(|_| times.len() > 1)));
        }
        Type::ExtensionData => {
            return json!({"data": m.text(3).and_then(|t| serde_json::from_str::<Value>(t).ok())});
        }
        Type::Extensions => {
            value.insert("store".into(), json!("chrome"));
            value.insert("enabled".into(), json!(m.number(4) != Some(0)));
            value.insert("incognito".into(), json!(m.number(5) == Some(1)));
            value.insert("sites".into(), json!(m.number(12).map(|on_click| if on_click == 0 { "all" } else { "click" })));
        }
        Type::Visits => {
            let steps = m.messages(3);
            let last = steps.last().cloned().unwrap_or_default();
            value.insert("url".into(), json!(last.text(2)));
            value.insert("title".into(), json!(last.text(3)));
            value.insert("at".into(), json!(to_ms(m.number(1).unwrap_or(0))));
            value.insert("via".into(), json!(via(m.message(4).and_then(|p| p.number(1)).unwrap_or(0))));
            for (i, mut step) in steps.iter().cloned().enumerate() {
                if i + 1 == steps.len() {
                    step.remove(&[2, 3]);
                }
                rest.add(3, step);
            }
        }
        Type::Bookmarks | Type::Addresses | Type::SearchEngines => {}
        Type::Words | Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles => unreachable!("read above"),
    }
    value.insert(REST.into(), Value::Null);
    if !rest.is_empty() {
        let mut kept = json!({"rest": rest.to_base64()});
        if table.depends {
            kept["of"] = json!(check(table, &value));
        }
        value.insert(REST.into(), kept);
    }
    Value::Object(value)
}

/// Chromium's fields for a record. `name` is the record's, or for an address what it's called here.
pub fn write(t: Type, name: &str, value: &Value) -> Option<Message> {
    let table = t.table();
    let text = |field: &str| value[field].as_str().unwrap_or("");
    let of = value[REST]["of"].as_str();
    let fits = !table.depends || of.is_some_and(|of| value.as_object().is_some_and(|v| check(table, v) == of));
    let mut m = value[REST]["rest"].as_str().filter(|_| fits).and_then(Message::from_base64).unwrap_or_default();
    for (n, name, how) in table.fields {
        match how {
            Text if text(name).is_empty() => {}
            Text => m.set(*n, text(name)),
            Flag if value[name] == true => m.set(*n, true),
            Flag => {}
            Time => {
                if let Some(ms) = value[name].as_i64() {
                    let exact = m.number(*n).filter(|us| to_ms(*us) == ms);
                    m.set(*n, exact.or_else(|| to_micros(ms))?);
                }
            }
        }
    }
    let mut parts = name.splitn(2, '\n');
    let (first, second) = (parts.next()?, parts.next());
    match t {
        Type::Passwords => {
            let parts: Vec<&str> = name.split('\n').collect();
            let [realm, url, user, user_field, password_field] = parts[..] else { return None };
            for (n, part) in [(2, realm), (3, url), (5, user_field), (6, user), (7, password_field)] {
                m.set(n, part);
            }
            if !text("note").is_empty() {
                let mut notes = m.message(22).unwrap_or_default();
                let mut entries = notes.messages(1);
                let index = entries.iter().position(|n| n.text(1).is_none()).unwrap_or_else(|| {
                    entries.push(Message::default());
                    entries.len() - 1
                });
                entries[index].set(2, text("note"));
                notes.remove(&[1]);
                for note in entries {
                    notes.add(1, note);
                }
                m.set(22, notes);
            }
        }
        Type::Forms => {
            m.set(1, first);
            m.set(2, second?);
            for time in ["x-chromium-first", "used"].iter().filter_map(|n| value[n].as_i64()) {
                m.add(3, to_micros(time)?);
            }
        }
        Type::Addresses => m.set(15, name),
        Type::ExtensionData => {
            m.set(1, first);
            m.set(2, second?);
            m.set(3, value["data"].to_string().as_str());
        }
        Type::Extensions => {
            if !is_extension(name) || value["store"] != "chrome" {
                return None;
            }
            m.set(1, name);
            m.set(3, WEB_STORE);
            if text("version").is_empty() {
                m.set(2, "0"); // Chromium needs one. It installs the newest, and asks for what that may do
            }
            m.set(4, value["enabled"] != false);
            m.set(5, value["incognito"] == true);
            if let Some(on_click) = [("click", true), ("all", false)].iter().find(|s| s.0 == text("sites")) {
                m.set(12, on_click.1);
            }
        }
        Type::Words => {
            // SpellcheckCustomDictionary leaves out any other one.
            let fits = value[""] == true && (1..=99).contains(&name.len()) && name.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b') == name;
            m.set(1, Some(name).filter(|_| fits)?);
        }
        Type::SearchEngines => {
            // Chromium deletes one without these from the account.
            if text("keyword").is_empty() || text("url").is_empty() {
                return None;
            }
            m.set(18, name);
            if m.number(27).is_none() {
                m.set(27, 1); // it can be used, as one that the person added
            }
        }
        Type::Visits => {
            let url = Url::parse(text("url")).ok()?;
            let at = value["at"].as_i64()?;
            // Chromium tells visits apart by the microsecond.
            let exact = m.number(1).filter(|t| to_ms(*t) == at);
            m.set(1, exact.or_else(|| to_micros(at))?);
            m.set(2, value["device"].as_str().filter(|d| !d.is_empty()).unwrap_or("unknown"));
            if m.message(4).is_none_or(|p| via(p.number(1).unwrap_or(0)) != text("via")) {
                let mut how = Message::default();
                how.add(1, [("typed", 1), ("form", 7), ("reload", 8), ("other", 6)].iter().find(|v| v.0 == text("via")).map_or(0, |v| v.1));
                m.set(4, how);
            }
            let mut steps = m.messages(3);
            let mut last = steps.pop().unwrap_or_default();
            last.set(2, url.as_str());
            last.set(3, text("title"));
            m.remove(&[3]);
            for step in steps.into_iter().chain([last]) {
                m.add(3, step);
            }
        }
        Type::Bookmarks => {}
        Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles => {
            let (name, value) = own::to_entry(&t.full_name(name), &own::value(&t.key("", name).kind, value.clone()))?;
            m.set(1, name.as_str());
            m.set(2, value.to_string().as_str());
        }
    }
    Some(m)
}

/// The record's kind, name and value.
fn entry(m: &Message) -> Option<(Key, Value)> {
    let (name, value) = own::to_record(m.text(1)?, &serde_json::from_str(m.text(2)?).ok()?)?;
    let (kind, name) = name.split_once('\n')?;
    Some((Key::new(kind, "", name), value))
}

/// What a record says once everything is left out that changes by mere use. Two with the same core need no edit.
pub fn core(t: Type, value: &Value) -> Value {
    let mut core = value.clone();
    let Value::Object(fields) = &mut core else { return core };
    if let Some(mut rest) = fields.remove(REST).and_then(|r| Message::from_base64(r["rest"].as_str()?)) {
        rest.remove(t.table().quiet);
        if !rest.is_empty() {
            fields.insert(REST.into(), json!(rest.to_base64()));
        }
    }
    // storage.sync stores any JSON value. Only removing the key deletes it.
    fields.retain(|name, v| !v.is_null() || t == Type::ExtensionData && name == "data");
    core
}

/// The record's name for something from Chromium. `None` if it can't be one, because a part has a line break in it.
pub fn name(t: Type, m: &Message, device: &str) -> Option<String> {
    let parts = |fields: &[u32]| {
        let parts: Vec<&str> = fields.iter().map(|n| m.text(*n).unwrap_or("")).collect();
        (!parts.iter().any(|p| p.contains('\n'))).then(|| parts.join("\n"))
    };
    match t {
        Type::Bookmarks => parts(&[10]),
        Type::Passwords => parts(&[2, 3, 6, 5, 7]),
        Type::Forms => parts(&[1, 2]),
        Type::Addresses => parts(&[15]),
        Type::ExtensionData => parts(&[1, 2]),
        Type::Extensions => parts(&[1]).filter(|id| is_extension(id) && m.text(3).is_none_or(|from| from.is_empty() || from == WEB_STORE)),
        Type::Words => parts(&[1]),
        Type::SearchEngines => parts(&[18]),
        // Always the same for one visit, because Chromium can report it several times.
        Type::Visits => Some(id_from(&["visit", device, &m.number(1)?.to_string()])),
        Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles => entry(m).filter(|(key, _)| t.kinds().contains(&key.kind.as_str())).map(|(key, _)| t.name(&key)),
    }
}

/// Chromium's client tag for a record. The name of one that's an ID is what it's called here.
pub fn tag(t: Type, name: &str, m: &Message) -> String {
    let parts: Vec<&str> = name.split('\n').collect();
    let part = |i: usize| parts.get(i).copied().unwrap_or("");
    match t {
        Type::Passwords => {
            let url = Url::parse(part(1)).map(String::from).unwrap_or_default();
            [&url, part(3), part(2), part(4), part(0)].map(escape).join("|")
        }
        Type::Forms => ["autofill_entry".into(), escape(part(0)), escape(part(1))].join("|"),
        Type::ExtensionData => format!("{}/{}", part(0), part(1)),
        Type::Visits => m.number(1).unwrap_or(0).to_string(),
        Type::VisitDeletions | Type::Preferences | Type::ProtectedPreferences | Type::Payments | Type::Spaces | Type::Profiles => own::entry_name(&t.full_name(name)).unwrap_or_default(),
        Type::Bookmarks | Type::Addresses | Type::Extensions | Type::Words | Type::SearchEngines => name.into(),
    }
}

pub fn is_extension(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'a'..=b'p'))
}

fn via(transition: i64) -> &'static str {
    match transition {
        0 => "link",
        1 | 5 | 9 | 10 => "typed",
        7 => "form",
        8 => "reload",
        _ => "other",
    }
}

const EPOCH: i64 = 11_644_473_600_000;

pub fn to_ms(micros: i64) -> i64 {
    micros / 1000 - EPOCH
}

pub fn to_micros(ms: i64) -> Option<i64> {
    ms.checked_add(EPOCH)?.checked_mul(1000).filter(|t| *t > 0)
}

pub fn is_id(text: &str) -> bool {
    text.len() == 36 && text.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { matches!(b, b'0'..=b'9' | b'a'..=b'f') })
}

/// An ID that's always the same for the same parts.
pub fn id_from(parts: &[&str]) -> String {
    let hash = digest(&json!(parts));
    let hex: String = hash[..16].iter().map(|b| format!("{b:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

const NAME: usize = 4;
const MARK: usize = 12;

/// A few bytes for each field of [`core`] and what it says. They're enough to see later which fields have changed. They're on disk, so without this
/// device's key nobody can try out with them what a password was.
pub fn marks(engine: &Engine, core: &Value) -> Vec<u8> {
    let Value::Object(fields) = core else { return Vec::new() };
    let mut marks: Vec<[u8; MARK]> = fields.iter().map(|(name, value)| mark(engine, name, value)).collect();
    marks.sort();
    marks.concat()
}

pub(crate) fn mark(engine: &Engine, name: &str, value: &Value) -> [u8; MARK] {
    let mut mark = [0; MARK];
    mark[..NAME].copy_from_slice(&digest(&json!(name))[..NAME]);
    mark[NAME..].copy_from_slice(&engine.digest(&["mark", &STANDARD_NO_PAD.encode(digest(value))])[..MARK - NAME]);
    mark
}

/// A copy assigns a new Chromium position before the person can reorder it.
pub fn copied_position(engine: &Engine, marks: &mut [u8], position: &[u8]) {
    let order = mark(engine, "order", &json!(position));
    if let Some(old) = marks.as_chunks_mut::<MARK>().0.iter_mut().find(|m| m[..NAME] == order[..NAME]) {
        *old = order;
    }
}

/// The existing mark for a named field, for matching links to their local parents.
pub(crate) fn field_mark<'a>(marks: &'a [u8], field: &str) -> Option<&'a [u8; MARK]> {
    let key = digest(&json!(field));
    marks.as_chunks::<MARK>().0.iter().find(|m| m[..NAME] == key[..NAME])
}

/// Whether a field said this.
pub fn says(engine: &Engine, marks: &[u8], field: &str, value: &Value) -> bool {
    marks.as_chunks::<MARK>().0.contains(&mark(engine, field, value))
}

/// The fields of `new` that say something else in its `core` than in the marks from before. The others may be outdated here.
pub fn changed(engine: &Engine, before: &[u8], core: &Value, new: &Value) -> Value {
    let before = before.as_chunks::<MARK>().0;
    let differs = |name: &str| match core.get(name) {
        Some(value) => !before.contains(&mark(engine, name, value)),
        None => before.iter().any(|b| b[..NAME] == digest(&json!(name))[..NAME]),
    };
    let names = new.as_object().into_iter().flat_map(|f| f.keys().map(String::as_str)).filter(|n| *n != REST).chain([REST]);
    names.filter(|n| differs(n)).map(|n| (n.to_string(), new[n].clone())).collect::<Map<_, _>>().into()
}

/// Adds what's sent along with a change, but isn't one itself. `old` is the record.
pub fn send_along(t: Type, old: Option<&Value>, new: &Value, edit: &mut Value) {
    let rest = |v: &Value| core(t, v).get(REST).cloned();
    if !t.own() && edit.get(REST).is_none() && old.is_some_and(|old| rest(old) == rest(new)) {
        edit[REST] = new[REST].clone();
    }
    if t == Type::Bookmarks && let Some(icon) = new.get("favicon") {
        edit["favicon"] = icon.clone();
    }
}

/// Doesn't depend on the order of fields.
pub fn digest(value: &Value) -> [u8; 32] {
    fn put(value: &Value, hash: &mut Sha256) {
        match value {
            Value::Object(fields) => {
                let mut names: Vec<&String> = fields.keys().collect();
                names.sort();
                hash.update(b"{");
                for name in names {
                    hash.update(json!(name).to_string());
                    put(&fields[name], hash);
                }
                hash.update(b"}");
            }
            Value::Array(all) => {
                hash.update(b"[");
                for value in all {
                    put(value, hash);
                }
                hash.update(b"]");
            }
            other => hash.update(format!("{other},")),
        }
    }
    let mut hash = Sha256::new();
    put(value, &mut hash);
    hash.finalize().into()
}

fn check(table: &Table, value: &Map<String, Value>) -> String {
    let fields: Map<String, Value> =
        table.fields.iter().filter_map(|f| Some((f.1.to_string(), value.get(f.1).filter(|v| !v.is_null())?.clone()))).collect();
    STANDARD_NO_PAD.encode(&digest(&Value::Object(fields))[..6])
}

/// `base::EscapePath`.
fn escape(text: &str) -> String {
    let plain = |b: u8| (b'!'..=b'~').contains(&b) && !br##""#%:<>?[\]^`{|}"##.contains(&b);
    text.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(fields: &[(u32, &str)]) -> Message {
        let mut m = Message::default();
        for (n, text) in fields {
            m.add(*n, *text);
        }
        m
    }

    #[test]
    fn the_same_hashes_as_chromium() {
        // From Chromium's client_tag_hash_unittest.cc.
        assert_eq!(Type::Forms.hash("tag1"), "gO1cPZQXaM73sHOvSA+tKCKFs58=");
        assert_eq!(Type::Forms.hash("tag2"), "GFiWzo5NGhjLlN+OyCfhy28DJTQ=");
        assert_eq!(escape("a b!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~é"), "a%20b!%22%23$%25&'()*+,-./%3A;%3C=%3E%3F@%5B%5C%5D%5E_%60%7B%7C%7D~%C3%A9");
        let password = "https://a.example/\nhttps://A.example\nada lovelace\nuser\npass";
        assert_eq!(tag(Type::Passwords, password, &Message::default()), "https%3A//a.example/|user|ada%20lovelace|pass|https%3A//a.example/");
        assert_eq!(tag(Type::Forms, "q\na|b", &Message::default()), "autofill_entry|q|a%7Cb");
    }

    #[test]
    fn password_forms_dialogs_and_federation_keep_their_specifics() {
        let t = Type::Passwords;
        for (scheme, realm, provider) in [
            (0, "http://a.example/", ""),
            (1, "http://a.example/private", ""),
            (2, "http://a.example/private", ""),
            (0, "federation://a.example/id.example", "https://id.example"),
        ] {
            let mut login = message(&[(2, realm), (3, "http://a.example/login"), (6, "user"), (17, provider), (100, "future")]);
            login.add(1, scheme);
            if provider.is_empty() {
                login.add(8, "secret");
            }
            let created = to_micros(1_765_843_200_123).unwrap() + 456;
            login.add(11, created);
            let mut notes = message(&[(99, "container")]);
            let mut note = message(&[(1, ""), (2, "visible"), (99, "future note")]);
            note.add(3, created);
            note.add(4, true);
            notes.add(1, note.clone());
            notes.add(1, message(&[(1, "named"), (2, "second")]));
            login.add(22, notes.clone());
            let key = name(t, &login, "").unwrap();
            let value = read(t, &login);
            assert_eq!(value["note"], "visible");
            let back = write(t, &key, &value).unwrap();
            assert_eq!(back.number(1), Some(scheme));
            assert_eq!(back.text(17), login.text(17));
            assert_eq!(back.text(100), Some("future"));
            assert_eq!(back.number(11), Some(created));
            let restored = back.message(22).unwrap();
            assert_eq!(restored.text(99), Some("container"));
            let entries = restored.messages(1);
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].text(2), Some("visible"));
            assert_eq!(entries[0].text(99), Some("future note"));
            assert_eq!(entries[0].number(3), Some(created));
            assert_eq!(entries[0].number(4), Some(1));
            assert_eq!(entries[1].text(2), Some("second"));
            assert_eq!(read(t, &back), value);
        }
    }

    fn password() -> Message {
        let mut m = message(&[(2, "https://a.example/"), (3, "https://a.example/login"), (5, "user"), (6, "ada"), (7, "pass"), (8, "secret")]);
        m.add(11, to_micros(1_765_843_200_123).unwrap());
        m.add(14, 3);
        m.add(18, 99);
        m.add(99, "from a newer Chromium");
        let mut notes = Message::default();
        notes.add(1, message(&[(2, "my note")]));
        notes.add(1, message(&[(1, "shared"), (2, "another")]));
        m.add(22, notes);
        m
    }

    #[test]
    fn a_password_survives_and_says_only_what_matters() {
        let m = password();
        let name = name(Type::Passwords, &m, "").unwrap();
        assert_eq!(name, "https://a.example/\nhttps://a.example/login\nada\nuser\npass");
        let value = read(Type::Passwords, &m);
        assert_eq!((&value["user"], &value["note"], &value["added"]), (&json!("ada"), &json!("my note"), &json!(1_765_843_200_123_i64)));
        let back = write(Type::Passwords, &name, &value).unwrap();
        assert_eq!(read(Type::Passwords, &back), value);
        assert_eq!((back.number(14), back.text(99)), (Some(3), Some("from a newer Chromium")));

        // Using it is no edit, changing it is.
        let mut used = m.clone();
        used.set(14, 4);
        used.set(18, 100);
        assert_eq!(core(Type::Passwords, &read(Type::Passwords, &used)), core(Type::Passwords, &value));
        let mut changed = m;
        changed.set(8, "other");
        assert_ne!(core(Type::Passwords, &read(Type::Passwords, &changed)), core(Type::Passwords, &value));

        // After another app changed the password, what Chromium knew about the old one is gone.
        let mut edited = value;
        edited["password"] = json!("new");
        let back = write(Type::Passwords, &name, &edited).unwrap();
        assert_eq!((back.text(8), back.number(14), back.text(99)), (Some("new"), None, None));
    }

    #[test]
    fn records_from_other_apps_are_enough() {
        let m = write(Type::Passwords, "https://a.example/\nhttps://a.example/\nada\n\n", &json!({"password": "x"})).unwrap();
        assert_eq!((m.text(2), m.text(6), m.text(8)), (Some("https://a.example/"), Some("ada"), Some("x")));
        let m = write(Type::Addresses, "3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42", &json!({"name": "Ada", "country": "GB"})).unwrap();
        assert_eq!((m.text(15), m.text(21), m.text(12)), (Some("3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42"), Some("Ada"), Some("GB")));
        let visit = json!({"url": "https://a.example", "title": "A", "at": 1_765_843_200_123_i64, "via": "typed", "device": "d"});
        let m = write(Type::Visits, "any", &visit).unwrap();
        assert_eq!((m.messages(3)[0].text(2), m.text(2), m.message(4).unwrap().number(1)), (Some("https://a.example/"), Some("d"), Some(1)));
        for bad in [json!({}), json!({"url": "no", "at": 1}), json!({"url": "https://a.example", "at": i64::MAX}), json!(5)] {
            assert_eq!(write(Type::Visits, "any", &bad), None);
        }
        assert_eq!(write(Type::Passwords, "only one part", &json!({})), None);
    }

    #[test]
    fn a_visit_keeps_its_exact_time_and_the_way_there() {
        let exact = to_micros(1_765_843_200_123).unwrap() + 456;
        let mut m = Message::default();
        m.add(1, exact);
        m.add(2, "device");
        m.add(3, message(&[(2, "https://t.example/")]));
        m.add(3, message(&[(2, "https://a.example/"), (3, "A")]));
        m.add(4, { let mut p = Message::default(); p.add(1, 2); p });
        let mut value = read(Type::Visits, &m);
        assert_eq!((&value["url"], &value["title"], &value["via"]), (&json!("https://a.example/"), &json!("A"), &json!("other")));
        value["device"] = json!("device");
        let back = write(Type::Visits, "any", &value).unwrap();
        assert_eq!((back.number(1), back.messages(3), back.message(4)), (Some(exact), m.messages(3), m.message(4)));
        assert_eq!(tag(Type::Visits, "any", &back), exact.to_string());
        assert_eq!(name(Type::Visits, &m, "device"), name(Type::Visits, &back, "device"));
        assert_ne!(name(Type::Visits, &m, "device"), name(Type::Visits, &m, "another"));
    }

    #[test]
    fn what_was_typed_and_what_extensions_saved() {
        let mut m = message(&[(1, "q"), (2, "cats")]);
        m.add(3, to_micros(5000).unwrap());
        m.add(3, to_micros(9000).unwrap());
        let value = read(Type::Forms, &m);
        assert_eq!(value["used"], 9000);
        assert_eq!(write(Type::Forms, "q\ncats", &value).unwrap().numbers(3), m.numbers(3));
        for data in ["null", "5", "{\"a\":null}", "\"text\""] {
            let value = read(Type::ExtensionData, &message(&[(1, "ext"), (2, "key"), (3, data)]));
            assert_eq!(write(Type::ExtensionData, "ext\nkey", &value).unwrap().text(3), Some(data));
        }
        assert_eq!(name(Type::Forms, &message(&[(1, "a\nb"), (2, "c")]), ""), None);
    }

    #[test]
    fn an_extension_from_the_web_store() {
        let (t, id) = (Type::Extensions, "abcdefghijklmnopabcdefghijklmnop");
        let mut m = message(&[(1, id), (2, "1.2"), (3, WEB_STORE)]);
        for (n, value) in [(4, 0), (5, 1), (7, 0), (10, 1), (11, 1), (12, 1)] {
            m.add(n, value);
        }
        let value = read(t, &m);
        let shown = |v: &Value| ["store", "version", "enabled", "incognito", "sites"].map(|f| v[f].clone());
        assert_eq!(shown(&value), [json!("chrome"), json!("1.2"), json!(false), json!(true), json!("click")]);
        let back = write(t, id, &value).unwrap();
        assert_eq!(read(t, &back), value);
        assert_eq!((back.text(3), back.numbers(11), back.number(12)), (Some(WEB_STORE), vec![1], Some(1)), "why it's off is kept");
        // Another app says less. It's on, not in incognito, and nothing is said about sites.
        let back = write(t, id, &json!({"store": "chrome"})).unwrap();
        assert_eq!([2, 3].map(|n| back.text(n)), [Some("0"), Some(WEB_STORE)]);
        assert_eq!([4, 5, 12].map(|n| back.number(n)), [Some(1), Some(0), None]);
        assert_eq!(write(t, id, &json!({"store": "elsewhere"})), None);
        assert_eq!(write(t, "../../evil", &json!({"store": "chrome"})), None);
        assert_eq!(name(t, &m, "").as_deref(), Some(id));
        for (n, other) in [(3, "https://elsewhere.example/update"), (1, "mine")] {
            let mut m = m.clone();
            m.set(n, other);
            assert_eq!(name(t, &m, ""), None, "{other}");
        }
    }

    #[test]
    fn words_of_the_dictionary() {
        let (t, m) = (Type::Words, message(&[(1, "Tangent")]));
        let key = t.key("profile", &name(t, &m, "").unwrap());
        assert_eq!((key.name.as_str(), t.unwrap(read(t, &m), &key)), ("Tangent", json!(true)));
        assert_eq!(write(t, "Tangent", &t.wrap(json!(true), &key)), Some(m));
        for (word, value) in [("", json!(true)), (" a", json!(true)), (&*"a".repeat(100), json!(true)), ("a", json!(false)), ("a", json!("yes"))] {
            assert_eq!(write(t, word, &t.wrap(value, &key)), None, "{word}");
        }
        assert_eq!(name(t, &message(&[(1, "two\nwords")]), ""), None);
    }

    #[test]
    fn a_search_engine_keeps_what_only_chromium_knows() {
        let (t, id) = (Type::SearchEngines, "20000000-0000-4000-8000-000000000002");
        let mut m = message(&[(1, "Wiki"), (2, "w"), (4, "https://w.example/?q={searchTerms}"), (10, ""), (3, "https://w.example/icon"), (18, id), (22, "a=b")]);
        m.add(17, 13_000_000_000_000_000_i64);
        m.add(27, 2);
        let value = read(t, &m);
        assert_eq!(["title", "keyword", "url"].map(|f| value[f].as_str().unwrap()), ["Wiki", "w", "https://w.example/?q={searchTerms}"]);
        let back = write(t, id, &value).unwrap();
        for n in [1, 2, 3, 4, 18, 22] {
            assert_eq!(back.text(n), m.text(n));
        }
        assert_eq!([17, 27].map(|n| back.number(n)), [17, 27].map(|n| m.number(n)));
        // From another app. It's one that a person added, so it can be used.
        let back = write(t, id, &json!({"keyword": "w", "url": "https://w.example/"})).unwrap();
        assert_eq!((back.number(27), back.text(1), back.text(10)), (Some(1), None, None));
        for bad in [json!({"keyword": "w"}), json!({"url": "https://w.example/"}), json!({"keyword": "", "url": "https://w.example/"})] {
            assert_eq!(write(t, id, &bad), None, "Chromium would delete it from the account");
        }
    }
}
