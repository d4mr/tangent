//! What a wake does to a call that's running. Every silence here lasts forever or a few times longer than the patience, so a slow computer changes
//! nothing.

#[path = "common/memory.rs"]
mod memory;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use memory::{Net, START};
use rusqlite::Connection;
use serde_json::json;
use tangent_sync::crypto::{Master, random};
use tangent_sync::live::{Line, News, Pace, Socket, State, When};
use tangent_sync::wire::{Answer, Bytes, Error, NoAnswer};
use tangent_sync::{Choice, Device, Engine, Host, Key, Live, Session, Transport};

/// What happens to one call.
#[derive(Clone, Copy)]
enum Fate {
    /// It never arrives, and nobody says so.
    Swallowed,
    /// The server does what it says, but the answer never comes.
    Stored,
    /// The same, and after this time the connection ends.
    Lost(Duration),
    /// The answer comes in this many parts, each after this time.
    InParts(u32, Duration),
    /// The answer comes after this time, all at once.
    Late(Duration),
    /// The same, but the next call like it takes its place, and then this one never arrives.
    Alone(Duration),
}

const ANY: &str = "";
const RECORDS: &str = "POST /v1/records";
const NEW_STORE: &str = "POST /v1/stores";
const SWITCH: &str = "POST /v1/stores/switch";

struct Far {
    net: Mutex<Net>,
    /// Each waits for the first call that starts like this.
    fates: Mutex<VecDeque<(&'static str, Fate)>>,
    calls: Mutex<Vec<String>>,
    /// How many of them never come back.
    stuck: AtomicUsize,
    /// How many calls there were at each answer.
    answers: Mutex<Vec<usize>>,
    reconnects: AtomicUsize,
    states: Mutex<Vec<State>>,
}

struct Quiet;
impl Socket for Quiet {
    fn send(&mut self, _: &str) {}
}

/// What replaces the master key calls this, and not through [`Live`].
impl Transport for Far {
    fn call(&self, method: &str, path: &str, auth: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        self.call_aloud(method, path, auth, body, &|| {})
    }
}

impl Host for Far {
    fn now(&self) -> i64 {
        START
    }

    fn tell(&self, news: News) {
        if let News::State(state) = news {
            self.states.lock().unwrap().push(state);
        }
    }

    fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> {
        Box::new(Quiet)
    }

    fn reconnect(&self) {
        self.reconnects.fetch_add(1, SeqCst);
    }

    fn call_aloud(&self, method: &str, path: &str, auth: Option<&str>, body: Option<&[u8]>, heard: &dyn Fn()) -> Result<Answer, NoAnswer> {
        let name = format!("{method} {path}");
        let fate = self.fates.lock().unwrap().pop_front_if(|(start, _)| name.starts_with(*start)).map(|(_, fate)| fate);
        self.calls.lock().unwrap().push(name.clone());
        let before = self.count(&name);
        let ask = || self.net.lock().unwrap().call(method, path, auth, body);
        let forever = || {
            self.stuck.fetch_add(1, SeqCst);
            loop {
                std::thread::park();
            }
        };
        match fate {
            None => {}
            Some(Fate::Swallowed) => forever(),
            Some(Fate::Stored) => {
                ask()?;
                forever();
            }
            Some(Fate::Lost(time)) => {
                ask()?;
                std::thread::sleep(time);
                return Err(NoAnswer);
            }
            Some(Fate::InParts(count, time)) => {
                for _ in 0..count {
                    std::thread::sleep(time);
                    heard();
                }
            }
            Some(Fate::Late(time)) => std::thread::sleep(time),
            Some(Fate::Alone(time)) => {
                std::thread::sleep(time);
                if self.count(&name) > before {
                    forever();
                }
            }
        }
        let answer = ask();
        self.answers.lock().unwrap().push(self.count(ANY));
        answer
    }
}

impl Far {
    /// How many calls there were that start like this.
    fn count(&self, start: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|c| c.starts_with(start)).count()
    }

    fn state(&self) -> Option<State> {
        self.states.lock().unwrap().last().cloned()
    }

    fn uploads(&self) -> usize {
        self.net.lock().unwrap().0.borrow().sent.len()
    }

