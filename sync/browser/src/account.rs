//! What a person does with their account while or without being signed in.
//! Section 6.2 of the specification says which proofs each of these needs.
use std::collections::BTreeMap;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use serde_json::{Value, json};
use tangent_sync::account::{Account, Who, check_new_password};
use tangent_sync::crypto::RecoveryKey;
use tangent_sync::history::{Difference, History, Part, Reading, together};
use tangent_sync::live::When;
use tangent_sync::{Engine, Error, Key, Live, Proofs, Session};

use crate::network::{Network, now};

/// How many names of each kind are shown.
const NAMES: usize = 50;

/// `proof` is what someone typed where an emailed code or the recovery key
/// will do. Only a code has six digits.
fn proofs(input: &Value) -> Result<Proofs<'_>, Error> {
    let text = |name: &str| input[name].as_str().map(str::trim).filter(|s| !s.is_empty());
    let is_code = |s: &&str| s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit());
    let typed = text("proof");
    let key = typed.filter(|s| !is_code(s)).or(text("key"));
    Ok(Proofs {
        password: input["password"].as_str(),
        previous: input["previous"].as_str(),
        recovery: match key {
            Some(key) => Some(RecoveryKey::read(key).ok_or(Error::WrongProof)?),
            None => None,
        },
        code: text("code").or(typed.filter(is_code)),
    })
}

fn weak() -> Value {
    json!({"error":"Choose a less predictable password of at least 15 characters."})
}

/// Runs `work` where the engine is, between two syncs.
pub fn with_engine<T: Send + 'static>(
    live: &Live,
    patience: Duration,
    work: impl FnOnce(&mut Engine) -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (send, receive) = mpsc::sync_channel(1);
    live.with(When::AtOnce, move |engine| {
        let _ = send.send(work(engine));
    });
    receive
        .recv_timeout(patience)
        .map_err(|_| Error::Later(None))?
}

/// `None` if it isn't one of these.
pub fn handle(
    op: &str,
    input: &Value,
    network: &Network,
    session: Option<&Session>,
) -> Option<Result<Value, Error>> {
    let account = Account::new(network);
    let email = input["email"].as_str().unwrap_or("");
    let until = |until: Option<i64>| json!({"until":until});
    let signed_in = || session.ok_or(Error::SignedOut);
    let new = input["new"].as_str().unwrap_or("");
    Some(match op {
        "code" => {
            let purpose = input["for"].as_str().unwrap_or("");
            account.send_code(email, purpose, session).map(|()| json!({}))
        }
        "account" => signed_in().and_then(|s| account.info(s)).map(|info| {
            json!({"email":info.email, "eraseAt":info.erase_at, "request":info.request.map(|r| {
                json!({"what":r.what, "until":r.until, "email":r.email})
            })})
        }),
        "keep" => signed_in().and_then(|s| account.keep(s)).map(|()| json!({})),
        "recover" | "change-password" if check_new_password(new).is_err() => Ok(weak()),
        "recover" => (|| {
            let device = match session {
                Some(session) => session.device.clone(),
                None => serde_json::from_value(input["device"].clone())
                    .map_err(|_| Error::Broken("bad device"))?,
            };
            let session = account.recover(email, &proofs(input)?, new, device, session)?;
            Ok(json!({"session":session}))
        })(),
        "change-password" => (|| {
            let current = input["password"].as_str().ok_or(Error::WrongProof)?;
            let others = input["others"] == true;
            account.change_password(signed_in()?, email, current, new, others)?;
            Ok(json!({}))
        })(),
        "new-recovery-key" => (|| {
            let (key, wait) = account.new_recovery_key(signed_in()?, email, &proofs(input)?)?;
            Ok(json!({"recovery":key.text().as_str(), "until":wait}))
        })(),
        "change-email" => (|| {
            let code = input["newCode"].as_str().unwrap_or("").trim();
            let proofs = proofs(input)?;
            let wait = account.change_email(signed_in()?, email, &proofs, new, code)?;
            Ok(until(wait))
        })(),
        "erase" => proofs(input)
            .and_then(|proofs| account.erase(session, email, &proofs))
            .map(until),
        "sign-out" => (|| {
            let id;
            let who = match &input["devices"] {
                Value::String(all) if all == "all" => Who::All,
                Value::String(others) if others == "others" => Who::Others,
                one => {
                    id = [serde_json::from_value(one.clone())
                        .map_err(|_| Error::Broken("bad device"))?];
                    Who::Only(&id)
                }
            };
            account.sign_out(session, who, email, &proofs(input)?)?;
            Ok(json!({}))
        })(),
        _ => return None,
    })
}

