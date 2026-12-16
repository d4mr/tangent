//! Private model exchange. Only the native owner of a store participates.
//! Do not carry these values through a UI snapshot, the general JSON request
//! interface, the Chromium "shown" table, or a diagnostics callback.
#[cfg(test)]
#[rustfmt::skip]
mod histories;
mod native;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tangent_sync::{Choice, Cookie, Engine, Error, Jar, Key, cookies};

/// Per-device grants supplied by the native owner after user authorization.
/// These apply uniformly to all regular profiles. Cookie exclusions are keyed
/// by shared profile ID, as in the account protocol.
#[derive(Default)]
pub struct Grants {
    pub passwords: bool,
    pub payments: bool,
    pub cookies: bool,
    pub excluded_sites: BTreeMap<String, BTreeSet<String>>,
}

impl Grants {
    pub(crate) fn apply(self, choice: &mut Choice) {
        if self.passwords {
            choice.kinds.insert("password".into());
        }
        if self.payments {
            choice.kinds.extend(["card".into(), "iban".into()]);
        }
        if self.cookies {
            choice
                .kinds
                .extend(cookies::KINDS.iter().map(|s| s.to_string()));
            choice.without_sites = self.excluded_sites;
        }
    }
}

/// An account-bound provider runs on the sync thread. UI-thread stores must
/// queue work and verify it asynchronously. It must never wait for the UI.
pub trait Stores: Send {
    fn grants(&self, account: &[u8; 16]) -> Grants;
    fn exchange(&mut self, local_profile: &str, profile: &mut Profile<'_>) -> Result<(), Error>;
}

pub struct Profile<'a> {
    pub(crate) engine: &'a mut Engine,
    pub(crate) shared: &'a str,
    pub(crate) now: i64,
}

/// No Debug or serialization. A deletion is explicit and never inferred
/// from a missing value in a partial read.
pub struct Edit {
    pub kind: Kind,
    pub name: String,
    pub value: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Password,
    Card,
    Iban,
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
            }
        })
}

impl Kind {
    fn wire(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Card => "card",
            Self::Iban => "iban",
        }
    }

    // The payment allowlist deliberately has no CVC, virtual card, or
    // arbitrary metadata field. Reject records with unexpected properties.
    fn valid(self, name: &str, value: Option<&Value>) -> bool {
        let fields: &[&str] = match self {
            Self::Password => &[
                "realm",
                "url",
                "user",
                "user_field",
                "password_field",
                "password",
                "note",
                "added",
                "never",
            ],
            Self::Card => &["number", "holder", "month", "year", "nickname", "address"],
            Self::Iban => &["iban", "nickname"],
        };
        if self == Self::Password {
            let parts: Vec<_> = name.split('\n').collect();
            if parts.len() != 5
                || !parts[0].starts_with("https://")
                || !parts[0].ends_with('/')
                || parts[0].parse::<ureq::http::Uri>().map_or(true, |u| {
                    u.host().is_none() || u.path_and_query().is_none_or(|p| p.as_str() != "/")
                })
                || parts[1].parse::<ureq::http::Uri>().is_err()
                || !parts[1].starts_with(parts[0])
                || parts[0].contains('@')
                || parts
                    .iter()
                    .any(|s| s.len() > 8192 || s.chars().any(char::is_control))
            {
                return false;
            }
            if let Some(v) = value
                && fields[..5]
                    .iter()
                    .zip(parts)
                    .any(|(f, p)| v[*f].as_str().unwrap_or_default() != p)
            {
                return false;
            }
        } else if !uuid(name) {
            return false;
        }
        let Some(v) = value else { return true };
        let Some(map) = v.as_object() else {
            return false;
        };
        if !map.iter().all(|(key, val)| {
            fields.contains(&key.as_str())
                && match key.as_str() {
                    "added" => val.is_u64(),
                    "never" => val.is_boolean(),
                    "month" => val.as_u64().is_some_and(|m| (1..=12).contains(&m)),
                    "year" => val.as_u64().is_some_and(|y| (1000..=9999).contains(&y)),
                    "address" => val.as_str().is_some_and(uuid),
                    _ => val
                        .as_str()
                        .is_some_and(|s| s.len() <= 16384 && !s.contains('\0')),
                }
        }) {
            return false;
        }
        match self {
            Self::Password if v["never"] == true => !map.contains_key("password"),
            Self::Password => v["password"].as_str().is_some_and(|s| !s.is_empty()),
            Self::Card => v["number"].as_str().is_some_and(|s| {
                (12..=19).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
            }),
            Self::Iban => v["iban"].as_str().is_some_and(|s| {
                (15..=34).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
            }),
        }
    }
}

