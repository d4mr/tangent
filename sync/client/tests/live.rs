//! Devices that stay connected by themselves, on the real server. Nobody tells them when to sync.
//!     cargo test --release --test live -- --ignored

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::Dice;
use common::http::Server;
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::account::Who;
use tangent_sync::cookies::{self, Cause, Cookie};
use tangent_sync::live::{Event, Line, Listener, News, Pace, Socket, State, When};
use tangent_sync::wire::{Answer, NoAnswer};
use tangent_sync::{Account, Choice, Device, Engine, Error, Host, Jar, Key, Live, Proofs, Session, Transport};
use tungstenite::Message;

const EMAIL: &str = "ada@example.com";
const PASSWORD: &str = "correct horse battery staple";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// Like a person's devices, but a lot faster.
fn pace() -> Pace {
    Pace { at_once: ms(20), soon: ms(1500), ping: ms(500), look: ms(60_000), retry: ms(50), longest_wait: ms(400) }
}

/// What the platform does for a device, with a network that can be switched off.
#[derive(Clone)]
struct Computer(Arc<Inner>);

struct Inner {
    server: Arc<Server>,
    offline: AtomicBool,
    /// The server takes a call and doesn't answer.
    hanging: AtomicBool,
    /// Cuts the socket once.
    cut: AtomicBool,
    /// Loses the next message.
    skip: AtomicBool,
    /// Sockets take this many milliseconds to open.
    slow: AtomicUsize,
    /// Each call takes this many milliseconds longer.
    far: AtomicUsize,
    calls: AtomicUsize,
    uploads: AtomicUsize,
    connecting: AtomicUsize,
    sockets: AtomicUsize,
    /// The last part of the app's version.
    version: AtomicUsize,
    news: Mutex<Vec<News>>,
}

impl Deref for Computer {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Computer {
    fn new(server: &Arc<Server>) -> Computer {
        let [offline, hanging, cut, skip] = [(); 4].map(|_| AtomicBool::new(false));
        let [slow, far, calls, uploads, connecting, sockets, version] = [(); 7].map(|_| AtomicUsize::new(0));
        Computer(Arc::new(Inner { server: server.clone(), offline, hanging, cut, skip, slow, far, calls, uploads, connecting, sockets, version, news: Mutex::new(Vec::new()) }))
    }

    fn pump(&self, credential: &str, line: &Line, texts: &Receiver<String>) {
        std::thread::sleep(ms(self.slow.load(Relaxed) as u64));
        let mut dead = false;
        let socket = if self.offline.load(Relaxed) { None } else { self.server.try_socket(credential, ms(5)) };
        let Some(mut socket) = socket else { return };
        self.sockets.fetch_add(1, Relaxed);
        line.opened();
        loop {
            let text = match texts.try_recv() {
                Ok(text) => Some(text),
                Err(TryRecvError::Disconnected) => return, // the device dropped it
                Err(TryRecvError::Empty) => None,
            };
            if self.cut.swap(false, Relaxed) {
                return;
            }
            dead |= self.offline.load(Relaxed);
            if dead {
                std::thread::sleep(ms(5)); // it says nothing, swallows what it's given, and never comes back
                continue;
            }
            if text.is_some_and(|t| socket.send(Message::text(t)).is_err()) {
                return;
            }
            match socket.read() {
                Ok(Message::Text(text)) if text.as_str() == "pong" || !self.skip.swap(false, Relaxed) => line.received(text.as_bytes().to_vec()),
                Ok(Message::Close(_)) => return,
                Err(tungstenite::Error::Io(why)) if matches!(why.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(_) => return,
                Ok(_) => {}
            }
        }
    }

    fn state(&self) -> Option<State> {
        self.news.lock().unwrap().iter().rev().find_map(|n| if let News::State(s) = n { Some(s.clone()) } else { None })
    }
}

impl Transport for Computer {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        self.calls.fetch_add(1, Relaxed);
        self.uploads.fetch_add(usize::from((method, path) == ("POST", "/v1/records")), Relaxed);
        if self.hanging.load(Relaxed) {
            std::thread::sleep(Duration::from_secs(20));
        }
        std::thread::sleep(ms(self.far.load(Relaxed) as u64));
        if self.offline.load(Relaxed) {
            return Err(NoAnswer);
        }
        self.server.call_as(&format!("Test/1.0.{}", self.version.load(Relaxed)), method, path, credential, body)
    }
}

struct Wire(Sender<String>);

impl Socket for Wire {
    fn send(&mut self, text: &str) {
        let _ = self.0.send(text.into());
    }
}

impl Host for Computer {
    fn now(&self) -> i64 {
        self.server.now()
    }

    fn connect(&self, credential: &str, line: Line) -> Box<dyn Socket> {
        self.connecting.fetch_add(1, Relaxed);
        let (to, texts) = channel();
        let (this, credential) = (self.clone(), credential.to_string());
        std::thread::spawn(move || {
            this.pump(&credential, &line, &texts);
            line.closed();
        });
        Box::new(Wire(to))
    }

    fn tell(&self, news: News) {
        self.news.lock().unwrap().push(news);
    }
}

struct Mac {
    computer: Computer,
    session: Session,
    live: Option<Live>,
    pace: Pace,
}

const SITE: &str = "example.com";

impl Mac {
    fn start(server: &Arc<Server>, session: Session) -> Mac {
        Mac::with_pace(server, session, pace())
    }

    fn with_pace(server: &Arc<Server>, session: Session, pace: Pace) -> Mac {
        let mut mac = Mac { computer: Computer::new(server), session, live: None, pace };
        mac.run(Connection::open_in_memory().unwrap());
        mac
    }

