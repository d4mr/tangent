//! One site on three devices: section 8.2 with the real engine, a network that loses answers, browsers that quit while cookies are being
//! replaced, people who do something right before that, and a new master key now and then.
//!
//! RUNS=100000 cargo test --release --test cookies

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{Dice, HOUR, Net, new_key, with_key};
use rusqlite::Connection;
use tangent_sync::crypto::Master;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Contents, Cookie, Device, Engine, Error, Jar, Key, Progress, Session};

const SITE: &str = "example.com";

struct Mac {
    engine: Option<Engine>,
    /// What the browser holds. Each value starts with the number of the sign-in it came from.
    browser: BTreeMap<String, Cookie>,
    skew: i64,
    joined: bool,
    /// Who must be signed in here in the end, if that's certain.
    expect: Option<String>,
    /// Quit while cookies were being replaced. The next start lists the partial result before more edits.
    halfway: bool,
    /// A requested replacement is still unconfirmed, even if the browser dropped the request.
    replacing: bool,
}

fn cookie(name: &str, sign_in: usize, n: usize) -> Cookie {
    Cookie {
        name: name.into(),
        value: format!("{sign_in}:{n}"),
        domain: SITE.into(),
        path: "/".into(),
        partition: String::new(),
        expires: (name != "session").then_some(9_000_000_000_000),
        rest: if name == "session" { [("http_only".into(), true.into())].into_iter().collect() } else { Default::default() },
    }
}

fn fresh(sign_in: usize) -> BTreeMap<String, Cookie> {
    ["session", "token", "visitor"].map(|n| (n.to_string(), cookie(n, sign_in, 0))).into()
}

// Deliver the same facts replayed by the listener, including the site's
// HttpOnly cookie and the independent signal that the person signed in.
fn sign_in(e: &mut Engine, cookies: &[Cookie], now: i64) {
    let site = &cookies[0].domain;
    let mut jar = Jar::new(e, "p");
    for (i, mut cookie) in cookies.iter().cloned().enumerate() {
        if i == 0 { cookie.rest.insert("http_only".into(), true.into()); }
        jar.record(site, Event::Cookie { cause: Cause::Inserted, cookie }, now).unwrap();
    }
    jar.record(site, Event::Used, now).unwrap();
    jar.settle(site, now).unwrap();
}

impl Mac {
    fn jar(&mut self) -> Jar<'_> {
        Jar::new(self.engine.as_mut().unwrap(), "p")
    }

    fn all(&self) -> Vec<Cookie> {
        self.browser.values().cloned().collect()
    }

    fn sign_ins(&self) -> BTreeSet<String> {
        self.browser.values().map(|c| c.value.split(':').next().unwrap().to_string()).collect()
    }

    fn settle(&mut self, now: i64) {
        self.jar().settle(SITE, now).unwrap();
    }

    fn remove_all(&mut self, cause: Cause, now: i64) {
        for c in std::mem::take(&mut self.browser).into_values() {
            event(self.engine.as_mut().unwrap(), cause, &c, now);
        }
        self.settle(now);
        self.replacing = false;
    }

    /// Turns cookie sync on.
    fn join(&mut self, net: &Net, now: i64) -> Result<(), String> {
        if !(0..20).any(|_| self.sync(net, true)) {
            return Err("never finishes syncing".into());
        }
        let sites = BTreeMap::from([(SITE.to_string(), self.all())]);
        self.jar().reconcile(&sites, &BTreeSet::new(), now).unwrap();
        self.joined = true;
        self.expect = self.sign_ins().pop_first();
        Ok(())
    }

    fn sync(&mut self, net: &Net, patient: bool) -> bool {
        let skew = self.skew;
        let clock = || net.0.borrow().now + skew;
        for _ in 0..if patient { 100 } else { 4 } {
            match self.engine.as_mut().unwrap().step(net, &clock) {
                Ok(Progress::Idle) => return true,
                Ok(_) | Err(Error::Later(_)) => {}
                Err(e) => panic!("{e:?}"),
            }
        }
        false
    }

    fn incoming(&mut self, now: i64) -> Vec<tangent_sync::cookies::Change> {
        self.settle(now);
        let has = !self.browser.is_empty();
        let changes = self.jar().changes_except(&|_| has, &BTreeSet::new(), now).unwrap();
        self.replacing = changes.iter().any(|c| c.clear);
        changes
    }

    /// Does what sync asks, and perhaps quits halfway.
    fn apply(&mut self, now: i64, quits_after: usize) {
        self.halfway = true;
        for change in self.incoming(now) {
            let mut steps = 0;
            let mut go = || {
                steps += 1;
                steps <= quits_after
            };
            if !go() {
                return self.starts_again(now);
            }
            if change.clear {
                self.browser.clear();
            }
            for c in &change.set {
                if !go() {
                    return self.starts_again(now);
                }
                self.browser.insert(c.name.clone(), c.clone());
            }
            for c in &change.remove {
                self.browser.remove(&c.name);
            }
            self.jar().confirm(&change, now).unwrap();
        }
        self.replacing = false;
        self.halfway = false;
    }

    fn restart(&mut self) {
        let engine = self.engine.take().unwrap();
        let session = engine.session().clone();
        self.engine = Some(Engine::open(engine.close(), session, choice()).unwrap());
    }

    /// An app tells what's there whenever it starts. Only what's new counts.
    fn starts_again(&mut self, now: i64) {
        self.restart();
        let sites = BTreeMap::from([(SITE.to_string(), self.all())]);
        match self.jar().reconcile(&sites, &BTreeSet::new(), now) {
            Ok(()) | Err(Error::Broken("finish syncing first")) => {}
            Err(e) => panic!("{e:?}"),
        }
    }
}

fn choice() -> Choice {
    Choice { kinds: ["sign-in", "sign-in-joined", "sign-in-ended", "cookie"].map(String::from).into(), ..Default::default() }
}

fn history(seed: u64) -> Result<(), String> {
    if Dice(seed).chance(10.) { random_barrier(seed)?; }
    let mut dice = Dice(seed.wrapping_mul(0x9876_5432_1fed_cba9));
    let net = Net::new(1, seed);
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let trace = std::env::var("SEED").is_ok();
    let (mut ids, mut n, mut last) = (0, 0, None);
    // Only logins already shared when a new login replaces them are
    // covered by its sign-out. A later offline join can have a lower ID.
    let mut shared = BTreeSet::new();
    let mut replaced = BTreeSet::new();
    let mut latest = None;
    let mut ended = false;
    let mut macs: Vec<Mac> = (0..3)
        .map(|_| {
            let engine = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
            Mac { engine: Some(engine), browser: BTreeMap::new(), skew: [-30 * HOUR, 0, 50 * HOUR][dice.roll(3)], joined: false, expect: None, halfway: false, replacing: false }
        })
        .collect();
    for mac in macs.iter_mut().take(1 + dice.roll(3)) {
        ids += 1;
        mac.browser = fresh(ids);
    }
    // Sometimes the last device turns sync on later.
    let first = 3 - dice.roll(2);
    for mac in macs.iter_mut().take(first) {
        net.0.borrow_mut().now += HOUR;
        let now = net.0.borrow().now + mac.skew;
        mac.join(&net, now)?;
        if mac.engine.as_ref().unwrap().waiting().unwrap() > 0 { shared.extend(mac.sign_ins()); }
    }
    let mut next = None;
    for _ in 0..3 + dice.roll(40) {
        net.0.borrow_mut().now += HOUR / 10;
        let (i, roll) = next.take().unwrap_or_else(|| (dice.roll(3), dice.roll(100)));
        let mac = &mut macs[i];
        let now = net.0.borrow().now + mac.skew;
        match roll {
            _ if !mac.joined => {
                if roll < 30 {
                    mac.join(&net, now)?;
                    if mac.engine.as_ref().unwrap().waiting().unwrap() > 0 { shared.extend(mac.sign_ins()); }
                    // If nobody is signed in, it's followed by those that have no cookies.
                    macs.iter_mut().filter(|m| m.expect.as_deref() == Some("")).for_each(|m| m.expect = None);
                }
            }
            0..10 => {
                ids += 1;
                if let Some(c) = mac.browser.remove("extra") {
                    event(mac.engine.as_mut().unwrap(), Cause::Expired, &c, now);
                }
                mac.browser = fresh(ids);
                let all = mac.all();
                sign_in(mac.engine.as_mut().unwrap(), &all, now);
                if std::mem::take(&mut mac.replacing) {
                    // The recorder cannot prove which cookies were replaced.
                    // Keep this login here and the other browsers on the previous one.
                    mac.expect = Some(ids.to_string());
                } else {
                    replaced = shared.clone();
                    shared.insert(ids.to_string());
                    latest = Some(ids.to_string());
                    ended = false;
                    last = Some(("in", ids.to_string()));
                    for mac in macs.iter_mut().filter(|m| m.joined) {
                        mac.expect = Some(ids.to_string());
                    }
                }
            }
            10..14 if !mac.browser.is_empty() && !mac.halfway => {
                let id = mac.sign_ins().pop_first().unwrap();
                mac.remove_all(Cause::ExpiredOverwrite, now);
                // Whoever has another sign-in by then, or is about to get it, keeps it.
                macs.iter_mut().filter(|m| m.expect.as_ref() == Some(&id)).for_each(|m| m.expect = None);
                macs[i].expect = Some(String::new());
                if latest.as_ref() == Some(&id) { ended = true; }
                last = Some(("out", id));
            }
            14..17 if !mac.browser.is_empty() && !mac.halfway => {
                // Clears cookies. Nobody else notices, and this device doesn't get them back, nor those that were on their way.
                mac.remove_all(Cause::Explicit, now);
                mac.expect = Some(String::new());
            }
            17..50 if !mac.browser.is_empty() => {
                // Changes are recorded immediately. The listener barrier may come later.
                n += 1;
                let sign_in = mac.sign_ins().pop_first().unwrap().parse().unwrap();
                let name = ["session", "token", "visitor", "extra"][dice.roll(4)];
                if name == "extra" && dice.chance(40.0) {
                    if let Some(c) = mac.browser.remove(name) {
                        event(mac.engine.as_mut().unwrap(), Cause::Explicit, &c, now);
                    }
                    if mac.browser.is_empty() {
                        mac.expect = None; // the others were lost before, so this looks like clearing
                    }
                } else {
                    let c = cookie(name, sign_in, n);
                    event(mac.engine.as_mut().unwrap(), Cause::Inserted, &c, now);
                    mac.browser.insert(name.into(), c);
                }
                if dice.chance(60.0) {
                    mac.settle(now);
                }
            }
            50..62 => mac.settle(now),
            62..66 => mac.starts_again(now),
            66..70 if !mac.browser.is_empty() => {
                // After an update the browser can't read some of them, or any.
                let id = mac.sign_ins().pop_first().unwrap();
                let left = if dice.chance(50.0) { 0 } else { dice.roll(4) };
                mac.browser = std::mem::take(&mut mac.browser).into_iter().take(left).collect();
                mac.starts_again(now);
                let shared = mac.engine.as_ref().unwrap().list("cookie", "p").unwrap();
                if left == 0 && !shared.iter().any(|c| c.value.as_ref().unwrap()["value"].as_str().unwrap().starts_with(&format!("{id}:"))) {
                    mac.expect = None; // they were only here
                }
            }
            70..84 => drop(mac.sync(&net, false)),
            // The browser drops what it's asked to do, because something has changed by then.
            84..89 => {
                for i in [0, 1, 2, i] {
                    macs[i].sync(&net, false);
                }
                macs[i].incoming(now);
                if dice.chance(60.0) {
                    next = Some((i, [0, 10, 14, 17][dice.roll(4)]));
                }
            }
            89 => {
                let clock = || net.0.borrow().now + mac.skew;
                if let Some(next) = new_key(mac.engine.as_mut().unwrap(), &net, &clock) {
                    macs.iter_mut().for_each(|m| m.engine = m.engine.take().map(|e| with_key(e, &next)));
                }
            }
            _ => mac.apply(now, if dice.chance(30.0) { dice.roll(4) } else { 99 }),
        }
        if trace {
            let seen: Vec<String> = macs.iter().map(|m| m.browser.values().map(|c| c.value.clone()).collect::<Vec<_>>().join(",")).collect();
            println!("roll {roll} mac {i}: {seen:?} expect {:?}", macs.iter().map(|m| m.expect.clone()).collect::<Vec<_>>());
        }
        if macs.iter().any(|m| m.sign_ins().len() > 1) {
            return Err("two sign-ins mixed".into());
        }
    }
    net.0.borrow_mut().faults = false;
    let late = std::mem::take(&mut net.0.borrow_mut().late);
    for body in late {
        net.0.borrow_mut().upload(&body);
    }
    for _ in 0..4 {
        for mac in &mut macs {
            net.0.borrow_mut().now += HOUR / 10;
            let now = net.0.borrow().now + mac.skew;
            mac.sync(&net, true);
            mac.apply(now, 99);
            mac.settle(now);
            mac.sync(&net, true);
        }
    }
    if trace {
        println!("end: {:?}", macs.iter().map(|m| m.browser.values().map(|c| c.value.clone()).collect::<Vec<_>>()).collect::<Vec<_>>());
    }
    for mac in macs.iter().filter(|m| m.joined) {
        if mac.sign_ins().len() > 1 {
            return Err("two sign-ins mixed".into());
        }
        let now = mac.sign_ins().pop_first().unwrap_or_default();
        if mac.expect.as_ref().is_some_and(|id| *id != now) {
            return Err(format!("signed in as {now:?} instead of {:?}", mac.expect));
        }
        if ended && replaced.contains(&now) {
            return Err(format!("still using shared login {now} after its replacement {latest:?} ended"));
        }
        if last.as_ref().is_some_and(|(what, id)| *what == "out" && *id == now) {
            return Err(format!("still signed in as {now} after signing out"));
        }
        for other in &macs {
            if mac.sign_ins() == other.sign_ins() && mac.browser != other.browser {
                return Err("devices with the same sign-in differ".into());
            }
        }
    }
    Ok(())
}

