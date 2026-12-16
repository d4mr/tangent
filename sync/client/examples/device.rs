//! One device as a program of its own, so that a test can mix versions of this library (tests/versions.rs).
//! Takes one JSON list per line and answers with one line. Later versions must keep these commands.
//!     device <server> <folder>

#[path = "../tests/common/mod.rs"]
mod common;

use std::io::BufRead;

use common::http::Server;
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::{Account, Choice, Device, Engine, Error, Key, Progress, Proofs, Session};

const KINDS: [&str; 5] = ["item", "password", "setting", "space", "visit"];

struct This {
    server: Server,
    folder: String,
    /// Asked for a code with this one, so the second try must use it too.
    device: Device,
    engine: Option<Engine>,
}

impl This {
    fn open(&mut self) {
        let Ok(session) = std::fs::read(format!("{}/session", self.folder)) else { return };
        let session: Session = serde_json::from_slice(&session).expect("an earlier version's session must stay readable");
        let db = Connection::open(format!("{}/database", self.folder)).unwrap();
        self.engine = Some(Engine::open(db, session, Choice { kinds: KINDS.map(String::from).into(), ..Default::default() }).unwrap());
    }

    fn signed_in(&mut self, session: Session) -> Value {
        std::fs::write(format!("{}/session", self.folder), serde_json::to_vec(&session).unwrap()).unwrap();
        self.open();
        json!("signed in")
    }

    fn run(&mut self, command: &[Value]) -> Result<Value, Error> {
        let text = |i: usize| command.get(i).and_then(Value::as_str).unwrap_or("");
        let key = || Key::new(text(1), text(2), text(3));
        let now = self.server.now();
        Ok(match text(0) {
            "create" => {
                let (session, _) = Account::new(&self.server).create(text(1), text(2), text(3), self.device.clone())?;
                self.signed_in(session)
            }
            "sign in" => {
                let code = Some(text(2)).filter(|c| !c.is_empty());
                let proofs = Proofs { password: Some(text(3)), code, ..Default::default() };
                let session = Account::new(&self.server).sign_in(text(1), &proofs, self.device.clone())?;
                self.signed_in(session)
            }
            "edit" => json!(self.engine.as_mut().unwrap().edit(key(), command[4].clone(), now)?),
            "delete" => json!(self.engine.as_mut().unwrap().delete(key(), now)?),
            "sync" => {
                let engine = self.engine.as_mut().unwrap();
                loop {
                    match engine.sync(&self.server, &|| self.server.now())? {
                        Progress::AskAboutDeletes(question) => engine.confirm_deletes(question),
                        done => break json!(format!("{done:?}")),
                    }
                }
            }
            "list" => {
                let engine = self.engine.as_ref().unwrap();
                let mut all = Vec::new();
                for kind in KINDS {
                    all.extend(engine.list(kind, text(1))?.into_iter().map(|c| json!([c.key.kind, c.key.name, c.time, c.value])));
                }
                json!(all)
            }
            other => panic!("unknown command {other}"),
        })
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    let mut this = This { server: Server::at(&arguments[1]), folder: arguments[2].clone(), device: Device::new("device"), engine: None };
    this.open();
    for line in std::io::stdin().lock().lines() {
        let command: Vec<Value> = serde_json::from_str(&line.unwrap()).unwrap();
        match this.run(&command) {
            Ok(answer) => println!("{}", json!({"ok": answer})),
            Err(why) => println!("{}", json!({"error": format!("{why:?}")})),
        }
    }
}
