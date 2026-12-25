//! A full read goes on after the network failed, and ends like one that nothing interrupted.
//!
//! RUNS=100000 cargo test --release --test resume. With SEED=123 only that history, and START_SEED begins there.

mod common;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{DAY, Dice, HOUR, Net, START, Store};
use rusqlite::Connection;
use serde_json::json;
use tangent_sync::crypto::{Master, random};
use tangent_sync::live::{Line, News, Pace, Socket, State};
use tangent_sync::record::days;
use tangent_sync::wire::{Answer, Blob, Bytes, NoAnswer, Record};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Host, Key, Live, Progress, Session, Transport};

/// Runs something before each call, which also says whether an answer arrives. Remembers the downloads that did.
struct Link<F> {
    net: Net,
    before: F,
    pages: RefCell<Vec<String>>,
}

impl<F: Fn(&Net) -> bool> Transport for Link<F> {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        if !(self.before)(&self.net) {
            return Err(NoAnswer);
        }
        if method == "GET" {
            self.pages.borrow_mut().push(path.into());
        }
        self.net.call(method, path, credential, body)
    }
}

impl<F: Fn(&Net) -> bool> Link<F> {
    fn new(net: Net, before: F) -> Link<F> {
        net.0.borrow_mut().faults = false;
        Link { net, before, pages: RefCell::default() }
    }

    /// The downloads since the last time, and how many of them began at the first upload.
    fn take(&self) -> (usize, usize) {
        let pages = self.pages.take();
        (pages.len(), pages.iter().filter(|p| p.contains("after=0&") || p.ends_with("after=0")).count())
    }
}

fn session() -> Session {
    Session { account: Bytes(random()), device: Device::new("test"), master: Master::new(1), old: Vec::new() }
}

fn open(db: Connection, session: &Session) -> Engine {
    let kinds = ["profile", "space", "item", "password", "tabs"].map(String::from).into();
    Engine::open(db, session.clone(), Choice { kinds, ..Default::default() }).unwrap()
}

fn upload(net: &Net, records: Vec<Record>) {
    let mut server = net.0.borrow_mut();
    let now = server.now;
    server.store.last += 1;
    let n = server.store.last;
    server.store.log.push((n, now, records));
}

fn note(session: &Session, i: usize, time: i64) -> Record {
    Contents::new(Key::new("password", "p", &i.to_string()), time, json!(time)).seal(&session.account.0, &session.master)
}

/// An account with this many uploads. The server answers with three of them at a time.
fn account(session: &Session, uploads: usize) -> Net {
    let net = Net::new(1, 1);
    (0..uploads).for_each(|i| upload(&net, vec![note(session, i, START)]));
    net
}

/// The server puts a backup back.
fn restore(net: &Net, backup: &Store) {
    let mut server = net.0.borrow_mut();
    server.store = Store { id: Bytes(random()), since: server.now, ..backup.clone() };
}

/// Everything a device remembers. For each record it has what's inside, and which upload of the account has the same bytes. What the device sealed
/// itself is in none, because sealing the same thing twice gives other bytes.
fn all(engine: &Engine, net: &Net) -> BTreeMap<String, String> {
    let server = net.0.borrow();
    let session = engine.session();
    let mut all = BTreeMap::new();
    for (table, name, rest) in [
        ("items", "hex(id)", "json_array(kind, profile, time, gone, waiting, fresh, home)"),
        ("newer", "hex(id)", "''"),
        ("lost", "hex(id)", "at"),
        ("before_join", "hex(id)", "json_array(time, waiting, fresh, home)"),
        ("state", "name", "CASE WHEN typeof(value) = 'blob' THEN hex(value) ELSE value END"),
    ] {
        let (id, sealed) = if table == "state" || table == "newer" { ("NULL", "NULL") } else { ("id", "sealed") };
        let mut rows = engine.db().prepare(&format!("SELECT {name}, CAST({rest} AS TEXT), {id}, {sealed} FROM {table}")).unwrap();
        let mut rows = rows.query([]).unwrap();
        while let Some(r) = rows.next().unwrap() {
            let inside = r.get::<_, Option<[u8; 16]>>(2).unwrap().map(|id| {
                let sealed: Vec<u8> = r.get(3).unwrap();
                let same = |(n, _, records): &(u64, i64, Vec<Record>)| records.iter().any(|r| r.id.0 == id && r.sealed.0 == sealed).then_some(*n);
                let upload = server.store.log.iter().find_map(same);
                let contents = [0, days("tabs")].iter().find_map(|days| {
                    let record = Record { id: Bytes(id), days: *days, sealed: Blob(sealed.clone()) };
                    Contents::open(&record, &session.account.0, &session.master).ok()
                });
                (upload, contents)
            });
            all.insert(format!("{table} {}", r.get::<_, String>(0).unwrap()), format!("{:?} {inside:?}", r.get::<_, Option<String>>(1).unwrap()));
        }
    }
    all
}

