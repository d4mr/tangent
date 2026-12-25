//! One account per browser process. The native coordinator calls this on a
//! serial background queue. Only the Live thread touches the engine and bridge.
mod account;
mod devices;
mod network;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use network::Network;
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::account::{KnownSalts, Who, check_new_password};
use tangent_sync::live::{Pace, State, When};
use tangent_sync::{Account, Choice, Device, Engine, Error, Live, Proofs, Question, Session};

pub use tangent_sync_chromium::connection::API as CONNECTION_API;
pub use tangent_sync_chromium::observed::API as OBSERVED_API;

pub const SERVICE: &str = "https://sync.tangent.place";
/// For tests, in builds that aren't released: a server on this computer, and
/// the one for trying out what is released next.
pub const LABS: [&str; 2] = ["http://127.0.0.1:53613", "https://sync-stg.tangent.place"];

/// After how many seconds a page of the account that didn't load asks again.
const AGAIN: u64 = 5;

pub struct Browser {
    origin: String,
    running: Option<Running>,
    /// Between the two steps of signing in on a new device.
    salts: KnownSalts,
}

struct Running {
    network: Arc<Network>,
    live: Live,
    review: Option<(String, Question)>,
    past: account::Past,
}

fn field<'a>(input: &'a Value, key: &str) -> Result<&'a str, Error> {
    input[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Broken("missing field"))
}

impl Browser {
    pub fn new(origin: &str) -> Option<Self> {
        (origin == SERVICE || LABS.contains(&origin)).then(|| Self {
            origin: origin.into(),
            running: None,
            salts: KnownSalts::default(),
        })
    }

    /// Tests with a lab server can't wait 5 minutes for what isn't urgent.
    fn pace(&self) -> Pace {
        let soon = std::env::var("TANGENT_SYNC_SOON_MS").ok().filter(|_| self.origin != SERVICE);
        match soon.and_then(|ms| ms.parse().ok()) {
            Some(ms) => Pace { soon: Duration::from_millis(ms), ..Pace::default() },
            None => Pace::default(),
        }
    }

    /// Hand this incarnation to the native coordinator at activation. Closing
    /// it never needs to borrow the account, even during a blocked request.
    pub fn port(&self) -> Option<tangent_sync::live::Port> {
        self.running.as_ref().map(|running| running.live.port())
    }

    pub fn observe(&self, changed: Option<extern "C" fn()>) -> Option<tangent_sync::live::Port> {
        if let Some(changed) = changed {
            self.running.as_ref()?.network.changed.set(changed).ok()?;
        }
        self.port()
    }

    pub fn request(&mut self, input: Value) -> Value {
        self.request_with_choice(input, None)
    }

    /// Only the authenticated coordinator can supply a cookie grant at start.
    pub fn native_start(&mut self, input: Value, owner: Value) -> Value {
        let invalid = || json!({"error":"Could not verify sync settings."});
        if input["op"] != "start" || input["session"]["account"] != owner["account"] {
            return invalid();
        }
        let Some(enabled) = owner["cookies"].as_bool() else {
            return invalid();
        };
        let Ok(except) = serde_json::from_value(owner["except"].clone()) else {
            return invalid();
        };
        self.request_with_choice(input, enabled.then_some(except))
    }

    fn request_with_choice(&mut self, input: Value, cookies: Option<BTreeSet<String>>) -> Value {
        let page = is_page(input["op"].as_str().unwrap_or(""));
        match self.handle(input, cookies) {
            Ok(value) => value,
            Err(error) if page => no_page(error),
            Err(error) => refusal(error),
        }
    }

