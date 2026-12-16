//! Section 5.5: the same profile, space or bookmark has another random ID on each device. This finds the matches.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::crypto::random;
use crate::record::{Contents, Key, new_id};
use crate::tree::Place;
use crate::wire::Bytes;

type Own = (Key, Value, i64);

/// The device's own records, under the account's IDs where both have the same thing. `account` also has deleted profiles and spaces.
pub fn rename(mut own: Vec<Own>, account: &[Contents]) -> Vec<Own> {
    // What already has the account's ID, for example because this device joined before, is never anything else.
    let ids: HashSet<&Key> = account.iter().filter(|c| !c.deleted).map(|c| &c.key).collect();
    // The ID of a deleted profile or space is never used again.
    let deleted: HashSet<&Key> = account.iter().filter(|c| c.deleted).map(|c| &c.key).collect();
    let mut taken: HashSet<Key> = own.iter().map(|o| &o.0).filter(|k| ids.contains(k)).cloned().collect();
    let theirs = |kind: &'static str| account.iter().filter(move |c| c.key.kind == kind && !c.deleted);
    let same = |a: &Value, b: &Contents, fields: &[&str]| b.value.as_ref().is_some_and(|b| fields.iter().all(|f| a[f] == b[f]));

    let mut profiles: HashMap<String, String> = HashMap::new();
    let only = own.iter().filter(|o| o.0.kind == "profile").count() == 1 && theirs("profile").count() == 1;
    for (key, value, _) in own.iter().filter(|o| o.0.kind == "profile" && !ids.contains(&o.0)) {
        let found = theirs("profile").find(|c| (only || same(value, c, &["title"])) && !taken.contains(&c.key));
        if let Some(c) = found {
            taken.insert(c.key.clone());
            profiles.insert(key.name.clone(), c.key.name.clone());
        } else if deleted.contains(key) {
            profiles.insert(key.name.clone(), new_id());
        }
    }
    for (key, value, _) in &mut own {
        replace(&mut key.profile, &profiles);
        if matches!(key.kind.as_str(), "space" | "item") {
            replace_in(value, "profile", &profiles);
        }
    }

    taken.extend(own.iter().map(|o| &o.0).filter(|k| ids.contains(k)).cloned()); // now in the account's profiles

    let mut spaces: HashMap<String, String> = HashMap::new();
    for (key, value, _) in own.iter().filter(|o| o.0.kind == "space" && !ids.contains(&o.0)) {
        if let Some(c) = theirs("space").find(|c| same(value, c, &["title", "profile"]) && !taken.contains(&c.key)) {
            taken.insert(c.key.clone());
            spaces.insert(key.name.clone(), c.key.name.clone());
        } else if deleted.contains(key) {
            spaces.insert(key.name.clone(), new_id());
        }
    }

    // Folders before what's in them, because an item only matches inside a matching folder.
    let mut items: HashMap<String, String> = HashMap::new();
    let names: HashSet<String> = own.iter().filter(|o| o.0.kind == "item").map(|o| o.0.name.clone()).collect();
    let mut open: Vec<usize> = (0..own.len()).filter(|i| own[*i].0.kind == "item").collect();
    let mut placed: HashSet<String> = HashSet::new();
    let place = |value: &Value| Place::read(value["parent"].as_str().unwrap_or(""), value["profile"].as_str().unwrap_or(""));
    let mut account_items: HashMap<Place, Vec<&Contents>> = HashMap::new();
    for c in theirs("item") {
        account_items.entry(place(c.value.as_ref().expect("not deleted"))).or_default().push(c);
    }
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
    while !open.is_empty() {
        let before = open.len();
        open.retain(|i| {
            let (key, value, _) = &mut own[*i];
            let parent = place(value);
            if matches!(&parent, Place::Folder(f) if names.contains(f) && !placed.contains(f)) {
                return true;
            }
            let parent = match parent {
                Place::Folder(f) => Place::Folder(items.get(&f).cloned().unwrap_or(f)),
                Place::Space(s) => Place::Space(spaces.get(&s).cloned().unwrap_or(s)),
                other => other,
            };
            value["parent"] = json!(parent.text());
            let there = account_items.get(&parent).filter(|_| !ids.contains(&*key));
            let same_pages = |c: &Contents| {
                let inside = account_items.get(&Place::Folder(c.key.name.clone())).into_iter().flatten();
                let theirs = inside.filter_map(|c| Some((c.value.as_ref()?, c.key.name.as_str()))).collect();
                panes.get(&key.name).is_none_or(|mine| *mine == pages(theirs))
            };
            let is_same = |c: &Contents| same(value, c, &["type", "title", "url", "split"]) && same_pages(c);
            let found = there.into_iter().flatten().find(|c| is_same(c) && !taken.contains(&c.key));
            placed.insert(key.name.clone());
            if let Some(c) = found {
                taken.insert(c.key.clone());
                items.insert(key.name.clone(), c.key.name.clone());
            }
            false
        });
        if open.len() == before {
            break; // folders inside each other, which section 8.1 shows anyway
        }
    }

    let mut others: HashMap<String, String> = HashMap::new();
    for (key, value, _) in own.iter().filter(|o| !ids.contains(&o.0)) {
        let fields: &[&str] = match key.kind.as_str() {
            "card" => &["number"],
            "iban" => &["iban"],
            "search" => &["keyword", "url"],
            "address" => &[],
            _ => continue,
        };
        let matches = |c: &&Contents| {
            let equal = if fields.is_empty() { c.value.as_ref() == Some(value) } else { same(value, c, fields) };
            c.key.kind == key.kind && c.key.profile == key.profile && !c.deleted && equal && !taken.contains(&c.key)
        };
        if let Some(c) = account.iter().find(matches) {
            taken.insert(c.key.clone());
            others.insert(key.name.clone(), c.key.name.clone());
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

/// A different password or card is kept next to the account's.
pub fn copy(mut mine: Contents) -> Contents {
    if mine.key.kind != "password" {
        mine.key.name = new_id();
        return mine;
    }
    let mut parts: Vec<String> = mine.key.name.split('\n').map(String::from).collect();
    parts.resize(parts.len().max(3), String::new());
    parts[2] = format!("{} (copy {})", parts[2], Bytes(random::<2>()).hex());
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

    fn contents(own: &[Own]) -> Vec<Contents> {
        own.iter().map(|(k, v, _)| Contents::new(k.clone(), 1, v.clone())).collect()
    }

    #[test]
    fn a_second_device_with_the_same_setup_adds_nothing() {
        let first = setup("a", "Personal", &[]);
        let second = rename(setup("b", "Home", &[]), &contents(&first));
        let sorted = |mut v: Vec<Own>| {
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
        let (first, mut second) = (sorted(first), sorted(second));
        let profile = second.iter_mut().find(|o| o.0.kind == "profile").unwrap();
        profile.1 = json!({"title": "Personal"}); // only its name was different
        assert_eq!(first, second);
    }

    #[test]
    fn what_only_one_device_has_is_added_in_the_right_place() {
        let first = setup("a", "Personal", &["x"]);
        let second = rename(setup("b", "Personal", &["x", "y"]), &contents(&first));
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
            let mut all = vec![item("p", &n("split"), "folder", "", "favorites")];
            all[0].1["split"] = json!("stacked");
            all.extend(pages.iter().enumerate().map(|(i, page)| {
                let mut pane = item("p", &n(page), "link", page, &format!("item:{}", n("split")));
                pane.1["order"] = json!(i.to_string());
                pane
            }));
            all
        };
        let first = split("a", &["x", "y"]);
        assert_eq!(rename(split("b", &["x", "y"]), &contents(&first)), first);
        for other in [&["y", "x"][..], &["x"], &["x", "y", "z"], &["v", "w"]] {
            let second = split("b", other);
            assert_eq!(rename(second.clone(), &contents(&first)), second, "{other:?}");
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
        let names: Vec<String> = rename(again.clone(), &account).into_iter().map(|o| o.0.name).collect();
        let mut wanted: Vec<String> = again.into_iter().map(|o| o.0.name).collect();
        wanted[0] = "twin2-a".into(); // the one that's still free
        assert_eq!(names, wanted);
    }

    #[test]
    fn other_profiles_stay_apart() {
        let mut first = setup("a", "Personal", &[]);
        first.extend(setup("c", "Work", &[]));
        let second = rename(setup("b", "Client", &[]), &contents(&first));
        assert!(second.iter().all(|o| o.0.name.ends_with("-b") || o.0.kind == "setting"));
    }

    #[test]
    fn folders_in_a_circle_do_not_hang() {
        let circle = vec![item("p", "1", "folder", "a", "item:2"), item("p", "2", "folder", "b", "item:1")];
        assert_eq!(rename(circle.clone(), &[]), circle);
    }

    #[test]
    fn a_copied_password_keeps_its_place() {
        let key = Key::of("password", "p", &["https://a.example/", "https://a.example/login", "ada", "user", "pass"]);
        let copied = copy(Contents::new(key, 1, json!({"user": "ada", "password": "x"})));
        assert!(copied.key.part(2).starts_with("ada (copy ") && copied.key.part(4) == "pass");
        assert_eq!(copied.value.unwrap()["user"], copied.key.part(2));
    }
}
