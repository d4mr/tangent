//! One recorder and an account that can change independently of it.
use super::*;
use memory::START;
use tangent_sync_chromium::{Committed, cache_guid, types};

const PROFILE: &str = "10000000-0000-4000-8000-000000000001";
const ADDRESS: &str = "20000000-0000-4000-8000-000000000002";
const CARD: &str = "card\n50000000-0000-4000-8000-000000000001";
const OTHERS: &str = "20000000-0000-4000-8000-000000000003";
const ENGINE: &str = "60000000-0000-4000-8000-000000000001";
const DEFAULT: &str = "setting\ndefault-search";
const SPACE: &str = "30000000-0000-4000-8000-000000000001";

fn catalog_entry(t: Type, id: &str, value: Value, time: i64) -> Entity {
    let contents = types::write(t, id, &value).unwrap();
    Entity { hash: entry_hash(t, id), contents, time, version: -1, ..Entity::default() }
}

fn start_catalog(bridge: &mut Bridge, engine: &mut Engine, now: i64) {
    let home = catalog_entry(Type::Profiles, PROFILE, json!({"title":"Home"}), now);
    for (t, entries) in [(Type::Profiles, vec![home]), (Type::Spaces, vec![])] {
        assert!(!bridge.start(engine, "", t, None).unwrap());
        bridge.commit(engine, "", t, entries, now).unwrap();
        bridge.join(engine, &[""], now).unwrap();
        bridge.updates(engine, "", t).unwrap();
    }
}

struct Store {
    engine: Engine,
    bridge: Bridge,
    net: Net,
    other: Engine,
    profile: Profile,
    /// What the account calls it.
    shared: String,
    t: Type,
    key: Key,
    hash: String,
}

impl Store {
    fn new(t: Type) -> Store {
        Self::with_db(t, Connection::open_in_memory().unwrap())
    }

    fn with_db(t: Type, db: Connection) -> Store {
        let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::from_bytes(1, random()), old: Vec::new() };
        let other = Session { device: Device::new("other"), ..session.clone() };
        let other = Engine::open(Connection::open_in_memory().unwrap(), other, choice()).unwrap();
        let mut engine = Engine::open(db, session, choice()).unwrap();
        let mut bridge = Bridge::open(&mut engine, "test", "1").unwrap();
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let sync = |engine: &mut Engine| memory::sync(engine, &net, &|| START).unwrap();
        sync(&mut engine);
        start_catalog(&mut bridge, &mut engine, START);
        sync(&mut engine);
        assert!(!bridge.start(&mut engine, PROFILE, t, None).unwrap());
        bridge.commit(&mut engine, PROFILE, t, vec![], START).unwrap();
        bridge.join(&mut engine, &[PROFILE], START).unwrap();
        sync(&mut engine);
        let name = match t {
            Type::Passwords => "https://a.example/\nhttps://a.example/login\nuser\n\n",
            Type::Forms => "q\ntext",
            Type::ExtensionData => "ext\nkey",
            Type::Addresses | Type::Bookmarks | Type::Visits => ADDRESS,
            Type::Preferences => "setting\nx-chromium.s0",
            Type::ProtectedPreferences => "permission\nx-chromium.file-system-write-guard\nhttps://a.example\n*",
            Type::Payments => CARD,
            Type::Extensions => "abcdefghijklmnopabcdefghijklmnop",
            Type::Words => "tangent",
            Type::SearchEngines => ENGINE,
            Type::VisitDeletions | Type::Spaces | Type::Profiles => unreachable!(),
        };
        let shared = bridge.shared(&engine, "profile", PROFILE).unwrap().unwrap();
        let key = t.key(if t == Type::Bookmarks { "" } else { &shared }, name);
        let hash = t.hash(&types::tag(t, name, &Message::default()));
        let mut store = Store { engine, bridge, net, other, profile: Profile::default(), shared, t, key, hash };
        store.give();
        store
    }

    fn new_space(&mut self, at: i64) {
        let entry = catalog_entry(Type::Spaces, SPACE, json!({"title":"New","profile":PROFILE}), at);
        self.bridge.commit(&mut self.engine, "", Type::Spaces, vec![entry], at).unwrap();
    }

    /// Goes on with another store of this profile.
    fn turn_to(&mut self, t: Type, name: &str) {
        (self.t, self.key, self.hash) = (t, t.key(&self.shared, name), t.hash(&types::tag(t, name, &Message::default())));
    }

    /// Starts this store, with what the browser has in it already.
    fn join(&mut self, at: i64) {
        assert!(!self.start().unwrap());
        self.part().start_over(Some(at));
        self.commit(at);
        self.finish_joining(at);
    }

    fn part(&mut self) -> &mut Part {
        self.profile.parts.entry(self.t).or_default()
    }

    fn start(&mut self) -> Result<bool, Error> {
        let stored = self.part().number;
        self.bridge.start(&mut self.engine, PROFILE, self.t, stored)
    }

    fn restart(&mut self) {
        let t = self.t;
        self.part().disconnect(t, true);
        self.bridge = Bridge::open(&mut self.engine, "test", "1").unwrap();
        assert!(self.start().unwrap());
    }

    /// The sync database can't go on from what the browser has, so its data is new to the account again (5.5).
    fn join_again(&mut self, at: i64) {
        assert!(!self.start().unwrap());
        self.part().start_over(Some(at));
        self.commit(at);
        let early = self.bridge.join(&mut self.engine, &[PROFILE], at);
        assert!(early.is_err(), "this database may know an older account, so all of it comes first");
        self.finish_joining(at);
    }

    fn finish_joining(&mut self, at: i64) {
        self.net.0.borrow_mut().now = at;
        memory::sync(&mut self.engine, &self.net, &|| at).unwrap();
        self.bridge.join(&mut self.engine, &[PROFILE], at).unwrap();
        self.give();
        memory::sync(&mut self.engine, &self.net, &|| at).unwrap();
        self.give();
    }

    /// The versions of this entry that the bridge still knows.
    fn bases(&self) -> Vec<i64> {
        let mut rows = self.engine.db().prepare("SELECT version FROM app_bases WHERE local = ? ORDER BY version").unwrap();
        rows.query_map([&self.hash], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    fn version(&self) -> i64 {
        self.profile.parts[&self.t].entries[&self.hash].version
    }

    fn edit(&mut self, at: i64, value: Option<&Value>) {
        CLOCK.set(at);
        let hash = self.hash.clone();
        if let Some(value) = value {
            let m = types::write(self.t, &self.t.name(&self.key), &self.t.wrap(value.clone(), &self.key)).unwrap();
            self.part().put(hash, m);
        } else {
            let t = self.t;
            self.part().delete(t, &hash);
        }
    }

    fn arrive(&mut self, at: i64, value: Option<Value>) {
        self.net.0.borrow_mut().now = at;
        memory::sync(&mut self.other, &self.net, &|| at).unwrap();
        if let Some(value) = value {
            self.other.replace(self.key.clone(), value, at).unwrap();
        } else {
            self.other.delete(self.key.clone(), at).unwrap();
        }
        memory::sync(&mut self.other, &self.net, &|| at).unwrap();
        memory::sync(&mut self.engine, &self.net, &|| at).unwrap();
    }

    fn backup(&self) -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        let copy = rusqlite::backup::Backup::new(self.engine.db(), &mut db).unwrap();
        assert_eq!(copy.step(-1).unwrap(), rusqlite::backup::StepResult::Done);
        drop(copy);
        db
    }

    fn restore(&mut self, db: Connection) {
        self.engine = Engine::open(db, self.engine.session().clone(), choice()).unwrap();
        self.bridge = Bridge::open(&mut self.engine, "test", "1").unwrap();
    }

    fn give(&mut self) {
        self.give_during(|_| ());
    }

    /// The person does something while the updates are on their way.
    fn give_during(&mut self, act: impl FnOnce(&mut Profile)) {
        let updates = self.bridge.updates(&mut self.engine, PROFILE, self.t).unwrap();
        act(&mut self.profile);
        let number = self.part().number;
        self.part().number = updates.number.or(number);
        self.profile.update(self.t, updates.entities);
    }

    /// The next updates stop at this fault, and Chromium hears of none.
    fn fail(&mut self, fault: &str) {
        self.engine.db().execute_batch(fault).unwrap();
        assert!(self.bridge.updates(&mut self.engine, PROFILE, self.t).is_err());
        self.engine.db().execute_batch("DROP TRIGGER temp.fault").unwrap();
    }

    fn fetch(&mut self, at: i64) -> (Vec<(String, u64)>, Committed) {
        let t = self.t;
        self.part().no_icon.clear();
        let changes = self.part().fetch(t).0;
        let entities = changes.iter().map(|(h, _)| self.part().entity(h)).collect();
        let done = self.bridge.commit(&mut self.engine, PROFILE, t, entities, at).unwrap();
        (changes, done)
    }

    fn commit(&mut self, at: i64) {
        assert!(self.round(at).is_empty());
    }

    /// Returns what can't be stored yet.
    fn round(&mut self, at: i64) -> Vec<String> {
        let t = self.t;
        let (changes, done) = self.fetch(at);
        let later = done.later.clone();
        self.part().confirm(t, changes, done);
        later
    }

    fn check(&mut self, field: &str, value: &Value) {
        let record = self.engine.get(&self.key).unwrap().unwrap();
        assert_eq!(record.value.as_ref().map(|v| &v[field]), Some(value), "account");
        self.give();
        let m = self.profile.parts[&self.t].entries[&self.hash].contents.as_ref().unwrap();
        assert_eq!(&types::read(self.t, m)[field], value, "browser");
    }
}

#[test]
fn the_marker_can_advance_past_an_unsent_edit() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first","tel":"1"})));
    s.give();
    let version = s.profile.parts[&s.t].entries[&s.hash].version;
    s.arrive(START + 2, Some(json!({"name":"first","tel":"2"})));
    assert!(s.part().changes().is_empty());
    s.edit(START + 3, Some(&json!({"name":"second","tel":"1"})));
    s.give();
    s.restart();
    assert!(s.part().number.unwrap() > version);
    assert_eq!(s.profile.parts[&s.t].entries[&s.hash].version, version);
    s.commit(START + 4);
    s.check("name", &json!("second"));
    s.check("tel", &json!("2"));
}

#[test]
fn an_old_backup_loses_but_the_edit_can_be_restored() {
    let mut s = Store::new(Type::Passwords);
    s.arrive(START + 1, Some(json!({"password":"first"})));
    s.give();
    s.edit(START + 2, Some(&json!({"password":"mine"})));
    let backup = s.profile.clone();
    s.arrive(START + 3, Some(json!({"password":"theirs"})));
    s.profile = backup;
    s.restart();
    s.commit(START + DAY);
    s.check("password", &json!("theirs"));
    assert_eq!(s.engine.lost_edits().unwrap()[0].value.as_ref().unwrap()["password"], "mine");
}

#[test]
fn a_deletion_tied_with_an_unseen_edit_loses() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first"})));
    s.give();
    s.edit(START + 2, None);
    s.arrive(START + 2, Some(json!({"name":"theirs"})));
    s.give();
    s.commit(START + 3);
    s.check("name", &json!("theirs"));
}

#[test]
fn a_later_edit_before_sync_restarts_survives_a_lost_update() {
    let mut s = Store::new(Type::Bookmarks);
    CLOCK.set(START + 1);
    s.profile.add(ADDRESS, BAR, 0, None, "first");
    s.commit(START + 1);
    let stored = s.profile.clone();
    let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
    value["title"] = json!("theirs");
    s.arrive(START + 2, Some(value));
    s.give();
    s.profile = stored;
    CLOCK.set(START + 3);
    s.profile.change(ADDRESS, |mut m| { m.set(11, "mine"); m });
    s.restart();
    s.commit(START + 4);
    s.give();
    assert_eq!(s.profile.mark(ADDRESS).unwrap().text(11), Some("mine"));
}

#[test]
fn the_clock_is_corrected_once_and_bounded_by_commit() {
    for (wall, expected) in [(START + DAY + 2, START + 2), (START + 3 * DAY, START + 5)] {
        let mut s = Store::new(Type::ExtensionData);
        memory::sync(&mut s.engine, &s.net, &|| START + DAY).unwrap();
        s.edit(wall, Some(&json!({"data":"mine"})));
        s.commit(START + DAY + 5);
        assert_eq!(s.engine.get(&s.key).unwrap().unwrap().time, expected);
    }
}

#[test]
fn a_clock_set_back_still_replaces_the_version_on_screen() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first"})));
    s.give();
    s.edit(START - DAY, Some(&json!({"name":"mine"})));
    s.commit(START + 8);
    assert_eq!(s.engine.get(&s.key).unwrap().unwrap().time, START + 2);
    s.check("name", &json!("mine"));
}

#[test]
fn deleting_after_a_lost_commit_answer_stays_deleted() {
    for t in [Type::Bookmarks, Type::Passwords] {
        let mut s = Store::new(t);
        CLOCK.set(START + 1);
        if t == Type::Bookmarks {
            s.profile.add(ADDRESS, BAR, 0, None, "first");
        } else {
            s.edit(START + 1, Some(&json!({"password":"mine"})));
        }
        s.fetch(START + 2);
        s.restart();
        s.edit(START + 3, None);
        assert_eq!(s.part().changes().len(), 1, "{t:?} dropped the deletion");
        s.commit(START + 4);
        s.give();
        assert!(s.engine.get(&s.key).unwrap().unwrap().deleted);
        assert_eq!(s.part().live().count(), 0);
    }
}

/// The file came from a backup, or a new version of the app couldn't use the one before. Every kind goes on, with what either side has.
#[test]
fn an_older_or_empty_database_joins_again() {
    for (t, empty) in [(Type::Addresses, false), (Type::Addresses, true), (Type::Passwords, false), (Type::Passwords, true)] {
        let field = if t == Type::Passwords { "password" } else { "name" };
        let mut s = Store::new(t);
        let backup = s.backup();
        s.arrive(START + 1, Some(json!({field:"first"})));
        s.give();
        s.edit(START + 2, Some(&json!({field:"mine"})));
        s.commit(START + 2);
        memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
        s.restore(if empty { Connection::open_in_memory().unwrap() } else { backup });
        if empty {
            memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
            start_catalog(&mut s.bridge, &mut s.engine, START + 2);
        }
        s.join_again(START + 3);
        s.check(field, &json!("mine"));
        assert_eq!((s.part().live().count(), s.engine.lost_edits().unwrap().len()), (1, 0), "{t:?} {empty}");
        s.edit(START + 4, Some(&json!({field:"after"})));
        s.commit(START + 4);
        s.check(field, &json!("after"));
    }
}

/// Joining sends it as an edit from then, not from whenever the next sync is.
#[test]
fn what_was_just_joined_can_be_changed_at_once() {
    for (t, field) in [(Type::Passwords, "password"), (Type::Addresses, "name")] {
        for (edited, synced) in [(START + 10, START + 20), (START - DAY, START + 20), (START + 10, START + 5)] {
            let mut s = Store::new(t);
            s.part().number = None;
            assert!(!s.start().unwrap());
            s.edit(START + 1, Some(&json!({field:"first"})));
            s.commit(START + 2);
            s.bridge.join(&mut s.engine, &[PROFILE], START + 3).unwrap();
            s.key = s.engine.list(t.part(), &s.shared).unwrap().remove(0).key;
            s.give();
            s.edit(edited, Some(&json!({field:"mine"})));
            s.net.0.borrow_mut().now = synced;
            memory::sync(&mut s.engine, &s.net, &|| synced).unwrap();
            s.commit(START + 30);
            s.check(field, &json!("mine"));
            assert_eq!(s.engine.get(&s.key).unwrap().unwrap().time, edited.max(START + 4), "{t:?}");
            assert_eq!(s.engine.lost_edits().unwrap().len(), 0);
        }
    }
}

/// Its 400 days count from when it was last used (section 8), not from when that was written down.
#[test]
fn the_time_of_a_form_is_its_last_use() {
    let mut s = Store::new(Type::Forms);
    s.edit(START + 500_000, Some(&json!({"used":START + 1000})));
    s.commit(START + 500_000);
    assert_eq!(s.engine.get(&s.key).unwrap().unwrap().time, START + 1000);
}

