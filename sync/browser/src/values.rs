//! Random histories of everything that's a single value under a name: settings, words, the zoom and permissions of sites, search shortcuts,
//! contact suggestions, and what extensions saved. They go through the same snapshots and answers as in `extras_mac.inc`,
//! `site_settings_mac.inc`, `extension_storage_mac.inc`, `form_history_mac.inc` and `browser_models_mac.inc`: the person or an extension goes on
//! while an answer is on its way, and an answer only changes what's still as it was in the snapshot.
//!
//! RUNS=10000 cargo test --release values, and SEED=<number> repeats one and prints its steps
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tangent_sync::{Choice, Engine, Session};

use crate::catalog::Catalog;
use crate::common::{Dice, Net, sync};
use crate::simulation::{PRINT, connection, session};

const SETTING: &str = "setting";
const FORM: &str = "form";
const DATA: &str = "extension-data";
const KINDS: [&str; 7] = [SETTING, "word", "site-setting/zoom", "permission", "search", FORM, DATA];
const HOME: &str = "00000000-0000-4000-8000-00000000aaaa";
const EXTENSIONS: [&str; 2] = ["aaaaaaaabbbbbbbbccccccccdddddddd", "eeeeeeeeffffffffgggggggghhhhhhhh"];

/// One kind in the browser.
#[derive(Clone, Default)]
struct Shelf {
    rows: BTreeMap<String, Value>,
    /// What went away and wasn't passed on yet. Storage reports what sync removed too.
    removed: BTreeSet<String>,
    /// As sync last saw or wrote it.
    base: BTreeMap<String, Value>,
    /// What sync's last write replaced, and what it asked for. Having one of them again looks like a write that failed, or one that worked. Nobody
    /// minds, because someone would have to choose the same within that second.
    before: BTreeMap<String, Option<Value>>,
    given: BTreeMap<String, Option<Value>>,
}

