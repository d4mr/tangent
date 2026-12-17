//! Section 5.5: the same profile, space or bookmark has another random ID on each device. This finds the matches.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::crypto::Master;
use crate::record::{Contents, Key, id_text, is_built_in, stays_deleted};
use crate::tree::{Place, arrange};
use crate::wire::Bytes;

type Own = (Key, Value, i64);

/// What isn't in the account yet. Another device can be joining right now, and neither sees what the other is about to upload. So the ID comes from
/// what the thing is matched by, and both choose the same one.
struct Fresh<'a> {
    master: &'a Master,
    used: HashSet<Key>,
    /// What the device calls its own things until then.
    own: HashSet<Key>,
}

impl Fresh<'_> {
    fn id(&mut self, own: &Key, by: &[&str]) -> String {
        let (kind, profile) = (&*own.kind, &*own.profile);
        // No live match. A deletion still identifies what another device can restore with this ID.
        if !stays_deleted(kind) && self.used.contains(own) {
            return own.name.clone();
        }
        let mut next = (1..).map(|n: u32| {
            let name = [&[kind], by, &[&n.to_string()]].concat().join("\n");
            Key::new(kind, profile, &id_text(Key::new("joined", profile, &name).id(self.master)))
        });
        let free = |key: &Key| !self.used.contains(key) && (key == own || !self.own.contains(key));
        let key = next.find(free).expect("an ID that's free");
        self.used.insert(key.clone());
        key.name
    }
}

/// The kinds whose IDs are random. A password is the same one on every device already.
pub const KINDS: [&str; 7] = ["profile", "space", "item", "card", "iban", "search", "address"];

/// Two profiles can have the same title. A device that joins again has the account's `order` of each, so that says which is which.
const EXACT_FIRST: [&[&str]; 2] = [&["title", "order"], &["title"]];

