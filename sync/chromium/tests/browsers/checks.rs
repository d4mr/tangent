//! Invariants that don't require the other devices to have caught up.
use super::*;
use rusqlite::OptionalExtension;
use tangent_sync::{Contents, record::days, wire::{Blob, Record}};
use tangent_sync_chromium::{Updates, types};

// One history runs on one worker. Direct tests have no collector and stay strict.
thread_local! {
    static NOTES: RefCell<Option<Notes>> = const { RefCell::new(None) };
}

#[derive(Default)]
pub(super) struct Notes {
    pub reported: Vec<String>,
    pub triage: Vec<String>,
}

pub(super) fn run(seed: u64) -> (Result<(), String>, Notes) {
    NOTES.set(Some(Notes::default()));
    let result = std::panic::catch_unwind(|| history(seed)).unwrap_or_else(|why| {
        Err(why.downcast_ref::<String>().cloned().or(why.downcast_ref::<&str>().map(|w| w.to_string())).unwrap_or_else(|| "panic".into()))
    });
    (result, NOTES.take().unwrap())
}

pub(super) fn report(why: String) {
    NOTES.with_borrow_mut(|notes| {
        let Some(notes) = notes else { panic!("{why}") };
        notes.reported.push(why);
    });
}

fn triage(why: String) {
    NOTES.with_borrow_mut(|notes| {
        let Some(notes) = notes else { panic!("{why}") };
        notes.triage.push(why);
    });
}

// The view omits bookmark IDs. Only a pure addition proves that everything
// shown before is still present. Match each occurrence at most once, in order.
pub(super) fn changed(before: &Value, after: &Value, why: String) {
    fn retained(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Array(a), Value::Array(b)) => {
                let mut rest = b.iter();
                a.iter().all(|entry| rest.any(|other| retained(entry, other)))
            }
            (Value::Object(a), Value::Object(b)) => a.iter().all(|(k, v)| b.get(k).is_some_and(|w| retained(v, w))),
            _ => a == b,
        }
    }
    if retained(before, after) { report(why); } else { triage(why); }
}

// A known failure still counts. Name its owner only for this check and victim.
pub(super) const KNOWN: &[(u64, &str, &str, &str)] = &[];

pub(super) fn known(seed: u64, failure: &str) -> Option<&'static str> {
    KNOWN.iter().find_map(|&(s, owner, check, victim)| {
        (s == seed && failure.starts_with(&format!("{check} {victim}-"))).then_some(owner)
    })
}

#[derive(Default)]
pub(super) struct Checks {
    pub step: usize,
    pub dice: Option<Dice>,
    pub removed: BTreeSet<String>,
    pub owed: BTreeSet<String>,
    victims: BTreeSet<String>,
    copies: Vec<Contents>,
    addresses: BTreeMap<String, String>,
    default: Option<String>,
    checked: BTreeSet<Vec<u8>>,
}

impl Checks {
    pub fn removing(&mut self, e: &Engine, of: &str, p: &Profile, root: &str) {
        for child in p.below(root) {
            let hash = Type::Bookmarks.hash(&child);
            // A copied link can leave before the destination has a tracker row.
            // The UUID still has the name it received when joining on this Mac.
            let name = mapping(e, of, Type::Bookmarks, &hash).or_else(|| {
                e.db().prepare_cached("SELECT name FROM app_renamed WHERE local = ?").unwrap()
                    .query_row([&child], |r| r.get(0)).optional().unwrap()
            });
            self.victims.insert(name.unwrap_or(child));
        }
    }

    pub fn sample(&mut self) -> bool {
        self.dice.as_mut().is_some_and(|d| d.roll(20) == 0)
    }

    pub fn compare(&self, of: &str, full: Result<Updates, Error>, actual: &Result<Updates, Error>) {
        // The order of unrelated entities depends on the hash table seed.
        // Deliberate damage to an unrelated row can prevent a full read altogether.
        if full == Err(Error::Unreadable) { return; }
        let sorted = |u: &Updates| {
            let mut entities = u.entities.clone();
            entities.sort_by(|a, b| a.hash.cmp(&b.hash));
            let mut spaces = u.needs_spaces.clone();
            spaces.sort();
            (u.number, entities, u.needs_favorites, spaces)
        };
        if full.as_ref().map(sorted) != actual.as_ref().map(sorted) {
            report(format!("step {} incremental bookmarks in {of} differ from a full read", self.step));
        }
    }
}

