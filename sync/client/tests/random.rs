//! The real engine in random histories, like docs/sync-protocol/sync_rules.py: answers get lost, uploads arrive late, the server
//! loses records or is restored from an old backup, devices restart, update, join with their own data and replace the master key.
//! In the end all devices must agree, and no edit may be lost or undone.
//!
//! RUNS=100000 cargo test --release --test random

mod common;

use std::collections::{BTreeMap, HashSet};

use common::{DAY, Dice, HOUR, Net, START, Server, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::wire::{Blob, Bytes, Record};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Key, Progress, Session};

/// Six items. A phone knows only the first three, and the last one ends by itself after 90 days.
fn key(i: usize) -> Key {
    let kind = if i < 3 { "password" } else if i < 5 { "x-desktop" } else { "tabs" };
    Key::new(kind, "p", &i.to_string())
}

fn choice(phone: bool) -> Choice {
    let kinds: &[&str] = if phone { &["password"] } else { &["password", "x-desktop", "tabs"] };
    Choice { kinds: kinds.iter().map(|k| k.to_string()).collect(), without_profiles: Default::default() }
}

struct Mac {
    number: usize,
    engine: Option<Engine>,
    skew: i64,
    phone: bool,
    format: u32,
}

impl Mac {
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
    /// Values from joining devices that became part of the account. A later edit may win against them afterwards.
    adopted: HashSet<String>,
}

impl Story {
    fn adopt(&mut self, mac: &mut Mac) {
        let items = mac.engine().list("password", "p").unwrap();
        self.adopted.extend(items.iter().filter(|c| c.time != 0).map(|c| plain(c.value.as_ref().unwrap()).to_string()));
    }
}

/// A copied password also gets another user name.
fn plain(value: &Value) -> Value {
    value.get("n").map_or(value.clone(), |n| json!({"n": n}))
}

fn version(c: &Contents) -> (i64, Value) {
    (c.time, c.value.clone().unwrap_or_default())
}

fn history(seed: u64) -> Result<(), String> {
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
    let (mut value, mut backup, mut damaged) = (0, None, false);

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
                let old = engine.get(&key).unwrap().map(|c| version(&c));
                if dice.chance(30.0) { engine.delete(key.clone(), now) } else { engine.edit(key.clone(), json!(value), now) }.unwrap();
                let new = version(&engine.get(&key).unwrap().unwrap());
                story.edits.push((number, key, new, old));
            }
            350..860 => {
                step(mac, &net, &master)?;
                story.adopt(mac);
            }
            860..885 => mac.restart(mac.engine.as_ref().unwrap().session().clone()),
            885..910 => backup = Some(net.0.borrow().store.clone()),
            910..916 => {
                if let Some(old) = &backup {
                    let mut server = net.0.borrow_mut();
                    server.store = Store { id: Bytes(random()), since: server.now, ..Store::clone(old) };
                }
            }
            916..930 => net.0.borrow_mut().merge(),
            930..945 => {
                let clock = || net.0.borrow().now + mac.skew;
                let before = lasting(&net.0.borrow().store, mac.engine.as_ref().unwrap().session());
                if let Ok(next) = mac.engine.as_mut().unwrap().replace_master_key(&net, &clock, |_| json!({})) {
                    master = next;
                    if !before.is_subset(&lasting(&net.0.borrow().store, &master)) {
                        return Err("a new master key left something behind".into());
                    }
                } else if net.0.borrow().store.key > master.master.number {
                    // It switched, but the answer got lost. The password opens the new key, which this test doesn't have.
                    return Ok(());
                }
                story.adopt(mac);
            }
            945..955 => damaged |= damage(&mut net.0.borrow_mut(), &mut dice, &mut macs, &master),
            955..965 if count < 5 => {
                let mut mac = Mac { number: 10 + count, engine: None, skew: [-3 * DAY, 0][dice.roll(2)], phone: false, format: 1 };
                mac.restart(master.clone());
                let now = net.0.borrow().now + mac.skew;
                let skew = mac.skew;
                let clock = || net.0.borrow().now + skew;
                let ready = |m: &mut Mac| matches!(m.engine().step(&net, true, &clock), Ok(Progress::Idle));
                if (0..20).any(|_| ready(&mut mac)) {
                    let own = [value + 1, value + 2];
                    value += 2;
                    let own = own.iter().enumerate().map(|(i, v)| (key(i), json!({"n": v}), 0)).collect();
                    mac.engine().join(own, now).unwrap();
                    story.joined.extend([value - 1, value].map(|v| (mac.number, json!({"n": v}))));
                }
                macs.push(mac);
            }
            965..975 => {
                mac.format = 2;
                mac.engine().read_everything().unwrap();
                mac.restart(mac.engine.as_ref().unwrap().session().clone());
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
        mac.format = 2;
        mac.engine().format = 2;
        mac.engine().read_everything().unwrap();
    }
    settle(&mut macs, &net, &master, &mut story)?;
    if damaged {
        settle(&mut macs, &net, &master, &mut story)?;
    }
    check(&mut macs, &net.0.borrow(), &story)
}

