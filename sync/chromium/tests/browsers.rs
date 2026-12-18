//! Several browsers with profiles and spaces on one account, in random histories. The browsers here do what Chromium's sync code and Tangent
//! do, including crashes that lose what wasn't stored yet. All must agree after settling. Report diagnostics without
//! interrupting the history. Possible loss needs triage and fails the run even when all browsers agree.
//!
//! RUNS=10000 cargo test --release --test browsers

#[path = "../../client/tests/common/memory.rs"]
mod memory;

#[path = "browsers/checks.rs"]
mod checks;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};

use memory::{DAY, Dice, Net};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::tree::between;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Error, Key, Progress, Session};
use tangent_sync_chromium::bridge::{Copied, copied, in_order};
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

enum Activity {
    Quiet,
    Settling,
    Editing,
    EditingWithCrashes,
}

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
    // What the model actually edited. A space copy inherits this from the source.
    before: Option<Message>,
    retired: bool,
    // Catalog tombstones carry the local profile and the UUIDs removed with it.
    removed: Vec<String>,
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
        if e.sent == e.changes || e.contents.is_none() {
            e.before = e.contents.take();
        }
        e.retired = false;
        e.removed.clear();
        e.time = CLOCK.get();
        e.contents = Some(contents);
        e.changes += 1;
    }

    // Tangent keeps ProcessorEntity::RecordLocalDeletion even without an outstanding request.
    // BookmarkModelObserverImpl::ProcessDelete tests whether a commit could have started.
    fn delete(&mut self, t: Type, hash: &str) {
        let e = self.entries.get_mut(hash).unwrap();
        e.before = e.contents.take();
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

    // SyncConnection::Fetched and StoreSync::Counted. The change stays unsent until the next exchange.
    fn quiet(&self, t: Type, browser: &Browser, of: &str) -> bool {
        self.entries.iter().all(|(hash, e)| e.changes == e.sent || (t == Type::Bookmarks &&
            self.space(hash).is_some_and(|space| !browser.spaces().iter().any(|s| s.0 == space && s.2 == of))))
    }

    fn space(&self, hash: &str) -> Option<String> {
        let mut entry = self.entries.get(hash);
        while let Some(mark) = entry.and_then(|e| e.contents.as_ref()) {
            let parent = mark.text(14)?;
            entry = self.entries.get(&Type::Bookmarks.hash(parent));
            if let Some(space) = meta(mark, "tangent.space_uuid") {
                meta(entry?.contents.as_ref()?, "tangent.root")?;
                return Some(space);
            }
        }
        None
    }

    fn changes(&self) -> Vec<(String, u64)> {
        self.entries.iter().filter(|(_, e)| e.changes > e.requested.max(e.sent)).map(|(h, e)| (h.clone(), e.changes)).collect()
    }

    /// Everything here is new to the account, as after `ClearMetadata` and `MergeFullSyncData`.
    fn start_over(&mut self, now: Option<i64>) {
        self.entries.retain(|_, e| e.contents.is_some());
        self.entries.values_mut().for_each(|e| *e = Entry { contents: e.contents.take(), changes: 1, version: -1, time: now.unwrap_or(e.time), ..Entry::default() });
        self.number = Some(0);
    }

    fn entity(&self, hash: &str) -> Entity {
        let e = &self.entries[hash];
        let local = if e.retired { vec!["retired".into()] } else { e.removed.clone() };
        Entity { hash: hash.into(), local, version: e.version, time: e.time, deleted: e.contents.is_none(), contents: e.contents.clone().unwrap_or_default(), ..Entity::default() }
    }

    fn live(&self) -> impl Iterator<Item = (&String, &Message)> {
        self.entries.iter().filter_map(|(h, e)| Some((h, e.contents.as_ref()?)))
    }
}

#[derive(Clone, Default)]
struct Profile {
    parts: BTreeMap<Type, Part>,
    /// Spaces and profiles that another device has deleted. They're still here, because something in them has to be sent or the person said "Not Now".
    leaving: BTreeMap<(Type, String), Value>,
    /// SpaceRegistry records (space, former profile) -> folder UUID with the new binding.
    folder_moves: BTreeMap<(String, String), String>,
}

/// In place of a profile: what belongs to the whole browser.
const APP: &str = "";

/// The ID and value of an entry for a space or profile.
fn place(m: &Message) -> (String, Value) {
    (field(m, 1).split_once('\n').unwrap().1.into(), serde_json::from_str(&field(m, 2)).unwrap())
}

fn entry_name(t: Type, id: &str) -> String {
    format!("{}\n{id}", t.kinds()[0])
}

