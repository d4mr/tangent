//! What people decide must hold in every history: which kinds of data a device shares, and what may be deleted everywhere.
//!
//! Each device here has a browser of its own, which only changes when its person does something or a record arrives. Every title is typed once,
//! so after each upload the account can be searched for what must not be there. Nothing here asks the engine what it's allowed to send.
//!
//! RUNS=100000 cargo test --release --test decisions

mod common;

use std::collections::{BTreeMap, HashMap, HashSet};

use common::{DAY, Dice, HOUR, Net, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::{Master, random};
use tangent_sync::tree::{Place, arrange};
use tangent_sync::wire::{Bytes, Record};
use tangent_sync::{Choice, Contents, Device, Engine, Error, Key, Progress, Question, Session};

const KINDS: [&str; 4] = ["profile", "space", "item", "password"];
const PROFILES: [&str; 3] = ["p0", "p1", "p2"];

/// From how many deletions on there's a question, if fewer are left.
fn many(kind: &str, left: usize) -> usize {
    if left == 0 || matches!(kind, "space" | "profile") { 2 } else { 5 }
}

/// What a browser has: `title`, `order`, where it is (`profile` and `parent`), and for an item its `type`.
type Things = BTreeMap<Key, Value>;

fn key(kind: &str, name: &str) -> Key {
    Key::new(kind, "", name)
}

/// With SEED set, prints everything that happens.
macro_rules! show {
    ($($what:tt)*) => { if std::env::var("SEED").is_ok() { println!($($what)*) } };
}

fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or("")
}

/// Whose something is in this browser.
fn home(here: &Things, key: &Key) -> String {
    match key.kind.as_str() {
        "profile" => key.name.clone(),
        "password" => key.profile.clone(),
        _ => match text(&here[key], "parent").split_once(':') {
            Some(("space", s)) => home(here, &self::key("space", s)),
            Some((_, folder)) => home(here, &self::key("item", folder)),
            None => text(&here[key], "profile").into(),
        },
    }
}

/// A thing and everything in it, the outermost first.
fn with_contents(here: &Things, outer: &Key) -> Vec<Key> {
    let mut all = vec![outer.clone()];
    let mut i = 0;
    while let Some(around) = all.get(i) {
        let place = format!("{}:{}", around.kind, around.name);
        if around.kind != "password" {
            all.extend(here.iter().filter(|(k, v)| k.kind == "item" && text(v, "parent") == place).map(|(k, _)| k.clone()));
        }
        i += 1;
    }
    all
}

struct Mac {
    number: usize,
    engine: Option<Engine>,
    skew: i64,
    here: Things,
    /// The kinds that aren't shared.
    off: HashSet<&'static str>,
    /// Shared again, but not joined yet.
    coming: HashSet<&'static str>,
    /// What was deleted here, with its profile at that time, and whether that must stay here because its kind wasn't shared. Another device can
    /// have moved it to other profiles already. They come next.
    deleted: HashMap<Key, (Vec<String>, bool)>,
    /// Questions that were shown, with everything that was waiting to be deleted then.
    questions: Vec<(Question, HashMap<Key, Waiting>)>,
    agreed: HashSet<Key>,
    /// What came back because the person said no, and hasn't been deleted again since.
    refused: HashSet<Key>,
    /// When something shared was last edited here.
    edits: HashMap<Key, i64>,
}

#[derive(Clone, PartialEq)]
struct Waiting {
    time: i64,
    /// The profile that it went with. The question is only about that one.
    with: Option<String>,
}

struct Story {
    /// The person's session under each master key so far. The last one is current.
    sessions: Vec<Session>,
    /// The account's store as it was at some moment.
    backup: Option<Store>,
    restored: bool,
    typed: usize,
    /// Titles that were typed where they aren't shared.
    secret: HashSet<String>,
    /// All that was ever sent.
    public: HashSet<String>,
    /// The latest version of each record that reached the account: its time, and whether it's a deletion.
    latest: HashMap<Key, (i64, bool)>,
    looked: HashSet<(Key, i64)>,
}

impl Story {
    fn session(&self) -> &Session {
        self.sessions.last().unwrap()
    }

    /// `None`: it was for a store that was never finished, under a key that nobody kept.
    fn open(&self, r: &Record) -> Option<Contents> {
        self.sessions.iter().rev().find_map(|s| Contents::open(r, &s.account.0, &s.master).ok())
    }

    fn versions(&self, store: &Store) -> HashMap<Key, (i64, bool)> {
        store.log.iter().flat_map(|u| &u.2).map(|r| self.open(r).unwrap()).map(|c| (c.key, (c.time, c.deleted))).collect()
    }

    fn title(&mut self) -> String {
        self.typed += 1;
        format!("t{}", self.typed)
    }

