//! Several browsers with profiles and spaces on one account, in random histories. The browsers here do what Chromium's sync code and Tangent
//! do, including crashes that lose what wasn't stored yet. In the end all must show the same, and then an edit must reach everyone unchanged.
//!
//! RUNS=10000 cargo test --release --test browsers

#[path = "../../client/tests/common/memory.rs"]
mod memory;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use memory::{DAY, Dice, Net};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::tree::between;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Error, Key, Progress, Session};
use tangent_sync_chromium::position::{from_order, read as read_position, to_order, write as write_position};
use tangent_sync_chromium::types::{to_micros, to_ms};
use tangent_sync_chromium::{Bridge, Entity, Message, Type};

const BAR: &str = "0bc5d13f-2cba-5d74-951f-3f233fe6c908";
const OTHER: &str = "82b081ec-3dd3-529c-8475-ab6c344590dd";

thread_local! {
    static CLOCK: Cell<i64> = const { Cell::new(memory::START) };
    static RANDOM: RefCell<Dice> = const { RefCell::new(Dice(0)) };
}

/// Repeatable, like everything here.
fn random<const N: usize>() -> [u8; N] {
    RANDOM.with_borrow_mut(|dice| std::array::from_fn(|_| dice.roll(256) as u8))
}

fn new_id() -> String {
    let hex: String = random::<16>().iter().map(|b| format!("{b:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// For [`Browser::pump`]: the person goes on while it's at work, but nothing ends.
const BUSY: f64 = f64::MIN_POSITIVE;

/// The process ended here, or it has to try again after the next sync.
struct Crash;

impl From<Error> for Crash {
    fn from(why: Error) -> Crash {
        assert_eq!(why, Error::Unreadable);
        Crash
    }
}

#[derive(Clone, Default)]
struct Entry {
    /// `None`: deleted.
    contents: Option<Message>,
    changes: u64,
    sent: u64,
    version: i64,
    time: i64,
    // ProcessorEntity::InitializeCommitRequestData. Only in memory.
    requested: u64,
    bookmark_started: bool,
}

/// One of Chromium's change processors with its data.
#[derive(Clone, Default)]
struct Part {
    entries: BTreeMap<String, Entry>,
    number: Option<i64>,
    /// Links whose icon wasn't read from disk yet. Only in memory.
    no_icon: BTreeSet<String>,
}

impl Part {
    // ProcessorEntityMetadata::RecordLocalUpdate and ClientTagBasedDataTypeProcessor::PutImpl.
    fn put(&mut self, hash: String, contents: Message) {
        let e = self.entries.entry(hash).or_default();
        if e.changes == 0 && e.contents.is_none() {
            e.version = -1; // kUncommittedVersion
        }
        if e.contents.as_ref() == Some(&contents) {
            return;
        }
        e.time = CLOCK.get();
        e.contents = Some(contents);
        e.changes += 1;
    }

    // Tangent keeps ProcessorEntity::RecordLocalDeletion even without an outstanding request.
    // BookmarkModelObserverImpl::ProcessDelete tests whether a commit could have started.
    fn delete(&mut self, t: Type, hash: &str) {
        let e = self.entries.get_mut(hash).unwrap();
        e.contents = None;
        e.changes += 1;
        e.time = CLOCK.get();
        if t == Type::Bookmarks && e.version == -1 && !e.bookmark_started {
            self.entries.remove(hash);
        }
    }

    // ClearTransientSyncState drops outstanding requests. SyncedBookmarkTracker marks every loaded node as possibly sent.
    fn disconnect(&mut self, t: Type, restart: bool) {
        if t == Type::Bookmarks && restart {
            self.no_icon = self.live().filter(|(_, m)| m.number(15) == Some(1)).map(|(h, _)| h.clone()).collect();
        }
        for e in self.entries.values_mut() {
            e.requested = e.sent;
            if t == Type::Bookmarks && restart {
                e.bookmark_started = true;
            }
        }
    }

    /// Returns also whether there's more. BookmarkLocalChangesBuilder leaves out a link until its icon was read from disk.
    fn fetch(&mut self, t: Type) -> (Vec<(String, u64)>, bool) {
        let no_icon = std::mem::take(&mut self.no_icon);
        let (more, changes): (Vec<_>, Vec<_>) = self.changes().into_iter().partition(|(hash, _)| no_icon.contains(hash) && self.entries[hash].contents.is_some());
        for (hash, n) in &changes {
            let e = self.entries.get_mut(hash).unwrap();
            e.requested = *n;
            e.bookmark_started |= t == Type::Bookmarks;
        }
        (changes, !more.is_empty())
    }

    // OnCommitCompleted acknowledges only the fetched sequence and releases all outstanding requests.
    fn confirm(&mut self, t: Type, changes: Vec<(String, u64)>, done: tangent_sync_chromium::Committed) {
        for (hash, change) in changes.into_iter().filter(|(h, _)| !done.later.contains(h)) {
            let e = self.entries.get_mut(&hash).unwrap();
            assert!(change > e.sent && change <= e.changes);
            assert!(done.number > e.version, "ReceiveCommitResponse would ignore this");
            (e.sent, e.version) = (change, done.number);
            if e.contents.is_none() && e.changes == e.sent {
                self.entries.remove(&hash);
            }
        }
        self.disconnect(t, false);
        self.number = Some(done.number);
    }

    fn changes(&self) -> Vec<(String, u64)> {
        self.entries.iter().filter(|(_, e)| e.changes > e.requested.max(e.sent)).map(|(h, e)| (h.clone(), e.changes)).collect()
    }

    /// Everything here is new to the account, as after `ClearMetadata` and `MergeFullSyncData`.
    fn start_over(&mut self, now: i64) {
        self.entries.retain(|_, e| e.contents.is_some());
        self.entries.values_mut().for_each(|e| *e = Entry { contents: e.contents.take(), changes: 1, version: -1, time: now, ..Entry::default() });
        self.number = Some(0);
    }

    fn entity(&self, hash: &str) -> Entity {
        let e = &self.entries[hash];
        Entity { hash: hash.into(), version: e.version, time: e.time, deleted: e.contents.is_none(), contents: e.contents.clone().unwrap_or_default(), ..Entity::default() }
    }

    fn live(&self) -> impl Iterator<Item = (&String, &Message)> {
        self.entries.iter().filter_map(|(h, e)| Some((h, e.contents.as_ref()?)))
    }
}

#[derive(Clone, Default)]
struct Profile {
    parts: BTreeMap<Type, Part>,
    /// A kind that the browser has no recorder for, so it says everything that's here each time.
    plain: BTreeMap<String, Value>,
}

/// Every browser comes with this one, under this ID.
const BUILT_IN: &str = "485bf7d3-0215-45af-87dc-538868000001";
const DEFAULT_SEARCH: &str = "setting\ndefault_search_provider.guid";

fn field(m: &Message, n: u32) -> String {
    m.text(n).unwrap_or("").into()
}

fn meta(m: &Message, key: &str) -> Option<String> {
    m.messages(6).iter().find(|e| e.text(1) == Some(key)).map(|e| field(e, 2))
}

fn with_meta(mut m: Message, key: &str, text: &str) -> Message {
    let others: Vec<Message> = m.messages(6).into_iter().filter(|e| e.text(1) != Some(key)).collect();
    m.remove(&[6]);
    let mut e = Message::default();
    e.add(1, key);
    e.add(2, text);
    others.into_iter().chain([e]).for_each(|e| m.add(6, e));
    m
}

fn bytes(m: &Message) -> Vec<u8> {
    read_position(&m.message(16).unwrap()).unwrap()
}

impl Profile {
    fn marks(&mut self) -> &mut Part {
        self.parts.entry(Type::Bookmarks).or_default()
    }

    fn mark(&self, id: &str) -> Option<&Message> {
        self.parts.get(&Type::Bookmarks)?.entries.get(&Type::Bookmarks.hash(id))?.contents.as_ref()
    }

    fn children(&self, parent: &str) -> Vec<&Message> {
        let mut all: Vec<&Message> = self.parts.get(&Type::Bookmarks).into_iter().flat_map(|p| p.live()).map(|(_, m)| m).filter(|m| m.text(14) == Some(parent)).collect();
        all.sort_by_key(|m| bytes(m));
        all
    }

    fn own(&self, key: &str, text: Option<&str>) -> Option<String> {
        let all = self.parts.get(&Type::Bookmarks)?;
        let found: Vec<String> = all.live().filter(|(_, m)| meta(m, key).is_some_and(|t| text.is_none_or(|w| w == t))).map(|(_, m)| field(m, 10)).collect();
        assert!(found.len() < 2, "two folders for the same thing");
        found.into_iter().next()
    }

    fn add(&mut self, id: &str, parent: &str, at: usize, link: Option<&str>, title: &str) {
        let siblings = self.children(parent);
        let at = at.min(siblings.len());
        let order = |i: usize| siblings.get(i).map(|m| to_order(&bytes(m)));
        let position = from_order(&between(at.checked_sub(1).and_then(order).as_deref(), order(at).as_deref()), id);
        let mut m = Message::default();
        m.add(15, if link.is_some() { 1 } else { 2 });
        link.into_iter().for_each(|url| m.add(1, url));
        m.add(10, id);
        m.add(11, title);
        m.add(14, parent);
        m.add(16, write_position(position));
        self.marks().put(Type::Bookmarks.hash(id), m);
    }

    fn ensure(&mut self, key: &str, text: &str) -> String {
        let root = self.own("tangent.root", None).unwrap_or_else(|| {
            let id = new_id();
            self.add(&id, OTHER, 99, None, "Tangent");
            self.change(&id, |m| with_meta(m, "tangent.root", "1"));
            id
        });
        self.own(key, Some(text)).unwrap_or_else(|| {
            let id = new_id();
            self.add(&id, &root, 99, None, "");
            self.change(&id, |m| with_meta(m, key, text));
            id
        })
    }

    fn change(&mut self, id: &str, how: impl FnOnce(Message) -> Message) {
        let m = self.mark(id).unwrap().clone();
        self.marks().put(Type::Bookmarks.hash(id), how(m));
    }

    fn below(&self, id: &str) -> Vec<String> {
        let mut all = vec![id.to_string()];
        let mut i = 0;
        while i < all.len() {
            all.extend(self.children(&all[i]).iter().map(|m| field(m, 10)));
            i += 1;
        }
        all
    }

    fn remove(&mut self, id: &str) {
        for id in self.below(id).into_iter().rev() {
            self.marks().delete(Type::Bookmarks, &Type::Bookmarks.hash(&id));
        }
    }

    /// Like Chromium: parents before what's in them, and deletions at the end. Panics where Chromium would ignore an update.
    fn update_marks(&mut self, entities: Vec<Entity>) {
        let (gone, mut new): (Vec<_>, Vec<_>) = entities.into_iter().partition(|e| e.deleted);
        let mut left = BTreeSet::new();
        while !new.is_empty() {
            let coming: BTreeSet<String> = new.iter().map(|e| field(&e.contents, 10)).collect();
            let (now, wait): (Vec<_>, Vec<_>) = new.into_iter().partition(|e| !coming.contains(&field(&e.contents, 14)));
            assert!(!now.is_empty(), "folders inside each other");
            new = wait;
            for e in now {
                if self.marks().entries.get(&e.hash).is_some_and(|old| old.changes > old.sent) {
                    continue; // BookmarkRemoteUpdatesHandler::ProcessConflict
                }
                let (id, parent) = (field(&e.contents, 10), field(&e.contents, 14));
                assert_eq!(e.hash, Type::Bookmarks.hash(&id));
                // GetParentNode finds none, because the person has just deleted it, or it was left out here for such a reason. Nothing says so.
                if left.contains(&parent) || (self.mark(&parent).is_none() && self.unsent(&parent)) {
                    if self.mark(&id).is_none() {
                        left.insert(id);
                    }
                    continue;
                }
                // Tangent leaves it where it is. BookmarkModel::Move would end Chromium.
                if self.below(&id).contains(&parent) && self.below(&id).iter().any(|id| self.unsent(id)) {
                    continue;
                }
                assert!(parent == BAR || parent == OTHER || self.mark(&parent).is_some_and(|p| p.number(15) == Some(2)), "no folder to put {id} in: {parent} is {:?}", self.mark(&parent));
                assert!(!self.below(&id).contains(&parent), "into itself");
                if let Some(tab) = self.mark(&id).and_then(|m| meta(m, "tangent.tab_uuid")) {
                    assert_eq!(meta(&e.contents, "tangent.tab_uuid"), Some(tab), "a live tab lost its place");
                }
                self.give(Type::Bookmarks, e);
            }
        }
        for e in gone {
            if self.marks().entries.get(&e.hash).is_some_and(|old| old.changes > old.sent) {
                continue;
            }
            let Some(m) = self.parts[&Type::Bookmarks].entries.get(&e.hash).and_then(|e| e.contents.clone()) else { continue };
            // Tangent leaves a folder if there's something in it that was never sent.
            let all = self.below(&field(&m, 10));
            if all.iter().any(|id| self.unsent(id)) {
                continue;
            }
            for id in all {
                self.marks().entries.remove(&Type::Bookmarks.hash(&id));
            }
        }
    }

    /// Few numbers, so that devices which join have some in common.
    fn edit_card(&mut self, dice: &mut Dice, text: &str) {
        let addresses: Vec<String> = self.parts.get(&Type::Addresses).into_iter().flat_map(|p| p.live()).map(|(_, m)| field(m, 15)).collect();
        let part = self.parts.entry(Type::Payments).or_default();
        let some = part.live().nth(dice.roll(3)).map(|(h, m)| (h.clone(), m.clone()));
        let Some((hash, mut m)) = some.filter(|_| dice.chance(70.0)) else {
            let (name, mut m) = (format!("card\n{}", new_id()), Message::default());
            let mut card = json!({"number": format!("424242424242000{}", dice.roll(3)), "nickname": text});
            if !addresses.is_empty() {
                card["address"] = json!(addresses[dice.roll(addresses.len())]);
            }
            m.add(1, name.as_str());
            m.add(2, card.to_string().as_str());
            return part.put(Type::Payments.hash(&name), m);
        };
        let mut card: Value = serde_json::from_str(&field(&m, 2)).unwrap();
        match dice.roll(5) {
            0 => return part.delete(Type::Payments, &hash),
            1 => drop(card.as_object_mut().unwrap().remove("address")),
            2 | 3 if !addresses.is_empty() => card["address"] = json!(addresses[dice.roll(addresses.len())]),
            _ => card["nickname"] = json!(text),
        }
        m.set(2, card.to_string().as_str());
        part.put(hash, m);
    }

    /// Few keywords, so that devices which join have some in common.
    fn edit_engine(&mut self, dice: &mut Dice, text: &str) {
        let chosen = self.default_search();
        let part = self.parts.entry(Type::SearchEngines).or_default();
        let some = part.live().nth(dice.roll(3)).map(|(h, m)| (h.clone(), m.clone()));
        if let Some((hash, mut m)) = some.filter(|_| dice.chance(60.0)) {
            if dice.chance(30.0) && chosen.as_deref() != m.text(18) {
                return part.delete(Type::SearchEngines, &hash);
            }
            m.set(1, text);
            part.put(hash, m);
        } else {
            let (id, keyword) = if dice.chance(30.0) { (BUILT_IN.into(), "built in".into()) } else { (new_id(), format!("w{}", dice.roll(3))) };
            let mut m = Message::default();
            [(1, text), (2, &keyword), (4, "https://w.example/?q={searchTerms}"), (18, &id)].iter().for_each(|(n, t)| m.add(*n, *t));
            m.add(27, 1);
            part.put(Type::SearchEngines.hash(&id), m);
        }
        let all: Vec<String> = part.live().map(|(_, m)| field(m, 18)).collect();
        if !all.is_empty() && dice.chance(50.0) {
            let mut m = Message::default();
            m.add(1, DEFAULT_SEARCH);
            m.add(2, json!(all[dice.roll(all.len())]).to_string().as_str());
            self.parts.entry(Type::Preferences).or_default().put(Type::Preferences.hash(DEFAULT_SEARCH), m);
        }
    }

    /// The ID of the engine that the person chose.
    fn default_search(&self) -> Option<String> {
        let entry = self.parts.get(&Type::Preferences)?.entries.get(&Type::Preferences.hash(DEFAULT_SEARCH))?.contents.as_ref()?;
        Some(serde_json::from_str::<Value>(entry.text(2)?).ok()?.as_str()?.into())
    }

    fn card(&self, m: &Message) -> Value {
        let mut card: Value = serde_json::from_str(&field(m, 2)).unwrap();
        let address = card["address"].as_str().and_then(|id| self.parts.get(&Type::Addresses)?.live().find(|(_, m)| field(m, 15) == id));
        card["address"] = json!(address.map(|(_, m)| field(m, 21)));
        card
    }

    fn unsent(&self, id: &str) -> bool {
        self.parts[&Type::Bookmarks].entries.get(&Type::Bookmarks.hash(id)).is_some_and(|e| e.changes > e.sent)
    }

    fn update(&mut self, t: Type, entities: Vec<Entity>) {
        match t {
            Type::Bookmarks => self.update_marks(entities),
            Type::Addresses => self.update_addresses(entities),
            Type::Forms => entities.into_iter().for_each(|e| self.update_form(e)),
            _ => entities.into_iter().for_each(|e| self.give(t, e)),
        }
    }

    /// AutofillProfileSyncDifferenceTracker::IncorporateRemoteProfile. Of two equal addresses it keeps the one with the higher ID, and records that
    /// the other was deleted. It compares with what was there before and isn't in the same batch.
    fn update_addresses(&mut self, entities: Vec<Entity>) {
        let part = self.parts.entry(Type::Addresses).or_default();
        let mut others: BTreeMap<String, Message> = part.live().map(|(h, m)| (h.clone(), m.clone())).collect();
        for e in entities {
            let hash = e.hash.clone();
            let part = &self.parts[&Type::Addresses];
            let waits = part.entries.get(&hash).is_some_and(|old| old.changes > old.sent);
            let new = Some(e.contents.clone()).filter(|_| !waits && !e.deleted && !others.contains_key(&hash));
            if !waits {
                others.remove(&hash);
            }
            self.give(Type::Addresses, e);
            let Some(new) = new else { continue };
            let Some((twin, old)) = others.iter().find(|(_, m)| field(m, 21) == field(&new, 21)).map(|(h, m)| (h.clone(), m.clone())) else { continue };
            let gone = if field(&new, 15) > field(&old, 15) {
                others.remove(&twin);
                twin
            } else {
                hash
            };
            self.parts.get_mut(&Type::Addresses).unwrap().delete(Type::Addresses, &gone);
        }
    }

    /// AutocompleteSyncBridge: the first use is the earliest that either side knows, and the last is the latest. If that isn't what arrived, it's a
    /// change of its own.
    fn update_form(&mut self, e: Entity) {
        let part = self.parts.entry(Type::Forms).or_default();
        let old = part.entries.get(&e.hash).filter(|old| old.changes == old.sent).and_then(|old| old.contents.clone()).filter(|_| !e.deleted);
        let (hash, mut merged) = (e.hash.clone(), e.contents.clone());
        self.give(Type::Forms, e);
        let Some(old) = old else { return };
        let times: BTreeSet<i64> = old.numbers(3).into_iter().chain(merged.numbers(3)).collect();
        merged.remove(&[3]);
        [times.first(), times.last().filter(|_| times.len() > 1)].into_iter().flatten().for_each(|t| merged.add(3, *t));
        self.parts.get_mut(&Type::Forms).unwrap().put(hash, merged);
    }

    fn give(&mut self, t: Type, e: Entity) {
        let part = self.parts.get_mut(&t).unwrap();
        if let Some(old) = part.entries.get(&e.hash) {
            // ResolveConflict leaves the entry alone. ProcessIncrementalUpdate still writes the type state.
            if old.changes > old.sent {
                return;
            }
            assert!(e.version > old.version, "Chromium ignores what it thinks it has");
            assert!(old.changes == old.sent, "a change is lost");
        }
        if e.deleted {
            assert!(t != Type::Visits, "that would end Chromium");
            part.entries.remove(&e.hash);
        } else {
            let entry = part.entries.entry(e.hash).or_default();
            entry.contents = Some(e.contents);
            entry.time = e.time;
            entry.version = e.version;
        }
    }

    /// Tangent gives every saved tab its own tab ID.
    fn name_tabs(&mut self) {
        let new: Vec<String> = self.marks().live().filter(|(_, m)| m.number(15) == Some(1) && meta(m, "tangent.tab_uuid").is_none()).map(|(_, m)| field(m, 10)).collect();
        for id in new {
            self.change(&id, |m| with_meta(m, "tangent.tab_uuid", &new_id()));
        }
    }

    /// History removes what an entry says, and then the entry.
    fn follow_deletions(&mut self) {
        let part = self.parts.entry(Type::VisitDeletions).or_default();
        let all: Vec<(String, Value, i64)> = part.live().map(|(h, m)| (h.clone(), serde_json::from_str(&field(m, 2)).unwrap(), part.entries[h].time)).collect();
        for (hash, what, time) in all {
            let matches = |visit: &Message| {
                let at = visit.number(1).unwrap().div_euclid(1000) - to_micros(0).unwrap() / 1000;
                let range = what["from"].as_i64().map(|from| from..=what["to"].as_i64().unwrap());
                what["url"].as_str().is_none_or(|url| visit.messages(3)[0].text(2) == Some(url)) && range.unwrap_or(0..=time).contains(&at)
            };
            let visits = self.parts.entry(Type::Visits).or_default();
            visits.entries.retain(|_, e| !matches(e.contents.as_ref().unwrap()));
            self.parts.get_mut(&Type::VisitDeletions).unwrap().delete(Type::VisitDeletions, &hash);
        }
    }
}

struct Browser {
    engine: Option<Engine>,
    bridge: Bridge,
    session: Session,
    /// In the order of the sidebar: what it's called here, the title, the profile.
    spaces: Vec<(String, String, String)>,
    names: Vec<(String, String)>,
    profiles: BTreeMap<String, Profile>,
    stored: BTreeMap<String, Profile>,
    /// Said once it's stored.
    confirm: Vec<(String, &'static str, String, String, i64)>,
    running: BTreeSet<(String, Type)>,
    on: bool,
    joining: bool,
    /// A version that has fewer settings, and can't use some of what it's offered.
    old: bool,
    /// The account's names of the profiles and spaces that the person deleted here.
    deleted: Vec<String>,
}

impl Browser {
    fn new(session: Session) -> Browser {
        let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
        let bridge = Bridge::open(&mut engine, &session.device.id.text(), "1").unwrap();
        let mut b = Browser {
            engine: Some(engine), bridge, session, spaces: Vec::new(), names: Vec::new(), profiles: BTreeMap::new(), stored: BTreeMap::new(),
            confirm: Vec::new(), running: BTreeSet::new(), on: false, joining: false, old: false, deleted: Vec::new(),
        };
        let first = b.new_profile("Personal");
        b.spaces.push((new_id(), "Home".into(), first));
        b
    }

    fn device(&self) -> String {
        self.session.device.id.text()
    }

    fn new_profile(&mut self, title: &str) -> String {
        let id = new_id();
        self.add_profile(&id, title);
        id
    }

    fn add_profile(&mut self, id: &str, title: &str) {
        self.names.push((id.into(), title.into()));
        self.profiles.insert(id.into(), Profile::default());
        self.stored.insert(id.into(), Profile::default());
    }

    fn store(&mut self) {
        self.stored = self.profiles.clone();
        let Browser { engine: Some(engine), bridge, confirm, .. } = self else { unreachable!() };
        for (profile, part, name, local, time) in confirm.drain(..) {
            bridge.taken(engine, &profile, part, &name, &local, Some(time)).unwrap();
        }
    }

    fn stop(&mut self, restart: bool) {
        self.running.clear();
        for profile in self.profiles.values_mut() {
            for (&t, part) in &mut profile.parts {
                part.disconnect(t, restart);
            }
        }
    }

    fn crash(&mut self) {
        self.profiles = self.stored.clone();
        self.confirm.clear();
        self.stop(true);
        let mut engine = Engine::open(self.engine.take().unwrap().close(), self.session.clone(), choice()).unwrap();
        self.bridge = Bridge::open(&mut engine, &self.device(), if self.old { "1" } else { "2" }).unwrap();
        self.engine = Some(engine);
    }

    /// Starts again with a file that it can't read any more, as after an update that changed a format or lost a key. It comes up empty.
    fn lose(&mut self, dice: &mut Dice) -> String {
        self.store();
        self.crash();
        let i = dice.roll(self.names.len());
        let of = self.names[i].0.clone();
        let file = dice.roll(8);
        let profile = self.profiles.get_mut(&of).unwrap();
        let mut empty = |types: &[Type]| types.iter().for_each(|t| drop(profile.parts.insert(*t, Part::default())));
        let what = match file {
            0 => { empty(&[Type::Bookmarks]); "bookmarks" }
            1 => { empty(&[Type::Passwords]); "passwords" }
            2 => { empty(&[Type::Forms, Type::Addresses, Type::Payments, Type::SearchEngines]); profile.plain.clear(); "forms, addresses, cards and search engines" }
            3 => { empty(&[Type::ExtensionData]); "extension data" }
            4 => { empty(&[[Type::Preferences, Type::ProtectedPreferences][dice.roll(2)]]); "settings" }
            5 => {
                // Chromium resets a protected one that another program changed. What's known of it is then for nothing.
                let part = profile.parts.entry(Type::ProtectedPreferences).or_default();
                part.entries.pop_first();
                part.number = None;
                "a protected setting"
            }
            6 => { self.spaces.clear(); "spaces" }
            _ => {
                self.names.truncate(1);
                let first = &self.names[0].0;
                self.profiles.retain(|p, _| p == first);
                self.spaces.retain(|s| s.2 == *first);
                "all profiles but one, not"
            }
        };
        self.stored = self.profiles.clone();
        format!("{what} of {of}")
    }

    /// The browser's files are fine, but the sync database is another one: empty, or from a backup.
    fn replace_database(&mut self, db: Connection) {
        self.store();
        self.engine = Some(Engine::open(db, self.session.clone(), choice()).unwrap());
        self.crash();
    }

    fn backup(&self) -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        let copy = rusqlite::backup::Backup::new(self.engine.as_ref().unwrap().db(), &mut db).unwrap();
        assert_eq!(copy.step(-1).unwrap(), rusqlite::backup::StepResult::Done);
        drop(copy);
        db
    }

    /// Some of what this device remembers of the account can't be read any more. Returns of which kinds.
    fn spoil(&mut self, which: &str, dice: &mut Dice) -> Vec<String> {
        let db = self.engine.as_ref().unwrap().db();
        let ids: Vec<([u8; 16], String)> = db.prepare(&format!("SELECT id, kind FROM items WHERE {which} ORDER BY time, kind, id")).unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        let some: Vec<&([u8; 16], String)> = if ids.is_empty() { Vec::new() } else { (0..1 + dice.roll(3)).map(|_| &ids[dice.roll(ids.len())]).collect() };
        some.iter().for_each(|(id, _)| assert_eq!(db.execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ?", [id]), Ok(1)));
        some.into_iter().map(|s| s.1.clone()).collect()
    }

    /// One round of what the browser does whenever something changed. It can end at any point.
    fn pump(&mut self, dice: &mut Dice, crashes: f64, now: i64) -> Result<(), Crash> {
        CLOCK.set(now);
        let mut window = Dice(now as u64 ^ 0x5bd1_e995);
        let mut risk = || if dice.chance(crashes) { Err(Crash) } else { Ok(()) };
        self.joining = false;
        if !self.on {
            return Ok(());
        }
        let Browser { engine: Some(engine), bridge, .. } = self else { unreachable!() };
        let (names, mut spaces) = (self.names.clone(), self.spaces.clone());
        // Spaces and bookmarks come from different places, so what's in a new space can be here first.
        if crashes > 0.0 && bridge.joined(engine, "", "space")? && Dice(now as u64).chance(50.0) {
            spaces.retain(|s| bridge.shared(engine, "space", &s.0).unwrap().is_some());
        }
        bridge.offer(engine, "", "profile", names.iter().map(|(f, t)| (f.clone(), json!({"title": t}))).collect(), now)?;
        bridge.offer(engine, "", "space", spaces.iter().map(|(id, t, p)| (id.clone(), json!({"title": t, "profile": p}))).collect(), now)?;
        risk()?;
        if !bridge.joined(engine, "", "profile")? {
            let _ = bridge.join(engine, &[""], now);
            return Ok(());
        }
        self.take_profiles(&mut risk)?;
        self.take_spaces(&mut risk)?;

        let all: Vec<String> = self.profiles.keys().cloned().collect();
        let mut collected = Vec::new();
        for of in &all {
            let Browser { engine: Some(engine), bridge, profiles, stored, running, confirm, old, .. } = &mut *self else { unreachable!() };
            let profile = profiles.get_mut(of).unwrap();
            bridge.offer(engine, of, "passkey", profile.plain.clone().into_iter().collect(), now)?;
            risk()?;
            for given in bridge.take(engine, of, "passkey")? {
                if *old && given.value.as_ref().is_some_and(|v| v["site"] == "s2") {
                    bridge.passed(engine, of, "passkey", &given)?;
                    continue;
                }
                let local = given.local.unwrap_or(given.name.clone());
                match given.value {
                    Some(value) => profile.plain.insert(local.clone(), value),
                    _ => profile.plain.remove(&local),
                };
                bridge.taken(engine, of, "passkey", &given.name, &local, None)?;
                confirm.push((of.clone(), "passkey", given.name, local, given.time));
            }
            let (mut joined, mut later, mut more) = (bridge.joined(engine, of, "passkey")?, BTreeSet::new(), false);
            for t in Type::ALL {
                let part = profile.parts.entry(t).or_default();
                let goes_on = running.contains(&(of.clone(), t)) || bridge.start(engine, of, t, part.number)?;
                running.insert((of.clone(), t));
                if t == Type::Visits && part.number.is_none() {
                    part.entries.values_mut().for_each(|e| e.sent = e.changes); // it only offers visits from then on
                    part.number = Some(0);
                } else if !goes_on {
                    // Its data stays, but it's all new to the account.
                    part.start_over(now);
                    assert_eq!(bridge.first(t).len(), if t == Type::Bookmarks { 3 } else { 0 });
                }
                risk()?;
                let (changes, waits) = part.fetch(t);
                more |= waits;
                if !changes.is_empty() {
                    let done = bridge.commit(engine, of, t, changes.iter().map(|(h, _)| part.entity(h)).collect(), now);
                    if done.is_err() {
                        part.disconnect(t, false); // OnCommitCompleted without entries, or it never offers these again
                    }
                    let done = done?;
                    risk()?;
                    later.extend(done.later.iter().map(|hash| (t, hash.clone())));
                    part.confirm(t, changes, done);
                }
                joined &= bridge.joined(engine, of, t.part())?;
            }
            if !joined {
                if !more {
                    collected.push(of.as_str());
                }
                continue;
            }
            let visits = stored.get(of).and_then(|p| p.parts.get(&Type::Visits)).filter(|p| p.number.is_some());
            if let Some(visits) = visits && bridge.wants_visits(engine, of)? && !engine.must_read_everything(now)? {
                bridge.add_visits(engine, of, visits.live().map(|(_, m)| m.clone()).collect(), now)?;
                risk()?;
            }
            for t in Type::ALL {
                if t == Type::Bookmarks && more {
                    continue;
                }
                let changes = self.profiles[of].parts[&t].changes();
                let engine = self.engine.as_mut().unwrap();
                if changes.iter().any(|(hash, _)| !later.contains(&(t, hash.clone()))) {
                    continue; // made by an update just now, so they're committed first
                }
                if t == Type::Bookmarks {
                    self.bridge.folders(engine, of, self.profiles[of].parts[&t].live().map(|(_, m)| m.clone()).collect())?;
                }
                let updates = self.bridge.updates(engine, of, t)?;
                risk()?;
                // The person goes on while that's on its way.
                let action = match t {
                    Type::Bookmarks => Some(0),
                    Type::Passwords => Some(8),
                    Type::Forms => Some(9),
                    Type::Addresses => Some(10),
                    Type::ExtensionData | Type::Extensions | Type::Words => Some(11),
                    Type::SearchEngines => Some(16),
                    Type::Preferences | Type::ProtectedPreferences => Some(15),
                    Type::Payments => Some(20),
                    Type::Visits | Type::VisitDeletions => None,
                };
                if crashes > 0.0 && !updates.entities.is_empty() && action.is_some() && window.chance(40.0) {
                    let mut n = 1_000_000 + window.roll(1_000_000_000) as u64;
                    (0..1 + window.roll(3)).for_each(|_| self.edit_in(of.clone(), action, &mut window, &mut n, now));
                }
                let profile = self.profiles.get_mut(of).unwrap();
                assert!(updates.number.is_some() || updates.entities.is_empty());
                profile.update(t, updates.entities);
                let part = profile.parts.get_mut(&t).unwrap();
                part.number = updates.number.or(part.number);
                if t == Type::Bookmarks {
                    profile.name_tabs();
                    if updates.needs_favorites {
                        profile.ensure("tangent.favorites", "1");
                    }
                    updates.needs_spaces.iter().for_each(|s| { profile.ensure("tangent.space_uuid", s); });
                }
                if t == Type::VisitDeletions {
                    profile.follow_deletions();
                }
            }
        }
        if !collected.is_empty() {
            // Works once the first sync is finished.
            self.joining = self.bridge.join(self.engine.as_mut().unwrap(), &collected, now).is_err();
            risk()?;
        }
        Ok(())
    }

    fn take_profiles(&mut self, risk: &mut impl FnMut() -> Result<(), Crash>) -> Result<(), Crash> {
        for given in self.bridge.take(self.engine.as_ref().unwrap(), "", "profile")? {
            let local = given.local.clone().unwrap_or(given.name.clone());
            match &given.value {
                Some(value) => {
                    let title = value["title"].as_str().unwrap_or("").to_string();
                    if let Some(p) = self.names.iter_mut().find(|p| p.0 == local) {
                        p.1 = title;
                    } else {
                        self.add_profile(&local, &title);
                    }
                }
                None => self.drop_profile(&local),
            }
            self.bridge.taken(self.engine.as_mut().unwrap(), "", "profile", &given.name, &local, Some(given.time))?;
            risk()?;
        }
        let order = self.bridge.order(self.engine.as_ref().unwrap(), "profile")?;
        self.names.sort_by_key(|p| order.iter().position(|o| *o == p.0));
        Ok(())
    }

    /// Its spaces move to the first of the others. If it's the last one, that's a new one.
    fn drop_profile(&mut self, local: &str) {
        if !self.profiles.contains_key(local) {
            return;
        }
        if self.names.len() == 1 {
            self.new_profile("Personal");
        }
        self.running.retain(|r| r.0 != local);
        self.names.retain(|p| p.0 != local);
        let moving: Vec<String> = self.spaces.iter().filter(|s| s.2 == local).map(|s| s.0.clone()).collect();
        for space in moving {
            let to = self.names[0].0.clone();
            self.move_space(&space, &to);
        }
        self.profiles.remove(local);
        self.stored.remove(local);
        self.confirm.retain(|c| c.0 != local);
    }

    fn take_spaces(&mut self, risk: &mut impl FnMut() -> Result<(), Crash>) -> Result<(), Crash> {
        for given in self.bridge.take(self.engine.as_ref().unwrap(), "", "space")? {
            let local = given.local.clone().unwrap_or(given.name.clone());
            if let Some(value) = &given.value {
                let (title, home) = (value["title"].as_str().unwrap_or("").to_string(), value["profile"].as_str().unwrap().to_string());
                if !self.spaces.iter().any(|s| s.0 == local) {
                    self.spaces.push((local.clone(), String::new(), home.clone()));
                }
                if self.spaces.iter().any(|s| s.0 == local && s.2 != home) {
                    self.move_space(&local, &home);
                }
                self.spaces.iter_mut().find(|s| s.0 == local).unwrap().1 = title;
            } else {
                self.drop_space(&local);
            }
            self.bridge.taken(self.engine.as_mut().unwrap(), "", "space", &given.name, &local, Some(given.time))?;
            risk()?;
        }
        let order = self.bridge.order(self.engine.as_ref().unwrap(), "space")?;
        self.spaces.sort_by_key(|s| order.iter().position(|o| *o == s.0).unwrap_or(order.len()));
        Ok(())
    }

    /// As in Tangent: copy, switch, remove. All of it is stored before anything else happens.
    fn move_space(&mut self, space: &str, to: &str) {
        self.copy_space(space, to);
        self.finish_moving(space, to);
    }

    fn copy_space(&mut self, space: &str, to: &str) {
        let from = self.spaces.iter().find(|s| s.0 == space).unwrap().2.clone();
        let source = self.profiles[&from].clone();
        let target = self.profiles.get_mut(to).unwrap();
        if let Some(folder) = source.own("tangent.space_uuid", Some(space)) {
            let new = target.ensure("tangent.space_uuid", space);
            for id in &source.below(&folder)[1..] {
                let mut m = source.mark(id).unwrap().clone();
                if m.text(14) == Some(&folder) {
                    m.set(14, new.as_str());
                }
                target.marks().put(Type::Bookmarks.hash(id), m);
            }
        }
    }

    fn finish_moving(&mut self, space: &str, to: &str) {
        let here = self.spaces.iter_mut().find(|s| s.0 == space).unwrap();
        let from = std::mem::replace(&mut here.2, to.into());
        self.drop_folder(space, &from);
        self.stored = self.profiles.clone();
    }

    fn drop_folder(&mut self, space: &str, profile: &str) {
        let profile = self.profiles.get_mut(profile).unwrap();
        if let Some(folder) = profile.own("tangent.space_uuid", Some(space)) {
            profile.remove(&folder);
        }
    }

    fn drop_space(&mut self, space: &str) {
        let Some(i) = self.spaces.iter().position(|s| s.0 == space) else { return };
        let (_, _, profile) = self.spaces.remove(i);
        self.drop_folder(space, &profile);
        self.stored = self.profiles.clone();
    }

    /// The person does something.
    fn edit(&mut self, dice: &mut Dice, n: &mut u64, now: i64) {
        let of = self.names[dice.roll(self.names.len())].0.clone();
        self.edit_in(of, None, dice, n, now);
    }

    fn edit_in(&mut self, of: String, action: Option<usize>, dice: &mut Dice, n: &mut u64, now: i64) {
        CLOCK.set(now);
        *n += 1;
        let text = format!("{n}");
        let folders: Vec<String> = self.names.iter().map(|p| p.0.clone()).collect();
        let device = self.device();
        let spaces: Vec<String> = self.spaces.iter().filter(|s| s.2 == of).map(|s| s.0.clone()).collect();
        let any_space = (!self.spaces.is_empty()).then(|| dice.roll(self.spaces.len()));
        let profile = self.profiles.get_mut(&of).unwrap();
        match action.unwrap_or_else(|| dice.roll(20)) {
            0..8 => {
                let mut places = vec![BAR.to_string(), OTHER.to_string(), profile.ensure("tangent.favorites", "1")];
                places.extend(spaces.iter().map(|s| profile.ensure("tangent.space_uuid", s)));
                let own = |m: &Message| m.messages(6).iter().any(|e| matches!(e.text(1), Some("tangent.root" | "tangent.favorites" | "tangent.space_uuid")));
                let items: Vec<(String, bool)> = profile.marks().live().filter(|(_, m)| !own(m)).map(|(_, m)| (field(m, 10), m.number(15) == Some(2))).collect();
                places.extend(items.iter().filter(|i| i.1).map(|i| i.0.clone()));
                let (place, at) = (places[dice.roll(places.len())].clone(), dice.roll(4));
                let item = (!items.is_empty()).then(|| items[dice.roll(items.len())].0.clone());
                match (dice.roll(10), item) {
                    (0..4, _) | (_, None) => {
                        // Few titles, so that devices which join have some in common.
                        let title = format!("t{}", dice.roll(5));
                        let url = format!("https://{title}.example/");
                        profile.add(&new_id(), &place, at, dice.chance(70.0).then_some(&url), &title);
                        profile.name_tabs();
                    }
                    (4..6, Some(item)) => {
                        if !profile.below(&item).contains(&place) {
                            let m = profile.mark(&item).unwrap().clone();
                            let order = |m: Option<&&Message>| m.map(|m| to_order(&bytes(m)));
                            let siblings: Vec<&Message> = profile.children(&place).into_iter().filter(|m| m.text(10) != Some(&item)).collect();
                            let at = at.min(siblings.len());
                            let position = from_order(&between(order(at.checked_sub(1).and_then(|i| siblings.get(i))).as_deref(), order(siblings.get(at)).as_deref()), &item);
                            let mut moved = m;
                            moved.set(14, place.as_str());
                            moved.set(16, write_position(position));
                            profile.change(&item, |_| moved);
                        }
                    }
                    (6, Some(item)) => profile.change(&item, |mut m| { m.set(11, text.as_str()); m }),
                    (7, Some(item)) => profile.change(&item, |m| with_meta(m, "tangent.icon", &text)),
                    (8, Some(item)) => profile.change(&item, |mut m| { m.set(17, now); m }), // only opened
                    (_, Some(item)) => profile.remove(&item),
                }
            }
            8 => {
                let mut m = Message::default();
                let user = format!("u{}", dice.roll(2));
                [(2, "https://a.example/"), (3, "https://a.example/login"), (6, user.as_str()), (8, text.as_str())].iter().for_each(|(n, t)| m.add(*n, *t));
                [(11, to_micros(now).unwrap()), (14, *n as i64)].iter().for_each(|(f, v)| m.add(*f, *v));
                let hash = Type::Passwords.hash(&format!("https%3A//a.example/login||{user}||https%3A//a.example/"));
                let part = profile.parts.entry(Type::Passwords).or_default();
                if dice.chance(20.0) && part.entries.get(&hash).is_some_and(|e| e.contents.is_some()) { part.delete(Type::Passwords, &hash) } else { part.put(hash, m) }
            }
            9 => {
                let mut m = Message::default();
                m.add(1, "q");
                m.add(2, format!("v{}", dice.roll(3)).as_str());
                let (hash, part) = (Type::Forms.hash(&format!("autofill_entry|q|{}", field(&m, 2))), profile.parts.entry(Type::Forms).or_default());
                let before = part.entries.get(&hash).and_then(|e| e.contents.as_ref()).and_then(|m| m.numbers(3).into_iter().min());
                before.into_iter().chain([to_micros(now).unwrap()]).for_each(|t| m.add(3, t));
                part.put(hash, m);
            }
            10 => {
                let part = profile.parts.entry(Type::Addresses).or_default();
                let some = part.live().next().map(|(h, m)| (h.clone(), m.clone()));
                let id = some.as_ref().filter(|_| dice.chance(60.0)).map_or_else(new_id, |(_, m)| field(m, 15));
                let mut m = Message::default();
                m.add(15, id.as_str());
                m.add(21, format!("n{}", dice.roll(3)).as_str());
                m.add(22, *n as i64);
                part.put(Type::Addresses.hash(&id), m);
                let mut more = Dice(now as u64 ^ *n);
                if more.chance(60.0) {
                    profile.edit_card(&mut more, &text);
                }
            }
            11 => {
                let key = format!("k{}", dice.roll(2));
                let mut m = Message::default();
                [(1, "ext"), (2, &key), (3, &format!("{{\"n\":{n}}}"))].iter().for_each(|(n, t)| m.add(*n, *t));
                profile.parts.entry(Type::ExtensionData).or_default().put(Type::ExtensionData.hash(&format!("ext/{key}")), m);
                let mut more = Dice(now as u64 ^ *n);
                let (mut m, id) = (Message::default(), "a".repeat(32));
                let (t, name) = if more.chance(50.0) { (Type::Extensions, id) } else { (Type::Words, format!("word{}", more.roll(2))) };
                m.add(1, name.as_str());
                if t == Type::Extensions {
                    m.add(2, format!("1.{}", more.roll(3)).as_str());
                    m.add(4, more.chance(50.0));
                }
                let (part, hash) = (profile.parts.entry(t).or_default(), t.hash(&name));
                if more.chance(30.0) && part.entries.get(&hash).is_some_and(|e| e.contents.is_some()) {
                    part.delete(t, &hash);
                } else {
                    part.put(hash, m);
                }
            }
            12 | 13 => {
                let (mut m, mut step) = (Message::default(), Message::default());
                let at = to_micros(now).unwrap() + dice.roll(999) as i64;
                m.add(1, at);
                m.add(2, device.as_str());
                step.add(2, format!("https://v{}.example/", dice.roll(3)).as_str());
                m.add(3, step);
                profile.parts.entry(Type::Visits).or_default().put(Type::Visits.hash(&at.to_string()), m);
            }
            14 => {
                let from = now - [DAY, 1000][dice.roll(2)];
                let what = match dice.roll(3) {
                    0 => json!({"from": from, "to": now}),
                    1 => json!({"url": "https://v1.example/"}),
                    _ => json!({"url": "https://v1.example/", "from": from, "to": now - dice.roll(1000) as i64}),
                };
                let name = format!("visits-deleted\n{}", new_id());
                let mut m = Message::default();
                m.add(1, name.as_str());
                m.add(2, what.to_string().as_str());
                // The visits go in the same write as this entry, which is for the others.
                let part = profile.parts.entry(Type::VisitDeletions).or_default();
                let hash = Type::VisitDeletions.hash(&name);
                part.put(hash, m);
                let all = part.entries.clone();
                profile.follow_deletions();
                profile.parts.get_mut(&Type::VisitDeletions).unwrap().entries = all;
            }
            15 => {
                let state = json!({"state": (["allow", "ask", "block"][dice.roll(3)])});
                let (t, name, value) = match if self.old { 0 } else { dice.roll(7) } {
                    0 | 1 => (Type::Preferences, "setting\ns0", json!(n)),
                    2 => (Type::Preferences, "setting\ns1", json!({text: {"a": n}})), // all of it is replaced
                    3 => (Type::Preferences, "site-setting\nzoom\na.example", json!(25 + *n % 475)),
                    4 => (Type::Preferences, "permission\ngeolocation\nhttps://a.example:443\n*", state),
                    5 => (Type::ProtectedPreferences, "setting\nhomepage", json!(format!("https://a.example/{n}"))),
                    _ => (Type::ProtectedPreferences, "permission\nfile-system-write-guard\nhttps://a.example:443\n*", state),
                };
                let (hash, part) = (t.hash(name), profile.parts.entry(t).or_default());
                if dice.chance(20.0) && part.entries.get(&hash).is_some_and(|e| e.contents.is_some()) {
                    part.delete(t, &hash);
                } else {
                    let mut m = Message::default();
                    m.add(1, name);
                    m.add(2, value.to_string().as_str());
                    part.put(hash, m);
                }
            }
            16 => {
                let id = profile.plain.keys().next().cloned().filter(|_| dice.chance(50.0)).unwrap_or_else(new_id);
                if dice.chance(60.0) {
                    profile.edit_engine(dice, &text);
                } else if dice.chance(20.0) {
                    profile.plain.remove(&id);
                    self.bridge.removed(self.engine.as_mut().unwrap(), &of, "passkey", &id, now).unwrap();
                } else {
                    profile.plain.insert(id, json!({"site": format!("s{}", dice.roll(if self.old { 2 } else { 3 }))}));
                }
            }
            17 => match (dice.roll(4), any_space) {
                (0, _) | (_, None) => {
                    let id = new_id();
                    self.spaces.insert(dice.roll(self.spaces.len() + 1), (id.clone(), format!("S{}", dice.roll(3)), of));
                    if Dice(now as u64).chance(50.0) {
                        let folder = profile.ensure("tangent.space_uuid", &id);
                        profile.add(&new_id(), &folder, 0, Some("https://new.example/"), &text);
                        profile.name_tabs();
                    }
                }
                (1, Some(i)) => self.spaces[i].1 = text,
                (2, Some(i)) => {
                    let space = self.spaces.remove(i);
                    self.spaces.insert(dice.roll(self.spaces.len() + 1), space);
                }
                (_, Some(i)) => {
                    let id = self.spaces[i].0.clone();
                    self.drop_space(&id);
                    self.removed("space", &id, now);
                }
            },
            18 => {
                if let Some((id, _, home)) = any_space.map(|i| self.spaces[i].clone()).filter(|s| s.2 != of) {
                    self.copy_space(&id, &of);
                    // Others can look at it halfway.
                    if dice.chance(50.0) && self.pump(dice, 0.0, now).is_err() {}
                    if self.profiles.contains_key(&of) {
                        match self.spaces.iter().find(|s| s.0 == id) {
                            Some(space) if space.2 == home => self.finish_moving(&id, &of),
                            Some(space) if space.2 == of => {}
                            _ => self.drop_folder(&id, &of), // others moved or deleted it meanwhile
                        }
                    }
                }
            }
            20 => profile.edit_card(dice, &text),
            _ => match dice.roll(4) {
                0 | 1 if folders.len() < 4 => {
                    self.new_profile(&format!("P{}", dice.roll(3)));
                }
                2 => {
                    self.drop_profile(&of);
                    self.removed("profile", &of, now);
                }
                _ => self.names.iter_mut().find(|p| p.0 == of).unwrap().1 = text,
            },
        }
    }

    fn removed(&mut self, part: &str, local: &str, now: i64) {
        self.deleted.extend(self.bridge.shared(self.engine.as_ref().unwrap(), part, local).unwrap());
        self.bridge.removed(self.engine.as_mut().unwrap(), "", part, local, now).unwrap();
    }

    fn trace(&self) -> String {
        let e = self.engine.as_ref().unwrap();
        let kind = std::env::var("TRACE").unwrap();
        let mut rows = e.db().prepare("SELECT profile, time, gone, waiting, fresh FROM items WHERE kind = ?").unwrap();
        let rows: Vec<String> = rows.query_map([&kind], |r| Ok(format!("{}/{}{}{}{}", &r.get::<_, String>(0)?.get(..4).unwrap_or(""), r.get::<_, i64>(1)? % 10_000_000, if r.get(2)? { " gone" } else { "" }, if r.get(3)? { " waiting" } else { "" }, if r.get(4)? { " fresh" } else { "" }))).unwrap().map(Result::unwrap).collect();
        let parts: Vec<String> = self.profiles.iter().map(|(f, p)| format!("{f}={}: {:?}", self.bridge.shared(e, "profile", f).unwrap().unwrap_or_default().get(..4).unwrap_or(""), p.parts.iter().filter(|(t, _)| t.kinds().contains(&kind.as_str())).map(|(_, p)| (p.number, p.entries.values().map(|e| (e.contents.is_some(), e.changes, e.sent, e.version)).collect::<Vec<_>>())).collect::<Vec<_>>())).collect();
        let own = if kind == "space" { format!("{:?}", self.spaces) } else if kind == "profile" { format!("{:?}", self.names) } else { format!("{parts:?}") };
        let records: Vec<String> = e.list_with_deletions(&kind, "").unwrap_or_default().iter().map(|c| format!("{} {}{}", &c.key.name[..4], c.time % 10_000_000, c.value.as_ref().map(|v| format!(" {} {} {}", v["title"], v["order"], v["profile"])).unwrap_or_default())).collect();
        let mut known = e.db().prepare("SELECT profile, name, called, number, CASE WHEN digest IS NULL THEN 'again' WHEN length(digest) = 1 THEN hex(digest) ELSE '' END FROM app_shown WHERE part = ?").unwrap();
        let known: Vec<String> = known.query_map([&kind], |r| Ok(format!("{} {}={} {}{}", r.get::<_, String>(0)?, &r.get::<_, String>(1)?.get(..4).unwrap_or(""), &r.get::<_, String>(2)?.get(..4).unwrap_or(""), r.get::<_, i64>(3)?, r.get::<_, String>(4)?))).unwrap().map(Result::unwrap).collect();
        format!("records {records:?} {rows:?} known {known:?} browser {own}")
    }

    /// Everything a person sees, with the account's names for profiles and spaces.
    fn view(&self) -> Value {
        fn list(profile: &Profile, parent: &str) -> Value {
            let own = |m: &&&Message| meta(m, "tangent.root").is_none();
            profile.children(parent).iter().filter(own).map(|m| json!([field(m, 11), field(m, 1), meta(m, "tangent.icon"), list(profile, &field(m, 10))])).collect()
        }
        let engine = self.engine.as_ref().unwrap();
        let shared = |part: &str, local: &str| self.bridge.shared(engine, part, local).unwrap().unwrap_or_default();
        let folder = |profile: &Profile, key: &str, text: Option<&str>| profile.own(key, text).map_or(json!([]), |id| list(profile, &id));
        let spaces: Vec<Value> =
            self.spaces.iter().map(|(id, title, p)| json!([shared("space", id), title, shared("profile", p), folder(&self.profiles[p], "tangent.space_uuid", Some(id))])).collect();
        let profiles: Vec<Value> = (self.names.iter())
            .map(|(id, title)| {
                let p = &self.profiles[id];
                let set = |t: Type, show: &dyn Fn(&Message) -> Value| -> Vec<String> {
                    let mut all: Vec<String> = p.parts.get(&t).into_iter().flat_map(|p| p.live()).map(|(_, m)| show(m).to_string()).collect();
                    all.sort();
                    all
                };
                let entry = |m: &Message| json!([field(m, 1), serde_json::from_str::<Value>(&field(m, 2)).unwrap()]);
                let mut settings = [Type::Preferences, Type::ProtectedPreferences].map(|t| set(t, &entry));
                settings[0].retain(|s| !s.contains("default_search_provider"));
                // Whose engine was deleted says nothing any more, and each browser keeps the one it had.
                let named = || {
                    let name = engine.get(&Key::new("setting", &shared("profile", id), "default-search"))?.and_then(|c| c.value).unwrap_or_default();
                    Ok(engine.get(&Key::new("search", &shared("profile", id), name.as_str().unwrap_or_default()))?.is_some_and(|c| !c.deleted))
                };
                let default = p.default_search().filter(|_| named().unwrap_or_else(|why: Error| why == Error::Unreadable));
                json!({
                    "id": shared("profile", id), "title": title, "bar": list(p, BAR), "other": list(p, OTHER), "favorites": folder(p, "tangent.favorites", None),
                    "passwords": set(Type::Passwords, &|m| json!([field(m, 6), field(m, 8)])),
                    "forms": set(Type::Forms, &|m| json!([field(m, 2), m.numbers(3).iter().max()])),
                    "addresses": set(Type::Addresses, &|m| json!(field(m, 21))), "cards": set(Type::Payments, &|m| p.card(m)),
                    "data": set(Type::ExtensionData, &|m| json!([field(m, 2), field(m, 3)])),
                    "visits": set(Type::Visits, &|m| json!([m.messages(3)[0].text(2), to_ms(m.number(1).unwrap())])),
                    "settings": settings, "plain": p.plain.values().map(Value::to_string).collect::<BTreeSet<_>>(),
                    "words": set(Type::Words, &|m| json!(field(m, 1))), "extensions": set(Type::Extensions, &|m| json!([field(m, 2), m.number(4)])),
                    "engines": set(Type::SearchEngines, &|m| json!([field(m, 2), field(m, 1), default.as_deref() == m.text(18)])),
                })
            })
            .collect();
        json!({"spaces": spaces, "profiles": profiles})
    }
}

fn choice() -> Choice {
    let kinds = ["item", "space", "profile", "password", "form", "address", "extension-data", "visit", "visits-deleted", "setting", "site-setting", "permission", "search", "card", "iban", "word", "extension", "extension-sites", "passkey"];
    Choice { kinds: kinds.map(String::from).into(), ..Default::default() }
}

/// Everyone syncs until nobody has anything left to do.
fn settle(browsers: &mut [Browser], net: &Net, dice: &mut Dice) -> Result<(), String> {
    let now = || net.0.borrow().now;
    for round in 0.. {
        let before: Vec<i64> = browsers.iter().map(|b| b.engine.as_ref().unwrap().db().query_row("SELECT total(time) FROM items", [], |r| r.get::<_, f64>(0)).unwrap() as i64).collect();
        for b in browsers.iter_mut().filter(|b| b.on) {
            b.pump(dice, 0.0, now()).ok();
            if round < 12 && std::env::var("TRACE").is_ok() {
                eprintln!("settle {round} {}", b.trace());
            }
            let engine = b.engine.as_mut().unwrap();
            // They did mean to delete all that.
            while let Progress::AskAboutDeletes(question) = engine.sync(net, &now).map_err(|e| format!("{e:?}"))? {
                engine.confirm_deletes(question);
            }
            b.store();
        }
        net.0.borrow_mut().now += 1000;
        let quiet = browsers.iter().filter(|b| b.on).all(|b| {
            let e = b.engine.as_ref().unwrap();
            let history = b.names.iter().any(|p| b.bridge.wants_visits(e, &p.0).unwrap());
            !b.joining && !history && e.waiting().unwrap() == 0 && !e.has_arrived().unwrap() && b.profiles.values().all(|p| p.parts.values().all(|p| p.changes().is_empty()))
        });
        let after: Vec<i64> = browsers.iter().map(|b| b.engine.as_ref().unwrap().db().query_row("SELECT total(time) FROM items", [], |r| r.get::<_, f64>(0)).unwrap() as i64).collect();
        if quiet && before == after && round > 2 {
            return Ok(());
        }
        if round > 60 {
            let why = browsers.iter().map(|b| {
                let e = b.engine.as_ref().unwrap();
                let mut rows = e.db().prepare("SELECT kind, profile, time, gone FROM items WHERE fresh OR waiting").unwrap();
                let rows: Vec<String> = rows.query_map([], |r| Ok(format!("{} {} {} gone={}", r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?))).unwrap().map(Result::unwrap).collect();
                let changes: Vec<String> = b.profiles.iter().flat_map(|(f, p)| p.parts.iter().filter(|(_, p)| !p.changes().is_empty()).map(move |(t, p)| format!("{f} {t:?} {}", p.changes().len()))).collect();
                format!("joining={} {rows:?} {changes:?}", b.joining)
            });
            return Err(format!("they never stop: {}", why.collect::<Vec<_>>().join(" / ")));
        }
    }
    unreachable!()
}

fn difference(a: &Value, b: &Value, path: String) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) if x.keys().eq(y.keys()) => x.iter().find_map(|(k, v)| difference(v, &y[k], format!("{path}/{k}"))),
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x.iter().zip(y).enumerate().find_map(|(i, (v, w))| difference(v, w, format!("{path}/{i}"))),
        _ => (a != b).then(|| format!("{path}: {a} and {b}")),
    }
}

fn history(seed: u64) -> Result<(), String> {
    let mut dice = Dice(seed.wrapping_mul(0x1234_5678_9abc_def1));
    RANDOM.set(Dice(seed));
    let account = Bytes(random());
    let master = Master::from_bytes(1, random());
    let session = || Session { account, device: Device { id: Bytes(random()), ..Device::new("test") }, master: master.clone(), old: Vec::new() };
    let net = Net::new(1, seed);
    let now = || net.0.borrow().now;
    let mut browsers: Vec<Browser> = (0..2 + dice.roll(2)).map(|_| Browser::new(session())).collect();
    let mut n = 0;
    // One may be an older version until the end.
    let mut other_dice = Dice(seed ^ 0x9e37_79b9_7f4a_7c15);
    if other_dice.chance(50.0) {
        let i = other_dice.roll(browsers.len());
        browsers[i].old = true;
    }
    for step in 0..60 {
        net.0.borrow_mut().now += 1 + dice.roll(100_000) as i64;
        let i = dice.roll(browsers.len());
        let b = &mut browsers[i];
        match dice.roll(20) {
            0..10 => b.edit(&mut dice, &mut n, now()),
            10..14 => {
                if b.pump(&mut dice, 3.0, now()).is_err() {
                    b.crash();
                }
            }
            14..18 => drop(b.engine.as_mut().unwrap().sync(&net, &now)),
            18 => b.store(),
            _ => b.crash(),
        }
        browsers[i].on |= step > 10 * i;
        if std::env::var("TRACE").is_ok() {
            let b = &browsers[i];
            eprintln!("{step} browser {i} on={} {}", b.on, b.trace());
        }
    }
    net.0.borrow_mut().faults = false;
    browsers.iter_mut().for_each(|b| b.on = true);
    settle(&mut browsers, &net, &mut dice)?;
    if let Some(b) = browsers.iter_mut().find(|b| b.old) {
        b.old = false;
        b.crash();
        settle(&mut browsers, &net, &mut dice)?;
    }
    let same = |browsers: &[Browser], what: &str| {
        let view = browsers[0].view();
        let shown = view.to_string();
        if let Some(back) = browsers.iter().flat_map(|b| &b.deleted).find(|d| shown.contains(*d)) {
            return Err(format!("{back} was deleted and is back"));
        }
        // Each edit has its own text, so one that's there twice is a copy too many.
        for p in view["profiles"].as_array().unwrap() {
            let passwords: Vec<Value> = p["passwords"].as_array().unwrap().iter().map(|p| serde_json::from_str::<Value>(p.as_str().unwrap()).unwrap()[1].take()).collect();
            if passwords.iter().map(Value::to_string).collect::<BTreeSet<_>>().len() < passwords.len() {
                return Err(format!("{what}: a password is there twice: {passwords:?}"));
            }
        }
        // Nobody here deletes an address, so the last one of a profile never goes.
        let (first, engine) = (&browsers[0], browsers[0].engine.as_ref().unwrap());
        for (local, _) in &first.names {
            let Some(profile) = first.bridge.shared(engine, "profile", local).unwrap() else { continue };
            let Ok(all) = engine.list_with_deletions("address", &profile) else { continue }; // the next full read brings back what can't be read
            if !all.is_empty() && all.iter().all(|c| c.deleted) {
                return Err(format!("{what}: all {} addresses are gone", all.len()));
            }
        }
        let other = browsers[1..].iter().find_map(|b| difference(&view, &b.view(), String::new()));
        other.map_or(Ok(view), |d| Err(format!("{what}: {d}")))
    };
    same(&browsers, "they differ")?;

    // Everyone works at the same time, and what the others do keeps arriving meanwhile.
    let (mut busy, mut n_busy) = (Dice(seed ^ 0x2545_f491_4f6c_dd1d), 1_000_000);
    for _ in 0..8 {
        for b in &mut browsers {
            net.0.borrow_mut().now += 1 + busy.roll(1000) as i64;
            b.edit(&mut busy, &mut n_busy, now());
            b.pump(&mut busy, BUSY, now()).ok();
            b.engine.as_mut().unwrap().sync(&net, &now).ok();
            b.pump(&mut busy, BUSY, now()).ok();
            if busy.chance(25.0) {
                b.store();
                b.crash();
            }
        }
    }
    settle(&mut browsers, &net, &mut busy)?;
    same(&browsers, "they differ after a busy time")?;

    // With everyone up to date, whatever one does is what all get.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        net.0.borrow_mut().now += 1000;
        browsers[i].edit(&mut dice, &mut n, now());
        browsers[i].pump(&mut dice, 0.0, now()).ok();
        let wanted = browsers[i].view();
        settle(&mut browsers, &net, &mut dice)?;
        // Of two equal addresses one goes as soon as another browser gets them.
        let once = |mut view: Value| {
            view["profiles"].as_array_mut().unwrap().iter_mut().for_each(|p| p["addresses"].as_array_mut().unwrap().dedup());
            view
        };
        if let Some(d) = difference(&once(wanted), &once(same(&browsers, "they differ after an edit")?), String::new()) {
            return Err(format!("an edit changed on its way: {d}"));
        }
    }

    // Files that come up empty are no deletions. All of it comes back.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        let wanted = browsers[i].view();
        let what = browsers[i].lose(&mut dice);
        settle(&mut browsers, &net, &mut dice)?;
        if let Some(d) = difference(&wanted, &same(&browsers, "they differ after a loss")?, String::new()) {
            return Err(format!("lost {what}, and it didn't come back: {d}"));
        }
    }

    // Records that a device can't read any more are no deletions either.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        let wanted = browsers[i].view();
        let what = browsers[i].spoil("TRUE", &mut dice);
        if dice.chance(50.0) {
            browsers[i].store();
            browsers[i].crash();
        }
        settle(&mut browsers, &net, &mut dice)?;
        if let Some(d) = difference(&wanted, &same(&browsers, "they differ after unreadable records")?, String::new()) {
            return Err(format!("couldn't read {what:?}, and something changed: {d}"));
        }
    }
    // If one was never sent, the last edit of it can be lost, but everyone still agrees.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        net.0.borrow_mut().now += 1000;
        browsers[i].edit(&mut dice, &mut n, now());
        browsers[i].pump(&mut dice, 0.0, now()).ok();
        browsers[i].spoil("waiting AND NOT gone AND kind NOT LIKE 'visit%'", &mut dice);
        settle(&mut browsers, &net, &mut dice)?;
        browsers[i].store();
        browsers[i].crash();
        settle(&mut browsers, &net, &mut dice)?;
        same(&browsers, "they differ after unreadable edits")?;
    }
    // Without the sync database a device joins again.
    for older in [true, false] {
        let i = dice.roll(browsers.len());
        let mut db = Connection::open_in_memory().unwrap();
        if older {
            db = browsers[i].backup();
            for _ in 0..3 {
                net.0.borrow_mut().now += 1000;
                let i = dice.roll(browsers.len());
                browsers[i].edit(&mut dice, &mut n, now());
            }
            settle(&mut browsers, &net, &mut dice)?;
        }
        let wanted = browsers[i].view();
        browsers[i].replace_database(db);
        settle(&mut browsers, &net, &mut dice)?;
        if let Some(d) = difference(&wanted, &same(&browsers, "they differ without the sync database")?, String::new()) {
            return Err(format!("another sync database (older: {older}) changed something: {d}"));
        }
    }
    recorded::history(seed);
    Ok(())
}

