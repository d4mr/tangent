//! Archived tabs of two and three browsers on one account. Each has a list like the browser's archive, which only changes through what a person
//! does there and what the comparison asks for.
#[path = "../../client/tests/common/memory.rs"]
mod memory;

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use memory::{DAY, Dice, HOUR, Net, START};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Key, Session};
use tangent_sync_chromium::archived::{Changes, KIND, compare};
use tangent_sync_chromium::{Bridge, Entity, Type, types};

const HOME: &str = "10000000-0000-4000-8000-000000000001";
const SPACE: &str = "20000000-0000-4000-8000-000000000001";
const LATER: &str = "20000000-0000-4000-8000-000000000002";
const ACCOUNT_HOME: &str = "30000000-0000-4000-8000-000000000001";
const ACCOUNT_SPACE: &str = "40000000-0000-4000-8000-000000000001";

struct Account {
    net: Net,
    session: Session,
    now: Rc<Cell<i64>>,
}

struct Mac<'a> {
    account: &'a Account,
    engine: Engine,
    bridge: Bridge,
    list: Vec<Value>,
    /// How far its clock is ahead of the server's.
    ahead: i64,
}

fn choice() -> Choice {
    Choice { kinds: ["profile", "space", "visits-deleted", KIND].map(String::from).into(), ..Default::default() }
}

fn entry(t: Type, name: &str, value: Value) -> Entity {
    let contents = types::write(t, name, &value).unwrap();
    Entity { hash: t.hash(&types::tag(t, name, &contents)), contents, version: -1, time: START, ..Entity::default() }
}

impl Account {
    fn new() -> Self {
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        Self {
            net, now: Rc::new(Cell::new(START)),
            session: Session { account: Bytes([1; 16]), device: Device::new("first"), master: Master::new(1), old: vec![] },
        }
    }

    fn wait(&self, time: i64) {
        self.now.set(self.now.get() + time);
        self.net.0.borrow_mut().now = self.now.get();
    }

    /// A browser that has its profile and first space in the account.
    fn mac(&self) -> Mac<'_> {
        let mut mac = self.new_mac();
        mac.sync();
        for (t, name, value) in [(Type::Profiles, HOME, json!({"title": "Home"})), (Type::Spaces, SPACE, json!({"title": "Study", "profile": HOME}))] {
            mac.join(t, name, value);
        }
        mac.sync();
        mac
    }

    fn new_mac(&self) -> Mac<'_> {
        let session = Session { device: Device::new("mac"), ..self.session.clone() };
        let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice()).unwrap();
        let bridge = Bridge::open(&mut engine, "mac", "1").unwrap();
        Mac { account: self, engine, bridge, list: Vec::new(), ahead: 0 }
    }
}

fn tab(id: &str, archived: i64) -> Value {
    split(&[id], archived)
}

fn split(ids: &[&str], archived: i64) -> Value {
    let pages: Vec<_> = ids.iter().map(|id| json!({"id": id, "url": format!("https://{id}.test/"), "title": id, "at": archived - HOUR})).collect();
    json!({"space": SPACE, "archived": archived, "split": if ids.len() > 1 { json!("stacked") } else { Value::Null },
           "share": if ids.len() > 1 { json!(3750) } else { Value::Null }, "pages": pages})
}