#[test]
fn confirmation_requires_a_media_flush() {
    let s = Store::new(Type::Passwords);
    let pragma = |name| s.engine.db().pragma_query_value(None, name, |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(pragma("synchronous"), 2);
    assert_eq!(pragma("fullfsync"), 1);
}

#[derive(Debug)]
struct Action {
    at: i64,
    value: Option<Value>,
}

// An independent history of one item. A local change races a change already uploaded elsewhere.
// Neither the version the bridge chooses nor the browsers' agreement determines the answer.
pub(super) fn history(seed: u64) {
    let mut dice = Dice(seed ^ 0xf071_8132);
    let t = [Type::Passwords, Type::ExtensionData, Type::Addresses, Type::Forms][dice.roll(4)];
    let mut s = Store::new(t);
    let field = match t {
        Type::Passwords => "password",
        Type::ExtensionData => "data",
        Type::Addresses => "name",
        Type::Forms => "used",
        _ => unreachable!(),
    };
    let action = |at, label: &str, delete: bool| Action {
        at,
        value: (!delete).then(|| if t == Type::Forms { json!({"used":at}) } else { json!({field:label}) }),
    };
    let first = action(START + 1, "first", false);
    let mut mine = action(START + 2 + dice.roll(3) as i64, "mine", dice.chance(25.0));
    let theirs = action(START + 3, "theirs", dice.chance(25.0));
    s.arrive(first.at, first.value);
    s.give();
    let before = s.profile.clone();
    let database = dice.chance(20.0).then(|| s.backup());
    let skew = (dice.roll(5) as i64 - 2) * DAY;
    if t == Type::Forms && mine.value.is_some() {
        mine.value = Some(json!({"used":mine.at + skew})); // by this device's clock
    }
    let mode = dice.roll(4);
    if mode == 0 {
        s.part().disconnect(t, false);
    } else if mode == 1 {
        s.part().disconnect(t, true);
    }
    assert!(s.part().changes().is_empty());
    s.edit(mine.at + skew, mine.value.as_ref());
    let backup = s.profile.clone();
    s.arrive(theirs.at, theirs.value.clone());
    match mode {
        0 | 1 => assert!(s.start().unwrap()),
        2 => {
            s.profile = before.clone();
            s.give();
            s.profile = backup;
            s.restart();
        }
        _ => {
            s.give();
            s.restart();
        }
    }
    memory::sync(&mut s.engine, &s.net, &|| theirs.at + skew).unwrap();
    s.commit(START + 10 + skew);
    s.give();
    for _ in 0..3 {
        s.commit(START + 10 + skew);
        s.give();
    }
    assert!(s.part().changes().is_empty(), "{t:?} {mine:?} {theirs:?} never ends");
    let expected = if mine.at > theirs.at { &mine } else { &theirs };
    let wanted = expected.value.as_ref().map(|v| &v[field]);
    let record = s.engine.get(&s.key).unwrap().unwrap();
    let shown = s.part().live().map(|(_, m)| types::read(t, m)[field].clone()).collect::<Vec<_>>();
    assert_eq!(record.value.as_ref().map(|v| &v[field]), wanted, "{t:?} {mine:?} {theirs:?}");
    // Chromium keeps the latest use, even if that's by a clock that was wrong.
    let mine_stays = mine.value.as_ref().filter(|v| t == Type::Forms && wanted.is_some_and(|w| w.as_i64() < v["used"].as_i64()));
    let here = mine_stays.map(|v| &v["used"]).or(wanted);
    if let Some(winner) = here {
        assert!(shown.contains(winner), "{t:?} missing winner {winner} in {shown:?}");
        if shown.len() > 1 {
            checks::report(format!("step recorded conflict: {t:?} extra entries {shown:?}"));
        }
    } else {
        assert!(shown.is_empty(), "{t:?} a deleted entry came back: {shown:?}");
    }
    s.net.0.borrow_mut().now = START + 11;
    memory::sync(&mut s.engine, &s.net, &|| START + 11 + skew).unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 11).unwrap();
    assert_eq!(s.other.get(&s.key).unwrap(), Some(record), "the account must have the winner");
    let lost = s.engine.lost_edits().unwrap();
    if t != Type::Forms && mine.at <= theirs.at && let Some(value) = &mine.value {
        if !lost.iter().any(|c| c.key == s.key && c.value.as_ref().is_some_and(|v| v[field] == value[field])) {
            checks::report(format!("step recorded conflict: {t:?} lost {value}"));
        }
    } else if !lost.is_empty() {
        checks::report(format!("step recorded conflict: {t:?} unexpected lost edits {lost:?}"));
    }
    // The clock changes between recording and committing. A slow clock still replaces the shown
    // version. A fast one cannot put the edit days ahead of the account.
    if t != Type::Forms && wanted.is_some() {
        let fast = dice.chance(50.0);
        let wall = START + 12 + skew + if fast { DAY } else { -DAY };
        let next = json!({field:"after"});
        s.edit(wall, Some(&next));
        s.commit(START + 13 + skew);
        s.check(field, &json!("after"));
        let expected_time = if fast { START + 13 } else { expected.at + 1 };
        let time = s.engine.get(&s.key).unwrap().unwrap().time;
        if time != expected_time {
            checks::report(format!("step recorded clock change: {t:?} time {time}, expected {expected_time}"));
        }
    }
    if let Some(database) = database {
        memory::sync(&mut s.engine, &s.net, &|| START + 14 + skew).unwrap();
        let shown = |s: &mut Store| s.part().live().map(|(_, m)| types::read(t, m)[field].clone()).collect::<Vec<_>>();
        let before = shown(&mut s);
        s.restore(database);
        s.net.0.borrow_mut().now = START + 15;
        s.join_again(START + 15);
        let after = shown(&mut s);
        if after != before {
            checks::changed(&json!(before), &json!(after), format!("step recorded restore: {t:?} {before:?} became {after:?}"));
        }
    }
}

#[test]
fn an_answer_covers_only_the_fetched_sequence() {
    let mut s = Store::new(Type::Addresses);
    s.edit(START + 1, Some(&json!({"name":"first"})));
    let (changes, answer) = s.fetch(START + 2);
    s.edit(START + 3, Some(&json!({"name":"second"})));
    s.part().confirm(Type::Addresses, changes, answer);
    assert_eq!(s.part().changes().len(), 1);
    s.restart();
    s.commit(START + 4);
    s.check("name", &json!("second"));
}

#[test]
fn a_new_edit_does_not_inherit_an_unseen_deletion_time() {
    let mut s = Store::new(Type::Passwords);
    s.arrive(START + 1, Some(json!({"password":"first"})));
    s.give();
    s.edit(START + 2, Some(&json!({"password":"old"})));
    s.arrive(START + 4, None);
    s.give();
    s.restart();
    s.commit(START + 5);
    s.give();
    assert_eq!(s.part().live().count(), 0);
    assert_eq!(s.engine.lost_edits().unwrap()[0].value.as_ref().unwrap()["password"], "old");
}

#[test]
fn losing_an_update_does_not_lose_the_next_address_edit() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first","tel":"1"})));
    s.give();
    let stored = s.profile.clone();
    s.arrive(START + 2, Some(json!({"name":"first","tel":"2"})));
    s.give();
    s.profile = stored;
    s.edit(START + 3, Some(&json!({"name":"second","tel":"1"})));
    s.restart();
    s.commit(START + 4);
    s.check("name", &json!("second"));
    s.check("tel", &json!("2"));
}

#[test]
fn only_what_a_change_can_still_name_is_kept() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first","tel":"1"})));
    s.give();
    let (first, original) = (s.profile.clone(), s.version());
    s.arrive(START + 2, Some(json!({"name":"first","tel":"2"})));
    s.give();
    s.profile = first;
    s.restart();
    assert_eq!(s.bases(), [original], "a crash lost the incoming update");
    s.edit(START + 3, Some(&json!({"name":"second","tel":"1"})));
    s.give();
    s.restart();
    assert!(s.bases().len() == 2 && s.version() == original, "the type went on, but not this entry");
    let waiting = s.profile.clone();
    s.fetch(START + 4);
    s.give();
    assert!(s.bases().contains(&original), "the browser may not have stored the answer");
    s.profile = waiting;
    s.restart();
    s.commit(START + 5);
    s.check("name", &json!("second"));
    s.check("tel", &json!("2"));
    for i in 1..=40 {
        let at = START + 10 * i;
        s.arrive(at, Some(json!({"name":"there","tel":i.to_string()})));
        s.give();
        s.edit(at + 1, Some(&json!({"name":"here","tel":i.to_string()})));
        s.commit(at + 2);
    }
    s.restart();
    s.give();
    assert_eq!(s.bases(), [s.version()], "each start forgets the rest");
    s.edit(START + DAY, None);
    s.commit(START + DAY);
    s.restart();
    s.give();
    assert_eq!(s.bases(), [0; 0], "nothing can name what's gone");
    let rows: i64 = s.engine.db().query_row("SELECT count(*) FROM app_shown WHERE local = ?", [&s.hash], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn an_unconfirmed_bookmark_deletion_keeps_the_live_tab_id() {
    let mut s = Store::new(Type::Bookmarks);
    CLOCK.set(START + 1);
    s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "first");
    s.profile.change(ADDRESS, |m| with_meta(m, "tangent.tab_uuid", "live"));
    s.commit(START + 1);
    let stored = s.profile.clone();
    s.edit(START + 2, None);
    let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
    value["title"] = json!("second");
    s.arrive(START + 3, Some(value));
    s.fetch(START + 4);
    s.profile = stored;
    s.restart();
    s.give();
    let item = s.profile.mark(ADDRESS).unwrap();
    assert_eq!(item.text(11), Some("second"));
    assert_eq!(meta(item, "tangent.tab_uuid").as_deref(), Some("live"));
}

#[test]
fn a_replayed_commit_still_gives_the_next_edit_its_floor() {
    let mut s = Store::new(Type::Addresses);
    s.edit(START + 2, Some(&json!({"name":"first"})));
    s.fetch(START + 3);
    s.restart();
    s.commit(START + 4);
    s.edit(START - DAY, Some(&json!({"name":"second"})));
    s.commit(START + 5);
    s.check("name", &json!("second"));
    assert_eq!(s.engine.get(&s.key).unwrap().unwrap().time, START + 3);
}

/// Nobody knows what the person changed in a file from a backup, so it replaces nothing. Everything else of that kind goes on.
#[test]
fn a_change_in_a_restored_browser_file_replaces_nothing() {
    for deleted in [false, true] {
        let mut s = Store::new(Type::Addresses);
        s.arrive(START + 1, Some(json!({"name":"first","tel":"1"})));
        s.give();
        let before = s.profile.clone();
        s.edit(START + 5, Some(&json!({"name":"mine","tel":"1"})));
        let backup = std::mem::replace(&mut s.profile, before); // it was waiting when the backup was made, and never came here
        s.arrive(START + 2, if deleted { None } else { Some(json!({"name":"first","tel":"2"})) });
        s.give();
        s.restart();
        s.give();
        s.profile = backup;
        s.restart();
        assert!(!s.bases().contains(&s.version()));
        s.profile.parts.get_mut(&Type::Addresses).unwrap().put(Type::Addresses.hash("other"), {
            let mut m = types::write(Type::Addresses, "other", &json!({"name":"other"})).unwrap();
            m.set(15, "other");
            m
        });
        s.commit(START + 6);
        let names: BTreeSet<String> = s.engine.list("address", &s.shared).unwrap().iter().map(|c| c.value.as_ref().unwrap()["name"].as_str().unwrap().into()).collect();
        if deleted {
            assert_eq!(names, ["mine", "other"].map(String::from).into(), "there's nothing it could replace");
        } else {
            assert_eq!(names, ["first", "other"].map(String::from).into());
            s.check("tel", &json!("2"));
            assert_eq!(s.engine.lost_edits().unwrap()[0].value.as_ref().unwrap()["name"], "mine", "it can be brought back");
        }
        assert_eq!(s.part().changes().len(), 0);
    }
}

#[test]
fn the_commit_can_precede_the_metadata_receipt() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"first","tel":"1"})));
    s.give();
    s.arrive(START + 2, Some(json!({"name":"first","tel":"2"})));
    s.edit(START + 3, Some(&json!({"name":"second","tel":"1"})));
    s.give();
    s.commit(START + 4);
    s.check("name", &json!("second"));
    s.check("tel", &json!("2"));
}

/// Something a record can't hold stays in this browser, and can be found among the lost edits. Everything else of its kind goes on.
#[test]
fn what_is_too_large_holds_nothing_else_up() {
    const SMALL: &str = "javascript:1";
    let large = format!("javascript:{}", "x".repeat(600_000));
    let text = |v: &Value, field: &str| v[field].as_str().unwrap().to_string();
    let set = |s: &mut Store, at: i64, url: &str, title: &str| {
        CLOCK.set(at);
        s.profile.change(ADDRESS, |mut m| { m.set(1, url); m.set(11, title); m });
        s.commit(at);
        s.give();
    };
    let account = |s: &Store| s.engine.get(&s.key).unwrap().and_then(|c| c.value).map(|v| [text(&v, "url"), text(&v, "title")]);
    let here = |s: &Store| s.profile.mark(ADDRESS).map(|m| [field(m, 1), field(m, 11)]).unwrap();
    let lost = |s: &Store| s.engine.lost_edits().unwrap().iter().map(|c| text(c.value.as_ref().unwrap(), "url")).collect::<Vec<_>>();
    for (joins, shared, restarts) in [(false, false, false), (false, false, true), (false, true, false), (false, true, true), (true, false, false), (true, false, true)] {
        let mut s = Store::new(Type::Bookmarks);
        CLOCK.set(START + 1);
        if joins {
            s.part().number = None;
            assert!(!s.start().unwrap());
        }
        s.profile.add(ADDRESS, BAR, 0, Some(if shared { SMALL } else { &large }), "first");
        s.profile.add(OTHERS, BAR, 1, Some("https://other.example/"), "other");
        s.commit(START + 1);
        if joins {
            s.bridge.join(&mut s.engine, &[PROFILE], START + 1).unwrap();
        }
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        if shared {
            set(&mut s, START + 2, &large, "first");
        }
        let was = shared.then(|| [SMALL, "first"].map(String::from));
        assert_eq!((account(&s), here(&s), lost(&s)), (was.clone(), [large.clone(), "first".into()], vec![large.clone()]));
        let other = |c: &tangent_sync::Contents| c.value.as_ref().unwrap()["title"] == "other";
        assert!(s.engine.list("item", "").unwrap().iter().any(other), "the others must not wait for it");
        if restarts {
            s.restart();
            s.give();
        }
        set(&mut s, START + 3, &large, "second");
        assert_eq!((account(&s), here(&s)), (was, [large.clone(), "second".into()]), "it's still too large");
        if restarts {
            s.restart();
            s.give();
        }
        set(&mut s, START + 4, "javascript:2", "second");
        let wanted = ["javascript:2", "second"].map(String::from);
        assert_eq!((account(&s), here(&s)), (Some(wanted.clone()), wanted), "{joins} {shared} {restarts}");
        s.edit(START + 5, None);
        s.commit(START + 5);
        assert_eq!(account(&s), None);
    }
}

#[test]
fn another_device_can_replace_what_is_too_large() {
    let large = "x".repeat(600_000);
    for shared in [false, true] {
        let mut s = Store::new(Type::Passwords);
        if shared {
            s.arrive(START + 1, Some(json!({"password":"first"})));
            s.give();
        }
        s.edit(START + 2, Some(&json!({"password":large})));
        s.commit(START + 2);
        s.arrive(START + 3, Some(json!({"password":"theirs"})));
        s.check("password", &json!("theirs"));
        assert_eq!(s.engine.lost_edits().unwrap()[0].value.as_ref().unwrap()["password"], large.as_str());
        let lost = s.engine.lost_edits().unwrap().remove(0);
        s.engine.put_back(vec![(lost.key, lost.value)], START + 4).unwrap();
        s.check("password", &json!("theirs"));
        assert_eq!(s.engine.lost_edits().unwrap().len(), 1, "it can't be brought back, and isn't gone either");
    }
}

/// A bookmark can be here before its space is. It waits, and nothing else waits with it.
#[test]
fn what_is_in_an_unknown_space_is_offered_again() {
    for joins in [true, false] {
        let mut s = Store::new(Type::Bookmarks);
        if joins {
            s.part().number = None;
            assert!(!s.start().unwrap());
        }
        CLOCK.set(START + 1);
        let folder = s.profile.ensure("tangent.space_uuid", SPACE);
        s.profile.add(ADDRESS, &folder, 0, Some("https://a.example/"), "first");
        s.profile.add(OTHERS, BAR, 0, Some("https://b.example/"), "other");
        assert_eq!(s.round(START + 1), [s.hash.clone()], "{joins}");
        if joins {
            s.bridge.join(&mut s.engine, &[PROFILE], START + 1).unwrap();
        }
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        assert_eq!(s.engine.list("item", "").unwrap().len(), 1, "the other one doesn't wait");
        assert_eq!(s.round(START + 2), [s.hash.clone()]);
        s.new_space(START + 3);
        assert!(s.round(START + 3).is_empty());
        let parent = s.engine.get(&s.key).unwrap().unwrap().value.unwrap()["parent"].clone();
        assert_eq!(parent, json!(format!("space:{SPACE}")));
    }
}

/// While something waits for its space, the account's changes still arrive, and what waits keeps the version it was changed in.
#[test]
fn what_waits_for_a_space_holds_no_updates_up() {
    for restarts in [false, true] {
        let mut s = Store::new(Type::Bookmarks);
        CLOCK.set(START + 1);
        s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "first");
        s.profile.add(OTHERS, BAR, 1, Some("https://b.example/"), "other");
        s.commit(START + 1);
        s.give();
        CLOCK.set(START + 4);
        let folder = s.profile.ensure("tangent.space_uuid", SPACE);
        s.profile.change(ADDRESS, |mut m| { m.set(14, folder.as_str()); m });
        assert_eq!(s.round(START + 4), [s.hash.clone()]);
        let name = s.key.name.clone();
        for (id, title) in [(OTHERS, "other there"), (ADDRESS, "there")] {
            s.key.name = id.into();
            let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
            value["title"] = json!(title);
            s.arrive(START + 3, Some(value));
        }
        s.key.name = name;
        s.give();
        let title = |s: &Store, id: &str| field(s.profile.mark(id).unwrap(), 11);
        assert_eq!((title(&s, OTHERS), title(&s, ADDRESS)), ("other there".into(), "first".into()));
        if restarts {
            s.restart();
            assert_eq!(s.round(START + 5), [s.hash.clone()]);
            s.give();
        }
        s.new_space(START + 6);
        s.commit(START + 6);
        let value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
        assert_eq!((&value["parent"], &value["title"]), (&json!(format!("space:{SPACE}")), &json!("there")));
        s.give();
        assert_eq!((title(&s, ADDRESS), field(s.profile.mark(ADDRESS).unwrap(), 14)), ("there".into(), folder));
    }
}

/// Which space a bookmark is in decides whether the account already has it.
#[test]
fn bookmarks_wait_until_the_spaces_have_joined() {
    let mut s = Store::new(Type::Bookmarks);
    s.new_space(START + 1);
    CLOCK.set(START + 1);
    let folder = s.profile.ensure("tangent.space_uuid", SPACE);
    s.profile.add(ADDRESS, &folder, 0, Some("https://a.example/"), "first");
    s.commit(START + 1);
    s.give();
    memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    s.restore(Connection::open_in_memory().unwrap());
    assert!(!s.start().unwrap());
    s.part().start_over(Some(START + 2));
    let changes = s.part().fetch(Type::Bookmarks).0;
    let entities = changes.iter().map(|(h, _)| s.part().entity(h)).collect();
    let early = s.bridge.commit(&mut s.engine, PROFILE, Type::Bookmarks, entities, START + 2);
    assert_eq!(early, Err(Error::Broken("join the spaces first")));
    s.part().disconnect(Type::Bookmarks, false);
    memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
    start_catalog(&mut s.bridge, &mut s.engine, START + 2);
    memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
    s.commit(START + 3);
    s.bridge.join(&mut s.engine, &[PROFILE], START + 3).unwrap();
    s.give();
    let items = s.engine.list("item", "").unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].value.as_ref().unwrap()["parent"], json!(format!("space:{SPACE}")));
}

