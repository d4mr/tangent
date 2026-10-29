//! The endpoint state machine driven by an arbitrary mix of client frames,
//! tab facts, host receipts and pairing decisions. It never panics, and
//! nothing a classifier refuses ever reaches Chromium.
#![no_main]

use std::path::PathBuf;
use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};
use tangent_ui_fuzz::agent::classify::{self, Class, COMMANDS};
use tangent_ui_fuzz::agent::endpoint::{Config, Effect, Endpoint, Input, OpenedTab, Output};
use tangent_ui_fuzz::agent::pairing::{HostIdentity, PairingStore};
use tangent_ui_fuzz::agent::targets::{TabFact, TabKind};

fn dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("tangent-fuzz-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    })
}

fn identity(n: u8) -> HostIdentity {
    HostIdentity {
        executable: PathBuf::from(format!("/Applications/A{n}.app/Contents/MacOS/A{n}")),
        signing_id: Some(format!("com.example.a{n}")),
        team_id: (n % 4 != 3).then(|| "T".into()),
        cdhash: None,
    }
}

fn tab(n: u8, profile: u8) -> TabFact {
    TabFact {
        tab_id: format!("tab{}", n % 6),
        space_id: format!("space{}", n % 2),
        profile: format!("p{}", profile % 2),
        target_id: format!("T{n}"),
        url: format!("https://{n}.test/"),
        title: String::new(),
        kind: match n % 5 { 3 => TabKind::Peek, 4 => TabKind::Surface, _ => TabKind::Ordinary },
        displayed_size: (n % 3 == 0).then_some((u32::from(n), 0)),
    }
}

struct Bytes<'a>(&'a [u8]);
impl Bytes<'_> {
    fn byte(&mut self) -> Option<u8> {
        let (b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*b)
    }
    fn take(&mut self, n: usize) -> &[u8] {
        let n = n.min(self.0.len());
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }
}

fuzz_target!(|data: &[u8]| {
    let store_dir = dir().join("store");
    let _ = std::fs::remove_dir_all(&store_dir);
    let store = PairingStore::load(PairingStore::path_in(&store_dir)).unwrap();
    let mut endpoint = Endpoint::new(
        Config {
            product: String::new(),
            revision: String::new(),
            user_agent: String::new(),
            js_version: String::new(),
            uploads_root: dir().join("uploads"),
        },
        store,
    );
    let mut sessions: Vec<String> = vec!["CHILD".into()];
    let mut attaches: Vec<u64> = Vec::new();
    let mut requests: Vec<u64> = Vec::new();
    let mut prompts: Vec<u64> = Vec::new();
    let mut bytes = Bytes(data);
    while let Some(op) = bytes.byte() {
        let arg = bytes.byte().unwrap_or(0);
        let input = match op % 10 {
            0 => Input::Connected { conn: u64::from(arg % 3), identity: Ok(identity(arg)) },
            1 => Input::Disconnected { conn: u64::from(arg % 3) },
            2 => {
                let len = usize::from(bytes.byte().unwrap_or(0));
                Input::Frame { conn: u64::from(arg % 3), bytes: bytes.take(len).to_vec() }
            }
            3 | 4 => {
                // A well-formed command: any classified method, maybe on a
                // session we have seen.
                let (method, _) = COMMANDS[usize::from(arg) * 7 % COMMANDS.len()];
                let extra = bytes.byte().unwrap_or(0);
                let mut cmd = json!({"id": extra, "method": method, "params": {
                    "targetId": format!("T{}", extra % 8), "flatten": extra % 2 == 0,
                    "autoAttach": true, "discover": true, "url": "about:blank",
                    "files": ["/etc/hosts"], "sessionId": sessions.get(usize::from(extra) % sessions.len()),
                }});
                if extra % 3 != 0 {
                    cmd["sessionId"] = Value::from(sessions[usize::from(extra) % sessions.len()].clone());
                }
                Input::Frame { conn: u64::from(extra % 3), bytes: cmd.to_string().into_bytes() }
            }
            5 => Input::Tabs((0..arg % 8).map(|i| tab(i.wrapping_add(arg), i)).collect()),
            6 => match attaches.get(usize::from(arg) % attaches.len().max(1)) {
                Some(attach) => Input::Attached { attach: *attach, ok: arg % 5 != 0 },
                None => continue,
            },
            7 => match attaches.get(usize::from(arg) % attaches.len().max(1)) {
                Some(attach) if arg % 2 == 0 => Input::HostDetached { attach: *attach },
                Some(attach) => Input::HostMessage {
                    attach: *attach,
                    json: json!({"method": "Target.attachedToTarget",
                                 "params": {"sessionId": "CHILD", "targetInfo": {}}}).to_string(),
                },
                None => continue,
            },
            8 => match requests.get(usize::from(arg) % requests.len().max(1)) {
                Some(request) if arg % 2 == 0 => Input::Opened {
                    request: *request,
                    result: Ok(OpenedTab { tab_id: format!("tab{}", arg % 6), target_id: format!("T{arg}"), space_id: "space0".into() }),
                },
                Some(request) => Input::Closed { request: *request, ok: arg % 3 != 0 },
                None => continue,
            },
            _ => match prompts.get(usize::from(arg) % prompts.len().max(1)) {
                Some(prompt) => Input::PairingDecision {
                    prompt: *prompt,
                    profile: (arg % 3 != 0).then(|| format!("p{}", arg % 2)),
                    sealed: arg % 7 == 0,
                },
                None => continue,
            },
        };
        for output in endpoint.handle(input) {
            match output {
                Output::Host(Effect::Attach { attach, .. }) => attaches.push(attach),
                Output::Host(Effect::OpenTab { request, .. } | Effect::CloseTab { request, .. }) => {
                    requests.push(request)
                }
                Output::Host(Effect::Dispatch { message, .. }) => {
                    let m: Value = serde_json::from_str(&message).unwrap();
                    let method = m["method"].as_str().unwrap();
                    let class = classify::class_of(method);
                    assert!(
                        matches!(class, Some(Class::Page | Class::Virtual(_) | Class::Upload(_)))
                            || method == "Target.detachFromTarget"
                            || method == "Target.setAutoAttach",
                        "{method} reached Chromium"
                    );
                    if matches!(class, Some(Class::Upload(_))) {
                        assert!(!message.contains("/etc/hosts"), "an upload escaped its directory");
                    }
                }
                Output::Prompt(p) => prompts.push(p.prompt),
                Output::Send { message, .. } => {
                    if let Some(s) = message["result"]["sessionId"].as_str() {
                        sessions.push(s.to_string());
                    }
                }
                _ => {}
            }
        }
    }
});
