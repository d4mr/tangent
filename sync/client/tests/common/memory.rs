//! A server in memory for the random tests. It loses answers, lets uploads arrive late and merges old uploads.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Value, json};
use tangent_sync::{Engine, Progress, Session, Transport};
use tangent_sync::crypto::random;
use tangent_sync::wire::{Answer, Bytes, Error, NoAnswer, Record};

pub const HOUR: i64 = 3_600_000;
pub const DAY: i64 = 24 * HOUR;
pub const START: i64 = 1_765_843_200_000;

/// A small repeatable generator, so that a failure can be replayed from its number.
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    pub fn chance(&mut self, percent: f64) -> bool {
        (self.roll(100_000) as f64) < percent * 1000.0
    }
}

/// One round of a person who says yes to every question.
pub fn step(engine: &mut Engine, net: &dyn Transport, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
    let progress = engine.step(net, now)?;
    if let Progress::AskAboutDeletes(question) = progress {
        engine.confirm_deletes(question);
        return Ok(Progress::More);
    }
    Ok(progress)
}

pub fn sync(engine: &mut Engine, net: &dyn Transport, now: &dyn Fn() -> i64) -> Result<Progress, Error> {
    while step(engine, net, now)? == Progress::More {}
    Ok(Progress::Idle)
}

/// The account gets a new master key, as with a new password. `None`: not now, because the person has to decide something first.
pub fn new_key(engine: &mut Engine, net: &Net, now: &dyn Fn() -> i64) -> Option<Session> {
    let faults = std::mem::replace(&mut net.0.borrow_mut().faults, false);
    let next = sync(engine, net, now).and_then(|_| engine.replace_master_key(net, now, |_| json!({})));
    net.0.borrow_mut().faults = faults;
    next.ok()
}

/// A device that was signed out by that signs in again. It keeps its database.
pub fn with_key(engine: Engine, next: &Session) -> Engine {
    let (choice, session) = (engine.choice().clone(), Session { device: engine.session().device.clone(), ..next.clone() });
    Engine::open(engine.close(), session, choice).unwrap()
}

pub type Log = Vec<(u64, i64, Vec<Record>)>;

#[derive(Clone)]
pub struct Store {
    pub id: Bytes<16>,
    pub key: u32,
    pub since: i64,
    pub last: u64,
    pub log: Log,
}

pub struct Server {
    pub now: i64,
    pub store: Store,
    pub next: HashMap<Bytes<16>, Store>,
    pub late: Vec<Value>,
    /// The records of every upload that arrived, whatever happened to the store afterwards.
    pub sent: Vec<Vec<Record>>,
    /// Every upload that a device tried while it knew the whole store, also one that arrives late or never: the store, its last upload then, and
    /// the records.
    pub tried: Vec<(Bytes<16>, u64, Vec<Record>)>,
    pub faults: bool,
    pub dice: Dice,
}

fn alive(record: &Record, at: i64, now: i64) -> bool {
    record.days == 0 || at + record.days as i64 * DAY > now
}

impl Server {
    pub fn page(&self, query: &str) -> Value {
        let field = |name: &str| query.split(['?', '&']).find_map(|p| p.strip_prefix(name)?.strip_prefix('='));
        let after: u64 = field("after").unwrap().parse().unwrap();
        let store = match field("store") {
            None => &self.store,
            Some(id) if id == self.store.id.text() => &self.store,
            Some(id) => match self.next.values().find(|s| s.id.text() == id) {
                Some(next) => next,
                None => return json!({"error": "store_changed"}),
            },
        };
        let new: Vec<Value> = (store.log.iter().filter(|u| u.0 > after))
            .map(|(n, at, records)| json!({"n": n, "at": at, "records": records.iter().filter(|r| alive(r, *at, self.now)).collect::<Vec<_>>()}))
            .collect();
        let more = new.len() > 3;
        json!({"store": store.id, "key": store.key, "since": store.since, "last": store.last, "now": self.now, "more": more, "uploads": new[..new.len().min(3)]})
    }

