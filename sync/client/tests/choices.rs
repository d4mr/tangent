//! What the person decided: what this device doesn't share, and what may be deleted everywhere. Also after a backup came back, with a new master key,
//! and next to other versions of the app.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::{Net, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Contents, Deletes, Device, Engine, Error, Key, Progress, Question, Session};

struct Mac {
    net: Net,
    session: Session,
    engine: Engine,
}

fn choice(without: &str) -> Choice {
    let kinds = ["profile", "space", "item", "password", "extension", "visit"];
    Choice { kinds: kinds.into_iter().filter(|k| *k != without).map(String::from).collect(), ..Default::default() }
}

impl Mac {
    fn new() -> Mac {
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let engine = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice("")).unwrap();
        let mut mac = Mac { net, session, engine };
        assert_eq!(mac.sync(), Progress::Idle);
        mac
    }

    fn now(&self) -> i64 {
        self.net.0.borrow_mut().now += 1000;
        self.net.0.borrow().now
    }

    fn sync(&mut self) -> Progress {
        self.engine.sync(&self.net, &|| self.net.0.borrow().now).unwrap()
    }

    fn edit(&mut self, kind: &str, profile: &str, name: &str, value: Value) {
        let now = self.now();
        self.engine.edit(Key::new(kind, profile, name), value, now).unwrap();
    }

    fn delete(&mut self, kind: &str, profile: &str, name: &str) {
        let now = self.now();
        self.engine.delete(Key::new(kind, profile, name), now).unwrap();
    }

    fn edit_all(&mut self, kind: &str, names: std::ops::Range<i32>) {
        names.for_each(|i| self.edit(kind, if kind == "item" { "" } else { "p" }, &i.to_string(), json!({"n": i})));
    }

    fn delete_all(&mut self, kind: &str, names: std::ops::Range<i32>) {
        names.for_each(|i| self.delete(kind, if kind == "item" { "" } else { "p" }, &i.to_string()));
    }

    fn asked(&mut self) -> Question {
        match self.sync() {
            Progress::AskAboutDeletes(question) => question,
            other => panic!("{other:?}"),
        }
    }

    fn gone(&self, kind: &str) -> usize {
        self.sent().iter().filter(|c| c.deleted && c.key.kind == kind).count()
    }

    /// The latest version of everything in the account, under the current master key.
    fn account(&self) -> BTreeMap<Key, Contents> {
        self.sent().into_iter().map(|c| (c.key.clone(), c)).collect()
    }

    /// How many of a kind the account still has.
    fn left(&self, kind: &str) -> usize {
        self.account().values().filter(|c| c.key.kind == kind && !c.deleted).count()
    }

    /// Another device replaces the master key, and this one signs in with it.
    fn new_master_key(&mut self) {
        let mut other = Engine::open(Connection::open_in_memory().unwrap(), self.session.clone(), choice("")).unwrap();
        self.session = other.replace_master_key(&self.net, &|| self.net.0.borrow().now, |_| json!({})).unwrap();
        self.start(choice(""));
    }

    /// The app starts again.
    fn start(&mut self, choice: Choice) {
        let db = std::mem::replace(&mut self.engine, Engine::open(Connection::open_in_memory().unwrap(), self.session.clone(), choice.clone()).unwrap()).close();
        self.engine = Engine::open(db, self.session.clone(), choice).unwrap();
    }

    fn store(&self) -> Store {
        self.net.0.borrow().store.clone()
    }

    /// The server lost everything and has an old backup again.
    fn restore(&self, backup: Store) {
        self.net.0.borrow_mut().store = Store { id: Bytes(random()), ..backup };
    }

    /// Everything that was ever uploaded, in order.
    fn sent(&self) -> Vec<Contents> {
        let server = self.net.0.borrow();
        server.store.log.iter().flat_map(|u| &u.2).map(|r| Contents::open(r, &self.session.account.0, &self.session.master).unwrap()).collect()
    }
}

fn link(parent: &str, profile: &str) -> Value {
    json!({"type": "link", "title": "secret", "url": "https://a.example/", "parent": parent, "order": "8", "profile": profile})
}