/// With SEED set, prints what each device holds before every event.
fn show(mac: &mut Mac, net: &Net, roll: usize) {
    let (number, server) = (mac.number, net.0.borrow());
    let hours = |t: i64| if t == 0 { "own".into() } else { ((t - START) / HOUR).to_string() };
    let items: Vec<String> = (["password", "x-desktop", "tabs"].iter().flat_map(|k| mac.engine().list_with_deletions(k, "p").unwrap()))
        .map(|c| format!("{}={}@{}", c.key.name, c.value.clone().unwrap_or_default(), hours(c.time)))
        .collect();
    let waiting = mac.engine().waiting().unwrap();
    println!("{}h roll {roll} mac {number}: {waiting} waiting, store {}.{}: {}", hours(server.now), server.store.key, server.store.last, items.join("  "));
}

fn step(mac: &mut Mac, net: &Net, master: &Session) -> Result<(), String> {
    let skew = mac.skew;
    let clock = || net.0.borrow().now + skew;
    match mac.engine().step(net, true, &clock) {
        Ok(_) | Err(Error::Later(_)) => Ok(()),
        Err(Error::SignedOut) => {
            mac.restart(master.clone());
            Ok(())
        }
        Err(Error::Broken("update the app first")) => Ok(()),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn settle(macs: &mut [Mac], net: &Net, master: &Session, story: &mut Story) -> Result<(), String> {
    for _ in 0..80 {
        let mut quiet = true;
        for mac in macs.iter_mut() {
            for _ in 0..30 {
                let skew = mac.skew;
                let clock = || net.0.borrow().now + skew;
                if std::env::var("SEED").is_ok() {
                    show(mac, net, 0);
                }
                match mac.engine().step(net, true, &clock) {
                    Ok(Progress::Idle) => break,
                    Ok(_) => quiet = false,
                    Err(Error::SignedOut) => mac.restart(master.clone()),
                    Err(Error::Broken("update the app first")) => {
                        // Only a device with the newer format can put this backup under the current key.
                        mac.format = 2;
                        mac.engine().format = 2;
                        mac.engine().read_everything().unwrap();
                    }
                    Err(e) => return Err(format!("{e:?}")),
                }
                story.adopt(mac);
            }
        }
        if quiet {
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
    let safe = macs.iter_mut().any(|m| m.engine().get(&key(i)).unwrap().is_some_and(|c| c.time >= newest.time && c.time != 0));
    if !safe {
        return false;
    }
    if dice.chance(50.0) {
        for (_, _, records) in &mut server.store.log {
            records.retain(|r| r.id != id);
        }
    } else {
        server.store.last += 1;
        let junk = Record { id, days: 0, format: 1, sealed: Blob(vec![7; 60]) };
        server.store.log.push((server.store.last, server.now, vec![junk]));
    }
    true
}

/// What a store holds that doesn't end by itself.
fn lasting(store: &Store, session: &Session) -> std::collections::BTreeSet<Key> {
    let newest: std::collections::HashMap<_, _> = store.log.iter().flat_map(|u| &u.2).map(|r| (r.id, r)).collect();
    let open = |r: &Record| Contents::open(r, &session.account.0, &session.master).ok();
    newest.into_values().filter(|r| r.days == 0).filter_map(open).map(|c| c.key).collect()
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
    if server.overwritten {
        return Err("an older app overwrote a newer record".into());
    }
    for (_, value) in &story.joined {
        let replaced = story.edits.iter().any(|(_, _, _, old)| old.as_ref().is_some_and(|o| o.1 == *value));
        if !replaced && !story.adopted.contains(&value.to_string()) && !full.values().any(|v| plain(&v.1) == *value) {
            return Err(format!("a joining device's own data was lost: {value}"));
        }
    }
    Ok(())
}

#[test]
fn random_histories() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(one) = number("SEED") {
        return history(one).unwrap();
    }
    let runs = number("RUNS").unwrap_or(300);
    let (mut failed, mut shown) = (0, 0);
    for seed in 0..runs {
        if let Err(why) = history(seed) {
            failed += 1;
            if shown < 6 {
                shown += 1;
                println!("{seed}: {why}");
            }
        }
    }
    assert_eq!(failed, 0, "of {runs} histories");
}
