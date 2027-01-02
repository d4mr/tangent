//! Section 6: the account. Each function is one thing a person can do.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::crypto::{Master, RecoveryKey, Stretch, Way, random};
use crate::wire::{Blob, Bytes, Error, Transport, call};

/// What a signed-in device keeps in the platform's secret store. The device part outlives signing out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub account: Bytes<16>,
    pub device: Device,
    pub master: Master,
    /// Earlier master keys, for old backups.
    pub old: Vec<Master>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: Bytes<16>,
    pub token: Bytes<32>,
    pub name: String,
}

impl Device {
    pub fn new(name: &str) -> Self {
        Self { id: Bytes(random()), token: Bytes(random()), name: name.into() }
    }
}

impl Session {
    pub fn credential(&self) -> String {
        format!("{}.{}.{}", self.account.text(), self.device.id.text(), self.device.token.text())
    }

    pub(crate) fn old_key(&self, number: u32) -> Option<&Master> {
        self.old.iter().find(|m| m.number == number)
    }

    pub(crate) fn with_new_master(&self) -> Session {
        let mut next = self.clone();
        next.old.push(std::mem::replace(&mut next.master, Master::new(self.master.number + 1)));
        next
    }

    pub(crate) fn sealed_old_keys(&self) -> Vec<OldKey> {
        let seal = |m: &Master| OldKey { key: m.number, sealed: self.master.keep_old(&self.account.0, m) };
        self.old.iter().map(seal).collect()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct OldKey {
    key: u32,
    sealed: Blob,
}

/// What the person has typed to show who they are. The password itself never leaves the device.
#[derive(Default, Clone)]
pub struct Proofs<'a> {
    pub password: Option<&'a str>,
    pub previous: Option<&'a str>,
    pub recovery: Option<RecoveryKey>,
    pub code: Option<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeakPassword {
    Short,
    Simple,
}

/// Why this can't be a new password, if it can't. The app also checks its list of leaked passwords.
pub fn check_new_password(password: &str) -> Result<(), WeakPassword> {
    let letters: Vec<char> = password.nfc().collect();
    if letters.len() < 15 {
        return Err(WeakPassword::Short);
    }
    // The same few letters again and again, or a run like 123456789.
    let repeats = (1..=letters.len() / 2).any(|n| letters.iter().zip(&letters[n..]).all(|(a, b)| a == b));
    let run = letters.windows(2).all(|w| (w[1] as i32 - w[0] as i32).abs() <= 1);
    if repeats || run { Err(WeakPassword::Simple) } else { Ok(()) }
}

#[derive(Deserialize)]
struct Salts {
    current: Stretch,
    previous: Stretch,
}

/// As long as a code works.
const KNOWN_FOR: Duration = Duration::from_secs(600);

/// The salts of an address, from the answer `CodeNeeded` until the try with the code. Anyone may ask the server for them. Keep this in
/// memory only, and drop it when the person does something else.
#[derive(Default)]
pub struct KnownSalts(Option<Known>);

struct Known {
    email: String,
    /// By the clock, which goes on while the device sleeps.
    asked: SystemTime,
    salts: Salts,
}

#[derive(Deserialize)]
struct SignedIn {
    account: Bytes<16>,
    key: u32,
    #[serde(default)]
    lock: Option<Blob>,
    #[serde(default)]
    old_keys: Vec<OldKey>,
}

#[derive(Deserialize)]
struct Ticket {
    ticket: String,
    account: Bytes<16>,
    key: u32,
    #[serde(default)]
    lock: Option<Blob>,
}

/// `devices` are the signed-in ones, and `established_at` is about this one.
#[derive(Debug, Clone, Deserialize)]
pub struct Info {
    pub email: String,
    pub key: u32,
    pub devices: Vec<DeviceInfo>,
    pub established_at: i64,
    #[serde(default)]
    pub reset_wait_until: Option<i64>,
    #[serde(default)]
    pub request: Option<Request>,
    #[serde(default)]
    pub erase_at: Option<i64>,
    pub now: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceInfo {
    pub id: Bytes<16>,
    pub name: String,
    pub established_at: i64,
}

/// Replacing the recovery key or the email address, at `until` unless someone cancels it (6.3).
#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    pub what: String,
    pub device: Bytes<16>,
    pub until: i64,
    /// The new address.
    #[serde(default)]
    pub email: Option<String>,
}

/// `Some(time)`: it was accepted and happens then, unless someone cancels it.
#[derive(Deserialize)]
struct MaybeLater {
    #[serde(default)]
    until: Option<i64>,
}

pub enum Who<'a> {
    Only(&'a [Bytes<16>]),
    Others,
    All,
}

pub struct Account<'a> {
    net: &'a dyn Transport,
}

impl<'a> Account<'a> {
    pub fn new(net: &'a dyn Transport) -> Self {
        Self { net }
    }