struct Browser {
    number: usize,
    engine: Option<Engine>,
    session: Session,
    catalog: Catalog,
    shelves: BTreeMap<&'static str, Shelf>,
    installed: BTreeSet<&'static str>,
    flight: Option<(BTreeMap<&'static str, Shelf>, Value)>,
}

/// What everyone has to have in the end: of each thing, the last edit. Of a contact suggestion, the last use.
type Truth = BTreeMap<(&'static str, String), (i64, Last)>;

#[derive(Clone, Debug, Default, PartialEq)]
enum Last {
    #[default]
    Gone,
    Is(Value),
    /// Someone used a suggestion before another device removed it, and only passed that on afterwards. It may stay or go.
    Either,
}

fn choice() -> Choice {
    let kinds = ["profile", "space", "device", SETTING, "word", "site-setting", "permission", "search", FORM, DATA];
    Choice { kinds: kinds.map(String::from).into(), ..Choice::default() }
}

/// Where the thing's other name, if it has one, is in the account.
fn owner(name: &str) -> &str {
    name.split_once('\n').unwrap().0
}

impl Browser {
    fn new(number: usize) -> Self {
        let session = session();
        let mut engine = Engine::open(connection(), session.clone(), choice()).unwrap();
        let catalog = Catalog::open(&mut engine, "1").unwrap();
        let mut shelves: BTreeMap<_, _> = KINDS.map(|k| (k, Shelf::default())).into();
        shelves.get_mut(SETTING).unwrap().rows = BTreeMap::from([("zoom".into(), json!(100)), ("enable_do_not_track".into(), json!(false))]);
        Browser { number, engine: Some(engine), session, catalog, shelves, installed: EXTENSIONS.into(), flight: None }
    }

    fn snapshot(&self) -> Value {
        let mut extras = json!({"removed":{},"storage":{},"extension":{}});
        for (kind, s) in self.shelves.iter().filter(|(kind, _)| ![SETTING, FORM, DATA].contains(kind)) {
            extras[kind] = json!(s.rows);
            extras["removed"][kind] = json!(s.removed);
        }
        for id in &self.installed {
            let s = &self.shelves[DATA];
            let mine = |name: &&String| owner(name) == *id;
            let short = |name: &String| name.split_once('\n').unwrap().1.to_string();
            let values: BTreeMap<String, &Value> = s.rows.iter().filter(|(n, _)| mine(n)).map(|(n, v)| (short(n), v)).collect();
            let removed: Vec<String> = s.removed.iter().filter(mine).map(short).collect();
            extras["storage"][id] = json!({"values":values,"removed":removed});
            extras["extension"][id] = json!({"store":"chrome","version":"1.0","enabled":true});
        }
        let forms = &self.shelves[FORM];
        json!({
            "profile": [[HOME, {"title":"Home"}]],
            "space": [[HOME, {"title":"Personal","profile":HOME,"icon":"x"}]],
            "removed": {"space":[],"profile":[]},
            "prefs": {HOME: self.shelves[SETTING].rows},
            "extras": {HOME: extras},
            "forms": {HOME: {"rows":forms.rows,"removed":forms.removed}},
        })
    }

    /// What the account has under the names that the browser uses.
    fn account(&self) -> BTreeMap<(&'static str, String), Value> {
        let engine = self.engine.as_ref().unwrap();
        let Some(profile) = engine.list("profile", "").unwrap().into_iter().next() else { return BTreeMap::new() };
        let mut all = BTreeMap::new();
        for kind in KINDS {
            for c in engine.list(kind.split('/').next().unwrap(), &profile.key.name).unwrap() {
                let Some(v) = c.value else { continue };
                let (name, v) = match kind {
                    SETTING if c.key.name == "do-not-track" => ("enable_do_not_track".to_string(), v),
                    FORM => (c.key.name, v["used"].clone()),
                    DATA => (c.key.name, v["data"].clone()),
                    _ => (c.key.name, v),
                };
                all.insert((kind, name), v);
            }
        }
        all
    }

    fn ask(&mut self, now: i64, truth: &mut Truth) {
        if self.flight.is_some() {
            return;
        }
        if PRINT.get() {
            println!("   {} looks", self.number);
        }
        let (before, theirs) = (self.snapshot(), self.account());
        let reply = self.catalog.exchange(self.engine.as_mut().unwrap(), &before, None, now).unwrap();
        for (kind, s) in &mut self.shelves {
            let names: BTreeSet<_> = s.base.keys().chain(s.rows.keys()).chain(&s.removed).cloned().collect();
            for name in names {
                let (old, new) = (s.base.get(&name), s.rows.get(&name));
                // Giving it what the account already has isn't an edit.
                let is = |m: &BTreeMap<String, Option<Value>>| m.get(&name).is_some_and(|v| v.as_ref() == new);
                let by_sync = is(&s.given) || is(&s.before) && !s.removed.contains(&name);
                // Taking away what has just arrived counts, and so does a suggestion that the account has too, because it's only a text.
                let went = new.is_none() && s.removed.contains(&name) && (*kind == FORM || s.given.contains_key(&name));
                if (old != new || went) && theirs.get(&(*kind, name.clone())) != new && !by_sync {
                    let time = new.filter(|_| *kind == FORM).and_then(Value::as_i64).unwrap_or(now);
                    if PRINT.get() {
                        println!("   {} changed {kind} {name:?} to {new:?}", self.number);
                    }
                    let last = truth.entry((kind, name)).or_default();
                    if time > last.0 {
                        *last = (time, new.cloned().map_or(Last::Gone, Last::Is));
                    } else if last.1 == Last::Gone {
                        last.1 = Last::Either;
                    }
                }
            }
            s.base = s.rows.clone();
            s.before.clear();
            s.given.clear();
        }
        self.flight = Some((self.shelves.clone(), reply));
    }

    fn apply(&mut self) -> bool {
        let Some((before, reply)) = self.flight.take() else { return false };
        let actions = reply["actions"].as_array().cloned().unwrap_or_default();
        if PRINT.get() {
            println!("   {} gets {}", self.number, json!(actions));
        }
        let same = |kind: &str, s: &Shelf| before[kind].rows == s.rows && before[kind].removed == s.removed;
        let forms = same(FORM, &self.shelves[FORM]);
        let shelves = &mut self.shelves;
        let mut write = |kind: &'static str, name: String, v: Option<&Value>| {
            let s = shelves.get_mut(kind).unwrap();
            let v = v.cloned();
            s.given.insert(name.clone(), v.clone());
            if before[kind].rows.get(&name) != s.rows.get(&name) || before[kind].removed.contains(&name) != s.removed.contains(&name) {
                return;
            }
            s.before.insert(name.clone(), s.rows.get(&name).cloned());
            if let Some(v) = v {
                s.removed.remove(&name);
                s.base.insert(name.clone(), v.clone());
                s.rows.insert(name, v);
            } else {
                s.base.remove(&name);
                if s.rows.remove(&name).is_some() && kind == DATA {
                    s.removed.insert(name); // the same event as if the extension did it
                }
            }
        };
        let mut seen = vec![];
        for action in &actions {
            let key = action["key"].as_str().unwrap_or_default();
            match action["part"].as_str().unwrap() {
                "setting" => write(SETTING, key.into(), Some(&action["value"])),
                DATA => {
                    for (name, v) in action["set"].as_object().unwrap() {
                        write(DATA, format!("{key}\n{name}"), Some(v)); // null is a value here
                    }
                    for name in action["remove"].as_array().unwrap() {
                        write(DATA, format!("{key}\n{}", name.as_str().unwrap()), None);
                    }
                    seen.push((DATA, key));
                }
                FORM if !forms => {}
                FORM => {
                    for (name, v) in action["set"].as_object().into_iter().flatten() {
                        write(FORM, name.clone(), Some(v));
                    }
                    for name in action["remove"].as_array().into_iter().flatten() {
                        write(FORM, name.as_str().unwrap().into(), None);
                    }
                    seen.push((FORM, ""));
                }
                "observedExtra" => seen.push((KINDS.into_iter().find(|k| *k == key).unwrap(), "")),
                "history" | "device" => {}
                part => write(KINDS.into_iter().find(|k| *k == part).unwrap_or_else(|| panic!("{action}")), key.into(), Some(&action["value"]).filter(|v| !v.is_null())),
            }
        }
        for (kind, of) in seen {
            self.observed(kind, &before, |name| of.is_empty() || owner(name) == of);
        }
        !actions.is_empty() || reply["joining"] == true || reply["deferred"] == true
    }

    /// Sync has seen these removals.
    fn observed(&mut self, kind: &'static str, before: &BTreeMap<&'static str, Shelf>, of: impl Fn(&str) -> bool) {
        let s = self.shelves.get_mut(kind).unwrap();
        s.removed.retain(|name| !(of(name) && before[kind].removed.contains(name)));
    }

    fn edit(&mut self, dice: &mut Dice, n: &mut usize, now: i64) -> String {
        *n += 1;
        let kind = KINDS[dice.roll(KINDS.len())];
        let one = dice.roll(2);
        let name = match kind {
            SETTING => ["zoom", "enable_do_not_track"][one].to_string(),
            "word" => ["tangent", "secant"][one].into(),
            "site-setting/zoom" => ["zoom\na.test", "zoom\nb.test"][one].into(),
            "permission" => ["camera\nhttps://a.test\n*", "microphone\nhttps://a.test\n*"][one].into(),
            "search" => ["00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002"][one].into(),
            FORM => ["city\nBergen", "name\nAda"][one].into(),
            _ => format!("{}\n{}", EXTENSIONS[one], ["palette", "size"][dice.roll(2)]),
        };
        let s = self.shelves.get_mut(kind).unwrap();
        if kind == DATA && !self.installed.contains(owner(&name)) {
            return "nothing".into();
        }
        if kind != SETTING && s.rows.contains_key(&name) && dice.chance(35.0) {
            s.rows.remove(&name);
            s.removed.insert(name.clone());
            return format!("remove {kind} {name:?}");
        }
        // Often something that was there before.
        let i = if dice.chance(40.0) { dice.roll(3) } else { 3 + *n % 70 };
        let v = match kind {
            SETTING if one == 1 => json!(s.rows[&name] == false),
            SETTING | "site-setting/zoom" => json!(50 + i),
            "word" => json!(true),
            "permission" => json!({"state":if i % 2 == 0 { "allow" } else { "block" }}),
            "search" => json!({"title":"Search","keyword":format!("k{one}"),"url":format!("https://{i}.test/?q={{searchTerms}}")}),
            FORM => json!(now / 1000 * 1000),
            _ if i == 2 => Value::Null,
            _ => json!({"v":i}),
        };
        s.removed.remove(&name);
        s.rows.insert(name.clone(), v.clone());
        format!("set {kind} {name:?} {v}")
    }

    /// What was removed right before quitting may come back.
    fn restart(&mut self) {
        let db = self.engine.take().unwrap().close();
        self.engine = Some(Engine::open(db, self.session.clone(), choice()).unwrap());
        self.catalog = Catalog::open(self.engine.as_mut().unwrap(), "1").unwrap();
        self.flight = None;
    }

    fn quiet(&self) -> bool {
        self.flight.is_none() && self.shelves.values().all(|s| s.removed.is_empty() && s.given.is_empty())
    }

    fn view(&self) -> BTreeMap<(&'static str, String), Value> {
        self.shelves.iter().flat_map(|(kind, s)| s.rows.iter().map(|(name, v)| ((*kind, name.clone()), v.clone()))).collect()
    }
}

fn settle(all: &mut [Browser], net: &Net, truth: &mut Truth) -> Result<(), String> {
    net.0.borrow_mut().faults = false;
    let mut quiet = 0;
    for _ in 0..40 {
        let (mut busy, last) = (false, net.0.borrow().store.last);
        for b in all.iter_mut() {
            net.0.borrow_mut().now += 1000;
            let now = net.0.borrow().now;
            b.ask(now, truth);
            busy |= b.apply();
            sync(b.engine.as_mut().unwrap(), net, &|| net.0.borrow().now).map_err(|e| format!("{e:?}"))?;
        }
        quiet = if busy || net.0.borrow().store.last != last { 0 } else { quiet + 1 };
        if quiet == 3 {
            return Ok(());
        }
    }
    Err("it doesn't come to rest".into())
}

fn history(seed: u64, print: bool) -> Result<(), String> {
    let (mut dice, net) = (Dice(seed), Net::new(1, seed));
    let (mut truth, mut n) = (Truth::new(), 0);
    let mut all: Vec<Browser> = (0..2 + dice.roll(2)).map(Browser::new).collect();
    settle(&mut all, &net, &mut truth)?;
    PRINT.set(print);
    truth = all[0].view().into_iter().map(|(id, v)| (id, (0, Last::Is(v)))).collect();
    for _ in 0..10 + dice.roll(60) {
        let i = dice.roll(all.len());
        net.0.borrow_mut().now += 1000 + dice.roll(2000) as i64;
        net.0.borrow_mut().faults = true;
        let now = net.0.borrow().now;
        let b = &mut all[i];
        let did = match dice.roll(12) {
            0..4 => b.edit(&mut dice, &mut n, now),
            4..6 => {
                b.ask(now, &mut truth);
                "ask".into()
            }
            6..9 => {
                b.apply();
                "apply".into()
            }
            9 if b.quiet() => {
                b.restart();
                "restart".into()
            }
            _ => {
                sync(b.engine.as_mut().unwrap(), &net, &|| net.0.borrow().now).ok();
                "sync".into()
            }
        };
        if print {
            println!("{i}: {did}");
        }
    }
    settle(&mut all, &net, &mut truth)?;
    let first = all[0].view();
    for (i, b) in all.iter().enumerate() {
        let here = b.view();
        for id in here.keys().chain(truth.keys()) {
            let right = match truth.get(id).map_or(&Last::Gone, |t| &t.1) {
                Last::Either => here.get(id) == first.get(id),
                Last::Is(v) => here.get(id) == Some(v),
                Last::Gone => !here.contains_key(id),
            };
            if !right {
                return Err(format!("{i} has {:?} instead of {:?} for {id:?}", here.get(id), truth.get(id)));
            }
        }
    }
    Ok(())
}

#[test]
fn simulated_values_agree() {
    crate::simulation::many(history);
}

#[test]
fn a_removal_by_sync_does_not_delete_a_later_extension_value() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engine = Browser::new(0).engine.unwrap();
    let now = net.0.borrow().now;
    sync(&mut engine, &net, &|| now).unwrap();
    let id = EXTENSIONS[0];
    let key = tangent_sync::Key::of(DATA, HOME, &[id, "key"]);
    let read = |engine: &mut Engine, at, values: Value, removed: Value| {
        let extras = json!({"storage":{id:{"values":values,"removed":removed}}});
        let mut actions = Vec::new();
        crate::extension_storage::exchange(engine, HOME, HOME, &extras, now + at, &mut actions).unwrap();
        actions
    };
    read(&mut engine, 1, json!({}), json!([]));
    read(&mut engine, 2, json!({"key":1}), json!([]));
    engine.put_back(vec![(key.clone(), None)], now + 3).unwrap();
    assert_eq!(read(&mut engine, 4, json!({"key":1}), json!([]))[0]["remove"], json!(["key"]));
    engine.put_back(vec![(key.clone(), Some(json!({"data":2})))], now + 5).unwrap();
    assert_eq!(read(&mut engine, 6, json!({}), json!(["key"]))[0]["set"]["key"], 2);
    assert_eq!(engine.get(&key).unwrap().unwrap().value, Some(json!({"data":2})));
}

