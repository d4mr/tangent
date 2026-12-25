//! Going back to earlier moments, after random histories of two devices.
//!     RUNS=10000 cargo test --release --test history
//!     SEED=7 cargo test --release --test history      repeats one history

mod common;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use common::{DAY, Dice, HOUR, Net};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::history::{History, together};
use tangent_sync::wire::{Answer, Bytes, NoAnswer};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Key, Progress, Session, Transport};

const KINDS: [&str; 5] = ["profile", "space", "item", "password", "visit"];
type State = BTreeMap<Key, Value>;

fn session(number: u32) -> Session {
    serde_json::from_value(json!({
        "account": Bytes::<16>(random()), "device": Device::new("Mac"), "master": Master::new(number), "old": [],
    }))
    .unwrap()
}

/// What doesn't end by itself.
fn state(e: &Engine) -> State {
    let lists = KINDS[..4].iter().flat_map(|k| ["", "p"].into_iter().flat_map(|p| e.list(k, p).unwrap()));
    lists.map(|c| (c.key, c.value.unwrap())).collect()
}

fn sync(e: &mut Engine, net: &Net) {
    for _ in 0..1000 {
        if common::sync(e, net, &|| net.0.borrow().now).is_ok() {
            return;
        }
    }
    panic!("it never finishes");
}

fn one(seed: u64) -> Result<(), String> {
    let mut dice = Dice(seed);
    let net = Net::new(1, seed + 1_000_000);
    let first = session(1);
    let open = |s: &Session| {
        let choice = Choice { kinds: KINDS.map(String::from).into(), ..Default::default() };
        Engine::open(Connection::open_in_memory().unwrap(), s.clone(), choice).unwrap()
    };
    let mut macs = [open(&first), open(&first)];
    macs[0].edit(Key::new("profile", "", "kept"), json!({"n": 0}), net.0.borrow().now).unwrap(); // there's always one
    macs.iter_mut().for_each(|e| sync(e, &net));
    let mut moments: Vec<(i64, State)> = Vec::new();
    for step in 0..60 {
        let most = if dice.chance(30.0) { 3 * DAY } else { HOUR };
        net.0.borrow_mut().now += 1 + dice.roll(most as usize) as i64;
        let (who, now) = (dice.roll(2), net.0.borrow().now);
        for _ in 0..dice.roll(6) {
            let kind = KINDS[dice.roll(KINDS.len())];
            let key = Key::new(kind, if matches!(kind, "password" | "visit") { "p" } else { "" }, &dice.roll(5).to_string());
            let parent = ["space:", "item:"][dice.roll(2)].to_string() + &dice.roll(5).to_string();
            let value = json!({"n": step, "parent": parent, "profile": dice.roll(5).to_string()});
            if dice.chance(35.0) { macs[who].delete(key, now).unwrap() } else { macs[who].edit(key, value, now).unwrap() }
        }
        if dice.chance(20.0) {
            net.0.borrow_mut().merge();
        }
        if dice.chance(2.0) {
            sync(&mut macs[who], &net);
            if let Ok(next) = macs[who].replace_master_key(&net, &|| now, |_| json!({})) {
                macs = [open(&next), open(&next)];
                macs.iter_mut().for_each(|e| sync(e, &net));
            } else if net.0.borrow().store.key != macs[who].session().master.number {
                return Ok(()); // It switched, but the answer got lost. The password opens the new key, which this test doesn't have.
            }
        }
        if dice.chance(80.0) {
            sync(&mut macs[who], &net);
            moments.push((now, state(&macs[who])));
        }
    }
    net.0.borrow_mut().now += 1;
    (0..3).for_each(|i| sync(&mut macs[i % 2], &net));
    let now = net.0.borrow().now;
    let history = loop {
        match History::read(&net, macs[0].session()) {
            Ok(history) => break history,
            Err(Error::Later(_)) => {}
            Err(why) => return Err(format!("{why:?}")),
        }
    };
    if history.since() < now - 30 * DAY || history.since() > now {
        return Err("it goes back too far, or not at all".into());
    }
    if history.moments().iter().any(|m| m.at <= history.since() || m.at > now || m.changed + m.deleted == 0) {
        return Err("a moment when nothing happened".into());
    }

    for (at, then) in &moments {
        let found = macs[0].compare(&history, *at);
        if *at < history.since() {
            found.err().ok_or("it went back further than it can")?;
            continue;
        }
        let (found, current) = (found.unwrap(), state(&macs[0]));
        for d in &found {
            if (d.then.as_ref(), d.now.as_ref()) != (then.get(&d.key), current.get(&d.key)) || d.then == d.now {
                return Err(format!("{at}: {d:?} isn't a difference"));
            }
        }
        let different = then.iter().filter(|(k, v)| current.get(k) != Some(v)).count() + current.keys().filter(|k| !then.contains_key(k)).count();
        if found.len() != different {
            return Err(format!("{at}: {} of {different} differences", found.len()));
        }
    }

    // Back to one of them: all of it, or a part with what belongs to it.
    let possible: Vec<_> = moments.iter().filter(|(at, _)| *at >= history.since()).collect();
    if possible.is_empty() {
        return Ok(());
    }
    let (at, then) = possible[dice.roll(possible.len())];
    let found = macs[0].compare(&history, *at).unwrap();
    let all = dice.chance(50.0);
    let chosen: Vec<Key> = found.iter().filter(|_| all || dice.chance(30.0)).map(|d| d.key.clone()).collect();
    let back = together(&found, &chosen);
    if back.iter().any(|(key, value)| value.as_ref() != then.get(key)) {
        return Err("something comes back as something else".into());
    }
    if chosen.iter().any(|k| !back.iter().any(|(b, _)| b == k)) {
        return Err("something that was chosen is missing".into());
    }

    // Deleted profiles and spaces get new IDs, and what was in a deleted profile is in the new one, or else in the first.
    let mut expected = state(&macs[0]);
    let deleted = |kind: &str, name: &str| macs[0].get(&Key::new(kind, "", name)).unwrap().is_some_and(|c| c.deleted);
    let first = expected.keys().find(|k| k.kind == "profile").unwrap().name.clone();
    let was_deleted: Vec<bool> = back.iter().map(|(key, _)| deleted(&key.kind, &key.name)).collect();
    let dead: Vec<String> = (0..5).map(|n| n.to_string()).filter(|n| deleted("profile", n)).collect();
    let names = macs[0].put_back(back.clone(), now).unwrap();
    let mut new: HashMap<Key, String> = HashMap::new();
    for (((key, value), name), was_deleted) in back.iter().zip(&names).zip(was_deleted) {
        let comes_back = value.is_some() && was_deleted && matches!(key.kind.as_str(), "profile" | "space");
        if comes_back == (key.name == name.name) {
            return Err(format!("{key:?} is now {name:?}"));
        }
        new.insert(key.clone(), name.name.clone());
    }
    for ((key, value), name) in back.iter().zip(&names) {
        let Some(mut value) = value.clone() else {
            expected.remove(key);
            continue;
        };
        if matches!(key.kind.as_str(), "space" | "item") {
            let profile = value["profile"].as_str().unwrap().to_string();
            let home = if dead.contains(&profile) { new.get(&Key::new("profile", "", &profile)).unwrap_or(&first) } else { &profile };
            value["profile"] = json!(home);
            if let Some(space) = value["parent"].as_str().unwrap().strip_prefix("space:").and_then(|s| new.get(&Key::new("space", "", s))) {
                value["parent"] = json!(format!("space:{space}"));
            }
        }
        expected.insert(name.clone(), value);
    }
    let numbers = |state: &State| {
        let mut all: Vec<String> = state.iter().map(|(key, value)| format!("{} {}", key.kind, value["n"])).collect();
        all.sort();
        all
    };
    if all && numbers(&expected) != numbers(then) {
        return Err("not everything is back".into());
    }
    let arrived: Vec<Key> = ["", "p"].iter().flat_map(|p| macs[0].arrived(&KINDS, p).unwrap()).map(|c| c.key).collect();
    if names.iter().any(|key| !arrived.contains(key)) {
        return Err("the browser isn't told".into());
    }
    macs.iter_mut().for_each(|e| sync(e, &net));
    if macs.iter().any(|e| state(e) != expected) {
        return Err(format!("going back to {at} doesn't reach every device"));
    }
    Ok(())
}

