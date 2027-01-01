//! The endpoint's behaviour against a scripted host. The host is the test: it
//! answers effects with the receipts C++ would send.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use crate::agent::targets::TabKind;

struct Harness {
    endpoint: Endpoint,
    dir: PathBuf,
    out: Vec<Output>,
}

fn identity(app: &str) -> HostIdentity {
    HostIdentity {
        executable: PathBuf::from(format!("/Applications/{app}.app/Contents/MacOS/{app}")),
        signing_id: Some(format!("com.example.{app}")),
        team_id: Some("TEAM".into()),
        cdhash: None,
    }
}

fn tab(tab_id: &str, target: &str, profile: &str, space: &str, kind: TabKind) -> TabFact {
    TabFact {
        tab_id: tab_id.into(),
        space_id: space.into(),
        profile: profile.into(),
        target_id: target.into(),
        url: format!("https://{tab_id}.test/"),
        title: tab_id.into(),
        kind,
        displayed_size: Some((1000, 700)),
    }
}

impl Harness {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("tangent-endpoint-{}", uuid::Uuid::new_v4()));
        let store = PairingStore::load(PairingStore::path_in(&dir)).unwrap();
        let config = Config {
            product: "Tangent/0.1 Chrome/156".into(),
            revision: "r".into(),
            user_agent: "UA".into(),
            js_version: "13".into(),
            uploads_root: dir.join("uploads"),
        };
        Self {
            endpoint: Endpoint::new(config, store),
            dir,
            out: Vec::new(),
        }
    }

    fn input(&mut self, input: Input) -> Vec<Output> {
        let out = self.endpoint.handle(input);
        self.out.extend(out.clone());
        out
    }

    /// Connect `app` and approve it for `profile`.
    fn paired(&mut self, conn: ConnId, app: &str, profile: &str) {
        let out = self.input(Input::Connected {
            conn,
            identity: Ok(identity(app)),
        });
        if let Some(Output::Prompt(p)) = out.iter().find(|o| matches!(o, Output::Prompt(_))) {
            let prompt = p.prompt;
            self.input(Input::PairingDecision {
                prompt,
                profile: Some(profile.into()),
                sealed: false,
            });
        }
        assert!(matches!(
            self.endpoint.clients[&conn].phase,
            Phase::Active { .. }
        ));
    }

    fn send(&mut self, conn: ConnId, message: Value) -> Vec<Output> {
        self.input(Input::Frame {
            conn,
            bytes: message.to_string().into_bytes(),
        })
    }

    fn sent(out: &[Output], conn: ConnId) -> Vec<Value> {
        out.iter()
            .filter_map(|o| match o {
                Output::Send { conn: c, message } if *c == conn => Some(message.clone()),
                _ => None,
            })
            .collect()
    }

    fn reply(out: &[Output], conn: ConnId, id: u64) -> Value {
        Self::sent(out, conn)
            .into_iter()
            .find(|m| m["id"] == id)
            .unwrap_or_else(|| panic!("no reply to {id} in {out:#?}"))
    }

    fn effects(out: &[Output]) -> Vec<Effect> {
        out.iter()
            .filter_map(|o| match o {
                Output::Host(e) => Some(e.clone()),
                _ => None,
            })
            .collect()
    }

    /// Attach `conn` to `target` and complete the attach; returns the session.
    fn attach(&mut self, conn: ConnId, id: u64, target: &str) -> String {
        let out = self.send(
            conn,
            json!({"id": id, "method": "Target.attachToTarget",
                                          "params": {"targetId": target, "flatten": true}}),
        );
        let attach = match Self::effects(&out).as_slice() {
            [Effect::Attach { attach, target_id }] if target_id == target => *attach,
            other => panic!("expected one Attach, got {other:?} / {out:#?}"),
        };
        let out = self.input(Input::Attached { attach, ok: true });
        Self::reply(&out, conn, id)["result"]["sessionId"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn attach_id(&self, conn: ConnId, session: &str) -> AttachId {
        self.endpoint.clients[&conn].sessions[session].attach
    }

    /// The endpoint's own observer attach on `tab`, if it has one.
    fn observer(&self, tab: &str) -> Option<AttachId> {
        self.endpoint
            .observer_attaches
            .iter()
            .find(|(_, t)| t.as_str() == tab)
            .map(|(a, _)| *a)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn error_message(v: &Value) -> &str {
    v["error"]["message"].as_str().unwrap_or_default()
}

#[test]
fn an_unpaired_client_is_held_until_the_user_answers() {
    let mut h = Harness::new();
    let out = h.input(Input::Connected {
        conn: 1,
        identity: Ok(identity("Claude")),
    });
    let Some(Output::Prompt(prompt)) = out.first() else {
        panic!("{out:?}")
    };
    assert_eq!(prompt.app, "Claude");
    // Commands sent before approval are held, not answered or forwarded.
    let out = h.send(1, json!({"id": 1, "method": "Browser.getVersion"}));
    assert!(out.is_empty(), "{out:?}");
    let prompt = prompt.prompt;
    let out = h.input(Input::PairingDecision {
        prompt,
        profile: Some("work".into()),
        sealed: false,
    });
    assert_eq!(
        Harness::reply(&out, 1, 1)["result"]["product"],
        "Tangent/0.1 Chrome/156"
    );
    assert!(out.contains(&Output::PromptDone(prompt)));
}

#[test]
fn a_declined_client_is_closed() {
    let mut h = Harness::new();
    let out = h.input(Input::Connected {
        conn: 1,
        identity: Ok(identity("Evil")),
    });
    let Some(Output::Prompt(p)) = out.first() else {
        panic!()
    };
    let prompt = p.prompt;
    let out = h.input(Input::PairingDecision {
        prompt,
        profile: None,
        sealed: false,
    });
    assert!(out.contains(&Output::Close { conn: 1 }));
    assert!(h.endpoint.grants().is_empty());
}

#[test]
fn an_unidentified_peer_is_refused_without_a_prompt() {
    let mut h = Harness::new();
    let out = h.input(Input::Connected {
        conn: 1,
        identity: Err(PeerError::NoHost),
    });
    assert!(out.contains(&Output::Close { conn: 1 }));
    assert!(!out.iter().any(|o| matches!(o, Output::Prompt(_))));
    let mut unsigned = identity("X");
    unsigned.team_id = None;
    let out = h.input(Input::Connected {
        conn: 2,
        identity: Ok(unsigned),
    });
    assert!(out.contains(&Output::Close { conn: 2 }));
}

#[test]
fn two_host_apps_get_separate_prompts_and_one_app_gets_one() {
    let mut h = Harness::new();
    let prompts = |out: &[Output]| {
        out.iter()
            .filter(|o| matches!(o, Output::Prompt(_)))
            .count()
    };
    assert_eq!(
        prompts(&h.input(Input::Connected {
            conn: 1,
            identity: Ok(identity("Claude"))
        })),
        1
    );
    assert_eq!(
        prompts(&h.input(Input::Connected {
            conn: 2,
            identity: Ok(identity("Claude"))
        })),
        0
    );
    assert_eq!(
        prompts(&h.input(Input::Connected {
            conn: 3,
            identity: Ok(identity("Cursor"))
        })),
        1
    );
}

#[test]
fn a_revoked_token_disconnects_its_client_only() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.paired(2, "Cursor", "work");
    let token = h
        .endpoint
        .grants()
        .iter()
        .find(|g| g.display_name == "Claude")
        .unwrap()
        .token
        .clone();
    let out = h.input(Input::Revoke { token });
    assert!(out.contains(&Output::Close { conn: 1 }));
    assert!(!out.contains(&Output::Close { conn: 2 }));
    assert_eq!(h.endpoint.grants().len(), 1);
}

#[test]
fn pairings_survive_a_restart() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    let path = PairingStore::path_in(&h.dir);
    let config = Config {
        product: String::new(),
        revision: String::new(),
        user_agent: String::new(),
        js_version: String::new(),
        uploads_root: h.dir.join("uploads"),
    };
    let mut restarted = Endpoint::new(config, PairingStore::load(path).unwrap());
    let out = restarted.handle(Input::Connected {
        conn: 9,
        identity: Ok(identity("Claude")),
    });
    assert!(
        !out.iter().any(|o| matches!(o, Output::Prompt(_))),
        "{out:?}"
    );
    assert!(matches!(restarted.clients[&9].phase, Phase::Active { .. }));
}

#[test]
fn activation_is_refused_with_a_reason() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let out = h.send(
        1,
        json!({"id": 1, "method": "Target.activateTarget", "params": {"targetId": "T-a"}}),
    );
    assert!(error_message(&Harness::reply(&out, 1, 1)).contains("never move the user's view"));
    let session = h.attach(1, 2, "T-a");
    let out = h.send(
        1,
        json!({"id": 3, "method": "Page.bringToFront", "sessionId": session}),
    );
    assert!(error_message(&Harness::reply(&out, 1, 3)).contains("never move the user's view"));
    assert!(
        Harness::effects(&out).is_empty(),
        "nothing reaches Chromium"
    );
}