/// Some versions of a few things: edits, deletions, what only a newer app reads, and what nobody can read.
fn records(session: &Session, dice: &mut Dice, now: i64) -> Vec<Record> {
    let mut records: BTreeMap<Bytes<16>, Record> = BTreeMap::new();
    for _ in 0..1 + dice.roll(4) {
        let (kind, profile) = [("profile", ""), ("space", ""), ("item", ""), ("password", "a"), ("password", "b"), ("tabs", "a"), ("x-later", "a")][dice.roll(7)];
        let key = Key::new(kind, profile, ["a", "b", "c", "d"][dice.roll(4)]);
        let time = now - dice.roll(100) as i64 * HOUR;
        let mut contents = if dice.chance(if kind == "profile" { 5.0 } else { 25.0 }) {
            Contents::deletion(key, time, None)
        } else {
            let (place, home) = (["bar", "space:a", "item:b"][dice.roll(3)], ["a", "b"][dice.roll(2)]);
            Contents::new(key, time, json!({"title": dice.roll(5), "parent": place, "profile": home, "password": dice.roll(3).to_string()}))
        };
        if !contents.deleted && kind != "tabs" && dice.chance(5.0) {
            contents.format = 2;
        }
        let mut record = contents.seal(&session.account.0, &session.master);
        if dice.chance(3.0) {
            record.sealed = Blob(vec![7; 60]);
        }
        records.insert(record.id, record);
    }
    records.into_values().collect()
}

/// One device downloads the store in pieces, while others upload, the server merges and old backups come back. A copy of it, made just before the
/// last piece, reads everything at once. They must remember the same.
fn history(seed: u64) -> Result<bool, String> {
    let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9) ^ 0x5eed);
    let (session, net) = (session(), Net::new(1, seed));
    net.0.borrow_mut().faults = false;
    let uploads = |net: &Net, dice: &mut Dice, most: usize| for _ in 0..dice.roll(most) {
        let now = net.0.borrow().now;
        upload(net, records(&session, dice, now));
    };
    uploads(&net, &mut dice, 12);
    let mut engine = open(Connection::open_in_memory().unwrap(), &session);
    if dice.chance(70.0) {
        // It has synced before, and has something of its own.
        let clock = || net.0.borrow().now;
        common::sync(&mut engine, &net, &clock).map_err(|e| format!("{e:?}"))?;
        for i in 0..dice.roll(5) {
            let key = Key::new(["password", "item"][dice.roll(2)], "", ["a", "b", "c", "e"][dice.roll(4)]);
            if dice.chance(30.0) { engine.delete(key, clock()) } else { engine.edit(key, json!({"title": 10 + i}), clock()) }.unwrap();
        }
        if dice.chance(50.0) {
            let own = (0..2).map(|i| (Key::new("password", "a", ["a", "e"][i]), json!({"password": dice.roll(3).to_string()}), 0)).collect();
            engine.join(own, clock()).unwrap();
        }
        net.0.borrow_mut().now += dice.roll(40) as i64 * DAY;
        engine.read_everything().unwrap();
    }
    uploads(&net, &mut dice, 30);

    let (dice, backup, cuts, calls) = (RefCell::new(dice), RefCell::new(None), Cell::new(0), Cell::new(0));
    let link = Link::new(net, |net| {
        calls.set(calls.get() + 1);
        if calls.get() > 60 {
            return true; // or the store could grow faster than it's read
        }
        let mut dice = dice.borrow_mut();
        match dice.roll(100) {
            0..25 => uploads(net, &mut dice, 5),
            25..40 => net.0.borrow_mut().merge(),
            40..45 => *backup.borrow_mut() = Some(net.0.borrow().store.clone()),
            45..50 => if let Some(old) = &*backup.borrow() { restore(net, old) },
            _ => {}
        }
        let answers = dice.chance(60.0);
        cuts.set(cuts.get() + u32::from(!answers));
        answers
    });
    let clock = || link.net.0.borrow().now;
    let before = loop {
        let copy = copy(&engine, &format!("random-{seed}"));
        match engine.step(&link, &clock) {
            Ok(Progress::More) if !engine.must_read_everything(clock()).unwrap() => break copy,
            Ok(Progress::More) | Err(Error::Later(None)) => {}
            other => return Err(format!("{other:?}")),
        }
        let mut dice = dice.borrow_mut();
        link.net.0.borrow_mut().now += [0, HOUR, 30 * HOUR][usize::from(dice.chance(20.0)) + usize::from(dice.chance(5.0))];
        if dice.chance(20.0) {
            // The person goes on meanwhile.
            engine.edit(Key::new("password", "a", "b"), json!({"password": "mine"}), clock()).unwrap();
        }
    };
    same(&engine, open(before, &session), &link.net)?;
    Ok(cuts.get() > 0)
}

