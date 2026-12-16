use std::sync::{Arc, atomic::{AtomicUsize, Ordering}, mpsc::channel};
use std::time::Duration;

use rusqlite::Connection;
use tangent_sync::crypto::Master;
use tangent_sync::live::{Line, News, Pace, Socket, When};
use tangent_sync::wire::{Answer, Bytes, NoAnswer};
use tangent_sync::{Choice, Device, Engine, Host, Live, Session, Transport};

#[derive(Default)]
struct Offline(AtomicUsize);

impl Transport for Offline {
    fn call(&self, _: &str, _: &str, _: Option<&str>, _: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(NoAnswer)
    }
}

impl Host for Offline {
    fn now(&self) -> i64 { 1_765_843_200_000 }
    fn tell(&self, _: News) {}
    fn connect(&self, _: &str, _: Line) -> Box<dyn Socket> { panic!("offline") }
}

#[test]
fn stop_does_not_wait_for_the_engine() {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [2; 32]), old: Vec::new() };
    let engine = Engine::open(Connection::open_in_memory().unwrap(), session, Choice::default()).unwrap();
    let host = Arc::new(Offline::default());
    let live = Live::start(engine, host.clone(), Pace::default());
    let (entered, blocked) = channel();
    let (release, wait) = channel();
    live.with(When::AtOnce, move |_| {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
    });
    blocked.recv().unwrap();
    let calls = host.0.load(Ordering::SeqCst);
    let port = live.port();
    port.close();
    assert!(!port.is_open());
    assert!(!port.with(When::AtOnce, |_| panic!("accepted after stop")));
    live.wake();
    release.send(()).unwrap();
    live.stop(Duration::from_secs(1));
    assert_eq!(host.0.load(Ordering::SeqCst), calls);
}
