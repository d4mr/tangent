//! Tabs that were closed because nobody used them (docs/sync-protocol.md, 8.3).
//!
//! The browser's archive says what is archived here. It gives its whole saved list after each change. Comparing that with the account
//! gives both directions: what to record, and what the archive has to add or remove. The list also is the receipt: something from another
//! device has arrived once it's in there, and only what was in there and isn't any more was removed here.
//!
//! Each page has a record of its own, because one page of a Split View can go by itself. Its time is when it was archived, on every device,
//! and that of a deletion is one more. So a deletion wins against the page it's about in any order, and never against the same tab archived again.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tangent_sync::live::{Event, Listener, Port, When};
use tangent_sync::{Contents, Engine, Error, Key, visit_deleted};

use crate::Bridge;
use crate::observed::Sink;
use crate::tabs::shareable;

pub const KIND: &str = "archived";
/// How much later the same tab was archived again, and not just by a clock that's ahead of the server's.
const AGAIN: i64 = 60_000;

/// What the browser's list doesn't have yet, or still has.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    pub add: Vec<Value>,
    pub remove: Vec<Value>,
    pub waiting: Waiting,
}

/// What has to be known here before the rest can go on.
#[derive(Debug, Default, PartialEq)]
pub struct Waiting {
    /// The profile hasn't joined yet, or the account hasn't been read.
    all: bool,
    /// Spaces here that the account doesn't have yet.
    ours: BTreeSet<String>,
    /// Spaces of the account that aren't here yet.
    theirs: BTreeSet<String>,
}

impl Waiting {
    fn is_over(&self, engine: &Engine, bridge: &Bridge, local: &str, now: i64) -> Result<bool, Error> {
        if self.all {
            return Ok(bridge.shared(engine, "profile", local)?.is_some() && !engine.must_read_everything(now)?);
        }
        for space in &self.ours {
            if bridge.shared(engine, "space", space)?.is_some() { return Ok(true); }
        }
        for space in &self.theirs {
            if space_here(engine, bridge, space)?.is_some() { return Ok(true); }
        }
        Ok(false)
    }
}

struct Page {
    id: String,
    archived: i64,
    /// `None`: it stays on this device, or its space isn't in the account yet.
    value: Option<Value>,
}

/// The space's name in this browser, or "" if it was deleted. `None`: it's not here yet.
fn space_here(engine: &Engine, bridge: &Bridge, shared: &str) -> Result<Option<String>, Error> {
    if shared.is_empty() || engine.get(&Key::new("space", "", shared))?.is_some_and(|c| c.deleted) {
        return Ok(Some(String::new()));
    }
    bridge.local(engine, "space", shared)
}

fn read(engine: &Engine, bridge: &Bridge, tabs: &[Value], waiting: &mut Waiting) -> Result<Vec<Page>, Error> {
    let bad = || Error::Broken("invalid archived tab");
    let mut found = Vec::new();
    for tab in tabs {
        let (Some(local), Some(archived), Some(pages)) = (tab["space"].as_str(), tab["archived"].as_i64(), tab["pages"].as_array()) else { return Err(bad()) };
        let space = bridge.shared(engine, "space", local)?;
        if space.is_none() {
            waiting.ours.insert(local.into());
        }
        let group = pages.first().and_then(|p| p["id"].as_str()).ok_or_else(bad)?;
        for (place, page) in pages.iter().enumerate() {
            let (Some(id), Some(url)) = (page["id"].as_str(), page["url"].as_str()) else { return Err(bad()) };
            let value = space.as_ref().filter(|_| page["popup"] != true && shareable(url)).map(|space| {
                let mut value = json!({"url": url, "at": page["at"]});
                for name in ["title", "label"] {
                    if page[name].is_string() { value[name] = page[name].clone(); }
                }
                if !space.is_empty() { value["space"] = json!(space); }
                if pages.len() > 1 {
                    value["split"] = tab["split"].clone();
                    value["share"] = tab["share"].clone();
                    value["with"] = json!(group);
                    value["place"] = json!(place);
                }
                value
            });
            found.push(Page { id: id.into(), archived, value });
        }
    }
    Ok(found)
}

