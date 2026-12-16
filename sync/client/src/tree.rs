//! Section 8.1: order and folders.

use std::collections::{HashMap, HashSet};

use crate::record::Contents;

/// Where an item is shown. Favorites, the bookmarks bar and the other bookmarks belong to a profile.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Place {
    Space(String),
    Folder(String),
    Favorites(String),
    Bar(String),
    Bookmarks(String),
}

impl Place {
    pub fn read(parent: &str, profile: &str) -> Place {
        match parent.split_once(':') {
            Some(("space", id)) => Place::Space(id.into()),
            Some(("item", name)) => Place::Folder(name.into()),
            _ if parent == "favorites" => Place::Favorites(profile.into()),
            _ if parent == "bar" => Place::Bar(profile.into()),
            _ => Place::Bookmarks(profile.into()),
        }
    }

    /// The `parent` of an item in this place.
    pub fn text(&self) -> String {
        match self {
            Place::Space(id) => format!("space:{id}"),
            Place::Folder(name) => format!("item:{name}"),
            Place::Favorites(_) => "favorites".into(),
            Place::Bar(_) => "bar".into(),
            Place::Bookmarks(_) => "bookmarks".into(),
        }
    }
}

/// Everything in order, by name.
#[derive(Debug, Default, PartialEq)]
pub struct Shown {
    pub profiles: Vec<String>,
    /// The spaces of each profile.
    pub spaces: HashMap<String, Vec<String>>,
    pub items: HashMap<Place, Vec<String>>,
}

fn field<'a>(c: &'a Contents, name: &str) -> &'a str {
    c.value.as_ref().and_then(|v| v[name].as_str()).unwrap_or("")
}

/// What to show where. Takes all profiles, spaces and items with their deletions. Every device gets the same result
/// from the same records, and everything that isn't deleted is shown exactly once.
pub fn arrange(profiles: &[Contents], spaces: &[Contents], items: &[Contents]) -> Shown {
    let mut shown = Shown::default();
    let live = |all: &[Contents]| -> HashMap<String, Contents> { all.iter().filter(|c| !c.deleted).map(|c| (c.key.name.clone(), c.clone())).collect() };
    let sort = |names: &mut Vec<String>, all: &HashMap<String, Contents>| names.sort_by_cached_key(|n| (field(&all[n], "order").to_string(), n.clone()));

    let profiles = live(profiles);
    shown.profiles = profiles.keys().cloned().collect();
    sort(&mut shown.profiles, &profiles);
    // What belongs to a profile that doesn't exist belongs to the first one.
    let home = |c: &Contents| -> String {
        let own = field(c, "profile");
        if profiles.contains_key(own) { own.into() } else { shown.profiles.first().cloned().unwrap_or_default() }
    };

    let spaces = live(spaces);
    for (name, space) in &spaces {
        shown.spaces.entry(home(space)).or_default().push(name.clone());
    }
    for names in shown.spaces.values_mut() {
        sort(names, &spaces);
    }

    let deleted: HashMap<&str, &Contents> = items.iter().filter(|c| c.deleted).map(|c| (c.key.name.as_str(), c)).collect();
    let items = live(items);
    let mut place: HashMap<&str, Place> = HashMap::new();
    for (name, item) in &items {
        let (mut at, mut passed) = (Place::read(field(item, "parent"), &home(item)), HashSet::new());
        // A deleted folder sends its contents to where it was itself.
        while let Place::Folder(folder) = &at
            && let Some(folder) = deleted.get(folder.as_str()).filter(|f| passed.insert(f.key.name.clone()))
        {
            at = Place::read(folder.parent.as_deref().unwrap_or(""), &home(item));
        }
        let exists = match &at {
            Place::Folder(folder) => items.get(folder).is_some_and(|f| field(f, "type") == "folder"),
            Place::Space(id) => spaces.contains_key(id),
            _ => true,
        };
        place.insert(name, if exists { at } else { Place::Bookmarks(home(item)) });
    }
    // Two devices can move two folders into each other. Which one goes to the top must not change with every later edit, so it's not up to the time.
    let mut names: Vec<&str> = place.keys().copied().collect();
    names.sort_unstable();
    for start in names {
        let (mut path, mut at) = (vec![start], &place[start]);
        while let Place::Folder(name) = at {
            if let Some(from) = path.iter().position(|p| p == name) {
                let top = path[from..].iter().copied().max().expect("a circle has folders");
                place.insert(top, Place::Bookmarks(home(&items[top])));
                break;
            }
            let (name, next) = place.get_key_value(name.as_str()).expect("folders that don't exist were replaced above");
            path.push(name);
            at = next;
        }
    }
    for (name, at) in place {
        shown.items.entry(at).or_default().push(name.into());
    }
    for names in shown.items.values_mut() {
        sort(names, &items);
    }
    shown
}