/// An earlier browser stored the catalog as JSON and kept its own ordering table. The processor has no marker yet.
#[test]
fn a_recorded_catalog_can_start_over_a_snapshot() {
    let mut s = Store::new(Type::Passwords);
    let db = s.backup();
    db.execute_batch("CREATE TABLE IF NOT EXISTS app_order(part TEXT PRIMARY KEY, locals TEXT NOT NULL);
                      DELETE FROM app_bases WHERE part = 'profile';
                      DELETE FROM app_told WHERE part = 'profile';").unwrap();
    db.execute("INSERT OR REPLACE INTO app_order VALUES ('profile', ?)", [json!([PROFILE]).to_string()]).unwrap();
    db.execute("UPDATE app_shown SET local = called, digest = ?, number = 0 WHERE part = 'profile'", [json!({"title":"Home"}).to_string().into_bytes()]).unwrap();
    s.restore(db);
    start_catalog(&mut s.bridge, &mut s.engine, START + 1);
    assert_eq!(s.bridge.shared(&s.engine, "profile", PROFILE).unwrap(), Some(s.shared));
    assert_eq!(s.engine.list("profile", "").unwrap().len(), 1);
}

/// The browser stops before it has stored what came out of joining, however far the account got meanwhile. Then it joins again.
#[test]
fn an_interrupted_join_makes_no_other_copy() {
    for steps in 0..4 {
        for edited in [false, true] {
            let mut s = Store::new(Type::Passwords);
            let login = |password: &str, added: i64| json!({"user":"user","password":password,"added":added});
            s.arrive(START + 1, Some(login("account", START - DAY)));
            s.part().number = None;
            assert!(!s.start().unwrap());
            s.edit(START + 2, Some(&login("local", START - 2 * DAY)));
            s.commit(START + 2);
            let stored = s.profile.clone();
            s.bridge.join(&mut s.engine, &[PROFILE], START + 3).unwrap();
            s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
            for _ in 0..steps {
                s.engine.step(&s.net, &|| START + 3).unwrap();
            }
            s.profile = stored;
            s.part().disconnect(Type::Passwords, true);
            s.bridge = Bridge::open(&mut s.engine, "test", "1").unwrap();
            if edited {
                s.edit(START + 4, Some(&login("edited", START - 2 * DAY)));
            }
            assert!(!s.start().unwrap());
            s.part().start_over(Some(START + 5));
            s.commit(START + 5);
            s.finish_joining(START + 5);
            memory::sync(&mut s.other, &s.net, &|| START + 5).unwrap();
            let mut there: Vec<String> = s.other.list("password", &s.shared).unwrap().iter().map(|c| c.value.as_ref().unwrap()["password"].as_str().unwrap().into()).collect();
            let mut here: Vec<String> = s.part().live().map(|(_, m)| field(m, 8)).collect();
            there.sort();
            here.sort();
            // What was sent before the edit can't be told from a password that someone wants to keep.
            let wanted: &[&str] = if !edited { &["account", "local"] } else if steps == 0 { &["account", "edited"] } else { &["account", "edited", "local"] };
            assert_eq!((&there[..], &here[..]), (&wanted.iter().map(|w| w.to_string()).collect::<Vec<_>>()[..], &there.clone()[..]), "{steps} {edited}");
        }
    }
}

/// The account kept the local password under a copy username. Before the browser stored
/// that result, it stopped and the other Mac deleted the original login.
#[test]
fn retrying_a_password_join_keeps_the_copy_without_restoring_the_original() {
    for deletion_first in [false, true] {
        let mut s = Store::new(Type::Passwords);
        s.arrive(START + 1, Some(json!({"user":"user","password":"account"})));
        s.part().number = None;
        assert!(!s.start().unwrap());
        s.edit(START + 2, Some(&json!({"user":"user","password":"local"})));
        s.commit(START + 2);
        s.bridge.join(&mut s.engine, &[PROFILE], START + 3).unwrap();
        s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
        memory::sync(&mut s.engine, &s.net, &|| START + 3).unwrap();
        s.arrive(START + 4, None);
        let copies = s.other.list("password", &s.shared).unwrap();
        assert_eq!(copies.len(), 1);
        let copy = &copies[0];
        assert!(copy.key.part(2).starts_with("user (copy "));
        assert_eq!(copy.value.as_ref().unwrap()["password"], "local");

        s.part().disconnect(Type::Passwords, true);
        s.bridge = Bridge::open(&mut s.engine, "test", "1").unwrap();
        assert!(!s.start().unwrap());
        s.part().start_over(Some(START + 5));
        s.commit(START + 5);
        s.bridge.join(&mut s.engine, &[PROFILE], START + 5).unwrap();
        let mut updates = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
        updates.entities.sort_by_key(|e| e.deleted != deletion_first);
        s.part().number = updates.number;
        s.profile.update(s.t, updates.entities);
        memory::sync(&mut s.engine, &s.net, &|| START + 5).unwrap();
        memory::sync(&mut s.other, &s.net, &|| START + 5).unwrap();
        let here: Vec<_> = s.part().live().map(|(_, m)| (field(m, 6), field(m, 8))).collect();
        assert_eq!(here, [(copy.key.part(2).to_string(), "local".to_string())]);
        assert!(s.other.get(&s.key).unwrap().unwrap().deleted);
        assert_eq!(s.other.list("password", &s.shared).unwrap(), copies);
    }
}

/// Both devices have it, and only Chromium's notes about it are different.
#[test]
fn the_same_password_or_address_on_two_devices_is_joined() {
    for (t, value, notes) in [
        (Type::Passwords, json!({"user":"user","password":"one","added":START - DAY}), [(11, to_micros(START - 9 * DAY).unwrap()), (14, 7), (18, 99)]),
        (Type::Addresses, json!({"name":"Ada"}), [(22, 7), (23, 99), (22, 8)]),
    ] {
        for (field, number) in notes {
            let mut s = Store::new(t);
            s.arrive(START + 1, Some(value.clone()));
            s.part().number = None;
            assert!(!s.start().unwrap());
            CLOCK.set(START + 2);
            let local = if t == Type::Addresses { OTHERS } else { &s.key.name };
            let mut m = types::write(t, local, &value).unwrap();
            m.set(field, number);
            let hash = t.hash(&types::tag(t, local, &m));
            s.part().put(hash, m);
            s.commit(START + 2);
            s.bridge.join(&mut s.engine, &[PROFILE], START + 2).unwrap();
            for _ in 0..2 {
                s.give();
                memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
            }
            assert_eq!((s.engine.list(t.part(), &s.shared).unwrap().len(), s.part().live().count()), (1, 1), "{t:?} {field}");
            assert!(s.engine.lost_edits().unwrap().is_empty());
        }
    }
}

/// Chromium keeps one of two equal addresses by itself, and which one depends on what they're called in that browser. Here each browser would
/// keep another one.
#[test]
fn two_browsers_keep_the_same_one_of_two_equal_addresses() {
    const LOWER: &str = "10000000-0000-4000-8000-000000000000";
    const HIGHER: &str = "f0000000-0000-4000-8000-000000000000";
    let ada = json!({"name":"Ada"});
    for (account, arrives) in [(LOWER, HIGHER), (HIGHER, LOWER)] {
        for ours in ["00000000-0000-4000-8000-000000000000", "ffffffff-0000-4000-8000-000000000000"] {
            let mut s = Store::new(Type::Addresses);
            s.key = Key::new("address", &s.shared, account);
            s.arrive(START + 1, Some(ada.clone()));
            s.part().number = None;
            assert!(!s.start().unwrap());
            CLOCK.set(START + 2);
            let hash = Type::Addresses.hash(ours);
            s.part().put(hash, types::write(Type::Addresses, ours, &ada).unwrap());
            s.commit(START + 2);
            s.bridge.join(&mut s.engine, &[PROFILE], START + 2).unwrap();
            s.give();

            s.key = Key::new("address", &s.shared, arrives);
            s.arrive(START + 3, Some(ada.clone()));
            CLOCK.set(START + 4);
            for _ in 0..3 {
                s.give();
                s.commit(START + 4);
            }
            s.net.0.borrow_mut().now = START + 5;
            memory::sync(&mut s.engine, &s.net, &|| START + 5).unwrap();
            memory::sync(&mut s.other, &s.net, &|| START + 5).unwrap();
            let left: Vec<String> = s.other.list("address", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect();
            assert_eq!(left, [HIGHER], "account {account}, here {ours}");
            assert_eq!(s.part().live().count(), 1);

            // What's left is that record, and it can still be changed.
            let here = s.part().live().next().unwrap().0.clone();
            let name = field(s.part().entries[&here].contents.as_ref().unwrap(), 15);
            CLOCK.set(START + 6);
            s.part().put(here, types::write(Type::Addresses, &name, &json!({"name":"Ada","tel":"1"})).unwrap());
            s.commit(START + 6);
            let record = s.engine.get(&Key::new("address", &s.shared, HIGHER)).unwrap().unwrap();
            assert_eq!(record.value.unwrap()["tel"], "1");
        }
    }
}

const LOCAL: &str = "10000000-0000-4000-8000-000000000001";
const HIGH: &str = "90000000-0000-4000-8000-000000000001";

/// This browser calls HIGH by a smaller GUID than the duplicate it receives later.
fn address_pair() -> Store {
    let mut s = Store::new(Type::Preferences);
    s.turn_to(Type::Addresses, HIGH);
    s.arrive(START + 1, Some(json!({"name": "Ada"})));
    s.turn_to(Type::Addresses, LOCAL);
    s.edit(START, Some(&json!({"name": "Ada"})));
    s.join(START + 2);
    s.turn_to(Type::Addresses, ADDRESS);
    s.arrive(START + 3, Some(json!({"name": "Ada"})));
    s
}

#[test]
fn an_unseen_change_to_the_higher_address_survives_deduplication() {
    for lower_deleted in [false, true] {
        let mut s = address_pair();
        CLOCK.set(START + 6);
        s.give(); // Chromium removes LOCAL.
        s.turn_to(Type::Addresses, HIGH);
        s.arrive(START + 4, Some(json!({"name": "Grace"})));
        if lower_deleted {
            s.turn_to(Type::Addresses, ADDRESS);
            s.arrive(START + 5, None);
        }
        s.commit(START + 7);
        s.give();
        let high = s.engine.get(&Key::new("address", &s.shared, HIGH)).unwrap().unwrap();
        assert_eq!(high.value, Some(json!({"name":"Grace"})), "lower deleted {lower_deleted}");
        assert!(s.part().live().any(|(_, m)| field(m, 21) == "Grace"));
    }
}

#[test]
fn a_deleted_lower_address_cannot_take_the_higher_one_with_it() {
    for named in [ADDRESS, HIGH] {
        let mut s = address_pair();
        CLOCK.set(START + 4);
        s.give();
        assert_eq!(s.part().live().map(|(_, m)| field(m, 15)).collect::<Vec<_>>(), [ADDRESS]);
        s.turn_to(Type::Payments, CARD);
        s.join(START + 5);
        s.arrive(START + 6, Some(json!({"number": NUMBER, "address": named})));
        s.give();
        s.turn_to(Type::Addresses, ADDRESS);
        s.arrive(START + 7, None); // before the browser reports dropping LOCAL
        s.commit(START + 8);
        s.give();
        let left: Vec<_> = s.engine.list("address", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect();
        assert_eq!(left, [HIGH]);
        assert_eq!(s.part().live().map(|(_, m)| field(m, 15)).collect::<Vec<_>>(), [ADDRESS]);
        s.turn_to(Type::Payments, CARD);
        s.give();
        assert_eq!(cards(&s)[0]["address"], HIGH);
        assert_eq!(card_here(&s)["address"], ADDRESS);

        s.turn_to(Type::Addresses, ADDRESS);
        s.edit(START + 9, Some(&json!({"name":"Grace"})));
        s.commit(START + 9);
        assert_eq!(s.engine.get(&Key::new("address", &s.shared, HIGH)).unwrap().unwrap().value.unwrap()["name"], "Grace");
        assert!(s.engine.get(&s.key).unwrap().unwrap().deleted);
    }
}

#[test]
fn a_live_third_address_takes_precedence_over_a_deleted_duplicate() {
    let mut s = address_pair();
    s.turn_to(Type::Addresses, OTHERS);
    s.arrive(START + 4, Some(json!({"name":"Ada"})));
    CLOCK.set(START + 5);
    s.give();
    s.turn_to(Type::Addresses, ADDRESS);
    s.arrive(START + 6, None);
    s.commit(START + 7);
    s.give();
    let left: Vec<_> = s.engine.list("address", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect();
    assert_eq!(left, [HIGH]);
    assert_eq!(s.part().live().map(|(_, m)| field(m, 15)).collect::<Vec<_>>(), [OTHERS]);
}

#[test]
fn a_person_can_still_delete_the_higher_address() {
    // The browser discarded the lower one. Someone deleted the higher one on another Mac.
    let mut s = Store::new(Type::Addresses);
    s.turn_to(Type::Addresses, HIGH);
    s.arrive(START + 1, Some(json!({"name":"Ada"})));
    s.give();
    s.turn_to(Type::Addresses, ADDRESS);
    s.arrive(START + 2, Some(json!({"name":"Ada"})));
    CLOCK.set(START + 3);
    s.give();
    s.turn_to(Type::Addresses, HIGH);
    s.arrive(START + 4, None);
    s.commit(START + 5);
    s.give();
    assert!(s.engine.list("address", &s.shared).unwrap().is_empty());
    assert_eq!(s.part().live().count(), 0);

    // With ordinary GUID order, deleting the higher row is a person's edit too.
    let mut s = Store::new(Type::Addresses);
    for id in [ADDRESS, HIGH] {
        s.turn_to(Type::Addresses, id);
        s.arrive(START + 1, Some(json!({"name":"Ada"})));
    }
    s.give(); // both new in one batch
    s.turn_to(Type::Addresses, ADDRESS);
    s.arrive(START + 2, None);
    s.turn_to(Type::Addresses, HIGH);
    s.edit(START + 3, None);
    s.commit(START + 3);
    assert!(s.engine.list("address", &s.shared).unwrap().is_empty());

    // The lower one's deletion has already reached the browser, or the two were never equal.
    for delivered in [false, true] {
        let mut s = address_pair();
        s.arrive(START + 4, Some(json!({"name":"Grace"})));
        s.give();
        if delivered {
            s.arrive(START + 5, Some(json!({"name":"Ada"})));
            s.give(); // updating an existing row can make an equal pair
        }
        s.arrive(START + 6, None);
        if delivered {
            s.give();
        }
        s.turn_to(Type::Addresses, LOCAL);
        s.edit(START + 7, None);
        s.commit(START + 8);
        s.give();
        assert!(s.engine.list("address", &s.shared).unwrap().is_empty());
        assert_eq!(s.part().live().count(), 0);
    }
}

/// The browser can have different GUIDs for the same addresses after matching
/// duplicates. With a fresh sync database the old local value of the home
/// address must not cause Chromium to discard the work address as a duplicate.
#[test]
fn an_address_replaced_during_rejoin_cannot_hide_another_address() {
    const LOW: &str = "10000000-0000-4000-8000-000000000000";
    const HIGH: &str = "f0000000-0000-4000-8000-000000000000";
    for (home, work) in [(LOW, HIGH), (HIGH, LOW)] {
        let mut s = Store::new(Type::Addresses);
        for (id, name) in [(work, "work"), (home, "home")] {
            s.key = Key::new("address", &s.shared, id);
            s.arrive(START + 1, Some(json!({"name":name})));
        }
        s.part().number = None;
        for (id, name) in [(ADDRESS, "home"), (home, "work")] {
            let data = types::write(Type::Addresses, id, &json!({"name":name})).unwrap();
            s.part().put(Type::Addresses.hash(id), data);
        }
        s.join(START + 2);
        s.commit(START + 3);
        let here: BTreeSet<_> = s.part().live().map(|(_, m)| field(m, 21)).collect();
        assert_eq!(here, BTreeSet::from(["home".to_string(), "work".to_string()]));
        for (id, name) in [(work, "work"), (home, "home")] {
            let key = Key::new("address", &s.shared, id);
            assert_eq!(s.engine.get(&key).unwrap().unwrap().value.unwrap()["name"], name);
        }
    }
}

/// Another device replaced an address with an equal one under a lower ID. Chromium would drop the new one in favour of the one that goes.
#[test]
fn an_equal_address_takes_the_place_of_one_that_goes() {
    const HIGHER: &str = "f0000000-0000-4000-8000-000000000000";
    const LOWER: &str = "10000000-0000-4000-8000-000000000000";
    let mut s = Store::new(Type::Addresses);
    s.key = Key::new("address", &s.shared, HIGHER);
    s.arrive(START + 1, Some(json!({"name":"Ada"})));
    s.give();
    s.net.0.borrow_mut().now = START + 2;
    s.other.delete(s.key.clone(), START + 2).unwrap();
    s.other.replace(Key::new("address", &s.shared, LOWER), json!({"name":"Ada"}), START + 2).unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 2).unwrap();
    memory::sync(&mut s.engine, &s.net, &|| START + 2).unwrap();
    s.give();
    s.commit(START + 3);
    assert_eq!(s.engine.list("address", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect::<Vec<_>>(), [LOWER]);
    assert_eq!(s.part().live().map(|(_, m)| field(m, 15)).collect::<Vec<_>>(), [LOWER]);
}

#[test]
fn the_second_use_of_a_form_keeps_the_first() {
    let mut s = Store::new(Type::Forms);
    s.edit(START + 1, Some(&json!({"used":START + 1})));
    s.commit(START + 1);
    s.give();
    s.edit(START + 2, Some(&json!({"used":START + 2, "x-chromium-first":START + 1})));
    s.commit(START + 2);
    let value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
    assert_eq!(value["used"], START + 2);
    assert_eq!(value["x-chromium-first"], START + 1);
}

/// This device's clock is a day ahead, so its own last use stays the latest here, although another device used the text later.
#[test]
fn merging_a_form_entry_is_not_a_use() {
    let mut s = Store::new(Type::Forms);
    s.net.0.borrow_mut().now = START + 1;
    memory::sync(&mut s.engine, &s.net, &|| START + 1 + DAY).unwrap();
    s.edit(START + 1 + DAY, Some(&json!({"used":START + 1 + DAY})));
    s.commit(START + 1 + DAY);
    memory::sync(&mut s.engine, &s.net, &|| START + 1 + DAY).unwrap();
    s.net.0.borrow_mut().now = START + 5;
    memory::sync(&mut s.other, &s.net, &|| START + 5).unwrap();
    s.other.replace(s.key.clone(), json!({"used":START + 5}), START + 5).unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 5).unwrap();
    memory::sync(&mut s.engine, &s.net, &|| START + 5 + DAY).unwrap();
    let wanted = s.engine.get(&s.key).unwrap().unwrap();
    assert_eq!(wanted.time, START + 5);
    for _ in 0..3 {
        s.give();
        s.commit(START + 6 + DAY);
    }
    assert!(s.part().changes().is_empty());
    let there = s.engine.get(&s.key).unwrap().unwrap();
    assert_eq!((there.time, &there.value.as_ref().unwrap()["used"]), (START + 5, &json!(START + 5)), "nobody used it since");
    assert!(s.engine.lost_edits().unwrap().is_empty());
}

/// At the sixth entry of a delivery, while the arrivals are confirmed, and when the transaction ends.
const FAULTS: [&str; 3] = [
    "CREATE TEMP TRIGGER fault BEFORE INSERT ON app_shown WHEN (SELECT count(*) FROM app_shown WHERE part = NEW.part AND number = NEW.number) = 5
       BEGIN SELECT RAISE(ABORT, 'fault'); END",
    "CREATE TEMP TRIGGER fault BEFORE UPDATE OF fresh ON items WHEN OLD.fresh AND NOT NEW.fresh BEGIN SELECT RAISE(ABORT, 'fault'); END",
    "PRAGMA foreign_keys = ON;
     CREATE TEMP TABLE IF NOT EXISTS missing(id INTEGER PRIMARY KEY);
     CREATE TEMP TABLE IF NOT EXISTS broken(id INTEGER REFERENCES missing DEFERRABLE INITIALLY DEFERRED);
     CREATE TEMP TRIGGER fault AFTER INSERT ON app_told BEGIN INSERT INTO broken VALUES (1); END",
];

/// The names and values of ten entries from another device.
fn ten(s: &Store) -> Vec<(String, Value)> {
    (0..10).map(|i| match s.t {
        Type::Visits => {
            let m = visit("other", i, "https://a.example/");
            let mut value = types::read(s.t, &m);
            value["device"] = json!("other");
            (types::name(s.t, &m, "other").unwrap(), value)
        }
        Type::Passwords => (format!("https://a.example/\nhttps://a.example/login\nuser{i}\n\n"), json!({"password":"theirs"})),
        _ => (new_id(), json!({"type":"link","title":"theirs","url":"https://a.example/","parent":"bar","profile":s.shared,"order":format!("{i}1")})),
    }).collect()
}

/// A connection asks again after a failure without starting its type again. After a crash it does start again.
#[test]
fn an_interrupted_delivery_is_given_again_whole() {
    for (t, deletes) in [(Type::Visits, false), (Type::Passwords, false), (Type::Passwords, true), (Type::Bookmarks, false), (Type::Bookmarks, true)] {
        // Without a fault the browser stops before it has stored what it was given.
        for (fault, restarts) in FAULTS.iter().map(Some).flat_map(|f| [(f, false), (f, true)]).chain([(None, true)]) {
            let mut s = if t == Type::Visits { visits().0 } else { Store::new(t) };
            s.commit(START); // the browser stores a number, and can go on from it
            s.give();
            let all = ten(&s);
            for (name, value) in &all {
                s.key.name.clone_from(name);
                s.arrive(START + 1, Some(value.clone()));
            }
            if deletes {
                s.give();
                assert_eq!(s.part().live().count(), 10);
                for (name, _) in &all {
                    s.key.name.clone_from(name);
                    s.arrive(START + 2, None);
                }
            }
            if let Some(fault) = fault {
                s.fail(fault);
            } else {
                s.bridge.updates(&mut s.engine, PROFILE, t).unwrap();
            }
            if restarts {
                s.restart();
            }
            s.give();
            assert_eq!(s.part().live().count(), if deletes { 0 } else { 10 }, "{t:?}, deletes: {deletes}, restarts: {restarts}, {fault:?}");
            assert!(!s.bridge.has_arrived(&s.engine, PROFILE, t).unwrap());
        }
    }
}

/// Each entry takes this long to store, as if there were thousands.
fn slow_down(s: &Store, each: std::time::Duration) {
    use rusqlite::ffi::{SQLITE_UTF8, sqlite3_context, sqlite3_create_function_v2, sqlite3_value, sqlite3_value_int64};
    unsafe extern "C" fn pause(_: *mut sqlite3_context, _: i32, values: *mut *mut sqlite3_value) {
        std::thread::sleep(std::time::Duration::from_millis(unsafe { sqlite3_value_int64(*values) } as u64));
    }
    let (db, none) = (s.engine.db(), std::ptr::null_mut());
    assert_eq!(unsafe { sqlite3_create_function_v2(db.handle(), c"pause".as_ptr(), 1, SQLITE_UTF8, none, Some(pause), None, None, None) }, 0);
    db.execute_batch(&format!("CREATE TEMP TRIGGER slow BEFORE INSERT ON app_shown BEGIN SELECT pause({}); END", each.as_millis())).unwrap();
}

/// A long delivery is stored in parts. If one fails, the browser gets none of them, and can store something newer before it asks again.
/// Until then none of it counts as shown, unless even taking it back fails.
#[test]
fn a_long_delivery_that_fails_is_given_again_whole() {
    for (t, edits, restarts, stuck) in [
        (Type::Visits, false, true, false), (Type::Bookmarks, false, false, false),
        (Type::Passwords, false, false, true), (Type::Passwords, true, true, true),
    ] {
        let mut s = if t == Type::Visits { visits().0 } else { Store::new(t) };
        s.commit(START);
        s.give();
        for (name, value) in ten(&s) {
            s.key.name = name;
            s.arrive(START + 1, Some(value));
        }
        slow_down(&s, std::time::Duration::from_millis(300));
        if stuck {
            s.engine.db().execute_batch("CREATE TEMP TRIGGER stuck BEFORE UPDATE OF digest ON app_shown BEGIN SELECT RAISE(ABORT, 'stuck'); END").unwrap();
        }
        s.fail(FAULTS[0]);
        s.engine.db().execute_batch("DROP TRIGGER slow; DROP TRIGGER IF EXISTS stuck").unwrap();
        let stored = "SELECT count(*) FROM app_shown WHERE part = ? AND number = (SELECT number FROM app_number)";
        assert_ne!(s.engine.db().query_row(stored, [t.part()], |r| r.get::<_, i64>(0)), Ok(0), "{t:?} wasn't stored in parts");
        let shown = format!("{stored} AND digest IS NOT NULL");
        assert_eq!(s.engine.db().query_row(&shown, [t.part()], |r| r.get::<_, i64>(0)).unwrap() > 0, stuck, "{t:?}");
        if edits {
            s.turn_to(t, "https://a.example/\nhttps://a.example/login\nme\n\n");
            s.edit(START + 2, Some(&json!({"password":"mine"})));
            s.commit(START + 2);
        }
        if restarts {
            s.restart();
        }
        s.give();
        assert_eq!(s.part().live().count(), 10 + usize::from(edits), "{t:?}, edits: {edits}, restarts: {restarts}");
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, t).unwrap());
    }
}

/// The browser records cookies through a connection of its own. If that ever fails, it stops recording. It waits for five seconds at most.
#[test]
fn cookies_are_recorded_during_a_long_delivery() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tangent_sync::cookies::{Event, Journal};
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cookies-{}", std::process::id()));
    let mut s = Store::with_db(Type::Passwords, Connection::open(&path).unwrap());
    for (name, value) in ten(&s) {
        s.key.name = name;
        s.arrive(START + 1, Some(value));
    }
    slow_down(&s, std::time::Duration::from_millis(600));
    let cookies = Journal::new(&s.engine).writer(PROFILE).unwrap();
    let done = &AtomicBool::new(false);
    let recorded = std::thread::scope(|threads| {
        let recorder = threads.spawn(move || {
            let (mut count, begin) = (0, std::time::Instant::now());
            while !done.load(Ordering::Relaxed) && begin.elapsed().as_secs() < 20 {
                let start = std::time::Instant::now();
                let cookie = serde_json::from_value(json!({"name":"n", "value":count.to_string(), "domain":"a.example", "path":"/"})).unwrap();
                let event = Event::Cookie { cause: tangent_sync::cookies::Cause::Inserted, cookie };
                if let Err(why) = cookies.append("a.example".into(), event, START) {
                    return Err(format!("{why:?} after {:?}", start.elapsed()));
                }
                count += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(count)
        });
        s.give();
        done.store(true, Ordering::Relaxed);
        recorder.join().unwrap()
    });
    assert_eq!(s.part().live().count(), 10);
    assert_eq!(s.engine.db().query_row("SELECT count(*) FROM cookie_events", [], |r| r.get(0)), Ok(recorded.unwrap()));
    drop(s);
    std::fs::remove_file(path).unwrap();
}

/// The person changes one of them while the browser waits for the others, whether they come or have to be given again.
#[test]
fn an_edit_during_a_delivery_survives_it() {
    for fault in FAULTS.iter().map(Some).chain([None]) {
        let mut s = Store::new(Type::Passwords);
        let all = ten(&s);
        for (at, note) in [(START + 1, "before"), (START + 2, "after")] {
            s.give();
            for (name, _) in &all {
                s.key.name.clone_from(name);
                s.arrive(at, Some(json!({"password":"theirs", "note":note})));
            }
        }
        s.turn_to(Type::Passwords, &all[7].0);
        let mine = json!({"password":"mine", "note":"before"});
        if let Some(fault) = fault {
            s.fail(fault);
            s.edit(START + 3, Some(&mine));
        } else {
            let (t, hash) = (s.t, s.hash.clone());
            let m = types::write(t, &s.key.name, &t.wrap(mine, &s.key)).unwrap();
            s.give_during(|profile| {
                CLOCK.set(START + 3);
                profile.parts.get_mut(&t).unwrap().put(hash, m);
            });
        }
        s.commit(START + 3);
        s.check("password", &json!("mine"));
        s.check("note", &json!("after"));
        let notes = s.part().live().filter(|(_, m)| types::read(Type::Passwords, m)["note"] == "after").count();
        assert_eq!(notes, 10, "{fault:?}");
    }
}

/// The rollback must not take back the request for a full read.
#[test]
fn an_unreadable_record_in_a_delivery_orders_a_full_read() {
    for t in [Type::Visits, Type::Passwords, Type::Bookmarks] {
        let mut s = if t == Type::Visits { visits().0 } else { Store::new(t) };
        for (name, value) in ten(&s) {
            s.key.name = name;
            s.arrive(START + 1, Some(value));
        }
        let id = "(SELECT max(id) FROM items WHERE fresh)";
        assert_eq!(s.engine.db().execute(&format!("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = {id}"), []), Ok(1));
        assert_eq!(s.bridge.updates(&mut s.engine, PROFILE, t), Err(Error::Unreadable));
        assert!(s.engine.must_read_everything(START + 1).unwrap());
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        s.give();
        assert_eq!(s.part().live().count(), 10, "{t:?}");
    }
}

/// Chromium says nothing about an update that it leaves out because of what the person did in that moment.
#[test]
fn bookmarks_that_chromium_left_out_are_given_again() {
    for restarts in [false, true] {
        // The account moves one into a folder that the person has just deleted. So it goes to where the folder was.
        let mut s = Store::new(Type::Bookmarks);
        CLOCK.set(START + 1);
        s.profile.add(ADDRESS, BAR, 0, None, "folder");
        s.profile.add(OTHERS, OTHER, 0, Some("https://a.example/"), "moves");
        s.commit(START + 1);
        s.give();
        s.key.name = OTHERS.into();
        let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
        value["parent"] = json!(format!("item:{ADDRESS}"));
        s.arrive(START + 2, Some(value));
        s.give_during(|profile| {
            CLOCK.set(START + 3);
            profile.parts.get_mut(&Type::Bookmarks).unwrap().delete(Type::Bookmarks, &Type::Bookmarks.hash(ADDRESS));
        });
        let place = |s: &Store| field(s.profile.mark(OTHERS).unwrap(), 14);
        assert_eq!(place(&s), OTHER, "left out");
        if restarts {
            s.restart();
        }
        s.commit(START + 4);
        s.give();
        assert_eq!(place(&s), BAR);

        // The account deletes a folder in which the person has just put something. That stays, where the folder was.
        let mut s = Store::new(Type::Bookmarks);
        CLOCK.set(START + 1);
        s.profile.add(ADDRESS, BAR, 0, None, "folder");
        s.commit(START + 1);
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        s.arrive(START + 2, None);
        s.give_during(|profile| {
            CLOCK.set(START + 3);
            profile.add(OTHERS, ADDRESS, 0, Some("https://b.example/"), "new");
        });
        assert!(s.profile.mark(ADDRESS).is_some(), "left out");
        if restarts {
            s.restart();
        }
        s.commit(START + 4);
        s.give();
        assert_eq!((s.profile.mark(ADDRESS), place(&s)), (None, BAR.into()));
    }
}

/// A rejoin can match the link with a live replacement whose account ID is the browser's own UUID.
#[test]
fn a_bookmark_can_join_under_its_own_name_again() {
    let mut s = Store::new(Type::Bookmarks);
    s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "Reading");
    s.part().number = None;
    s.join(START + 1);
    let name = |s: &Store| s.engine.db().query_row(
        "SELECT coalesce((SELECT name FROM app_renamed WHERE local = ?1), ?1)", [ADDRESS], |r| r.get::<_, String>(0)).unwrap();
    let first = Key::new("item", "", &name(&s));
    assert_ne!(first, s.key);
    let value = s.engine.get(&first).unwrap().unwrap().value.unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 2).unwrap();
    s.other.delete(first.clone(), START + 2).unwrap();
    s.arrive(START + 3, Some(value));
    s.part().number = None;
    s.join(START + 4);
    assert_eq!(s.engine.list("item", "").unwrap().len(), 1);
    assert!(s.engine.get(&first).unwrap().unwrap().deleted);
    assert_eq!(name(&s), ADDRESS);
}