    fn engine(&self, db: Connection) -> Engine {
        let choice = Choice { kinds: ["item", "visit", "tabs", "space"].iter().chain(cookies::KINDS).map(|k| k.to_string()).collect(), ..Default::default() };
        Engine::open(db, self.session.clone(), choice).unwrap()
    }

    fn run(&mut self, db: Connection) {
        self.live = Some(Live::start(self.engine(db), Arc::new(self.computer.clone()), self.pace.clone()));
    }

    /// Waits until the next part of this device's time has begun. What waits for the end of it then has most of `soon` left.
    fn next_part(&self) {
        let id = self.session.device.id.0;
        let (length, start) = (self.pace.soon.as_millis() as i64, i64::from(u32::from_le_bytes([id[0], id[1], id[2], id[3]])));
        let left = length - (self.computer.server.now() - start).rem_euclid(length);
        std::thread::sleep(ms(left as u64 + 30));
    }

    fn live(&self) -> &Live {
        self.live.as_ref().unwrap()
    }

    fn edit(&self, when: When, kind: &str, name: &str, value: Value) {
        let (key, now) = (Key::new(kind, "", name), self.computer.server.now());
        self.live().with(when, move |e| e.edit(key, value, now).unwrap());
    }

    /// It's connected, has sent everything and makes no more calls. After a socket opens, it looks once more.
    fn settle(&self) {
        let calls = || self.computer.calls.load(Relaxed);
        let (mut last, mut since) = (calls(), Instant::now());
        until("it has nothing to do", ms(10_000), || {
            let busy = self.computer.state() != Some(State::UpToDate) || self.computer.sockets.load(Relaxed) == 0 || self.ask(|e| e.waiting().unwrap()) > 0;
            if busy || calls() != last {
                (last, since) = (calls(), Instant::now());
            }
            since.elapsed() > ms(400)
        });
    }

    /// The browser takes what arrived, and then the site does this to one of its cookies.
    fn cookie(&self, cause: Cause, name: &str, value: &str) {
        let now = self.computer.server.now();
        let rest = [("http_only".to_string(), json!(name == "session"))].into_iter().collect();
        let (domain, path) = (SITE.into(), "/".into());
        let cookie = Cookie { name: name.into(), value: value.into(), domain, path, partition: String::new(), expires: Some(9_000_000_000_000), rest };
        self.ask(move |e| {
            let mut jar = Jar::new(e, "p");
            for change in jar.changes_except(&|_| false, &BTreeSet::new(), now).unwrap() {
                jar.confirm(&change, now).unwrap();
            }
            jar.record(SITE, cookies::Event::Cookie { cause, cookie }, now).unwrap();
            jar.settle(SITE, now).unwrap();
        });
    }

    fn set(&self, name: &str, value: impl ToString) {
        self.cookie(Cause::Inserted, name, &value.to_string());
    }

    /// The values of the site's cookies in the account, as far as this device knows. A removed one is empty.
    fn cookies(&self) -> BTreeMap<String, String> {
        let text = |v: &Value| v.as_str().unwrap().to_string();
        let all = self.ask(|e| e.list("cookie", "p").unwrap());
        all.into_iter().filter_map(|c| c.value).map(|v| (text(&v["name"]), text(&v["value"]))).collect()
    }

    fn sees(&self, name: &str, value: impl ToString) -> bool {
        self.cookies().get(name) == Some(&value.to_string())
    }

    fn uploads(&self) -> usize {
        self.computer.uploads.load(Relaxed)
    }

    fn ask<T: Send + 'static>(&self, question: impl FnOnce(&mut Engine) -> T + Send + 'static) -> T {
        let (to, answer) = channel();
        self.live().with(When::AtOnce, move |e| to.send(question(e)).unwrap());
        answer.recv().unwrap()
    }

    fn all(&self) -> Vec<(String, i64, Value)> {
        let all = self.ask(|e| [e.list("item", "").unwrap(), e.list("visit", "").unwrap()].concat());
        all.into_iter().map(|c| (c.key.name, c.time, c.value.unwrap())).collect()
    }

    fn has(&self, kind: &str, name: &str) -> Option<Value> {
        let key = Key::new(kind, "", name);
        self.ask(move |e| e.get(&key).unwrap()).and_then(|c| c.value)
    }
}

/// How long until this is true.
fn until(what: &str, most: Duration, mut done: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < most, "{what}: not within {most:?}");
        std::thread::sleep(ms(5));
    }
    start.elapsed()
}

fn sessions(server: &Server, count: usize) -> Vec<Session> {
    let account = Account::new(server);
    account.send_code(EMAIL, "sign-up", None).unwrap();
    let mut all = vec![account.create(EMAIL, &server.code(EMAIL), PASSWORD, Device::new("Mac 0")).unwrap().0];
    while all.len() < count {
        let device = Device::new(&format!("Mac {}", all.len()));
        let proofs = Proofs { password: Some(PASSWORD), ..Default::default() };
        assert_eq!(account.sign_in(EMAIL, &proofs, device.clone()).err(), Some(Error::CodeNeeded));
        all.push(account.sign_in(EMAIL, &Proofs { code: Some(&server.code(EMAIL)), ..proofs }, device).unwrap());
    }
    all
}