/// Whether the device remembers exactly what its copy from before does after it reads everything at once.
fn same(engine: &Engine, mut before: Engine, net: &Net) -> Result<(), String> {
    let clock = || net.0.borrow().now;
    assert!(before.must_read_everything(clock()).unwrap());
    before.step(net, &clock).map_err(|e| format!("{e:?}"))?;
    let (mine, whole) = (all(engine, net), all(&before, net));
    match mine.keys().chain(whole.keys()).find(|name| mine.get(*name) != whole.get(*name)) {
        Some(name) => Err(format!("{name}\n  in pieces: {:?}\n  at once:   {:?}", mine.get(name), whole.get(name))),
        None => Ok(()),
    }
}

/// A copy of a device's database, as it is now.
fn copy(engine: &Engine, name: &str) -> Connection {
    let name = format!("file:{name}-{}?mode=memory&cache=shared", std::process::id());
    let copy = Connection::open(&name).unwrap();
    engine.db().execute("VACUUM INTO ?", [&name]).unwrap();
    copy
}

/// Runs one in `each` of the histories, and returns how many had something go missing on the way, and how many there were.
fn histories(each: u64, one: fn(u64) -> Result<bool, String>) -> (u64, u64) {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let first = number("SEED").or_else(|| number("START_SEED")).unwrap_or(0);
    let runs = if number("SEED").is_some() { 1 } else { (number("RUNS").unwrap_or(300) / each).max(1) };
    let jobs = number("JOBS").unwrap_or(4).clamp(1, 8);
    let some = |job| (first + job..first + runs).step_by(jobs as usize).map(|seed| (seed, one(seed))).collect::<Vec<_>>();
    let results: Vec<_> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..jobs).map(|job| s.spawn(move || some(job))).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    let failed: Vec<_> = results.iter().filter_map(|(seed, r)| Some((seed, r.as_ref().err()?))).collect();
    failed.iter().take(5).for_each(|(seed, why)| println!("SEED={seed}: {why}"));
    assert_eq!(failed.len(), 0, "of {runs} histories");
    (results.iter().filter(|r| r.1 == Ok(true)).count() as u64, runs)
}

#[test]
fn pieces_give_the_same_as_one_read() {
    let (interrupted, runs) = histories(1, history);
    assert!(runs < 100 || interrupted > runs / 2, "most of them must be interrupted");
}

