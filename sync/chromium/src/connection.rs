//! One subscription to one processor. The caller owns the handle and submits
//! one request at a time. Only Live's thread takes the worker lock, including
//! on arrival. Retiring the handle never waits for storage or a callback.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tangent_sync::live::{Event, Listener, Port, When};
use tangent_sync::{Engine, Error};

use crate::bridge::in_order;
use crate::{Bridge, Entity, Message, Type};

#[repr(C)]
pub struct Bytes {
    data: *const u8,
    len: usize,
}

impl Bytes {
    fn from(data: &[u8]) -> Self {
        Self { data: data.as_ptr(), len: data.len() }
    }

    unsafe fn copy(&self) -> Vec<u8> {
        if self.len == 0 { return Vec::new(); }
        unsafe { std::slice::from_raw_parts(self.data, self.len) }.to_vec()
    }
}

#[repr(u32)]
enum Reply {
    Ready,
    Resume,
    First,
    Committed,
    Updates,
    Failed,
    Waiting,
    Fatal,
    List,
    Listed,
    Folders,
}

#[repr(C)]
pub struct Sink {
    context: *mut c_void,
    send: extern "C" fn(*mut c_void, Reply, i64, *const Bytes, usize),
    release: extern "C" fn(*mut c_void),
}

// The native sink only posts to its owning sequence. Its release is thread-safe.
unsafe impl Send for Sink {}

impl Drop for Sink {
    fn drop(&mut self) {
        (self.release)(self.context);
    }
}

struct Worker {
    port: Port,
    profile: String,
    kind: Type,
    bridge: Option<Bridge>,
    sink: Sink,
    owed: bool,
    awaiting_profile: bool,
    failures: u32,
}

enum Request {
    Start(Option<i64>),
    Commit(Vec<Vec<u8>>),
    Page(i64, Vec<Vec<u8>>),
    Updates(Vec<Vec<u8>>),
}

impl Worker {
    fn send(&self, reply: Reply, number: i64, data: Vec<Vec<u8>>) {
        let slices: Vec<_> = data.iter().map(|v| Bytes::from(v)).collect();
        if self.port.is_open() {
            (self.sink.send)(self.sink.context, reply, number, slices.as_ptr(), slices.len());
        }
    }

    fn event(&mut self, event: Event, engine: &Engine) {
        match self.wakes(event, engine) {
            Ok(true) => self.send(Reply::Ready, 0, vec![]),
            Ok(false) => {}
            Err(error) => self.send(Reply::Fatal, 0, vec![format!("{error:?}").into_bytes()]),
        }
    }

    fn wakes(&mut self, event: Event, engine: &Engine) -> Result<bool, Error> {
        let Some(bridge) = &mut self.bridge else { return Ok(false) };
        match event {
            Event::WorkFinished if self.awaiting_profile => {
                self.awaiting_profile = bridge.waits(engine, &self.profile, self.kind)?;
                Ok(!self.awaiting_profile)
            }
            Event::WorkFinished if bridge.moved(engine, &self.profile, self.kind)? => Ok(true),
            Event::StepSucceeded if self.owed => {
                self.owed = false;
                Ok(true)
            }
            Event::WorkFinished if self.kind == Type::Bookmarks => bridge.spaces_changed(engine, &self.profile),
            // Addresses, search engines and profiles have connections of their own. What comes there can change a card, which engine is the default
            // or where a space belongs.
            Event::WorkFinished if !matches!(self.kind, Type::Payments | Type::Preferences | Type::Spaces) => Ok(false),
            Event::Arrived | Event::WorkFinished if !self.owed => bridge.has_arrived(engine, &self.profile, self.kind),
            _ => Ok(false),
        }
    }