#[test]
#[ignore = "needs Node and sync/server"]
fn changes_arrive_by_themselves() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    [&a, &b].into_iter().for_each(Mac::settle);

    // At once, over the socket and without a call from the one that receives it.
    let calls = b.computer.calls.load(Relaxed);
    a.edit(When::AtOnce, "item", "tab", json!({"title": "One"}));
    let took = until("a change arrives", ms(1000), || b.has("item", "tab").is_some());
    println!("a change took {took:?}");
    assert_eq!(b.computer.calls.load(Relaxed), calls);
    assert!(b.computer.news.lock().unwrap().contains(&News::Arrived));

    // While nothing is missing, an upload is one call.
    for i in 0..5 {
        a.settle();
        let calls = a.computer.calls.load(Relaxed);
        a.edit(When::AtOnce, "item", "tab", json!({"title": format!("One {i}")}));
        a.settle();
        assert_eq!(a.computer.calls.load(Relaxed) - calls, 1);
    }

    // If both upload at the same moment, the server turns one away. It looks, and tries again.
    for i in 0..20 {
        [(&a, "from a"), (&b, "from b")].into_iter().for_each(|(m, name)| m.edit(When::AtOnce, "item", name, json!(i)));
        std::thread::sleep(ms(i % 7));
    }
    until("both have both", ms(3000), || {
        let all = a.all();
        all == b.all() && all.iter().filter(|(_, _, value)| *value == json!(19)).count() == 2
    });

    // Many changes in a row become few uploads.
    let calls = a.computer.calls.load(Relaxed);
    (0..200).for_each(|i| a.edit(When::AtOnce, "item", "tab", json!({"title": i})));
    until("the last change arrives", ms(2000), || b.has("item", "tab") == Some(json!({"title": 199})));
    assert!(a.computer.calls.load(Relaxed) - calls <= 12, "{} calls", a.computer.calls.load(Relaxed) - calls);

    // History waits a little, also when something urgent goes.
    a.settle();
    a.next_part();
    a.edit(When::Soon, "visit", "1", json!({}));
    std::thread::sleep(ms(300));
    a.edit(When::AtOnce, "item", "tab", json!({"title": "Urgent"}));
    until("something urgent goes", ms(700), || b.has("item", "tab") == Some(json!({"title": "Urgent"})));
    assert_eq!(b.has("visit", "1"), None);
    let before = a.uploads();
    a.edit(When::Soon, "visit", "2", json!({}));
    until("history goes by itself", ms(3000), || b.has("visit", "1").is_some() && b.has("visit", "2").is_some());
    assert_eq!(a.uploads() - before, 1);

    // Nothing happens when there's nothing to do, except pings.
    std::thread::sleep(ms(300));
    let calls = || (a.computer.calls.load(Relaxed), b.computer.calls.load(Relaxed), b.computer.sockets.load(Relaxed));
    let before = calls();
    std::thread::sleep(ms(2500));
    assert_eq!(calls(), before);
}

/// An hour with a mail page open, 200 times as fast: it changes the same three cookies every 5 seconds.
#[test]
#[ignore = "needs Node and sync/server"]
fn cookies_that_change_all_the_time_become_few_uploads() {
    let server = &Arc::new(Server::start());
    let pace = Pace { at_once: ms(5), soon: ms(1500), ping: ms(300), look: ms(9000), ..pace() };
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::with_pace(server, sessions[i].clone(), pace.clone()));
    [&a, &b].into_iter().for_each(Mac::settle);
    a.set("session", "stays");
    a.settle();

    let counts = || [a.uploads(), a.computer.calls.load(Relaxed), b.computer.calls.load(Relaxed)];
    let (start, before) = (Instant::now(), counts());
    for i in 0..720 {
        ["SIDCC", "1PSIDCC", "3PSIDCC"].iter().for_each(|name| a.set(name, i));
        std::thread::sleep((start + ms(25) * (i + 1)).saturating_duration_since(Instant::now()));
    }
    let [uploads, calls, theirs] = std::array::from_fn(|i| counts()[i] - before[i]);
    println!("an hour made {uploads} uploads and {calls} calls, and the other device {theirs} calls");
    until("the last values arrive", ms(2500), || ["SIDCC", "1PSIDCC", "3PSIDCC"].iter().all(|name| b.sees(name, 719)));
    assert!(uploads <= 14, "{uploads} uploads");
    assert!(calls <= uploads + 3, "{calls} calls for {uploads} uploads"); // it also looks twice an hour
    assert!(theirs <= 3, "{theirs} calls by the device that only receives");
}

/// The same hour with pages that open and close all the time, and cookies that change at different times. All of it shares its uploads, and what's
/// urgent takes none of it along.
#[test]
#[ignore = "needs Node and sync/server"]
fn open_tabs_and_cookies_share_their_uploads() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    [&a, &b].into_iter().for_each(Mac::settle);
    a.set("session", "stays");
    a.settle();
    let tabs = |i: usize| a.edit(When::AtOnce, "tabs", "a", json!({"tabs": i}));
    let sees = |i: usize| b.has("tabs", "a") == Some(json!({"tabs": i}));

    // The first list goes at once. What follows waits, also when something urgent goes.
    a.next_part();
    tabs(1);
    until("the first list arrives", ms(700), || sees(1));
    tabs(2);
    a.edit(When::AtOnce, "item", "x", json!("urgent"));
    until("something urgent goes", ms(700), || b.has("item", "x").is_some());
    assert!(sees(1));
    until("the last list arrives", ms(1700), || sees(2));

    // A list that's gone, because its space is or the person no longer wants to share it, doesn't wait.
    tabs(3);
    let (key, now) = (Key::new("tabs", "", "a"), server.now());
    a.live().with(When::AtOnce, move |e| e.delete(key, now).unwrap());
    until("the list is gone", ms(700), || b.has("tabs", "a").is_none());

    // Four spaces and a page, which begin one after the other. With a time for each, they'd need an upload each.
    a.settle();
    let name = |space: usize| format!("space {space}");
    let (start, before) = (Instant::now(), a.uploads());
    for i in 0..375 {
        (0..4).filter(|space| i >= space * 15).for_each(|space| a.edit(When::AtOnce, "tabs", &name(space), json!(i)));
        if i >= 60 {
            a.set("busy", i);
        }
        std::thread::sleep((start + ms(20) * (i as u32 + 1)).saturating_duration_since(Instant::now()));
    }
    let uploads = a.uploads() - before;
    let most = 5 + 1 + start.elapsed().as_millis() as usize / 1500; // each goes at once the first time
    println!("{uploads} uploads, at most {most}");
    assert!(uploads <= most, "{uploads} uploads, at most {most}");
    until("the last values arrive", ms(2500), || (0..4).all(|space| b.has("tabs", &name(space)) == Some(json!(374))) && b.sees("busy", 374));
}

