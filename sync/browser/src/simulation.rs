//! Random histories of two or three browsers on one account, through the same snapshots and actions as the real one. What happens here is
//! what `browser_models_mac.inc` and `bookmarks_mac.inc` do, including an edit while an answer is on its way, a crash that loses the last
//! changes, and a file of bookmarks or spaces that comes up empty.
//!
//! RUNS=10000 cargo test --release simulation, and SEED=<number> repeats one and prints its steps
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::{Choice, Contents, Device, Engine, Session, crypto::Master, wire::Bytes};

use crate::catalog::Catalog;
use crate::common::{Dice, Net, sync};

const BAR: &str = "0bc5d13f-2cba-5d74-951f-3f233fe6c908";
const OTHER: &str = "82b081ec-3dd3-529c-8475-ab6c344590dd";
const CONTAINERS: [&str; 3] = ["tangent.root", "tangent.favorites", "tangent.space_uuid"];

type Nodes = Vec<(String, Value)>;

/// The bookmarks of a profile, each with its parent, and siblings in their order.
#[derive(Clone, Default)]
struct Marks {
    nodes: Nodes,
    /// In the same file as the rest.
    number: Option<i64>,
    removed: BTreeSet<String>,
    receipt: Option<Value>,
    /// The browser can't store links with this title.
    refuses: Option<String>,
}

impl Marks {
    fn get(&self, id: &str) -> Option<&Value> {
        self.nodes.iter().find(|n| n.0 == id).map(|n| &n.1)
    }
    fn change(&mut self, id: &str) -> &mut Value {
        &mut self.nodes.iter_mut().find(|n| n.0 == id).unwrap().1
    }
    fn children(&self, parent: &str) -> Vec<String> {
        let here = self.nodes.iter().filter(|n| n.1["parent"] == parent);
        here.map(|n| n.0.clone()).collect()
    }
    fn container(&self, id: &str) -> bool {
        self.get(id).is_some_and(|n| CONTAINERS.iter().any(|c| !n["meta"][c].is_null()))
    }
    fn within(&self, id: &str, of: &str) -> bool {
        id == of || self.get(id).is_some_and(|n| self.within(n["parent"].as_str().unwrap(), of))
    }
    fn folder(&self, meta: &str, value: &str) -> Option<String> {
        self.nodes.iter().find(|n| n.1["meta"][meta] == value).map(|n| n.0.clone())
    }
    fn ensure(&mut self, dice: &mut Dice, meta: &str, value: &str, title: &str) -> String {
        if let Some(id) = self.folder(meta, value) {
            return id;
        }
        let parent = match meta {
            "tangent.root" => OTHER.to_string(),
            _ => self.ensure(dice, "tangent.root", "1", "Tangent"),
        };
        let id = new_id(dice);
        self.nodes.push((id.clone(), json!({"parent":parent,"title":title,"meta":{meta:value}})));
        id
    }
    fn put_at(&mut self, id: &str, index: usize) {
        let from = self.nodes.iter().position(|n| n.0 == id).unwrap();
        let node = self.nodes.remove(from);
        let siblings = self.children(node.1["parent"].as_str().unwrap());
        let to = match siblings.get(index) {
            Some(next) => self.nodes.iter().position(|n| n.0 == *next).unwrap(),
            None => self.nodes.len(),
        };
        self.nodes.insert(to, node);
    }
    /// With everything in it, like a person does.
    fn remove(&mut self, id: &str) {
        for child in self.children(id) {
            self.remove(&child);
        }
        if !self.container(id) {
            self.removed.insert(id.into());
        }
        self.nodes.retain(|n| n.0 != id);
    }
    fn rows(&self) -> Value {
        let (mut rows, mut open) = (vec![], vec![BAR.to_string(), OTHER.to_string()]);
        while let Some(parent) = open.pop() {
            for id in self.children(&parent) {
                let node = self.get(&id).unwrap();
                rows.push(json!([id, node]));
                if node["url"].is_null() {
                    open.push(id);
                }
            }
        }
        json!(rows)
    }
    fn read(&self) -> Value {
        let mut read = json!({"rows":self.rows(),"removed":self.removed,"number":self.number});
        if let Some(receipt) = self.receipt.as_ref().filter(|r| **r != read["rows"]) {
            read["receipt"] = receipt.clone();
        }
        read
    }
    fn apply(&mut self, before: &Value, action: &Value) {
        self.number = action["number"].as_i64();
        let rows = action["rows"].as_object().unwrap();
        if rows.is_empty() {
            return;
        }
        // What the person has changed since then stays.
        let map = |rows: &Value| serde_json::from_value::<Nodes>(rows.clone()).unwrap().into_iter().collect::<BTreeMap<_, _>>();
        let (before, now) = (map(before), map(&self.rows()));
        let fits = |id: &&String| self.refuses.as_deref().is_none_or(|title| rows[*id]["title"] != title);
        let mut pending: Vec<&String> = rows.keys().filter(|id| before.get(*id) == now.get(*id)).filter(fits).collect();
        loop {
            let before = pending.len();
            pending.retain(|&id| {
                let row = &rows[id];
                let Some(parent) = row["parent"].as_str() else { return true };
                let top = parent == BAR || parent == OTHER;
                if (!top && self.get(parent).is_none_or(|p| !p["url"].is_null() || !p["meta"]["tangent.root"].is_null()))
                    || self.container(id)
                    || (self.get(id).is_some() && self.within(parent, id))
                {
                    return true;
                }
                if self.get(id).is_none() {
                    self.nodes.push((id.clone(), json!({"parent":parent,"meta":{}})));
                } else if self.get(id).unwrap()["parent"] != parent {
                    self.change(id)["parent"] = json!(parent);
                    self.put_at(id, usize::MAX);
                }
                let node = self.change(id);
                node["title"] = row["title"].clone();
                if !row["url"].is_null() {
                    node["url"] = row["url"].clone();
                }
                node["meta"] = row["meta"].clone();
                false
            });
            if pending.len() == before {
                break;
            }
        }
        loop {
            let before = pending.len();
            pending.retain(|&id| {
                if !rows[id].is_null() || self.get(id).is_none() || self.container(id) || !self.children(id).is_empty() {
                    return true;
                }
                self.nodes.retain(|n| n.0 != *id); // not something that the person did
                false
            });
            if pending.len() == before {
                break;
            }
        }
        for (parent, ids) in action["order"].as_object().unwrap() {
            // Others, such as one that was just added, stay where they are.
            let mut left: Vec<&str> = ids.as_array().unwrap().iter().filter_map(Value::as_str).filter(|id| self.get(id).is_some_and(|n| n["parent"] == *parent)).collect();
            left.reverse();
            let mut at = 0;
            while let Some(next) = left.last() {
                let here = self.children(parent);
                if here[at] == *next {
                    left.pop();
                } else if left.contains(&here[at].as_str()) {
                    self.put_at(next, at);
                    left.pop();
                }
                at += 1;
            }
        }
        self.receipt = Some(self.rows());
    }
}

