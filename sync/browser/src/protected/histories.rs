//! Random histories of cards and IBANs in two or three browsers. The model follows
//! `AccountPayments` in `protected_models_mac.inc`. The person goes on while an answer is on its way, an answer to an older state is
//! dropped, writes get lost, and Chromium gives an IBAN its own ID.
//!
//! RUNS=10000 cargo test --release protected::histories, and SEED=<number> repeats one and prints its steps
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use tangent_sync::{Engine, Key};

use super::tests::{SHARED, all_kinds, device};
use super::{Profile, native};
use crate::common::{Dice, Net, sync};

const KINDS: [&str; 2] = ["card", "iban"];

/// One kind in the browser's own store.
#[derive(Default)]
struct Shelf {
    rows: BTreeMap<String, Value>,
    /// By the person, and not passed on yet. Only what sync may know: it read or wrote it.
    removed: BTreeSet<String>,
    known: BTreeSet<String>,
    /// As sync last saw or wrote it.
    base: BTreeMap<String, Value>,
    /// What sync's last writes replaced, and what it asked for. Having one of them looks like a write that failed, or one that worked. Nobody
    /// minds, because a person would have to enter the same within that second.
    before: BTreeMap<String, Value>,
    given: BTreeMap<String, Value>,
    /// Chromium's ID of an IBAN, and the one it came with.
    ids: BTreeMap<String, String>,
}

struct Browser {
    engine: Engine,
    shelves: BTreeMap<&'static str, Shelf>,
    /// The payment data changed since it was read.
    dirty: bool,
    flight: Option<(Value, Value)>,
    /// The person changed something since it left.
    late: bool,
}

/// Cards and IBANs are only compared by their number, because their IDs can differ.
fn name(kind: &str, _id: &str, v: &Value) -> String {
    match kind {
        "card" => format!("card {}", v["number"]),
        _ => format!("iban {}", v["iban"]),
    }
}

/// What everyone has to have in the end: of each thing, the last edit.
type Truth = BTreeMap<String, (i64, Option<Value>)>;

impl Browser {
    fn ask(&mut self, now: i64, truth: &mut Truth) {
        if self.flight.is_some() {
            return;
        }
        self.late = false;
        let mut model = json!({});
        for (kind, s) in self.shelves.iter_mut().filter(|_| self.dirty) {
            s.known.extend(s.rows.keys().cloned());
            model[kind] = json!({"rows":s.rows,"removed":s.removed,"ids":s.ids});
        }
        let theirs: BTreeMap<_, _> = KINDS.iter().flat_map(|k| self.engine.list(k, SHARED).unwrap()).filter_map(|c| c.value.map(|v| (name(&c.key.kind, &c.key.name, &v), v))).collect();
        let reply = native::submit(model.clone(), &mut Profile { engine: &mut self.engine, shared: SHARED, now }).unwrap();
        for (kind, s) in &mut self.shelves {
            if reply["observed"][*kind] != true || model[*kind].is_null() {
                continue;
            }
            let ids: BTreeSet<_> = s.base.keys().chain(s.rows.keys()).cloned().collect();
            for id in ids {
                let (old, new) = (s.base.get(&id), s.rows.get(&id));
                // Giving it what the account already has isn't an edit.
                let Some(name) = new.or(old).filter(|_| old != new).map(|v| name(kind, &id, v)) else { continue };
                if theirs.get(&name) != new && (new.is_none() || s.before.get(&id) != new && s.given.get(&id) != new) {
                    truth.insert(name, (now, new.cloned()));
                }
            }
            s.base = s.rows.clone();
            s.before.clear();
            s.given.retain(|id, v| !s.rows.contains_key(id) && theirs.contains_key(&name(kind, id, v)));
            s.given.extend(reply["write"][*kind].as_object().into_iter().flatten().map(|(id, v)| (id.clone(), v.clone())));
        }
        // `refresh` counts even if the rest is too late.
        if KINDS.iter().any(|k| reply["refresh"][*k] == true) {
            self.dirty = true;
        }
        if model != json!({}) {
            self.flight = Some((model, reply));
        }
    }

