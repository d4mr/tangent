//! One private mailbox per call. Never put protected records in the catalog,
//! its replies or the browser projection tables. A timed-out Live job keeps its
//! own mailbox and cannot consume a later account's input or publish into it.
use super::*;
use crate::Browser;
use crate::receipts::{Receipt, Receipts};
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
            passwords: true,
            payments: true,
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
        for kind in [Kind::Card, Kind::Iban] {
            if !p.enabled(kind) {
                continue;
            }
            if p.engine.must_read_everything(p.now)? {
                break;
            }
            if let Some(rows) = model.get_mut(kind.wire()).filter(|v| v["rows"].is_object()) {
                exchange_records(p, kind, rows, &mut effects)?;
            } else if !p.engine.arrived(&[kind.wire()], p.shared)?.is_empty() {
                effects["refresh"][kind.wire()] = json!(true);
            }
        }
        self.effects[local] = effects;
        Ok(())
    }
}

fn exchange_records(
    p: &mut Profile<'_>,
    kind: Kind,
    model: &mut Value,
    effects: &mut Value,
) -> Result<(), Error> {
    let wire = kind.wire();
    Receipts::prepare(p.engine)?;
    let receipts = Receipts(wire, p.shared);
    // Only what was here before this device signed in is compared with the
    // account. The empty name's receipt says that this happened.
    let joined = receipts.get(p.engine, "")?.is_some();
    let mut rows = BTreeMap::new();
    let mut ids = BTreeMap::new();
    let mut join = vec![];
    let mut names = vec![];
    let account = p.engine.list(wire, p.shared)?;
    // Which ID Chromium gave to an IBAN that sync added.
    let added = model["ids"].take();
    let name_of = |local: &str, receipt: Option<&Receipt>| {
        let name = receipt.map_or("", |r| &r.name);
        let name = if name.is_empty() { added[local].as_str() } else { Some(name) };
        name.unwrap_or(local).to_owned()
    };
    let mut here = vec![];
    for (local, v) in model["rows"].as_object().unwrap() {
        if kind.valid(local, Some(v)) {
            here.push((local, v, receipts.get(p.engine, local)?));
        }
    }
    here.sort_by_key(|(_, _, receipt)| receipt.is_none());
    for (local, v, receipt) in here {
        let mut name = name_of(local, receipt.as_ref());
        if receipt.is_none() && name == *local {
            let field = if kind == Kind::Iban { "iban" } else { "number" };
            if let Some(existing) = account
                .iter()
                .filter(|r| !rows.contains_key(&r.key.name))
                .find(|r| r.value.as_ref().is_some_and(|old| old[field] == v[field]))
            {
                name = existing.key.name.clone();
            }
        }
        if rows.contains_key(&name) {
            continue;
        }
        // Under the account's ID, if sync just added it.
        let (known_as, receipt) = match receipt {
            None => (&name, receipts.get(p.engine, &name)?),
            some => (local, some),
        };
        let key = Key::new(wire, p.shared, &name);
        let record = p.engine.get(&key)?;
        let same = record.as_ref().and_then(|r| r.value.as_ref()) == Some(v);
        if receipt.is_some() || joined || same {
            let digest = Some(receipts.digest(p.engine, known_as, Some(v)));
            let Receipt { seen, given, .. } = receipt.unwrap_or_default();
            if !same && digest != seen && digest != given {
                p.changed(Edit {
                    kind,
                    name: name.clone(),
                    value: Some(v.clone()),
                })?;
            } else if !same && record.is_some() {
                p.engine.arrive_again_one(&key)?;
            }
            if digest != seen || given.is_some() || known_as != local {
                receipts.seen(p.engine, local, &name, v)?;
            }
        } else {
            names.push(local.clone());
            join.push(Edit {
                kind,
                name: local.clone(),
                value: Some(v.clone()),
            });
        }
        ids.insert(name.clone(), local.clone());
        rows.insert(name, v);
    }
    for local in model["removed"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !kind.valid(local, None) || model["rows"].get(local).is_some() {
            continue;
        }
        let receipt = receipts.get(p.engine, local)?;
        let name = name_of(local, receipt.as_ref());
        // Without one, what went was never synced, whatever arrived meanwhile.
        let known = receipt.is_some() || receipts.get(p.engine, &name)?.is_some();
        if known
            && !rows.contains_key(&name)
            && p.engine
                .get(&Key::new(wire, p.shared, &name))?
                .is_some_and(|r| !r.deleted)
        {
            p.changed(Edit {
                kind,
                name: name.clone(),
                value: None,
            })?;
        }
        receipts.forget(p.engine, local)?;
        receipts.forget(p.engine, &name)?;
    }
    if !join.is_empty() {
        let shared = p.join(join)?;
        for (id, name) in names.iter().zip(shared) {
            receipts.seen(p.engine, id, &name, &model["rows"][id])?;
        }
        effects["refresh"][wire] = json!(true);
    } else {
        let mut writes = vec![];
        p.receive(kind, |name, wanted| {
            let local = ids.get(name).map_or(name, String::as_str);
            let done = rows.get(name).copied() == wanted;
            if !done {
                effects["write"][wire][local] = json!(wanted);
            }
            if !done || wanted.is_none() {
                writes.push((local.to_owned(), name.to_owned(), wanted.cloned(), done));
            }
            done
        })?;
        for (local, name, wanted, done) in writes {
            if let Some(v) = wanted {
                let seen = receipts.get(p.engine, &local)?.and_then(|r| r.seen);
                let given = Some(receipts.digest(p.engine, &local, Some(&v)));
                receipts.put(p.engine, &local, &Receipt { name, seen, given })?;
            } else if done {
                receipts.forget(p.engine, &local)?;
            }
        }
    }
    if !joined {
        receipts.put(p.engine, "", &Receipt::default())?;
    }
    effects["observed"][wire] = json!(true);
    Ok(())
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
    fn only_an_explicit_account_bound_start_can_enable_payments() {
        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let mut browser = Browser::new(crate::LABS[0]).unwrap();
        let session = Session {
            account: Bytes([1; 16]),
            device: Device::new("test"),
            master: Master::from_bytes(1, [2; 32]),
            old: vec![],
        };
        let start = json!({"op":"start","paused":true,"session":session,"directory":root});
        let old = json!({"account":session.account,"cookies":true,"except":["skip.test"]});
        for choice in [None, Some(true), Some(false), None] {
            let mut owner = old.clone();
            if let Some(enabled) = choice {
                owner["payments"] = json!(enabled);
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
            for kind in ["card", "iban"] {
                assert_eq!(kinds.contains(kind), choice == Some(true), "{kind} {choice:?}");
            }
            assert!(kinds.contains("password") && kinds.contains("cookie"));
        }
        for malformed in [Value::Null, json!(1), json!("true")] {
            let mut owner = old.clone();
            owner["payments"] = malformed;
            assert!(browser.native_request(start.clone(), owner).0["error"].is_string());
            assert!(browser.port().is_none());
        }
        let other = json!({"account":Bytes([3;16]),"payments":true,"cookies":false,"except":[]});
        assert!(browser.native_request(start, other).0["error"].is_string());
        assert!(browser.port().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