    fn is_deleted(&self, key: &Key) -> bool {
        self.latest.get(key).is_some_and(|(_, deleted)| *deleted)
    }
}

impl Mac {
    fn engine(&mut self) -> &mut Engine {
        self.engine.as_mut().unwrap()
    }

    fn choice(&self) -> Choice {
        Choice { kinds: KINDS.into_iter().filter(|k| !self.off.contains(k)).map(String::from).collect(), ..Default::default() }
    }

    fn open(&mut self, session: &Session) {
        let db = self.engine.take().map_or_else(|| Connection::open_in_memory().unwrap(), Engine::close);
        self.engine = Some(Engine::open(db, session.clone(), self.choice()).unwrap());
        self.agreed.clear(); // a yes isn't remembered
        self.questions.clear();
    }

    /// The server signs a device out when the master key is replaced. The password opens the new one.
    fn sign_in(&mut self, story: &Story) {
        if self.engine().session().master.number != story.session().master.number {
            self.open(story.session());
        }
    }

    fn shares(&self, key: &Key) -> bool {
        !self.off.contains(key.kind.as_str()) && !self.coming.contains(key.kind.as_str())
    }

    /// Tells the engine about something that the person made or changed here. `changed`: only these fields.
    fn tell(&mut self, key: &Key, changed: &[&str], now: i64) {
        if self.coming.contains(key.kind.as_str()) {
            return; // joining offers all of it
        }
        let mut value = self.here[key].clone();
        if matches!(key.kind.as_str(), "space" | "item") {
            value["profile"] = json!(home(&self.here, key));
        }
        let whole = self.engine().get(key).unwrap().is_none_or(|c| c.deleted);
        let edit = if whole { value } else { changed.iter().map(|f| (f.to_string(), value[f].clone())).collect() };
        show!("   mac {} tells {} {} {edit}", self.number, key.kind, key.name);
        self.engine().edit(key.clone(), edit, now).unwrap();
        // It has to reach everyone, unless there's a later one.
        if self.shares(key) && let Some(c) = self.engine().get(key).unwrap() {
            self.edits.insert(key.clone(), c.time);
        }
    }

    fn rename(&mut self, old: &Key, new: &Key) {
        if old == new {
            return;
        }
        let value = self.here.remove(old).unwrap();
        self.here.insert(new.clone(), value);
        let place = |k: &Key| json!(format!("{}:{}", k.kind, k.name));
        for value in self.here.values_mut() {
            if value["parent"] == place(old) {
                value["parent"] = place(new);
            }
            if old.kind == "profile" && text(value, "profile") == old.name {
                value["profile"] = json!(new.name);
            }
        }
    }

    fn delete(&mut self, outer: &Key, now: i64) {
        let mut all = with_contents(&self.here, outer);
        all.reverse();
        let account = self.account();
        for key in all {
            let mut profile = vec![home(&self.here, &key)];
            let says = self.engine().get(&key).unwrap().and_then(|c| c.value); // maybe one that isn't known here at the moment
            profile.extend([account.get(&key), says.as_ref()].into_iter().flatten().map(|v| text(v, "profile").to_string()));
            // An item can still name a profile that was already gone when we deleted it.
            // It didn't go with that profile. Its deletion needs a yes of its own.
            if matches!(key.kind.as_str(), "space" | "item") {
                profile.retain(|p| !self.engine().get(&Key::new("profile", "", p)).unwrap().is_some_and(|c| c.deleted));
            }
            if !self.coming.contains(key.kind.as_str()) {
                show!("   mac {} deletes {} {} in {profile:?}", self.number, key.kind, key.name);
                self.edits.remove(&key);
                self.engine().delete(key.clone(), now).unwrap();
                let kept = !self.shares(&key);
                self.deleted.insert(key.clone(), (profile, kept));
                self.agreed.remove(&key);
                self.refused.remove(&key);
            }
        }
        with_contents(&self.here, outer).iter().for_each(|k| drop(self.here.remove(k)));
    }

    fn say_yes(&mut self, (question, about): (Question, HashMap<Key, Waiting>)) {
        self.engine().confirm_deletes(question);
        self.agreed.extend(about.into_iter().filter(|(_, w)| w.with.is_none()).map(|(k, _)| k));
    }

    fn say_no(&mut self, (question, about): (Question, HashMap<Key, Waiting>)) -> Result<(), String> {
        let before = self.waiting_deletions();
        self.engine().undo_deletes(question).unwrap();
        let after = self.waiting_deletions();
        let of = |all: &HashMap<Key, Waiting>, profile: &str| all.get(&key("profile", profile)).map(|p| p.time);
        let with_a_named_profile = |w: &Waiting| w.with.as_ref().is_some_and(|p| of(&about, p).is_some() && of(&about, p) == of(&before, p));
        for (k, w) in &about {
            if (w.with.is_none() || with_a_named_profile(w)) && after.get(k).is_some_and(|a| a.time == w.time) {
                return Err(format!("mac {} still deletes {k:?} after a no", self.number));
            }
        }
        for (key, w) in before.iter().filter(|(k, _)| !after.contains_key(k)) {
            if about.get(key).is_none_or(|a| a.time != w.time) && !with_a_named_profile(w) {
                return Err(format!("mac {} brings {key:?} back, which the question wasn't about", self.number));
            }
            show!("   mac {} wants {} {} back", self.number, key.kind, key.name);
            self.deleted.remove(key);
            self.refused.insert(key.clone());
        }
        Ok(())
    }

