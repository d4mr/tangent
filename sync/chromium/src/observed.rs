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
use crate::archived::{self, Archive};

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
    pub(crate) fn reply(&self, value: Value) {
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
            self.bridge = Some(Bridge::open(engine, &device, &crate::build())?);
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
// turn with Live's one-second burst window and report a missing mapping separately
// from a write failure. The workspace sends the latest list again on join.
unsafe extern "C" fn tabs(port: &Port, data: *const u8, size: usize, sink: Sink) -> bool {
    let Ok(mut request) = serde_json::from_slice::<Value>(unsafe { std::slice::from_raw_parts(data, size) }) else { return false };
    let gate = port.clone();
    port.with(When::AtOnce, move |engine| {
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
            let bridge = Bridge::open(engine, &device, &crate::build())?;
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
    open_archive: unsafe extern "C" fn(&Port, *const u8, usize, Sink) -> *mut Archive,
    submit_archive: unsafe extern "C" fn(&Archive, *const u8, usize) -> bool,
    release_archive: unsafe extern "C" fn(*mut Archive),
}

pub static API: Api = Api {
    open, submit, active, release, tabs, open_archive: archived::open, submit_archive: archived::submit, release_archive: archived::release,
};

#[cfg(test)]
#[path = "../../client/tests/common/memory.rs"]
mod memory;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Entity, Type, types};
    use std::sync::mpsc;
    use std::time::Duration;
    use tangent_sync::crypto::Master;
    use tangent_sync::live::{Line, News, Pace, Socket};
    use tangent_sync::wire::{Answer, Bytes, NoAnswer};
    use tangent_sync::{Choice, Device, Host, Key, Live, Session, Transport, new_id};

    struct Offline(i64);
    impl Transport for Offline {
        fn call(&self, _: &str, _: &str, _: Option<&str>, _: Option<&[u8]>) -> Result<Answer, NoAnswer> { Err(NoAnswer) }
    }
    impl Host for Offline {
        fn now(&self) -> i64 { self.0 }
        fn tell(&self, _: News) {}
        fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> { panic!("offline") }
    }

    fn join(bridge: &mut Bridge, engine: &mut Engine, local: &str, now: i64) -> String {
        let t = Type::Profiles;
        let contents = types::write(t, local, &json!({"title":"Home"})).unwrap();
        let entry = Entity { hash: t.hash(&format!("profile\n{local}")), contents, version: -1, time: now, ..Entity::default() };
        assert!(!bridge.start(engine, "", t, None).unwrap());
        bridge.commit(engine, "", t, vec![entry], now).unwrap();
        bridge.join(engine, &[""], now).unwrap();
        bridge.shared(engine, "profile", local).unwrap().unwrap()
    }

    /// The same account in memory, reached by the engine's thread.
    struct Online(Mutex<memory::Net>, i64);
    impl Transport for Online {
        fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
            self.0.lock().unwrap().call(method, path, credential, body)
        }
    }
    impl Host for Online {
        fn now(&self) -> i64 { self.1 }
        fn tell(&self, _: News) {}
        fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> { panic!("only stopped") }
    }

    #[test]
    fn a_list_reported_right_before_quitting_reaches_another_device() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        let mine = Session { account: Bytes([1; 16]), device: Device::new("here"), master: Master::new(1), old: Vec::new() };
        let choice = Choice { kinds: ["profile", "space", "tabs"].map(String::from).into(), ..Default::default() };
        let other = Session { device: Device::new("there"), ..mine.clone() };
        let mut engine = Engine::open(rusqlite::Connection::open_in_memory().unwrap(), mine, choice.clone()).unwrap();
        let net = memory::Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        net.0.borrow_mut().now = now;
        let device = engine.session().device.id.text();
        let mut bridge = Bridge::open(&mut engine, &device, &crate::build()).unwrap();
        memory::sync(&mut engine, &net, &|| now).unwrap();
        let (local, space) = (new_id(), new_id());
        let home = join(&mut bridge, &mut engine, &local, now);
        let contents = types::write(Type::Spaces, &space, &json!({"title":"Study","profile":local})).unwrap();
        let hash = Type::Spaces.hash(&types::tag(Type::Spaces, &space, &contents));
        bridge.start(&mut engine, "", Type::Spaces, None).unwrap();
        bridge.commit(&mut engine, "", Type::Spaces, vec![Entity { hash, contents, version: -1, time: now, ..Entity::default() }], now).unwrap();
        bridge.join(&mut engine, &[""], now).unwrap();
        let shared = bridge.shared(&engine, "space", &space).unwrap().unwrap();
        // A list was sent a moment ago, so the next one waits for the shared upload.
        let list = |title: &str| vec![json!({"url":"https://example.test/","title":title})];
        assert!(crate::tabs::report(&mut engine, &bridge, &local, &space, list("One"), now).unwrap());
        memory::sync(&mut engine, &net, &|| now).unwrap();

        let host = Arc::new(Online(Mutex::new(net), now));
        let live = Live::paused(engine, host.clone(), Pace::default());
        let port = live.port();
        extern "C" fn reply(_: *mut c_void, _: *const u8, _: usize) {}
        extern "C" fn release(_: *mut c_void) {}
        let request = json!({"profile":local,"space":space,"tabs":list("Two")}).to_string();
        // The account is still busy when the browser quits.
        port.with(When::AtOnce, |_| std::thread::sleep(Duration::from_millis(100)));
        assert!(unsafe { tabs(&port, request.as_ptr(), request.len(), Sink { context: std::ptr::null_mut(), send: reply, release }) });
        port.stop(Duration::from_secs(2));
        drop(live.stop(Duration::from_secs(2)));

        let mut there = Engine::open(rusqlite::Connection::open_in_memory().unwrap(), other, choice).unwrap();
        memory::sync(&mut there, &*host.0.lock().unwrap(), &|| now).unwrap();
        let seen = there.get(&Key::of("tabs", &home, &[&device, &shared])).unwrap().unwrap();
        assert_eq!(seen.value.unwrap()["tabs"], json!(list("Two")));
    }

    #[test]
    #[ignore = "Queued cookie events can reach a replacement profile until profile binding is decided"]
    fn queued_cookie_events_do_not_follow_a_profile_into_another_account_profile() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        let dir = std::env::temp_dir().join(new_id());
        std::fs::create_dir(&dir).unwrap();
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let kinds = KINDS.iter().copied().chain(["profile"]).map(String::from).collect();
        let choice = Choice { kinds, ..Default::default() };
        let mut engine = Engine::open(rusqlite::Connection::open(dir.join("account")).unwrap(), session.clone(), choice.clone()).unwrap();
        let net = memory::Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        net.0.borrow_mut().now = now;
        let mut bridge = Bridge::open(&mut engine, "test", include_str!("../../../TANGENT_VERSION").trim()).unwrap();
        let local = new_id();
        memory::sync(&mut engine, &net, &|| now).unwrap();
        let old = join(&mut bridge, &mut engine, &local, now);
        memory::sync(&mut engine, &net, &|| now).unwrap();

        // The other account profile was also used here. The same last cookie
        // (e.g. a preference) belongs to different sign-in IDs in each profile.
        let new = new_id();
        engine.edit(Key::new("profile", "", &new), json!({"title":"Home"}), now + 1).unwrap();
        let cookie = json!({"domain":"other.test","path":"/","name":"theme","value":"blue"});
        let sites = BTreeMap::from([("other.test".into(), vec![serde_json::from_value(cookie.clone()).unwrap()])]);
        for name in [&old, &new] {
            Jar::new(&mut engine, name).reconcile(&sites, &BTreeSet::new(), now).unwrap();
        }
        let original = engine.list("sign-in-joined", &new).unwrap();
        assert_eq!(original.len(), 1);
        let live = Live::paused(engine, Arc::new(Offline(now)), Pace::default());
        let port = live.port();
        let (send, replies) = mpsc::channel::<Value>();
        extern "C" fn reply(context: *mut c_void, bytes: *const u8, len: usize) {
            let send = unsafe { &*context.cast::<mpsc::Sender<Value>>() };
            let _ = send.send(serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, len) }).unwrap());
        }
        extern "C" fn release(context: *mut c_void) { drop(unsafe { Box::from_raw(context.cast::<mpsc::Sender<Value>>()) }); }
        let sink = Sink { context: Box::into_raw(Box::new(send)).cast(), send: reply, release };
        let channel = unsafe { open(&port, local.as_ptr(), local.len(), sink) };
        assert!(!channel.is_null());
        let channel = unsafe { Box::from_raw(channel) };
        let post = |request: Value| {
            let bytes = request.to_string();
            assert!(unsafe { submit(&channel, bytes.as_ptr(), bytes.len()) });
        };
        let barrier = || {
            post(json!({"blocked":[]}));
            let answer = replies.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(answer["changes"], json!([]), "{answer}");
        };
        barrier();

        // Hold the journal before SQLite, while the account worker is free to rejoin.
        let (resume, wait) = mpsc::channel();
        assert!(port.post_cookie(local.clone(), move |_| wait.recv().unwrap()));
        let login = |value: &str| {
            post(json!({"event":"used","site":"example.test","at":now}));
            post(json!({"event":"cookie","site":"example.test","at":now,"cause":"inserted",
                        "cookie":{"domain":"example.test","path":"/","name":"session","value":value,"http_only":true}}));
        };
        post(json!({"event":"cookie","site":"other.test","cause":"expired_overwrite","at":now,"cookie":cookie}));
        login("old");
        let (before, after) = (old.clone(), new.clone());
        live.with(When::AtOnce, move |engine| {
            engine.delete(Key::new("profile", "", &before), now + 1).unwrap();
            assert_eq!(join(&mut bridge, engine, &local, now + 3), after);
            resume.send(()).unwrap();
        });
        barrier();
        let (send, snapshot) = mpsc::channel();
        let replacement = new.clone();
        live.with(When::AtOnce, move |engine| {
            let counts = KINDS.iter().map(|kind| engine.list(kind, &replacement).unwrap().len()).collect::<Vec<_>>();
            send.send(counts).unwrap();
        });
        // A complete read of the inherited jar cannot donate the old login,
        // either on a new site or as an edit of the replacement's cookie.
        post(json!({"blocked":[], "sites":{
            "other.test":[{"domain":"other.test","path":"/","name":"theme","value":"red"}],
            "inherited.test":[{"domain":"inherited.test","path":"/","name":"visitor","value":"old"}]
        }}));
        let answer = replies.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(answer["changes"], json!([]), "{answer}");
        login("new");
        barrier();
        drop(channel);
        let engine = Engine::open(live.stop(Duration::ZERO), session, choice).unwrap();
        let values = engine.list("cookie", &new).unwrap().into_iter().map(|c| c.value.unwrap()["value"].clone()).collect::<Vec<_>>();
        assert!(engine.list("sign-in", &old).unwrap().is_empty());
        let joined = engine.list("sign-in-joined", &new).unwrap();
        drop(engine);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(snapshot.recv().unwrap(), [1, 0, 1, 0], "replacement cookies, sign-ins, joins, sign-outs");
        assert_eq!(joined, original);
        assert_eq!(values.len(), 2);
        assert!(values.contains(&json!("new")) && values.contains(&json!("blue")));
    }
}