    fn run(&mut self, engine: &mut Engine, request: Request) -> Result<(), Error> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error::Broken("clock"))?.as_millis() as i64;
        let (profile, kind) = (&self.profile, self.kind);
        let encode = |entities: Vec<Entity>| entities.into_iter().map(|e| e.write(kind).write()).collect();
        if let Request::Start(stored) = request {
            let device = engine.session().device.id.text();
            let mut bridge = Bridge::open(engine, &device, &crate::build())?;
            let resume = bridge.start(engine, profile, kind, stored)?;
            let first = if resume { vec![] } else { encode(bridge.first(kind)) };
            self.bridge = Some(bridge);
            self.send(if resume { Reply::Resume } else { Reply::First }, 0, first);
            return Ok(());
        }
        let bridge = self.bridge.as_mut().ok_or(Error::Broken("start the processor first"))?;
        if bridge.moved(engine, profile, kind)? {
            bridge.start(engine, profile, kind, None)?;
            let first = encode(bridge.first(kind));
            self.send(Reply::First, 0, first);
            return Ok(());
        }
        match request {
            Request::Start(_) => unreachable!(),
            Request::Commit(bytes) => {
                let entries = bytes.iter().map(|data| {
                    Message::read(data).and_then(|m| Entity::read(kind, &m)).ok_or(Error::Broken("invalid local SyncEntity"))
                }).collect::<Result<_, _>>()?;
                if kind == Type::Bookmarks && bridge.waits(engine, profile, kind)? {
                    self.awaiting_profile = true;
                    self.send(Reply::Waiting, 0, vec![]);
                    return Ok(());
                }
                let done = bridge.commit(engine, profile, kind, entries, now)?;
                self.owed |= !done.later.is_empty();
                self.send(Reply::Committed, done.number, done.later.into_iter().map(String::into_bytes).collect());
            }
            Request::Page(next, bytes) => {
                if kind != Type::Visits || next < 0 {
                    return Err(Error::Broken("unexpected listing"));
                }
                let page = bytes.iter().map(|data| Message::read(data).ok_or(Error::Broken("invalid history entry"))).collect::<Result<_, _>>()?;
                bridge.add_visit_page(engine, profile, page, now, next == 0)?;
                self.send(if next == 0 { Reply::Listed } else { Reply::List }, next, vec![]);
            }
            Request::Updates(folders) => {
                // Even stores with no join marker need the account profile
                // before their first fetch can finish.
                if bridge.waits(engine, profile, kind)? {
                    self.awaiting_profile = true;
                    self.send(Reply::Waiting, 0, vec![]);
                    return Ok(());
                }
                let listing = kind == Type::Visits && bridge.wants_visits(engine, profile)?;
                if listing || !bridge.joined(engine, profile, kind.part())? {
                    if engine.must_read_everything(now)? {
                        self.owed = true;
                        self.send(Reply::Waiting, 0, vec![]);
                        return Ok(());
                    }
                    if listing {
                        self.send(Reply::List, i64::MAX, vec![]);
                        return Ok(());
                    }
                    // Each connection stages only its own type.
                    bridge.join(engine, &[profile], now)?;
                }
                if kind == Type::Bookmarks {
                    let folders = folders.iter().map(|data| Message::read(data).ok_or(Error::Broken("invalid bookmark folder"))).collect::<Result<_, _>>()?;
                    bridge.folders(engine, profile, folders)?;
                }
                if kind == Type::Profiles {
                    let present = folders.into_iter().map(String::from_utf8).collect::<Result<Vec<_>, _>>()
                        .map_err(|_| Error::Broken("invalid profile list"))?;
                    bridge.profiles(engine, &present)?;
                }
                let batch = bridge.updates(engine, profile, kind)?;
                // The IDs here are local. Folder creation is a normal model edit.
                // Deliver independent updates even if no folder can be made.
                if batch.needs_favorites || !batch.needs_spaces.is_empty() {
                    self.send(Reply::Folders, i64::from(batch.needs_favorites), batch.needs_spaces.into_iter().map(String::into_bytes).collect());
                }
                self.send(Reply::Updates, batch.number.unwrap_or(0), encode(batch.entities));
                self.failures = 0;
            }
        }
        Ok(())
    }
}