#[test]
fn every_moment_can_be_brought_back() {
    let number = |name| std::env::var(name).ok().and_then(|r| r.parse::<u64>().ok());
    let first = number("START_SEED").unwrap_or(0);
    let seeds = number("SEED").map_or(first..first + number("RUNS").unwrap_or(1000), |s| s..s + 1);
    let (mut wrong, count) = (0, seeds.end - seeds.start);
    for seed in seeds {
        if let Err(why) = one(seed) {
            wrong += 1;
            if wrong <= 5 {
                println!("{seed}: {why}");
            }
        }
    }
    assert_eq!(wrong, 0, "of {count} histories");
}

/// Every kind in section 8, and whether it can be brought back.
const ALL_KINDS: [(&str, bool); 26] = [
    ("profile", true), ("space", true), ("item", true), ("password", true), ("passkey", true), ("address", true), ("card", true), ("iban", true),
    ("setting", true), ("site-setting", true), ("search", true), ("permission", true), ("word", true), ("extension", true), ("extension-sites", true),
    ("extension-data", true), ("device", false), ("form", false), ("tabs", false), ("archived", false), ("visit", false), ("visits-deleted", false),
    ("sign-in", false), ("sign-in-joined", false), ("sign-in-ended", false), ("cookie", false),
];

/// One of each kind was changed since the moment, one deleted, one added, and one left alone.
fn with_all_kinds() -> (Engine, History, i64) {
    let net = Net::new(1, 0);
    net.0.borrow_mut().faults = false;
    let choice = Choice { kinds: ALL_KINDS.map(|(kind, _)| kind.into()).into(), ..Default::default() };
    let mut mac = Engine::open(Connection::open_in_memory().unwrap(), session(1), choice).unwrap();
    let moment = net.0.borrow().now;
    for name in ["changed", "deleted", "same"] {
        ALL_KINDS.iter().for_each(|(kind, _)| mac.edit(Key::new(kind, "", name), json!({"n": 1}), moment).unwrap());
    }
    sync(&mut mac, &net);
    net.0.borrow_mut().now += HOUR;
    for (kind, _) in ALL_KINDS {
        mac.edit(Key::new(kind, "", "changed"), json!({"n": 2}), moment + HOUR).unwrap();
        mac.delete(Key::new(kind, "", "deleted"), moment + HOUR).unwrap();
        mac.edit(Key::new(kind, "", "added"), json!({"n": 3}), moment + HOUR).unwrap();
    }
    sync(&mut mac, &net);
    let history = History::read(&net, mac.session()).unwrap();
    (mac, history, moment)
}

