//! Native test fixture. Only the account server is in memory.
#[path = "../../client/tests/common/memory.rs"]
mod memory;

use memory::{Net, START};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Session};
use tangent_sync_chromium::{Bridge, Entity, Message, Type, types};

const PROFILE: &str = "10000000-0000-4000-8000-000000000001";

/// The account has them already, so joining keeps these IDs.
fn join(engine: &mut Engine, bridge: &mut Bridge, server: &dyn Transport, profiles: &[(&str, &str)], now: &dyn Fn() -> i64) {
    for (id, title) in profiles {
        engine.edit(Key::new("profile", "", id), json!({"title":title}), now()).unwrap();
    }
    memory::sync(engine, server, now).unwrap();
    let own = profiles.iter().map(|(id, title)| (*id, json!({"title":title}))).collect();
    record(engine, bridge, Type::Profiles, own, now());
    memory::sync(engine, server, now).unwrap();
}

/// A browser's list of spaces or profiles starts where it was stopped. Returns `None` if it starts over.
fn resume(engine: &mut Engine, bridge: &mut Bridge, t: Type) -> Option<i64> {
    let stored = engine.db().query_row("SELECT number FROM app_told WHERE profile = '' AND part = ?", [t.part()], |r| r.get(0)).ok();
    if bridge.start(engine, "", t, stored).unwrap() { stored } else { None }
}

/// What a browser's list of spaces or profiles does when some were made or edited.
fn record(engine: &mut Engine, bridge: &mut Bridge, t: Type, entries: Vec<(&str, Value)>, now: i64) {
    let stored = resume(engine, bridge, t);
    let changes: Vec<Entity> = entries.into_iter().map(|(id, value)| {
        let mut contents = Message::default();
        contents.add(1, &format!("{}\n{id}", t.part())[..]);
        contents.add(2, &value.to_string()[..]);
        let hash = t.hash(&types::tag(t, id, &contents));
        // A browser's store keeps the number that each entry was last confirmed or given with.
        let version = engine.db().query_row("SELECT max(version) FROM app_bases WHERE profile = '' AND part = ? AND local = ?", [t.part(), &hash], |r| r.get::<_, Option<i64>>(0)).unwrap();
        Entity { hash, contents, version: version.unwrap_or(-1), time: now, ..Entity::default() }
    }).collect();
    bridge.commit(engine, "", t, changes, now).unwrap();
    if stored.is_none() {
        bridge.join(engine, &[""], now).unwrap();
    }
    bridge.updates(engine, "", t).unwrap();
}

