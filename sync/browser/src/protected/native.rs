//! One private mailbox per call. Never put protected records in the catalog,
//! its replies or the browser projection tables. A timed-out Live job keeps its
//! own mailbox and cannot consume a later account's input or publish into it.
use super::*;
use crate::Browser;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tangent_sync::wire::Bytes;

struct Native {
    account: Bytes<16>,
    cookies: bool,
    except: BTreeSet<String>,
    models: Value,
    effects: Value,
}

impl Browser {
    /// Native account queue only. The second buffer is an independent, ephemeral
    /// owner channel. Only the start call can set the engine's grants.
    pub fn native_request(&mut self, request: Value, mut owner: Value) -> (Value, Value) {
        let invalid = || {
            (
                json!({"error":"Could not verify sync settings."}),
                Value::Null,
            )
        };
        let Ok(account) = serde_json::from_value(owner["account"].take()) else {
            return invalid();
        };
        let mut cookies = false;
        let mut except = BTreeSet::new();
        match request["op"].as_str() {
            Some("start") if request["session"]["account"] == json!(account) => {
                let Some(enabled) = owner["cookies"].as_bool() else {
                    return invalid();
                };
                let Ok(sites) = serde_json::from_value(owner["except"].take()) else {
                    return invalid();
                };
                cookies = enabled;
                except = sites;
            }
            Some("tick") if owner["models"].is_object() => (),
            _ => return invalid(),
        }
        let mailbox = Arc::new(Mutex::new(Native {
            account,
            cookies,
            except,
            models: owner["models"].take(),
            effects: json!({}),
        }));
        let previous = self.stores.replace(mailbox.clone());
        let reply = self.request(request);
        self.stores = previous;
        let effects = if reply.get("error").is_none() {
            mailbox.lock().unwrap().effects.take()
        } else {
            Value::Null
        };
        (reply, effects)
    }
}

impl Stores for Native {
    fn grants(&self, account: &[u8; 16]) -> Grants {
        if &self.account.0 != account {
            return Grants::default();
        }
        Grants {
            cookies: self.cookies,
            excluded_sites: BTreeMap::from([("*".into(), self.except.clone())]),
        }
    }

    fn exchange(&mut self, local: &str, p: &mut Profile<'_>) -> Result<(), Error> {
        if self.account != p.engine.session().account {
            return Err(Error::SignedOut);
        }
        let Some(model) = self.models.get_mut(local) else {
            return Ok(());
        };
        let mut effects = json!({});
        if p.engine.choice().kinds.contains("cookie") && model["sites"].is_object() {
            exchange_sites(p, model, &mut effects)?;
        }
        self.effects[local] = effects;
        Ok(())
    }
}

