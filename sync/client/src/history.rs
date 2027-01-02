//! Going back to an earlier moment (5.7).
//!
//! Read the [`History`], let the person pick a moment, show them what [`Engine::compare`] finds, and pass what they choose through
//! [`together`] to [`Engine::put_back`]. It's saved as new edits, so going back can itself be undone.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::account::Session;
use crate::engine::{Engine, page};
use crate::record::{Contents, FORMAT, Key, lasts};
use crate::wire::{Bytes, Error, Transport};

const MONTH: i64 = 30 * 86_400_000;

/// Every version the account still has of what doesn't end by itself.
#[derive(Default)]
pub struct History {
    since: i64,
    versions: Vec<(i64, Contents)>,
}

/// A download of the [`History`] that can end after any part of about 1 MiB: whoever drops this asks for nothing more.
#[derive(Default)]
pub struct Reading {
    store: Option<Bytes<16>>,
    after: u64,
    history: History,
}

pub enum Part {
    More(Reading),
    All(History),
}

/// When something changed, so that the person can find the moment before it went wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct Moment {
    pub at: i64,
    pub changed: usize,
    pub deleted: usize,
}

/// `None` means that it didn't exist.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub key: Key,
    pub then: Option<Value>,
    pub now: Option<Value>,
}

impl History {
    /// Downloads it, which can take a while. It doesn't need the engine, so the device can go on syncing.
    pub fn read(net: &dyn Transport, session: &Session) -> Result<History, Error> {
        let mut reading = Reading::default();
        loop {
            match reading.next(net, session)? {
                Part::More(rest) => reading = rest,
                Part::All(history) => return Ok(history),
            }
        }
    }

    /// The earliest moment there is, by the server's clock like all times here.
    pub fn since(&self) -> i64 {
        self.since
    }

    /// The latest first.
    pub fn moments(&self) -> Vec<Moment> {
        let mut moments: BTreeMap<i64, Moment> = BTreeMap::new();
        for (at, version) in self.versions.iter().filter(|(at, _)| *at > self.since) {
            let moment = moments.entry(*at).or_insert(Moment { at: *at, changed: 0, deleted: 0 });
            *if version.deleted { &mut moment.deleted } else { &mut moment.changed } += 1;
        }
        moments.into_values().rev().collect()
    }
}

impl Reading {
    /// Downloads the next part.
    pub fn next(mut self, net: &dyn Transport, session: &Session) -> Result<Part, Error> {
        let part = page(net, session, self.store, self.after)?;
        let history = &mut self.history;
        if self.store.is_none() {
            if part.key != session.master.number {
                return Err(Error::StoreChanged); // sync first
            }
            self.store = Some(part.store);
            history.since = part.since;
        }
        history.since = history.since.max(part.now - MONTH);
        self.after = part.uploads.last().map_or(0, |u| u.n);
        for upload in part.uploads {
            let lasting = upload.records.iter().filter(|r| r.days == 0);
            let open = lasting.filter_map(|r| Contents::open(r, &session.account.0, &session.master).ok()).filter(|c| c.format <= FORMAT);
            history.versions.extend(open.map(|c| (upload.at, c)));
        }
        Ok(if part.more { Part::More(self) } else { Part::All(self.history) })
    }
}

impl Engine {
    /// What was different at that moment, of what this device syncs. Fails if the moment is before [`History::since`].
    pub fn compare(&self, history: &History, moment: i64) -> Result<Vec<Difference>, Error> {
        if moment < history.since {
            return Err(Error::Broken("the account doesn't go back that far"));
        }
        let counts = |key: &Key| lasts(&key.kind) && self.choice().wants(key);
        let mut then: BTreeMap<&Key, Option<&Value>> = BTreeMap::new();
        for (_, version) in history.versions.iter().filter(|(at, c)| *at <= moment && counts(&c.key)) {
            then.insert(&version.key, version.value.as_ref());
        }
        let mut now: BTreeMap<Key, Option<Value>> = self.select("NOT gone", [])?.into_iter().filter(|c| counts(&c.key)).map(|c| (c.key, c.value)).collect();
        let mut found = Vec::new();
        for (key, then) in then {
            let now = now.remove(key).flatten();
            found.push(Difference { key: key.clone(), then: then.cloned(), now });
        }
        found.extend(now.into_iter().map(|(key, now)| Difference { key, then: None, now }));
        found.retain(|d| d.then != d.now);
        let mut kept = Vec::new();
        for d in found {
            if !self.is_newer(&d.key)? {
                kept.push(d);
            }
        }
        Ok(kept)
    }
}

/// Where this is: in a folder, a space or a profile.
fn place(key: &Key, value: &Value) -> Option<Key> {
    let text = |field: &str| value[field].as_str().filter(|t| !t.is_empty());
    let profile = |id: &str| Key::new("profile", "", id);
    match key.kind.as_str() {
        "item" => match text("parent").and_then(|p| p.split_once(':')) {
            Some((kind, name)) => Some(Key::new(kind, "", name)),
            None => text("profile").map(profile),
        },
        "space" => text("profile").map(profile),
        _ => Some(profile(&key.profile)).filter(|_| !key.profile.is_empty()),
    }
}