impl Browser {
    pub(super) fn check_profiles(&self) {
        let app = &self.profiles[APP];
        for id in self.checks.removed.difference(&self.checks.owed) {
            // A local removal stays in the recorder until its commit is confirmed.
            let hash = entry_hash(Type::Profiles, id);
            if app.parts[&Type::Profiles].entries.get(&hash).is_some_and(|e| e.contents.is_none() && e.sent < e.changes) {
                continue;
            }
            let db = self.engine.as_ref().unwrap().db();
            static LEFT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                tangent_sync_chromium::bridge::PROFILE_TABLES.map(|t| format!("SELECT '{t}' FROM {t} WHERE profile = ?1"))
                    .join(" UNION ALL ") + " LIMIT 1"
            });
            let mut query = db.prepare_cached(&LEFT).unwrap();
            if let Some(table) = query.query([id]).unwrap().next().unwrap() {
                report(format!("profile cleanup {id} at step {} still in {}", self.checks.step, table.get::<_, String>(0).unwrap()));
            }
        }
    }
}


impl Browser {
    // Section 8. Record the actual children before closing the profile or space. A later
    // account tree can already have another child in the same place.
    pub(super) fn witness(&mut self, t: Type, id: &str) {
        for (of, p) in &self.profiles {
            let roots = if t == Type::Profiles && of == id {
                let mut roots = vec![BAR.into(), OTHER.into()];
                roots.extend(p.own("tangent.favorites", None));
                roots
            } else if t == Type::Spaces {
                p.own("tangent.space_uuid", Some(id)).into_iter().collect()
            } else { continue };
            for root in roots {
                for m in p.children(&root) {
                    if meta(m, "tangent.root").is_none() {
                        self.checks.removing(self.engine.as_ref().unwrap(), of, p, &field(m, 10));
                    }
                }
            }
        }
    }

    pub(super) fn sync(&mut self, net: &Net, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
        let engine = self.engine.as_mut().unwrap();
        let (start, sent) = (net.0.borrow().tried.len(), net.0.borrow().sent.len());
        let result = engine.sync(net, now);
        if self.checks.dice.is_some() {
            self.checks.step += 1;
            self.checks.writes(engine, APP, None, false);
            let server = net.0.borrow();
            for (_, _, records) in &server.tried[start..] {
                for r in records {
                    // Section 5.3 permits retransmitting the exact record that won a conflict.
                    if !self.checks.checked.contains(&r.sealed.0) && !server.sent[..sent].iter().any(|batch| batch.contains(r)) {
                        report(format!("step {} upload without a recorded edit: {:?}", self.checks.step, open(engine, r)));
                    }
                }
            }
        }
        result
    }
}

fn mapping(e: &Engine, of: &str, t: Type, hash: &str) -> Option<String> {
    e.db().prepare_cached("SELECT name FROM app_shown WHERE profile=? AND part=? AND local=?").unwrap()
        .query_row([of, t.part(), hash], |r| r.get(0)).optional().unwrap()
}

fn open(e: &Engine, r: &Record) -> Option<Contents> {
    Contents::open(r, &e.session().account.0, &e.session().master).ok()
}