fn same_key(a: &Cookie, b: &Cookie) -> bool {
    a.name == b.name && a.domain == b.domain && a.path == b.path && a.partition == b.partition
}
fn exchange_sites(
    p: &mut Profile<'_>,
    model: &mut Value,
    effects: &mut Value,
) -> Result<(), Error> {
    // The browser did these. What's different now is a change of the site, such
    // as a session that it renewed at once.
    if let Some(done) = model["doneCookies"].as_array_mut() {
        for change in done.iter_mut().map(Value::take) {
            let change: cookies::Change = serde_json::from_value(change)
                .map_err(|_| Error::Broken("invalid cookie receipt"))?;
            Jar::new(p.engine, p.shared).applied(&change)?;
        }
    }
    let parse = |v: Value| {
        serde_json::from_value::<BTreeMap<String, Vec<Cookie>>>(v)
            .map_err(|_| Error::Broken("invalid cookie model"))
    };
    let sites = parse(model["sites"].take())?;
    let removed = parse(model["removedCookies"].take())?;
    let blocked: BTreeSet<String> = serde_json::from_value(model["blocked"].take())
        .map_err(|_| Error::Broken("missing site policy"))?;
    let mut named = |name: &str| -> BTreeSet<String> {
        serde_json::from_value(model[name].take()).unwrap_or_default()
    };
    let (signed_in, signed_out) = (named("signedInSites"), named("signedOutSites"));
    // First read reconciles the complete jar. Afterward the owner's change
    // listener names the sites it actually touched. Always check incoming
    // versions, even when no site changed locally.
    let previously: BTreeSet<_> = Jar::new(p.engine, p.shared).sites()?.into_iter().collect();
    let first = model.get("changedSites").is_none();
    let mut known: BTreeSet<String> = if first {
        previously.iter().chain(sites.keys()).cloned().collect()
    } else {
        serde_json::from_value(model["changedSites"].take())
            .map_err(|_| Error::Broken("invalid site changes"))?
    };
    known.extend(removed.keys().chain(&signed_in).cloned());
    for site in known {
        if !p.allows(&site) || blocked.contains(&site) {
            continue;
        }
        let set = sites.get(&site).map_or(&[][..], Vec::as_slice);
        let gone = removed.get(&site).map_or(&[][..], Vec::as_slice);
        if !Profile::valid_set(&site, set) || !Profile::valid_set(&site, gone) {
            continue;
        }
        if !set.is_empty() && signed_in.contains(&site) {
            p.site(&site, SiteEvent::SignedIn(set))?;
            continue;
        }
        if set.is_empty() && !gone.is_empty() && signed_out.contains(&site) {
            p.site(&site, SiteEvent::SignedOut)?;
            continue;
        }
        if !set.is_empty() && !previously.contains(&site) {
            p.site(&site, SiteEvent::Join(set))?;
            continue;
        }
        p.site(&site, SiteEvent::Changed(set, gone))?;
    }
    p.receive_sites(
        |s| sites.contains_key(s) || blocked.contains(s),
        |change| {
            if blocked.contains(&change.site) {
                return false;
            }
            let here = sites.get(&change.site).map_or(&[][..], Vec::as_slice);
            if (!change.clear || here.len() == change.set.len())
                && change.set.iter().all(|c| here.contains(c))
                && change
                    .remove
                    .iter()
                    .all(|c| !here.iter().any(|v| same_key(v, c)))
            {
                return true;
            }
            effects["cookies"][&change.site] =
                serde_json::to_value(change).unwrap_or_default();
            false
        },
    )?;
    effects["observed"]["cookies"] = json!(true);
    Ok(())
}

#[cfg(test)]
pub(super) fn submit(model: Value, p: &mut Profile<'_>) -> Result<Value, Error> {
    let mut m = Native {
        account: Bytes([1; 16]),
        cookies: true,
        except: BTreeSet::new(),
        models: json!({"Profile 2":model}),
        effects: json!({}),
    };
    m.exchange("Profile 2", p)?;
    Ok(m.effects["Profile 2"].take())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tangent_sync::{Device, Session, crypto::Master, live::When};

    #[test]
    fn payments_start_with_or_without_cookies() {
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mut browser = Browser::new(crate::LABS[0]).unwrap();
        let session = Session {
            account: Bytes([1; 16]),
            device: Device::new("test"),
            master: Master::from_bytes(1, [2; 32]),
            old: vec![],
        };
        let start = json!({"op":"start","paused":true,"session":session,"directory":root});
        for (cookies, legacy) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut owner = json!({"account":session.account,"cookies":cookies,"except":[]});
            if legacy {
                owner["payments"] = json!(false);
            }
            let (reply, _) = browser.native_request(start.clone(), owner);
            assert!(reply["error"].is_null(), "{reply}");
            let port = browser.port().unwrap();
            let (send, receive) = std::sync::mpsc::channel();
            assert!(port.with(When::AtOnce, move |engine| {
                send.send(engine.choice().kinds.clone()).unwrap();
            }));
            let kinds = receive.recv().unwrap();
            port.close();
            assert!(browser.request(json!({"op":"stop","immediate":true}))["error"].is_null());
            for kind in ["password", "card", "iban"] {
                assert!(kinds.contains(kind), "{kind} cookies={cookies} legacy={legacy}");
            }
            assert_eq!(kinds.contains("cookie"), cookies);
        }
        let other = json!({"account":Bytes([3;16]),"cookies":false,"except":[]});
        assert!(browser.native_request(start, other).0["error"].is_string());
        assert!(browser.port().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