#[test]
fn targets_list_only_the_granted_profiles_ordinary_tabs() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![
        tab("a", "T-a", "work", "s", TabKind::Ordinary),
        tab("b", "T-b", "home", "s2", TabKind::Ordinary),
        tab("p", "T-p", "work", "s", TabKind::Peek),
        tab("o", "T-o", "work", "s", TabKind::Surface),
    ]));
    let out = h.send(1, json!({"id": 1, "method": "Target.getTargets"}));
    let infos = Harness::reply(&out, 1, 1)["result"]["targetInfos"].clone();
    let ids: Vec<&str> = infos
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["targetId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["T-a"]);
    assert_eq!(infos[0]["tangent"]["tab_id"], "a");
    for hidden in ["T-b", "T-p", "T-o"] {
        let out = h.send(
            1,
            json!({"id": 2, "method": "Target.attachToTarget",
                                    "params": {"targetId": hidden, "flatten": true}}),
        );
        assert!(error_message(&Harness::reply(&out, 1, 2)).contains("no such target"));
    }
}

#[test]
fn create_opens_in_the_clients_space_and_remembers_it() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    let out = h.send(
        1,
        json!({"id": 1, "method": "Target.createTarget", "params": {"url": "https://x.test"}}),
    );
    let request = match Harness::effects(&out).as_slice() {
        [
            Effect::OpenTab {
                request,
                profile,
                space_id: None,
                space_name,
                url,
            },
        ] => {
            assert_eq!(
                (profile.as_str(), space_name.as_str(), url.as_str()),
                ("work", "Claude", "https://x.test")
            );
            *request
        }
        other => panic!("{other:?}"),
    };
    let opened = OpenedTab {
        tab_id: "n".into(),
        target_id: "T-n".into(),
        space_id: "agent-space".into(),
    };
    let out = h.input(Input::Opened {
        request,
        result: Ok(opened),
    });
    assert_eq!(Harness::reply(&out, 1, 1)["result"]["targetId"], "T-n");
    // The next tab opens in the same space.
    let out = h.send(
        1,
        json!({"id": 2, "method": "Target.createTarget", "params": {"url": "about:blank"}}),
    );
    assert!(matches!(
        Harness::effects(&out).as_slice(),
        [Effect::OpenTab { space_id: Some(s), .. }] if s == "agent-space"
    ));
    for bad in [json!({"hidden": true}), json!({"newWindow": true})] {
        let out = h.send(
            1,
            json!({"id": 3, "method": "Target.createTarget", "params": bad}),
        );
        assert!(Harness::effects(&out).is_empty());
        assert!(error_message(&Harness::reply(&out, 1, 3)).contains("hidden and new-window"));
    }
}