fn deletes(kind: &str, deleting: i64, left: i64) -> Deletes {
    Deletes { kind: kind.into(), deleting, left }
}

/// A yes is about what that question said, and nothing else.
#[test]
fn a_question_about_deletions_names_all_of_them() {
    let mut mac = Mac::new();
    for (kind, n) in [("item", 30), ("password", 60), ("extension", 3), ("visit", 9)] {
        mac.edit_all(kind, 0..n);
    }
    mac.sync();

    // Few of them, or less than half: no question.
    mac.delete_all("item", 0..2);
    mac.delete_all("password", 0..25);
    assert_eq!(mac.sync(), Progress::Idle);

    mac.delete_all("item", 2..27);
    mac.delete_all("password", 25..30);
    mac.delete_all("extension", 0..1);
    mac.delete_all("visit", 0..9);
    mac.edit("password", "p", "new", json!({}));
    let before = mac.sent().len();
    let first = mac.asked();
    assert_eq!(first.counts, [deletes("extension", 1, 2), deletes("item", 25, 3), deletes("password", 5, 31)]);
    assert_eq!(mac.asked(), first, "it keeps asking");
    assert_eq!(mac.sent().len(), before, "and sends nothing until then");

    // Meanwhile more are deleted, and there is a new question. The answer to the first one only comes now.
    mac.delete_all("password", 30..55);
    assert_eq!(mac.asked().counts, [deletes("extension", 1, 2), deletes("item", 25, 3), deletes("password", 30, 6)]);
    mac.engine.confirm_deletes(first);
    let second = mac.asked();
    assert_eq!(second.counts, [deletes("password", 25, 6)]);
    assert_eq!(mac.sent().len(), before);
    mac.engine.confirm_deletes(second.clone());
    assert_eq!(mac.sync(), Progress::Idle);
    assert_eq!([mac.gone("item"), mac.gone("password"), mac.gone("extension")], [27, 55, 1]);

    // The same things come back and are deleted again. An old yes isn't about that.
    mac.edit_all("item", 0..30);
    mac.edit_all("password", 30..55);
    mac.sync();
    mac.delete_all("item", 0..30);
    mac.delete_all("password", 30..55);
    mac.engine.confirm_deletes(second);
    assert_eq!(mac.asked().counts, [deletes("item", 30, 0), deletes("password", 25, 6)]);

    // Going back to an earlier moment was the person's own wish.
    let mut mac = Mac::new();
    mac.edit_all("item", 0..30);
    mac.sync();
    let now = mac.now();
    mac.engine.put_back((0..30).map(|i| (Key::new("item", "", &i.to_string()), None)).collect(), now).unwrap();
    assert_eq!(mac.sync(), Progress::Idle);
    assert_eq!(mac.gone("item"), 30);
}

/// Deleting a whole profile was one decision. Its bookmarks don't have it in their key. What others still had in it belongs to the first profile
/// from then on, so deleting that later is another decision.
#[test]
fn what_went_with_a_deleted_profile_is_no_question() {
    let mut mac = Mac::new();
    for p in ["work", "home"] {
        mac.edit("profile", "", p, json!({"title": p}));
    }
    for i in 0..30 {
        mac.edit("item", "", &i.to_string(), link("bar", "home"));
        mac.edit("password", "home", &i.to_string(), json!({}));
    }
    mac.sync();
    (0..30).for_each(|i| mac.delete("item", "", &i.to_string()));
    assert!(matches!(mac.sync(), Progress::AskAboutDeletes(_)));
    mac.delete("profile", "", "home");
    assert_eq!(mac.sync(), Progress::Idle);

    (30..60).for_each(|i| mac.edit("item", "", &i.to_string(), link("bar", "home")));
    mac.sync();
    (30..60).for_each(|i| mac.delete("item", "", &i.to_string()));
    assert_eq!(mac.asked().counts, [deletes("item", 30, 0)]);
}

