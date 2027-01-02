//! When rounds run, on the server in memory. Time only passes when a test says so.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI64};

use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};
use serde_json::{Value, json};

use super::*;
use crate::crypto::Master;
use crate::wire::Bytes;
use crate::{Choice, Device, Key, Session};
use memory::{Dice, START};

#[path = "../../tests/common/memory.rs"]
mod memory;

thread_local!(static STATEMENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) });

/// How often `run` counts what waits.
fn counted(run: impl FnOnce()) -> usize {
    STATEMENTS.take();
    run();
    STATEMENTS.take().iter().filter(|s| s.contains("count(*), max(time)")).count()
}

struct Computer {
    server: Mutex<memory::Net>,
    offline: AtomicBool,
    now: AtomicI64,
    /// Each call, without what is random: the last upload it knows, and what it sends.
    calls: Mutex<Vec<(String, String, Vec<Value>)>>,
}

impl Transport for Computer {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let sent: Value = body.map(|b| serde_json::from_slice(b).unwrap()).unwrap_or_default();
        let ids = sent["records"].as_array().into_iter().flatten().map(|r| r["id"].clone()).collect();
        let after = path.split('&').next().unwrap().to_string() + &sent["after"].to_string();
        self.calls.lock().unwrap().push((method.into(), after, ids));
        if self.offline.load(Ordering::Relaxed) {
            return Err(NoAnswer);
        }
        let server = self.server.lock().unwrap();
        server.0.borrow_mut().now = self.now.load(Ordering::Relaxed);
        server.call(method, path, credential, body)
    }
}

struct Wire;

impl Socket for Wire {
    fn send(&mut self, _: &str) {}
}

impl Host for Computer {
    fn now(&self) -> i64 {
        self.now.load(Ordering::Relaxed)
    }

    fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> {
        Box::new(Wire)
    }

    fn tell(&self, _: News) {}
}

fn device(session: &Session, pace: Pace) -> (Running, Arc<Computer>) {
    let server = memory::Net::new(1, 0);
    server.0.borrow_mut().faults = false;
    let computer = Arc::new(Computer { server: Mutex::new(server), offline: false.into(), now: START.into(), calls: Mutex::default() });
    let choice = Choice { kinds: ["item", "visit", "tabs"].map(String::from).into(), ..Default::default() };
    let db = Connection::open_in_memory().unwrap();
    db.trace_v2(TraceEventCodes::SQLITE_TRACE_STMT, Some(|event| {
        if let TraceEvent::Stmt(_, sql) = event {
            STATEMENTS.with_borrow_mut(|all| all.push(sql.into()));
        }
    }));
    let mut engine = Engine::open(db, session.clone(), choice).unwrap();
    engine.patience = pace.soon.as_millis() as i64;
    let (to, inbox) = channel();
    let (host, gate): (Arc<dyn Host>, _) = (computer.clone(), Gate::default());
    let device = Running {
        engine, host: host.clone(), net: Net { host, gate }, pace, inbox, to, listeners: Vec::new(), due: None, not_before: None, failures: 0,
        signed_out: false, socket: None, sockets: 0, socket_failures: 0, complete: false, looked: Instant::now(), state: None,
    };
    (device, computer)
}

/// What a task did when it always counted.
fn always_count(device: &mut Running, when: When, work: Work) {
    let mark = |engine: &Engine| (engine.waiting_mark(), engine.next_due());
    let before = mark(&device.engine);
    device.engine.unhurried = when == When::Soon;
    work(&mut device.engine);
    device.engine.unhurried = false;
    let after = mark(&device.engine);
    if device.engine.must_read_everything(device.host.now()).unwrap_or(true) {
        device.sync_within(if when == When::AtOnce { device.pace.at_once } else { device.pace.soon });
    } else if after != before {
        device.sync_when_due(after.1, device.pace.at_once);
    }
}

/// The same device twice, each with its own server. The second one always counts.
struct Twins {
    devices: [Running; 2],
    computers: [Arc<Computer>; 2],
    rounds: usize,
    /// Tasks that didn't count.
    quick: usize,
}