fn ids(tab: &Value) -> Vec<&str> {
    tab["pages"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect()
}

impl Mac<'_> {
    fn now(&self) -> i64 {
        self.account.now.get() + self.ahead
    }

    fn join(&mut self, t: Type, name: &str, value: Value) {
        let now = self.now();
        self.bridge.start(&mut self.engine, "", t, None).unwrap();
        self.bridge.commit(&mut self.engine, "", t, vec![entry(t, name, value)], now).unwrap();
        self.bridge.join(&mut self.engine, &[""], now).unwrap();
        self.bridge.updates(&mut self.engine, "", t).unwrap();
    }

    fn profile(&self) -> String {
        self.bridge.shared(&self.engine, "profile", HOME).unwrap().unwrap()
    }

    fn sync(&mut self) {
        let now = self.now();
        memory::sync(&mut self.engine, &self.account.net, &|| now).unwrap();
    }

    fn compare(&mut self) -> Changes {
        let now = self.now();
        compare(&mut self.engine, &self.bridge, HOME, &self.list, now).unwrap()
    }

    /// What the browser's archive does with an answer, through the same two calls.
    fn apply(&mut self, changes: Changes) {
        for page in changes.remove {
            self.forget(page["id"].as_str().unwrap());
        }
        for tab in changes.add {
            for id in ids(&tab) { self.forget(id); }
            self.list.push(tab);
        }
    }

    fn forget(&mut self, id: &str) {
        for tab in &mut self.list {
            tab["pages"].as_array_mut().unwrap().retain(|p| p["id"] != id);
        }
        self.list.retain(|t| !ids(t).is_empty());
    }

    /// Each change of the list is compared, so the second one confirms what the first one brought.
    fn meet(&mut self) {
        self.sync();
        let changes = self.compare();
        self.apply(changes);
        assert_eq!(self.compare(), Changes::default(), "a second look must find nothing");
        self.sync();
    }

    fn here(&self) -> BTreeSet<String> {
        self.list.iter().flat_map(ids).map(String::from).collect()
    }

    fn sent(&self) -> usize {
        self.account.net.0.borrow().sent.iter().map(Vec::len).sum()
    }
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

#[test]
fn a_tab_archived_here_is_archived_there_and_is_not_sent_back() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    a.list = vec![tab("one", START - 5), split(&["left", "right"], START - 3)];
    a.list[0]["pages"][0]["label"] = json!("Read later");
    a.meet();
    let sent = a.sent();
    b.meet();
    assert_eq!(b.sent(), sent, "what arrived must not go out again");
    assert_eq!(b.here(), set(&["one", "left", "right"]));
    let one = b.list.iter().find(|t| ids(t) == ["one"]).unwrap();
    assert_eq!((&one["archived"], &one["space"]), (&json!(START - 5), &json!(SPACE)));
    assert_eq!(one["pages"][0], json!({"id": "one", "url": "https://one.test/", "title": "one", "label": "Read later", "at": START - 5 - HOUR}));
    let both = b.list.iter().find(|t| ids(t) == ["left", "right"]).unwrap();
    assert_eq!((&both["split"], &both["share"], &both["archived"]), (&json!("stacked"), &json!(3750), &json!(START - 3)));
}

#[test]
fn bringing_it_back_anywhere_removes_it_everywhere() {
    let account = Account::new();
    let (mut a, mut b, mut c) = (account.mac(), account.mac(), account.mac());
    a.list = vec![tab("one", START), tab("two", START), split(&["left", "right"], START)];
    a.meet();
    b.meet();
    c.meet();
    b.forget("one");
    b.forget("left");
    b.meet();
    a.meet();
    assert_eq!(a.here(), set(&["two", "right"]));
    // The one that was away has the most to say, but none of it's new.
    c.meet();
    a.meet();
    b.meet();
    for mac in [&a, &b, &c] {
        assert_eq!(mac.here(), set(&["two", "right"]));
    }
    a.list.clear();
    a.meet();
    b.meet();
    c.meet();
    assert!(b.here().is_empty() && c.here().is_empty());
}

#[test]
fn a_deletion_wins_against_the_same_archived_tab_in_any_order() {
    for deleted_first in [false, true] {
        let account = Account::new();
        let (mut a, mut b) = (account.mac(), account.mac());
        // Both have it from before, for example from a copied profile.
        a.list = vec![tab("one", START)];
        b.list = vec![tab("one", START)];
        a.compare();
        b.compare();
        account.wait(HOUR);
        // Away from the network one of them clears it.
        b.forget("one");
        b.compare();
        for _ in 0..2 {
            if deleted_first { b.meet(); a.meet(); } else { a.meet(); b.meet(); }
        }
        assert!(a.here().is_empty() && b.here().is_empty(), "{deleted_first}");
        // The same tab, archived once more after that.
        account.wait(HOUR);
        a.list = vec![tab("one", START + 2 * HOUR)];
        a.meet();
        b.meet();
        assert_eq!(b.list[0]["archived"], json!(START + 2 * HOUR));
    }
}

#[test]
fn a_deletion_is_only_about_what_was_there() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    a.list = vec![tab("one", START)];
    a.meet();
    b.meet();
    // Both are away. One archives the same tab again, and later the other one removes what it still has from before.
    account.wait(HOUR);
    a.list = vec![tab("one", START + HOUR)];
    a.compare();
    account.wait(HOUR);
    b.list.clear();
    b.compare();
    b.sync();
    a.meet();
    b.meet();
    for mac in [&a, &b] {
        assert_eq!(mac.list.iter().map(|t| &t["archived"]).collect::<Vec<_>>(), [START + HOUR]);
    }
}

#[test]
fn nothing_is_compared_until_the_account_was_read() {
    let account = Account::new();
    let mut a = account.mac();
    a.list = vec![tab("one", START)];
    a.meet();
    account.wait(31 * DAY); // off for so long that it has to read everything
    a.list.clear();
    let changes = a.compare();
    assert!(changes.waiting != Default::default() && changes.add.is_empty());
    assert_eq!(a.engine.list(KIND, &a.profile()).unwrap().len(), 1);
    a.meet();
    assert!(a.engine.list(KIND, &a.profile()).unwrap().is_empty());
}

