//! A device with a lot of history stays quick: what an edit, a message and a round with nothing to do cost.
//!     cargo test --release --test speed -- --nocapture

mod common;

use std::time::{Duration, Instant};

use common::{DAY, Net, START};
use rusqlite::Connection;
use serde_json::json;
use tangent_sync::crypto::{Master, random};
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Key, Session};

#[test]
fn large_accounts_stay_quick() {
    let net = Net::new(1, 0);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let choice = Choice { kinds: ["visit", "item", "setting"].map(String::from).into(), ..Default::default() };
    let folder = format!("{}/speed-{}", env!("CARGO_TARGET_TMPDIR"), std::process::id());
    std::fs::create_dir_all(&folder).unwrap();
    let mut device = Engine::open(Connection::open(format!("{folder}/database")).unwrap(), session, choice).unwrap();
    let start = START - DAY;
    device.sync(&net, &|| START).unwrap();
    let visit = |i: i64| (Key::new("visit", "p", &format!("visit {i}")), json!({"url": format!("https://{i}.example/a/page"), "title": "A page with a title"}), start + i);
    let started = Instant::now();
    device.join((0..100_000).map(visit).collect(), start).unwrap();
    println!("100,000 visits: {:?}", started.elapsed());
    let started = Instant::now();
    device.sync(&net, &|| START).unwrap();
    println!("sending them: {:?}", started.elapsed());
    let time = |what: &str, most: u64, run: &mut dyn FnMut(i64)| {
        let started = Instant::now();
        (0..20).for_each(&mut *run);
        let each = started.elapsed() / 20;
        println!("{what}: {each:?}");
        assert!(each < Duration::from_millis(most), "{what} takes {each:?}");
    };
    time("an edit", 25, &mut |i| device.edit(Key::new("setting", "p", "zoom"), json!(i), START + i).unwrap());
    time("is anything waiting?", 5, &mut |_| assert!(device.waiting().unwrap() > 0));
    device.sync(&net, &|| START).unwrap();
    time("a round with nothing to do", 25, &mut |_| drop(device.sync(&net, &|| START).unwrap()));
    time("has anything arrived?", 5, &mut |_| assert!(!device.has_arrived().unwrap()));
    time("one small list", 5, &mut |_| assert_eq!(device.list("setting", "p").unwrap().len(), 1));
    drop(device);
    std::fs::remove_dir_all(folder).unwrap();
}

/// The browser lost its sync metadata but kept the order of the bookmarks. It can offer them in any order.
#[test]
fn identical_bookmarks_join_by_order() {
    let net = Net::new(1, 0);
    net.0.borrow_mut().faults = false;
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let choice = Choice { kinds: ["profile", "space", "item"].map(String::from).into(), ..Default::default() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
    engine.sync(&net, &|| START).unwrap();
    let profile = tangent_sync::new_id();
    engine.edit(Key::new("profile", "", &profile), json!({"title":"Home"}), START).unwrap();
    let mut local = Vec::new();
    let mut expected = Vec::new();
    for i in 0..1000 {
        let key = Key::new("item", "", &tangent_sync::new_id());
        let value = json!({"type":"link", "title":"Home", "url":"https://a.example/", "parent":"bar", "profile":profile, "order":format!("{i:04x}1")});
        engine.edit(key.clone(), value.clone(), START).unwrap();
        expected.push(key);
        local.push((Key::new("item", "", &tangent_sync::new_id()), value, START));
    }
    local.reverse();
    expected.reverse();
    let start = Instant::now();
    let matched = engine.join(local, START).unwrap();
    let elapsed = start.elapsed();
    println!("1,000 identical bookmarks {elapsed:?}");
    assert_eq!(matched, expected);
    assert!(elapsed < Duration::from_secs(5), "joining took {elapsed:?}");
}
