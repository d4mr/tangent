//! What the recorder saw and what the account already knows can differ.
#[path = "../../client/tests/common/memory.rs"]
mod memory;

use memory::{Net, START};
use rusqlite::Connection;
use serde_json::{Value, json};
use tangent_sync::crypto::Master;
use tangent_sync::wire::Bytes;
use tangent_sync::{Choice, Contents, Device, Engine, Key, Session};
use tangent_sync_chromium::{Bridge, Entity, Message, Type, cache_guid, types};

const HOME: &str = "10000000-0000-4000-8000-000000000001";
const WORK: &str = "10000000-0000-4000-8000-000000000002";
const SPACE: &str = "20000000-0000-4000-8000-000000000001";
const PAGE: &str = "https://page.test/";
const OTHER: &str = "https://other.test/";
const HOUR: i64 = 3_600_000;

struct Store {
    engine: Engine,
    bridge: Bridge,
    net: Net,
    home: String,
}

fn entry(t: Type, name: &str, value: Value, version: i64, time: i64) -> Entity {
    let contents = types::write(t, name, &value).unwrap();
    let hash = t.hash(&types::tag(t, name, &contents));
    Entity { hash, contents, version, time, ..Entity::default() }
}

impl Store {
    fn new() -> Self {
        let session = Session { account: Bytes([1; 16]), device: Device::new("here"), master: Master::new(1), old: vec![] };
        let kinds = ["profile", "space", "visit", "visits-deleted", "form", "password", "tabs"].map(String::from).into();
        let mut engine = Engine::open(Connection::open_in_memory().unwrap(), session, Choice { kinds, ..Default::default() }).unwrap();
        let mut bridge = Bridge::open(&mut engine, "here", "1").unwrap();
        let net = Net::new(1, 1);
        net.0.borrow_mut().faults = false;
        memory::sync(&mut engine, &net, &|| START).unwrap();
        let profiles = [(HOME, "Home"), (WORK, "Work")].map(|(id, title)| entry(Type::Profiles, id, json!({"title":title}), -1, START));
        let space = entry(Type::Spaces, SPACE, json!({"title":"Study","profile":HOME}), -1, START);
        for (t, rows) in [(Type::Profiles, profiles.to_vec()), (Type::Spaces, vec![space])] {
            bridge.start(&mut engine, "", t, None).unwrap();
            bridge.commit(&mut engine, "", t, rows, START).unwrap();
            bridge.join(&mut engine, &[""], START).unwrap();
            bridge.updates(&mut engine, "", t).unwrap();
        }
        memory::sync(&mut engine, &net, &|| START).unwrap();
        let home = bridge.shared(&engine, "profile", HOME).unwrap().unwrap();
        Self { engine, bridge, net, home }
    }

    fn sync(&mut self, server: i64, local: i64) {
        self.net.0.borrow_mut().now = server;
        memory::sync(&mut self.engine, &self.net, &|| local).unwrap();
    }

    fn commit(&mut self, t: Type, e: Entity, now: i64) -> i64 {
        let done = self.bridge.commit(&mut self.engine, HOME, t, vec![e], now).unwrap();
        assert!(done.later.is_empty());
        done.number
    }

    fn list(&mut self, visits: Vec<Message>, now: i64) {
        self.bridge.add_visits(&mut self.engine, HOME, visits, now).unwrap();
    }

    fn urls(&self) -> Vec<String> {
        let mut urls: Vec<_> = self.engine.list("visit", &self.home).unwrap().into_iter().filter_map(|c| Some(c.value?["url"].as_str()?.to_owned())).collect();
        urls.sort();
        urls
    }

    fn get(&self, key: &Key) -> Contents {
        self.engine.get(key).unwrap().unwrap()
    }

    fn updates(&mut self) -> Vec<Entity> {
        self.bridge.updates(&mut self.engine, HOME, Type::Visits).unwrap().entities
    }
}

// A separate chain end, even if its timestamp coincides with another one.
fn visit(origin: &str, id: i64, micros: i64, url: &str) -> Message {
    let (mut row, mut end) = (Message::default(), Message::default());
    end.add(1, id);
    end.add(2, url);
    end.add(3, "Title");
    row.add(1, types::to_micros(START).unwrap() + micros);
    row.add(2, origin);
    row.add(3, end);
    let mut transition = Message::default();
    transition.add(1, 0);
    row.add(4, transition);
    row
}