#[test]
fn auto_attach_announces_a_created_tab_before_answering_create() {
    let mut h = Harness::new();
    h.paired(1, "Playwright", "work");
    let out = h.send(
        1,
        json!({"id": 1, "method": "Target.setAutoAttach",
        "params": {"autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true}}),
    );
    Harness::reply(&out, 1, 1);
    let out = h.send(
        1,
        json!({"id": 2, "method": "Target.createTarget", "params": {"url": "about:blank"}}),
    );
    let effects = Harness::effects(&out);
    let [Effect::OpenTab { request, .. }] = effects.as_slice() else {
        panic!()
    };
    let request = *request;
    let out = h.input(Input::Opened {
        request,
        result: Ok(OpenedTab {
            tab_id: "n".into(),
            target_id: "T-n".into(),
            space_id: "s".into(),
        }),
    });
    assert!(
        Harness::sent(&out, 1).is_empty(),
        "no reply before the attach completes"
    );
    let effects = Harness::effects(&out);
    let [Effect::Attach { attach, .. }] = effects.as_slice() else {
        panic!("{out:?}")
    };
    let attach = *attach;
    let out = h.input(Input::Attached { attach, ok: true });
    let sent = Harness::sent(&out, 1);
    assert_eq!(sent[0]["method"], "Target.attachedToTarget");
    assert_eq!(sent[1]["id"], 2);
    assert_eq!(sent[1]["result"]["targetId"], "T-n");
}

#[test]
fn close_and_page_close_take_the_user_close_path() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let out = h.send(
        1,
        json!({"id": 1, "method": "Target.closeTarget", "params": {"targetId": "T-a"}}),
    );
    let effects = Harness::effects(&out);
    let [
        Effect::CloseTab {
            request,
            profile,
            tab_id,
        },
    ] = effects.as_slice()
    else {
        panic!()
    };
    assert_eq!(profile, "work");
    assert_eq!(tab_id, "a");
    let request = *request;
    let out = h.input(Input::Closed { request, ok: true });
    assert_eq!(Harness::reply(&out, 1, 1)["result"]["success"], true);

    let session = h.attach(1, 2, "T-a");
    let out = h.send(
        1,
        json!({"id": 3, "method": "Page.close", "sessionId": session}),
    );
    assert!(
        matches!(Harness::effects(&out).as_slice(), [Effect::CloseTab { tab_id, .. }] if tab_id == "a")
    );
}

#[test]
fn a_rebind_into_an_ungranted_profile_detaches_and_does_not_reattach() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let attach = h.attach_id(1, &session);
    let observer = h.observer("a").expect("a driven tab is observed");
    let out = h.input(Input::Tabs(vec![tab(
        "a",
        "T-a2",
        "home",
        "s",
        TabKind::Ordinary,
    )]));
    assert_eq!(
        Harness::effects(&out),
        vec![
            Effect::Detach { attach },
            Effect::Detach { attach: observer }
        ]
    );
    assert_eq!(h.observer("a"), None);
    let sent = Harness::sent(&out, 1);
    assert_eq!(sent[0]["method"], "Target.detachedFromTarget");
    assert_eq!(sent[0]["params"]["sessionId"], session.as_str());
    assert!(h.endpoint.clients[&1].sessions.is_empty());
}

#[test]
fn a_rebind_within_the_granted_profile_reattaches_the_new_contents() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let old = h.attach_id(1, &session);
    let out = h.input(Input::Tabs(vec![tab(
        "a",
        "T-a2",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let effects = Harness::effects(&out);
    assert_eq!(effects[0], Effect::Detach { attach: old });
    assert!(matches!(&effects[1], Effect::Attach { target_id, .. } if target_id == "T-a2"));
}

#[test]
fn attaching_past_the_hold_cap_is_refused() {
    // The cap is 8. The number is written here, not read from CAP, so raising
    // the constant fails this test.
    const CAP: usize = 8;
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    let tabs: Vec<TabFact> = (0..=CAP)
        .map(|i| {
            tab(
                &format!("t{i}"),
                &format!("T{i}"),
                "work",
                "s",
                TabKind::Ordinary,
            )
        })
        .collect();
    h.input(Input::Tabs(tabs));
    for i in 0..CAP {
        h.attach(1, i as u64 + 1, &format!("T{i}"));
    }
    let out = h.send(
        1,
        json!({"id": 99, "method": "Target.attachToTarget",
                               "params": {"targetId": format!("T{CAP}"), "flatten": true}}),
    );
    assert!(Harness::effects(&out).is_empty());
    assert!(error_message(&Harness::reply(&out, 1, 99)).contains("maximum number"));
    // A second session on an already-held tab costs nothing.
    h.attach(1, 100, "T0");
}

#[test]
fn file_uploads_must_come_from_the_clients_upload_directory() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let token = h.endpoint.grants()[0].token.clone();
    let uploads = h.dir.join("uploads").join(&token);
    std::fs::create_dir_all(&uploads).unwrap();
    let inside = uploads.join("invoice.pdf");
    std::fs::write(&inside, b"%PDF").unwrap();
    let outside = h.dir.join("secret.txt");
    std::fs::write(&outside, b"x").unwrap();
    let escape = uploads.join("..").join("..").join("secret.txt");

    let set = |id: u64, path: &PathBuf| {
        json!({"id": id, "method": "DOM.setFileInputFiles",
        "sessionId": session, "params": {"files": [path], "backendNodeId": 1}})
    };
    let out = h.send(1, set(2, &inside));
    assert!(matches!(
        Harness::effects(&out).as_slice(),
        [Effect::Dispatch { .. }]
    ));
    for (id, bad) in [
        (3, &outside),
        (4, &escape),
        (5, &PathBuf::from("/etc/hosts")),
    ] {
        let out = h.send(1, set(id, bad));
        assert!(Harness::effects(&out).is_empty(), "{bad:?} was forwarded");
        assert!(error_message(&Harness::reply(&out, 1, id)).contains("upload directory"));
    }
    let drag = json!({"id": 6, "method": "Input.dispatchDragEvent", "sessionId": session,
        "params": {"type": "drop", "x": 1, "y": 1, "data": {"items": [], "dragOperationsMask": 1,
                   "files": [outside]}}});
    assert!(Harness::effects(&h.send(1, drag)).is_empty());
}

#[test]
fn forwarded_traffic_is_routed_and_scrubbed() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let attach = h.attach_id(1, &session);
    let out = h.send(
        1,
        json!({"id": 2, "method": "Network.loadNetworkResource", "sessionId": session,
                               "params": {"url": "https://x.test/", "options": {}}}),
    );
    let effects = Harness::effects(&out);
    let [Effect::Dispatch { message, .. }] = effects.as_slice() else {
        panic!()
    };
    let forwarded: Value = serde_json::from_str(message).unwrap();
    assert_eq!(forwarded["method"], "Network.loadNetworkResource");
    assert!(
        forwarded.get("sessionId").is_none(),
        "the root session is the attach itself"
    );
    let out = h.input(Input::HostMessage {
        attach,
        json: json!({"id": 2, "result": {"resource": {"success": true,
            "headers": {"set-cookie": "sid=CANARY-through-endpoint"}}}})
        .to_string(),
    });
    let reply = Harness::reply(&out, 1, 2);
    assert_eq!(reply["sessionId"], session.as_str());
    assert!(!reply.to_string().contains("CANARY-through-endpoint"));

    let out = h.input(Input::HostMessage {
        attach,
        json: json!({"method": "Network.requestWillBeSentExtraInfo", "params": {"requestId": "1",
            "headers": {"Cookie": "a=CANARY-event-cookie"}, "associatedCookies": []}})
        .to_string(),
    });
    let sent = Harness::sent(&out, 1);
    assert_eq!(sent[0]["sessionId"], session.as_str());
    assert!(!sent[0].to_string().contains("CANARY-event-cookie"));

    // A cookie method never reaches Chromium.
    let out = h.send(
        1,
        json!({"id": 3, "method": "Network.getAllCookies", "sessionId": session}),
    );
    assert!(Harness::effects(&out).is_empty());
}

#[test]
fn child_sessions_route_to_their_tab() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let attach = h.attach_id(1, &session);
    let out = h.input(Input::HostMessage {
        attach,
        json: json!({"method": "Target.attachedToTarget", "params": {"sessionId": "CHILD",
            "targetInfo": {"targetId": "F", "type": "iframe"}, "waitingForDebugger": false}})
        .to_string(),
    });
    assert_eq!(Harness::sent(&out, 1)[0]["sessionId"], session.as_str());
    let out = h.send(
        1,
        json!({"id": 5, "method": "Runtime.evaluate", "sessionId": "CHILD",
                               "params": {"expression": "1"}}),
    );
    let effects = Harness::effects(&out);
    let [Effect::Dispatch { attach: a, message }] = effects.as_slice() else {
        panic!()
    };
    assert_eq!(*a, attach);
    assert_eq!(
        serde_json::from_str::<Value>(message).unwrap()["sessionId"],
        "CHILD"
    );
    let out = h.input(Input::HostMessage {
        attach,
        json: json!({"id": 5, "sessionId": "CHILD", "result": {"result": {"type": "number", "value": 1}}}).to_string(),
    });
    assert_eq!(Harness::reply(&out, 1, 5)["sessionId"], "CHILD");
    // Another client cannot use it.
    h.paired(2, "Cursor", "work");
    let out = h.send(
        2,
        json!({"id": 1, "method": "Runtime.evaluate", "sessionId": "CHILD"}),
    );
    assert!(error_message(&Harness::reply(&out, 2, 1)).contains("no such session"));
}

#[test]
fn focus_and_size_floors_belong_to_the_endpoint() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let out = h.send(
        1,
        json!({"id": 2, "method": "Emulation.setFocusEmulationEnabled",
                               "sessionId": session, "params": {"enabled": false}}),
    );
    assert!(
        Harness::effects(&out).is_empty(),
        "a client cannot turn focus off for everyone"
    );
    assert!(Harness::reply(&out, 1, 2).get("result").is_some());
    let out = h.send(
        1,
        json!({"id": 3, "method": "Emulation.clearDeviceMetricsOverride", "sessionId": session}),
    );
    let effects = Harness::effects(&out);
    let [Effect::Dispatch { message, .. }] = effects.as_slice() else {
        panic!()
    };
    let m: Value = serde_json::from_str(message).unwrap();
    assert_eq!(m["method"], "Emulation.setDeviceMetricsOverride");
    assert_eq!(
        (m["params"]["width"].clone(), m["params"]["height"].clone()),
        (json!(1000), json!(700))
    );
}

