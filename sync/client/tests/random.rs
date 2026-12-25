//! The real engine in random histories, like docs/sync-protocol/sync_rules.py: answers get lost, uploads arrive late, the server
//! loses records or is restored from an old backup, devices can't read a record of their own any more, restart, update, join with their own data
//! and replace the master key.
//! In the end all devices must agree, and no edit may be lost or undone.
//!
//! RUNS=100000 cargo test --release --test random

mod common;

use std::collections::{BTreeMap, HashMap, HashSet};

use common::{DAY, Dice, HOUR, Net, START, Server, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::record::days;
use tangent_sync::wire::{Blob, Bytes, Record};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Key, Progress, Session};

/// Six items. A phone knows only the first three, and the last one ends by itself after 90 days.
fn key(i: usize) -> Key {
    let kind = if i < 3 { "password" } else if i < 5 { "x-desktop" } else { "tabs" };
    Key::new(kind, "p", &i.to_string())
}

fn choice(phone: bool) -> Choice {
    let kinds: &[&str] = if phone { &["password"] } else { &["password", "x-desktop", "tabs"] };
    Choice { kinds: kinds.iter().map(|k| k.to_string()).collect(), ..Default::default() }
}

struct Mac {
    number: usize,
    engine: Option<Engine>,
    skew: i64,
    phone: bool,
    format: u32,
}

impl Mac {
    /// Observe each row independently. Asking the engine for a list would hide all
    /// the readable rows and schedule a full read if even one row is damaged.
    fn observe(&self, kind: &str) -> Vec<(i64, Option<Contents>)> {
        let engine = self.engine.as_ref().unwrap();
        let session = engine.session();
        let sql = "SELECT time, id, sealed FROM items WHERE kind = ? AND profile = 'p' ORDER BY time, id";
        let mut query = engine.db().prepare_cached(sql).unwrap();
        let mut rows = query.query([kind]).unwrap();
        let mut items = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            let record = Record { id: Bytes(row.get(1).unwrap()), days: days(kind), sealed: Blob(row.get(2).unwrap()) };
            items.push((row.get(0).unwrap(), Contents::open(&record, &session.account.0, &session.master).ok()));
        }
        items
    }

    fn engine(&mut self) -> &mut Engine {
        self.engine.as_mut().unwrap()
    }

    fn restart(&mut self, session: Session) {
        let db = self.engine.take().map_or_else(|| Connection::open_in_memory().unwrap(), Engine::close);
        let mut engine = Engine::open(db, session, choice(self.phone)).unwrap();
        engine.format = self.format;
        self.engine = Some(engine);
    }
}

#[derive(Default)]
struct Story {
    /// Who wrote which version of an item, and which version it replaced.
    edits: Vec<(usize, Key, (i64, Value), Option<(i64, Value)>)>,
    joined: Vec<(usize, Value)>,
    /// Once compared with the account, a joined value is an ordinary edit that can lose to a later one.
    adopted: HashSet<String>,
}

impl Story {
    fn adopt(&mut self, mac: &Mac) {
        // The row time marks pending joins (0) and copies (-1). The sealed value already has its edit time.
        for (time, item) in mac.observe("password") {
            if time > 0 && let Some(value) = item.and_then(|c| c.value) {
                self.adopted.insert(plain(&value).to_string());
            }
        }
    }
}

/// A copied password also gets another user name.
fn plain(value: &Value) -> Value {
    let mut value = value.clone();
    if let Value::Object(fields) = &mut value {
        fields.remove("user");
    }
    value
}

fn version(c: &Contents) -> (i64, Value) {
    (c.time, c.value.clone().unwrap_or_default())
}