/// Something new of each kind, which the device can't read any more before it was ever sent. Only the browser has it now, so it keeps it, and
/// offers it again.
#[test]
fn new_things_survive_an_unreadable_record() {
    let mut dice = Dice(3);
    RANDOM.set(Dice(3));
    let (account, master) = (Bytes(random()), Master::from_bytes(1, random()));
    let session = || Session { account, device: Device { id: Bytes(random()), ..Device::new("test") }, master: master.clone(), old: Vec::new() };
    let net = Net::new(1, 3);
    net.0.borrow_mut().faults = false;
    let now = || net.0.borrow().now;
    let mut browsers = [(); 2].map(|_| Browser::new(session()));
    browsers.iter_mut().for_each(|b| b.on = true);
    settle(&mut browsers, &net, &mut dice).unwrap();

    let b = &mut browsers[0];
    let first = b.names[0].0.clone();
    let work = b.new_profile("Work");
    b.spaces.push((new_id(), "Office".into(), work.clone()));
    for (of, title) in [(&first, "mine"), (&work, "ours")] {
        let profile = b.profiles.get_mut(of).unwrap();
        let folder = new_id();
        profile.add(&folder, BAR, 0, None, title);
        profile.add(&new_id(), &folder, 0, Some("https://a.example/"), title);
        let mut m = Message::default();
        [(1, "setting\ns0"), (2, &json!(title).to_string())].iter().for_each(|(n, t)| m.add(*n, *t));
        profile.parts.entry(Type::Preferences).or_default().put(Type::Preferences.hash("setting\ns0"), m);
        let mut m = Message::default();
        [(2, "https://a.example/"), (3, "https://a.example/login"), (6, title), (8, "secret")].iter().for_each(|(n, t)| m.add(*n, *t));
        profile.parts.entry(Type::Passwords).or_default().put(Type::Passwords.hash(&format!("https%3A//a.example/login||{title}||https%3A//a.example/")), m);
    }
    for _ in 0..4 {
        b.pump(&mut dice, 0.0, now()).ok();
    }
    b.store();
    let wanted = b.view();
    let e = b.engine.as_ref().unwrap();
    let kinds: BTreeSet<String> = e.db().prepare("SELECT kind FROM items WHERE waiting").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(kinds, ["item", "password", "profile", "setting", "space"].map(String::from).into(), "all of it waits");
    e.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE waiting", []).unwrap();
    assert!(e.get(&Key::new("profile", "", &work)).is_err());

    settle(&mut browsers, &net, &mut dice).unwrap();
    assert_eq!(difference(&wanted, &browsers[0].view(), String::new()), None, "nothing changed here");
    browsers[0].store();
    browsers[0].crash();
    settle(&mut browsers, &net, &mut dice).unwrap();
    assert_eq!(difference(&wanted, &browsers[0].view(), String::new()), None, "nothing changed here after a new start");
    assert_eq!(difference(&wanted, &browsers[1].view(), String::new()), None, "and the other one has it");
}