/// A new link keeps its folder alive while a deletion arrives. Its favicon delays it until the second commit.
#[test]
fn a_later_bookmark_batch_can_explain_why_a_folder_was_kept() {
    for restart in [true, false] {
        let mut s = Store::new(Type::Bookmarks);
        CLOCK.set(START + 1);
        s.profile.add(ADDRESS, BAR, 0, None, "folder");
        s.commit(START + 1);
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        s.arrive(START + 2, None);
        s.key.name = OTHERS.into();
        s.arrive(START + 2, Some(json!({"type":"folder", "title":"other", "parent":"bar", "profile":s.shared, "order":"8"})));
        let link = new_id();
        s.give_during(|profile| {
            CLOCK.set(START + 3);
            profile.add(&link, ADDRESS, 0, Some("https://a.example/"), "new");
        });
        assert!(s.profile.mark(ADDRESS).is_some());
        s.profile.change(OTHERS, |mut m| { m.set(11, "renamed"); m });
        s.restart();
        let (changes, more) = s.part().fetch(Type::Bookmarks);
        assert!(more);
        assert_eq!(changes.len(), 1);
        let entities = changes.iter().map(|(h, _)| s.part().entity(h)).collect();
        let done = s.bridge.commit(&mut s.engine, PROFILE, Type::Bookmarks, entities, START + 4).unwrap();
        s.part().confirm(Type::Bookmarks, changes, done);
        if restart {
            s.restart();
        }
        s.commit(START + 4);
        s.give();
        assert!(s.profile.mark(ADDRESS).is_none(), "restart between batches = {restart}");
        assert_eq!(field(s.profile.mark(&link).unwrap(), 14), BAR);
        assert_eq!(field(s.profile.mark(OTHERS).unwrap(), 11), "renamed");
    }
}

/// What was left out can only be among the last ones, and only if the person did something before they were there.
#[test]
fn bookmarks_that_arrived_are_not_given_again() {
    let mut s = Store::new(Type::Bookmarks);
    CLOCK.set(START + 1);
    s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "first");
    s.profile.add(OTHERS, BAR, 1, Some("https://b.example/"), "other");
    s.commit(START + 1);
    s.give();
    for id in [ADDRESS, OTHERS] {
        s.key.name = id.into();
        let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
        value["title"] = json!("theirs");
        s.arrive(START + 2, Some(value));
    }
    s.give();
    // More than one commit can follow the same delivery before Chromium asks for updates again.
    CLOCK.set(START + 3);
    s.profile.change(ADDRESS, |mut m| { m.set(11, "first edit"); m });
    s.commit(START + 3);
    let rename = |s: &mut Store, id: &str, at: i64| {
        CLOCK.set(at);
        s.profile.change(id, |mut m| { m.set(11, at.to_string().as_str()); m });
        s.commit(at);
        let updates = s.bridge.updates(&mut s.engine, PROFILE, Type::Bookmarks).unwrap();
        let given = updates.entities.len();
        s.part().number = updates.number.or(s.part().number);
        s.profile.update(Type::Bookmarks, updates.entities);
        given
    };
    assert_eq!(rename(&mut s, ADDRESS, START + 3), 0, "it was changed after the account's");
    assert_eq!(rename(&mut s, OTHERS, START + 4), 0, "nothing was on its way any more");
}

/// History with nothing in it, and the visits that the account has.
fn visits() -> (Store, impl Fn(&Store) -> Vec<Value>) {
    let mut store = Store::new(Type::Visits);
    store.bridge.add_visits(&mut store.engine, PROFILE, vec![], START).unwrap();
    (store, |store| store.engine.list("visit", &store.shared).unwrap().into_iter().filter_map(|c| c.value).collect())
}

/// A visit at that microsecond after `START`.
fn visit(device: &str, at: i64, url: &str) -> Message {
    let (mut m, mut step) = (Message::default(), Message::default());
    m.add(1, to_micros(START).unwrap() + at);
    m.add(2, device);
    step.add(2, url);
    m.add(3, step);
    m
}

fn visit_hash(m: &Message) -> String {
    Type::Visits.hash(&types::tag(Type::Visits, "", m))
}

#[test]
fn a_visit_offered_only_by_the_initial_list_survives_a_crash() {
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::from_bytes(1, random()), old: Vec::new() };
    let mut b = Browser { on: true, ..Browser::new(session, false) };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    settle(std::slice::from_mut(&mut b), &net, &mut Dice(1)).unwrap();
    let of = b.names()[0].0.clone();
    let now = net.0.borrow().now;
    let mut n = 0;
    b.edit_in(of.clone(), Some(12), &mut Dice(1), &mut n, now);
    b.edit_in(of.clone(), Some(9), &mut Dice(1), &mut n, now);
    // Starting over forgets the unsent sequence. Only the list offers this visit.
    b.connections.remove(&(of.clone(), Type::Visits));
    b.profiles.get_mut(&of).unwrap().parts.get_mut(&Type::Visits).unwrap().number = None;
    assert!(b.exchange(&of, Type::Visits, &mut || Ok(()), None, now).is_ok());
    let engine = b.engine.as_ref().unwrap();
    let shared = b.bridge.shared(engine, "profile", &of).unwrap().unwrap();
    assert_eq!(engine.list("visit", &shared).unwrap().len(), 1);
    b.crash();
    let parts = &b.profiles[&of].parts;
    assert_eq!(parts[&Type::Visits].live().count(), 1);
    assert_eq!(parts[&Type::Forms].live().count(), 0, "forms belong to another database");
}

