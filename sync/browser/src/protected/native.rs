//! One private mailbox per call. Never put protected records in the catalog,
//! its replies or the browser projection tables. A timed-out Live job keeps its
//! own mailbox and cannot consume a later account's input or publish into it.
use super::*;
use crate::Browser;
use rusqlite::{OptionalExtension, params};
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
        for kind in [Kind::Password, Kind::Card, Kind::Iban] {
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

// Receipt names and values are keyed digests. A local payment identifier may
// differ after the account deduplicates a card or Chromium assigns an IBAN ID.
fn tag(p: &Profile<'_>, kind: Kind, name: &str, value: &Value) -> [u8; 16] {
    Key::of(
        "native-receipt",
        p.shared,
        &[kind.wire(), name, &value.to_string()],
    )
    .id(&p.engine.session().master)
    .0
}
fn exchange_records(
    p: &mut Profile<'_>,
    kind: Kind,
    model: &mut Value,
    effects: &mut Value,
) -> Result<(), Error> {
    let wire = kind.wire();
    p.engine.db().execute_batch(
        "CREATE TABLE IF NOT EXISTS native_receipts(
        id BLOB PRIMARY KEY, digest BLOB NOT NULL, payment TEXT NOT NULL
    ) WITHOUT ROWID;",
    )?;
    let receipt = |p: &Profile<'_>, name: &str| -> Result<Option<([u8; 16], String)>, Error> {
        Ok(p.engine
            .db()
            .query_row(
                "SELECT digest,payment FROM native_receipts WHERE id=?",
                [tag(p, kind, name, &Value::Null)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    };
    let remember = |p: &Profile<'_>, local: &str, name: &str, v: &Value| -> Result<(), Error> {
        let payment = if kind == Kind::Password { "" } else { name };
        p.engine.db().execute(
            "INSERT OR REPLACE INTO native_receipts VALUES(?,?,?)",
            params![
                tag(p, kind, local, &Value::Null),
                tag(p, kind, local, v),
                payment
            ],
        )?;
        Ok(())
    };
    let mut rows = BTreeMap::new();
    let mut ids = BTreeMap::new();
    let mut join = vec![];
    let mut names = vec![];
    let mut mark = vec![];
    let account = if kind == Kind::Password {
        vec![]
    } else {
        p.engine.list(wire, p.shared)?
    };
    for (local, v) in model["rows"].as_object().unwrap() {
        if !kind.valid(local, Some(v)) {
            continue;
        }
        let last = receipt(p, local)?;
        let mut name = last
            .as_ref()
            .map(|(_, id)| id)
            .filter(|id| !id.is_empty())
            .unwrap_or(local)
            .clone();
        if last.is_none() && kind != Kind::Password {
            let field = if kind == Kind::Iban { "iban" } else { "number" };
            if let Some(existing) = account
                .iter()
                .find(|r| r.value.as_ref().is_some_and(|old| old[field] == v[field]))
            {
                name = existing.key.name.clone();
            }
        }
        if rows.contains_key(&name) {
            continue;
        }
        let key = Key::new(wire, p.shared, &name);
        let record = p.engine.get(&key)?;
        if record.as_ref().and_then(|r| r.value.as_ref()) == Some(v) {
            if last
                .as_ref()
                .is_none_or(|(d, _)| *d != tag(p, kind, local, v))
            {
                remember(p, local, &name, v)?;
            }
        } else if let Some((digest, _)) = last {
            if digest != tag(p, kind, local, v) {
                p.changed(Edit {
                    kind,
                    name: name.clone(),
                    value: Some(v.clone()),
                })?;
                remember(p, local, &name, v)?;
            } else if record.is_some() {
                p.engine.arrive_again_one(&key)?;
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
        // Without a receipt it had just arrived from another device.
        let alias = receipt(p, local)?.map(|(_, alias)| alias).unwrap_or_default();
        let name = if alias.is_empty() { local } else { &alias };
        if !rows.contains_key(name)
            && p.engine
                .get(&Key::new(wire, p.shared, name))?
                .is_some_and(|r| !r.deleted)
        {
            p.changed(Edit {
                kind,
                name: name.into(),
                value: None,
            })?;
        }
        p.engine.db().execute(
            "DELETE FROM native_receipts WHERE id=?",
            [tag(p, kind, local, &Value::Null)],
        )?;
    }
    if !join.is_empty() {
        let shared = p.join(join)?;
        for (id, name) in names.iter().zip(shared) {
            remember(p, id, &name, &model["rows"][id])?;
        }
        effects["refresh"][wire] = json!(true);
    } else {
        p.receive(kind, |name, wanted| {
            let local = ids.get(name).map_or(name, String::as_str);
            if rows.get(name).copied() == wanted {
                if let Some(v) = wanted {
                    mark.push((local.to_owned(), name.to_owned(), v.clone()));
                }
                true
            } else {
                effects["write"][wire][local] = json!(wanted);
                false
            }
        })?;
        for (local, name, v) in mark {
            remember(p, &local, &name, &v)?;
        }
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
        if !set.is_empty() && (first || !previously.contains(&site)) {
            p.site(&site, SiteEvent::Join(set))?;
            if !previously.contains(&site) {
                continue;
            }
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