    /// What the person deleted here and the account doesn't know yet.
    fn waiting_deletions(&self) -> HashMap<Key, Waiting> {
        let engine = self.engine.as_ref().unwrap();
        let mut find = engine.db().prepare("SELECT time FROM items WHERE id = ? AND gone AND waiting").unwrap();
        let gone = |profile: &str| engine.get(&key("profile", profile)).unwrap().is_some_and(|p| p.deleted);
        let waiting = self.deleted.iter().filter_map(|(k, (profile, _))| {
            let time = find.query_row([k.id(&engine.session().master).0], |r| r.get(0)).ok()?;
            Some((k.clone(), Waiting { time, with: profile.iter().find(|p| k.kind != "profile" && gone(p)).cloned() }))
        });
        waiting.collect()
    }

    /// Everything that the account has and this device shares, as it should be shown.
    fn account(&self) -> Things {
        let list = |e: &Engine, kind: &str| e.list_with_deletions(kind, "").unwrap();
        let engine = self.engine.as_ref().unwrap();
        let (profiles, spaces, items) = (list(engine, "profile"), list(engine, "space"), list(engine, "item"));
        let shown = arrange(&profiles, &spaces, &items);
        let values: HashMap<&Key, &Value> = [&profiles, &spaces, &items].into_iter().flatten().filter_map(|c| Some((&c.key, c.value.as_ref()?))).collect();
        let mut all = Things::new();
        let mut add = |key: Key, home: &str, parent: Option<&Place>, value: &Value| {
            let mut value = value.clone();
            value["profile"] = json!(home);
            if let Some(parent) = parent {
                value["parent"] = json!(parent.text());
            }
            all.insert(key, value);
        };
        let mut open: Vec<(Place, String)> = Vec::new();
        for p in &shown.profiles {
            add(key("profile", p), p, None, values[&key("profile", p)]);
            open.extend([Place::Favorites(p.clone()), Place::Bar(p.clone()), Place::Bookmarks(p.clone())].map(|place| (place, p.clone())));
            for s in shown.spaces.get(p).into_iter().flatten() {
                add(key("space", s), p, None, values[&key("space", s)]);
                open.push((Place::Space(s.clone()), p.clone()));
            }
            for c in engine.list("password", p).unwrap() {
                add(c.key.clone(), p, None, c.value.as_ref().unwrap());
            }
        }
        while let Some((place, p)) = open.pop() {
            for name in shown.items.get(&place).into_iter().flatten() {
                add(key("item", name), &p, Some(&place), values[&key("item", name)]);
                open.push((Place::Folder(name.clone()), p.clone()));
            }
        }
        all
    }