#[test]
fn a_completed_history_deletion_survives_a_crash() {
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::from_bytes(1, random()), old: Vec::new() };
    let mut b = Browser::new(session, false);
    let of = b.names()[0].0.clone();
    let mut n = 0;
    for at in [START - 2 * DAY, START] {
        b.edit_in(of.clone(), Some(12), &mut Dice(1), &mut n, at);
    }
    b.profiles.get_mut(&of).unwrap().parts.entry(Type::VisitDeletions).or_default().number = Some(1);
    b.store();
    let times = |b: &Browser| b.profiles[&of].parts[&Type::Visits].live().map(|(_, m)| to_ms(m.number(1).unwrap())).collect::<BTreeSet<_>>();
    assert_eq!(times(&b), BTreeSet::from([START - 2 * DAY, START]));

    // A form edit is pending in a different database.
    b.edit_in(of.clone(), Some(9), &mut Dice(1), &mut n, START + 10);
    // Delete the last day, then crash before the next periodic save.
    b.edit_in(of.clone(), Some(14), &mut Dice(2), &mut n, START + 100);
    assert_eq!(times(&b), BTreeSet::from([START - 2 * DAY]));
    b.crash();
    assert_eq!(times(&b), BTreeSet::from([START - 2 * DAY]));
    let parts = &b.profiles[&of].parts;
    assert_eq!(parts[&Type::VisitDeletions].live().count(), 1);
    assert!(!parts.contains_key(&Type::Forms));
}

/// Chromium tells visits apart only by the microsecond.
#[test]
fn two_devices_can_visit_at_the_same_microsecond() {
    let (theirs, ours) = (visit("other", 7, "https://theirs.example/"), visit("test", 7, "https://ours.example/"));
    let record = { let mut v = types::read(Type::Visits, &theirs); v["device"] = json!("other"); v };
    for ours_first in [true, false] {
        let (mut store, account) = visits();
        let arrive = |store: &mut Store| {
            memory::sync(&mut store.other, &store.net, &|| START).unwrap();
            let name = types::name(Type::Visits, &theirs, "other").unwrap();
            store.other.edit(Key::new("visit", &store.shared, &name), record.clone(), START).unwrap();
            memory::sync(&mut store.other, &store.net, &|| START).unwrap();
            memory::sync(&mut store.engine, &store.net, &|| START).unwrap();
            store.bridge.updates(&mut store.engine, PROFILE, Type::Visits).unwrap().entities
        };
        let commit = |store: &mut Store| {
            let entity = Entity { hash: visit_hash(&ours), version: 1, time: START, contents: ours.clone(), ..Entity::default() };
            store.bridge.commit(&mut store.engine, PROFILE, Type::Visits, vec![entity], START).unwrap();
        };
        if ours_first {
            commit(&mut store);
        }
        let given = arrive(&mut store);
        assert_eq!(given.len(), 1, "theirs is given, ours first: {ours_first}");
        assert_eq!(given[0].contents.messages(3)[0].text(2), Some("https://theirs.example/"));
        assert_eq!(given[0].hash, visit_hash(&given[0].contents), "Chromium works out the same name for it");
        assert_eq!(given[0].hash == visit_hash(&ours), !ours_first, "it doesn't replace ours");
        assert_eq!(types::to_ms(given[0].contents.number(1).unwrap()), START);
        if !ours_first {
            commit(&mut store);
        }
        let mut urls: Vec<_> = account(&store).iter().map(|v| (v["url"].clone(), v["device"].clone())).collect();
        urls.sort_by_key(|u| u.0.to_string());
        assert_eq!(json!(urls), json!([["https://ours.example/", "test"], ["https://theirs.example/", "other"]]));
        // After a crash it's given again under the same name.
        store.bridge = Bridge::open(&mut store.engine, "test", "1").unwrap();
        if ours_first {
            store.bridge.start(&mut store.engine, PROFILE, Type::Visits, Some(0)).unwrap();
            let again = store.bridge.updates(&mut store.engine, PROFILE, Type::Visits).unwrap().entities;
            assert!(again.iter().any(|e| e.hash == given[0].hash && e.contents == given[0].contents), "{again:?}");
        }
    }
}

/// A visit can be recorded after activation but before earlier history is
/// listed. It comes through both paths before History commits to disk.
#[test]
fn listing_a_recent_visit_preserves_its_crash_recovery() {
    for listed_first in [true, false] {
        for persisted in [true, false] {
            let mut s = Store::new(Type::Visits);
            let page = visit("test", 7, "https://recent.example/");
            let list = |s: &mut Store| s.bridge.add_visits(&mut s.engine, PROFILE, vec![page.clone()], START).unwrap();
            if listed_first {
                list(&mut s);
            }
            let entry = Entity { hash: visit_hash(&page), version: -1, time: START, contents: page.clone(), ..Entity::default() };
            let done = s.bridge.commit(&mut s.engine, PROFILE, Type::Visits, vec![entry], START).unwrap();
            if !listed_first {
                list(&mut s);
            }
            assert!(s.bridge.updates(&mut s.engine, PROFILE, Type::Visits).unwrap().entities.is_empty());
            s.bridge = Bridge::open(&mut s.engine, "test", "1").unwrap();
            let stored = if persisted { done.number } else { 0 };
            assert!(s.bridge.start(&mut s.engine, PROFILE, Type::Visits, Some(stored)).unwrap());
            let again = s.bridge.updates(&mut s.engine, PROFILE, Type::Visits).unwrap().entities;
            assert_eq!(again.len(), usize::from(!persisted), "listed first {listed_first}, stored {stored}");
            if !persisted {
                assert_eq!(again[0].hash, visit_hash(&page));
            }
            assert_eq!(s.engine.list("visit", &s.shared).unwrap().len(), 1);
        }
    }
}

/// The history that was here before says nothing new about a visit that the account has from another device.
#[test]
fn earlier_history_changes_no_record_of_another_device() {
    let mut store = Store::new(Type::Visits);
    let mut theirs = visit("other", 7, "https://theirs.example/");
    let key = Key::new("visit", &store.shared, &types::name(Type::Visits, &theirs, "other").unwrap());
    let mut record = types::read(Type::Visits, &theirs);
    (record["device"], record["title"]) = (json!("other"), json!("The last title"));
    memory::sync(&mut store.other, &store.net, &|| START).unwrap();
    store.other.edit(key.clone(), record, START).unwrap();
    memory::sync(&mut store.other, &store.net, &|| START).unwrap();

    theirs.set(6, 5); // how long it was open, as Chromium knew it back then
    store.engine.read_everything().unwrap();
    let early = store.bridge.add_visits(&mut store.engine, PROFILE, vec![theirs.clone()], START);
    assert!(early.is_err(), "the account comes first");
    memory::sync(&mut store.engine, &store.net, &|| START).unwrap();
    store.bridge.add_visits(&mut store.engine, PROFILE, vec![theirs, visit("other", 8, "https://lost.example/")], START).unwrap();
    assert_eq!(store.engine.waiting().unwrap(), 1, "only the one that the account has lost");
    assert_eq!(store.engine.get(&key).unwrap().unwrap().value.unwrap()["title"], "The last title");
    let given = store.bridge.updates(&mut store.engine, PROFILE, Type::Visits).unwrap().entities;
    assert_eq!(given.iter().map(|e| field(&e.contents.messages(3)[0], 3)).collect::<Vec<_>>(), ["The last title"]);
}

/// The browser lists its earlier history in pages, and gives an interrupted one again. Each page is one write to the disk, so none is there in part.
#[test]
fn a_page_of_earlier_history_is_stored_whole_or_not_at_all() {
    let (mut store, account) = visits();
    let page: Vec<_> = (0..3).map(|at| visit("", at, "https://a.example/")).collect();
    let full = format!("CREATE TEMP TRIGGER full BEFORE INSERT ON app_shown WHEN NEW.local = '{}' BEGIN SELECT RAISE(ABORT, 'full'); END", visit_hash(&page[2]));
    store.engine.db().execute_batch(&full).unwrap();
    assert!(store.bridge.add_visits(&mut store.engine, PROFILE, page.clone(), START).is_err());
    assert!(account(&store).is_empty());
    store.engine.db().execute_batch("DROP TRIGGER full").unwrap();
    store.bridge.add_visits(&mut store.engine, PROFILE, page, START).unwrap();
    assert_eq!(account(&store).len(), 3);
}

/// In a record, a visit here names the device of the account. Chromium has another name for it, which stays the same when that one changes.
#[test]
fn a_visit_here_is_from_this_device() {
    let (mut store, account) = visits();
    let own = visit(&cache_guid(&store.engine), 7, "https://a.example/");
    for m in [&own, &visit("test", 7, "https://a.example/")] {
        let entity = Entity { hash: visit_hash(m), version: -1, time: START, contents: m.clone(), ..Entity::default() };
        store.bridge.commit(&mut store.engine, PROFILE, Type::Visits, vec![entity], START).unwrap();
    }
    store.bridge.add_visits(&mut store.engine, PROFILE, vec![own], START).unwrap();
    assert_eq!(account(&store).iter().map(|v| v["device"].clone()).collect::<Vec<_>>(), ["test"]);
    assert!(store.bridge.updates(&mut store.engine, PROFILE, Type::Visits).unwrap().entities.is_empty());
}

/// A visit that was read just before its page was deleted isn't sent any more.
#[test]
fn a_deleted_visit_is_not_sent_afterwards() {
    for (what, gone) in [
        (json!({"url": "https://a.example/"}), ["https://a.example/"].as_slice()),
        (json!({"from": START, "to": START}), &["https://a.example/", "https://b.example/"]),
        (json!({"url": "https://a.example/", "from": START, "to": START}), &["https://a.example/"]),
        (json!({"url": "https://a.example/", "from": START + 1, "to": START + 5}), &[]),
    ] {
        let (mut store, account) = visits();
        let t = Type::VisitDeletions;
        let contents = types::write(t, "visits-deleted\none", &what).unwrap();
        let entity = Entity { hash: t.hash("visits-deleted\none"), version: -1, time: START, contents, ..Entity::default() };
        store.bridge.commit(&mut store.engine, PROFILE, t, vec![entity], START).unwrap();
        let all = [visit("test", 7, "https://a.example/"), visit("test", 8, "https://b.example/")];
        let entities = all.iter().map(|m| Entity { hash: visit_hash(m), version: -1, time: START, contents: m.clone(), ..Entity::default() }).collect();
        store.bridge.commit(&mut store.engine, PROFILE, Type::Visits, entities, START).unwrap();
        store.bridge.add_visits(&mut store.engine, PROFILE, all.to_vec(), START).unwrap();
        let mut left: Vec<String> = account(&store).iter().map(|v| v["url"].as_str().unwrap().into()).collect();
        left.sort();
        let stays: Vec<&str> = ["https://a.example/", "https://b.example/"].into_iter().filter(|u| !gone.contains(u)).collect();
        assert_eq!(left, stays, "after {what}");
    }
}

/// The contents of a record are sealed on disk. What the bridge remembers of them must not let anyone try out passwords either.
#[test]
fn nobody_can_try_passwords_on_the_file() {
    let marks = || {
        let mut s = Store::new(Type::Passwords);
        s.edit(START + 1, Some(&json!({"password":"hunter2"})));
        s.commit(START + 2);
        let mut rows = s.engine.db().prepare("SELECT digest FROM app_shown WHERE part = 'password' UNION ALL SELECT digest FROM app_bases WHERE part = 'password'").unwrap();
        let all: Vec<Vec<u8>> = rows.query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert!(all.len() > 1 && all.iter().all(|m| *m == all[0] && m.len() >= 12));
        all[0].clone()
    };
    assert_ne!(marks(), marks());
}

/// Every one of these is one value, even if it has fields itself (8.4).
#[test]
fn a_setting_is_replaced_as_a_whole() {
    let mut s = Store::new(Type::Preferences);
    let mut at = START;
    let record = |s: &Store| s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
    for value in [json!({"a": 1, "b": {"c": 2}}), json!({"b": {"d": 3}}), json!({}), json!([1, 2]), json!([]), json!(false), json!({"a": 1})] {
        at += 10;
        s.edit(at, Some(&value));
        s.commit(at);
        assert_eq!(record(&s), value);
        s.give();
        // And the other way.
        let theirs = json!({"theirs": value});
        s.arrive(at + 5, Some(theirs.clone()));
        s.give();
        let m = s.profile.parts[&s.t].entries[&s.hash].contents.clone().unwrap();
        assert_eq!((m.text(1), serde_json::from_str::<Value>(m.text(2).unwrap()).unwrap()), (Some("setting\ns0"), theirs));
    }
    s.edit(at + 10, None);
    s.commit(at + 10);
    assert!(s.engine.get(&s.key).unwrap().unwrap().deleted);
}

/// Both files get only what's kept in them.
#[test]
fn each_file_gets_its_own_settings() {
    for (t, other) in [(Type::Preferences, Type::ProtectedPreferences), (Type::ProtectedPreferences, Type::Preferences)] {
        let mut s = Store::new(t);
        s.arrive(START + 1, Some(if t == Type::Preferences { json!(true) } else { json!({"state": "allow"}) }));
        assert!(s.bridge.has_arrived(&s.engine, PROFILE, t).unwrap());
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, other).unwrap());
        assert!(!s.bridge.start(&mut s.engine, PROFILE, other, None).unwrap());
        s.bridge.commit(&mut s.engine, PROFILE, other, vec![], START + 1).unwrap();
        s.bridge.join(&mut s.engine, &[PROFILE], START + 1).unwrap();
        assert_eq!(s.bridge.updates(&mut s.engine, PROFILE, other).unwrap().entities.len(), 0, "{other:?}");
        s.give();
        assert_eq!(s.part().live().count(), 1, "{t:?}");
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, t).unwrap());
    }
}

/// A record from a newer version holds nothing up. The next version tries it again, and until then it can be set here.
#[test]
fn what_this_version_cannot_use_waits_for_the_next() {
    let mut s = Store::new(Type::Preferences);
    s.key.name = "from-a-newer-version".into();
    s.arrive(START + 1, Some(json!("new")));
    s.key.name = "do-not-track".into();
    s.hash = s.t.hash("setting\nenable_do_not_track");
    s.arrive(START + 1, Some(json!("only for some sites")));
    let waits = |s: &Store| s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap();
    assert!(waits(&s));
    for version in ["1", "1", "2"] {
        s.give();
        s.bridge.start(&mut s.engine, PROFILE, s.t, s.profile.parts[&s.t].number).unwrap();
        assert!(!waits(&s) && s.part().entries.is_empty());
        s.bridge = Bridge::open(&mut s.engine, "test", version).unwrap();
    }
    assert!(waits(&s), "this is another version");
    assert!(s.start().unwrap(), "and what was here stays");
    s.give();
    s.edit(START + 2, Some(&json!(true)));
    s.commit(START + 2);
    assert_eq!(s.engine.get(&s.key).unwrap().unwrap().value, Some(json!(true)));
}

const NUMBER: &str = "4242424242424242";

fn cards(s: &Store) -> Vec<Value> {
    s.engine.list("card", &s.shared).unwrap().into_iter().filter_map(|c| c.value).collect()
}

/// What the browser has in the only card.
fn card_here(s: &Store) -> Value {
    let all: Vec<Value> = s.profile.parts[&Type::Payments].live().map(|(_, m)| serde_json::from_str(m.text(2).unwrap()).unwrap()).collect();
    assert_eq!(all.len(), 1);
    all[0].clone()
}

/// Each store joins when it's ready. The card gets its address either way, by the name that the account has for it, and the browser hears nothing
/// of that.
#[test]
fn a_card_and_its_address_join_in_any_order() {
    let orders = [[Type::Payments, Type::Addresses], [Type::Addresses, Type::Payments]];
    for (order, name) in orders.into_iter().flat_map(|o| [(o, ADDRESS), (o, OTHERS)]) {
        let mut s = Store::new(Type::Preferences);
        if name == OTHERS {
            s.turn_to(Type::Addresses, OTHERS);
            s.arrive(START + 1, Some(json!({"name": "Ada"})));
        }
        let card = json!({"number": NUMBER, "address": ADDRESS});
        for t in order {
            s.turn_to(t, if t == Type::Payments { CARD } else { ADDRESS });
            s.edit(START, Some(&if t == Type::Payments { card.clone() } else { json!({"name": "Ada"}) }));
            s.join(START + 1);
        }
        assert_eq!(cards(&s), [json!({"number": NUMBER, "address": name})], "{order:?}");
        s.turn_to(Type::Payments, CARD);
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
        s.give();
        assert_eq!(card_here(&s), card);
        // An edit that was made before that still counts.
        s.edit(START + 1, Some(&json!({"number": NUMBER, "address": ADDRESS, "nickname": "Work"})));
        s.commit(START + 2);
        assert_eq!(cards(&s), [json!({"number": NUMBER, "address": name, "nickname": "Work"})]);
        // A new one, when the address is known.
        s.turn_to(Type::Payments, "card\n50000000-0000-4000-8000-000000000002");
        s.edit(START + 3, Some(&json!({"number": "5555555555554444", "address": ADDRESS})));
        s.commit(START + 3);
        assert_eq!(s.engine.get(&s.key).unwrap().unwrap().value, Some(json!({"number": "5555555555554444", "address": name})));
    }
}

/// The local card becomes a copy. Only that copy names the local address, even if it joins before the address gets an account ID.
#[test]
fn a_card_copy_keeps_its_own_billing_address() {
    let mut results = Vec::new();
    for order in [[Type::Payments, Type::Addresses], [Type::Addresses, Type::Payments]] {
        let mut s = Store::new(Type::Preferences);
        s.turn_to(Type::Addresses, OTHERS);
        s.arrive(START + 1, Some(json!({"name": "Ada"})));
        s.turn_to(Type::Payments, CARD);
        let original = s.key.clone();
        s.arrive(START + 1, Some(json!({"number": NUMBER, "holder": "Grace"})));
        for t in order {
            s.turn_to(t, if t == Type::Payments { CARD } else { ADDRESS });
            s.edit(START, Some(&if t == Type::Payments { json!({"number": NUMBER, "holder": "Ada", "address": ADDRESS}) } else { json!({"name": "Ada"}) }));
            s.join(START + 2);
        }
        s.turn_to(Type::Payments, CARD);
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 3).unwrap();
        memory::sync(&mut s.other, &s.net, &|| START + 3).unwrap();
        let mut here = s.part().live().map(|(_, m)| serde_json::from_str::<Value>(m.text(2).unwrap()).unwrap()).collect::<Vec<_>>();
        here.sort_by_key(|v| v["holder"].to_string());
        let mut there = s.other.list("card", &s.shared).unwrap();
        there.sort_by_key(|c| c.key == original);
        results.push((here, there.into_iter().map(|c| c.value.unwrap()).collect::<Vec<_>>()));
    }
    let expected = |id: &str| vec![json!({"number": NUMBER, "holder": "Ada", "address": id}), json!({"number": NUMBER, "holder": "Grace"})];
    assert_eq!(results, vec![(expected(ADDRESS), expected(OTHERS)); 2], "both Macs, payments first and addresses first");
}