/// What another device does while this one waits: it edits, deletes, moves and adds things, and sends that.
fn elsewhere(mac: &mut Engine, net: &Net, dice: &mut Dice) {
    for _ in 0..1 + dice.roll(4) {
        let now = net.0.borrow().now;
        let (kind, profile) = [("item", ""), ("item", ""), ("item", ""), ("password", "a"), ("password", "b"), ("tabs", "a"), ("space", ""), ("profile", "")][dice.roll(8)];
        let key = Key::new(kind, profile, ["a", "b", "c", "d", "e", "f"][dice.roll(6)]);
        let place = ["bar", "space:a", "space:b", "item:a", "item:b"][dice.roll(5)];
        match dice.roll(if matches!(kind, "space" | "profile") { 20 } else { 4 }) {
            0 => mac.delete(key, now),
            1 => mac.edit(key, json!({"parent": place, "order": dice.roll(9).to_string()}), now),
            _ => mac.edit(key, json!({"title": dice.roll(1000), "type": "folder"}), now),
        }.unwrap();
    }
    assert_eq!(common::sync(mac, net, &|| net.0.borrow().now), Ok(Progress::Idle));
}

/// The account of a device that has done something for a while, and a second one that knew some of it and has edits of its own.
fn two_devices(session: &Session, dice: &mut Dice, db: Connection) -> (Engine, Engine, Net) {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let clock = || net.0.borrow().now;
    let [mut mac, mut engine] = [Connection::open_in_memory().unwrap(), db].map(|db| open(db, session));
    // One that nobody deletes. The deletion of the last profile is never sent, so the others would keep it.
    mac.edit(Key::new("profile", "", "z"), json!({"title": "Home"}), clock()).unwrap();
    let known = dice.roll(3);
    for part in 0..3 {
        if part == known {
            assert_eq!(common::sync(&mut engine, &net, &clock), Ok(Progress::Idle));
            for i in 0..dice.roll(4) {
                engine.edit(Key::new(["password", "item"][i % 2], ["a", ""][i % 2], ["a", "b", "g"][dice.roll(3)]), json!({"title": "mine"}), clock()).unwrap();
            }
            if dice.chance(30.0) {
                engine.delete(Key::new("item", "", "c"), clock()).unwrap();
            }
        }
        for _ in 0..1 + dice.roll(6) {
            elsewhere(&mut mac, &net, dice);
        }
        if dice.chance(30.0) {
            let now = clock();
            upload(&net, records(session, dice, now));
        }
    }
    net.0.borrow_mut().now += [0, 40 * DAY][dice.roll(2)]; // after that, the server merges
    engine.read_everything().unwrap();
    (mac, engine, net)
}

/// The download is cut once, before the page with this number, or with `None` before every page. Returns whether it got there.
fn cut(seed: u64, page: Option<usize>) -> Result<bool, String> {
    let mut dice = Dice(seed.wrapping_mul(0x51_7cc1) ^ 0xc07);
    let session = session();
    let (mut mac, mut engine, net) = two_devices(&session, &mut dice, Connection::open_in_memory().unwrap());
    let (arrived, cuts) = (Cell::new(0), Cell::new(0));
    let link = Link::new(net, |_| {
        let up = page.map_or(cuts.get() > arrived.get(), |page| arrived.get() != page || cuts.get() > 0);
        if up { arrived.set(arrived.get() + 1) } else { cuts.set(cuts.get() + 1) };
        up
    });
    let clock = || link.net.0.borrow().now;
    for _ in 0..200 {
        let before = copy(&engine, &format!("cut-{seed}-{page:?}"));
        match engine.step(&link, &clock) {
            Ok(Progress::More) => {
                assert_eq!(link.take().1, 1, "it began more than once");
                return same(&engine, open(before, &session), &link.net).map_err(|why| format!("cut before page {page:?}: {why}")).map(|()| cuts.get() > 0);
            }
            Err(Error::Later(None)) => {}
            other => return Err(format!("{other:?}")),
        }
        if dice.chance(80.0) {
            elsewhere(&mut mac, &link.net, &mut dice);
        }
        if dice.chance(50.0) {
            link.net.0.borrow_mut().merge();
        }
    }
    Err("it never ends".into())
}

/// Also while another device goes on. That is many reads for each history, so there are fewer. The reads in pieces and at once end with the same rows, and with the same bytes from the account.
#[test]
fn a_cut_at_any_page_changes_nothing() {
    let (interrupted, runs) = histories(10, |seed| {
        for page in 0.. {
            if !cut(seed, Some(page))? {
                break;
            }
        }
        cut(seed, None)
    });
    assert_eq!(interrupted, runs);
}