/// An `order` between two others. `None` is the beginning or the end.
pub fn between(before: Option<&str>, after: Option<&str>) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let digits = |text: &str| -> Vec<u8> { text.bytes().map(|c| DIGITS.iter().position(|d| *d >= c).unwrap_or(15) as u8).collect() };
    let (low, high) = (digits(before.unwrap_or("")), after.map(digits));
    let mut out = Vec::new();
    let mut below = high.is_some(); // whether `out` still equals the start of `high`
    for i in 0.. {
        let a = low.get(i).copied().unwrap_or(0);
        let b = if below { high.as_ref().and_then(|h| h.get(i)).copied().unwrap_or(0) } else { 16 };
        if b > a + 1 {
            out.push(a + (b - a) / 2);
            break;
        }
        out.push(a);
        below = below && a == b;
    }
    out.into_iter().map(|d| char::from(DIGITS[usize::from(d)])).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::random;
    use crate::record::Key;
    use serde_json::json;

    fn dice(n: usize) -> usize {
        u32::from_le_bytes(random()) as usize % n
    }

    #[test]
    fn any_tree_is_shown_the_same_way_and_completely() {
        let parents = ["space:0", "space:1", "space:9", "favorites", "bar", "bookmarks", "item:0", "item:1", "item:2", "item:3", "item:4", "item:9", ""];
        for _ in 0..20_000 {
            let some = |kind: &str, n: usize| -> Vec<Contents> {
                (0..n)
                    .map(|i| {
                        let (key, time) = (Key::new(kind, "", &i.to_string()), dice(5) as i64);
                        let parent = parents[dice(parents.len())];
                        let value = json!({"type": (["folder", "folder", "link"][dice(3)]), "parent": parent, "profile": (dice(4).to_string()), "order": (["a", "b"][dice(2)])});
                        if dice(4) == 0 { Contents::deletion(key, time, Some(parent.into())) } else { Contents::new(key, time, value) }
                    })
                    .collect()
            };
            let (mut profiles, mut spaces, mut items) = (some("profile", 1 + dice(3)), some("space", dice(3)), some("item", 1 + dice(6)));
            let shown = arrange(&profiles, &spaces, &items);
            [&mut profiles, &mut spaces, &mut items].into_iter().for_each(|v| v.reverse());
            assert_eq!(shown, arrange(&profiles, &spaces, &items));

            let names = |all: &[Contents]| -> Vec<String> {
                let mut names: Vec<String> = all.iter().filter(|c| !c.deleted).map(|c| c.key.name.clone()).collect();
                names.sort();
                names
            };
            let sorted = |mut v: Vec<String>| {
                v.sort();
                v
            };
            // Start at the profiles and follow everything that's inside.
            let mut roots = if shown.profiles.is_empty() { vec![String::new()] } else { shown.profiles.clone() };
            assert_eq!(sorted(shown.profiles.clone()), names(&profiles));
            let (mut seen_spaces, mut seen, mut todo) = (Vec::new(), Vec::new(), Vec::new());
            for p in roots.drain(..) {
                for space in shown.spaces.get(&p).into_iter().flatten() {
                    seen_spaces.push(space.clone());
                    todo.push(Place::Space(space.clone()));
                }
                todo.extend([Place::Favorites(p.clone()), Place::Bar(p.clone()), Place::Bookmarks(p)]);
            }
            while let Some(at) = todo.pop() {
                for name in shown.items.get(&at).into_iter().flatten() {
                    seen.push(name.clone());
                    todo.push(Place::Folder(name.clone()));
                }
            }
            assert_eq!((sorted(seen_spaces), sorted(seen)), (names(&spaces), names(&items)));
        }
    }

    /// One computer moves a space to another profile while a second one adds to it and renames what's in it.
    #[test]
    fn moving_a_space_takes_everything_along() {
        let c = |kind: &str, name: &str, value| Contents::new(Key::new(kind, "", name), 1, value);
        let profiles = [c("profile", "p", json!({"order": "a"})), c("profile", "q", json!({"order": "b"}))];
        let items = [c("item", "old", json!({"type": "link", "parent": "space:s", "profile": "p"})), c("item", "new", json!({"type": "link", "parent": "space:s", "profile": "p"}))];
        let shown = arrange(&profiles, &[c("space", "s", json!({"profile": "q"}))], &items);
        assert_eq!(shown.spaces, HashMap::from([("q".to_string(), vec!["s".to_string()])]));
        assert_eq!(shown.items, HashMap::from([(Place::Space("s".into()), vec!["new".to_string(), "old".to_string()])]));
    }

    #[test]
    fn there_is_always_room_between_two_items() {
        let mut order = vec![between(None, None)];
        for _ in 0..3000 {
            let i = match dice(3) {
                0 => 0,
                1 => order.len(),
                _ => dice(order.len() + 1),
            };
            let before = i.checked_sub(1).map(|i| order[i].as_str());
            let new = between(before, order.get(i).map(String::as_str));
            assert!(before.is_none_or(|b| b < new.as_str()), "{before:?} {new}");
            assert!(order.get(i).is_none_or(|a| new.as_str() < a.as_str()), "{new} {:?}", order.get(i));
            assert!(!new.ends_with('0') && new.bytes().all(|b| b"0123456789abcdef".contains(&b)), "{new}");
            order.insert(i, new);
        }
    }
}