fn history(seed: u64) -> Result<(), String> {
    let mut race = Dice(seed ^ 0x2192_0841);
    let base = [0, START, START + 2][race.roll(3)];
    recorded(Some(base).filter(|_| race.chance(80.0)), START - 1 + race.roll(6) as i64, race.chance(50.0), race.chance(50.0));
    let mut dice = Dice(seed.wrapping_mul(0x1234_5678_9abc_def1));
    let account = Bytes(random());
    let mut master = Session { account, device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, seed);
    let mut story = Story::default();
    let mut macs: Vec<Mac> = (0..3)
        .map(|number| {
            let skew = [-3 * DAY, 0, 2 * DAY][dice.roll(3)];
            let mut mac = Mac { number, engine: None, skew, phone: number == 2, format: 1 };
            mac.restart(master.clone());
            mac
        })
        .collect();
    let (mut value, mut backup, mut damaged, mut unreadable) = (0, None, false, false);

    for _ in 0..30 + dice.roll(130) {
        let hours = dice.roll(30) as i64;
        net.0.borrow_mut().now += hours * HOUR;
        let i = dice.roll(macs.len());
        let count = macs.len();
        let mac = &mut macs[i];
        if mac.engine().session().master.number < master.master.number {
            mac.restart(master.clone()); // the server signed it out when the master key was replaced
        }
        let now = net.0.borrow().now + mac.skew;
        let roll = dice.roll(1000);
        if std::env::var("SEED").is_ok() {
            show(mac, &net, roll);
        }
        match roll {
            0..350 => {
                value += 1;
                let key = key(dice.roll(if mac.phone { 3 } else { 6 }));
                let (number, engine) = (mac.number, mac.engine());
                let old = match engine.get(&key) {
                    Ok(old) => old.map(|c| version(&c)),
                    Err(why) => {
                        assert_eq!((why, engine.edit(key, json!(value), now)), (Error::Unreadable, Err(Error::Unreadable)));
                        continue;
                    }
                };
                if dice.chance(30.0) { engine.delete(key.clone(), now) } else { engine.edit(key.clone(), json!(value), now) }.unwrap();
                let new = version(&engine.get(&key).unwrap().unwrap());
                story.edits.push((number, key, new, old));
            }
            350..860 => {
                step(mac, &net, &master)?;
                story.adopt(mac);
            }
            860..885 => {
                mac.restart(mac.engine.as_ref().unwrap().session().clone());
                lacks_nothing(mac, &net)?;
            }
            885..910 => backup = Some(net.0.borrow().store.clone()),
            910..916 => {
                if let Some(old) = &backup {
                    let mut server = net.0.borrow_mut();
                    server.store = Store { id: Bytes(random()), since: server.now, ..Store::clone(old) };
                }
            }
            916..930 => net.0.borrow_mut().merge(),
            930..940 => {
                let clock = || net.0.borrow().now + mac.skew;
                let before = lasting(&net.0.borrow().store, mac.engine.as_ref().unwrap().session());
                if let Ok(next) = mac.engine.as_mut().unwrap().replace_master_key(&net, &clock, |_| json!({})) {
                    master = next;
                    let after = lasting(&net.0.borrow().store, &master);
                    // It sends its own changes first, so some can be later ones.
                    if before.iter().any(|(key, version)| after.get(key).is_none_or(|a| a.0 < version.0 || a.0 == version.0 && a != version)) {
                        return Err("a new master key left something behind".into());
                    }
                } else if net.0.borrow().store.key > master.master.number {
                    // It switched, but the answer got lost. The password opens the new key, which this test doesn't have.
                    return Ok(());
                }
                story.adopt(mac);
            }
            940..945 if !unreadable => unreadable = spoil(&net.0.borrow(), &mut dice, &mut macs, &master),
            945..955 => damaged |= damage(&mut net.0.borrow_mut(), &mut dice, &mut macs, &master),
            955..965 if count < 5 => {
                let mut mac = Mac { number: 10 + count, engine: None, skew: [-3 * DAY, 0][dice.roll(2)], phone: false, format: 1 };
                mac.restart(master.clone());
                let now = net.0.borrow().now + mac.skew;
                let skew = mac.skew;
                let clock = || net.0.borrow().now + skew;
                let ready = |m: &mut Mac| matches!(common::step(m.engine(), &net, &clock), Ok(Progress::Idle));
                if (0..20).any(|_| ready(&mut mac)) {
                    // A copy takes its name from the password and note (5.5).
                    let own = [value + 1, value + 2].map(|v| json!({"password": v.to_string()}));
                    value += 2;
                    let entries = own.iter().enumerate().map(|(i, v)| (key(i), v.clone(), 0)).collect();
                    mac.engine().join(entries, now).unwrap();
                    story.joined.extend(own.map(|v| (mac.number, v)));
                }
                macs.push(mac);
            }
            965..975 => {
                mac.format = 2;
                mac.restart(mac.engine.as_ref().unwrap().session().clone());
                mac.engine().updated().unwrap();
            }
            975..980 if mac.phone => {
                mac.phone = false;
                mac.restart(mac.engine.as_ref().unwrap().session().clone());
            }
            980..990 => net.0.borrow_mut().now += [10, 100, 500][dice.roll(3)] * DAY,
            _ => {}
        }
    }

    net.0.borrow_mut().faults = false;
    for mac in macs.iter_mut().filter(|m| m.engine.as_ref().unwrap().session().master.number < master.master.number) {
        mac.restart(master.clone());
    }
    let late = std::mem::take(&mut net.0.borrow_mut().late);
    for body in late {
        net.0.borrow_mut().upload(&body);
    }
    settle(&mut macs, &net, &master, &mut story)?;
    for mac in &mut macs {
        story.adopt(mac);
        lacks_nothing(mac, &net)?;
        mac.format = 2;
        mac.engine().format = 2;
        mac.engine().updated().unwrap();
        // What the server lost is only found by the monthly full read. An update doesn't look for it.
        if damaged {
            mac.engine().read_everything().unwrap();
        }
    }
    settle(&mut macs, &net, &master, &mut story)?;
    if damaged {
        settle(&mut macs, &net, &master, &mut story)?;
    }
    check(&mut macs, &net.0.borrow(), &story)
}