    fn handle(&mut self, input: Value, cookies: Option<BTreeSet<String>>) -> Result<Value, Error> {
        let op = field(&input, "op")?;
        if op == "status" {
            let running = self.running.as_mut().ok_or(Error::SignedOut)?;
            return running.status();
        }
        // The computer woke up, or the network changed. Otherwise the next try
        // can be 15 minutes away, and timers don't run while a Mac sleeps.
        if op == "wake" {
            if let Some(running) = &self.running {
                running.live.wake();
            }
            return Ok(json!({}));
        }
        if matches!(op, "confirm-deletes" | "undo-deletes") {
            let running = self.running.as_mut().ok_or(Error::SignedOut)?;
            let token = field(&input, "token")?;
            // The sheet can stay open across edits, sign-out and reconnect.
            // Only the engine's original versioned question authorizes a write.
            if let Some((id, question)) = &running.review
                && id == token
                && matches!(&*running.network.state.lock().unwrap(),
                    State::AskAboutDeletes(current) if current == question)
            {
                let question = question.clone();
                if op == "confirm-deletes" {
                    running.live.confirm_deletes(question);
                } else {
                    running.live.undo_deletes(question);
                }
                running.review = None;
                return Ok(json!({"accepted":true}));
            }
            return Ok(json!({"accepted":false}));
        }
        // The app asks for `device` before each step of signing in.
        if !matches!(op, "device" | "login") {
            self.salts = KnownSalts::default();
        }
        if op == "stop" {
            if let Some(running) = self.running.take() {
                // When policy or consent changes, never use the graceful
                // shutdown window to flush the old choice's pending uploads.
                running.live.stop(if input["immediate"] == true {
                    Duration::ZERO
                } else {
                    Duration::from_secs(2)
                });
            }
            return Ok(json!({}));
        }
        // The click can close the engine port before this queue processes
        // stop. Revocation uses an independent account call after that point.
        if op == "revoke" && self.port().is_some_and(|port| !port.is_open()) {
            self.running = None;
        }
        if self.running.is_some() && matches!(op, "create" | "login" | "revoke" | "start") {
            return Err(Error::Broken("stop first"));
        }
        let network = Arc::new(Network::new(&self.origin));
        let account = Account::new(network.as_ref());
        let email = input["email"].as_str().unwrap_or("");
        let device = || {
            serde_json::from_value::<Device>(input["device"].clone())
                .map_err(|_| Error::Broken("bad device"))
        };
        let session = || {
            serde_json::from_value::<Session>(input["session"].clone())
                .map_err(|_| Error::Broken("bad session"))
        };
        let signed_in = input["session"].is_object().then(session).transpose()?;
        // A login can reuse the device. Save its own ID locally with the session,
        // even if the browser quits before start.
        let login = |mut answer: Value| {
            if answer["session"].is_object() {
                if signed_in.is_none() {
                    answer["session"]["login"] = json!(tangent_sync::new_id());
                } else if let Some(id) = input["session"].get("login") {
                    answer["session"]["login"] = id.clone(); // password reset while still signed in
                }
            }
            answer
        };
        if let Some(result) = account::handle(op, &input, &network, signed_in.as_ref()) {
            return result.map(login);
        }
        match op {
            // A new device, or the same one under the name its computer has now.
            "device" => {
                let name = devices::name(input["name"].as_str().unwrap_or(""));
                let device = match serde_json::from_value::<Device>(input["device"].clone()) {
                    Ok(device) => Device { name, ..device },
                    Err(_) => Device::new(&name),
                };
                Ok(json!({"device": device}))
            }
            "create" => {
                let password = field(&input, "password")?;
                if check_new_password(password).is_err() {
                    return Ok(
                        json!({"error":"Choose a less predictable password of at least 15 characters."}),
                    );
                }
                let (session, recovery) =
                    account.create(email, field(&input, "code")?, password, device()?)?;
                Ok(json!({"session":session, "recovery":recovery.text().as_str()}))
            }
            "login" => {
                let proofs = Proofs {
                    password: Some(field(&input, "password")?),
                    code: input["code"].as_str(),
                    ..Default::default()
                };
                match account.sign_in_with(email, &proofs, device()?, &mut self.salts) {
                    Err(Error::CodeNeeded) => Ok(json!({"needsCode":true})),
                    result => Ok(login(json!({"session":result?}))),
                }
            }
            "new-key" => {
                let running = self.running.as_ref().ok_or(Error::SignedOut)?;
                account::new_key(&input, &running.network, &running.live)
            }
            // Paused or not started yet. Only the server knows if this device
            // is still signed in, and if not, that's what the person has to know.
            "devices" | "history" | "compare" | "replaced" | "put-back"
                if self.running.is_none() =>
            {
                account.info(signed_in.as_ref().ok_or(Error::SignedOut)?)?;
                Ok(if is_page(op) {
                    json!({"error":"Sync isn’t running on this Mac. This page loads when it is.", "again":AGAIN})
                } else {
                    json!({"error":"Sync isn’t running on this Mac. Try again later."})
                })
            }
            "history" | "compare" | "replaced" | "put-back" => {
                let running = self.running.as_mut().ok_or(Error::SignedOut)?;
                let session = session()?;
                running.past.handle(op, &input, &network, &session, &running.live)
            }
            // Signing out leaves these on this device only.
            "unsent" => {
                let running = self.running.as_ref().ok_or(Error::SignedOut)?;
                let patience = Duration::from_secs(5);
                let count = running.live.waiting(patience)?;
                Ok(json!({"count":count}))
            }
            "devices" => {
                let running = self.running.as_ref().ok_or(Error::SignedOut)?;
                let session = session()?;
                let devices=account.info(&session)?.devices.into_iter().map(|d|json!({
                    "id":d.id.text(),"name":d.name,"current":d.id==session.device.id,"tabs":[],
                    "since":d.established_at-devices::ESTABLISHED
                })).collect();
                let (send, recv) = mpsc::sync_channel(1);
                running.live.with(When::AtOnce, move |engine| {
                    let _ = send.send(devices::list(engine, devices));
                });
                recv.recv_timeout(Duration::from_secs(25))
                    .map_err(|_| Error::Later(None))?
            }
            "revoke" => {
                let session = session()?;
                match account.sign_out(
                    Some(&session),
                    Who::Only(&[session.device.id]),
                    email,
                    &Proofs::default(),
                ) {
                    Ok(()) | Err(Error::SignedOut) => Ok(json!({})),
                    Err(error) => Err(error),
                }
            }
            "start" => {
                let path = Path::new(field(&input, "directory")?).join("Tangent Sync");
                std::fs::create_dir_all(&path).map_err(|e| Error::Local(e.to_string()))?;
                let session = session()?;
                let db = Connection::open(path.join(format!("{}.sqlite", session.account.hex())))?;
                let mut choice = Choice::default();
                choice.kinds.extend(
                    [
                        "profile",
                        "space",
                        "setting",
                        "item",
                        "device",
                        "tabs",
                        "archived",
                        "visit",
                        "visits-deleted",
                        "password",
                        "card",
                        "iban",
                        "address",
                        "form",
                        "site-setting",
                        "search",
                        "permission",
                        "word",
                        "extension",
                        "extension-data",
                    ]
                    .map(String::from),
                );
                if let Some(except) = cookies {
                    choice.kinds.extend(tangent_sync::cookies::KINDS.iter().map(|s| s.to_string()));
                    choice.without_sites.insert("*".into(), except);
                }
                let mut engine = Engine::open(db, session, choice)?;
                if let Some(login) = input["session"]["login"].as_str() {
                    engine.signed_in(login)?;
                }
                let cache_guid = tangent_sync_chromium::cache_guid(&engine);
                devices::publish(&mut engine, network::now())?;
                let live = if input["paused"] == true {
                    Live::paused(engine, network.clone(), self.pace())
                } else {
                    Live::start(engine, network.clone(), self.pace())
                };
                self.running = Some(Running {
                    network,
                    live,
                    review: None,
                    past: account::Past::default(),
                });
                Ok(json!({"cacheGuid":cache_guid}))
            }
            _ => Err(Error::Broken("unknown operation")),
        }
    }
}