/// Deleting the last of something asks as well, but not every small clean-up does.
#[test]
fn small_collections_are_safe_too() {
    for (kind, have, delete, asks) in [
        ("password", 12, 12, true), ("password", 12, 7, true), ("password", 12, 6, false), ("password", 4, 4, true), ("password", 5, 4, false),
        ("password", 1, 1, false), ("item", 2, 2, true), ("item", 6, 5, true), ("space", 3, 2, true), ("space", 3, 1, false), ("profile", 2, 1, false),
        ("extension", 3, 3, false),
    ] {
        let mut mac = Mac::new();
        for i in 0..have {
            mac.edit(kind, if ["password", "extension"].contains(&kind) { "p" } else { "" }, &i.to_string(), json!({"title": "a"}));
        }
        mac.sync();
        for i in 0..delete {
            mac.delete(kind, if ["password", "extension"].contains(&kind) { "p" } else { "" }, &i.to_string());
        }
        let asked = matches!(mac.sync(), Progress::AskAboutDeletes(_));
        assert_eq!((asked, mac.gone(kind)), (asks, if asks { 0 } else { delete }), "{delete} of {have} of kind {kind}");
    }
}

/// When the account's store is replaced, by a device that brings back an old backup or by a new master key, that's no way around the question.
#[test]
fn a_new_store_has_nothing_that_nobody_agreed_to() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..25);
    mac.sync();
    let backup = mac.store();
    mac.new_master_key();
    mac.sync();
    mac.edit_all("password", 25..26);
    mac.sync();

    mac.delete_all("password", 0..25);
    mac.edit("item", "", "unsent", json!({"title": "a"}));
    let question = mac.asked();
    let clock = || mac.net.0.borrow().now;
    assert_eq!(mac.engine.replace_master_key(&mac.net, &clock, |_| json!({})).err(), Some(Error::Broken("finish syncing first")));
    assert_eq!(mac.left("password"), 26);

    // The backup is from before the new master key. This device puts it under the current one.
    let before = mac.store();
    mac.restore(backup);
    let again = mac.asked();
    assert_eq!((mac.store().key, mac.store().id != before.id), (2, true));
    assert_eq!(again, question, "it's about the same deletions");
    assert_eq!((mac.left("password"), mac.left("item")), (25, 0), "nothing else from here is in it until then");
    mac.engine.confirm_deletes(again);
    assert_eq!(mac.sync(), Progress::Idle);
    // The server had lost the last password, and gets it back.
    assert_eq!((mac.left("password"), mac.left("item")), (1, 1));
}

/// What a device doesn't share is in the account all the same. Nothing of this device's own gets into a new store, and nothing of the account's is lost.
/// The server takes no empty store in place of one that isn't, so a backup that nobody can read gets what a device knows the account had.
#[test]
fn a_backup_that_cannot_be_read_does_not_stop_sync() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..9);
    mac.sync();
    let mut backup = mac.store();
    for record in backup.log.iter_mut().flat_map(|(_, _, records)| records) {
        record.sealed.0.iter_mut().for_each(|byte| *byte ^= 1);
    }
    mac.new_master_key();
    mac.delete_all("password", 0..8);

    // A device that has nothing of the account leaves it to the others.
    mac.restore(backup);
    let mut empty = Engine::open(Connection::open_in_memory().unwrap(), mac.session.clone(), choice("")).unwrap();
    assert_eq!(empty.sync(&mac.net, &|| mac.net.0.borrow().now), Err(Error::Later(None)));

    // This one brings back what it got or sent, and no deletion without asking.
    let question = mac.asked();
    assert_eq!((mac.gone("password"), mac.left("password")), (0, 1));
    mac.engine.undo_deletes(question).unwrap();
    assert_eq!((mac.sync(), mac.left("password")), (Progress::Idle, 1));
    assert_eq!(empty.sync(&mac.net, &|| mac.net.0.borrow().now), Ok(Progress::Idle));
}

#[test]
fn a_new_store_keeps_what_this_device_does_not_share() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..9);
    mac.edit("item", "", "link", json!({"title": "a"}));
    mac.sync();
    let backup = mac.store();
    mac.new_master_key();
    mac.sync();
    mac.edit("password", "p", "0", json!({"n": "unsent"}));
    mac.engine.choose(choice("password")).unwrap();
    mac.edit("password", "p", "1", json!({"n": "turned off"}));
    mac.delete_all("password", 2..9);
    mac.restore(backup);
    assert_eq!(mac.sync(), Progress::Idle);
    let clock = || mac.net.0.borrow().now;
    mac.session = mac.engine.replace_master_key(&mac.net, &clock, |_| json!({})).unwrap();
    assert_eq!(mac.sync(), Progress::Idle);
    assert_eq!((mac.store().key, mac.left("item")), (3, 1));
    for i in 0..9 {
        assert_eq!(mac.account()[&Key::new("password", "p", &i.to_string())].value, Some(json!({"n": i})));
    }
}

