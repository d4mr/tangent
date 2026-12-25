//! Keeps a device in sync by itself: the loop of 5.4 whenever there's something to do, and the socket of 7.3 in between.
//!
//! The engine lives on one thread. Everyone else hands it work, so nothing waits for the network except that thread.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::crypto::random;
use crate::engine::{Engine, Progress, Question};
use crate::wire::{Answer, Error, NoAnswer, Transport};

/// What the platform provides.
pub trait Host: Transport + Send + Sync + 'static {
    /// Milliseconds since 1970 by this device's clock.
    fn now(&self) -> i64;
    /// Starts opening the socket of 7.3 and reports to `line`. Dropping what it returns closes the socket.
    fn connect(&self, credential: &str, line: Line) -> Box<dyn Socket>;
    /// Called on the engine's thread, so it must only pass the news on.
    fn tell(&self, news: News);
    /// The computer woke up, or the network changed, so connections from before may be dead without a word. The next call opens its own. Calls that
    /// are running go on.
    fn reconnect(&self) {}
    /// The same as [`Transport::call`], but calls `heard` whenever a part of the answer arrives, which says whether anyone still wants the rest. A
    /// host that never calls it may be asked twice for a slow answer after a wake.
    fn call_aloud(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>, _heard: &dyn Fn() -> bool) -> Result<Answer, NoAnswer> {
        self.call(method, path, credential, body)
    }
}

pub trait Socket: Send {
    fn send(&mut self, text: &str);
}

#[derive(Debug, Clone, PartialEq)]
pub enum News {
    /// There is something in [`Engine::arrived`].
    Arrived,
    State(State),
}

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    UpToDate,
    Syncing,
    /// Tries again by itself.
    Offline,
    /// Ask for the password, then start again with the new session. Nothing is lost.
    SignedOut,
    /// Ask the person, then call [`Live::confirm_deletes`] or [`Live::undo_deletes`]. Nothing is sent before that.
    AskAboutDeletes(Question),
    /// Some data was written by a newer version of the app. Everything else syncs.
    UpdateNeeded,
    /// This version of the app can't sync any more. Ask for an update. What changes meanwhile is sent after it.
    Stopped,
    Full,
    Trouble(String),
}

/// How soon a change must reach the other devices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum When {
    AtOnce,
    /// For what changes all the time, such as history.
    Soon,
}

#[derive(Debug, Clone)]
pub struct Pace {
    /// Waits this long for more changes, to send them together.
    pub at_once: Duration,
    /// How often history and what changes all the time are sent, all together.
    pub soon: Duration,
    pub ping: Duration,
    /// In case the socket missed something.
    pub look: Duration,
    /// The first wait after a failure. It doubles up to `longest_wait`.
    pub retry: Duration,
    pub longest_wait: Duration,
    /// How long a call that was running at a wake stays silent until the same is asked over a new connection too. Then twice that.
    pub silence: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let seconds = Duration::from_secs;
        Self { at_once: seconds(1), soon: seconds(300), ping: seconds(60), look: seconds(1800), retry: seconds(5), longest_wait: seconds(900), silence: seconds(5) }
    }
}

type Work = Box<dyn FnOnce(&mut Engine) + Send>;

enum Message {
    Work(When, Work),
    Waiting(Sender<Result<i64, Error>>),
    Close,
    Watch(Weak<Listener>),
    Retry(u32),
    ConfirmDeletes(Question),
    UndoDeletes(Question),
    Wake,
    Socket(u64, FromSocket),
    Stop,
}

enum FromSocket {
    Opened,
    Text(Vec<u8>),
    Closed,
}

/// Where one socket reports to.
pub struct Line {
    number: u64,
    to: Sender<Message>,
    gate: Gate,
}

impl Line {
    pub fn is_open(&self) -> bool {
        !self.gate.over()
    }

    pub fn opened(&self) {
        let _ = self.to.send(Message::Socket(self.number, FromSocket::Opened));
    }

    pub fn received(&self, text: Vec<u8>) {
        let _ = self.to.send(Message::Socket(self.number, FromSocket::Text(text)));
    }

    /// Also when it could never be opened. The reason doesn't matter, because the next call finds out.
    pub fn closed(&self) {
        let _ = self.to.send(Message::Socket(self.number, FromSocket::Closed));
    }
}