pub struct Connection {
    port: Port,
    kind: Type,
    worker: Arc<Mutex<Worker>>,
    _listener: Arc<Listener>,
}

/// # Safety
/// Borrow a live port and profile for this call. Transfer one thread-safe sink,
/// including on failure. Its send callback must copy all data before returning.
unsafe extern "C" fn tangent_sync_open(port: &Port, profile: Bytes, field: u32, sink: Sink) -> *mut Connection {
    let (Some(kind), Ok(profile)) = (Type::from_number(field), String::from_utf8(unsafe { profile.copy() })) else {
        return std::ptr::null_mut();
    };
    let worker = Arc::new(Mutex::new(Worker {
        port: port.clone(), profile, kind, bridge: None, sink, owed: false, awaiting_profile: false, failures: 0,
    }));
    let weak = Arc::downgrade(&worker);
    let listener: Arc<Listener> = Arc::new(move |event, engine| {
        if let Some(worker) = weak.upgrade() {
            worker.lock().unwrap().event(event, engine);
        }
    });
    if !port.watch(Arc::downgrade(&listener)) {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Connection { port: port.clone(), kind, worker, _listener: listener }))
}

/// # Safety
/// Borrow the active handle and count slices for this call. Updates carry BookmarkSpecifics for local folders.
unsafe extern "C" fn tangent_sync_submit(connection: &Connection, op: u32, marker: i64, data: *const Bytes, count: usize) -> bool {
    let request = match op {
        0 => Request::Start((marker >= 0).then_some(marker)),
        1 if count > 0 => {
            let slices = unsafe { std::slice::from_raw_parts(data, count) };
            Request::Commit(slices.iter().map(|v| unsafe { v.copy() }).collect())
        }
        2 if count == 0 => Request::Updates(vec![]),
        2 => {
            let slices = unsafe { std::slice::from_raw_parts(data, count) };
            Request::Updates(slices.iter().map(|v| unsafe { v.copy() }).collect())
        }
        3 if count == 0 => Request::Page(marker, vec![]),
        3 => {
            let slices = unsafe { std::slice::from_raw_parts(data, count) };
            Request::Page(marker, slices.iter().map(|v| unsafe { v.copy() }).collect())
        }
        _ => return false,
    };
    // Both can change with every page. Deleting history has a type of its own, and a deletion never waits.
    let often = matches!(connection.kind, Type::Visits | Type::Forms) && matches!(request, Request::Commit(_));
    let weak = Arc::downgrade(&connection.worker);
    connection.port.with(if often { When::Soon } else { When::AtOnce }, move |engine| {
        let Some(worker) = weak.upgrade() else { return };
        let mut worker = worker.lock().unwrap();
        if !worker.port.is_open() && !(matches!(request, Request::Commit(_)) && worker.port.draining()) {
            return;
        }
        let starting = matches!(request, Request::Start(_));
        if let Err(error) = worker.run(engine, request) {
            if !starting {
                worker.owed = true;
                worker.failures = worker.failures.saturating_add(1);
                if !worker.port.retry(worker.failures) { return; }
            }
            worker.send(Reply::Failed, 0, vec![format!("{error:?}").into_bytes()]);
        }
    })
}

extern "C" fn tangent_sync_active(connection: &Connection) -> bool {
    connection.port.is_open()
}

extern "C" fn tangent_sync_stop(port: &Port, quitting: bool) {
    if quitting {
        port.stop(std::time::Duration::from_secs(2));
    } else {
        port.close();
    }
}

/// # Safety
/// Transfer the handle returned by open, once, after the last call.
unsafe extern "C" fn tangent_sync_release(connection: *mut Connection) {
    let connection = unsafe { Box::from_raw(connection) };
    connection.port.retire(connection.worker);
}