/// The app ends before any page, with nothing but its files left. They have nothing of the half download, and everything from before it.
#[test]
fn an_app_that_is_killed_begins_again() {
    let folder = std::env::temp_dir().join(tangent_sync::new_id());
    for seed in 0..6 {
        for page in 0.. {
            let (now, then) = (folder.join(format!("{seed}-{page}")), folder.join(format!("{seed}-{page}-killed")));
            [&now, &then].into_iter().for_each(|f| std::fs::create_dir_all(f).unwrap());
            let (session, mut dice) = (session(), Dice(seed));
            let (_, mut engine, net) = two_devices(&session, &mut dice, Connection::open(now.join("database")).unwrap());
            let before = copy(&engine, &format!("kill-{seed}-{page}"));
            let calls = Cell::new(0);
            let link = Link::new(net, |_| {
                if calls.replace(calls.get() + 1) == page {
                    // What a process leaves behind that is killed here.
                    for file in ["database", "database-wal"] {
                        std::fs::copy(now.join(file), then.join(file)).unwrap();
                    }
                    return false;
                }
                true
            });
            let clock = || link.net.0.borrow().now;
            let ended = engine.step(&link, &clock);
            drop(engine);
            if ended.is_ok() {
                assert!(page > 1, "{page} pages");
                break;
            }
            link.take();
            let mut again = open(Connection::open(then.join("database")).unwrap(), &session);
            let rows = |e: &Engine| all(e, &link.net).into_iter().filter(|(name, _)| name != "state clock").collect::<Vec<_>>();
            let before = open(before, &session);
            assert_eq!(rows(&again), rows(&before));
            assert_eq!(again.step(&link, &clock), Ok(Progress::More));
            assert_eq!(link.take().1, 1);
            same(&again, before, &link.net).unwrap();
        }
    }
    std::fs::remove_dir_all(folder).unwrap();
}

/// Fails after each page. All pages together are downloaded once, whatever the size of the account.
#[test]
fn no_page_is_downloaded_twice() {
    for uploads in [0, 1, 3, 4, 30, 300] {
        let session = session();
        let up = Cell::new(false);
        let link = Link::new(account(&session, uploads), |_| up.replace(!up.get()));
        let mut engine = open(Connection::open_in_memory().unwrap(), &session);
        let (pages, mut tries) = (uploads.div_ceil(3).max(1), 0);
        while engine.must_read_everything(START).unwrap() {
            assert!(matches!(engine.step(&link, &|| START), Ok(Progress::More) | Err(Error::Later(None))));
            tries += 1;
            assert!(tries <= pages + 1, "{uploads} uploads: it doesn't get further");
        }
        assert_eq!(link.take(), (pages, 1), "{uploads} uploads");
        assert_eq!(tries, pages + 1);
        assert_eq!(engine.list("password", "p").unwrap().len(), uploads);
        assert_eq!(engine.waiting(), Ok(0));
    }
}