fn record(home: &str, row: &Message) -> (Key, Value) {
    let origin = row.text(2).unwrap();
    let mut value = types::read(Type::Visits, row);
    value["device"] = json!(origin);
    (Key::new("visit", home, &types::name(Type::Visits, row, origin).unwrap()), value)
}

#[test]
fn a_clear_during_listing_keeps_the_revisit_and_the_other_url() {
    let mut s = Store::new();
    let old = visit("here", 1, 7, PAGE);
    let other = visit("here", 2, 8, OTHER);
    s.list(vec![old.clone(), other.clone()], START);
    let untouched = s.get(&record(&s.home, &other).0);
    let clear = entry(Type::VisitDeletions, "clear", json!({"url":PAGE}), -1, START + 1);
    s.commit(Type::VisitDeletions, clear.clone(), START + 1);
    let again = visit("here", 3, 2000, PAGE);
    s.list(vec![old.clone(), again.clone()], START + 2);
    s.commit(Type::VisitDeletions, clear, START + 3);
    assert_eq!(s.get(&record(&s.home, &other).0), untouched);
    assert!(s.get(&record(&s.home, &old).0).deleted);
    assert!(!s.get(&record(&s.home, &again).0).deleted);
    assert_eq!(s.urls(), [OTHER, PAGE]);
}

#[test]
fn a_fast_clock_does_not_bring_back_a_cleared_page() {
    let mut s = Store::new();
    s.sync(START, START + HOUR);
    let at = START + HOUR + 60_000;
    let cutoff = (at - START) * 1000;
    let known = visit("here", 1, cutoff - 2000, PAGE);
    let peer = visit("peer", 2, HOUR * 500, PAGE);
    s.list(vec![known.clone(), peer.clone()], at);
    let untouched = s.get(&record(&s.home, &peer).0);
    let clear = entry(Type::VisitDeletions, "clear", json!({"url":PAGE}), -1, at);
    s.commit(Type::VisitDeletions, clear, at);
    let directive = s.get(&Type::VisitDeletions.key(&s.home, "clear"));
    assert_eq!(directive.time, at - HOUR);
    assert_eq!(directive.value, Some(json!({"url":PAGE})));

    // The directive's acknowledgement can outlive the browser's pending
    // queue. A listed page and a live offer can still be on their way.
    s.bridge = Bridge::open(&mut s.engine, "here", "1").unwrap();
    let before = visit(&cache_guid(&s.engine), 3, cutoff - 1000, PAGE);
    let boundary = visit("here", 4, cutoff + 999, PAGE);
    let again = visit("here", 5, cutoff + 1000, PAGE);
    s.list(vec![before, boundary, again.clone(), peer], at + 1);
    s.commit(Type::Visits, offer(visit("here", 6, cutoff - 1, PAGE)), at + 2);
    assert_eq!(s.get(&untouched.key), untouched);
    assert!(!s.get(&record(&s.home, &again).0).deleted);
    assert!(s.get(&record(&s.home, &known).0).deleted);
    assert_eq!(s.urls(), [PAGE, PAGE]);
}

#[test]
fn a_slow_clock_does_not_erase_a_revisit() {
    let mut s = Store::new();
    s.sync(START, START - HOUR);
    let at = START - HOUR;
    let clear = entry(Type::VisitDeletions, "clear", json!({"url":PAGE}), -1, at);
    s.commit(Type::VisitDeletions, clear, at);
    let later = visit("here", 1, (1 - HOUR) * 1000, PAGE);
    let peer = visit("peer", 2, -1000, PAGE);
    s.list(vec![later.clone(), peer], at + 2);
    assert_eq!(s.urls(), [PAGE]);
    assert!(!s.get(&record(&s.home, &later).0).deleted);
}

#[test]
fn a_device_has_one_history_storage_key_per_microsecond() {
    let mut s = Store::new();
    let first = visit("here", 1, 7, PAGE);
    let second = visit("here", 2, 7, OTHER);
    assert_eq!(offer(first.clone()).hash, offer(second.clone()).hash);
    s.list(vec![second, first, visit("here", 3, 8, "https://next.test/")], START);
    let urls = s.urls();
    assert_eq!(urls.len(), 2);
    assert_eq!(urls[0], "https://next.test/");
    assert!(matches!(urls[1].as_str(), PAGE | OTHER));
}