    fn next(&self, start: &'static str, fate: Fate) {
        self.fates.lock().unwrap().push_back((start, fate));
    }

    fn asked(&self) -> bool {
        self.states.lock().unwrap().iter().any(|s| matches!(s, State::AskAboutDeletes(_)))
    }
}

fn open(db: Connection, session: Session) -> Engine {
    Engine::open(db, session, Choice { kinds: ["item".to_string()].into(), ..Default::default() }).unwrap()
}

/// The wait after a failure is an hour, so a call that counts as one ends the test.
fn run(net: Net, engine: Engine, fates: impl IntoIterator<Item = (&'static str, Fate)>, silence: Duration) -> (Arc<Far>, Live) {
    net.0.borrow_mut().faults = false;
    let (calls, stuck, answers, reconnects, states) = Default::default();
    let far = Arc::new(Far { net: Mutex::new(net), fates: Mutex::new(fates.into_iter().collect()), calls, stuck, answers, reconnects, states });
    let hour = Duration::from_secs(3600);
    let pace = Pace { at_once: Duration::from_millis(1), soon: hour, ping: hour, look: hour, retry: hour, longest_wait: hour, silence };
    let live = Live::start(engine, far.clone(), pace);
    (far, live)
}

fn start(fates: impl IntoIterator<Item = (&'static str, Fate)>, silence: Duration) -> (Arc<Far>, Live) {
    let session = Session { account: Bytes(random()), device: Device::new("test"), master: Master::new(1), old: Vec::new() };
    run(Net::new(1, 1), open(Connection::open_in_memory().unwrap(), session), fates, silence)
}

/// Ends the test if the engine is stuck in a call.
#[track_caller]
fn ask<T: Send + 'static>(live: &Live, question: impl FnOnce(&mut Engine) -> T + Send + 'static) -> T {
    let (to, answer) = channel();
    live.with(When::AtOnce, move |engine| to.send(question(engine)).unwrap());
    answer.recv_timeout(PATIENCE).expect("the engine answers")
}

#[track_caller]
fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < PATIENCE, "it never happens");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// How long a test waits for what always happens, on any computer.
const PATIENCE: Duration = Duration::from_secs(30);
const SHORT: Duration = Duration::from_millis(200);
/// More calls than fit into [`PATIENCE`] if each is given up after [`SHORT`].
const ENOUGH: usize = 1000;

fn key(name: &str) -> Key {
    Key::new("item", "", name)
}

fn title(e: &Engine, name: &str) -> Option<String> {
    e.get(&key(name)).unwrap()?.value?["title"].as_str().map(String::from)
}

/// Up to date with 20 items.
#[track_caller]
fn fill(far: &Far, live: &Live) {
    ask(live, |e| (0..20).for_each(|i| e.edit(key(&i.to_string()), json!({"title": "old"}), START).unwrap()));
    until(|| far.state() == Some(State::UpToDate) && ask(live, |e| e.waiting().unwrap()) == 0);
}

fn has_all(e: &Engine) -> bool {
    (0..20).all(|i| title(e, &i.to_string()).is_some_and(|t| t == "old"))
}

#[test]
fn a_dead_call_is_asked_again_over_a_new_connection() {
    let (far, live) = start([(ANY, Fate::Swallowed)], SHORT);
    until(|| far.stuck.load(SeqCst) == 1);
    let before = far.reconnects.load(SeqCst);
    live.wake();
    until(|| far.state() == Some(State::UpToDate));
    assert_eq!(far.reconnects.load(SeqCst), before + 1);
    assert!(!far.states.lock().unwrap().contains(&State::Offline), "it's not a failure");
}

/// The next connection is a new one, also if no call was running.
#[test]
fn a_wake_between_two_calls() {
    let (far, live) = start([], SHORT);
    until(|| far.state() == Some(State::UpToDate));
    let (calls, before) = (far.count(ANY), far.reconnects.load(SeqCst));
    live.wake();
    until(|| far.count(ANY) > calls);
    assert_eq!(far.reconnects.load(SeqCst), before + 1);
}

