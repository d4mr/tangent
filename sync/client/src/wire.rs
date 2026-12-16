//! Sections 2 and 7: what goes over the network.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use zeroize::Zeroize;

/// Exactly `N` bytes, written as base64url.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Zeroize)]
pub struct Bytes<const N: usize>(pub [u8; N]);

/// Any number of bytes, written as base64url.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Blob(pub Vec<u8>);

impl<const N: usize> Bytes<N> {
    pub fn text(&self) -> String {
        BASE64.encode(self.0)
    }

    pub fn hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }
}

impl<const N: usize> std::fmt::Debug for Bytes<N> {
    // Many of these are secrets, so logs never show them.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{N} bytes")
    }
}

impl std::fmt::Debug for Blob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

impl<const N: usize> Serialize for Bytes<N> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.text())
    }
}

impl<'de, const N: usize> Deserialize<'de> for Bytes<N> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let bytes = Blob::deserialize(d)?.0;
        let n = bytes.len();
        Ok(Self(bytes.try_into().map_err(|_| D::Error::custom(format!("{n} bytes instead of {N}")))?))
    }
}

impl Serialize for Blob {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&BASE64.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Blob {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(d)?;
        BASE64.decode(text.as_bytes()).map(Blob).map_err(|_| D::Error::custom("not base64url"))
    }
}

/// A record as the server sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub id: Bytes<16>,
    pub days: u16,
    pub sealed: Blob,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Upload {
    pub n: u64,
    /// When the server stored it.
    pub at: i64,
    pub records: Vec<Record>,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub store: Bytes<16>,
    pub key: u32,
    /// When this store became the current one. What was before it can't be brought back.
    pub since: i64,
    pub last: u64,
    pub now: i64,
    pub more: bool,
    pub uploads: Vec<Upload>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The network. `Err` means no answer arrived, so the call may or may not have happened.
///
/// Every call has the header `Sync-App` with the app's name and version, such as `Tangent/1.2.0`, and `Authorization: Bearer <credential>` if there
/// is one.
pub trait Transport {
    fn call(&self, method: &str, path: &str, credential: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoAnswer;

#[derive(Debug, PartialEq)]
pub enum Error {
    /// No answer, or a server in trouble. Try again later. The number is how many seconds the server asked for.
    Later(Option<u64>),
    /// This device was signed out. Ask for the password and keep everything.
    SignedOut,
    /// The server doesn't let this version of the app sync any more (9.4). Ask for an update and keep everything.
    Stopped,
    /// Something the person typed is wrong.
    WrongProof,
    /// The password is right. A code was sent to the account's address.
    CodeNeeded,
    /// The address doesn't accept the server's emails at the moment, so the code can't arrive. Ask to check the address, or to try again tomorrow.
    Undeliverable,
    /// Not before this time.
    MustWait(i64),
    Behind,
    StoreChanged,
    /// The address can't be used.
    Taken,
    Full,
    /// The password settings the server named are too weak to be safe.
    WeakSettings,
    /// The answer doesn't follow the protocol, or doesn't open.
    Broken(&'static str),
    /// Something that this device remembers can't be read. Nothing was changed. The next sync takes it from the account again, so try again after that.
    Unreadable,
    /// A record can't hold this. The account keeps what it has, and this is a lost edit (5.4).
    TooLarge,
    /// The device's own database failed.
    Local(String),
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Local(e.to_string())
    }
}

pub fn call<T: DeserializeOwned>(
    to: &dyn Transport,
    method: &str,
    path: &str,
    credential: Option<&str>,
    body: Option<&Value>,
) -> Result<T, Error> {
    let body = body.map(|b| serde_json::to_vec(b).expect("JSON values always serialise"));
    let answer = to.call(method, path, credential, body.as_deref()).map_err(|_| Error::Later(None))?;
    if answer.status == 200 {
        return serde_json::from_slice(&answer.body).map_err(|_| Error::Broken("an answer isn't what the protocol says"));
    }
    let refusal: Value = serde_json::from_slice(&answer.body).unwrap_or_default();
    // Without a reason it isn't from the server but from something in between, such as a proxy, a Wi-Fi sign-in page or the server's host.
    let Some(reason) = refusal["error"].as_str() else { return Err(Error::Later(None)) };
    Err(match (answer.status, reason) {
        (401, "signed_out") => Error::SignedOut,
        (403, "code_needed") => Error::CodeNeeded,
        (403, "update_needed") => Error::Stopped,
        (403, "must_wait") => Error::MustWait(refusal["until"].as_i64().unwrap_or(0)),
        (403, "wrong_proof") => Error::WrongProof,
        (409, "behind") => Error::Behind,
        (409, "store_changed") => Error::StoreChanged,
        (409, "taken") => Error::Taken,
        (413, "full") => Error::Full,
        (422, "undeliverable") => Error::Undeliverable,
        (429, _) => Error::Later(refusal["seconds"].as_u64()),
        (500.., _) => Error::Later(None),
        _ => Error::Broken("the server refused a call"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Says(u16, &'static str);

    impl Transport for Says {
        fn call(&self, _: &str, _: &str, _: Option<&str>, _: Option<&[u8]>) -> Result<Answer, NoAnswer> {
            Ok(Answer { status: self.0, body: self.1.into() })
        }
    }

    /// Only the server can sign a device out or refuse a password, not a proxy or a Wi-Fi sign-in page.
    #[test]
    fn only_the_server_refuses() {
        let ask = |status, body| call::<Value>(&Says(status, body), "GET", "/v1/records", None, None).unwrap_err();
        for status in [301, 302, 400, 401, 403, 404, 407, 409, 413, 429, 500, 502, 503, 520, 522, 530] {
            for body in ["", "error code: 1015", "<html>Sign in to the Wi-Fi</html>", "[]", r#"{"error": {"code": 10000}}"#, r#"{"errors": []}"#] {
                assert!(matches!(ask(status, body), Error::Later(None)), "{status} {body}");
            }
        }
        assert!(matches!(ask(401, r#"{"error": "signed_out", "message": ""}"#), Error::SignedOut));
        assert!(matches!(ask(403, r#"{"error": "wrong_proof", "message": ""}"#), Error::WrongProof));
        assert!(matches!(ask(422, r#"{"error": "undeliverable"}"#), Error::Undeliverable));
        assert!(matches!(ask(429, r#"{"error": "slow_down", "seconds": 40}"#), Error::Later(Some(40))));
        assert!(matches!(ask(503, r#"{"error": "unavailable"}"#), Error::Later(None)));
    }
}