/// Function addresses travel with the library that owns the account. The app
/// resolves one entry point at load time. Native tests link the fixture directly.
#[repr(C)]
pub struct Api {
    open: unsafe extern "C" fn(&Port, Bytes, u32, Sink) -> *mut Connection,
    submit: unsafe extern "C" fn(&Connection, u32, i64, *const Bytes, usize) -> bool,
    active: extern "C" fn(&Connection) -> bool,
    release: unsafe extern "C" fn(*mut Connection),
    stop: extern "C" fn(&Port, bool),
    wake: extern "C" fn(&Port) -> bool,
    drop_port: unsafe extern "C" fn(*mut Port),
    arrange: unsafe extern "C" fn(*const Bytes, usize, *mut c_void, extern "C" fn(*mut c_void, *const Bytes, usize)),
    forget: unsafe extern "C" fn(&Port, Bytes),
    copied: unsafe extern "C" fn(&Port, Bytes, Bytes, *const CopyRow, usize, Sink),
}

/// The browser has removed the files of a profile that another device deleted. Nothing about what was in it stays here either. Does nothing to a
/// profile that wasn't deleted, so it can be said again after a crash.
///
/// # Safety
/// Borrow the profile for this call.
unsafe extern "C" fn forget(port: &Port, profile: Bytes) {
    let Ok(profile) = String::from_utf8(unsafe { profile.copy() }) else { return };
    port.with(When::AtOnce, move |engine| {
        let device = engine.session().device.id.text();
        let done = Bridge::open(engine, &device, &crate::build()).and_then(|bridge| bridge.forget_deleted(engine, &profile));
        done.ok(); // a broken database fails every connection, too
    });
}

#[repr(C)]
struct CopyRow {
    hash: Bytes,
    position: Bytes,
    source: i64,
    target: i64,
}

impl Sink {
    fn copied(self, success: bool) {
        (self.send)(self.context, if success { Reply::Committed } else { Reply::Failed }, 0, std::ptr::null(), 0);
    }
}

/// # Safety
/// Borrow the profiles and the nonempty slice of tracker rows for the call. The sink owns its completion,
/// including a negative answer if the account closes before the job runs.
unsafe extern "C" fn copied(port: &Port, from: Bytes, to: Bytes, rows: *const CopyRow, count: usize, sink: Sink) {
    let Ok(from) = String::from_utf8(unsafe { from.copy() }) else { return };
    let Ok(to) = String::from_utf8(unsafe { to.copy() }) else { return };
    let Some(rows) = unsafe { std::slice::from_raw_parts(rows, count) }.iter().map(|r| {
        let hash = String::from_utf8(unsafe { r.hash.copy() }).ok()?;
        let position = crate::position::read(&Message::read(&unsafe { r.position.copy() })?)?;
        Some(crate::bridge::Copied { hash, source: (r.source >= -1).then_some(r.source), target: r.target, position })
    }).collect::<Option<Vec<_>>>() else { return };
    port.with(When::AtOnce, move |engine| sink.copied(crate::bridge::copied(engine, &from, &to, &rows).is_ok()));
}

/// Takes spaces or profiles as the person arranged them: for each its order, or an empty text if it has none yet, and its ID. Gives all of them an
/// order that sorts like that, and changes as few as possible.
///
/// # Safety
/// Borrow two slices for each, and copy what's given before `give` returns.
unsafe extern "C" fn arrange(all: *const Bytes, count: usize, context: *mut c_void, give: extern "C" fn(*mut c_void, *const Bytes, usize)) {
    let texts = if count == 0 { vec![] } else { unsafe { std::slice::from_raw_parts(all, 2 * count) }.iter().map(|b| String::from_utf8_lossy(&unsafe { b.copy() }).into_owned()).collect() };
    let orders = in_order(texts.chunks(2).map(|e| (Some(e[0].clone()).filter(|o| !o.is_empty()), e[1].clone())).collect());
    let orders: Vec<Bytes> = orders.iter().map(|o| Bytes::from(o.as_bytes())).collect();
    give(context, orders.as_ptr(), orders.len());
}

extern "C" fn wake(port: &Port) -> bool {
    port.wake()
}

unsafe extern "C" fn drop_port(port: *mut Port) {
    drop(unsafe { Box::from_raw(port) });
}

