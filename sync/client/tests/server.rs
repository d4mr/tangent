//! The library against the real server, running on this computer. Needs Node, and `npm install` in `sync/server`:
//!     cargo test --release --test server -- --ignored

mod common;

use common::http::Server;
use common::{DAY, Dice};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::account::Who;
use tangent_sync::{Account, Choice, Contents, Device, Engine, Error, Key, Progress, Proofs, Session, Transport, new_id};
use tungstenite::Message;

const EMAIL: &str = "ada@example.com";
const FIRST: &str = "correct horse battery staple";
const SECOND: &str = "another long password, really";
const KINDS: [&str; 8] = ["profile", "space", "item", "password", "setting", "visit", "tabs", "x-large"];

fn engine(session: &Session, db: Connection) -> Engine {
    let choice = Choice { kinds: KINDS.map(String::from).into(), ..Default::default() };
    Engine::open(db, session.clone(), choice).unwrap()
}

fn new_engine(session: &Session) -> Engine {
    engine(session, Connection::open_in_memory().unwrap())
}

fn sync(server: &Server, e: &mut Engine) -> Result<Progress, Error> {
    common::sync(e, server, &|| server.now())
}

fn idle(server: &Server, e: &mut Engine) {
    assert_eq!(sync(server, e), Ok(Progress::Idle));
}

/// Everything a device has, with times.
fn all(e: &Engine, profiles: &[String]) -> Vec<Contents> {
    let places = std::iter::once("").chain(profiles.iter().map(String::as_str));
    let mut all: Vec<Contents> = places.flat_map(|p| KINDS.iter().flat_map(move |k| e.list_with_deletions(k, p).unwrap())).collect();
    all.sort_by(|a, b| a.key.cmp(&b.key));
    all
}

fn code(code: &str) -> Proofs<'_> {
    Proofs { code: Some(code), ..Default::default() }
}

fn password(password: &str) -> Proofs<'_> {
    Proofs { password: Some(password), ..Default::default() }
}

fn sign_in_anew(server: &Server, word: &str, name: &str) -> Session {
    let (account, device) = (Account::new(server), Device::new(name));
    assert_eq!(account.sign_in(EMAIL, &password(word), device.clone()).err(), Some(Error::CodeNeeded));
    let sent = server.code(EMAIL);
    account.sign_in(EMAIL, &Proofs { code: Some(&sent), ..password(word) }, device).unwrap()
}

fn create(server: &Server) -> (Session, tangent_sync::crypto::RecoveryKey) {
    let account = Account::new(server);
    account.send_code(EMAIL, "sign-up", None).unwrap();
    account.create(EMAIL, &server.code(EMAIL), FIRST, Device::new("Ada's MacBook")).unwrap()
}

/// Three profiles with spaces, folders, passwords, settings and history, and some large records.
fn fill(server: &Server, e: &mut Engine) -> Vec<String> {
    let profiles: Vec<String> = (0..3).map(|_| new_id()).collect();
    let mut put = |kind: &str, profile: &str, name: &str, value: Value| e.edit(Key::new(kind, profile, name), value, server.now()).unwrap();
    for (i, p) in profiles.iter().enumerate() {
        put("profile", "", p, json!({"title": format!("Profile {i}"), "order": i.to_string()}));
        for n in 0..4 {
            let (space, folder) = (new_id(), new_id());
            put("space", "", &space, json!({"title": format!("Space {n} 🪐"), "profile": p, "theme": {"colors": ["#ff8800"], "grain": 20}}));
            put("item", "", &folder, json!({"type": "folder", "title": "Folder", "parent": format!("space:{space}"), "split": "stacked", "share": 3300}));
            for t in 0..20 {
                put("item", "", &new_id(), json!({"type": "link", "title": format!("Tab {t}"), "url": format!("https://{t}.example/"), "parent": format!("item:{folder}")}));
            }
        }
        for n in 0..60 {
            let key = Key::of("password", p, &[&format!("https://{n}.example/"), "", "ada", "user", "pass"]);
            put("password", p, &key.name, json!({"user": "ada", "password": format!("pässword {n}")}));
            put("visit", p, &new_id(), json!({"url": format!("https://{n}.example/"), "at": server.now()}));
        }
        put("setting", p, "zoom", json!(125));
        for n in 0..6 {
            put("x-large", p, &n.to_string(), json!("x".repeat(150_000)));
        }
    }
    profiles
}

