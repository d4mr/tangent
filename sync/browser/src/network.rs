//! One pinned origin. HTTP and socket handshakes never follow redirects.
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tangent_sync::live::{Line, News, Socket, State};
use tangent_sync::wire::{Answer, NoAnswer};
use tangent_sync::{Host, Transport};
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

/// A slow connection may take minutes for 1 MiB, so only silence counts, not
/// the time for a whole call. What is sent first waits in the system's buffer,
/// so the silence can last longer than one write.
struct Patience {
    connecting: Duration,
    silence: Duration,
    call: Duration,
}
const PATIENCE: Patience = Patience {
    connecting: Duration::from_secs(20),
    silence: Duration::from_secs(60),
    call: Duration::from_secs(900),
};
/// For each address of the server. One of them can be unreachable, such as
/// IPv6 on a network that only claims to have it.
const PER_ADDRESS: Duration = Duration::from_secs(5);
pub const VERSION: &str = include_str!("../../../TANGENT_VERSION");

pub struct Network {
    origin: String,
    /// Keeps connections for the next call.
    agent: Mutex<ureq::Agent>,
    pub state: Mutex<State>,
    pub changed: OnceLock<extern "C" fn()>,
}

/// What `Sync-App` says. It's also the user agent, because a host's firewall
/// can refuse calls without one.
fn app() -> String {
    format!("Tangent/{}", VERSION.trim())
}

impl Network {
    pub fn new(origin: &str) -> Self {
        Self::with(origin, PATIENCE)
    }

    fn with(origin: &str, patience: Patience) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .user_agent(app())
            .max_redirects(0)
            .timeout_resolve(Some(patience.connecting))
            .timeout_connect(Some(patience.connecting))
            .timeout_per_read(Some(patience.silence))
            .timeout_per_write(Some(patience.silence))
            .timeout_global(Some(patience.call))
            // When the Mac wakes or changes network, an idle connection can be
            // dead without a sign, and a call on it waits for all of `silence`.
            // Pages that are fetched one after the other still share one.
            .max_idle_age(Duration::from_secs(1))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            origin: origin.into(),
            agent: Mutex::new(agent),
            state: Mutex::new(State::Syncing),
            changed: OnceLock::new(),
        }
    }
}

impl Transport for Network {
    fn call(
        &self,
        method: &str,
        path: &str,
        credential: Option<&str>,
        body: Option<&[u8]>,
    ) -> Result<Answer, NoAnswer> {
        self.ask(method, path, credential, body, &|| true)
    }
}

impl Network {
    /// Calls `heard` whenever a part of the answer arrives, and ends when nobody wants the rest.
    fn ask(
        &self,
        method: &str,
        path: &str,
        credential: Option<&str>,
        body: Option<&[u8]>,
        heard: &dyn Fn() -> bool,
    ) -> Result<Answer, NoAnswer> {
        let agent = self.agent.lock().unwrap().clone();
        let url = format!("{}{path}", self.origin);
        let app = app();
        let auth = credential.map(|c| format!("Bearer {c}"));
        let result = match method {
            "GET" => auth
                .iter()
                .fold(agent.get(url).header("Sync-App", &app), |r, a| {
                    r.header("Authorization", a)
                })
                .call(),
            "POST" => auth
                .iter()
                .fold(agent.post(url).header("Sync-App", &app), |r, a| {
                    r.header("Authorization", a)
                })
                .content_type("application/json")
                .send(body.unwrap_or(b"{}")),
            _ => return Err(NoAnswer),
        };
        let mut response = result.map_err(|_| NoAnswer)?;
        let status = response.status().as_u16();
        let mut reader = response
            .body_mut()
            .with_config()
            .limit(16 << 20)
            .reader();
        let (mut body, mut part) = (Vec::new(), vec![0; 64 << 10]);
        loop {
            if !heard() {
                return Err(NoAnswer);
            }
            match reader.read(&mut part).map_err(|_| NoAnswer)? {
                0 => return Ok(Answer { status, body }),
                n => body.extend_from_slice(&part[..n]),
            }
        }
    }
}

/// The thread of the socket sleeps until the server sends something or this
/// end does. A byte wakes it, and so does dropping this.
struct Wire(mpsc::SyncSender<String>, UnixStream);
impl Socket for Wire {
    fn send(&mut self, text: &str) {
        if self.0.try_send(text.into()).is_ok() {
            let _ = self.1.write(&[0]);
        }
    }
}