    /// Sends a code by email. The answer is the same whether or not the address has an account. A device that is or was
    /// signed in passes its session, so that strangers can't use up its codes.
    pub fn send_code(&self, email: &str, purpose: &str, had: Option<&Session>) -> Result<(), Error> {
        self.post::<Value>("/v1/codes", had, json!({"email": email, "for": purpose})).map(drop)
    }

    pub fn create(&self, email: &str, code: &str, password: &str, device: Device) -> Result<(Session, RecoveryKey), Error> {
        let session = Session { account: Bytes(random()), device, master: Master::new(1), old: Vec::new() };
        let recovery = RecoveryKey::new();
        let body = json!({
            "email": email, "code": code, "account": session.account, "device": session.device,
            "password": new_password(password, &session.account, &session.master)?,
            "recovery": new_recovery(&recovery, &session.account, &session.master),
            "key_proof": session.master.proof(),
        });
        self.post::<Value>("/v1/accounts", None, body)?;
        Ok((session, recovery))
    }

    /// On a new device the first try without a code answers `CodeNeeded`. Pass the same `device` again with the code.
    pub fn sign_in(&self, email: &str, proofs: &Proofs, device: Device) -> Result<Session, Error> {
        self.sign_in_with(email, proofs, device, &mut KnownSalts::default())
    }

    /// The same. Pass the same `known` again with the code, and that try doesn't ask for the salts. It works for one try: they can be of an
    /// earlier password, and the server counts wrong tries.
    pub fn sign_in_with(&self, email: &str, proofs: &Proofs, device: Device, known: &mut KnownSalts) -> Result<Session, Error> {
        let still = |k: &Known| k.email.to_lowercase() == email.to_lowercase() && k.asked.elapsed().is_ok_and(|t| t < KNOWN_FOR);
        let now = match known.0.take() {
            Some(known) if proofs.code.is_some() && still(&known) => known,
            _ => Known { email: email.into(), asked: SystemTime::now(), salts: self.salts(email)? },
        };
        let password = proofs.password.ok_or(Error::WrongProof)?;
        let way = Way::password(password, &now.salts.current).map_err(|_| Error::WeakSettings)?;
        let body = json!({"email": email, "proofs": self.proofs(proofs, Some(&way), None), "device": device});
        let answer: SignedIn = self.post("/v1/sign-in", None, body).inspect_err(|error| {
            if *error == Error::CodeNeeded {
                known.0 = Some(now);
            }
        })?;
        let lock = answer.lock.as_ref().ok_or(Error::Broken("no lock"))?;
        let master = way.open(&answer.account.0, answer.key, &lock.0).map_err(|_| Error::Broken("the lock doesn't open"))?;
        session(answer, master, device)
    }

    /// Sets a new password without the current one, or undoes someone else's change. A device that still has the
    /// master key passes its session.
    pub fn recover(&self, email: &str, proofs: &Proofs, new: &str, device: Device, had: Option<&Session>) -> Result<Session, Error> {
        let previous = match proofs.previous {
            Some(p) => Some(Way::password(p, &self.salts(email)?.previous).map_err(|_| Error::WeakSettings)?),
            None => None,
        };
        let body = json!({"email": email, "proofs": self.proofs(proofs, None, previous.as_ref()), "device": device});
        let ticket: Ticket = self.post("/v1/recover", None, body)?;
        let ways = [proofs.recovery.as_ref().map(Way::recovery), previous];
        let opened = ticket.lock.as_ref().and_then(|lock| ways.iter().flatten().find_map(|w| w.open(&ticket.account.0, ticket.key, &lock.0).ok()));
        let own = had.filter(|s| s.account == ticket.account && s.master.number == ticket.key).map(|s| s.master.clone());
        let master = opened.or(own).ok_or(Error::Broken("nothing here opens the account"))?;
        let body = json!({
            "ticket": ticket.ticket, "key_proof": master.proof(),
            "password": new_password(new, &ticket.account, &master)?,
        });
        session(self.post("/v1/recover/finish", None, body)?, master, device)
    }

    pub fn info(&self, session: &Session) -> Result<Info, Error> {
        call(self.net, "GET", "/v1/account", Some(&session.credential()), None)
    }