/// If this device were updated now and read nothing again, it must end up with the same as one that does. Tries both on copies of everything.
/// Only if it can't read the last version of a record, because that's junk or in a newer format, it can have a version from the server that beats
/// what the other has. A full read sees no version but the last, and leaves what the device had.
fn lacks_nothing(mac: &Mac, net: &Net) -> Result<(), String> {
    let (engine, server) = (mac.engine.as_ref().unwrap(), net.0.borrow());
    let now = server.now + mac.skew;
    if engine.session().master.number != server.store.key {
        return Ok(());
    }
    let copy = || {
        let mut db = Connection::open_in_memory().unwrap();
        assert_eq!(rusqlite::backup::Backup::new(engine.db(), &mut db).unwrap().step(-1), Ok(rusqlite::backup::StepResult::Done));
        let mut copy = Mac { number: mac.number, engine: None, skew: mac.skew, phone: mac.phone, format: mac.format };
        copy.engine = Some(Engine::open(db, engine.session().clone(), choice(mac.phone)).unwrap());
        copy.engine().format = mac.format;
        copy.engine().updated().unwrap();
        copy
    };
    let after = |mut copy: Mac| {
        let net = Net::new(1, 1);
        {
            let mut there = net.0.borrow_mut();
            (there.now, there.store, there.faults) = (server.now, server.store.clone(), false);
        }
        if !(0..100).any(|_| matches!(common::step(copy.engine(), &net, &|| now).unwrap(), Progress::Idle)) {
            return Err("an updated device never settles".to_string());
        }
        Ok(["password", "x-desktop", "tabs"].map(|kind| {
            copy.observe(kind).into_iter().map(|(_, c)| c.map(|c| ((c.key.kind.clone(), c.key.name.clone()), (c.time, c.value, c.deleted)))).collect::<Option<BTreeMap<_, _>>>().unwrap()
        }))
    };
    let (updated, mut reads) = (copy(), copy());
    if updated.engine.as_ref().unwrap().must_read_everything(now).unwrap() {
        return Ok(());
    }
    COMPARED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    reads.engine().read_everything().unwrap();
    let (without, with) = (after(updated)?, after(reads)?);
    let session = engine.session();
    let last: HashMap<Bytes<16>, &Record> = server.store.log.iter().flat_map(|u| &u.2).map(|r| (r.id, r)).collect();
    let read = |r: &Record| Contents::open(r, &session.account.0, &session.master).ok().filter(|c| c.format <= mac.format);
    let id = |(kind, name): &(String, String)| Key::new(kind, "p", name).id(&session.master);
    let can_read = |key| last.get(&id(key)).is_none_or(|r| read(r).is_some());
    let uploaded = |key, t: &(i64, _, bool)| {
        let mut all = server.store.log.iter().flat_map(|u| &u.2).filter(|r| r.id == id(key));
        all.any(|r| read(r).is_some_and(|c| (c.time, c.value, c.deleted) == *t))
    };
    let mut keys = without.iter().chain(&with).flat_map(BTreeMap::keys);
    let same = keys.all(|key| {
        let [skipped, full] = [&without, &with].map(|all| all.iter().find_map(|kind| kind.get(key)));
        skipped == full || !can_read(key) && skipped.is_some_and(|s| uploaded(key, s) && full.is_none_or(|f| s.0 >= f.0))
    });
    if same { Ok(()) } else { Err(format!("an update left out a full read that it needed: {without:?} instead of {with:?}")) }
}