/// One process-local subscription. The engine owns only a weak reference.
pub type Listener = dyn Fn(Event, &Engine) + Send + Sync;

#[derive(Clone, Copy)]
pub enum Event {
    Arrived,
    StepSucceeded,
    WorkFinished,
}

/// What the engine's thread hears while a call runs.
enum Signal {
    Answer(Result<Answer, NoAnswer>),
    /// A part of the answer arrived.
    Heard,
    /// The deadline changed.
    Stopping,
    Woke,
}

#[derive(Default)]
struct Deadline {
    end: Option<Instant>,
    /// And no call has started since.
    woke: bool,
    interrupt: Option<Sender<Signal>>,
}

#[derive(Clone, Default)]
struct Gate(Arc<Mutex<Deadline>>, Arc<AtomicBool>);

impl Gate {
    fn over(&self) -> bool {
        self.0.lock().unwrap().end.is_some_and(|end| Instant::now() >= end)
    }
}

/// A handle to one incarnation, independent of the account and the engine thread.
#[derive(Clone)]
pub struct Port {
    cookie_queue: Option<crate::cookies::Queue>,
    to: Sender<Message>,
    gate: Gate,
}

impl Port {
    /// No deadline lock on the listener thread. Stop drains the FIFO up to its closing marker.
    pub fn post_cookie(&self, local: String, job: impl FnOnce(Result<&crate::cookies::Writer, Error>) + Send + 'static) -> bool {
        self.is_open() && self.cookie_queue.as_ref().is_some_and(|q| q.post(local, Box::new(job)))
    }

    pub fn is_open(&self) -> bool {
        // Admission closes immediately, even when the worker has time left to finish.
        !self.gate.1.load(Ordering::Acquire)
    }

    pub fn close(&self) {
        self.end_within(Duration::ZERO);
        let _ = self.to.send(Message::Close); // Already closed is also success.
    }

    /// Stop accepting work now, even if the account queue is busy. The
    /// owner joins through Live::stop, which cannot extend this deadline.
    pub fn stop(&self, patience: Duration) {
        self.end_within(patience);
        let _ = self.to.send(Message::Stop);
    }

    pub fn draining(&self) -> bool {
        let gate = self.gate.0.lock().unwrap();
        gate.end.is_some_and(|end| Instant::now() < end)
    }

    /// Keep the recipient of already submitted work alive through the
    /// queue. An ordinary disconnect still cancels its work immediately.
    pub fn retire(&self, owner: impl Send + 'static) {
        if !self.is_open() && self.draining() {
            let _ = self.to.send(Message::Work(When::Soon, Box::new(move |_| drop(owner))));
        }
    }

    fn end_within(&self, patience: Duration) {
        let mut gate = self.gate.0.lock().unwrap();
        let end = Instant::now() + patience;
        if gate.end.is_some_and(|earlier| earlier <= end) {
            return;
        }
        self.gate.1.store(true, Ordering::Release);
        gate.end = Some(end);
        if let Some(interrupt) = &gate.interrupt {
            let _ = interrupt.send(Signal::Stopping); // The call may already have answered.
        }
    }

    fn send(&self, message: Message) -> bool {
        let gate = self.gate.0.lock().unwrap();
        gate.end.is_none() && self.to.send(message).is_ok()
    }

    pub fn with(&self, when: When, work: impl FnOnce(&mut Engine) + Send + 'static) -> bool {
        self.send(Message::Work(when, Box::new(work)))
    }

    pub fn wake(&self) -> bool {
        let mut gate = self.gate.0.lock().unwrap();
        if gate.end.is_some() || self.to.send(Message::Wake).is_err() {
            return false;
        }
        gate.woke = true;
        if let Some(interrupt) = &gate.interrupt {
            let _ = interrupt.send(Signal::Woke); // The call may already have answered.
        }
        true
    }

    pub fn watch(&self, listener: Weak<Listener>) -> bool {
        self.send(Message::Watch(listener))
    }

    pub fn retry(&self, failures: u32) -> bool {
        self.send(Message::Retry(failures))
    }
}

pub struct Live {
    port: Port,
    thread: Option<JoinHandle<rusqlite::Connection>>,
}

impl Live {
    pub fn start(engine: Engine, host: Arc<dyn Host>, pace: Pace) -> Live {
        let live = Self::paused(engine, host, pace);
        live.wake();
        live
    }