    pub fn change_password(&self, session: &Session, email: &str, current: &str, new: &str, sign_out_others: bool) -> Result<(), Error> {
        let proofs = Proofs { password: Some(current), ..Default::default() };
        let body = json!({
            "proofs": self.signed_in_proofs(email, &proofs)?, "sign_out_others": sign_out_others,
            "password": new_password(new, &session.account, &session.master)?, "key_proof": session.master.proof(),
        });
        self.post::<Value>("/v1/account/password", Some(session), body).map(drop)
    }

    pub fn new_recovery_key(&self, session: &Session, email: &str, proofs: &Proofs) -> Result<(RecoveryKey, Option<i64>), Error> {
        let key = RecoveryKey::new();
        let body = json!({
            "proofs": self.signed_in_proofs(email, proofs)?,
            "recovery": new_recovery(&key, &session.account, &session.master), "key_proof": session.master.proof(),
        });
        let answer: MaybeLater = self.post("/v1/account/recovery-key", Some(session), body)?;
        Ok((key, answer.until))
    }

    /// `new_code` was sent to the new address, with the purpose `new-address`.
    pub fn change_email(&self, session: &Session, email: &str, proofs: &Proofs, new: &str, new_code: &str) -> Result<Option<i64>, Error> {
        let body = json!({"proofs": self.signed_in_proofs(email, proofs)?, "email": new, "new_code": new_code});
        self.post::<MaybeLater>("/v1/account/email", Some(session), body).map(|a| a.until)
    }

    /// Cancels a request and the erasing.
    pub fn keep(&self, session: &Session) -> Result<(), Error> {
        self.post::<Value>("/v1/account/keep", Some(session), json!({})).map(drop)
    }

    /// With a session and the password, or with neither and an emailed code. Returns when it will happen.
    pub fn erase(&self, session: Option<&Session>, email: &str, proofs: &Proofs) -> Result<Option<i64>, Error> {
        let body = json!({"email": email, "proofs": self.signed_in_proofs(email, proofs)?});
        self.post::<MaybeLater>("/v1/account/erase", session, body).map(|a| a.until)
    }

    /// Only this device needs no proof. Others need the password, or an emailed code without a session.
    pub fn sign_out(&self, session: Option<&Session>, who: Who, email: &str, proofs: &Proofs) -> Result<(), Error> {
        let devices = match who {
            Who::Only(ids) => json!(ids),
            Who::Others => json!("others"),
            Who::All => json!("all"),
        };
        let body = json!({"devices": devices, "email": email, "proofs": self.signed_in_proofs(email, proofs)?});
        self.post::<Value>("/v1/devices/sign-out", session, body).map(drop)
    }

    /// The part of `/v1/stores/switch` that replaces all secrets, for [`crate::Engine::replace_master_key`].
    pub fn new_master_locks(&self, email: &str, proofs: &Proofs, new: &str, recovery: &RecoveryKey) -> Result<impl FnOnce(&Session) -> Value + Send + use<>, Error> {
        check_new_password(new).map_err(|_| Error::WrongProof)?;
        let (proofs, stretch, recovery) = (self.signed_in_proofs(email, proofs)?, Stretch::new(), recovery.clone());
        let way = Way::password(new, &stretch).map_err(|_| Error::WeakSettings)?;
        Ok(move |next: &Session| {
            json!({
                "proofs": proofs, "key_proof": next.master.proof(), "old_key_proof": next.old.last().map(Master::proof),
                "password": password_body(&stretch, &way, &next.account, &next.master),
                "recovery": new_recovery(&recovery, &next.account, &next.master),
            })
        })
    }

    fn salts(&self, email: &str) -> Result<Salts, Error> {
        self.post("/v1/salts", None, json!({"email": email}))
    }

    fn signed_in_proofs(&self, email: &str, proofs: &Proofs) -> Result<Value, Error> {
        let way = match proofs.password {
            Some(p) => Some(Way::password(p, &self.salts(email)?.current).map_err(|_| Error::WeakSettings)?),
            None => None,
        };
        Ok(self.proofs(proofs, way.as_ref(), None))
    }

    fn proofs(&self, proofs: &Proofs, password: Option<&Way>, previous: Option<&Way>) -> Value {
        let mut out = Map::new();
        let recovery = proofs.recovery.as_ref().map(Way::recovery);
        for (name, way) in [("password", password), ("previous", previous), ("recovery", recovery.as_ref())] {
            if let Some(way) = way {
                out.insert(name.into(), json!(way.login));
            }
        }
        if let Some(code) = proofs.code {
            out.insert("code".into(), json!(code.trim()));
        }
        Value::Object(out)
    }