/// Larger than one upload. A device that has only the first part must not switch yet.
#[test]
fn a_sign_in_is_never_seen_without_its_cookies() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
    let many: Vec<Cookie> = (0..180).map(|i| Cookie { value: "x".repeat(6000), ..cookie(&i.to_string(), 1, 0) }).collect();
    let [a, b] = &mut engines;
    sign_in(a, &many, clock());
    let mut uploads = 0;
    while a.waiting().unwrap() > 0 {
        a.step(&net, &clock).unwrap();
        b.sync(&net, &clock).unwrap();
        let changes = Jar::new(b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()).unwrap();
        uploads += 1;
        assert!(changes.is_empty() || changes[0].set.len() == many.len());
    }
    assert!(uploads > 1);
}

/// The site replaces its cookie on one device. Before the other has it, it uses the old one and the site signs it out. That must not spread.
#[test]
fn being_late_signs_nobody_out() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
    let [a, b] = &mut engines;
    let (old, new) = (cookie("token", 1, 0), cookie("token", 1, 1));
    let other = cookie("visitor", 1, 0);
    sign_in(a, &[other, old.clone()], clock());
    for e in [&mut *a, &mut *b] {
        e.sync(&net, &clock).unwrap();
    }
    for change in Jar::new(b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()).unwrap() {
        Jar::new(b, "p").confirm(&change, clock()).unwrap();
    }
    net.0.borrow_mut().now += 1000;
    event(a, Cause::Inserted, &new, clock());
    Jar::new(a, "p").settle(SITE, clock()).unwrap();
    a.sync(&net, &clock).unwrap();
    net.0.borrow_mut().now += 1000;
    // What the app does when a site removes a cookie: download first, then say what changed.
    b.sync(&net, &clock).unwrap();
    event(b, Cause::ExpiredOverwrite, &old, clock());
    Jar::new(b, "p").settle(SITE, clock()).unwrap();
    assert_eq!(b.waiting(), Ok(0), "the sign-out would reach the first device");
    let changes = Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap();
    assert_eq!(changes[0].set, [new], "and this one is signed in again");
}

/// The app quits while the browser replaces the cookies, and the site sets one before that goes on. Those of the old sign-in are still there.
#[test]
fn a_site_that_is_changing_accounts_sends_nothing() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
    let [a, b] = &mut engines;
    sign_in(a, &[cookie("token", 2, 0)], clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let change = Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap().remove(0);
    assert!(change.clear);
    let of_both = [cookie("visitor", 1, 0), cookie("token", 2, 0)];
    Jar::new(b, "p").reconcile(&BTreeMap::from([(SITE.into(), of_both.to_vec())]), &BTreeSet::new(), clock()).unwrap();
    assert_eq!(b.waiting(), Ok(0), "a cookie of the first account would join the second one");
    Jar::new(b, "p").confirm(&change, clock()).unwrap();
    event(b, Cause::Inserted, &of_both[0], clock());
    Jar::new(b, "p").settle(SITE, clock()).unwrap();
    assert_eq!(b.waiting(), Ok(1), "after that, the site's own changes are sent");
}

/// The browser reports late that it replaced the cookies. Another sign-in has arrived by then, and it isn't done with that one.
#[test]
fn a_late_report_belongs_to_its_own_sign_in() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
    let [a, b] = &mut engines;
    let mut next = |person: usize| {
        net.0.borrow_mut().now += 1000;
        sign_in(a, &[cookie("token", person, 0)], clock());
        a.sync(&net, &clock).unwrap();
        b.sync(&net, &clock).unwrap();
        Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap().remove(0)
    };
    let (first, second) = (next(1), next(2));
    Jar::new(b, "p").confirm(&first, clock()).unwrap();
    assert_eq!(Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap(), [second.clone()]);
    Jar::new(b, "p").confirm(&second, clock()).unwrap();
    assert!(Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap().is_empty());
}

/// Another sign-in has arrived, and the browser hasn't replaced the cookies yet. What the person does with the old ones then still counts.
#[test]
fn the_person_wins_over_a_sign_in_that_is_arriving() {
    for case in 0..8 {
        let (signs_out, starts_again) = (case & 1 > 0, case & 2 > 0);
        // Its clock was set back since it last synced, so what's arriving seems to be from later.
        let behind = if case & 4 > 0 { HOUR } else { 0 };
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let clock = || net.0.borrow().now;
        let [mut a, mut b] = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
        [&mut a, &mut b].into_iter().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
        let mut next = |b: &mut Engine, person: usize| {
            net.0.borrow_mut().now += 1000;
            sign_in(&mut a, &[cookie("token", person, 0)], clock());
            a.sync(&net, &clock).unwrap();
            b.sync(&net, &clock).unwrap();
            Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap()
        };
        let first = next(&mut b, 1);
        Jar::new(&mut b, "p").confirm(&first[0], clock()).unwrap();
        // Even with the clock set back, this is outside the refusal window.
        net.0.borrow_mut().now += 2 * HOUR;
        let arriving = next(&mut b, 2);
        net.0.borrow_mut().now += 1000;
        let cause = if signs_out { Cause::ExpiredOverwrite } else { Cause::Explicit };
        event(&mut b, cause, &first[0].set[0], clock() - behind);
        Jar::new(&mut b, "p").settle(SITE, clock() - behind).unwrap();
        if starts_again {
            b = Engine::open(b.close(), session.clone(), choice()).unwrap();
        }
        let waiting = b.waiting().unwrap();
        let mut jar = Jar::new(&mut b, "p");
        jar.confirm(&arriving[0], clock()).unwrap(); // too late
        assert!(!jar.occupied(SITE).unwrap(), "the late report repopulated the cleared site");
        jar.reconcile(&BTreeMap::new(), &BTreeSet::new(), clock()).unwrap();
        assert_eq!(b.waiting().unwrap(), waiting, "the empty listing sent an edit");
        assert!(b.has_arrived_for("cookie", "p").unwrap(), "the late report acknowledged an unapplied cookie");
        assert_eq!(Jar::new(&mut b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()), Ok(Vec::new()), "it's signed in again");
        b.sync(&net, &clock).unwrap();
        assert_eq!(Jar::new(&mut b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()), Ok(Vec::new()), "it's signed in again");
        let ended: Vec<String> = b.list("sign-in-ended", "p").unwrap().iter().map(|c| c.key.part(1).to_string()).collect();
        let id = |change: &tangent_sync::cookies::Change| serde_json::to_value(change).unwrap()["sign_in"].as_str().unwrap().to_string();
        assert_eq!(ended, if signs_out { vec![id(&first[0])] } else { vec![] }, "the new sign-in is ended everywhere");
        assert_eq!(next(&mut b, 3).len(), 1, "it follows the next one");
    }
}

