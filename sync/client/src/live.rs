//! Keeps a device in sync by itself: the loop of 5.4 whenever there's something to do, and the socket of 7.3 in between.
//!
//! The engine lives on one thread. Everyone else hands it work, so nothing waits for the network except that thread.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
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
    pub soon: Duration,
    pub ping: Duration,
    /// In case the socket missed something.
    pub look: Duration,
    /// The first wait after a failure. It doubles up to `longest_wait`.
    pub retry: Duration,
    pub longest_wait: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        let seconds = Duration::from_secs;
        Self { at_once: seconds(1), soon: seconds(300), ping: seconds(60), look: seconds(1800), retry: seconds(5), longest_wait: seconds(900) }
    }
}

type Work = Box<dyn FnOnce(&mut Engine) + Send>;

enum Message {
    Work(When, Work),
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
}

impl Line {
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

pub struct Live {
    to: Sender<Message>,
    end: Arc<Mutex<Option<Instant>>>,
    thread: Option<JoinHandle<rusqlite::Connection>>,
}

impl Live {
    pub fn start(engine: Engine, host: Arc<dyn Host>, pace: Pace) -> Live {
        let (to, inbox) = channel();
        let end = Arc::new(Mutex::new(None));
        let net = Net { host: host.clone(), end: end.clone() };
        let device = Running {
            engine, host, net, pace, inbox, to: to.clone(), due: Some(Instant::now()), not_before: None, failures: 0,
            signed_out: false, socket: None, sockets: 0, socket_failures: 0, state: None,
        };
        let thread = std::thread::Builder::new().name("sync".into()).spawn(move || device.run()).expect("a thread");
        Live { to, end, thread: Some(thread) }
    }

    /// Runs `work` on the engine's thread, in the order of the calls, and then syncs what it changed.
    pub fn with(&self, when: When, work: impl FnOnce(&mut Engine) + Send + 'static) {
        let _ = self.to.send(Message::Work(when, Box::new(work)));
    }

    /// The person said yes to this question, however long ago it was asked.
    pub fn confirm_deletes(&self, question: Question) {
        let _ = self.to.send(Message::ConfirmDeletes(question));
    }

    /// The person said no, so all of it arrives again.
    pub fn undo_deletes(&self, question: Question) {
        let _ = self.to.send(Message::UndoDeletes(question));
    }

    /// The computer woke up, or the network changed.
    pub fn wake(&self) {
        let _ = self.to.send(Message::Wake);
    }

    /// Finishes all work handed over so far and tries to send it, for at most `patience`. What couldn't be sent is sent next time. After that
    /// no call starts any more, and without patience none from now on. Only what's already under way may still arrive.
    pub fn stop(mut self, patience: Duration) -> rusqlite::Connection {
        self.end_within(patience);
        self.thread.take().expect("it runs until here").join().expect("the sync thread doesn't panic")
    }

