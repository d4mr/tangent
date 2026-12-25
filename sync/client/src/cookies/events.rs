//! Listener facts are durable before the next fact. Only a complete read may
//! replace the inventory. A missing cookie never enters the removal list.
use super::*;
use super::journal::TOGETHER;
use crate::crypto;
use rusqlite::Connection;
use std::time::{Duration, Instant};

const MINUTE: u64 = 60_000;

/// SQLite has no queue for its write lock. A listener's append that finds it taken asks again every 100 ms at most, and
/// fails after 5 seconds. Back-to-back commits can keep it out all that time, so on a slow disk a complete read pauses in between.
const BUSY: Duration = Duration::from_millis(500);
const PAUSE: Duration = Duration::from_millis(110);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Inserted,
    Explicit,
    ExpiredOverwrite,
    Expired,
    Evicted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Used,
    Cookie { cause: Cause, cookie: Cookie },
}

impl Cookie {
    fn same(&self, other: &Cookie) -> bool {
        self.name == other.name && self.path == other.path && self.domain == other.domain && self.partition == other.partition
    }

    fn protected(&self) -> bool {
        self.rest.get("http_only") == Some(&Value::Bool(true))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Observation {
    here: Vec<Cookie>,
    // Wait for the end of a deletion operation before publishing individual
    // removals. A clear can send hundreds of EXPLICIT notifications.
    removed: Vec<Cookie>,
    set: Vec<Cookie>,
    used: Option<i64>,
    fresh: Option<i64>,
    copied: Option<i64>,
    paused: bool,
    complete: bool,
}

impl Observation {
    fn update(&mut self, cookie: &Cookie, insert: bool) {
        self.here.retain(|old| !old.same(cookie));
        self.removed.retain(|old| !old.same(cookie));
        self.set.retain(|old| !old.same(cookie));
        if insert {
            self.here.push(cookie.clone());
        }
    }

    fn unsettled(&self) -> bool {
        !self.paused && self.complete && !(self.set.is_empty() && self.removed.is_empty())
    }

    /// A complete read that found these has nothing to store. All fields of the cookies and their order count.
    /// The sealed bytes say nothing: they are new each time.
    fn says(&self, here: &[Cookie]) -> bool {
        self.complete && self.set.is_empty() && self.removed.is_empty() && self.here == here
    }

    fn seal(&self, engine: &Engine, profile: &str, site: &str) -> Vec<u8> {
        crypto::seal(&engine.cookie_key(), &context(profile, site), &serde_json::to_vec(self).expect("cookie inventory"))
    }
}

fn context(profile: &str, site: &str) -> Vec<u8> {
    json!(["inventory", profile, site]).to_string().into_bytes()
}

fn store(tx: &Connection, profile: &str, site: &str, paused: bool, sealed: &[u8]) -> Result<(), Error> {
    tx.execute("INSERT OR REPLACE INTO cookie_observations VALUES (?, ?, ?, ?)", params![profile, site, paused, sealed])?;
    Ok(())
}

/// What a complete read has to store for a site.
enum Step<'a> {
    Settle(&'a str),
    Listed(&'a str, Differences, Observation),
    Join(&'a str, &'a [Cookie]),
}

impl Jar<'_> {
    pub fn occupied(&self, site: &str) -> Result<bool, Error> {
        Ok(!self.observation(site)?.here.is_empty())
    }

    pub fn paused(engine: &Engine) -> Result<Vec<(String, String)>, Error> {
        let mut rows = engine.db().prepare("SELECT profile, site FROM cookie_observations WHERE paused ORDER BY profile, site")?;
        Ok(rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?)
    }

    fn observation(&self, site: &str) -> Result<Observation, Error> {
        let data: Option<Vec<u8>> = self.engine.db().query_row(
            "SELECT sealed FROM cookie_observations WHERE profile = ? AND site = ?", [self.profile, site], |r| r.get(0),
        ).optional()?;
        let Some(data) = data else {
            // A new site after a complete read starts empty. Before that
            // read, the caller journals events without interpreting them.
            return Ok(Observation { complete: true, ..Default::default() });
        };
        let invalid = || Error::Broken("unreadable cookie inventory");
        let text = crypto::open(&self.engine.cookie_key(), &context(self.profile, site), &data).map_err(|_| invalid())?;
        serde_json::from_slice(&text).map_err(|_| invalid())
    }

    fn remember(&mut self, site: &str, obs: &Observation) -> Result<(), Error> {
        let sealed = obs.seal(self.engine, self.profile, site);
        let tx = self.engine.savepoint()?;
        store(&tx, self.profile, site, obs.paused, &sealed)?;
        if let Some(number) = self.event {
            tx.execute("DELETE FROM cookie_events WHERE number = ?", [number])?;
        }
        Ok(tx.commit()?)
    }

    /// One event from the owner, including the cause at the time it happened.
    pub fn record(&mut self, site: &str, event: Event, now: i64) -> Result<(), Error> {
        if !self.is_shared(site) { return Ok(()); }
        let mut obs = self.observation(site)?;
        if obs.paused { return Ok(()); }
        let state = self.site(site)?;
        match event {
            Event::Used => obs.used = Some(now),
            Event::Cookie { cause, cookie } => {
                let inserted = cause == Cause::Inserted;
                // A gap in the listener can hide a replacement. A removal
                // for another value says nothing about the shared sign-in.
                // Keep the last known value until a complete read, unless
                // the person cleared it here and must not get it back.
                let previous = obs.here.iter().find(|c| c.same(&cookie));
                if !inserted && previous.is_some_and(|c| c.value != cookie.value) {
                    if cause == Cause::Explicit {
                        return self.staged(site, &Observation { complete: true, ..Default::default() }).leave(Vec::new(), site, now);
                    }
                    return Ok(());
                }
                let known = previous.is_some();
                obs.update(&cookie, inserted);
                if inserted {
                    if cookie.protected() { obs.fresh = Some(now); }
                    obs.set.push(cookie);
                } else if known && obs.complete {
                    // Check at the removal, even if the next event sets a visitor cookie.
                    if cause == Cause::Explicit && obs.here.is_empty() {
                        return self.staged(site, &Observation { complete: true, ..Default::default() }).leave(Vec::new(), site, now);
                    }
                    if cause == Cause::ExpiredOverwrite {
                        if obs.copied.is_some_and(|at| now.abs_diff(at) < MINUTE) && (cookie.protected() || obs.here.is_empty()) {
                            return self.staged(site, &Observation { paused: true, ..Default::default() }).leave(Vec::new(), site, now);
                        }
                        if obs.here.is_empty() {
                            return self.staged(site, &Observation { complete: true, ..Default::default() }).signed_out(site, now);
                        }
                    }
                    obs.removed.push(cookie);
                }
            }
        }
        if obs.complete && obs.used.zip(obs.fresh).is_some_and(|(used, fresh)| used.abs_diff(fresh) < MINUTE)
            && obs.here.iter().any(Cookie::protected) {
            let next = Observation { here: obs.here, complete: true, ..Default::default() };
            // A replacement interrupted by a crash can contain credentials
            // from either account. Keep this local login, never publish the
            // mixed inventory or finish replacing it underneath the person.
            if state.switching { return self.staged(site, &next).leave(Vec::new(), site, now); }
            let ended = self.ended()?;
            return self.staged(site, &next).begin(site, &next.here, "sign-in", now, &ended);
        }
        if state.switching {
            obs.removed.clear();
            obs.set.clear();
        }
        self.remember(site, &obs)
    }

    // Scope the sealed inventory to one transaction. A failed edit must
    // never commit this site's image with the next site's records.
    fn staged(&mut self, site: &str, obs: &Observation) -> Jar<'_> {
        let inventory = Some((obs.paused, obs.seal(self.engine, self.profile, site)));
        Jar { engine: self.engine, profile: self.profile, inventory, event: self.event }
    }

    /// A listener barrier, also reached after reopening. An event that was
    /// stored but never published remains here across a crash.
    pub fn settle(&mut self, site: &str, now: i64) -> Result<(), Error> {
        if !self.is_shared(site) { return Ok(()); }
        let mut obs = self.observation(site)?;
        if !obs.unsettled() { return Ok(()); }
        let state = self.site(site)?;
        let mut edits = Vec::new();
        if let Some(id) = state.sign_in.as_ref().filter(|_| !state.switching) {
            for cookie in &obs.set {
                let key = self.cookie_key(site, id, cookie);
                let value = json!(cookie);
                if !self.engine.fresh(&key)? && self.engine.get(&key)?.and_then(|c| c.value).as_ref() != Some(&value) {
                    edits.push((key, value));
                }
            }
            for cookie in &obs.removed {
                let key = self.cookie_key(site, id, cookie);
                if let Some(mut old) = self.engine.get(&key)?.and_then(|c| c.value) {
                    // A full read after rotation can mark the exact same value fresh.
                    // A different value may be a renewal that this browser never saw.
                    if self.engine.fresh(&key)? && old != json!(cookie) { continue; }
                    if old["expires"] != 0 {
                        old["expires"] = json!(0);
                        old["value"] = json!("");
                        edits.push((key, old));
                    }
                }
            }
        }
        obs.set.clear();
        obs.removed.clear();
        if state == Site::default() && !obs.here.is_empty() {
            if self.engine.must_read_everything(now)? {
                return Err(Error::Broken("finish syncing first"));
            }
            let ended = self.ended()?;
            return match self.current(site, &ended)? {
                None => self.staged(site, &obs).begin(site, &obs.here, "sign-in-joined", now, &ended),
                Some(_) => self.staged(site, &obs).leave(Vec::new(), site, now),
            };
        }
        self.staged(site, &obs).save(edits, site, &state, now)
    }

    /// Only call with a complete, uncontested read. The caller discards a
    /// reply if the listener advanced, either pipe closed, or policy changed.
    pub fn reconcile(&mut self, sites: &BTreeMap<String, Vec<Cookie>>, blocked: &BTreeSet<String>, now: i64) -> Result<(), Error> {
        let mut names: BTreeSet<_> = self.sites()?.into_iter().chain(sites.keys().cloned()).collect();
        let mut rows = self.engine.db().prepare("SELECT site FROM cookie_observations WHERE profile = ?")?;
        names.extend(rows.query_map([self.profile], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?);
        drop(rows);
        // Re-encryption alone changes every sealed record. Confirm only
        // values actually present, against the full receipt, even on a tie.
        let mut same = Vec::new();
        for c in self.engine.arrived(&["cookie"], self.profile)? {
            let site = c.key.part(0);
            if !blocked.contains(site) && self.site(site)?.sign_in.as_deref() == Some(c.key.part(1))
                && sites.get(site).is_some_and(|list| list.iter().any(|cookie| c.value.as_ref() == Some(&json!(cookie)))) {
                same.push(c);
            }
        }
        self.engine.applied(&same)?;
        names.retain(|site| !blocked.contains(site) && self.is_shared(site));
        // Each pass reads first and then stores what it found, so that the listener can append while thousands of sites are compared. If a
        // pass stops at an error, what it found before is still stored.
        let mut steps = Vec::new();
        let read = self.unsettled(&names, &mut steps);
        self.store_steps(steps, now)?;
        read?;
        let mut steps = Vec::new();
        let read = self.compare(&names, sites, now, &mut steps);
        self.store_steps(steps, now)?;
        read
    }

    fn unsettled<'a>(&self, names: &'a BTreeSet<String>, steps: &mut Vec<Step<'a>>) -> Result<(), Error> {
        for site in names {
            if self.observation(site)?.unsettled() { steps.push(Step::Settle(site)); }
        }
        Ok(())
    }

    fn compare<'a>(&self, names: &'a BTreeSet<String>, sites: &'a BTreeMap<String, Vec<Cookie>>, now: i64, steps: &mut Vec<Step<'a>>) -> Result<(), Error> {
        let mut read = None;
        let mut join = BTreeMap::new();
        for site in names {
            let mut obs = self.observation(site)?;
            if obs.paused { continue; }
            let here = sites.get(site).map_or(&[][..], Vec::as_slice);
            let found = self.compare_listing(site, here, now, &mut read)?;
            if !found.is_empty() || !obs.says(here) {
                obs.here = here.to_vec();
                obs.complete = true;
                obs.set.clear();
                obs.removed.clear();
                steps.push(Step::Listed(site, found, obs));
            }
            join.insert(site.as_str(), here);
        }
        steps.extend(self.new_here(&join, now)?.into_iter().map(|(site, here)| Step::Join(site, here)));
        Ok(())
    }