/// A card that the account has already gets this device's address if it has none. Otherwise the account's counts, and neither makes a second card.
#[test]
fn a_billing_address_makes_no_other_card() {
    for theirs in [None, Some(OTHERS)] {
        for order in [[Type::Payments, Type::Addresses], [Type::Addresses, Type::Payments]] {
            let mut s = Store::new(Type::Preferences);
            s.turn_to(Type::Addresses, OTHERS);
            s.arrive(START + 1, Some(json!({"name": "Grace"})));
            s.turn_to(Type::Payments, "card\n40000000-0000-4000-8000-000000000001");
            s.arrive(START + 1, Some(theirs.map_or_else(|| json!({"number": NUMBER}), |a| json!({"number": NUMBER, "address": a}))));
            for t in order {
                s.turn_to(t, if t == Type::Payments { CARD } else { ADDRESS });
                s.edit(START, Some(&if t == Type::Payments { json!({"number": NUMBER, "address": ADDRESS}) } else { json!({"name": "Ada"}) }));
                s.join(START + 2);
            }
            s.turn_to(Type::Payments, CARD);
            s.give();
            let wanted = json!({"number": NUMBER, "address": theirs.unwrap_or(ADDRESS)});
            assert_eq!((cards(&s), card_here(&s)), (vec![wanted.clone()], wanted), "{theirs:?} {order:?}");
            // This device's was only for a card without one. It doesn't come back when someone removes the account's.
            s.turn_to(Type::Payments, "card\n40000000-0000-4000-8000-000000000001");
            s.arrive(START + 9, Some(json!({"number": NUMBER})));
            for t in [Type::Payments, Type::Addresses, Type::Payments] {
                s.turn_to(t, if t == Type::Payments { CARD } else { ADDRESS });
                s.give();
            }
            assert_eq!((cards(&s), card_here(&s)), (vec![json!({"number": NUMBER})], json!({"number": NUMBER})));
        }
    }
}