#[test]
#[ignore = "needs Node and sync/server"]
fn the_life_of_an_account() {
    let server = &Server::start();
    let account = Account::new(server);
    let (a, recovery) = create(server);
    let mut mac = new_engine(&a);
    let profiles = fill(server, &mut mac);
    idle(server, &mut mac);

    // A second device gets every profile and every space.
    let b = sign_in_anew(server, FIRST, "Ada's iMac");
    let mut imac = new_engine(&b);
    idle(server, &mut imac);
    assert_eq!(all(&mac, &profiles), all(&imac, &profiles));
    assert!(all(&imac, &profiles).len() > 600);
    assert_eq!(imac.arrived(&["profile", "space", "item"], "").unwrap().len(), 3 + 12 + 12 * 21);

    // Live: what one device does arrives at the other over the socket, without another download.
    let mut socket = server.socket(&b);
    socket.send(Message::text("ping")).unwrap();
    assert_eq!(socket.read().unwrap(), Message::text("pong"));
    for title in ["Live", "Live again"] {
        mac.edit(Key::new("profile", "", &profiles[0]), json!({"title": title}), server.now()).unwrap();
        idle(server, &mut mac);
        let message = socket.read().unwrap().into_data();
        assert_eq!(imac.received(&message, server.now()), Ok(true));
        let seen = imac.get(&Key::new("profile", "", &profiles[0])).unwrap().unwrap().value.unwrap();
        assert_eq!((&seen["title"], &seen["order"]), (&json!(title), &json!("0")));
    }

    // Signed out from the other device: the socket closes, the data stays, and edits made meanwhile survive.
    account.sign_out(Some(&a), Who::Only(&[b.device.id]), EMAIL, &password(FIRST)).unwrap();
    let Message::Close(Some(reason)) = socket.read().unwrap() else { panic!("the socket stayed open") };
    assert_eq!(u16::from(reason.code), 4001);
    imac.edit(Key::new("setting", &profiles[0], "zoom"), json!(90), server.now()).unwrap();
    assert_eq!(sync(server, &mut imac), Err(Error::SignedOut));
    assert!(all(&imac, &profiles).len() > 600);
    // It was never established, so the server forgot it and wants a code again.
    let b = sign_in_anew(server, FIRST, "Ada's iMac");
    let mut imac = engine(&b, imac.close());
    idle(server, &mut imac);
    idle(server, &mut mac);
    assert_eq!(mac.get(&Key::new("setting", &profiles[0], "zoom")).unwrap().unwrap().value, Some(json!(90)));
    assert_eq!(all(&mac, &profiles), all(&imac, &profiles));

    // A wrong password, and a new device with the recovery key in place of a code.
    assert_eq!(account.sign_in(EMAIL, &password("not the right password"), Device::new("x")).err(), Some(Error::WrongProof));
    let both = Proofs { recovery: Some(recovery.clone()), ..password(FIRST) };
    let c = account.sign_in(EMAIL, &both, Device::new("Phone")).unwrap();
    assert_eq!(account.info(&c).unwrap().devices.len(), 3);

    // Forgot the password, has a signed-in device and the email. All others are signed out.
    account.send_code(EMAIL, "recover", Some(&a)).unwrap();
    let sent = server.code(EMAIL);
    let a = account.recover(EMAIL, &code(&sent), SECOND, a.device.clone(), Some(&a)).unwrap();
    let mut mac = engine(&a, mac.close());
    idle(server, &mut mac);
    assert_eq!(sync(server, &mut imac), Err(Error::SignedOut));
    assert_eq!(account.sign_in(EMAIL, &password(FIRST), Device::new("x")).err(), Some(Error::WrongProof));

    // Forgot it again, and has only the recovery key and the email, on a new device.
    account.send_code(EMAIL, "recover", None).unwrap();
    let sent = server.code(EMAIL);
    let proofs = Proofs { recovery: Some(recovery.clone()), ..code(&sent) };
    let d = account.recover(EMAIL, &proofs, FIRST, Device::new("New Mac"), None).unwrap();
    let mut new = new_engine(&d);
    idle(server, &mut new);
    assert_eq!(all(&new, &profiles), all(&mac, &profiles));

    // For a week nobody can replace the secrets. Then the new device can, and the old recovery key stops working.
    let both = Proofs { recovery: Some(recovery.clone()), ..password(FIRST) };
    assert!(matches!(account.new_recovery_key(&d, EMAIL, &both), Err(Error::MustWait(_))));
    server.wait(7 * DAY + 60_000);
    let (second_key, later) = account.new_recovery_key(&d, EMAIL, &both).unwrap();
    assert_eq!(later, None);
    assert_eq!(account.new_recovery_key(&d, EMAIL, &both).err(), Some(Error::WrongProof));

    // Replacing the master key: everything is still there, and other devices ask for the password.
    let b = sign_in_anew(server, FIRST, "Ada's iMac");
    let mut imac = engine(&b, imac.close());
    idle(server, &mut imac);
    let before = all(&new, &profiles);
    let both = Proofs { recovery: Some(second_key.clone()), ..password(FIRST) };
    let third_key = tangent_sync::crypto::RecoveryKey::new();
    let locks = account.new_master_locks(EMAIL, &both, SECOND, &third_key).unwrap();
    imac.edit(Key::new("setting", &profiles[1], "zoom"), json!(80), server.now()).unwrap();
    let d = new.replace_master_key(server, &|| server.now(), locks).unwrap();
    assert_eq!(d.master.number, 2);
    assert_eq!(all(&new, &profiles), before);
    assert_eq!(sync(server, &mut imac), Err(Error::SignedOut));
    let b = sign_in_anew(server, SECOND, "Ada's iMac");
    let mut imac = engine(&b, imac.close());
    idle(server, &mut imac);
    idle(server, &mut new);
    assert_eq!(all(&new, &profiles), all(&imac, &profiles));
    assert_eq!(new.get(&Key::new("setting", &profiles[1], "zoom")).unwrap().unwrap().value, Some(json!(80)));

    // Asked to erase by email, then changed their mind by signing in.
    account.send_code(EMAIL, "account", None).unwrap();
    let sent = server.code(EMAIL);
    assert!(account.erase(None, EMAIL, &code(&sent)).unwrap().is_some());
    assert_eq!(sync(server, &mut new), Err(Error::SignedOut));
    let d = match account.sign_in(EMAIL, &password(SECOND), d.device.clone()) {
        Ok(session) => session,
        Err(Error::CodeNeeded) => account.sign_in(EMAIL, &Proofs { code: Some(&server.code(EMAIL)), ..password(SECOND) }, d.device.clone()).unwrap(),
        Err(e) => panic!("{e:?}"),
    };
    assert_eq!(account.info(&d).unwrap().erase_at, None);
    // And then really.
    account.erase(Some(&d), EMAIL, &password(SECOND)).unwrap();
    server.wait(7 * DAY + 60_000);
    let mut new = engine(&d, new.close());
    assert_eq!(sync(server, &mut new), Err(Error::SignedOut));
    assert_eq!(all(&new, &profiles).len(), before.len(), "an answer from the server must never remove data");
    create(server);
}

