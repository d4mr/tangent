//! The endpoint's threads and socket.
//!
//! One core thread owns the [`Endpoint`] and every decision. An accept
//! thread identifies each peer; a reader and a writer thread per connection
//! move bytes. Nothing here runs on the UI thread, and the core is behind its
//! own unwind boundary: a panic on hostile input resets the endpoint (every
//! client disconnected, every attach detached) instead of stopping event
//! processing in any window.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;

use super::endpoint::{Config, ConnId, Effect, Endpoint, Input, Output, PairingPrompt, PromptId};
use super::indicators::TabIndicators;
use super::pairing::{Grant, HostIdentity, PairingStore};
use super::peer;
use super::wire::{self, Decoder};

/// Messages queued for one slow client before it is disconnected rather
/// than letting it hold the endpoint's memory.
pub const WRITE_QUEUE: usize = 4096;

/// `sockaddr_un.sun_path` on macOS.
pub const MAX_SOCKET_PATH: usize = 103;

/// Where the socket itself is bound. `<user-data>/Tangent/agent/endpoint.sock`
/// often does not fit in `sun_path` (the test launcher's user-data dirs never
/// do, nor a long home or a custom `--user-data-dir`), so the socket lives in
/// a fresh private directory here and the user-data path is a symlink to it:
/// Chromium's ProcessSingleton pattern. Clients read the link before
/// connecting ([`socket_target`]).
const SOCKET_DIR_TEMPLATE: &str = "/tmp/tangent-agent.XXXXXX";
const SOCKET_DIR_PREFIX: &str = "tangent-agent.";
const SOCKET_NAME: &str = "endpoint.sock";

/// The path a client connects to for the endpoint published at `path`: the
/// link's target, or `path` itself when it is not a link.
pub fn socket_target(path: &Path) -> PathBuf {
    match std::fs::read_link(path) {
        Ok(target) => path
            .parent()
            .map_or(target.clone(), |dir| dir.join(&target)),
        Err(_) => path.to_path_buf(),
    }
}

/// Effects C++ executes on the UI thread. Implementations must be callable
/// from the endpoint's core thread and post the work to the UI thread.
pub trait Host: Send + 'static {
    fn effect(&self, effect: Effect);
}

/// What the chrome shows: prompts waiting for the user, the grants
/// settings lists, and the indicators of every agent-driven tab (keyed by
/// tab id). Updated by the core thread, read by the UI.
#[derive(Default)]
pub struct UiState {
    pub prompts: Vec<PairingPrompt>,
    pub grants: Vec<Grant>,
    pub indicators: BTreeMap<String, TabIndicators>,
}

/// Bumped after every change to a [`UiState`] the chrome draws. The UI
/// thread compares it once per frame, an atomic load, and repaints when it
/// moved; the core thread never touches the chrome.
pub static UI_GENERATION: AtomicU64 = AtomicU64::new(0);

fn changed() {
    UI_GENERATION.fetch_add(1, Ordering::Release);
    // The UI thread reads the generation on a frame tick; an idle window has
    // none coming until this asks for one.
    crate::frame_wake::wake_all();
}

pub struct Paths {
    pub socket: PathBuf,
    pub store: PathBuf,
    pub uploads: PathBuf,
}

impl Paths {
    pub fn in_user_data(user_data: &Path) -> Self {
        let agent = user_data.join("Tangent").join("agent");
        Self {
            socket: agent.join("endpoint.sock"),
            store: PairingStore::path_in(user_data),
            uploads: agent.join("uploads"),
        }
    }
}

struct Conn {
    writer: SyncSender<Vec<u8>>,
    stream: UnixStream,
}

type Conns = Arc<Mutex<HashMap<ConnId, Conn>>>;

pub struct Server {
    tx: Sender<Input>,
    ui: Arc<Mutex<UiState>>,
}

impl Server {
    pub fn input(&self, input: Input) {
        let _ = self.tx.send(input);
    }

    pub fn ui(&self) -> Arc<Mutex<UiState>> {
        self.ui.clone()
    }
}

#[derive(Debug)]
pub enum StartError {
    Io(PathBuf, std::io::Error),
    Store(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(p, e) => write!(f, "agent endpoint at {}: {e}", p.display()),
            Self::Store(e) => f.write_str(e),
        }
    }
}