impl Twins {
    fn new(pace: Pace) -> Twins {
        let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [2; 32]), old: Vec::new() };
        let [(a, x), (b, y)] = [pace.clone(), pace].map(|pace| device(&session, pace));
        let mut twins = Twins { devices: [a, b], computers: [x, y], rounds: 0, quick: 0 };
        twins.message(|| Message::Wake);
        twins.pass(Duration::ZERO);
        twins.message(|| Message::Socket(1, FromSocket::Opened));
        twins.pass(Duration::ZERO);
        assert_eq!(twins.devices[0].state, Some(State::UpToDate));
        twins
    }

    fn task(&mut self, when: When, work: impl Fn(&mut Engine, i64) + Clone + Send + 'static) {
        let now = self.computers[0].now();
        let [quick, slow] = &mut self.devices;
        let (due, not_before) = (quick.due, quick.not_before);
        let other = work.clone();
        let counts = counted(|| quick.take(Message::Work(when, Box::new(move |e| work(e, now)))));
        always_count(slow, when, Box::new(move |e| other(e, now)));
        assert_eq!((quick.not_before, slow.not_before), (not_before, not_before));
        if counts == 0 {
            self.quick += 1;
            assert_eq!((quick.due, slow.due), (due, due), "counting would have moved the next round");
        }
        self.compare();
    }

    fn edit(&mut self, when: When, kind: &'static str, name: &str) {
        let name = name.to_string();
        self.task(when, move |e, now| e.edit(Key::new(kind, "", &name), json!({"title": now}), now).unwrap());
    }

    fn delete(&mut self, name: &str) {
        let name = name.to_string();
        self.task(When::AtOnce, move |e, now| e.delete(Key::new("item", "", &name), now).unwrap());
    }

    fn message(&mut self, message: impl Fn() -> Message) {
        self.devices.iter_mut().for_each(|d| d.take(message()));
        self.compare();
    }

    fn offline(&self, offline: bool) {
        self.computers.iter().for_each(|c| c.offline.store(offline, Ordering::Relaxed));
    }

    /// Runs what is due after this time, like [`Running::run`].
    fn pass(&mut self, time: Duration) {
        for (device, computer) in self.devices.iter_mut().zip(&self.computers) {
            computer.now.fetch_add(time.as_millis() as i64, Ordering::Relaxed);
            for at in [&mut device.due, &mut device.not_before].into_iter().flatten() {
                *at -= time;
            }
            device.looked -= time;
        }
        let is_due = |d: &Running| d.due.is_some_and(|due| d.not_before.map_or(due, |n| n.max(due)) <= Instant::now());
        for _ in 0..50 {
            let due = self.devices.each_ref().map(is_due);
            assert_eq!(due[0], due[1]);
            if !due[0] {
                return;
            }
            self.rounds += 1;
            for device in &mut self.devices {
                device.step(false);
            }
            self.compare();
        }
        panic!("it never comes to rest");
    }

    /// Both have done the same. Afterwards they also have exactly the same times: waits after a failure are random, and one device runs after the other.
    fn compare(&mut self) {
        let [a, b] = &mut self.devices;
        assert_eq!(*self.computers[0].calls.lock().unwrap(), *self.computers[1].calls.lock().unwrap());
        assert_eq!((&a.state, a.failures, a.engine.waiting()), (&b.state, b.failures, b.engine.waiting()));
        assert_eq!((a.due.is_some(), a.not_before.is_some()), (b.due.is_some(), b.not_before.is_some()));
        (b.due, b.not_before, b.looked) = (a.due, a.not_before, a.looked);
    }

    fn calls(&self) -> usize {
        self.computers[0].calls.lock().unwrap().len()
    }

    fn question(&self) -> Option<Question> {
        if let Some(State::AskAboutDeletes(question)) = &self.devices[0].state { Some(question.clone()) } else { None }
    }
}

const SECOND: Duration = Duration::from_secs(1);

#[test]
fn many_tasks_in_a_row_count_once() {
    let mut twins = Twins::new(Pace::default());
    let (rounds, calls) = (twins.rounds, twins.calls());
    (0..50).for_each(|i| twins.edit(When::AtOnce, "item", &format!("{i}")));
    assert_eq!(twins.quick, 49);
    assert_eq!((twins.rounds, twins.calls()), (rounds, calls));
    twins.pass(SECOND);
    assert_eq!((twins.rounds, twins.calls()), (rounds + 1, calls + 1));
    assert_eq!(twins.devices[0].engine.waiting(), Ok(0));
}

/// History that waits for its time must not hold back what's urgent.
#[test]
fn a_round_that_is_far_off_does_not_hold_back_a_change() {
    let mut twins = Twins::new(Pace::default());
    twins.edit(When::Soon, "visit", "1");
    let calls = twins.calls();
    twins.edit(When::AtOnce, "item", "urgent");
    assert_eq!(twins.quick, 0);
    twins.pass(SECOND);
    assert_eq!(twins.calls(), calls + 1);
    // Here `soon` is the shorter one, and a full read makes tasks use it.
    let mut twins = Twins::new(Pace { soon: SECOND / 10, ..Pace::default() });
    twins.edit(When::AtOnce, "item", "1");
    twins.task(When::Soon, |e, _| e.read_everything().unwrap());
    assert_eq!(twins.quick, 0);
}