fn pump(
    url: String,
    credential: String,
    line: &Line,
    outgoing: mpsc::Receiver<String>,
    woken: UnixStream,
) -> Option<()> {
    if !line.is_open() {
        return None;
    }
    let mut request = url.into_client_request().ok()?;
    let host = request.uri().host()?;
    let port = request.uri().port_u16().unwrap_or(443);
    let stream = (host, port)
        .to_socket_addrs()
        .ok()?
        .take(4)
        .take_while(|_| line.is_open())
        .find_map(|addr| TcpStream::connect_timeout(&addr, PER_ADDRESS).ok())?;
    stream.set_read_timeout(Some(PATIENCE.connecting)).ok()?;
    stream.set_write_timeout(Some(PATIENCE.connecting)).ok()?;
    let timer = stream.try_clone().ok()?;
    let protocols = format!("tangent-sync-1, {credential}");
    let headers = request.headers_mut();
    headers.insert("Sec-WebSocket-Protocol", protocols.parse().ok()?);
    headers.insert("User-Agent", app().parse().ok()?);
    let config = tungstenite::protocol::WebSocketConfig::default().max_message_size(Some(2 << 20));
    if !line.is_open() {
        return None;
    }
    let (ws, reply) =
        tungstenite::client_tls_with_config(request, stream, Some(config), None).ok()?;
    if reply.headers().get("Sec-WebSocket-Protocol")? != "tangent-sync-1" {
        return None;
    }
    timer
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    line.opened();
    relay(ws, &timer, outgoing, woken, || line.is_open(), |text| line.received(text))
}

/// Until either end closes. The socket has a short read timeout.
fn relay<S: Read + Write>(
    mut ws: WebSocket<S>,
    socket: &TcpStream,
    outgoing: mpsc::Receiver<String>,
    mut woken: UnixStream,
    is_open: impl Fn() -> bool,
    received: impl Fn(Vec<u8>),
) -> Option<()> {
    loop {
        if !is_open() {
            return None;
        }
        match outgoing.try_recv() {
            Ok(text) => ws.send(Message::text(text)).ok()?,
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        match ws.read() {
            // Devices fetches the roster on demand. There is no cache to invalidate.
            Ok(Message::Text(text)) if text == "devices" => {}
            Ok(Message::Text(text)) => received(text.as_bytes().to_vec()),
            Ok(Message::Close(_)) => return None,
            // Nothing is left in any buffer above the socket either.
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                if wait_for(socket, &woken) {
                    let _ = woken.read(&mut [0; 16]);
                }
            }
            Err(_) => return None,
            _ => {}
        }
    }
}