#[test]
fn an_address_can_come_after_its_card() {
    let mut s = Store::new(Type::Addresses);
    s.turn_to(Type::Payments, CARD);
    s.join(START);
    // From another device.
    s.arrive(START + 1, Some(json!({"number": NUMBER, "address": OTHERS})));
    s.give();
    assert_eq!(card_here(&s), json!({"number": NUMBER}));
    s.edit(START + 2, Some(&json!({"number": NUMBER, "nickname": "Work"})));
    s.commit(START + 2);
    s.give();
    assert_eq!(cards(&s), [json!({"number": NUMBER, "nickname": "Work", "address": OTHERS})], "nobody removed the address");
    s.turn_to(Type::Addresses, OTHERS);
    s.arrive(START + 3, Some(json!({"name": "Grace"})));
    s.fail(FAULTS[2]);
    s.give();
    s.turn_to(Type::Payments, CARD);
    assert!(s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
    s.give();
    assert_eq!(card_here(&s), json!({"number": NUMBER, "nickname": "Work", "address": OTHERS}));
    // From here. Both are new, and the card is stored first.
    let card = json!({"number": NUMBER, "nickname": "Work", "address": ADDRESS});
    s.edit(START + 4, Some(&card));
    s.commit(START + 4);
    s.give();
    assert_eq!(card_here(&s), card, "the browser keeps it meanwhile");
    s.restart();
    s.turn_to(Type::Addresses, ADDRESS);
    s.edit(START + 4, Some(&json!({"name": "Ada"})));
    s.commit(START + 5);
    s.give();
    assert_eq!((cards(&s), card_here(&s)), (vec![card.clone()], card));
    // Without an address, and then without the address itself.
    s.turn_to(Type::Payments, CARD);
    s.edit(START + 6, Some(&json!({"number": NUMBER, "address": OTHERS})));
    s.commit(START + 6);
    s.give();
    s.turn_to(Type::Addresses, OTHERS);
    s.arrive(START + 7, None);
    s.give();
    s.turn_to(Type::Payments, CARD);
    s.give();
    assert_eq!(card_here(&s), json!({"number": NUMBER}));
    s.edit(START + 8, Some(&json!({"number": NUMBER, "address": ADDRESS})));
    s.commit(START + 8);
    s.edit(START + 9, Some(&json!({"number": NUMBER})));
    s.commit(START + 9);
    s.give();
    assert_eq!((cards(&s), card_here(&s)), (vec![json!({"number": NUMBER})], json!({"number": NUMBER})));
}

/// Of two equal addresses Chromium deletes one. A card with that one gets the other.
#[test]
fn a_card_keeps_its_address_when_there_are_two() {
    for (named, deleted) in [(ADDRESS, ADDRESS), (ADDRESS, OTHERS), (OTHERS, ADDRESS), (OTHERS, OTHERS)] {
        let mut s = Store::new(Type::Addresses);
        for (name, at) in [(ADDRESS, START + 1), (OTHERS, START + 2)] {
            s.turn_to(Type::Addresses, name);
            s.arrive(at, Some(json!({"name": "Ada"})));
            s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap().entities.into_iter().for_each(|e| s.profile.give(Type::Addresses, e));
        }
        s.turn_to(Type::Payments, CARD);
        s.join(START + 3);
        s.arrive(START + 4, Some(json!({"number": NUMBER, "address": named})));
        s.give();
        s.turn_to(Type::Addresses, deleted);
        s.edit(START + 5, None);
        s.commit(START + 5);
        s.give();
        let left: Vec<String> = s.engine.list("address", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect();
        assert_eq!(left, [OTHERS], "always the one with the lower name goes");
        s.turn_to(Type::Payments, CARD);
        s.give();
        let here = if deleted == ADDRESS { OTHERS } else { ADDRESS };
        assert_eq!((&cards(&s)[0]["address"], &card_here(&s)["address"]), (&json!(OTHERS), &json!(here)), "{named} {deleted}");
    }
}

/// Of two equal addresses Chromium deletes the one with the lower ID. If that has the higher name in the account, they trade, and the other record
/// goes. Then someone who hasn't heard of that edits it.
#[test]
fn an_address_whose_id_is_in_use_comes_back() {
    let (low, high) = ("10000000-0000-4000-8000-000000000001", "90000000-0000-4000-8000-000000000001");
    let mut s = Store::new(Type::Preferences);
    s.turn_to(Type::Addresses, high);
    s.arrive(START + 1, Some(json!({"name": "Ada"})));
    s.turn_to(Type::Addresses, low);
    s.edit(START, Some(&json!({"name": "Ada"})));
    s.join(START + 2);
    s.turn_to(Type::Addresses, ADDRESS);
    s.arrive(START + 3, Some(json!({"name": "Ada"})));
    s.give();
    s.commit(START + 4);
    s.give();
    s.restart(); // from here on, nothing here knows the record that went
    let names = |s: &Store| -> BTreeSet<(String, String)> { s.profile.parts[&s.t].live().map(|(_, m)| (field(m, 15), field(m, 21))).collect() };
    assert_eq!(names(&s), [(ADDRESS.into(), "Ada".into())].into());
    assert!(s.engine.get(&s.key).unwrap().unwrap().deleted);
    s.arrive(START + 9, Some(json!({"name": "Grace"})));
    s.give();
    s.restart();
    s.give();
    assert_eq!(names(&s).into_iter().map(|n| n.1).collect::<BTreeSet<_>>(), ["Ada", "Grace"].map(String::from).into());
    s.arrive(START + 10, None);
    s.give();
    assert_eq!(names(&s), [(ADDRESS.into(), "Ada".into())].into());
}

fn wiki() -> Value {
    json!({"keyword": "w", "title": "Wiki", "url": "https://w.example/?q={searchTerms}"})
}

/// The engine that the account's setting names, and the one that the browser's does.
fn default_search(s: &Store) -> (Value, Option<String>) {
    (s.engine.get(&Type::Preferences.key(&s.shared, DEFAULT)).unwrap().and_then(|c| c.value).unwrap_or_default(), s.profile.default_search())
}

/// The person's own engine has another name in the account than here, whether the account had it already or not.
#[test]
fn the_default_engine_joins_in_any_order() {
    for theirs in [None, Some(OTHERS)] {
        for order in [[Type::Preferences, Type::SearchEngines], [Type::SearchEngines, Type::Preferences]] {
            let mut s = Store::new(Type::Addresses);
            if let Some(name) = theirs {
                s.turn_to(Type::SearchEngines, name);
                s.arrive(START + 1, Some(wiki()));
            }
            for t in order {
                s.turn_to(t, if t == Type::Preferences { DEFAULT } else { ENGINE });
                s.edit(START, Some(&if t == Type::Preferences { json!(ENGINE) } else { wiki() }));
                s.join(START + 1);
            }
            let engines: Vec<String> = s.engine.list("search", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect();
            assert!(engines.len() == 1 && engines[0] != ENGINE && theirs.is_none_or(|name| engines[0] == name), "{engines:?}");
            let wanted = (json!(engines[0]), Some(ENGINE.to_string()));
            assert_eq!(default_search(&s), wanted, "{theirs:?} {order:?}");
            s.turn_to(Type::Preferences, DEFAULT);
            assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
            s.restart();
            s.give();
            assert_eq!(default_search(&s), wanted);
            // Another one, and back.
            for (named, here) in [(BUILT_IN, BUILT_IN), (&*engines[0], ENGINE)] {
                s.edit(START + 5, Some(&json!(here)));
                s.commit(START + 5);
                s.give();
                assert_eq!(default_search(&s), (json!(named), Some(here.into())));
            }
        }
    }
}

/// Something is lost before it was sent, and the browser offers it again. It can have another name then, and what names it follows.
#[test]
fn what_names_a_lost_one_follows_it() {
    /// The device can't read this any more, and drops it. Then the browser offers it again. Nothing is sent yet.
    fn lose(s: &mut Store, name: &str, at: i64) {
        let id = s.t.key(&s.shared, name).id(&s.engine.session().master);
        assert_eq!(s.engine.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ? AND (waiting OR time = 0)", [id.0]), Ok(1));
        s.engine.read_everything().unwrap();
        memory::sync(&mut s.engine, &s.net, &|| at).unwrap();
        assert!(!s.start().unwrap());
        s.part().start_over(Some(at));
        s.commit(at);
        s.bridge.join(&mut s.engine, &[PROFILE], at).unwrap();
        s.give();
    }
    let names = |s: &Store, t: Type| -> Vec<String> { s.engine.list(t.part(), &s.shared).unwrap().into_iter().map(|c| c.key.name).collect() };

    let mut s = Store::new(Type::Preferences);
    s.turn_to(Type::SearchEngines, ENGINE);
    s.join(START);
    s.edit(START + 1, Some(&wiki()));
    s.commit(START + 1);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 1, Some(&json!(ENGINE)));
    s.commit(START + 1);
    assert_eq!(default_search(&s).0, json!(ENGINE));
    let (mut name, mut engine) = (ENGINE.to_string(), wiki());
    for at in [START + 10, START + 20] {
        s.turn_to(Type::SearchEngines, ENGINE);
        lose(&mut s, &name, at);
        let new = names(&s, Type::SearchEngines);
        assert!(new.len() == 1 && new[0] != name, "{new:?}");
        name.clone_from(&new[0]);
        assert_eq!(default_search(&s), (json!(name), Some(ENGINE.into())));
        // With this it's another one to the account, should it be lost once more.
        engine["keyword"] = json!("wiki");
        s.edit(at + 1, Some(&engine));
        s.commit(at + 1);
    }

    // Of two equal addresses the one here goes by the name of the other.
    let mut s = Store::new(Type::Addresses);
    s.turn_to(Type::Payments, CARD);
    s.join(START);
    for address in [ADDRESS, OTHERS] {
        s.turn_to(Type::Addresses, address);
        s.edit(START + 1, Some(&json!({"name": "Ada"})));
        s.commit(START + 1);
    }
    s.edit(START + 2, None);
    s.commit(START + 2);
    let card = json!({"number": NUMBER, "address": ADDRESS});
    s.turn_to(Type::Payments, CARD);
    s.edit(START + 3, Some(&card));
    s.commit(START + 3);
    s.turn_to(Type::Addresses, ADDRESS);
    assert_eq!((names(&s, s.t), &cards(&s)[0]["address"]), (vec![OTHERS.to_string()], &json!(OTHERS)));
    lose(&mut s, OTHERS, START + 10);
    assert_eq!(names(&s, s.t), [ADDRESS]);
    s.turn_to(Type::Payments, CARD);
    s.give();
    assert_eq!((cards(&s), card_here(&s)), (vec![card.clone()], card));
}

/// Until the browser has that engine, it keeps the one it had.
#[test]
fn a_default_engine_can_come_before_its_engine() {
    for had in [None, Some(BUILT_IN)] {
        let mut s = Store::new(Type::SearchEngines);
        s.turn_to(Type::Preferences, DEFAULT);
        s.join(START);
        if let Some(had) = had {
            s.arrive(START + 1, Some(json!(had)));
            s.give();
        }
        assert_eq!(default_search(&s).1.as_deref(), had, "a built-in one is called the same everywhere");
        s.arrive(START + 2, Some(json!(OTHERS)));
        s.give();
        assert_eq!(default_search(&s).1.as_deref(), had);
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap(), "it isn't asked again and again");
        s.restart();
        s.give();
        s.turn_to(Type::SearchEngines, OTHERS);
        s.give();
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, Type::Preferences).unwrap(), "still no engine, so no new setting after {had:?}");
        s.arrive(START + 3, Some(wiki()));
        s.fail(FAULTS[2]);
        s.give();
        s.turn_to(Type::Preferences, DEFAULT);
        assert!(s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
        s.give();
        assert_eq!(default_search(&s), (json!(OTHERS), Some(OTHERS.into())));
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
    }
}

/// A browser comes with it, so having it says nothing. Otherwise it would be back on every device whenever another one joins.
#[test]
fn a_built_in_engine_that_was_removed_stays_away_when_a_device_joins() {
    for joins_again in [false, true] {
        let mut s = Store::new(Type::Preferences);
        s.turn_to(Type::SearchEngines, BUILT_IN);
        if joins_again {
            s.join(START);
        }
        s.arrive(START + 1, Some(wiki()));
        s.arrive(START + 2, None);
        if joins_again {
            s.give();
        }
        s.edit(START + 3, Some(&wiki()));
        s.part().number = None; // whatever it knew about syncing is lost
        s.join(START + 3);
        assert!(s.part().live().next().is_none());
        assert!(s.engine.list("search", &s.shared).unwrap().is_empty());
        // Adding it back is something else.
        s.edit(START + 5, Some(&wiki()));
        s.commit(START + 5);
        s.give();
        assert_eq!(s.engine.list("search", &s.shared).unwrap().into_iter().map(|c| c.key.name).collect::<Vec<_>>(), [BUILT_IN]);
    }
}

fn links(count: usize, folder: &str) -> Vec<Entity> {
    (0..count).map(|i| {
        let id = new_id();
        let mut m = Message::default();
        m.add(15, 1);
        m.add(1, "https://a.example/");
        m.add(10, id.as_str());
        m.add(11, format!("link {i}").as_str());
        m.add(14, folder);
        m.add(16, write_position(from_order(&format!("{i:04x}1"), &id)));
        Entity { hash: Type::Bookmarks.hash(&id), contents: m, version: -1, time: START + 1, ..Entity::default() }
    }).collect()
}

#[test]
fn renaming_one_of_ten_thousand_bookmarks_stays_quick() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(new_id());
    let mut s = Store::with_db(Type::Passwords, Connection::open(&path).unwrap());
    s.turn_to(Type::Bookmarks, ADDRESS);
    assert!(!s.start().unwrap());
    CLOCK.set(START + 1);
    s.profile.add(ADDRESS, BAR, 0, None, "folder");
    let entries = links(10_000, ADDRESS);
    let id = field(&entries[0].contents, 10);
    for e in entries {
        s.part().put(e.hash, e.contents);
    }
    let zero = std::time::Instant::now();
    s.commit(START + 1);
    eprintln!("staged {:?}", zero.elapsed());
    s.bridge.join(&mut s.engine, &[PROFILE], START + 1).unwrap();
    eprintln!("joined {:?}", zero.elapsed());
    s.give();
    eprintln!("first updates {:?}", zero.elapsed());
    memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    eprintln!("first sync {:?}", zero.elapsed());
    let name: String = s.engine.db().query_row("SELECT name FROM app_shown WHERE part = 'item' AND called = ?", [&id], |r| r.get(0)).unwrap();
    let changed = s.engine.db().query_row("SELECT count(*) FROM tree_changes", [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(changed, 0, "uploading the joined records changed no bookmark");
    CLOCK.set(START + 2);
    s.profile.change(&id, |mut m| { m.set(11, "renamed"); m });
    let start = std::time::Instant::now();
    s.commit(START + 2);
    eprintln!("commit {:?}", start.elapsed());
    s.give();
    let elapsed = start.elapsed();
    eprintln!("rename {elapsed:?}");
    assert_eq!(s.engine.get(&Key::new("item", "", &name)).unwrap().unwrap().value.unwrap()["title"], "renamed");
    assert_eq!(s.part().entries.len(), 10_001);
    drop(s);
    std::fs::remove_file(path).unwrap();
    assert!(elapsed < std::time::Duration::from_millis(50), "rename took {elapsed:?}");
}

/// A first import after signing in costs a write per fetched batch. Use an ordinary file so each write waits for disk.
#[test]
fn importing_while_signed_in() {
    let passwords = (0..2_000).map(|i| {
        let name = format!("https://a.example/\nhttps://a.example/login\nuser{i}\n\n");
        let contents = types::write(Type::Passwords, &name, &json!({"password":"test"})).unwrap();
        Entity { hash: Type::Passwords.hash(&name), contents, version: -1, time: START + 1, ..Entity::default() }
    }).collect::<Vec<_>>();
    let mut elapsed = std::time::Duration::ZERO;
    for (t, entries) in [(Type::Bookmarks, links(10_000, BAR)), (Type::Passwords, passwords)] {
        let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(new_id());
        let mut s = Store::with_db(t, Connection::open(&path).unwrap());
        let start = std::time::Instant::now();
        for batch in entries.chunks(128) {
            let done = s.bridge.commit(&mut s.engine, PROFILE, t, batch.to_vec(), START + 1).unwrap();
            assert!(done.later.is_empty());
        }
        let took = start.elapsed();
        elapsed += took;
        eprintln!("{} {t:?} {took:?}", entries.len());
        let of = if t == Type::Bookmarks { "" } else { &s.shared };
        assert_eq!(s.engine.list(t.part(), of).unwrap().len(), entries.len());
        drop(s);
        std::fs::remove_file(path).unwrap();
    }
    assert!(elapsed < std::time::Duration::from_secs(5), "import took {elapsed:?}");
}

/// A bad record near the end of the batch must still order a full read, even though the batch rolls back.
#[test]
fn an_unreadable_bookmark_interrupts_the_whole_batch() {
    let mut s = Store::new(Type::Bookmarks);
    let batch = links(2, BAR);
    let key = |i: usize| Key::new("item", "", &field(&batch[i].contents, 10));
    s.engine.edit(key(1), json!({"title":"before"}), START).unwrap();
    assert_eq!(s.engine.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE kind = 'item'", []), Ok(1));
    let result = s.bridge.commit(&mut s.engine, PROFILE, s.t, batch.clone(), START + 1);
    assert_eq!(result, Err(Error::Unreadable));
    assert!(!s.engine.has(&key(0)).unwrap());
    assert!(s.engine.must_read_everything(START + 1).unwrap());
    memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    s.bridge.commit(&mut s.engine, PROFILE, s.t, batch, START + 1).unwrap();
    assert_eq!(s.engine.list("item", "").unwrap().len(), 2);
}

/// The card editor was open while the address went away. It still has the local ID.
#[test]
fn a_new_card_cannot_name_a_deleted_address() {
    let mut s = Store::new(Type::Addresses);
    s.arrive(START + 1, Some(json!({"name":"Ada"})));
    s.give();
    s.arrive(START + 2, None);
    s.give();
    assert!(s.part().live().next().is_none());
    s.turn_to(Type::Payments, CARD);
    s.join(START + 3);
    s.edit(START + 4, Some(&json!({"number":NUMBER, "address":ADDRESS})));
    s.commit(START + 4);
    assert_eq!(cards(&s), [json!({"number":NUMBER})]);
}

#[test]
fn extension_null_is_a_value_until_the_key_is_removed() {
    for joining in [false, true] {
        let mut s = Store::new(if joining { Type::Preferences } else { Type::ExtensionData });
        s.turn_to(Type::ExtensionData, "ext\nkey");
        for (i, data) in [Some(json!(null)), Some(json!({"nested":[null,{"n":null}]})), Some(json!(null)), None].into_iter().enumerate() {
            let now = START + 1 + i as i64;
            s.net.0.borrow_mut().now = now;
            let value = data.as_ref().map(|d| json!({"data":d}));
            s.edit(now, value.as_ref());
            if joining && i == 0 { s.join(now); } else { s.commit(now); }
            memory::sync(&mut s.engine, &s.net, &|| now).unwrap();
            memory::sync(&mut s.other, &s.net, &|| now).unwrap();
            let remote = s.other.get(&s.key).unwrap().expect("a record even for null");
            assert_eq!((remote.deleted, remote.value), (data.is_none(), value), "{joining} {i}");
            s.give();
            assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
        }
        s.arrive(START + 6, Some(json!({"data":null})));
        s.give();
        assert_eq!(s.part().live().next().unwrap().1.text(3), Some("null"));
        s.arrive(START + 7, None);
        s.give();
        assert_eq!(s.part().live().count(), 0);
    }
}

#[test]
fn an_update_requests_one_full_read_across_all_stores() {
    let mut s = Store::new(Type::Preferences);
    for (version, read) in [("1", false), ("2", true), ("2", false)] {
        Bridge::open(&mut s.engine, "test", version).unwrap();
        assert_eq!(s.engine.must_read_everything(START + 1).unwrap(), read, "{version}");
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    }
}

/// A selection on the history page comes as one deletion per URL, in batches of up to 128.
#[test]
fn deleting_a_hundred_pages_from_fifty_thousand_visits() {
    let (mut s, account) = visits();
    let url = |i| format!("https://a.example/{i}");
    let pages = (0..50_000).map(|i| visit("test", i, &url(i))).collect();
    s.bridge.add_visits(&mut s.engine, PROFILE, pages, START + 50).unwrap();
    let t = Type::VisitDeletions;
    let entries = (0..100).map(|i| catalog_entry(t, &new_id(), json!({"url":url(i)}), START + 51)).collect();
    let start = std::time::Instant::now();
    s.bridge.commit(&mut s.engine, PROFILE, t, entries, START + 52).unwrap();
    let elapsed = start.elapsed();
    eprintln!("100 page deletions among 50,000 visits took {elapsed:?}");
    assert!(s.engine.arrived(t.kinds(), &s.shared).unwrap().is_empty(), "does not echo this deletion");
    let left: BTreeSet<_> = account(&s).into_iter().map(|v| v["url"].as_str().unwrap().to_string()).collect();
    assert_eq!(left.len(), 49_900);
    assert!((0..100).all(|i| !left.contains(&url(i))));
    assert!(elapsed < std::time::Duration::from_secs(2), "deletion took {elapsed:?}");
}

/// A join can give another account ID to a copy that has kept its full Chromium position.
#[test]
fn bookmarks_with_the_same_position_follow_their_account_names() {
    let mut s = Store::new(Type::Bookmarks);
    let order = to_order(&from_order("8", OTHERS));
    for (i, name) in [OTHERS, ADDRESS].into_iter().enumerate() {
        s.key.name = name.into();
        s.arrive(START + 1 + i as i64, Some(json!({"type":"link","title":name,"url":"https://a.example/",
            "profile":s.shared,"parent":"bar","order":order})));
        s.give();
    }
    let check = |s: &Store| {
        assert!(bytes(s.profile.mark(ADDRESS).unwrap()) < bytes(s.profile.mark(OTHERS).unwrap()));
        for name in [ADDRESS, OTHERS] {
            assert_eq!(s.engine.get(&Key::new("item", "", name)).unwrap().unwrap().value.unwrap()["order"], order);
        }
    };
    check(&s);
    CLOCK.set(START + 3);
    s.profile.change(OTHERS, |mut m| { m.set(11, "renamed"); m });
    s.commit(START + 3);
    s.give();
    check(&s);
    s.restart();
    assert!(s.bridge.updates(&mut s.engine, PROFILE, Type::Bookmarks).unwrap().entities.is_empty());
    s.key.name = ADDRESS.into();
    s.arrive(START + 4, None);
    s.give();
    assert_eq!(bytes(s.profile.mark(OTHERS).unwrap()), from_order(&order, OTHERS));
}

/// A link under two deleted folders survives the first delivery, then goes
/// away before its favicon is ready. Only its removal can prompt a retry.
#[test]
fn a_second_crash_does_not_hide_skipped_folder_deletions() {
    let mut s = Store::new(Type::Bookmarks);
    let t = Type::Bookmarks;
    let (child, other) = (new_id(), new_id());
    CLOCK.set(START + 1);
    s.profile.add(ADDRESS, BAR, 0, None, "outer");
    s.profile.add(OTHERS, ADDRESS, 0, None, "inner");
    s.commit(START + 1);
    s.give();
    memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    for id in [OTHERS, ADDRESS] {
        s.key.name = id.into();
        s.arrive(START + 2, None);
    }
    s.key.name = other.clone();
    s.arrive(START + 2, Some(json!({"type":"folder","title":"other","parent":"bar","profile":s.shared,"order":"8"})));
    CLOCK.set(START + 3);
    s.give_during(|p| p.add(&child, OTHERS, 0, Some("https://a.example/"), "pending"));
    assert!(s.profile.mark(ADDRESS).is_some() && s.profile.mark(OTHERS).is_some());
    s.restart();
    s.profile.change(&other, |mut m| { m.set(11, "kept"); m });
    let (changes, more) = s.part().fetch(t);
    assert!(more);
    assert_eq!(changes.iter().map(|(h, _)| h).collect::<Vec<_>>(), [&t.hash(&other)]);
    let done = s.bridge.commit(&mut s.engine, PROFILE, t, vec![s.profile.parts[&t].entity(&t.hash(&other))], START + 4).unwrap();
    s.part().confirm(t, changes, done);
    s.profile.remove(&child);
    s.restart();
    assert_eq!(s.part().changes().len(), 1);
    s.commit(START + 5);
    s.give();
    for id in [ADDRESS, OTHERS, &child] {
        assert!(s.profile.mark(id).is_none(), "{id} was left behind");
    }
    assert_eq!(s.profile.mark(&other).unwrap().text(11), Some("kept"));
    assert_eq!(s.engine.list("item", "").unwrap().len(), 1);
}

/// The marker for 128 confirmed edits can pass a delivery whose parent was
/// deleted locally. The deletion itself is in Chromium's next batch.
#[test]
fn a_skipped_subtree_survives_a_crash_between_bookmark_batches() {
    for crash in [false, true] {
        let mut s = Store::new(Type::Bookmarks);
        let t = Type::Bookmarks;
        let (parent, folder, child) = (new_id(), new_id(), new_id());
        CLOCK.set(START + 1);
        s.profile.add(&parent, BAR, 0, None, "parent");
        s.commit(START + 1);
        s.give();
        memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
        memory::sync(&mut s.other, &s.net, &|| START + 1).unwrap();
        let item = |id: &str| Key::new("item", "", id);
        let siblings: Vec<_> = (0..128).map(|_| new_id()).collect();
        for (i, id) in siblings.iter().enumerate() {
            s.other.edit(item(id), json!({"type":"folder","title":"other","parent":"bookmarks","profile":s.shared,"order":format!("{i:04x}1")}), START + 2).unwrap();
        }
        s.other.edit(item(&folder), json!({"type":"folder","title":"folder","parent":format!("item:{parent}"),"profile":s.shared,"order":"4"}), START + 2).unwrap();
        s.key = item(&child);
        s.arrive(START + 2, Some(json!({"type":"link","url":"https://a.example/","title":"child","parent":format!("item:{folder}"),"profile":s.shared,"order":"4"})));
        CLOCK.set(START + 3);
        s.give_during(|p| p.remove(&parent));
        assert!(s.profile.mark(&folder).is_none() && s.profile.mark(&child).is_none());
        let delivery = s.part().number.unwrap();
        for id in &siblings {
            s.profile.change(id, |mut m| { m.set(11, "edited"); m });
        }
        // SyncedBookmarkTracker returns live rows before tombstones.
        let (changes, _) = s.part().fetch(t);
        assert_eq!(changes.len(), 129);
        let first: Vec<_> = changes.into_iter().filter(|(h, _)| *h != t.hash(&parent)).collect();
        let entities: Vec<_> = first.iter().map(|(h, _)| s.part().entity(h)).collect();
        assert_eq!(entities.len(), 128);
        assert!(entities.iter().all(|e| e.version == delivery));
        let done = s.bridge.commit(&mut s.engine, PROFILE, t, entities, START + 4).unwrap();
        s.part().confirm(t, first, done);
        assert!(s.part().number.unwrap() > delivery);
        if crash {
            s.restart();
        }
        s.commit(START + 5);
        s.give();
        assert!(s.engine.get(&item(&parent)).unwrap().unwrap().deleted);
        assert_eq!(s.profile.mark(&folder).unwrap().text(14), Some(BAR));
        assert!(s.engine.get(&item(&child)).unwrap().unwrap().value.is_some());
        s.restart();
        s.commit(START + 6);
        s.give();
        assert_eq!(s.profile.mark(&child).and_then(|m| m.text(14)), Some(folder.as_str()), "crash {crash}");
        assert!(siblings.iter().all(|id| s.profile.mark(id).unwrap().text(11) == Some("edited")));
    }
}

/// The account has delivered the new link to Rust, but the person deleted
/// its space before Chromium could apply it. Only the old contents were seen.
#[test]
fn a_skipped_link_survives_deletion_of_its_space() {
    let mut results = Vec::new();
    for (apply, restart) in [(true, false), (true, true), (false, true)] {
        let mut two = super::places::Two::with_work();
        let [here, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Work"));
        let [office, remote] = [0, 1].map(|i| two.id(i, Type::Spaces, "Office"));
        let link = new_id();
        let t = Type::Bookmarks;
        two.act(1, |b| {
            let p = b.profiles.get_mut(&there).unwrap();
            let folder = p.own("tangent.space_uuid", Some(&remote)).unwrap();
            p.add(&link, &folder, 0, Some("https://unseen.example/"), "Unseen");
        });
        two.round_of(1, &there, t);
        two.sync(1);
        two.sync(0);
        two.act(0, |b| {
            let bridge = b.connections.get_mut(&(here.clone(), t)).unwrap();
            let updates = bridge.updates(b.engine.as_mut().unwrap(), &here, t).unwrap();
            assert!(updates.entities.iter().any(|e| e.hash == t.hash(&link) && !e.deleted));
            b.drop_space(&office);
            let p = b.profiles.get_mut(&here).unwrap();
            if apply {
                p.marks().number = updates.number;
                p.update(t, updates.entities);
            }
            assert!(p.mark(&link).is_none());
            if restart {
                b.store();
                b.crash();
            }
        });
        two.round(0, Type::Spaces);
        let view = two.settle();
        let links = bookmarks(&view);
        assert!(!links.iter().any(|l| l.contains("in the office")));
        assert!(links.iter().any(|l| l.contains("work bar")));
        let alive = two.browsers.iter().filter(|b| b.engine.as_ref().unwrap().get(&Key::new("item", "", &link)).unwrap().is_some_and(|c| !c.deleted)).count();
        results.push((alive, links.iter().filter(|l| l.contains("Unseen")).count()));
    }
    assert_eq!(results, [(2, 1); 3], "both account copies and one visible link");
}

#[test]
fn a_space_removal_spares_a_link_that_moved_out_on_either_mac() {
    for mover in [0, 1] {
        let mut two = super::places::Two::with_work();
        let work = two.id(mover, Type::Profiles, "Work");
        let office = two.id(0, Type::Spaces, "Office");
        two.act(mover, |b| {
            let p = b.profiles.get_mut(&work).unwrap();
            let id = field(p.marks().live().find(|(_, m)| field(m, 11) == "in the office").unwrap().1, 10);
            p.change(&id, |mut m| { m.set(14, BAR); m });
        });
        if mover == 1 {
            two.round_of(1, &work, Type::Bookmarks);
            two.sync(1);
        }
        two.act(0, |b| b.drop_space(&office));
        two.sync(0);
        two.round(0, Type::Spaces);
        let items = two.browsers[0].engine.as_ref().unwrap().list("item", "").unwrap();
        assert!(items.iter().any(|c| c.value.as_ref().is_some_and(|v| v["title"] == "in the office")), "mover {mover}");
        let view = two.settle();
        assert!(view.to_string().contains("in the office"), "mover {mover}");
    }
}

#[test]
fn a_catalog_removal_after_restart_uses_only_the_bookmarks_recorded_at_deletion() {
    for t in [Type::Spaces, Type::Profiles] {
        let mut results = Vec::new();
        for unknown in [false, true] {
            let mut pair = super::places::Two::with_work();
            let work = pair.id(0, Type::Profiles, "Work");
            let office = pair.id(0, Type::Spaces, "Office");
            let id = if t == Type::Spaces { &office } else { &work };
            pair.act(0, |b| {
                if t == Type::Spaces { b.drop_space(id) } else { b.drop_profile(id) }
                if unknown {
                    b.stored.get_mut(APP).unwrap().parts.get_mut(&t).unwrap().entries.get_mut(&entry_hash(t, id)).unwrap().removed.clear();
                }
                b.crash();
                if t == Type::Spaces {
                    assert!(b.profiles[&work].own("tangent.space_uuid", Some(&office)).is_none());
                }
            });
            pair.round(0, t);
            let title = if t == Type::Spaces { "in the office" } else { "work bar" };
            let items = pair.browsers[0].engine.as_ref().unwrap().list("item", "").unwrap();
            results.push(items.iter().any(|c| c.value.as_ref().is_some_and(|v| v["title"] == title)));
        }
        assert_eq!(results, [false, true], "{t:?}");
    }
}

#[test]
fn profile_removal_follows_a_renamed_bookmark_only_in_its_own_profile() {
    let mut s = Store::new(Type::Bookmarks);
    s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "Reading");
    s.profile.add(OTHERS, OTHER, 0, None, "Keep");
    s.part().number = None;
    s.join(START + 1);
    let name = |id: &str| s.engine.db().query_row(
        "SELECT name FROM app_renamed WHERE local = ?", [id], |r| r.get::<_, String>(0)).unwrap();
    let (reading, keep) = (name(ADDRESS), name(OTHERS));
    assert_ne!(reading, ADDRESS);
    let deletion = Entity {
        hash: entry_hash(Type::Profiles, PROFILE), deleted: true, time: START + 2,
        local: vec![PROFILE.into(), ADDRESS.into(), new_id()], ..Entity::default()
    };
    s.bridge.commit(&mut s.engine, APP, Type::Profiles, vec![deletion], START + 2).unwrap();
    assert!(s.engine.get(&Key::new("item", "", &reading)).unwrap().unwrap().deleted);
    assert!(!s.engine.get(&Key::new("item", "", &keep)).unwrap().unwrap().deleted);
}

#[test]
fn a_space_can_be_deleted_before_its_new_profile_sends_the_copy() {
    for restart in [false, true] {
        let mut two = super::places::Two::with_work();
        let work = two.id(0, Type::Profiles, "Work");
        let personal = two.id(0, Type::Profiles, "Personal");
        let office = two.id(0, Type::Spaces, "Office");
        let plain = new_id();
        two.act(0, |b| {
            let p = b.profiles.get_mut(&work).unwrap();
            let folder = p.own("tangent.space_uuid", Some(&office)).unwrap();
            p.add(&plain, &folder, 1, Some("https://plain.example/"), "plain");
        });
        two.settle();
        let b = &mut two.browsers[0];
        let p = &b.profiles[&work];
        let folder = p.own("tangent.space_uuid", Some(&office)).unwrap();
        let renamed = field(p.children(&folder).into_iter().find(|m| field(m, 11) == "in the office").unwrap(), 10);
        let engine = b.engine.as_ref().unwrap();
        let name: String = engine.db().query_row("SELECT name FROM app_renamed WHERE local = ?", [&renamed], |r| r.get(0)).unwrap();
        assert_ne!(name, renamed);
        let keys = [name, plain].map(|id| Key::new("item", "", &id));
        assert!(keys.iter().all(|key| engine.get(key).unwrap().is_some_and(|c| !c.deleted)));
        two.act(0, |b| {
            b.move_space(&office, &personal);
            if restart {
                b.crash();
            }
            b.drop_space(&office);
        });
        two.round(0, Type::Spaces);
        let engine = two.browsers[0].engine.as_ref().unwrap();
        assert!(keys.iter().all(|key| engine.get(key).unwrap().is_some_and(|c| c.deleted)), "restart {restart}");
        let view = two.settle().to_string();
        assert!(!view.contains("in the office") && !view.contains("plain") && view.contains("at home"));
    }
}

/// A contains B contains C. Move B under P, then A under C. Without a delivery
/// for C, Chromium sees two roots, and may try to put A inside itself first.
fn rotate_folders(c: &str, p: &str, edit: bool) {
    let mut s = Store::new(Type::Bookmarks);
    let (a, b) = (SPACE, ENGINE);
    for (id, parent) in [(p, BAR), (a, BAR), (b, a), (c, b)] {
        s.profile.add(id, parent, 0, None, id);
    }
    s.commit(START + 1);
    s.give();
    memory::sync(&mut s.engine, &s.net, &|| START + 1).unwrap();
    for (id, parent) in [(b, p), (a, c)] {
        s.key.name = id.into();
        let mut value = s.engine.get(&s.key).unwrap().unwrap().value.unwrap();
        value["parent"] = json!(format!("item:{parent}"));
        s.arrive(START + 2, Some(value));
    }
    let updates = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    let number = updates.number.unwrap();
    let count = updates.entities.len();
    if edit {
        // C stays inside A while B leaves it, so the attempted move of A is skipped too.
        s.profile.change(c, |mut m| { m.set(14, a); m });
    }
    s.part().number = Some(number);
    s.profile.update_marks(updates.entities);
    let parent = |s: &Store, id| field(s.profile.mark(id).unwrap(), 14);
    assert_eq!(parent(&s, b), p);
    if edit {
        assert_eq!(parent(&s, c), a);
        assert_eq!(parent(&s, a), BAR);
        s.commit(START + 3);
        s.give();
        // The account now has a cycle. Compare the repaired tree to a fresh read.
        let actual = (parent(&s, a), parent(&s, c));
        s.profile.parts.insert(Type::Bookmarks, Part::default());
        s.join(START + 4);
        assert_eq!(actual, (parent(&s, a), parent(&s, c)));
    } else {
        assert_eq!(parent(&s, a), c);
        assert_eq!(parent(&s, c), b);
        s.turn_to(Type::Bookmarks, c);
        assert_eq!(s.version(), number);
        assert!(s.bases().contains(&number));
    }
    assert_eq!(count, 3, "include only C between the two moves");
}

#[test]
fn a_folder_moves_below_a_former_descendant() {
    rotate_folders(ADDRESS, OTHERS, false);
}

#[test]
fn the_connecting_folder_also_has_a_base_in_the_other_root_order() {
    rotate_folders(OTHERS, ADDRESS, false);
}

#[test]
fn changing_the_connecting_folder_during_delivery_repairs_the_skipped_move() {
    rotate_folders(ADDRESS, OTHERS, true);
}

/// The card was committed first. Losing Web Data must not make an incoming
/// address the target of a dangling local GUID. A confirmed link must survive.
fn lose_billing_store(sent: bool) {
    for addresses_first in [true, false] {
        let mut s = Store::new(Type::Addresses);
        let billing = json!({"number": NUMBER, "address": OTHERS});
        if !sent {
            // After a duplicate was removed, this account name belongs to a
            // different local GUID. The open card editor still has the old one.
            for id in [ADDRESS, OTHERS] {
                s.turn_to(Type::Addresses, id);
                s.edit(START + 1, Some(&json!({"name": "Ada"})));
                s.commit(START + 1);
            }
            s.edit(START + 2, None);
            s.commit(START + 2);
            s.give();
            assert_eq!(field(s.part().live().next().unwrap().1, 15), ADDRESS);
        }
        s.turn_to(Type::Payments, CARD);
        s.join(START + 3);
        s.edit(START + 4, Some(&billing));
        s.commit(START + 4);
        assert_eq!(cards(&s), [json!({"number": NUMBER})]);
        if sent {
            s.turn_to(Type::Addresses, OTHERS);
            s.edit(START + 5, Some(&json!({"name": "Grace"})));
            s.commit(START + 5);
        }
        // No Updates between that commit and the loss of both stores.
        memory::sync(&mut s.engine, &s.net, &|| START + 6).unwrap();
        s.profile = Profile::default();
        s.bridge = Bridge::open(&mut s.engine, "test", "1").unwrap();
        let mut stores = [(Type::Addresses, OTHERS), (Type::Payments, CARD)];
        if !addresses_first { stores.reverse(); }
        for (t, name) in stores {
            s.turn_to(t, name);
            s.join(START + 7);
        }
        s.turn_to(Type::Payments, CARD);
        s.give();
        let expected = if sent { billing } else { json!({"number": NUMBER}) };
        assert_eq!((cards(&s), card_here(&s)), (vec![expected.clone()], expected), "addresses first = {addresses_first}");
        assert_eq!(s.engine.list("address", &s.shared).unwrap()[0].key.name, OTHERS);
    }
}

#[test]
fn a_restored_address_does_not_inherit_a_dangling_local_billing_reference() {
    lose_billing_store(false);
}

#[test]
fn a_confirmed_local_billing_reference_survives_losing_both_stores() {
    lose_billing_store(true);
}

#[test]
fn a_folder_request_waits_for_the_folder_to_exist() {
    let mut s = Store::new(Type::Bookmarks);
    s.new_space(START + 1);
    for (id, parent) in [(ADDRESS, format!("space:{SPACE}")), (OTHERS, "favorites".into())] {
        s.key.name = id.into();
        s.arrive(START + 2, Some(json!({"type":"folder", "title":"folder", "parent":parent, "profile":s.shared, "order":"8"})));
    }
    // The first request reached the UI before the workspace could create the folders.
    for round in 1..=2 {
        s.bridge.folders(&s.engine, PROFILE, vec![]).unwrap();
        let u = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
        assert_eq!((u.needs_spaces, u.needs_favorites), (vec![SPACE.to_string()], true), "request {round}");
        assert!(u.entities.is_empty());
        // These are Worker::wakes for a running bookmark store. The request
        // is outstanding, but by itself doesn't send us around again.
        assert!(!s.bridge.spaces_changed(&s.engine, PROFILE).unwrap());
        assert!(!s.bridge.has_arrived(&s.engine, PROFILE, s.t).unwrap());
        assert!(!s.bridge.moved(&s.engine, PROFILE, s.t).unwrap());
    }
    s.profile.ensure("tangent.space_uuid", SPACE);
    s.profile.ensure("tangent.favorites", "1");
    s.commit(START + 3);
    let u = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    assert!(!u.needs_favorites && u.needs_spaces.is_empty());
    assert_eq!(u.entities.len(), 2);
}

fn peer_default(s: &mut Store, at: i64) -> Option<Value> {
    s.net.0.borrow_mut().now = at;
    memory::sync(&mut s.engine, &s.net, &|| at).unwrap();
    memory::sync(&mut s.other, &s.net, &|| at).unwrap();
    let default = s.other.get(&Type::Preferences.key(&s.shared, DEFAULT)).unwrap().and_then(|c| c.value);
    if let Some(name) = default.as_ref().and_then(Value::as_str) {
        let actual = s.other.get(&Type::SearchEngines.key(&s.shared, name)).unwrap().and_then(|c| c.value).unwrap_or_default();
        for (field, value) in wiki().as_object().unwrap() {
            assert_eq!(&actual[field], value, "{name}");
        }
    }
    default
}

#[test]
fn a_custom_default_waits_for_the_account_name_on_join_and_edit() {
    for joining in [true, false] {
        let mut s = Store::new(Type::Addresses);
        s.turn_to(Type::Preferences, DEFAULT);
        if !joining {
            s.join(START);
        }
        s.edit(START + 1, Some(&json!(ENGINE)));
        if joining {
            s.join(START + 1);
        } else {
            s.commit(START + 1);
        }
        s.restart();
        s.give();
        assert_eq!(peer_default(&mut s, START + 2), None);
        assert_eq!(default_search(&s), (Value::Null, Some(ENGINE.into())));
        s.turn_to(Type::SearchEngines, ENGINE);
        s.edit(START + 3, Some(&wiki()));
        s.join(START + 3);
        let name = peer_default(&mut s, START + 4).unwrap();
        assert_ne!(name, json!(ENGINE));
        assert_eq!(default_search(&s), (name, Some(ENGINE.into())));
    }
}

#[test]
fn restarting_both_stores_never_publishes_a_local_engine_name() {
    let mut s = Store::new(Type::Addresses);
    for (t, name, value) in [(Type::Preferences, DEFAULT, json!(ENGINE)), (Type::SearchEngines, ENGINE, wiki())] {
        s.turn_to(t, name);
        s.edit(START, Some(&value));
        assert!(!s.start().unwrap());
        s.part().start_over(Some(START));
        s.commit(START);
        s.bridge.join(&mut s.engine, &[PROFILE], START).unwrap();
        s.give();
    }
    // Seed 3610000306. Neither store kept its number. Preferences restarts first.
    for (t, name) in [(Type::Preferences, DEFAULT), (Type::SearchEngines, ENGINE)] {
        s.turn_to(t, name);
        s.part().number = None;
        assert!(!s.start().unwrap());
    }
    if let Some(name) = peer_default(&mut s, START + 1) {
        assert_ne!(name, json!(ENGINE));
    }
}

#[test]
fn an_unresolved_choice_leaves_the_previous_account_default_alone() {
    let mut s = Store::new(Type::SearchEngines);
    s.turn_to(Type::Preferences, DEFAULT);
    s.join(START);
    s.arrive(START + 1, Some(json!(BUILT_IN)));
    s.give();
    s.edit(START + 2, Some(&json!(ENGINE)));
    s.commit(START + 2);
    s.restart();
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(ENGINE.into())));
    memory::sync(&mut s.engine, &s.net, &|| START + 3).unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 3).unwrap();
    assert_eq!(s.other.get(&s.key).unwrap().unwrap().value, Some(json!(BUILT_IN)));
    s.turn_to(Type::SearchEngines, ENGINE);
    s.edit(START + 4, Some(&wiki()));
    s.commit(START + 4);
    assert_eq!(peer_default(&mut s, START + 5), Some(json!(ENGINE)));
}