impl Checks {
    // Observe writes in their transaction, including two writes to one name in a single
    // batch. A rolled back edit leaves no evidence. The device's clock isn't an edit ID.
    pub fn attach(&self, e: &Engine) {
        if self.dice.is_none() { return; }
        e.db().execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS edits(id, kind, before, after);
             CREATE TEMP TRIGGER IF NOT EXISTS wrote BEFORE INSERT ON items WHEN new.waiting BEGIN
               INSERT INTO edits VALUES(new.id, new.kind, (SELECT sealed FROM items WHERE id=new.id), new.sealed);
             END;
             CREATE TEMP TRIGGER IF NOT EXISTS joined AFTER UPDATE OF time ON items WHEN new.time <= 0 BEGIN
               INSERT INTO edits VALUES(new.id, new.kind, NULL, new.sealed);
             END;"
        ).unwrap();
    }

    // Live addresses are written first. A deletion later in the same batch
    // can swap their account names, so read each live edit's name before committing.
    pub fn address_batch(&mut self, e: &Engine, of: &str, part: &Part, changes: &[(String, u64)]) {
        if self.dice.is_none() { return; }
        for (hash, _) in changes {
            if let Some(m) = &part.entries[hash].contents {
                let name = mapping(e, of, Type::Addresses, hash).unwrap_or_else(|| field(m, 15));
                self.addresses.insert(hash.clone(), name);
            }
        }
    }

    // Updates can publish a choice made while the engine was still local.
    // Read the receipt before that same operation clears it.
    pub fn waiting_default(&mut self, e: &Engine, of: &str) {
        if self.dice.is_none() { return; }
        self.default = e.db().prepare_cached(
            "SELECT tab FROM app_shown WHERE profile = ? AND part = 'preferences' AND tab IS NOT NULL"
        ).unwrap().query_row([of], |r| r.get(0)).optional().unwrap();
    }

    pub fn writes(&mut self, e: &Engine, of: &str, store: Option<(Type, &Part)>, joining: bool) {
        if self.dice.is_none() { return; }
        let mut query = e.db().prepare_cached("SELECT id, kind, before, after FROM edits").unwrap();
        let mut rows = query.query([]).unwrap();
        let mut any = false;
        while let Some(row) = rows.next().unwrap() {
            any = true;
            let mut r = Record { id: Bytes(row.get(0).unwrap()), days: days(&row.get::<_, String>(1).unwrap()), sealed: Blob(row.get(3).unwrap()) };
            let new = open(e, &r).unwrap();
            if let Some(value) = &new.value {
                let key = &new.key;
                let valid = match key.kind.as_str() {
                    "space" => reference(e, "", "profile", &value["profile"]),
                    "card" => reference(e, &key.profile, "address", &value["address"]),
                    "setting" if key.name == "default-search" => reference(e, &key.profile, "search", value),
                    _ => true,
                };
                if !valid {
                    report(format!("step {} unresolved account reference in {new:?}", self.step));
                }
            }
            self.checked.insert(std::mem::take(&mut r.sealed.0));
            let old = row.get::<_, Option<Vec<u8>>>(2).unwrap().and_then(|bytes| { r.sealed = Blob(bytes); open(e, &r) });
            if joining && matches!(new.key.kind.as_str(), "password" | "card") && !new.deleted {
                let mut value = new.value.clone().unwrap();
                let copy = copy_key(e, new.key.clone(), &mut value);
                self.copies.push(Contents::new(copy, new.time, value));
            }
            if !self.reason(e, of, store, joining, old.as_ref(), &new) {
                // The write itself proves loss only when it replaces a live entry.
                let check = match (new.deleted, store.map(|s| s.0)) {
                    (false, _) => "unexplained edit",
                    (true, Some(Type::Profiles)) => "profile cascade",
                    (true, Some(Type::Spaces)) => "space cascade",
                    (true, _) if old.as_ref().is_some_and(|o| o.deleted) => "repeat deletion",
                    _ => "unexplained deletion",
                };
                let why = format!("{check} {} at step {} in {of}, was {old:?}, now {new:?}", new.key.name, self.step);
                match (new.deleted, old) {
                    (true, Some(o)) if !o.deleted => panic!("{why}"),
                    (true, None) => triage(why),
                    _ => report(why),
                }
            }
        }
        self.addresses.clear();
        self.default = None;
        if any { e.db().prepare_cached("DELETE FROM edits").unwrap().execute([]).unwrap(); }
    }

    fn reason(&mut self, e: &Engine, of: &str, store: Option<(Type, &Part)>, joining: bool, old: Option<&Contents>, new: &Contents) -> bool {
        let key = &new.key;
        if new.deleted {
            if !key.profile.is_empty() && e.get(&Key::new("profile", "", &key.profile)).ok().flatten().is_some_and(|p| p.deleted) {
                return true; // 5.3 also covers records that arrive after profile deletion
            }
            if key.kind == "item" && self.victims.contains(&key.name) { return true; }
            if key.kind == "visit" && let Some(v) = old {
                // The history can damage a different deletion. Read each independently
                // without asking the engine to download the account on our behalf.
                let mut query = e.db().prepare_cached(
                    "SELECT id, sealed FROM items WHERE kind = 'visits-deleted' AND profile = ? AND NOT gone"
                ).unwrap();
                return query.query_map([&key.profile], |r| Ok(Record {
                    id: Bytes(r.get(0)?), days: days("visits-deleted"), sealed: Blob(r.get(1)?),
                })).unwrap().any(|r| open(e, &r.unwrap()).is_some_and(|mut d| {
                    // Only the deleting Mac's own visits share its uncorrected wall clock.
                    let device = e.session().device.id.text();
                    if v.value.as_ref().is_some_and(|visit| visit["device"] == device)
                        && d.value.as_ref().is_some_and(|rule| rule["url"].is_string() && rule["from"].is_null() && rule["to"].is_null()) {
                        let mut cutoff = e.db().prepare_cached(
                            "SELECT cutoff FROM app_visit_cutoffs WHERE profile=? AND shared=? AND device=? AND name=? AND time=?"
                        ).unwrap();
                        let args = rusqlite::params![of, key.profile, device, d.key.name, d.time];
                        if let Some(at) = cutoff.query_row(args, |r| r.get(0)).optional().unwrap() {
                            d.time = at;
                        }
                    }
                    tangent_sync::visit_deleted(v, &[d])
                }));
            }
        }
        if old.is_some_and(|o| o.value == new.value && o.deleted == new.deleted) && store.is_none() {
            return true; // the join was compared, only its time changed
        }
        let kind = key.kind.as_str();
        if matches!(kind, "password" | "card") && !new.deleted {
            if self.copies.iter().any(|c| c.key == *key && c.value == new.value) { return true; }
        }
        // A reference can resolve after its owner or change during address deduplication.
        if let (Some(a), Some(b)) = (old.and_then(|o| o.value.as_ref()), new.value.as_ref()) {
            if kind == "card" && without_address(a) == without_address(b) && a["address"] != b["address"]
                && reference(e, &key.profile, "address", &b["address"]) { return true; }
        }
        if kind == "setting" && key.name == "default-search" && let Some(local) = &self.default {
            let target = mapping(e, of, Type::SearchEngines, &Type::SearchEngines.hash(local));
            return target.is_some() && target.as_deref() == new.value.as_ref().and_then(Value::as_str);
        }
        let Some((t, part)) = store else { return false };
        if !t.kinds().contains(&kind) { return false; }
        let name = t.name(key);
        // A copied bookmark and its former local UUID can name the same record.
        // Require one pending entry to account for the entire edit.
        let mut unexplained = None;
        for (hash, entry) in &part.entries {
            if !joining && entry.changes == entry.sent { continue; }
            let matches = if t == Type::Addresses && !joining && !new.deleted {
                self.addresses.get(hash) == Some(&name)
            } else {
                mapping(e, of, t, hash).as_deref() == Some(&name)
            };
            let Some(m) = &entry.contents else {
                if new.deleted && matches && !entry.retired { return true; }
                continue;
            };
            if new.deleted { continue; }
            let mut value = fields(t, m);
            if joining && matches!(kind, "password" | "card") {
                let mut copy = value.clone();
                let local = types::name(t, m, "").unwrap();
                let id = copy_key(e, t.key(&key.profile, &local), &mut copy);
                if id == *key {
                    value = copy;
                } else if !matches { continue; }
            } else if !matches { continue; }
            let before = entry.before.as_ref().filter(|_| !joining).map(|m| fields(t, m));
            let a = old.and_then(|o| o.value.clone()).map(|v| t.wrap(v, key)).unwrap_or_default();
            let b = t.wrap(new.value.clone().unwrap(), key);
            let changed = |f: &String| {
                if a[f] == b[f] { return true; }
                if f == "profile" && t == Type::Bookmarks { return b[f] == mapping(e, APP, Type::Profiles, &entry_hash(Type::Profiles, of)).unwrap_or_default(); }
                if !a.is_null() && before.as_ref().is_some_and(|v| v[f] == value[f]) && !f.starts_with("x-") { return false; }
                match (t, f.as_str()) {
                    (Type::Bookmarks, "parent") => parent(e, of, &field(m, 14)) == b[f],
                    (Type::Spaces, "profile") => mapping(e, APP, Type::Profiles, &entry_hash(Type::Profiles, value[f].as_str().unwrap())).as_deref() == b[f].as_str(),
                    (Type::Payments, "address") => reference(e, &key.profile, "address", &b[f]),
                    (Type::Preferences, "") if key.name == "default-search" => b[f] == value[f] || reference(e, &key.profile, "search", &b[f]),
                    (Type::Visits, "device") => {
                        let device = e.session().device.id.text();
                        let local = field(m, 2);
                        let restored = types::id_from(&[&device, "before"]);
                        let here = ["".into(), format!("tangent-restore:{restored}"), restored, tangent_sync_chromium::cache_guid(e)];
                        b[f] == if here.contains(&local) { device } else { local }
                    },
                    (Type::Forms, "x-chromium-first") => b[f] == a["used"] || b[f] == value[f],
                    _ => b[f] == value[f],
                }
            };
            let diff: Vec<_> = b.as_object().unwrap().keys().chain(a.as_object().into_iter().flatten().map(|(k, _)| k)).filter(|f| !changed(f)).collect();
            if diff.is_empty() { return true; }
            unexplained = Some(format!("step {} unexplained {diff:?} of {key:?}, model {before:?} -> {value}, account {a} -> {b}", self.step));
        }
        if let Some(why) = unexplained {
            report(why);
            return true; // already diagnosed this edit, no generic message as well
        }
        false
    }
}