/// Bind the socket and start the threads. `is_ours` names Tangent's own
/// binaries (the shim), which the peer walk passes through.
pub fn start(
    paths: Paths,
    config: Config,
    host: Box<dyn Host>,
    is_ours: Arc<dyn Fn(&HostIdentity) -> bool + Send + Sync>,
) -> Result<Server, StartError> {
    let store =
        PairingStore::load(paths.store.clone()).map_err(|e| StartError::Store(e.to_string()))?;
    let listener = bind(&paths.socket)?;
    let (tx, rx) = mpsc::channel();
    let ui = Arc::new(Mutex::new(UiState {
        prompts: Vec::new(),
        grants: store.grants().to_vec(),
        indicators: BTreeMap::new(),
    }));
    let conns: Conns = Arc::new(Mutex::new(HashMap::new()));

    let core = {
        let ui = ui.clone();
        let conns = conns.clone();
        let store_path = paths.store.clone();
        let reset_config = config.clone();
        move || {
            core_loop(
                rx,
                Endpoint::new(config, store),
                reset_config,
                store_path,
                host,
                ui,
                conns,
            )
        }
    };
    thread::Builder::new()
        .name("tangent-agent-core".into())
        .spawn(core)
        .map_err(|e| StartError::Io(paths.socket.clone(), e))?;

    let accept_tx = tx.clone();
    thread::Builder::new()
        .name("tangent-agent-accept".into())
        .spawn(move || accept_loop(listener, accept_tx, conns, is_ours))
        .map_err(|e| StartError::Io(paths.socket.clone(), e))?;

    Ok(Server { tx, ui })
}

/// Bind the socket in a new private directory and publish it at `link`.
fn bind(link: &Path) -> Result<UnixListener, StartError> {
    use std::os::unix::fs::PermissionsExt;
    let io = |e| StartError::Io(link.to_path_buf(), e);
    let dir = link.parent().expect("socket link has a parent");
    std::fs::create_dir_all(dir).map_err(io)?;
    // Owner-only before the link exists, so no other user can swap it.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    remove_previous(link).map_err(io)?;

    let socket_dir = private_socket_dir().map_err(io)?;
    let socket = socket_dir.join(SOCKET_NAME);
    let published = (|| {
        let listener = UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        // Renamed into place, so a client never reads a half-made link.
        let staged = dir.join(".endpoint.sock.new");
        match std::fs::remove_file(&staged) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        std::os::unix::fs::symlink(&socket, &staged)?;
        std::fs::rename(&staged, link)?;
        Ok(listener)
    })();
    if published.is_err() {
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_dir(&socket_dir);
    }
    published.map_err(io)
}

/// A fresh directory only this user can enter (mkdtemp makes it 0700).
fn private_socket_dir() -> std::io::Result<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut template = std::ffi::CString::new(SOCKET_DIR_TEMPLATE)
        .expect("template has no NUL")
        .into_bytes_with_nul();
    // SAFETY: `template` is a writable NUL-terminated buffer mkdtemp fills in.
    let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
    if made.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    template.pop();
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&template)))
}

/// What a previous run left at `link`: its link, and the socket and private
/// directory the link names when this code made them. A socket from the old
/// layout is removed too. Anything else is not ours to delete.
fn remove_previous(link: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    let kind = match std::fs::symlink_metadata(link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        other => other?.file_type(),
    };
    if kind.is_socket() {
        return std::fs::remove_file(link);
    }
    if !kind.is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "a file that is not the endpoint's link is in the way",
        ));
    }
    if let Some(old_dir) = owned_socket_dir(&std::fs::read_link(link)?) {
        let old_socket = old_dir.join(SOCKET_NAME);
        if std::fs::symlink_metadata(&old_socket).is_ok_and(|m| m.file_type().is_socket()) {
            let _ = std::fs::remove_file(&old_socket);
        }
        let _ = std::fs::remove_dir(old_dir);
    }
    std::fs::remove_file(link)
}

