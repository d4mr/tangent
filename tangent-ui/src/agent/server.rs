//! The endpoint's threads and socket.
//!
//! One core thread owns the [`Endpoint`] and every decision. An accept
//! thread identifies each peer; a reader and a writer thread per connection
//! move bytes. Nothing here runs on the UI thread, and the core is behind its
//! own unwind boundary: a panic on hostile input resets the endpoint (every
//! client disconnected, every attach detached) instead of stopping event
//! processing in any window.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;

use super::endpoint::{Config, ConnId, Effect, Endpoint, Input, Output, PairingPrompt, PromptId};
use super::pairing::{Grant, HostIdentity, PairingStore};
use super::peer;
use super::wire::{self, Decoder};

/// Messages queued for one slow client before it is disconnected rather
/// than letting it hold the endpoint's memory.
pub const WRITE_QUEUE: usize = 4096;

/// `sockaddr_un.sun_path` on macOS.
pub const MAX_SOCKET_PATH: usize = 103;

/// Effects C++ executes on the UI thread. Implementations must be callable
/// from the endpoint's core thread and post the work to the UI thread.
pub trait Host: Send + 'static {
    fn effect(&self, effect: Effect);
}

/// What the chrome shows: prompts waiting for the user, and the grants
/// settings lists. Updated by the core thread, read by the UI.
#[derive(Default)]
pub struct UiState {
    pub prompts: Vec<PairingPrompt>,
    pub grants: Vec<Grant>,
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
    SocketPathTooLong(PathBuf),
    Io(PathBuf, std::io::Error),
    Store(String),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SocketPathTooLong(p) => write!(
                f,
                "agent socket path {} is longer than {MAX_SOCKET_PATH} bytes; use a shorter user data directory",
                p.display()
            ),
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
    let store = PairingStore::load(paths.store.clone()).map_err(|e| StartError::Store(e.to_string()))?;
    let listener = bind(&paths.socket)?;
    let (tx, rx) = mpsc::channel();
    let ui = Arc::new(Mutex::new(UiState {
        prompts: Vec::new(),
        grants: store.grants().to_vec(),
    }));
    let conns: Conns = Arc::new(Mutex::new(HashMap::new()));

    let core = {
        let ui = ui.clone();
        let conns = conns.clone();
        let store_path = paths.store.clone();
        let reset_config = config.clone();
        move || core_loop(rx, Endpoint::new(config, store), reset_config, store_path, host, ui, conns)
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

fn bind(path: &Path) -> Result<UnixListener, StartError> {
    if path.as_os_str().len() > MAX_SOCKET_PATH {
        return Err(StartError::SocketPathTooLong(path.to_path_buf()));
    }
    let io = |e| StartError::Io(path.to_path_buf(), e);
    let dir = path.parent().expect("socket path has a parent");
    std::fs::create_dir_all(dir).map_err(io)?;
    {
        use std::os::unix::fs::PermissionsExt;
        // The directory is owner-only before the socket exists, so there
        // is no window in which another user can connect.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(io)?;
    }
    // A socket left by a previous run is removed; anything else at the path
    // is not ours to delete.
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        use std::os::unix::fs::FileTypeExt;
        if !meta.file_type().is_socket() {
            return Err(io(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "a non-socket file is in the way",
            )));
        }
        std::fs::remove_file(path).map_err(io)?;
    }
    let listener = UnixListener::bind(path).map_err(io)?;
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
    }
    Ok(listener)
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
        conns.lock().unwrap_or_else(|p| p.into_inner()).insert(conn, Conn {
            writer: writer_tx,
            stream: control,
        });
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
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| endpoint.handle(input)));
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
            if let Some(c) = conns.lock().unwrap_or_else(|p| p.into_inner()).remove(&conn) {
                // Dropping the writer lets queued bytes (the error that
                // explains the close) drain before the writer shuts down.
                drop(c.writer);
                let _ = c.stream.shutdown(std::net::Shutdown::Read);
            }
        }
        Output::Host(effect) => host.effect(effect),
        Output::Prompt(prompt) => ui.lock().unwrap_or_else(|p| p.into_inner()).prompts.push(prompt),
        Output::PromptDone(id) => remove_prompt(ui, id),
        Output::Grants => {
            ui.lock().unwrap_or_else(|p| p.into_inner()).grants = endpoint.grants().to_vec();
        }
        Output::Log(line) => log::warn!("{line}"),
    }
}

fn remove_prompt(ui: &Mutex<UiState>, id: PromptId) {
    ui.lock().unwrap_or_else(|p| p.into_inner()).prompts.retain(|p| p.prompt != id);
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
        let dir = PathBuf::from(format!("/tmp/tga-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        std::fs::create_dir_all(&dir).unwrap();
        dir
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
        assert_eq!(std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777, 0o600);

        let mut client = UnixStream::connect(&socket).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.write_all(b"{\"id\":1,\"method\":\"Browser.getVersion\"}\0").unwrap();
        let ui = server.ui();
        let prompt = (0..500)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                ui.lock().unwrap().prompts.first().cloned()
            })
            .expect("a prompt appears");
        server.input(Input::PairingDecision { prompt: prompt.prompt, profile: None, sealed: false });
        let refusal = read_message(&mut client);
        assert!(refusal["error"]["message"].as_str().unwrap().contains("declined"), "{refusal}");
        assert!(ui.lock().unwrap().prompts.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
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
        let mut client = UnixStream::connect(&socket).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let ui = server.ui();
        let prompt = (0..500)
            .find_map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                ui.lock().unwrap().prompts.first().cloned()
            })
            .expect("a prompt appears");
        server.input(Input::PairingDecision { prompt: prompt.prompt, profile: Some("p".into()), sealed: false });
        client.write_all(b"\xff\xfe not json\0").unwrap();
        assert_eq!(read_message(&mut client)["error"]["code"], json!(wire::PARSE_ERROR));
        client.write_all(b"{\"id\":2,\"method\":\"Browser.getVersion\"}\0").unwrap();
        assert_eq!(read_message(&mut client)["result"]["product"], "Tangent");
        assert_eq!(ui.lock().unwrap().grants.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn socket_paths_that_do_not_fit_are_refused_explicitly() {
        let long = PathBuf::from(format!("/tmp/{}/endpoint.sock", "x".repeat(120)));
        assert!(matches!(bind(&long), Err(StartError::SocketPathTooLong(_))));
    }
}