/// Nothing may arrive in a space after the space is gone. So what was waiting goes with it.
#[test]
#[ignore = "needs Node and sync/server"]
fn a_deleted_space_takes_along_what_waits() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    [&a, &b].into_iter().for_each(Mac::settle);
    a.edit(When::AtOnce, "space", "s", json!({"title": "One"}));
    until("the space arrives", ms(1000), || b.has("space", "s").is_some());
    a.next_part();
    a.edit(When::Soon, "visit", "1", json!({}));
    let (key, now) = (Key::new("space", "", "s"), server.now());
    a.live().with(When::AtOnce, move |e| e.delete(key, now).unwrap());
    until("the space is gone", ms(700), || b.has("space", "s").is_none());
    assert!(b.has("visit", "1").is_some());
}

#[test]
#[ignore = "needs Node and sync/server"]
fn a_cookie_that_was_just_sent_waits_but_nothing_else_does() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [mut a, b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    [&a, &b].into_iter().for_each(Mac::settle);
    let soon = |what: &str, done: &dyn Fn() -> bool| assert!(until(what, ms(700), done) < ms(700));

    // The first change goes at once, and the next one when the time is over, with the last value.
    a.next_part();
    a.set("session", 1);
    soon("a new cookie arrives", &|| b.sees("session", 1));
    a.set("other", 1);
    soon("another one doesn't wait for it", &|| b.sees("other", 1));
    (2..5).for_each(|i| a.set("other", i));
    std::thread::sleep(ms(600));
    assert!(b.sees("other", 1));
    let took = until("the last value arrives", ms(1500), || b.sees("other", 4));
    println!("it came {took:?} later");

    // Uploads of another device don't push it out, and don't cost this one a call.
    a.set("other", 5);
    let before = (a.uploads(), a.computer.calls.load(Relaxed));
    (0..20).for_each(|i| {
        b.edit(When::AtOnce, "item", "busy", json!(i));
        std::thread::sleep(ms(30));
    });
    until("the other device's changes arrive", ms(300), || a.has("item", "busy") == Some(json!(19)));
    assert_eq!((a.uploads(), a.computer.calls.load(Relaxed)), before);
    assert!(b.sees("other", 4));

    // Something urgent leaves it behind.
    a.edit(When::AtOnce, "item", "tab", json!("Urgent"));
    soon("something urgent goes", &|| b.has("item", "tab").is_some());
    assert!(b.sees("other", 4));
    until("it goes when the time is over", ms(1700), || b.sees("other", 5));

    // Another cookie of the same site takes it along, and that counts as sending it. A sign-in can be in several of them.
    a.set("other", 6);
    std::thread::sleep(ms(300));
    assert!(b.sees("other", 5));
    a.set("new", 1);
    soon("both arrive", &|| b.sees("new", 1));
    assert!(b.sees("other", 6));
    a.set("other", 7);
    std::thread::sleep(ms(600));
    assert!(b.sees("other", 6));
    until("the last value arrives", ms(1700), || b.sees("other", 7));
    a.set("other", 6);

    // Removing a cookie doesn't wait, however short ago it was sent. If the site keeps setting and removing it, that does.
    a.next_part();
    a.set("short", 1);
    soon("a new cookie arrives", &|| b.sees("short", 1));
    a.cookie(Cause::Expired, "short", "1");
    soon("it's removed again", &|| b.sees("short", ""));
    a.cookie(Cause::Expired, "other", "6");
    soon("it's removed", &|| b.sees("other", ""));
    let before = a.uploads();
    for i in 0..20 {
        a.set("other", i);
        a.cookie(Cause::Expired, "other", &i.to_string());
        std::thread::sleep(ms(30));
    }
    assert_eq!(a.uploads(), before);
    a.set("other", "back");
    until("it's set again", ms(2000), || b.sees("other", "back"));

    // It still waits after a crash. Nothing is lost, and starting isn't a reason to send it.
    a.set("other", "unsent");
    let db = a.live.take().unwrap().stop(Duration::ZERO);
    let before = a.uploads();
    a.run(db);
    std::thread::sleep(ms(600));
    assert!(a.uploads() == before && b.sees("other", "back"));
    until("it arrives after the crash", ms(1500), || b.sees("other", "unsent"));

    // Whoever wants to sign out isn't told that it's unsent, but it's sent.
    a.set("other", "before signing out");
    assert_eq!(a.live().waiting(ms(2000)), Ok(0));
    soon("it arrives before signing out", &|| b.sees("other", "before signing out"));

    // Quitting doesn't wait for its time either.
    a.set("other", "quit");
    let db = a.live.take().unwrap().stop(ms(2000));
    soon("the last value was sent", &|| b.sees("other", "quit"));
    a.run(db);
    a.settle();

    // Signing out and in go at once, each with its cookies.
    a.set("other", "waits");
    a.cookie(Cause::ExpiredOverwrite, "session", "1");
    a.cookie(Cause::ExpiredOverwrite, "other", "waits");
    a.cookie(Cause::ExpiredOverwrite, "new", "1");
    let ended = |m: &Mac| m.ask(|e| e.list("sign-in-ended", "p").unwrap().len());
    soon("signing out arrives", &|| ended(&b) == 1);
    let now = server.now();
    a.ask(move |e| Jar::new(e, "p").record(SITE, cookies::Event::Used, now).unwrap());
    a.set("session", "new");
    soon("signing in arrives", &|| b.ask(|e| e.list("sign-in", "p").unwrap().len()) == 1 && b.sees("session", "new"));
}