    /// The coordinator must own the stop handle before a persisted upload can start.
    pub fn paused(mut engine: Engine, host: Arc<dyn Host>, pace: Pace) -> Live {
        let (to, inbox) = channel();
        let gate = Gate::default();
        let net = Net { host: host.clone(), gate: gate.clone(), silence: pace.silence };
        let (cookie_queue, drain) = if engine.choice().kinds.contains("cookie") {
            crate::cookies::Queue::start(crate::cookies::Journal::new(&engine)).unzip()
        } else { (None, None) };
        engine.patience = pace.soon.as_millis() as i64;
        let device = Running {
            engine, host, net, pace, inbox, to: to.clone(), listeners: Vec::new(), due: None, not_before: None, failures: 0,
            signed_out: false, woken: [None; WAKES], wake_due: None, socket: None, sockets: 0, socket_failures: 0, complete: false, looked: Instant::now(), state: None,
        };
        let thread = std::thread::Builder::new().name("sync".into()).spawn(move || {
            let db = device.run();
            // The port is closed. Finish admitted appends before returning the database.
            if let Some(drain) = drain { drain(); }
            db
        }).expect("a thread");
        Live { port: Port { to, gate, cookie_queue }, thread: Some(thread) }
    }

    pub fn port(&self) -> Port {
        self.port.clone()
    }

    /// Runs `work` on the engine's thread, in the order of the calls, and then syncs what it changed.
    pub fn with(&self, when: When, work: impl FnOnce(&mut Engine) + Send + 'static) {
        self.port.with(when, work);
    }

    /// How much isn't on the server yet, after trying to send what was only waiting for its time. A closed port rejects edits, but the account can
    /// still report the outbox until it retires this engine.
    pub fn waiting(&self, patience: Duration) -> Result<i64, Error> {
        let (send, answer) = channel();
        self.port.to.send(Message::Waiting(send)).map_err(|_| Error::Stopped)?;
        answer.recv_timeout(patience).map_err(|_| Error::Later(None))?
    }

    /// The person said yes to this question, however long ago it was asked.
    pub fn confirm_deletes(&self, question: Question) {
        self.port.send(Message::ConfirmDeletes(question));
    }

    /// The person said no, so all of it arrives again.
    pub fn undo_deletes(&self, question: Question) {
        self.port.send(Message::UndoDeletes(question));
    }

    /// The computer woke up, or the network changed.
    pub fn wake(&self) {
        self.port.wake();
    }

    /// Finishes all work handed over so far and tries to send it, for at most `patience`. What couldn't be sent is sent next time. After that
    /// no call starts any more, and without patience none from now on. Only what's already under way may still arrive.
    pub fn stop(mut self, patience: Duration) -> rusqlite::Connection {
        self.port.stop(patience);
        self.thread.take().expect("it runs until here").join().expect("the sync thread doesn't panic")
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.port.close();
            let _ = self.port.to.send(Message::Stop); // Last owner is going away.
        }
    }
}

/// How many wakes count within [`Pace::retry`].
const WAKES: usize = 4;
/// How often the same is asked at most, over one connection each.
const TRIES: u32 = 3;
/// A larger upload isn't sent twice. Nobody hears how far it is, and a slow connection would only get slower.
const SMALL: usize = 64 << 10;

struct Net {
    host: Arc<dyn Host>,
    gate: Gate,
    silence: Duration,
}

