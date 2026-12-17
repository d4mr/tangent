//! One account per browser process. The native coordinator calls this on a
//! serial background queue. Only the Live thread touches the engine and bridge.
mod account;
mod addresses;
mod bookmarks;
mod catalog;
mod devices;
mod extension_storage;
mod extras;
mod forms;
mod history;
mod network;
pub mod protected;
mod receipts;

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use catalog::Catalog;
use network::{Network, VERSION};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::account::{Who, check_new_password};
use tangent_sync::live::{Pace, State, When};
use tangent_sync::{Account, Choice, Device, Engine, Error, Live, Proofs, Question, Session};

pub use tangent_sync_chromium::connection::API as CONNECTION_API;

pub const SERVICE: &str = "https://sync.tangent.place";
/// For tests, in builds that aren't released: a server on this computer, and
/// the one for trying out what is released next.
pub const LABS: [&str; 2] = ["http://127.0.0.1:53613", "https://sync-stg.tangent.place"];

pub struct Browser {
    origin: String,
    running: Option<Running>,
    stores: Option<Arc<Mutex<dyn protected::Stores>>>,
}

struct Running {
    network: Arc<Network>,
    live: Live,
    catalog: Arc<Mutex<Catalog>>,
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
            stores: None,
        })
    }

    /// Bind the native store owner before account activation. The general
    /// request interface cannot grant access or provide protected records.
    pub fn with_stores(mut self, stores: Arc<Mutex<dyn protected::Stores>>) -> Self {
        self.stores = Some(stores);
        self
    }

    /// Hand this incarnation to the native coordinator at activation. Closing
    /// it never needs to borrow the account, even during a blocked tick.
    pub fn port(&self) -> Option<tangent_sync::live::Port> {
        self.running.as_ref().map(|running| running.live.port())
    }

    pub fn request(&mut self, input: Value) -> Value {
        match self.handle(input) {
            Ok(value) => value,
            Err(Error::Later(Some(seconds))) => {
                let minutes = seconds.div_ceil(60).max(1);
                let s = if minutes == 1 { "" } else { "s" };
                json!({"error": format!("Too many tries. Try again in {minutes} minute{s}.")})
            }
            // The caller shows the date in the person's language.
            Err(Error::MustWait(until)) => {
                json!({"error":"For your safety, this can’t be done yet.", "until":until})
            }
            Err(error) => json!({"error": match error {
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

    fn handle(&mut self, input: Value) -> Result<Value, Error> {
        let op = field(&input, "op")?;
        if op == "tick" {
            let running = self.running.as_mut().ok_or(Error::SignedOut)?;
            return running.tick(input, self.stores.clone());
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
        if let Some(result) = account::handle(op, &input, &network, signed_in.as_ref()) {
            return result;
        }
        match op {
            "device" => Ok(json!({"device": Device::new("Tangent on Mac")})),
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
                match account.sign_in(email, &proofs, device()?) {
                    Err(Error::CodeNeeded) => Ok(json!({"needsCode":true})),
                    result => Ok(json!({"session":result?})),
                }
            }
            "new-key" => {
                let running = self.running.as_ref().ok_or(Error::SignedOut)?;
                account::new_key(&input, &running.network, &running.live)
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
                    "id":d.id.text(),"name":d.name,"current":d.id==session.device.id,"tabs":[]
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
                        "visit",
                        "visits-deleted",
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
                if let Some(stores) = &self.stores {
                    stores
                        .lock()
                        .unwrap()
                        .grants(&session.account.0)
                        .apply(&mut choice);
                }
                let mut engine = Engine::open(db, session, choice)?;
                // Chromium discards a store's sync metadata when its cache GUID
                // changes. A new sign-in can replace the device on the same DB.
                let cache_guid =
                    tangent_sync::wire::Bytes(engine.digest(&["chromium-cache-guid"])).text();
                let catalog = Arc::new(Mutex::new(Catalog::open(&mut engine, VERSION.trim())?));
                let live = if input["paused"] == true {
                    Live::paused(engine, network.clone(), Pace::default())
                } else {
                    Live::start(engine, network.clone(), Pace::default())
                };
                self.running = Some(Running {
                    network,
                    live,
                    catalog,
                    review: None,
                    past: account::Past::default(),
                });
                Ok(json!({"cacheGuid":cache_guid}))
            }
            _ => Err(Error::Broken("unknown operation")),
        }
    }
}

impl Running {
    fn tick(
        &mut self,
        input: Value,
        stores: Option<Arc<Mutex<dyn protected::Stores>>>,
    ) -> Result<Value, Error> {
        if let State::AskAboutDeletes(question) = &*self.network.state.lock().unwrap() {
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
        let (send, receive) = mpsc::sync_channel(1);
        let network = self.network.clone();
        let catalog = self.catalog.clone();
        self.live.with(When::AtOnce, move |engine| {
            let state = network.state.lock().unwrap().clone();
            let status = match state {
                State::UpToDate => "Connected",
                State::Syncing => "Connecting…",
                State::Offline => "Offline. Sync will retry automatically.",
                State::SignedOut => "Signed out remotely. Sign in again.",
                State::Stopped | State::UpdateNeeded => "Update Tangent to resume syncing.",
                State::Full => "The account is full.",
                _ => "Sync needs attention.",
            };
            let result = if matches!(state, State::UpToDate | State::Syncing | State::Offline) {
                catalog
                    .lock()
                    .unwrap()
                    .exchange(engine, &input, stores.as_ref(), network::now())
            } else {
                Ok(json!({}))
            };
            let out = matches!(state, State::SignedOut);
            let _ = send.send(result.map(|mut value| {
                value["status"] = json!(status);
                value["signedOut"] = json!(out);
                value
            }));
        });
        receive
            .recv_timeout(Duration::from_secs(25))
            .map_err(|_| Error::Later(None))?
    }
}

#[cfg(test)]
#[rustfmt::skip]
#[path = "../../client/tests/common/mod.rs"]
mod common;

#[cfg(test)]
#[rustfmt::skip]
mod simulation;

#[cfg(test)]
#[rustfmt::skip]
mod values;

#[cfg(test)]
mod tests {
    use super::*;
    use common::http::Server;
    use std::time::Instant;

    const PASSWORD: &str = "sample long password for local tests";
    const PREF: &str = "enable_do_not_track";

    fn call(b: &mut Browser, input: Value) -> Value {
        let output = b.handle(input).unwrap();
        assert!(output["error"].is_null(), "{}", output["error"]);
        output
    }

    #[test]
    fn password_cache_belongs_to_the_database_across_sign_ins() {
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mut browser = Browser::new(LABS[0]).unwrap();
        let mut start = |folder: &str| {
            let session = Session {
                account: tangent_sync::wire::Bytes([1; 16]),
                device: Device::new("test"),
                master: tangent_sync::crypto::Master::from_bytes(1, [2; 32]),
                old: vec![],
            };
            let start = call(
                &mut browser,
                json!({"op":"start", "paused":true,
                "session":session, "directory":root.join(folder)}),
            );
            browser.port().unwrap().close();
            assert_eq!(
                call(&mut browser, json!({"op":"unsent"})),
                json!({"count":0})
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

    #[test]
    #[ignore = "starts the local sync Worker"]
    fn two_devices() {
        let server = Server::start();
        let email = &server.new_email();
        let browser = || Browser {
            origin: server.url.clone(),
            running: None,
            stores: None,
        };
        let sending = Arc::new(Mutex::new(protected::tests::Model::default()));
        let receiving = Arc::new(Mutex::new(protected::tests::Model::default()));
        let mut a = browser().with_stores(sending.clone());
        let mut b = browser().with_stores(receiving.clone());
        let device = call(&mut a, json!({"op":"device"}));
        call(&mut a, json!({"op":"code","for":"sign-up","email":email}));
        let created = call(
            &mut a,
            json!({"op":"create","email":email,"password":PASSWORD,"code":server.code(email),"device":device["device"]}),
        );
        assert!(
            tangent_sync::crypto::RecoveryKey::read(created["recovery"].as_str().unwrap())
                .is_some()
        );
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let start_a = json!({"op":"start","session":created["session"],"directory":root.join("a")});
        call(&mut a, start_a.clone());
        let (home, work, space) = (
            tangent_sync::new_id(),
            tangent_sync::new_id(),
            tangent_sync::new_id(),
        );
        sending.lock().unwrap().sending = Some(home.clone());
        let extension = "abcdefghijklmnopabcdefghijklmnop";
        let mut first = json!({"op":"tick","profile":[[home,{"title":"Home"}],[work,{"title":"Work"}]],
            "space":[[space,{"profile":home,"title":"School","icon":"📚"}]], "prefs":{&home:{PREF:true},&work:{PREF:false}}});
        let folder = tangent_sync::new_id();
        let saved = tangent_sync::new_id();
        first["extras"] = json!({&home:{"word":{"Secant":true},"extension":{extension:{"store":"chrome","version":"1.10","pinned":true,"enabled":true}}}});
        first["extras"][&home]["storage"] =
            json!({extension:{"values":{"palette":["blue",2],"missing":null}}});
        let used = network::now() / 1000 * 1000 - 60_000;
        first["forms"] = json!({&home:{"rows":{"city\nBergen":used,"unknown\nignored":used}}});
        let address = tangent_sync::new_id();
        first["addresses"] = json!({&home:{"rows":{&address:{"name":"Sample Person","country":"US","street-address":"123 Test Street","postal-code":"10001"}}}});
        let search = tangent_sync::new_id();
        first["extras"][&home]["site-setting/zoom"] = json!({"zoom\nexample.org":125});
        first["extras"][&home]["permission"] =
            json!({"notifications\nhttps://example.org\n*":{"state":"block"}});
        first["extras"][&home]["search"] = json!({&search:{"title":"Example","keyword":"example","url":"https://example.org/?q={searchTerms}"}});
        first["tabs"] =
            json!({&space:[{"url":"https://example.com/class","title":"Lesson","active":true}]});
        first["space"][0][1]["theme"] =
            json!({"colors":["#123456"],"grain":25,"translucency":0,"appearance":"light"});
        first["bookmarks"] = json!({&home:{"rows":[
            [folder,{"title":"Class","parent":"0bc5d13f-2cba-5d74-951f-3f233fe6c908","meta":{}}],
            [saved,{"title":"Reference","url":"https://example.org/","parent":folder,"meta":{"tangent.icon":"📗"}}]
        ]}});
        // The browser keeps the number together with the rows it belongs to.
        let settled = |browser: &mut Browser, facts: &mut Value| {
            let r = call(browser, facts.clone());
            for action in r["actions"].as_array().into_iter().flatten() {
                if action["rows"] == json!({}) {
                    let part = match action["part"].as_str().unwrap() {
                        "item" => "bookmarks",
                        _ => "addresses",
                    };
                    facts[part][action["id"].as_str().unwrap()]["number"] =
                        action["number"].clone();
                }
            }
            r["status"] == "Connected" && r["actions"] == json!([]) && r["order"] == json!([space])
        };
        until(|| settled(&mut a, &mut first));
        call(&mut a, json!({"op":"stop"}));
        call(&mut a, start_a);
        until(|| settled(&mut a, &mut first));
        let device = call(&mut b, json!({"op":"device"}));
        let mut login =
            json!({"op":"login","email":email,"password":PASSWORD,"device":device["device"]});
        assert_eq!(call(&mut b, login.clone())["needsCode"], true);
        login["code"] = json!(server.code(email));
        let signed = call(&mut b, login);
        call(
            &mut b,
            json!({"op":"start","session":signed["session"],"directory":root.join("b")}),
        );
        let local = tangent_sync::new_id();
        let mut second = json!({"op":"tick","profile":[[local,{"title":"Home"}]],"space":[],"prefs":{&local:{PREF:false}}});
        second["extras"] = json!({&local:{"word":{},"extension":{extension:{"store":"chrome","version":"1.9","pinned":false,"enabled":true}}}});
        for part in ["site-setting/zoom", "permission", "search"] {
            second["extras"][&local][part] = json!({});
        }
        second["extras"][&local]["storage"] = json!({extension:{"values":{}}});
        second["addresses"] = json!({&local:{"rows":{}}});
        second["forms"] = json!({&local:{"rows":{}}});
        second["bookmarks"] = json!({&local:{"rows":[]}});
        // Model a failed native write. The same change must still be pending.
        for _ in 0..2 {
            until(|| {
                call(&mut b, second.clone())["actions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v["value"]["title"] == "Work"))
            });
        }
        second["profile"]
            .as_array_mut()
            .unwrap()
            .push(json!([work, {"title":"Work"}]));
        second["prefs"][&work] = json!({PREF:false});
        until(|| {
            let reply = call(&mut b, second.clone());
            for action in reply["actions"].as_array().into_iter().flatten() {
                match action["part"].as_str().unwrap() {
                    "form" => {
                        if action["set"].is_object() {
                            assert_eq!(action["set"], json!({"city\nBergen":used}));
                            second["forms"][&local]["rows"] = action["set"].clone();
                        }
                    }
                    "address" => {
                        assert_eq!(action["id"], local);
                        second["addresses"][&local]["number"] = action["number"].clone();
                        if action["rows"] != json!({}) {
                            second["addresses"][&local]["rows"] = action["rows"].clone();
                        }
                    }
                    "extension-data" => {
                        assert_eq!(action["key"], extension);
                        second["extras"][&local]["storage"][extension]["values"] =
                            action["set"].clone();
                    }
                    "word" | "extension" | "site-setting/zoom" | "permission" | "search" => {
                        second["extras"][&local][action["part"].as_str().unwrap()]
                            [action["key"].as_str().unwrap()] = action["value"].clone();
                    }
                    "item" => {
                        assert_eq!(action["id"], local);
                        second["bookmarks"][&local]["number"] = action["number"].clone();
                        if action["rows"] == json!({}) {
                            continue;
                        }
                        assert_eq!(action["rows"][&saved]["parent"], folder);
                        second["bookmarks"][&local]["rows"] = json!([
                            [folder, action["rows"][&folder]],
                            [saved, action["rows"][&saved]]
                        ]);
                    }
                    "space" => {
                        assert_eq!(action["value"]["profile"], local);
                        second["space"] = json!([[space, action["value"]]]);
                    }
                    "setting" => {
                        assert_eq!(action["id"], local);
                        second["prefs"][&local][PREF] = action["value"].clone();
                    }
                    _ => panic!("unexpected action"),
                }
            }
            second["bookmarks"][&local]["rows"][1][1]["title"] == "Reference"
                && second["prefs"][&local][PREF] == true
                && second["space"][0][1]["title"] == "School"
        });
        // The native model read the change back synchronously, then a user
        // renamed it before the next timer fired.
        second["bookmarks"][&local]["receipt"] = second["bookmarks"][&local]["rows"].clone();
        second["bookmarks"][&local]["rows"][1][1]["title"] = json!("Documentation");
        call(&mut b, second.clone());
        second["bookmarks"][&local]
            .as_object_mut()
            .unwrap()
            .remove("receipt");
        until(|| settled(&mut b, &mut second));
        until(|| {
            let response = call(&mut b, second.clone());
            let text = response.to_string();
            for private in ["synthetic-only-secret", "4242424242424242", "GB82WEST12345698765432"] {
                assert!(!text.contains(private));
            }
            receiving.lock().unwrap().settled()
        });
        assert_eq!(receiving.lock().unwrap().received.as_ref(), Some(&local));
        second["space"][0][1]["title"] = json!("Books");
        second["prefs"][&local][PREF] = json!(false);
        call(&mut b, second.clone());
        until(|| {
            let reply = call(&mut a, first.clone());
            for action in reply["actions"].as_array().into_iter().flatten() {
                if action["part"] == "item" {
                    assert_eq!(action["id"], home);
                    first["bookmarks"][&home]["number"] = action["number"].clone();
                    if action["rows"][&saved].is_object() {
                        first["bookmarks"][&home]["rows"][1][1] = action["rows"][&saved].clone();
                    }
                }
                if action["part"] == "space" {
                    first["space"][0][1] = action["value"].clone();
                }
                if action["part"] == "setting" {
                    assert_eq!(action["id"], home);
                    first["prefs"][&home][PREF] = action["value"].clone();
                }
            }
            first["bookmarks"][&home]["rows"][1][1]["title"] == "Documentation"
                && first["space"][0][1]["title"] == "Books"
                && first["prefs"][&home][PREF] == false
        });
        for part in ["site-setting/zoom", "permission", "search"] {
            assert_eq!(
                first["extras"][&home][part], second["extras"][&local][part],
                "{part}"
            );
        }
        assert_eq!(
            first["extras"][&home]["storage"],
            second["extras"][&local]["storage"]
        );
        assert_eq!(
            second["forms"][&local]["rows"],
            json!({"city\nBergen":used})
        );
        assert_eq!(
            first["addresses"][&home]["rows"],
            second["addresses"][&local]["rows"]
        );
        assert_eq!(second["extras"][&local]["word"]["Secant"], true);
        assert_eq!(
            second["extras"][&local]["extension"][extension]["pinned"],
            true
        );
        assert_eq!(second["space"][0][1]["theme"]["grain"], 25);
        let devices = call(&mut b, json!({"op":"devices","session":signed["session"]}));
        assert_eq!(devices["devices"].as_array().unwrap().len(), 2);
        assert!(
            devices["devices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["current"] == false && d["tabs"][0]["title"] == "Lesson")
        );
        assert_eq!(first["prefs"][&work][PREF], false);
        until(|| settled(&mut a, &mut first));
        // A stored row that disappears was lost. It's given again, and that is
        // never permission to delete the other device's copy.
        let spaces = std::mem::replace(&mut first["space"], json!([]));
        for _ in 0..2 {
            let reply = call(&mut a, first.clone());
            assert_eq!(reply["actions"][0]["id"], space);
            assert_eq!(reply["actions"][0]["value"], spaces[0][1]);
        }
        first["space"] = spaces;
        until(|| settled(&mut a, &mut first));
        until(|| settled(&mut b, &mut second));
        let at = network::now() - 5000;
        let visit = json!({"url":"https://example.org/lesson","at":at,"title":"Reading"});
        first["history"] = json!({&home:{"rows":[visit]}});
        second["history"] = json!({&local:{"rows":[]}});
        call(&mut a, first.clone());
        let history_action = |reply: Value| {
            reply["actions"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|v| v["part"] == "history")
                .cloned()
                .unwrap_or(Value::Null)
        };
        until(|| history_action(call(&mut b, second.clone()))["add"][0] == visit);
        // A missed write is retried. A readback never creates a duplicate.
        assert_eq!(
            history_action(call(&mut b, second.clone()))["add"][0],
            visit
        );
        second["history"][&local]["rows"] = json!([visit]);
        assert_eq!(
            history_action(call(&mut b, second.clone()))["add"],
            json!([])
        );
        second["history"][&local] = json!({"rows":[],"removed":[{"id":tangent_sync::new_id(),"time":network::now(),"value":{"url":visit["url"]}}]});
        call(&mut b, second.clone());
        until(|| history_action(call(&mut a, first.clone()))["remove"][0]["at"] == at);
        first["history"][&home]["rows"] = json!([]);
        assert_eq!(
            history_action(call(&mut a, first.clone()))["remove"],
            json!([])
        );
        first["profile"].as_array_mut().unwrap().pop();
        first["removed"] = json!({"profile":[work]});
        call(&mut a, first.clone());
        // The other device follows. What else it's told doesn't wait for that.
        let delete = json!({"part":"profile","id":work,"value":null});
        until(|| {
            let reply = call(&mut b, second.clone());
            reply["order"].is_array() && reply["actions"].as_array().unwrap().last() == Some(&delete)
        });
        second["profile"].as_array_mut().unwrap().pop();
        second["removed"] = json!({"profile":[work]});
        assert!(!call(&mut b, second.clone())["actions"].as_array().unwrap().contains(&delete));
        // Removing the last two saved items must pause uploads. A stale
        // response must neither dismiss the question nor authorize deletion.
        let before = first["bookmarks"][&home]["rows"].clone();
        first["bookmarks"][&home]["rows"] = json!([]);
        first["bookmarks"][&home]["removed"] = json!([folder, saved]);
        until(|| call(&mut a, first.clone())["deletions"].is_object());
        let pending = call(&mut a, first.clone())["deletions"].clone();
        assert_eq!(
            pending["counts"],
            json!([{"kind":"item","deleting":2,"left":0}])
        );
        assert_eq!(
            call(&mut a, json!({"op":"confirm-deletes","token":"old"}))["accepted"],
            false
        );
        assert_eq!(call(&mut a, first.clone())["deletions"], pending);
        // "Bring them back" offers the browser both items again. Nothing
        // reached the other device, and a second answer does nothing.
        let no = json!({"op":"undo-deletes","token":pending["token"]});
        assert_eq!(call(&mut a, no.clone())["accepted"], true);
        assert_eq!(call(&mut a, no)["accepted"], false);
        first["bookmarks"][&home]["removed"] = json!([]);
        let back = |reply: Value| {
            let mut actions = reply["actions"].as_array().into_iter().flatten();
            actions
                .find(|v| {
                    v["part"] == "item"
                        && [&folder, &saved]
                            .iter()
                            .all(|&id| v["rows"][id].is_object())
                })
                .map(|v| v["number"].clone())
        };
        until(|| {
            let number = back(call(&mut a, first.clone()));
            if let Some(number) = &number {
                first["bookmarks"][&home]["number"] = number.clone();
            }
            number.is_some()
        });
        // The browser shows them again, then the person deletes them again.
        first["bookmarks"][&home]["rows"] = before;
        until(|| {
            let reply = call(&mut a, first.clone());
            reply["deletions"].is_null() && back(reply).is_none()
        });
        first["bookmarks"][&home]["rows"] = json!([]);
        first["bookmarks"][&home]["removed"] = json!([folder, saved]);
        until(|| call(&mut a, first.clone())["deletions"].is_object());
        let pending = call(&mut a, first.clone())["deletions"].clone();
        let yes = json!({"op":"confirm-deletes","token":pending["token"]});
        assert_eq!(call(&mut a, yes.clone())["accepted"], true);
        assert_eq!(call(&mut a, yes)["accepted"], false);
        until(|| {
            call(&mut b, second.clone())["actions"]
                .as_array()
                .is_some_and(|a| {
                    a.iter()
                        .any(|v| v["part"] == "item" && v["rows"].get(&saved) == Some(&Value::Null))
                })
        });
        call(
            &mut a,
            json!({"op":"sign-out","devices":"others","session":created["session"],"email":email,"password":PASSWORD}),
        );
        let remaining = call(&mut a, json!({"op":"devices","session":created["session"]}));
        assert_eq!(remaining["devices"].as_array().unwrap().len(), 1);
        assert_eq!(remaining["devices"][0]["current"], true);
        b.port().unwrap().close();
        call(
            &mut b,
            json!({"op":"revoke","session":signed["session"],"email":email}),
        );
        let session = serde_json::from_value(signed["session"].clone()).unwrap();
        assert!(matches!(
            Account::new(&server).info(&session),
            Err(Error::SignedOut)
        ));
        call(&mut a, json!({"op":"stop"}));
        call(&mut b, json!({"op":"code","for":"recover","email":email}));
        let recovered = call(
            &mut b,
            json!({"op":"recover","email":email,"key":created["recovery"],
            "device":device["device"],"new":"a different long synthetic password","code":server.code(email)}),
        );
        assert_eq!(
            recovered["session"]["account"],
            created["session"]["account"]
        );
        std::fs::remove_dir_all(root).unwrap();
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
            stores: None,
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
        let sign_in = |b: &mut Browser, password: &str| {
            let device = call(b, json!({"op":"device"}))["device"].clone();
            let mut login = json!({"op":"login","email":email,"password":password,"device":device});
            assert_eq!(call(b, login.clone())["needsCode"], true);
            login["code"] = json!(server.code(email));
            call(b, login)["session"].clone()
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
        call(&mut a, ask("sign-out", json!({"devices":other,"password":PASSWORD})));
        assert!(!signed_in(&mut b, &theirs) && devices(&mut a).len() == 1);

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
        let [home, school, travel] = [(); 3].map(|()| tangent_sync::new_id());
        let space = |title: &str| json!({"profile":home,"title":title,"icon":"x"});
        let mut model = json!({"op":"tick","profile":[[home,{"title":"Home"}]],"prefs":{},
            "space":[[school,space("School")],[travel,space("Travel")]]});
        let since = |a: &mut Browser| {
            assert!(call(a, ask("history", json!({})))["since"].is_i64());
        };
        let found = |a: &mut Browser, moment: i64| {
            since(a);
            call(a, ask("compare", json!({"moment":moment})))["kinds"].clone()
        };
        until(|| {
            call(&mut a, model.clone());
            let kinds = found(&mut a, 0);
            kinds == json!([]) && call(&mut a, model.clone())["status"] == "Connected"
        });
        std::thread::sleep(Duration::from_secs(2));
        let before = network::now();
        model["space"].as_array_mut().unwrap().pop();
        model["removed"] = json!({"space":[travel]});
        call(&mut a, model.clone());
        until(|| found(&mut a, before) == json!([{"kind":"space","count":1,"names":["Travel"]}]));
        call(&mut a, ask("put-back", json!({"kinds":["password"]})));
        model["removed"] = json!({});
        assert_eq!(call(&mut a, model.clone())["actions"], json!([]));
        found(&mut a, before);
        call(&mut a, ask("put-back", json!({"kinds":["space"]})));
        until(|| {
            let reply = call(&mut a, model.clone());
            let actions = reply["actions"].as_array().unwrap();
            actions.iter().any(|v| v["part"] == "space" && v["value"]["title"] == "Travel")
        });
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
        model["removed"] = json!({});
        until(|| call(&mut a, model.clone())["status"] == "Connected");
        let theirs = sign_in(&mut b, NEW);

        // With nothing but an emailed code
        let digits = code(&mut b, "account", &none);
        call(&mut b, json!({"op":"sign-out","devices":"all","email":email,"proof":digits}));
        assert!(!signed_in(&mut a, mine) && !signed_in(&mut b, &theirs));
        let digits = code(&mut b, "account", &none);
        let erase = call(&mut b, json!({"op":"erase","email":email,"proof":digits}));
        assert!(erase["until"].as_i64().unwrap() > week);
        call(&mut a, json!({"op":"stop"}));
        std::fs::remove_dir_all(root).unwrap();
    }
}