/// The addresses of a profile. `number` isn't in the file, it only says which answer was applied last.
#[derive(Clone, Default)]
struct Book {
    rows: BTreeMap<String, Value>,
    removed: BTreeSet<String>,
    number: Option<i64>,
    /// The browser can't store an address of this organization.
    refuses: Option<String>,
}

/// Chromium works out the parts of a name.
fn complete(mut row: Value) -> Value {
    if let Some((given, family)) = row["name"].as_str().and_then(|n| n.split_once(' ')).map(|(a, b)| (a.to_string(), b.to_string())) {
        row["given-name"] = json!(given);
        row["family-name"] = json!(family);
    }
    row
}

impl Book {
    fn apply(&mut self, before: &Value, action: &Value) {
        if action["part"] == "observedAddresses" {
            self.removed.retain(|id| !before["removed"].as_array().unwrap().contains(&json!(id)));
            return;
        }
        self.number = action["number"].as_i64();
        for (id, row) in action["rows"].as_object().unwrap() {
            let fits = self.refuses.as_deref().is_none_or(|name| row["organization"] != name);
            if !fits || before["rows"].get(id) != self.rows.get(id) {
                continue;
            }
            if row.is_null() { self.rows.remove(id) } else { self.rows.insert(id.clone(), complete(row.clone())) };
        }
    }
}

/// What's in its files.
#[derive(Clone, Default)]
struct Files {
    books: BTreeMap<String, Book>,
    profiles: Nodes,
    spaces: Nodes,
    marks: BTreeMap<String, Marks>,
    removed_spaces: BTreeSet<String>,
    removed_profiles: BTreeSet<String>,
}

impl Files {
    fn snapshot(&self) -> Value {
        let marks: BTreeMap<_, _> = self.marks.iter().map(|(id, m)| (id, m.read())).collect();
        let prefs: BTreeMap<_, _> = self.profiles.iter().map(|(id, _)| (id, json!({}))).collect();
        let books: BTreeMap<_, _> = self.books.iter().map(|(id, b)| (id, json!({"rows":b.rows,"removed":b.removed,"number":b.number}))).collect();
        json!({"profile":self.profiles,"space":self.spaces,"bookmarks":marks,"prefs":prefs,"addresses":books,
               "removed":{"space":self.removed_spaces,"profile":self.removed_profiles}})
    }

    fn add_profile(&mut self, id: &str, title: &str) {
        self.profiles.push((id.into(), json!({"title":title})));
        self.marks.insert(id.into(), Marks::default());
        self.books.insert(id.into(), Book::default());
    }

    /// Moves the space's folder along, like the real one.
    fn bind(&mut self, space: &str, to: &str) {
        let row = &mut self.spaces.iter_mut().find(|s| s.0 == space).unwrap().1;
        let from = row["profile"].as_str().unwrap().to_string();
        row["profile"] = json!(to);
        let source = self.marks.get_mut(&from).unwrap();
        let Some(folder) = source.folder("tangent.space_uuid", space) else { return };
        let moved: Nodes = source.nodes.iter().filter(|n| source.within(&n.0, &folder)).cloned().collect();
        source.remove(&folder);
        let target = self.marks.get_mut(to).unwrap();
        let root = target.ensure(&mut Dice(folder.len() as u64 + target.nodes.len() as u64), "tangent.root", "1", "Tangent");
        target.nodes.extend(moved);
        target.change(&folder)["parent"] = json!(root);
    }

    /// If another device deleted it, what's still in it here isn't something that this person deleted.
    fn remove_space(&mut self, id: &str, by_person: bool) {
        let home = self.spaces.iter().find(|s| s.0 == id).unwrap().1["profile"].as_str().unwrap().to_string();
        let marks = self.marks.get_mut(&home).unwrap();
        if let Some(folder) = marks.folder("tangent.space_uuid", id) {
            let removed = marks.removed.clone();
            marks.remove(&folder);
            if !by_person {
                marks.removed = removed;
            }
        }
        self.spaces.retain(|s| s.0 != id);
        self.removed_spaces.insert(id.into());
    }

    fn remove_profile(&mut self, dice: &mut Dice, id: &str) {
        if self.profiles.len() == 1 {
            self.add_profile(&new_id(dice), "Profile 1");
        }
        let heir = self.profiles.iter().find(|p| p.0 != id).unwrap().0.clone();
        let spaces: Vec<String> = self.spaces.iter().filter(|s| s.1["profile"] == id).map(|s| s.0.clone()).collect();
        for space in spaces {
            self.bind(&space, &heir);
        }
        self.profiles.retain(|p| p.0 != id);
        self.marks.remove(id);
        self.books.remove(id);
        self.removed_profiles.insert(id.into());
    }