/// An update can't read the cookies any more and starts with none, or with what a site has set since. That signs nobody out.
#[test]
fn lost_cookies_come_back() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut e = Engine::open(Connection::open_in_memory().unwrap(), session, choice()).unwrap();
    assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
    let all: Vec<Cookie> = fresh(1).into_values().collect();
    let visitor = cookie("visitor", 1, 7);
    sign_in(&mut e, &all, clock());
    e.sync(&net, &clock).unwrap();
    for left in [vec![], vec![visitor.clone()]] {
        net.0.borrow_mut().now += 1000;
        Jar::new(&mut e, "p").reconcile(&BTreeMap::from([(SITE.into(), left.clone())]), &BTreeSet::new(), clock()).unwrap();
        let changes = Jar::new(&mut e, "p").changes_except(&|_| !left.is_empty(), &BTreeSet::new(), clock()).unwrap();
        assert_eq!(changes.len(), 1, "with {} left", left.len());
        assert!(!changes[0].clear && changes[0].remove.is_empty());
        let names = |all: &[Cookie]| all.iter().map(|c| c.name.clone()).collect::<BTreeSet<_>>();
        let missing: Vec<Cookie> = all.iter().filter(|c| !names(&left).contains(&c.name)).cloned().collect();
        assert_eq!(names(&changes[0].set), names(&missing));
        Jar::new(&mut e, "p").confirm(&changes[0], clock()).unwrap();
        e.sync(&net, &clock).unwrap();
        assert!(e.list("cookie", "p").unwrap().iter().all(|c| c.value.as_ref().unwrap()["value"] != ""), "nobody else loses one");
    }
}

fn sent(net: &Net, session: &Session) -> Vec<Contents> {
    net.0.borrow().store.log.iter().flat_map(|u| &u.2).map(|r| Contents::open(r, &session.account.0, &session.master).unwrap()).collect()
}

/// The person stops sharing a site, or all cookies, while changes are still waiting. Nothing of it may leave any more, whatever the browser reports.
#[test]
fn what_is_no_longer_shared_is_not_sent() {
    let without_site = Choice { without_sites: BTreeMap::from([("p".into(), BTreeSet::from([SITE.into()]))]), ..choice() };
    let every_profile = Choice { without_sites: BTreeMap::from([("*".into(), BTreeSet::from([SITE.into()]))]), ..choice() };
    for without in [without_site, every_profile, Choice::default()] {
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let clock = || net.0.borrow().now;
        let mut e = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        let of = |site: &str, sign_in| -> Vec<Cookie> { fresh(sign_in).into_values().map(|c| Cookie { domain: site.into(), ..c }).collect() };
        sign_in(&mut e, &of(SITE, 1), clock());
        sign_in(&mut e, &of("other.example", 5), clock());
        e.choose(without.clone()).unwrap();
        // The browser goes on as before: the site changes a cookie, someone else signs in, and it starts again.
        let mut changed = of(SITE, 1);
        changed[0].value = "1:7".into();
        event(&mut e, Cause::Inserted, &changed[0], clock());
        sign_in(&mut e, &of(SITE, 2), clock());
        e.edit(Key::of("cookie", "p", &[SITE, "any", "a", SITE, "/", ""]), serde_json::json!({}), clock()).unwrap();
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        Jar::new(&mut e, "p").reconcile(&BTreeMap::from([(SITE.to_string(), of(SITE, 2))]), &BTreeSet::new(), clock()).unwrap();
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        let sites: BTreeSet<String> = sent(&net, &session).iter().map(|c| c.key.part(0).to_string()).collect();
        let others = if without.without_sites.is_empty() { BTreeSet::new() } else { BTreeSet::from(["other.example".to_string()]) };
        assert_eq!(sites, others, "{without:?}");

        // Shared again. Who is signed in now must not be mixed with who was then.
        e.choose(choice()).unwrap();
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        Jar::new(&mut e, "p").reconcile(&BTreeMap::from([(SITE.to_string(), of(SITE, 2))]), &BTreeSet::new(), clock()).unwrap();
        assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle));
        let of_site: Vec<Contents> = sent(&net, &session).into_iter().filter(|c| c.key.kind == "cookie" && c.key.part(0) == SITE).collect();
        assert!(of_site.len() == 3 && of_site.iter().all(|c| c.value.as_ref().unwrap()["value"].as_str().unwrap().starts_with("2:")), "{without:?}: {of_site:?}");
    }
}

/// A sign-in that the device already has from before, and the server still knows, isn't followed any more.
#[test]
fn a_site_left_out_is_not_touched() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
    let [a, b] = &mut engines;
    b.choose(Choice { without_sites: BTreeMap::from([("p".into(), BTreeSet::from([SITE.into()]))]), ..choice() }).unwrap();
    sign_in(a, &fresh(1).into_values().collect::<Vec<_>>(), clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    assert_eq!(Jar::new(b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()), Ok(Vec::new()));
    assert!(b.list("cookie", "p").unwrap().is_empty(), "it doesn't even keep them");
}

/// Rule 1. Whoever comes later with cookies of its own keeps them to itself, or a third device would get a sign-in that's not the account's.
#[test]
fn joining_later_shares_nothing() {
    for kind in ["sign-in", "sign-in-joined"] {
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let clock = || net.0.borrow().now;
        let mut engines = [0, 1, 2].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
        engines.iter_mut().for_each(|e| assert_eq!(e.sync(&net, &clock), Ok(Progress::Idle)));
        let [first, later, empty] = &mut engines;
        let of = |sign_in| -> Vec<Cookie> { fresh(sign_in).into_values().collect() };
        let has = |sign_in| BTreeMap::from([(SITE.to_string(), of(sign_in))]);
        if kind == "sign-in" {
            sign_in(first, &of(1), clock());
        } else {
            Jar::new(first, "p").reconcile(&has(1), &BTreeSet::new(), clock()).unwrap();
        }
        first.sync(&net, &clock).unwrap();
        assert!(first.get(&Key::new(kind, "p", SITE)).unwrap().is_some());

        later.sync(&net, &clock).unwrap();
        net.0.borrow_mut().now += HOUR;
        Jar::new(later, "p").reconcile(&has(2), &BTreeSet::new(), clock()).unwrap();
        // What the site changes there is its own too.
        for c in of(3) { event(later, Cause::Inserted, &c, clock()); }
        Jar::new(later, "p").settle(SITE, clock()).unwrap();
        assert_eq!(later.waiting(), Ok(0), "{kind}");
        assert_eq!(Jar::new(later, "p").changes_except(&|_| true, &BTreeSet::new(), clock()), Ok(Vec::new()), "{kind}: it keeps its own");

        empty.sync(&net, &clock).unwrap();
        let changes = Jar::new(empty, "p").changes_except(&|_| false, &BTreeSet::new(), clock()).unwrap();
        assert_eq!(changes.len(), 1, "{kind}");
        assert!(changes[0].set.len() == 3 && changes[0].set.iter().all(|c| c.value.starts_with("1:")), "{kind}: {changes:?}");
    }
}

fn before_join() -> (Net, Engine, Engine) {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let [mut a, b] = [(); 2].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    a.sync(&net, &|| net.0.borrow().now).unwrap();
    (net, a, b)
}

fn listing(id: usize) -> BTreeMap<String, Vec<Cookie>> {
    BTreeMap::from([(SITE.into(), vec![cookie("session", id, 0)])])
}