/// The directory of `target` when it is one [`private_socket_dir`] made: a
/// real directory named `/tmp/tangent-agent.*`, owned by this user.
fn owned_socket_dir(target: &Path) -> Option<&Path> {
    use std::os::unix::fs::MetadataExt;
    if target.file_name()? != SOCKET_NAME {
        return None;
    }
    let dir = target.parent()?;
    let named = dir.parent()? == Path::new("/tmp")
        && dir.file_name()?.to_str()?.starts_with(SOCKET_DIR_PREFIX);
    let meta = std::fs::symlink_metadata(dir).ok()?;
    // SAFETY: getuid has no preconditions.
    let ours = meta.is_dir() && meta.uid() == unsafe { libc::getuid() };
    (named && ours).then_some(dir)
}

fn accept_loop(
    listener: UnixListener,
    tx: Sender<Input>,
    conns: Conns,
    is_ours: Arc<dyn Fn(&HostIdentity) -> bool + Send + Sync>,
) {
    let mut next: ConnId = 1;
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let conn = next;
        next += 1;
        let identity = peer::peer_audit_token(stream.as_raw_fd())
            .and_then(|token| peer::resolve_host(token, |id| is_ours(id)));
        let (writer_tx, writer_rx) = mpsc::sync_channel::<Vec<u8>>(WRITE_QUEUE);
        let (Ok(read_half), Ok(write_half), Ok(control)) =
            (stream.try_clone(), stream.try_clone(), stream.try_clone())
        else {
            continue;
        };
        conns.lock().unwrap_or_else(|p| p.into_inner()).insert(
            conn,
            Conn {
                writer: writer_tx,
                stream: control,
            },
        );
        let _ = thread::Builder::new()
            .name(format!("tangent-agent-write-{conn}"))
            .spawn(move || write_loop(write_half, writer_rx));
        if tx.send(Input::Connected { conn, identity }).is_err() {
            return;
        }
        let reader_tx = tx.clone();
        let _ = thread::Builder::new()
            .name(format!("tangent-agent-read-{conn}"))
            .spawn(move || read_loop(conn, read_half, reader_tx));
    }
}

fn read_loop(conn: ConnId, mut stream: UnixStream, tx: Sender<Input>) {
    let mut decoder = Decoder::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        match decoder.push(&buf[..n]) {
            Ok(frames) => {
                for bytes in frames {
                    if tx.send(Input::Frame { conn, bytes }).is_err() {
                        return;
                    }
                }
            }
            Err(_) => break,
        }
    }
    let _ = tx.send(Input::Disconnected { conn });
}

fn write_loop(mut stream: UnixStream, rx: Receiver<Vec<u8>>) {
    while let Ok(bytes) = rx.recv() {
        if stream.write_all(&bytes).is_err() {
            break;
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn core_loop(
    rx: Receiver<Input>,
    mut endpoint: Endpoint,
    reset_config: Config,
    store_path: PathBuf,
    host: Box<dyn Host>,
    ui: Arc<Mutex<UiState>>,
    conns: Conns,
) {
    while let Ok(input) = rx.recv() {
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| endpoint.handle(input)));
        let outputs = match result {
            Ok(outputs) => outputs,
            Err(_) => {
                log::error!("agent endpoint panicked; resetting it and disconnecting every client");
                for attach in endpoint.attach_ids() {
                    host.effect(Effect::Detach { attach });
                }
                for (_, conn) in conns.lock().unwrap_or_else(|p| p.into_inner()).drain() {
                    let _ = conn.stream.shutdown(std::net::Shutdown::Both);
                }
                let mut ui = ui.lock().unwrap_or_else(|p| p.into_inner());
                ui.prompts.clear();
                ui.indicators.clear();
                changed();
                match PairingStore::load(store_path.clone()) {
                    Ok(store) => endpoint = Endpoint::new(reset_config.clone(), store),
                    Err(e) => {
                        log::error!("agent endpoint stopped: {e}");
                        return;
                    }
                }
                continue;
            }
        };
        for output in outputs {
            route(output, &endpoint, host.as_ref(), &ui, &conns);
        }
    }
}

fn route(output: Output, endpoint: &Endpoint, host: &dyn Host, ui: &Mutex<UiState>, conns: &Conns) {
    match output {
        Output::Send { conn, message } => {
            let mut conns = conns.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(c) = conns.get(&conn) {
                match c.writer.try_send(wire::encode(&message)) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        log::warn!("agent client {conn} is not reading; disconnecting it");
                        let _ = c.stream.shutdown(std::net::Shutdown::Both);
                        conns.remove(&conn);
                    }
                    Err(TrySendError::Disconnected(_)) => {
                        conns.remove(&conn);
                    }
                }
            }
        }
        Output::Close { conn } => {
            if let Some(c) = conns
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&conn)
            {
                // Dropping the writer lets queued bytes (the error that
                // explains the close) drain before the writer shuts down.
                drop(c.writer);
                let _ = c.stream.shutdown(std::net::Shutdown::Read);
            }
        }
        Output::Host(effect) => host.effect(effect),
        Output::Prompt(prompt) => {
            ui.lock()
                .unwrap_or_else(|p| p.into_inner())
                .prompts
                .push(prompt);
            changed();
        }
        Output::PromptDone(id) => {
            remove_prompt(ui, id);
            changed();
        }
        Output::Indicators(indicators) => {
            ui.lock().unwrap_or_else(|p| p.into_inner()).indicators = indicators;
            changed();
        }
        Output::Grants => {
            ui.lock().unwrap_or_else(|p| p.into_inner()).grants = endpoint.grants().to_vec();
            changed();
        }
        Output::Log(line) => log::warn!("{line}"),
    }
}