/// Slow enough that nothing goes by itself before the question of someone who signs out, and a busy computer doesn't lose the socket.
fn slow_pace() -> Pace {
    Pace { at_once: ms(1000), soon: ms(4000), ping: ms(60_000), retry: ms(2000), longest_wait: ms(2000), ..pace() }
}

/// Signing out stops at once. So all that waits is sent before that, also right after something urgent.
#[test]
#[ignore = "needs Node and sync/server"]
fn signing_out_right_after_an_urgent_change_leaves_nothing_behind() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [mut a, b] = [0, 1].map(|i| Mac::with_pace(server, sessions[i].clone(), slow_pace()));
    [&a, &b].into_iter().for_each(Mac::settle);
    a.next_part();
    a.set("session", "stays");
    a.set("other", 1);
    a.edit(When::AtOnce, "tabs", "a", json!(1));
    until("the first ones arrive", ms(3000), || b.sees("other", 1) && b.has("tabs", "a") == Some(json!(1)));

    a.set("other", 2);
    a.edit(When::AtOnce, "tabs", "a", json!(2));
    a.edit(When::Soon, "visit", "1", json!({}));
    a.edit(When::AtOnce, "item", "tab", json!("Urgent"));
    assert_eq!(a.live().waiting(ms(3000)), Ok(0));
    a.live.take().unwrap().stop(Duration::ZERO);
    until("all of it arrives", ms(3000), || {
        b.sees("other", 2) && b.has("tabs", "a") == Some(json!(2)) && b.has("visit", "1").is_some() && b.has("item", "tab").is_some()
    });
}

#[test]
#[ignore = "needs Node and sync/server"]
fn signing_out_offline_shows_at_once_what_is_unsent() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::with_pace(server, sessions[i].clone(), slow_pace()));
    [&a, &b].into_iter().for_each(Mac::settle);
    let calls = || a.computer.calls.load(Relaxed);
    let waiting = |count: i64| {
        let start = Instant::now();
        assert_eq!(a.live().waiting(ms(3000)), Ok(count));
        assert!(start.elapsed() < ms(900), "the answer took {:?}", start.elapsed());
    };
    a.next_part();
    a.computer.offline.store(true, Relaxed);
    a.edit(When::Soon, "visit", "1", json!({}));
    a.edit(When::AtOnce, "item", "one", json!(1));
    // The socket hasn't noticed yet. One call does, and until the next try there's no other.
    let before = calls();
    waiting(2);
    assert_eq!((calls(), a.computer.state()), (before + 1, Some(State::Offline)));
    a.edit(When::AtOnce, "item", "two", json!(2));
    waiting(3);
    assert_eq!(calls(), before + 1);

    a.computer.offline.store(false, Relaxed);
    a.live().wake();
    until("it's sent later", ms(5000), || ["one", "two"].iter().all(|name| b.has("item", name).is_some()) && b.has("visit", "1").is_some());
}

#[test]
#[ignore = "needs Node and sync/server"]
fn signing_out_leaves_a_question_about_deletions_open() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::with_pace(server, sessions[i].clone(), slow_pace()));
    [&a, &b].into_iter().for_each(Mac::settle);
    (0..6).for_each(|i| a.edit(When::AtOnce, "item", &i.to_string(), json!(i)));
    until("the items arrive", ms(3000), || b.all().len() == 6);
    a.settle();
    let now = server.now();
    a.live().with(When::AtOnce, move |e| (0..5).for_each(|i| e.delete(Key::new("item", "", &i.to_string()), now).unwrap()));
    until("it asks", ms(3000), || matches!(a.computer.state(), Some(State::AskAboutDeletes(_))));
    let asked = a.computer.state();
    let Some(State::AskAboutDeletes(question)) = asked.clone() else { unreachable!() };

    a.next_part();
    let before = a.uploads();
    a.edit(When::Soon, "visit", "1", json!({}));
    a.edit(When::AtOnce, "space", "s", json!({"title": "Urgent"}));
    assert_eq!(a.live().waiting(ms(3000)), Ok(7));
    assert_eq!((a.uploads(), a.computer.state()), (before, asked));
    assert_eq!(b.all().len(), 6);

    // The answer still counts, and then nothing is in the way.
    a.live().confirm_deletes(question);
    assert_eq!(a.live().waiting(ms(3000)), Ok(0));
    until("all of it arrives", ms(3000), || b.all().len() == 2 && b.has("visit", "1").is_some() && b.has("space", "s").is_some());
}

/// A full read can take longer than someone who signs out waits for the number.
#[test]
#[ignore = "needs Node and sync/server"]
fn signing_out_does_not_wait_for_a_full_read() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::with_pace(server, sessions[i].clone(), slow_pace()));
    [&a, &b].into_iter().for_each(Mac::settle);
    a.next_part();
    a.computer.far.store(1000, Relaxed);
    let (now, before) = (server.now(), a.computer.calls.load(Relaxed));
    a.edit(When::Soon, "visit", "1", json!({}));
    a.live().with(When::AtOnce, move |e| {
        e.read_everything().unwrap();
        e.edit(Key::new("item", "", "tab"), json!("Urgent"), now).unwrap();
    });
    let start = Instant::now();
    assert_eq!(a.live().waiting(ms(3000)), Ok(2));
    assert!(start.elapsed() < ms(900), "the answer took {:?}", start.elapsed());
    assert_eq!(a.computer.calls.load(Relaxed), before);

    a.computer.far.store(0, Relaxed);
    until("the full read is done and the change is sent", ms(6000), || b.has("item", "tab").is_some());
    until("history goes by itself", ms(8000), || b.has("visit", "1").is_some());
}