/// An older app can't read what a newer one has written. It leaves that alone, and takes it along into a new store.
#[test]
fn an_older_app_takes_a_newer_format_along() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..2);
    mac.sync();
    mac.engine.format = 2;
    mac.edit("password", "p", "0", json!({"n": "in a newer format"}));
    mac.edit("password", "p", "new", json!({"n": "in a newer format"}));
    mac.sync();
    let newer = mac.account();
    let backup = mac.store();

    let clock = || mac.net.0.borrow().now;
    let mut old = Engine::open(Connection::open_in_memory().unwrap(), mac.session.clone(), choice("")).unwrap();
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    let names = |e: &Engine| e.list("password", "p").unwrap().into_iter().map(|c| c.key.name).collect::<Vec<_>>();
    assert_eq!(names(&old), ["1"]);
    old.edit(Key::new("password", "p", "0"), json!({"n": "from an older app"}), clock() + 1).unwrap();
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    assert_eq!(mac.account(), newer, "it doesn't overwrite it either");

    mac.session = old.replace_master_key(&mac.net, &clock, |_| json!({})).unwrap();
    assert_eq!(mac.account(), newer);
    mac.restore(backup);
    let mut old = Engine::open(old.close(), mac.session.clone(), choice("")).unwrap();
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    assert_eq!((mac.store().key, mac.account()), (2, newer));

    // Once this app is updated as well, it reads them.
    old.format = 2;
    old.updated().unwrap();
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    assert_eq!(names(&old).len(), 3);
}

/// What it deleted before it learned that can't be sent. So there's nothing to ask about either, or it would ask for ever.
#[test]
fn an_older_app_does_not_ask_about_what_it_cannot_send() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..4);
    mac.sync();
    let clock = || mac.net.0.borrow().now;
    let mut old = Engine::open(Connection::open_in_memory().unwrap(), mac.session.clone(), choice("")).unwrap();
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    mac.engine.format = 2;
    mac.edit_all("password", 0..4);
    mac.sync();
    let newer = mac.account();
    (0..4).for_each(|i| old.delete(Key::new("password", "p", &i.to_string()), mac.now()).unwrap());
    let clock = || mac.net.0.borrow().now;
    assert_eq!(old.sync(&mac.net, &clock), Ok(Progress::Idle));
    assert_eq!(mac.account(), newer);
}

/// No means that everything the question named is in the browser again, with what went with a profile, and that sync goes on.
#[test]
fn a_no_brings_everything_back() {
    let mut mac = Mac::new();
    for p in ["p", "q", "r"] {
        mac.edit("profile", "", p, json!({"title": p}));
        mac.edit("password", p, "1", json!({"n": 1}));
        mac.edit("item", "", &format!("bookmark of {p}"), link("bookmarks", p));
    }
    mac.edit_all("password", 2..9);
    mac.sync();
    let before = mac.account();
    for p in ["q", "r"] {
        mac.delete("item", "", &format!("bookmark of {p}"));
        mac.delete("profile", "", p);
    }
    mac.delete_all("password", 2..9);
    let question = mac.asked();
    assert_eq!(question.counts, [deletes("password", 7, 1), deletes("profile", 2, 1)]);
    mac.delete("password", "p", "1"); // after the question, so the answer isn't about it
    mac.edit("item", "", "new", link("bookmarks", "p"));

    mac.engine.undo_deletes(question.clone()).unwrap();
    assert_eq!(mac.sync(), Progress::Idle);
    let mut after = mac.account();
    assert!(after.remove(&Key::new("item", "", "new")).is_some());
    assert!(after[&Key::new("password", "p", "1")].deleted);
    assert_eq!(after.iter().filter(|(k, c)| before[k] != **c).count(), 1);
    let arrived = |kind, profile| mac.engine.arrived(&[kind], profile).unwrap().iter().filter(|c| !c.deleted).count();
    assert_eq!((arrived("profile", ""), arrived("item", ""), arrived("password", "p")), (2, 2, 7));
    assert_eq!((arrived("password", "q"), arrived("password", "r")), (1, 1));

    // A late answer isn't about what was deleted again, whether that was sent or not.
    mac.delete("password", "p", "2");
    assert_eq!(mac.sync(), Progress::Idle);
    mac.delete("password", "p", "3");
    mac.engine.undo_deletes(question).unwrap();
    assert_eq!(mac.sync(), Progress::Idle);
    for (name, deleted) in [("2", true), ("3", true), ("4", false)] {
        assert_eq!(mac.account()[&Key::new("password", "p", name)].deleted, deleted, "{name}");
    }
}