/// What makes a full read begin again at the first upload, after two of four pages.
#[test]
fn an_old_part_is_never_used() {
    let session = session();
    let left = Cell::new(2);
    let link = Link::new(account(&session, 12), |_| left.replace(left.get().max(1) - 1) > 0);
    let clock = || link.net.0.borrow().now;
    let mut engine = open(Connection::open_in_memory().unwrap(), &session);
    let begin = |engine: &mut Engine| {
        engine.read_everything().unwrap();
        left.set(2);
        assert_eq!(engine.step(&link, &clock), Err(Error::Later(None)));
        assert_eq!(link.take(), (2, 1));
        left.set(usize::MAX);
    };

    // The rule: it goes on, also almost a day later.
    begin(&mut engine);
    link.net.0.borrow_mut().now += DAY - 1;
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert_eq!(link.take(), (2, 0));

    // It's finished, and somebody wants another one.
    engine.read_everything().unwrap();
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert_eq!(link.take(), (4, 1));

    // Somebody wants another one before it's finished. The server lost something that had arrived, and only this shows it.
    begin(&mut engine);
    link.net.0.borrow_mut().store.log[0].2.clear();
    engine.read_everything().unwrap();
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert_eq!(link.take(), (4, 1));
    assert_eq!(engine.waiting(), Ok(1));
    assert_eq!(common::sync(&mut engine, &link, &clock), Ok(Progress::Idle));
    link.take();

    // Too long ago, by a clock that went on or back.
    for time in [DAY, -DAY] {
        begin(&mut engine);
        link.net.0.borrow_mut().now += time;
        assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
        assert_eq!(link.take(), (5, 1));
    }

    // Another store. The server says so once, and nothing of the old one stays.
    begin(&mut engine);
    let lost = Key::new("password", "p", "0");
    let mut backup = link.net.0.borrow().store.clone();
    backup.log.iter_mut().for_each(|u| u.2.retain(|r| r.id != lost.id(&session.master)));
    restore(&link.net, &backup);
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert!(engine.must_read_everything(clock()).unwrap());
    link.take();
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert_eq!(link.take(), (5, 1));
    assert_eq!(engine.waiting(), Ok(1), "what the backup lacks was lost there");
    assert_eq!(common::sync(&mut engine, &link, &clock), Ok(Progress::Idle));

    // A full read that isn't due any more. That only happens if the clock is set back after a month.
    let month = 31 * DAY;
    link.net.0.borrow_mut().now += month;
    left.set(2);
    assert_eq!(engine.step(&link, &clock), Err(Error::Later(None)));
    left.set(usize::MAX);
    link.net.0.borrow_mut().now -= month;
    assert_eq!(engine.step(&link, &clock), Ok(Progress::Idle));
    link.net.0.borrow_mut().now += month;
    link.take();
    assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
    assert_eq!(link.take().1, 1);
}

/// Changes the answers to downloads.
struct Wrong<'a, F>(&'a Net, F);

impl<F: Fn(&mut serde_json::Value)> Transport for Wrong<'_, F> {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let mut answer = self.0.call(method, path, credential, body)?;
        if method == "GET" && answer.status == 200 {
            let mut page = serde_json::from_slice(&answer.body).unwrap();
            (self.1)(&mut page);
            answer.body = serde_json::to_vec(&page).unwrap();
        }
        Ok(answer)
    }
}

/// The server says itself that a store or an upload isn't there. This is about one that is wrong about it, or another one behind the same address.
#[test]
fn a_page_that_does_not_fit_starts_over() {
    let session = session();
    let left = Cell::new(2);
    let link = Link::new(account(&session, 12), |_| left.replace(left.get().max(1) - 1) > 0);
    let clock = || link.net.0.borrow().now;
    let changes: [(&str, fn(&mut serde_json::Value), Result<Progress, Error>); 7] = [
        ("another store", |page| page["store"] = json!(Bytes([7u8; 16])), Ok(Progress::More)),
        ("another key", |page| page["key"] = json!(2), Ok(Progress::More)),
        ("the same store, but it went back", |page| (page["last"], page["uploads"], page["more"]) = (json!(3), json!([]), json!(false)), Ok(Progress::More)),
        ("uploads from before", |page| page["uploads"][0]["n"] = json!(1), Err(Error::Broken("uploads are out of order"))),
        ("uploads in another order", |page| page["uploads"].as_array_mut().unwrap().reverse(), Err(Error::Broken("uploads are out of order"))),
        ("a record without its bytes", |page| page["uploads"][0]["records"][0]["sealed"] = json!(null), Err(Error::Broken("an answer isn't what the protocol says"))),
        ("another page altogether", |page| *page = json!("Sign in to the Wi-Fi"), Err(Error::Broken("an answer isn't what the protocol says"))),
    ];
    for (what, change, says) in changes {
        let mut engine = open(Connection::open_in_memory().unwrap(), &session);
        left.set(2);
        assert_eq!(engine.step(&link, &clock), Err(Error::Later(None)));
        assert_eq!(engine.step(&Wrong(&link.net, change), &clock), says, "{what}");
        assert!(engine.must_read_everything(START).unwrap());
        assert!(!engine.has_arrived().unwrap(), "{what}: nothing of it was stored");
        left.set(usize::MAX);
        link.take();
        assert_eq!(engine.step(&link, &clock), Ok(Progress::More));
        assert_eq!(link.take(), (4, 1), "{what}");
        assert_eq!((engine.list("password", "p").unwrap().len(), engine.waiting()), (12, Ok(0)));
    }
}