#[test]
fn rejoining_after_a_timestamp_collision_keeps_both_origins() {
    let mut s = Store::new();
    let own = visit("here", 1, 7, PAGE);
    s.list(vec![own.clone()], START);
    let untouched = s.get(&record(&s.home, &own).0);
    let (key, value) = record(&s.home, &visit("peer", 2, 7, OTHER));
    s.engine.edit(key.clone(), value, START).unwrap();
    let foreign = s.get(&key);
    s.engine.arrive_again_one(&key).unwrap();
    let [given]: [Entity; 1] = s.updates().try_into().unwrap();
    assert_ne!(given.contents.number(1), own.number(1));
    assert_eq!(given.contents.messages(3)[0].number(1), Some(2));
    s.sync(START, START);
    assert!(!s.bridge.start(&mut s.engine, HOME, Type::Visits, None).unwrap());
    s.sync(START, START);
    s.list(vec![given.contents, own], START + 1);
    assert_eq!(s.get(&untouched.key), untouched);
    assert_eq!(s.get(&key), foreign);
    // Losing the mapping can give the shifted visit a second account name.
    let urls = s.urls();
    assert!(urls == [OTHER, PAGE] || urls == [OTHER, OTHER, PAGE]);
}

#[test]
fn listing_an_old_local_title_does_not_overwrite_a_newer_one() {
    let mut s = Store::new();
    let own = visit("here", 1, 7, PAGE);
    let other = visit("peer", 2, 8, OTHER);
    for row in [&own, &other] {
        let (key, mut value) = record(&s.home, row);
        value["title"] = json!("New title");
        s.engine.edit(key, value, START).unwrap();
    }
    let newer = s.get(&record(&s.home, &own).0);
    let untouched = s.get(&record(&s.home, &other).0);
    s.list(vec![own.clone(), other], START + 1);
    assert_eq!(s.get(&untouched.key), untouched);
    assert_eq!(s.get(&newer.key), newer);
    assert!(s.engine.lost_edits().unwrap().is_empty());

    let mut end = own.messages(3).pop().unwrap();
    end.set(3, "Live title");
    let mut live = offer(own);
    live.contents.set(3, end);
    live.time = START + 2;
    s.commit(Type::Visits, live, START + 2);
    assert_eq!(s.get(&newer.key).value.unwrap()["title"], "Live title");
    assert_eq!(s.get(&untouched.key), untouched);
}

fn offer(contents: Message) -> Entity {
    Entity { hash: Type::Visits.hash(&types::tag(Type::Visits, "", &contents)), contents, version: -1, time: START, ..Entity::default() }
}

#[test]
fn the_history_marker_replays_only_the_unconfirmed_visit() {
    let mut s = Store::new();
    let guid = cache_guid(&s.engine);
    let saved = visit(&guid, 1, 7, PAGE);
    let pending = visit(&guid, 2, 8, OTHER);
    let marker = s.commit(Type::Visits, offer(saved.clone()), START);
    s.commit(Type::Visits, offer(pending.clone()), START);
    s.list(vec![pending.clone(), saved], START);
    assert!(s.updates().is_empty());
    s.bridge = Bridge::open(&mut s.engine, "here", "1").unwrap();
    assert!(s.bridge.start(&mut s.engine, HOME, Type::Visits, Some(marker)).unwrap());
    let replay = s.updates();
    assert_eq!(replay.len(), 1);
    assert_eq!(replay[0].contents.number(1), pending.number(1));
    assert_eq!(replay[0].contents.messages(3)[0].text(2), Some(OTHER));
    assert_eq!(s.urls(), [OTHER, PAGE]);
    assert!(s.engine.list("visit", &s.home).unwrap().iter().all(|c| c.value.as_ref().unwrap()["device"] == "here"));
}