/// Two devices with the same page open. Each has its own time, and in the end both have the last value.
#[test]
#[ignore = "needs Node and sync/server"]
fn two_devices_can_change_the_same_cookie_all_the_time() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let macs = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    macs.iter().for_each(Mac::settle);
    macs[0].set("session", "stays");
    until("the sign-in arrives", ms(1000), || macs[1].sees("session", "stays"));
    macs.iter().for_each(Mac::settle);
    let before: usize = macs.iter().map(Mac::uploads).sum();
    let start = Instant::now();
    for i in 0..200 {
        macs[i % 2].set("busy", i);
        std::thread::sleep(ms(20));
    }
    let uploads = macs.iter().map(Mac::uploads).sum::<usize>() - before;
    let most = 2 * (2 + start.elapsed().as_millis() as usize / 1500);
    assert!(uploads <= most, "{uploads} uploads, at most {most}");
    until("both have the last value", ms(4000), || macs.iter().all(|m| m.sees("busy", 199) && m.ask(|e| e.waiting().unwrap()) == 0));
}

/// Published clients pass every text frame, including `devices`, to Line::received.
#[test]
#[ignore = "needs Node and sync/server"]
fn device_hints_are_harmless_to_older_clients() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let a = Mac::start(server, sessions[0].clone());
    a.edit(When::AtOnce, "item", "tab", json!("One"));
    a.settle();
    let before = a.all();
    let calls = a.computer.calls.load(Relaxed);
    let connects = a.computer.connecting.load(Relaxed);
    let news = a.computer.news.lock().unwrap().len();

    let caught_up = |n| {
        until("one catch-up read", ms(3000), || a.computer.calls.load(Relaxed) >= calls + n);
        a.settle();
        assert_eq!(a.computer.calls.load(Relaxed), calls + n);
        assert_eq!(a.computer.connecting.load(Relaxed), connects);
        assert_eq!(a.all(), before);
        assert!(a.computer.news.lock().unwrap()[news..].iter().all(|n| matches!(n, News::Arrived)));
    };
    let account = Account::new(&**server);
    let proofs = || Proofs { password: Some(PASSWORD), ..Default::default() };
    let device = Device::new("Guest");
    assert_eq!(account.sign_in(EMAIL, &proofs(), device.clone()).err(), Some(Error::CodeNeeded));
    let guest = account.sign_in(EMAIL, &Proofs { code: Some(&server.code(EMAIL)), ..proofs() }, device).unwrap();
    caught_up(1);
    account.sign_out(Some(&sessions[0]), Who::Only(&[guest.device.id]), EMAIL, &proofs()).unwrap();
    caught_up(2);

    let b = Mac::start(server, sessions[1].clone());
    b.edit(When::AtOnce, "item", "tab", json!("Two"));
    until("next upload arrives on the same socket", ms(3000), || a.has("item", "tab") == Some(json!("Two")));
    assert_eq!(a.computer.connecting.load(Relaxed), connects);
    assert_eq!(a.computer.calls.load(Relaxed), calls + 2);
}

/// What the socket doesn't deliver is noticed, although the device that misses it has nothing to send itself.
#[test]
#[ignore = "needs Node and sync/server"]
fn nothing_is_missed() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    let sockets = || b.computer.sockets.load(Relaxed);
    let arrives = |name: &str, most: u64| until(name, ms(most), || b.has("item", name).is_some());
    until("both connect", ms(5000), || a.computer.sockets.load(Relaxed) == 1 && sockets() == 1);
    std::thread::sleep(ms(200));

    // One message gets lost. The next one shows the gap.
    b.computer.skip.store(true, Relaxed);
    a.edit(When::AtOnce, "item", "lost", json!(1));
    until("the message is lost", ms(1000), || !b.computer.skip.load(Relaxed));
    assert_eq!(b.has("item", "lost"), None);
    a.edit(When::AtOnce, "item", "after it", json!(1));
    arrives("lost", 1000);

    // Or its own upload does, because the server turns it away.
    until("the next number is known", ms(1000), || b.has("item", "after it").is_some());
    b.computer.skip.store(true, Relaxed);
    a.edit(When::AtOnce, "item", "lost again", json!(1));
    until("the message is lost", ms(1000), || !b.computer.skip.load(Relaxed));
    b.edit(When::AtOnce, "item", "its own", json!(1));
    arrives("lost again", 1000);
    until("its own upload arrives", ms(1000), || a.has("item", "its own").is_some());

    // The socket breaks. It opens again long before a missing pong would show it.
    let before = sockets();
    b.computer.cut.store(true, Relaxed);
    until("the socket opens again", ms(400), || sockets() > before);

    // Something is uploaded after the last download and before the socket opens.
    std::thread::sleep(ms(200));
    b.computer.slow.store(300, Relaxed);
    let (before, calls) = (sockets(), b.computer.calls.load(Relaxed));
    b.computer.cut.store(true, Relaxed);
    until("the last download", ms(1000), || b.computer.calls.load(Relaxed) > calls);
    std::thread::sleep(ms(30));
    a.edit(When::AtOnce, "item", "in between", json!(1));
    std::thread::sleep(ms(100));
    assert_eq!((sockets(), b.has("item", "in between")), (before, None));
    arrives("in between", 400);

    // The connection dies without a word, and the network is back soon. Only the missing pong shows it.
    b.computer.slow.store(0, Relaxed);
    std::thread::sleep(ms(200));
    b.computer.offline.store(true, Relaxed);
    std::thread::sleep(ms(20));
    a.edit(When::AtOnce, "item", "into the void", json!(1));
    std::thread::sleep(ms(100));
    b.computer.offline.store(false, Relaxed);
    arrives("into the void", 2500);
}