fn refusal(error: Error) -> Value {
    match error {
        Error::Later(Some(seconds)) => {
            let minutes = seconds.div_ceil(60).max(1);
            let s = if minutes == 1 { "" } else { "s" };
            json!({"error": format!("Too many tries. Try again in {minutes} minute{s}.")})
        }
        // The caller shows the date in the person's language.
        Error::MustWait(until) => {
            json!({"error":"For your safety, this can’t be done yet.", "until":until})
        }
        error => json!({"error": match error {
            Error::WrongProof => "Check the password or code and try again.",
            Error::Taken => "This email is already in use. Choose Sign In.",
            Error::Later(_) => "The server is unavailable. Try again later.",
            Error::Undeliverable => "This address doesn’t accept our emails. Check it, or try again tomorrow.",
            Error::SignedOut => "This device was signed out.",
            Error::Stopped => "Update Tangent to resume syncing.",
            Error::Full => "The account is full.",
            Error::Local(_) => "Could not open or update the local sync database.",
            _ => "Sync could not finish. Check your details and try again."
        }}),
    }
}

/// What a page of the account shows as it opens. It only reads.
fn is_page(op: &str) -> bool {
    matches!(op, "devices" | "account" | "history")
}

/// So such a page may ask `again` by itself after so many seconds. The sync
/// state can't tell when: a request can fail while the socket stays connected.
fn no_page(error: Error) -> Value {
    match error {
        Error::Later(None) => {
            json!({"error":"The server is unavailable. This page loads when it’s back.", "again":AGAIN})
        }
        Error::Later(Some(seconds)) => {
            let mut answer = refusal(Error::Later(Some(seconds)));
            answer["again"] = json!(seconds.max(AGAIN));
            answer
        }
        error => refusal(error),
    }
}

impl Running {
    fn status(&mut self) -> Result<Value, Error> {
        let state = self.network.state.lock().unwrap().clone();
        if let State::AskAboutDeletes(question) = &state {
            if self
                .review
                .as_ref()
                .is_none_or(|(_, previous)| previous != question)
            {
                self.review = Some((tangent_sync::new_id(), question.clone()));
            }
            let counts: Vec<_> = question
                .counts
                .iter()
                .map(|c| json!({"kind":c.kind, "deleting":c.deleting, "left":c.left}))
                .collect();
            return Ok(json!({
                "status":"Uploads paused. Review the changes before deleting data on other devices.",
                "deletions":{"token":self.review.as_ref().unwrap().0, "counts":counts}
            }));
        }
        self.review = None;
        let status = match state {
            State::UpToDate => "Connected",
            State::Syncing => "Connecting…",
            State::Offline => "Offline. Sync will retry automatically.",
            State::SignedOut => "Signed out remotely. Sign in again.",
            State::Stopped | State::UpdateNeeded => "Update Tangent to resume syncing.",
            State::Full => "The account is full.",
            _ => "Sync needs attention.",
        };
        Ok(json!({"status":status, "signedOut":matches!(state, State::SignedOut)}))
    }
}

