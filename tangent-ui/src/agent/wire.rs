//! Framing and parsing of the agent socket.
//!
//! The socket speaks Chromium's `--remote-debugging-pipe` framing: each
//! message is one JSON object followed by a NUL byte. Puppeteer's and
//! Playwright's pipe transports speak it unchanged. Everything that arrives
//! here is hostile: sizes are capped, shapes are checked, and a
//! malformed message gets an error, never a panic.

use serde_json::{Map, Value};

/// The largest client message accepted. Commands carry scripts and HTML
/// (`Page.setDocumentContent`, `DOM.setOuterHTML`); 16 MiB bounds those
/// without letting one client grow the endpoint's memory without limit.
pub const MAX_INBOUND_FRAME: usize = 16 * 1024 * 1024;

/// CDP method names are `Domain.method`; the longest in the pinned protocol
/// is under 64 bytes.
pub const MAX_METHOD_LEN: usize = 128;
pub const MAX_SESSION_ID_LEN: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub enum FrameError {
    /// A frame grew past [`MAX_INBOUND_FRAME`] without a terminator. The
    /// connection cannot be resynchronised safely and is closed.
    TooLarge,
}

/// Splits a byte stream into NUL-terminated frames.
#[derive(Default)]
pub struct Decoder {
    buf: Vec<u8>,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes; returns every complete frame (without its NUL).
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        let mut frames = Vec::new();
        let mut rest = bytes;
        while let Some(nul) = rest.iter().position(|b| *b == 0) {
            if self.buf.len() + nul > MAX_INBOUND_FRAME {
                return Err(FrameError::TooLarge);
            }
            self.buf.extend_from_slice(&rest[..nul]);
            frames.push(std::mem::take(&mut self.buf));
            rest = &rest[nul + 1..];
        }
        if self.buf.len() + rest.len() > MAX_INBOUND_FRAME {
            return Err(FrameError::TooLarge);
        }
        self.buf.extend_from_slice(rest);
        Ok(frames)
    }
}

/// One command from a client.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub id: u64,
    pub method: String,
    pub params: Map<String, Value>,
    pub session_id: Option<String>,
}

/// Why a frame is not a command. `id` is set when the frame named one, so
/// the error can be answered against it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    pub id: Option<u64>,
    pub code: i64,
    pub message: &'static str,
}

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const SERVER_ERROR: i64 = -32000;

pub fn parse_command(frame: &[u8]) -> Result<Command, ParseError> {
    let fail = |id, code, message| Err(ParseError { id, code, message });
    let Ok(value) = serde_json::from_slice::<Value>(frame) else {
        return fail(None, PARSE_ERROR, "Message must be a valid JSON object");
    };
    let Value::Object(mut object) = value else {
        return fail(None, INVALID_REQUEST, "Message must be an object");
    };
    let Some(id) = object.get("id").and_then(Value::as_u64) else {
        return fail(
            None,
            INVALID_REQUEST,
            "Message must have a non-negative integer 'id'",
        );
    };
    let method = match object.remove("method") {
        Some(Value::String(m)) if !m.is_empty() && m.len() <= MAX_METHOD_LEN => m,
        _ => {
            return fail(
                Some(id),
                INVALID_REQUEST,
                "Message must have a string 'method'",
            );
        }
    };
    let params = match object.remove("params") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(p)) => p,
        Some(_) => return fail(Some(id), INVALID_REQUEST, "'params' must be an object"),
    };
    let session_id = match object.remove("sessionId") {
        None => None,
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_SESSION_ID_LEN => Some(s),
        Some(_) => return fail(Some(id), INVALID_REQUEST, "'sessionId' must be a string"),
    };
    Ok(Command {
        id,
        method,
        params,
        session_id,
    })
}

/// Serialize one outgoing message with its NUL terminator.
pub fn encode(message: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(message).unwrap_or_else(|_| b"{}".to_vec());
    bytes.push(0);
    bytes
}

pub fn result(id: u64, session_id: Option<&str>, result: Value) -> Value {
    with_session(
        serde_json::json!({ "id": id, "result": result }),
        session_id,
    )
}

pub fn error(id: Option<u64>, session_id: Option<&str>, code: i64, message: &str) -> Value {
    let mut out = serde_json::json!({ "error": { "code": code, "message": message } });
    if let Some(id) = id {
        out["id"] = Value::from(id);
    }
    with_session(out, session_id)
}

pub fn event(method: &str, params: Value, session_id: Option<&str>) -> Value {
    with_session(
        serde_json::json!({ "method": method, "params": params }),
        session_id,
    )
}

fn with_session(mut message: Value, session_id: Option<&str>) -> Value {
    if let Some(session) = session_id {
        message["sessionId"] = Value::String(session.to_string());
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_on_nul_across_reads() {
        let mut d = Decoder::new();
        assert!(d.push(b"{\"id\":1").unwrap().is_empty());
        let frames = d
            .push(b",\"method\":\"A.b\"}\0{\"id\":2,\"method\":\"C.d\"}\0{")
            .unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(parse_command(&frames[0]).unwrap().id, 1);
        assert_eq!(parse_command(&frames[1]).unwrap().method, "C.d");
        assert!(d.push(b"}").unwrap().is_empty());
    }

    #[test]
    fn oversized_frame_fails_without_buffering_it() {
        let mut d = Decoder::new();
        let chunk = vec![b'a'; MAX_INBOUND_FRAME];
        assert!(d.push(&chunk).unwrap().is_empty());
        assert_eq!(d.push(b"a"), Err(FrameError::TooLarge));
        let mut d = Decoder::new();
        let mut big = vec![b'a'; MAX_INBOUND_FRAME + 1];
        big.push(0);
        assert_eq!(d.push(&big), Err(FrameError::TooLarge));
    }

    #[test]
    fn malformed_commands_are_errors_with_their_id_when_known() {
        assert_eq!(parse_command(b"nope").unwrap_err().code, PARSE_ERROR);
        assert_eq!(parse_command(b"[1]").unwrap_err().id, None);
        assert_eq!(
            parse_command(b"{\"id\":-1,\"method\":\"A.b\"}")
                .unwrap_err()
                .id,
            None
        );
        assert_eq!(
            parse_command(b"{\"id\":1.5,\"method\":\"A.b\"}")
                .unwrap_err()
                .id,
            None
        );
        let e = parse_command(b"{\"id\":3,\"method\":7}").unwrap_err();
        assert_eq!((e.id, e.code), (Some(3), INVALID_REQUEST));
        let e = parse_command(b"{\"id\":3,\"method\":\"A.b\",\"params\":[]}").unwrap_err();
        assert_eq!(e.id, Some(3));
        let e = parse_command(b"{\"id\":3,\"method\":\"A.b\",\"sessionId\":5}").unwrap_err();
        assert_eq!(e.id, Some(3));
        let long = format!(
            "{{\"id\":3,\"method\":\"{}\"}}",
            "a".repeat(MAX_METHOD_LEN + 1)
        );
        assert_eq!(parse_command(long.as_bytes()).unwrap_err().id, Some(3));
    }

    #[test]
    fn well_formed_command_round_trips() {
        let c = parse_command(
            b"{\"id\":9,\"method\":\"Runtime.evaluate\",\"params\":{\"expression\":\"1\"},\"sessionId\":\"S\"}",
        )
        .unwrap();
        assert_eq!(c.session_id.as_deref(), Some("S"));
        assert_eq!(c.params["expression"], "1");
        let out = encode(&result(9, Some("S"), serde_json::json!({})));
        assert_eq!(*out.last().unwrap(), 0);
        assert!(!out[..out.len() - 1].contains(&0));
    }
}