// Seed 277. B signed in locally during a replacement. A signed out before B restarted.
#[test]
fn restarting_does_not_share_a_login_kept_local() {
    let (net, mut a, mut b) = before_join();
    let clock = || net.0.borrow().now;
    let none = BTreeSet::new();
    let first = cookie("session", 3, 0);
    sign_in(&mut a, std::slice::from_ref(&first), clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    assert!(Jar::new(&mut b, "p").changes_except(&|_| false, &none, clock()).unwrap()[0].clear);
    sign_in(&mut b, &[cookie("session", 4, 0)], clock());
    net.0.borrow_mut().now += HOUR;
    event(&mut a, Cause::ExpiredOverwrite, &first, clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    b = reopen(b);
    Jar::new(&mut b, "p").reconcile(&listing(4), &none, clock()).unwrap();
    assert_eq!(b.waiting().unwrap(), 0, "B would sign A back in");
}

// Seed 0. Both Macs joined before either had uploaded its cookies.
#[test]
fn a_later_join_does_not_replace_an_independent_login() {
    let (net, mut a, mut b) = before_join();
    let clock = || net.0.borrow().now;
    let none = BTreeSet::new();
    b.sync(&net, &clock).unwrap();
    Jar::new(&mut a, "p").reconcile(&listing(1), &none, clock()).unwrap();
    net.0.borrow_mut().now += HOUR;
    Jar::new(&mut b, "p").reconcile(&listing(2), &none, clock()).unwrap();
    b.sync(&net, &clock).unwrap();
    a.sync(&net, &clock).unwrap();
    assert!(Jar::new(&mut a, "p").changes_except(&|_| true, &none, clock()).unwrap().is_empty());
}

// Seed 21. B first turns on sync with its own cookies after A has signed in.
#[test]
fn joining_with_cookies_ignores_a_previous_sign_in() {
    let (net, mut a, mut b) = before_join();
    let clock = || net.0.borrow().now;
    let none = BTreeSet::new();
    sign_in(&mut a, &[cookie("session", 5, 0)], clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let mut jar = Jar::new(&mut b, "p");
    jar.reconcile(&listing(3), &none, clock()).unwrap();
    assert!(jar.changes_except(&|_| true, &none, clock()).unwrap().is_empty());
}

// B follows an earlier sign-in and is asleep while A signs in again and then out.
fn asleep(kind: &str) -> bool {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let [mut a, mut b] = [(); 2].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    let clock = || net.0.borrow().now;
    let none = BTreeSet::new();
    a.sync(&net, &clock).unwrap();
    let first = cookie("session", 1, 0);
    if kind == "joined" {
        Jar::new(&mut a, "p").reconcile(&BTreeMap::from([(SITE.to_string(), vec![first.clone()])]), &none, clock()).unwrap();
    } else {
        sign_in(&mut a, std::slice::from_ref(&first), clock());
    }
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let change = Jar::new(&mut b, "p").changes_except(&|_| false, &none, clock()).unwrap().remove(0);
    assert_eq!(change.set, [first]);
    Jar::new(&mut b, "p").confirm(&change, clock()).unwrap();
    // B sleeps. A signs in again and out, one sync each.
    net.0.borrow_mut().now += HOUR;
    let second = cookie("session", 2, 0);
    sign_in(&mut a, std::slice::from_ref(&second), clock());
    a.sync(&net, &clock).unwrap();
    net.0.borrow_mut().now += HOUR;
    event(&mut a, Cause::ExpiredOverwrite, &second, clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let changes = Jar::new(&mut b, "p").changes_except(&|_| true, &none, clock()).unwrap();
    matches!(&changes[..], [c] if c.clear && c.set.is_empty())
}

#[test]
fn a_sleeping_mac_also_removes_the_replaced_login() {
    assert_eq!([asleep("joined"), asleep("sign-in")], [true, true]);
}

// A barrier can reach the worker after the listener has already stamped
// the next event. Its prefix contains the cookie but not the use signal.
fn delayed_use(worker: i64, used: i64, late: bool) -> Result<(), String> {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let [mut a, mut b, mut c] = [(); 3].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    let clock = || net.0.borrow().now;
    a.sync(&net, &clock).unwrap();
    let token = cookie("session", 1, 0);
    event(&mut a, Cause::Inserted, &token, clock());
    let mut jar = Jar::new(&mut a, "p");
    jar.settle(SITE, clock() + worker).unwrap();
    jar.record(SITE, Event::Used, clock() + used).unwrap();
    jar.settle(SITE, clock() + worker.max(used)).unwrap();
    net.0.borrow_mut().now += HOUR;
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let none = BTreeSet::new();
    let mut peer = Jar::new(&mut b, "p");
    let change = peer.changes_except(&|_| false, &none, clock()).unwrap().remove(0);
    assert_eq!(change.set, [token.clone()]);
    peer.confirm(&change, clock()).unwrap();
    net.0.borrow_mut().now += HOUR;
    event(&mut a, Cause::ExpiredOverwrite, &token, clock());
    a.sync(&net, &clock).unwrap();
    if late {
        c.sync(&net, &clock).unwrap();
        let mut new = Jar::new(&mut c, "p");
        new.reconcile(&BTreeMap::new(), &none, clock()).unwrap();
        if !new.changes_except(&|_| false, &none, clock()).unwrap().is_empty() {
            return Err("the third Mac received cookies after sign-out".into());
        }
    }
    b.sync(&net, &clock).unwrap();
    let changes = Jar::new(&mut b, "p").changes_except(&|_| true, &none, clock()).unwrap();
    if !matches!(&changes[..], [c] if c.clear && c.set.is_empty()) {
        return Err(format!("the second Mac kept the login after sign-out, worker {worker}, use {used}"));
    }
    Ok(())
}

#[test]
fn a_delayed_barrier_cannot_undo_sign_out() {
    delayed_use(9, 2, false).unwrap();
}

#[test]
fn first_sync_after_sign_out_does_not_restore_the_join() {
    delayed_use(1, 10, true).unwrap();
}

#[test]
fn each_marker_follows_the_known_markers_even_when_the_clock_goes_back() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut mac = Engine::open(Connection::open_in_memory().unwrap(), session, choice()).unwrap();
    let now = net.0.borrow().now;
    mac.sync(&net, &|| now).unwrap();
    let token = cookie("session", 1, 0);
    let marker = |mac: &Engine, kind| mac.list(kind, "p").unwrap()[0].time;
    event(&mut mac, Cause::Inserted, &token, now);
    Jar::new(&mut mac, "p").settle(SITE, now + HOUR).unwrap();
    Jar::new(&mut mac, "p").record(SITE, Event::Used, now + 1).unwrap();
    let signed = marker(&mac, "sign-in");
    assert!(signed > marker(&mac, "sign-in-joined"));
    event(&mut mac, Cause::ExpiredOverwrite, &token, now + 2);
    assert!(marker(&mac, "sign-in-ended") > signed);
    sign_in(&mut mac, &[token], now + 3);
    assert!(marker(&mac, "sign-in") > marker(&mac, "sign-in-ended"));
}

// C finished the initial read before A signed in and then went offline.
// Its independent join is later than A's sign-in, earlier than A's sign-out.
#[test]
fn an_offline_join_stays_local_when_another_mac_signs_out() {
    for ahead in [0, HOUR] {
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let [mut a, mut b, mut c, mut d] = [(); 4].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
        let clock = || net.0.borrow().now;
        let none = BTreeSet::new();
        for mac in [&mut a, &mut c] { mac.sync(&net, &clock).unwrap(); }
        let first = cookie("session", 1, 0);
        sign_in(&mut a, std::slice::from_ref(&first), clock());
        a.sync(&net, &clock).unwrap();
        b.sync(&net, &clock).unwrap();
        let mut peer = Jar::new(&mut b, "p");
        let change = peer.changes_except(&|_| false, &none, clock()).unwrap().remove(0);
        peer.confirm(&change, clock()).unwrap();
        let own = |id| BTreeMap::from([(SITE.to_string(), vec![cookie("session", id, 0)])]);
        Jar::new(&mut c, "p").reconcile(&own(2), &none, clock() + 50).unwrap();
        c.sync(&net, &clock).unwrap();
        a.sync(&net, &clock).unwrap();
        event(&mut a, Cause::ExpiredOverwrite, &first, clock() + 100 + ahead);
        a.sync(&net, &clock).unwrap();
        b.sync(&net, &clock).unwrap();
        let mut peer = Jar::new(&mut b, "p");
        let clear = peer.changes_except(&|_| true, &none, clock()).unwrap().remove(0);
        assert!(clear.clear && clear.set.is_empty(), "B took C's offline login");
        peer.confirm(&clear, clock()).unwrap();
        c.sync(&net, &clock).unwrap();
        assert!(Jar::new(&mut c, "p").changes_except(&|_| true, &none, clock()).unwrap().is_empty());
        d.sync(&net, &clock).unwrap();
        Jar::new(&mut d, "p").reconcile(&own(3), &none, clock() + 200).unwrap();
        d.sync(&net, &clock).unwrap();
        // A new Mac learns of the ended replacement and the later join together.
        let mut late = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
        for mac in [&mut b, &mut late] {
            mac.sync(&net, &clock).unwrap();
            let mut jar = Jar::new(mac, "p");
            let changes = jar.changes_except(&|_| false, &none, clock()).unwrap();
            assert_eq!(changes[0].set, own(3)[SITE], "a new join after sign-out, skew {ahead}");
            jar.confirm(&changes[0], clock()).unwrap();
            assert!(jar.changes_except(&|_| true, &none, clock()).unwrap().is_empty(), "the same join was applied again");
        }
    }
}

fn random_barrier(seed: u64) -> Result<(), String> {
    let mut order = Dice(seed);
    let delay = order.roll(50) as i64;
    let use_at = order.roll(50) as i64;
    delayed_use(delay, use_at, order.chance(50.))
}

#[test]
fn random_cookie_histories() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(one) = number("SEED") {
        return history(one).unwrap();
    }
    let runs = number("RUNS").unwrap_or(500);
    let start = number("START_SEED").unwrap_or(0);
    let failed: Vec<(u64, String)> = (start..start + runs).filter_map(|seed| history(seed).err().map(|why| (seed, why))).collect();
    failed.iter().for_each(|(seed, why)| println!("{seed}: {why}"));
    assert_eq!(failed.len(), 0, "of {runs} histories");
}

#[test]
fn confirming_a_cookie_does_not_hide_the_account_winner_of_a_tie() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let clock = || net.0.borrow().now;
    let mut engines = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    let [a, b] = &mut engines;
    sign_in(a, &[cookie("token", 1, 0)], clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let first = Jar::new(b, "p").changes_except(&|_| false, &BTreeSet::new(), clock()).unwrap().remove(0);
    Jar::new(b, "p").confirm(&first, clock()).unwrap();
    let key = b.list("cookie", "p").unwrap().remove(0).key;
    net.0.borrow_mut().now += 1000;
    let value = |n| serde_json::json!(cookie("token", 1, n));
    a.replace(key.clone(), value(1), clock()).unwrap();
    b.put_back(vec![(key, Some(value(2)))], clock()).unwrap();
    let given = Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap().remove(0);
    assert_eq!(given.set, [cookie("token", 1, 2)]);
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    Jar::new(b, "p").confirm(&given, clock()).unwrap();
    let next = Jar::new(b, "p").changes_except(&|_| true, &BTreeSet::new(), clock()).unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].set, [cookie("token", 1, 1)]);

    // On reconnect the browser still lists the last confirmed value until it applies the winner.
    let mut jar = Jar::new(b, "p");
    jar.reconcile(&BTreeMap::from([(SITE.into(), given.set)]), &BTreeSet::new(), clock() + 1).unwrap();
    assert_eq!(jar.changes_except(&|_| true, &BTreeSet::new(), clock() + 1).unwrap(), next);
}