#[test]
#[ignore = "needs Node and sync/server"]
fn a_server_that_lost_data_gets_it_back() {
    let server = &Server::start();
    let (a, _) = create(server);
    let mut mac = new_engine(&a);
    let profiles = fill(server, &mut mac);
    idle(server, &mut mac);
    let b = sign_in_anew(server, FIRST, "Ada's iMac");
    let mut imac = new_engine(&b);
    idle(server, &mut imac);

    let page = server.call("GET", "/v1/records?after=0", Some(&a.credential()), None).unwrap();
    let backup: Value = serde_json::from_slice(&page.body).unwrap();
    for n in 0..5 {
        imac.edit(Key::new("setting", &profiles[0], &n.to_string()), json!(n), server.now()).unwrap();
    }
    mac.delete(Key::new("profile", "", &profiles[2]), server.now()).unwrap();
    idle(server, &mut imac);
    idle(server, &mut mac);
    idle(server, &mut imac);
    let before = all(&mac, &profiles);
    let first_upload = json!([backup["uploads"][0]]);
    server.hook("restore", json!({"account": a.account.text(), "key": 1, "uploads": first_upload}));
    idle(server, &mut imac);
    idle(server, &mut mac);
    idle(server, &mut imac);
    assert_eq!(all(&mac, &profiles), before);
    assert_eq!(all(&imac, &profiles), before);
    let c = sign_in_anew(server, FIRST, "Another Mac");
    let mut new = new_engine(&c);
    idle(server, &mut new);
    assert_eq!(all(&new, &profiles), before);
}

