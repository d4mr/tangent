//! What an update of the app costs on the network.
#[path = "../../client/tests/common/memory.rs"]
mod memory;

use std::cell::{Cell, RefCell};

use memory::{Net, START};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::wire::{Answer, Bytes, NoAnswer};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Key, Progress, Session, Transport};
use tangent_sync_chromium::Bridge;

/// Counts calls and the bytes of their answers.
struct Counted {
    net: Net,
    calls: RefCell<Vec<(String, usize)>>,
    /// After this many more answers the connection is gone.
    left: Cell<usize>,
}

impl Transport for Counted {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        self.left.set(self.left.get().checked_sub(1).ok_or(NoAnswer)?);
        let answer = self.net.call(method, path, credential, body)?;
        self.calls.borrow_mut().push((path.into(), answer.body.len()));
        Ok(answer)
    }
}

impl Counted {
    fn take(&self) -> (usize, usize, usize) {
        let calls = self.calls.take();
        let from_the_start = calls.iter().filter(|c| c.0.contains("after=0&") || c.0.ends_with("after=0")).count();
        (from_the_start, calls.len(), calls.iter().map(|c| c.1).sum())
    }
}

fn bookmark(i: usize) -> (Key, Value) {
    let value = json!({"type": "link", "title": format!("Page {i}"), "url": format!("https://site{i}.example/"), "parent": "bar", "profile": "p", "order": format!("{i:08x}1")});
    (Key::new("item", "", &format!("{i:032x}")), value)
}

/// A synced device, and an account with this many bookmarks in uploads of a hundred.
fn synced(bookmarks: usize) -> (Engine, Counted) {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: vec![] };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let now = net.0.borrow().now;
    for (n, all) in (0..bookmarks).collect::<Vec<_>>().chunks(100).enumerate() {
        let records = all.iter().map(|i| {
            let (key, value) = bookmark(*i);
            Contents::new(key, START, value).seal(&session.account.0, &session.master)
        }).collect();
        net.0.borrow_mut().store.log.push((n as u64 + 1, now, records));
        net.0.borrow_mut().store.last += 1;
    }
    let choice = Choice { kinds: ["profile", "space", "item"].map(String::from).into(), ..Default::default() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
    let net = Counted { net, calls: RefCell::default(), left: Cell::new(usize::MAX) };
    Bridge::open(&mut engine, "test", "1").unwrap();
    engine.sync(&net, &|| START).unwrap();
    net.take();
    (engine, net)
}

/// Each Nightly is a build of its own. What a new one costs must not grow with the account, or an edit waits for all of that.
#[test]
fn an_update_downloads_nothing_again() {
    for bookmarks in [0, 1, 2_000] {
        let (mut engine, net) = synced(bookmarks);
        for version in ["2", "3", "2"] {
            Bridge::open(&mut engine, "test", version).unwrap();
            let (key, value) = bookmark(1_000_000);
            engine.edit(key, json!({"title": version, "url": value["url"]}), START).unwrap();
            assert_eq!(engine.sync(&net, &|| START), Ok(Progress::Idle));
            let (from_the_start, calls, bytes) = net.take();
            assert_eq!(calls, 2, "{bookmarks} bookmarks, {version}: one look and one upload");
            assert!(from_the_start == 0 || bookmarks == 0, "{bookmarks} bookmarks, {version}");
            assert!(bytes < 1000, "{bytes} bytes for {bookmarks} bookmarks");
        }
    }
}

/// The last full read, for a database from before the note about what was skipped. It starts over until one gets through, and edits survive that.
#[test]
fn an_interrupted_full_read_is_still_due() {
    let (mut engine, net) = synced(2_000);
    engine.db().execute("DELETE FROM state WHERE name = 'readable'", []).unwrap();
    Bridge::open(&mut engine, "test", "2").unwrap();
    let (key, value) = bookmark(1_000_000);
    engine.edit(key.clone(), value, START).unwrap();
    for (answers, version) in [(0, "2"), (1, "2"), (4, "3")] {
        net.left.set(answers);
        assert_eq!(engine.sync(&net, &|| START), Err(Error::Later(None)));
        Bridge::open(&mut engine, "test", version).unwrap();
        assert!(engine.must_read_everything(START).unwrap(), "after {answers} answers");
        assert_eq!(engine.waiting(), Ok(1));
    }
    net.left.set(usize::MAX);
    net.take();
    assert_eq!(engine.sync(&net, &|| START), Ok(Progress::Idle));
    assert_eq!(net.take().0, 1);
    assert_eq!((engine.waiting(), engine.list("item", "").unwrap().len()), (Ok(0), 2_001));
    assert_eq!(net.net.0.borrow().store.log.last().unwrap().2[0].id, key.id(&engine.session().master));
    Bridge::open(&mut engine, "test", "4").unwrap();
    assert!(!engine.must_read_everything(START).unwrap());
}

/// The app ends between any two steps of an update. The next start of the same version still knows what's left to do.
#[test]
fn an_update_can_be_interrupted_before_its_first_sync() {
    for skipped in [true, false] {
        let (mut engine, net) = synced(200);
        if skipped {
            engine.db().execute("DELETE FROM state WHERE name = 'readable'", []).unwrap();
        }
        let restart = |engine: Engine| {
            let (session, choice) = (engine.session().clone(), engine.choice().clone());
            Engine::open(engine.close(), session, choice).unwrap()
        };
        // It ends right before the new version is stored, and then right after.
        engine.db().execute_batch("CREATE TEMP TRIGGER ends BEFORE UPDATE OF version ON app_number BEGIN SELECT RAISE(ABORT, 'the app ended'); END").unwrap();
        assert!(Bridge::open(&mut engine, "test", "2").is_err());
        engine.db().execute_batch("DROP TRIGGER ends").unwrap();
        for _ in 0..2 {
            engine = restart(engine);
            Bridge::open(&mut engine, "test", "2").unwrap();
            assert_eq!(engine.must_read_everything(START).unwrap(), skipped);
        }
        engine = restart(engine);
        assert_eq!(engine.sync(&net, &|| START), Ok(Progress::Idle));
        assert_eq!((net.take().0 > 0, engine.list("item", "").unwrap().len()), (skipped, 200));
    }
}