/// Seed 51068. The last report before sign-in 5 must not replay a deletion from sign-in 1.
#[test]
fn signing_out_consumes_even_an_unreported_removal() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let open = || Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
    let mut mac = Mac { engine: Some(open()), browser: fresh(1), skew: 0, joined: false, expect: None, halfway: false, replacing: false };
    let now = net.0.borrow().now;
    mac.join(&net, now).unwrap();
    let extra = cookie("extra", 1, 1);
    let engine = mac.engine.as_mut().unwrap();
    event(engine, Cause::Inserted, &extra, now);
    event(engine, Cause::Explicit, &extra, now + 1);
    mac.remove_all(Cause::ExpiredOverwrite, now + 10);
    mac.settle(now + 30);
    let mut other = open();
    other.sync(&net, &|| now).unwrap();
    sign_in(&mut other, &[cookie("token", 5, 0)], now + 20);
    other.sync(&net, &|| now).unwrap();
    assert!(mac.sync(&net, true));
    mac.apply(now + 40, 99);
    assert_eq!(mac.browser["token"].value, "5:0");
}

use tangent_sync::cookies::{Cause, Event};

fn pair() -> (Net, Engine, Engine, Vec<Cookie>) {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let [mut a, mut b] = [0, 1].map(|_| Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap());
    let clock = || net.0.borrow().now;
    let all = fresh(1).into_values().collect::<Vec<_>>();
    a.sync(&net, &clock).unwrap();
    sign_in(&mut a, &all, clock());
    a.sync(&net, &clock).unwrap();
    b.sync(&net, &clock).unwrap();
    let mut jar = Jar::new(&mut b, "p");
    let change = jar.changes_except(&|_| false, &BTreeSet::new(), clock()).unwrap().remove(0);
    jar.confirm(&change, clock()).unwrap();
    (net, a, b, all)
}

fn reopen(e: Engine) -> Engine {
    let session = e.session().clone();
    Engine::open(e.close(), session, choice()).unwrap()
}

fn event(e: &mut Engine, cause: Cause, cookie: &Cookie, now: i64) {
    Jar::new(e, "p").record(SITE, Event::Cookie { cause, cookie: cookie.clone() }, now).unwrap();
}

#[test]
fn clear_then_set_and_site_logout_then_set_are_different() {
    for cause in [Cause::Explicit, Cause::ExpiredOverwrite] {
        let (net, mut a, mut b, all) = pair();
        net.0.borrow_mut().now += HOUR;
        let now = net.0.borrow().now;
        for c in &all {
            event(&mut b, cause, c, now);
            b = reopen(b);
            b.sync(&net, &|| now).unwrap();
        }
        event(&mut b, Cause::Inserted, &cookie("visitor", 0, 9), now);
        let mut b = reopen(b);
        Jar::new(&mut b, "p").settle(SITE, now).unwrap();
        b.sync(&net, &|| now).unwrap();
        a.sync(&net, &|| now).unwrap();
        let remote = Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap();
        if cause == Cause::Explicit {
            assert!(remote.is_empty(), "{remote:?}");
            assert!(Jar::new(&mut b, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap().is_empty());
        } else {
            assert!(remote[0].clear && remote[0].set.is_empty());
            assert_eq!(a.list("sign-in-ended", "p").unwrap().len(), 1);
        }
    }
}

#[test]
fn one_removal_survives_the_network_process_and_a_new_key() {
    for cause in [Cause::Explicit, Cause::ExpiredOverwrite, Cause::Expired, Cause::Evicted] {
        let (net, mut a, mut b, all) = pair();
        net.0.borrow_mut().now += HOUR;
        let now = net.0.borrow().now;
        event(&mut b, cause, &all[1], now);
        let next = new_key(&mut b, &net, &|| now).unwrap();
        b = with_key(b, &next);
        a = with_key(a, &next);
        a.sync(&net, &|| now).unwrap();
        Jar::new(&mut a, "p").reconcile(&BTreeMap::from([(SITE.into(), all.clone())]), &BTreeSet::new(), now).unwrap();
        b.sync(&net, &|| now).unwrap();
        let mut jar = Jar::new(&mut b, "p");
        jar.reconcile(&BTreeMap::from([(SITE.into(), vec![all[0].clone()])]), &BTreeSet::new(), now).unwrap();
        assert_eq!(jar.changes_except(&|_| true, &BTreeSet::new(), now).unwrap()[0].set, [all[2].clone()]);
        b.sync(&net, &|| now).unwrap();
        a.sync(&net, &|| now).unwrap();
        let remote = Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap();
        assert!(!remote[0].clear && remote[0].set.is_empty());
        assert_eq!(remote[0].remove.len(), 1);
        assert_eq!(remote[0].remove[0].name, all[1].name);
    }
}

#[test]
fn refusal_requires_a_recent_copy_and_either_http_only_or_the_last_cookie() {
    for (index, last, elapsed, pauses) in [
        (0, false, 59_999, true),
        (1, false, 59_999, false),
        (1, true, 59_999, true),
        (0, false, 60_000, false),
        (1, true, 60_000, false),
    ] {
        let (net, mut a, mut b, all) = pair();
        let now = net.0.borrow().now + elapsed;
        if last {
            // Ordinary expirations leave one non-HttpOnly cookie for the site to remove.
            for c in [&all[0], &all[2]] {
                event(&mut b, Cause::Expired, c, now);
            }
        }
        event(&mut b, Cause::ExpiredOverwrite, &all[index], now);
        Jar::new(&mut b, "p").settle(SITE, now).unwrap();
        assert_eq!(!Jar::paused(&b).unwrap().is_empty(), pauses, "index={index} last={last} elapsed={elapsed}");
        b.sync(&net, &|| now).unwrap();
        a.sync(&net, &|| now).unwrap();
        let peer = Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap();
        assert_eq!(peer.len(), usize::from(!pauses));
        if let Some(change) = peer.first() {
            assert_eq!(change.clear, last);
            assert!(change.set.is_empty());
            if !last {
                assert_eq!(change.remove.len(), 1);
                assert_eq!(change.remove[0].name, all[index].name);
            }
        }
    }
}

#[test]
fn refusing_copied_credentials_is_local_and_visible() {
    let (net, mut a, mut b, all) = pair();
    let now = net.0.borrow().now + 100;
    for c in all.iter().rev() {
        event(&mut b, Cause::ExpiredOverwrite, c, now);
    }
    b = reopen(b);
    Jar::new(&mut b, "p").settle(SITE, now).unwrap();
    assert_eq!(Jar::paused(&b).unwrap(), [("p".to_string(), SITE.to_string())]);
    assert_eq!(b.waiting().unwrap(), 0);
    assert!(b.list("sign-in-ended", "p").unwrap().is_empty());
    b.sync(&net, &|| now).unwrap();
    a.sync(&net, &|| now).unwrap();
    assert!(Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap().is_empty());

    // Excluding it, or turning cookies off, and then sharing it again is the way back.
    for off in [false, true] {
        let mut without = choice();
        if off {
            without.kinds.clear();
        } else {
            without.without_sites.insert("*".into(), [SITE.to_owned()].into());
        }
        event(&mut b, Cause::Explicit, &all[0], now);
        b.db().execute("UPDATE cookie_observations SET paused = 1", []).unwrap();
        assert!(!Jar::paused(&b).unwrap().is_empty());
        b.choose(without).unwrap();
        b.choose(choice()).unwrap();
        assert!(Jar::paused(&b).unwrap().is_empty());
    }
}

#[test]
fn use_and_http_only_cookie_match_in_either_order_across_quit() {
    for reverse in [true, false] {
        for delay in [59_999, 60_000] {
            let (net, _, mut b, all) = pair();
            let now = net.0.borrow().now + HOUR;
            let before = b.list("sign-in", "p").unwrap();
            let mut new = all[0].clone();
            new.value = "new person".into();
            let mut events = [Event::Used, Event::Cookie { cause: Cause::Inserted, cookie: new.clone() }];
            if reverse { events.reverse(); }
            for (i, fact) in events.into_iter().enumerate() {
                Jar::new(&mut b, "p").record(SITE, fact, now + i as i64 * delay).unwrap();
                b = reopen(b);
            }
            Jar::new(&mut b, "p").settle(SITE, now + delay).unwrap();
            assert_eq!(b.list("sign-in", "p").unwrap() != before, delay < 60_000);
            let sealed: Vec<u8> = b.db().query_row("SELECT sealed FROM cookie_observations", [], |r| r.get(0)).unwrap();
            assert!(!sealed.windows(new.value.len()).any(|s| s == new.value.as_bytes()));
        }
    }
}

/// A network process can lose its cookie file independently of the
/// listener. Keep the expected edits independently of both stores.
#[test]
fn random_listener_histories() {
    let runs = std::env::var("RUNS").ok().and_then(|n| n.parse().ok()).unwrap_or(300);
    let start = std::env::var("START_SEED").ok().and_then(|n| n.parse().ok()).unwrap_or(0);
    for seed in start..start + runs {
        let mut dice = Dice(seed);
        if Dice(seed).chance(20.) { random_barrier(seed).unwrap_or_else(|why| panic!("seed {seed}: {why}")); }
        let (net, mut a, mut b, all) = pair();
        let refusing = dice.chance(20.);
        let now = net.0.borrow().now + if refusing { 1 } else { HOUR };
        let mut expected = all.clone();
        let mut here = all.clone();
        let clear = !refusing && dice.chance(30.);
        if clear || refusing {
            while !here.is_empty() {
                let c = here.remove(dice.roll(here.len()));
                event(&mut b, if clear { Cause::Explicit } else { Cause::ExpiredOverwrite }, &c, now);
                if dice.chance(50.) { b = reopen(b); }
                b.sync(&net, &|| now).unwrap();
            }
            event(&mut b, Cause::Inserted, &cookie("visitor", 0, 1), now);
        } else {
            for n in 1..=1 + dice.roll(8) {
                let mut c = all[dice.roll(2) + 1].clone();
                if let Some(i) = here.iter().position(|v| v.name == c.name).filter(|_| dice.chance(50.)) {
                    let cause = [Cause::Expired, Cause::Evicted, Cause::Explicit, Cause::ExpiredOverwrite][dice.roll(4)];
                    event(&mut b, cause, &here.remove(i), now);
                    expected.retain(|v| v.name != c.name);
                } else {
                    c.value = format!("1:{n}");
                    event(&mut b, Cause::Inserted, &c, now);
                    for list in [&mut expected, &mut here] {
                        list.retain(|v| v.name != c.name);
                        list.push(c.clone());
                    }
                }
                if dice.chance(50.) { b = reopen(b); }
                if dice.chance(50.) { Jar::new(&mut b, "p").settle(SITE, now).unwrap(); }
            }
            // The file then loses everything, without a single deletion event.
            b = reopen(b);
            let mut jar = Jar::new(&mut b, "p");
            jar.reconcile(&BTreeMap::new(), &BTreeSet::new(), now).unwrap();
            let mut restored = jar.changes_except(&|_| false, &BTreeSet::new(), now).unwrap().remove(0).set;
            restored.sort_by_key(|c| c.name.clone());
            expected.sort_by_key(|c| c.name.clone());
            assert_eq!(restored, expected, "seed {seed}");
        }
        Jar::new(&mut b, "p").settle(SITE, now).unwrap();
        assert_eq!(!Jar::paused(&b).unwrap().is_empty(), refusing, "seed {seed}");
        b.sync(&net, &|| now).unwrap();
        a.sync(&net, &|| now).unwrap();
        let mut remote = all;
        for change in Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap() {
            assert!(!change.clear, "seed {seed}");
            for c in change.set.iter().chain(&change.remove) { remote.retain(|v| v.name != c.name); }
            remote.extend(change.set);
        }
        remote.sort_by_key(|c| c.name.clone());
        assert_eq!(remote, expected, "seed {seed}");
    }
}

#[test]
fn a_listener_event_outlives_the_engine_queue_and_stays_in_its_profile() {
    use tangent_sync::cookies::Journal;
    let dir = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("account");
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let open = || Engine::open(Connection::open(&path).unwrap(), session.clone(), choice()).unwrap();
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let now = net.0.borrow().now;
    let mut e = open();
    e.sync(&net, &|| now).unwrap();
    let journal = Journal::new(&e);
    let writer = journal.writer("local").unwrap();
    let mut c = cookie("session", 1, 1);
    c.rest.insert("http_only".into(), true.into());
    c.value = "private listener value".into();
    let first = writer.append(SITE.into(), Event::Used, now).unwrap();
    let last = writer.append(SITE.into(), Event::Cookie { cause: Cause::Inserted, cookie: c.clone() }, now + 1).unwrap();
    assert_eq!(writer.through().unwrap(), last);
    drop(writer);
    drop(e);
    assert!(!std::fs::read(&path).unwrap().windows(c.value.len()).any(|s| s == c.value.as_bytes()));
    let mut e = open();
    let none = BTreeSet::new();
    assert!(Jar::new(&mut e, "other").replay("elsewhere", last, &none).unwrap().is_empty());
    Jar::new(&mut e, "p").replay("local", first, &none).unwrap();
    assert_eq!(e.waiting(), Ok(0));
    drop(e);
    let mut e = open();
    Jar::new(&mut e, "p").replay("local", last, &none).unwrap();
    assert_eq!(e.list("sign-in", "p").unwrap().len(), 1);
    assert_eq!(e.list("cookie", "p").unwrap()[0].value, Some(serde_json::json!(c)));
    assert!(Jar::new(&mut e, "p").replay("local", last, &none).unwrap().is_empty());
    drop(e);
    std::fs::remove_dir_all(dir).unwrap();
}

/// The commits in the write-ahead log: a frame that ends one has the size of the database.
fn commits(dir: &std::path::Path) -> usize {
    let log = std::fs::read(dir.join("account-wal")).unwrap();
    if log.is_empty() { return 0; }
    let word = |at: usize| u32::from_be_bytes(log[at..at + 4].try_into().unwrap());
    let salts = (word(16), word(20));
    (32..log.len()).step_by(24 + word(8) as usize).filter(|&at| word(at + 4) > 0 && (word(at + 8), word(at + 12)) == salts).count()
}

type Listing = BTreeMap<String, Vec<Cookie>>;

/// `n` sites with two cookies each.
fn two_each(n: usize) -> Listing {
    let of = |i: usize| {
        let domain = format!("site{i:03}.test");
        (domain.clone(), ["session", "token"].map(|name| Cookie { domain: domain.clone(), ..cookie(name, i, 0) }).to_vec())
    };
    (0..n).map(of).collect()
}

fn read_all(e: &mut Engine, sites: &Listing, now: i64) -> Result<(), Error> {
    Jar::new(e, "p").reconcile(sites, &BTreeSet::new(), now)
}

/// What a site has, without the random IDs and the times: its records, its row in `sites`, and whether its inventory is stored.
type Stored = (Vec<String>, Option<(bool, bool)>, bool);

fn stored(e: &Engine) -> BTreeMap<String, Stored> {
    let mut all = BTreeMap::<String, Stored>::new();
    for kind in tangent_sync::cookies::KINDS {
        let arrived: BTreeSet<Key> = e.arrived(&[kind], "p").unwrap().into_iter().map(|c| c.key).collect();
        for c in e.list(kind, "p").unwrap() {
            let value = if *kind == "cookie" { c.value.clone() } else { None };
            all.entry(c.key.part(0).into()).or_default().0.push(format!("{kind} {value:?} {}", arrived.contains(&c.key)));
        }
    }
    for site in all.values_mut() { site.0.sort(); }
    let mut rows = e.db().prepare("SELECT site, sign_in IS NOT NULL, switching FROM sites").unwrap();
    for row in rows.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))).unwrap() {
        let (site, state): (String, _) = row.unwrap();
        all.entry(site).or_default().1 = Some(state);
    }
    let mut rows = e.db().prepare("SELECT site FROM cookie_observations").unwrap();
    for site in rows.query_map([], |r| r.get::<_, String>(0)).unwrap() { all.entry(site.unwrap()).or_default().2 = true; }
    all
}