/// Sleeps until one of them can be read. True if it's the second.
fn wait_for(socket: &TcpStream, woken: &UnixStream) -> bool {
    let entry = |fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let mut both = [entry(socket.as_raw_fd()), entry(woken.as_raw_fd())];
    unsafe { libc::poll(both.as_mut_ptr(), 2, -1) };
    both[1].revents != 0
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

/// No descriptor was left for one.
struct Closed;
impl Socket for Closed {
    fn send(&mut self, _: &str) {}
}

impl Host for Network {
    fn now(&self) -> i64 {
        now()
    }

    fn connect(&self, credential: &str, line: Line) -> Box<dyn Socket> {
        let (send, receive) = mpsc::sync_channel(1);
        let Ok((wake, woken)) = UnixStream::pair() else {
            line.closed();
            return Box::new(Closed);
        };
        let url = format!("{}/v1/socket", self.origin.replacen("http", "ws", 1));
        let credential = credential.to_owned();
        std::thread::spawn(move || {
            pump(url, credential, &line, receive, woken);
            line.closed();
        });
        Box::new(Wire(send, wake))
    }

    fn tell(&self, news: News) {
        if let News::State(state) = news {
            *self.state.lock().unwrap() = state;
            if let Some(changed) = self.changed.get() {
                changed();
            }
        }
    }

    fn reconnect(&self) {
        let mut agent = self.agent.lock().unwrap();
        let config = agent.config().clone();
        *agent = ureq::Agent::new_with_config(config);
    }

    fn call_aloud(
        &self,
        method: &str,
        path: &str,
        credential: Option<&str>,
        body: Option<&[u8]>,
        heard: &dyn Fn() -> bool,
    ) -> Result<Answer, NoAnswer> {
        self.ask(method, path, credential, body, heard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::time::Instant;

    struct Counted(TcpStream, mpsc::Sender<()>);
    impl Read for Counted {
        fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.1.send(());
            self.0.read(to)
        }
    }
    impl Write for Counted {
        fn write(&mut self, from: &[u8]) -> std::io::Result<usize> {
            self.0.write(from)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    #[test]
    fn a_quiet_socket_sleeps_and_both_ends_wake_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let mut server = WebSocket::from_raw_socket(
            listener.accept().unwrap().0, tungstenite::protocol::Role::Server, None);
        let (reads, read) = mpsc::channel();
        let (texts, text) = mpsc::channel();
        let (send, outgoing) = mpsc::sync_channel(1);
        let (wake, woken) = UnixStream::pair().unwrap();
        let mut wire = Wire(send, wake);
        let thread = std::thread::spawn(move || {
            let ws = WebSocket::from_raw_socket(
                Counted(stream.try_clone().unwrap(), reads), tungstenite::protocol::Role::Client, None);
            relay(ws, &stream, outgoing, woken, || true, |text| texts.send(text).unwrap())
        });
        let soon = Duration::from_secs(1);
        for _ in 0..2 {
            std::thread::sleep(Duration::from_secs(3));
            // One that times out, and then none.
            assert!(read.try_iter().count() <= 2);
            // Two at once, so that the second waits in a buffer of ours.
            server.write(Message::text("a")).unwrap();
            server.write(Message::text("b")).unwrap();
            server.flush().unwrap();
            for expected in [b"a", b"b"] {
                assert_eq!(text.recv_timeout(soon).unwrap(), expected);
            }
            std::thread::sleep(soon);
            let start = Instant::now();
            wire.send("ping");
            assert_eq!(server.read().unwrap(), Message::text("ping"));
            assert!(start.elapsed() < Duration::from_millis(300));
            std::thread::sleep(soon);
            read.try_iter().count();
        }
        let start = Instant::now();
        drop(wire);
        thread.join().unwrap();
        assert!(start.elapsed() < Duration::from_millis(300));
    }

    /// Answers one call with a byte every 100 ms, and stops after `bytes`.
    fn slow_server(bytes: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 12\r\n\r\n");
            for _ in 0..bytes {
                std::thread::sleep(Duration::from_millis(100));
                let _ = stream.write_all(b"x");
            }
            std::thread::sleep(Duration::from_secs(5));
        });
        origin
    }

    #[test]
    fn only_silence_ends_a_call() {
        let call = |bytes, call| {
            let patience = Patience {
                connecting: Duration::from_secs(1),
                silence: Duration::from_millis(600),
                call: Duration::from_millis(call),
            };
            let start = Instant::now();
            let network = Network::with(&slow_server(bytes), patience);
            let answer = network.call("GET", "/", None, None).map(|a| a.body.len());
            (answer.ok(), start.elapsed())
        };
        let (answer, time) = call(12, 10_000);
        assert_eq!(answer, Some(12));
        assert!(time > Duration::from_millis(1100), "slower than the silence");
        let (answer, time) = call(3, 10_000);
        assert_eq!(answer, None);
        assert!(time < Duration::from_secs(3), "{time:?}");
        let (answer, _) = call(12, 500);
        assert_eq!(answer, None, "a call still ends at some time");
    }

    /// How many connections a server got, and how many of them, from the first
    /// on, are lost: they stay open and nobody answers.
    #[derive(Default)]
    struct Connections {
        all: AtomicUsize,
        lost: AtomicUsize,
    }

    fn counting_server() -> (String, Arc<Connections>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let connections = Arc::new(Connections::default());
        let counted = connections.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let connections = counted.clone();
                let number = connections.all.fetch_add(1, SeqCst);
                std::thread::spawn(move || {
                    while let Ok(1..) = stream.read(&mut [0; 4096]) {
                        if number >= connections.lost.load(SeqCst) {
                            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 1\r\n\r\nx");
                        }
                    }
                });
            }
        });
        (origin, connections)
    }

    #[test]
    fn a_call_after_a_rest_does_not_use_a_lost_connection() {
        let (origin, connections) = counting_server();
        let patience = Patience {
            connecting: Duration::from_secs(1),
            silence: Duration::from_secs(2),
            call: Duration::from_secs(10),
        };
        let network = Network::with(&origin, patience);
        let status = || network.call("GET", "/", None, None).map(|a| a.status).ok();
        assert_eq!((status(), status()), (Some(200), Some(200)));
        assert_eq!(connections.all.load(SeqCst), 1, "calls in a row share one");

        connections.lost.store(1, SeqCst);
        std::thread::sleep(Duration::from_millis(1200));
        let start = Instant::now();
        assert_eq!(status(), Some(200), "after {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(connections.all.load(SeqCst), 2);
    }

    #[test]
    fn a_wake_leaves_a_connection_that_was_just_used() {
        let (origin, connections) = counting_server();
        let patience = Patience {
            connecting: Duration::from_secs(60),
            silence: Duration::from_secs(20),
            call: Duration::from_secs(60),
        };
        let network = Network::with(&origin, patience);
        let status = || network.call("GET", "/", None, None).map(|a| a.status).ok();
        assert_eq!(status(), Some(200));
        connections.lost.store(1, SeqCst);
        network.reconnect();
        assert_eq!(status(), Some(200));
    }

    #[test]
    fn a_call_tells_how_it_goes() {
        let heard = std::cell::Cell::new(0);
        let network = Network::new(&slow_server(12));
        let answer = network.call_aloud("GET", "/", None, None, &|| {
            heard.set(heard.get() + 1);
            true
        });
        assert_eq!(answer.unwrap().body.len(), 12);
        assert!(heard.get() > 2, "the first bytes, the last and some between");
        assert!(network.call_aloud("GET", "/", None, None, &|| false).is_err(), "nobody wants it");
    }
}