#[test]
fn joining_brings_both_lists_together() {
    let account = Account::new();
    let mut a = account.mac();
    a.list = vec![tab("old", START - 20 * DAY), tab("gone", START - DAY)];
    a.meet();
    a.forget("gone");
    a.meet();
    // This one had its own before, and one that was removed elsewhere.
    let mut b = account.mac();
    b.list = vec![tab("own", START - 2 * DAY), tab("gone", START - DAY)];
    b.meet();
    a.meet();
    assert_eq!(a.here(), set(&["old", "own"]));
    assert_eq!(b.here(), set(&["old", "own"]));
}

#[test]
fn clearing_history_covers_a_tab_that_arrives_later() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    a.list = vec![tab("early", START), tab("late", START + 3 * HOUR)];
    a.compare(); // offline
    let key = Key::new("visits-deleted", &b.profile(), "clear");
    b.engine.edit(key, json!({"from": START - 2 * HOUR, "to": START}), START).unwrap();
    b.sync();
    a.sync();
    let changes = a.compare();
    assert_eq!(changes.remove, [json!({"id": "early", "archived": START})], "without waiting for anyone else");
    b.meet();
    assert_eq!(b.here(), set(&["late"]), "b never shows what was cleared");
    a.meet();
    assert_eq!(a.here(), set(&["late"]));
    // One that wasn't in the account yet.
    a.list.push(tab("another", START + HOUR / 2));
    let sent = a.sent();
    let changes = a.compare();
    assert_eq!(changes.remove.len(), 1);
    a.apply(changes);
    a.meet();
    assert_eq!(a.sent(), sent);
}

#[test]
fn a_lost_list_comes_back_and_deletes_nothing() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    a.list = vec![tab("one", START), split(&["left", "right"], START)];
    a.meet();
    b.meet();
    // Its file was damaged. The browser says so when it opens the archive.
    b.list.clear();
    let home = b.profile();
    b.engine.arrive_again(KIND, &home).unwrap();
    b.meet();
    a.meet();
    assert_eq!(b.here(), set(&["one", "left", "right"]));
    assert_eq!(a.here(), b.here());
}

#[test]
fn it_waits_for_its_space_and_its_profile() {
    let account = Account::new();
    let mut a = account.mac();
    let mut b = account.mac();
    // A space of a that the account doesn't have yet.
    a.list = vec![tab("one", START)];
    a.list[0]["space"] = json!(LATER);
    let changes = a.compare();
    assert!(changes.waiting != Default::default() && changes.add.is_empty() && changes.remove.is_empty());
    assert!(a.engine.list(KIND, &a.profile()).unwrap().is_empty());
    // One of the account that b doesn't have yet.
    a.engine.edit(Key::new("space", "", ACCOUNT_SPACE), json!({"title": "Work", "profile": a.profile()}), START).unwrap();
    let value = json!({"url": "https://two.test/", "title": "two", "at": START, "space": ACCOUNT_SPACE});
    a.engine.edit(Key::new(KIND, &a.profile(), "two"), value, START).unwrap();
    a.sync();
    b.sync();
    for _ in 0..2 {
        let changes = b.compare();
        assert!(changes.waiting != Default::default() && changes.add.is_empty());
    }
    assert!(b.engine.has_arrived_for(KIND, &b.profile()).unwrap());
    // It never comes, because it's deleted. The tab is still there, like that of any deleted space.
    a.engine.delete(Key::new("space", "", ACCOUNT_SPACE), START + 1).unwrap();
    a.sync();
    b.sync();
    let changes = b.compare();
    assert_eq!(changes.add[0]["space"], "");
    b.apply(changes);
    b.compare();
    assert!(!b.engine.has_arrived_for(KIND, &b.profile()).unwrap());

    // A browser whose profile hasn't joined offers and removes nothing.
    let mut c = account.new_mac();
    c.sync();
    c.list = vec![tab("three", START)];
    let changes = c.compare();
    assert!(changes.waiting != Default::default() && changes.add.is_empty() && changes.remove.is_empty());
    assert!(c.engine.list(KIND, ACCOUNT_HOME).unwrap().is_empty());
}

#[test]
fn a_tab_of_a_space_that_is_gone_arrives_without_one() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    a.list = vec![tab("one", START)];
    a.list[0]["space"] = json!("");
    a.meet();
    b.meet();
    assert_eq!(b.list[0]["space"], "");
}