/// Nobody can know that the server stored it. The next download says so.
#[test]
fn an_upload_is_given_up_after_the_server_stored_it() {
    let (far, live) = start([], SHORT);
    fill(&far, &live);

    // Edits and deletions in one upload, and an edit behind it while it hangs.
    let uploads = far.uploads();
    far.next(RECORDS, Fate::Stored);
    ask(&live, |e| {
        e.edit(key("0"), json!({"title": "new"}), START + 1).unwrap();
        e.edit(key("1"), json!({"title": "new"}), START + 1).unwrap();
        e.delete(key("2"), START + 1).unwrap();
        e.delete(key("3"), START + 1).unwrap();
    });
    until(|| far.stuck.load(SeqCst) == 1);
    live.with(When::AtOnce, |e| e.edit(key("1"), json!({"title": "newest"}), START + 2).unwrap());
    live.wake();
    until(|| ask(&live, |e| e.waiting().unwrap() == 0 && title(e, "1").unwrap() == "newest"));

    let last = far.net.lock().unwrap().0.borrow().sent[uploads..].iter().map(Vec::len).collect::<Vec<_>>();
    assert_eq!(last, [4, 1], "the edit behind it, and nothing twice");
    let titles = ask(&live, |e| ["0", "1", "2", "3", "4"].map(|n| title(e, n)));
    assert_eq!(titles.each_ref().map(Option::as_deref), [Some("new"), Some("newest"), None, None, Some("old")]);
    assert_eq!(ask(&live, |e| e.lost_edits().unwrap().len()), 0);
    assert!(!far.asked());
}

/// Two seconds of patience, a part every 200 ms, and in all twice the patience.
#[test]
fn a_slow_answer_survives_every_wake() {
    let part = Duration::from_millis(200);
    let (far, live) = start([(ANY, Fate::InParts(20, part))], part * 10);
    until(|| far.count(ANY) == 1);
    for _ in 0..10 {
        live.wake();
        std::thread::sleep(part);
    }
    until(|| !far.answers.lock().unwrap().is_empty());
    assert_eq!(far.answers.lock().unwrap()[0], 1, "the first call has the first answer");
}

/// It looks dead each time, but the patience grows until an answer fits.
#[test]
fn wakes_without_end_never_starve_a_slow_server() {
    let (far, live) = start([(ANY, Fate::Late(SHORT * 3)); ENOUGH], SHORT);
    until(|| {
        live.wake();
        far.states.lock().unwrap().contains(&State::UpToDate)
    });
}

/// The worst case: each new try costs the one before it. The downloads in between are answered at once.
#[test]
fn wakes_without_end_never_starve_a_slow_upload() {
    let (far, live) = start([], SHORT);
    fill(&far, &live);
    let uploads = far.uploads();
    far.fates.lock().unwrap().extend([(RECORDS, Fate::Alone(SHORT * 3)); ENOUGH]);
    ask(&live, |e| e.edit(key("0"), json!({"title": "new"}), START + 1).unwrap());
    until(|| {
        live.wake();
        far.uploads() > uploads
    });
    until(|| ask(&live, |e| e.waiting().unwrap()) == 0);
    assert_eq!(far.uploads(), uploads + 1);
}

/// Nobody hears how far an upload is, so a large one gets longer from the start.
#[test]
fn a_large_upload_is_sent_once() {
    let (far, live) = start([], SHORT);
    fill(&far, &live);
    let (calls, uploads) = (far.count(RECORDS), far.uploads());
    far.next(RECORDS, Fate::Alone(SHORT * 4));
    ask(&live, |e| e.edit(key("0"), json!({"title": "x".repeat(100_000)}), START + 1).unwrap());
    until(|| {
        live.wake();
        far.uploads() > uploads
    });
    until(|| ask(&live, |e| e.waiting().unwrap()) == 0);
    assert_eq!(far.count(RECORDS), calls + 1);
}

