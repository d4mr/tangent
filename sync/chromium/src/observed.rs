//! The regular profile's network store. One journal queue orders
//! appends and barriers. Only Live may interpret an event or issue a replacement.
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tangent_sync::cookies::{Change, KINDS, Writer};
use tangent_sync::live::{Event, Listener, Port, When};
use tangent_sync::{Cookie, Engine, Error, Jar};

use crate::Bridge;

#[repr(C)]
pub struct Sink {
    context: *mut c_void,
    send: extern "C" fn(*mut c_void, *const u8, usize),
    release: extern "C" fn(*mut c_void),
}

// The native callback only posts a copy to its owner sequence.
unsafe impl Send for Sink {}
impl Drop for Sink {
    fn drop(&mut self) { (self.release)(self.context); }
}

impl Sink {
    fn reply(&self, value: Value) {
        let data = value.to_string();
        (self.send)(self.context, data.as_ptr(), data.len());
    }
}

struct Worker {
    sink: Sink,
    port: Port,
    local: String,
    bridge: Option<Bridge>,
    profile: Option<String>,
    waiting: bool,
    incoming: bool,
    occupied: BTreeSet<String>,
}

impl Worker {
    fn send(&self, value: Value) {
        if self.port.is_open() {
            self.sink.reply(value);
        }
    }

    fn wake(&mut self, event: Event, engine: &Engine) -> Result<(), Error> {
        let ready = match event {
            Event::WorkFinished if self.waiting && self.profile.is_none() => {
                let Some(bridge) = &self.bridge else { return Ok(()) };
                bridge.shared(engine, "profile", &self.local)?.is_some()
            }
            Event::StepSucceeded if self.waiting => true,
            Event::Arrived => {
                let Some(profile) = &self.profile else { return Ok(()) };
                let mut found = false;
                for kind in KINDS { found |= engine.has_arrived_for(kind, profile)?; }
                found
            }
            _ => false,
        };
        if ready {
            self.waiting = false;
            self.incoming = true;
            self.send(json!({"wake":true}));
        }
        Ok(())
    }

    fn run(&mut self, engine: &mut Engine, mut request: Value, through: i64) -> Result<Value, Error> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error::Broken("clock"))?.as_millis() as i64;
        if self.bridge.is_none() {
            let device = engine.session().device.id.text();
            self.bridge = Some(Bridge::open(engine, &device, include_str!("../../../TANGENT_VERSION").trim())?);
        }
        let bridge = self.bridge.as_ref().unwrap();
        self.profile = bridge.shared(engine, "profile", &self.local)?;
        self.waiting = self.profile.is_none() || engine.must_read_everything(now)?;
        if self.waiting { return Ok(json!({"waiting":true})); }
        let profile = self.profile.as_deref().unwrap();
        let mut jar = Jar::new(engine, profile);
        if let Some(done) = request.get_mut("done") {
            let changes: Vec<Change> = serde_json::from_value(done.take()).map_err(|_| Error::Broken("cookie confirmations"))?;
            for change in changes {
                jar.confirm(&change, now)?;
                if change.clear && change.set.is_empty() { self.occupied.remove(&change.site); }
                if !change.set.is_empty() { self.occupied.insert(change.site); }
            }
            return Ok(json!({"confirmed":true}));
        }
        let blocked: BTreeSet<String> = serde_json::from_value(request["blocked"].take()).map_err(|_| Error::Broken("cookie policy"))?;
        let touched = jar.replay(&self.local, through, &blocked)?;
        if let Some(sites) = request.get_mut("sites") {
            let sites: BTreeMap<String, Vec<Cookie>> = serde_json::from_value(sites.take()).map_err(|_| Error::Broken("cookie inventory"))?;
            jar.reconcile(&sites, &blocked, now)?;
            self.incoming = true;
            self.occupied = sites.keys().cloned().collect();
        } else {
            for site in touched {
                jar.settle(&site, now)?;
                if jar.occupied(&site)? { self.occupied.insert(site); } else { self.occupied.remove(&site); }
            }
        }
        // A local renewal only needs its own inventory. Keep the incoming
        // pass pending until every change is confirmed, even on a retry.
        let changes = if self.incoming {
            jar.changes_except(&|s| self.occupied.contains(s), &blocked, now)?
        } else {
            Vec::new()
        };
        self.incoming = !changes.is_empty();
        // The native owner shows these sites under its own profile title.
        let mut paused = Jar::paused(engine)?;
        paused.retain(|(owner, _)| owner == profile);
        Ok(json!({"changes":changes, "paused":paused}))
    }
}

pub struct Channel {
    port: Port,
    worker: Arc<Mutex<Worker>>,
    _listener: Arc<Listener>,
    local: String,
    failed: Arc<AtomicBool>,
}