fn entry_hash(t: Type, id: &str) -> String {
    t.hash(&entry_name(t, id))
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

    fn root(&mut self) -> String {
        self.own("tangent.root", None).unwrap_or_else(|| {
            let id = new_id();
            self.add(&id, OTHER, 99, None, "Tangent");
            self.change(&id, |m| with_meta(m, "tangent.root", "1"));
            id
        })
    }

    fn ensure(&mut self, key: &str, text: &str) -> String {
        let root = self.root();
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
        // TreeNodeIterator visits descendants depth first, in sibling order.
        let mut pending = vec![id.to_string()];
        let mut all = Vec::new();
        while let Some(id) = pending.pop() {
            pending.extend(self.children(&id).into_iter().rev().map(|m| field(m, 10)));
            all.push(id);
        }
        all
    }

    fn remove(&mut self, id: &str) {
        for id in self.below(id).into_iter().rev() {
            self.marks().delete(Type::Bookmarks, &Type::Bookmarks.hash(&id));
        }
    }

    /// BookmarkRemoteUpdatesHandler::ReorderValidUpdates (445–470) visits roots in UUID
    /// order and each subtree depth first. Sibling order is unspecified. Deletions come last.
    fn update_marks(&mut self, entities: Vec<Entity>) {
        let (gone, new): (Vec<_>, Vec<_>) = entities.into_iter().partition(|e| e.deleted);
        let coming: BTreeSet<String> = new.iter().map(|e| field(&e.contents, 10)).collect();
        let mut children = BTreeMap::<String, Vec<Entity>>::new();
        for e in new {
            children.entry(field(&e.contents, 14)).or_default().push(e);
        }
        let mut roots: Vec<_> = children.keys().rev().filter(|id| !coming.contains(*id)).cloned().collect();
        let mut left = BTreeSet::new();
        let mut pending = Vec::new();
        while let Some(root) = roots.pop() {
            pending.extend(children.remove(&root).unwrap().into_iter().rev());
            while let Some(e) = pending.pop() {
                if let Some(below) = children.remove(&field(&e.contents, 10)) {
                    pending.extend(below.into_iter().rev());
                }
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
                // The patched handler skips the entire move before conflict resolution (305–311).
                if self.below(&id).contains(&parent) {
                    continue;
                }
                assert!(parent == BAR || parent == OTHER || self.mark(&parent).is_some_and(|p| p.number(15) == Some(2)), "no folder to put {id} in: {parent} is {:?}", self.mark(&parent));
                if let Some(tab) = self.mark(&id).and_then(|m| meta(m, "tangent.tab_uuid")) {
                    assert_eq!(meta(&e.contents, "tangent.tab_uuid"), Some(tab), "a live tab lost its place");
                }
                self.give(Type::Bookmarks, e);
            }
        }
        assert!(children.is_empty(), "folders inside each other");
        for e in gone {
            if self.marks().entries.get(&e.hash).is_some_and(|old| old.changes > old.sent) {
                continue;
            }
            let Some(m) = self.parts[&Type::Bookmarks].entries.get(&e.hash).and_then(|e| e.contents.clone()) else { continue };
            // Tangent leaves a folder if there's something in it that was never sent.
            let all = self.below(&field(&m, 10));
            if let Some(child) = all.iter().skip(1).find(|id| self.unsent(id)) {
                // ProcessDelete must still hear from this child if it goes before the first fetch.
                self.marks().entries.get_mut(&Type::Bookmarks.hash(child)).unwrap().bookmark_started = true;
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

    // Visits and deletion requests share the History backend transaction.
    fn store_history(&self, stored: &mut Profile) {
        for t in [Type::Visits, Type::VisitDeletions] {
            if let Some(part) = self.parts.get(&t) {
                stored.parts.insert(t, part.clone());
            } else {
                stored.parts.remove(&t);
            }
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
    checks: checks::Checks,
    engine: Option<Engine>,
    /// For the names shared by all stores.
    bridge: Bridge,
    session: Session,
    /// With [`APP`].
    profiles: BTreeMap<String, Profile>,
    stored: BTreeMap<String, Profile>,
    /// Each store of each profile has its own.
    connections: BTreeMap<(String, Type), Bridge>,
    on: bool,
    /// The profile and part of what waits for the first sync or for the account's name of a profile.
    joining: Vec<(String, &'static str)>,
    /// A version that has fewer settings, and can't use some of what it's offered.
    old: bool,
    /// The account's names of the profiles and spaces that the person deleted here.
    deleted: BTreeMap<(Type, String), String>,
}

impl Browser {
    fn new(session: Session, old: bool) -> Browser {
        let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session.clone(), choice()).unwrap();
        let bridge = Bridge::open(&mut engine, &session.device.id.text(), if old { "1" } else { "2" }).unwrap();
        let app = BTreeMap::from([(APP.to_string(), Profile::default())]);
        let mut b = Browser {
            checks: checks::Checks::default(),
            engine: Some(engine), bridge, session, profiles: app.clone(), stored: app, connections: BTreeMap::new(), on: false,
            joining: Vec::new(), old, deleted: BTreeMap::new(),
        };
        let first = b.new_profile("Personal");
        b.new_space(&new_id(), "Home", &first, 0);
        b
    }

    fn device(&self) -> String {
        self.session.device.id.text()
    }

    /// All spaces or profiles in the order that the person sees.
    fn all(&self, t: Type) -> Vec<(String, Value)> {
        let app = &self.profiles[APP];
        let leaving = app.leaving.iter().filter(|((of, _), _)| *of == t).map(|((_, id), v)| (id.clone(), v.clone()));
        let mut all: Vec<(String, Value)> = app.parts.get(&t).into_iter().flat_map(|p| p.live()).map(|(_, m)| place(m)).chain(leaving).collect();
        all.sort_by_key(|(id, v)| (v["order"].as_str().unwrap().to_string(), id.clone()));
        all
    }

    /// The ID, title and profile of each.
    fn spaces(&self) -> Vec<(String, String, String)> {
        self.all(Type::Spaces).into_iter().map(|(id, v)| (id, v["title"].as_str().unwrap().into(), v["profile"].as_str().unwrap().into())).collect()
    }

    fn names(&self) -> Vec<(String, String)> {
        self.all(Type::Profiles).into_iter().map(|(id, v)| (id, v["title"].as_str().unwrap().into())).collect()
    }

    /// Records a change together with what it changes. It's lost in a crash unless [`Browser::store_app`] follows.
    fn put(&mut self, t: Type, id: &str, fields: Value) {
        let mut value = self.all(t).into_iter().find(|p| p.0 == id).map_or(json!({}), |p| p.1);
        fields.as_object().unwrap().iter().for_each(|(name, v)| value[name] = v.clone());
        let app = self.profiles.get_mut(APP).unwrap();
        if let Some(leaving) = app.leaving.get_mut(&(t, id.into())) {
            *leaving = value; // an edit brings nothing back
            return;
        }
        let mut m = Message::default();
        m.add(1, entry_name(t, id).as_str());
        m.add(2, value.to_string().as_str());
        app.parts.entry(t).or_default().put(entry_hash(t, id), m);
    }

    /// SpaceRecorder::Prepare and CatalogRecorder::Arrange omit the old key of the dragged space.
    fn arrange(&mut self, t: Type, ids: Vec<String>, moved: &str) {
        let all: BTreeMap<String, Value> = self.all(t).into_iter().collect();
        let order = |id: &String| all.get(id).and_then(|v| v["order"].as_str()).map(String::from);
        let orders = in_order(ids.iter().map(|id| (order(id).filter(|_| id != moved), id.clone())).collect());
        for (id, new) in ids.iter().zip(orders) {
            if order(id).as_ref() != Some(&new) {
                self.put(t, id, json!({"order": new}));
            }
        }
    }

    /// Those that nobody has deleted.
    fn staying(&self, t: Type) -> Vec<String> {
        self.all(t).into_iter().map(|p| p.0).filter(|id| !self.profiles[APP].leaving.contains_key(&(t, id.clone()))).collect()
    }

    fn insert(&mut self, t: Type, id: &str, at: usize) {
        let mut ids = self.staying(t);
        ids.retain(|i| i != id);
        ids.insert(at.min(ids.len()), id.into());
        self.arrange(t, ids, if t == Type::Spaces { id } else { "" });
    }

    fn new_space(&mut self, id: &str, title: &str, profile: &str, at: usize) {
        self.insert(Type::Spaces, id, at);
        self.put(Type::Spaces, id, json!({"title": title, "profile": profile}));
        self.store_app();
    }

    fn new_profile(&mut self, title: &str) -> String {
        let id = new_id();
        self.make_folder(&id);
        self.insert(Type::Profiles, &id, 99);
        self.put(Type::Profiles, &id, json!({"title": title}));
        self.store_app();
        id
    }

    /// Where a profile's files are. They can be there already, from before a crash.
    fn make_folder(&mut self, id: &str) {
        self.checks.removed.remove(id);
        self.profiles.entry(id.into()).or_default();
        self.stored.entry(id.into()).or_default();
    }

    fn store_app(&mut self) {
        self.stored.insert(APP.into(), self.profiles[APP].clone());
    }

    fn store(&mut self) {
        self.stored = self.profiles.clone();
    }

    fn stop(&mut self, restart: bool) {
        self.connections.clear();
        for profile in self.profiles.values_mut() {
            for (&t, part) in &mut profile.parts {
                part.disconnect(t, restart);
            }
        }
    }

    fn version(&self) -> &'static str {
        if self.old { "1" } else { "2" }
    }

    fn crash(&mut self) {
        self.profiles = self.stored.clone();
        self.stop(true);
        self.recover_folder_moves();
        let db = self.engine.take().unwrap().close();
        db.execute_batch("DROP TABLE IF EXISTS temp.app_started").unwrap(); // it ends with the process
        let mut engine = Engine::open(db, self.session.clone(), choice()).unwrap();
        self.bridge = Bridge::open(&mut engine, &self.device(), self.version()).unwrap();
        self.checks.attach(&engine);
        self.engine = Some(engine);
        self.check_profiles();
    }

    /// Starts again with a file that it can't read any more, as after an update that changed a format or lost a key. It comes up empty.
    fn lose(&mut self, dice: &mut Dice) -> String {
        self.store();
        self.crash();
        let names = self.names();
        let of = names[dice.roll(names.len())].0.clone();
        let file = dice.roll(8);
        let profile = self.profiles.get_mut(&of).unwrap();
        let mut empty = |types: &[Type]| types.iter().for_each(|t| drop(profile.parts.insert(*t, Part::default())));
        let what = match file {
            0 => { empty(&[Type::Bookmarks]); "bookmarks" }
            1 => { empty(&[Type::Passwords]); "passwords" }
            2 => { empty(&[Type::Forms, Type::Addresses, Type::Payments, Type::SearchEngines]); "forms, addresses, cards and search engines" }
            3 => { empty(&[Type::ExtensionData]); "extension data" }
            4 => { empty(&[[Type::Preferences, Type::ProtectedPreferences][dice.roll(2)]]); "settings" }
            5 => {
                // Chromium resets a protected one that another program changed. What's known of it is then for nothing.
                let part = profile.parts.entry(Type::ProtectedPreferences).or_default();
                part.entries.pop_first();
                part.number = None;
                "a protected setting"
            }
            6 => {
                let app = self.profiles.get_mut(APP).unwrap();
                app.parts.remove(&Type::Spaces);
                app.folder_moves.clear(); // in the same catalog file
                "spaces"
            }
            _ => {
                let first = &names[0].0;
                self.profiles.retain(|p, _| p == first || p == APP);
                let list = self.profiles.get_mut(APP).unwrap().parts.get_mut(&Type::Profiles).unwrap();
                list.entries.retain(|_, e| place(e.contents.as_ref().unwrap()).0 == *first);
                list.number = None;
                "all profiles but one, not"
            }
        };
        self.stored = self.profiles.clone();
        format!("{what} of {of}")
    }

    /// The browser's files are fine, but the sync database is another one: empty, or from a backup.
    fn replace_database(&mut self, db: Connection) {
        self.checks.owed.clone_from(&self.checks.removed);
        self.store();
        self.engine = Some(Engine::open(db, self.session.clone(), choice()).unwrap());
        self.crash();
    }

    fn backup(&self) -> Connection {
        Self::snapshot(self.engine.as_ref().unwrap())
    }

    fn snapshot(engine: &Engine) -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        let copy = rusqlite::backup::Backup::new(engine.db(), &mut db).unwrap();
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

    fn after_edit(&mut self, dice: &mut Dice, now: i64) -> Value {
        assert!(self.pump(dice, Activity::Quiet, now).is_ok());
        // Reordering profiles can move a missing profile's favorites here. The folder request comes before its contents.
        for (of, _) in self.names() {
            let profile = &self.profiles[&of];
            if profile.own("tangent.favorites", None).is_some_and(|id| profile.unsent(&id)) {
                assert!(self.exchange(&of, Type::Bookmarks, &mut || Ok(()), None, now).is_ok());
            }
        }
        self.view()
    }

    /// What the browser does whenever something changed, for all stores. It can end at any point.
    fn pump(&mut self, dice: &mut Dice, activity: Activity, now: i64) -> Result<(), Crash> {
        CLOCK.set(now);
        let mut window = Dice(now as u64 ^ 0x5bd1_e995);
        let busy = matches!(activity, Activity::Editing | Activity::EditingWithCrashes);
        let crashes = if matches!(activity, Activity::EditingWithCrashes) { 3.0 } else { 0.0 };
        let mut risk = || if dice.chance(crashes) { Err(Crash) } else { Ok(()) };
        self.joining.clear();
        if !self.on {
            return Ok(());
        }
        let per_profile = || Type::ALL.into_iter().filter(|t| !t.of_all());
        let mut all: Vec<(String, Type)> = [Type::Profiles, Type::Spaces].map(|t| (APP.into(), t)).into();
        all.extend(self.names().into_iter().flat_map(|(of, _)| per_profile().map(move |t| (of.clone(), t))));
        // None waits for another.
        if busy && window.chance(50.0) {
            (1..all.len()).for_each(|i| all.swap(i, window.roll(i + 1)));
        }
        for (of, t) in all {
            // Only the list of spaces tells that one was moved, and not deleted with everything in it.
            let spaces_first = t == Type::Bookmarks && self.profiles[APP].parts.get(&Type::Spaces).is_some_and(|p| !p.changes().is_empty());
            if !spaces_first && (of == APP || self.names().iter().any(|p| p.0 == of)) {
                if matches!(activity, Activity::Settling) && self.idle(&of, t)? {
                    // An empty exchange still rolled once on delivery, even with no chance of a crash.
                    risk()?;
                    continue;
                }
                self.exchange(&of, t, &mut risk, busy.then_some(&mut window), now)?;
            }
        }
        self.carry_out(busy.then_some(&mut window));
        self.check_profiles();
        Ok(())
    }

    // After a complete round, use Worker::wakes. Bookmarks also have folder requests and cross-profile moves.
    fn idle(&self, of: &str, t: Type) -> Result<bool, Crash> {
        use Type::*;
        // Bridge::updates can also match references in the other store of each pair.
        let stores: &[Type] = match t {
            Bookmarks => return Ok(false),
            Addresses | Payments => &[Addresses, Payments],
            SearchEngines | Preferences => &[SearchEngines, Preferences],
            Profiles | Spaces => &[Profiles, Spaces],
            _ => std::slice::from_ref(&t),
        };
        let engine = self.engine.as_ref().unwrap();
        for &store in stores {
            let Some(bridge) = self.connections.get(&(of.into(), store)) else { return Ok(false) };
            if !self.profiles[of].parts[&store].changes().is_empty()
                || bridge.moved(engine, of, store)?
                || bridge.waits(engine, of, store)?
                || bridge.has_arrived(engine, of, store)?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// One round of a store's SyncConnection, see connection.rs. `person`: goes on while it's at work.
    fn exchange(&mut self, of: &str, t: Type, risk: &mut impl FnMut() -> Result<(), Crash>, person: Option<&mut Dice>, now: i64) -> Result<(), Crash> {
        let (device, version) = (self.device(), self.version());
        let spaces = (t == Type::Bookmarks).then(|| self.spaces());
        self.checks.step += 1;
        let Browser { engine: Some(engine), connections, profiles, stored, joining, deleted, checks, session, .. } = &mut *self else { unreachable!() };
        let present = (t == Type::Profiles).then(|| profiles.keys().filter(|id| !id.is_empty()).cloned().collect::<Vec<_>>());
        let place = (of.to_string(), t);
        let profile = profiles.get_mut(of).unwrap();
        let mut begin = |bridge: &Bridge, part: &mut Part, checks: &mut checks::Checks| {
            deleted.retain(|(of, hash), _| *of != t || part.entries.get(hash).is_none_or(|e| e.contents.is_some())); // then it forgets that, too
            if t == Type::Visits && part.number.is_none() {
                part.entries.values_mut().for_each(|e| e.sent = e.changes); // it only offers visits from then on
                part.number = Some(0);
            } else {
                if t == Type::Profiles {
                    // Starting over discards unconfirmed tombstones. Updates must reconcile the list.
                    checks.owed.clone_from(&checks.removed);
                }
                // HistoryRecorder::MergeFullSyncData reuses the stored cutoff.
                part.start_over((t != Type::VisitDeletions).then_some(now));
            }
            assert_eq!(bridge.first(t).len(), if t == Type::Bookmarks { 3 } else { 0 });
        };
        if !connections.contains_key(&place) {
            let part = profile.parts.entry(t).or_default();
            let mut bridge = Bridge::open(engine, &device, version)?;
            if !bridge.start(engine, of, t, part.number)? {
                begin(&bridge, part, checks);
            }
            checks.writes(engine, of, None, false);
            connections.insert(place.clone(), bridge);
            risk()?;
        }
        let bridge = connections.get_mut(&place).unwrap();
        let mut deferred = BTreeSet::new();
        let updates = loop {
            let part = profile.parts.entry(t).or_default();
            if bridge.moved(engine, of, t)? {
                bridge.start(engine, of, t, None)?;
                checks.writes(engine, of, None, false);
                part.number = None;
                begin(bridge, part, checks);
                deferred.clear();
                risk()?;
            }
            let (mut changes, more) = part.fetch(t);
            changes.retain(|c| !deferred.contains(c));
            if !changes.is_empty() && !(t == Type::Bookmarks && bridge.waits(engine, of, t)?) {
                let entries = changes.iter().map(|(h, _)| {
                    let mut e = part.entity(h);
                    if let Some(spaces) = &spaces && let Some(space) = part.space(h)
                        && let Some((_, _, owner)) = spaces.iter().find(|s| s.0 == space) {
                        e.local.push(owner.clone());
                    }
                    e
                }).collect();
                if t == Type::Addresses {
                    checks.address_batch(engine, of, part, &changes);
                } else if t == Type::SearchEngines {
                    checks.waiting_default(engine, of);
                }
                let done = bridge.commit(engine, of, t, entries, now);
                if done.is_err() {
                    part.disconnect(t, false); // OnCommitCompleted without entries, or it never offers these again
                }
                checks.writes(engine, of, Some((t, part)), false);
                let done = done?;
                risk()?;
                deferred.extend(changes.iter().filter(|(h, _)| done.later.contains(h)).cloned());
                if t == Type::Profiles && !bridge.joined(engine, of, t.part())? {
                    // A removal during the initial read only withdraws a staged offer.
                    // SyncConnection::Confirm drops the tombstone before Updates can join.
                    for (hash, _) in &changes {
                        if let Some(id) = part.entries[hash].removed.first() {
                            checks.owed.insert(id.clone());
                        }
                    }
                }
                part.confirm(t, changes, done);
                continue;
            }
            part.disconnect(t, false);
            if more {
                return Ok(()); // it says so once an icon was read
            }
            if bridge.waits(engine, of, t)? {
                joining.push((of.into(), t.part()));
                return Ok(());
            }
            let listing = t == Type::Visits && bridge.wants_visits(engine, of)?;
            if listing || !bridge.joined(engine, of, t.part())? {
                let started = stored.get(of).and_then(|p| p.parts.get(&t)).and_then(|p| p.number);
                if engine.must_read_everything(now)? || listing && started.is_none() {
                    joining.push((of.into(), t.part()));
                    return Ok(());
                }
                if listing {
                    // HistoryRecorder::List commits before reading its first page.
                    profile.store_history(stored.get_mut(of).unwrap());
                    let listed = bridge.add_visits(engine, of, profile.parts[&t].live().map(|(_, m)| m.clone()).collect(), now);
                    checks.writes(engine, of, Some((t, &profile.parts[&t])), true);
                    listed?;
                    risk()?;
                    continue;
                }
                let joined = bridge.join(engine, &[of], now);
                checks.writes(engine, of, Some((t, part)), true);
                joined?;
                risk()?;
            }
            if t == Type::Bookmarks {
                bridge.folders(engine, of, part.live().map(|(_, m)| m.clone()).collect())?;
            }
            if let Some(ids) = &present && !ids.is_empty() {
                assert!(deferred.is_empty());
                bridge.profiles(engine, ids)?;
                checks.owed.clear();
            }
            let full = if t == Type::Bookmarks && checks.sample() {
                let mut copy = Engine::open(Self::snapshot(engine), session.clone(), choice()).unwrap();
                // The same confirmed deletions must retire on both sides, including
                // their tab UUIDs. A new connection would lose the resume marker.
                copy.db().execute("INSERT OR REPLACE INTO tree_changes VALUES (?, '')", [of]).unwrap();
                Some(bridge.clone().updates(&mut copy, of, t))
            } else {
                None
            };
            if matches!(t, Type::Preferences | Type::SearchEngines) {
                checks.waiting_default(engine, of);
            }
            let updates = bridge.updates(engine, of, t);
            checks.writes(engine, of, None, false);
            if let Some(full) = full {
                checks.compare(of, full, &updates);
            }
            break updates?;
        };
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
            Type::Spaces => Some(17),
            Type::Profiles => Some(19),
            Type::Visits | Type::VisitDeletions => None,
        };
        if let Some(window) = person.filter(|_| !updates.entities.is_empty() && action.is_some())
            && window.chance(40.0)
        {
            let mut n = 1_000_000 + window.roll(1_000_000_000) as u64;
            for _ in 0..1 + window.roll(3) {
                let names = self.names();
                let of = if t.of_all() { names[window.roll(names.len())].0.clone() } else { of.into() };
                self.edit_in(of, action, window, &mut n, now);
            }
        }
        assert!(updates.number.is_some() || updates.entities.is_empty());
        if t.of_all() {
            self.update_places(t, updates.entities);
            // Moving a space stores what's done until then, so the number comes last.
            let part = self.profiles.get_mut(of).unwrap().parts.get_mut(&t).unwrap();
            part.number = updates.number.or(part.number);
            return Ok(());
        }
        let homes: Vec<(String, String)> = self.spaces().into_iter().map(|(id, _, home)| (id, home)).collect();
        let profile = self.profiles.get_mut(of).unwrap();
        let part = profile.parts.get_mut(&t).unwrap();
        part.number = updates.number.or(part.number);
        profile.update(t, updates.entities);
        if t == Type::Bookmarks {
            profile.name_tabs();
            if updates.needs_favorites {
                profile.ensure("tangent.favorites", "1");
            }
            // Only where the space is. See tangent_saved_tab_bridge.cc, EnsureSyncFolder.
            let here: Vec<String> = updates.needs_spaces.into_iter().filter(|s| homes.contains(&(s.clone(), of.to_string()))).collect();
            here.iter().for_each(|s| { profile.ensure("tangent.space_uuid", s); });
        }
        if t == Type::VisitDeletions {
            profile.follow_deletions();
        }
        Ok(())
    }

    fn update_places(&mut self, t: Type, entities: Vec<Entity>) {
        for e in entities {
            let before = self.profiles[APP].parts[&t].entries.get(&e.hash).cloned().unwrap_or_default();
            if before.changes > before.sent {
                continue; // the person has just changed it
            }
            let before = before.contents.as_ref().map(place);
            if e.deleted {
                let app = self.profiles.get_mut(APP).unwrap();
                app.leaving.extend(before.map(|(id, value)| ((t, id), value)));
                app.give(t, e);
                continue;
            }
            let (id, value) = place(&e.contents);
            let (mut from, mut to) = (None, None);
            if t == Type::Profiles {
                self.make_folder(&id);
            } else {
                let mut home = value["profile"].as_str().unwrap().to_string();
                if !self.names().iter().any(|p| p.0 == home) {
                    let deleted = self.profiles[APP].parts[&Type::Profiles].entries.get(&entry_hash(Type::Profiles, &home)).is_some_and(|e| e.contents.is_none());
                    assert!(deleted, "a space came before its profile: {id} in {home}, {}", self.trace_of("profile"));
                    home = self.staying(Type::Profiles).into_iter().chain(self.names().into_iter().map(|p| p.0)).next().unwrap();
                    to = Some(home.clone()); // the person has just deleted it, and its spaces moved there
                }
                if before.is_some_and(|(_, v)| v["profile"] != *home) {
                    from = Some((self.copy_space(&id, &home), home));
                }
            }
            let app = self.profiles.get_mut(APP).unwrap();
            app.leaving.remove(&(t, id.clone()));
            app.give(t, e);
            if let Some(to) = to {
                self.put(t, &id, json!({"profile": to}));
            }
            if let Some((from, home)) = from {
                self.moved(&id, &from, &home);
            }
        }
    }

    /// What another device has deleted goes as soon as nothing is lost with it. If that was the only space, it's put again with what's in it, as a
    /// new one for the account. If it was the only profile, there's a new one first.
    fn carry_out(&mut self, mut person: Option<&mut Dice>) {
        let leaving: Vec<(Type, String)> = self.profiles[APP].leaving.keys().cloned().collect();
        for (t, id) in leaving {
            if t == Type::Spaces && self.staying(t).is_empty() {
                let value = self.profiles.get_mut(APP).unwrap().leaving.remove(&(t, id.clone())).unwrap();
                self.put(t, &id, value);
                self.store_app();
            } else if t == Type::Spaces {
                // It asks if there are open tabs.
                if person.as_mut().is_none_or(|dice| dice.chance(70.0)) {
                    self.drop_space(&id);
                }
            } else {
                let sent = |t: &Type| self.connections.contains_key(&(id.clone(), *t)) && self.profiles[&id].parts[t].quiet(*t, self, &id);
                if Type::ALL.iter().filter(|t| !t.of_all()).all(sent) {
                    self.drop_profile(&id);
                }
            }
        }
    }

    /// Its spaces move to the first of the others. If nobody keeps any, that's a new one.
    fn drop_profile(&mut self, id: &str) {
        let first = self.staying(Type::Profiles).into_iter().find(|p| p != id);
        let to = first.unwrap_or_else(|| self.new_profile("Personal"));
        for (space, ..) in self.spaces().into_iter().filter(|s| s.2 == id) {
            self.move_space(&space, &to);
        }
        self.connections.retain(|c, _| c.0 != id);
        self.witness(Type::Profiles, id);
        self.checks.removed.insert(id.into());
        let mut roots = vec![BAR.to_string(), OTHER.to_string()];
        roots.extend(self.profiles[id].own("tangent.favorites", None));
        let pending = self.profiles[APP].leaving.contains_key(&(Type::Profiles, id.into()));
        self.drop_entry(Type::Profiles, id, id, roots);
        self.profiles.remove(id);
        self.store();
        // FilesChecked also runs if the person finished a pending remote removal.
        if pending {
            self.bridge.forget_deleted(self.engine.as_ref().unwrap(), id).unwrap();
        }
    }

    /// The person deleted it, or it goes because another device did.
    fn drop_entry(&mut self, t: Type, id: &str, of: &str, roots: Vec<String>) {
        let mut removed = Vec::new();
        if self.on && let Some(profile) = self.profiles.get(of) {
            removed.push(of.to_string());
            for root in roots {
                for child in profile.children(&root) {
                    if meta(child, "tangent.root").is_none() {
                        removed.extend(profile.below(&field(child, 10)));
                    }
                }
            }
        }
        let app = self.profiles.get_mut(APP).unwrap();
        if app.leaving.remove(&(t, id.into())).is_none() {
            let part = app.parts.get_mut(&t).unwrap();
            let hash = entry_hash(t, id);
            part.delete(t, &hash);
            part.entries.get_mut(&hash).unwrap().removed = removed;
        }
    }

    /// WorkspaceCoordinator::OnRebindCopySaved commits the catalog only after the destination file.
    fn move_space(&mut self, space: &str, to: &str) {
        let from = self.copy_space(space, to);
        self.put(Type::Spaces, space, json!({"profile": to}));
        self.moved(space, &from, to);
    }

    /// Returns where it was.
    fn copy_space(&mut self, space: &str, to: &str) -> String {
        let from = self.save_space_copy(space, to);
        let target = &self.profiles[to];
        if self.on && let Some(folder) = target.own("tangent.space_uuid", Some(space)) {
            let source = self.profiles.get(&from).and_then(|p| p.parts.get(&Type::Bookmarks));
            let rows = target.below(&folder).into_iter().filter(|id| id != &folder).map(|id| {
                let hash = Type::Bookmarks.hash(&id);
                let source = source.and_then(|p| p.entries.get(&hash)).map(|e| e.version);
                let target = &target.parts[&Type::Bookmarks].entries[&hash];
                Copied { hash, source, target: target.version, position: bytes(target.contents.as_ref().unwrap()) }
            }).collect::<Vec<_>>();
            copied(self.engine.as_ref().unwrap(), &from, to, &rows).unwrap();
        }
        from
    }

    fn save_space_copy(&mut self, space: &str, to: &str) -> String {
        let from = self.spaces().into_iter().find(|s| s.0 == space).unwrap().2;
        let Some(source) = self.profiles.get(&from).cloned() else { return from }; // the list of profiles was lost
        if let Some(folder) = source.own("tangent.space_uuid", Some(space)) {
            self.profiles.get_mut(APP).unwrap().folder_moves.insert((space.into(), to.into()), folder);
            self.store_app(); // SpaceRegistry::RecordFolderCopy, before replacing a leftover
        }
        self.drop_folder(space, to); // still there after a crash
        let target = self.profiles.get_mut(to).unwrap();
        if let Some(folder) = source.own("tangent.space_uuid", Some(space)) {
            // CopySpaceFolderTo preserves the UUID of the space folder itself too.
            let root = target.root();
            for id in &source.below(&folder) {
                let mut m = source.mark(id).unwrap().clone();
                if id == &folder {
                    m.set(14, root.as_str());
                }
                let hash = Type::Bookmarks.hash(id);
                target.marks().put(hash.clone(), m);
                let old = &source.parts[&Type::Bookmarks].entries[&hash];
                let new = target.marks().entries.get_mut(&hash).unwrap();
                new.before = if old.sent == old.changes { old.contents.clone() } else { old.before.clone() };
            }
        }
        // TangentSavedTabBridge::SaveSpaceCopy waits for the bookmark file alone.
        self.store_bookmarks(to);
        from
    }

    fn store_bookmarks(&mut self, of: &str) {
        if let Some(part) = self.profiles.get(of).and_then(|p| p.parts.get(&Type::Bookmarks)) {
            self.stored.get_mut(of).unwrap().parts.insert(Type::Bookmarks, part.clone());
        }
    }

    fn moved(&mut self, space: &str, from: &str, to: &str) {
        let folder = self.profiles.get(from).and_then(|p| p.own("tangent.space_uuid", Some(space)));
        let moves = &mut self.profiles.get_mut(APP).unwrap().folder_moves;
        moves.remove(&(space.into(), to.into())); // moved back
        if let Some(folder) = folder {
            moves.insert((space.into(), from.into()), folder);
        }
        self.store_app();
        self.drop_folder(space, from);
        if Dice(CLOCK.get() as u64 ^ 0x2545_f491_4f6c_dd1d).chance(50.0) {
            self.store_bookmarks(from);
        }
    }

    // SpaceRegistry::RecoverFolderMoves. All profiles in this browser load on restart.
    fn recover_folder_moves(&mut self) {
        for ((space, from), folder) in self.profiles[APP].folder_moves.clone() {
            let actual = self.profiles.get(&from).and_then(|p| p.own("tangent.space_uuid", Some(&space)));
            if actual.is_none() {
                self.profiles.get_mut(APP).unwrap().folder_moves.remove(&(space, from));
                self.store_app();
                continue;
            }
            // Only an explicit deletion leaves a move in the catalog without its space.
            let owner = self.spaces().into_iter().find(|s| s.0 == space);
            let ready = owner.is_none_or(|(_, _, to)| {
                from != to && self.profiles.get(&to).and_then(|p| p.own("tangent.space_uuid", Some(&space))).is_some()
            });
            if ready && actual == Some(folder) {
                self.drop_folder(&space, &from);
            }
        }
    }

    fn drop_folder(&mut self, space: &str, profile: &str) {
        let Some(profile) = self.profiles.get_mut(profile) else { return };
        if let Some(folder) = profile.own("tangent.space_uuid", Some(space)) {
            let removed = profile.below(&folder);
            profile.remove(&folder);
            for id in removed {
                if let Some(e) = profile.marks().entries.get_mut(&Type::Bookmarks.hash(&id)) {
                    e.retired = true;
                }
            }
        }
    }

    fn drop_space(&mut self, space: &str) {
        let all = self.spaces();
        let Some((_, _, profile)) = all.iter().find(|s| s.0 == space).cloned() else { return };
        if all.len() == 1 {
            self.new_space(&new_id(), "Home", &profile, 0);
        }
        self.witness(Type::Spaces, space);
        let folder = self.profiles.get(&profile).and_then(|p| p.own("tangent.space_uuid", Some(space)));
        if let Some(id) = &folder {
            self.profiles.get_mut(APP).unwrap().folder_moves.insert((space.into(), profile.clone()), id.clone());
        }
        self.drop_entry(Type::Spaces, space, &profile, folder.into_iter().collect());
        self.store();
        self.drop_folder(space, &profile);
    }

    /// The person does something.
    fn edit(&mut self, dice: &mut Dice, n: &mut u64, now: i64) {
        let names = self.names();
        self.edit_in(names[dice.roll(names.len())].0.clone(), None, dice, n, now);
    }

    fn edit_in(&mut self, of: String, action: Option<usize>, dice: &mut Dice, n: &mut u64, now: i64) {
        CLOCK.set(now);
        *n += 1;
        let text = format!("{n}");
        let (folders, device, all_spaces) = (self.names().len(), self.device(), self.spaces());
        let spaces: Vec<String> = all_spaces.iter().filter(|s| s.2 == of).map(|s| s.0.clone()).collect();
        let any_space = (!all_spaces.is_empty()).then(|| all_spaces[dice.roll(all_spaces.len())].clone());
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
                    (_, Some(item)) => {
                        self.checks.removing(self.engine.as_ref().unwrap(), &of, profile, &item);
                        profile.remove(&item);
                    }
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
                // LoginDatabaseAsyncHelper commits the login and its metadata
                // before the processor can send that change.
                self.stored.get_mut(&of).unwrap().parts.insert(Type::Passwords, part.clone());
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
                // AddressDataManager::HandleNextProfileChange rejects an equal
                // addition. Updating an existing GUID can still make a twin.
                let hash = Type::Addresses.hash(&id);
                let updating = part.entries.get(&hash).is_some_and(|e| e.contents.is_some());
                if updating || !part.live().any(|(_, old)| field(old, 21) == field(&m, 21)) {
                    part.put(hash, m);
                }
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
                // HistoryBackend commits a user deletion before the next task can list visits.
                profile.store_history(self.stored.get_mut(&of).unwrap());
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
            16 => profile.edit_engine(dice, &text),
            17 => match (dice.roll(4), any_space) {
                (0, _) | (_, None) => {
                    let id = new_id();
                    if Dice(now as u64).chance(50.0) {
                        let folder = profile.ensure("tangent.space_uuid", &id);
                        profile.add(&new_id(), &folder, 0, Some("https://new.example/"), &text);
                        profile.name_tabs();
                    }
                    self.new_space(&id, &format!("S{}", dice.roll(3)), &of, dice.roll(all_spaces.len() + 1));
                }
                (1, Some((id, ..))) => self.put(Type::Spaces, &id, json!({"title": text})),
                (2, Some((id, ..))) => {
                    if self.staying(Type::Spaces).contains(&id) {
                        self.insert(Type::Spaces, &id, dice.roll(all_spaces.len()));
                    }
                }
                (_, Some((id, ..))) => {
                    self.will_delete(Type::Spaces, &id);
                    self.drop_space(&id);
                }
            },
            18 => {
                if let Some((id, ..)) = any_space.filter(|s| s.2 != of) {
                    self.move_space(&id, &of);
                }
            }
            20 => profile.edit_card(dice, &text),
            _ => match dice.roll(4) {
                0 | 1 if folders < 4 => {
                    self.new_profile(&format!("P{}", dice.roll(3)));
                }
                2 => {
                    self.will_delete(Type::Profiles, &of);
                    self.drop_profile(&of);
                }
                3 if folders > 1 && Dice(now as u64).chance(50.0) => {
                    if self.staying(Type::Profiles).contains(&of) {
                        self.insert(Type::Profiles, &of, dice.roll(folders));
                    }
                }
                _ => self.put(Type::Profiles, &of, json!({"title": text})),
            },
        }
    }

    /// Until all of them have joined, nothing here knows what was deleted.
    fn will_delete(&mut self, t: Type, id: &str) {
        let engine = self.engine.as_ref().unwrap();
        if self.connections.get(&(APP.into(), t)).is_some_and(|c| c.joined(engine, APP, t.part()).unwrap()) {
            let name = self.bridge.shared(engine, t.part(), id).unwrap();
            self.deleted.extend(name.map(|name| ((t, entry_hash(t, id)), name)));
        }
    }

    /// Whether something came that a connection hasn't given to its store.
    fn has_arrived(&self) -> bool {
        let engine = self.engine.as_ref().unwrap();
        self.connections.iter().any(|((of, t), c)| c.has_arrived(engine, of, *t).unwrap_or(true))
    }

    fn trace(&self) -> String {
        self.trace_of(&std::env::var("TRACE").unwrap())
    }

    fn trace_of(&self, kind: &str) -> String {
        let e = self.engine.as_ref().unwrap();
        let mut rows = e.db().prepare("SELECT profile, time, gone, waiting, fresh FROM items WHERE kind = ?").unwrap();
        let rows: Vec<String> = rows.query_map([kind], |r| Ok(format!("{}/{}{}{}{}", &r.get::<_, String>(0)?.get(..4).unwrap_or(""), r.get::<_, i64>(1)? % 10_000_000, if r.get(2)? { " gone" } else { "" }, if r.get(3)? { " waiting" } else { "" }, if r.get(4)? { " fresh" } else { "" }))).unwrap().map(Result::unwrap).collect();
        let parts: Vec<String> = self.profiles.iter().map(|(f, p)| format!("{f}={}: {:?}", self.bridge.shared(e, "profile", f).unwrap().unwrap_or_default().get(..4).unwrap_or(""), p.parts.iter().filter(|(t, _)| t.kinds().contains(&kind)).map(|(_, p)| (p.number, p.entries.values().map(|e| (e.contents.is_some(), e.changes, e.sent, e.version)).collect::<Vec<_>>())).collect::<Vec<_>>())).collect();
        let own = if kind == "space" { format!("{:?}", self.spaces()) } else if kind == "profile" { format!("{:?}", self.names()) } else { format!("{parts:?}") };
        let records: Vec<String> = e.list_with_deletions(kind, "").unwrap_or_default().iter().map(|c| format!("{} {}{}", &c.key.name[..4], c.time % 10_000_000, c.value.as_ref().map(|v| format!(" {} {} {}", v["title"], v["order"], v["profile"])).unwrap_or_default())).collect();
        let mut known = e.db().prepare("SELECT profile, name, called, number, CASE WHEN digest IS NULL THEN 'again' WHEN length(digest) = 1 THEN hex(digest) ELSE '' END FROM app_shown WHERE part = ?").unwrap();
        let known: Vec<String> = known.query_map([kind], |r| Ok(format!("{} {}={} {}{}", r.get::<_, String>(0)?, &r.get::<_, String>(1)?.get(..4).unwrap_or(""), &r.get::<_, String>(2)?.get(..4).unwrap_or(""), r.get::<_, i64>(3)?, r.get::<_, String>(4)?))).unwrap().map(Result::unwrap).collect();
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
        // Two can still have the same order, after one was lost and joined as a new one. Then each browser sorts by its own IDs.
        let ordered = |t: Type| {
            let mut all = self.all(t);
            all.sort_by_key(|(id, v)| (v["order"].as_str().unwrap().to_string(), shared(t.part(), id)));
            all.into_iter().map(|(id, v)| (id, v["title"].as_str().unwrap().to_string(), v["profile"].as_str().unwrap_or_default().to_string()))
        };
        let spaces: Vec<Value> =
            ordered(Type::Spaces).map(|(id, title, p)| json!([shared("space", &id), title, shared("profile", &p), folder(&self.profiles[&p], "tangent.space_uuid", Some(&id))])).collect();
        let profiles: Vec<Value> = ordered(Type::Profiles)
            .map(|(id, title, _)| {
                let p = &self.profiles[&id];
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
                    let name = engine.get(&Key::new("setting", &shared("profile", &id), "default-search"))?.and_then(|c| c.value).unwrap_or_default();
                    // Even if the encrypted value was damaged, the deletion flag is still readable.
                    let key = Key::new("search", &shared("profile", &id), name.as_str().unwrap_or_default());
                    Ok(engine.db().query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id = ? AND NOT gone)", [key.id(&self.session.master).0], |r| r.get(0))?)
                };
                let default = p.default_search().filter(|_| named().unwrap_or_else(|why: Error| why == Error::Unreadable));
                json!({
                    "id": shared("profile", &id), "title": title, "bar": list(p, BAR), "other": list(p, OTHER), "favorites": folder(p, "tangent.favorites", None),
                    "passwords": set(Type::Passwords, &|m| json!([field(m, 6), field(m, 8)])),
                    "forms": set(Type::Forms, &|m| json!([field(m, 2), m.numbers(3).iter().max()])),
                    "addresses": set(Type::Addresses, &|m| json!(field(m, 21))), "cards": set(Type::Payments, &|m| p.card(m)),
                    "data": set(Type::ExtensionData, &|m| json!([field(m, 2), field(m, 3)])),
                    "visits": set(Type::Visits, &|m| json!([m.messages(3)[0].text(2), to_ms(m.number(1).unwrap())])),
                    "settings": settings,
                    "words": set(Type::Words, &|m| json!(field(m, 1))), "extensions": set(Type::Extensions, &|m| json!([field(m, 2), m.number(4)])),
                    "engines": set(Type::SearchEngines, &|m| json!([field(m, 2), field(m, 1), default.as_deref() == m.text(18)])),
                })
            })
            .collect();
        json!({"spaces": spaces, "profiles": profiles})
    }
}

/// All of them, wherever they are.
fn bookmarks(view: &Value) -> Vec<String> {
    let lists = |v: &Value, what: &[&str]| what.iter().map(|w| v[*w].clone()).collect::<Vec<_>>();
    let mut open: Vec<Value> = view["profiles"].as_array().unwrap().iter().flat_map(|p| lists(p, &["bar", "other", "favorites"])).collect();
    open.extend(view["spaces"].as_array().unwrap().iter().map(|s| s[3].clone()));
    let mut all = Vec::new();
    while let Some(list) = open.pop() {
        for item in list.as_array().unwrap() {
            all.push(json!([item[0], item[1], item[2]]).to_string());
            open.push(item[3].clone());
        }
    }
    all.sort();
    all
}

fn choice() -> Choice {
    let kinds = ["item", "space", "profile", "password", "form", "address", "extension-data", "visit", "visits-deleted", "setting", "site-setting", "permission", "search", "card", "iban", "word", "extension", "extension-sites"];
    Choice { kinds: kinds.map(String::from).into(), ..Default::default() }
}

/// Everyone syncs until nobody has anything left to do.
fn settle(browsers: &mut [Browser], net: &Net, dice: &mut Dice) -> Result<(), String> {
    let now = || net.0.borrow().now;
    let mut started = false;
    for round in 0.. {
        let before: Vec<i64> = browsers.iter().map(|b| b.engine.as_ref().unwrap().db().query_row("SELECT total(time) FROM items", [], |r| r.get::<_, f64>(0)).unwrap() as i64).collect();
        let mut complete = true;
        for b in browsers.iter_mut().filter(|b| b.on) {
            let activity = if started { Activity::Settling } else { Activity::Quiet };
            complete &= b.pump(dice, activity, now()).is_ok() && b.joining.is_empty();
            if round < 12 && std::env::var("TRACE").is_ok() {
                eprintln!("settle {round} {}", b.trace());
            }
            // They did mean to delete all that.
            while let Progress::AskAboutDeletes(question) = b.sync(net, &now).map_err(|e| format!("{e:?}"))? {
                b.engine.as_mut().unwrap().confirm_deletes(question);
            }
            b.store();
        }
        started = complete;
        net.0.borrow_mut().now += 1000;
        let quiet = browsers.iter().filter(|b| b.on).all(|b| {
            let e = b.engine.as_ref().unwrap();
            let names = b.names();
            let history = names.iter().any(|p| b.bridge.wants_visits(e, &p.0).unwrap());
            let sent = |of: &str| b.profiles[of].leaving.is_empty() && b.profiles[of].parts.iter().all(|(t, p)| p.quiet(*t, b, of));
            b.joining.is_empty() && !history && e.waiting().unwrap() == 0 && !b.has_arrived() && sent(APP) && names.iter().all(|p| sent(&p.0))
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
                format!("joining={:?} {rows:?} {changes:?}", b.joining)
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
    let count = 2 + dice.roll(2);
    // One may be an older version until the end.
    let mut other_dice = Dice(seed ^ 0x9e37_79b9_7f4a_7c15);
    let old = other_dice.chance(50.0).then(|| other_dice.roll(count));
    let mut browsers: Vec<Browser> = (0..count).map(|i| Browser::new(session(), old == Some(i))).collect();
    for (i, b) in browsers.iter_mut().enumerate() {
        b.checks.dice = Some(Dice(seed ^ i as u64));
        b.checks.attach(b.engine.as_ref().unwrap());
    }
    let mut n = 0;
    for step in 0..60 {
        net.0.borrow_mut().now += 1 + dice.roll(100_000) as i64;
        let i = dice.roll(browsers.len());
        let b = &mut browsers[i];
        match dice.roll(20) {
            0..10 => b.edit(&mut dice, &mut n, now()),
            10..14 => {
                if b.pump(&mut dice, Activity::EditingWithCrashes, now()).is_err() {
                    b.crash();
                }
            }
            14..18 => drop(b.sync(&net, &now)),
            18 => b.store(),
            _ => b.crash(),
        }
        b.check_profiles();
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
        if let Some(back) = browsers.iter().flat_map(|b| b.deleted.values()).find(|d| shown.contains(*d)) {
            return Err(format!("{back} was deleted and is back"));
        }
        // Each edit has its own text, so one that's there twice is a copy too many.
        for p in view["profiles"].as_array().unwrap() {
            let passwords: Vec<Value> = p["passwords"].as_array().unwrap().iter().map(|p| serde_json::from_str::<Value>(p.as_str().unwrap()).unwrap()[1].take()).collect();
            if passwords.iter().map(Value::to_string).collect::<BTreeSet<_>>().len() < passwords.len() {
                checks::report(format!("step {} {what}: a password is there twice: {passwords:?}", browsers[0].checks.step));
            }
        }
        // Nobody here deletes an address, so the last one of a profile never goes.
        let (first, engine) = (&browsers[0], browsers[0].engine.as_ref().unwrap());
        for (local, _) in &first.names() {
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
            assert!(b.pump(&mut busy, Activity::Editing, now()).is_ok());
            b.sync(&net, &now).ok();
            assert!(b.pump(&mut busy, Activity::Editing, now()).is_ok());
            if busy.chance(25.0) {
                b.store();
                b.crash();
            }
        }
    }
    settle(&mut browsers, &net, &mut busy)?;

    // A new bridge reads the whole tree. The changes alone must already have given each profile all of it.
    for b in &mut browsers {
        let (device, version, names) = (b.device(), b.version(), b.names());
        let engine = b.engine.as_mut().unwrap();
        let mut fresh = Bridge::open(engine, &device, version).unwrap();
        for (profile, _) in names {
            let all = fresh.updates(engine, &profile, Type::Bookmarks).unwrap();
            if all != Default::default() {
                checks::report(format!("step {} a full read still gave bookmarks in {profile}", b.checks.step));
            }
        }
    }

    same(&browsers, "they differ after a busy time")?;

    // With everyone up to date, whatever one does is what all get.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        net.0.borrow_mut().now += 1000;
        browsers[i].edit(&mut dice, &mut n, now());
        let wanted = browsers[i].after_edit(&mut dice, now());
        settle(&mut browsers, &net, &mut dice)?;
        // Of two equal addresses one goes as soon as another browser gets them.
        let once = |mut view: Value| {
            view["profiles"].as_array_mut().unwrap().iter_mut().for_each(|p| p["addresses"].as_array_mut().unwrap().dedup());
            view
        };
        let before = once(wanted);
        let after = once(same(&browsers, "they differ after an edit")?);
        if let Some(d) = difference(&before, &after, String::new()) {
            checks::changed(&before, &after, format!("step {} an edit changed on its way: {d}", browsers[i].checks.step));
        }
    }

    // A space moves with everything in it, wherever the browser ends. All browsers could agree on having lost something, so this counts.
    let mut moves = Dice(seed ^ 0x6a09_e667_f3bc_c908);
    for _ in 0..3 {
        net.0.borrow_mut().now += 1000;
        CLOCK.set(now());
        let i = moves.roll(browsers.len());
        let space = moves.roll(browsers[i].spaces().len());
        let (id, _, from) = browsers[i].spaces()[space].clone();
        let b = &browsers[i];
        let others: Vec<String> = b.names().into_iter().map(|p| p.0).filter(|p| *p != from).collect();
        if others.is_empty() {
            break;
        }
        let to = &others[moves.roll(others.len())];
        // The next browser can rename something in this space before hearing of the move.
        let peer = (i + 1) % browsers.len();
        let peer = &mut browsers[peer];
        let (there, _, of) = peer.spaces()[space].clone();
        let p = peer.profiles.get_mut(&of).unwrap();
        if let Some(folder) = p.own("tangent.space_uuid", Some(&there))
            && let Some(link) = p.below(&folder).get(1)
        {
            p.change(link, |mut m| { m.set(11, format!("renamed {seed} {}", now()).as_str()); m });
        }
        let wanted = bookmarks(&peer.view());
        net.0.borrow_mut().now += 1000;
        CLOCK.set(now());
        let b = &mut browsers[i];
        b.move_space(&id, to);
        for _ in 0..6 {
            let (of, t) = [(APP, Type::Spaces), (&from[..], Type::Bookmarks), (&to[..], Type::Bookmarks)][moves.roll(3)];
            let mut risk = || if moves.chance(10.0) { Err(Crash) } else { Ok(()) };
            if b.exchange(of, t, &mut risk, None, now()).is_err() {
                b.crash();
            }
            b.sync(&net, &now).ok();
        }
        settle(&mut browsers, &net, &mut moves)?;
        let left = bookmarks(&same(&browsers, "they differ after a space has moved")?);
        if left != wanted {
            checks::changed(&json!(wanted), &json!(left), format!("step {} a space move changed bookmarks: {wanted:?} and {left:?}", browsers[i].checks.step));
        }
    }

    // Files that come up empty are no deletions. All of it comes back.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        let wanted = browsers[i].view();
        let what = browsers[i].lose(&mut dice);
        settle(&mut browsers, &net, &mut dice)?;
        let after = same(&browsers, "they differ after a loss")?;
        if let Some(d) = difference(&wanted, &after, String::new()) {
            checks::changed(&wanted, &after, format!("step {} view changed after loss of {what}: {d}", browsers[i].checks.step));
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
        let after = same(&browsers, "they differ after unreadable records")?;
        if let Some(d) = difference(&wanted, &after, String::new()) {
            checks::changed(&wanted, &after, format!("step {} couldn't read {what:?}, and something changed: {d}", browsers[i].checks.step));
        }
    }
    // If one was never sent, the last edit of it can be lost, but everyone still agrees.
    for _ in 0..3 {
        let i = dice.roll(browsers.len());
        net.0.borrow_mut().now += 1000;
        browsers[i].edit(&mut dice, &mut n, now());
        browsers[i].pump(&mut dice, Activity::Quiet, now()).ok();
        browsers[i].spoil("waiting AND NOT gone AND kind NOT LIKE 'visit%'", &mut dice);
        // If that was the only profile, the deletion of the one before waits until this one is offered again at the next start.
        settle(&mut browsers, &net, &mut dice).ok();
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
        let after = same(&browsers, "they differ without the sync database")?;
        if let Some(d) = difference(&wanted, &after, String::new()) {
            checks::changed(&wanted, &after, format!("step {} another sync database (older: {older}) changed something: {d}", browsers[i].checks.step));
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
    let mut browsers = [(); 2].map(|_| Browser::new(session(), false));
    browsers.iter_mut().for_each(|b| b.on = true);
    settle(&mut browsers, &net, &mut dice).unwrap();

    let b = &mut browsers[0];
    let first = b.names()[0].0.clone();
    let work = b.new_profile("Work");
    b.new_space(&new_id(), "Office", &work, 1);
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
        b.pump(&mut dice, Activity::Quiet, now()).ok();
    }
    b.store();
    let wanted = b.view();
    let e = b.engine.as_ref().unwrap();
    let kinds: BTreeSet<String> = e.db().prepare("SELECT kind FROM items WHERE waiting OR time <= 0").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(kinds, ["item", "password", "profile", "setting", "space"].map(String::from).into(), "all of it waits");
    e.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE waiting OR time <= 0", []).unwrap();
    assert!(e.get(&Key::new("profile", "", &work)).is_err());

    settle(&mut browsers, &net, &mut dice).unwrap();
    let unnamed = |mut view: Value| {
        view["profiles"].as_array_mut().unwrap().iter_mut().for_each(|p| p["id"] = json!(null));
        view["spaces"].as_array_mut().unwrap().iter_mut().for_each(|s| (s[0], s[2]) = (json!(null), json!(null)));
        view
    };
    let wanted = unnamed(wanted); // joining again names them by their titles
    assert_eq!(difference(&wanted, &unnamed(browsers[0].view()), String::new()), None, "nothing changed here");
    browsers[0].store();
    browsers[0].crash();
    settle(&mut browsers, &net, &mut dice).unwrap();
    assert_eq!(difference(&wanted, &unnamed(browsers[0].view()), String::new()), None, "nothing changed here after a new start");
    assert_eq!(difference(&wanted, &unnamed(browsers[1].view()), String::new()), None, "and the other one has it");
}

#[test]
fn browsers_agree() {
    use std::io::Write;
    use std::time::Instant;

    // Write each line at once, even when the test harness captures output.
    let report = |line: String| std::io::stderr().write_all(format!("{line}\n").as_bytes()).unwrap();
    let number = |name: &str| std::env::var(name).ok().map(|v| v.parse::<u64>().expect("expected a number"));
    let seed = number("SEED");
    let first = seed.or_else(|| number("START_SEED")).unwrap_or(0);
    let seconds = number("FOR");
    let minimum = number("MIN_RUNS").unwrap_or(0);
    let runs = number("RUNS").or_else(|| seconds.is_none().then_some(300));
    let end = runs.map(|n| first.checked_add(n).expect("seed range too large")).unwrap_or(u64::MAX);
    let jobs = number("JOBS").unwrap_or(4).clamp(1, 8) as usize;
    // A profile was deleted while another device moved a space into it, renamed it or brought it back.
    let again = [41116, 45044, 77880, 102_320].into_iter().filter(|_| seed.unwrap_or(0) == 0);
    let start = Instant::now();
    let work = std::sync::Mutex::new((again, first, vec![end; jobs], 0, 0, 0, Vec::new()));
    report(format!("Browser histories starting at {first} with {jobs} workers"));
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|all| {
        for t in 0..jobs {
            let work = &work;
            all.spawn(move || {
                loop {
                    // Claim one seed at a time so a timed run still covers a contiguous range.
                    let seed = {
                        let mut work = work.lock().unwrap();
                        let (again, next, pending, ..) = &mut *work;
                        if *next - first >= minimum && seconds.is_some_and(|s| start.elapsed().as_secs() >= s) {
                            break;
                        }
                        if let Some(s) = again.next() {
                            pending[t] = first;
                            s
                        } else if *next < end {
                            pending[t] = *next;
                            *next += 1;
                            pending[t]
                        } else {
                            break;
                        }
                    };
                    let (result, notes) = checks::run(seed);
                    let mut work = work.lock().unwrap();
                    let (_, next, pending, done, failed, last, findings) = &mut *work;
                    *done += 1;
                    if let Err(why) = result {
                        *failed += 1;
                        let owner = checks::known(seed, &why).map(|v| format!(" ({v})")).unwrap_or_default();
                        report(format!("{seed}: hard{owner} {}", why.chars().take(700).collect::<String>()));
                        for note in notes.triage.iter().chain(&notes.reported) {
                            report(format!("{seed}: earlier {}", note.chars().take(700).collect::<String>()));
                        }
                    } else if !notes.triage.is_empty() || !notes.reported.is_empty() {
                        findings.push((seed, notes));
                    } else if checks::KNOWN.iter().any(|&(s, ..)| s == seed) {
                        report(format!("Previously listed seed {seed} passed. Remove it from KNOWN."));
                    }
                    pending[t] = end;
                    let elapsed = start.elapsed().as_secs();
                    if elapsed >= *last + 30 {
                        let resume = (*pending.iter().min().unwrap()).min(*next);
                        let range = runs.map_or(String::new(), |_| format!(" RUNS={}", end - resume));
                        report(format!("{done} browser histories in {elapsed}s, {failed} failed. Resume with SEED={resume}{range}"));
                        *last = elapsed;
                    }
                }
            });
        }
    });
    drop(std::panic::take_hook());
    let (_, next, _, done, failed, _, mut findings) = work.into_inner().unwrap();
    findings.sort_by_key(|(seed, notes)| (!notes.triage.is_empty(), *seed));
    // Count each seed once, even if an earlier report was followed by possible loss.
    let triage = findings.iter().filter(|(_, notes)| !notes.triage.is_empty()).count();
    let reported = findings.len() - triage;
    for (seed, notes) in findings {
        for why in notes.reported {
            report(format!("reported {seed}: {}", why.chars().take(700).collect::<String>()));
        }
        for why in notes.triage {
            report(format!("needs triage {seed}: {}", why.chars().take(700).collect::<String>()));
        }
    }
    report(format!("{failed} hard, {reported} reported, {triage} need triage"));
    let failed = failed + triage;
    let count = next - first;
    let from = if seed.is_some() { "SEED" } else { "START_SEED" };
    report(format!("Played {done} browser histories ({} fixed and {count} in {first}..{next}), {failed} failed. Replay with {from}={first} RUNS={count} JOBS={jobs} sync/check.sh browsers", done - count));
    assert_eq!(failed, 0, "of {done} histories");
}

#[path = "browsers/recorded.rs"]
mod recorded;

#[path = "browsers/places.rs"]
mod places;