#[test]
fn page_commands_on_the_browser_session_and_unknown_sessions_are_refused() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    let out = h.send(
        1,
        json!({"id": 1, "method": "Runtime.evaluate", "params": {"expression": "1"}}),
    );
    assert!(error_message(&Harness::reply(&out, 1, 1)).contains("attach to a page target first"));
    let out = h.send(
        1,
        json!({"id": 2, "method": "Runtime.evaluate", "sessionId": "made-up"}),
    );
    assert!(error_message(&Harness::reply(&out, 1, 2)).contains("no such session"));
    let out = h.input(Input::Frame {
        conn: 1,
        bytes: b"{\"id\":3".to_vec(),
    });
    assert_eq!(
        Harness::sent(&out, 1)[0]["error"]["code"],
        wire::PARSE_ERROR
    );
}

#[test]
fn disconnect_detaches_every_session() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![
        tab("a", "T-a", "work", "s", TabKind::Ordinary),
        tab("b", "T-b", "work", "s", TabKind::Ordinary),
    ]));
    let a = h.attach(1, 1, "T-a");
    let b = h.attach(1, 2, "T-b");
    let (aa, ab) = (h.attach_id(1, &a), h.attach_id(1, &b));
    let (oa, ob) = (h.observer("a").unwrap(), h.observer("b").unwrap());
    let out = h.input(Input::Disconnected { conn: 1 });
    let mut detached: Vec<_> = Harness::effects(&out);
    detached.sort_by_key(|e| format!("{e:?}"));
    let mut expected = vec![
        Effect::Detach { attach: aa },
        Effect::Detach { attach: ab },
        Effect::Detach { attach: oa },
        Effect::Detach { attach: ob },
    ];
    expected.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(detached, expected);
    assert!(h.endpoint.attach_ids().is_empty());
}