/// The device's own records, under the account's IDs where both have the same thing. `account` has everything of these kinds, also what was deleted.
pub fn rename(mut own: Vec<Own>, account: &[Contents], master: &Master) -> Vec<Own> {
    let mut fresh = Fresh { master, used: account.iter().map(|c| c.key.clone()).collect(), own: own.iter().map(|o| o.0.clone()).collect() };
    // What already has the account's ID, for example because this device joined before, is never anything else.
    let ids: HashSet<&Key> = account.iter().filter(|c| !c.deleted).map(|c| &c.key).collect();
    let mut taken: HashSet<Key> = own.iter().map(|o| &o.0).filter(|k| ids.contains(k)).cloned().collect();
    let theirs = |kind: &'static str| account.iter().filter(move |c| c.key.kind == kind && !c.deleted);
    let same = |a: &Value, b: &Contents, fields: &[&str]| b.value.as_ref().is_some_and(|b| fields.iter().all(|f| a[f] == b[f]));
    // The device has everything where a person sees it, and a record can name a place that doesn't exist any more (8.1).
    let all = |kind: &str| account.iter().filter(|c| c.key.kind == kind).cloned().collect::<Vec<_>>();
    let tree = arrange(&all("profile"), &all("space"), &all("item"));

    let mut profiles: HashMap<String, String> = HashMap::new();
    let one = own.iter().filter(|o| o.0.kind == "profile").count() == 1;
    let only = one && theirs("profile").count() == 1;
    for fields in EXACT_FIRST {
        for (key, value, _) in own.iter().filter(|o| o.0.kind == "profile" && !ids.contains(&o.0)) {
            let found = || theirs("profile").find(|c| (only || same(value, c, fields)) && !taken.contains(&c.key));
            if !profiles.contains_key(&key.name) && let Some(c) = found() {
                taken.insert(c.key.clone());
                profiles.insert(key.name.clone(), c.key.name.clone());
            }
        }
    }
    for (key, value, _) in own.iter().filter(|o| o.0.kind == "profile" && !ids.contains(&o.0)) {
        let title = if one { "" } else { text(value, "title") };
        profiles.entry(key.name.clone()).or_insert_with(|| fresh.id(key, &[title]));
    }
    for (key, value, _) in &mut own {
        replace(&mut key.profile, &profiles);
        if matches!(key.kind.as_str(), "space" | "item") {
            replace_in(value, "profile", &profiles);
        }
    }

    taken.extend(own.iter().map(|o| &o.0).filter(|k| ids.contains(k)).cloned()); // now in the account's profiles

    let mut spaces: HashMap<String, String> = HashMap::new();
    for fields in EXACT_FIRST {
        for (key, value, _) in own.iter_mut().filter(|o| o.0.kind == "space") {
            let here = tree.spaces.get(text(value, "profile"));
            let mut there = theirs("space").filter(|c| here.is_some_and(|names| names.contains(&c.key.name)));
            let known = ids.contains(&*key);
            if spaces.contains_key(&key.name) {
                continue;
            }
            if let Some(c) = there.find(|c| if known { c.key == *key } else { same(value, c, fields) && !taken.contains(&c.key) }) {
                taken.insert(c.key.clone());
                spaces.insert(key.name.clone(), c.key.name.clone());
                value["profile"] = c.value.as_ref().expect("not deleted")["profile"].clone();
            }
        }
    }
    for (key, value, _) in own.iter().filter(|o| o.0.kind == "space" && !ids.contains(&o.0)) {
        spaces.entry(key.name.clone()).or_insert_with(|| fresh.id(key, &[text(value, "profile"), text(value, "title")]));
    }

    // Folders before what's in them, because an item only matches inside a matching folder.
    let mut items: HashMap<String, String> = HashMap::new();
    let names: HashSet<String> = own.iter().filter(|o| o.0.kind == "item").map(|o| o.0.name.clone()).collect();
    let mut open: Vec<usize> = (0..own.len()).filter(|i| own[*i].0.kind == "item").collect();
    let mut placed: HashSet<String> = HashSet::new();
    let place = |value: &Value| Place::read(value["parent"].as_str().unwrap_or(""), value["profile"].as_str().unwrap_or(""));
    let named: HashMap<&str, &Contents> = theirs("item").map(|c| (c.key.name.as_str(), c)).collect();
    let account_items: HashMap<Place, Vec<&Contents>> = tree.items.iter().map(|(at, names)| (at.clone(), names.iter().map(|n| named[n.as_str()]).collect())).collect();
    // Split Views have no name, so only their pages say which one it is.
    let pages = |mut all: Vec<(&Value, &str)>| -> Vec<Value> {
        all.sort_by_key(|(v, name)| (v["order"].as_str().unwrap_or("").to_string(), *name));
        all.into_iter().map(|(v, _)| v["url"].clone()).collect()
    };
    let mut panes: HashMap<String, Vec<Value>> = HashMap::new();
    for (key, _, _) in own.iter().filter(|o| o.0.kind == "item" && o.1["split"].is_string()) {
        let inside = Place::Folder(key.name.clone());
        panes.insert(key.name.clone(), pages(own.iter().filter(|o| o.0.kind == "item" && place(&o.1) == inside).map(|o| (&o.1, o.0.name.as_str())).collect()));
    }
    let with_order = |at: &Place, v: &Value| (at.clone(), json!(["type", "title", "url", "split", "order"].map(|f| &v[f])).to_string());
    // A known ID already has its match. Its order cannot reserve another one.
    let exact: HashSet<_> = own.iter().filter(|o| o.0.kind == "item" && !ids.contains(&o.0)).map(|o| with_order(&place(&o.1), &o.1)).collect();
    while !open.is_empty() {
        let before = open.len();
        open.retain(|i| {
            let (key, value, _) = &mut own[*i];
            let here = place(value);
            if matches!(&here, Place::Folder(f) if names.contains(f) && !placed.contains(f)) {
                return true;
            }
            let parent = match here.clone() {
                Place::Folder(f) => Place::Folder(items.get(&f).cloned().unwrap_or(f)),
                Place::Space(s) => Place::Space(spaces.get(&s).cloned().unwrap_or(s)),
                other => other,
            };
            value["parent"] = json!(parent.text());
            let there = || account_items.get(&parent).into_iter().flatten();
            let same_pages = |c: &Contents| {
                let inside = account_items.get(&Place::Folder(c.key.name.clone())).into_iter().flatten();
                let theirs = inside.filter_map(|c| Some((c.value.as_ref()?, c.key.name.as_str()))).collect();
                panes.get(&key.name).is_none_or(|mine| *mine == pages(theirs))
            };
            let others = |c: &Contents| c.value.as_ref().is_some_and(|v| v["order"] != value["order"] && exact.contains(&with_order(&here, v)));
            let is_same = |c: &Contents| same(value, c, &["type", "title", "url", "split"]) && same_pages(c) && !taken.contains(&c.key) && !others(c);
            let known = ids.contains(&*key);
            let found = there().find(|c| if known { c.key == *key } else { is_same(c) });
            placed.insert(key.name.clone());
            if let Some(c) = found {
                taken.insert(c.key.clone());
                items.insert(key.name.clone(), c.key.name.clone());
                let theirs = c.value.as_ref().expect("not deleted");
                (value["parent"], value["profile"]) = (theirs["parent"].clone(), theirs["profile"].clone());
            } else if !known {
                let place = parent.text();
                let profile = if place.contains(':') { "" } else { text(value, "profile") };
                let mut by = vec![profile, &place, text(value, "type"), text(value, "title"), text(value, "url"), text(value, "split")];
                by.extend(panes.get(&key.name).into_iter().flatten().filter_map(Value::as_str));
                items.insert(key.name.clone(), fresh.id(key, &by));
            }
            false
        });
        if open.len() == before {
            break; // folders inside each other, which section 8.1 shows anyway
        }
    }

    let mut others: HashMap<String, String> = HashMap::new();
    // There can be two cards with one number. Those that are the same altogether find each other first, or joining again would make copies of them.
    for altogether in [true, false] {
        for (key, value, _) in own.iter().filter(|o| !ids.contains(&o.0) && !(o.0.kind == "search" && is_built_in(&o.0.name))) {
            let fields: &[&str] = match key.kind.as_str() {
                "card" => &["number"],
                "iban" => &["iban"],
                "search" => &["keyword", "url"],
                "address" => &[],
                _ => continue,
            };
            if others.contains_key(&key.name) {
                continue;
            }
            let is_same = |c: &Contents| if altogether { c.value.as_ref().is_some_and(|v| shown(&key.kind, v) == shown(&key.kind, value)) } else { same(value, c, fields) };
            let free = |c: &Contents| c.key.kind == key.kind && c.key.profile == key.profile && !c.deleted && !taken.contains(&c.key);
            if let Some(c) = account.iter().find(|c| (altogether || !fields.is_empty()) && free(c) && is_same(c)) {
                taken.insert(c.key.clone());
                others.insert(key.name.clone(), c.key.name.clone());
            } else if !altogether && !fields.is_empty() {
                let by: Vec<&str> = fields.iter().map(|f| text(value, f)).collect();
                others.insert(key.name.clone(), fresh.id(key, &by));
            } // Of two equal addresses one goes later (8).
        }
    }

    for (key, value, _) in &mut own {
        match key.kind.as_str() {
            "profile" => replace(&mut key.name, &profiles),
            "space" => replace(&mut key.name, &spaces),
            "item" => replace(&mut key.name, &items),
            "card" => {
                replace(&mut key.name, &others);
                replace_in(value, "address", &others);
            }
            "iban" | "search" | "address" => replace(&mut key.name, &others),
            "setting" if key.name == "default-search" => {
                if let Some(new) = value.as_str().and_then(|v| others.get(v)) {
                    *value = json!(new);
                }
            }
            _ => {}
        }
    }
    own
}

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value[field].as_str().unwrap_or("")
}