/// What was downloaded belongs to one engine, which has one account. The next one starts with nothing, also in the same database.
#[test]
fn another_account_gets_nothing_of_it() {
    let [ada, eve] = [(); 2].map(|()| session());
    let left = Cell::new(2);
    let link = Link::new(account(&ada, 12), |_| left.replace(left.get().max(1) - 1) > 0);
    let mut engine = open(Connection::open_in_memory().unwrap(), &ada);
    assert_eq!(engine.step(&link, &|| START), Err(Error::Later(None)));
    let choice = engine.choice().clone();
    let refused = Engine::open(engine.close(), eve.clone(), choice);
    assert!(matches!(refused, Err(Error::Broken("this data belongs to another account"))));
    let link = Link::new(account(&eve, 6), |_| true);
    let mut engine = open(Connection::open_in_memory().unwrap(), &eve);
    assert_eq!(engine.step(&link, &|| START), Ok(Progress::More));
    assert_eq!(link.take(), (2, 1));
    assert_eq!(engine.list("password", "p").unwrap().len(), 6);
}

/// If a full read ever missed something, through a fault here or on the server, the account must not lose it: the device then sends its own older
/// copy, and that loses against the later one. So the next full read mends it.
fn missing(seed: u64) -> Result<bool, String> {
    let mut dice = Dice(seed ^ 0x3155);
    let session = session();
    let (mut mac, mut engine, net) = two_devices(&session, &mut dice, Connection::open_in_memory().unwrap());
    let clock = || net.0.borrow().now;
    let read = |engine: &mut Engine| {
        engine.read_everything().unwrap();
        common::sync(engine, &net, &clock).map_err(|e| format!("{e:?}"))
    };
    // Both have everything, and only then this one misses some of it.
    for _ in 0..3 {
        read(&mut engine)?;
        read(&mut mac)?;
    }
    if mac.needs_update().unwrap() {
        return Ok(false); // each keeps the last version of that item it could read, and those can differ
    }
    elsewhere(&mut mac, &net, &mut dice);
    let shown = |e: &Engine| {
        let kinds = [("profile", ""), ("space", ""), ("item", ""), ("password", "a"), ("password", "b"), ("password", ""), ("tabs", "a")];
        kinds.iter().flat_map(|(kind, profile)| e.list(kind, profile).unwrap()).map(|c| (c.key, (c.time, c.value))).collect::<BTreeMap<_, _>>()
    };
    let right = shown(&mac);
    let (dice, missed) = (RefCell::new(dice), Cell::new(0));
    let wrong = Wrong(&net, |page: &mut serde_json::Value| {
        for upload in page["uploads"].as_array_mut().unwrap() {
            upload["records"].as_array_mut().unwrap().retain(|_| {
                let keep = dice.borrow_mut().chance(60.0);
                missed.set(missed.get() + u32::from(!keep));
                keep
            });
        }
    });
    engine.read_everything().unwrap();
    assert_eq!(engine.step(&wrong, &clock), Ok(Progress::More));
    common::sync(&mut engine, &net, &clock).map_err(|e| format!("{e:?}"))?;
    common::sync(&mut mac, &net, &clock).map_err(|e| format!("{e:?}"))?;
    let check = |whose: &str, device: &Engine| {
        let now = shown(device);
        match right.keys().chain(now.keys()).find(|key| right.get(*key) != now.get(*key)) {
            Some(key) => Err(format!("{whose}: {key:?} is {:?} and not {:?}", now.get(key), right.get(key))),
            None => Ok(()),
        }
    };
    check("the other device at once", &mac)?;
    for _ in 0..2 {
        read(&mut engine)?;
        read(&mut mac)?;
    }
    check("the other device", &mac)?;
    check("this device", &engine)?;
    Ok(missed.get() > 0)
}

