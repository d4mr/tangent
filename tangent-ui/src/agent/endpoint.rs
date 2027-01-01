//! The agent endpoint's state machine.
//!
//! [`Endpoint`] is pure: inputs in (socket frames, host facts and receipts,
//! the user's pairing decisions), outputs out (bytes for a client, effects
//! for C++, prompts for the chrome). `server.rs` runs it on its own thread
//! behind an unwind boundary; the tests drive it directly.
//!
//! The endpoint owns pairings (through [`PairingStore`]),
//! live client sessions, and which tabs each session attached. It owns no
//! tab fact: tab membership, selection and URLs are the workspace
//! authority's, reported as [`TabFact`]s and changed only through the
//! window-free gateways ([`Effect::OpenTab`], [`Effect::CloseTab`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::classify::{self, Disposition, Refusal, Scope, TargetOp, UploadOp, VirtualOp};
use super::indicators::{Rect, TabIndicators};
use super::pairing::{Grant, GrantRefusal, HostIdentity, PairingStore};
use super::peer::PeerError;
use super::scrub::Scrubber;
use super::targets::{self, HOLD_CAP, Rebind, TabFact};
use super::wire::{self, Command, SERVER_ERROR};

pub type ConnId = u64;
pub type AttachId = u64;
pub type RequestId = u64;
pub type PromptId = u64;

/// Commands a client may send before the user answers its pairing prompt.
/// They are replayed after approval; past this the connection is closed.
pub const MAX_BUFFERED_FRAMES: usize = 256;