/// Two devices can each put one folder into the other one. Then one of the two is shown elsewhere (8.1), until the other one moves out again.
#[test]
fn moving_a_folder_out_of_a_circle_shows_the_other_one_in_it() {
    let mut mac = Mac::new();
    let mut second = Engine::open(Connection::open_in_memory().unwrap(), mac.session.clone(), choice("")).unwrap();
    for (engine, name, parent) in [(&mut mac.engine, "a", "item:b"), (&mut second, "b", "item:a")] {
        engine.edit(Key::new("item", "", name), json!({"type": "folder", "parent": parent, "profile": "p"}), 1).unwrap();
    }
    mac.sync();
    while second.sync(&mac.net, &|| mac.net.0.borrow().now).unwrap() != Progress::Idle {}
    mac.sync();
    let all = mac.engine.arrived(&["item"], "").unwrap();
    assert_eq!(all.len(), 1);
    mac.engine.applied(&all).unwrap();

    mac.edit("item", "", "a", json!({"parent": "bookmarks"}));
    assert!(mac.engine.has_arrived().unwrap(), "the browser has to arrange them again");
    mac.engine.applied(&mac.engine.arrived(&["item"], "").unwrap()).unwrap();
    mac.edit("item", "", "a", json!({"title": "A"}));
    assert!(!mac.engine.has_arrived().unwrap(), "but not after every edit");
}

/// Another version of the app had this device's database. Then it starts like a device that has just signed in, and deletes nothing.
#[test]
fn another_versions_database_starts_over() {
    for layout in [0, 999] {
        let mut mac = Mac::new();
        mac.edit_all("password", 0..9);
        mac.sync();
        let before = mac.account();
        mac.delete_all("password", 0..9);
        let db = mac.engine.close();
        db.execute_batch(&format!("DROP TABLE items; CREATE TABLE items(id, something_else); CREATE TABLE of_the_browser(a); PRAGMA user_version = {layout}")).unwrap();

        let other = Session { account: Bytes([2; 16]), ..mac.session.clone() };
        let path = std::env::temp_dir().join(format!("tangent-layout-{}-{layout}", std::process::id()));
        db.execute("VACUUM INTO ?", [path.to_str().unwrap()]).unwrap();
        let error = Engine::open(Connection::open(&path).unwrap(), other, choice("")).err();
        assert_eq!(error, Some(Error::Broken("this data belongs to another account")));

        // The refusal changed nothing, so the right account can still open it.
        mac.engine = Engine::open(Connection::open(&path).unwrap(), mac.session.clone(), choice("")).unwrap();
        assert_eq!(mac.engine.waiting(), Ok(0));
        assert!(mac.engine.db().prepare("SELECT * FROM of_the_browser").is_err());
        assert_eq!(mac.sync(), Progress::Idle);
        assert_eq!((mac.account(), mac.engine.list("password", "p").unwrap().len()), (before, 9));
        assert_eq!(mac.engine.arrived(&["password"], "p").unwrap().len(), 9, "the browser gets all of it again");
        drop(mac);
        std::fs::remove_file(&path).unwrap();
    }
}