#[test]
fn browsers_agree() {
    let number = |name: &str, default: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default);
    let (first, runs) = (number("SEED", 0), number("RUNS", 300));
    let failed = std::sync::Mutex::new(BTreeMap::new());
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|all| {
        for t in 0..4 {
            let failed = &failed;
            all.spawn(move || {
                // The first ones once failed: a profile deleted while another device moved a space into it, renamed it or brought it back.
                let again = [41116, 45044, 77880, 102_320].into_iter().filter(|_| first == 0);
                for seed in again.chain(first..first + runs).filter(|s| s % 4 == t) {
                    let why = match std::panic::catch_unwind(|| history(seed)) {
                        Ok(Ok(())) => continue,
                        Ok(Err(why)) => why,
                        Err(why) => why.downcast_ref::<String>().cloned().or(why.downcast_ref::<&str>().map(|w| w.to_string())).unwrap_or_default(),
                    };
                    failed.lock().unwrap().insert(seed, why);
                }
            });
        }
    });
    drop(std::panic::take_hook());
    let failed = failed.into_inner().unwrap();
    failed.iter().take(12).for_each(|(seed, why)| println!("{seed}: {}", why.chars().take(700).collect::<String>()));
    assert_eq!(failed.len(), 0, "of {runs} histories");
}

#[path = "browsers/recorded.rs"]
mod recorded;