#[test]
fn a_complete_read_stores_what_changed_with_one_commit_and_nothing_else() {
    let dir = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&dir).unwrap();
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut e = Engine::open(Connection::open(dir.join("account")).unwrap(), session, choice()).unwrap();
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let now = net.0.borrow().now;
    e.sync(&net, &|| now).unwrap();
    let mut sites = two_each(40);
    // Commits and changed rows.
    let cost = |e: &mut Engine, sites: &Listing| {
        e.db().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        let rows = e.db().total_changes();
        read_all(e, sites, now).unwrap();
        (commits(&dir), e.db().total_changes() - rows)
    };
    assert_eq!(cost(&mut e, &sites).0, 1);
    assert_eq!(e.list("sign-in-joined", "p").unwrap().len(), 40);
    assert_eq!(cost(&mut e, &sites), (0, 0));

    // The person cleared this one here, so nothing of it is shared any more. Only its inventory says what it has.
    for c in &sites["site021.test"] {
        Jar::new(&mut e, "p").record("site021.test", Event::Cookie { cause: Cause::Explicit, cookie: c.clone() }, now).unwrap();
    }
    assert_eq!(cost(&mut e, &sites), (1, 1));
    assert_eq!(cost(&mut e, &sites), (0, 0));

    // Every field counts, and so does the order.
    let changes: [fn(&mut Vec<Cookie>); 6] = [
        |c| c[1].value = "new".into(),
        |c| c[1].expires = Some(9_000_000_000_001),
        |c| c[1].rest = [("secure".to_string(), true.into())].into_iter().collect(),
        |c| c[1].partition = "https://top.test".into(),
        |c| c.swap(0, 1),
        |c| c.truncate(1),
    ];
    for (site, most) in [("site020.test", 5), ("site021.test", 1)] {
        for (i, change) in changes.iter().enumerate() {
            change(sites.get_mut(site).unwrap());
            let (commits, rows) = cost(&mut e, &sites);
            assert_eq!(commits, 1, "change {i} of {site}");
            assert!((1..=most).contains(&rows), "change {i} of {site} wrote {rows} rows");
            assert_eq!(cost(&mut e, &sites), (0, 0), "change {i} of {site}");
        }
    }
    // A new site and one that lost its cookies.
    sites.append(&mut two_each(41).split_off("site040.test"));
    sites.remove("site003.test");
    assert_eq!(cost(&mut e, &sites).0, 1);
    assert_eq!(cost(&mut e, &sites), (0, 0));

    // Nothing to store needs no lock.
    let other = Connection::open(dir.join("account")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    read_all(&mut e, &sites, now).unwrap();
    drop((other, e));
    std::fs::remove_dir_all(dir).unwrap();
}

/// An account in a file whose next complete read finds sites that joined, changed, lost a cookie, have an unsent event or are new, more of
/// them than one commit holds.
struct Unread {
    dir: std::path::PathBuf,
    session: Session,
    now: i64,
    sites: Listing,
    file: Vec<u8>,
    before: BTreeMap<String, Stored>,
    after: BTreeMap<String, Stored>,
    /// Of a read that nothing disturbed.
    log: Vec<u8>,
}