/// How often that was compared, so that the test can't pass by never getting there.
static COMPARED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// With SEED set, prints what each device holds before every event.
fn show(mac: &mut Mac, net: &Net, roll: usize) {
    let (number, server) = (mac.number, net.0.borrow());
    let hours = |t: i64| if t <= 0 { "own".into() } else { ((t - START) / HOUR).to_string() };
    let items: Vec<String> = (["password", "x-desktop", "tabs"].iter().flat_map(|k| mac.observe(k)))
        .map(|(time, item)| match item {
            Some(c) => format!("{}={}@{}", c.key.name, c.value.unwrap_or_default(), hours(time)),
            None => "unreadable".into(),
        })
        .collect();
    let waiting = mac.engine().waiting().unwrap();
    println!("{}h roll {roll} mac {number}: {waiting} waiting, store {}.{}: {}", hours(server.now), server.store.key, server.store.last, items.join("  "));
}

fn step(mac: &mut Mac, net: &Net, master: &Session) -> Result<(), String> {
    let skew = mac.skew;
    let clock = || net.0.borrow().now + skew;
    let tried = net.0.borrow().tried.len();
    let result = common::step(mac.engine(), net, &clock);
    let server = net.0.borrow();
    for (_, last, records) in server.tried[tried..].iter().filter(|(store, ..)| *store == server.store.id) {
        // What it knew then, because something that another device sent before can also arrive just now.
        let known = newest(&server.store, *last, master);
        let is_newer = |c: &Contents| c.format > mac.format && !c.ended(server.now + 4 * DAY); // then nobody gets it any more
        if records.iter().any(|r| known.get(&r.id).is_some_and(is_newer)) {
            return Err("an older app overwrote a newer record".into());
        }
    }
    drop(server);
    match result {
        Ok(_) | Err(Error::Later(_)) => Ok(()),
        Err(Error::SignedOut) => {
            mac.restart(master.clone());
            Ok(())
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

fn settle(macs: &mut [Mac], net: &Net, master: &Session, story: &mut Story) -> Result<(), String> {
    for _ in 0..80 {
        let mut quiet = true;
        let last = net.0.borrow().store.last;
        for mac in macs.iter_mut() {
            for _ in 0..30 {
                let skew = mac.skew;
                let clock = || net.0.borrow().now + skew;
                if std::env::var("SEED").is_ok() {
                    show(mac, net, 0);
                }
                let result = common::step(mac.engine(), net, &clock);
                // Also after the last step, which can be the upload of a joined value that another device replaces next.
                story.adopt(mac);
                match result {
                    Ok(Progress::Idle) => break,
                    Ok(_) => quiet = false,
                    Err(Error::SignedOut) => mac.restart(master.clone()),
                    Err(e) => return Err(format!("{e:?}")),
                }
            }
        }
        if quiet && net.0.borrow().store.last == last {
            return Ok(());
        }
    }
    Err("never settles".into())
}

/// The server loses a record, or someone with a stolen credential overwrites it. Never the last copy there is.
fn damage(server: &mut Server, dice: &mut Dice, macs: &mut [Mac], master: &Session) -> bool {
    if server.store.key != master.master.number {
        return false;
    }
    let i = dice.roll(5);
    let id = key(i).id(&master.master);
    let newest = (server.store.log.iter().flat_map(|u| &u.2).filter(|r| r.id == id).next_back())
        .and_then(|r| Contents::open(r, &master.account.0, &master.master).ok());
    let Some(newest) = newest else { return false };
    let safe = macs.iter_mut().any(|m| m.engine().get(&key(i)).is_ok_and(|c| c.is_some_and(|c| c.time >= newest.time && c.time != 0)));
    if !safe {
        return false;
    }
    if dice.chance(50.0) {
        for (_, _, records) in &mut server.store.log {
            records.retain(|r| r.id != id);
        }
    } else {
        server.store.last += 1;
        let junk = Record { id, days: 0, sealed: Blob(vec![7; 60]) };
        server.store.log.push((server.store.last, server.now, vec![junk]));
    }
    true
}

/// A device can't read one of its own records any more. Only once, and only what the account and another device have too.
fn spoil(server: &Server, dice: &mut Dice, macs: &mut [Mac], master: &Session) -> bool {
    let (i, key) = (dice.roll(macs.len()), key(dice.roll(5)));
    let id = key.id(&master.master);
    let newest = server.store.log.iter().flat_map(|u| &u.2).filter(|r| r.id == id).next_back().and_then(|r| Contents::open(r, &master.account.0, &master.master).ok());
    let has = |mac: &Mac| mac.engine.as_ref().unwrap().get(&key).unwrap().is_some_and(|c| Some(c.time) == newest.as_ref().map(|n| n.time));
    if !has(&macs[i]) || !macs.iter().enumerate().any(|(n, mac)| n != i && has(mac)) {
        return false;
    }
    macs[i].engine().db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [id.0]).unwrap() == 1
}

/// What a device can't read itself must not replace the account's copy, and doesn't look deleted. Then it has that copy again.
#[test]
fn an_unreadable_record_is_neither_sent_nor_deleted() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let clock = || net.0.borrow().now;
    let mut e = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice(false)).unwrap();
    e.sync(&net, &clock).unwrap();
    let keys = [0, 1, 2].map(key);
    keys.iter().for_each(|k| e.edit(k.clone(), json!("sent"), clock()).unwrap());
    e.sync(&net, &clock).unwrap();
    let spoil = |e: &Engine, k: &Key| assert_eq!(e.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [k.id(&session.master).0]), Ok(1));
    net.0.borrow_mut().now += HOUR;
    e.edit(keys[0].clone(), json!("not sent"), clock()).unwrap();
    e.edit(keys[1].clone(), json!("not sent, but readable"), clock()).unwrap();
    e.edit(Key::new("password", "p", "new"), json!("never sent"), clock()).unwrap();
    for k in [&keys[0], &keys[2], &Key::new("password", "p", "new")] {
        spoil(&e, k);
        assert_eq!(e.get(k), Err(Error::Unreadable));
        assert_eq!(e.delete(k.clone(), clock()), Err(Error::Unreadable));
    }
    assert_eq!(e.list("password", "p"), Err(Error::Unreadable), "a list without it would look as if it had been deleted");
    assert_eq!(e.step(&net, &clock), Ok(Progress::More));
    assert_eq!(e.get(&Key::new("password", "p", "new")), Ok(None));
    assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
    let now: Vec<(String, Value)> = e.list("password", "p").unwrap().into_iter().map(|c| (c.key.name, c.value.unwrap())).collect();
    let wanted = [("0", "sent"), ("2", "sent"), ("1", "not sent, but readable")].map(|(k, v)| (k.to_string(), json!(v)));
    assert_eq!(now.iter().collect::<HashSet<_>>().len(), 3);
    assert!(wanted.iter().all(|w| now.contains(w)), "{now:?}");
    let arrived: HashSet<String> = e.arrived(&["password"], "p").unwrap().into_iter().map(|c| c.key.name).collect();
    assert_eq!(arrived, HashSet::from(["0".into(), "2".into()]), "the browser gets the account's copy");
    // This time the upload is the first to discover the damage. No browser read has requested a full read yet.
    e.edit(keys[0].clone(), json!("damaged in the queue"), clock()).unwrap();
    spoil(&e, &keys[0]);
    assert!(!e.must_read_everything(clock()).unwrap());
    let before = net.0.borrow().sent.len();
    assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
    assert_eq!(net.0.borrow().sent.len(), before);
    assert_eq!(e.get(&keys[0]).unwrap().unwrap().value, Some(json!("sent")));
    let server = net.0.borrow();
    for record in server.store.log.iter().flat_map(|u| &u.2) {
        assert!(Contents::open(record, &session.account.0, &session.master).is_ok(), "something unreadable was sent");
    }
}

