//! The real server on this computer, and how to call it.
#![allow(dead_code)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tangent_sync::crypto::random;
use tangent_sync::wire::{Answer, NoAnswer};
use tangent_sync::{Session, Transport};
use tungstenite::WebSocket;
use tungstenite::client::IntoClientRequest;

use super::Dice;

pub struct Server {
    process: Option<Child>,
    pub url: String,
    http: ureq::Agent,
    ahead: AtomicI64,
    /// Some calls get lost on the way there or back.
    pub faults: Mutex<Option<Dice>>,
    /// How many codes were read for each address.
    read: Mutex<HashMap<String, usize>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            drop(process.stdin.take());
            let _ = process.wait();
        }
    }
}

impl Server {
    /// The server in `sync/server`, or in the folder `SERVER` names. With `SYNC_SERVER` the one that's deployed there, whose emails are real
    /// and whose clock can't be moved. `sync/server/README.md` says how.
    pub fn start() -> Server {
        if let Ok(url) = std::env::var("SYNC_SERVER") {
            return Server::at(url.trim_end_matches('/'));
        }
        let folder = std::env::var("SERVER").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../server").into());
        // It ends when its input does, so also when this test is stopped.
        let mut process = Command::new("sh")
            .args(["-c", "exec 3<&0; node test/local.ts & cat <&3 >/dev/null; kill $!"])
            .env("PORT", "0")
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("this test needs Node");
        let mut line = String::new();
        BufReader::new(process.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let url = line.split_whitespace().find(|w| w.starts_with("http://")).expect("the server didn't start. Run npm install in sync/server");
        let mut server = Server::at(url.trim_end_matches('.'));
        server.process = Some(process);
        server
    }

    /// One that's running already.
    pub fn at(url: &str) -> Server {
        let http = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(20))).build();
        Server { process: None, url: url.into(), http: http.into(), ahead: AtomicI64::new(0), faults: Mutex::new(None), read: Mutex::default() }
    }

    pub fn now(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64 + self.ahead.load(Ordering::Relaxed)
    }

    pub fn hook(&self, name: &str, input: Value) -> Value {
        let at = std::env::var("SYNC_HOOKS").unwrap_or_else(|_| format!("{}/test", self.url));
        let key = std::env::var("SYNC_HOOKS_KEY").unwrap_or_default();
        let mut answer = self.http.post(format!("{at}/{name}")).header("Authorization", format!("Bearer {key}")).send(input.to_string()).unwrap();
        assert_eq!(answer.status(), 200, "{name}");
        serde_json::from_slice(&answer.body_mut().read_to_vec().unwrap()).unwrap()
    }

    /// A server that's deployed goes by the real time.
    pub fn has_clock(&self) -> bool {
        std::env::var("SYNC_SERVER").is_err()
    }

    pub fn wait(&self, time: i64) {
        let ahead = self.ahead.fetch_add(time, Ordering::Relaxed) + time;
        self.hook("clock", json!({"ahead": ahead}));
    }

    /// An address that this server can send to, and whose emails can be read.
    pub fn new_email(&self) -> String {
        let name: String = random::<8>().iter().map(|b| format!("{b:02x}")).collect();
        std::env::var("SYNC_EMAILS").unwrap_or_else(|_| "*@example.com".into()).replace('*', &name)
    }

    /// The last code sent to an address. Waits for the next one if the emails are real.
    pub fn code(&self, email: &str) -> String {
        let is_code = |l: &&str| l.len() == 6 && l.bytes().all(|b| b.is_ascii_digit());
        let patience = Duration::from_secs(if std::env::var("SYNC_HOOKS").is_ok() { 120 } else { 0 });
        let (start, mut all) = (Instant::now(), self.read.lock().unwrap());
        let read = all.entry(email.into()).or_default();
        loop {
            let mail = self.hook("mail", json!({"to": email}));
            let texts = mail.as_array().unwrap().iter().map(|m| m["text"].as_str().unwrap());
            let codes: Vec<&str> = texts.filter_map(|t| t.lines().map(str::trim).find(is_code)).collect();
            if codes.len() > *read || start.elapsed() >= patience {
                *read = codes.len();
                return (*codes.last().expect("no code was sent")).into();
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    pub fn socket(&self, session: &Session) -> WebSocket<TcpStream> {
        self.try_socket(&session.credential(), Duration::from_secs(10)).unwrap()
    }

    pub fn try_socket(&self, credential: &str, patience: Duration) -> Option<WebSocket<TcpStream>> {
        let address = self.url.strip_prefix("http://").unwrap();
        let mut request = format!("ws://{address}/v1/socket").into_client_request().unwrap();
        let protocols = format!("tangent-sync-1, {credential}");
        request.headers_mut().insert("Sec-WebSocket-Protocol", protocols.parse().unwrap());
        let stream = TcpStream::connect(address).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        let socket = tungstenite::client(request, stream).ok()?.0;
        socket.get_ref().set_read_timeout(Some(patience)).ok()?;
        Some(socket)
    }
}

impl Transport for Server {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        self.call_as("Test/1.0.0", method, path, credential, body)
    }
}

impl Server {
    pub fn call_as(&self, app: &str, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
        let lost = |percent| self.faults.lock().unwrap().as_mut().is_some_and(|d| d.chance(percent));
        if lost(4.0) {
            return Err(NoAnswer);
        }
        let url = format!("{}{path}", self.url);
        let auth = credential.map(|c| format!("Bearer {c}"));
        let sent = match method {
            "GET" => auth.iter().fold(self.http.get(url).header("Sync-App", app), |r, a| r.header("Authorization", a)).call(),
            _ => auth.iter().fold(self.http.post(url).header("Sync-App", app), |r, a| r.header("Authorization", a)).content_type("application/json").send(body.unwrap_or(b"{}")),
        };
        let mut answer = sent.map_err(|_| NoAnswer)?;
        let body = answer.body_mut().with_config().limit(16 << 20).read_to_vec().map_err(|_| NoAnswer)?;
        if lost(4.0) { Err(NoAnswer) } else { Ok(Answer { status: answer.status().as_u16(), body }) }
    }
}
