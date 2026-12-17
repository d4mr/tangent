//! One subscription to one processor. The caller owns the handle and submits
//! one request at a time. Only Live's thread takes the worker lock, including
//! on arrival. Retiring the handle never waits for storage or a callback.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tangent_sync::live::{Event, Listener, Port, When};
use tangent_sync::{Engine, Error};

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

    fn arrived(&self, engine: &Engine) -> Result<bool, Error> {
        self.bridge.as_ref().map_or(Ok(false), |bridge| bridge.has_arrived(engine, &self.profile, self.kind))
    }

    fn event(&mut self, event: Event, engine: &Engine) {
        match event {
            Event::WorkFinished if self.awaiting_profile => {
                let Some(bridge) = &self.bridge else { return };
                match bridge.shared(engine, "profile", &self.profile) {
                    Ok(None) => return,
                    Ok(Some(_)) => self.awaiting_profile = false,
                    Err(error) => return self.send(Reply::Fatal, 0, vec![format!("{error:?}").into_bytes()]),
                }
            }
            Event::StepSucceeded if self.owed => self.owed = false,
            // Addresses and search engines have connections of their own. What comes there can change a card or which engine is the default.
            Event::WorkFinished if !matches!(self.kind, Type::Payments | Type::Preferences) => return,
            Event::Arrived | Event::WorkFinished if !self.owed => match self.arrived(engine) {
                Ok(false) => return,
                Ok(true) => {}
                Err(error) => return self.send(Reply::Fatal, 0, vec![format!("{error:?}").into_bytes()]),
            },
            _ => return,
        }
        self.send(Reply::Ready, 0, vec![]);
    }

    fn run(&mut self, engine: &mut Engine, request: Request) -> Result<(), Error> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| Error::Broken("clock"))?.as_millis() as i64;
        let (profile, kind) = (&self.profile, self.kind);
        let encode = |entities: Vec<Entity>| entities.into_iter().map(|e| e.write(kind).write()).collect();
        if let Request::Start(stored) = request {
            let device = engine.session().device.id.text();
            let mut bridge = Bridge::open(engine, &device, include_str!("../../../TANGENT_VERSION").trim())?;
            let resume = bridge.start(engine, profile, kind, stored)?;
            let first = if resume { vec![] } else { encode(bridge.first(kind)) };
            self.bridge = Some(bridge);
            self.send(if resume { Reply::Resume } else { Reply::First }, 0, first);
            return Ok(());
        }
        let bridge = self.bridge.as_mut().ok_or(Error::Broken("start the processor first"))?;
        match request {
            Request::Start(_) => unreachable!(),
            Request::Commit(bytes) => {
                let entries = bytes.iter().map(|data| {
                    Message::read(data).and_then(|m| Entity::read(kind, &m)).ok_or(Error::Broken("invalid local SyncEntity"))
                }).collect::<Result<_, _>>()?;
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
                if bridge.shared(engine, "profile", profile)?.is_none() {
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
    Box::into_raw(Box::new(Connection { port: port.clone(), worker, _listener: listener }))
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
    let weak = Arc::downgrade(&connection.worker);
    connection.port.with(When::AtOnce, move |engine| {
        let Some(worker) = weak.upgrade() else { return };
        let mut worker = worker.lock().unwrap();
        if !worker.port.is_open() { return; }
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

extern "C" fn tangent_sync_stop(port: &Port) {
    port.close();
}

/// # Safety
/// Transfer the handle returned by open, once, after the last call.
unsafe extern "C" fn tangent_sync_release(connection: *mut Connection) {
    drop(unsafe { Box::from_raw(connection) });
}

/// Function addresses travel with the library that owns the account. The app
/// resolves one entry point at load time. Native tests link the fixture directly.
#[repr(C)]
pub struct Api {
    open: unsafe extern "C" fn(&Port, Bytes, u32, Sink) -> *mut Connection,
    submit: unsafe extern "C" fn(&Connection, u32, i64, *const Bytes, usize) -> bool,
    active: extern "C" fn(&Connection) -> bool,
    release: unsafe extern "C" fn(*mut Connection),
    stop: extern "C" fn(&Port),
    wake: extern "C" fn(&Port) -> bool,
    drop_port: unsafe extern "C" fn(*mut Port),
}

extern "C" fn wake(port: &Port) -> bool {
    port.wake()
}

unsafe extern "C" fn drop_port(port: *mut Port) {
    drop(unsafe { Box::from_raw(port) });
}

pub static API: Api = Api {
    open: tangent_sync_open, submit: tangent_sync_submit, active: tangent_sync_active,
    release: tangent_sync_release, stop: tangent_sync_stop, wake, drop_port,
};
