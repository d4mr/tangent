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
pub use journal::{Journal, Writer};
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

impl<'e> Jar<'e> {
    pub fn new(engine: &'e mut Engine, profile: &'e str) -> Self {
        Self { engine, profile, inventory: None, event: None }
    }

    fn is_shared(&self, site: &str) -> bool {
        self.engine.choice().wants(&Key::new("sign-in", self.profile, site))
    }

    /// Rule 1. These sites have cookies here. Only those that sync hasn't had to do with yet join: when cookie sync was just turned on, or when
    /// the site is new here. So call it with everything whenever the browser starts. Needs a finished full read.
    pub fn join(&mut self, sites: &BTreeMap<String, Vec<Cookie>>, now: i64) -> Result<(), Error> {
        if self.engine.must_read_everything(now)? {
            return Err(Error::Broken("finish syncing first"));
        }
        let (ended, known) = (self.ended()?, self.sites()?.into_iter().collect::<BTreeSet<_>>());
        for (site, cookies) in sites {
            if cookies.is_empty() || known.contains(site) || !self.is_shared(site) {
                continue;
            }
            match self.current(site, &ended)? {
                None => self.begin(site, cookies, "sign-in-joined", now)?,
                // Someone is already signed in elsewhere. This device stays as it is until the next sign-in.
                Some(_) => self.leave(Vec::new(), site, now)?,
            }
        }
        Ok(())
    }

    /// Rule 3. The person signed in to a site on this device. `cookies` is everything the site has here now.
    pub fn signed_in(&mut self, site: &str, cookies: &[Cookie], now: i64) -> Result<(), Error> {
        if self.is_shared(site) { self.begin(site, cookies, "sign-in", now) } else { Ok(()) }
    }

    /// Rule 5. While the browser is about to replace the cookies, this ends the sign-in that it still has, not the one that's coming.
    pub fn signed_out(&mut self, site: &str, now: i64) -> Result<(), Error> {
        if !self.is_shared(site) {
            return Ok(());
        }
        let state = self.site(site)?;
        let here = if state.switching { state.was } else { state.sign_in };
        let ended = here.map(|id| (Key::of("sign-in-ended", self.profile, &[site, &id]), json!(true)));
        self.leave(ended.into_iter().collect(), site, now)
    }

    /// Rule 4. The site changed cookies by itself. `cookies` is everything the site has here now, read after the last
    /// change was [`Jar::applied`]. So what sync set itself is no difference, nothing can arrive late, and a cookie that the site renewed
    /// right after sync set it isn't set back. `removed` are those that the site, the person or the browser deleted since the last call of this,
    /// [`Jar::signed_in`] or [`Jar::signed_out`], without what sync itself removed. One that's just missing was lost, for example because an
    /// update couldn't read it. It's given again, and nobody else loses it. So call this for all [`Jar::sites`] when the browser starts.
    pub fn changed(&mut self, site: &str, cookies: &[Cookie], removed: &[Cookie], now: i64) -> Result<(), Error> {
        self.compare(site, cookies, removed, now, &mut None)
    }

    fn compare(&mut self, site: &str, cookies: &[Cookie], removed: &[Cookie], now: i64, read: &mut Option<Comparison>) -> Result<(), Error> {
        if !self.is_shared(site) {
            return Ok(());
        }
        if cookies.is_empty() && !removed.is_empty() {
            // Clearing cookies isn't signing out. This device just stops following, and what was about to replace them doesn't come any more.
            return self.leave(Vec::new(), site, now);
        }
        let state = self.site(site)?;
        if state.switching {
            return Ok(());
        }
        let Some(id) = state.sign_in.clone() else { return Ok(()) };
        if read.is_none() { *read = Some(Comparison::read(self.engine, self.profile)?); }
        let Comparison { waiting, shared } = read.as_mut().unwrap();
        let mut shared = shared.remove(&(site.to_owned(), id.clone())).unwrap_or_default();
        let mut edits = Vec::new();
        for cookie in cookies {
            let (key, new) = (self.cookie_key(site, &id, cookie), json!(cookie));
            if shared.remove(&key).as_ref() != Some(&new) && !waiting.contains(&key) {
                edits.push((key, new));
            }
        }
        let removed: BTreeSet<Key> = removed.iter().map(|c| self.cookie_key(site, &id, c)).collect();
        let corrected = self.engine.corrected(now)?;
        for (key, old) in shared {
            let Ok(old) = serde_json::from_value::<Cookie>(old) else { continue };
            if removed.contains(&key) {
                if old.expires != Some(0) {
                    edits.push((key, json!(Cookie { value: String::new(), expires: Some(0), ..old })));
                }
            } else if !old.removed(corrected) {
                self.engine.arrive_again_one(&key)?;
            }
        }
        if edits.is_empty() { Ok(()) } else { self.save(edits, site, &state, now) }
    }