    fn end_within(&self, patience: Duration) {
        *self.end.lock().expect("no panic while locked") = Some(Instant::now() + patience);
        let _ = self.to.send(Message::Stop);
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.end_within(Duration::ZERO);
    }
}

/// Calls that don't start after the patience of [`Live::stop`] is over, and don't outlast it.
struct Net {
    host: Arc<dyn Host>,
    end: Arc<Mutex<Option<Instant>>>,
}

impl Net {
    fn over(&self) -> bool {
        self.end.lock().expect("no panic while locked").is_some_and(|end| Instant::now() >= end)
    }
}

impl Transport for Net {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        if self.over() {
            return Err(NoAnswer);
        }
        let (to, answer) = channel();
        let host = self.host.clone();
        let (method, path, credential, body) = (method.to_string(), path.to_string(), credential.map(String::from), body.map(Vec::from));
        std::thread::spawn(move || to.send(host.call(&method, &path, credential.as_deref(), body.as_deref())));
        loop {
            match answer.recv_timeout(Duration::from_millis(50)) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Disconnected) => return Err(NoAnswer),
                Err(RecvTimeoutError::Timeout) if self.over() => return Err(NoAnswer),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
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
    to: Sender<Message>,
    /// When to run the next step, but not before `not_before`.
    due: Option<Instant>,
    not_before: Option<Instant>,
    failures: u32,
    signed_out: bool,
    socket: Option<Open>,
    sockets: u64,
    socket_failures: u32,
    state: Option<State>,
}

impl Running {
    fn run(mut self) -> rusqlite::Connection {
        loop {
            let due = self.due.map(|d| self.not_before.map_or(d, |n| n.max(d)));
            let ping = self.socket.as_ref().map(|s| s.ping);
            let wait = [due, ping].into_iter().flatten().min().map_or(self.pace.look, |t| t.saturating_duration_since(Instant::now()));
            match self.inbox.recv_timeout(wait) {
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(message) => self.take(message),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if self.socket.as_ref().is_some_and(|s| s.ping <= now) {
                self.ping(now);
            }
            if due.is_some_and(|d| d <= now) {
                self.step();
            }
        }
        // The last try, with whatever patience is left.
        self.socket = None;
        while !self.signed_out && self.engine.waiting().is_ok_and(|n| n > 0) {
            if !matches!(self.engine.step(&self.net, &|| self.host.now()), Ok(Progress::More)) {
                break;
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

    fn take(&mut self, message: Message) {
        match message {
            Message::Work(when, work) => {
                let before = self.engine.waiting_mark();
                work(&mut self.engine);
                if self.engine.waiting_mark() != before || self.engine.must_read_everything(self.host.now()).unwrap_or(true) {
                    self.sync_within(if when == When::AtOnce { self.pace.at_once } else { self.pace.soon });
                }
            }
            Message::ConfirmDeletes(question) => {
                self.engine.confirm_deletes(question);
                self.sync_within(Duration::ZERO);
            }
            Message::UndoDeletes(question) => {
                let _ = self.engine.undo_deletes(question); // if that failed, it asks again
                self.sync_within(Duration::ZERO);
            }
            Message::Wake => {
                (self.not_before, self.failures, self.socket_failures, self.socket) = (None, 0, 0, None);
                self.sync_within(Duration::ZERO);
            }
            Message::Socket(number, what) => {
                let Some(open) = self.socket.as_mut().filter(|s| s.number == number) else { return };
                match what {
                    FromSocket::Opened => {
                        open.since = Some(Instant::now());
                        self.sync_within(Duration::ZERO); // for what was uploaded just before it opened
                    }
                    FromSocket::Text(text) if text == b"pong" => open.asked = false,
                    FromSocket::Text(text) => match self.engine.received(&text, self.host.now()) {
                        Ok(true) => self.tell_arrived(),
                        _ => self.sync_within(Duration::ZERO),
                    },
                    FromSocket::Closed => self.lost_socket(),
                }
            }
            Message::Stop => unreachable!("handled in run"),
        }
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

    fn step(&mut self) {
        (self.due, self.not_before) = (None, None);
        if self.state != Some(State::Stopped) && self.engine.waiting().is_ok_and(|n| n > 0) {
            self.set_state(State::Syncing);
        }
        let host = self.host.clone();
        let result = self.engine.step(&self.net, &|| host.now());
        self.tell_arrived();
        match result {
            Ok(Progress::More) => return self.sync_within(Duration::ZERO),
            Ok(Progress::Idle) => {
                self.failures = 0;
                let newer = self.engine.needs_update().unwrap_or(false);
                self.set_state(if newer { State::UpdateNeeded } else { State::UpToDate });
            }
            Ok(Progress::AskAboutDeletes(question)) => self.set_state(State::AskAboutDeletes(question)),
            Err(Error::SignedOut) => {
                (self.signed_out, self.socket) = (true, None);
                return self.set_state(State::SignedOut);
            }
            Err(Error::Stopped) => {
                self.socket = None;
                self.set_state(State::Stopped);
                // It asks again now and then, in case the server changes its mind.
                self.not_before = Some(Instant::now() + self.pace.look);
                return self.sync_within(self.pace.look);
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
                return self.sync_within(wait);
            }
        }
        if self.socket.is_none() && !self.net.over() {
            self.sockets += 1;
            let line = Line { number: self.sockets, to: self.to.clone() };
            let socket = self.host.connect(&self.engine.session().credential(), line);
            self.socket = Some(Open { number: self.sockets, socket, since: None, ping: Instant::now() + self.pace.ping, asked: false });
        }
        self.sync_within(self.pace.look);
    }

    fn set_state(&mut self, state: State) {
        if self.state.as_ref() != Some(&state) {
            self.state = Some(state.clone());
            self.host.tell(News::State(state));
        }
    }

    fn tell_arrived(&self) {
        if self.engine.has_arrived().unwrap_or(false) {
            self.host.tell(News::Arrived);
        }
    }
}