#[test]
fn a_moment_has_every_lasting_kind_that_this_device_syncs() {
    let (mut mac, history, moment) = with_all_kinds();
    let check = |mac: &Engine, without: &[&str]| {
        let mut expected = Vec::new();
        for (kind, _) in ALL_KINDS.iter().filter(|(kind, lasts)| *lasts && !without.contains(kind)) {
            for (name, then, now) in [("added", None, Some(3)), ("changed", Some(1), Some(2)), ("deleted", Some(1), None)] {
                let value = |n: Option<i32>| n.map(|n| json!({"n": n}));
                expected.push((Key::new(kind, "", name), value(then), value(now)));
            }
        }
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        let mut found: Vec<_> = mac.compare(&history, moment).unwrap().into_iter().map(|d| (d.key, d.then, d.now)).collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(found, expected, "without {without:?}");
    };
    check(&mac, &[]);
    let without = ["password", "setting"];
    let kinds = ALL_KINDS.iter().map(|(kind, _)| *kind).filter(|kind| !without.contains(kind)).map(String::from).collect();
    mac.choose(Choice { kinds, ..Default::default() }).unwrap();
    check(&mac, &without);
    mac.choose(Choice::default()).unwrap();
    assert_eq!(mac.compare(&history, moment), Ok(vec![]));
}

#[test]
fn only_what_can_come_back_has_to_be_readable_to_compare() {
    let (mac, history, moment) = with_all_kinds();
    let found = mac.compare(&history, moment).unwrap();
    let must_read = || mac.must_read_everything(moment + HOUR).unwrap();
    let spoil = |kind: &str| {
        let id = Key::new(kind, "", "same").id(&mac.session().master);
        assert_eq!(mac.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [id.0]), Ok(1));
    };
    for (kind, _) in ALL_KINDS.iter().filter(|(_, lasts)| !lasts) {
        spoil(kind);
        assert_eq!(mac.compare(&history, moment).as_ref(), Ok(&found), "{kind}");
    }
    assert!(!must_read());
    spoil("password");
    assert_eq!(mac.compare(&history, moment), Err(Error::Unreadable));
    assert!(must_read());
}

/// Two devices with the same account, and the time.
/// On an account with nothing in it.
fn new() -> ([Engine; 2], Net) {
    let (session, net) = (session(1), Net::new(1, 0));
    net.0.borrow_mut().faults = false;
    let kinds = || KINDS.into_iter().chain(["address", "card", "iban", "search"]).map(String::from).collect();
    let open = || Engine::open(Connection::open_in_memory().unwrap(), session.clone(), Choice { kinds: kinds(), ..Default::default() }).unwrap();
    ([open(), open()], net)
}

fn two() -> ([Engine; 2], Net) {
    let (mut macs, net) = new();
    let now = net.0.borrow().now;
    macs[0].edit(Key::new("profile", "", "first"), json!({"title": "First"}), now).unwrap();
    macs[0].edit(Key::new("profile", "", "gone"), json!({"title": "Gone"}), now).unwrap();
    macs.iter_mut().for_each(|e| sync(e, &net));
    net.0.borrow_mut().now += HOUR;
    (macs, net)
}

fn reopened(e: Engine) -> Engine {
    let (session, choice) = (e.session().clone(), e.choice().clone());
    Engine::open(e.close(), session, choice).unwrap()
}

#[test]
fn what_was_added_to_a_deleted_profile_can_be_kept() {
    let ([mut a, mut b], net) = two();
    let (now, password) = (net.0.borrow().now, |profile: &str| Key::new("password", profile, "site"));
    a.delete(Key::new("profile", "", "gone"), now).unwrap();
    sync(&mut a, &net);
    b.edit(password("gone"), json!({"password": "x"}), now + 1).unwrap();
    sync(&mut b, &net);
    assert!(b.list("password", "gone").unwrap().is_empty());
    assert_eq!(b.lost_edits().unwrap()[0].value, Some(json!({"password": "x"})));
    // The browser didn't know yet, or still had it open.
    b.edit(password("gone"), json!({"password": "y"}), now + 2).unwrap();
    b.edit(password("gone"), json!({"password": "y"}), now + 3).unwrap();
    b.join(vec![(Key::new("password", "gone", "other"), json!({"password": "z"}), 0)], now + 4).unwrap();
    assert!(b.get(&password("gone")).unwrap().unwrap().deleted, "nothing new gets into it");
    let mut b = reopened(b);

    let lost: Vec<_> = b.lost_edits().unwrap().into_iter().map(|c| (c.key, c.value)).collect();
    let other = |profile: &str| Key::new("password", profile, "other");
    assert_eq!(lost, [(password("gone"), Some(json!({"password": "y"}))), (other("gone"), Some(json!({"password": "z"})))]);
    assert_eq!(b.put_back(lost, now + 5).unwrap(), [password("first"), other("first")]);
    assert!(b.lost_edits().unwrap().is_empty());
    [&mut b, &mut a].into_iter().for_each(|e| sync(e, &net));
    assert_eq!(a.get(&password("first")).unwrap().unwrap().value, Some(json!({"password": "y"})));
    assert_eq!(a.get(&other("first")).unwrap().unwrap().value, Some(json!({"password": "z"})));
}