fn without_address(v: &Value) -> Value {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("address");
    v
}

fn reference(e: &Engine, profile: &str, kind: &str, v: &Value) -> bool {
    v.is_null() || v.as_str().is_some_and(|name| kind == "search" && tangent_sync::record::is_built_in(name) || e.has(&Key::new(kind, profile, name)).unwrap())
}

fn fields(t: Type, m: &Message) -> Value {
    let mut value = types::read(t, m);
    if t == Type::Bookmarks {
        value["title"] = json!(m.text(11));
        value["url"] = json!(m.text(1));
        value["type"] = json!(if m.number(15) == Some(1) { "link" } else { "folder" });
        value["icon"] = json!(meta(m, "tangent.icon"));
        value["order"] = json!(to_order(&bytes(m)));
        value["parent"] = json!(m.text(14));
    }
    value
}

fn parent(e: &Engine, of: &str, id: &str) -> Value {
    if id == BAR { return json!("bar"); }
    if id == OTHER { return json!("bookmarks"); }
    let name = mapping(e, of, Type::Bookmarks, &Type::Bookmarks.hash(id)).unwrap_or_else(|| id.into());
    if name == "=favorites" { return json!("favorites"); }
    if let Some(space) = name.strip_prefix("=space:") {
        return json!(format!("space:{}", mapping(e, APP, Type::Spaces, &entry_hash(Type::Spaces, space)).unwrap()));
    }
    json!(format!("item:{name}"))
}