    fn apply(&mut self, dice: &mut Dice, losing: bool) {
        let Some((model, reply)) = self.flight.take() else { return };
        for (kind, s) in &mut self.shelves {
            let before = &model[*kind];
            if before.is_null() {
                continue;
            }
            if reply["observed"][*kind] != true {
                continue;
            }
            s.known = before["rows"].as_object().unwrap().keys().cloned().collect();
            for id in before["removed"].as_array().unwrap() {
                s.removed.remove(id.as_str().unwrap());
            }
            for id in before["ids"].as_object().unwrap().keys() {
                s.ids.remove(id);
            }
            if self.late {
                continue;
            }
            let writes = reply["write"][*kind].as_object().cloned().unwrap_or_default();
            self.dirty |= !writes.is_empty();
            for (id, v) in writes {
                if losing && dice.chance(10.0) {
                    continue;
                }
                if let Some(old) = s.rows.get(&id) {
                    s.before.insert(id.clone(), old.clone());
                }
                if v.is_null() {
                    s.rows.remove(&id);
                    s.base.remove(&id);
                    continue;
                }
                let name = id.clone();
                let id = if *kind == "iban" && !s.rows.contains_key(&id) { new_id(dice) } else { id };
                if id != name {
                    s.ids.insert(id.clone(), name);
                }
                s.known.insert(id.clone());
                s.rows.insert(id.clone(), v.clone());
                s.base.insert(id, v);
            }
        }
    }

    /// An answer that's on its way is about what was there before.
    fn edit(&mut self, dice: &mut Dice, n: &mut usize) -> String {
        *n += 1;
        let kind = KINDS[dice.roll(KINDS.len())];
        let s = self.shelves.get_mut(kind).unwrap();
        let ids: Vec<String> = s.rows.keys().cloned().collect();
        let id = if ids.is_empty() || dice.chance(30.0) { new_id(dice) } else { ids[dice.roll(ids.len())].clone() };
        self.dirty = true;
        self.late = true;
        if s.rows.contains_key(&id) && dice.chance(40.0) {
            s.rows.remove(&id);
            if s.known.contains(&id) {
                s.removed.insert(id.clone());
            }
            return format!("remove {kind} {id:?}");
        }
        s.removed.remove(&id);
        let old = s.rows.get(&id).cloned();
        // Often something that was there before.
        let text = format!("v{}", if dice.chance(30.0) { dice.roll(3) } else { 10 + *n });
        let row = match kind {
            "card" => json!({"number":old.map_or(json!(format!("4242{:012}", *n)), |o| o["number"].clone()),"month":1,"year":2035,"holder":text}),
            _ => json!({"iban":old.map_or(json!(format!("DE{:020}", *n)), |o| o["iban"].clone()),"nickname":text}),
        };
        s.rows.insert(id.clone(), row);
        format!("set {kind} {id:?} {text}")
    }

    fn restart(&mut self) {
        self.flight = None;
        self.dirty = true;
    }

    fn view(&self) -> BTreeMap<String, Value> {
        self.shelves.iter().flat_map(|(kind, s)| s.rows.iter().map(|(id, v)| (name(kind, id, v), v.clone()))).collect()
    }
}

fn new_id(dice: &mut Dice) -> String {
    format!("{:08x}-0000-4000-8000-{:012x}", dice.roll(usize::MAX) as u32, dice.roll(1 << 47))
}

fn history(seed: u64, print: bool) -> Result<(), String> {
    let (mut dice, net) = (Dice(seed), Net::new(1, seed));
    net.0.borrow_mut().faults = false;
    let (mut truth, mut n) = (Truth::new(), 0);
    let mut all: Vec<Browser> = (0..2 + dice.roll(2))
        .map(|_| Browser { engine: device(&net, all_kinds()), shelves: KINDS.map(|k| (k, Shelf::default())).into(), dirty: true, flight: None, late: false })
        .collect();
    for b in &mut all {
        b.ask(net.0.borrow().now, &mut truth);
        b.apply(&mut dice, false);
    }
    for _ in 0..10 + dice.roll(60) {
        let i = dice.roll(all.len());
        net.0.borrow_mut().now += 1 + dice.roll(3000) as i64;
        net.0.borrow_mut().faults = true;
        let now = net.0.borrow().now;
        let b = &mut all[i];
        let did = match dice.roll(11) {
            0..3 => b.edit(&mut dice, &mut n),
            3..6 => {
                b.ask(now, &mut truth);
                "ask".into()
            }
            6..8 => {
                b.apply(&mut dice, true);
                "apply".into()
            }
            // What was removed right before quitting may come back, and so may an IBAN that arrived then.
            10 if b.shelves.values().all(|s| s.removed.is_empty() && s.ids.is_empty()) => {
                b.restart();
                "restart".into()
            }
            _ => {
                sync(&mut b.engine, &net, &|| net.0.borrow().now).ok();
                "sync".into()
            }
        };
        if print {
            println!("{i}: {did}");
        }
    }
    net.0.borrow_mut().faults = false;
    for round in 0..12 {
        for b in &mut all {
            net.0.borrow_mut().now += 1000;
            let now = net.0.borrow().now;
            b.ask(now, &mut truth);
            b.apply(&mut dice, false);
            sync(&mut b.engine, &net, &|| net.0.borrow().now).map_err(|e| format!("{e:?}"))?;
        }
        if print {
            let short = |b: &Browser| b.view().into_iter().map(|(id, v)| format!("{id:?} {} {}", v["holder"], v["nickname"])).collect::<Vec<_>>();
            println!("settled {round}: {:?}", all.iter().map(short).collect::<Vec<_>>());
        }
    }
    let wanted: BTreeMap<_, _> = truth.into_iter().filter_map(|(id, (_, v))| Some((id, v?))).collect();
    for (i, b) in all.iter().enumerate() {
        let (here, short) = (b.view(), |v: Option<&Value>| v.map_or("nothing".into(), |v| json!([v["holder"], v["nickname"]]).to_string()));
        if let Some(id) = here.keys().chain(wanted.keys()).find(|id| here.get(*id) != wanted.get(*id)) {
            return Err(format!("{i} has {} instead of {} for {id:?}", short(here.get(id)), short(wanted.get(id))));
        }
        if b.shelves.values().any(|s| s.rows.len() != s.base.len()) {
            return Err(format!("{i} has something twice"));
        }
    }
    Ok(())
}