/// Also when the master key was replaced meanwhile, so that everything here has to be sealed again.
#[test]
fn an_unreadable_record_does_not_stop_a_new_master_key() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice(false)).unwrap());
    engines.iter_mut().for_each(|e| drop(e.sync(&net, &clock).unwrap()));
    let [mut a, mut b] = engines;
    for i in 0..3 {
        a.edit(key(i), json!(i), clock()).unwrap();
    }
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    for e in [&a, &b] {
        assert_eq!(e.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [key(1).id(&session.master).0]), Ok(1));
    }
    let next = a.replace_master_key(&net, &clock, |_| json!({})).unwrap();
    let mut b = Engine::open(b.close(), next, choice(false)).unwrap();
    for e in [&mut a, &mut b] {
        // Check the full read itself. If the damaged row remains, sync can keep requesting another full read.
        assert_eq!(e.step(&net, &clock), Ok(Progress::More));
        assert_eq!(e.list("password", "p").unwrap().len(), 3);
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        assert_eq!(e.list("password", "p").unwrap().len(), 3);
    }
}

/// What an app remembers as [`Engine::digest`] must still match after a new master key, or it would take everything here for changed.
#[test]
fn digests_outlast_the_master_key() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice(false)).unwrap());
    engines.iter_mut().for_each(|e| drop(e.sync(&net, &clock).unwrap()));
    let of = |e: &Engine| [&["ab", "c"][..], &["a", "bc"], &["abc"], &["abc", ""]].map(|parts| e.digest(parts));
    let [was, other] = [&engines[0], &engines[1]].map(of);
    assert_eq!(was.iter().chain(&other).collect::<HashSet<_>>().len(), 8, "other texts or another device, another digest");

    let [mut a, b] = engines;
    // Twice, so that the second time starts from what the first one left.
    a.replace_master_key(&net, &clock, |_| json!({})).unwrap();
    assert_eq!(a.sync(&net, &clock), Ok(Progress::Idle));
    let next = a.replace_master_key(&net, &clock, |_| json!({})).unwrap();
    assert_eq!(of(&a), was, "the device that replaces it goes on");
    let mut a = Engine::open(a.close(), next.clone(), choice(false)).unwrap();
    assert_eq!(of(&a), was, "started again");
    let b = Engine::open(b.close(), next.clone(), choice(false)).unwrap();
    assert_eq!(of(&b), other, "a device that missed the one in between");

    // Damaged: a new one, which stays.
    assert_eq!(a.db().execute("UPDATE state SET value = zeroblob(60) WHERE name = 'local key'", []), Ok(1));
    a = Engine::open(a.close(), next.clone(), choice(false)).unwrap();
    let new = of(&a);
    assert!(new != was && new != other);
    a = Engine::open(a.close(), next, choice(false)).unwrap();
    assert_eq!(of(&a), new);
}