unsafe extern "C" fn open(port: &Port, bytes: *const u8, size: usize, sink: Sink) -> *mut Channel {
    let Ok(local) = std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, size) }) else { return std::ptr::null_mut() };
    let worker = Arc::new(Mutex::new(Worker {
        sink, port: port.clone(), local: local.into(), bridge: None, profile: None, waiting: false, incoming: true, occupied: BTreeSet::new(),
    }));
    let weak = Arc::downgrade(&worker);
    let listener: Arc<Listener> = Arc::new(move |event, engine| {
        if let Some(worker) = weak.upgrade() {
            let mut worker = worker.lock().unwrap();
            if let Err(error) = worker.wake(event, engine) { worker.send(json!({"error":format!("{error:?}")})); }
        }
    });
    if !port.watch(Arc::downgrade(&listener)) { return std::ptr::null_mut(); }
    Box::into_raw(Box::new(Channel { port: port.clone(), worker, _listener: listener, local: local.into(), failed: Arc::default() }))
}

// A barrier captures exactly its prefix, even if Live is still busy when
// subsequent events reach SQLite. Only appends survive channel teardown.
fn journal(writer: &Writer, data: &[u8]) -> Result<Option<(Value, i64)>, Error> {
    let invalid = || Error::Broken("invalid cookie request");
    let request: Value = serde_json::from_slice(data).map_err(|_| invalid())?;
    if request.get("event").is_none() {
        return Ok(Some((request, writer.through()?)));
    }
    let site = request["site"].as_str().ok_or_else(invalid)?.to_owned();
    let at = request["at"].as_i64().ok_or_else(invalid)?;
    writer.append(site, serde_json::from_value(request).map_err(|_| invalid())?, at)?;
    Ok(None)
}

unsafe extern "C" fn submit(channel: &Channel, data: *const u8, size: usize) -> bool {
    let data = unsafe { std::slice::from_raw_parts(data, size) }.to_vec();
    let worker = Arc::downgrade(&channel.worker);
    let failed = channel.failed.clone();
    let port = channel.port.clone();
    channel.port.post_cookie(channel.local.clone(), move |writer| {
        if failed.load(Ordering::Relaxed) { return; }
        let (request, through) = match writer.and_then(|writer| journal(writer, &data)) {
            Ok(None) => return,
            Ok(Some(barrier)) => barrier,
            Err(_) => {
                failed.store(true, Ordering::Relaxed);
                if let Some(worker) = worker.upgrade() {
                    worker.lock().unwrap().send(json!({"error":"cookie journal failed"}));
                }
                return;
            }
        };
        port.with(When::AtOnce, move |engine| {
            let Some(worker) = worker.upgrade() else { return };
            let mut worker = worker.lock().unwrap();
            if !worker.port.is_open() { return; }
            let result = worker.run(engine, request, through).unwrap_or_else(|error| json!({"error":format!("{error:?}")}));
            worker.send(result);
        });
    })
}

extern "C" fn active(channel: &Channel) -> bool { channel.port.is_open() }
unsafe extern "C" fn release(channel: *mut Channel) { drop(unsafe { Box::from_raw(channel) }); }

// A tab report is replaceable and has no incoming stream. Submit the whole
// turn with Live's ordinary pacing and report a missing mapping separately
// from a write failure. The workspace sends the latest list again on join.
unsafe extern "C" fn tabs(port: &Port, data: *const u8, size: usize, sink: Sink) -> bool {
    let Ok(mut request) = serde_json::from_slice::<Value>(unsafe { std::slice::from_raw_parts(data, size) }) else { return false };
    let gate = port.clone();
    port.with(When::Soon, move |engine| {
        if !gate.is_open() && !gate.draining() { return; }
        let mut run = || -> Result<bool, Error> {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error::Broken("clock"))?.as_millis() as i64;
            if request["catalog"] == true {
                crate::tabs::retire(engine, now)?;
                return Ok(true);
            }
            let Some(Value::Array(pages)) = request.get_mut("tabs").map(Value::take) else { return Err(Error::Broken("missing tabs")) };
            let (Some(local), Some(space)) = (request["profile"].as_str(), request["space"].as_str()) else { return Err(Error::Broken("missing tab owner")) };
            let device = engine.session().device.id.text();
            let bridge = Bridge::open(engine, &device, include_str!("../../../TANGENT_VERSION").trim())?;
            crate::tabs::report(engine, &bridge, local, space, pages, now)
        };
        let reply = match run() {
            Ok(ready) => json!({"waiting":!ready}),
            Err(error) => json!({"error":format!("{error:?}")}),
        };
        if gate.is_open() { sink.reply(reply); }
    })
}

/// The native owner borrows all slices for one call, transfers its posting
/// callback on open (including failure), and releases each live handle once.
#[repr(C)]
pub struct Api {
    open: unsafe extern "C" fn(&Port, *const u8, usize, Sink) -> *mut Channel,
    submit: unsafe extern "C" fn(&Channel, *const u8, usize) -> bool,
    active: extern "C" fn(&Channel) -> bool,
    release: unsafe extern "C" fn(*mut Channel),
    tabs: unsafe extern "C" fn(&Port, *const u8, usize, Sink) -> bool,
}

pub static API: Api = Api { open, submit, active, release, tabs };
