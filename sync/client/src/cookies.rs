//! Section 8.2: cookies and sign-ins.
//!
//! The browser owns its cookies. This module owns which sign-in each site on this device belongs to, and decides
//! what to send and what to change. Cookies of two sign-ins are never mixed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::engine::Engine;
use crate::record::{Contents, Key, new_id};
use crate::wire::Error;

mod events;
mod journal;
#[cfg(test)]
mod tests;
pub use journal::{Journal, Writer};
pub(crate) use journal::Queue;
pub use events::{Cause, Event};

/// The records this module is about.
pub const KINDS: &[&str] = &["cookie", "sign-in", "sign-in-joined", "sign-in-ended"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    /// The top-level site of a partitioned cookie.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub partition: String,
    /// Missing for a session cookie. In the past for a cookie that was removed, the way websites do it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// `host_only`, `secure`, `http_only`, `same_site` and anything a newer app adds.
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

impl Cookie {
    fn removed(&self, now: i64) -> bool {
        self.expires.is_some_and(|t| t <= now)
    }
}

/// Whether this record says that the cookie was removed.
pub(crate) fn removes(c: &Contents) -> bool {
    c.value.as_ref().is_none_or(|v| v["expires"] == 0)
}

/// What the browser must do for one site, in this order. It can be stored or passed on until it's done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub site: String,
    /// First remove all of the site's cookies.
    pub clear: bool,
    pub set: Vec<Cookie>,
    pub remove: Vec<Cookie>,
    sign_in: Option<String>,
    seen: Vec<(Key, [u8; 16])>,
}

/// What this device remembers about a site.
#[derive(Debug, Clone, Default, PartialEq)]
struct Site {
    /// The shared sign-in that the cookies here belong to. `None`: they're this device's own.
    sign_in: Option<String>,
    /// When the person last signed in, signed out or cleared cookies here, or when a sign-in from another device
    /// replaced the cookies. Older sign-ins change nothing here.
    moved: i64,
    /// The browser hasn't finished replacing the cookies. Until then, `sign_in` is the one that they're about to belong to.
    switching: bool,
    /// Meanwhile: the one that they may still belong to.
    was: Option<String>,
}

/// The cookies of one profile. Nothing happens here to sites in [`crate::Choice::without_sites`]. One that's shared again joins again.
pub struct Jar<'e> {
    engine: &'e mut Engine,
    profile: &'e str,
    inventory: Option<(bool, Vec<u8>)>,
    event: Option<i64>,
}

// A complete network read can cover thousands of sites. Index the account
// once, after replay, and consume only the matching sign-in for each site.
#[derive(Default)]
struct Comparison {
    waiting: BTreeSet<Key>,
    shared: HashMap<(String, String), BTreeMap<Key, Value>>,
}

impl Comparison {
    fn read(engine: &Engine, profile: &str) -> Result<Self, Error> {
        let mut result = Self::default();
        result.waiting.extend(engine.arrived(&["cookie"], profile)?.into_iter().map(|c| c.key));
        for entry in engine.list("cookie", profile)? {
            if result.waiting.contains(&entry.key) { continue; }
            if let Some(value) = entry.value {
                let owner = (entry.key.part(0).to_owned(), entry.key.part(1).to_owned());
                result.shared.entry(owner).or_default().insert(entry.key, value);
            }
        }
        Ok(result)
    }
}

/// Where a complete listing and the shared sign-in differ.
#[derive(Default)]
struct Differences {
    /// The browser doesn't have these.
    missing: Vec<Key>,
    edits: Vec<(Key, Value)>,
}

impl Differences {
    fn is_empty(&self) -> bool { self.missing.is_empty() && self.edits.is_empty() }
}

impl<'e> Jar<'e> {
    pub fn new(engine: &'e mut Engine, profile: &'e str) -> Self {
        Self { engine, profile, inventory: None, event: None }
    }

    fn is_shared(&self, site: &str) -> bool {
        self.engine.choice().wants(&Key::new("sign-in", self.profile, site))
    }