#[test]
fn tasks_during_a_retry_wait_cause_no_call() {
    let mut twins = Twins::new(Pace::default());
    twins.offline(true);
    twins.edit(When::AtOnce, "item", "first");
    twins.pass(SECOND);
    assert_eq!(twins.devices[0].state, Some(State::Offline));
    let (calls, quick) = (twins.calls(), twins.quick);
    for i in 0..20 {
        twins.edit(When::AtOnce, "item", &format!("{i}"));
        twins.pass(SECOND / 20);
    }
    assert_eq!((twins.calls(), twins.quick), (calls, quick + 19));
    twins.offline(false);
    twins.pass(Pace::default().longest_wait);
    assert_eq!((twins.devices[0].state.clone(), twins.devices[0].engine.waiting()), (Some(State::UpToDate), Ok(0)));
}

#[test]
fn an_answer_about_deletions_counts_after_more_tasks() {
    let mut twins = Twins::new(Pace::default());
    (0..10).for_each(|i| twins.edit(When::AtOnce, "item", &format!("{i}")));
    twins.pass(SECOND);
    (0..9).for_each(|i| twins.delete(&format!("{i}")));
    twins.pass(SECOND);
    let question = twins.question().expect("a question");
    for i in 0..10 {
        twins.edit(When::AtOnce, "item", "9");
        twins.task(When::AtOnce, |_, _| {});
        twins.pass(SECOND / if i % 2 == 0 { 1 } else { 4 });
        assert_eq!(twins.question(), Some(question.clone()));
    }
    assert!(twins.quick > 20);
    twins.edit(When::AtOnce, "item", "9");
    twins.message(|| Message::ConfirmDeletes(question.clone()));
    twins.pass(Duration::ZERO);
    assert_eq!((twins.question(), twins.devices[0].engine.waiting()), (None, Ok(0)));
}

#[test]
fn a_task_that_changes_nothing_causes_no_round() {
    let mut twins = Twins::new(Pace::default());
    let (due, rounds) = (twins.devices[0].due, twins.rounds);
    (0..5).for_each(|_| twins.task(When::AtOnce, |e, _| drop(e.list("item", "").unwrap())));
    assert_eq!((twins.devices[0].due, twins.quick), (due, 0));
    twins.pass(SECOND);
    assert_eq!(twins.rounds, rounds);
}

#[test]
fn a_round_does_not_count_what_waits() {
    let mut twins = Twins::new(Pace::default());
    twins.edit(When::AtOnce, "item", "1");
    let device = &mut twins.devices[0];
    let counts = counted(|| {
        device.step(false);
    });
    assert_eq!(counts, 0);
    assert_eq!(device.engine.waiting(), Ok(0));
}

/// Whatever happens in between, the same rounds run and send the same.
#[test]
fn counting_less_changes_no_round() {
    let (mut quick, mut questions) = (0, 0);
    for run in 0..60 {
        let mut dice = Dice(run);
        let pace = if run % 4 == 0 { Pace { soon: SECOND / 2, ..Pace::default() } } else { Pace::default() };
        let mut twins = Twins::new(pace);
        for _ in 0..150 {
            let when = if dice.chance(30.0) { When::Soon } else { When::AtOnce };
            let name = dice.roll(12).to_string();
            match dice.roll(24) {
                0..7 => twins.edit(when, ["item", "visit", "tabs"][dice.roll(3)], &name),
                7..10 => twins.delete(&name),
                10..12 => twins.task(when, |_, _| {}),
                12 => (0..12).for_each(|i| twins.delete(&i.to_string())),
                13 if dice.chance(20.0) => twins.task(when, |e, _| e.read_everything().unwrap()),
                14 => twins.offline(dice.chance(50.0)),
                15 => {
                    if let Some(question) = twins.question() {
                        questions += 1;
                        let yes = dice.chance(50.0);
                        twins.message(|| if yes { Message::ConfirmDeletes(question.clone()) } else { Message::UndoDeletes(question.clone()) });
                    }
                }
                16 if dice.chance(30.0) => twins.message(|| Message::Wake),
                17 => {
                    let number = twins.devices[0].sockets;
                    let opens = dice.chance(70.0);
                    twins.message(|| Message::Socket(number, if opens { FromSocket::Opened } else { FromSocket::Closed }));
                }
                18 if dice.chance(3.0) => twins.message(|| Message::Close),
                _ => twins.pass([SECOND / 10, SECOND, SECOND * 10, SECOND * 400][dice.roll(4)]),
            }
        }
        quick += twins.quick;
    }
    assert!(quick > 500 && questions > 20, "{quick} tasks without counting, {questions} answers");
}