impl Transport for Net {
    /// After a wake the connection may be dead, or the server just takes its time. Nobody can tell which, so a silent call goes on, and the same is
    /// asked over a new connection beside it. The first answer counts. A newer question ends early only if an older one is heard again after all.
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let (to, answer) = channel();
        let woke = {
            let mut state = self.gate.0.lock().unwrap();
            if state.end.is_some_and(|end| end <= Instant::now()) {
                return Err(NoAnswer);
            }
            state.interrupt = Some(to.clone());
            std::mem::take(&mut state.woke)
        };
        // Of two equal uploads, the server stores one and turns the other away as behind. Then the next download has it.
        let twice = method == "GET" || path == "/v1/records" && body.is_some_and(|b| b.len() <= SMALL);
        // The oldest question that was heard since the last one was asked.
        let oldest = Arc::new(AtomicU32::new(u32::MAX));
        let ask = |number: u32| {
            oldest.store(u32::MAX, Ordering::Relaxed);
            let (host, gate, to, oldest) = (self.host.clone(), self.gate.clone(), to.clone(), oldest.clone());
            let (method, path, credential, body) = (method.to_string(), path.to_string(), credential.map(String::from), body.map(Vec::from));
            std::thread::spawn(move || {
                // The receiver goes away with the first answer, or at the deadline.
                let heard = || oldest.fetch_min(number, Ordering::Relaxed) >= number && to.send(Signal::Heard).is_ok();
                let result = if gate.over() { Err(NoAnswer) } else { host.call_aloud(&method, &path, credential.as_deref(), body.as_deref(), &heard) };
                let _ = to.send(Signal::Answer(result));
            });
        };
        ask(1);
        let (mut tries, mut running) = (1, 1);
        // Only counts after a wake.
        let mut silent_since = woke.then(Instant::now);
        let result = loop {
            let end = self.gate.0.lock().unwrap().end;
            let next = silent_since.filter(|_| twice && tries < TRIES).map(|t| t + self.silence * tries);
            let signal = match [end, next].into_iter().flatten().min() {
                Some(end) => answer.recv_timeout(end.saturating_duration_since(Instant::now())).ok(),
                None => answer.recv().ok(),
            };
            match signal {
                Some(Signal::Answer(Err(_))) if running > 1 => running -= 1,
                Some(Signal::Answer(result)) => break result,
                Some(Signal::Heard) => silent_since = silent_since.map(|_| Instant::now()),
                Some(Signal::Woke) => silent_since = silent_since.or_else(|| Some(Instant::now())),
                Some(Signal::Stopping) => {}
                None if end.is_some_and(|end| end <= Instant::now()) => break Err(NoAnswer),
                None => {
                    self.host.reconnect();
                    (tries, running, silent_since) = (tries + 1, running + 1, None); // only another wake makes it ask again
                    ask(tries);
                }
            }
        };
        self.gate.0.lock().unwrap().interrupt = None;
        result
    }
}

struct Open {
    number: u64,
    socket: Box<dyn Socket>,
    since: Option<Instant>,
    ping: Instant,
    /// A ping was sent and hasn't been answered.
    asked: bool,
}

struct Running {
    engine: Engine,
    host: Arc<dyn Host>,
    net: Net,
    pace: Pace,
    inbox: Receiver<Message>,
    listeners: Vec<Weak<Listener>>,
    to: Sender<Message>,
    /// When to run the next step, but not before `not_before`.
    due: Option<Instant>,
    not_before: Option<Instant>,
    failures: u32,
    signed_out: bool,
    /// When the last wakes counted, the oldest first, and when the next one may.
    woken: [Option<Instant>; WAKES],
    wake_due: Option<Instant>,
    socket: Option<Open>,
    sockets: u64,
    socket_failures: u32,
    /// This device had every upload after a download, and nothing has been missing on the socket since. Only counts while that's open.
    complete: bool,
    /// When that download was.
    looked: Instant,
    state: Option<State>,
}