    /// The browser takes over what arrived, and what moved along with it.
    fn apply(&mut self) {
        if !self.coming.is_empty() {
            return; // joining comes first
        }
        let engine = self.engine.as_ref().unwrap();
        let mut arrived = engine.arrived(&["profile", "space", "item"], "").unwrap();
        for p in engine.list_with_deletions("profile", "").unwrap() {
            arrived.extend(engine.arrived(&["password"], &p.key.name).unwrap());
        }
        if arrived.is_empty() {
            return;
        }
        let fresh: HashSet<Key> = arrived.iter().map(|c| c.key.clone()).collect();
        let account = self.account();
        let records: HashMap<Key, Contents> =
            ["space", "item"].iter().flat_map(|k| self.engine.as_ref().unwrap().list_with_deletions(k, "").unwrap()).map(|c| (c.key.clone(), c)).collect();
        // Something changes its place if anything around it did. If it isn't where its record says, that's also because of something around it.
        let around = |c: &Contents| -> Vec<Key> {
            let field = |f: &str| c.value.as_ref().map(|v| text(v, f).to_string()).unwrap_or_default();
            let parent = c.parent.clone().unwrap_or_else(|| field("parent"));
            let parent = parent.split_once(':').map(|(kind, name)| key(kind, name));
            [Some(key("profile", &field("profile"))), parent].into_iter().flatten().collect()
        };
        let mut affected = fresh.clone();
        for c in records.values() {
            let (mut open, mut passed) = (vec![c.key.clone()], HashSet::new());
            while let Some(k) = open.pop().filter(|_| !affected.contains(&c.key)) {
                if fresh.contains(&k) {
                    affected.insert(c.key.clone());
                }
                if passed.insert(k.clone()) {
                    open.extend(records.get(&k).map(&around).into_iter().flatten());
                }
            }
            let shown = account.get(&c.key).map(|v| (text(v, "parent"), text(v, "profile")));
            let says = c.value.as_ref().map(|v| (text(v, "parent"), text(v, "profile")));
            if c.key.kind == "item" && shown.map(|s| s.0) != says.map(|s| s.0) {
                affected.insert(c.key.clone());
            }
        }
        let mut gone = Vec::new();
        for key in affected {
            if let Some(value) = account.get(&key) {
                show!("   mac {} gets {} {} {value}", self.number, key.kind, key.name);
                self.here.insert(key, value.clone());
            } else if self.here.contains_key(&key) {
                gone.push(key);
            }
        }
        // A profile goes with everything that's still in it.
        for profile in gone.iter().filter(|k| k.kind == "profile") {
            let inside: Vec<Key> = self.here.keys().filter(|k| home(&self.here, k) == profile.name).cloned().collect();
            for key in inside {
                self.here.remove(&key);
                self.edits.remove(&key);
            }
        }
        for key in gone {
            show!("   mac {} loses {} {}", self.number, key.kind, key.name);
            self.here.remove(&key);
        }
        // What isn't shared was in a space that others deleted.
        for k in self.here.keys().filter(|k| !self.shares(k)).cloned().collect::<Vec<_>>() {
            if text(&self.here[&k], "parent").split_once(':').is_some_and(|(kind, name)| !self.here.contains_key(&key(kind, name))) {
                let value = self.here.get_mut(&k).unwrap();
                (value["parent"], value["profile"]) = (json!("bookmarks"), json!("p0"));
            }
        }
        self.engine().applied(&arrived).unwrap();
    }

    /// Shared again: everything that's here is put next to what the account has.
    fn join(&mut self, now: i64) {
        let own: Vec<Key> = self.here.keys().filter(|k| self.coming.contains(k.kind.as_str())).cloned().collect();
        let value = |k: &Key| {
            let mut value = self.here[k].clone();
            if matches!(k.kind.as_str(), "space" | "item") {
                value["profile"] = json!(home(&self.here, k));
            }
            value
        };
        let values = own.iter().map(|k| (k.clone(), value(k), 0)).collect();
        let names = self.engine().join(values, now).unwrap();
        for kind in std::mem::take(&mut self.coming) {
            self.deleted.retain(|k, _| k.kind != kind);
        }
        own.iter().zip(&names).for_each(|(old, new)| self.rename(old, new));
    }

    /// Where a person can put something, and whose it is then.
    fn places(&self) -> Vec<(String, String)> {
        let profiles = self.here.keys().filter(|k| k.kind == "profile").map(|k| k.name.clone());
        let mut all: Vec<(String, String)> = profiles.flat_map(|p| ["bar", "favorites", "bookmarks"].map(|place| (place.to_string(), p.clone()))).collect();
        let around = self.here.iter().filter(|(k, v)| k.kind == "space" || v["type"] == "folder");
        all.extend(around.map(|(k, _)| (format!("{}:{}", k.kind, k.name), home(&self.here, k))));
        all
    }