/// What the person chose, with what belongs to it, in the order in which to put it back: the folder, space and profile it was in if they're gone, and
/// everything that was in a chosen folder, space or profile and went with it.
pub fn together(all: &[Difference], chosen: &[Key]) -> Vec<(Key, Option<Value>)> {
    // What's gone and can come back, and where it was.
    let gone: HashMap<&Key, Option<Key>> = all.iter().filter(|d| d.now.is_none()).filter_map(|d| Some((&d.key, place(&d.key, d.then.as_ref()?)))).collect();
    // The folder it was in, what that was in, and so on, as far as they're gone.
    let around = |d: &Difference| {
        let (mut path, mut next) = (Vec::new(), d.then.as_ref().and_then(|v| place(&d.key, v)));
        while let Some(place) = next.filter(|p| gone.contains_key(p) && !path.contains(p) && *p != d.key) {
            next = gone[&place].clone();
            path.push(place);
        }
        path
    };
    let chosen: HashSet<&Key> = chosen.iter().collect();
    let mut wanted: HashSet<Key> = chosen.iter().map(|k| (*k).clone()).collect();
    for d in all {
        let path = around(d);
        if chosen.contains(&d.key) || (gone.contains_key(&d.key) && path.iter().any(|p| chosen.contains(p))) {
            wanted.insert(d.key.clone());
            wanted.extend(path);
        }
    }
    let rank = |d: &Difference| {
        let kind = match d.key.kind.as_str() {
            "profile" => 0,
            "space" => 1,
            "item" => 2,
            _ => 3,
        };
        // What contains something comes first, and goes last.
        if d.then.is_some() { (0, kind, around(d).len()) } else { (1, 3 - kind, 0) }
    };
    let mut result: Vec<&Difference> = all.iter().filter(|d| wanted.contains(&d.key)).collect();
    result.sort_by_key(|d| rank(d));
    result.into_iter().map(|d| (d.key.clone(), d.then.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_belongs_together_comes_back_together() {
        let gone = |kind: &str, profile: &str, name: &str, then: Value| Difference { key: Key::new(kind, profile, name), then: Some(then), now: None };
        let mut all = vec![
            gone("password", "p", "site", json!({})),
            gone("item", "", "page", json!({"parent": "item:inner"})),
            gone("item", "", "inner", json!({"parent": "item:outer"})),
            gone("item", "", "outer", json!({"parent": "space:s"})),
            gone("item", "", "favorite", json!({"parent": "favorites", "profile": "p"})),
            gone("item", "", "elsewhere", json!({"parent": "space:kept"})),
            gone("space", "", "s", json!({"profile": "p"})),
            gone("profile", "", "p", json!({})),
            gone("setting", "", "theme", json!(1)),
        ];
        all.push(Difference { now: Some(json!({"parent": "bar"})), ..gone("item", "", "moved", json!({"parent": "item:inner"})) });
        all.push(Difference { key: Key::new("item", "", "new"), then: None, now: Some(json!({"parent": "space:kept"})) });
        all.push(Difference { key: Key::new("space", "", "new"), then: None, now: Some(json!({})) });
        let names = |chosen: &[(&str, &str, &str)]| -> Vec<String> {
            let chosen: Vec<Key> = chosen.iter().map(|(k, p, n)| Key::new(k, p, n)).collect();
            together(&all, &chosen).into_iter().map(|(key, value)| format!("{}{}", if value.is_some() { "" } else { "-" }, key.name)).collect()
        };
        assert_eq!(names(&[("item", "", "page")]), ["p", "s", "outer", "inner", "page"]);
        assert_eq!(names(&[("item", "", "outer")]), ["p", "s", "outer", "inner", "page"]);
        assert_eq!(names(&[("item", "", "moved")]), ["p", "s", "outer", "inner", "moved"]);
        assert_eq!(names(&[("space", "", "s")]), ["p", "s", "outer", "inner", "page"]);
        assert_eq!(names(&[("profile", "", "p")]), ["p", "s", "favorite", "outer", "inner", "page", "site"]);
        assert_eq!(names(&[("item", "", "elsewhere")]), ["elsewhere"]);
        assert_eq!(names(&[("setting", "", "theme")]), ["theme"]);
        assert_eq!(names(&[("space", "", "new"), ("item", "", "new")]), ["-new", "-new"]);
        assert_eq!(together(&all, &[Key::new("space", "", "new"), Key::new("item", "", "new")])[0].0.kind, "item");
        assert!(names(&[]).is_empty());
    }

    #[test]
    fn a_circle_ends() {
        let gone = |name: &str, parent: &str| Difference { key: Key::new("item", "", name), then: Some(json!({"parent": format!("item:{parent}")})), now: None };
        let all = [gone("a", "b"), gone("b", "a"), gone("c", "c")];
        assert_eq!(together(&all, &[Key::new("item", "", "a")]).len(), 2);
        assert_eq!(together(&all, &[Key::new("item", "", "c")]).len(), 1);
    }
}
