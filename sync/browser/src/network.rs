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
/// The most an answer can have, once unpacked.
const LIMIT: u64 = 16 << 20;
pub const VERSION: &str = include_str!("../../../TANGENT_VERSION");

pub struct Network {
    origin: String,
    agent: ureq::Agent,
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
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .user_agent(app())
            .accept_encoding("identity")
            .max_redirects(0)
            .timeout_resolve(Some(patience.connecting))
            .timeout_connect(Some(patience.connecting))
            .timeout_per_read(Some(patience.silence))
            .timeout_per_write(Some(patience.silence))
            .timeout_global(Some(patience.call))
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            origin: origin.into(),
            agent,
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
        let url = format!("{}{path}", self.origin);
        let app = app();
        let auth = credential.map(|c| format!("Bearer {c}"));
        let result = match method {
            "GET" => {
                let mut request = self.agent.get(url).header("Sync-App", &app);
                // Records arrive sealed. Any other answer can hold a secret,
                // and a compressed size can give one away.
                if path.starts_with("/v1/records") {
                    request = request.header("Accept-Encoding", "gzip");
                }
                auth.iter()
                    .fold(request, |r, a| r.header("Authorization", a))
                    .call()
            }
            "POST" => auth
                .iter()
                .fold(self.agent.post(url).header("Sync-App", &app), |r, a| {
                    r.header("Authorization", a)
                })
                .content_type("application/json")
                .send(body.unwrap_or(b"{}")),
            _ => return Err(NoAnswer),
        };
        let mut response = result.map_err(|_| NoAnswer)?;
        let body = response
            .body_mut()
            .with_config()
            .limit(LIMIT)
            .read_to_vec()
            .map_err(|_| NoAnswer)?;
        Ok(Answer {
            status: response.status().as_u16(),
            body,
        })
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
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

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(bytes).unwrap();
        packed.finish().unwrap()
    }

    /// Gives these answers in turn on a single connection, and what each call
    /// said it accepts.
    fn server(answers: Vec<(&'static str, Vec<u8>)>) -> (Network, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (accepts, accepted) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stream = BufReader::new(listener.accept().unwrap().0);
            for (encoding, body) in answers {
                let head: Vec<_> = stream.by_ref().lines().map_while(Result::ok)
                    .take_while(|line| !line.is_empty()).collect();
                let accept = head.iter().find_map(|line| line.strip_prefix("accept-encoding: "));
                accepts.send(accept.unwrap_or("nothing").into()).unwrap();
                let head = format!("HTTP/1.1 200 OK\r\ncontent-encoding: {encoding}\r\ncontent-length: {}\r\n\r\n", body.len());
                let _ = stream.get_mut().write_all(&[head.as_bytes(), &body].concat());
            }
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
        });
        let patience = Patience {
            connecting: Duration::from_secs(1),
            silence: Duration::from_secs(5),
            call: Duration::from_secs(20),
        };
        (Network::with(&origin, patience), accepted)
    }

    #[test]
    fn only_records_come_compressed_and_the_connection_stays() {
        let page = br#"{"id":"AAAA","days":0,"sealed":"BBBB"},"#.repeat(20_000);
        let calls = [
            ("GET", "/v1/records?after=0", "gzip"),
            ("GET", "/v1/records?after=9", "gzip"),
            ("GET", "/v1/account", "identity"),
            ("POST", "/v1/records", "identity"),
        ];
        let answers = calls.map(|(_, _, encoding)| {
            (encoding, if encoding == "gzip" { gzip(&page) } else { page.clone() })
        });
        let (network, accepted) = server(answers.into());
        for (method, path, encoding) in calls {
            let answer = network.call(method, path, Some("a.b.c"), None).unwrap();
            assert!(answer.body == page, "{method} {path}");
            assert_eq!(accepted.recv().unwrap(), encoding, "{method} {path}");
        }
    }

    #[test]
    fn a_compressed_answer_is_whole_and_within_the_limit_or_none() {
        let most = vec![b' '; LIMIT as usize];
        let packed = gzip(&most);
        let cut = packed[..packed.len() - 9].to_vec();
        for (body, expected) in [
            (packed, Some(most.len())),
            (gzip(&[&most[..], b" "].concat()), None),
            (cut, None),
        ] {
            let (network, _accepted) = server(vec![("gzip", body)]);
            let answer = network.call("GET", "/v1/records?after=0", None, None);
            assert_eq!(answer.ok().map(|a| a.body.len()), expected);
        }
    }
}