#[test]
fn a_read_that_misses_something_loses_nothing() {
    let (missed, runs) = histories(1, missing);
    assert!(runs < 100 || missed > runs / 2, "most of them must miss something");
}

/// A new master key copies what the account has now, and reads the copy back. Neither may use anything from before.
#[test]
fn a_new_master_key_reads_everything_itself() {
    let session = session();
    let left = Cell::new(2);
    let link = Link::new(account(&session, 12), |_| left.replace(left.get().max(1) - 1) > 0);
    let clock = || link.net.0.borrow().now;
    let [mut half, mut engine] = [0, 1].map(|_| open(Connection::open_in_memory().unwrap(), &session));
    assert_eq!(half.step(&link, &clock), Err(Error::Later(None)));
    left.set(usize::MAX);
    engine.sync(&link, &clock).unwrap();
    for cut in 0.. {
        link.take();
        left.set(cut);
        let done = engine.replace_master_key(&link, &clock, |_| json!({}));
        left.set(usize::MAX);
        let next = match done {
            Ok(next) => next,
            Err(why) => {
                assert_eq!(why, Error::Later(None));
                continue;
            }
        };
        assert!(cut > 6, "{cut}");
        assert_eq!(link.take().1, 2, "the store, and the new one");
        assert_eq!(engine.sync(&link, &clock), Ok(Progress::Idle));
        assert_eq!(engine.list("password", "p").unwrap().len(), 12);

        // The one that had half of the old store finds another one, which its key doesn't open.
        assert_eq!(half.step(&link, &clock), Ok(Progress::More));
        assert_eq!(half.step(&link, &clock), Err(Error::SignedOut));
        let mut half = common::with_key(half, &next);
        link.take();
        assert_eq!(half.step(&link, &clock), Ok(Progress::More));
        assert_eq!(link.take().1, 1);
        assert_eq!(half.sync(&link, &clock), Ok(Progress::Idle));
        assert_eq!(half.list("password", "p").unwrap().len(), 12);
        return;
    }
}

/// A computer whose network answers as long as `up` says so.
struct Computer {
    link: Mutex<(Net, usize)>,
    up: fn(usize) -> bool,
    states: Mutex<Vec<State>>,
}

struct Silent;

impl Socket for Silent {
    fn send(&mut self, _: &str) {}
}

impl Transport for Computer {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let mut link = self.link.lock().unwrap();
        link.1 += 1;
        if (self.up)(link.1) { link.0.call(method, path, credential, body) } else { Err(NoAnswer) }
    }
}

impl Host for Computer {
    fn now(&self) -> i64 {
        START
    }

    fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> {
        Box::new(Silent)
    }

    fn tell(&self, news: News) {
        if let News::State(state) = news {
            self.states.lock().unwrap().push(state);
        }
    }
}

/// The wait after a failure doubles, but not while the download gets further.
#[test]
fn progress_keeps_the_wait_short() {
    let pace = Pace { retry: Duration::from_millis(20), longest_wait: Duration::from_secs(600), ..Pace::default() };
    let start = |up: fn(usize) -> bool| {
        let session = session();
        let net = account(&session, 60);
        net.0.borrow_mut().faults = false;
        let computer = Arc::new(Computer { link: Mutex::new((net, 0)), up, states: Mutex::default() });
        (computer.clone(), Live::start(open(Connection::open_in_memory().unwrap(), &session), computer, pace.clone()))
    };

    // 20 pages, with a failure after each. Doubling all the time would take hours.
    let (computer, live) = start(|call| call % 2 == 1);
    let since = Instant::now();
    while !computer.states.lock().unwrap().contains(&State::UpToDate) {
        assert!(since.elapsed() < Duration::from_secs(20), "after {} calls", computer.link.lock().unwrap().1);
        std::thread::sleep(Duration::from_millis(5));
    }
    live.stop(Duration::ZERO);

    // One page, and then nothing any more.
    let (computer, live) = start(|call| call == 1);
    std::thread::sleep(Duration::from_secs(1));
    let calls = computer.link.lock().unwrap().1;
    assert!(calls < 10, "{calls} calls");
    live.stop(Duration::ZERO);
}