/// Three devices that edit at once, lose calls and restart, for as many histories as `RUNS` says.
#[test]
#[ignore = "needs Node and sync/server"]
fn devices_agree_in_the_end() {
    let server = &Server::start();
    let (a, _) = create(server);
    let sessions = [a, sign_in_anew(server, FIRST, "b"), sign_in_anew(server, FIRST, "c")];
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let mut latest: std::collections::HashMap<Key, Value> = Default::default();
    let mut engines: Vec<Engine> = sessions.iter().map(new_engine).collect();
    let first = number("START_SEED").unwrap_or(0);
    for run in first..first + number("RUNS").unwrap_or(20) {
        let mut dice = Dice(run);
        *server.faults.lock().unwrap() = Some(Dice(run + 1_000_000));
        for step in 0..60 {
            let i = dice.roll(3);
            let key = Key::new("setting", "p", &dice.roll(12).to_string());
            match dice.roll(10) {
                0..5 => {
                    let value = json!(format!("{run} {step}"));
                    engines[i].edit(key, value, server.now()).unwrap();
                }
                5 => engines[i].delete(key, server.now()).unwrap(),
                6 => {
                    let old = std::mem::replace(&mut engines[i], new_engine(&sessions[i]));
                    engines[i] = engine(&sessions[i], old.close());
                }
                _ => {
                    let _ = common::step(&mut engines[i], server, &|| server.now());
                }
            }
        }
        *server.faults.lock().unwrap() = None;
        // The last one to edit something while knowing everything wins.
        for i in [0, 1, 2, 0, 1] {
            idle(server, &mut engines[i]);
        }
        let key = Key::new("setting", "p", "last");
        engines[2].edit(key.clone(), json!(run), server.now()).unwrap();
        latest.insert(key, json!(run));
        for i in [2, 0, 1] {
            idle(server, &mut engines[i]);
        }
        let seen: Vec<_> = engines.iter().map(|e| all(e, &["p".into()])).collect();
        assert_eq!(seen[0], seen[1], "run {run}");
        assert_eq!(seen[0], seen[2], "run {run}");
        assert!(seen[0].iter().any(|c| latest.get(&c.key).is_some_and(|v| c.value.as_ref() == Some(v))));
    }
    // A device that starts from nothing sees the same.
    let mut new = new_engine(&sign_in_anew(server, FIRST, "d"));
    idle(server, &mut new);
    assert_eq!(all(&new, &["p".into()]), all(&engines[0], &["p".into()]));
}