#[test]
fn a_restored_visit_and_a_stale_foreign_copy_are_not_new_edits() {
    let mut s = Store::new();
    let local = visit("here", 1, 7, PAGE);
    let peer = visit("peer", 2, 8, OTHER);
    for row in [&local, &peer] {
        let (key, value) = record(&s.home, row);
        s.engine.edit(key, value, START).unwrap();
    }
    let (key, _) = record(&s.home, &peer);
    s.engine.edit(key.clone(), json!({"title":"Updated"}), START + 1).unwrap();
    s.sync(START + 1, START + 1);
    s.engine.arrive_again("visit", &s.home).unwrap();
    s.list(vec![peer.clone()], START + 2);
    let restored = s.updates().into_iter().find(|e| e.contents.number(1) == local.number(1)).unwrap();
    assert_eq!(restored.contents.messages(3)[0].text(2), Some(PAGE));
    let recovery = format!("tangent-restore:{}", types::id_from(&["here", "before"]));
    assert_eq!(restored.contents.text(2), Some(recovery.as_str()));
    assert_eq!(s.get(&key).value.unwrap()["title"], "Updated");
    assert_eq!(s.engine.waiting().unwrap(), 0);
    assert!(!s.bridge.start(&mut s.engine, HOME, Type::Visits, None).unwrap());
    s.sync(START + 3, START + 3);
    // History reconstructs specifics from its columns, including the stored origin.
    let listed = visit(restored.contents.text(2).unwrap(), 1, 7, PAGE);
    s.list(vec![listed, peer], START + 4);
    assert_eq!(s.urls(), [OTHER, PAGE]);
    assert_eq!(s.get(&key).value.unwrap()["title"], "Updated");
    assert_eq!(s.engine.waiting().unwrap(), 0);
}

#[test]
fn history_recovery_names_stay_on_this_device() {
    let mut s = Store::new();
    let old = types::id_from(&["here", "before"]);
    let new = format!("tangent-restore:{old}");
    // Earlier builds stored the bare alias. Both can appear in one History.
    let peer = visit("peer", 3, 9, OTHER);
    s.list(vec![visit(&old, 1, 7, PAGE), visit(&new, 2, 8, PAGE), peer.clone()], START);
    for (id, micros) in [(1, 7), (2, 8)] {
        let (key, value) = record(&s.home, &visit("here", id, micros, PAGE));
        assert_eq!(s.get(&key).value, Some(value));
    }
    let (key, value) = record(&s.home, &peer);
    assert_eq!(s.get(&key).value, Some(value));
    assert_eq!(s.urls(), [OTHER, PAGE, PAGE]);
}

#[test]
fn a_crash_after_listing_does_not_restore_the_visit_still_in_history() {
    recover_after_listing(false);
}

#[test]
fn an_interrupted_comparison_still_recovers_only_the_missing_visit() {
    recover_after_listing(true);
}