#[test]
fn what_joining_replaced_can_be_kept() {
    // Once with the account's version here before this device joins, and once after.
    for first in [true, false] {
        let ([mut a, mut b], net) = two();
        let now = net.0.borrow().now;
        let icon = |icon: &str| json!({"title": "S", "profile": "first", "icon": icon});
        let bookmark = |title: &str, order: &str| json!({"type": "bookmark", "title": title, "url": "u", "parent": "bar", "profile": "first", "order": order});
        let own = |icon: Value, order: &str| {
            let item = |name: &str, order: &str| (Key::new("item", "", name), bookmark(name, order), 0);
            vec![(Key::new("space", "", "s"), icon, 0), item("moved", order), item("named", "a")]
        };
        sync(&mut a, &net);
        sync(&mut b, &net);
        let names = a.join(own(icon("x"), "a"), now).unwrap();
        let [space, _, named] = &names[..] else { panic!() };
        sync(&mut a, &net);
        a.edit(named.clone(), bookmark("theirs", "a"), now + 1).unwrap();
        sync(&mut a, &net);
        let mut mine = own(icon("y"), "b");
        if first {
            sync(&mut b, &net);
            mine[2].0 = named.clone(); // it has been in this account before
        }
        assert_eq!(b.join(mine, now).unwrap(), names);
        sync(&mut b, &net);
        assert_eq!(b.get(space).unwrap().unwrap().value, Some(icon("x")));
        let mut b = reopened(b);
        let mut lost: Vec<_> = b.lost_edits().unwrap().into_iter().map(|c| (c.key, c.value)).collect();
        lost.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(lost, [(named.clone(), Some(bookmark("named", "a"))), (space.clone(), Some(icon("y")))], "{first}");
        b.put_back(lost, now + 2).unwrap();
        [&mut b, &mut a].into_iter().for_each(|e| sync(e, &net));
        assert_eq!(a.get(space).unwrap().unwrap().value, Some(icon("y")));
        assert_eq!(a.get(named).unwrap().unwrap().value, Some(bookmark("named", "a")));
    }
}