#[test]
fn only_addresses_that_may_leave_the_mac_do() {
    let account = Account::new();
    let mut a = account.mac();
    a.list = vec![tab("file", START), tab("login", START), tab("extension", START), split(&["popup", "page"], START)];
    for (i, url) in ["file:///x", "https://user:secret@example.test/", "chrome-extension://abc/x.html"].iter().enumerate() {
        a.list[i]["pages"][0]["url"] = json!(url);
    }
    a.list[3]["pages"][0]["popup"] = json!(true);
    a.meet();
    let names: Vec<_> = a.engine.list(KIND, &a.profile()).unwrap().into_iter().map(|c| c.key.name).collect();
    assert_eq!(names, ["page"]);
    assert_eq!(a.list.len(), 4, "they stay archived here");
}

#[test]
fn a_clock_that_is_ahead_does_not_send_twice() {
    let account = Account::new();
    let (mut a, mut b) = (account.mac(), account.mac());
    for ahead in [2_000, 5 * HOUR] {
        a.ahead = ahead;
        a.sync();
        a.list = vec![tab(&format!("by{ahead}"), a.now())];
        a.meet();
        let sent = a.sent();
        account.wait(10_000);
        a.meet();
        assert_eq!(a.sent(), sent, "{ahead}");
        b.meet();
        assert_eq!(b.here(), a.here());
        a.list.clear();
        a.meet();
        b.meet();
        assert!(b.here().is_empty());
    }
}

#[test]
fn what_is_too_old_is_not_sent_again() {
    let account = Account::new();
    let mut a = account.mac();
    a.list = vec![tab("one", START - 89 * DAY)];
    a.meet();
    let sent = a.sent();
    account.wait(2 * DAY);
    for _ in 0..2 {
        a.sync();
        a.compare();
        a.sync();
        a.list.clear(); // by itself, but a bit later
    }
    assert_eq!(a.sent(), sent);
}

/// What the plan says about costs. Contents are padded, so a longer address or title often costs nothing.
#[test]
fn an_archived_tab_is_a_small_upload() {
    let account = Account::new();
    let mut a = account.mac();
    let size = |a: &Mac| serde_json::to_string(a.account.net.0.borrow().sent.last().unwrap()).unwrap().len();
    let id = "50000000-0000-4000-8000-000000000001";
    a.list = vec![tab(id, START)];
    a.list[0]["pages"][0]["url"] = json!("https://www.example.test/articles/2026/12/a-walk-along-the-river-in-winter");
    a.list[0]["pages"][0]["title"] = json!("A walk along the river in winter - The Example");
    a.meet();
    let archived = size(&a);
    a.list.clear();
    a.meet();
    let deleted = size(&a);
    println!("archived: {archived} bytes, brought back: {deleted} bytes");
    assert!(archived < 1000 && deleted < 1000);
}

/// Each tab is archived once and may be removed once, on any device and with any delay. Nothing that was removed is ever there again, and
/// nothing else is ever missing.
#[test]
fn random_archives() {
    let runs: u64 = std::env::var("RUNS").map_or(300, |r| r.parse().unwrap());
    let start: u64 = std::env::var("START_SEED").map_or(0, |r| r.parse().unwrap());
    for seed in std::env::var("SEED").map_or(start..start + runs, |s| { let s = s.parse().unwrap(); s..s + 1 }) {
        let mut dice = Dice(seed);
        let account = Account::new();
        let mut macs = vec![account.mac(), account.mac(), account.mac()];
        let (mut all, mut removed) = (BTreeSet::new(), BTreeSet::new());
        let mut removed_here = [const { BTreeSet::new() }; 3];
        for step in 0..30 {
            account.wait(1 + dice.roll(HOUR as usize) as i64);
            let i = dice.roll(3);
            let mac = &mut macs[i];
            match dice.roll(5) {
                0 | 1 => {
                    let names: Vec<_> = (0..1 + dice.roll(3)).map(|n| format!("t{step}x{n}")).collect();
                    mac.list.push(split(&names.iter().map(String::as_str).collect::<Vec<_>>(), mac.now()));
                    all.extend(names);
                    mac.compare();
                }
                2 => {
                    let here: Vec<_> = mac.here().into_iter().collect();
                    if !here.is_empty() {
                        let id = here[dice.roll(here.len())].clone();
                        mac.forget(&id);
                        mac.compare();
                        removed_here[i].insert(id.clone());
                        removed.insert(id);
                    }
                }
                _ => {
                    mac.sync();
                    let changes = mac.compare();
                    if dice.chance(80.0) { // or it ended before that
                        mac.apply(changes);
                        mac.compare();
                    }
                }
            }
            for (mac, removed) in macs.iter().zip(&removed_here) {
                assert!(mac.here().is_disjoint(removed), "seed {seed} step {step}: it's back");
            }
        }
        for _ in 0..3 {
            for mac in &mut macs { mac.meet(); }
        }
        let left: BTreeSet<String> = all.difference(&removed).cloned().collect();
        for mac in &macs {
            assert_eq!(mac.here(), left, "seed {seed}");
        }
    }
}