/// What a store holds that doesn't end by itself.
fn lasting(store: &Store, session: &Session) -> BTreeMap<Key, (i64, u32)> {
    newest(store, u64::MAX, session).into_values().filter(|c| c.key.kind != "tabs").map(|c| (c.key, (c.time, c.format))).collect()
}

/// The latest version of everything up to an upload, if it opens.
fn newest(store: &Store, last: u64, session: &Session) -> HashMap<Bytes<16>, Contents> {
    let newest: HashMap<_, _> = store.log.iter().filter(|u| u.0 <= last).flat_map(|u| &u.2).map(|r| (r.id, r)).collect();
    newest.into_iter().filter_map(|(id, r)| Some((id, Contents::open(r, &session.account.0, &session.master).ok()?))).collect()
}

fn check(macs: &mut [Mac], server: &Server, story: &Story) -> Result<(), String> {
    let soon = server.now + DAY;
    let ended = |c: &Contents| c.ended(soon);
    let mut views = Vec::new();
    for mac in macs.iter_mut() {
        let engine = mac.engine();
        let mut view = BTreeMap::new();
        for kind in ["password", "x-desktop", "tabs"] {
            for c in engine.list(kind, "p").unwrap() {
                if !ended(&c) {
                    view.insert(c.key.clone(), version(&c));
                }
            }
        }
        if engine.waiting().unwrap() != 0 || engine.needs_update().unwrap() {
            return Err("something is still waiting".into());
        }
        views.push((mac.phone, view));
    }
    let (_, full) = views.iter().find(|(phone, _)| !phone).unwrap().clone();
    for (phone, view) in &views {
        let expected: BTreeMap<_, _> = full.iter().filter(|(k, _)| !phone || k.kind == "password").map(|(k, v)| (k.clone(), v.clone())).collect();
        if *view != expected {
            return Err(format!("devices differ:\n  {view:?}\n  {expected:?}"));
        }
    }
    let replaced: HashSet<String> = story.edits.iter().filter_map(|(_, k, _, old)| Some(format!("{k:?}{:?}", old.as_ref()?))).collect();
    for key in (0..6).map(key) {
        let versions: Vec<&(i64, Value)> = story.edits.iter().filter(|e| e.1 == key).map(|e| &e.2).collect();
        let Some(latest) = versions.iter().map(|v| v.0).max() else { continue };
        let found = full.get(&key);
        if key.kind == "tabs" && latest + 90 * DAY <= soon {
            continue;
        }
        if let Some(found) = found {
            if replaced.contains(&format!("{key:?}{found:?}")) {
                return Err(format!("an edit was undone: {key:?} {found:?}"));
            }
            let was_joined = story.joined.iter().any(|(_, v)| *v == plain(&found.1));
            if !versions.contains(&found) && !was_joined || found.0 < latest {
                return Err(format!("an edit was lost: {key:?} {found:?}, latest {latest}"));
            }
        } else if !versions.iter().any(|v| v.0 == latest && v.1.is_null()) {
            return Err(format!("an edit was lost: {key:?} is gone, latest {latest}"));
        }
    }
    for (_, value) in &story.joined {
        let replaced = story.edits.iter().any(|(_, _, _, old)| old.as_ref().is_some_and(|o| o.1 == *value));
        if !replaced && !story.adopted.contains(&value.to_string()) && !full.values().any(|v| plain(&v.1) == *value) {
            return Err(format!("a joining device's own data was lost: {value}"));
        }
    }
    Ok(())
}