#[test]
fn a_newer_default_ends_the_wait_even_if_search_never_starts() {
    let mut s = Store::new(Type::Preferences);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 1, Some(&json!(ENGINE)));
    s.commit(START + 1);
    s.arrive(START + 2, Some(json!(BUILT_IN)));
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(BUILT_IN.into())));
    s.restart();
    s.give();
    assert_eq!(default_search(&s).1.as_deref(), Some(BUILT_IN));
}

#[test]
fn an_old_local_name_in_the_account_changes_neither_browser() {
    let mut s = Store::new(Type::Preferences);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 1, Some(&json!(ENGINE)));
    s.commit(START + 1);
    // Earlier builds recorded the same GUID in the setting and in app_shown.tab
    // before the engine had a record. The other Mac already chose a built-in.
    s.engine.replace(s.key.clone(), json!(ENGINE), START + 1).unwrap();
    let sync = |e: &mut Engine, net: &Net| memory::sync(e, net, &|| START + 2).unwrap();
    sync(&mut s.engine, &s.net);
    let mut peer = Bridge::open(&mut s.other, "peer", "1").unwrap();
    sync(&mut s.other, &s.net);
    start_catalog(&mut peer, &mut s.other, START + 2);
    assert_eq!(peer.shared(&s.other, "profile", PROFILE).unwrap(), Some(s.shared.clone()));
    assert!(!peer.start(&mut s.other, PROFILE, s.t, None).unwrap());
    let mut choice = catalog_entry(s.t, DEFAULT, json!({"": BUILT_IN}), START + 2);
    choice.hash.clone_from(&s.hash);
    peer.commit(&mut s.other, PROFILE, s.t, vec![choice], START + 2).unwrap();
    peer.join(&mut s.other, &[PROFILE], START + 2).unwrap();
    s.restart();
    let before = s.engine.get(&s.key).unwrap();
    s.give();
    assert_eq!(default_search(&s), (json!(ENGINE), Some(ENGINE.into())));
    assert!(peer.updates(&mut s.other, PROFILE, s.t).unwrap().entities.is_empty());
    assert_eq!(s.other.get(&s.key).unwrap(), before);
    assert_eq!(s.engine.get(&s.key).unwrap(), before);
    s.arrive(START + 3, Some(json!(BUILT_IN)));
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(BUILT_IN.into())));
    assert_eq!(s.other.get(&s.key).unwrap().unwrap().value, Some(json!(BUILT_IN)));
}

#[test]
fn choosing_an_engine_as_its_deletion_arrives_does_not_wait_forever() {
    let mut s = Store::new(Type::SearchEngines);
    s.arrive(START + 1, Some(wiki()));
    s.give();
    s.turn_to(Type::Preferences, DEFAULT);
    s.join(START + 2);
    s.arrive(START + 3, Some(json!(BUILT_IN)));
    s.give();
    s.turn_to(Type::SearchEngines, ENGINE);
    s.arrive(START + 4, None);
    // Chromium keeps the chosen engine until the preference changes.
    let deletion = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    assert_eq!(deletion.entities.len(), 1);
    assert!(deletion.entities[0].deleted);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 5, Some(&json!(ENGINE)));
    s.commit(START + 5);
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(BUILT_IN.into())));
    assert_eq!(s.engine.get(&s.key).unwrap(), s.other.get(&s.key).unwrap());
}

/// An engine arrives, is chosen nowhere, and another Mac deletes it. Chromium keeps an engine
/// that is the default, so the browser still has it when the person chooses it.
fn engine_deleted_elsewhere(s: &mut Store) {
    s.arrive(START + 1, Some(wiki()));
    s.give();
    s.turn_to(Type::Preferences, DEFAULT);
    s.join(START + 2);
    s.turn_to(Type::SearchEngines, ENGINE);
    s.arrive(START + 3, None);
}

/// Seed 1500015903. Without a choice in the account the setting still gets a record.
/// Otherwise the next start would join it again as if it had just been chosen.
#[test]
fn a_choice_of_a_deleted_engine_gives_way_to_an_older_account_choice() {
    let mut s = Store::new(Type::SearchEngines);
    engine_deleted_elsewhere(&mut s);
    let deletion = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    assert!(deletion.entities.len() == 1 && deletion.entities[0].deleted);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 9, Some(&json!(ENGINE)));
    s.commit(START + 9);
    s.give();
    assert_eq!(default_search(&s), (Value::Null, Some(ENGINE.into())));
    s.restart();
    s.give();
    assert_eq!(default_search(&s), (Value::Null, Some(ENGINE.into())));
    // Another Mac chose before this one did. Its choice arrives afterwards.
    s.arrive(START + 6, Some(json!(BUILT_IN)));
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(BUILT_IN.into())));
    assert_eq!(s.engine.get(&s.key).unwrap(), s.other.get(&s.key).unwrap());
}

/// Seed 1500009073. The choice is sent only after a restart, which forgets that the
/// engine was removed here. The account still says so.
#[test]
fn a_choice_sent_after_a_restart_still_finds_its_engine_deleted() {
    let mut s = Store::new(Type::SearchEngines);
    s.arrive(START + 1, Some(wiki()));
    s.give();
    s.turn_to(Type::Preferences, DEFAULT);
    s.join(START + 2);
    s.arrive(START + 3, Some(json!(BUILT_IN)));
    s.give();
    s.edit(START + 9, Some(&json!(ENGINE)));
    s.turn_to(Type::SearchEngines, ENGINE);
    s.arrive(START + 4, None);
    let deletion = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    assert!(deletion.entities.len() == 1 && deletion.entities[0].deleted);
    s.part().number = deletion.number;
    s.restart();
    s.give();
    let rows: i64 = s.engine.db().query_row("SELECT count(*) FROM app_shown WHERE profile = ? AND part = ?", [PROFILE, s.t.part()], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0, "the restart forgot the removed engine");
    s.turn_to(Type::Preferences, DEFAULT);
    s.commit(START + 9);
    s.give();
    assert_eq!(default_search(&s), (json!(BUILT_IN), Some(BUILT_IN.into())));
    assert_eq!(s.engine.get(&s.key).unwrap(), s.other.get(&s.key).unwrap());
}

/// Seed 1500024037. Without a choice in the account it waits for the engine, like a choice
/// of a new one.
#[test]
fn a_choice_of_a_deleted_engine_is_sent_once_this_browser_offers_the_engine_again() {
    let mut s = Store::new(Type::SearchEngines);
    engine_deleted_elsewhere(&mut s);
    let deletion = s.bridge.updates(&mut s.engine, PROFILE, s.t).unwrap();
    assert!(deletion.entities.len() == 1 && deletion.entities[0].deleted);
    s.turn_to(Type::Preferences, DEFAULT);
    s.edit(START + 5, Some(&json!(ENGINE)));
    s.commit(START + 5);
    s.give();
    assert_eq!(peer_default(&mut s, START + 6), None);
    // Chromium still has the engine, and the person edits it.
    s.turn_to(Type::SearchEngines, ENGINE);
    let mut edited = wiki();
    edited["title"] = json!("Wiki again");
    s.edit(START + 7, Some(&edited));
    s.commit(START + 7);
    s.give();
    s.turn_to(Type::Preferences, DEFAULT);
    s.give();
    s.net.0.borrow_mut().now = START + 8;
    memory::sync(&mut s.engine, &s.net, &|| START + 8).unwrap();
    memory::sync(&mut s.other, &s.net, &|| START + 8).unwrap();
    assert_eq!(s.other.get(&s.key).unwrap().and_then(|c| c.value), Some(json!(ENGINE)));
    assert_eq!(default_search(&s), (json!(ENGINE), Some(ENGINE.into())));
}

/// Seed 3610000918. A Mac joins while its UUID is deleted, then another Mac restores that UUID.
#[test]
#[ignore = "Losing the sync database also loses the account names of renamed bookmarks"]
fn a_revived_bookmark_keeps_its_own_name_on_a_second_join() {
    let mut s = Store::new(Type::Bookmarks);
    let link = json!({"type":"link", "title":"Reading", "url":"https://a.example/", "parent":"bar", "profile":s.shared, "order":"8"});
    s.arrive(START + 1, Some(link.clone()));
    s.arrive(START + 2, None);
    s.key.name = OTHERS.into();
    s.arrive(START + 3, Some(link.clone()));
    s.profile.add(ADDRESS, BAR, 0, Some("https://a.example/"), "Reading");
    s.part().number = None;
    s.join(START + 4);
    let mut renamed = link.clone();
    renamed["title"] = json!("Renamed");
    s.arrive(START + 5, Some(renamed));
    s.give();
    assert_eq!(field(s.profile.mark(ADDRESS).unwrap(), 11), "Renamed");
    s.key.name = ADDRESS.into();
    s.arrive(START + 6, Some(link));
    s.give();
    let titles = |s: &Store| {
        let mut titles = s.profile.children(BAR).iter().map(|m| field(m, 11)).collect::<Vec<_>>();
        titles.sort();
        titles
    };
    assert_eq!(titles(&s), ["Reading", "Renamed"]);
    s.restore(Connection::open_in_memory().unwrap());
    memory::sync(&mut s.engine, &s.net, &|| START + 7).unwrap();
    start_catalog(&mut s.bridge, &mut s.engine, START + 7);
    s.join_again(START + 8);
    assert_eq!(titles(&s), ["Reading", "Renamed"]);
    assert_eq!(s.engine.list("item", "").unwrap().len(), 2);
}