impl Unread {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(tangent_sync::new_id());
        std::fs::create_dir(&dir).unwrap();
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        let now = net.0.borrow().now;
        let mut e = Engine::open(Connection::open(dir.join("account")).unwrap(), session.clone(), choice()).unwrap();
        e.sync(&net, &|| now).unwrap();
        read_all(&mut e, &two_each(150), now).unwrap();
        e.sync(&net, &|| now).unwrap();
        let mut sites = two_each(300);
        for i in 0..150 {
            let site = format!("site{i:03}.test");
            let here = sites.get_mut(&site).unwrap();
            match i % 4 {
                0 => here[1].value = "while nobody listened".into(),
                1 => drop(here.pop()),
                2 => {
                    here[1].value = "seen but not sent".into();
                    let event = Event::Cookie { cause: Cause::Inserted, cookie: here[1].clone() };
                    Jar::new(&mut e, "p").record(&site, event, now).unwrap();
                }
                _ => {}
            }
        }
        e.db().execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA wal_autocheckpoint = 0").unwrap();
        let (file, before) = (std::fs::read(dir.join("account")).unwrap(), stored(&e));
        read_all(&mut e, &sites, now).unwrap();
        // 37 sites with an event, 4 rows at most for each. Then 38 with a change and 38 without a cookie, 3 for each, 150 new ones, 2 for each,
        // and their joins, 4 for each. That's 148 rows and 1128, at most 256 at once.
        assert_eq!(commits(&dir), 1 + 5);
        let (log, after) = (std::fs::read(dir.join("account-wal")).unwrap(), stored(&e));
        Self { dir, session, now, sites, file, before, after, log }
    }

    fn folder(&self, log: &[u8]) -> std::path::PathBuf {
        let folder = self.dir.join(tangent_sync::new_id());
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("account"), &self.file).unwrap();
        std::fs::write(folder.join("account-wal"), log).unwrap();
        folder
    }

    fn open(&self, folder: &std::path::Path) -> Engine {
        Engine::open(Connection::open(folder.join("account")).unwrap(), self.session.clone(), choice()).unwrap()
    }

    /// Each site is as it was before the read or as it is after it. Only a new one can have its inventory and not have joined yet.
    /// Returns how many are done.
    fn no_mix(&self, e: &Engine, how: &str) -> usize {
        let now = stored(e);
        let mut done = 0;
        for (site, after) in &self.after {
            let (is, was) = (now.get(site), self.before.get(site));
            done += (is == Some(after)) as usize;
            assert!(is == Some(after) || is == was || was.is_none() && is == Some(&(Vec::new(), None, true)), "{how}: {site} has {is:?}");
        }
        assert!(now.keys().all(|site| self.after.contains_key(site)), "{how}");
        let check: String = e.db().query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok", "{how}");
        done
    }

    /// The next read repairs whatever is left, and the one after it finds nothing to store. So the inventories are right as well.
    fn end_the_same(&self, mut e: Engine, how: &str) {
        read_all(&mut e, &self.sites, self.now).unwrap();
        assert!(stored(&e) == self.after, "{how}");
        let rows = e.db().total_changes();
        read_all(&mut e, &self.sites, self.now).unwrap();
        assert_eq!(e.db().total_changes(), rows, "{how}");
    }
}

impl Drop for Unread {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
}

#[test]
fn a_complete_read_that_loses_the_end_of_its_log_leaves_no_mix() {
    let u = Unread::new();
    let mut dice = Dice(1);
    let mut seen = BTreeSet::new();
    for part in 0..40 {
        // The power goes at any moment, also halfway through a page. What came after it is missing, empty or garbage.
        let cut = if part < 8 { u.log.len() * part / 7 } else { dice.roll(u.log.len()) };
        let mut log = u.log[..cut].to_vec();
        match part % 3 {
            0 => {}
            1 => log.resize(u.log.len(), 0),
            _ => while log.len() < u.log.len() { log.push(dice.roll(256) as u8); },
        }
        let e = u.open(&u.folder(&log));
        let how = format!("after {cut} bytes, {part}");
        seen.insert(u.no_mix(&e, &how));
        u.end_the_same(e, &how);
    }
    assert!(seen.len() > 3, "{seen:?}");
}