    fn act(&mut self, dice: &mut Dice, story: &mut Story, now: i64) {
        let pick = |dice: &mut Dice, all: Vec<Key>| if all.is_empty() { None } else { Some(all[dice.roll(all.len())].clone()) };
        let of = |here: &Things, kinds: &[&str]| -> Vec<Key> { here.keys().filter(|k| kinds.contains(&k.kind.as_str())).cloned().collect() };
        let order = format!("{:x}8", dice.roll(16));
        story.typed += 1;
        let first = story.typed * 100; // names that can be followed from run to run
        let places = self.places();
        match dice.roll(100) {
            0..25 => {
                let Some(key) = pick(dice, of(&self.here, &["profile", "space", "item", "password"])) else { return };
                self.here.get_mut(&key).unwrap()["title"] = json!(story.title());
                self.tell(&key, &["title"], now);
            }
            25..45 => {
                let (parent, profile) = places[dice.roll(places.len())].clone();
                let kind = if dice.chance(30.0) { "folder" } else { "link" };
                for i in 0..if dice.chance(15.0) { 12 + dice.roll(30) } else { 1 } {
                    let key = key("item", &format!("i{}", first + i));
                    self.here.insert(key.clone(), json!({"type": kind, "title": story.title(), "parent": parent, "profile": profile, "order": order}));
                    self.tell(&key, &[], now);
                }
            }
            45..52 => {
                let profile = places[dice.roll(places.len())].1.clone();
                for i in 0..if dice.chance(20.0) { 25 } else { 1 } {
                    let key = Key::new("password", &profile, &format!("{}", (dice.roll(40) + i) % 40));
                    self.here.insert(key.clone(), json!({"title": story.title()}));
                    self.tell(&key, &["title"], now);
                }
            }
            52..57 => {
                let key = key("space", &format!("s{first}"));
                self.here.insert(key.clone(), json!({"title": story.title(), "profile": places[dice.roll(places.len())].1, "order": order}));
                self.tell(&key, &[], now);
            }
            57..77 => {
                let Some(key) = pick(dice, of(&self.here, &["space", "item", "item"])) else { return };
                let inside: HashSet<String> = with_contents(&self.here, &key).iter().map(|k| format!("{}:{}", k.kind, k.name)).collect();
                let (parent, profile) = places[dice.roll(places.len())].clone();
                if inside.contains(&parent) {
                    return;
                }
                let value = self.here.get_mut(&key).unwrap();
                (value["profile"], value["order"]) = (json!(profile), json!(order));
                if key.kind == "item" {
                    value["parent"] = json!(parent);
                }
                self.tell(&key, &["parent", "order", "profile"], now);
                if dice.chance(30.0) {
                    self.here.get_mut(&key).unwrap()["title"] = json!(story.title());
                    self.tell(&key, &["title"], now);
                }
            }
            77..92 => {
                if let Some(key) = pick(dice, of(&self.here, &["space", "item", "item", "password"])) {
                    self.delete(&key, now);
                }
            }
            92..98 => {
                let (kind, part) = (["item", "password"][dice.roll(2)], 1 + dice.roll(8));
                for (i, key) in of(&self.here, &[kind]).into_iter().enumerate() {
                    if i % 8 < part && self.here.contains_key(&key) {
                        self.delete(&key, now);
                    }
                }
            }
            _ => {
                // The first one stays.
                let Some(one) = pick(dice, of(&self.here, &["profile"])).filter(|k| k.name != "p0") else { return };
                let all = if dice.chance(50.0) { of(&self.here, &["profile"]).into_iter().filter(|k| k.name != "p0").collect() } else { vec![one] };
                all.iter().for_each(|gone| self.delete_profile(gone, now));
            }
        }
    }

    /// Its spaces move to another one first.
    fn delete_profile(&mut self, gone: &Key, now: i64) {
        let spaces: Vec<Key> = self.here.iter().filter(|(k, v)| k.kind == "space" && text(v, "profile") == gone.name).map(|(k, _)| k.clone()).collect();
        for space in spaces {
            self.here.get_mut(&space).unwrap()["profile"] = json!("p0");
            self.tell(&space, &["profile"], now);
        }
        let contents: Vec<Key> = self.here.keys().filter(|k| k.kind != "profile" && home(&self.here, k) == gone.name).cloned().collect();
        for key in contents {
            if self.here.contains_key(&key) {
                self.delete(&key, now);
            }
        }
        self.delete(gone, now);
    }

    /// Turns passwords, or spaces and what's in them, off or on again.
    fn change_sharing(&mut self, dice: &mut Dice, story: &mut Story) {
        let kinds: &[&str] = [&["password"][..], &["space", "item"]][dice.roll(2)];
        if kinds.iter().any(|k| self.coming.contains(k)) {
            return;
        }
        // What hasn't been sent yet stays here, and gives way to the account's version when the kind is shared again.
        let sent = |k: &Key, time: i64| story.latest.get(k).is_some_and(|(t, _)| *t >= time);
        self.edits.retain(|k, time| sent(k, *time) || !kinds.contains(&k.kind.as_str()));
        if kinds.iter().any(|k| self.off.contains(k)) {
            for kind in kinds.iter().filter_map(|k| self.off.take(k)) {
                self.coming.insert(kind);
            }
            // Joining offers it.
            for value in self.here.iter().filter(|(k, _)| self.coming.contains(k.kind.as_str())).map(|(_, v)| v) {
                story.secret.remove(text(value, "title"));
            }
        } else {
            let mine = self.here.iter().filter(|(k, _)| kinds.contains(&k.kind.as_str())).map(|(_, v)| text(v, "title"));
            story.secret.extend(mine.filter(|title| !story.public.contains(*title)).map(String::from));
            self.deleted.iter_mut().filter(|(k, _)| kinds.contains(&k.kind.as_str()) && !story.is_deleted(k)).for_each(|(_, (_, kept))| *kept = true);
            self.off.extend(KINDS.iter().filter(|k| kinds.contains(k)));
        }
        show!("   mac {} doesn't share {:?}", self.number, self.off);
        let choice = self.choice();
        self.engine().choose(choice).unwrap();
    }
}

