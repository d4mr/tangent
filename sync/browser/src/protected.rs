//! Private model exchange. Only the native owner of a store participates.
//! Do not carry these values through a UI snapshot, the general JSON request
//! interface, the Chromium "shown" table, or a diagnostics callback.
mod native;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use tangent_sync::{Choice, Cookie, Engine, Error, Jar, cookies};

/// Per-device grants supplied by the native owner after user authorization.
/// These apply uniformly to all regular profiles. Cookie exclusions are keyed
/// by shared profile ID, as in the account protocol.
#[derive(Default)]
pub struct Grants {
    pub cookies: bool,
    pub excluded_sites: BTreeMap<String, BTreeSet<String>>,
}

impl Grants {
    pub(crate) fn apply(self, choice: &mut Choice) {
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

impl Profile<'_> {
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
    pub(super) fn allow_cookies() -> Grants {
        Grants {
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
    fn fixture() -> Cookie {
        serde_json::from_value(json!({"domain":"example.test","path":"/","name":"theme","value":"blue","secure":true,"http_only":false,"host_only":true,"same_site":"lax"})).unwrap()
    }

    /// A pair of synthetic cookie owners for the browser + local Worker test.
    /// A receipt requires a second exchange, as for an async platform write.
    #[derive(Default)]
    pub(crate) struct Model {
        pub(crate) sending: Option<String>,
        pub(crate) received: Option<String>,
        sent: bool,
        pending: bool,
        confirmed: bool,
    }

    impl Model {
        pub(crate) fn settled(&self) -> bool {
            self.confirmed
        }
    }

    impl Stores for Model {
        fn grants(&self, _: &[u8; 16]) -> Grants {
            allow_cookies()
        }
        fn exchange(&mut self, local: &str, p: &mut Profile<'_>) -> Result<(), Error> {
            if let Some(sending) = &self.sending {
                if local == sending && !self.sent {
                    p.site("example.test", SiteEvent::Join(&[fixture()]))?;
                    self.sent = true;
                }
                return Ok(());
            }
            p.receive_sites(
                |_| false,
                |change| {
                    assert!(change.site == "example.test" && change.set == [fixture()]);
                    assert_eq!(self.received.get_or_insert_with(|| local.into()), local);
                    self.confirmed = self.pending;
                    self.pending = true;
                    self.confirmed
                },
            )
        }
    }

    #[test]
    fn cookie_refusal_reaches_the_native_status_reply() {
        use tangent_sync::cookies::{Cause, Event};
        use tangent_sync::live::When;

        let root = std::env::temp_dir().join(tangent_sync::new_id());
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut peer = device(&net, allow_cookies());
        let mut session = peer.session().clone();
        session.device = Device::new("receiver");
        let mut browser = crate::Browser::new(crate::LABS[0]).unwrap();
        let start = json!({"op":"start","paused":true,"session":session,"directory":root});
        let owner = json!({"account":session.account,"cookies":true,"except":[]});
        assert!(browser.native_request(start, owner).0["error"].is_null());

        let site = "example.test";
        Jar::new(&mut peer, SHARED).signed_in(site, &[fixture()], START + 1000).unwrap();
        sync(&net, &mut peer);
        let port = browser.port().unwrap();
        assert!(port.with(When::AtOnce, move |engine| {
            sync(&net, engine);
            let now = net.0.borrow().now;
            let mut jar = Jar::new(engine, SHARED);
            let change = jar.changes(&|_| false, now).unwrap().remove(0);
            jar.confirm(&change, now).unwrap();
            let refusal = Event::Cookie { cause: Cause::ExpiredOverwrite, cookie: fixture() };
            jar.record(site, refusal, now + 1).unwrap();
        }));
        let tick = json!({"op":"tick","profile":[[SHARED,{"title":"Home"}]],"space":[]});
        let owner = json!({"account":session.account,"models":{}});
        let (reply, _) = browser.native_request(tick, owner);
        assert_eq!(reply["pausedCookieSites"], json!([[SHARED, site]]));
        port.close();
        assert!(browser.request(json!({"op":"stop","immediate":true}))["error"].is_null());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_authorized_cookie_fields_and_sites_participate() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let mut e = device(&net, Grants::default());
        profile(&mut e).site("example.test", SiteEvent::SignedIn(&[fixture()])).unwrap();
        assert_eq!(e.waiting().unwrap(), 0);
        let mut e = device(&net, allow_cookies());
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

    fn owner(full: bool) -> Value {
        let mut model = json!({"sites":{},"removedCookies":{},"blocked":[]});
        if full {
            model["sites"]["example.test"] = json!([fixture()]);
        }
        model
    }

    #[test]
    fn signing_in_or_out_reaches_the_other_device() {
        let net = Net::new(1, 2);
        net.0.borrow_mut().faults = false;
        let (mut a, mut b) = (device(&net, allow_cookies()), device(&net, allow_cookies()));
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
        let (mut a, mut b) = (device(&net, allow_cookies()), device(&net, allow_cookies()));
        for _ in 0..4 {
            native::submit(owner(true), &mut profile(&mut a)).unwrap();
            sync(&net, &mut a);
        }
        sync(&net, &mut b);
        native::submit(json!({}), &mut profile(&mut b)).unwrap();
        let given = native::submit(owner(false), &mut profile(&mut b)).unwrap();
        let mut renewed = fixture();
        renewed.value = "renewed".into();
        let mut here = owner(false);
        here["sites"]["example.test"] = json!([renewed]);
        here["changedSites"] = json!(["example.test"]);
        // As long as the browser didn't confirm that it wrote it, it's written.
        let again = native::submit(here.clone(), &mut profile(&mut b)).unwrap();
        assert_eq!(again["cookies"]["example.test"]["set"], json!([fixture()]));
        here["doneCookies"] = json!([given["cookies"]["example.test"]]);
        let left = native::submit(here, &mut profile(&mut b)).unwrap();
        assert!(left["cookies"].is_null());
        sync(&net, &mut b);
        sync(&net, &mut a);
        let mut full = owner(true);
        full["changedSites"] = json!([]);
        let given = native::submit(full, &mut profile(&mut a)).unwrap();
        assert_eq!(given["cookies"]["example.test"]["set"], json!([renewed]));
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
            for shared in [SHARED, "aa881122-3333-4444-8bbb-ff2300000002"] {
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