#[test]
fn simulated_stores_agree() {
    crate::simulation::many(history);
}

/// Only what was here before signing in has to be compared with everything in the account.
#[test]
fn saving_something_new_does_not_read_everything_again() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engine = device(&net, all_kinds());
    let card = "aa881122-3333-4444-8bbb-ff2300000002";
    let row = json!({"number":"4242424242424242","month":1,"year":2035});
    for rows in [json!({}), json!({card:row})] {
        let now = net.0.borrow().now;
        native::submit(json!({"card":{"rows":rows,"removed":[]}}), &mut Profile { engine: &mut engine, shared: SHARED, now }).unwrap();
        assert!(!engine.must_read_everything(now).unwrap());
    }
    assert_eq!(engine.get(&Key::new("card", SHARED, card)).unwrap().unwrap().value, Some(row));
    assert_eq!(engine.waiting().unwrap(), 1);
}

#[test]
fn a_removal_before_sync_ever_saw_the_card_leaves_the_account_alone() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engine = device(&net, all_kinds());
    let now = net.0.borrow().now;
    let card = "aa881122-3333-4444-8bbb-ff2300000002";
    let row = json!({"number":"4242424242424242","month":1,"year":2035});
    let key = Key::new("card", SHARED, card);
    let mut p = Profile { engine: &mut engine, shared: SHARED, now };
    native::submit(json!({"card":{"rows":{},"removed":[]}}), &mut p).unwrap();
    p.engine.put_back(vec![(key.clone(), Some(row.clone()))], now + 1).unwrap();
    p.now += 2;
    let reply = native::submit(json!({"card":{"rows":{},"removed":[card]}}), &mut p).unwrap();
    assert_eq!(reply["write"]["card"][card], row);
    assert_eq!(p.engine.get(&key).unwrap().unwrap().value, Some(row));
}

#[test]
fn the_same_card_can_be_saved_again_after_an_incoming_deletion() {
    let net = Net::new(1, 1);
    net.0.borrow_mut().faults = false;
    let mut engine = device(&net, all_kinds());
    let now = net.0.borrow().now;
    let card = "aa881122-3333-4444-8bbb-ff2300000002";
    let row = json!({"number":"4242424242424242","month":1,"year":2035});
    let key = Key::new("card", SHARED, card);
    let mut p = Profile { engine: &mut engine, shared: SHARED, now };
    let read = |p: &mut Profile, rows: Value| {
        p.now += 1;
        native::submit(json!({"card":{"rows":rows,"removed":[]}}), p).unwrap()
    };
    read(&mut p, json!({}));
    read(&mut p, json!({card:row}));
    p.engine.put_back(vec![(key.clone(), None)], p.now + 1).unwrap();
    assert_eq!(read(&mut p, json!({card:row}))["write"]["card"].get(card), Some(&Value::Null));
    read(&mut p, json!({}));
    read(&mut p, json!({card:row}));
    assert_eq!(p.engine.get(&key).unwrap().unwrap().value, Some(row));
}