/// What was sent since the last look. `by`: the device that could have sent it just now.
fn look(net: &Net, seen: &mut usize, story: &mut Story, mac: &mut Mac) -> Result<(), String> {
    let server = net.0.borrow();
    let late = server.late.iter().flat_map(|body| serde_json::from_value::<Vec<Record>>(body["records"].clone()).unwrap());
    let arrived: Vec<Contents> = server.sent[*seen..].iter().flatten().filter_map(|r| story.open(r)).collect();
    let number = arrived.len();
    let new: Vec<Contents> = arrived.into_iter().chain(late.filter_map(|r| story.open(&r))).collect();
    *seen = server.sent.len();
    let mut unasked: HashMap<&str, usize> = HashMap::new();
    for (i, c) in new.iter().enumerate() {
        show!("   mac {} sent {} {} {} {}", mac.number, c.key.kind, c.key.name, c.time, c.value.clone().unwrap_or_default());
        let before = story.latest.get(&c.key).copied();
        let stays = matches!(c.key.kind.as_str(), "space" | "profile") && before.is_some_and(|(_, deleted)| deleted != c.deleted);
        if i < number && if stays { c.deleted } else { before.is_none_or(|(time, _)| time <= c.time) } {
            story.latest.insert(c.key.clone(), (c.time, c.deleted));
        }
        if !story.looked.insert((c.key.clone(), c.time)) {
            continue; // this device only passes it on, or it's still on its way
        }
        if let Some(title) = c.value.as_ref().map(|v| text(v, "title")) {
            if story.secret.contains(title) {
                return Err(format!("mac {} sent {title} of {:?} which it doesn't share", mac.number, c.key));
            }
            story.public.insert(title.into());
        } else if mac.refused.contains(&c.key) && !mac.engine().get(&key("profile", &c.key.profile)).unwrap().is_some_and(|p| p.deleted) {
            return Err(format!("mac {} sent the deletion of {:?} after a no", mac.number, c.key));
        } else if before.is_some_and(|(time, deleted)| !deleted && time < c.time)
            && let Some((profile, kept)) = mac.deleted.get(&c.key).cloned()
        {
            if profile.iter().any(|p| mac.engine().get(&key("profile", p)).unwrap().is_some_and(|p| p.deleted)) {
                continue; // it went with its profile
            }
            if kept {
                return Err(format!("mac {} sent the deletion of {:?} which it doesn't share", mac.number, c.key));
            }
            if !mac.agreed.contains(&c.key) {
                *unasked.entry(&c.key.kind).or_default() += 1;
            }
        }
    }
    for (kind, n) in unasked {
        let account = story.latest.iter().filter(|(_, (_, deleted))| !deleted).map(|(k, _)| k);
        let left = account.chain(mac.here.keys()).filter(|k| k.kind == kind).collect::<HashSet<_>>().len();
        if n >= many(kind, left) && n > left {
            return Err(format!("mac {} deleted {n} of kind {kind} without asking, and {left} are left", mac.number));
        }
    }
    Ok(())
}

/// `shows`: the browser takes over what arrived right away, and not later.
fn step(mac: &mut Mac, net: &Net, seen: &mut usize, story: &mut Story, shows: bool) -> Result<bool, String> {
    let skew = mac.skew;
    let clock = || net.0.borrow().now + skew;
    let result = mac.engine().step(net, &clock);
    look(net, seen, story, mac)?;
    if !mac.coming.is_empty() && !mac.engine().must_read_everything(clock()).unwrap() {
        mac.join(clock());
    }
    if shows {
        mac.apply();
    }
    match result {
        Ok(Progress::More) | Err(Error::Later(_)) => Ok(false),
        Ok(Progress::Idle) => {
            check(mac)?;
            mac.agreed.clear(); // everything has been sent, so it would ask again if a backup came back
            Ok(mac.engine().waiting().unwrap() == 0 && mac.coming.is_empty()) // taking something over can change something else here
        }
        Ok(Progress::AskAboutDeletes(question)) => {
            if mac.questions.last().is_none_or(|(last, _)| *last != question) {
                // Without those that an earlier yes was about.
                let about: HashMap<Key, Waiting> = mac.waiting_deletions().into_iter().filter(|(k, _)| !mac.agreed.contains(k)).collect();
                for kind in about.keys().map(|k| &k.kind) {
                    let number = about.iter().filter(|(k, w)| k.kind == *kind && w.with.is_none()).count() as i64;
                    if number > 0 && question.counts.iter().find(|c| c.kind == *kind).is_none_or(|c| c.deleting < number) {
                        return Err(format!("mac {} asks about {:?}, and {number} of kind {kind} wait", mac.number, question.counts));
                    }
                }
                mac.questions.push((question, about));
            }
            Ok(false)
        }
        Err(e) => Err(format!("{e:?}")),
    }
}