fn recover_after_listing(interrupt_comparison: bool) {
    let mut s = Store::new();
    let present = visit("here", 1, 7, PAGE);
    let missing = visit("here", 2, 8, OTHER);
    for row in [&present, &missing] {
        let (key, value) = record(&s.home, row);
        s.engine.edit(key, value, START).unwrap();
    }
    s.sync(START, START);
    let marker = s.commit(Type::Visits, offer(present.clone()), START);
    s.list(vec![present.clone()], START);
    let untouched = s.get(&record(&s.home, &present).0);
    if interrupt_comparison {
        // Fail the first receipt after the last page, before any delivery.
        s.engine.db().execute_batch("CREATE TEMP TRIGGER full BEFORE INSERT ON app_shown
            WHEN NEW.part = 'visit' BEGIN SELECT RAISE(ABORT, 'full'); END").unwrap();
        assert!(s.bridge.updates(&mut s.engine, HOME, Type::Visits).is_err());
        s.engine.db().execute_batch("DROP TRIGGER full").unwrap();
    }
    s.bridge = Bridge::open(&mut s.engine, "here", "1").unwrap();
    assert!(s.bridge.start(&mut s.engine, HOME, Type::Visits, Some(marker)).unwrap());
    if s.bridge.wants_visits(&s.engine, HOME).unwrap() {
        s.list(vec![present], START);
    }
    let given = s.updates();
    assert_eq!(s.get(&untouched.key), untouched);
    assert_eq!(given.iter().map(|e| e.contents.number(1)).collect::<Vec<_>>(), [missing.number(1)]);
}

impl Store {
    fn join_empty(&mut self, t: Type) {
        assert!(!self.bridge.start(&mut self.engine, HOME, t, None).unwrap());
        self.bridge.commit(&mut self.engine, HOME, t, vec![], START).unwrap();
        self.bridge.join(&mut self.engine, &[HOME], START).unwrap();
        self.bridge.updates(&mut self.engine, HOME, t).unwrap();
    }

    fn deliver(&mut self, t: Type, key: &Key) -> Entity {
        self.engine.arrive_again_one(key).unwrap();
        let [given]: [Entity; 1] = self.bridge.updates(&mut self.engine, HOME, t).unwrap().entities.try_into().unwrap();
        given
    }

    fn form(&mut self, value: Value, time: i64) -> (Key, Entity) {
        self.join_empty(Type::Forms);
        let key = Type::Forms.key(&self.home, "q\nterm");
        self.engine.edit(key.clone(), value, time).unwrap();
        let given = self.deliver(Type::Forms, &key);
        (key, given)
    }
}

#[test]
fn password_use_does_not_displace_a_peer_edit_but_a_note_still_travels() {
    let mut s = Store::new();
    let t = Type::Passwords;
    s.join_empty(t);
    let name = "https://page.test/\nhttps://page.test/login\nuser\n\n";
    let key = t.key(&s.home, name);
    let mut local = entry(t, name, json!({"password":"first"}), -1, START);
    local.version = s.commit(t, local.clone(), START);
    s.engine.edit(key.clone(), json!({"password":"second"}), START + 1).unwrap();
    let peer = s.get(&key);
    local.time = START + 2;
    local.contents.set(14, 1);
    local.contents.set(18, types::to_micros(local.time).unwrap());
    let version = s.commit(t, local, START + 2);
    assert_eq!(s.get(&key), peer);
    let note = entry(t, name, json!({"password":"first","note":"Keep"}), version, START + 3);
    s.commit(t, note, START + 3);
    let value = s.get(&key).value.unwrap();
    assert_eq!(value["password"], "second");
    assert_eq!(value["note"], "Keep");
}

#[test]
fn returning_to_the_shown_title_keeps_the_peer_rename_and_icon() {
    let mut s = Store::new();
    let t = Type::Spaces;
    let key = t.key("", &s.bridge.shared(&s.engine, "space", SPACE).unwrap().unwrap());
    s.engine.edit(key.clone(), json!({"title":"A","icon":"old"}), START + 1).unwrap();
    s.engine.arrive_again_one(&key).unwrap();
    let [shown]: [Entity; 1] = s.bridge.updates(&mut s.engine, "", t).unwrap().entities.try_into().unwrap();
    s.engine.edit(key.clone(), json!({"title":"C","icon":"new"}), START + 2).unwrap();
    // Two puts before fetch. The processor sends the last specifics against
    // the same shown version. Neither rename touched the icon.
    let mut pending = shown;
    for (time, title) in [(START + 3, "B"), (START + 4, "A")] {
        let change = entry(t, SPACE, json!({"profile":HOME,"title":title,"icon":"old"}), pending.version, time);
        assert_eq!(pending.hash, change.hash);
        assert_ne!(pending.contents, change.contents);
        pending = change;
    }
    s.bridge.commit(&mut s.engine, "", t, vec![pending], START + 4).unwrap();
    let value = s.get(&key).value.unwrap();
    assert_eq!(value["icon"], "new");
    assert_eq!(value["title"], "C");
    let [given]: [Entity; 1] = s.bridge.updates(&mut s.engine, "", t).unwrap().entities.try_into().unwrap();
    let fields = types::read(t, &given.contents);
    assert_eq!(fields["title"], "C");
    assert_eq!(fields["icon"], "new");
}

// The exact last-used date can drift. The suggestion must remain the same,
// a repeated merge must stop writing and full removal must still work.
fn check_form(s: &mut Store, key: &Key, mut local: Entity, now: i64) {
    let t = Type::Forms;
    let [before]: [Contents; 1] = s.engine.list("form", &s.home).unwrap().try_into().unwrap();
    assert_eq!(&before.key, key);
    assert_eq!(key.name, "q\nterm");
    s.sync(now, now);
    s.engine.arrive_again_one(key).unwrap();
    // WebData puts the earliest and latest dates back if they differ.
    let updates = s.bridge.updates(&mut s.engine, HOME, t).unwrap().entities;
    if !updates.is_empty() {
        let [incoming]: [Entity; 1] = updates.try_into().unwrap();
        assert_eq!(incoming.hash, local.hash);
        assert_eq!(incoming.contents.text(1), Some("q"));
        assert_eq!(incoming.contents.text(2), Some("term"));
        let dates: std::collections::BTreeSet<_> = incoming.contents.numbers(3).into_iter().chain(local.contents.numbers(3)).collect();
        local = incoming;
        local.contents.remove(&[3]);
        local.contents.add(3, *dates.first().unwrap());
        if dates.len() > 1 {
            local.contents.add(3, *dates.last().unwrap());
        }
        local.time = now + 1;
        local.version = s.commit(t, local.clone(), now + 1);
    }
    assert_eq!(s.get(key), before);
    assert_eq!(s.engine.waiting().unwrap(), 0);
    assert!(s.bridge.updates(&mut s.engine, HOME, t).unwrap().entities.is_empty());
    let remove = Entity { deleted: true, version: local.version, hash: local.hash, time: now + 2, ..Entity::default() };
    s.commit(t, remove, now + 2);
    s.sync(now + 2, now + 2);
    assert!(s.get(key).deleted);
    assert!(s.engine.list("form", &s.home).unwrap().is_empty());
    assert!(s.bridge.updates(&mut s.engine, HOME, t).unwrap().entities.is_empty());
}

fn pending_merge() -> (Store, Key, Entity) {
    let mut s = Store::new();
    s.sync(START, START + HOUR);
    let t = Type::Forms;
    s.join_empty(t);
    let name = "q\nterm";
    let key = t.key(&s.home, name);
    let local = entry(t, name, json!({"used":START + HOUR}), -1, START + HOUR);
    s.commit(t, local, START + HOUR);
    assert_eq!(s.get(&key).time, START);
    s.sync(START, START + HOUR);
    // The clock is fixed before WebData merges the peer's later use.
    s.sync(START + 5000, START + 5000);
    s.engine.replace(key.clone(), json!({"used":START + 5000}), START + 5000).unwrap();
    let shown = s.deliver(t, &key);
    let dates = json!({"x-chromium-first":START + 5000,"used":START + HOUR});
    let merged = entry(t, name, dates, shown.version, START + 6000);
    (s, key, merged)
}

#[test]
fn a_form_merge_after_clock_reset_settles_and_can_be_removed() {
    let (mut s, key, mut merged) = pending_merge();
    merged.version = s.commit(Type::Forms, merged.clone(), START + 6000);
    check_form(&mut s, &key, merged, START + 7000);
}

#[test]
fn a_pending_form_merge_cannot_restore_a_fully_removed_suggestion() {
    let (mut s, key, merged) = pending_merge();
    let other = Type::Forms.key(&s.home, "q\nother");
    s.engine.edit(other.clone(), json!({"used":START}), START).unwrap();
    let untouched = s.get(&other);
    s.engine.delete(key.clone(), START + 7000).unwrap();
    s.commit(Type::Forms, merged, START + 8000);
    assert_eq!(s.get(&other), untouched);
    assert!(s.get(&key).deleted);
    assert!(s.deliver(Type::Forms, &key).deleted);
    // A real use after removal still creates the same suggestion.
    let again = entry(Type::Forms, &key.name, json!({"used":START + 9000}), -1, START + 9000);
    s.commit(Type::Forms, again, START + 9000);
    assert_eq!(s.get(&key).value.unwrap()["used"], START + 9000);
    assert_eq!(s.get(&other), untouched);
}

#[test]
fn a_tie_with_the_form_edit_clock_keeps_the_suggestion() {
    let mut s = Store::new();
    // First device was one second slow. The next use here falls in the
    // same corrected second as its edit, after we saw that edit.
    let (key, shown) = s.form(json!({"used":START - 1000}), START);
    let mut local = entry(Type::Forms, &key.name, json!({"x-chromium-first":START - 1000,"used":START}), shown.version, START + 500);
    local.version = s.commit(Type::Forms, local.clone(), START + 500);
    check_form(&mut s, &key, local, START + 1000);
}

#[test]
fn clearing_only_recent_uses_keeps_the_earlier_suggestion() {
    let mut s = Store::new();
    let (key, shown) = s.form(json!({"x-chromium-first":START - 9000,"used":START}), START);
    assert_eq!(shown.contents.numbers(3), [types::to_micros(START - 9000).unwrap(), types::to_micros(START).unwrap()]);
    // AutocompleteTable clips the last use to one second before the range.
    let dates = json!({"x-chromium-first":START - 9000,"used":START - 3000});
    let mut trimmed = entry(Type::Forms, &key.name, dates, shown.version, START + 1000);
    trimmed.version = s.commit(Type::Forms, trimmed.clone(), START + 1000);
    let result = s.get(&key).value.unwrap();
    assert_eq!(result["x-chromium-first"], START - 9000);
    check_form(&mut s, &key, trimmed, START + 2000);
}

#[test]
fn a_waiting_tab_report_is_read_again_from_the_returned_host() {
    use tangent_sync_chromium::tabs;
    let mut s = Store::new();
    let device = s.engine.session().device.id.text();
    let space = s.bridge.shared(&s.engine, "space", SPACE).unwrap().unwrap();
    let work = s.bridge.shared(&s.engine, "profile", WORK).unwrap().unwrap();
    let binding = Key::new("space", "", &space);
    assert_eq!(s.bridge.tab_space(&s.engine, &space, &s.home).unwrap(), Some((SPACE.into(), HOME.into())));
    assert_eq!(s.bridge.tab_space(&s.engine, &space, &work).unwrap(), None);
    assert_eq!(s.bridge.tab_space(&s.engine, "unknown", &s.home).unwrap(), None);
    let here = Key::of("tabs", &s.home, &[&device, &space]);
    let away = Key::of("tabs", &work, &[&device, &space]);
    let peer = Key::of("tabs", &s.home, &["peer", &space]);
    let report = |s: &mut Store, profile, url: &str, time| {
        tabs::report(&mut s.engine, &s.bridge, profile, SPACE, vec![json!({"url":url})], time).unwrap()
    };
    s.engine.replace(peer.clone(), json!({"tabs":[{"url":"https://peer.test/"}]}), START).unwrap();
    let untouched = s.get(&peer);
    assert!(report(&mut s, HOME, PAGE, START));
    let original = s.get(&here);
    assert!(report(&mut s, HOME, PAGE, START + 1));
    assert_eq!(s.get(&here), original);

    s.engine.edit(binding.clone(), json!({"profile":work}), START + 2).unwrap();
    assert!(!report(&mut s, HOME, PAGE, START + 3));
    tabs::retire(&mut s.engine, START + 4).unwrap();
    assert!(s.get(&here).deleted);
    assert!(report(&mut s, WORK, OTHER, START + 5));
    s.engine.edit(binding, json!({"profile":s.home}), START + 6).unwrap();
    tabs::retire(&mut s.engine, START + 7).unwrap();
    // SyncProfiles remembers the waiting space ID. The replacement reporter
    // reads the current strip. No earlier report is retained for resubmission.
    assert!(s.get(&here).deleted);
    assert!(report(&mut s, HOME, OTHER, START + 8));
    assert_eq!(s.get(&here).value.unwrap()["tabs"], json!([{"url":OTHER}]));
    assert!(s.get(&away).deleted);
    assert_eq!(s.get(&peer), untouched);
}

#[test]
fn opposite_drags_with_the_same_final_order_keep_different_neighbors() {
    use tangent_sync_chromium::bridge::in_order;
    // CatalogRecorder::Arrange passes no previous key for the dragged ID.
    // Either drag turns A B C into B A C.
    let arrange = |moved: &str| in_order([("b","4"), ("a","2"), ("c","6")].map(|(id, old)| {
        ((id != moved).then(|| old.to_string()), id.to_string())
    }).into());
    let right = arrange("a");
    let left = arrange("b");
    assert!(right.is_sorted() && left.is_sorted());
    assert_eq!((&right[0][..], &right[2][..]), ("4", "6"));
    assert_eq!(&left[1..], ["2", "6"]);
    assert!(right[1].as_str() > "4" && right[1].as_str() < "6");
    assert!(left[0].as_str() < "2");
    // A seed or a profile list supplies no moved ID. Sorting the assigned
    // keys must reproduce the list and leave the unrelated row in place.
    let seed = arrange("");
    assert!(seed.is_sorted());
    assert_eq!(seed[2], "6");
    assert_eq!(usize::from(seed[0] == "4") + usize::from(seed[1] == "2"), 1);
}