/// Another device writes this, and what arrives of it doesn't open here, until [`mend`].
fn write_unreadable(mac: &Mac) -> Vec<tangent_sync::wire::Record> {
    let (mut other, clock) = (other(mac), || mac.net.0.borrow().now);
    other.edit(Key::new("password", "p", "odd"), json!({"n": "odd"}), clock()).unwrap();
    assert_eq!(other.sync(&mac.net, &clock), Ok(Progress::Idle));
    let mut server = mac.net.0.borrow_mut();
    let records = &mut server.store.log.last_mut().unwrap().2;
    let good = records.clone();
    records[0].sealed.0 = vec![7; 60];
    good
}

fn mend(mac: &Mac, n: usize, good: Vec<tangent_sync::wire::Record>) {
    mac.net.0.borrow_mut().store.log[n].2 = good;
}

fn other(mac: &Mac) -> Engine {
    let session = Session { device: Device::new("other"), ..mac.session.clone() };
    let mut other = Engine::open(Connection::open_in_memory().unwrap(), session, choice("")).unwrap();
    other.sync(&mac.net, &|| mac.net.0.borrow().now).unwrap();
    other
}

impl Mac {
    fn must_read(&self) -> bool {
        self.engine.must_read_everything(self.net.0.borrow().now).unwrap()
    }

    /// Whether another version of the app reads everything when it takes over.
    fn update_reads(&mut self) -> bool {
        assert!(!self.must_read());
        self.engine.updated().unwrap();
        self.must_read()
    }

    fn has_odd(&self) -> bool {
        self.engine.get(&Key::new("password", "p", "odd")).unwrap().is_some()
    }
}

/// The version before may have skipped a record that this one can read. Nothing else needs a full read after an update.
#[test]
fn an_update_reads_everything_only_if_something_could_not_be_read() {
    // The record can arrive in a download, over the socket or in a full read, which must not forget what it skipped itself.
    for how in ["download", "socket", "full read"] {
        let mut mac = Mac::new();
        mac.edit_all("password", 0..3);
        mac.sync();
        assert!(!mac.update_reads(), "{how}: it has all of it");
        let good = write_unreadable(&mac);
        let n = mac.store().log.len() - 1;
        match how {
            "socket" => {
                let message = {
                    let server = mac.net.0.borrow();
                    let (number, at, records) = server.store.log.last().unwrap();
                    json!({"store": server.store.id, "upload": {"n": number, "at": at, "records": records}}).to_string()
                };
                let now = mac.now();
                assert_eq!(mac.engine.received(message.as_bytes(), now), Ok(true));
            }
            "full read" => mac.engine.read_everything().unwrap(),
            _ => {}
        }
        mac.sync();
        assert!(!mac.has_odd());
        assert!(mac.update_reads(), "{how}");
        mac.engine.updated().unwrap(); // another update before the first sync
        assert!(mac.must_read(), "{how}");
        mac.sync();
        assert!(mac.update_reads(), "{how}: this version couldn't read it either");
        mend(&mac, n, good);
        mac.sync();
        assert!(mac.has_odd(), "{how}");
        assert!(!mac.update_reads(), "{how}: it has all of it again");
    }
}