/// With nothing left to do, the browser shows exactly what the account has of the kinds that it shares.
fn check(mac: &mut Mac) -> Result<(), String> {
    if mac.engine().waiting().unwrap() != 0 || mac.engine().has_arrived().unwrap() || !mac.coming.is_empty() {
        return Ok(());
    }
    let account = mac.account();
    let plain = |key: &Key, v: &Value, home: &str| {
        let parent = if key.kind == "item" { text(v, "parent") } else { "" };
        [text(v, "title"), text(v, "order"), parent, home].map(String::from)
    };
    let theirs: BTreeMap<_, _> = account.iter().map(|(k, v)| (k.clone(), plain(k, v, &home(&account, k)))).collect();
    let ours: BTreeMap<_, _> = mac.here.iter().filter(|(k, _)| mac.shares(k)).map(|(k, v)| (k.clone(), plain(k, v, &home(&mac.here, k)))).collect();
    // If the account has nothing about the folder that something is in, the browser leaves it where it is.
    let get = |k: &Key| mac.engine.as_ref().unwrap().get(k).unwrap();
    let stays = |k: &Key| {
        let mut inside = k.clone();
        while let Some(("item", folder)) = get(&inside).and_then(|c| c.value).as_ref().and_then(|v| text(v, "parent").split_once(':')) {
            inside = key("item", folder);
            if get(&inside).is_none() {
                return true;
            }
        }
        false
    };
    let differ = theirs.iter().filter(|(k, v)| ours.get(k) != Some(v) && !(ours.contains_key(k) && stays(k))).map(|(k, v)| (k, Some(v), ours.get(k)));
    match differ.chain(ours.iter().filter(|(k, _)| !theirs.contains_key(k)).map(|(k, v)| (k, None, Some(v)))).next() {
        Some((key, theirs, ours)) => Err(format!("mac {} shows {ours:?} for {key:?}, and the account has {theirs:?}", mac.number)),
        None => Ok(()),
    }
}

/// A backup came back, or there's a new master key. `false`: nobody knows the new key, because the answer got lost.
fn replace_store(mac: &mut Mac, net: &Net, seen: &mut usize, story: &mut Story, dice: &mut Dice) -> Result<bool, String> {
    match (dice.roll(4), story.backup.clone()) {
        (0, _) | (1, None) => story.backup = Some(net.0.borrow().store.clone()),
        (1, Some(backup)) => {
            show!("   the server has a backup from before again, with key {}", backup.key);
            let mut server = net.0.borrow_mut();
            server.store = Store { id: Bytes(random()), since: server.now, ..backup };
            server.next.clear();
            story.latest = story.versions(&server.store);
            story.restored = true;
        }
        _ => {
            let skew = mac.skew;
            let clock = || net.0.borrow().now + skew;
            let new = mac.engine().replace_master_key(net, &clock, |_| json!({}));
            if let Ok(new) = &new {
                show!("   mac {} made key {}", mac.number, new.master.number);
                mac.questions.clear(); // under the new key all records have other IDs, so it would ask again
                story.sessions.push(new.clone());
            } else if net.0.borrow().store.key > story.session().master.number {
                return Ok(false);
            }
            look(net, seen, story, mac)?;
        }
    }
    Ok(true)
}