// ---- indicators ---------------------------------------------------------

use crate::agent::indicators::{Point, Rect as IRect};

/// Pair a client, attach it to tab "a", and complete the observer's attach
/// and its first layout read at `zoom`. Returns (session, observer).
fn driven(h: &mut Harness, zoom: f64) -> (String, AttachId) {
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let observer = h
        .observer("a")
        .expect("the first live session starts the observer");
    let out = h.input(Input::Attached {
        attach: observer,
        ok: true,
    });
    let id = observer_query(&out, observer, "Page.getLayoutMetrics");
    h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": id, "result": {"cssVisualViewport": {"zoom": zoom}}}).to_string(),
    });
    (session, observer)
}

/// The id of the observer's `method` query in `out`.
fn observer_query(out: &[Output], observer: AttachId, method: &str) -> u64 {
    Harness::effects(out)
        .into_iter()
        .find_map(|e| match e {
            Effect::Dispatch { attach, message } if attach == observer => {
                let m: Value = serde_json::from_str(&message).unwrap();
                (m["method"] == method).then(|| m["id"].as_u64().unwrap())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {method} on the observer in {out:#?}"))
}

fn mouse(session: &str, id: u64, kind: &str, x: f64, y: f64) -> Value {
    json!({"id": id, "method": "Input.dispatchMouseEvent", "sessionId": session,
           "params": {"type": kind, "x": x, "y": y, "button": "left", "clickCount": 1}})
}

#[test]
fn one_observer_per_driven_tab_lives_exactly_as_long_as_its_sessions() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.paired(2, "Cursor", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let first = h.attach(1, 1, "T-a");
    let observer = h.observer("a").unwrap();
    let out = h.send(
        2,
        json!({"id": 1, "method": "Target.attachToTarget",
                               "params": {"targetId": "T-a", "flatten": true}}),
    );
    let attach = match Harness::effects(&out).as_slice() {
        [Effect::Attach { attach, .. }] => *attach,
        other => panic!("a second session starts no second observer: {other:?}"),
    };
    h.input(Input::Attached { attach, ok: true });
    assert!(
        h.endpoint.shown.contains_key("a"),
        "the tab is marked while driven"
    );

    let out = h.send(
        1,
        json!({"id": 2, "method": "Target.detachFromTarget", "params": {"sessionId": first}}),
    );
    assert!(!Harness::effects(&out).contains(&Effect::Detach { attach: observer }));
    let out = h.input(Input::Disconnected { conn: 2 });
    assert!(Harness::effects(&out).contains(&Effect::Detach { attach: observer }));
    assert_eq!(h.observer("a"), None);
    assert!(
        out.iter()
            .any(|o| matches!(o, Output::Indicators(i) if i.is_empty())),
        "the mark clears with the last session"
    );
}

#[test]
fn the_cursor_follows_the_clients_root_session_mouse_input_at_page_zoom() {
    let mut h = Harness::new();
    let (session, _) = driven(&mut h, 2.0);
    h.send(1, mouse(&session, 2, "mouseMoved", 30.0, 40.0));
    assert_eq!(
        h.endpoint.shown["a"].cursor,
        Some(Point { x: 60.0, y: 80.0 })
    );

    // Keys and child-frame coordinates say nothing about the main-frame
    // cursor.
    h.send(
        1,
        json!({"id": 3, "method": "Input.dispatchKeyEvent", "sessionId": session,
                     "params": {"type": "keyDown", "key": "x"}}),
    );
    let host = h.endpoint.clients[&1].sessions[&session].attach;
    h.input(Input::HostMessage {
        attach: host,
        json: json!({"method": "Target.attachedToTarget", "params": {"sessionId": "CHILD",
            "targetInfo": {"targetId": "F", "type": "iframe"}, "waitingForDebugger": false}})
        .to_string(),
    });
    h.send(1, mouse("CHILD", 4, "mouseMoved", 5.0, 5.0));
    assert_eq!(
        h.endpoint.shown["a"].cursor,
        Some(Point { x: 60.0, y: 80.0 })
    );
}

#[test]
fn a_device_metrics_override_scale_moves_the_cursor_mapping() {
    let mut h = Harness::new();
    let (session, _) = driven(&mut h, 1.0);
    h.send(1, json!({"id": 2, "method": "Emulation.setDeviceMetricsOverride", "sessionId": session,
                     "params": {"width": 800, "height": 600, "deviceScaleFactor": 1, "mobile": false, "scale": 0.5}}));
    h.send(1, mouse(&session, 3, "mouseMoved", 100.0, 100.0));
    assert_eq!(
        h.endpoint.shown["a"].cursor,
        Some(Point { x: 50.0, y: 50.0 })
    );
    // Clearing the override re-applies the floor, which carries no scale.
    h.send(
        1,
        json!({"id": 4, "method": "Emulation.clearDeviceMetricsOverride", "sessionId": session}),
    );
    h.send(1, mouse(&session, 5, "mouseMoved", 100.0, 100.0));
    assert_eq!(
        h.endpoint.shown["a"].cursor,
        Some(Point { x: 100.0, y: 100.0 })
    );
}

#[test]
fn a_press_reads_the_targeted_elements_box_through_the_observer() {
    let mut h = Harness::new();
    let (session, observer) = driven(&mut h, 1.0);
    let out = h.send(1, mouse(&session, 2, "mousePressed", 15.0, 25.0));
    let at = observer_query(&out, observer, "DOM.getNodeForLocation");
    let out = h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": at, "result": {"backendNodeId": 77, "frameId": "F"}}).to_string(),
    });
    let boxed = observer_query(&out, observer, "DOM.getBoxModel");
    let out = h.input(Input::HostMessage {
        attach: observer,
        json:
            json!({"id": boxed, "result": {"model": {"border": [10, 20, 110, 20, 110, 70, 10, 70],
            "content": [], "padding": [], "margin": [], "width": 100, "height": 50}}})
            .to_string(),
    });
    assert_eq!(
        h.endpoint.shown["a"].element,
        Some(IRect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 50.0
        })
    );
    assert!(
        Harness::sent(&out, 1).is_empty(),
        "observer traffic never reaches a client"
    );
}

#[test]
fn a_late_answer_about_an_older_press_is_dropped() {
    let mut h = Harness::new();
    let (session, observer) = driven(&mut h, 1.0);
    let out = h.send(1, mouse(&session, 2, "mousePressed", 1.0, 1.0));
    let old = observer_query(&out, observer, "DOM.getNodeForLocation");
    let out = h.send(1, mouse(&session, 3, "mousePressed", 50.0, 50.0));
    let new = observer_query(&out, observer, "DOM.getNodeForLocation");
    let out = h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": old, "result": {"backendNodeId": 1}}).to_string(),
    });
    assert!(
        Harness::effects(&out).is_empty(),
        "no box is read for a superseded press"
    );
    let out = h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": new, "error": {"code": -32000, "message": "No node found"}}).to_string(),
    });
    assert!(Harness::effects(&out).is_empty());
    assert_eq!(h.endpoint.shown["a"].element, None);
}