/// A later edit replaces the joined password before a full read repairs the other login.
#[test]
fn a_joined_password_can_be_replaced_while_another_is_unreadable() {
    history(163_297_977).unwrap();
}

/// A joined password is sent, and only then replaced by a later deletion on another device.
#[test]
fn a_joined_password_can_be_deleted_after_it_was_sent() {
    history(725).unwrap();
}

#[test]
fn observing_a_join_neither_counts_pending_values_nor_requests_repair() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut mac = Mac { number: 0, engine: None, skew: 0, phone: false, format: 1 };
    mac.restart(session.clone());
    mac.engine().edit(key(2), json!("other"), START).unwrap();
    mac.engine().sync(&net, &|| START).unwrap();
    let mine = json!({"password":"6"});
    mac.engine().join(vec![(key(0), mine.clone(), 0)], START).unwrap();
    let mut story = Story::default();
    story.adopt(&mac);
    assert!(!story.adopted.contains(&mine.to_string()));

    let spoil = "UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?";
    assert_eq!(mac.engine().db().execute(spoil, [key(2).id(&session.master).0]), Ok(1));
    show(&mut mac, &net, 0);
    assert!(!mac.engine().must_read_everything(START).unwrap());
    assert_eq!(mac.engine().step(&net, &|| START), Ok(Progress::Idle));
    let account = newest(&net.0.borrow().store, u64::MAX, &session);
    assert_eq!(account[&key(0).id(&session.master)].value.as_ref(), Some(&mine));
    assert_eq!(account[&key(2).id(&session.master)].value, Some(json!("other")));
    story.adopt(&mac);
    assert!(story.adopted.contains(&mine.to_string()));
    assert!(!mac.engine().must_read_everything(START).unwrap());
    assert_eq!(mac.engine().get(&key(2)), Err(Error::Unreadable));
    assert!(mac.engine().must_read_everything(START).unwrap());
}

#[test]
fn random_histories() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(one) = number("SEED") {
        return history(one).unwrap();
    }
    let runs = number("RUNS").unwrap_or(300);
    let (mut failed, mut shown) = (0, 0);
    let first = number("START_SEED").unwrap_or(0);
    for seed in first..first + runs {
        if let Err(why) = history(seed) {
            failed += 1;
            if shown < 6 {
                shown += 1;
                println!("{seed}: {why}");
            }
        }
    }
    assert_eq!(failed, 0, "of {runs} histories");
    let compared = COMPARED.load(std::sync::atomic::Ordering::Relaxed);
    assert!(compared as u64 >= runs, "only {compared} updates in {runs} histories read nothing again");
}