impl Profile<'_> {
    pub fn enabled(&self, kind: Kind) -> bool {
        self.engine.choice().kinds.contains(kind.wire())
    }

    fn checked(&self, edit: &Edit) -> Result<Key, Error> {
        if !self.enabled(edit.kind) || !edit.kind.valid(&edit.name, edit.value.as_ref()) {
            return Err(Error::Broken("invalid or disabled protected record"));
        }
        Ok(Key::new(edit.kind.wire(), self.shared, &edit.name))
    }

    /// Use the engine's first-join rules. The owner adopts the returned
    /// identities, including any deduplicated cards, in input order.
    pub fn join(&mut self, records: Vec<Edit>) -> Result<Vec<String>, Error> {
        let mut own = Vec::new();
        for edit in records {
            let key = self.checked(&edit)?;
            own.push((
                key,
                edit.value.ok_or(Error::Broken("deletion during join"))?,
                0,
            ));
        }
        if own.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .engine
            .join(own, self.now)?
            .into_iter()
            .map(|key| key.name)
            .collect())
    }

    /// Only call on an explicit mutation by the local owner. A remote write
    /// must instead be confirmed by reading it back via receive().
    pub fn changed(&mut self, edit: Edit) -> Result<(), Error> {
        let key = self.checked(&edit)?;
        if let Some(value) = edit.value {
            self.engine.replace(key, value, self.now)
        } else {
            self.engine.delete(key, self.now)
        }
    }

    /// Acknowledge only the exact version the owner read back. Returning
    /// false leaves the write pending, including after process restart.
    pub fn receive(
        &mut self,
        kind: Kind,
        mut verified: impl FnMut(&str, Option<&Value>) -> bool,
    ) -> Result<(), Error> {
        if !self.enabled(kind) {
            return Ok(());
        }
        let mut done = Vec::new();
        for record in self.engine.arrived(&[kind.wire()], self.shared)? {
            if record.deleted != record.value.is_none()
                || !kind.valid(&record.key.name, record.value.as_ref())
            {
                continue;
            }
            if verified(&record.key.name, record.value.as_ref()) {
                done.push(record);
            }
        }
        self.engine.applied(&done)
    }

    /// Only accept eligible first-party sets from the browser cookie owner.
    /// Never reinterpret a local clear as signing out of a site on all devices.
    pub fn site(&mut self, site: &str, event: SiteEvent<'_>) -> Result<(), Error> {
        if !self.allows(site) {
            return Ok(());
        }
        let valid = |rows: &[Cookie]| Self::valid_set(site, rows);
        let mut jar = Jar::new(self.engine, self.shared);
        match event {
            SiteEvent::Join(set) if valid(set) => {
                jar.join(&BTreeMap::from([(site.to_owned(), set.to_vec())]), self.now)
            }
            SiteEvent::SignedIn(set) if !set.is_empty() && valid(set) => {
                jar.signed_in(site, set, self.now)
            }
            SiteEvent::SignedOut => jar.signed_out(site, self.now),
            SiteEvent::Changed(set, removed) if valid(set) && valid(removed) => {
                jar.changed(site, set, removed, self.now)
            }
            _ => Err(Error::Broken("invalid cookie set")),
        }
    }

    fn valid_set(site: &str, rows: &[Cookie]) -> bool {
        rows.iter().all(|row| {
            let host = row.domain.trim_start_matches('.');
            (host == site || host.strip_suffix(site).is_some_and(|s| s.ends_with('.')))
                && row.path.starts_with('/')
                && row.partition.is_empty()
                && row.rest.keys().all(|k| {
                    matches!(
                        k.as_str(),
                        "host_only" | "secure" | "http_only" | "same_site"
                    )
                })
                && ["host_only", "secure", "http_only"]
                    .iter()
                    .all(|k| row.rest.get(*k).is_some_and(Value::is_boolean))
                && matches!(
                    row.rest.get("same_site").and_then(Value::as_str),
                    Some("none" | "strict" | "lax" | "unspecified")
                )
        })
    }

    fn allows(&self, site: &str) -> bool {
        let choice = self.engine.choice();
        cookies::KINDS.iter().all(|k| choice.kinds.contains(*k))
            && ![self.shared, "*"].iter().any(|id| {
                choice
                    .without_sites
                    .get(*id)
                    .is_some_and(|s| s.contains(site))
            })
            && site.len() <= 253
            && site.contains('.')
            && site.split('.').all(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && s.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
    }

    pub fn receive_sites(
        &mut self,
        occupied: impl Fn(&str) -> bool,
        mut verified: impl FnMut(&cookies::Change) -> bool,
    ) -> Result<(), Error> {
        if !self.engine.choice().kinds.contains("cookie") {
            return Ok(());
        }
        let changes = Jar::new(self.engine, self.shared).changes(&occupied, self.now)?;
        for change in changes {
            if self.allows(&change.site)
                && Self::valid_set(&change.site, &change.set)
                && Self::valid_set(&change.site, &change.remove)
                && verified(&change)
            {
                Jar::new(self.engine, self.shared).applied(&change)?;
            }
        }
        Ok(())
    }
}

