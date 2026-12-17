//! Drives DISABLED_PasswordStoreWithoutTicks against the local Worker. See README.md.
#[path = "../../client/tests/common/mod.rs"]
mod common;

use common::http::Server;
use rusqlite::Connection;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use tangent_sync::{Account, Choice, Device, Engine, Error, Key, Progress, Proofs, Session};
use tangent_sync_chromium::{Bridge, Entity, Type, types};

const PASSWORD: &str = "synthetic account for reading logins";

fn sync(engine: &mut Engine, server: &Server) {
    assert!(matches!(engine.sync(server, &|| server.now()), Ok(Progress::Idle)));
}

fn choice() -> Choice {
    Choice { kinds: ["profile", "space", "setting", "password", "form", "address", "visit", "visits-deleted"].map(String::from).into(), ..Default::default() }
}

// An existing account database that knows both profiles, and login stores
// without a marker. The browser never needs a catalog tick in this test.
fn prepare(root: &Path, session: &Session, server: &Server, ids: [&str; 2]) {
    let folder = root.join("Tangent Sync");
    std::fs::create_dir_all(&folder).unwrap();
    let db = Connection::open(folder.join(format!("{}.sqlite", session.account.hex()))).unwrap();
    let mut engine = Engine::open(db, session.clone(), choice()).unwrap();
    let mut bridge = Bridge::open(&mut engine, &session.device.id.text(), include_str!("../../../TANGENT_VERSION").trim()).unwrap();
    sync(&mut engine, server);
    let profiles = ids.into_iter().zip(["Home", "Work"]).map(|(id, title)| (id.to_string(), json!({"title":title}))).collect::<Vec<_>>();
    // Already in the account, so joining keeps these IDs.
    for (id, value) in &profiles {
        engine.edit(Key::new("profile", "", id), value.clone(), server.now()).unwrap();
    }
    sync(&mut engine, server);
    let t = Type::Profiles;
    assert!(!bridge.start(&mut engine, "", t, None).unwrap());
    let entries = profiles.into_iter().map(|(id, value)| {
        let contents = types::write(t, &id, &value).unwrap();
        Entity { hash: t.hash(&types::tag(t, &id, &contents)), contents, version: -1, time: server.now(), ..Entity::default() }
    }).collect();
    bridge.commit(&mut engine, "", t, entries, server.now()).unwrap();
    bridge.join(&mut engine, &[""], server.now()).unwrap();
    bridge.updates(&mut engine, "", t).unwrap();
    // This login was already sent by an earlier version of the app. The
    // login file has no processor marker. Joining must keep exactly one.
    let existing = Key::of("password", ids[1], &["https://login.test/", "https://login.test/in", "same", "", ""]);
    engine.edit(existing, json!({"user":"same","password":"office"}), server.now()).unwrap();
    sync(&mut engine, server);
    for id in ids {
        assert_eq!(bridge.shared(&engine, "profile", id).unwrap().as_deref(), Some(id));
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let binary = args.next().expect("path to tangent_browser_tests");
    let library = args.next().expect("path to local lab library");
    assert!(args.next().is_none());
    let display = Command::new("python3").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/lib/offscreen_display.py"))
        .arg(&binary).output().unwrap();
    assert!(display.status.success(), "{}", String::from_utf8_lossy(&display.stderr));
    for key in ["SYNC_SERVER", "SYNC_HOOKS", "SYNC_EMAILS"] {
        assert!(std::env::var_os(key).is_none(), "only local test accounts");
    }
    let server = Server::at("http://127.0.0.1:53613");
    let account = Account::new(&server);
    let email = server.new_email();
    account.send_code(&email, "sign-up", None).unwrap();
    let (session, _) = account.create(&email, &server.code(&email), PASSWORD, Device::new("browser")).unwrap();
    let device = Device::new("peer");
    let proofs = Proofs { password: Some(PASSWORD), ..Default::default() };
    assert_eq!(account.sign_in(&email, &proofs, device.clone()).err(), Some(Error::CodeNeeded));
    let other = account.sign_in(&email, &Proofs { code: Some(&server.code(&email)), ..proofs }, device).unwrap();
    let mut socket = server.try_socket(&other.credential(), std::time::Duration::from_secs(30)).unwrap();
    let origin = other.device.id.text();
    let mut peer = Engine::open(Connection::open_in_memory().unwrap(), other, choice()).unwrap();
    let root = std::env::temp_dir().join(tangent_sync::new_id());
    std::fs::create_dir(&root).unwrap();
    let mut child = Command::new(binary)
        .args(["--single-process-tests", "--gtest_also_run_disabled_tests", "--tangent-sync-lab",
               "--gtest_filter=TangentWorkspacePresentationTest.DISABLED_PasswordStoreWithoutTicks"])
        .arg(format!("--tangent-dylib={}", library.to_str().unwrap()))
        .arg(format!("--user-data-dir={}", root.display()))
        .env("TANGENT_PROFILE_DIR", &root).env("TANGENT_TEST_DISPLAY", "offscreen")
        .env("SECANT_OFFSCREEN_DISPLAY", String::from_utf8(display.stdout).unwrap().trim())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut home = String::new();
    let mut work = String::new();
    let mut passed = false;
    let address = tangent_sync::new_id();
    let first = server.now() - 3_600_000;
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        println!("{line}");
        let Some(command) = line.strip_prefix("PASSWORD ") else { continue };
        let reply = match command.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["start", a, b] => {
                (home, work) = (a.to_string(), b.to_string());
                prepare(&root, &session, &server, [a, b]);
                sync(&mut peer, &server);
                json!({"session":session,"email":email})
            }
            ["expect", user, secret] => loop {
                sync(&mut peer, &server);
                let rows = peer.list("password", &home).unwrap();
                let office = peer.list("password", &work).unwrap();
                let matching: Vec<_> = rows.iter().filter(|r| r.value.as_ref().unwrap()["user"] == *user).collect();
                let found = if *secret == "deleted" { matching.is_empty() } else {
                    matching.len() == 1 && matching[0].value.as_ref().unwrap()["password"] == *secret
                };
                if found && !office.is_empty() && rows.len() >= 4 {
                    assert_eq!(office.len(), 1);
                    assert_eq!(office[0].value.as_ref().unwrap()["password"], "office");
                    assert_eq!(rows.len(), if *user == "extra" && *secret != "deleted" { 5 } else { 4 });
                    assert!(rows.iter().any(|r| r.key.name.starts_with("http://plain.test/\n")));
                    assert!(rows.iter().any(|r| r.key.name.starts_with("https://dialog.test/Restricted\n")));
                    assert!(rows.iter().any(|r| r.key.name.starts_with("federation://login.test/id.test\n")));
                    break json!({"time":matching.first().map(|row| row.time)});
                }
                // Wait for a server push. No timer reads the database.
                socket.read().expect("missing password upload");
            },
            ["history", stage @ ("incoming" | "clear")] => {
                let url = "https://history.test/incoming";
                let now = server.now();
                let (kind, value) = if *stage == "incoming" {
                    ("visit", json!({"device":origin,"url":url,"at":now-5000,"title":"Imported","via":"typed"}))
                } else {
                    ("visits-deleted", json!({"url":url}))
                };
                peer.edit(Key::new(kind, &home, &tangent_sync::new_id()), value, now).unwrap();
                sync(&mut peer, &server);
                json!({})
            }
            ["history", stage] => loop {
                sync(&mut peer, &server);
                let pages = peer.list("visit", &home).unwrap();
                let has = |name: &str| pages.iter().any(|p| p.value.as_ref().unwrap()["url"] == format!("https://history.test/{name}"));
                let ready = match *stage {
                    "local" => has("local") && has("offline") && has("held"),
                    "live" => has("live"),
                    "removed" => !has("live") && peer.list("visits-deleted", &home).unwrap().iter()
                        .any(|d| d.value.as_ref().unwrap()["url"] == "https://history.test/live"),
                    _ => panic!("{stage}"),
                };
                if ready {
                    assert!(peer.list("visit", &work).unwrap().is_empty());
                    break json!({});
                }
                socket.read().expect("missing history upload");
            },
            ["web", change @ ("incoming" | "update" | "delete")] => {
                let form = Key::of("form", &home, &["project|code", "remote"]);
                let person = Key::new("address", &home, &address);
                let at = server.now();
                if *change == "delete" {
                    peer.delete(form, at).unwrap();
                    peer.delete(person, at).unwrap();
                } else {
                    let (name, used) = if *change == "incoming" {
                        ("First Person", json!({"used":first}))
                    } else {
                        ("Second Person", json!({"x-chromium-first":first,"used":at}))
                    };
                    peer.edit(form, used, at).unwrap();
                    peer.edit(person, json!({"name":name,"country":"US","organization":"remote",
                        "street-address":"456 Test Street","postal-code":"02108"}), at).unwrap();
                }
                sync(&mut peer, &server);
                json!({})
            }
            ["web", stage] => loop {
                sync(&mut peer, &server);
                let forms = peer.list("form", &home).unwrap();
                let addresses = peer.list("address", &home).unwrap();
                let keys: &[&str] = match *stage {
                    "local" | "changed" | "removed" => &["local"],
                    "added" => &["local", "extra"],
                    "offline" => &["local", "offline"],
                    "held" => &["local", "offline", "held"],
                    _ => panic!("{stage}"),
                };
                let ready = |key: &&str| {
                    let changed = *stage != "local" && *key == "local";
                    let name = if changed { "Ada Lovelace" } else { "Ada M. Lovelace" };
                    forms.iter().any(|f| f.key.name == format!("project|code\n{key}") &&
                        f.value.as_ref().unwrap()["x-chromium-first"].is_number() == changed)
                        && addresses.iter().any(|a| {
                            let row = a.value.as_ref().unwrap();
                            row["organization"] == *key && row["name"] == name
                        })
                };
                if forms.len() == keys.len() && addresses.len() == keys.len() && keys.iter().all(ready) {
                    assert!(peer.list("address", &work).unwrap().is_empty());
                    assert!(peer.list("form", &work).unwrap().is_empty());
                    break json!({});
                }
                socket.read().expect("missing Web Data upload");
            },
            ["incoming"] => {
                let key = Key::of("password", &home, &["https://login.test/", "https://login.test/in", "same", "", ""]);
                peer.edit(key, json!({"password":"incoming"}), server.now()).unwrap();
                sync(&mut peer, &server);
                json!({})
            }
            ["hold"] => {
                assert_eq!(server.hook("watch-uploads", json!({})), true);
                assert_eq!(server.hook("hold-read", json!({})), true);
                json!({})
            }
            [event @ ("reading" | "release-read")] => {
                assert_eq!(server.hook(event, json!({})), true);
                json!({})
            }
            ["quiet"] => {
                assert_eq!(server.hook("upload-attempts", json!({})), json!([]));
                json!({})
            }
            ["settings", "secure"] => loop {
                sync(&mut peer, &server);
                let key = Key::new("setting", &home, "x-chromium.browser.show_home_button");
                if peer.get(&key).unwrap().and_then(|row| row.value) == Some(json!(true)) {
                    break json!({});
                }
                socket.read().expect("missing protected preference");
            },
            ["remove-work"] => {
                // This edit was made while disconnected, immediately before
                // handing both profiles to the account coordinator.
                let key = Key::new("setting", &work, "do-not-track");
                loop {
                    sync(&mut peer, &server);
                    if peer.get(&key).unwrap().and_then(|row| row.value) == Some(json!(true)) {
                        break;
                    }
                    socket.read().expect("missing offline preference");
                }
                peer.delete(Key::new("profile", "", &work), server.now()).unwrap();
                sync(&mut peer, &server);
                json!({})
            }
            ["local", id, state] => loop {
                sync(&mut peer, &server);
                let profile = peer.get(&Key::new("profile", "", id)).unwrap();
                let rows = peer.list("password", id).unwrap();
                if *state == "added" && rows.len() == 1 &&
                    ["visit", "form", "address"].iter().all(|kind| peer.list(kind, id).unwrap().len() == 1) {
                    assert_eq!(rows[0].value.as_ref().unwrap()["password"], "late");
                    break json!({});
                }
                if *state == "removed" && profile.is_some_and(|p| p.deleted) {
                    break json!({});
                }
                socket.read().expect("missing profile change");
            },
            ["done"] => { passed = true; json!({}) }
            _ => panic!("unexpected request {command}"),
        };
        writeln!(input, "{reply}").unwrap();
    }
    let status = child.wait().unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert!(status.success() && passed);
}