    fn view(&self) -> Value {
        fn tree(marks: &Marks, parent: &str) -> Value {
            let all = marks.children(parent).into_iter().filter(|id| !marks.container(id));
            json!(all.map(|id| json!([id, marks.get(&id).unwrap()["title"], marks.get(&id).unwrap()["url"], marks.get(&id).unwrap()["meta"], tree(marks, &id)])).collect::<Vec<_>>())
        }
        let name = |id: &Value| self.profiles.iter().find(|p| id == &p.0).map(|p| p.1["title"].clone());
        let spaces: Vec<Value> = self.spaces.iter().map(|(id, s)| {
            let marks = &self.marks[s["profile"].as_str().unwrap()];
            json!([s["title"], s["icon"], name(&s["profile"]), marks.folder("tangent.space_uuid", id).map_or(json!([]), |f| tree(marks, &f))])
        }).collect();
        let mut profiles: Vec<Value> = self.profiles.iter().map(|(id, p)| {
            let marks = &self.marks[id];
            let mut addresses: Vec<Value> = self.books[id].rows.values().cloned().map(complete).collect();
            addresses.sort_by_key(Value::to_string);
            json!([p["title"], addresses, tree(marks, BAR), tree(marks, OTHER), marks.folder("tangent.favorites", "1").map_or(json!([]), |f| tree(marks, &f))])
        }).collect();
        profiles.sort_by_key(Value::to_string);
        json!({"spaces":spaces,"profiles":profiles})
    }

    /// Not those in the folder of a space that was lost.
    fn seen(&self) -> BTreeSet<String> {
        let mut items = self.items();
        for marks in self.marks.values() {
            for (folder, node) in marks.nodes.iter().filter(|n| n.1["meta"]["tangent.space_uuid"].is_string()) {
                if !self.spaces.iter().any(|s| node["meta"]["tangent.space_uuid"] == s.0.as_str()) {
                    items.retain(|i| !marks.within(i, folder));
                }
            }
        }
        items
    }

    fn items(&self) -> BTreeSet<String> {
        let all = self.marks.values().flat_map(|m| m.nodes.iter().filter(|n| !m.container(&n.0)));
        all.map(|n| n.0.clone()).chain(self.books.values().flat_map(|b| b.rows.keys().map(|id| format!("address {id}")))).collect()
    }
}

thread_local! {
    pub(crate) static PRINT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Browser {
    name: usize,
    engine: Option<Engine>,
    session: Session,
    catalog: Catalog,
    files: Files,
    stored: Files,
    flight: Option<(Value, Value)>,
}

pub(crate) fn session() -> Session {
    Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [7; 32]), old: vec![] }
}

pub(crate) fn connection() -> Connection {
    Connection::open_in_memory().unwrap()
}