    fn post<T: serde::de::DeserializeOwned>(&self, path: &str, session: Option<&Session>, body: Value) -> Result<T, Error> {
        call(self.net, "POST", path, session.map(|s| s.credential()).as_deref(), Some(&body))
    }
}

fn session(answer: SignedIn, master: Master, device: Device) -> Result<Session, Error> {
    let open = |o: &OldKey| master.open_old(&answer.account.0, o.key, &o.sealed.0);
    let old = answer.old_keys.iter().map(open).collect::<Result<_, _>>().map_err(|_| Error::Broken("an old key doesn't open"))?;
    Ok(Session { account: answer.account, device, master, old })
}

fn new_password(password: &str, account: &Bytes<16>, master: &Master) -> Result<Value, Error> {
    check_new_password(password).map_err(|_| Error::WrongProof)?;
    let stretch = Stretch::new();
    let way = Way::password(password, &stretch).map_err(|_| Error::WeakSettings)?;
    Ok(password_body(&stretch, &way, account, master))
}

fn password_body(stretch: &Stretch, way: &Way, account: &Bytes<16>, master: &Master) -> Value {
    let mut body = json!(stretch);
    body["login"] = json!(way.login);
    body["lock"] = json!(way.lock(&account.0, master));
    body
}

fn new_recovery(key: &RecoveryKey, account: &Bytes<16>, master: &Master) -> Value {
    let way = Way::recovery(key);
    json!({"login": way.login, "lock": way.lock(&account.0, master)})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Answer, NoAnswer};
    use std::cell::Cell;

    /// Counts how often it's asked for salts, and takes no code.
    #[derive(Default)]
    struct Server(Cell<u32>);

    impl Transport for Server {
        fn call(&self, _: &str, path: &str, _: Option<&str>, body: Option<&[u8]>) -> Result<Answer, NoAnswer> {
            let body: Value = serde_json::from_slice(body.unwrap()).unwrap();
            let (status, answer) = match path {
                "/v1/salts" => {
                    self.0.set(self.0.get() + 1);
                    (200, json!({"current": Stretch::new(), "previous": Stretch::new()}))
                }
                _ if body["proofs"]["code"].is_null() => (403, json!({"error": "code_needed"})),
                _ => (403, json!({"error": "wrong_proof"})),
            };
            Ok(Answer { status, body: answer.to_string().into() })
        }
    }

    #[test]
    fn salts_are_known_for_one_try_with_the_code() {
        let (server, ada) = (Server::default(), "ada@example.com");
        let account = Account::new(&server);
        let asks = |email: &str, code: Option<&str>, known: &mut KnownSalts| {
            let before = server.0.get();
            let proofs = Proofs { password: Some("correct horse battery staple"), code, ..Default::default() };
            let error = account.sign_in_with(email, &proofs, Device::new("x"), known).err();
            assert_eq!(error, Some(if code.is_some() { Error::WrongProof } else { Error::CodeNeeded }));
            server.0.get() - before
        };
        let minute = Duration::from_secs(60);
        for (email, later, asked) in [("Ada@Example.com", 9 * minute, 0), (ada, 10 * minute, 1), ("bob@example.com", minute, 1)] {
            let known = &mut KnownSalts::default();
            assert_eq!(asks(ada, None, known), 1);
            known.0.as_mut().unwrap().asked -= later;
            assert_eq!(asks(email, Some("123456"), known), asked, "{email} {later:?}");
            assert!(known.0.is_none());
            assert_eq!(asks(ada, Some("123456"), known), 1);
        }
    }

    #[test]
    fn simple_passwords_are_refused() {
        for short in ["", "hunter2", "fourteen chars"] {
            assert_eq!(check_new_password(short), Err(WeakPassword::Short), "{short}");
        }
        for simple in ["aaaaaaaaaaaaaaaaaa", "passwordpassword", "abcabcabcabcabcabc", "123456789:;<=>?@", "zyxwvutsrqponmlk"] {
            assert_eq!(check_new_password(simple), Err(WeakPassword::Simple), "{simple}");
        }
        for good in ["correct horse battery staple", "ein schöner Tag im Mai", "这是一个非常长的中文密码短语吧呀"] {
            assert_eq!(check_new_password(good), Ok(()), "{good}");
        }
    }
}