/// The note about a record that can't be read is stored together with the position after it, or not at all.
#[test]
fn an_interrupted_download_still_knows_what_it_skipped() {
    let mut mac = Mac::new();
    write_unreadable(&mac);
    let full = "CREATE TEMP TRIGGER full BEFORE INSERT ON state WHEN NEW.name = 'position' BEGIN SELECT RAISE(ABORT, 'full'); END";
    let state = |mac: &Mac| -> Vec<(String, String)> {
        let mut rows = mac.engine.db().prepare("SELECT name, CAST(value AS TEXT) FROM state WHERE name IN ('position', 'readable') ORDER BY name").unwrap();
        rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    let before = state(&mac);
    assert_eq!(before.len(), 2);
    mac.engine.db().execute_batch(full).unwrap();
    assert!(matches!(mac.engine.sync(&mac.net, &|| mac.net.0.borrow().now), Err(Error::Local(_))));
    assert_eq!(state(&mac), before);
    mac.engine.db().execute_batch("DROP TRIGGER full").unwrap();
    mac.sync();
    assert_eq!(state(&mac), [("position".to_string(), "1".to_string())]);
    // The full read that follows an update is stopped too. It's still due, and so is the reason for it.
    assert!(mac.update_reads());
    mac.engine.db().execute_batch(full).unwrap();
    assert!(mac.engine.sync(&mac.net, &|| mac.net.0.borrow().now).is_err());
    mac.engine.db().execute_batch("DROP TRIGGER full").unwrap();
    assert!(mac.must_read());
    assert_eq!(state(&mac), [("position".to_string(), "1".to_string())]);
}

/// Nobody knows what a version without the note skipped, neither the one before the first that has it nor one that someone went back to.
#[test]
fn a_version_that_took_no_notes_proves_nothing() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..3);
    mac.sync();
    assert_eq!(mac.engine.db().execute("DELETE FROM state WHERE name = 'readable'", []), Ok(1));
    assert!(mac.update_reads(), "a database from before");
    mac.sync();
    assert!(!mac.update_reads(), "only once");
    // An older version always reads everything when it takes over, and skips this without a word.
    mac.now();
    let kept = "CREATE TEMP TRIGGER kept BEFORE DELETE ON state WHEN OLD.name = 'readable' BEGIN SELECT RAISE(IGNORE); END;
                CREATE TEMP TRIGGER same BEFORE INSERT ON state WHEN NEW.name = 'readable' BEGIN SELECT RAISE(IGNORE); END;";
    mac.engine.db().execute_batch(kept).unwrap();
    write_unreadable(&mac);
    mac.engine.read_everything().unwrap();
    mac.sync();
    mac.engine.db().execute_batch("DROP TRIGGER kept; DROP TRIGGER same").unwrap();
    assert!(mac.update_reads());
}

#[path = "../build.rs"]
mod build;

/// Whoever changes how records are taken from the account needn't remember anything: any change to any file of the library is another number.
#[test]
fn every_file_of_the_library_counts() {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let (path, to) = (entry.as_ref().unwrap().path(), to.join(entry.as_ref().unwrap().file_name()));
            if path.is_dir() { copy(&path, &to) } else { std::fs::copy(&path, &to).map(|_| ()).unwrap() }
        }
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let there = std::env::temp_dir().join(format!("tangent-source-{}", std::process::id()));
    copy(&source, &there);
    let now = build::number(&source);
    assert_eq!(build::number(&there), now, "it doesn't depend on where the source is");
    let note: String = Mac::new().engine.db().query_row("SELECT value FROM state WHERE name = 'readable'", [], |r| r.get(0)).unwrap();
    assert!(note.contains(&now), "{note} isn't from this source");
    for file in ["engine.rs", "record.rs", "crypto.rs", "wire.rs", "join.rs", "cookies.rs", "cookies/events.rs", "lib.rs"].map(|f| there.join(f)) {
        let before = std::fs::read(&file).unwrap();
        std::fs::write(&file, [&before[..], b"\n"].concat()).unwrap();
        assert_ne!(build::number(&there), now, "{file:?}");
        std::fs::write(&file, before).unwrap();
    }
    std::fs::write(there.join("cookies/new.rs"), "").unwrap();
    assert_ne!(build::number(&there), now, "a new file");
    std::fs::remove_dir_all(there).unwrap();
}

/// Whatever is there instead of the note of this very source, from another version or by accident, is no reason to skip a full read.
#[test]
fn only_the_exact_note_of_this_source_saves_a_full_read() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..3);
    mac.sync();
    let note: String = mac.engine.db().query_row("SELECT value FROM state WHERE name = 'readable'", [], |r| r.get(0)).unwrap();
    let mut other: Value = serde_json::from_str(&note).unwrap();
    other[2] = json!("");
    let without = json!([other[0], other[1]]).to_string();
    for odd in [json!(other.to_string()), json!(without), json!(""), json!("null"), json!(1), json!(null)] {
        mac.engine.db().execute("UPDATE state SET value = json_extract(?, '$[0]') WHERE name = 'readable'", [json!([odd]).to_string()]).unwrap();
        assert!(mac.update_reads(), "{odd}");
        mac.sync();
        assert!(!mac.update_reads(), "only once");
    }
    mac.engine.db().execute("UPDATE state SET value = zeroblob(9) WHERE name = 'readable'", []).unwrap();
    assert!(mac.update_reads());
}