#[test]
#[ignore = "needs Node and sync/server"]
fn a_lost_network_comes_back() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, mut b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    a.edit(When::AtOnce, "item", "tab", json!("One"));
    until("a change arrives", ms(5000), || b.has("item", "tab").is_some());

    // The connection dies without a word. The missing pong shows it, and edits on both sides meet again.
    b.computer.offline.store(true, Relaxed);
    a.edit(When::AtOnce, "item", "tab", json!("Two"));
    b.edit(When::AtOnce, "item", "other", json!("Offline"));
    until("the device notices", ms(3000), || b.computer.state() == Some(State::Offline));
    std::thread::sleep(ms(1500));
    let calls = b.computer.calls.load(Relaxed);
    std::thread::sleep(ms(1000));
    let tries = b.computer.calls.load(Relaxed) - calls;
    assert!((1..=6).contains(&tries), "{tries} tries in a second");
    b.computer.offline.store(false, Relaxed);
    until("both sides meet", ms(2000), || b.has("item", "tab") == Some(json!("Two")) && a.has("item", "other").is_some());

    // Quitting sends the last change, but doesn't wait for a server that hangs. The next start sends it then.
    b.edit(When::Soon, "visit", "last", json!({}));
    let db = b.live.take().unwrap().stop(ms(2000));
    until("the last change was sent", ms(1000), || a.has("visit", "last").is_some());
    b.run(db);
    until("it runs again", ms(3000), || b.computer.state() == Some(State::UpToDate));
    b.computer.hanging.store(true, Relaxed);
    b.edit(When::AtOnce, "item", "unsent", json!(1));
    let start = Instant::now();
    let db = b.live.take().unwrap().stop(ms(300));
    assert!(start.elapsed() < ms(1000), "quitting took {:?}", start.elapsed());
    b.computer.hanging.store(false, Relaxed);
    assert_eq!(a.has("item", "unsent"), None);
    b.run(db);
    until("the next start sends it", ms(3000), || a.has("item", "unsent").is_some());

    // Signed out elsewhere: it stops at once, keeps its data, and goes on after signing in.
    Account::new(&**server).sign_out(Some(&sessions[0]), Who::Only(&[sessions[1].device.id]), EMAIL, &Proofs { password: Some(PASSWORD), ..Default::default() }).unwrap();
    until("it notices", ms(2000), || b.computer.state() == Some(State::SignedOut));
    b.edit(When::AtOnce, "item", "while signed out", json!(1));
    let calls = b.computer.calls.load(Relaxed);
    std::thread::sleep(ms(800));
    assert_eq!(b.computer.calls.load(Relaxed), calls);
    let db = b.live.take().unwrap().stop(ms(300));
    let account = Account::new(&**server);
    let (proofs, device) = (Proofs { password: Some(PASSWORD), ..Default::default() }, Device::new("Mac 1"));
    assert_eq!(account.sign_in(EMAIL, &proofs, device.clone()).err(), Some(Error::CodeNeeded));
    b.session = account.sign_in(EMAIL, &Proofs { code: Some(&server.code(EMAIL)), ..proofs }, device).unwrap();
    b.run(db);
    until("what it changed meanwhile arrives", ms(3000), || a.has("item", "while signed out").is_some());
}

/// Without patience, nothing new goes out: the person may have just turned off what's waiting, or signed out.
#[test]
#[ignore = "needs Node and sync/server"]
fn stopping_at_once_sends_nothing_more() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, mut b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    for (i, far) in [0, 0, 40, 40, 40, 70, 70, 300].into_iter().enumerate() {
        b.settle();
        // It has missed something. So the server turns its upload away, and it looks what's new before it tries again.
        b.computer.skip.store(true, Relaxed);
        a.edit(When::AtOnce, "item", "missed", json!(i));
        until("the message is lost", ms(1000), || !b.computer.skip.load(Relaxed));
        b.computer.far.store(far, Relaxed);
        let (name, before) = (format!("unsent {i}"), b.computer.calls.load(Relaxed));
        b.edit(When::AtOnce, "item", &name, json!(i));
        if far > 0 {
            until("it uploads, or looks what's new", ms(1000), || b.computer.calls.load(Relaxed) > before + i % 2);
            std::thread::sleep(ms(far as u64 / 3));
        }
        let started = || (b.computer.calls.load(Relaxed), b.computer.sockets.load(Relaxed));
        let (before, live) = (started(), b.live.take().unwrap());
        let db = live.stop(Duration::ZERO);
        std::thread::sleep(ms(500));
        assert_eq!(started(), before, "{name}: a call or a socket after the stop");
        assert_eq!(a.has("item", &name), None);
        b.computer.far.store(0, Relaxed);
        b.run(db);
        until("the next start sends it", ms(3000), || a.has("item", &name).is_some());
    }
    // Stop after the first download succeeds, before the worker can ask the host for a socket.
    b.settle();
    let db = b.live.take().unwrap().stop(Duration::ZERO);
    let before = b.computer.connecting.load(Relaxed);
    let live = Live::paused(b.engine(db), Arc::new(b.computer.clone()), pace());
    let port = live.port();
    let (done, stopped) = channel();
    let listener: Arc<Listener> = Arc::new(move |event, _| {
        if matches!(event, Event::StepSucceeded) {
            port.stop(Duration::ZERO);
            done.send(()).unwrap();
        }
    });
    assert!(live.port().watch(Arc::downgrade(&listener)));
    live.wake();
    stopped.recv_timeout(ms(3000)).unwrap();
    live.stop(Duration::ZERO);
    assert_eq!(b.computer.connecting.load(Relaxed), before, "a socket after the stop");
}