    /// Rule 1. These sites have cookies here. Only those that sync hasn't had to do with yet join: when cookie sync was just turned on, or when
    /// the site is new here. So call it with everything whenever the browser starts. Needs a finished full read.
    fn new_here<'a>(&self, sites: &BTreeMap<&'a str, &'a [Cookie]>, now: i64) -> Result<Vec<(&'a str, &'a [Cookie])>, Error> {
        if self.engine.must_read_everything(now)? {
            return Err(Error::Broken("finish syncing first"));
        }
        let known = self.sites()?.into_iter().collect::<BTreeSet<_>>();
        let mut new = Vec::new();
        for (&site, &cookies) in sites {
            if cookies.is_empty() || known.contains(site) || !self.is_shared(site) {
                continue;
            }
            new.push((site, cookies));
        }
        Ok(new)
    }

    fn join(&mut self, site: &str, cookies: &[Cookie], now: i64, ended: &Ended) -> Result<(), Error> {
        match self.current(site, ended)? {
            None => self.begin(site, cookies, "sign-in-joined", now, ended),
            // Someone is already signed in elsewhere. This device stays as it is until the next sign-in.
            Some(_) => self.leave(Vec::new(), site, now),
        }
    }

    /// Rule 5. While the browser is about to replace the cookies, this ends the sign-in that it still has, not the one that's coming.
    fn signed_out(&mut self, site: &str, now: i64) -> Result<(), Error> {
        if !self.is_shared(site) {
            return Ok(());
        }
        let state = self.site(site)?;
        let here = if state.switching { state.was } else { state.sign_in };
        let ended = here.map(|id| (Key::of("sign-in-ended", self.profile, &[site, &id]), json!(true)));
        self.leave(ended.into_iter().collect(), site, now)
    }

    // Startup and reconnect can follow a gap in the listener. Compare the
    // complete listing to recover missing values. Only events prove a deletion.
    fn compare_listing(&self, site: &str, cookies: &[Cookie], now: i64, read: &mut Option<Comparison>) -> Result<Differences, Error> {
        let mut found = Differences::default();
        let state = self.site(site)?;
        if state.switching {
            return Ok(found);
        }
        let Some(id) = state.sign_in else { return Ok(found) };
        if read.is_none() { *read = Some(Comparison::read(self.engine, self.profile)?); }
        let Comparison { waiting, shared } = read.as_mut().unwrap();
        let mut shared = shared.remove(&(site.to_owned(), id.clone())).unwrap_or_default();
        for cookie in cookies {
            let (key, new) = (self.cookie_key(site, &id, cookie), json!(cookie));
            if shared.remove(&key).as_ref() != Some(&new) && !waiting.contains(&key) {
                found.edits.push((key, new));
            }
        }
        let corrected = self.engine.corrected(now)?;
        for (key, old) in shared {
            let Ok(old) = serde_json::from_value::<Cookie>(old) else { continue };
            if !old.removed(corrected) {
                found.missing.push(key);
            }
        }
        Ok(found)
    }

    fn store_differences(&mut self, site: &str, found: &Differences, now: i64) -> Result<(), Error> {
        for key in &found.missing { self.engine.arrive_again_one(key)?; }
        if found.edits.is_empty() { Ok(()) } else { self.save(found.edits.clone(), site, &self.site(site)?, now) }
    }

    /// Confirm only after the browser has applied the changes. Until then they can arrive again.
    /// Policy and device-bound sessions forbid even starting a replacement.
    pub fn changes_except(&mut self, has_cookies: &dyn Fn(&str) -> bool, blocked: &BTreeSet<String>, now: i64) -> Result<Vec<Change>, Error> {
        let ended = self.ended()?;
        let corrected = self.engine.corrected(now)?;
        let mut cookies: HashMap<(String, String), Vec<(Contents, Cookie)>> = HashMap::new();
        for c in self.engine.list("cookie", self.profile)? {
            if let Some(cookie) = c.value.as_ref().and_then(|v| serde_json::from_value(v.clone()).ok()) {
                cookies.entry((c.key.part(0).into(), c.key.part(1).into())).or_default().push((c, cookie));
            }
        }
        let (markers, arrivals): (Vec<_>, Vec<_>) = self.engine.arrived(KINDS, self.profile)?.into_iter().partition(|c| c.key.kind != "cookie");
        let fresh: BTreeSet<Key> = arrivals.into_iter().map(|c| c.key).collect();
        let mut sites: BTreeSet<String> = self.sites()?.into_iter().collect();
        let mut replaced = HashMap::new();
        for c in self.engine.list("sign-in", self.profile)? {
            if c.value.as_ref().and_then(|v| v["id"].as_str()).is_some_and(|id| ended.ids.contains(id)) {
                replaced.insert(c.key.name.clone(), c.time);
            }
            sites.insert(c.key.name);
        }
        sites.extend(self.engine.list("sign-in-joined", self.profile)?.into_iter().map(|c| c.key.name));
        let mut out = Vec::new();
        let paused: BTreeSet<_> = Self::paused(self.engine)?.into_iter().filter(|(p, _)| p == self.profile).map(|(_, s)| s).collect();
        for site in sites {
            if blocked.contains(&site) || paused.contains(&site) || !self.is_shared(&site) {
                continue;
            }
            let state = self.site(&site)?;
            let mut next = state.clone();
            // A sleeping Mac can receive the replacement and its end together.
            // A later local login or an unshared site still belongs to this Mac.
            let replacement = replaced.get(&site).copied().unwrap_or_default();
            let over = next.sign_in.as_ref().is_some_and(|id| ended.ids.contains(id) || replacement > next.moved);
            if over {
                next = Site { sign_in: None, switching: true, ..next };
            }
            if let Some(c) = self.current(&site, &ended)?.filter(|c| next.sign_in.as_ref() != Some(&c.id) && c.time > next.moved) {
                // Rule 2: cookies from joining only go where there are none, and don't count as a sign-in here.
                if !c.joined {
                    next = Site { sign_in: Some(c.id), moved: c.time, switching: true, ..next };
                } else if over || (next.sign_in.is_none() && !has_cookies(&site)) {
                    // Remember the ended replacement so it cannot clear this later join again.
                    next = Site { sign_in: Some(c.id), moved: next.moved.max(replacement), switching: true, ..next };
                }
            }
            if next != state {
                if !state.switching {
                    next.was = state.sign_in;
                }
                // Remembered before the browser changes anything, so that quitting halfway can't mix two sign-ins.
                self.save(Vec::new(), &site, &next, now)?;
            }
            let theirs = next.sign_in.as_ref().and_then(|id| cookies.get(&(site.clone(), id.clone())));
            let wanted: Vec<&(Contents, Cookie)> = theirs.into_iter().flatten().filter(|(c, _)| next.switching || fresh.contains(&c.key)).collect();
            if wanted.is_empty() && !next.switching {
                continue;
            }
            let seen = wanted.iter().map(|(c, _)| self.engine.receipt(c)).collect();
            let (remove, set): (Vec<Cookie>, Vec<Cookie>) = wanted.iter().map(|(_, c)| c.clone()).partition(|c| c.removed(corrected));
            out.push(Change { site, clear: next.switching, set, remove: if next.switching { Vec::new() } else { remove }, sign_in: next.sign_in, seen });
        }
        // Sign-in markers are inputs to the decisions saved above. They
        // never go to the network service. A pending switch is durable even
        // if the browser quits here. Cookie receipts still require confirm.
        if !markers.is_empty() { self.engine.applied(&markers)?; }
        Ok(out)
    }

    // Save the confirmed inventory and its exact receipts together.
    fn applied(&mut self, change: &Change) -> Result<(), Error> {
        let inventory = self.inventory.take();
        self.engine.applied_with(&change.seen, |tx| {
            Self::store_staged(tx, self.profile, &change.site, inventory)?;
            if change.clear {
                let done = params![self.profile, change.site, change.sign_in];
                tx.execute("UPDATE sites SET switching = 0, was = NULL WHERE profile = ? AND site = ? AND sign_in IS ?", done)?;
            }
            Ok(())
        })
    }

    /// The sign-in and its cookies go out together, and the sign-in last, so that nobody sees it without them.
    fn begin(&mut self, site: &str, cookies: &[Cookie], kind: &str, now: i64, ended: &Ended) -> Result<(), Error> {
        let id = new_id();
        let mut edits: Vec<(Key, Value)> = cookies.iter().map(|c| (self.cookie_key(site, &id, c), json!(c))).collect();
        edits.push((Key::new(kind, self.profile, site), json!({"id": id})));
        // edit_together assigns consecutive times to the new ID's cookies, then the marker.
        let now = self.after_markers(site, now, ended)?;
        let moved = self.engine.corrected(now)? + cookies.len() as i64;
        self.save(edits, site, &Site { sign_in: Some(id), moved, ..Site::default() }, now)
    }

    fn latest_sign_in(&self, site: &str) -> Result<i64, Error> {
        let mut moved = 0;
        for kind in ["sign-in", "sign-in-joined"] {
            moved = moved.max(self.engine.get(&Key::new(kind, self.profile, site))?.map_or(0, |c| c.time));
        }
        Ok(moved)
    }

    // Event timestamps may precede the worker clock of an earlier barrier.
    // Compare in server time, then pass a local time to edit_together.
    fn after_markers(&self, site: &str, now: i64, ended: &Ended) -> Result<i64, Error> {
        let latest = self.latest_sign_in(site)?.max(ended.last(site));
        Ok(now + (latest + 1 - self.engine.corrected(now)?).max(0))
    }

    /// From now on, this device only follows a sign-in that's newer than all it knows of.
    fn leave(&mut self, edits: Vec<(Key, Value)>, site: &str, now: i64) -> Result<(), Error> {
        let (now, moved) = if edits.is_empty() {
            (now, self.engine.corrected(now)?.max(self.latest_sign_in(site)?))
        } else {
            let at = self.after_markers(site, now, &self.ended()?)?;
            (at, self.engine.corrected(at)?)
        };
        self.save(edits, site, &Site { moved, ..Site::default() }, now)
    }

    /// All of it in one transaction.
    fn save(&mut self, edits: Vec<(Key, Value)>, site: &str, state: &Site, now: i64) -> Result<(), Error> {
        let profile = self.profile;
        let inventory = self.inventory.take();
        self.engine.edit_together(edits, now, |tx| {
            Self::store_staged(tx, profile, site, inventory)?;
            if let Some(number) = self.event {
                tx.execute("DELETE FROM cookie_events WHERE number = ?", [number])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO sites VALUES (?, ?, ?, ?, ?, ?)",
                params![profile, site, state.sign_in, state.moved, state.switching, state.was],
            )?;
            Ok(())
        })
    }

    fn site(&self, site: &str) -> Result<Site, Error> {
        let row = |r: &rusqlite::Row| Ok(Site { sign_in: r.get(0)?, moved: r.get(1)?, switching: r.get(2)?, was: r.get(3)? });
        let sql = "SELECT sign_in, moved, switching, was FROM sites WHERE profile = ? AND site = ?";
        Ok(self.engine.db().query_row(sql, [self.profile, site], row).optional()?.unwrap_or_default())
    }

    /// All that sync has had to do with here.
    fn sites(&self) -> Result<Vec<String>, Error> {
        let mut rows = self.engine.db().prepare("SELECT site FROM sites WHERE profile = ?")?;
        Ok(rows.query_map([self.profile], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// A real login survives a different login ending. Joining can only fill a
    /// vacancy if it came after the explicit login and every known sign-out.
    fn current(&self, site: &str, ended: &Ended) -> Result<Option<SignIn>, Error> {
        let mut cutoff = ended.last(site);
        for (kind, joined) in [("sign-in", false), ("sign-in-joined", true)] {
            let found = self.engine.get(&Key::new(kind, self.profile, site))?;
            if let Some(c) = &found {
                if joined && c.time <= cutoff { return Ok(None); }
                cutoff = cutoff.max(c.time);
            }
            let id = found.as_ref().and_then(|c| c.value.as_ref()?["id"].as_str().map(String::from));
            if let (Some(c), Some(id)) = (found, id.filter(|id| !ended.ids.contains(id))) {
                return Ok(Some(SignIn { id, joined, time: c.time }));
            }
        }
        Ok(None)
    }

    /// Sign-in IDs are random, so they identify a sign-in without its site.
    fn ended(&self) -> Result<Ended, Error> {
        let mut ended = Ended::default();
        for c in self.engine.list("sign-in-ended", self.profile)? {
            ended.ids.insert(c.key.part(1).into());
            let last = ended.latest.entry(c.key.part(0).into()).or_default();
            *last = c.time.max(*last);
        }
        Ok(ended)
    }

    fn cookie_key(&self, site: &str, id: &str, c: &Cookie) -> Key {
        Key::of("cookie", self.profile, &[site, id, &c.name, &c.domain, &c.path, &c.partition])
    }
}

#[derive(Default)]
struct Ended {
    ids: BTreeSet<String>,
    latest: BTreeMap<String, i64>,
}

impl Ended {
    fn last(&self, site: &str) -> i64 { self.latest.get(site).copied().unwrap_or_default() }
}

struct SignIn {
    id: String,
    joined: bool,
    time: i64,
}