// Section 5.5. A racing join can produce a copy later, on the download.
fn copy_key(e: &Engine, mut key: Key, value: &mut Value) -> Key {
    let password = key.kind == "password";
    let mut names = vec![];
    let fields: &[&str] = if password {
        names.push(key.name.clone());
        &["password", "note"]
    } else {
        &["number", "holder", "month", "year", "nickname"]
    };
    names.extend(fields.iter().map(|f| value[f].as_str().unwrap_or_default().to_string()));
    let hex = Key::of("copy", &key.profile, &names.iter().map(String::as_str).collect::<Vec<_>>()).id(&e.session().master).hex();
    key.name = if password {
        let mut parts: Vec<_> = key.name.split('\n').map(String::from).collect();
        parts[2].push_str(&format!(" (copy {})", &hex[..4]));
        value["user"] = json!(parts[2]);
        parts.join("\n")
    } else {
        [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
    };
    key
}

/// Seed 41116. Starting over drops a local removal before the account heard
/// of it. The older list can retire local store receipts, never account records.
#[test]
fn an_older_profile_list_rejoins_without_deleting_or_doubling_the_bookmark() {
    let mut two = places::Two::with_work();
    two.act(0, |b| {
        let id = b.new_profile("School");
        b.profiles.get_mut(&id).unwrap().add(&new_id(), BAR, 0, Some("https://school.example/"), "reading");
    });
    let before = two.settle();
    let id = two.id(0, Type::Profiles, "School");
    let b = &mut two.browsers[0];
    let engine = b.engine.as_ref().unwrap();
    let shared = b.bridge.shared(engine, "profile", &id).unwrap().unwrap();
    let key = Key::new("profile", "", &shared);
    let original = engine.get(&key).unwrap().unwrap();
    assert!(!original.deleted);
    b.drop_profile(&id);
    b.profiles.get_mut(APP).unwrap().parts.get_mut(&Type::Profiles).unwrap().number = None;
    b.store();
    b.crash();
    two.round(0, Type::Profiles);
    let b = &two.browsers[0];
    let engine = b.engine.as_ref().unwrap();
    assert_eq!(engine.get(&key).unwrap(), Some(original));
    assert!(!b.bridge.joined(engine, &id, Type::Bookmarks.part()).unwrap());
    assert_eq!(two.settle(), before);
}

#[test]
fn dragging_either_adjacent_space_preserves_the_stationary_key() {
    for moved in [0, 1] {
        let mut two = places::Two::with_work();
        two.act(0, |b| {
            let t = Type::Spaces;
            let before = b.all(t);
            b.insert(t, &before[moved].0, 1 - moved);
            let after = b.all(t);
            assert_eq!(after[moved], before[1 - moved]);
            assert_eq!(after[1 - moved].0, before[moved].0);
            assert_ne!(after[1 - moved].1["order"], before[moved].1["order"]);
        });
    }
}