pub(crate) fn new_id(dice: &mut Dice) -> String {
    let hex: String = (0..32).map(|_| format!("{:x}", dice.roll(16))).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

fn choice() -> Choice {
    Choice { kinds: ["profile", "space", "item", "address", "device"].map(String::from).into(), ..Choice::default() }
}

impl Browser {
    fn new(dice: &mut Dice, n: usize) -> Self {
        let session = session();
        let mut engine = Engine::open(connection(), session.clone(), choice()).unwrap();
        let catalog = Catalog::open(&mut engine, "1").unwrap();
        let mut files = Files::default();
        let home = new_id(dice);
        files.add_profile(&home, "Home");
        files.spaces.push((new_id(dice), json!({"title":"Personal","profile":home,"icon":"x"})));
        let marks = files.marks.get_mut(&home).unwrap();
        for i in 0..dice.roll(4) {
            let url = format!("https://{n}{i}.test/");
            marks.nodes.push((new_id(dice), json!({"parent":BAR,"title":format!("{n} {i}"),"url":url,"meta":{}})));
        }
        if dice.chance(50.0) {
            files.books.get_mut(&home).unwrap().rows.insert(new_id(dice), complete(json!({"name":format!("Person {n}"),"country":"US"})));
        }
        Browser { name: n, engine: Some(engine), session, catalog, stored: files.clone(), files, flight: None }
    }

    fn ask(&mut self, now: i64) {
        if self.flight.is_none() {
            let before = self.files.snapshot();
            let reply = self.catalog.exchange(self.engine.as_mut().unwrap(), &before, None, now).unwrap();
            if PRINT.get() {
                println!("   {} saw {} {} {}\n      gets {}", self.name, before["bookmarks"], before["removed"], before["addresses"], reply);
            }
            self.flight = Some((before, reply));
        }
    }

    fn apply(&mut self, dice: &mut Dice) -> bool {
        let Some((before, reply)) = self.flight.take() else { return false };
        let now = self.files.snapshot();
        let same = ["profile", "space"].iter().all(|part| before[part] == now[part]);
        let files = &mut self.files;
        let ids = |v: &Value| serde_json::from_value::<BTreeSet<String>>(v.clone()).unwrap_or_default();
        if reply["observedRemovals"] == true {
            files.removed_spaces.retain(|i| !ids(&before["removed"]["space"]).contains(i));
            files.removed_profiles.retain(|i| !ids(&before["removed"]["profile"]).contains(i));
        }
        // A profile may be closed for a moment. Its part of the answer is lost.
        let closed = files.profiles[dice.roll(files.profiles.len())].0.clone();
        let closed = dice.chance(15.0).then_some(closed);
        let open = |id: &str| closed.as_deref() != Some(id);
        for id in ids(&reply["observedBookmarks"]) {
            let Some(marks) = files.marks.get_mut(&id).filter(|_| open(&id)) else { continue };
            marks.receipt = None;
            marks.removed.retain(|i| !ids(&before["bookmarks"][&id]["removed"]).contains(i));
        }
        let actions = reply["actions"].as_array().cloned().unwrap_or_default();
        for action in &actions {
            let (id, value) = (action["id"].as_str().unwrap(), &action["value"]);
            match action["part"].as_str().unwrap() {
                "item" | "roots" | "address" | "observedAddresses" if !open(id) || !files.marks.contains_key(id) => {}
                "address" | "observedAddresses" => files.books.get_mut(id).unwrap().apply(&before["addresses"][id], action),
                "item" => files.marks.get_mut(id).unwrap().apply(&before["bookmarks"][id]["rows"], action),
                "profile" | "space" if !same => return true,
                "roots" => {
                    let marks = files.marks.get_mut(id).unwrap();
                    if action["favorites"] == true {
                        marks.ensure(dice, "tangent.favorites", "1", "Favorites");
                    }
                    for (space, row) in &files.spaces {
                        if ids(&action["spaces"]).contains(space) && row["profile"] == id {
                            marks.ensure(dice, "tangent.space_uuid", space, row["title"].as_str().unwrap());
                        }
                    }
                }
                "profile" if value.is_null() => {
                    // Something in it that sync hasn't seen yet comes first.
                    if ["bookmarks", "addresses"].iter().all(|part| before[part][id] == now[part][id]) {
                        files.remove_profile(dice, id);
                    }
                    return true;
                }
                "space" if value.is_null() => {
                    files.remove_space(id, false);
                    return true;
                }
                "profile" => {
                    match files.profiles.iter_mut().find(|p| p.0 == id) {
                        Some(profile) => profile.1 = value.clone(),
                        None => files.add_profile(id, value["title"].as_str().unwrap()),
                    }
                    return true;
                }
                _ => {
                    let home = value["profile"].as_str().unwrap();
                    if !files.profiles.iter().any(|p| p.0 == home) {
                        return true;
                    }
                    match files.spaces.iter().position(|s| s.0 == id) {
                        None => files.spaces.push((id.into(), value.clone())),
                        Some(_) if files.spaces.iter().any(|s| s.0 == id && s.1["profile"] != home) => files.bind(id, home),
                        Some(at) => files.spaces[at].1 = value.clone(),
                    }
                    return true;
                }
            }
        }
        if let Some(order) = reply["order"].as_array().filter(|o| same && o.len() == files.spaces.len()) {
            let now: Vec<&String> = files.spaces.iter().map(|s| &s.0).collect();
            if json!(now) != json!(order) {
                files.spaces.sort_by_key(|s| order.iter().position(|o| *o == s.0));
                return true;
            }
        }
        before != now || !actions.is_empty() || reply["deferred"] == true || reply["joining"] == true
    }

    fn restart(&mut self) {
        let choice = self.engine.as_ref().unwrap().choice().clone();
        let db = self.engine.take().unwrap().close();
        self.engine = Some(Engine::open(db, self.session.clone(), choice).unwrap());
        self.catalog = Catalog::open(self.engine.as_mut().unwrap(), "1").unwrap();
        self.flight = None;
        for marks in self.files.marks.values_mut() {
            marks.receipt = None;
            marks.removed.clear();
        }
        for book in self.files.books.values_mut() {
            (book.removed, book.number) = (BTreeSet::new(), None);
        }
        self.files.removed_spaces.clear();
        self.files.removed_profiles.clear();
    }

    /// Something that a person does. What they delete goes into `deleted`.
    fn edit(&mut self, dice: &mut Dice, n: &mut usize, deleted: &mut BTreeSet<String>) -> String {
        *n += 1;
        let files = &mut self.files;
        let (before, seen) = (files.items(), files.seen());
        let profile = files.profiles[dice.roll(files.profiles.len())].0.clone();
        let space = files.spaces[dice.roll(files.spaces.len())].clone();
        let did = match dice.roll(18) {
            0 => {
                let id = new_id(dice);
                files.add_profile(&id, &format!("Profile {n}"));
                format!("new profile {id}")
            }
            1 => {
                let id = new_id(dice);
                files.spaces.push((id.clone(), json!({"title":format!("Space {n}"),"profile":profile,"icon":"y"})));
                format!("new space {id} in {profile}")
            }
            2 => {
                files.spaces.iter_mut().find(|s| s.0 == space.0).unwrap().1["title"] = json!(format!("Renamed {n}"));
                format!("rename space {}", space.0)
            }
            3 if space.1["profile"] != profile.as_str() => {
                files.bind(&space.0, &profile);
                format!("move space {} to {profile}", space.0)
            }
            4 if files.spaces.len() > 1 => {
                files.remove_space(&space.0, true);
                format!("remove space {}", space.0)
            }
            5 if files.profiles.len() > 1 && dice.chance(40.0) => {
                files.remove_profile(dice, &profile);
                format!("remove profile {profile}")
            }
            6 => {
                let from = dice.roll(files.spaces.len());
                let row = files.spaces.remove(from);
                files.spaces.insert(dice.roll(files.spaces.len() + 1), row);
                "move a space".into()
            }
            16 | 17 => {
                let book = files.books.get_mut(&profile).unwrap();
                let some: Option<String> = (!book.rows.is_empty()).then(|| book.rows.keys().nth(dice.roll(book.rows.len())).unwrap().clone());
                match (some, dice.roll(3)) {
                    (Some(id), 0) => {
                        book.rows.remove(&id);
                        book.removed.insert(id.clone());
                        format!("delete address {id}")
                    }
                    (Some(id), 1) => {
                        let field = ["organization", "postal-code", "address-level2"][dice.roll(3)];
                        book.rows.get_mut(&id).unwrap()[field] = json!(format!("{n}"));
                        format!("change address {id}")
                    }
                    _ => {
                        let id = new_id(dice);
                        let row = json!({"name":format!("New {n}"),"country":"US"});
                        // Another device may not work out the parts.
                        book.rows.insert(id.clone(), if dice.chance(50.0) { complete(row) } else { row });
                        format!("add address {id}")
                    }
                }
            }
            kind => {
                let saved = space.1["profile"] == profile.as_str() && dice.chance(60.0);
                let marks = files.marks.get_mut(&profile).unwrap();
                let top = match dice.roll(4) {
                    _ if saved => marks.ensure(dice, "tangent.space_uuid", &space.0, space.1["title"].as_str().unwrap()),
                    0 => marks.ensure(dice, "tangent.favorites", "1", "Favorites"),
                    1 => OTHER.into(),
                    _ => BAR.into(),
                };
                let split = |m: &Marks, id: &str| m.get(id).is_some_and(|n| !n["meta"]["tangent.split.layout"].is_null());
                let items: Vec<String> = marks.nodes.iter().filter(|n| seen.contains(&n.0) && !split(marks, n.1["parent"].as_str().unwrap())).map(|n| n.0.clone()).collect();
                let folders: Vec<String> = items.iter().filter(|i| marks.get(i).unwrap()["url"].is_null() && !split(marks, i)).cloned().collect();
                let parent = if !folders.is_empty() && dice.chance(40.0) { folders[dice.roll(folders.len())].clone() } else { top };
                let id = new_id(dice);
                match kind {
                    7 | 8 => {
                        marks.nodes.push((id.clone(), json!({"parent":parent,"title":format!("Link {n}"),"url":format!("https://{n}.test/"),"meta":{}})));
                        let at = dice.roll(marks.children(&parent).len());
                        marks.put_at(&id, at);
                        format!("add link {id} in {parent} at {at}")
                    }
                    9 => {
                        marks.nodes.push((id.clone(), json!({"parent":parent,"title":format!("Folder {n}"),"meta":{"tangent.icon":"z"}})));
                        format!("add folder {id} in {parent}")
                    }
                    10 => {
                        marks.nodes.push((id.clone(), json!({"parent":parent,"title":"","meta":{"tangent.split.layout":"side_by_side","tangent.split.ratio":"0.5"}})));
                        for i in 0..2 + dice.roll(3) {
                            let pane = new_id(dice);
                            marks.nodes.push((pane, json!({"parent":id,"title":"Pane","url":format!("https://p{i}.{n}.test/"),"meta":{}})));
                        }
                        format!("add split {id} in {parent}")
                    }
                    _ if items.is_empty() => "nothing".into(),
                    11 | 12 => {
                        let id = &items[dice.roll(items.len())];
                        if split(marks, id) {
                            marks.change(id)["meta"] = json!({"tangent.split.layout":"stacked","tangent.split.ratio":"0.25"});
                        } else {
                            marks.change(id)["title"] = json!(format!("Title {n}"));
                        }
                        format!("change {id}")
                    }
                    13 => {
                        let id = &items[dice.roll(items.len())];
                        if !marks.within(&parent, id) {
                            marks.change(id)["parent"] = json!(parent);
                            let at = dice.roll(marks.children(&parent).len());
                            marks.put_at(id, at);
                        }
                        format!("move {id} to {parent}")
                    }
                    _ => {
                        let id = &items[dice.roll(items.len())];
                        marks.remove(id);
                        format!("delete {id}")
                    }
                }
            }
        };
        deleted.extend(before.difference(&self.files.items()).cloned());
        did
    }
}

fn settle(browsers: &mut [Browser], net: &Net, dice: &mut Dice) -> Result<(), String> {
    net.0.borrow_mut().faults = false;
    for b in browsers.iter_mut() {
        b.apply(dice); // what was still on its way
    }
    for _ in 0..60 {
        let mut busy = false;
        let count = net.0.borrow().store.last;
        for b in browsers.iter_mut() {
            net.0.borrow_mut().now += 1000;
            sync(b.engine.as_mut().unwrap(), net, &|| net.0.borrow().now).map_err(|e| format!("{e:?}"))?;
            let before = b.files.view();
            b.ask(net.0.borrow().now);
            busy |= b.apply(dice) || b.files.view() != before;
        }
        for b in browsers.iter_mut() {
            sync(b.engine.as_mut().unwrap(), net, &|| net.0.borrow().now).map_err(|e| format!("{e:?}"))?;
        }
        if !busy && net.0.borrow().store.last == count {
            return Ok(());
        }
    }
    Err("it doesn't come to rest".into())
}

fn history(seed: u64, print: bool) -> Result<(), String> {
    PRINT.set(print);
    let mut dice = Dice(seed);
    let net = Net::new(1, seed);
    let count = 2 + dice.roll(2);
    let mut browsers: Vec<Browser> = (0..count).map(|n| Browser::new(&mut dice, n)).collect();
    let (mut n, mut deleted) = (0, BTreeSet::new());
    let mut known: BTreeSet<String> = browsers.iter().flat_map(|b| b.files.items()).collect();
    // One at a time, everything has to come out exactly as it was done.
    let calm = dice.chance(50.0);
    if calm || dice.chance(50.0) {
        settle(&mut browsers, &net, &mut dice)?;
    }
    for step in 0..6 + dice.roll(40) {
        let i = dice.roll(browsers.len());
        net.0.borrow_mut().now += 1 + dice.roll(3000) as i64;
        net.0.borrow_mut().faults = !calm;
        let now = net.0.borrow().now;
        let b = &mut browsers[i];
        let did = match dice.roll(10) {
            // A batch is on its way while the person goes on.
            0..4 => {
                if dice.chance(50.0) {
                    b.ask(now);
                }
                let did = b.edit(&mut dice, &mut n, &mut deleted);
                known.extend(b.files.seen());
                did
            }
            4 | 5 => {
                b.ask(now);
                "ask".into()
            }
            6 => {
                b.apply(&mut dice);
                "apply".into()
            }
            7 => {
                sync(b.engine.as_mut().unwrap(), &net, &|| net.0.borrow().now).ok();
                "sync".into()
            }
            8 => {
                b.stored = b.files.clone();
                "store".into()
            }
            _ if calm || dice.chance(40.0) => "nothing".into(),
            _ => {
                let what = dice.roll(4);
                let before = b.files.items();
                match what {
                    0 => {}
                    1 => b.files = b.stored.clone(),
                    2 => {
                        b.files.marks.values_mut().for_each(|m| *m = Marks::default());
                        b.files.books.values_mut().for_each(|b| *b = Book::default());
                    }
                    _ => b.files.spaces.truncate(1),
                }
                // What was never sent went with the file.
                let (after, engine) = (b.files.seen(), b.engine.as_ref().unwrap());
                let compared = |key: &tangent_sync::Key| {
                    let id = key.id(&engine.session().master);
                    engine.db().query_row("SELECT time > 0 FROM items WHERE id = ?", [id.0], |r| r.get::<_, bool>(0)).unwrap()
                };
                let sent = |kind: &str, profile: &str| engine.list(kind, profile).unwrap().into_iter().filter(|r| compared(&r.key)).map(|r| r.key.name);
                let mut sure: BTreeSet<String> = sent("item", "").collect();
                for profile in engine.list("profile", "").unwrap() {
                    sure.extend(sent("address", &profile.key.name).map(|id| format!("address {id}")));
                }
                known.retain(|i| !before.contains(i) || after.contains(i) || sure.contains(i));
                b.restart();
                format!("crash {what}")
            }
        };
        if print {
            println!("{i}: {did}");
        }
        if calm {
            let done = browsers[i].files.view();
            settle(&mut browsers, &net, &mut dice)?;
            let now = browsers[i].files.view();
            if now != done {
                return Err(format!("{step} {did} came out differently: {}", difference(&done, &now)));
            }
            check(&browsers, &known, &deleted, true).map_err(|e| format!("calm, after {step} {did}: {e}"))?;
        }
    }
    settle(&mut browsers, &net, &mut dice)?;
    check(&browsers, &known, &deleted, calm)
}

fn difference(a: &Value, b: &Value) -> String {
    let lines = |v: &Value| format!("{v:#}").lines().map(|l| l.trim().to_string()).collect::<Vec<_>>();
    let (a, b) = (lines(a), lines(b));
    let at = a.iter().zip(&b).position(|(a, b)| a != b).unwrap_or(a.len().min(b.len()));
    let near = |v: &[String]| v[at.saturating_sub(4)..(at + 6).min(v.len())].join(" ");
    format!("{}   <>   {}", near(&a), near(&b))
}

fn check(browsers: &[Browser], known: &BTreeSet<String>, deleted: &BTreeSet<String>, calm: bool) -> Result<(), String> {
    let first = browsers[0].files.view();
    for (i, b) in browsers.iter().enumerate().skip(1) {
        let view = b.files.view();
        if view != first {
            return Err(format!("0 and {i} differ: {}", difference(&first, &view)));
        }
    }
    let items = browsers[0].files.items();
    // A deleted profile or space takes along what other devices had added by then. An address that the account didn't have can be brought back.
    let gone = |kind| browsers[0].engine.as_ref().unwrap().list_with_deletions(kind, "").unwrap().into_iter().filter(|r| r.deleted);
    let when: BTreeSet<i64> = gone("profile").chain(gone("space")).map(|r| r.time).collect();
    let along: BTreeSet<String> = gone("item").filter(|r| when.contains(&r.time)).map(|r| r.key.name).collect();
    let addresses = |all: Vec<Contents>| all.into_iter().filter(|r| r.key.kind == "address").map(|r| format!("address {}", r.key.name));
    let engines = || browsers.iter().map(|b| b.engine.as_ref().unwrap());
    let account = gone("profile").flat_map(|p| addresses(browsers[0].engine.as_ref().unwrap().list_with_deletions("address", &p.key.name).unwrap()));
    let along: BTreeSet<String> = along.into_iter().chain(account).chain(engines().flat_map(|e| addresses(e.lost_edits().unwrap()))).collect();
    let along = |i: &String| along.contains(i);
    if let Some(lost) = known.difference(&items).find(|i| !deleted.contains(*i) && !along(i)) {
        return Err(format!("{lost} is lost"));
    }
    if let Some(back) = deleted.intersection(&items).next().filter(|_| calm) {
        return Err(format!("{back} is back"));
    }
    Ok(())
}

#[test]
fn files_that_come_up_empty_are_filled_again() {
    let (mut dice, net) = (Dice(5), Net::new(1, 5));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    for (n, b) in all.iter_mut().enumerate() {
        b.files.books.values_mut().next().unwrap().rows.insert(new_id(&mut dice), complete(json!({"name":format!("Also {n}"),"country":"US"})));
        b.files.marks.values_mut().next().unwrap().nodes.push((new_id(&mut dice), json!({"parent":BAR,"title":"Link","url":format!("https://also{n}.test/"),"meta":{}})));
    }
    settle(&mut all, &net, &mut dice).unwrap();
    let whole = all[0].files.view();
    assert_eq!(whole, all[1].files.view());
    for lost in [0, 1] {
        all[lost].files.marks.values_mut().for_each(|m| *m = Marks::default());
        all[lost].files.books.values_mut().for_each(|b| *b = Book::default());
        all[lost].restart();
        settle(&mut all, &net, &mut dice).unwrap();
        assert!(all.iter().all(|b| b.files.view() == whole), "{lost}");
    }
}

/// It gets again what it may have lost, because the number in its file is older. What the person deletes before that stays deleted.
/// Brings back all that other devices replaced, as the account window does.
fn bring_back(b: &mut Browser, now: i64) -> usize {
    b.restart(); // it's kept for longer than the app runs
    let engine = b.engine.as_mut().unwrap();
    let lost: Vec<_> = engine.lost_edits().unwrap().into_iter().map(|c| (c.key, c.value)).collect();
    engine.put_back(lost, now).unwrap().len()
}

#[test]
fn what_was_added_to_a_profile_deleted_elsewhere_can_be_brought_back() {
    // Once before sync has seen it, once while the answer that removes the profile is on its way, and once after it was sent.
    for when in 0..3 {
        let (mut dice, net) = (Dice(41 + when), Net::new(1, 41));
        let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
        all[0].files.add_profile(&new_id(&mut dice), "Work");
        settle(&mut all, &net, &mut dice).unwrap();
        let work = |b: &Browser| b.files.profiles.iter().find(|p| p.1["title"] == "Work").unwrap().0.clone();
        let (there, here) = (work(&all[0]), work(&all[1]));
        all[0].files.remove_profile(&mut dice, &there);
        settle(&mut all[..1], &net, &mut dice).unwrap();

        let (person, link) = (new_id(&mut dice), new_id(&mut dice));
        let add = |b: &mut Browser| {
            b.files.books.get_mut(&here).unwrap().rows.insert(person.clone(), complete(json!({"name":"Offline","country":"US"})));
            b.files.marks.get_mut(&here).unwrap().nodes.push((link.clone(), json!({"parent":BAR,"title":"Offline","url":"https://offline.test/","meta":{}})));
        };
        let b = &mut all[1];
        if when == 1 {
            for _ in 0..9 {
                let gives = |b: &Browser| b.flight.as_ref().is_some_and(|f| f.1["actions"].to_string().contains(&format!("\"id\":\"{here}\",\"part\":\"profile\"")));
                net.0.borrow_mut().now += 1000;
                sync(b.engine.as_mut().unwrap(), &net, &|| net.0.borrow().now).unwrap();
                b.ask(net.0.borrow().now);
                if gives(b) {
                    break;
                }
                b.apply(&mut dice);
            }
            assert!(b.flight.is_some(), "it was about to be removed");
        }
        add(b);
        if when == 2 {
            b.ask(net.0.borrow().now);
        }
        settle(&mut all, &net, &mut dice).unwrap();
        assert!(!all[1].files.marks.contains_key(&here), "{when}");
        assert!(all.iter().all(|b| b.files.items().contains(&link)), "{when}: bookmarks move to another profile");
        assert!(!all[1].files.items().contains(&format!("address {person}")));
        let now = net.0.borrow().now;
        assert_eq!(bring_back(&mut all[1], now), 1, "{when}");
        settle(&mut all, &net, &mut dice).unwrap();
        for b in &all {
            assert!(b.files.books.values().any(|book| book.rows.values().any(|v| v["name"] == "Offline")), "{when}: {}", b.name);
        }
    }
}

#[test]
fn what_the_account_replaced_at_the_first_sign_in_can_be_brought_back() {
    let (mut dice, net) = (Dice(51), Net::new(1, 51));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    all[1].files.profiles[0].1["title"] = json!("My own name");
    all[1].files.spaces[0].1["icon"] = json!("y");
    settle(&mut all[..1], &net, &mut dice).unwrap();
    settle(&mut all, &net, &mut dice).unwrap();
    assert_eq!(all[1].files.profiles[0].1["title"], "Home");
    assert_eq!(all[1].files.spaces[0].1["icon"], "x");
    let now = net.0.borrow().now;
    assert_eq!(bring_back(&mut all[1], now), 2);
    settle(&mut all, &net, &mut dice).unwrap();
    for b in &all {
        assert_eq!(b.files.profiles[0].1["title"], "My own name");
        assert_eq!(b.files.spaces[0].1["icon"], "y");
    }
}

#[test]
fn what_is_deleted_right_after_a_crash_stays_deleted() {
    let (mut dice, net) = (Dice(7), Net::new(1, 7));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    let link = new_id(&mut dice);
    all[0].files.marks.values_mut().next().unwrap().nodes.push((link.clone(), json!({"parent":BAR,"title":"Link","url":"https://example.org/","meta":{}})));
    settle(&mut all, &net, &mut dice).unwrap();
    let stored = all[1].files.clone();
    all[0].files.marks.values_mut().find(|m| m.get(&link).is_some()).unwrap().change(&link)["title"] = json!("Renamed");
    settle(&mut all, &net, &mut dice).unwrap();
    all[1].files = stored;
    all[1].restart();
    all[1].files.marks.values_mut().find(|m| m.get(&link).is_some()).unwrap().remove(&link);
    settle(&mut all, &net, &mut dice).unwrap();
    assert!(all.iter().all(|b| !b.files.items().contains(&link)));
}

/// The app quits right after it wrote an address, so it's not known whether that worked.
#[test]
fn what_is_deleted_right_after_it_was_written_stays_deleted() {
    let (mut dice, net) = (Dice(9), Net::new(1, 9));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    let person = new_id(&mut dice);
    all[0].files.books.values_mut().next().unwrap().rows.insert(person.clone(), json!({"name":"Someone","country":"US"}));
    settle(&mut all, &net, &mut dice).unwrap();
    fn row<'b>(b: &'b mut Browser, id: &str) -> Option<&'b mut Value> {
        b.files.books.values_mut().find_map(|b| b.rows.get_mut(id))
    }
    row(&mut all[0], &person).unwrap()["organization"] = json!("Changed");
    for _ in 0..20 {
        for b in all.iter_mut() {
            net.0.borrow_mut().now += 1000;
            b.ask(net.0.borrow().now);
            b.apply(&mut dice);
            sync(b.engine.as_mut().unwrap(), &net, &|| net.0.borrow().now).unwrap();
        }
        if row(&mut all[1], &person).unwrap()["organization"] == "Changed" {
            break;
        }
    }
    all[1].restart();
    let book = all[1].files.books.values_mut().find(|b| b.rows.contains_key(&person)).unwrap();
    book.rows.remove(&person);
    book.removed.insert(person.clone());
    settle(&mut all, &net, &mut dice).unwrap();
    assert!(all.iter_mut().all(|b| row(b, &person).is_none()));
}