/// One entry of the browser's list, from the records of its pages. `None`: an app that isn't this one wrote something else.
fn entry(mut pages: Vec<&Contents>, space: String) -> Option<Value> {
    pages.sort_by_key(|c| (c.value.as_ref().and_then(|v| v["place"].as_u64()), &c.key.name));
    pages.truncate(4);
    let archived = pages.iter().map(|c| c.time).max()?;
    let first = pages[0].value.as_ref()?;
    let mut tab = json!({"space": space, "archived": archived, "split": first["split"], "share": first["share"]});
    tab["pages"] = pages.iter().map(|c| {
        let v = c.value.as_ref()?;
        Some(json!({"id": c.key.name, "url": v["url"].as_str().filter(|u| shareable(u))?, "title": v["title"], "label": v["label"], "at": v["at"]}))
    }).collect::<Option<Vec<_>>>()?.into();
    Some(tab)
}

/// Compares the browser's saved list with the account. Doing it again changes nothing.
pub fn compare(engine: &mut Engine, bridge: &Bridge, local: &str, tabs: &[Value], now: i64) -> Result<Changes, Error> {
    let mut changes = Changes::default();
    let profile = bridge.shared(engine, "profile", local)?;
    let Some(profile) = profile.filter(|p| !p.is_empty()) else {
        changes.waiting.all = true;
        return Ok(changes);
    };
    if engine.must_read_everything(now)? {
        changes.waiting.all = true;
        return Ok(changes);
    }
    let here = read(engine, bridge, tabs, &mut changes.waiting)?;
    let mut records: BTreeMap<String, Contents> = engine.list_with_deletions(KIND, &profile)?.into_iter().map(|c| (c.key.name.clone(), c)).collect();
    let fresh: BTreeSet<String> = engine.arrived(&[KIND], &profile)?.into_iter().map(|c| c.key.name).collect();
    let cleared = engine.list("visits-deleted", &profile)?;
    let is_cleared = |c: &Contents| visit_deleted(c, &cleared);
    let (server, clock) = (engine.corrected(now)?, engine.corrected(0)?);

    // Something from another device has arrived when the browser's list agrees with it.
    let mut arrived = Vec::new();
    let mut writes: Vec<(&str, Option<Value>, i64, i64)> = Vec::new();
    let mut give = BTreeSet::new();
    let mut names = BTreeSet::new();
    for page in &here {
        names.insert(page.id.as_str());
        let gone = json!({"id": page.id, "archived": page.archived});
        let record = records.get(&page.id);
        let own = page.value.clone().map(|value| Contents::new(Key::new(KIND, &profile, &page.id), page.archived, value));
        // The clock may be wrong here. What is archived in the future by the server's clock isn't archived again.
        let again = record.is_some_and(|r| page.archived > r.time + AGAIN && page.archived <= server);
        match record {
            Some(r) if r.deleted && !again => changes.remove.push(gone),
            Some(r) if !r.deleted && is_cleared(r) => {
                writes.push((&page.id, None, r.time, 0));
                changes.remove.push(gone);
            }
            Some(r) if !r.deleted && !again => {
                if page.archived < r.time {
                    give.insert(page.id.clone());
                } else if fresh.contains(&page.id) {
                    arrived.push(r.clone());
                }
            }
            _ => match own {
                Some(own) if is_cleared(&own) => changes.remove.push(gone),
                Some(own) => writes.push((&page.id, own.value, record.map_or(0, |r| r.time), page.archived)),
                None => {}
            },
        }
    }
    for (id, r) in records.iter().filter(|(id, _)| !names.contains(id.as_str())) {
        if r.deleted {
            if fresh.contains(id) { arrived.push(r.clone()); }
        } else if is_cleared(r) || !fresh.contains(id) {
            writes.push((id, None, r.time, 0));
        } else {
            give.insert(id.clone());
        }
    }

    let removed: BTreeSet<String> = writes.iter().filter(|w| w.1.is_none()).map(|w| w.0.into()).collect();
    engine.together(|engine| {
        for (id, value, base, time) in writes {
            // The time is by the clock of the device that archived it, so that it's the same everywhere.
            engine.recorded(Key::new(KIND, &profile, id), value, Some(base), time - clock, now)?;
        }
        Ok(())
    })?;
    engine.applied(&arrived)?;

    // A Split View is one entry, also if only one of its pages is new here.
    records.retain(|id, r| !r.deleted && !removed.contains(id));
    let with = |c: &Contents| c.value.as_ref().and_then(|v| v["with"].as_str()).unwrap_or(&c.key.name).to_owned();
    let groups: BTreeSet<String> = give.iter().filter_map(|id| records.get(id)).map(with).collect();
    for group in groups {
        let pages: Vec<&Contents> = records.values().filter(|c| with(c) == group).collect();
        let shared = pages[0].value.as_ref().and_then(|v| v["space"].as_str()).unwrap_or_default();
        match space_here(engine, bridge, shared)? {
            Some(space) => changes.add.extend(entry(pages, space)),
            None => { changes.waiting.theirs.insert(shared.into()); }
        }
    }
    Ok(changes)
}