pub static API: Api = Api {
    open: tangent_sync_open, submit: tangent_sync_submit, active: tangent_sync_active,
    release: tangent_sync_release, stop: tangent_sync_stop, wake, drop_port, arrange, forget, copied,
};

#[cfg(test)]
#[path = "../../client/tests/common/memory.rs"]
mod memory;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types;
    use memory::START;
    use serde_json::json;
    use std::time::Duration;
    use tangent_sync::crypto::Master;
    use tangent_sync::live::{Line, News, Pace, Socket};
    use tangent_sync::wire::{Answer, NoAnswer};
    use tangent_sync::{Choice, Device, Host, Key, Live, Session, Transport, new_id};

    struct Offline;
    impl Transport for Offline {
        fn call(&self, _: &str, _: &str, _: Option<&str>, _: Option<&[u8]>) -> Result<Answer, NoAnswer> { Err(NoAnswer) }
    }
    impl Host for Offline {
        fn now(&self) -> i64 { START }
        fn tell(&self, _: News) {}
        fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> { panic!("offline") }
    }

    extern "C" fn ignore(_: *mut c_void, _: Reply, _: i64, _: *const Bytes, _: usize) {}
    extern "C" fn release(_: *mut c_void) {}

    fn joined_profiles(kind: Type) -> (Engine, Bridge, String, String) {
        let session = Session { account: tangent_sync::wire::Bytes([1; 16]), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
        let choice = Choice { kinds: ["profile"].iter().chain(kind.kinds()).map(|k| k.to_string()).collect(), ..Default::default() };
        let mut engine = Engine::open(rusqlite::Connection::open_in_memory().unwrap(), session, choice).unwrap();
        let mut bridge = Bridge::open(&mut engine, "test", include_str!("../../../TANGENT_VERSION").trim()).unwrap();
        let (home, work) = (new_id(), new_id());
        for (id, title) in [(&home, "Home"), (&work, "Work")] {
            engine.edit(Key::new("profile", "", id), json!({"title": title}), START).unwrap();
        }
        let net = memory::Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        memory::sync(&mut engine, &net, &|| START).unwrap();
        for (profile, kind) in [("", Type::Profiles), (&home, kind), (&work, kind)] {
            bridge.start(&mut engine, profile, kind, None).unwrap();
            bridge.join(&mut engine, &[profile], START).unwrap();
            bridge.updates(&mut engine, profile, kind).unwrap();
            assert!(bridge.joined(&engine, profile, kind.part()).unwrap());
        }
        (engine, bridge, home, work)
    }

    #[test]
    fn profile_updates_retire_only_local_stores_even_when_the_list_is_older() {
        let (engine, bridge, home, work) = joined_profiles(Type::Passwords);
        let live = Live::paused(engine, Arc::new(Offline), Pace::default());
        let mut worker = Worker {
            port: live.port(), profile: String::new(), kind: Type::Profiles, bridge: Some(bridge),
            sink: Sink { context: std::ptr::null_mut(), send: ignore, release },
            owed: false, awaiting_profile: false, failures: 0,
        };
        let (send, answer) = std::sync::mpsc::channel();
        live.with(When::AtOnce, move |engine| {
            let profiles = engine.list_with_deletions("profile", "").unwrap();
            let joined = |engine: &Engine, id: &str| engine.db().query_row(
                "SELECT count(*) FROM app_joined WHERE profile = ?", [id], |r| r.get::<_, i64>(0)).unwrap();
            let mut counts = Vec::new();
            for ids in [vec![], vec![home.clone(), work.clone()], vec![home.clone()], vec![home.clone()]] {
                worker.run(engine, Request::Updates(ids.into_iter().map(String::into_bytes).collect())).unwrap();
                counts.push((joined(engine, &home), joined(engine, &work)));
            }
            send.send((counts, engine.list_with_deletions("profile", "").unwrap() == profiles, engine.waiting().unwrap())).unwrap();
        });
        assert_eq!(answer.recv_timeout(Duration::from_secs(5)).unwrap(), (vec![(1,1), (1,1), (1,0), (1,0)], true, 0));
        live.stop(Duration::ZERO);
    }

    #[test]
    fn forget_only_retires_the_deleted_profiles_stores() {
        let (mut engine, mut bridge, home, work) = joined_profiles(Type::Passwords);
        engine.delete(Key::new("profile", "", &work), START + 1).unwrap();
        engine.arrive_again("profile", "").unwrap();
        assert!(bridge.updates(&mut engine, "", Type::Profiles).unwrap().entities.iter().any(|e| e.deleted));
        let live = Live::paused(engine, Arc::new(Offline), Pace::default());
        for id in [&home, &work, &work] {
            unsafe { (API.forget)(&live.port(), Bytes::from(id.as_bytes())) };
        }
        let db = live.stop(Duration::ZERO);
        let mut rows = db.prepare("SELECT profile FROM app_joined WHERE part = 'password'").unwrap();
        assert_eq!(rows.query_map([], |r| r.get::<_, String>(0)).unwrap().collect::<Result<Vec<_>, _>>().unwrap(), [home]);
    }

    /// Pages and forms change them all the time. A deletion, and every other type, goes at once.
    #[test]
    fn only_new_history_and_forms_wait_for_others() {
        let mut held = Vec::new();
        for (t, name, value) in [
            (Type::Forms, "q\ncats", json!({"used": START, "count": 1})),
            (Type::Visits, "visit", json!({"url": "https://example.test/", "title": "", "at": START, "via": "link", "device": ""})),
            (Type::VisitDeletions, "deletion", json!({"url": "https://example.test/"})),
            (Type::Words, "tangent", json!({"": true})),
        ] {
            let (engine, _, home, _) = joined_profiles(t);
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
            engine.db().execute("UPDATE state SET value = ? WHERE name = 'read at'", [now]).unwrap(); // the worker takes the real time
            let live = Live::paused(engine, Arc::new(Offline), Pace::default());
            let sink = Sink { context: std::ptr::null_mut(), send: ignore, release };
            let connection = unsafe { Box::from_raw(tangent_sync_open(&live.port(), Bytes::from(home.as_bytes()), t as u32, sink)) };
            let contents = types::write(t, name, &value).unwrap_or_else(|| panic!("{t:?}"));
            let entity = Entity { hash: t.hash(&types::tag(t, name, &contents)), contents, version: -1, time: START, ..Entity::default() };
            let submit = |op, marker, entities: &[Entity]| {
                let data: Vec<_> = entities.iter().map(|e| e.write(t).write()).collect();
                let data: Vec<_> = data.iter().map(|d| Bytes::from(d)).collect();
                assert!(unsafe { tangent_sync_submit(&connection, op, marker, data.as_ptr(), data.len()) });
            };
            let count = || {
                let (send, answer) = std::sync::mpsc::channel();
                live.with(When::AtOnce, move |engine| {
                    let held = engine.db().query_row("SELECT count(*) FROM held", [], |r| r.get::<_, i64>(0)).unwrap();
                    send.send((engine.waiting().unwrap(), held)).unwrap();
                });
                answer.recv_timeout(Duration::from_secs(5)).unwrap()
            };
            submit(0, -1, &[]);
            submit(2, 0, &[]);
            submit(1, 0, std::slice::from_ref(&entity));
            let before = count();
            submit(1, 0, &[Entity { deleted: true, time: START + 1, ..entity }]);
            held.push((t, before, count()));
            drop(connection);
            live.stop(Duration::ZERO);
        }
        println!("{held:?}");
        assert_eq!(held[0], (Type::Forms, (1, 1), (1, 0)));
        assert_eq!(held[1].1, (1, 1));
        assert_eq!(held[2], (Type::VisitDeletions, (1, 0), (1, 0)));
        assert_eq!(held[3], (Type::Words, (1, 0), (1, 0)));
    }
}