fn replace(text: &mut String, with: &HashMap<String, String>) {
    if let Some(new) = with.get(text.as_str()) {
        text.clone_from(new);
    }
}

fn replace_in(value: &mut Value, field: &str, with: &HashMap<String, String>) {
    if let Some(new) = value[field].as_str().and_then(|v| with.get(v)) {
        value[field] = json!(new);
    }
}

/// What a person would recognise as another value. Two devices never agree on when something was added, how often it was used or where it is in
/// a list. What a password's name says already may be missing in its value, and so may anything that's empty. The value of a setting has no
/// fields of ours.
pub fn shown(kind: &str, value: &Value) -> Value {
    let mut value = value.clone();
    if let Value::Object(fields) = &mut value && !matches!(kind, "setting" | "site-setting" | "extension-data") {
        let ignored = |name: &str| match name {
            "added" | "favicon" | "order" => true,
            "realm" | "url" | "user" | "user_field" | "password_field" => kind == "password",
            "address" => kind == "card",
            _ => name.starts_with("x-"),
        };
        fields.retain(|name, v| !ignored(name) && !matches!(v, Value::Null | Value::Bool(false)) && v != "");
    }
    value
}

/// A different password or card is kept next to the account's. The name is the same whenever this is joined again, also by another device, so
/// there's only ever one copy of it (5.5).
pub fn copy(mut mine: Contents, master: &Master) -> Contents {
    let password = mine.key.kind == "password";
    let fields: &[&str] = if password { &["password", "note"] } else { &["number", "holder", "month", "year", "nickname"] };
    let value = mine.value.clone().unwrap_or_default();
    let texts = fields.iter().map(|f| match &value[f] {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    });
    let name: Vec<String> = password.then(|| mine.key.name.clone()).into_iter().chain(texts).collect();
    let id = Key::new("copy", &mine.key.profile, &name.join("\n")).id(master);
    if !password {
        mine.key.name = id_text(id);
        return mine;
    }
    let mut parts: Vec<String> = mine.key.name.split('\n').map(String::from).collect();
    parts.resize(parts.len().max(3), String::new());
    parts[2] = format!("{} (copy {})", parts[2], Bytes([id.0[0], id.0[1]]).hex());
    if let Some(Value::Object(value)) = &mut mine.value {
        value.insert("user".into(), json!(parts[2]));
    }
    mine.key.name = parts.join("\n");
    mine
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(profile: &str, name: &str, kind: &str, title: &str, parent: &str) -> Own {
        let url = if kind == "link" { format!("https://{title}.example/") } else { String::new() };
    (Key::new("item", "", name), json!({"type": kind, "title": title, "url": url, "parent": parent, "profile": profile}), 0)
    }

    /// A device's whole setup. `id` makes its IDs different from those of other devices.
    fn setup(id: &str, title: &str, extra: &[&str]) -> Vec<Own> {
        let n = |s: &str| format!("{s}-{id}");
        let p = n("profile");
        let mut all = vec![
            // A folder's contents come first on purpose.
            item(&p, &n("inner"), "link", "inner", &format!("item:{}", n("folder"))),
            (Key::new("profile", "", &p), json!({"title": title}), 0),
            (Key::new("space", "", &n("space")), json!({"title": "Work", "profile": p}), 0),
            item(&p, &n("folder"), "folder", "Folder", &format!("space:{}", n("space"))),
            item(&p, &n("twin1"), "link", "twin", "favorites"),
            item(&p, &n("twin2"), "link", "twin", "favorites"),
            (Key::new("card", &p, &n("card")), json!({"number": "4242", "address": n("address")}), 0),
            (Key::new("address", &p, &n("address")), json!({"name": "Ada"}), 0),
            (Key::new("search", &p, &n("search")), json!({"keyword": "w", "url": "https://w.example/%s"}), 0),
            (Key::new("setting", &p, "default-search"), json!(n("search")), 0),
        ];
        all.extend(extra.iter().map(|e| item(&p, &n(e), "link", e, &format!("item:{}", n("folder")))));
        all
    }

    fn key() -> Master {
        Master::from_bytes(1, [1; 32])
    }

    fn sorted(mut own: Vec<Own>) -> Vec<Own> {
        own.sort_by(|a, b| a.0.cmp(&b.0));
        own
    }

    fn contents(own: &[Own]) -> Vec<Contents> {
        own.iter().map(|(k, v, _)| Contents::new(k.clone(), 1, v.clone())).collect()
    }

    #[test]
    fn a_second_device_with_the_same_setup_adds_nothing() {
        let first = setup("a", "Personal", &[]);
        let second = rename(setup("b", "Home", &[]), &contents(&first), &key());
        let (first, mut second) = (sorted(first), sorted(second));
        let profile = second.iter_mut().find(|o| o.0.kind == "profile").unwrap();
        profile.1 = json!({"title": "Personal"}); // only its name was different
        assert_eq!(first, second);
    }

    /// Neither sees what the other is about to upload.
    #[test]
    fn two_devices_that_join_an_empty_account_at_once_choose_the_same_ids() {
        let setup = |id: &str, title: &str| {
            let mut all = setup(id, title, &["x"]);
            all.retain(|o| o.0.kind != "address");
            all.iter_mut().filter(|o| o.0.kind == "card").for_each(|o| o.1 = json!({"number": "4242"}));
            all
        };
        let joined = |id: &str, title: &str| sorted(rename(setup(id, title), &[], &key()));
        assert_eq!(joined("a", "Personal"), joined("b", "Personal"));
        let names = |own: Vec<Own>| own.into_iter().map(|o| o.0).collect::<Vec<_>>();
        assert_eq!(names(joined("a", "Personal")), names(joined("b", "Home")), "each has only one profile");
        assert!(joined("a", "Personal").iter().all(|o| !o.0.name.ends_with("-a") && !o.0.profile.ends_with("-a")));
        let two = |id: &str| {
            sorted(rename([setup(id, "Personal"), setup(&format!("{id}2"), "Work")].concat(), &[], &key()))
        };
        assert_eq!(two("a"), two("b"));
        assert_eq!(two("a").iter().map(|o| &o.0).collect::<HashSet<_>>().len(), two("a").len(), "each has an ID of its own");
    }

    #[test]
    fn what_only_one_device_has_is_added_in_the_right_place() {
        let first = setup("a", "Personal", &["x"]);
        let second = rename(setup("b", "Personal", &["x", "y"]), &contents(&first), &key());
        let known: HashSet<&Key> = first.iter().map(|o| &o.0).collect();
        let new: Vec<&Own> = second.iter().filter(|o| !known.contains(&o.0)).collect();
        assert_eq!(new.len(), 1);
        assert_eq!([&new[0].1["profile"], &new[0].1["title"], &new[0].1["parent"]], ["profile-a", "y", "item:folder-a"]);
    }

    /// Two of them in one place have the same empty name. Together they'd have more than four pages.
    #[test]
    fn split_views_are_the_same_only_with_the_same_pages() {
        let split = |id: &str, pages: &[&str]| {
            let n = |s: &str| format!("{s}-{id}");
            let mut all = vec![(Key::new("profile", "", "p"), json!({"title": "Personal"}), 0), item("p", &n("split"), "folder", "", "favorites")];
            all[1].1["split"] = json!("stacked");
            all.extend(pages.iter().enumerate().map(|(i, page)| {
                let mut pane = item("p", &n(page), "link", page, &format!("item:{}", n("split")));
                pane.1["order"] = json!(i.to_string());
                pane
            }));
            all
        };
        let first = split("a", &["x", "y"]);
        assert_eq!(rename(split("b", &["x", "y"]), &contents(&first), &key()), first);
        for other in [&["y", "x"][..], &["x"], &["x", "y", "z"], &["v", "w"]] {
            let second = rename(split("b", other), &contents(&first), &key());
            assert!(second[1..].iter().all(|o| first.iter().all(|f| f.0 != o.0)), "{other:?}");
        }
    }

    #[test]
    fn joining_again_changes_no_ids() {
        // This device already took over the first twin. It also has one of its own, and that one comes first.
        let account = contents(&setup("a", "Personal", &[]));
        let mut again = setup("a", "Personal", &[]);
        again.retain(|o| o.0.name != "twin2-a");
        again.insert(0, item("profile-a", "mine", "link", "twin", "favorites"));
        again.push((Key::new("search", "profile-a", "mine"), json!({"keyword": "w", "url": "https://w.example/%s"}), 0));
        let names = |own: &[Own]| own.iter().map(|o| o.0.name.clone()).collect::<Vec<_>>();
        let joined = rename(again.clone(), &account, &key());
        let mut wanted = names(&again);
        wanted[0] = "twin2-a".into(); // the one that's still free
        *wanted.last_mut().unwrap() = names(&joined).pop().unwrap(); // only this device has it
        assert_eq!(names(&joined), wanted);
        assert_ne!(names(&joined).last(), names(&again).last());

        // Nor when the account has lost everything since, in whatever order the twins come now.
        let mut alone = rename(joined, &[], &key());
        assert_eq!(rename(alone.clone(), &[], &key()), alone);
        alone.reverse();
        assert_eq!(rename(alone.clone(), &[], &key()), alone);
    }

    #[test]
    fn other_profiles_stay_apart() {
        let mut first = setup("a", "Personal", &[]);
        first.extend(setup("c", "Work", &[]));
        let second = rename(setup("b", "Client", &[]), &contents(&first), &key());
        assert!(second.iter().all(|o| first.iter().all(|f| f.0 != o.0)));
    }

    /// A space was deleted while another device put a folder in it. People see that folder in the other bookmarks, and so it joins from there.
    #[test]
    fn what_is_shown_in_another_place_is_still_the_same() {
        let folder = |name: &str, parent: &str| item("p", name, "folder", "f", parent);
        let page = |name: &str, folder: &str| item("p", name, "link", "x", &format!("item:{folder}"));
        let profile = || (Key::new("profile", "", "p"), json!({"title": "Personal"}), 0);
        let space = |name: &str, profile: &str| (Key::new("space", "", name), json!({"title": "S", "profile": profile}), 0);
        let mut account = contents(&[profile(), space("s", "gone"), folder("f", "space:gone"), page("x", "f")]);
        account.push(Contents::deletion(Key::new("space", "", "gone"), 1, None));
        let wanted = vec![profile(), space("s", "gone"), folder("f", "space:gone"), page("x", "f")];
        let again = vec![profile(), space("s", "p"), folder("f", "bookmarks"), page("x", "f")];
        let other = vec![profile(), space("mine", "p"), folder("f2", "bookmarks"), page("x2", "f2")];
        assert_eq!(rename(other, &account, &key()), wanted);
        assert_eq!(rename(again, &account, &key()), wanted, "nothing is different, so nothing is lost");
        let moved = rename(vec![profile(), folder("f", "bar")], &account, &key());
        assert_eq!(moved[1], folder("f", "bar"), "this one is in another place");
    }

    #[test]
    fn folders_in_a_circle_do_not_hang() {
        let circle = vec![item("p", "1", "folder", "a", "item:2"), item("p", "2", "folder", "b", "item:1")];
        assert_eq!(rename(circle.clone(), &[], &key()), circle);
    }

    #[test]
    fn a_copied_password_keeps_its_place() {
        let key = Key::of("password", "p", &["https://a.example/", "https://a.example/login", "ada", "user", "pass"]);
        let master = Master::from_bytes(1, [1; 32]);
        let copied = copy(Contents::new(key.clone(), 1, json!({"user": "ada", "password": "x", "added": 1})), &master);
        assert!(copied.key.part(2).starts_with("ada (copy ") && copied.key.part(4) == "pass");
        assert_eq!(copied.key, copy(Contents::new(key.clone(), 2, json!({"user": "ada", "password": "x", "x-a": 1})), &master).key);
        assert_ne!(copied.key, copy(Contents::new(key, 1, json!({"user": "ada", "password": "y"})), &master).key);
        assert_eq!(copied.value.unwrap()["user"], copied.key.part(2));
    }

    /// Such as a card that was saved twice. Each finds the one that says the same, whatever the order is.
    #[test]
    fn two_with_the_same_number_find_their_own() {
        let card = |name: &str, nickname: &str| (Key::new("card", "p", name), json!({"number": "4242", "nickname": nickname}), 0);
        let account: Vec<Contents> = [card("1", "a"), card("2", "b"), card("3", "c")].into_iter().map(|(k, v, t)| Contents::new(k, t, v)).collect();
        let names = |own: Vec<Own>| -> Vec<String> { rename(own, &account, &Master::from_bytes(1, [7; 32])).into_iter().map(|o| o.0.name).collect() };
        assert_eq!(names(vec![card("x", "c"), card("y", "b"), card("z", "a")]), ["3", "2", "1"]);
        assert_eq!(names(vec![card("x", "new"), card("y", "b"), card("z", "a")]), ["3", "2", "1"], "the one that was changed gets what's left");
    }

    #[test]
    fn only_what_a_person_would_recognise_counts() {
        for (kind, a, b, same) in [
            ("password", json!({"password": "x", "added": 1, "x-a": 1}), json!({"password": "x", "user": "ada", "note": "", "never": false, "added": 2}), true),
            ("password", json!({"password": "x"}), json!({"password": "x", "note": "y"}), false),
            ("password", json!({"password": "x"}), json!({"password": "y"}), false),
            ("address", json!({"name": "Ada", "email": null}), json!({"name": "Ada", "x-a": 1}), true),
            ("search", json!({"url": "https://a.example/"}), json!({"url": "https://b.example/"}), false),
            ("card", json!({"number": "4242", "address": "a"}), json!({"number": "4242"}), true),
            ("card", json!({"number": "4242", "year": 2030}), json!({"number": "4242"}), false),
            ("extension", json!({"enabled": false}), json!({"enabled": true}), false),
            ("setting", json!({"order": 1}), json!({"order": 2}), false),
            ("extension-data", json!({"data": {"added": 1}}), json!({"data": {"added": 2}}), false),
        ] {
            assert_eq!(shown(kind, &a) == shown(kind, &b), same, "{kind} {a} {b}");
        }
    }
}
