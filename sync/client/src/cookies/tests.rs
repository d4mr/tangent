//! A complete read stores only what changed, many sites with one commit. Here it runs beside the plain way, which stores every site again, each
//! write with a commit of its own. Both must store and send the same.
//!
//!     RUNS=20000 cargo test --release --lib a_complete_read
use super::*;
use crate::crypto::{self, Master};
use crate::wire::Bytes;
use crate::{Choice, Device, Session};
use memory::{Dice, HOUR, Net, sync};
use rusqlite::Connection;

#[path = "../../tests/common/memory.rs"]
mod memory;

const SITES: [&str; 5] = ["a.test", "b.test", "c.test", "d.test", "e.test"];
type Listing = BTreeMap<String, Vec<Cookie>>;

fn plain(jar: &mut Jar, sites: &Listing, blocked: &BTreeSet<String>, now: i64) -> Result<(), Error> {
    let mut names: BTreeSet<_> = jar.sites()?.into_iter().chain(sites.keys().cloned()).collect();
    let stored = jar.engine.db().prepare("SELECT site FROM cookie_observations WHERE profile = ?")?
        .query_map([jar.profile], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
    names.extend(stored);
    let mut same = jar.engine.arrived(&["cookie"], jar.profile)?;
    same.retain(|c| {
        let site = c.key.part(0);
        !blocked.contains(site) && jar.site(site).unwrap().sign_in.as_deref() == Some(c.key.part(1))
            && sites.get(site).is_some_and(|list| list.iter().any(|cookie| c.value.as_ref() == Some(&json!(cookie))))
    });
    jar.engine.applied(&same)?;
    names.retain(|site| !blocked.contains(site) && jar.is_shared(site));
    for site in &names { jar.settle(site, now)?; }
    let (mut read, mut join) = (None, BTreeMap::new());
    for site in &names {
        let here = sites.get(site).map_or(&[][..], Vec::as_slice);
        if !jar.store_listing(site, here, now, &mut read)? { continue; }
        join.insert(site.as_str(), here);
    }
    let ended = jar.ended()?;
    for (site, here) in jar.new_here(&join, now)? { jar.join(site, here, now, &ended)?; }
    Ok(())
}

/// Everything about cookies in the account file, opened. Sign-in IDs are random, so each is named after its site and first record.
fn stored(e: &Engine) -> String {
    let mut lines = Vec::new();
    let mut ids: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for c in e.select("kind IN ('cookie', 'sign-in', 'sign-in-joined', 'sign-in-ended')", []).unwrap() {
        let id = match c.key.kind.as_str() {
            "cookie" | "sign-in-ended" => c.key.part(1).to_owned(),
            _ => c.value.as_ref().unwrap()["id"].as_str().unwrap().to_owned(),
        };
        let first = ids.entry(id).or_insert((c.key.part(0).to_owned(), c.time));
        first.1 = first.1.min(c.time);
        let flags: String = e.db().query_row(
            "SELECT json_array(gone, waiting, fresh, due, at, removed) FROM items LEFT JOIN held USING(id) LEFT JOIN cookies_sent USING(id) WHERE id = ?",
            [c.key.id(&e.session().master).0], |r| r.get(0)).unwrap();
        lines.push(format!("{} {flags}", json!(c)));
    }
    let mut rows = |sql: &str| {
        let mut rows = e.db().prepare(sql).unwrap();
        lines.extend(rows.query_map([], |r| r.get::<_, String>(0)).unwrap().map(Result::unwrap));
    };
    rows("SELECT 'site ' || json_array(profile, site, sign_in, moved, switching, was) FROM sites");
    rows("SELECT 'state ' || json_array(name, value) FROM state WHERE typeof(value) <> 'blob'");
    rows("SELECT 'lost ' || hex(id) FROM lost");
    let mut rows = e.db().prepare("SELECT profile, site, paused, sealed FROM cookie_observations").unwrap();
    let mut rows = rows.query([]).unwrap();
    while let Some(r) = rows.next().unwrap() {
        let (profile, site): (String, String) = (r.get(0).unwrap(), r.get(1).unwrap());
        let context = json!(["inventory", profile, site]).to_string();
        let text = crypto::open(&e.cookie_key(), context.as_bytes(), &r.get::<_, Vec<u8>>(3).unwrap()).unwrap();
        lines.push(format!("inventory {profile} {site} {} {}", r.get::<_, bool>(2).unwrap(), std::str::from_utf8(&text).unwrap()));
    }
    let mut all = lines.join("\n");
    for (id, (site, time)) in ids { all = all.replace(&id, &format!("<{site} {time}>")); }
    let mut lines: Vec<_> = all.lines().collect();
    lines.sort();
    lines.join("\n")
}

fn same(new: &str, plain: &str, seed: u64, place: &str) {
    let other = |a: &str, b: &str| a.lines().filter(|line| !b.lines().any(|l| l == *line)).collect::<Vec<_>>().join("\n");
    assert!(new == plain, "seed {seed} {place}\nnew:\n{}\nplain:\n{}", other(new, plain), other(plain, new));
}

fn choice(excluded: Option<&str>) -> Choice {
    let without_sites = excluded.map(|site| ("p".to_owned(), [site.to_owned()].into())).into_iter().collect();
    Choice { kinds: KINDS.iter().map(|k| k.to_string()).collect(), without_sites, ..Default::default() }
}

/// This device and another one, with a server of their own.
struct World {
    here: Engine,
    there: Engine,
    net: Net,
}

impl World {
    fn new(seed: u64) -> Self {
        let net = Net::new(1, seed);
        net.0.borrow_mut().faults = false;
        // What waits for others depends on the device's ID.
        let [here, there] = [1, 2].map(|i| {
            let device = Device { id: Bytes([i; 16]), ..Device::new("test") };
            let session = Session { account: Bytes([1; 16]), device, master: Master::from_bytes(1, [7; 32]), old: Vec::new() };
            Engine::open(Connection::open_in_memory().unwrap(), session, choice(None)).unwrap()
        });
        Self { here, there, net }
    }

    fn sync(&mut self, now: i64) {
        self.net.0.borrow_mut().now = now;
        for e in [&mut self.here, &mut self.there] { sync(e, &self.net, &|| now).unwrap(); }
    }
}

fn cookie(dice: &mut Dice, site: &str) -> Cookie {
    let name = ["session", "token", "visitor"][dice.roll(3)];
    let mut c: Cookie = serde_json::from_value(json!({"name": name, "value": dice.roll(9).to_string(), "domain": site, "path": "/", "expires": 9_000_000_000_000i64,
        "host_only": true, "secure": true, "http_only": name == "session", "same_site": "lax",
        "x-chromium.priority": 1, "x-chromium.source_scheme": 2, "x-chromium.source_port": 443})).unwrap();
    for _ in 0..dice.roll(3) { change(dice, &mut c); }
    c
}

fn is(a: &Cookie, b: &Cookie) -> bool {
    a.name == b.name && a.path == b.path && a.domain == b.domain && a.partition == b.partition
}

/// One field, also one that this app doesn't know.
fn change(dice: &mut Dice, c: &mut Cookie) {
    let n = dice.roll(3);
    match dice.roll(13) {
        0 => c.value = format!("{}+", c.value),
        1 => c.expires = [None, Some(9_000_000_000_000), Some(9_000_000_000_001)][n],
        2 => c.domain = format!("{}{}", ["", ".", "www."][n], c.domain.trim_start_matches("www.").trim_start_matches('.')),
        3 => c.path = ["/", "/a", "/A"][n].into(),
        4 => c.partition = ["", "https://top.test", "cross-site https://top.test"][n].into(),
        5 => drop(c.rest.insert("secure".into(), json!(n > 0))),
        6 => drop(c.rest.insert("http_only".into(), json!(n > 0))),
        7 => drop(c.rest.insert("host_only".into(), json!(n > 0))),
        8 => drop(c.rest.insert("same_site".into(), json!(["strict", "none", "unspecified"][n]))),
        9 => drop(c.rest.insert("x-chromium.priority".into(), json!(n))),
        10 => drop(c.rest.insert("x-chromium.source_scheme".into(), json!(n))),
        11 => drop(c.rest.insert("x-chromium.source_port".into(), json!([-1, 80, 8443][n]))),
        // An access time, a number of another type, and nothing at all.
        _ => match n {
            0 => drop(c.rest.insert("last_access".into(), json!(dice.roll(1000)))),
            1 => drop(c.rest.insert("last_access".into(), json!([0.0, -0.0, 1.0][dice.roll(3)]))),
            _ => drop(c.rest.remove("last_access")),
        },
    }
}

fn history(seed: u64, trace: &mut Option<std::fs::File>) -> usize {
    let mut dice = Dice(seed.wrapping_mul(0x9876_5432_1fed_cba9));
    let mut worlds = [World::new(seed), World::new(seed)];
    let mut now = worlds[0].net.0.borrow().now;
    let mut jars: [Listing; 2] = Default::default(); // the browser here and the one there
    let mut reads = 0;
    for w in &mut worlds { w.sync(now); }
    for _ in 0..6 + dice.roll(20) {
        let most = if dice.chance(30.) { HOUR as usize } else { 20_000 };
        now += 1000 + dice.roll(most) as i64;
        let site = SITES[dice.roll(SITES.len())];
        let there = dice.chance(25.);
        let list = jars[there as usize].entry(site.into()).or_default();
        // Something changes, and the listener hears of it or not.
        let mut events = Vec::new();
        match dice.roll(10) {
            0..=2 => {
                let new = cookie(&mut dice, site);
                list.retain(|c| !is(c, &new));
                list.push(new.clone());
                events.push(Event::Cookie { cause: Cause::Inserted, cookie: new });
                if dice.chance(40.) { events.push(Event::Used); }
            }
            3 | 4 if !list.is_empty() => {
                let i = dice.roll(list.len());
                change(&mut dice, &mut list[i]);
                let new = list[i].clone();
                // A listing never has two of one name, domain, path and partition.
                let mut n = 0;
                list.retain(|c| { n += 1; n - 1 == i || !is(c, &new) });
                events.push(Event::Cookie { cause: Cause::Inserted, cookie: new });
            }
            5 if !list.is_empty() => {
                let cause = [Cause::Explicit, Cause::ExpiredOverwrite, Cause::Expired, Cause::Evicted][dice.roll(4)];
                for _ in 0..1 + dice.roll(list.len()) {
                    events.push(Event::Cookie { cause, cookie: list.remove(dice.roll(list.len())) });
                }
            }
            6 => list.reverse(),
            7 => for w in &mut worlds { w.sync(now); },
            8 => {
                let excluded = dice.chance(40.).then_some(site);
                for w in &mut worlds { w.here.choose(choice(excluded)).unwrap(); w.sync(now); }
            }
            _ => {}
        }
        if dice.chance(60.) {
            let settle = dice.chance(50.);
            for w in &mut worlds {
                let mut jar = Jar::new(if there { &mut w.there } else { &mut w.here }, "p");
                for e in &events { jar.record(site, e.clone(), now).unwrap(); }
                if settle || there { jar.settle(site, now).unwrap(); }
            }
        }
        // What came from the other device, all of it applied and perhaps not confirmed.
        for (i, jar) in jars.iter_mut().enumerate() {
            if !dice.chance(30.) { continue; }
            let confirm = dice.chance(80.);
            let mut asked = Vec::new();
            for w in &mut worlds {
                let mut j = Jar::new(if i == 1 { &mut w.there } else { &mut w.here }, "p");
                let mut changes = j.changes_except(&|s| jar.get(s).is_some_and(|l| !l.is_empty()), &BTreeSet::new(), now).unwrap();
                // Cookies with the same time come in the order of their record IDs, which contain the random ID of the sign-in.
                for c in &mut changes { for l in [&mut c.set, &mut c.remove] { l.sort_by_key(|c| json!(c).to_string()); } }
                if confirm { for c in &changes { j.confirm(c, now).unwrap(); } }
                asked.push(changes.into_iter().map(|c| (c.site, c.clear, c.set, c.remove)).collect::<Vec<_>>());
            }
            assert_eq!(asked[0], asked[1], "seed {seed}: what the browser is told");
            for (site, clear, set, remove) in asked.remove(0) {
                let list = jar.entry(site).or_default();
                if clear { list.clear(); }
                list.retain(|c| !set.iter().chain(&remove).any(|n| is(c, n)));
                list.extend(set);
            }
        }
        if !dice.chance(60.) { continue; }
        let blocked: BTreeSet<String> = if dice.chance(20.) { [SITES[dice.roll(5)].to_owned()].into() } else { BTreeSet::new() };
        let mut listing = jars[0].clone();
        // The browser leaves out blocked sites, and sites without cookies.
        listing.retain(|site, list| !list.is_empty() && !blocked.contains(site));
        let [a, b] = &mut worlds;
        let done = Jar::new(&mut a.here, "p").reconcile(&listing, &blocked, now);
        assert_eq!(done, plain(&mut Jar::new(&mut b.here, "p"), &listing, &blocked, now), "seed {seed}");
        let after = stored(&a.here);
        same(&after, &stored(&b.here), seed, "here");
        if let Some(file) = trace { std::io::Write::write_all(file, format!("{seed} {done:?}\n{after}\n").as_bytes()).unwrap(); }
        reads += 1;
        // The same again has nothing left to store.
        if done.is_ok() && dice.chance(30.) {
            let rows = a.here.db().total_changes();
            Jar::new(&mut a.here, "p").reconcile(&listing, &blocked, now).unwrap();
            assert_eq!(a.here.db().total_changes(), rows, "seed {seed}");
        }
        if dice.chance(50.) {
            for w in &mut worlds { w.sync(now); }
            same(&stored(&worlds[0].there), &stored(&worlds[1].there), seed, "on the other device");
        }
    }
    reads
}

#[test]
fn a_complete_read_stores_and_sends_what_storing_every_site_does() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let start = number("START_SEED").unwrap_or(0);
    let mut trace = std::env::var("TRACE").ok().map(|path| std::fs::File::create(path).unwrap());
    let reads: usize = (start..start + number("RUNS").unwrap_or(300)).map(|seed| history(seed, &mut trace)).sum();
    println!("{reads} reads");
    assert!(reads > 0);
}