fn history(seed: u64) -> Result<(), String> {
    let mut dice = Dice(seed.wrapping_mul(0x9876_5432_1fed_cba9));
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    let net = Net::new(1, seed);
    let mut story = Story {
        sessions: vec![session.clone()], backup: None, restored: false, typed: 0, secret: HashSet::new(), public: HashSet::new(), latest: HashMap::new(),
        looked: HashSet::new(),
    };
    let mut seen = 0;
    let mut macs: Vec<Mac> = (0..3)
        .map(|number| {
            let skew = [-3 * DAY, 0, 2 * DAY][dice.roll(3)];
            let mut mac = Mac {
                number, engine: None, skew, here: Things::new(), off: HashSet::new(), coming: HashSet::new(), deleted: HashMap::new(),
                questions: Vec::new(), agreed: HashSet::new(), refused: HashSet::new(), edits: HashMap::new(),
            };
            mac.open(&session);
            mac
        })
        .collect();
    for (i, p) in PROFILES.iter().enumerate() {
        let now = net.0.borrow().now;
        macs[0].here.insert(key("profile", p), json!({"title": story.title(), "order": format!("{}", i + 1)}));
        macs[0].tell(&key("profile", p), &[], now);
    }
    let settle = |macs: &mut Vec<Mac>, story: &mut Story, seen: &mut usize| -> Result<(), String> {
        for _ in 0..60 {
            let mut quiet = true;
            for mac in macs.iter_mut() {
                mac.sign_in(story);
                for _ in 0..20 {
                    let idle = step(mac, &net, seen, story, true)?;
                    if let Some(question) = mac.questions.pop() {
                        mac.say_yes(question);
                    }
                    mac.questions.clear();
                    if idle {
                        break;
                    }
                    quiet = false;
                }
            }
            if quiet {
                return Ok(());
            }
        }
        Err("never settles".into())
    };
    net.0.borrow_mut().faults = false;
    settle(&mut macs, &mut story, &mut seen)?;
    net.0.borrow_mut().faults = true;

    for event in 0..30 + dice.roll(120) {
        net.0.borrow_mut().now += dice.roll(5) as i64 * HOUR / 4 + 1;
        let i = dice.roll(macs.len());
        let mac = &mut macs[i];
        mac.sign_in(&story);
        let now = net.0.borrow().now + mac.skew;
        let roll = dice.roll(100);
        show!("{event}: mac {i}, roll {roll}, without {:?}, coming {:?}", mac.off, mac.coming);
        let typed = story.typed;
        match roll {
            0..45 => mac.act(&mut dice, &mut story, now),
            45..85 => drop(step(mac, &net, &mut seen, &mut story, roll < 75)?),
            85..91 => mac.change_sharing(&mut dice, &mut story),
            91..95 => {
                // Any question that was ever shown can still be answered.
                if !mac.questions.is_empty() {
                    let question = mac.questions.swap_remove(dice.roll(mac.questions.len()));
                    if dice.chance(40.0) { mac.say_no(question)? } else { mac.say_yes(question) }
                }
            }
            95 => mac.open(story.session()),
            96 => mac.engine().read_everything().unwrap(),
            97..99 => {
                if !replace_store(mac, &net, &mut seen, &mut story, &mut dice)? {
                    return Ok(());
                }
            }
            _ => net.0.borrow_mut().now += 10 * DAY,
        }
        let new = |title: &str| title[1..].parse::<usize>().unwrap() > typed;
        story.secret.extend(mac.here.iter().filter(|(k, v)| mac.off.contains(k.kind.as_str()) && new(text(v, "title"))).map(|(_, v)| text(v, "title").to_string()));
    }

    net.0.borrow_mut().faults = false;
    let late = std::mem::take(&mut net.0.borrow_mut().late);
    late.iter().for_each(|body| drop(net.0.borrow_mut().upload(body)));
    settle(&mut macs, &mut story, &mut seen)?;
    let account = story.versions(&net.0.borrow().store);
    for mac in &macs {
        let gone = |p: &str| account.get(&key("profile", p)).is_some_and(|(_, deleted)| *deleted);
        for (key, time) in mac.edits.iter().filter(|(k, _)| !gone(&k.profile)) {
            let there = account.get(key);
            // If the server lost it, that's all there is, unless a device still has it.
            let has = |m: &Mac| m.engine.as_ref().unwrap().get(key).unwrap().is_some_and(|c| c.time >= *time);
            if story.restored && !macs.iter().any(has) {
                continue;
            }
            // A deletion isn't kept for ever, and that of a space is final.
            if there.is_none_or(|(t, _)| t < time) && !story.latest.get(key).is_some_and(|(t, deleted)| *deleted && (t >= time || matches!(key.kind.as_str(), "space" | "profile"))) {
                return Err(format!("mac {}'s edit of {key:?} at {time} got lost, and the account has {there:?}", mac.number));
            }
        }
    }
    // Sharing everything again loses nothing, and then all browsers show the same.
    for mac in &mut macs {
        for value in mac.here.iter().filter(|(k, _)| mac.off.contains(k.kind.as_str())).map(|(_, v)| v) {
            story.secret.remove(text(value, "title"));
        }
        mac.coming.extend(std::mem::take(&mut mac.off));
        let choice = mac.choice();
        mac.engine().choose(choice).unwrap();
    }
    settle(&mut macs, &mut story, &mut seen)?;
    let all: Vec<Things> = macs.iter().map(Mac::account).collect();
    if all[0] != all[1] || all[1] != all[2] {
        return Err("the devices differ".into());
    }
    Ok(())
}

#[test]
fn a_yes_for_items_that_outlived_their_profile_still_counts_when_the_profile_returns() {
    history(39225).unwrap();
}

#[test]
fn decisions_hold() {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let first = number("SEED").or_else(|| number("START_SEED")).unwrap_or(0);
    let runs = if number("SEED").is_some() { 1 } else { number("RUNS").unwrap_or(400) };
    let jobs = number("JOBS").unwrap_or(6).clamp(1, 8);
    let failed: Vec<(u64, String)> = std::thread::scope(|all| {
        let threads: Vec<_> = (0..jobs).map(|t| all.spawn(move || {
            (first..first + runs).filter(|s| s % jobs == t).filter_map(|s| Some((s, history(s).err()?))).collect::<Vec<_>>()
        })).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    failed.iter().take(8).for_each(|(seed, why)| println!("SEED={seed}: {why}"));
    assert!(failed.is_empty(), "{} of {runs} histories", failed.len());
}
