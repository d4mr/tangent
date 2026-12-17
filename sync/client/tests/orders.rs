//! Deleted profiles and spaces (5.3), in every order of steps on two devices instead of random ones.
//!     STEPS=5 cargo test --release --test orders

mod common;

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::Net;
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Contents, Device, Engine, Key, Session, new_id};

/// What a person or device can do. The profiles are `p` and `q`, and the space `s` is in `p`.
const STEPS: [&str; 9] = ["delete p", "delete q", "delete s", "rename p", "rename s", "password in p", "link in s", "move s to q", "sync"];

fn key(kind: &str, name: &str) -> Key {
    Key::new(kind, "", name)
}

struct Mac {
    engine: Engine,
    deleted: Vec<Key>,
}

impl Mac {
    fn new(session: &Session) -> Mac {
        let choice = Choice { kinds: ["profile", "space", "item", "password"].map(String::from).into(), ..Default::default() };
        Mac { engine: Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice).unwrap(), deleted: Vec::new() }
    }

    fn has(&self, key: &Key) -> bool {
        self.engine.get(key).unwrap().is_some_and(|c| !c.deleted)
    }

    fn sync(&mut self, net: &Net) {
        common::sync(&mut self.engine, net, &|| net.0.borrow().now).unwrap();
        self.keep_a_profile(net.0.borrow().now);
    }

    /// What the browser does when the last one is deleted.
    fn keep_a_profile(&mut self, now: i64) {
        if self.engine.list("profile", "").unwrap().is_empty() {
            let new = new_id();
            self.engine.edit(key("profile", &new), json!({"title": "Personal"}), now).unwrap();
            for space in self.engine.list("space", "").unwrap() {
                self.engine.edit(space.key, json!({"profile": new}), now).unwrap();
            }
        }
    }

    /// `false`: it can't be done, because it isn't there any more.
    fn does(&mut self, step: &str, n: usize, net: &Net) -> bool {
        let now = net.0.borrow().now;
        if step == "sync" {
            self.sync(net);
            return true;
        }
        let words: Vec<&str> = step.split(' ').collect();
        let last = words[words.len() - 1];
        let last = key(if last == "s" { "space" } else { "profile" }, last);
        let space = key("space", "s");
        if !self.has(&last) || (words[0] == "move" && !self.has(&space)) {
            return false;
        }
        match words[0] {
            "password" => self.engine.edit(Key::new("password", "p", &n.to_string()), json!({"password": n}), now).unwrap(),
            "link" => self.engine.edit(key("item", &n.to_string()), json!({"type": "link", "parent": "space:s"}), now).unwrap(),
            "move" => self.engine.edit(space, json!({"profile": "q"}), now).unwrap(),
            "rename" => self.engine.edit(last, json!({"title": n.to_string()}), now).unwrap(),
            _ => {
                self.engine.delete(last.clone(), now).unwrap();
                self.deleted.push(last);
                self.keep_a_profile(now);
            }
        }
        true
    }

    fn view(&self) -> Vec<(Key, Option<Value>)> {
        let lists = [("profile", ""), ("space", ""), ("item", ""), ("password", "p")];
        lists.iter().flat_map(|(kind, profile)| self.engine.list(kind, profile).unwrap()).map(|c| (c.key, c.value)).collect()
    }
}

/// One order of steps, each by one of the devices. `None`: a step can't be done.
fn run(session: &Session, steps: &[(usize, usize)]) -> Option<Result<(), String>> {
    let net = Net::new(1, 0);
    net.0.borrow_mut().faults = false;
    let mut macs = [Mac::new(session), Mac::new(session)];
    let now = net.0.borrow().now;
    for (kind, name, value) in [("profile", "p", json!({"title": "P"})), ("profile", "q", json!({"title": "Q"})), ("space", "s", json!({"profile": "p"}))] {
        macs[0].engine.edit(key(kind, name), value, now).unwrap();
    }
    macs[0].engine.edit(Key::new("password", "p", "first"), json!({"password": 0}), now).unwrap();
    macs.iter_mut().for_each(|m| m.sync(&net));
    for (n, (mac, step)) in steps.iter().enumerate() {
        net.0.borrow_mut().now += 1000;
        if !macs[*mac].does(STEPS[*step], n, &net) {
            return None;
        }
    }
    // The second device may never come back, so the first one leaves everything in order by itself.
    (0..2).for_each(|_| macs[0].sync(&net));
    let account = check_account(&net, session);
    (0..6).for_each(|i| macs[i % 2].sync(&net));
    Some(account.and_then(|_| check_account(&net, session)).and_then(|_| check(&macs)))
}

fn check(macs: &[Mac]) -> Result<(), String> {
    if macs[0].view() != macs[1].view() {
        return Err(format!("they differ: {:?} and {:?}", macs[0].view(), macs[1].view()));
    }
    if macs.iter().any(|m| m.engine.waiting().unwrap() != 0) {
        return Err("something is still waiting".into());
    }
    if let Some(back) = macs.iter().flat_map(|m| &m.deleted).find(|d| macs[0].has(d)) {
        return Err(format!("{} {} was deleted and is back", back.kind, back.name));
    }
    Ok(())
}

/// What another device would see after each upload.
fn check_account(net: &Net, session: &Session) -> Result<(), String> {
    let mut account: HashMap<Bytes<16>, Contents> = HashMap::new();
    for (n, _, records) in &net.0.borrow().store.log {
        account.extend(records.iter().map(|r| (r.id, Contents::open(r, &session.account.0, &session.master).unwrap())));
        if !account.values().any(|c| c.key.kind == "profile" && !c.deleted) {
            return Err(format!("no profile is left after upload {n}"));
        }
    }
    let gone = |profile: &str| account.values().any(|c| c.key == key("profile", profile) && c.deleted);
    match account.values().find(|c| !c.deleted && gone(&c.key.profile)) {
        Some(left) => Err(format!("the {} of a deleted profile is still in the account", left.key.kind)),
        None => Ok(()),
    }
}

#[test]
fn every_order() {
    let length: u32 = std::env::var("STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(3);
    let session = Session { account: Bytes(random()), device: Device::new("Mac"), master: Master::new(1), old: Vec::new() };
    let choices = STEPS.len() * 2;
    let (failed, count) = (Mutex::new(Vec::new()), AtomicUsize::new(0));
    let jobs = std::env::var("JOBS").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(6).clamp(1, 8);
    std::thread::scope(|all| {
        for t in 0..jobs {
            let (failed, count, session) = (&failed, &count, &session);
            all.spawn(move || {
                for order in (t..choices.pow(length)).step_by(jobs) {
                    let steps: Vec<_> = (0..length).map(|i| order / choices.pow(i) % choices).map(|c| (c / STEPS.len(), c % STEPS.len())).collect();
                    let Some(result) = run(session, &steps) else { continue };
                    count.fetch_add(1, Ordering::Relaxed);
                    if let Err(why) = result {
                        let steps: Vec<String> = steps.iter().map(|(mac, step)| format!("{mac} {}", STEPS[*step])).collect();
                        failed.lock().unwrap().push(format!("{}: {why}", steps.join(", ")));
                    }
                }
            });
        }
    });
    let (failed, count) = (failed.into_inner().unwrap(), count.into_inner());
    println!("{count} orders");
    failed.iter().take(5).for_each(|f| println!("{f}"));
    assert!(failed.is_empty(), "{} of {count} orders", failed.len());
}
