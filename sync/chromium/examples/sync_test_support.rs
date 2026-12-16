//! Native test fixture. Only the account server is in memory.
#[path = "../../client/tests/common/memory.rs"]
mod memory;

use memory::{Net, START};
use rusqlite::Connection;
use serde_json::json;
use tangent_sync::crypto::Master;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Device, Engine, Session};
use tangent_sync_chromium::{Bridge, Entity, Message, Type};

const PROFILE: &str = "10000000-0000-4000-8000-000000000001";

fn account() -> (Engine, Bridge, Net) {
    let session = Session { account: Bytes([1; 16]), device: Device::new("test"), master: Master::from_bytes(1, [2; 32]), old: Vec::new() };
    let choice = Choice { kinds: ["profile", "password"].map(String::from).into(), ..Default::default() };
    let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
    let mut bridge = Bridge::open(&mut engine, "test", "1").unwrap();
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    memory::sync(&mut engine, &net, &|| START).unwrap();
    bridge.offer(&mut engine, "", "profile", vec![(PROFILE.into(), json!({"title":"Home"}))], START).unwrap();
    bridge.join(&mut engine, &[""], START).unwrap();
    memory::sync(&mut engine, &net, &|| START).unwrap();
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