    // The disk writes its cache for each commit, so one per site kept it busy. A crash loses the sites of the open commit,
    // and the next complete read finds them again.
    fn store_steps(&mut self, steps: Vec<Step>, now: i64) -> Result<(), Error> {
        if steps.is_empty() { return Ok(()); }
        let ended = self.ended()?;
        let mut steps = steps.into_iter().peekable();
        let mut since = Instant::now();
        while steps.peek().is_some() {
            if since.elapsed() > BUSY {
                std::thread::sleep(PAUSE);
                since = Instant::now();
            }
            self.at_once(|jar| steps.by_ref().take(TOGETHER).try_for_each(|step| match step {
                Step::Settle(site) => jar.settle(site, now),
                Step::Listed(site, found, obs) => {
                    jar.store_differences(site, found, now)?;
                    jar.remember(site, &obs)
                }
                Step::Join(site, here) => jar.join(site, here, now, &ended),
            }))?;
        }
        Ok(())
    }

    /// Only the network process can confirm a change. Record the exact
    /// inventory it accepted in the same transaction as its receipts.
    pub fn confirm(&mut self, change: &Change, now: i64) -> Result<(), Error> {
        let state = self.site(&change.site)?;
        if state.sign_in != change.sign_in || state.switching != change.clear { return Ok(()); }
        let mut obs = if change.clear { Observation::default() } else { self.observation(&change.site)? };
        obs.complete = true;
        for c in &change.remove { obs.update(c, false); }
        for c in &change.set { obs.update(c, true); }
        if !change.set.is_empty() { obs.copied = Some(now); }
        self.staged(&change.site, &obs).applied(change)
    }

    pub(super) fn store_staged(tx: &Connection, profile: &str, site: &str, inventory: Option<(bool, Vec<u8>)>) -> Result<(), Error> {
        if let Some((paused, sealed)) = inventory { store(tx, profile, site, paused, &sealed)?; }
        Ok(())
    }
}