/// What this device can't read any more isn't noticed until someone asks for it. An update looks, without the network.
#[test]
fn an_update_finds_what_is_damaged_here() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..3);
    mac.sync();
    let id = Key::new("password", "p", "1").id(&mac.session.master);
    assert_eq!(mac.engine.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [id.0]), Ok(1));
    assert!(mac.update_reads());
    mac.sync();
    assert_eq!(mac.engine.list("password", "p").unwrap().len(), 3);
}

/// Someone sets up another Mac from this one, or copies the profile, now or from a backup. The note goes along with exactly what it's about.
#[test]
fn a_copied_database_knows_what_its_copy_lacks() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..3);
    mac.sync();
    let copy = |mac: &Mac| {
        let mut db = Connection::open_in_memory().unwrap();
        assert_eq!(rusqlite::backup::Backup::new(mac.engine.db(), &mut db).unwrap().step(-1), Ok(rusqlite::backup::StepResult::Done));
        let session = Session { device: Device::new("another Mac"), ..mac.session.clone() };
        let store = Net::new(1, 1);
        store.0.borrow_mut().faults = false;
        Mac { net: store, session: session.clone(), engine: Engine::open(db, session, choice("")).unwrap() }
    };
    let (whole, good) = (copy(&mac), write_unreadable(&mac));
    let n = mac.store().log.len() - 1;
    mac.sync();
    for (what, mut other, reads) in [("from before", whole, false), ("after it skipped something", copy(&mac), true)] {
        {
            let (here, mut there) = (mac.net.0.borrow(), other.net.0.borrow_mut());
            (there.now, there.store) = (here.now, here.store.clone());
        }
        assert_eq!(other.update_reads(), reads, "{what}");
        other.sync();
        assert!(!other.has_odd() && other.update_reads(), "{what}: now it has skipped that as well");
        mend(&other, n, good.clone());
        other.sync();
        assert!(other.has_odd(), "{what}");
        assert_eq!(other.engine.list("password", "p").unwrap().len(), 4);
    }
}

/// Newer and older versions that know another format look again. One that knows the same can't do more with those records.
#[test]
fn an_update_reads_everything_if_it_knows_another_format() {
    let mut mac = Mac::new();
    let mut newer = other(&mac);
    newer.format = 2;
    let clock = || mac.net.0.borrow().now;
    newer.edit(Key::new("password", "p", "odd"), json!({"n": "in a newer format"}), clock()).unwrap();
    newer.sync(&mac.net, &clock).unwrap();
    mac.sync();
    assert!(mac.engine.needs_update().unwrap() && !mac.has_odd());
    assert!(!mac.update_reads(), "it still can't read that");
    mac.engine.format = 2;
    assert!(mac.update_reads());
    mac.sync();
    assert!(mac.has_odd() && !mac.engine.needs_update().unwrap());
    // Back to the older version, which would misread it.
    mac.engine.format = 1;
    assert!(mac.update_reads());
    mac.edit("password", "p", "odd", json!({"n": "from an older app"}));
    mac.sync();
    assert!(mac.engine.needs_update().unwrap());
    assert_eq!(mac.account()[&Key::new("password", "p", "odd")].value, Some(json!({"n": "in a newer format"})));
}

/// An update that knows another kind takes what this device skipped so far, and one that knows fewer leaves it in the account.
#[test]
fn an_update_that_knows_another_kind_reads_everything() {
    let mut mac = Mac::new();
    mac.edit_all("password", 0..3);
    mac.edit_all("visit", 0..3);
    mac.sync();
    let reopen = |mac: Mac, without: &str| {
        let engine = Engine::open(mac.engine.close(), mac.session.clone(), choice(without)).unwrap();
        Mac { engine, ..mac }
    };
    let visits = |mac: &Mac| mac.engine.list("visit", "p").unwrap().len();
    mac = reopen(mac, "visit");
    mac.sync();
    assert_eq!(visits(&mac), 0);
    mac = reopen(mac, "visit");
    assert!(!mac.update_reads(), "nothing to gain while it's still unknown or turned off");
    mac = reopen(mac, "");
    assert!(mac.must_read());
    mac.sync();
    assert_eq!(visits(&mac), 3);
}