#[cfg(test)]
#[rustfmt::skip]
#[path = "../../client/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::*;
    use common::http::Server;
    use std::time::Instant;

    const PASSWORD: &str = "sample long password for local tests";

    fn call(b: &mut Browser, input: Value) -> Value {
        let output = b.handle(input, None).unwrap();
        assert!(output["error"].is_null(), "{}", output["error"]);
        output
    }

    #[test]
    fn a_page_asks_again_only_when_that_can_help() {
        assert_eq!(no_page(Error::Later(None))["again"], AGAIN);
        assert_eq!(no_page(Error::Later(Some(90)))["again"], 90);
        assert_eq!(no_page(Error::Later(Some(0)))["again"], AGAIN);
        for error in [Error::SignedOut, Error::Stopped, Error::Local(String::new())] {
            let answer = no_page(error);
            assert!(answer["error"].is_string() && answer["again"].is_null(), "{answer}");
        }
        // Nothing else is sent twice by itself.
        assert!(refusal(Error::Later(None))["again"].is_null());
    }

    #[test]
    fn payments_start_with_or_without_cookies() {
        use tangent_sync::{crypto::Master, live::When, wire::Bytes};
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mut browser = Browser::new(crate::LABS[0]).unwrap();
        let session = Session {
            account: Bytes([1; 16]),
            device: Device::new("test"),
            master: Master::from_bytes(1, [2; 32]),
            old: vec![],
        };
        let start = json!({"op":"start","paused":true,"session":session,"directory":root});
        for (cookies, legacy) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut owner = json!({"account":session.account,"cookies":cookies,"except":["example.test"]});
            if legacy {
                owner["payments"] = json!(false);
            }
            let reply = browser.native_start(start.clone(), owner);
            assert!(reply["error"].is_null(), "{reply}");
            let port = browser.port().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            assert!(port.with(When::AtOnce, move |engine| {
                let excluded = engine.choice().without_sites.get("*").is_some_and(|sites| sites.contains("example.test"));
                send.send((engine.choice().kinds.clone(), excluded)).unwrap();
            }));
            let (kinds, excluded) = receive.recv().unwrap();
            assert_eq!(excluded, cookies);
            port.close();
            assert!(browser.request(json!({"op":"stop","immediate":true}))["error"].is_null());
            for kind in ["password", "card", "iban"] {
                assert!(kinds.contains(kind), "{kind} cookies={cookies} legacy={legacy}");
            }
            assert_eq!(kinds.contains("cookie"), cookies);
        }
        let other = json!({"account":Bytes([3;16]),"cookies":false,"except":[]});
        assert!(browser.native_start(start, other)["error"].is_string());
        assert!(browser.port().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn password_cache_belongs_to_the_database_across_sign_ins() {
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mut browser = Browser::new(LABS[0]).unwrap();
        let session = Session {
            account: tangent_sync::wire::Bytes([1; 16]),
            device: Device::new("test"),
            master: tangent_sync::crypto::Master::from_bytes(1, [2; 32]),
            old: vec![],
        };
        let mut start = |folder: &str| {
            let start = call(
                &mut browser,
                json!({"op":"start", "paused":true,
                "session":session, "directory":root.join(folder)}),
            );
            browser.port().unwrap().close();
            assert_eq!(
                call(&mut browser, json!({"op":"unsent"})),
                json!({"count":1}) // the device itself
            );
            call(&mut browser, json!({"op":"stop","immediate":true}));
            start["cacheGuid"].clone()
        };
        let original = start("a");
        assert_eq!(original, start("a"));
        assert_ne!(original, start("b"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[track_caller]
    fn until(mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(18), "sync timed out");
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    /// What is between this Mac and the server. A lost connection says
    /// nothing: it stays open and nothing gets through.
    #[derive(Default)]
    struct Way {
        lost: std::sync::atomic::AtomicU64,
        salts: std::sync::atomic::AtomicU64,
        away: std::sync::atomic::AtomicBool,
        open: std::sync::Mutex<Vec<std::net::TcpStream>>,
    }

    impl Way {
        fn to(server: &str) -> (Arc<Self>, String) {
            use std::io::{Read, Write};
            use std::sync::atomic::Ordering::SeqCst;
            let server = server.strip_prefix("http://").unwrap().to_owned();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let way = Arc::new(Self::default());
            let all = way.clone();
            std::thread::spawn(move || {
                for near in listener.incoming().flatten() {
                    if all.away.load(SeqCst) {
                        continue;
                    }
                    let far = std::net::TcpStream::connect(&server).unwrap();
                    let since = all.lost.load(SeqCst);
                    for (mut from, mut to) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
                        all.open.lock().unwrap().push(from.try_clone().unwrap());
                        let all = all.clone();
                        std::thread::spawn(move || {
                            let mut bytes = [0; 4096];
                            while let Ok(n @ 1..) = from.read(&mut bytes) {
                                all.salts.fetch_add(bytes[..n].starts_with(b"POST /v1/salts").into(), SeqCst);
                                if all.lost.load(SeqCst) == since && to.write_all(&bytes[..n]).is_err() {
                                    break;
                                }
                            }
                            if all.lost.load(SeqCst) == since {
                                let _ = to.shutdown(std::net::Shutdown::Both);
                            }
                        });
                    }
                }
            });
            (way, url)
        }
        /// Every connection there is now, without a word to either end.
        fn lose(&self) {
            self.lost.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        /// The server is gone, and says so.
        fn end(&self) {
            self.away.store(true, std::sync::atomic::Ordering::SeqCst);
            for stream in self.open.lock().unwrap().drain(..) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
        fn back(&self) {
            self.away.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[test]
    #[ignore = "starts the local sync Worker"]
    fn a_socket_comes_back_after_any_loss() {
        use tangent_sync::{Key, live::When};
        const PING: Duration = Duration::from_secs(3);
        let server = Server::start();
        let email = &server.new_email();
        let mut a = Browser { origin: server.url.clone(), running: None, salts: KnownSalts::default() };
        call(&mut a, json!({"op":"code","for":"sign-up","email":email,"session":null}));
        let mut code = server.code(email);
        let device = |b: &mut Browser| call(b, json!({"op":"device"}))["device"].clone();
        let mut login = json!({"op":"create","email":email,"password":PASSWORD,"code":code,"device":device(&mut a)});
        let mine = call(&mut a, login.clone())["session"].clone();
        login = json!({"op":"login","email":email,"password":PASSWORD,"device":device(&mut a)});
        assert_eq!(call(&mut a, login.clone())["needsCode"], true);
        code = server.code(email);
        login["code"] = json!(code);
        let theirs: Session = serde_json::from_value(call(&mut a, login)["session"].clone()).unwrap();
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        call(&mut a, json!({"op":"start","session":mine,"directory":root.join("a")}));

        // The other device, with the only way that can be lost.
        let (way, url) = Way::to(&server.url);
        let choice = Choice { kinds: ["item".to_owned()].into(), ..Default::default() };
        let engine = Engine::open(Connection::open_in_memory().unwrap(), theirs, choice).unwrap();
        let pace = Pace { ping: PING, retry: Duration::from_secs(1), ..Pace::default() };
        let b = Live::start(engine, Arc::new(Network::new(&url)), pace);
        let name = tangent_sync::new_id();
        let edit = |title: &str| {
            let (key, value) = (Key::new("item", "", &name), json!({"title":title,"type":"link"}));
            assert!(a.port().unwrap().with(When::AtOnce, move |e| e.edit(key, value, network::now()).unwrap()));
        };
        let arrives = |title: &str| {
            let start = Instant::now();
            let value = Some(json!({"title":title,"type":"link"}));
            until(|| {
                let (send, receive) = mpsc::channel();
                let key = Key::new("item", "", &name);
                assert!(b.port().with(When::Soon, move |e| { let _ = send.send(e.get(&key).unwrap().and_then(|c| c.value)); }));
                receive.recv().unwrap() == value
            });
            let time = start.elapsed();
            println!("{title}: {time:.1?}");
            time
        };
        edit("first");
        arrives("first");
        // Long enough for pings both ways, so it's the socket that brings it.
        std::thread::sleep(PING * 2);
        edit("by the socket");
        assert!(arrives("by the socket") < Duration::from_secs(3));

        way.end();
        edit("while the server was away");
        std::thread::sleep(Duration::from_secs(4));
        way.back();
        arrives("while the server was away");
        // A call would try a lost connection of the last 15 seconds again, and
        // wait for its answer for a minute. This is about the socket.
        let rest = Duration::from_secs(16);
        std::thread::sleep(rest);

        // Another network, which the browser hears of.
        way.lose();
        edit("over another network");
        b.wake();
        assert!(arrives("over another network") < Duration::from_secs(3));
        std::thread::sleep(rest);

        // Nobody says anything. The next ping goes out within PING, and the
        // one after it finds that no answer came.
        way.lose();
        edit("after silence");
        assert!(arrives("after silence") < PING * 2 + Duration::from_secs(5));
        b.stop(Duration::ZERO);
        call(&mut a, json!({"op":"stop","immediate":true}));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The app asks for `device` before every `login`, as here.
    #[test]
    #[ignore = "starts the local sync Worker"]
    fn the_code_step_asks_for_no_salts() {
        const NEW: &str = "another long password for local tests";
        let server = Server::start();
        let email = &server.new_email();
        let mut a = Browser { origin: server.url.clone(), running: None, salts: KnownSalts::default() };
        let (way, url) = Way::to(&server.url);
        let mut b = Browser { origin: url, running: None, salts: KnownSalts::default() };
        let device = call(&mut a, json!({"op":"device"}))["device"].clone();
        call(&mut a, json!({"op":"code","for":"sign-up","email":email,"session":null}));
        let create = json!({"op":"create","email":email,"password":PASSWORD,"code":server.code(email),"device":device});
        let mine = call(&mut a, create)["session"].clone();

        // What it answers, and how many times it asked for salts.
        let step = |b: &mut Browser, device: &Value, password: &str, code: Option<&str>| {
            let before = way.salts.load(std::sync::atomic::Ordering::SeqCst);
            let device = call(b, json!({"op":"device","device":device}))["device"].clone();
            let start = Instant::now();
            let answer = b.request(json!({"op":"login","email":email,"password":password,"device":device,"code":code}));
            let asked = way.salts.load(std::sync::atomic::Ordering::SeqCst) - before;
            println!("code: {}, salts asked: {asked}, {:.0?}", code.is_some(), start.elapsed());
            (answer, asked)
        };
        let first = |b: &mut Browser| {
            let device = call(b, json!({"op":"device"}))["device"].clone();
            assert_eq!(step(b, &device, PASSWORD, None), (json!({"needsCode":true}), 1));
            (device, server.code(email))
        };
        let (device, code) = first(&mut b);
        let (answer, asked) = step(&mut b, &device, PASSWORD, Some(&code));
        assert!(answer["session"].is_object(), "{answer}");
        assert_eq!(asked, 0);

        // Stopped in between.
        let (device, code) = first(&mut b);
        call(&mut b, json!({"op":"stop"}));
        let (answer, asked) = step(&mut b, &device, PASSWORD, Some(&code));
        assert!(answer["session"].is_object() && asked == 1, "{answer}");

        // Another device changes the password in between. One try fails, and the next one asks.
        let (device, code) = first(&mut b);
        call(&mut a, json!({"op":"change-password","email":email,"session":mine,"password":PASSWORD,"new":NEW}));
        let (answer, asked) = step(&mut b, &device, NEW, Some(&code));
        assert!(answer["error"].as_str().unwrap().starts_with("Check the password"));
        assert_eq!(asked, 0);
        let (answer, asked) = step(&mut b, &device, NEW, Some(&code));
        assert!(answer["session"].is_object() && asked == 1, "{answer}");
    }

    /// Everything that a person can do in "Password and account".
    #[test]
    #[ignore = "starts the local sync Worker"]
    fn the_account() {
        const NEW: &str = "another long password for local tests";
        let server = Server::start();
        let email = &server.new_email();
        let browser = || Browser {
            origin: server.url.clone(),
            running: None,
            salts: KnownSalts::default(),
        };
        let (mut a, mut b) = (browser(), browser());
        let code = |b: &mut Browser, purpose: &str, session: &Value| {
            call(b, json!({"op":"code","for":purpose,"email":email,"session":session}));
            server.code(email)
        };
        let none = Value::Null;
        let digits = code(&mut a, "sign-up", &none);
        let device = call(&mut a, json!({"op":"device"}))["device"].clone();
        let created = call(
            &mut a,
            json!({"op":"create","email":email,"password":PASSWORD,"code":digits,"device":device}),
        );
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mine = created["session"].clone();
        call(&mut a, json!({"op":"start","session":mine,"directory":root.join("a")}));
        let login_as = |b: &mut Browser, password: &str, device: Value| {
            let mut login = json!({"op":"login","email":email,"password":password,"device":device});
            assert_eq!(call(b, login.clone())["needsCode"], true);
            login["code"] = json!(server.code(email));
            call(b, login)["session"].clone()
        };
        let sign_in = |b: &mut Browser, password: &str| {
            let device = call(b, json!({"op":"device"}))["device"].clone();
            login_as(b, password, device)
        };
        let theirs = sign_in(&mut b, PASSWORD);
        let ask = |op: &str, more: Value| {
            let mut input = json!({"op":op,"email":email,"session":mine});
            input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            input
        };
        let devices = |a: &mut Browser| -> Vec<Value> {
            let list = call(a, ask("devices", json!({})))["devices"].clone();
            list.as_array().unwrap().iter().map(|d| d["id"].clone()).collect()
        };
        let signed_in = |b: &mut Browser, session: &Value| {
            b.request(json!({"op":"account","session":session}))["error"].is_null()
        };

        // One device, by its ID. The wrong password changes nothing.
        let other = &theirs["device"]["id"];
        assert_eq!(devices(&mut a).len(), 2);
        let out = ask("sign-out", json!({"devices":other,"password":"not the right password"}));
        assert!(a.request(out)["error"].as_str().unwrap().starts_with("Check the password"));
        assert!(signed_in(&mut b, &theirs));
        // Sync that isn't running, as on B, is no sign-out. A real one says so on
        // every page and isn't asked about again, whether or not sync runs.
        for op in ["devices", "history"] {
            let answer = b.request(json!({"op":op,"session":theirs}));
            assert!(answer["error"].as_str().unwrap().starts_with("Sync isn’t running"), "{op}: {answer}");
            assert_eq!(answer["again"], AGAIN);
        }
        let says_signed_out = |b: &mut Browser, session: &Value| {
            for op in ["devices", "account", "history"] {
                let answer = b.request(json!({"op":op,"session":session}));
                assert_eq!(answer, json!({"error":"This device was signed out."}), "{op}");
            }
        };
        call(&mut a, ask("sign-out", json!({"devices":other,"password":PASSWORD})));
        assert!(!signed_in(&mut b, &theirs) && devices(&mut a).len() == 1);
        says_signed_out(&mut b, &theirs);

        // A new password, with or without the old one
        let weak = ask("change-password", json!({"password":PASSWORD,"new":"aaaaaaaaaaaaaaaaaaaa"}));
        assert!(a.request(weak)["error"].is_string());
        call(&mut a, ask("change-password", json!({"password":PASSWORD,"new":NEW})));
        let theirs = sign_in(&mut b, NEW);
        let digits = code(&mut a, "recover", &mine);
        let reset = call(&mut a, ask("recover", json!({"proof":digits,"new":PASSWORD})));
        assert_eq!(reset["session"], mine);
        assert!(!signed_in(&mut b, &theirs) && signed_in(&mut a, &mine));

        // On a device this new, these say until when they have to wait.
        let week = network::now() + 6 * 86_400_000;
        let address = &server.new_email();
        let change = |a: &mut Browser, op: &str, more: Value| {
            let mut input = ask(op, more);
            input["password"] = json!(PASSWORD);
            input["proof"] = json!(code(a, "account", &mine));
            if op == "change-email" {
                call(a, json!({"op":"code","for":"new-address","email":address,"session":mine}));
                input["new"] = json!(address);
                input["newCode"] = json!(server.code(address));
            }
            a.request(input)
        };
        for op in ["new-recovery-key", "new-key", "change-email"] {
            let answer = change(&mut a, op, json!({"new":NEW}));
            assert!(answer["until"].as_i64().is_some_and(|t| t > week), "{op}: {answer}");
            assert!(answer["error"].is_string());
        }

        // Erasing, and not
        let erase = call(&mut a, ask("erase", json!({"password":PASSWORD})));
        assert!(erase["until"].as_i64().unwrap() > week);
        let account = call(&mut a, ask("account", json!({})));
        assert_eq!(
            account,
            json!({"email":email,"request":null,"eraseAt":erase["until"]})
        );
        call(&mut a, ask("keep", json!({})));
        assert_eq!(call(&mut a, ask("account", json!({})))["eraseAt"], none);

        // Back to before a space was deleted
        use tangent_sync::Key;
        let home = tangent_sync::new_id();
        let travel = Key::new("space", "", &tangent_sync::new_id());
        let port = a.port().unwrap();
        let key = travel.clone();
        assert!(port.with(When::AtOnce, move |engine| {
            let now = network::now();
            engine.edit(Key::new("profile", "", &home), json!({"title":"Home"}), now).unwrap();
            engine.edit(key, json!({"profile":home,"title":"Travel","icon":"x"}), now).unwrap();
        }));
        let since = |a: &mut Browser| {
            assert!(call(a, ask("history", json!({})))["since"].is_i64());
        };
        let found = |a: &mut Browser, moment: i64| {
            since(a);
            call(a, ask("compare", json!({"moment":moment})))["kinds"].clone()
        };
        until(|| call(&mut a, ask("unsent", json!({})))["count"] == 0);
        assert_eq!(found(&mut a, 0), json!([]));
        std::thread::sleep(Duration::from_secs(2));
        let before = network::now();
        let key = travel.clone();
        assert!(port.with(When::AtOnce, move |engine| {
            engine.delete(key, network::now()).unwrap();
        }));
        until(|| found(&mut a, before) == json!([{"kind":"space","count":1,"names":["Travel"]}]));
        call(&mut a, ask("put-back", json!({"kinds":["password"]})));
        let spaces = || {
            let (send, receive) = mpsc::channel();
            assert!(port.with(When::AtOnce, move |engine| {
                send.send(engine.list("space", "").unwrap()).unwrap();
            }));
            receive.recv().unwrap()
        };
        assert!(spaces().is_empty());
        found(&mut a, before);
        call(&mut a, ask("put-back", json!({"kinds":["space"]})));
        let rows = spaces();
        assert_eq!(rows.len(), 1);
        assert_ne!(rows[0].key, travel);
        assert_eq!(rows[0].value.as_ref().unwrap()["title"], "Travel");
        assert_eq!(call(&mut a, ask("replaced", json!({})))["kinds"], json!([]));
        until(|| call(&mut a, ask("unsent", json!({})))["count"] == 0);

        if !server.has_clock() {
            return;
        }
        // A week later. The recovery key is the second proof for the next change.
        server.wait(8 * 86_400_000);
        let answer = change(&mut a, "new-recovery-key", json!({}));
        let key = answer["recovery"].as_str().unwrap().to_owned();
        assert!(answer["until"].is_null() && key != created["recovery"]);
        // Without a second proof it's a request, which can be taken back.
        let alone = ask("new-recovery-key", json!({"password":PASSWORD,"proof":""}));
        let until_then = call(&mut a, alone)["until"].clone();
        let request = call(&mut a, ask("account", json!({})))["request"].clone();
        assert_eq!(request, json!({"what":"recovery-key","until":until_then,"email":null}));
        call(&mut a, ask("keep", json!({})));
        // B has a recorded edit. A signs it out. Keep just B's device
        // identity, as the app does, and reopen its database by password.
        let full_read = |b: &Browser| {
            account::with_engine(&b.running.as_ref().unwrap().live, Duration::from_secs(5),
                |engine| engine.must_read_everything(network::now())).unwrap()
        };
        let sign_out_with_edit = |a: &mut Browser, b: &mut Browser, session: Value| {
            let device = session["device"].clone();
            call(b, json!({"op":"start","paused":true,"session":session,"directory":root.join("b")}));
            assert!(!full_read(b), "just reopened");
            let id = tangent_sync::new_id();
            let edit = Key::new("profile", "", &id);
            assert!(b.port().unwrap().with(When::Soon, move |engine| {
                engine.edit(edit, json!({"title":"Offline"}), network::now()).unwrap();
            }));
            assert!(call(b, json!({"op":"unsent"}))["count"].as_i64().unwrap() > 0);
            call(a, ask("sign-out", json!({"devices":device["id"],"password":PASSWORD})));
            call(b, json!({"op":"wake"}));
            until(|| call(b, json!({"op":"status"}))["signedOut"] == true);
            call(b, json!({"op":"stop","immediate":true}));
            (device, id)
        };
        let resume = |a: &Browser, b: &mut Browser, password: &str, (device, id): (Value, String)| {
            let session = login_as(b, password, device);
            call(b, json!({"op":"start","paused":true,"session":session,"directory":root.join("b")}));
            assert!(full_read(b), "signed in again on the same device");
            call(b, json!({"op":"wake"}));
            until(|| !full_read(b));
            call(b, json!({"op":"stop"})); // what was waiting for its time goes now
            until(|| {
                let (send, receive) = mpsc::channel();
                let edit = Key::new("profile", "", &id);
                assert!(a.port().unwrap().with(When::Soon, move |engine| {
                    send.send(engine.get(&edit).unwrap().and_then(|row| row.value)).unwrap();
                }));
                receive.recv().unwrap() == Some(json!({"title":"Offline"}))
            });
            session
        };
        let other = sign_in(&mut b, PASSWORD);
        call(&mut b, json!({"op":"start","session":other,"directory":root.join("b")}));
        until(|| !full_read(&b));
        call(&mut b, json!({"op":"stop"}));
        let pending = sign_out_with_edit(&mut a, &mut b, other);
        let other = resume(&a, &mut b, PASSWORD, pending);
        // This time A also replaces the master key before B returns.
        let pending = sign_out_with_edit(&mut a, &mut b, other);
        let new_key = ask("new-key", json!({"password":PASSWORD,"new":NEW,"proof":key}));
        let previous = a.port().unwrap();
        let answer = call(&mut a, new_key);
        assert!(!previous.is_open());
        assert_ne!(answer["session"], mine);
        assert_ne!(answer["recovery"].as_str().unwrap(), key);
        // With its new session it goes on with the same data.
        let mine = &answer["session"];
        call(&mut a, json!({"op":"stop"}));
        call(&mut a, json!({"op":"start","session":mine,"directory":root.join("a")}));
        until(|| call(&mut a, json!({"op":"status"}))["status"] == "Connected");
        let theirs = resume(&a, &mut b, NEW, pending);

        // With nothing but an emailed code
        let digits = code(&mut b, "account", &none);
        call(&mut b, json!({"op":"sign-out","devices":"all","email":email,"proof":digits}));
        assert!(!signed_in(&mut a, mine) && !signed_in(&mut b, &theirs));
        assert!(a.running.is_some());
        says_signed_out(&mut a, mine);
        let digits = code(&mut b, "account", &none);
        let erase = call(&mut b, json!({"op":"erase","email":email,"proof":digits}));
        assert!(erase["until"].as_i64().unwrap() > week);
        call(&mut a, json!({"op":"stop"}));
        std::fs::remove_dir_all(root).unwrap();
    }
}