fn remove_prompt(ui: &Mutex<UiState>, id: PromptId) {
    ui.lock()
        .unwrap_or_else(|p| p.into_inner())
        .prompts
        .retain(|p| p.prompt != id);
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::*;

    struct RecordingHost(Mutex<mpsc::Sender<Effect>>);
    impl Host for RecordingHost {
        fn effect(&self, effect: Effect) {
            let _ = self.0.lock().unwrap().send(effect);
        }
    }

    fn read_message(stream: &mut UnixStream) -> Value {
        let mut bytes = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            stream.read_exact(&mut byte).unwrap();
            if byte[0] == 0 {
                break;
            }
            bytes.push(byte[0]);
        }
        serde_json::from_slice(&bytes).unwrap()
    }

    fn short_temp_dir() -> PathBuf {
        // Socket paths must stay under 104 bytes; the default temp dir on
        // macOS is long.
        let dir = PathBuf::from(format!(
            "/tmp/tga-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Removes a test's user-data dir and the private socket directory its
    /// link names.
    fn remove_endpoint(dir: &Path, link: &Path) {
        let socket = socket_target(link);
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_dir(socket.parent().unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn config(dir: &Path) -> Config {
        Config {
            product: "Tangent".into(),
            revision: String::new(),
            user_agent: String::new(),
            js_version: String::new(),
            uploads_root: dir.join("uploads"),
        }
    }

    #[test]
    fn an_unpaired_socket_client_waits_for_the_prompt_and_is_refused_on_deny() {
        let dir = short_temp_dir();
        let paths = Paths::in_user_data(&dir);
        let socket = paths.socket.clone();
        let (effects_tx, _effects) = mpsc::channel();
        let server = start(
            paths,
            config(&dir),
            Box::new(RecordingHost(Mutex::new(effects_tx))),
            Arc::new(|_| false),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let mut client = UnixStream::connect(socket_target(&socket)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        client
            .write_all(b"{\"id\":1,\"method\":\"Browser.getVersion\"}\0")
            .unwrap();
        let ui = server.ui();
        let prompt = (0..500)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                ui.lock().unwrap().prompts.first().cloned()
            })
            .expect("a prompt appears");
        server.input(Input::PairingDecision {
            prompt: prompt.prompt,
            profile: None,
            sealed: false,
        });
        let refusal = read_message(&mut client);
        assert!(
            refusal["error"]["message"]
                .as_str()
                .unwrap()
                .contains("declined"),
            "{refusal}"
        );
        assert!(ui.lock().unwrap().prompts.is_empty());
        remove_endpoint(&dir, &socket);
    }

    #[test]
    fn an_approved_socket_client_is_answered_and_survives_garbage() {
        let dir = short_temp_dir();
        let paths = Paths::in_user_data(&dir);
        let socket = paths.socket.clone();
        let (effects_tx, _effects) = mpsc::channel();
        let server = start(
            paths,
            config(&dir),
            Box::new(RecordingHost(Mutex::new(effects_tx))),
            Arc::new(|_| false),
        )
        .unwrap();
        let mut client = UnixStream::connect(socket_target(&socket)).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let ui = server.ui();
        let prompt = (0..500)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                ui.lock().unwrap().prompts.first().cloned()
            })
            .expect("a prompt appears");
        server.input(Input::PairingDecision {
            prompt: prompt.prompt,
            profile: Some("p".into()),
            sealed: false,
        });
        client.write_all(b"\xff\xfe not json\0").unwrap();
        assert_eq!(
            read_message(&mut client)["error"]["code"],
            json!(wire::PARSE_ERROR)
        );
        client
            .write_all(b"{\"id\":2,\"method\":\"Browser.getVersion\"}\0")
            .unwrap();
        assert_eq!(read_message(&mut client)["result"]["product"], "Tangent");
        assert_eq!(ui.lock().unwrap().grants.len(), 1);
        remove_endpoint(&dir, &socket);
    }

    #[test]
    fn a_long_user_data_dir_still_gets_an_endpoint() {
        // The test launcher's user-data dirs, a long home or a custom
        // --user-data-dir: the published path does not fit in sun_path.
        let root = short_temp_dir();
        let dir = root.join("x".repeat(100));
        let paths = Paths::in_user_data(&dir);
        let link = paths.socket.clone();
        assert!(link.as_os_str().len() > MAX_SOCKET_PATH);
        let (effects_tx, _effects) = mpsc::channel();
        let server = start(
            paths,
            config(&dir),
            Box::new(RecordingHost(Mutex::new(effects_tx))),
            Arc::new(|_| false),
        )
        .expect("a long user-data dir still gets an endpoint");

        let socket = socket_target(&link);
        assert_ne!(socket, link, "the published path is a link to the socket");
        assert!(
            socket.as_os_str().len() <= MAX_SOCKET_PATH,
            "{}",
            socket.display()
        );
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        let meta = std::fs::symlink_metadata(&socket).unwrap();
        assert!(meta.file_type().is_socket());
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let socket_dir = std::fs::symlink_metadata(socket.parent().unwrap()).unwrap();
        assert_eq!(socket_dir.permissions().mode() & 0o777, 0o700);
        assert_eq!(socket_dir.uid(), unsafe { libc::getuid() });

        let mut client = UnixStream::connect(&socket).unwrap();
        client
            .write_all(b"{\"id\":1,\"method\":\"Browser.getVersion\"}\0")
            .unwrap();
        let ui = server.ui();
        let prompted = (0..500).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            !ui.lock().unwrap().prompts.is_empty()
        });
        assert!(prompted, "the client reached the endpoint");
        std::fs::remove_dir_all(root).unwrap();
        let _ = std::fs::remove_file(&socket);
        let _ = std::fs::remove_dir(socket.parent().unwrap());
    }

    #[test]
    fn a_restart_replaces_the_link_and_removes_what_the_last_run_made() {
        let root = short_temp_dir();
        let link = Paths::in_user_data(&root).socket;
        let first = bind(&link).unwrap();
        let old = socket_target(&link);
        drop(first);
        let _second = bind(&link).unwrap();
        let new = socket_target(&link);
        assert_ne!(old, new);
        assert!(
            !old.parent().unwrap().exists(),
            "the last run's directory is removed"
        );
        assert!(UnixStream::connect(&new).is_ok());
        std::fs::remove_file(&new).unwrap();
        std::fs::remove_dir(new.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_that_is_not_the_link_is_left_alone() {
        let root = short_temp_dir();
        let link = Paths::in_user_data(&root).socket;
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(&link, b"not ours").unwrap();
        assert!(matches!(bind(&link), Err(StartError::Io(..))));
        assert_eq!(std::fs::read(&link).unwrap(), b"not ours");
        // A link to somewhere this code did not make is replaced, but the
        // place it names is not touched.
        std::fs::remove_file(&link).unwrap();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(elsewhere.join(SOCKET_NAME), &link).unwrap();
        let _listener = bind(&link).unwrap();
        assert!(elsewhere.is_dir());
        let socket = socket_target(&link);
        std::fs::remove_file(&socket).unwrap();
        std::fs::remove_dir(socket.parent().unwrap()).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
}