#[test]
fn a_setting_can_be_changed_back_to_what_sync_once_gave() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engine = Browser::new(0).engine.unwrap();
    let mut bridge = tangent_sync_chromium::Bridge::open(&mut engine, "test", "1").unwrap();
    let now = net.0.borrow().now;
    sync(&mut engine, &net, &|| now).unwrap();
    bridge.offer(&mut engine, "", "profile", vec![(HOME.into(), json!({"title":"Home"}))], now).unwrap();
    bridge.join(&mut engine, &[""], now).unwrap();
    sync(&mut engine, &net, &|| now).unwrap();
    let key = tangent_sync::Key::new(SETTING, HOME, "zoom");
    let zoom = |value| vec![("zoom".into(), json!(value))];
    bridge.offer(&mut engine, HOME, SETTING, zoom(100), now).unwrap();
    bridge.join(&mut engine, &[HOME], now).unwrap();
    sync(&mut engine, &net, &|| now).unwrap();
    engine.put_back(vec![(key.clone(), Some(json!(110)))], now + 1).unwrap();
    assert_eq!(bridge.take(&engine, HOME, SETTING).unwrap()[0].value, Some(json!(110)));
    bridge.offer(&mut engine, HOME, SETTING, zoom(120), now + 2).unwrap();
    assert_eq!(engine.get(&key).unwrap().unwrap().value, Some(json!(120)));
    bridge.offer(&mut engine, HOME, SETTING, zoom(110), now + 3).unwrap();
    assert_eq!(engine.get(&key).unwrap().unwrap().value, Some(json!(110)));
}