#[derive(Clone)]
pub struct Config {
    pub product: String,
    pub revision: String,
    pub user_agent: String,
    pub js_version: String,
    /// `<user-data>/Tangent/agent/uploads`; each grant gets a directory
    /// named by its token.
    pub uploads_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedTab {
    pub tab_id: String,
    pub target_id: String,
    pub space_id: String,
}

#[derive(Debug)]
pub enum Input {
    Connected {
        conn: ConnId,
        identity: Result<HostIdentity, PeerError>,
    },
    Frame {
        conn: ConnId,
        bytes: Vec<u8>,
    },
    Disconnected {
        conn: ConnId,
    },
    Tabs(Vec<TabFact>),
    Attached {
        attach: AttachId,
        ok: bool,
    },
    HostMessage {
        attach: AttachId,
        json: String,
    },
    HostDetached {
        attach: AttachId,
    },
    Opened {
        request: RequestId,
        result: Result<OpenedTab, String>,
    },
    Closed {
        request: RequestId,
        ok: bool,
    },
    /// The user's answer to a pairing prompt: a profile to grant, or `None`.
    PairingDecision {
        prompt: PromptId,
        profile: Option<String>,
        sealed: bool,
    },
    Revoke {
        token: String,
    },
    /// The selection bounds of a tab's widget, in view DIPs (C++'s fact).
    Selection {
        target_id: String,
        rect: Option<Rect>,
    },
}

/// Calls into Chromium, executed by C++ on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Attach a `DevToolsAgentHostClient` to the target. The first attach to
    /// a tab also takes its capturer hold, focus emulation and size floor.
    Attach {
        attach: AttachId,
        target_id: String,
    },
    Dispatch {
        attach: AttachId,
        message: String,
    },
    Detach {
        attach: AttachId,
    },
    /// Window-free `OpenTabInSpace`. `space_id: None` creates the client's
    /// space, named `space_name`.
    OpenTab {
        request: RequestId,
        profile: String,
        space_id: Option<String>,
        space_name: String,
        url: String,
    },
    /// Close through the user-close path (`HandleTabClosed(TabTarget)`).
    CloseTab {
        request: RequestId,
        profile: String,
        tab_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPrompt {
    pub prompt: PromptId,
    pub app: String,
    pub executable: PathBuf,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Output {
    Send {
        conn: ConnId,
        message: Value,
    },
    Close {
        conn: ConnId,
    },
    Host(Effect),
    Prompt(PairingPrompt),
    PromptDone(PromptId),
    /// A store write failed or the store changed; settings re-reads it.
    Grants,
    /// Every agent-driven tab and what its indicators show, keyed by tab
    /// id. Sent whole whenever any of it changes.
    Indicators(BTreeMap<String, TabIndicators>),
    Log(String),
}

/// What to answer when an attach completes.
#[derive(Debug, Clone)]
enum OnAttached {
    /// `Target.attachToTarget`: reply `{sessionId}`.
    Reply { id: u64, session: Option<String> },
    /// `Target.createTarget` under auto-attach: reply `{targetId}` after the
    /// `attachedToTarget` event, which Playwright needs first.
    Created {
        id: u64,
        session: Option<String>,
        target_id: String,
    },
    /// Auto-attach or a rebind: only the event.
    Silent,
}

#[derive(Debug)]
struct Session {
    attach: AttachId,
    tab_id: String,
    target_id: String,
    live: bool,
    on_attached: Option<OnAttached>,
    /// Child sessions (iframes, workers) Chromium created on this attach.
    children: BTreeSet<String>,
    /// In-flight forwarded commands: (child session, id) → method.
    inflight: HashMap<(Option<String>, u64), String>,
}

#[derive(Debug)]
enum Phase {
    Pending {
        identity: HostIdentity,
        prompt: PromptId,
        buffer: Vec<Vec<u8>>,
    },
    Active {
        token: String,
    },
}

#[derive(Debug)]
struct Client {
    phase: Phase,
    discover: bool,
    auto_attach: bool,
    /// `setAutoAttach` replies wait for the attaches it started.
    auto_attach_reply: Option<(u64, BTreeSet<AttachId>)>,
    sessions: BTreeMap<String, Session>,
}

enum Pending {
    Open {
        conn: ConnId,
        id: u64,
        session: Option<String>,
    },
    Close {
        conn: ConnId,
        id: u64,
        session: Option<String>,
        page_close: bool,
    },
}

pub struct Endpoint {
    config: Config,
    store: PairingStore,
    scrubber: Scrubber,
    tabs: Vec<TabFact>,
    clients: BTreeMap<ConnId, Client>,
    attaches: HashMap<AttachId, (ConnId, String)>,
    children: HashMap<String, (ConnId, String)>,
    pending: HashMap<RequestId, Pending>,
    prompts: BTreeMap<PromptId, String>,
    observers: BTreeMap<String, observe::Observer>,
    observer_attaches: HashMap<AttachId, String>,
    facts: BTreeMap<String, observe::TabFacts>,
    shown: BTreeMap<String, TabIndicators>,
    next_id: u64,
    out: Vec<Output>,
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Endpoint {
    pub fn new(config: Config, store: PairingStore) -> Self {
        Self {
            config,
            store,
            scrubber: Scrubber::new(),
            tabs: Vec::new(),
            clients: BTreeMap::new(),
            attaches: HashMap::new(),
            children: HashMap::new(),
            pending: HashMap::new(),
            prompts: BTreeMap::new(),
            observers: BTreeMap::new(),
            observer_attaches: HashMap::new(),
            facts: BTreeMap::new(),
            shown: BTreeMap::new(),
            next_id: 1,
            out: Vec::new(),
        }
    }

    pub fn grants(&self) -> &[Grant] {
        self.store.grants()
    }

    /// Every attach the endpoint believes is live, for a reset after a
    /// panic: C++ detaches them all.
    pub fn attach_ids(&self) -> Vec<AttachId> {
        self.attaches
            .keys()
            .chain(self.observer_attaches.keys())
            .copied()
            .collect()
    }

    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        match input {
            Input::Connected { conn, identity } => self.connected(conn, identity),
            Input::Frame { conn, bytes } => self.frame(conn, bytes),
            Input::Disconnected { conn } => self.disconnected(conn),
            Input::Tabs(tabs) => self.tabs_changed(tabs),
            Input::Attached { attach, ok } if self.is_observer(attach) => {
                self.observer_attached(attach, ok)
            }
            Input::Attached { attach, ok } => self.attached(attach, ok),
            Input::HostMessage { attach, json } if self.is_observer(attach) => {
                self.observer_message(attach, &json)
            }
            Input::HostMessage { attach, json } => self.host_message(attach, &json),
            Input::HostDetached { attach } if self.is_observer(attach) => {
                self.observer_detached(attach)
            }
            Input::HostDetached { attach } => self.host_detached(attach),
            Input::Opened { request, result } => self.opened(request, result),
            Input::Closed { request, ok } => self.closed(request, ok),
            Input::PairingDecision {
                prompt,
                profile,
                sealed,
            } => self.decided(prompt, profile, sealed),
            Input::Revoke { token } => self.revoke(&token),
            Input::Selection { target_id, rect } => self.selection_changed(&target_id, rect),
        }
        self.sync_observers();
        std::mem::take(&mut self.out)
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send(&mut self, conn: ConnId, message: Value) {
        self.out.push(Output::Send { conn, message });
    }

    fn reply(&mut self, conn: ConnId, id: u64, session: Option<&str>, result: Value) {
        self.send(conn, wire::result(id, session, result));
    }

    fn refuse(&mut self, conn: ConnId, id: u64, session: Option<&str>, refusal: Refusal) {
        self.send(
            conn,
            wire::error(Some(id), session, SERVER_ERROR, refusal.message()),
        );
    }

    fn effect(&mut self, effect: Effect) {
        self.out.push(Output::Host(effect));
    }

    fn grant_of(&self, conn: ConnId) -> Option<&Grant> {
        match &self.clients.get(&conn)?.phase {
            Phase::Active { token } => self.store.by_token(token),
            Phase::Pending { .. } => None,
        }
    }

    // ---- connection lifecycle ------------------------------------------

    fn connected(&mut self, conn: ConnId, identity: Result<HostIdentity, PeerError>) {
        let identity = match identity {
            Ok(identity) if identity.key().is_some() => identity,
            other => {
                self.out.push(Output::Log(format!(
                    "agent: refusing connection {conn}: {other:?}"
                )));
                self.send(
                    conn,
                    wire::error(None, None, SERVER_ERROR, "Tangent: this app has no verifiable code signature, so it cannot be paired"),
                );
                self.out.push(Output::Close { conn });
                return;
            }
        };
        let phase = if let Some(grant) = self.store.find(&identity) {
            Phase::Active {
                token: grant.token.clone(),
            }
        } else {
            let key = identity.key().expect("checked above");
            let prompt = match self.prompts.iter().find(|(_, k)| **k == key) {
                Some((prompt, _)) => *prompt,
                None => {
                    let prompt = self.id();
                    self.prompts.insert(prompt, key);
                    self.out.push(Output::Prompt(PairingPrompt {
                        prompt,
                        app: identity.display_name(),
                        executable: identity.executable.clone(),
                    }));
                    prompt
                }
            };
            Phase::Pending {
                identity,
                prompt,
                buffer: Vec::new(),
            }
        };
        self.clients.insert(
            conn,
            Client {
                phase,
                discover: false,
                auto_attach: false,
                auto_attach_reply: None,
                sessions: BTreeMap::new(),
            },
        );
    }

    fn disconnected(&mut self, conn: ConnId) {
        let Some(client) = self.clients.remove(&conn) else {
            return;
        };
        for session in client.sessions.values() {
            self.attaches.remove(&session.attach);
            for child in &session.children {
                self.children.remove(child);
            }
            self.out.push(Output::Host(Effect::Detach {
                attach: session.attach,
            }));
        }
        self.pending.retain(|_, p| match p {
            Pending::Open { conn: c, .. } | Pending::Close { conn: c, .. } => *c != conn,
        });
        if let Phase::Pending { prompt, .. } = client.phase {
            let still_waiting = self
                .clients
                .values()
                .any(|c| matches!(c.phase, Phase::Pending { prompt: p, .. } if p == prompt));
            if !still_waiting {
                self.prompts.remove(&prompt);
                self.out.push(Output::PromptDone(prompt));
            }
        }
    }

    fn close(&mut self, conn: ConnId) {
        self.disconnected(conn);
        self.out.push(Output::Close { conn });
    }

    fn decided(&mut self, prompt: PromptId, profile: Option<String>, sealed: bool) {
        let Some(_) = self.prompts.remove(&prompt) else {
            return;
        };
        self.out.push(Output::PromptDone(prompt));
        let waiting: Vec<ConnId> = self
            .clients
            .iter()
            .filter(|(_, c)| matches!(c.phase, Phase::Pending { prompt: p, .. } if p == prompt))
            .map(|(conn, _)| *conn)
            .collect();
        let Some(profile) = profile else {
            for conn in waiting {
                self.send(
                    conn,
                    wire::error(
                        None,
                        None,
                        SERVER_ERROR,
                        "Tangent: the user declined to pair this app",
                    ),
                );
                self.close(conn);
            }
            return;
        };
        let Some(first) = waiting.first() else {
            return;
        };
        let Phase::Pending { identity, .. } = &self.clients[first].phase else {
            return;
        };
        let identity = identity.clone();
        let grant = match self.store.grant(&identity, &profile, sealed, now_unix()) {
            Ok(Ok(grant)) => grant,
            Ok(Err(refusal)) => {
                let message = match refusal {
                    GrantRefusal::NoIdentity => {
                        "Tangent: this app has no verifiable code signature"
                    }
                    GrantRefusal::SealedProfile => {
                        "Tangent: sealed Incognito profiles cannot be granted"
                    }
                };
                for conn in waiting {
                    self.send(conn, wire::error(None, None, SERVER_ERROR, message));
                    self.close(conn);
                }
                return;
            }
            Err(e) => {
                self.out.push(Output::Log(format!("agent: {e}")));
                for conn in waiting {
                    self.close(conn);
                }
                return;
            }
        };
        self.out.push(Output::Grants);
        for conn in waiting {
            let client = self.clients.get_mut(&conn).expect("waiting client exists");
            let Phase::Pending { buffer, .. } = std::mem::replace(
                &mut client.phase,
                Phase::Active {
                    token: grant.token.clone(),
                },
            ) else {
                continue;
            };
            for frame in buffer {
                self.frame(conn, frame);
            }
        }
    }

    fn revoke(&mut self, token: &str) {
        match self.store.revoke(token) {
            Ok(Some(_)) => {
                self.out.push(Output::Grants);
                let bound: Vec<ConnId> = self
                    .clients
                    .iter()
                    .filter(|(_, c)| matches!(&c.phase, Phase::Active { token: t } if t == token))
                    .map(|(conn, _)| *conn)
                    .collect();
                for conn in bound {
                    self.send(
                        conn,
                        wire::error(
                            None,
                            None,
                            SERVER_ERROR,
                            "Tangent: this app's pairing was revoked",
                        ),
                    );
                    self.close(conn);
                }
            }
            Ok(None) => {}
            Err(e) => self.out.push(Output::Log(format!("agent: {e}"))),
        }
    }

    // ---- commands ------------------------------------------------------

    fn frame(&mut self, conn: ConnId, bytes: Vec<u8>) {
        let Some(client) = self.clients.get_mut(&conn) else {
            return;
        };
        if let Phase::Pending { buffer, .. } = &mut client.phase {
            if buffer.len() >= MAX_BUFFERED_FRAMES {
                self.close(conn);
            } else {
                buffer.push(bytes);
            }
            return;
        }
        let command = match wire::parse_command(&bytes) {
            Ok(command) => command,
            Err(e) => {
                self.send(conn, wire::error(e.id, None, e.code, e.message));
                return;
            }
        };
        self.command(conn, command);
    }

    /// Resolve a command's session: `None` for the browser session, else
    /// (root session, child session).
    fn session_of(
        &self,
        conn: ConnId,
        id: Option<&String>,
    ) -> Result<Option<(String, Option<String>)>, ()> {
        let Some(id) = id else {
            return Ok(None);
        };
        let client = &self.clients[&conn];
        if client.sessions.get(id).is_some_and(|s| s.live) {
            return Ok(Some((id.clone(), None)));
        }
        match self.children.get(id) {
            Some((c, root)) if *c == conn => Ok(Some((root.clone(), Some(id.clone())))),
            _ => Err(()),
        }
    }

    fn command(&mut self, conn: ConnId, command: Command) {
        let sid = command.session_id.clone();
        let sid = sid.as_deref();
        let Ok(session) = self.session_of(conn, command.session_id.as_ref()) else {
            self.refuse(conn, command.id, sid, Refusal::UnknownSession);
            return;
        };
        let scope = if session.is_some() {
            Scope::Page
        } else {
            Scope::Browser
        };
        match classify::classify(&command.method, scope) {
            Disposition::Refuse(refusal) => self.refuse(conn, command.id, sid, refusal),
            Disposition::Forward => {
                let (root, child) = session.expect("Forward is page-scoped");
                self.forward(
                    conn,
                    &root,
                    child,
                    command.id,
                    &command.method,
                    command.params,
                );
            }
            Disposition::Virtual(op) => {
                let (root, child) = session.expect("Virtual is page-scoped");
                self.virtual_op(conn, &root, child, command, op);
            }
            Disposition::Upload(op) => {
                let (root, child) = session.expect("Upload is page-scoped");
                match self.uploads_allowed(conn, op, &command.params) {
                    true => self.forward(
                        conn,
                        &root,
                        child,
                        command.id,
                        &command.method,
                        command.params,
                    ),
                    false => self.refuse(conn, command.id, sid, Refusal::UploadOutsideDirectory),
                }
            }
            Disposition::Target(op) => self.target_op(conn, session, command, op),
        }
    }

    fn forward(
        &mut self,
        conn: ConnId,
        root: &str,
        child: Option<String>,
        id: u64,
        method: &str,
        params: Map<String, Value>,
    ) {
        self.forward_as(conn, root, child, id, method, method, params);
    }

    /// Forward under `wire_method`, but scrub the result as `method`.
    #[allow(clippy::too_many_arguments)]
    fn forward_as(
        &mut self,
        conn: ConnId,
        root: &str,
        child: Option<String>,
        id: u64,
        method: &str,
        wire_method: &str,
        params: Map<String, Value>,
    ) {
        let Some(session) = self
            .clients
            .get_mut(&conn)
            .and_then(|c| c.sessions.get_mut(root))
        else {
            return;
        };
        let mut message = json!({ "id": id, "method": wire_method, "params": &params });
        if let Some(child) = &child {
            message["sessionId"] = Value::String(child.clone());
        }
        let root_session = child.is_none();
        session.inflight.insert((child, id), method.to_string());
        let attach = session.attach;
        let tab = session.tab_id.clone();
        self.effect(Effect::Dispatch {
            attach,
            message: message.to_string(),
        });
        self.observe_command(&tab, root_session, wire_method, &params);
    }

    fn virtual_op(
        &mut self,
        conn: ConnId,
        root: &str,
        child: Option<String>,
        command: Command,
        op: VirtualOp,
    ) {
        let sid = command.session_id.as_deref();
        match op {
            // The endpoint keeps focus emulation on through its internal
            // session for as long as any agent session is attached; a
            // client's enable or disable succeeds without being forwarded.
            VirtualOp::SetFocusEmulation => self.reply(conn, command.id, sid, json!({})),
            VirtualOp::SetDeviceMetrics => self.forward(
                conn,
                root,
                child,
                command.id,
                &command.method,
                command.params,
            ),
            VirtualOp::ClearDeviceMetrics => {
                let tab_id = self.clients[&conn].sessions[root].tab_id.clone();
                let (width, height) = self
                    .tabs
                    .iter()
                    .find(|t| t.tab_id == tab_id)
                    .map(TabFact::floor)
                    .unwrap_or(targets::DEFAULT_FLOOR);
                let params = json!({ "width": width, "height": height,
                                     "deviceScaleFactor": 0, "mobile": false });
                let Value::Object(params) = params else {
                    unreachable!()
                };
                self.forward_as(
                    conn,
                    root,
                    child,
                    command.id,
                    &command.method,
                    "Emulation.setDeviceMetricsOverride",
                    params,
                );
            }
        }
    }

    fn uploads_dir(&self, conn: ConnId) -> Option<PathBuf> {
        let grant = self.grant_of(conn)?;
        Some(self.config.uploads_root.join(&grant.token))
    }

    fn uploads_allowed(&self, conn: ConnId, op: UploadOp, params: &Map<String, Value>) -> bool {
        let files = match op {
            UploadOp::FileInput => params.get("files"),
            UploadOp::DragFiles => match params.get("data").and_then(|d| d.get("files")) {
                None => return true,
                files => files,
            },
        };
        let Some(Value::Array(files)) = files else {
            return matches!(op, UploadOp::DragFiles) && files.is_none();
        };
        let Some(dir) = self.uploads_dir(conn) else {
            return false;
        };
        files
            .iter()
            .all(|f| f.as_str().is_some_and(|f| inside(&dir, Path::new(f))))
    }

    // ---- Target domain -------------------------------------------------

    fn target_op(
        &mut self,
        conn: ConnId,
        session: Option<(String, Option<String>)>,
        command: Command,
        op: TargetOp,
    ) {
        let id = command.id;
        let sid = command.session_id.clone();
        let sid = sid.as_deref();
        let params = command.params;
        let profile = self
            .grant_of(conn)
            .map(|g| g.profile.clone())
            .unwrap_or_default();
        match op {
            TargetOp::GetVersion => {
                let v = targets::version(&targets::Version {
                    product: &self.config.product,
                    revision: &self.config.revision,
                    user_agent: &self.config.user_agent,
                    js_version: &self.config.js_version,
                });
                self.reply(conn, id, sid, v);
            }
            TargetOp::GetBrowserContexts => {
                self.reply(conn, id, sid, json!({ "browserContextIds": [] }))
            }
            TargetOp::GetTargets => {
                let attached = self.attached_targets(conn);
                let infos: Vec<Value> = targets::visible(&self.tabs, &profile)
                    .map(|t| targets::target_info(t, attached.contains(&t.target_id)))
                    .collect();
                self.reply(conn, id, sid, json!({ "targetInfos": infos }));
            }
            TargetOp::GetTargetInfo => {
                let target = params
                    .get("targetId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let target = target.or_else(|| {
                    session
                        .as_ref()
                        .map(|(root, _)| self.clients[&conn].sessions[root].target_id.clone())
                });
                match target {
                    None => self.reply(
                        conn,
                        id,
                        sid,
                        json!({ "targetInfo": targets::browser_target_info() }),
                    ),
                    Some(target) => match targets::find_visible(&self.tabs, &profile, &target) {
                        Some(tab) => {
                            let info = targets::target_info(
                                tab,
                                self.attached_targets(conn).contains(&target),
                            );
                            self.reply(conn, id, sid, json!({ "targetInfo": info }));
                        }
                        None => self.refuse(conn, id, sid, Refusal::TargetNotGranted),
                    },
                }
            }
            TargetOp::GetWindowForTarget => {
                let target = params
                    .get("targetId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        session
                            .as_ref()
                            .map(|(root, _)| self.clients[&conn].sessions[root].target_id.clone())
                    });
                match target.and_then(|t| targets::find_visible(&self.tabs, &profile, &t).cloned())
                {
                    Some(tab) => self.reply(conn, id, sid, targets::window_for(&tab)),
                    None => self.refuse(conn, id, sid, Refusal::TargetNotGranted),
                }
            }
            TargetOp::SetDiscoverTargets => {
                let discover = params
                    .get("discover")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let was =
                    std::mem::replace(&mut self.clients.get_mut(&conn).unwrap().discover, discover);
                if discover && !was {
                    let attached = self.attached_targets(conn);
                    let infos: Vec<Value> = targets::visible(&self.tabs, &profile)
                        .map(|t| targets::target_info(t, attached.contains(&t.target_id)))
                        .collect();
                    for info in infos {
                        self.send(
                            conn,
                            wire::event("Target.targetCreated", json!({ "targetInfo": info }), sid),
                        );
                    }
                }
                self.reply(conn, id, sid, json!({}));
            }
            TargetOp::SetAutoAttach => {
                let on = params
                    .get("autoAttach")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if on && let Err(refusal) = targets::require_flat(&params) {
                    self.refuse(conn, id, sid, refusal);
                    return;
                }
                self.clients.get_mut(&conn).unwrap().auto_attach = on;
                if !on {
                    self.reply(conn, id, sid, json!({}));
                    return;
                }
                // Auto-attach covers the client's own space only: agent work
                // never holds the user's tabs live.
                let space = self.grant_of(conn).and_then(|g| g.space_id.clone());
                let attached = self.attached_tab_ids(conn);
                let candidates: Vec<TabFact> = targets::visible(&self.tabs, &profile)
                    .filter(|t| space.as_deref() == Some(t.space_id.as_str()))
                    .filter(|t| !attached.contains(&t.tab_id))
                    .cloned()
                    .collect();
                let mut started = BTreeSet::new();
                for tab in candidates {
                    if self.attached_tab_ids(conn).len() >= HOLD_CAP {
                        break;
                    }
                    started.insert(self.start_attach(
                        conn,
                        &tab.tab_id,
                        &tab.target_id,
                        OnAttached::Silent,
                    ));
                }
                if started.is_empty() {
                    self.reply(conn, id, sid, json!({}));
                } else {
                    self.clients.get_mut(&conn).unwrap().auto_attach_reply = Some((id, started));
                }
            }
            TargetOp::AttachToTarget => {
                if let Err(refusal) = targets::require_flat(&params) {
                    self.refuse(conn, id, sid, refusal);
                    return;
                }
                let target = params
                    .get("targetId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let Some(tab) = targets::find_visible(&self.tabs, &profile, target).cloned() else {
                    self.refuse(conn, id, sid, Refusal::TargetNotGranted);
                    return;
                };
                let held = self.attached_tab_ids(conn);
                if !held.contains(&tab.tab_id) && held.len() >= HOLD_CAP {
                    self.refuse(conn, id, sid, Refusal::HoldCapReached);
                    return;
                }
                self.start_attach(
                    conn,
                    &tab.tab_id,
                    &tab.target_id,
                    OnAttached::Reply {
                        id,
                        session: sid.map(str::to_string),
                    },
                );
            }
            TargetOp::DetachFromTarget => {
                let target_session = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let Some(target_session) = target_session else {
                    self.refuse(conn, id, sid, Refusal::UnknownSession);
                    return;
                };
                if self.clients[&conn].sessions.contains_key(&target_session) {
                    self.detach_session(conn, &target_session, true);
                    self.reply(conn, id, sid, json!({}));
                } else if let (Some((root, child)), Some((c, child_root))) =
                    (session, self.children.get(&target_session).cloned())
                {
                    // A child session the tab's own auto-attach created:
                    // Chromium detaches it.
                    if c == conn && child_root == root {
                        self.forward(conn, &root, child, id, "Target.detachFromTarget", params);
                    } else {
                        self.refuse(conn, id, sid, Refusal::UnknownSession);
                    }
                } else {
                    self.refuse(conn, id, sid, Refusal::UnknownSession);
                }
            }
            TargetOp::CreateTarget => match targets::validate_create(&params) {
                Err(refusal) => self.refuse(conn, id, sid, refusal),
                Ok(spec) => {
                    let grant = self.grant_of(conn).cloned().expect("active client");
                    let request = self.id();
                    self.pending.insert(
                        request,
                        Pending::Open {
                            conn,
                            id,
                            session: sid.map(str::to_string),
                        },
                    );
                    self.effect(Effect::OpenTab {
                        request,
                        profile: grant.profile,
                        space_id: grant.space_id,
                        space_name: grant.display_name,
                        url: spec.url,
                    });
                }
            },
            TargetOp::CloseTarget | TargetOp::PageClose => {
                let tab_id = if op == TargetOp::PageClose {
                    session
                        .as_ref()
                        .map(|(root, _)| self.clients[&conn].sessions[root].tab_id.clone())
                } else {
                    let target = params
                        .get("targetId")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    targets::find_visible(&self.tabs, &profile, target).map(|t| t.tab_id.clone())
                };
                let Some(tab_id) = tab_id else {
                    self.refuse(conn, id, sid, Refusal::TargetNotGranted);
                    return;
                };
                let request = self.id();
                self.pending.insert(
                    request,
                    Pending::Close {
                        conn,
                        id,
                        session: sid.map(str::to_string),
                        page_close: op == TargetOp::PageClose,
                    },
                );
                self.effect(Effect::CloseTab {
                    request,
                    profile: profile.clone(),
                    tab_id,
                });
            }
        }
    }

    fn attached_targets(&self, conn: ConnId) -> BTreeSet<String> {
        self.clients[&conn]
            .sessions
            .values()
            .map(|s| s.target_id.clone())
            .collect()
    }

    fn attached_tab_ids(&self, conn: ConnId) -> BTreeSet<String> {
        self.clients[&conn]
            .sessions
            .values()
            .map(|s| s.tab_id.clone())
            .collect()
    }

    fn start_attach(
        &mut self,
        conn: ConnId,
        tab_id: &str,
        target_id: &str,
        on_attached: OnAttached,
    ) -> AttachId {
        let attach = self.id();
        let session_id = uuid::Uuid::new_v4().simple().to_string().to_uppercase();
        self.attaches.insert(attach, (conn, session_id.clone()));
        self.clients.get_mut(&conn).unwrap().sessions.insert(
            session_id,
            Session {
                attach,
                tab_id: tab_id.to_string(),
                target_id: target_id.to_string(),
                live: false,
                on_attached: Some(on_attached),
                children: BTreeSet::new(),
                inflight: HashMap::new(),
            },
        );
        self.effect(Effect::Attach {
            attach,
            target_id: target_id.to_string(),
        });
        attach
    }

    fn info_for(&self, conn: ConnId, session: &Session) -> Value {
        let profile = self
            .grant_of(conn)
            .map(|g| g.profile.as_str())
            .unwrap_or_default();
        match targets::find_visible(&self.tabs, profile, &session.target_id) {
            Some(tab) => targets::target_info(tab, true),
            None => json!({
                "targetId": session.target_id, "type": "page", "title": "", "url": "",
                "attached": true, "canAccessOpener": false,
                "browserContextId": targets::BROWSER_CONTEXT_ID,
                "tangent": { "tab_id": session.tab_id },
            }),
        }
    }

    fn attached(&mut self, attach: AttachId, ok: bool) {
        let Some((conn, session_id)) = self.attaches.get(&attach).cloned() else {
            return;
        };
        let Some(session) = self
            .clients
            .get_mut(&conn)
            .and_then(|c| c.sessions.get_mut(&session_id))
        else {
            return;
        };
        let on_attached = session.on_attached.take();
        if ok {
            session.live = true;
            let session = &self.clients[&conn].sessions[&session_id];
            let info = self.info_for(conn, session);
            let event_session = match &on_attached {
                Some(OnAttached::Reply { session, .. } | OnAttached::Created { session, .. }) => {
                    session.clone()
                }
                _ => None,
            };
            self.send(
                conn,
                wire::event(
                    "Target.attachedToTarget",
                    json!({ "sessionId": session_id, "targetInfo": info, "waitingForDebugger": false }),
                    event_session.as_deref(),
                ),
            );
        } else {
            self.attaches.remove(&attach);
            self.clients
                .get_mut(&conn)
                .unwrap()
                .sessions
                .remove(&session_id);
        }
        match on_attached {
            Some(OnAttached::Reply { id, session }) => {
                if ok {
                    self.reply(
                        conn,
                        id,
                        session.as_deref(),
                        json!({ "sessionId": session_id }),
                    );
                } else {
                    self.send(
                        conn,
                        wire::error(
                            Some(id),
                            session.as_deref(),
                            SERVER_ERROR,
                            "Tangent: the target could not be attached",
                        ),
                    );
                }
            }
            Some(OnAttached::Created {
                id,
                session,
                target_id,
            }) => {
                self.reply(
                    conn,
                    id,
                    session.as_deref(),
                    json!({ "targetId": target_id }),
                );
            }
            Some(OnAttached::Silent) | None => {}
        }
        // A pending setAutoAttach reply waits for every attach it started.
        if let Some(client) = self.clients.get_mut(&conn)
            && let Some((id, waiting)) = &mut client.auto_attach_reply
        {
            waiting.remove(&attach);
            if waiting.is_empty() {
                let id = *id;
                client.auto_attach_reply = None;
                self.reply(conn, id, None, json!({}));
            }
        }
    }

    /// End a root session: tell C++ to detach (when we initiated it) and the
    /// client that the session is gone.
    fn detach_session(&mut self, conn: ConnId, session_id: &str, tell_host: bool) {
        let Some(session) = self
            .clients
            .get_mut(&conn)
            .and_then(|c| c.sessions.remove(session_id))
        else {
            return;
        };
        self.attaches.remove(&session.attach);
        for child in &session.children {
            self.children.remove(child);
        }
        if tell_host {
            self.effect(Effect::Detach {
                attach: session.attach,
            });
        }
        if session.live {
            self.send(
                conn,
                wire::event(
                    "Target.detachedFromTarget",
                    json!({ "sessionId": session_id, "targetId": session.target_id }),
                    None,
                ),
            );
        } else if let Some(
            OnAttached::Reply { id, session } | OnAttached::Created { id, session, .. },
        ) = session.on_attached
        {
            self.send(
                conn,
                wire::error(
                    Some(id),
                    session.as_deref(),
                    SERVER_ERROR,
                    "Tangent: the target went away while attaching",
                ),
            );
        }
    }

    fn host_detached(&mut self, attach: AttachId) {
        if let Some((conn, session_id)) = self.attaches.get(&attach).cloned() {
            self.detach_session(conn, &session_id, false);
        }
    }

    fn host_message(&mut self, attach: AttachId, json: &str) {
        let Some((conn, root)) = self.attaches.get(&attach).cloned() else {
            return;
        };
        let Ok(Value::Object(mut message)) = serde_json::from_str::<Value>(json) else {
            self.out.push(Output::Log(format!(
                "agent: unparsable message from attach {attach}"
            )));
            return;
        };
        let child = message
            .remove("sessionId")
            .and_then(|s| s.as_str().map(str::to_string));
        let out_session = child.clone().unwrap_or_else(|| root.clone());
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let Some(method) = self
                .clients
                .get_mut(&conn)
                .and_then(|c| c.sessions.get_mut(&root))
                .and_then(|s| s.inflight.remove(&(child.clone(), id)))
            else {
                return;
            };
            if let Some(result) = message.remove("result") {
                let result = self.scrubber.result(&method, result);
                self.reply(conn, id, Some(&out_session), result);
            } else {
                let error = message.remove("error").unwrap_or(json!({}));
                let mut reply = json!({ "id": id, "error": error });
                reply["sessionId"] = Value::String(out_session);
                self.send(conn, reply);
            }
            return;
        }
        let Some(method) = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        let params = message.remove("params").unwrap_or(json!({}));
        match method.as_str() {
            "Target.attachedToTarget" => {
                if let Some(new_child) = params.get("sessionId").and_then(Value::as_str) {
                    self.children
                        .insert(new_child.to_string(), (conn, root.clone()));
                    if let Some(s) = self
                        .clients
                        .get_mut(&conn)
                        .and_then(|c| c.sessions.get_mut(&root))
                    {
                        s.children.insert(new_child.to_string());
                    }
                }
            }
            "Target.detachedFromTarget" => {
                if let Some(gone) = params.get("sessionId").and_then(Value::as_str) {
                    self.children.remove(gone);
                    if let Some(s) = self
                        .clients
                        .get_mut(&conn)
                        .and_then(|c| c.sessions.get_mut(&root))
                    {
                        s.children.remove(gone);
                    }
                }
            }
            _ => {}
        }
        if let Some(params) = self.scrubber.event(&method, params) {
            self.send(conn, wire::event(&method, params, Some(&out_session)));
        }
    }

    // ---- workspace receipts and facts ----------------------------------

    fn opened(&mut self, request: RequestId, result: Result<OpenedTab, String>) {
        let Some(Pending::Open { conn, id, session }) = self.pending.remove(&request) else {
            return;
        };
        let opened = match result {
            Ok(opened) => opened,
            Err(why) => {
                self.send(
                    conn,
                    wire::error(
                        Some(id),
                        session.as_deref(),
                        SERVER_ERROR,
                        &format!("Tangent: the tab could not be opened: {why}"),
                    ),
                );
                return;
            }
        };
        if let Some(grant) = self.grant_of(conn).cloned()
            && grant.space_id.as_deref() != Some(opened.space_id.as_str())
            && let Err(e) = self
                .store
                .set_space(&grant.token, Some(opened.space_id.clone()))
        {
            self.out.push(Output::Log(format!("agent: {e}")));
        }
        let client = &self.clients[&conn];
        let under_cap = self.attached_tab_ids(conn).len() < HOLD_CAP;
        if client.auto_attach && under_cap {
            self.start_attach(
                conn,
                &opened.tab_id,
                &opened.target_id,
                OnAttached::Created {
                    id,
                    session,
                    target_id: opened.target_id.clone(),
                },
            );
        } else {
            self.reply(
                conn,
                id,
                session.as_deref(),
                json!({ "targetId": opened.target_id }),
            );
        }
    }

    fn closed(&mut self, request: RequestId, ok: bool) {
        let Some(Pending::Close {
            conn,
            id,
            session,
            page_close,
        }) = self.pending.remove(&request)
        else {
            return;
        };
        if !self.clients.contains_key(&conn) {
            return;
        }
        let result = if page_close {
            json!({})
        } else {
            json!({ "success": ok })
        };
        if ok || !page_close {
            self.reply(conn, id, session.as_deref(), result);
        } else {
            self.send(
                conn,
                wire::error(
                    Some(id),
                    session.as_deref(),
                    SERVER_ERROR,
                    "Tangent: the tab could not be closed",
                ),
            );
        }
    }

    fn tabs_changed(&mut self, tabs: Vec<TabFact>) {
        let old = std::mem::replace(&mut self.tabs, tabs);
        let conns: Vec<ConnId> = self.clients.keys().copied().collect();
        for conn in conns {
            let Some(grant) = self.grant_of(conn).cloned() else {
                continue;
            };
            if self.clients[&conn].discover {
                let attached = self.attached_targets(conn);
                let d = targets::discover(&old, &self.tabs, &grant.profile, &attached);
                for info in d.created {
                    self.send(
                        conn,
                        wire::event("Target.targetCreated", json!({ "targetInfo": info }), None),
                    );
                }
                for info in d.changed {
                    self.send(
                        conn,
                        wire::event(
                            "Target.targetInfoChanged",
                            json!({ "targetInfo": info }),
                            None,
                        ),
                    );
                }
                for target in d.destroyed {
                    self.send(
                        conn,
                        wire::event(
                            "Target.targetDestroyed",
                            json!({ "targetId": target }),
                            None,
                        ),
                    );
                }
            }
            let sessions: Vec<(String, String, String, bool)> = self.clients[&conn]
                .sessions
                .iter()
                .map(|(sid, s)| (sid.clone(), s.tab_id.clone(), s.target_id.clone(), s.live))
                .collect();
            for (session_id, tab_id, target_id, live) in sessions {
                if !live {
                    continue;
                }
                match targets::rebind(&tab_id, &target_id, &self.tabs, &grant.profile) {
                    Rebind::Keep | Rebind::Gone => {}
                    Rebind::Detach => self.detach_session(conn, &session_id, true),
                    Rebind::Reattach { target_id } => {
                        self.detach_session(conn, &session_id, true);
                        self.start_attach(conn, &tab_id, &target_id, OnAttached::Silent);
                    }
                }
            }
        }
    }
}

/// Whether `path` resolves to a file inside `dir`. Both are canonicalized,
/// so `..` and symlinks cannot escape; a path that does not exist is not
/// inside anything.
fn inside(dir: &Path, path: &Path) -> bool {
    match (dir.canonicalize(), path.canonicalize()) {
        (Ok(dir), Ok(path)) => path.starts_with(&dir) && path != dir,
        _ => false,
    }
}

// Explicit paths: the fuzz crate compiles this file by `#[path]`
// (fuzz/src/agent/mod.rs), where an implicit child path would not resolve.
#[path = "endpoint/observe.rs"]
mod observe;

#[cfg(test)]
#[path = "endpoint/tests.rs"]
mod tests;