/// `KILLS=1000 cargo test --release --test cookies killed`
#[test]
fn a_complete_read_that_is_killed_leaves_no_mix() {
    const NAME: &str = "a_complete_read_that_is_killed_leaves_no_mix";
    if let Ok(folder) = std::env::var("READ_AND_DIE") {
        let folder = std::path::Path::new(&folder);
        let (session, sites, now) = serde_json::from_slice(&std::fs::read(folder.join("read")).unwrap()).unwrap();
        let mut e = Engine::open(Connection::open(folder.join("account")).unwrap(), session, choice()).unwrap();
        // Some are killed while the log goes back into the file.
        e.db().execute_batch("PRAGMA wal_autocheckpoint = 60").unwrap();
        std::fs::write(folder.join("begun"), "").unwrap();
        read_all(&mut e, &sites, now).unwrap();
        std::fs::write(folder.join("done"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
        return;
    }
    let u = Unread::new();
    let start = || {
        let folder = u.folder(&[]);
        std::fs::write(folder.join("read"), serde_json::to_vec(&(&u.session, &u.sites, u.now)).unwrap()).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap()).args([NAME, "--exact"]).env("READ_AND_DIE", &folder)
            .stdout(std::process::Stdio::null()).spawn().unwrap();
        (folder, child)
    };
    let wait = |file: std::path::PathBuf| {
        let from = std::time::Instant::now();
        while !file.exists() {
            assert!(from.elapsed().as_secs() < 60, "the reader did not get to {file:?}");
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        from.elapsed()
    };
    let (folder, mut child) = start();
    wait(folder.join("begun"));
    let whole = wait(folder.join("done"));
    child.kill().unwrap();
    child.wait().unwrap();
    let kills = std::env::var("KILLS").ok().and_then(|n| n.parse().ok()).unwrap_or(12);
    let (mut dice, mut parts) = (Dice(1), BTreeMap::<usize, usize>::new());
    for n in 0..kills {
        let (folder, mut child) = start();
        wait(folder.join("begun"));
        std::thread::sleep(whole.mul_f64(dice.roll(1000) as f64 / 1000.));
        child.kill().unwrap();
        child.wait().unwrap();
        let e = u.open(&folder);
        *parts.entry(u.no_mix(&e, &format!("kill {n}"))).or_default() += 1;
        u.end_the_same(e, &format!("kill {n}"));
        std::fs::remove_dir_all(folder).unwrap();
    }
    println!("sites done after a kill, and how often: {parts:?}");
}

#[test]
fn a_complete_read_that_fails_leaves_each_site_as_it_was_and_the_next_one_repairs_it() {
    let u = Unread::new();
    // One site can't be stored: a known one with a change to send, or a new one. ABORT undoes the statement, ROLLBACK the transaction. As if
    // each site had its own commit, those before it are stored.
    for (site, how, inventories) in [("site100", "ABORT", 150), ("site100", "ROLLBACK", 150), ("site200", "ABORT", 200), ("site200", "ROLLBACK", 200)] {
        let mut e = u.open(&u.folder(&[]));
        e.db().execute_batch(&format!("CREATE TEMP TRIGGER full BEFORE INSERT ON cookie_observations WHEN new.site = '{site}.test'
            BEGIN SELECT RAISE({how}, 'full'); END")).unwrap();
        assert!(read_all(&mut e, &u.sites, u.now).is_err());
        assert!(e.db().is_autocommit());
        let how = format!("{site} {how}");
        u.no_mix(&e, &how);
        let now = stored(&e);
        assert_eq!(now.values().filter(|s| s.2).count(), inventories, "{how}");
        let site = format!("{site}.test");
        assert_eq!(now.get(&site), u.before.get(&site), "{how}");
        // Site 96 is the last changed one before site 100.
        assert_eq!(now["site096.test"], u.after["site096.test"], "{how}");
        e.db().execute_batch("DROP TRIGGER full").unwrap();
        u.end_the_same(e, &how);
    }

    // The disk is full, sooner or later.
    let mut failed = 0;
    for more in [0, 1, 3, 10, 30, 60, 90, 120] {
        let mut e = u.open(&u.folder(&[]));
        let pages: i64 = e.db().query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
        e.db().query_row(&format!("PRAGMA max_page_count = {}", pages + more), [], |_| Ok(())).unwrap();
        failed += read_all(&mut e, &u.sites, u.now).is_err() as usize;
        assert!(e.db().is_autocommit());
        u.no_mix(&e, &format!("{more} pages"));
        e.db().query_row("PRAGMA max_page_count = 1000000", [], |_| Ok(())).unwrap();
        u.end_the_same(e, &format!("{more} pages"));
    }
    assert!(failed > 4, "{failed} of the disks were full");

    // Someone else holds the lock all the time. Nothing at all changes.
    let folder = u.folder(&[]);
    let mut e = u.open(&folder);
    e.db().busy_timeout(std::time::Duration::from_millis(50)).unwrap();
    let other = Connection::open(folder.join("account")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    let rows = e.db().total_changes();
    assert!(read_all(&mut e, &u.sites, u.now).is_err());
    assert!(e.db().is_autocommit());
    assert_eq!(e.db().total_changes(), rows);
    assert!(stored(&e) == u.before);
    drop(other);
    u.end_the_same(e, "locked");

    // An inventory that can't be read. Events of the sites before it still go out.
    let mut e = u.open(&u.folder(&[]));
    let good: Vec<u8> = e.db().query_row("SELECT sealed FROM cookie_observations WHERE site = 'site100.test'", [], |r| r.get(0)).unwrap();
    e.db().execute("UPDATE cookie_observations SET sealed = x'00' WHERE site = 'site100.test'", []).unwrap();
    for _ in 0..2 {
        assert_eq!(read_all(&mut e, &u.sites, u.now), Err(Error::Broken("unreadable cookie inventory")));
        let sent = e.list("cookie", "p").unwrap().iter().filter(|c| c.value.as_ref().unwrap()["value"] == "seen but not sent").count();
        assert_eq!(sent, 25);
    }
    e.db().execute("UPDATE cookie_observations SET sealed = ? WHERE site = 'site100.test'", [good]).unwrap();
    u.end_the_same(e, "unreadable");
}

#[test]
fn a_long_complete_read_lets_the_listener_in() {
    use tangent_sync::cookies::Journal;
    use std::time::{Duration, Instant};
    let dir = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&dir).unwrap();
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut e = Engine::open(Connection::open(dir.join("account")).unwrap(), session, choice()).unwrap();
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let now = net.0.borrow().now;
    e.sync(&net, &|| now).unwrap();
    // A slow disk: each site takes 3 ms more, so the read takes seconds and holds the lock nearly all the time.
    let from = Instant::now();
    e.db().query_row("SELECT length(hex(randomblob(1000000)))", [], |r| r.get::<_, i64>(0)).unwrap();
    let size = (1e6 * 0.003 / from.elapsed().as_secs_f64()) as usize;
    for table in ["cookie_observations", "sites"] {
        e.db().execute_batch(&format!("CREATE TEMP TRIGGER slow_{table} BEFORE INSERT ON {table} BEGIN SELECT length(hex(randomblob({size}))); END")).unwrap();
    }
    let writer = Journal::new(&e).writer("local").unwrap();
    let (asked, waited, ended) = std::thread::scope(|scope| {
        let append = scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let asked = Instant::now();
            writer.append("a.test".into(), Event::Used, now).unwrap();
            (asked, asked.elapsed())
        });
        read_all(&mut e, &two_each(500), now).unwrap();
        let ended = Instant::now();
        let (asked, waited) = append.join().unwrap();
        (asked, waited, ended)
    });
    println!("the append waited {waited:?} of {:?}", ended - asked);
    assert!(asked + waited + Duration::from_millis(300) < ended, "it waited {waited:?}, to the end");
    drop(e);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_barrier_commits_its_events_together_and_keeps_those_before_a_broken_one() {
    use tangent_sync::cookies::Journal;
    let dir = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("account");
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let mut e = Engine::open(Connection::open(&path).unwrap(), session, choice()).unwrap();
    let writer = Journal::new(&e).writer("local").unwrap();
    let none = BTreeSet::new();
    Jar::new(&mut e, "p").replay("local", 0, &none).unwrap();
    let commits = || commits(&dir);
    let append = |n: usize| {
        let c = cookie(&format!("c{n}"), 1, n);
        writer.append(format!("site{}.test", n % 3), Event::Cookie { cause: Cause::Inserted, cookie: c }, 10 + n as i64).unwrap()
    };
    let left = |e: &Engine| e.db().query_row("SELECT count(*) FROM cookie_events", [], |r| r.get::<_, i64>(0)).unwrap();
    e.db().execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    let last = (0..40).map(append).last().unwrap();
    let before = commits();
    assert_eq!(Jar::new(&mut e, "p").replay("local", last, &none).unwrap().len(), 3);
    assert_eq!((commits() - before, left(&e)), (1, 0));

    // One that can't be read stops there, as often as it is tried.
    let broken = (40..44).map(append).last().unwrap();
    e.db().execute("UPDATE cookie_events SET sealed = x'00' WHERE number = ?", [broken]).unwrap();
    let last = append(44);
    for _ in 0..2 {
        assert!(Jar::new(&mut e, "p").replay("local", last, &none).is_err());
        assert_eq!(left(&e), 2);
    }
    e.db().execute("DELETE FROM cookie_events WHERE number = ?", [broken]).unwrap();
    // More than one batch.
    let last = (45..645).map(append).last().unwrap();
    Jar::new(&mut e, "p").replay("local", last, &none).unwrap();
    assert_eq!(left(&e), 0);
    drop((writer, e));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_partial_replacement_cannot_be_published_as_a_new_sign_in() {
    let (net, mut a, mut b, old) = pair();
    let now = net.0.borrow().now + HOUR;
    net.0.borrow_mut().now = now;
    let incoming = fresh(2).into_values().collect::<Vec<_>>();
    sign_in(&mut a, &incoming, now);
    a.sync(&net, &|| now).unwrap();
    b.sync(&net, &|| now).unwrap();
    let before = b.list("sign-in", "p").unwrap();
    assert!(Jar::new(&mut b, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap()[0].clear);
    // The network process wrote only part of the incoming set before quit.
    b = reopen(b);
    let mixed = vec![old[0].clone(), incoming[1].clone()];
    Jar::new(&mut b, "p").reconcile(&BTreeMap::from([(SITE.into(), mixed)]), &BTreeSet::new(), now).unwrap();
    Jar::new(&mut b, "p").record(SITE, Event::Used, now).unwrap();
    let mut token = old[0].clone();
    token.value = "third".into();
    event(&mut b, Cause::Inserted, &token, now);
    assert_eq!(b.list("sign-in", "p").unwrap(), before);
    assert!(Jar::new(&mut b, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap().is_empty());
    assert_eq!(b.waiting().unwrap(), 0);
}

#[test]
fn a_blocked_site_does_not_start_switching() {
    let (net, mut a, mut b, _) = pair();
    let now = net.0.borrow().now + HOUR;
    net.0.borrow_mut().now = now;
    let incoming = fresh(2).into_values().collect::<Vec<_>>();
    sign_in(&mut a, &incoming, now);
    a.sync(&net, &|| now).unwrap();
    b.sync(&net, &|| now).unwrap();
    let blocked = BTreeSet::from([SITE.to_string()]);
    let mut jar = Jar::new(&mut b, "p");
    assert!(jar.changes_except(&|_| true, &blocked, now).unwrap().is_empty());
    let switching: bool = b.db().query_row("SELECT switching FROM sites WHERE profile = 'p' AND site = ?", [SITE], |r| r.get(0)).unwrap();
    assert!(!switching);
    assert!(Jar::new(&mut b, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap()[0].clear);
}

#[test]
fn stopping_or_excluding_drops_pending_listener_events_before_sharing_again() {
    use tangent_sync::cookies::Journal;
    let dir = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&dir).unwrap();
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: vec![] };
    let mut e = Engine::open(Connection::open(dir.join("db")).unwrap(), session, choice()).unwrap();
    let journal = Journal::new(&e);
    let writer = journal.writer("local").unwrap();
    let empty = BTreeSet::new();
    Jar::new(&mut e, "p").replay("local", 0, &empty).unwrap();
    for scope in ["p", "*", "off"] {
        let mut next = choice();
        if scope == "off" {
            next.kinds.clear();
        } else {
            next.without_sites.insert(scope.into(), [SITE.to_owned()].into());
        }
        writer.append(SITE.into(), Event::Used, 10).unwrap();
        writer.append("elsewhere.test".into(), Event::Used, 10).unwrap();
        e.choose(next).unwrap();
        e.choose(choice()).unwrap();
        let touched = Jar::new(&mut e, "p").replay("local", writer.through().unwrap(), &empty).unwrap();
        assert!(!touched.contains(SITE), "{scope}");
        assert_eq!(touched.contains("elsewhere.test"), scope != "off");
    }
    drop(writer);
    drop(e);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_handled_sign_in_does_not_wake_the_listener_on_every_exchange() {
    let (net, _, mut b, _) = pair();
    let now = net.0.borrow().now;
    for _ in 0..2 {
        assert!(b.arrived(tangent_sync::cookies::KINDS, "p").unwrap().is_empty());
        b.sync(&net, &|| now).unwrap();
    }
    assert!(Jar::new(&mut b, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap().is_empty());
}

#[test]
fn a_removal_after_a_gap_cannot_end_a_different_sign_in() {
    for cause in [Cause::ExpiredOverwrite, Cause::Explicit] {
        let (net, mut a, mut b, all) = pair();
        let now = net.0.borrow().now + HOUR;
        // The network process replaced these before reconnect. Only the
        // deletions of the other sign-in arrived before the first full read.
        for mut c in all.clone() {
            c.value = "another account".into();
            event(&mut b, cause, &c, now);
        }
        b = reopen(b);
        let mut jar = Jar::new(&mut b, "p");
        jar.reconcile(&BTreeMap::new(), &BTreeSet::new(), now).unwrap();
        assert!(b.list("sign-in-ended", "p").unwrap().is_empty());
        b.sync(&net, &|| now).unwrap();
        a.sync(&net, &|| now).unwrap();
        assert!(Jar::new(&mut a, "p").changes_except(&|_| true, &BTreeSet::new(), now).unwrap().is_empty());
        let restore = Jar::new(&mut b, "p").changes_except(&|_| false, &BTreeSet::new(), now).unwrap();
        if cause == Cause::Explicit {
            assert!(restore.is_empty());
        } else {
            assert_eq!(restore[0].set.len(), all.len());
        }
    }
}

#[test]
#[ignore = "An older cookie store can roll back the peer after a forced quit until startup recovery is decided"]
fn a_stale_disk_cannot_roll_back_a_site_edit_or_a_confirmed_switch() {
    use tangent_sync::cookies::Journal;
    for switched in [false, true] {
        let (net, mut a, _, old) = pair();
        let now = net.0.borrow().now + HOUR;
        net.0.borrow_mut().now = now;
        let dir = std::env::temp_dir().join(tangent_sync::new_id());
        std::fs::create_dir(&dir).unwrap();
        let session = a.session().clone();
        let open = || Engine::open(Connection::open(dir.join("account")).unwrap(), session.clone(), choice()).unwrap();
        let mut b = open();
        let none = BTreeSet::new();
        let receive = |e: &mut Engine, now| {
            e.sync(&net, &|| now).unwrap();
            let mut jar = Jar::new(e, "p");
            let change = jar.changes_except(&|_| false, &none, now).unwrap().remove(0);
            jar.confirm(&change, now).unwrap();
            change
        };
        receive(&mut b, now);
        if switched {
            sign_in(&mut a, &fresh(2).into_values().collect::<Vec<_>>(), now + 1);
            a.sync(&net, &|| now + 1).unwrap();
            assert!(receive(&mut b, now + 2).clear);
        } else {
            let changed = cookie("token", 1, 1);
            let writer = Journal::new(&b).writer("local").unwrap();
            let n = writer.append(SITE.into(), Event::Cookie { cause: Cause::Inserted, cookie: changed.clone() }, now + 1).unwrap();
            let mut jar = Jar::new(&mut b, "p");
            jar.replay("local", n, &none).unwrap();
            jar.settle(SITE, now + 2).unwrap();
            b.sync(&net, &|| now + 2).unwrap();
            assert_eq!(receive(&mut a, now + 2).set, [changed]);
        }
        drop(b);
        // The store had not yet flushed. Only the old persistent cookies survived.
        let mut b = open();
        let disk = BTreeMap::from([(SITE.into(), old[1..].to_vec())]);
        let mut jar = Jar::new(&mut b, "p");
        jar.reconcile(&disk, &none, now + 10).unwrap();
        let local = jar.changes_except(&|_| true, &none, now + 10).unwrap();
        b.sync(&net, &|| now + 10).unwrap();
        a.sync(&net, &|| now + 10).unwrap();
        let peer = Jar::new(&mut a, "p").changes_except(&|_| true, &none, now + 10).unwrap();
        drop(b);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(peer.is_empty(), "restart changed the peer, switched={switched}");
        assert!(local.is_empty(), "restart changed the site");
    }
}