    pub fn upload(&mut self, body: &Value) -> Value {
        let now = self.now;
        let id: Bytes<16> = serde_json::from_value(body["store"].clone()).unwrap();
        let store = if id == self.store.id { &mut self.store } else if let Some(s) = self.next.get_mut(&id) { s } else { return json!({"error": "store_changed"}) };
        if body["key"] != store.key {
            return json!({"error": "store_changed"});
        }
        if body["after"] != store.last {
            return json!({"error": "behind"});
        }
        store.last += 1;
        let records: Vec<Record> = serde_json::from_value(body["records"].clone()).unwrap();
        self.sent.push(records.clone());
        store.log.push((store.last, now, records));
        json!({"n": store.last, "now": now})
    }

    pub fn switch(&mut self, body: &Value) -> Value {
        if body["from"] != json!(self.store.id) || body["after"] != self.store.last {
            return json!({"error": "behind"});
        }
        let to: Bytes<16> = serde_json::from_value(body["to"].clone()).unwrap();
        let new = self.next.remove(&to).unwrap();
        assert_eq!(body["last"], new.last);
        let now = self.now;
        if new.last == 0 && self.store.log.iter().any(|(_, at, records)| records.iter().any(|r| alive(r, *at, now))) {
            return json!({"error": "bad_request"});
        }
        self.store = Store { since: self.now, ..new };
        self.next.clear();
        json!({})
    }

    /// Section 9.2.
    pub fn merge(&mut self) {
        let old = self.now - 30 * DAY;
        let mut newest: HashMap<Bytes<16>, u64> = HashMap::new();
        for (n, at, records) in &self.store.log {
            newest.extend(records.iter().filter(|r| *at < old || r.days != 0).map(|r| (r.id, *n)));
        }
        for (n, at, records) in &mut self.store.log {
            records.retain(|r| (*at >= old && r.days == 0) || newest[&r.id] == *n);
        }
    }
}

pub struct Net(pub RefCell<Server>);

impl Transport for Net {
    fn call(&self, method: &str, path: &str, _: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let mut s = self.0.borrow_mut();
        let s = &mut *s;
        let body: Value = body.map(|b| serde_json::from_slice(b).unwrap()).unwrap_or_default();
        if path == "/v1/records" && body["store"] == json!(s.store.id) && body["after"] == s.store.last {
            s.tried.push((s.store.id, s.store.last, serde_json::from_value(body["records"].clone()).unwrap()));
        }
        if s.faults && s.dice.chance(5.0) {
            if path == "/v1/records" {
                s.late.push(body);
            }
            return Err(NoAnswer);
        }
        if s.faults && !s.late.is_empty() && s.dice.chance(10.0) {
            let i = s.dice.roll(s.late.len());
            let late = s.late.swap_remove(i);
            s.upload(&late);
        }
        let answer = match (method, path) {
            ("GET", _) => s.page(path),
            (_, "/v1/records") => s.upload(&body),
            (_, "/v1/stores") if body["key"].as_u64().unwrap() as u32 <= s.store.key => json!({"error": "bad_request"}),
            (_, "/v1/stores") => {
                let id = Bytes(random());
                s.next.insert(id, Store { id, key: body["key"].as_u64().unwrap() as u32, since: s.now, last: 0, log: Vec::new() });
                json!({"store": id})
            }
            (_, "/v1/stores/switch") => s.switch(&body),
            _ => unreachable!("{path}"),
        };
        if s.faults && s.dice.chance(5.0) {
            return Err(NoAnswer);
        }
        Ok(Answer { status: if answer["error"].is_null() { 200 } else { 409 }, body: serde_json::to_vec(&answer).unwrap() })
    }
}

impl Net {
    pub fn new(key: u32, seed: u64) -> Self {
        let store = Store { id: Bytes(random()), key, since: START, last: 0, log: Vec::new() };
        Net(RefCell::new(Server { now: START, store, next: HashMap::new(), late: Vec::new(), sent: Vec::new(), tried: Vec::new(), faults: true, dice: Dice(seed) }))
    }
}