/// A version that damages data is stopped. It keeps working by itself, and what changed meanwhile is sent after the update.
#[test]
#[ignore = "needs Node and sync/server"]
fn a_stopped_version_waits_for_its_update() {
    let server = &Arc::new(Server::start());
    let sessions = sessions(server, 2);
    let [a, mut b] = [0, 1].map(|i| Mac::start(server, sessions[i].clone()));
    a.computer.version.store(1, Relaxed);
    let state = |m: &Mac| m.computer.state();
    until("both connect", ms(5000), || [&a, &b].iter().all(|m| state(m) == Some(State::UpToDate) && m.computer.sockets.load(Relaxed) == 1));

    let stop = |versions: Value| server.hook("stop", json!({"versions": versions}));
    stop(json!([{"app": "Test", "before": "1.0.1"}]));
    b.edit(When::AtOnce, "item", "first", json!(1));
    until("it notices with its next call", ms(1000), || state(&b) == Some(State::Stopped));
    let (calls, news) = (b.computer.calls.load(Relaxed), b.computer.news.lock().unwrap().len());
    b.edit(When::AtOnce, "item", "second", json!(2));
    a.edit(When::AtOnce, "item", "other", json!(3));
    std::thread::sleep(ms(800));
    assert_eq!((b.has("item", "first"), b.has("item", "second")), (Some(json!(1)), Some(json!(2))), "it still works by itself");
    assert_eq!(b.has("item", "other"), None, "its socket is closed");
    assert_eq!((a.has("item", "first"), a.has("item", "second"), state(&a)), (None, None, Some(State::UpToDate)));
    assert_eq!(b.computer.calls.load(Relaxed), calls, "it leaves the server alone");
    assert_eq!(b.computer.news.lock().unwrap().len(), news, "and says it once");

    let db = b.live.take().unwrap().stop(ms(300));
    b.run(db);
    until("starting it again changes nothing", ms(1000), || b.computer.news.lock().unwrap().len() > news);
    assert_eq!(state(&b), Some(State::Stopped));
    let db = b.live.take().unwrap().stop(ms(300));
    b.computer.version.store(1, Relaxed);
    b.run(db);
    until("the update sends and gets everything", ms(3000), || a.has("item", "second").is_some() && a.has("item", "first").is_some() && b.has("item", "other").is_some());
    until("it's connected", ms(1000), || state(&b) == Some(State::UpToDate));

    // Stopped by mistake: it goes on without an update.
    stop(json!([{"app": "Test", "before": "1.0.2"}]));
    b.edit(When::AtOnce, "item", "third", json!(3));
    until("it's stopped", ms(1000), || state(&b) == Some(State::Stopped));
    stop(json!([]));
    b.live().wake();
    until("it goes on", ms(1000), || a.has("item", "third").is_some() && state(&b) == Some(State::UpToDate));
}

/// Networks come and go, sockets break, calls get lost and apps quit. Left alone, all devices end up the same.
#[test]
#[ignore = "needs Node and sync/server"]
fn devices_left_alone_agree() {
    let runs = std::env::var("RUNS").ok().and_then(|r| r.parse().ok()).unwrap_or(5);
    let first = std::env::var("SEED").or_else(|_| std::env::var("START_SEED")).ok().and_then(|r| r.parse().ok()).unwrap_or(0);
    for run in first..first + runs {
        let mut dice = Dice(run);
        let server = &Arc::new(Server::start());
        let mut macs: Vec<Mac> = sessions(server, 3).into_iter().map(|s| Mac::start(server, s)).collect();
        *server.faults.lock().unwrap() = Some(Dice(run + 1_000_000));
        for step in 0..150 {
            let mac = &mut macs[dice.roll(3)];
            let when = if dice.chance(30.0) { When::Soon } else { When::AtOnce };
            match dice.roll(20) {
                0..13 => mac.edit(when, ["item", "visit"][dice.roll(2)], &format!("name {}", dice.roll(6)), json!({"n": step})),
                13..15 => drop(mac.computer.offline.fetch_not(Relaxed)),
                15 => mac.computer.cut.store(true, Relaxed),
                16 => mac.live().wake(),
                17 => {
                    let patience = if dice.chance(50.0) { 0 } else { dice.roll(50) as u64 };
                    let calls = mac.computer.calls.load(Relaxed);
                    let db = mac.live.take().unwrap().stop(ms(patience));
                    let calls = mac.computer.calls.load(Relaxed) - calls;
                    assert!(patience > 0 || calls <= 1, "{calls} calls after a stop in step {step} of run {run}"); // one may have been starting
                    mac.run(db);
                }
                _ => std::thread::sleep(ms(dice.roll(120) as u64)),
            }
        }
        *server.faults.lock().unwrap() = None;
        macs.iter().for_each(|m| m.computer.offline.store(false, Relaxed));
        let mut lists = Vec::new();
        until(&format!("run {run}: all the same"), ms(8000), || {
            lists = macs.iter().map(Mac::all).collect();
            !lists[0].is_empty() && lists.iter().all(|l| *l == lists[0]) && macs.iter().all(|m| m.ask(|e| e.waiting().unwrap()) == 0)
        });
    }
}