    /// What other devices changed. Do it, then call [`Jar::applied`]. If the app quits in between, it comes again.
    pub fn changes(&mut self, has_cookies: &dyn Fn(&str) -> bool, now: i64) -> Result<Vec<Change>, Error> {
        self.changes_except(has_cookies, &BTreeSet::new(), now)
    }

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
        for kind in ["sign-in", "sign-in-joined"] {
            sites.extend(self.engine.list(kind, self.profile)?.into_iter().map(|c| c.key.name));
        }
        let mut out = Vec::new();
        let paused: BTreeSet<_> = Self::paused(self.engine)?.into_iter().filter(|(p, _)| p == self.profile).map(|(_, s)| s).collect();
        for site in sites {
            if blocked.contains(&site) || paused.contains(&site) || !self.is_shared(&site) {
                continue;
            }
            let state = self.site(&site)?;
            let mut next = state.clone();
            let over = next.sign_in.as_ref().is_some_and(|id| ended.contains(id));
            if over {
                next = Site { sign_in: None, switching: true, ..next };
            }
            if let Some(c) = self.current(&site, &ended)?.filter(|c| next.sign_in.as_ref() != Some(&c.id) && c.time > next.moved) {
                // Rule 2: cookies from joining only go where there are none, and don't count as a sign-in here.
                if !c.joined {
                    next = Site { sign_in: Some(c.id), moved: c.time, switching: true, ..next };
                } else if over || (next.sign_in.is_none() && !has_cookies(&site)) {
                    next = Site { sign_in: Some(c.id), switching: true, ..next };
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

    /// The browser has done it. That may be reported late or twice, when something newer is waiting already.
    pub fn applied(&mut self, change: &Change) -> Result<(), Error> {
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
    fn begin(&mut self, site: &str, cookies: &[Cookie], kind: &str, now: i64) -> Result<(), Error> {
        let id = new_id();
        let mut edits: Vec<(Key, Value)> = cookies.iter().map(|c| (self.cookie_key(site, &id, c), json!(c))).collect();
        edits.push((Key::new(kind, self.profile, site), json!({"id": id})));
        let moved = self.engine.corrected(now)? + 1;
        self.save(edits, site, &Site { sign_in: Some(id), moved, ..Site::default() }, now)
    }

    /// From now on, this device only follows a sign-in that's newer than all it knows of.
    fn leave(&mut self, edits: Vec<(Key, Value)>, site: &str, now: i64) -> Result<(), Error> {
        let mut moved = self.engine.corrected(now)?;
        for kind in ["sign-in", "sign-in-joined"] {
            moved = moved.max(self.engine.get(&Key::new(kind, self.profile, site))?.map_or(0, |c| c.time));
        }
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
    pub fn sites(&self) -> Result<Vec<String>, Error> {
        let mut rows = self.engine.db().prepare("SELECT site FROM sites WHERE profile = ?")?;
        Ok(rows.query_map([self.profile], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// The last sign-in that nobody signed out of. If there's none, the one from joining.
    fn current(&self, site: &str, ended: &BTreeSet<String>) -> Result<Option<SignIn>, Error> {
        for (kind, joined) in [("sign-in", false), ("sign-in-joined", true)] {
            let found = self.engine.get(&Key::new(kind, self.profile, site))?;
            let id = found.as_ref().and_then(|c| c.value.as_ref()?["id"].as_str().map(String::from));
            if let (Some(c), Some(id)) = (found, id.filter(|id| !ended.contains(id))) {
                return Ok(Some(SignIn { id, joined, time: c.time }));
            }
        }
        Ok(None)
    }

    /// Sign-in IDs are random, so they identify a sign-in without its site.
    fn ended(&self) -> Result<BTreeSet<String>, Error> {
        let ended = self.engine.list("sign-in-ended", self.profile)?;
        Ok(ended.iter().map(|c| c.key.part(1).into()).collect())
    }

    fn cookie_key(&self, site: &str, id: &str, c: &Cookie) -> Key {
        Key::of("cookie", self.profile, &[site, id, &c.name, &c.domain, &c.path, &c.partition])
    }
}

struct SignIn {
    id: String,
    joined: bool,
    time: i64,
}
