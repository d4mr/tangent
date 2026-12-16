//! One account per browser process. The native coordinator calls this on a
//! serial background queue. Only the Live thread touches the engine and bridge.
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

    pub fn request(&mut self, input: Value) -> Value {
        match self.handle(input) {
            Ok(value) => value,
            Err(Error::Later(Some(seconds))) => {
                let minutes = seconds.div_ceil(60).max(1);
                let s = if minutes == 1 { "" } else { "s" };
                json!({"error": format!("Too many tries. Try again in {minutes} minute{s}.")})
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
        if self.running.is_some() && !matches!(op, "devices" | "revoke-others") {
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
        match op {
            "device" => Ok(json!({"device": Device::new("Tangent on Mac")})),
            "code" | "recovery-code" => {
                account.send_code(
                    email,
                    if op == "code" { "sign-up" } else { "recover" },
                    None,
                )?;
                Ok(json!({}))
            }
            "create" | "recover" => {
                let password = field(&input, "password")?;
                if check_new_password(password).is_err() {
                    return Ok(
                        json!({"error":"Choose a less predictable password of at least 15 characters."}),
                    );
                }
                if op == "recover" {
                    let proofs = Proofs {
                        code: Some(field(&input, "code")?),
                        recovery: Some(
                            tangent_sync::crypto::RecoveryKey::read(field(&input, "key")?)
                                .ok_or(Error::WrongProof)?,
                        ),
                        ..Default::default()
                    };
                    return Ok(
                        json!({"session":account.recover(email,&proofs,password,device()?,None)?}),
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
            "devices" | "revoke-others" => {
                let running = self.running.as_ref().ok_or(Error::SignedOut)?;
                let session = session()?;
                if op == "revoke-others" {
                    let proofs = Proofs {
                        password: Some(field(&input, "password")?),
                        ..Default::default()
                    };
                    account.sign_out(Some(&session), Who::Others, email, &proofs)?;
                }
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
                let catalog = Arc::new(Mutex::new(Catalog::open(&mut engine, VERSION.trim())?));
                let live = Live::start(engine, network.clone(), Pace::default());
                self.running = Some(Running {
                    network,
                    live,
                    catalog,
                    review: None,
                });
                Ok(json!({}))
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
        call(&mut a, json!({"op":"code","email":email}));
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
        let remaining = call(
            &mut a,
            json!({"op":"revoke-others","session":created["session"],"email":email,"password":PASSWORD}),
        );
        assert_eq!(remaining["devices"].as_array().unwrap().len(), 1);
        assert_eq!(remaining["devices"][0]["current"], true);
        call(&mut b, json!({"op":"stop"}));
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
        call(&mut b, json!({"op":"recovery-code","email":email}));
        let recovered = call(
            &mut b,
            json!({"op":"recover","email":email,"key":created["recovery"],
            "device":device["device"],"password":"a different long synthetic password","code":server.code(email)}),
        );
        assert_eq!(
            recovered["session"]["account"],
            created["session"]["account"]
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