/// Everything under a new encryption key, for when someone may have copied the
/// old one. The caller has to save the new session before it goes on with it.
pub fn new_key(
    input: &Value,
    network: &Arc<Network>,
    live: &Live,
) -> Result<Value, Error> {
    let new = input["new"].as_str().unwrap_or("");
    if check_new_password(new).is_err() {
        return Ok(weak());
    }
    let email = input["email"].as_str().unwrap_or("");
    let recovery = RecoveryKey::new();
    let account = Account::new(network.as_ref());
    let locks = account.new_master_locks(email, &proofs(input)?, new, &recovery)?;
    let network = network.clone();
    // Retire the old session before any more model work can run, even
    // while the account queue is still saving the new session.
    let port = live.port();
    let result = with_engine(live, Duration::from_secs(1800), move |engine| {
        let session = engine.replace_master_key(network.as_ref(), &now, locks)?;
        port.close();
        Ok(session)
    });
    match result {
        Err(Error::Broken("finish syncing first")) => Ok(
            json!({"error":"Wait until this Mac has synced everything, then try again."}),
        ),
        result => Ok(json!({"session":result?, "recovery":recovery.text().as_str()})),
    }
}

/// Going back to an earlier moment, and changes that lost against a later one.
#[derive(Default)]
pub struct Past {
    reading: Option<(Arc<Network>, Reading)>,
    history: Option<Arc<History>>,
    found: Vec<Difference>,
}

impl Past {
    pub fn handle(
        &mut self,
        op: &str,
        input: &Value,
        network: &Arc<Network>,
        session: &Session,
        live: &Live,
    ) -> Result<Value, Error> {
        let patience = Duration::from_secs(25);
        match op {
            "history" => {
                // One part for each request, so that others on this queue go
                // between them. The sheet asks for `more` while its page is open.
                let (network, reading) = self
                    .reading
                    .take()
                    .filter(|_| input["more"] == true)
                    .unwrap_or_else(|| (network.clone(), Reading::default()));
                match reading.next(network.as_ref(), session)? {
                    Part::More(rest) => {
                        self.reading = Some((network, rest));
                        Ok(json!({"more":true}))
                    }
                    Part::All(history) => {
                        let since = history.since();
                        self.history = Some(Arc::new(history));
                        Ok(json!({"since":since}))
                    }
                }
            }
            "compare" => {
                let history = self.history.clone().ok_or(Error::Broken("no history"))?;
                let moment = input["moment"]
                    .as_i64()
                    .ok_or(Error::Broken("no moment"))?
                    .max(history.since());
                self.found = with_engine(live, patience, move |engine| {
                    engine.compare(&history, moment)
                })?;
                // Nothing is deleted by going back. What's new since then stays.
                self.found.retain(|d| d.then.is_some());
                Ok(self.summary())
            }
            "replaced" => {
                self.found = with_engine(live, patience, |engine| {
                    let edits = engine.lost_edits()?.into_iter();
                    edits
                        .map(|edit| {
                            let now = engine.get(&edit.key)?.and_then(|c| c.value);
                            Ok(Difference { key: edit.key, then: edit.value, now })
                        })
                        .collect()
                })?;
                Ok(self.summary())
            }
            _ => {
                let chosen: Vec<Key> = self
                    .found
                    .iter()
                    .filter(|d| {
                        let kinds = input["kinds"].as_array();
                        kinds.is_some_and(|k| k.iter().any(|k| *k == d.key.kind.as_str()))
                    })
                    .map(|d| d.key.clone())
                    .collect();
                let back = together(&self.found, &chosen);
                with_engine(live, patience, move |engine| engine.put_back(back, now()))?;
                self.found.clear();
                Ok(json!({}))
            }
        }
    }

    fn summary(&self) -> Value {
        let mut kinds: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for d in &self.found {
            kinds.entry(&d.key.kind).or_default().push(name(d));
        }
        let kinds: Vec<Value> = kinds
            .into_iter()
            .map(|(kind, mut names)| {
                let count = names.len();
                names.sort();
                names.dedup();
                names.truncate(NAMES);
                json!({"kind":kind, "count":count, "names":names})
            })
            .collect();
        json!({"kinds":kinds})
    }
}

/// What a person knows it by. Never a password or a card number.
fn name(d: &Difference) -> String {
    let value = d.then.as_ref().unwrap_or(&Value::Null);
    let text = |field: &str| value[field].as_str().filter(|s| !s.is_empty());
    let fields: &[&str] = match d.key.kind.as_str() {
        "password" => &["realm", "url"],
        "item" | "space" | "profile" | "search" => &["title", "url"],
        "address" => &["name", "organization"],
        _ => &[],
    };
    match fields.iter().find_map(|f| text(f)) {
        Some(name) => name.into(),
        None if matches!(d.key.kind.as_str(), "word" | "form") => d.key.name.replace('\n', ": "),
        None => String::new(),
    }
}
