//! One pinned origin. HTTP and socket handshakes never follow redirects.
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tangent_sync::live::{Line, News, Socket, State};
use tangent_sync::wire::{Answer, NoAnswer};
use tangent_sync::{Host, Transport};
use tungstenite::{Message, client::IntoClientRequest};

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
    agent: ureq::Agent,
    pub state: Mutex<State>,
    pub changed: Arc<OnceLock<extern "C" fn()>>,
    pub roster_dirty: Arc<AtomicBool>,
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
            changed: Arc::default(),
            roster_dirty: Arc::new(AtomicBool::new(true)),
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
            "GET" => auth
                .iter()
                .fold(self.agent.get(url).header("Sync-App", &app), |r, a| {
                    r.header("Authorization", a)
                })
                .call(),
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
            .limit(16 << 20)
            .read_to_vec()
            .map_err(|_| NoAnswer)?;
        Ok(Answer {
            status: response.status().as_u16(),
            body,
        })
    }
}

struct Wire(mpsc::SyncSender<String>);
impl Socket for Wire {
    fn send(&mut self, text: &str) {
        let _ = self.0.try_send(text.into());
    }
}

fn pump(
    url: String,
    credential: String,
    line: &Line,
    outgoing: mpsc::Receiver<String>,
    roster_changed: impl Fn(),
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
    let (mut ws, reply) =
        tungstenite::client_tls_with_config(request, stream, Some(config), None).ok()?;
    if reply.headers().get("Sec-WebSocket-Protocol")? != "tangent-sync-1" {
        return None;
    }
    timer
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    line.opened();
    roster_changed();
    loop {
        if !line.is_open() {
            return None;
        }
        match outgoing.try_recv() {
            Ok(text) => ws.send(Message::text(text)).ok()?,
            Err(mpsc::TryRecvError::Disconnected) => return None,
            Err(mpsc::TryRecvError::Empty) => {}
        }
        match ws.read() {
            Ok(Message::Text(text)) if text == "devices" => roster_changed(),
            Ok(Message::Text(text)) => line.received(text.as_bytes().to_vec()),
            Ok(Message::Close(_)) => return None,
            Err(tungstenite::Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return None,
            _ => {}
        }
    }
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl Host for Network {
    fn now(&self) -> i64 {
        now()
    }

    fn connect(&self, credential: &str, line: Line) -> Box<dyn Socket> {
        let (send, receive) = mpsc::sync_channel(1);
        let url = format!("{}/v1/socket", self.origin.replacen("http", "ws", 1));
        let credential = credential.to_owned();
        let dirty = self.roster_dirty.clone();
        let changed = self.changed.clone();
        std::thread::spawn(move || {
            pump(url, credential, &line, receive, || {
                dirty.store(true, Ordering::Release);
                if let Some(changed) = changed.get() {
                    changed();
                }
            });
            line.closed();
        });
        Box::new(Wire(send))
    }

    fn tell(&self, news: News) {
        if let News::State(state) = news {
            *self.state.lock().unwrap() = state;
        }
        // Socket deliveries need not cause any change in connection state.
        if let Some(changed) = self.changed.get() {
            changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Instant;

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
}