/// The space comes later than what's in it, because the browser has to make its folder first.
#[test]
fn what_moved_to_a_new_space_is_never_missing() {
    let (mut dice, net) = (Dice(5), Net::new(1, 5));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    let (link, space) = (new_id(&mut dice), new_id(&mut dice));
    all[0].files.marks.values_mut().next().unwrap().nodes.push((link.clone(), json!({"parent":BAR,"title":"Link","url":"https://example.org/","meta":{}})));
    settle(&mut all, &net, &mut dice).unwrap();
    let home = all[0].files.marks.iter().find(|(_, m)| m.get(&link).is_some()).unwrap().0.clone();
    all[0].files.spaces.push((space.clone(), json!({"title":"New","profile":home,"icon":"y"})));
    let marks = all[0].files.marks.get_mut(&home).unwrap();
    let folder = marks.ensure(&mut dice, "tangent.space_uuid", &space, "New");
    marks.change(&link)["parent"] = json!(folder);
    net.0.borrow_mut().faults = false;
    for _ in 0..20 {
        for b in all.iter_mut() {
            net.0.borrow_mut().now += 1000;
            b.ask(net.0.borrow().now);
            b.apply(&mut dice);
            sync(b.engine.as_mut().unwrap(), &net, &|| net.0.borrow().now).unwrap();
            assert!(b.files.items().contains(&link));
        }
    }
    let there = all[1].files.marks.values().find(|m| m.get(&link).is_some()).unwrap();
    let parent = there.get(&link).unwrap()["parent"].as_str().unwrap();
    assert_eq!(there.get(parent).unwrap()["meta"]["tangent.space_uuid"], space.as_str());
}