/// What the host does when a person asks for a new key. Also gives the session that goes with the new password.
fn replace_key(far: &Arc<Far>, live: &Live) -> (Receiver<Result<Session, Error>>, Arc<Mutex<Option<Session>>>) {
    let (send, answer) = channel();
    let (net, port, next) = (far.clone(), live.port(), Arc::new(Mutex::new(None)));
    let new = next.clone();
    live.with(When::AtOnce, move |e| {
        let locks = |session: &Session| {
            *new.lock().unwrap() = Some(session.clone());
            json!({})
        };
        let result = e.replace_master_key(net.as_ref(), &|| START, locks);
        if result.is_ok() {
            port.close();
        }
        send.send(result).unwrap();
    });
    (answer, next)
}

/// Every call of it takes longer than the patience, and wakes come all the time.
#[test]
fn a_new_key_is_never_given_up() {
    let (far, live) = start([], SHORT);
    fill(&far, &live);
    far.fates.lock().unwrap().extend([(NEW_STORE, Fate::Late(SHORT * 3)), (RECORDS, Fate::Late(SHORT * 3)), (SWITCH, Fate::Late(SHORT * 3))]);
    let (answer, _) = replace_key(&far, &live);
    let start = Instant::now();
    let session = loop {
        live.wake();
        if let Ok(result) = answer.recv_timeout(Duration::from_millis(20)) {
            break result.unwrap();
        }
        assert!(start.elapsed() < PATIENCE);
    };
    assert_eq!((far.count(NEW_STORE), far.count(SWITCH)), (2, 1), "one new store and one switch to it");
    let engine = open(live.stop(Duration::ZERO), session);
    assert!(has_all(&engine));
}

/// The server has the new key, and nobody told this device. It asks for the password, and then has everything, also what was never sent.
#[test]
fn the_answer_to_a_new_key_is_lost() {
    let (far, live) = start([], SHORT);
    fill(&far, &live);
    far.next(SWITCH, Fate::Lost(SHORT * 3));
    let (answer, next) = replace_key(&far, &live);
    until(|| {
        live.wake();
        far.count(SWITCH) == 1
    });
    live.with(When::AtOnce, |e| e.edit(key("late"), json!({"title": "edit"}), START + 1).unwrap());
    live.wake();
    assert!(matches!(answer.recv_timeout(PATIENCE).unwrap(), Err(Error::Later(None))));
    until(|| far.state() == Some(State::SignedOut));
    assert_eq!(far.count(SWITCH), 1);

    let session = next.lock().unwrap().take().unwrap();
    let engine = open(live.stop(Duration::ZERO), session);
    let net = std::mem::replace(&mut *far.net.lock().unwrap(), Net::new(1, 1));
    let (far, live) = run(net, engine, [], SHORT);
    until(|| far.state() == Some(State::UpToDate) && ask(&live, |e| e.waiting().unwrap()) == 0);
    assert!(ask(&live, |e| has_all(e) && title(e, "late").unwrap() == "edit" && e.lost_edits().unwrap().is_empty()));
    assert!(!far.asked());
}

/// The server got an old backup, so the device puts everything under the current key again. Each of those calls does its work and is given up.
#[test]
fn a_backup_is_replaced_although_answers_are_lost() {
    for lost in [NEW_STORE, RECORDS, SWITCH] {
        let (far, live) = start([], SHORT);
        fill(&far, &live);
        let backup = far.net.lock().unwrap().0.borrow().store.clone();
        let (answer, _) = replace_key(&far, &live);
        let session = answer.recv_timeout(PATIENCE).unwrap().unwrap();
        let engine = open(live.stop(Duration::ZERO), session);
        let net = std::mem::replace(&mut *far.net.lock().unwrap(), Net::new(1, 1));
        net.0.borrow_mut().store = backup;

        let (far, live) = run(net, engine, [(lost, Fate::Stored)], SHORT);
        until(|| far.stuck.load(SeqCst) == 1);
        assert_ne!(far.state(), Some(State::UpToDate));
        live.wake();
        until(|| far.state() == Some(State::UpToDate) && ask(&live, |e| e.waiting().unwrap()) == 0);
        assert_eq!(far.net.lock().unwrap().0.borrow().store.key, 2, "{lost}");
        assert!(ask(&live, |e| has_all(e) && e.lost_edits().unwrap().is_empty()), "{lost}");
        assert!(!far.asked(), "{lost}");
    }
}