#[test]
fn a_device_that_still_has_a_deleted_profile_joins_with_a_new_one() {
    let ([mut a, mut b], net) = two();
    let now = net.0.borrow().now;
    a.edit(Key::new("profile", "", "second"), json!({"title": "Second"}), now).unwrap(); // with only one, that would be the same as theirs
    a.edit(Key::new("space", "", "space"), json!({"title": "Space", "profile": "gone"}), now).unwrap();
    a.delete(Key::new("space", "", "space"), now + 1).unwrap();
    a.delete(Key::new("profile", "", "gone"), now + 1).unwrap();
    [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
    let own = |profile: &str, space: &str, link: &str| {
        vec![
            (Key::new("profile", "", profile), json!({"title": "Mine"}), 0),
            (Key::new("space", "", space), json!({"title": "Space", "profile": profile}), 0),
            (Key::new("item", "", link), json!({"type": "link", "title": "a", "parent": format!("space:{space}"), "profile": profile}), 0),
            (Key::new("password", profile, "site"), json!({"password": "x"}), 0),
        ]
    };
    let mut last = ["gone", "space", "link"].map(String::from);
    // The second time they have IDs that joining gave them.
    for _ in 0..2 {
        let names = b.join(own(&last[0], &last[1], &last[2]), now).unwrap();
        [&mut b, &mut a].into_iter().for_each(|e| sync(e, &net));
        let (profile, space) = (&names[0].name, &names[1].name);
        assert!(*profile != last[0] && *space != last[1]);
        assert_eq!(a.list("profile", "").unwrap().len(), 3);
        assert_eq!(a.get(&names[1]).unwrap().unwrap().value.unwrap()["profile"], *profile);
        assert_eq!(a.get(&names[2]).unwrap().unwrap().value.unwrap()["parent"], format!("space:{space}"));
        assert_eq!(a.list("password", profile).unwrap().len(), 1);
        last = [0, 1, 2].map(|i| names[i].name.clone());
        for key in names[..3].iter().rev() {
            a.delete(key.clone(), now + 2).unwrap();
        }
        [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
    }
}

/// Both have read an account with nothing in it, and neither has uploaded anything.
#[test]
fn two_devices_that_join_at_once_make_one_of_everything() {
    for (title, apart) in [("Home", false), ("Work", false), ("Home", true)] {
        let ([mut a, mut b], net) = new();
        let now = net.0.borrow().now;
        [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
        let own = |id: &str, title: &str| {
            let n = |s: &str| format!("{s}-{id}");
            let item = |name: &str, parent: String| {
                (Key::new("item", "", &n(name)), json!({"type": "link", "title": name, "url": "u", "parent": parent, "profile": n("p")}), 0)
            };
            vec![
                (Key::new("profile", "", &n("p")), json!({"title": title}), 0),
                (Key::new("space", "", &n("s")), json!({"title": "S", "profile": n("p")}), 0),
                item("x", format!("space:{}", n("s"))),
                item("y", "bar".into()),
                (Key::new("card", &n("p"), &n("c")), json!({"number": "4242"}), 0),
                (Key::new("password", &n("p"), "site"), json!({"password": "x"}), 0),
            ]
        };
        let one = a.join(own("a", "Home"), now).unwrap();
        let other = b.join(own("b", title), now).unwrap();
        assert_eq!(one, other);
        if apart {
            // The first one changes some of it before the other is heard of again.
            sync(&mut a, &net);
            a.edit(one[2].clone(), json!({"title": "new"}), now + 5).unwrap();
        }
        for _ in 0..2 {
            [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
        }
        let profile = one[0].name.as_str();
        for e in [&a, &b] {
            let count = |kind: &str, profile: &str| e.list(kind, profile).unwrap().len();
            let all = [count("profile", ""), count("space", ""), count("item", ""), count("card", profile), count("password", profile)];
            assert_eq!(all, [1, 1, 2, 1, 1], "{title} {apart}");
            assert_eq!(e.get(&one[2]).unwrap().unwrap().value.unwrap()["title"], if apart { "new" } else { "x" });
        }
    }
}

#[test]
fn deleting_a_profile_asks_nothing_more() {
    let ([mut a, _], net) = two();
    let now = net.0.borrow().now;
    (0..50).for_each(|i| a.edit(Key::new("password", "gone", &i.to_string()), json!({"password": i}), now).unwrap());
    sync(&mut a, &net);
    a.delete(Key::new("profile", "", "gone"), now + 1).unwrap();
    assert_eq!(a.sync(&net, &|| net.0.borrow().now).unwrap(), Progress::Idle);
    assert_eq!(a.waiting().unwrap(), 0);
}

fn deleted_link(sent: bool) -> ([Engine; 2], Net, Key, Value, i64) {
    let ([mut a, mut b], net) = two();
    let now = net.0.borrow().now;
    let link = Key::new("item", "", "reading");
    let mut value = json!({"type":"link", "title":"Reading", "url":"https://a.example/", "parent":"bar", "profile":"first", "order":"4"});
    a.edit(link.clone(), value.clone(), now).unwrap();
    sync(&mut a, &net);
    sync(&mut b, &net);
    a.delete(link.clone(), now + 1).unwrap();
    if sent {
        sync(&mut a, &net);
    }
    value["parent"] = json!("favorites");
    ([a, b], net, link, value, now + 2)
}

#[test]
fn unjoin_then_join_after_a_crash_leaves_one_link_on_both_macs() {
    let ([mut a, mut b], net, link, value, now) = deleted_link(false);
    let own = || vec![(link.clone(), value.clone(), 0)];
    let names = a.join(own(), now).unwrap();
    // The browser still has the link, but didn't save the result of joining it.
    let mut a = reopened(a);
    a.unjoin(&names).unwrap();
    a.join(own(), now + 1).unwrap();
    sync(&mut a, &net);
    sync(&mut b, &net);
    for mac in [b, a] {
        let items = mac.list("item", "").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].key, link);
        assert_eq!(items[0].value.as_ref(), Some(&value));
    }
}

fn check_unjoin(sent: bool) {
    let ([mut a, _], _net, link, value, now) = deleted_link(sent);
    a.arrive_again_one(&link).unwrap();
    let row = |e: &Engine| -> Option<(i64, bool, bool, bool, String, Vec<u8>)> {
        let sql = "SELECT time, gone, waiting, fresh, home, sealed FROM items WHERE id = ?";
        e.db().query_row(sql, [link.id(&e.session().master).0], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        }).optional().unwrap()
    };
    let before = row(&a).unwrap();
    assert_eq!((before.1, before.2, before.3), (true, !sent, true));
    let own = || vec![(link.clone(), value.clone(), 0)];
    let names = a.join(own(), now).unwrap();
    assert_eq!(names, [link.clone()]);
    assert!(!a.get(&link).unwrap().unwrap().deleted);
    a.join(own(), now + 1).unwrap();
    a.unjoin(&names).unwrap();
    assert_eq!(row(&a), Some(before));
}

#[test]
fn unjoin_restores_a_sent_deletion() {
    check_unjoin(true);
}

#[test]
fn unjoin_restores_an_unsent_deletion() {
    check_unjoin(false);
}

#[test]
fn unjoin_keeps_a_password_deletion_from_a_fast_clock() {
    let ([mut a, mut b], net) = two();
    let now = net.0.borrow().now;
    let key = Key::new("password", "first", "site");
    a.delete(key.clone(), now + HOUR).unwrap();
    sync(&mut a, &net);
    sync(&mut b, &net);
    let deletion = b.get(&key).unwrap().unwrap().time;
    assert!(deletion > now + 1);
    let own = || vec![(key.clone(), json!({"password":"mine"}), 0)];
    let names = b.join(own(), now).unwrap();
    b.unjoin(&names).unwrap();
    b.join(own(), now + 1).unwrap();
    sync(&mut b, &net);
    sync(&mut a, &net);
    for mac in [a, b] {
        let saved = mac.get(&key).unwrap().unwrap();
        assert!(saved.time > deletion);
        assert_eq!(saved.value, Some(json!({"password":"mine"})));
    }
}

#[test]
fn unjoin_after_a_new_master_key_restores_the_deletion_under_the_new_key() {
    let ([mut a, _], _net, link, value, now) = deleted_link(false);
    let deletion = a.get(&link).unwrap();
    let names = a.join(vec![(link.clone(), value, 0)], now).unwrap();
    let (mut session, choice) = (a.session().clone(), a.choice().clone());
    session.old.push(std::mem::replace(&mut session.master, Master::new(2)));
    let mut a = Engine::open(a.close(), session, choice).unwrap();
    a.unjoin(&names).unwrap();
    assert_eq!(a.get(&link).unwrap(), deletion);
}

#[test]
fn unjoin_has_nothing_left_after_comparison_or_discard() {
    for how in ["compared", "edited", "excluded", "start over"] {
        let ([mut a, _], net, link, value, now) = deleted_link(false);
        let names = a.join(vec![(link.clone(), value, 0)], now).unwrap();
        let saved = |a: &Engine| a.db().query_row("SELECT count(*) FROM before_join", [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(saved(&a), 1);
        match how {
            "compared" => sync(&mut a, &net),
            "edited" => a.edit(link.clone(), json!({"title":"New"}), now + 1).unwrap(),
            "excluded" => a.choose(Choice::default()).unwrap(),
            _ => {
                a.db().execute_batch("PRAGMA user_version = 9999").unwrap();
                a = reopened(a);
            }
        }
        assert_eq!(saved(&a), 0, "{how}");
        let current = a.get(&link).unwrap();
        a.unjoin(&names).unwrap();
        assert_eq!(a.get(&link).unwrap(), current, "{how}");
    }
}

/// A joining Mac still has X. The other Mac restored it or made the same thing again as Y.
#[test]
fn joining_finds_a_replacement_or_keeps_the_id_that_restore_uses() {
    for (kind, profile, value) in [
        ("item", "", json!({"type":"link", "title":"Reading", "url":"https://a.example/", "parent":"bar", "profile":"first", "order":"4"})),
        ("card", "first", json!({"number":"4242424242424242"})),
        ("iban", "first", json!({"iban":"DE1234"})),
        ("search", "first", json!({"keyword":"look", "url":"https://a.example/?q={searchTerms}"})),
    ] {
        for (restore, visible) in [(false, true), (false, false), (true, true), (true, false)] {
            let ([mut a, mut b], net) = two();
            let now = net.0.borrow().now;
            let x = Key::new(kind, profile, "x");
            let y = Key::new(kind, profile, "y");
            a.edit(x.clone(), value.clone(), now).unwrap();
            a.delete(x.clone(), now + 1).unwrap();
            sync(&mut a, &net);
            sync(&mut b, &net);
            let change = |a: &mut Engine| {
                if restore {
                    a.put_back(vec![(x.clone(), Some(value.clone()))], now + 2).unwrap();
                } else {
                    a.edit(y.clone(), value.clone(), now + 2).unwrap();
                }
                sync(a, &net);
            };
            if visible {
                change(&mut a);
                sync(&mut b, &net);
            }
            b.join(vec![(x.clone(), value.clone(), now)], now + 3).unwrap();
            if !visible {
                change(&mut a);
            }
            sync(&mut b, &net);
            sync(&mut a, &net);
            // Y created after B joined is independent of X. Matching happens only at join.
            let expected = if restore { vec!["x"] } else if visible { vec!["y"] } else { vec!["x", "y"] };
            for mac in [a, b] {
                let mut names: Vec<_> = mac.list(kind, profile).unwrap().into_iter().map(|c| c.key.name).collect();
                names.sort();
                assert_eq!(names, expected, "{kind} restore={restore} visible={visible}");
            }
        }
    }
}

/// The first link keeps its ID even though it now has the second link's order. Only the other link still needs a match.
#[test]
fn a_bookmark_with_an_account_id_cannot_reserve_another_match() {
    let ([mut mac, _], net) = two();
    let now = net.0.borrow().now;
    let link = |id: &str, order: &str| (Key::new("item", "", id), json!({
        "type":"link", "title":"Reading", "url":"https://a.example/", "parent":"bar", "profile":"first", "order":order
    }), now);
    for (key, value, time) in [link("one", "4"), link("two", "8")] {
        mac.edit(key, value, time).unwrap();
    }
    let names = mac.join(vec![link("one", "8"), link("local", "4")], now).unwrap();
    assert_eq!(names, [link("one", "4").0, link("two", "8").0]);
    assert_eq!(mac.list("item", "").unwrap().len(), 2);
}

/// A browser that stopped before it stored what came out of joining joins again, and another device can have the same old password.
#[test]
fn joining_again_makes_no_other_copy() {
    let key = |kind: &str, name: &str| Key::new(kind, "first", name);
    let cases = [
        (key("password", "r\nu\nada\n\n"), json!({"user": "ada", "password": "old", "added": 1}), json!({"user": "ada", "password": "new"})),
        (key("card", "mine"), json!({"number": "4242", "year": 2026, "x-used": 1}), json!({"number": "4242", "year": 2030})),
    ];
    for (key, old, new) in cases {
        let ([mut a, mut b], net) = two();
        let now = net.0.borrow().now;
        let account = if key.kind == "card" { Key { name: "theirs".into(), ..key.clone() } } else { key.clone() };
        a.edit(account.clone(), new.clone(), now).unwrap();
        [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
        let copies = |e: &Engine| e.list(&key.kind, "first").unwrap().into_iter().filter(|c| c.key != account).collect::<Vec<_>>();
        let join = |e: &mut Engine, used: i64| {
            let mut value = old.clone();
            (value["added"], value["x-used"]) = (json!(used), json!(used));
            e.join(vec![(key.clone(), value, 0)], now + used).unwrap();
            sync(e, &net);
        };
        join(&mut b, 1);
        let copy = copies(&b).remove(0);
        join(&mut b, 2);
        sync(&mut a, &net);
        join(&mut a, 3);
        assert_eq!((copies(&a), copies(&b)), (vec![copy.clone()], vec![copy.clone()]), "{key:?}");
        assert!(a.lost_edits().unwrap().is_empty() && b.lost_edits().unwrap().is_empty());
        assert_eq!(b.get(&account).unwrap().unwrap().value, Some(new));

        // What became of the copy since then counts.
        for change in [Some(json!({"password": "mine", "number": "5555"})), None] {
            match &change {
                Some(value) => a.edit(copy.key.clone(), value.clone(), now + 10).unwrap(),
                None => a.delete(copy.key.clone(), now + 20).unwrap(),
            }
            [&mut a, &mut b].into_iter().for_each(|e| sync(e, &net));
            let before = copies(&b);
            join(&mut b, 30);
            sync(&mut a, &net);
            assert_eq!((copies(&a), copies(&b)), (before.clone(), before), "{key:?} {change:?}");
            assert_eq!(b.lost_edits().unwrap().into_iter().map(|c| c.key).collect::<Vec<_>>(), [copy.key.clone()]);
        }
    }
}

/// A conflict already saved the local value. While the joining Mac was stopped,
/// the other Mac deleted the original, leaving just that copy.
fn retry_after_deletion(key: Key, local: Value, account: Value, change: &str) {
    let ([mut a, mut b], net) = two();
    let now = net.0.borrow().now;
    a.edit(key.clone(), account, now).unwrap();
    sync(&mut a, &net);
    sync(&mut b, &net);
    let own = || vec![(key.clone(), local.clone(), 0)];
    b.join(own(), now + 1).unwrap();
    sync(&mut b, &net);
    sync(&mut a, &net);
    let live = |e: &Engine| e.list(&key.kind, &key.profile).unwrap();
    let copy = live(&a).into_iter().find(|c| c.key != key).unwrap();
    a.delete(key.clone(), now + 2).unwrap();
    match change {
        "different" => a.edit(copy.key.clone(), json!({"password":"local","note":"changed"}), now + 3).unwrap(),
        "deleted" => a.delete(copy.key.clone(), now + 3).unwrap(),
        "missing" | "damaged" | "same" => {}
        _ => unreachable!(),
    }
    sync(&mut a, &net);
    sync(&mut b, &net);
    let deletion = a.get(&key).unwrap().unwrap();
    assert!(deletion.deleted);
    let id = copy.key.id(&b.session().master);
    if change == "damaged" {
        b.db().execute("UPDATE items SET sealed = X'00' WHERE id = ?", [id.0]).unwrap();
    } else if change == "missing" {
        b.db().execute("DELETE FROM items WHERE id = ?", [id.0]).unwrap();
    }
    let before = live(&a);
    let shown = |v: &Value| tangent_sync::shown(&key.kind, v);
    let mut retry = own();
    retry[0].1["added"] = json!(now);
    let last = net.0.borrow().store.last;
    b.join(retry, now + 4).unwrap();
    sync(&mut b, &net);
    sync(&mut a, &net);
    if change == "damaged" {
        // Read the copy back from the server before enumerating the whole store.
        b.read_everything().unwrap();
        sync(&mut b, &net);
    }
    for mac in [&a, &b] {
        let after = live(mac);
        for value in before.iter().filter_map(|c| c.value.as_ref()).chain([&local]) {
            assert!(after.iter().any(|c| shown(c.value.as_ref().unwrap()) == shown(value)), "{change} lost {value}");
        }
        if change == "same" {
            assert_eq!(after, [copy.clone()]);
            assert_eq!(net.0.borrow().store.last, last);
            assert_eq!(mac.get(&key).unwrap(), Some(deletion.clone()));
        } else {
            assert_eq!(shown(mac.get(&key).unwrap().unwrap().value.as_ref().unwrap()), shown(&local), "{change}");
        }
    }
}

#[test]
fn a_card_joins_its_live_copy_after_the_original_was_deleted() {
    retry_after_deletion(Key::new("card", "first", "card"), json!({"number":"4242","year":2026}), json!({"number":"4242","year":2030}), "same");
}

#[test]
fn a_password_joins_only_its_live_equal_copy_after_the_original_was_deleted() {
    for change in ["missing", "damaged", "deleted", "different", "same"] {
        retry_after_deletion(Key::new("password", "first", "r\nu\nada\n\n"), json!({"user":"ada","password":"local"}), json!({"user":"ada","password":"account"}), change);
    }
}

/// A browser has many stores, and each joins by itself. The account can be large, so it's downloaded only once.
#[test]
fn joining_one_after_the_other_needs_one_full_read() {
    struct Counts<'n>(&'n Net, Cell<usize>);
    impl Transport for Counts<'_> {
        fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
            self.1.set(self.1.get() + usize::from(path == "/v1/records?after=0"));
            self.0.call(method, path, credential, body)
        }
    }
    let ([mut a, mut b], net) = two();
    let (now, counts) = (net.0.borrow().now, Counts(&net, Cell::new(0)));
    let password = |name: &str| Key::new("password", "first", name);
    let sync_b = |b: &mut Engine| while common::sync(b, &counts, &|| net.0.borrow().now).is_err() {};
    sync(&mut a, &net);
    sync_b(&mut b);
    // What comes after b's last download counts just the same.
    a.edit(password("r\nu\nada\n\n"), json!({"user": "ada", "password": "new"}), now).unwrap();
    a.edit(password("r\nu\nbob\n\n"), json!({"user": "bob", "password": "same"}), now).unwrap();
    sync(&mut a, &net);
    let before = counts.1.get();
    for (key, value) in [
        (password("r\nu\nada\n\n"), json!({"user": "ada", "password": "old"})),
        (password("r\nu\nbob\n\n"), json!({"user": "bob", "password": "same"})),
        (Key::new("search", "first", "s"), json!({"keyword": "w", "url": "https://w.example/%s"})),
        (Key::new("card", "first", "c"), json!({"number": "4242"})),
    ] {
        b.join(vec![(key, value, 0)], now).unwrap();
        assert!(b.waiting().unwrap() > 0, "it isn't done yet");
        if b.waiting().unwrap() > 2 {
            sync_b(&mut b);
        }
    }
    sync_b(&mut b);
    sync(&mut a, &net);
    assert_eq!((counts.1.get() - before, b.waiting().unwrap()), (0, 0));
    for e in [&a, &b] {
        let passwords: BTreeSet<String> = e.list("password", "first").unwrap().iter().map(|c| c.value.as_ref().unwrap()["password"].to_string()).collect();
        assert_eq!((passwords.len(), e.list("password", "first").unwrap().len()), (3, 3));
        assert_eq!((e.list("search", "first").unwrap().len(), e.list("card", "first").unwrap().len()), (1, 1));
    }
    assert!(a.lost_edits().unwrap().is_empty() && b.lost_edits().unwrap().is_empty());
}

/// When something was added and how often it was used is different on every device.
#[test]
fn the_same_thing_used_on_two_devices_is_still_the_same() {
    let things = [
        ("password", "r\nu\nada\n\n", json!({"password": "x", "note": "n"})),
        ("card", "card", json!({"number": "4242"})),
        ("address", "address", json!({"name": "Ada"})),
        ("search", "search", json!({"keyword": "w", "url": "https://w.example/%s", "title": "W"})),
        ("item", "item", json!({"type": "link", "title": "t", "url": "u", "parent": "bar", "profile": "first"})),
    ];
    let used = |value: &Value, n: i64| {
        let mut value = value.clone();
        (value["added"], value["order"], value["x-used"]) = (json!(n), json!(n.to_string()), json!({"times": n}));
        value
    };
    // Once with the account's version here before this device joins, and once after.
    for early in [true, false] {
        let ([mut a, mut b], net) = two();
        let now = net.0.borrow().now;
        let key = |kind: &str, name: String| Key::new(kind, if kind == "item" { "" } else { "first" }, &name);
        if early {
            sync(&mut b, &net);
        }
        // Of two equal addresses one goes later, when the browser sees both.
        let things = things.iter().filter(|t| !early || t.0 != "address").collect::<Vec<_>>();
        let own = |n: i64| {
            let own = things.iter().map(|(kind, name, value)| {
                let name = if *kind == "password" { name.to_string() } else { format!("{name} {n}") };
                (key(kind, name), used(value, n), 0)
            });
            own.collect::<Vec<_>>()
        };
        sync(&mut a, &net);
        let names = a.join(own(1), now).unwrap();
        sync(&mut a, &net);
        if !early {
            sync(&mut b, &net);
        }
        assert_eq!(b.join(own(2), now).unwrap(), names);
        [&mut b, &mut a].into_iter().for_each(|e| sync(e, &net));
        for ((kind, _, value), key) in things.iter().zip(&names) {
            for e in [&a, &b] {
                let all: Vec<_> = e.list(kind, if *kind == "item" { "" } else { "first" }).unwrap().into_iter().map(|c| (c.key.name, c.value.unwrap())).collect();
                assert_eq!(all, [(key.name.clone(), used(value, 1))], "{early}");
            }
        }
        assert!(b.lost_edits().unwrap().is_empty());
    }
}

#[test]
fn a_copy_that_is_too_large_holds_nothing_up() {
    let ([mut a, mut b], net) = two();
    let now = net.0.borrow().now;
    let key = Key::new("password", "first", "r\nu\nada\n\n");
    a.edit(key.clone(), json!({"password": "new"}), now).unwrap();
    sync(&mut a, &net);
    // It fits by itself, but not with the longer name.
    let fits = |n: usize| Contents::new(key.clone(), now, json!({"user": "ada", "note": "x".repeat(n)})).seal(&b.session().account.0, &b.session().master).sealed.0.len() <= 256 * 1024;
    let most = (0..300_000).collect::<Vec<_>>().partition_point(|n| fits(*n)) - 1;
    b.join(vec![(key.clone(), json!({"user": "ada", "note": "x".repeat(most)}), 0)], now).unwrap();
    sync(&mut b, &net);
    assert_eq!(b.list("password", "first").unwrap().len(), 1);
    assert_eq!(b.lost_edits().unwrap().len(), 1);
}

/// Equal links in different places exchange order on the other Mac.
/// A matching order in another folder cannot reserve this folder's link.
#[test]
fn matching_order_in_another_folder_cannot_reserve_a_bookmark() {
    let mut results = Vec::new();
    for reverse in [false, true] {
        let ([mut mac, _], net) = two();
        let now = net.0.borrow().now;
        let link = |id: &str, parent: &str, order: &str| (Key::new("item", "", id), json!({
            "type":"link", "title":"Reading", "url":"https://a.example/", "parent":parent, "profile":"first", "order":order
        }), now);
        let mut account = [link("one", "bar", "4"), link("two", "bookmarks", "8")];
        let mut local = [link("here", "bar", "8"), link("there", "bookmarks", "4")];
        if reverse {
            local.reverse();
            account.reverse();
        }
        for (key, value, time) in account.clone() {
            mac.edit(key, value, time).unwrap();
        }
        let names = mac.join(local.to_vec(), now).unwrap();
        results.push((names == account.map(|row| row.0), mac.list("item", "").unwrap().len()));
    }
    assert_eq!(results, [(true, 2); 2], "reuse both IDs in either input order");
}