fn account() -> (Engine, Bridge, Net) {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [2; 32]), old: Vec::new() };
    let choice = Choice { kinds: ["profile", "password"].map(String::from).into(), ..Default::default() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
    let mut bridge = Bridge::open(&mut engine, "test", "1").unwrap();
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    memory::sync(&mut engine, &net, &|| START).unwrap();
    join(&mut engine, &mut bridge, &net, &[(PROFILE, "Home")], &|| START);
    (engine, bridge, net)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_join(data: *const u8, size: usize) -> bool {
    let (mut engine, mut bridge, _net) = account();
    let t = Type::Passwords;
    let contents = Message::read(unsafe { std::slice::from_raw_parts(data, size) }).unwrap();
    let change = Entity { hash: "login".into(), contents, version: -1, ..Entity::default() };
    assert!(!bridge.start(&mut engine, PROFILE, t, None).unwrap());
    bridge.commit(&mut engine, PROFILE, t, vec![change], START).unwrap();
    bridge.join(&mut engine, &[PROFILE], START).unwrap();
    engine.list("password", PROFILE).unwrap().len() == 1
}

use std::ffi::{CStr, c_char};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc::channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tangent_sync::live::{Event, Line, Listener, News, Pace, Port, Socket, When};
use tangent_sync::wire::{Answer, NoAnswer};
use tangent_sync::{Host, Key, Live, Transport};

const SECOND: &str = "10000000-0000-4000-8000-000000000002";
const LOGIN: &str = "https://a.example/\nhttps://a.example/login\nuser\n\n";

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

struct Server(Mutex<Net>);
impl Transport for Server {
    fn call(&self, method: &str, path: &str, auth: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let net = self.0.lock().unwrap();
        net.0.borrow_mut().now = now();
        net.call(method, path, auth, body)
    }
}

struct Quiet;
impl Socket for Quiet {
    fn send(&mut self, _: &str) {}
}

impl Host for Server {
    fn now(&self) -> i64 { now() }
    fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> { Box::new(Quiet) }
    fn tell(&self, _: News) {}
}

struct Fixture {
    seed_profiles: bool,
    session: Session,
    server: Arc<Server>,
    path: PathBuf,
    live: Option<Live>,
    port: Option<Port>,
}

fn choice() -> Choice {
    Choice { kinds: ["profile", "space", "item", "password", "cookie", "sign-in", "sign-in-joined", "sign-in-ended", "tabs", "archived", "form", "address", "card", "iban", "visit", "visits-deleted", "setting", "site-setting", "permission", "extension-data", "word", "search", "extension", "extension-sites"].map(String::from).into(), ..Default::default() }
}

impl Fixture {
    fn start(&mut self) {
        let db = Connection::open(&self.path).unwrap();
        let mut engine = Engine::open(db, self.session.clone(), choice()).unwrap();
        let mut bridge = Bridge::open(&mut engine, &self.session.device.id.text(), include_str!("../../../TANGENT_VERSION").trim()).unwrap();
        memory::sync(&mut engine, &*self.server, &now).unwrap();
        if self.seed_profiles && !bridge.joined(&engine, "", "profile").unwrap() {
            join(&mut engine, &mut bridge, &*self.server, &[(PROFILE, "Home"), (SECOND, "Work")], &now);
        }
        for t in [Type::Profiles, Type::Spaces] {
            if self.seed_profiles && bridge.joined(&engine, "", t.part()).unwrap() {
                resume(&mut engine, &mut bridge, t);
            }
        }
        let pace = Pace { retry: Duration::from_millis(30), at_once: Duration::from_millis(10), ..Pace::default() };
        let live = Live::start(engine, self.server.clone(), pace);
        self.port = Some(live.port());
        self.live = Some(live);
    }

    fn stop(&mut self) {
        if let Some(live) = self.live.take() {
            drop(live.stop(Duration::ZERO));
        }
        self.port = None;
    }

    // Only the test driver waits, to put an interruption at an exact boundary.
    fn inspect<T: Send + 'static>(&self, work: impl FnOnce(&mut Engine) -> T + Send + 'static) -> T {
        let (send, receive) = channel();
        assert!(self.port.as_ref().unwrap().with(When::AtOnce, move |engine| send.send(work(engine)).unwrap()));
        receive.recv_timeout(Duration::from_secs(5)).unwrap()
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_new(path: *const c_char) -> *mut Fixture {
    unsafe { new_fixture(path, true) }
}

// Let the native profile processor perform the first join. Reopening the
// account must never seed a profile that was removed before the interruption.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_catalog(path: *const c_char) -> *mut Fixture {
    unsafe { new_fixture(path, false) }
}

unsafe fn new_fixture(path: *const c_char, seed_profiles: bool) -> *mut Fixture {
    let path = PathBuf::from(unsafe { CStr::from_ptr(path) }.to_str().unwrap());
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [2; 32]), old: Vec::new() };
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut fixture = Box::new(Fixture { seed_profiles, session, server: Arc::new(Server(Mutex::new(net))), path, live: None, port: None });
    fixture.start();
    Box::into_raw(fixture)
}

// Send the reason for each potential notification to the same native queue
// as the channel. Registration order lets the test attribute a Ready even
// if network and processor work interleave on the worker.
struct Observer {
    context: usize,
    send: extern "C" fn(usize, bool),
    release: extern "C" fn(usize),
}