struct Worker {
    sink: Sink,
    port: Port,
    local: String,
    bridge: Option<Bridge>,
    waiting: Waiting,
    /// The browser's list was compared since it was opened, so what it lacks was removed.
    compared: bool,
}

fn clock() -> Result<i64, Error> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error::Broken("clock"))?.as_millis() as i64)
}

impl Worker {
    fn send(&self, value: Value) {
        if self.port.is_open() { self.sink.reply(value); }
    }

    fn wake(&mut self, event: Event, engine: &Engine) -> Result<(), Error> {
        let Some(bridge) = &self.bridge else { return Ok(()) };
        let Some(profile) = bridge.shared(engine, "profile", &self.local)? else { return Ok(()) };
        let new = matches!(event, Event::Arrived) && engine.has_arrived_for(KIND, &profile)?;
        if new || self.waiting.is_over(engine, bridge, &self.local, clock()?)? {
            self.waiting = Waiting::default();
            self.send(json!({"wake": true}));
        }
        Ok(())
    }

    fn run(&mut self, engine: &mut Engine, request: &Value) -> Result<Value, Error> {
        let now = clock()?;
        if self.bridge.is_none() {
            let device = engine.session().device.id.text();
            self.bridge = Some(Bridge::open(engine, &device, &crate::build())?);
        }
        let bridge = self.bridge.as_ref().unwrap();
        let tabs = request["tabs"].as_array().ok_or(Error::Broken("missing archived tabs"))?;
        // Without a file, nobody knows what was in the list. Then nothing was removed, and all of it comes again.
        if !self.compared && request["found"] != true && let Some(profile) = bridge.shared(engine, "profile", &self.local)? {
            engine.arrive_again(KIND, &profile)?;
        }
        let changes = compare(engine, bridge, &self.local, tabs, now)?;
        self.compared |= !changes.waiting.all;
        self.waiting = changes.waiting;
        Ok(json!({"number": request["number"], "add": changes.add, "remove": changes.remove}))
    }
}

/// The archive of one regular profile.
pub struct Archive {
    port: Port,
    worker: Arc<Mutex<Worker>>,
    _listener: Arc<Listener>,
}

pub(crate) unsafe extern "C" fn open(port: &Port, bytes: *const u8, size: usize, sink: Sink) -> *mut Archive {
    let Ok(local) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) }) else { return std::ptr::null_mut() };
    let worker = Arc::new(Mutex::new(Worker {
        sink, port: port.clone(), local: local.into(), bridge: None, waiting: Waiting::default(), compared: false,
    }));
    let weak = Arc::downgrade(&worker);
    let listener: Arc<Listener> = Arc::new(move |event, engine| {
        if let Some(worker) = weak.upgrade() {
            let mut worker = worker.lock().unwrap();
            if let Err(error) = worker.wake(event, engine) { worker.send(json!({"error": format!("{error:?}")})); }
        }
    });
    if !port.watch(Arc::downgrade(&listener)) { return std::ptr::null_mut(); }
    Box::into_raw(Box::new(Archive { port: port.clone(), worker, _listener: listener }))
}

pub(crate) unsafe extern "C" fn submit(archive: &Archive, data: *const u8, size: usize) -> bool {
    let Ok(request) = serde_json::from_slice::<Value>(unsafe { std::slice::from_raw_parts(data, size) }) else { return false };
    let worker = Arc::downgrade(&archive.worker);
    // Nobody waits for an archived tab. Removing one goes at once anyway.
    archive.port.with(When::Soon, move |engine| {
        let Some(worker) = worker.upgrade() else { return };
        let mut worker = worker.lock().unwrap();
        let reply = worker.run(engine, &request).unwrap_or_else(|error| json!({"error": format!("{error:?}")}));
        worker.send(reply);
    })
}

pub(crate) unsafe extern "C" fn release(archive: *mut Archive) { drop(unsafe { Box::from_raw(archive) }); }