pub enum SiteEvent<'a> {
    Join(&'a [Cookie]),
    SignedIn(&'a [Cookie]),
    SignedOut,
    Changed(&'a [Cookie], &'a [Cookie]),
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::common::{Net, START};
    use rusqlite::Connection;
    use serde_json::json;
    use tangent_sync::{Device, Session, crypto::Master, wire::Bytes};

    pub(super) const SHARED: &str = "aa881122-3333-4444-8bbb-ff2300000001";
    const LOGIN: &str = "https://example.test/\nhttps://example.test/login\nada\n\n";
    const CARD: &str = "aa881122-3333-4444-8bbb-ff2300000002";
    const IBAN: &str = "aa881122-3333-4444-8bbb-ff2300000003";

    pub(super) fn all_kinds() -> Grants {
        Grants {
            passwords: true,
            payments: true,
            cookies: true,
            excluded_sites: BTreeMap::from([(
                SHARED.into(),
                BTreeSet::from(["excluded.test".into()]),
            )]),
        }
    }
    pub(super) fn device(net: &Net, grants: Grants) -> Engine {
        let session = Session {
            account: Bytes([1; 16]),
            device: Device::new("test"),
            master: Master::from_bytes(1, [7; 32]),
            old: vec![],
        };
        let mut choice = Choice::default();
        choice.kinds.insert("profile".into());
        grants.apply(&mut choice);
        let mut e = Engine::open(Connection::open_in_memory().unwrap(), session, choice).unwrap();
        sync(net, &mut e);
        e
    }
    fn sync(net: &Net, e: &mut Engine) {
        net.0.borrow_mut().now += 1000;
        crate::common::sync(e, net, &|| net.0.borrow().now).unwrap();
    }
    fn profile(e: &mut Engine) -> Profile<'_> {
        Profile {
            engine: e,
            shared: SHARED,
            now: START + 2200,
        }
    }
    fn records() -> [Edit; 3] {
        [
            Edit {
                kind: Kind::Password,
                name: LOGIN.into(),
                value: Some(
                    json!({"realm":"https://example.test/","url":"https://example.test/login","user":"ada","password":"synthetic-only-secret"}),
                ),
            },
            Edit {
                kind: Kind::Card,
                name: CARD.into(),
                value: Some(json!({"number":"4242424242424242","month":12,"year":2030})),
            },
            Edit {
                kind: Kind::Iban,
                name: IBAN.into(),
                value: Some(json!({"iban":"GB82WEST12345698765432"})),
            },
        ]
    }
    fn fixture() -> Cookie {
        serde_json::from_value(json!({"domain":"example.test","path":"/","name":"theme","value":"blue","secure":true,"http_only":false,"host_only":true,"same_site":"lax"})).unwrap()
    }

    /// A pair of synthetic store owners for the browser + local Worker test.
    /// A receipt requires a second exchange, as for an async platform write.
    #[derive(Default)]
    pub(crate) struct Model {
        pub(crate) sending: Option<String>,
        pub(crate) received: Option<String>,
        sent: bool,
        pending: BTreeSet<&'static str>,
        confirmed: BTreeSet<&'static str>,
    }

    impl Model {
        pub(crate) fn settled(&self) -> bool {
            self.confirmed.len() == 4
        }
    }

    impl Stores for Model {
        fn grants(&self, _: &[u8; 16]) -> Grants {
            all_kinds()
        }
        fn exchange(&mut self, local: &str, p: &mut Profile<'_>) -> Result<(), Error> {
            if let Some(sending) = &self.sending {
                if local == sending && !self.sent {
                    for record in records() {
                        p.changed(record)?;
                    }
                    p.site("example.test", SiteEvent::Join(&[fixture()]))?;
                    self.sent = true;
                }
                return Ok(());
            }
            let mut confirm = |kind| {
                assert_eq!(self.received.get_or_insert_with(|| local.into()), local);
                if self.pending.insert(kind) {
                    return false;
                }
                self.confirmed.insert(kind);
                true
            };
            for edit in records() {
                p.receive(edit.kind, |name, value| {
                    assert!(name == edit.name && value == edit.value.as_ref());
                    confirm(edit.kind.wire())
                })?;
            }
            p.receive_sites(
                |_| false,
                |change| {
                    assert!(change.site == "example.test" && change.set == [fixture()]);
                    confirm("cookie")
                },
            )
        }
    }

    #[test]
    fn only_the_authorized_fields_and_sites_participate() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut e = device(&net, Grants::default());
        for record in records() {
            assert!(profile(&mut e).changed(record).is_err());
        }
        let mut e = device(&net, all_kinds());
        let [mut login, mut card, mut bank] = records();
        card.value.as_mut().unwrap()["cvc"] = json!("123");
        bank.value.as_mut().unwrap()["x-copy"] = json!("unrecognized");
        login.value.as_mut().unwrap()["url"] = json!("https://elsewhere.test/login");
        for edit in [login, card, bank] {
            assert!(profile(&mut e).changed(edit).is_err());
        }
        let mut p = profile(&mut e);
        p.site("excluded.test", SiteEvent::SignedIn(&[fixture()]))
            .unwrap();
        assert!(
            p.site("malicious.test", SiteEvent::SignedIn(&[fixture()]))
                .is_err()
        );
        let mut bound = fixture();
        bound.rest.insert("device_bound".into(), json!(true));
        assert!(
            p.site("example.test", SiteEvent::SignedIn(&[bound]))
                .is_err()
        );
        assert_eq!(e.waiting().unwrap(), 0);
    }

    #[test]
    fn joining_does_not_disclose_private_records_in_local_receipts() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut engine = device(&net, all_kinds());
        let _catalog = crate::catalog::Catalog::open(&mut engine, "test").unwrap();
        let names = profile(&mut engine).join(records().into()).unwrap();
        assert_eq!(names.len(), 3);
        sync(&net, &mut engine);
        for record in records() {
            let key = Key::new(record.kind.wire(), SHARED, &record.name);
            assert!(
                engine
                    .get(&key)
                    .unwrap()
                    .is_some_and(|r| r.value == record.value)
            );
        }
        let count: i64 = engine
            .db()
            .query_row(
                "SELECT COUNT(*) FROM app_shown WHERE part IN ('password','iban','card','cookie')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn two_devices_retry_until_protected_models_confirm_the_write() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut a = device(&net, all_kinds());
        let mut b = device(&net, all_kinds());
        for edit in records() {
            profile(&mut a).changed(edit).unwrap();
        }
        profile(&mut a)
            .site("example.test", SiteEvent::Join(&[fixture()]))
            .unwrap();
        sync(&net, &mut a);
        sync(&net, &mut b);
        for record in records() {
            let mut calls = 0;
            for accept in [false, true, true] {
                profile(&mut b)
                    .receive(record.kind, |name, value| {
                        assert!(name == record.name && value == record.value.as_ref());
                        calls += 1;
                        accept
                    })
                    .unwrap();
            }
            assert_eq!(calls, 2);
        }
        let mut calls = 0;
        for accept in [false, true, true] {
            profile(&mut b)
                .receive_sites(
                    |_| false,
                    |change| {
                        assert!(change.site == "example.test" && change.set == [fixture()]);
                        calls += 1;
                        accept
                    },
                )
                .unwrap();
        }
        assert_eq!(calls, 2);
        for record in records() {
            profile(&mut a)
                .changed(Edit {
                    value: None,
                    ..record
                })
                .unwrap();
        }
        sync(&net, &mut a);
        sync(&net, &mut b);
        let mut deleted = 0;
        for record in records() {
            profile(&mut b)
                .receive(record.kind, |_, value| {
                    assert!(value.is_none());
                    deleted += 1;
                    true
                })
                .unwrap();
        }
        assert_eq!(deleted, 3);
    }

    fn owner(full: bool) -> Value {
        let mut model = json!({"sites":{},"removedCookies":{},"blocked":[]});
        for edit in records() {
            let kind = edit.kind.wire();
            model[kind] = json!({"rows":{},"removed":[]});
            if full {
                model[kind]["rows"][edit.name] = edit.value.unwrap();
            }
        }
        if full {
            model["sites"]["example.test"] = json!([fixture()]);
        }
        model
    }

    #[test]
    fn native_store_receipts_retry_changes_and_route_chromium_iban_ids() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut a = device(&net, all_kinds());
        let mut b = device(&net, all_kinds());
        let full = owner(true);
        // Each join requires another full read before the next kind can join.
        for _ in 0..4 {
            native::submit(full.clone(), &mut profile(&mut a)).unwrap();
            sync(&net, &mut a);
        }
        sync(&net, &mut b);
        let refresh = native::submit(json!({}), &mut profile(&mut b)).unwrap();
        for edit in records() {
            assert!(refresh["refresh"][edit.kind.wire()] == true);
        }
        for _ in 0..2 {
            let output = native::submit(owner(false), &mut profile(&mut b)).unwrap();
            for edit in records() {
                assert!(output["write"][edit.kind.wire()][edit.name] == edit.value.unwrap());
            }
            assert!(output["cookies"]["example.test"]["set"] == json!([fixture()]));
        }
        let mut actual = full.clone();
        let local = "aa881122-3333-4444-8bbb-ff2300000010";
        actual["iban"]["rows"] = json!({local:full["iban"]["rows"][IBAN]});
        let done = native::submit(actual.clone(), &mut profile(&mut b)).unwrap();
        assert!(done["write"].is_null() && done["cookies"].is_null());
        for edit in records() {
            assert!(b.arrived(&[edit.kind.wire()], SHARED).unwrap().is_empty());
        }
        let leaks:i64=b.db().query_row("SELECT COUNT(*) FROM browser_receipts WHERE length(id) <> 16 OR length(seen) <> 16 OR length(given) <> 16 OR length(name) NOT IN (0,36)",[],|r|r.get(0)).unwrap();
        assert_eq!(leaks, 0);
        actual["iban"]["rows"][local]["nickname"] = json!("Home");
        actual["password"]["rows"][LOGIN]["password"] = json!("sample-updated");
        actual["card"]["rows"] = json!({});
        native::submit(actual.clone(), &mut profile(&mut b)).unwrap();
        assert!(
            b.get(&Key::new("card", SHARED, CARD))
                .unwrap()
                .unwrap()
                .value
                .is_some()
        );
        actual["card"]["removed"] = json!([CARD]);
        native::submit(actual, &mut profile(&mut b)).unwrap();
        sync(&net, &mut b);
        sync(&net, &mut a);
        let changed = native::submit(full, &mut profile(&mut a)).unwrap();
        assert!(changed["write"]["iban"][IBAN]["nickname"] == "Home");
        assert!(changed["write"]["password"][LOGIN]["password"] == "sample-updated");
        assert!(changed["write"]["card"].get(CARD) == Some(&Value::Null));
    }

    /// Two devices have their own accounts at a site. Only what the browser says
    /// about signing in or out moves one of them to the other's.
    #[test]
    fn signing_in_or_out_reaches_the_other_device() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let (mut a, mut b) = (device(&net, all_kinds()), device(&net, all_kinds()));
        let session = |value: &str| {
            json!({"domain":"example.test","path":"/","name":"session","value":value,"secure":true,"http_only":true,"host_only":true,"same_site":"lax"})
        };
        let empty = json!({"sites":{},"removedCookies":{},"blocked":[]});
        let jar = |value: &str| {
            let mut model = empty.clone();
            model["sites"]["example.test"] = json!([session(value)]);
            model
        };
        let later = |mut model: Value, event: &str| {
            model["changedSites"] = json!(["example.test"]);
            if !event.is_empty() {
                model[event] = json!(["example.test"]);
            }
            model
        };
        fn at<'e>(net: &Net, engine: &'e mut Engine) -> Profile<'e> {
            Profile { engine, shared: SHARED, now: net.0.borrow().now }
        }
        let mut step = |model: Value, here: Value| {
            native::submit(model, &mut at(&net, &mut a)).unwrap();
            sync(&net, &mut a);
            sync(&net, &mut b);
            let given = native::submit(here, &mut at(&net, &mut b)).unwrap();
            sync(&net, &mut b);
            given["cookies"]["example.test"].clone()
        };
        let quiet = |value: &str| {
            let mut model = jar(value);
            model["changedSites"] = json!([]);
            model
        };
        step(jar("ada"), jar("bob"));
        // The site changes a cookie by itself.
        assert_eq!(step(later(jar("ada-2"), ""), quiet("bob")), Value::Null);
        let given = step(later(jar("cleo"), "signedInSites"), quiet("bob"));
        assert_eq!((&given["clear"], &given["set"]), (&json!(true), &json!([session("cleo")])));
        // Cookies that were only cleared stay on the other device.
        let mut out = later(empty.clone(), "");
        out["removedCookies"]["example.test"] = json!([session("")]);
        assert_eq!(step(out.clone(), quiet("cleo"))["clear"], Value::Null);
        assert_eq!(step(later(jar("cleo"), "signedInSites"), quiet("cleo")), Value::Null);
        out["signedOutSites"] = json!(["example.test"]);
        let given = step(out, quiet("cleo"));
        assert_eq!((&given["clear"], &given["set"]), (&json!(true), &json!([])));
        // The other browser was closed. Its own cookies are no news when it starts.
        let mut starts = jar("bob");
        starts["doneCookies"] = json!([given]);
        let given = step(later(jar("dora"), "signedInSites"), starts);
        assert_eq!((&given["clear"], &given["set"]), (&json!(true), &json!([session("dora")])));
    }

    /// What sync wrote and the site or the person changed before anyone read it
    /// back is a change, and not a write that failed.
    #[test]
    fn what_changes_right_after_it_arrived_counts() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let (mut a, mut b) = (device(&net, all_kinds()), device(&net, all_kinds()));
        for _ in 0..4 {
            native::submit(owner(true), &mut profile(&mut a)).unwrap();
            sync(&net, &mut a);
        }
        sync(&net, &mut b);
        native::submit(json!({}), &mut profile(&mut b)).unwrap();
        let given = native::submit(owner(false), &mut profile(&mut b)).unwrap();
        assert!(given["write"]["password"][LOGIN].is_object());
        let mut renewed = fixture();
        renewed.value = "renewed".into();
        let mut here = owner(false);
        here["sites"]["example.test"] = json!([renewed]);
        here["changedSites"] = json!(["example.test"]);
        here["password"]["removed"] = json!([LOGIN]);
        // As long as the browser didn't confirm that it wrote it, it's written.
        let again = native::submit(here.clone(), &mut profile(&mut b)).unwrap();
        assert_eq!(again["cookies"]["example.test"]["set"], json!([fixture()]));
        here["doneCookies"] = json!([given["cookies"]["example.test"]]);
        let left = native::submit(here, &mut profile(&mut b)).unwrap();
        assert!(left["cookies"].is_null() && left["write"]["password"].is_null());
        sync(&net, &mut b);
        sync(&net, &mut a);
        let mut full = owner(true);
        full["changedSites"] = json!([]);
        let given = native::submit(full, &mut profile(&mut a)).unwrap();
        assert_eq!(given["cookies"]["example.test"]["set"], json!([renewed]));
        assert_eq!(given["write"]["password"], json!({LOGIN:null}));
    }

    #[test]
    fn native_cookie_choices_cover_existing_and_future_profiles() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        for cookies in [false, true] {
            let grants = Grants {
                cookies,
                excluded_sites: BTreeMap::from([(
                    "*".into(),
                    BTreeSet::from(["example.test".into()]),
                )]),
                ..Default::default()
            };
            let mut e = device(&net, grants);
            for shared in [SHARED, CARD] {
                let mut p = Profile {
                    engine: &mut e,
                    shared,
                    now: START + 2200,
                };
                let mut model = owner(true);
                model["sites"]["bound.test"] = json!([Cookie {
                    domain: "bound.test".into(),
                    ..fixture()
                }]);
                model["blocked"] = json!(["bound.test"]);
                model["sites"]["allowed.test"] = json!([Cookie {
                    domain: "allowed.test".into(),
                    ..fixture()
                }]);
                native::submit(model, &mut p).unwrap();
                let rows = e.list("cookie", shared).unwrap();
                assert_eq!(rows.len(), usize::from(cookies));
                assert!(rows.iter().all(|r| r.key.part(0) == "allowed.test"));
            }
        }
    }
}