impl Observer {
    // Capture the owner in the listener. Capturing just the two Copy fields
    // would release the native callback when sync_test_watch_work returns.
    fn notify(&self, event: Event) {
        (self.send)(self.context, matches!(event, Event::WorkFinished));
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        (self.release)(self.context);
    }
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_watch_work(test: &Fixture, context: usize, send: extern "C" fn(usize, bool), release: extern "C" fn(usize)) -> *mut Arc<Listener> {
    let observer = Observer { context, send, release };
    let listener: Arc<Listener> = Arc::new(move |event, _| observer.notify(event));
    assert!(test.port.as_ref().unwrap().watch(Arc::downgrade(&listener)));
    Box::into_raw(Box::new(listener))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_drop_watch(watch: *mut Arc<Listener>) {
    drop(unsafe { Box::from_raw(watch) });
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_port(test: &Fixture) -> &Port {
    test.port.as_ref().unwrap()
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_restart(test: &mut Fixture, empty: bool) {
    test.stop();
    if empty {
        std::fs::remove_file(&test.path).unwrap();
    }
    test.start();
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_drop(test: *mut Fixture) {
    unsafe { Box::from_raw(test) }.stop();
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_fault(test: &Fixture, fail: bool) {
    test.inspect(move |engine| {
        engine.db().execute_batch(if fail {
            "CREATE TEMP TRIGGER fail_commit BEFORE UPDATE OF number ON app_number BEGIN SELECT RAISE(FAIL,'test write failure'); END"
        } else {
            "DROP TRIGGER fail_commit"
        }).unwrap();
    });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_has(test: &Fixture, second: bool, password: *const c_char) -> bool {
    let expected = (!password.is_null()).then(|| unsafe { CStr::from_ptr(password) }.to_str().unwrap().to_owned());
    test.inspect(move |engine| {
        let profile = if second { SECOND } else { PROFILE };
        let entries = engine.list("password", profile).unwrap();
        let mut values = entries.iter().filter_map(|c| c.value.as_ref());
        let matches = match expected {
            Some(text) => values.next().is_some_and(|v| v["password"] == text),
            None => true,
        };
        matches && values.next().is_none()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_profile_joined(test: &Fixture, profile: *const c_char) -> bool {
    let profile = unsafe { CStr::from_ptr(profile) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| {
        engine.db().query_row("SELECT EXISTS(SELECT 1 FROM app_joined WHERE profile = ?)", [profile], |r| r.get::<_, bool>(0)).unwrap()
    })
}

// A profile joined by the native recorder has an account ID of its own.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_profile_password(test: &Fixture, profile: *const c_char, password: *const c_char) -> bool {
    let profile = unsafe { CStr::from_ptr(profile) }.to_str().unwrap().to_owned();
    let password = unsafe { CStr::from_ptr(password) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| {
        let entries = engine.list("password", &profile).unwrap();
        matches!(entries.as_slice(), [entry] if entry.value.as_ref().is_some_and(|v| v["password"] == password))
    })
}

// A deleted catalog row and the recoverable local edit have the same account ID.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_lost_title(test: &Fixture, kind: *const c_char, name: *const c_char, title: *const c_char) -> bool {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    let name = unsafe { CStr::from_ptr(name) }.to_str().unwrap().to_owned();
    let title = unsafe { CStr::from_ptr(title) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| {
        let key = Key::new(&kind, "", &name);
        engine.get(&key).unwrap().is_some_and(|c| c.deleted)
            && matches!(engine.lost_edits().unwrap().as_slice(), [edit] if edit.key == key
                && edit.value.as_ref().is_some_and(|v| v["title"] == title))
    })
}

// A later edit belongs in recoverable local history, never in a deleted
// account profile. Check the exact login and its original shared profile.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_lost_password(test: &Fixture, profile: *const c_char, password: *const c_char) -> bool {
    let profile = unsafe { CStr::from_ptr(profile) }.to_str().unwrap().to_owned();
    let password = unsafe { CStr::from_ptr(password) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| {
        let lost = engine.lost_edits().unwrap();
        matches!(lost.as_slice(), [entry] if entry.key == Key::new("password", &profile, LOGIN)
            && entry.value.as_ref().is_some_and(|v| v["password"] == password))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_remote(test: &Fixture, password: *const c_char) {
    let value = (!password.is_null()).then(|| {
        let password = unsafe { CStr::from_ptr(password) }.to_str().unwrap();
        json!({"password":password, "added":1_500_000_000_000_i64})
    });
    remote(test, Key::new("password", PROFILE, LOGIN), value);
}

fn remote(test: &Fixture, key: Key, value: Option<serde_json::Value>) {
    let server = &*test.server;
    test.inspect({
        let server = test.server.clone();
        move |engine| memory::sync(engine, &*server, &now).unwrap()
    });
    let session = Session { device: Device::new("other"), ..test.session.clone() };
    let mut other = Engine::open(Connection::open_in_memory().unwrap(), session, choice()).unwrap();
    memory::sync(&mut other, server, &now).unwrap();
    match value {
        Some(value) => other.replace(key, value, now()).unwrap(),
        None => other.delete(key, now()).unwrap(),
    }
    memory::sync(&mut other, server, &now).unwrap();
    test.live.as_ref().unwrap().wake();
}

// A second native processor can join the same account with its own files.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_peer(test: &Fixture, path: *const c_char) -> *mut Fixture {
    let path = PathBuf::from(unsafe { CStr::from_ptr(path) }.to_str().unwrap());
    let session = Session { device: Device::new("peer"), ..test.session.clone() };
    let mut peer = Box::new(Fixture { seed_profiles: test.seed_profiles, session, server: test.server.clone(), path, live: None, port: None });
    peer.start();
    Box::into_raw(peer)
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_flush(test: &Fixture) {
    let server = test.server.clone();
    test.inspect(move |engine| memory::sync(engine, &*server, &now).unwrap());
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_change(test: &Fixture, kind: *const c_char, name: *const c_char, value: *const c_char) {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap();
    let name = unsafe { CStr::from_ptr(name) }.to_str().unwrap();
    let value = (!value.is_null()).then(|| serde_json::from_slice(unsafe { CStr::from_ptr(value) }.to_bytes()).unwrap());
    remote(test, Key::new(kind, scope(kind), name), value);
}

// A payment can have different IDs in each browser and the account. Return
// the account ID only if there is exactly one live record of the given kind.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_payment_name(test: &Fixture, second: bool, kind: *const c_char, output: *mut u8, capacity: usize) -> bool {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    let name = test.inspect(move |engine| {
        let rows = engine.list(&kind, if second { SECOND } else { PROFILE }).unwrap();
        match rows.as_slice() {
            [row] if row.value.is_some() => Some(row.key.name.clone()),
            _ => None,
        }
    });
    let Some(name) = name.filter(|n| n.len() == capacity) else { return false };
    // SAFETY: the caller provides a writable buffer of exactly capacity bytes.
    unsafe { std::ptr::copy_nonoverlapping(name.as_ptr(), output, capacity) };
    true
}

// Resolve the account identity independently of the browser's local GUID.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_search_name(test: &Fixture, keyword: *const c_char, url: *const c_char, output: *mut u8, size: usize) -> bool {
    let keyword = unsafe { CStr::from_ptr(keyword) }.to_str().unwrap().to_owned();
    let url = unsafe { CStr::from_ptr(url) }.to_str().unwrap().to_owned();
    let id = test.inspect(move |engine| {
        let rows = engine.list("search", PROFILE).unwrap();
        let mut matches = rows.iter().filter(|e| e.value.as_ref().is_some_and(|v| v["keyword"] == keyword && v["url"] == url));
        let id = matches.next()?.key.name.clone();
        matches.next().is_none().then_some(id)
    });
    let Some(id) = id.filter(|id| id.len() == size) else { return false };
    // SAFETY: caller supplies a writable buffer of exactly size bytes.
    unsafe { std::ptr::copy_nonoverlapping(id.as_ptr(), output, size) };
    true
}

// Resolve a unique test title independently of the browser's local UUID.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_catalog_id(test: &Fixture, kind: *const c_char, title: *const c_char, out: *mut u8, size: usize) -> bool {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    let title = unsafe { CStr::from_ptr(title) }.to_str().unwrap().to_owned();
    let id = test.inspect(move |engine| {
        let entries = engine.list(&kind, "").unwrap();
        let mut found = entries.iter().filter(|row| row.value.as_ref().is_some_and(|v| v["title"] == title));
        let id = found.next()?.key.name.clone();
        found.next().is_none().then_some(id)
    });
    let Some(id) = id.filter(|s| s.len() == size) else { return false };
    // SAFETY: caller supplies size writable bytes.
    unsafe { std::ptr::copy_nonoverlapping(id.as_ptr(), out, size) };
    true
}

// Check a named entry even when a join produces several entries of one kind.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_entry(test: &Fixture, kind: *const c_char, name: *const c_char, expected: *const c_char) -> bool {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    let name = unsafe { CStr::from_ptr(name) }.to_str().unwrap().to_owned();
    let expected = (!expected.is_null()).then(|| serde_json::from_slice::<serde_json::Value>(unsafe { CStr::from_ptr(expected) }.to_bytes()).unwrap());
    test.inspect(move |engine| {
        let entries = engine.list(&kind, scope(&kind)).unwrap();
        let value = entries.iter().find(|row| row.key.name == name).and_then(|row| row.value.as_ref());
        match (value, expected.as_ref()) {
            (Some(actual), Some(serde_json::Value::Object(fields))) => fields.iter().all(|(k, v)| actual.get(k) == Some(v)),
            _ => value == expected.as_ref(),
        }
    })
}

// Check cardinality, identity and the requested fields in the engine itself.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_record(test: &Fixture, second: bool, kind: *const c_char, name: *const c_char, fields: *const c_char) -> bool {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    let name = unsafe { CStr::from_ptr(name) }.to_str().unwrap().to_owned();
    let fields = (!fields.is_null()).then(|| serde_json::from_slice::<serde_json::Map<_, _>>(unsafe { CStr::from_ptr(fields) }.to_bytes()).unwrap());
    test.inspect(move |engine| {
        let rows = engine.list(&kind, if second { SECOND } else { PROFILE }).unwrap();
        match (rows.as_slice(), fields) {
            ([], None) => true,
            ([row], Some(fields)) => row.key.name == name && row.value.as_ref().is_some_and(|v| fields.iter().all(|(k, want)| v.get(k) == Some(want))),
            _ => false,
        }
    })
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_api() -> *const tangent_sync_chromium::connection::Api {
    &tangent_sync_chromium::connection::API
}

#[unsafe(no_mangle)]
extern "C" fn tangent_sync_api() -> *const tangent_sync_chromium::connection::Api {
    &tangent_sync_chromium::connection::API
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_device(test: &Fixture, output: *mut u8, capacity: usize) -> usize {
    let id = test.session.device.id.text();
    if id.len() <= capacity {
        unsafe { std::ptr::copy_nonoverlapping(id.as_ptr(), output, id.len()) };
    }
    id.len()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_count(test: &Fixture, kind: *const c_char) -> usize {
    let kind = unsafe { CStr::from_ptr(kind) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| engine.list(&kind, scope(&kind)).unwrap().len())
}

// Exercise both translations used for routing, including the protocol aliases.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_pref_store(name: *const c_char, value: *const c_char) -> u32 {
    let mut message = Message::default();
    message.add(1, unsafe { CStr::from_ptr(name) }.to_str().unwrap());
    message.add(2, unsafe { CStr::from_ptr(value) }.to_str().unwrap());
    let t = Type::Preferences;
    let Some(record) = tangent_sync_chromium::types::name(t, &message, "") else { return 0 };
    if t.holds(&t.key(PROFILE, &record)) { t as u32 } else { Type::ProtectedPreferences as u32 }
}

fn scope(kind: &str) -> &'static str {
    if matches!(kind, "item" | "space" | "profile") { "" } else { PROFILE }
}

// Join the parent before starting a bookmark processor. Each device can
// have a different local ID for the same space. Said again, it was edited.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_space(test: &Fixture, local: *const c_char, second: bool) {
    let local = unsafe { CStr::from_ptr(local) }.to_str().unwrap().to_owned();
    test.inspect(move |engine| {
        let device = engine.session().device.id.text();
        let mut bridge = Bridge::open(engine, &device, include_str!("../../../TANGENT_VERSION").trim()).unwrap();
        let home = if second { SECOND } else { PROFILE };
        record(engine, &mut bridge, Type::Spaces, vec![(&local, json!({"title":"Reading", "profile":home}))], now());
    });
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_observed_api() -> *const tangent_sync_chromium::observed::Api {
    &tangent_sync_chromium::observed::API
}

/// Take the same SQLite write lock as an account transaction, independently
/// of the listener and Live. Return only once the lock is held.
#[unsafe(no_mangle)]
extern "C" fn sync_test_hold_cookie_write_lock(test: &Fixture) {
    let db = Connection::open(&test.path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        db.execute_batch("ROLLBACK").unwrap();
    });
}

#[unsafe(no_mangle)]
extern "C" fn sync_test_reject_cookie_append(test: &Fixture) {
    Connection::open(&test.path).unwrap().execute_batch(
        "CREATE TRIGGER reject_append BEFORE INSERT ON cookie_events
         BEGIN SELECT RAISE(ABORT, 'journal unavailable'); END;"
    ).unwrap();
}

// Check the version and position the native target tracker actually holds, before any target commit.
#[unsafe(no_mangle)]
unsafe extern "C" fn sync_test_copy_base(test: &Fixture, profile: *const c_char, data: *const u8, len: usize, title: *const c_char) -> bool {
    let profile = unsafe { CStr::from_ptr(profile) }.to_str().unwrap().to_owned();
    let title = unsafe { CStr::from_ptr(title) }.to_str().unwrap().to_owned();
    let row = Message::read(unsafe { std::slice::from_raw_parts(data, len) }).unwrap();
    test.inspect(move |engine| {
        let position = tangent_sync_chromium::position::read(&row.message(11).unwrap()).unwrap();
        engine.db().query_row("SELECT digest FROM app_bases WHERE profile=? AND part='item' AND local=? AND version=?",
            rusqlite::params![profile, row.text(1).unwrap(), row.number(6).unwrap_or(-1)], |r| r.get::<_, Vec<u8>>(0))
            .is_ok_and(|d| types::says(engine, &d, "title", &json!(title)) && types::says(engine, &d, "order", &json!(position)))
    })
}