#[test]
fn a_local_edit_still_delivers_the_field_that_arrived_before_it() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let [mut a, mut b] = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice(false)).unwrap());
    a.edit(key(0), json!({"password":"theirs"}), START).unwrap();
    a.sync(&net, &|| START).unwrap();
    b.sync(&net, &|| START).unwrap();
    let given = b.arrived(&["password"], "p").unwrap();
    assert_eq!(given[0].value, Some(json!({"password":"theirs"})));
    b.recorded(key(0), Some(json!({"note":"mine"})), Some(0), START + 1, START + 1).unwrap();
    b.applied(&given).unwrap();
    let next = b.arrived(&["password"], "p").unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].value, Some(json!({"password":"theirs","note":"mine"})));
    b.applied(&next).unwrap();
    assert!(!b.has_arrived().unwrap());
}

#[test]
fn confirming_an_edit_does_not_hide_the_account_winner_of_a_tie() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice(false)).unwrap());
    let [a, b] = &mut engines;
    a.edit(key(0), json!("theirs"), START).unwrap();
    a.sync(&net, &|| START).unwrap();
    b.put_back(vec![(key(0), Some(json!("mine")))], START).unwrap();
    let given = b.arrived(&["password"], "p").unwrap();
    assert_eq!(given[0].value, Some(json!("mine")));
    b.sync(&net, &|| START).unwrap();
    b.applied(&given).unwrap();
    let next = b.arrived(&["password"], "p").unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].time, given[0].time);
    assert_eq!(next[0].value, Some(json!("theirs")));
    b.applied(&next).unwrap();
    assert!(!b.has_arrived().unwrap());
}

/// The recorder can name the version before the one already here. The account wins ties, even against a deletion. If nobody knows that version any
/// more, an edit never replaces another one.
fn recorded(base: Option<i64>, edited: i64, delete: bool, gone: bool) {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice(false)).unwrap();
    let latest = START + 2;
    let theirs = (!gone).then(|| json!({"n":2,"other":"kept"}));
    let mine = (!delete).then(|| json!({"n":3}));
    engine.edit(key(0), json!({"n":1}), START).unwrap();
    if gone {
        engine.delete(key(0), latest).unwrap();
    } else {
        engine.edit(key(0), theirs.clone().unwrap(), latest).unwrap();
    }
    let time = engine.recorded(key(0), mine.clone(), base, edited, START + 10).unwrap();
    let stored = engine.get(&key(0)).unwrap().unwrap();
    assert_eq!(time, edited.max(base.unwrap_or(0) + 1));
    let merged = if gone || delete { mine } else { Some(json!({"n":3,"other":"kept"})) };
    if base == Some(latest) || edited > latest && (base.is_some() || gone || delete) {
        assert_eq!((stored.time, stored.value), (time, merged));
        assert!(engine.lost_edits().unwrap().is_empty());
    } else {
        assert_eq!((stored.time, stored.value), (latest, theirs));
        assert_eq!(engine.arrived(&["password"], "p").unwrap().len(), 1);
        let lost = engine.lost_edits().unwrap();
        assert_eq!(lost.len(), usize::from(!delete));
        if !delete {
            assert_eq!((lost[0].time, &lost[0].value), (time, &merged));
        }
    }
}

#[test]
fn the_edit_names_the_version_it_replaces() {
    for base in [None, Some(0), Some(START), Some(START + 2)] {
        for edited in [START - 1, START + 2, START + 3] {
            for (delete, gone) in [(false, false), (false, true), (true, false), (true, true)] {
                recorded(base, edited, delete, gone);
            }
        }
    }
}

#[test]
fn a_repeated_value_keeps_the_lost_edit_and_the_delivery() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice(false)).unwrap();
    engine.edit(key(0), json!("current"), START + 2).unwrap();
    engine.recorded(key(0), Some(json!("older")), Some(0), START + 1, START + 3).unwrap();
    let given = engine.arrived(&["password"], "p").unwrap();
    engine.applied(&given).unwrap();
    engine.recorded(key(0), Some(json!("current")), Some(0), START + 2, START + 4).unwrap();
    assert_eq!(engine.arrived(&["password"], "p").unwrap(), given);
    assert_eq!(engine.lost_edits().unwrap()[0].value, Some(json!("older")));
}