/// It's offered once, and again only after something else changed. Everything else goes on.
#[test]
fn what_a_browser_cannot_store_does_not_keep_it_busy() {
    let (mut dice, net) = (Dice(3), Net::new(1, 3));
    let mut all: Vec<Browser> = (0..2).map(|n| Browser::new(&mut dice, n)).collect();
    settle(&mut all, &net, &mut dice).unwrap();
    let add = |b: &mut Browser, dice: &mut Dice, title: &str| {
        let marks = b.files.marks.values_mut().next().unwrap();
        marks.nodes.push((new_id(dice), json!({"parent":BAR,"title":title,"url":"https://example.org/","meta":{}})));
    };
    all[1].files.marks.values_mut().for_each(|m| m.refuses = Some("bad".into()));
    let has = |b: &Browser, title: &str| b.files.marks.values().any(|m| m.nodes.iter().any(|n| n.1["title"] == title));
    for title in ["bad", "good"] {
        add(&mut all[0], &mut dice, title);
        settle(&mut all, &net, &mut dice).unwrap();
        all[1].ask(net.0.borrow().now);
        assert_eq!(all[1].flight.as_ref().unwrap().1["actions"], json!([]), "{title}");
        all[1].apply(&mut dice);
    }
    assert!(has(&all[1], "good") && !has(&all[1], "bad"));
    // And it isn't deleted for the others.
    assert!(has(&all[0], "bad"));
    // Nor is what it has instead given to them, if it was something else before.
    all[1].files.books.values_mut().for_each(|b| b.refuses = Some("bad".into()));
    let id = new_id(&mut dice);
    for name in ["fine", "bad"] {
        let marks = all[0].files.marks.values_mut().find(|m| m.nodes.iter().any(|n| n.1["title"] == "good" || n.1["title"] == "fine")).unwrap();
        marks.nodes.iter_mut().find(|n| n.1["title"] == "good" || n.1["title"] == "fine").unwrap().1["title"] = json!(name);
        all[0].files.books.values_mut().next().unwrap().rows.insert(id.clone(), json!({"name":"Someone","organization":name}));
        settle(&mut all, &net, &mut dice).unwrap();
    }
    let at = |b: &Browser| b.files.books.values().find_map(|b| b.rows.get(&id)).unwrap()["organization"].clone();
    assert!(has(&all[1], "fine") && !has(&all[0], "fine"));
    assert_eq!((at(&all[0]), at(&all[1])), (json!("bad"), json!("fine")));
    // A later version of the browser can.
    all[1].files.marks.values_mut().for_each(|m| m.refuses = None);
    all[1].files.books.values_mut().for_each(|b| b.refuses = None);
    all[1].restart();
    settle(&mut all, &net, &mut dice).unwrap();
    assert!(has(&all[1], "bad") && all[0].files.view() == all[1].files.view());
}

#[test]
fn simulated_browsers_agree() {
    many(history);
}

pub(crate) fn many(history: fn(u64, bool) -> Result<(), String>) {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    if let Some(seed) = number("SEED") {
        return history(seed, true).unwrap();
    }
    let runs = number("RUNS").unwrap_or(300);
    let failed = std::sync::Mutex::new(BTreeMap::new());
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|all| {
        for t in 0..6 {
            let failed = &failed;
            all.spawn(move || {
                for seed in (t..runs).step_by(6) {
                    let why = match std::panic::catch_unwind(|| history(seed, false)) {
                        Ok(Ok(())) => continue,
                        Ok(Err(why)) => why,
                        Err(why) => why.downcast_ref::<String>().cloned().unwrap_or("panic".into()),
                    };
                    failed.lock().unwrap().insert(seed, why);
                }
            });
        }
    });
    drop(std::panic::take_hook());
    let failed = failed.into_inner().unwrap();
    failed.iter().take(12).for_each(|(seed, why)| println!("{seed}: {}", why.chars().take(420).collect::<String>()));
    assert_eq!(failed.len(), 0, "of {runs} histories");
}