#[test]
fn a_late_box_about_an_older_press_is_dropped() {
    let mut h = Harness::new();
    let (session, observer) = driven(&mut h, 1.0);
    let out = h.send(1, mouse(&session, 2, "mousePressed", 1.0, 1.0));
    let at = observer_query(&out, observer, "DOM.getNodeForLocation");
    let out = h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": at, "result": {"backendNodeId": 1}}).to_string(),
    });
    let old_box = observer_query(&out, observer, "DOM.getBoxModel");
    // A second press supersedes the first while its box is still asked for.
    h.send(1, mouse(&session, 3, "mousePressed", 50.0, 50.0));
    h.input(Input::HostMessage {
        attach: observer,
        json: json!({"id": old_box, "result": {"model": {"border": [0, 0, 5, 0, 5, 5, 0, 5],
            "content": [], "padding": [], "margin": [], "width": 5, "height": 5}}})
        .to_string(),
    });
    assert_eq!(
        h.endpoint.shown["a"].element, None,
        "the first press's box is not shown"
    );
}

#[test]
fn a_backend_node_command_targets_that_node() {
    let mut h = Harness::new();
    let (session, observer) = driven(&mut h, 1.0);
    let out = h.send(
        1,
        json!({"id": 2, "method": "DOM.focus", "sessionId": session,
                               "params": {"backendNodeId": 9}}),
    );
    let boxed = observer_query(&out, observer, "DOM.getBoxModel");
    let effects = Harness::effects(&out);
    let asked = effects.iter().find_map(|e| match e {
        Effect::Dispatch { attach, message } if *attach == observer => {
            let m: Value = serde_json::from_str(message).unwrap();
            (m["id"] == boxed).then(|| m["params"].clone())
        }
        _ => None,
    });
    assert_eq!(asked, Some(json!({"backendNodeId": 9})));
}