impl Running {
    fn run(mut self) -> rusqlite::Connection {
        loop {
            let due = self.due.map(|d| self.not_before.map_or(d, |n| n.max(d)));
            let ping = self.socket.as_ref().map(|s| s.ping);
            let wait = [due, ping, self.wake_due].into_iter().flatten().min().map_or(self.pace.look, |t| t.saturating_duration_since(Instant::now()));
            match self.inbox.recv_timeout(wait) {
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(message) => self.take(message),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if !self.net.gate.over() && self.wake_due.is_some_and(|t| t <= now) {
                self.wake(now);
            }
            if !self.net.gate.over() && self.socket.as_ref().is_some_and(|s| s.ping <= now) {
                self.ping(now);
            }
            if !self.net.gate.over() && due.is_some_and(|d| d <= now) {
                self.step(false);
            }
        }
        // The last try, with whatever patience is left.
        let mut complete = self.complete && self.is_connected();
        self.socket = None;
        while !self.signed_out && self.engine.waiting().is_ok_and(|n| n > 0) {
            match self.engine.round(&self.net, &|| self.host.now(), complete, true) {
                Ok((Progress::More, has_all)) => complete = has_all,
                _ => break,
            }
        }
        self.engine.close()
    }

    fn sync_within(&mut self, time: Duration) {
        if !self.signed_out {
            let at = Instant::now() + time;
            self.due = Some(self.due.map_or(at, |d| d.min(at)));
        }
    }

    /// For what's waiting, but not sooner than after `least`.
    fn sync_when_due(&mut self, due: Result<Option<i64>, Error>, least: Duration) {
        match due.and_then(|due| due.map(|due| self.engine.until(due, self.host.now())).transpose()) {
            Ok(Some(wait)) => self.sync_within(least.max(Duration::from_millis(wait as u64))),
            Ok(None) => {}
            Err(_) => self.sync_within(self.pace.at_once), // the next step says what's wrong
        }
    }

    fn is_connected(&self) -> bool {
        self.socket.as_ref().is_some_and(|s| s.since.is_some())
    }

    fn take(&mut self, message: Message) {
        match message {
            Message::Close => {
                (self.socket, self.due, self.signed_out) = (None, None, true);
            }
            Message::Waiting(reply) => {
                // Whoever is about to sign out shouldn't hear of changes that could just as well be sent now.
                if self.is_connected() && self.not_before.is_none() && matches!(self.engine.next_due(), Ok(Some(due)) if due > 0) {
                    while !self.signed_out && self.step(true) {}
                }
                let _ = reply.send(self.engine.waiting()); // caller may have timed out
            }
            Message::Work(when, work) => {
                let mark = |engine: &Engine| (engine.waiting_mark(), engine.next_due());
                let before = mark(&self.engine);
                self.engine.unhurried = when == When::Soon;
                work(&mut self.engine);
                self.engine.unhurried = false;
                self.notify(Event::WorkFinished);
                let after = mark(&self.engine);
                if self.engine.must_read_everything(self.host.now()).unwrap_or(true) {
                    self.sync_within(if when == When::AtOnce { self.pace.at_once } else { self.pace.soon });
                } else if after != before {
                    self.sync_when_due(after.1, self.pace.at_once);
                }
            }
            Message::Watch(listener) => {
                self.listeners.retain(|l| l.strong_count() != 0);
                self.listeners.push(listener);
            }
            Message::Retry(failures) => self.sync_within(self.wait_after(failures)),
            Message::ConfirmDeletes(question) => {
                self.engine.confirm_deletes(question);
                self.sync_within(Duration::ZERO);
            }
            Message::UndoDeletes(question) => {
                let _ = self.engine.undo_deletes(question); // if that failed, it asks again
                self.sync_within(Duration::ZERO);
            }
            Message::Wake => {
                // A change of network says so up to four times, and a restless one without end. Then the others count together, a little later.
                let now = Instant::now();
                match self.woken[0].map(|t| t + self.pace.retry).filter(|t| *t > now) {
                    None => self.wake(now),
                    later => self.wake_due = later,
                }
            }
            Message::Socket(number, what) => {
                let Some(open) = self.socket.as_mut().filter(|s| s.number == number) else { return };
                match what {
                    FromSocket::Opened => {
                        open.since = Some(Instant::now());
                        self.complete = false;
                        self.sync_within(Duration::ZERO); // for what was uploaded just before it opened
                    }
                    FromSocket::Text(text) if text == b"pong" => open.asked = false,
                    FromSocket::Text(text) => match self.engine.received(&text, self.host.now()) {
                        Ok(true) => {
                            self.tell_arrived();
                            self.sync_when_due(self.engine.next_due(), Duration::ZERO);
                        }
                        _ => {
                            self.complete = false;
                            self.sync_within(Duration::ZERO);
                        }
                    },
                    FromSocket::Closed => self.lost_socket(),
                }
            }
            Message::Stop => unreachable!("handled in run"),
        }
    }

    fn wake(&mut self, now: Instant) {
        self.woken.rotate_left(1);
        (self.woken[WAKES - 1], self.wake_due) = (Some(now), None);
        self.net.gate.0.lock().unwrap().woke = false;
        self.host.reconnect();
        (self.not_before, self.failures, self.socket_failures, self.socket) = (None, 0, 0, None);
        self.sync_within(Duration::ZERO);
    }

    fn ping(&mut self, now: Instant) {
        let Some(open) = &mut self.socket else { return };
        if open.asked || open.since.is_none() {
            return self.lost_socket();
        }
        open.socket.send("ping");
        (open.asked, open.ping) = (true, now + self.pace.ping);
    }

    fn lost_socket(&mut self) {
        let lasted = self.socket.take().and_then(|s| s.since).is_some_and(|s| s.elapsed() > self.pace.ping);
        self.socket_failures = if lasted { 0 } else { self.socket_failures + 1 };
        self.sync_within(self.wait_after(self.socket_failures));
    }

    /// Longer after each failure, and random, so that devices don't all come back at once.
    fn wait_after(&self, failures: u32) -> Duration {
        let full = self.pace.retry.saturating_mul(1 << failures.min(20)).min(self.pace.longest_wait);
        full.mul_f64(0.5 + f64::from(u16::from_le_bytes(random())) / 131_072.0)
    }

    /// Returns whether there's more to do right away. `all`: also sends what could still wait.
    fn step(&mut self, all: bool) -> bool {
        (self.due, self.not_before) = (None, None);
        let sends = |engine: &Engine| Ok::<_, Error>(engine.waiting()? > 0 && (all || engine.is_due(self.host.now())?));
        if self.state != Some(State::Stopped) && sends(&self.engine).unwrap_or(false) {
            self.set_state(State::Syncing);
        }
        let host = self.host.clone();
        let connected = self.is_connected();
        let complete = connected && self.complete && self.looked.elapsed() < self.pace.look;
        let result = self.engine.round(&self.net, &|| host.now(), complete, all);
        self.complete = connected && matches!(result, Ok((_, true)));
        if !complete {
            self.looked = Instant::now();
        }
        let result = result.map(|(progress, _)| progress);
        if matches!(result, Err(Error::SignedOut)) {
            self.net.gate.1.store(true, Ordering::Release);
            (self.signed_out, self.socket) = (true, None);
            self.set_state(State::SignedOut);
            return false;
        }
        self.tell_arrived();
        if result.is_ok() {
            self.notify(Event::StepSucceeded);
        }
        match result {
            Ok(Progress::More) => {
                self.sync_within(Duration::ZERO);
                return true;
            }
            Ok(Progress::Idle) => {
                self.failures = 0;
                self.sync_when_due(self.engine.held_until(), Duration::ZERO);
                let newer = self.engine.needs_update().unwrap_or(false);
                self.set_state(if newer { State::UpdateNeeded } else { State::UpToDate });
            }
            Ok(Progress::AskAboutDeletes(question)) => self.set_state(State::AskAboutDeletes(question)),
            Err(Error::Stopped) => {
                self.socket = None;
                self.set_state(State::Stopped);
                // It asks again now and then, in case the server changes its mind.
                self.not_before = Some(Instant::now() + self.pace.look);
                self.sync_within(self.pace.look);
                return false;
            }
            Err(why) => {
                self.failures += 1;
                let mut wait = self.wait_after(self.failures);
                self.set_state(match why {
                    Error::Later(seconds) => {
                        wait = wait.max(Duration::from_secs(seconds.unwrap_or(0)));
                        State::Offline
                    }
                    Error::Full => State::Full,
                    other => State::Trouble(format!("{other:?}")),
                });
                self.not_before = Some(Instant::now() + wait);
                self.sync_within(wait);
                return false;
            }
        }
        if self.socket.is_none() && !self.net.gate.over() {
            self.sockets += 1;
            let line = Line { number: self.sockets, to: self.to.clone(), gate: self.net.gate.clone() };
            let socket = self.host.connect(&self.engine.session().credential(), line);
            self.socket = Some(Open { number: self.sockets, socket, since: None, ping: Instant::now() + self.pace.ping, asked: false });
        }
        let looked = if self.complete { self.looked.elapsed() } else { Duration::ZERO };
        self.sync_within(self.pace.look.saturating_sub(looked));
        false
    }

    fn set_state(&mut self, state: State) {
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            self.host.tell(News::State(state));
        }
    }

    fn notify(&self, event: Event) {
        for listener in self.listeners.iter().filter_map(Weak::upgrade) {
            listener(event, &self.engine);
        }
    }

    fn tell_arrived(&self) {
        if self.engine.has_arrived().unwrap_or(false) {
            self.host.tell(News::Arrived);
            self.notify(Event::Arrived);
        }
    }
}