#[test]
fn selection_bounds_land_on_the_tab_of_their_contents() {
    let mut h = Harness::new();
    driven(&mut h, 2.0);
    let rect = IRect {
        x: 4.0,
        y: 5.0,
        width: 1.0,
        height: 18.0,
    };
    h.input(Input::Selection {
        target_id: "T-a".into(),
        rect: Some(rect),
    });
    // Already view DIPs: no zoom applied.
    assert_eq!(h.endpoint.shown["a"].selection, Some(rect));
    h.input(Input::Selection {
        target_id: "T-unknown".into(),
        rect: None,
    });
    assert_eq!(h.endpoint.shown["a"].selection, Some(rect));
    h.input(Input::Selection {
        target_id: "T-a".into(),
        rect: None,
    });
    assert_eq!(h.endpoint.shown["a"].selection, None);
}

#[test]
fn a_refused_observer_is_not_retried_until_the_contents_changes() {
    let mut h = Harness::new();
    h.paired(1, "Claude", "work");
    h.input(Input::Tabs(vec![tab(
        "a",
        "T-a",
        "work",
        "s",
        TabKind::Ordinary,
    )]));
    let session = h.attach(1, 1, "T-a");
    let observer = h.observer("a").unwrap();
    let out = h.input(Input::Attached {
        attach: observer,
        ok: false,
    });
    assert!(Harness::effects(&out).is_empty());
    let out = h.send(1, mouse(&session, 2, "mousePressed", 1.0, 1.0));
    let effects = Harness::effects(&out);
    assert_eq!(
        effects.len(),
        1,
        "only the client's own input is forwarded: {effects:?}"
    );
    // The cursor still follows: it needs no observer.
    assert_eq!(h.endpoint.shown["a"].cursor, Some(Point { x: 1.0, y: 1.0 }));
}
