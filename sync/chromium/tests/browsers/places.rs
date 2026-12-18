//! Two browsers, and what happens to a space or profile that one of them deletes, moves or gets too early.
use super::*;

pub(super) struct Two {
    pub(super) browsers: Vec<Browser>,
    net: Net,
    dice: Dice,
}

impl Two {
    /// Both have a profile with one space in it, and haven't synced yet.
    fn apart() -> Two {
        RANDOM.set(Dice(1));
        let (account, master) = (Bytes(random()), Master::from_bytes(1, random()));
        let session = || Session { account, device: Device { id: Bytes(random()), ..Device::new("test") }, master: master.clone(), old: Vec::new() };
        let browsers = (0..2).map(|_| Browser { on: true, ..Browser::new(session(), false) }).collect();
        let two = Two { browsers, net: Net::new(1, 1), dice: Dice(1) };
        two.net.0.borrow_mut().faults = false;
        two
    }

    /// Those two are one in the account.
    fn new() -> Two {
        let mut two = Two::apart();
        two.settle();
        two
    }

    fn now(&self) -> i64 {
        self.net.0.borrow().now
    }

    /// Something happens in one browser. The other one doesn't know yet.
    pub(super) fn act(&mut self, i: usize, act: impl FnOnce(&mut Browser)) {
        self.net.0.borrow_mut().now += 1000;
        CLOCK.set(self.now());
        act(&mut self.browsers[i]);
    }

    pub(super) fn settle(&mut self) -> Value {
        settle(&mut self.browsers, &self.net, &mut self.dice).unwrap();
        let [a, b] = [0, 1].map(|i| self.browsers[i].view());
        assert_eq!(difference(&a, &b, String::new()), None);
        a
    }

    pub(super) fn sync(&mut self, i: usize) {
        let (now, engine) = (self.now(), self.browsers[i].engine.as_mut().unwrap());
        loop {
            match engine.sync(&self.net, &|| now).unwrap() {
                Progress::More => {}
                Progress::AskAboutDeletes(question) => engine.confirm_deletes(question), // they did mean it
                Progress::Idle => break,
            }
        }
    }

    /// One store's round.
    pub(super) fn round(&mut self, i: usize, t: Type) {
        self.round_of(i, APP, t);
    }

    pub(super) fn round_of(&mut self, i: usize, of: &str, t: Type) {
        let now = self.now();
        assert!(self.browsers[i].exchange(of, t, &mut || Ok(()), None, now).is_ok());
    }

    /// The ID in that browser.
    pub(super) fn id(&self, i: usize, t: Type, title: &str) -> String {
        let all = self.browsers[i].all(t);
        all.iter().find(|(_, v)| v["title"] == title).unwrap_or_else(|| panic!("no {title} in {all:?}")).0.clone()
    }

    fn link(&mut self, i: usize, profile: &str, space: Option<&str>, title: &str) {
        self.act(i, |b| {
            let profile = b.profiles.get_mut(profile).unwrap();
            let folder = space.map_or(BAR.into(), |s| profile.ensure("tangent.space_uuid", s));
            profile.add(&new_id(), &folder, 99, Some("https://a.example/"), title);
            profile.name_tabs();
        });
    }

    /// With a second profile and a space in it, which has a link, as everything else has.
    pub(super) fn with_work() -> Two {
        let mut two = Two::new();
        two.act(0, |b| {
            let work = b.new_profile("Work");
            b.new_space(&new_id(), "Office", &work, 1);
        });
        let [personal, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
        let [home, office] = ["Home", "Office"].map(|s| two.id(0, Type::Spaces, s));
        two.link(0, &personal, None, "personal bar");
        two.link(0, &work, None, "work bar");
        two.link(0, &personal, Some(&home), "at home");
        two.link(0, &work, Some(&office), "in the office");
        two.settle();
        two
    }
}

fn titles(view: &Value, what: &str) -> Vec<String> {
    let title = |v: &Value| if what == "spaces" { v[1].clone() } else { v["title"].clone() };
    view[what].as_array().unwrap().iter().map(|v| title(v).as_str().unwrap().to_string()).collect()
}

#[test]
fn an_edit_brings_nothing_deleted_back() {
    for (t, title, what) in [(Type::Spaces, "Office", "spaces"), (Type::Profiles, "Work", "profiles")] {
        // The edit is made before the deletion arrives, while it's on its way to the store, or when the store has it but waits with it.
        for moment in 0..3 {
            let mut two = Two::with_work();
            let here = two.id(1, t, title);
            let there = two.id(0, t, title);
            two.act(0, |b| if t == Type::Spaces { b.drop_space(&there) } else { b.drop_profile(&there) });
            let edit = |b: &mut Browser| b.put(t, &here, json!({"title": "edited"}));
            if moment == 0 {
                two.act(1, edit);
                two.round(1, t);
            } else {
                two.round(0, t);
                two.sync(0);
                two.sync(1);
                let b = &mut two.browsers[1];
                let bridge = b.connections.get_mut(&(APP.into(), t)).unwrap();
                let given = bridge.updates(b.engine.as_mut().unwrap(), APP, t).unwrap();
                assert!(given.entities.iter().any(|e| e.deleted), "{what} {moment}");
                if moment == 1 {
                    two.act(1, edit);
                    two.browsers[1].update_places(t, given.entities);
                } else {
                    two.browsers[1].update_places(t, given.entities);
                    two.act(1, edit);
                }
            }
            let view = two.settle();
            assert_eq!(titles(&view, what).len(), 1, "{what} {moment}: {view}");
            let lost = two.browsers[1].engine.as_ref().unwrap().lost_edits().unwrap();
            assert_eq!(lost.iter().any(|c| c.value.as_ref().unwrap()["title"] == "edited"), moment < 2, "{what} {moment}: {lost:?}");
        }
    }
}

#[test]
fn a_deleted_profile_leaves_its_spaces() {
    let mut two = Two::with_work();
    let work = two.id(0, Type::Profiles, "Work");
    two.act(0, |b| b.drop_profile(&work));
    let view = two.settle();
    assert_eq!((titles(&view, "profiles"), titles(&view, "spaces")), (vec!["Personal".into()], vec!["Home".into(), "Office".into()]));
    let text = view.to_string();
    assert!(text.contains("in the office") && !text.contains("work bar"), "{text}");
    for b in &two.browsers {
        let rows = |table: &str| b.engine.as_ref().unwrap().db().query_row(&format!("SELECT count(DISTINCT profile) FROM {table} WHERE profile <> ''"), [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(["app_shown", "app_joined", "app_bases", "app_told"].map(rows), [1; 4], "nothing about the deleted one stays");
    }
}

/// Each deletes the one that the other keeps.
#[test]
fn there_is_always_a_profile_and_a_space() {
    let mut two = Two::with_work();
    let (personal, work) = (two.id(0, Type::Profiles, "Personal"), two.id(1, Type::Profiles, "Work"));
    two.act(0, |b| b.drop_profile(&personal));
    two.act(1, |b| b.drop_profile(&work));
    let view = two.settle();
    assert!(titles(&view, "profiles").iter().all(|p| p == "Personal"), "only new ones are left: {view}");
    assert_eq!(titles(&view, "spaces"), ["Home", "Office"], "no space goes with its profile");
    let text = view.to_string();
    assert!(["at home", "in the office"].iter().all(|t| text.contains(t)) && !text.contains(" bar"), "{text}");

    let mut two = Two::with_work();
    let (home, office) = (two.id(0, Type::Spaces, "Home"), two.id(1, Type::Spaces, "Office"));
    two.act(0, |b| b.drop_space(&home));
    two.act(1, |b| b.drop_space(&office));
    let view = two.settle();
    let mut left = titles(&view, "spaces");
    left.sort();
    assert_eq!(left, ["Home", "Office"], "each browser puts its last one again, as a new one");
}

/// As above, and the person goes on with the bookmarks before the second browser has made its new profile. The old one only goes once they're sent,
/// and until there's a new one, they can't be anywhere else.
#[test]
fn bookmarks_are_sent_before_the_last_profile_goes() {
    let mut two = Two::with_work();
    let (there, work) = (two.id(0, Type::Profiles, "Personal"), two.id(1, Type::Profiles, "Work"));
    let (personal, home) = (two.id(1, Type::Profiles, "Personal"), two.id(1, Type::Spaces, "Home"));
    two.act(0, |b| b.drop_profile(&there));
    two.act(1, |b| b.drop_profile(&work));
    for i in [0, 1] {
        two.round(i, Type::Profiles);
        two.round(i, Type::Spaces);
        two.sync(i);
    }
    two.round(1, Type::Profiles);
    assert!(two.browsers[1].profiles[APP].leaving.contains_key(&(Type::Profiles, personal.clone())));
    assert!(two.browsers[1].engine.as_ref().unwrap().list("profile", "").unwrap().is_empty(), "the account has none as far as this one knows");

    two.link(1, &personal, Some(&home), "late");
    let links = &two.browsers[1].profiles[&personal].parts[&Type::Bookmarks];
    let old = links.live().find(|(_, m)| field(m, 11) == "at home").map(|(_, m)| field(m, 10)).unwrap();
    two.act(1, |b| b.profiles.get_mut(&personal).unwrap().remove(&old));
    two.round_of(1, &personal, Type::Bookmarks);
    let text = format!("{:?}", two.browsers[1].profiles[&personal].parts[&Type::Bookmarks].live().map(|(_, m)| field(m, 11)).collect::<Vec<_>>());
    assert!(["late", "in the office"].iter().all(|t| text.contains(t)), "nothing is taken away meanwhile: {text}");

    let text = two.settle().to_string();
    assert!(["late", "in the office"].iter().all(|t| text.contains(t)), "{text}");
    assert!(["at home", " bar"].iter().all(|t| !text.contains(t)), "{text}");
}

/// The browser ended before it had stored that its profile is the account's, and then the person deleted that profile. Nothing tells that they
/// didn't mean a new one, so the one that takes its place is the account's again, and gets everything that the other one had already. A store can
/// start before anyone knows that.
#[test]
fn a_profile_gets_what_another_one_here_had() {
    let stores = [Type::Passwords, Type::Forms, Type::Addresses, Type::ExtensionData, Type::Preferences, Type::Visits, Type::SearchEngines];
    for early in [false, true] {
        let mut two = Two::apart();
        let before = two.browsers[1].stored.clone();
        two.settle();
        for action in [8, 9, 10, 11, 12, 15, 16] {
            two.net.0.borrow_mut().now += 1000;
            let now = two.now();
            let (of, mut n) = (two.browsers[0].names()[0].0.clone(), now as u64);
            for dice in 0..6 {
                two.browsers[0].edit_in(of.clone(), Some(action), &mut Dice(dice), &mut n, now);
            }
        }
        let view = two.settle();
        let here = &two.browsers[1].profiles[&two.browsers[1].names()[0].0];
        assert!(stores.iter().all(|t| here.parts[t].live().next().is_some()));

        two.browsers[1].stored = before;
        two.browsers[1].crash();
        let old = two.browsers[1].names()[0].0.clone();
        two.act(1, |b| b.drop_profile(&old));
        let new = two.browsers[1].names()[0].0.clone();
        if early {
            stores.iter().for_each(|t| two.round_of(1, &new, *t));
        }
        assert_eq!(difference(&view, &two.settle(), String::new()), None, "{early}");
    }
}

/// Each store has a connection of its own, and any can be first.
#[test]
fn a_space_comes_after_its_profile() {
    for crash in [false, true] {
        let mut two = Two::new();
        two.act(0, |b| {
            let work = b.new_profile("Work");
            b.new_space(&new_id(), "Office", &work, 1);
        });
        two.round(0, Type::Profiles);
        two.round(0, Type::Spaces);
        two.sync(0);
        two.sync(1);
        let spaces = |two: &Two| two.browsers[1].spaces().len();
        if crash {
            // The browser ends before it has stored the profile. The sync database says that it was given.
            two.round(1, Type::Profiles);
            two.browsers[1].crash();
            assert_eq!(two.browsers[1].names().len(), 1);
        }
        two.round(1, Type::Spaces);
        assert_eq!(spaces(&two), 1, "its profile isn't here yet");
        two.round(1, Type::Profiles);
        two.round(1, Type::Spaces);
        assert_eq!(spaces(&two), 2);
        two.settle();
    }
}

/// Without its sync database a browser finds its own again by title. If two have the same one, their order says which is which.
#[test]
fn two_with_one_title_are_told_apart() {
    let mut two = Two::with_work();
    for (t, title) in [(Type::Profiles, "Work"), (Type::Spaces, "Office")] {
        let id = two.id(0, t, title);
        two.act(0, |b| b.put(t, &id, json!({"title": if t == Type::Profiles { "Personal" } else { "Home" }})));
    }
    let names = two.browsers[0].names().into_iter().map(|p| p.0).collect::<Vec<_>>();
    two.act(0, |b| {
        b.insert(Type::Profiles, &names[1], 0);
        let space = b.spaces()[1].0.clone();
        b.insert(Type::Spaces, &space, 0);
    });
    let before = two.settle();
    for i in [0, 1] {
        two.browsers[i].replace_database(Connection::open_in_memory().unwrap());
        let after = two.settle();
        assert_eq!(difference(&before, &after, String::new()), None, "{i}");
    }
}

#[test]
fn two_browsers_can_put_one_in_the_same_place() {
    let mut two = Two::with_work();
    for i in [0, 1] {
        let of = two.id(i, Type::Profiles, "Work");
        two.act(i, |b| b.new_space(&new_id(), &format!("new {i}"), &of, 1));
    }
    two.settle();
    let shown = [0, 1].map(|i| two.browsers[i].spaces().into_iter().map(|s| s.1).collect::<Vec<_>>());
    assert_eq!(shown[0], shown[1]);
    assert_eq!((&shown[0][0][..], &shown[0][3][..]), ("Home", "Office"));
}

/// Both had the same bookmark before they joined, so one has it under an ID that isn't the account's. In its other profiles it would have the
/// account's. So if its space goes to one of them and comes back at once, it's there under both.
#[test]
fn what_is_there_twice_is_one() {
    for deleted in [false, true] {
        let mut two = Two::apart();
        for i in [0, 1] {
            two.act(i, |b| {
                let (space, _, profile) = b.spaces()[0].clone();
                let profile = b.profiles.get_mut(&profile).unwrap();
                let folder = profile.ensure("tangent.space_uuid", &space);
                profile.add(&new_id(), &folder, 99, Some("https://a.example/"), "the same");
                profile.name_tabs();
            });
        }
        two.settle();
        let name = two.browsers[0].engine.as_ref().unwrap().list("item", "").unwrap()[0].key.name.clone();
        let ids = |b: &Browser| b.profiles[&b.names()[0].0].parts[&Type::Bookmarks].live().filter(|(_, m)| field(m, 11) == "the same").map(|(_, m)| field(m, 10)).collect::<Vec<_>>();
        let i = two.browsers.iter().position(|b| ids(b) != [name.clone()]).unwrap();
        let old = ids(&two.browsers[i]).remove(0);
        two.act(i, |b| {
            let profile = b.names()[0].0.clone();
            let profile = b.profiles.get_mut(&profile).unwrap();
            let mut copy = profile.mark(&old).unwrap().clone();
            copy.set(10, name.as_str());
            profile.marks().put(Type::Bookmarks.hash(&name), copy);
        });
        if deleted {
            two.act(i, |b| {
                let profile = b.names()[0].0.clone();
                b.profiles.get_mut(&profile).unwrap().remove(&old);
            });
        }
        let view = two.settle();
        assert_eq!(view.to_string().matches("the same").count(), 1, "{deleted}: {view}");
    }
}

/// The list of spaces and the bookmarks of both profiles have connections of their own. The browser lets the list go first. Even if it didn't, nothing
/// may be lost, wherever it ends.
#[test]
fn a_space_moves_with_everything_in_any_order() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        for crash in 0..3 {
            let mut two = Two::with_work();
            let [personal, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
            let office = two.id(0, Type::Spaces, "Office");
            two.act(0, |b| drop(b.copy_space(&office, &personal)));
            two.act(0, |b| b.put(Type::Spaces, &office, json!({"profile": personal})));
            two.act(0, |b| b.drop_folder(&office, &work));
            two.browsers[0].store();
            for (n, i) in order.into_iter().enumerate() {
                let (of, t) = [(APP, Type::Spaces), (&work[..], Type::Bookmarks), (&personal[..], Type::Bookmarks)][i];
                two.round_of(0, of, t);
                if n + 1 == crash {
                    two.sync(0);
                    two.sync(1);
                    two.browsers[0].crash();
                }
            }
            let view = two.settle();
            assert_eq!(view.to_string().matches("in the office").count(), 1, "{order:?} {crash}: {view}");
        }
    }
}

/// Work rejoins with a link copied from Personal. Its peer deleted and recreated the link, so the copy gets a new account ID.
#[test]
fn a_bookmark_coming_back_uses_the_name_it_got_on_joining() {
    for restart_before_move in [false, true] {
        let mut two = Two::with_work();
        let [home, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
        let space = two.id(0, Type::Spaces, "Home");
        let peer = two.id(1, Type::Profiles, "Personal");
        let peer_space = two.id(1, Type::Spaces, "Home");
        let t = Type::Bookmarks;
        let old = two.browsers[0].profiles[&home].parts[&t].live().find(|(_, m)| field(m, 11) == "at home").map(|(_, m)| field(m, 10)).unwrap();
        two.act(0, |b| b.move_space(&space, &work));
        two.round(0, Type::Spaces);
        two.round_of(0, &home, t);
        two.act(1, |b| b.profiles.get_mut(&peer).unwrap().remove(&old));
        two.link(1, &peer, Some(&peer_space), "at home");
        two.round_of(1, &peer, t);
        two.sync(1);
        two.sync(0);
        two.act(0, |b| {
            b.profiles.get_mut(&work).unwrap().marks().number = None;
            b.connections.remove(&(work.clone(), t));
        });
        two.round_of(0, &work, t);
        let db = two.browsers[0].engine.as_ref().unwrap().db();
        let new: String = db.query_row("SELECT name FROM app_renamed WHERE local = ?", [&old], |r| r.get(0)).unwrap();
        assert_ne!(new, old);
        let gone: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM app_shown JOIN app_bases USING(profile, part, local)
             WHERE profile = ? AND part = 'item' AND called = ? AND app_shown.digest = x'00')", [&home, &old], |r| r.get(0)).unwrap();
        assert!(gone);
        let restart = |b: &mut Browser| { b.store(); b.crash(); };
        if restart_before_move {
            restart(&mut two.browsers[0]);
        }
        two.act(0, |b| b.move_space(&space, &home));
        if !restart_before_move {
            restart(&mut two.browsers[0]);
        }
        two.round(0, Type::Profiles);
        two.round(0, Type::Spaces);
        two.round_of(0, &home, t);
        let view = two.settle().to_string();
        assert_eq!(view.matches("at home").count(), 1, "{restart_before_move}: {view}");
    }
}

/// The move has been recorded here, but the account still has the space in Personal.
#[test]
fn a_pending_copy_stays_out_of_the_source_after_restart() {
    let mut two = Two::with_work();
    let [home, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
    let space = two.id(0, Type::Spaces, "Home");
    let t = Type::Bookmarks;
    two.act(0, |b| b.move_space(&space, &work));
    two.round(0, Type::Spaces);
    two.round_of(0, &home, t);
    two.browsers[0].store();
    two.browsers[0].crash();
    two.round(0, Type::Profiles);
    two.round(0, Type::Spaces);
    two.link(0, &home, None, "unrelated");
    two.round_of(0, &home, t);
    let copies = |of: &str| two.browsers[0].profiles[of].parts[&t].live().filter(|(_, m)| field(m, 11) == "at home").count();
    assert_eq!((copies(&home), copies(&work)), (0, 1));
    assert_eq!(two.settle().to_string().matches("at home").count(), 1);
}

/// The other browser renames a link just before the move but sends the edit only once the destination has its copy.
#[test]
fn moving_a_space_does_not_edit_its_bookmarks() {
    for (rounds, restart) in [(0, false), (1, false), (3, false), (3, true)] {
        for local in [false, true] {
            let mut two = Two::with_work();
            let t = Type::Bookmarks;
            let [from, to] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
            let home = two.id(0, Type::Spaces, "Home");
            let peer = two.id(1, Type::Profiles, "Personal");
            let rename = |b: &mut Browser, of: &str, title: &str| {
                let p = b.profiles.get_mut(of).unwrap();
                let id = p.marks().live().find(|(_, m)| field(m, 11) == "at home").map(|(_, m)| field(m, 10)).unwrap();
                p.change(&id, |mut m| { m.set(11, title); m });
            };
            two.act(1, |b| rename(b, &peer, "on the other browser"));
            if local {
                two.act(0, |b| rename(b, &from, "here"));
            }
            two.act(0, |b| b.move_space(&home, &to));
            two.browsers[0].store();
            two.browsers[0].crash();
            two.round(0, Type::Profiles);
            two.round(0, Type::Spaces);
            for n in 0..rounds {
                two.round_of(0, &from, t);
                if n == 0 && restart {
                    two.browsers[0].store();
                    two.browsers[0].crash();
                    two.round(0, Type::Profiles);
                    two.round(0, Type::Spaces);
                }
            }
            two.round_of(0, &to, t);
            if rounds == 0 {
                two.round_of(0, &from, t);
            }
            two.sync(0);
            two.round_of(1, &peer, t);
            two.sync(1);
            let title = if local { "here" } else { "on the other browser" };
            let items = two.browsers[1].engine.as_ref().unwrap().list("item", "").unwrap();
            let titles: Vec<_> = items.iter().map(|c| c.value.as_ref().unwrap()["title"].as_str().unwrap_or("")).collect();
            assert!(titles.contains(&title), "{rounds} {restart} {local} {titles:?}");
            let view = two.settle().to_string();
            assert_eq!(view.matches(title).count(), 1, "{view}");
            if restart {
                two.browsers[0].crash();
                two.round(0, Type::Profiles);
                two.round(0, Type::Spaces);
                two.round_of(0, &from, t);
                let db = two.browsers[0].engine.as_ref().unwrap().db();
                let count: i64 = db.query_row("SELECT count(*) FROM app_bases WHERE profile = ? AND part = 'item'", [&from], |r| r.get(0)).unwrap();
                assert_eq!(count, 1, "only the personal bar still needs a base here");
            }
        }
    }
}

/// A new profile's bookmarks have joined but aren't sent yet, and their space moves to another profile. Each of the two stores its bookmarks when it
/// likes, and the browser ends before the new one has stored that they joined. So it starts over, but they aren't its own any more.
#[test]
fn joining_again_takes_nothing_from_where_the_space_is() {
    for (other_first, has_copy, stale) in [(true, false, false), (false, false, false), (true, false, true), (false, false, true), (true, true, false), (false, true, true)] {
        let mut two = Two::with_work();
        let (personal, room) = (two.id(0, Type::Profiles, "Personal"), new_id());
        let mut new = String::new();
        two.act(0, |b| {
            new = b.new_profile("New");
            b.new_space(&room, "Room", &new, 1);
        });
        two.link(0, &new, Some(&room), "late");
        let before = two.browsers[0].profiles.clone();
        let places = |two: &mut Two| [Type::Profiles, Type::Spaces].iter().for_each(|t| two.round(0, *t));
        places(&mut two);
        two.round_of(0, &new, Type::Bookmarks);
        two.act(0, |b| b.move_space(&room, &personal));
        places(&mut two);

        let b = &mut two.browsers[0];
        b.store();
        if !has_copy {
            b.stored.insert(personal.clone(), before[&personal].clone());
        }
        if stale {
            b.stored.insert(new.clone(), before[&new].clone());
        } else {
            b.stored.get_mut(&new).unwrap().parts.get_mut(&Type::Bookmarks).unwrap().number = None;
        }
        two.browsers[0].crash();
        places(&mut two);
        for of in if other_first { [&personal, &new] } else { [&new, &personal] } {
            two.round_of(0, of, Type::Bookmarks);
        }
        let view = two.settle();
        assert_eq!(view.to_string().matches("late").count(), 1, "{other_first} {has_copy} {stale}: {view}");
    }
}

/// The browser moves the folder with its live tabs, and refuses if the other profile has one for that space already.
#[test]
fn bookmarks_wait_for_a_space_that_moves() {
    for crash in [false, true] {
        let mut two = Two::with_work();
        let homes = |two: &Two, i: usize| ["Personal", "Work"].map(|p| two.id(i, Type::Profiles, p));
        let ([to, from], office) = (homes(&two, 0), two.id(0, Type::Spaces, "Office"));
        two.act(0, |b| b.move_space(&office, &to));
        two.link(0, &to, Some(&office), "added there");
        for (of, t) in [(APP, Type::Spaces), (&from, Type::Bookmarks), (&to, Type::Bookmarks)] {
            two.round_of(0, of, t);
        }
        two.sync(0);
        two.sync(1);

        let homes = homes(&two, 1);
        let marks = |two: &Two| homes.each_ref().map(|of| two.browsers[1].profiles[of].parts[&Type::Bookmarks].live().map(|(_, m)| field(m, 11)).collect::<BTreeSet<_>>());
        let wakes = |two: &Two| homes.each_ref().map(|of| two.browsers[1].connections[&(of.clone(), Type::Bookmarks)].spaces_changed(two.browsers[1].engine.as_ref().unwrap(), of).unwrap());
        let before = marks(&two);
        let bookmarks = |two: &mut Two| homes.iter().for_each(|of| two.round_of(1, of, Type::Bookmarks));
        bookmarks(&mut two);
        assert_eq!((marks(&two), wakes(&two)), (before.clone(), [false; 2]));
        if crash {
            // The browser ends before it has stored the move. The sync database says that it was given.
            let stored = two.browsers[1].profiles.clone();
            two.round(1, Type::Spaces);
            two.browsers[1].stored = stored;
            two.browsers[1].crash();
            bookmarks(&mut two);
            assert_eq!(marks(&two), before);
            two.round(1, Type::Profiles);
        }
        two.round(1, Type::Spaces);
        let has = |two: &Two, what: &str| marks(two).map(|all| all.contains(what));
        assert_eq!(has(&two, "in the office"), [true, false], "the browser moves them itself");
        if !crash {
            assert_eq!(wakes(&two), [true; 2]);
        }
        bookmarks(&mut two);
        assert_eq!((has(&two, "added there"), wakes(&two)), ([true, false], [false; 2]));
        two.settle();
    }
}

/// What's in a space says which profile it was made in. That doesn't count, so it goes with the space.
#[test]
fn a_space_that_has_moved_is_deleted_with_everything() {
    let mut two = Two::with_work();
    let (personal, office) = (two.id(0, Type::Profiles, "Personal"), two.id(0, Type::Spaces, "Office"));
    two.act(0, |b| b.move_space(&office, &personal));
    two.settle();
    let office = two.id(1, Type::Spaces, "Office");
    two.act(1, |b| b.drop_space(&office));
    let view = two.settle();
    assert_eq!((titles(&view, "spaces"), view.to_string().contains("in the office")), (vec!["Home".into()], false), "{view}");
}

/// A failed commit gets an empty OnCommitCompleted, so the next fetch can offer the same change.
#[test]
fn an_unreadable_bookmark_does_not_hold_its_rename_in_flight() {
    let mut two = Two::new();
    let profile = two.id(0, Type::Profiles, "Personal");
    let link = new_id();
    two.act(0, |b| b.profiles.get_mut(&profile).unwrap().add(&link, BAR, 0, Some("https://a.example/"), "before"));
    two.settle();
    two.act(0, |b| b.profiles.get_mut(&profile).unwrap().change(&link, |mut m| { m.set(11, "after"); m }));
    let now = two.now();
    let b = &mut two.browsers[0];
    let t = Type::Bookmarks;
    let pending = b.profiles[&profile].parts[&t].changes();
    assert_eq!(pending.len(), 1);
    let db = b.engine.as_ref().unwrap().db();
    assert!(db.execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE kind = 'item'", []).unwrap() > 0);
    assert!(b.exchange(&profile, t, &mut || Ok(()), None, now).is_err());
    assert_eq!(b.profiles[&profile].parts[&t].changes(), pending);
    two.sync(0);
    two.round_of(0, &profile, t);
    assert_eq!(two.settle()["profiles"][0]["bar"][0][0], "after");
}

/// The profile deletion arrives before its space moves. Looking for the first surviving profile
/// must not lose that delivery just because a bookmark needs another download.
#[test]
fn an_unreadable_bookmark_cannot_hide_a_profile_deletion() {
    let mut two = Two::with_work();
    let work = two.id(1, Type::Profiles, "Work");
    let b = &two.browsers[1];
    let name = b.bridge.shared(b.engine.as_ref().unwrap(), "profile", &work).unwrap().unwrap();
    let now = two.now() + 1;
    two.browsers[0].engine.as_mut().unwrap().delete(Key::new("profile", "", &name), now).unwrap();
    two.sync(0);
    two.sync(1);
    let b = &mut two.browsers[1];
    let engine = b.engine.as_mut().unwrap();
    assert!(engine.db().execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE kind = 'item'", []).unwrap() > 0);
    let bridge = b.connections.get_mut(&(APP.into(), Type::Profiles)).unwrap();
    let update = bridge.updates(engine, APP, Type::Profiles);
    assert!(update.is_ok(), "the profile store could not take its deletion: {update:?}");
    let entries = update.unwrap().entities;
    assert_eq!(entries.len(), 1);
    assert!(entries[0].deleted && entries[0].hash == entry_hash(Type::Profiles, &work));
}

#[test]
fn a_missing_theme_is_not_a_request_to_remove_it() {
    let mut two = Two::new();
    let t = Type::Spaces;
    let home = two.id(0, t, "Home");
    let theme = json!({"colors":["#123456"],"appearance":"dark","grain":10,"translucency":20});
    two.act(0, |b| b.put(t, &home, json!({"theme":theme})));
    two.settle();
    two.act(0, |b| {
        let mut m = Message::default();
        m.add(1, entry_name(t, &home).as_str());
        m.add(2, json!({"profile":b.names()[0].0,"title":"Renamed"}).to_string().as_str());
        b.profiles.get_mut(APP).unwrap().parts.get_mut(&t).unwrap().put(entry_hash(t, &home), m);
    });
    two.settle();
    let there = |two: &Two| two.browsers[1].all(t).remove(0).1;
    assert_eq!((&there(&two)["title"], &there(&two)["theme"]), (&json!("Renamed"), &theme));
    two.act(0, |b| b.put(t, &home, json!({"theme":null})));
    two.settle();
    assert!(there(&two).get("theme").is_none());
}

/// A profile's first join wasn't stored or uploaded. Its store already joined under the first name.
#[test]
fn a_store_follows_a_profile_that_joins_again_under_another_name() {
    let mut two = Two::apart();
    two.sync(0);
    let work = two.browsers[0].new_profile("Work");
    let shared = |b: &Browser| b.bridge.shared(b.engine.as_ref().unwrap(), "profile", &work).unwrap().unwrap();
    two.round(0, Type::Profiles);
    let before = shared(&two.browsers[0]);
    let t = Type::Words;
    let mut m = Message::default();
    m.add(1, "example");
    two.browsers[0].profiles.get_mut(&work).unwrap().parts.entry(t).or_default().put(t.hash("example"), m);
    two.round_of(0, &work, t);
    let b = &mut two.browsers[0];
    b.stored.insert(work.clone(), b.profiles[&work].clone());
    b.crash();
    b.put(Type::Profiles, &work, json!({"title":"Office"}));
    two.round_of(0, &work, t);
    two.round(0, Type::Profiles);
    let b = &two.browsers[0];
    assert_ne!(shared(b), before);
    assert!(b.connections[&(work.clone(), t)].moved(b.engine.as_ref().unwrap(), &work, t).unwrap());
    two.settle();
    let peer = &two.browsers[1];
    let office = two.id(1, Type::Profiles, "Office");
    let personal = two.id(1, Type::Profiles, "Personal");
    assert_eq!(peer.profiles[&office].parts[&t].live().next().unwrap().1.text(1), Some("example"));
    assert_eq!(peer.profiles[&personal].parts[&t].live().count(), 0);
}

/// The link can arrive before the new space's local folder exists. It stays visible until the move can be applied.
#[test]
fn a_link_moves_from_the_bar_into_a_new_space() {
    let mut two = Two::new();
    let [here, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Personal"));
    two.link(0, &here, None, "Reading");
    two.settle();
    two.act(0, |b| {
        let space = new_id();
        b.new_space(&space, "Later", &here, 1);
        let p = b.profiles.get_mut(&here).unwrap();
        let link = field(p.children(BAR)[0], 10);
        let folder = p.ensure("tangent.space_uuid", &space);
        p.change(&link, |mut m| { m.set(14, folder.as_str()); m });
    });
    two.round(0, Type::Spaces);
    two.round_of(0, &here, Type::Bookmarks);
    two.sync(0);
    two.sync(1);
    two.round(1, Type::Spaces);
    two.round_of(1, &there, Type::Bookmarks);
    assert_eq!(bookmarks(&two.browsers[1].view()).len(), 1);
    let view = two.settle();
    assert_eq!(view["spaces"][1][3][0][0], "Reading");
    assert_eq!(bookmarks(&view).len(), 1);
}

#[test]
fn an_empty_bookmark_file_recovers_both_browsers_links() {
    let mut two = Two::new();
    for i in [0, 1] {
        let of = two.id(i, Type::Profiles, "Personal");
        two.link(i, &of, None, &format!("link {i}"));
    }
    let before = two.settle();
    assert_eq!(bookmarks(&before).len(), 2);
    let of = two.id(1, Type::Profiles, "Personal");
    let b = &mut two.browsers[1];
    b.stored.get_mut(&of).unwrap().parts.remove(&Type::Bookmarks);
    b.crash();
    assert_eq!(two.settle(), before);
}

/// An ordinary bookmark added offline has no space to carry it into the surviving profile.
#[test]
fn an_offline_bookmark_outlives_its_profile() {
    let mut two = Two::with_work();
    let [there, here] = [0, 1].map(|i| two.id(i, Type::Profiles, "Work"));
    two.act(0, |b| b.drop_profile(&there));
    settle(&mut two.browsers[..1], &two.net, &mut two.dice).unwrap();
    two.link(1, &here, None, "Offline");
    let view = two.settle();
    assert_eq!(titles(&view, "profiles"), ["Personal"]);
    assert_eq!(bookmarks(&view).iter().filter(|v| v.contains("Offline")).count(), 1);
    assert!(!two.browsers[1].profiles.contains_key(&here));
}

#[test]
fn a_profile_name_and_space_icon_can_be_restored_after_joining() {
    let mut two = Two::apart();
    for (i, icon) in [(0, "📚"), (1, "🌳")] {
        two.act(i, |b| {
            let (space, _, profile) = b.spaces()[0].clone();
            b.put(Type::Spaces, &space, json!({"icon":icon}));
            if i == 1 {
                b.put(Type::Profiles, &profile, json!({"title":"Mine"}));
            }
            b.store_app();
        });
    }
    settle(&mut two.browsers[..1], &two.net, &mut two.dice).unwrap();
    assert_eq!(titles(&two.settle(), "profiles"), ["Personal"]);
    assert_eq!(two.browsers[1].all(Type::Spaces)[0].1["icon"], "📚");
    two.browsers[1].crash();
    let now = two.now();
    let engine = two.browsers[1].engine.as_mut().unwrap();
    let lost = engine.lost_edits().unwrap().into_iter().map(|c| (c.key, c.value)).collect();
    assert_eq!(engine.put_back(lost, now).unwrap().len(), 2);
    assert_eq!(titles(&two.settle(), "profiles"), ["Mine"]);
    for b in &two.browsers {
        assert_eq!(b.all(Type::Spaces)[0].1["icon"], "🌳");
    }
}

#[test]
fn deleting_from_an_older_file_after_a_remote_rename_stays_deleted() {
    let mut two = Two::new();
    let [here, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Personal"));
    two.link(0, &here, None, "Before");
    two.settle();
    let stored = two.browsers[1].stored.clone();
    two.act(0, |b| {
        let p = b.profiles.get_mut(&here).unwrap();
        let link = field(p.children(BAR)[0], 10);
        p.change(&link, |mut m| { m.set(11, "After"); m });
    });
    assert_eq!(two.settle()["profiles"][0]["bar"][0][0], "After");
    two.browsers[1].stored = stored;
    two.browsers[1].crash();
    two.act(1, |b| {
        let p = b.profiles.get_mut(&there).unwrap();
        let link = field(p.children(BAR)[0], 10);
        p.remove(&link);
    });
    assert!(bookmarks(&two.settle()).is_empty());
}

/// An offline bookmark of a deleted profile follows the first profile, even when it still needs its Favorites folder.
#[test]
fn moving_a_profile_first_brings_the_favorites_of_missing_profiles() {
    let mut two = Two::new();
    two.act(0, |b| { b.new_profile("Work"); });
    two.settle();
    let work = two.id(0, Type::Profiles, "Work");
    two.act(0, |b| {
        b.engine.as_mut().unwrap().edit(Key::new("item", "", &new_id()), json!({
            "type":"link", "title":"Reading", "url":"https://a.example/", "profile":new_id(), "parent":"favorites", "order":"8"
        }), CLOCK.get()).unwrap();
    });
    assert_eq!(two.settle()["profiles"][0]["favorites"][0][0], "Reading");
    two.act(0, |b| b.insert(Type::Profiles, &work, 0));
    let now = two.now();
    let local = two.browsers[0].after_edit(&mut two.dice, now);
    assert_eq!(local["profiles"][0]["title"], "Work");
    assert_eq!(local["profiles"][0]["favorites"][0][0], "Reading");
    assert_eq!(local, two.settle());
}

#[test]
fn a_busy_browser_never_crashes_even_on_a_zero_roll() {
    let mut two = Two::new();
    let now = two.now();
    let mut dice = Dice(0u64.wrapping_sub(0x9e37_79b9_7f4a_7c15));
    assert_eq!(Dice(dice.0).roll(100_000), 0);
    assert!(two.browsers[0].pump(&mut dice, Activity::Editing, now).is_ok());
}

#[test]
fn an_unreadable_deletion_does_not_make_a_search_engine_the_default() {
    let mut two = Two::new();
    let now = two.now();
    let b = &mut two.browsers[0];
    let of = b.names()[0].0.clone();
    let profile = b.profiles.get_mut(&of).unwrap();
    let mut dice = Dice(1);
    while profile.default_search().is_none() {
        profile.edit_engine(&mut dice, "here");
    }
    let engine = b.engine.as_mut().unwrap();
    let shared = b.bridge.shared(engine, "profile", &of).unwrap().unwrap();
    let deleted = Key::new("search", &shared, &new_id());
    engine.edit(Key::new("setting", &shared, "default-search"), json!(deleted.name), now).unwrap();
    engine.delete(deleted.clone(), now).unwrap();
    let before = b.view();
    let db = b.engine.as_ref().unwrap().db();
    assert_eq!(db.execute("UPDATE items SET sealed = zeroblob(length(sealed)) WHERE id = ? AND gone", [deleted.id(&b.session.master).0]).unwrap(), 1);
    assert_eq!(before, b.view());
}

/// The download is in the account database when the deletion is recorded, but the bookmark store has never seen the new link.
#[test]
fn deleting_a_space_or_profile_leaves_unseen_bookmarks() {
    for t in [Type::Spaces, Type::Profiles] {
        let mut two = Two::with_work();
        let work = two.id(1, Type::Profiles, "Work");
        let office = two.id(1, Type::Spaces, "Office");
        let here = two.id(0, t, if t == Type::Spaces { "Office" } else { "Work" });
        if t == Type::Profiles {
            two.act(0, |b| {
                let profile = b.profiles.get_mut(&here).unwrap();
                let folder = new_id();
                profile.add(&folder, OTHER, 0, None, "Archive");
                profile.add(&new_id(), &folder, 0, Some("https://closed.example/"), "Closed");
            });
            assert!(two.settle().to_string().contains("Closed"));
        }
        two.link(1, &work, (t == Type::Spaces).then_some(&office), "Unseen");
        two.round_of(1, &work, Type::Bookmarks);
        two.sync(1);
        two.act(0, |b| if t == Type::Spaces { b.drop_space(&here) } else { b.drop_profile(&here) });
        two.sync(0);
        two.round(0, t);
        let view = two.settle();
        let links = bookmarks(&view);
        assert_eq!(links.iter().filter(|l| l.contains("Unseen")).count(), 1, "{t:?} {links:?}");
        if t == Type::Spaces {
            assert!(!links.iter().any(|l| l.contains("in the office")));
            assert_eq!(view["profiles"][1]["other"][0][0], "Unseen");
        } else {
            assert!(!links.iter().any(|l| l.contains("work bar") || l.contains("Closed") || l.contains("Archive")));
            assert!(links.iter().any(|l| l.contains("in the office")));
        }
    }
}

/// A child added while its parent's deletion was on the way, then removed before the next fetch.
#[test]
fn a_folder_deletion_survives_the_removal_of_its_unsent_child() {
    for (remove_first, remove_second) in [(true, false), (false, true), (true, true)] {
        let mut two = Two::new();
        let t = Type::Bookmarks;
        let [here, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Personal"));
        let [folder, first, second] = [(); 3].map(|_| new_id());
        two.act(0, |b| {
            let p = b.profiles.get_mut(&here).unwrap();
            let favorites = p.ensure("tangent.favorites", "1");
            p.add(&folder, &favorites, 0, None, "folder");
        });
        two.settle();
        two.act(1, |b| b.profiles.get_mut(&there).unwrap().remove(&folder));
        two.round_of(1, &there, t);
        two.sync(1);
        two.sync(0);
        two.act(0, |b| {
            let bridge = b.connections.get_mut(&(here.clone(), t)).unwrap();
            let updates = bridge.updates(b.engine.as_mut().unwrap(), &here, t).unwrap();
            assert!(updates.entities.iter().any(|e| e.deleted && e.hash == t.hash(&folder)));
            let p = b.profiles.get_mut(&here).unwrap();
            p.add(&first, &folder, 0, None, "first");
            p.add(&second, &folder, 1, None, "second");
            p.marks().number = updates.number;
            p.update(t, updates.entities);
            assert_eq!(p.children(&folder).len(), 2);
            if remove_first {
                p.remove(&first);
            }
            if remove_second {
                p.remove(&second);
            }
        });
        two.round_of(0, &here, t);
        assert!(two.browsers[0].profiles[&here].mark(&folder).is_none(), "the skipped deletion was lost");
        two.settle();
        for (b, of) in two.browsers.iter().zip([here, there]) {
            let p = &b.profiles[&of];
            assert!(p.mark(&folder).is_none());
            for (child, removed) in [(&first, remove_first), (&second, remove_second)] {
                assert_eq!(p.mark(child).is_none(), removed);
                if !removed {
                    assert_eq!(p.mark(child).unwrap().text(14), p.own("tangent.favorites", Some("1")).as_deref());
                }
            }
        }
    }
}

/// Work can acknowledge a change to an old copy after Personal has already received the link.
#[test]
fn moving_a_space_uses_the_copy_in_that_space() {
    let cases = [(false, false, false), (true, false, false), (false, true, false), (true, true, false), (false, false, true)];
    let kept = cases.map(|(remove_first, move_link, doubt)| {
        let mut two = Two::with_work();
        two.act(0, |b| { b.new_profile("Third"); });
        let t = Type::Bookmarks;
        let [work, home, third] = ["Work", "Personal", "Third"].map(|p| two.id(0, Type::Profiles, p));
        let [there, personal] = ["Work", "Personal"].map(|p| two.id(1, Type::Profiles, p));
        let office = two.id(1, Type::Spaces, "Office");
        two.link(0, &work, None, "Later");
        two.settle();

        // The other Mac puts a bar link in Office and moves Office into Personal.
        let link = field(two.browsers[1].profiles[&there].children(BAR)[1], 10);
        let change = |b: &mut Browser, of: &str, field, value: &str| {
            b.profiles.get_mut(of).unwrap().change(&link, |mut m| { m.set(field, value); m });
        };
        two.act(1, |b| {
            let folder = b.profiles[&there].own("tangent.space_uuid", Some(&office)).unwrap();
            change(b, &there, 14, &folder);
        });
        two.round_of(1, &there, t);
        two.act(1, |b| b.move_space(&office, &personal));
        two.round(1, Type::Spaces);
        two.round_of(1, &personal, t);
        two.round_of(1, &there, t);
        two.sync(1);
        two.sync(0);
        two.round(0, Type::Spaces);
        two.round_of(0, &home, t);
        two.round_of(0, &home, t); // the local tab UUID

        if doubt {
            two.act(1, |b| change(b, &personal, 11, "First"));
            two.round_of(1, &personal, t);
            two.sync(1);
            two.sync(0);
            two.round_of(0, &home, t);
        }

        // Edit and undo before Work hears of the removal. Its last version is now newer.
        two.act(0, |b| {
            change(b, &work, 11, "temporary");
            change(b, &work, 11, "Later");
        });
        two.round_of(0, &work, t);
        if doubt {
            // The move starts after committing an unrelated edit, before Fetch asks for updates again.
            two.link(0, &home, None, "Another link");
            let now = two.now();
            let b = &mut two.browsers[0];
            let part = b.profiles.get_mut(&home).unwrap().marks();
            let (changes, _) = part.fetch(t);
            let entities = changes.iter().map(|(h, _)| part.entity(h)).collect();
            let engine = b.engine.as_mut().unwrap();
            let done = b.connections.get_mut(&(home.clone(), t)).unwrap().commit(engine, &home, t, entities, now).unwrap();
            part.confirm(t, changes, done);
            let uncertain: bool = engine.db().query_row(
                "SELECT digest IS NULL FROM app_shown WHERE profile = ? AND part = 'item' AND called = ?",
                [&home, &link], |r| r.get(0)).unwrap();
            assert!(uncertain);
        } else {
            two.settle();
        }

        let office = two.id(0, Type::Spaces, "Office");
        let other = two.id(1, Type::Spaces, "Home");
        two.act(1, |b| {
            if move_link {
                let folder = b.profiles[&personal].own("tangent.space_uuid", Some(&other)).unwrap();
                change(b, &personal, 14, &folder);
            } else {
                change(b, &personal, 11, "Reading");
            }
        });
        let wanted = two.browsers[1].view()["spaces"].clone();
        two.act(0, |b| b.move_space(&office, &third));
        two.round(0, Type::Spaces);
        if remove_first {
            two.round_of(0, &home, t);
        }
        two.round_of(0, &third, t);
        two.sync(0);
        two.round_of(1, &personal, t);
        two.sync(1);
        let after = two.settle();
        wanted.as_array().unwrap().iter().enumerate().all(|(i, s)| s[3] == after["spaces"][i][3])
    });
    assert_eq!(kept, [true; 5], "lost the peer's edit for (source removed first, link moved, doubt) in {cases:?}");
}

/// As in OfflineBookmarkMove, the copy reaches disk before the catalog. Removal can reach it later.
#[test]
fn restart_finishes_only_a_committed_space_move() {
    let mut two = Two::with_work();
    let [home, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    let b = &mut two.browsers[0];
    let before = b.stored.clone();
    let folder = |p: &Profile| p.own("tangent.space_uuid", Some(&office));
    let original = folder(&before[&work]).unwrap();
    b.copy_space(&office, &home);
    b.crash();
    assert_eq!(folder(&b.profiles[&work]), Some(original.clone()));
    assert_eq!(folder(&b.profiles[&home]), None, "the binding never committed");

    // Restart with the catalog committed and the old source file still on disk.
    b.move_space(&office, &home);
    b.stored.insert(work.clone(), before[&work].clone());
    b.crash();
    assert_eq!(folder(&b.profiles[&home]), Some(original.clone()));
    assert_eq!(folder(&b.profiles[&work]), None);
    assert_eq!(b.view().to_string().matches("in the office").count(), 1);

    // A restored target file without the copy cannot authorize removing the source.
    b.stored.insert(home.clone(), before[&home].clone());
    b.crash();
    assert_eq!(folder(&b.profiles[&work]), Some(original));
    b.drop_space(&office);
    b.crash();
    assert_eq!(folder(&b.profiles[&work]), None, "an explicit deletion retires the remaining copy");
}

#[test]
fn local_commit_facts_stop_at_the_bridge() {
    let mut deletion = Entity { hash: "test".into(), deleted: true, ..Entity::default() }.write(Type::Spaces);
    let read = |wire: &Message| Entity::read(Type::Spaces, wire).unwrap().local;
    assert!(read(&deletion).is_empty());
    deletion.add(50001, "known-empty");
    assert_eq!(read(&deletion), ["known-empty"]);
    deletion.add(50001, "link");
    assert_eq!(read(&deletion), ["known-empty", "link"]);

    let mut two = Two::with_work();
    let work = two.id(0, Type::Profiles, "Work");
    let office = two.id(0, Type::Spaces, "Office");
    let t = Type::Bookmarks;
    two.link(0, &work, Some(&office), "transport");
    let now = two.now();
    let b = &mut two.browsers[0];
    let part = b.profiles.get_mut(&work).unwrap().marks();
    let hash = part.live().find(|(_, m)| field(m, 11) == "transport").unwrap().0;
    let mut wire = part.entity(hash).write(t);
    wire.add(50001, work.as_str());
    // The profile key can also be the account profile. A second local string is unambiguous.
    wire.add(50001, "only-on-this-device");
    let entry = Entity::read(t, &Message::read(&wire.write()).unwrap()).unwrap();
    assert_eq!(entry.local, [work.as_str(), "only-on-this-device"]);
    assert_eq!(entry.write(t), part.entity(hash).write(t));
    let engine = b.engine.as_mut().unwrap();
    b.connections.get_mut(&(work.clone(), t)).unwrap().commit(engine, &work, t, vec![entry], now).unwrap();
    two.sync(0);
    two.sync(1);
    for b in &two.browsers {
        let records = b.engine.as_ref().unwrap().list("item", "").unwrap();
        let record = records.iter().find(|c| c.value.as_ref().is_some_and(|v| v["title"] == "transport")).unwrap();
        assert!(!format!("{record:?}").contains("only-on-this-device"));
    }
}

fn office_link(b: &Browser, of: &str) -> String {
    let (_, link) = b.profiles[of].parts[&Type::Bookmarks].live().find(|(_, m)| field(m, 11) == "in the office").unwrap();
    field(link, 10)
}

fn rename_link(b: &mut Browser, of: &str, id: &str, name: &str) {
    b.profiles.get_mut(of).unwrap().change(id, |mut m| { m.set(11, name); m });
}

fn account_link(b: &Browser, of: &str, id: &str) -> Key {
    let name: String = b.engine.as_ref().unwrap().db().query_row(
        "SELECT name FROM app_shown WHERE profile=? AND part='item' AND local=?",
        [of, &Type::Bookmarks.hash(id)], |r| r.get(0)).unwrap();
    Key::new("item", "", &name)
}

fn account_title(b: &Browser, key: &Key) -> Value {
    b.engine.as_ref().unwrap().get(key).unwrap().unwrap().value.unwrap()["title"].clone()
}

#[derive(Clone, Copy, Debug)]
enum Return { File, Base, Catalog, MissingSource, Favorites, PeerMove }

/// Work revives the old tombstone when copying back. C is already in the account but the local model still has B.
fn returning(cut: Return) {
    let mut two = Two::with_work();
    let t = Type::Bookmarks;
    let [home, work] = ["Personal", "Work"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    let there = two.id(1, Type::Profiles, "Work");
    let id = office_link(&two.browsers[0], &work);
    let peer = office_link(&two.browsers[1], &there);
    let key = account_link(&two.browsers[0], &work, &id);
    let version = |b: &Browser| b.profiles[&work].parts[&t].entries[&t.hash(&id)].version;
    let old = version(&two.browsers[0]);
    assert!(old > 0);
    two.act(0, |b| b.move_space(&office, &home));
    two.round(0, Type::Spaces);
    two.round_of(0, &home, t);
    two.act(0, |b| rename_link(b, &home, &id, "B"));
    two.round_of(0, &home, t);
    two.sync(0);
    assert_eq!(account_title(&two.browsers[0], &key), "B");
    two.browsers[0].store();
    two.browsers[0].crash();
    assert!(two.browsers[0].profiles[APP].folder_moves.is_empty());
    two.round(0, Type::Profiles);
    two.round(0, Type::Spaces);
    two.act(1, |b| {
        rename_link(b, &there, &peer, "C");
        if matches!(cut, Return::Favorites) {
            let p = b.profiles.get_mut(&there).unwrap();
            let parent = p.ensure("tangent.favorites", "1");
            p.change(&peer, |mut m| { m.set(14, parent.as_str()); m });
        }
    });
    two.round_of(1, &there, t);
    two.sync(1);
    two.sync(0);
    assert_eq!(account_title(&two.browsers[0], &key), "C");
    two.act(0, |b| match cut {
        Return::Catalog => b.move_space(&office, &work),
        Return::Base => { b.copy_space(&office, &work); }
        _ => { b.save_space_copy(&office, &work); }
    });
    // A pre-upgrade or lost recording leaves the copy in place. A newly interrupted copy is recovered.
    let recover = matches!(cut, Return::Favorites);
    if !recover {
        two.browsers[0].stored.get_mut(APP).unwrap().folder_moves.remove(&(office.clone(), work.clone()));
    }
    two.browsers[0].crash();
    two.round(0, Type::Profiles);
    two.round(0, Type::Spaces);
    let b = &mut two.browsers[0];
    assert_eq!(version(b), old);
    if recover {
        assert!(b.profiles[&work].mark(&id).is_none());
    } else {
        assert_eq!(field(b.profiles[&work].mark(&id).unwrap(), 11), "B");
    }
    if matches!(cut, Return::MissingSource) {
        // RebindSpaceProfile cannot load the old profile and its directory is gone.
        b.profiles.remove(&home);
        b.move_space(&office, &work);
        two.round(0, Type::Spaces);
    }
    if matches!(cut, Return::PeerMove) {
        two.sync(1);
        two.round(1, Type::Spaces);
        let other = two.id(1, Type::Spaces, "Office");
        two.act(1, |b| b.move_space(&other, &there));
        two.round(1, Type::Spaces);
        two.sync(1);
        two.sync(0);
        two.round(0, Type::Spaces);
        assert!(two.browsers[0].spaces().iter().any(|s| s.0 == office && s.2 == work));
    }
    for _ in 0..3 {
        two.round_of(0, &work, t);
    }
    let b = &two.browsers[0];
    assert_eq!(account_title(b, &key), "C", "{cut:?}");
    if matches!(cut, Return::Favorites) {
        let p = &b.profiles[&work];
        let favorites = p.own("tangent.favorites", Some("1")).unwrap();
        assert_eq!(field(p.mark(&id).unwrap(), 14), favorites);
        assert_eq!(field(p.mark(&id).unwrap(), 11), "C");
        assert!(!p.unsent(&id));
        assert_eq!(b.view().to_string().matches("\"C\"").count(), 1);
    }
}

#[test]
fn return_after_destination_write() { returning(Return::File); }
#[test]
fn return_after_base_write() { returning(Return::Base); }
#[test]
fn return_after_catalog_write() { returning(Return::Catalog); }
#[test]
fn return_without_the_source_profile() { returning(Return::MissingSource); }
#[test]
fn return_to_favorites_on_the_peer() { returning(Return::Favorites); }
#[test]
fn return_of_the_space_on_the_peer() { returning(Return::PeerMove); }

/// The browser accepted B after the last write of its source file. Restart that file before the destination has ever committed.
fn stale_source(chain: bool, repeat: bool) {
    let mut two = Two::with_work();
    two.act(0, |b| { b.new_profile("Third"); });
    two.settle();
    let [work, home, third] = ["Work", "Personal", "Third"].map(|p| two.id(0, Type::Profiles, p));
    let there = two.id(1, Type::Profiles, "Work");
    let office = two.id(0, Type::Spaces, "Office");
    let id = office_link(&two.browsers[0], &work);
    let peer = office_link(&two.browsers[1], &there);
    let key = account_link(&two.browsers[0], &work, &id);
    let t = Type::Bookmarks;
    let to = if chain { &third } else { &home };
    two.browsers[0].store();
    let old = two.browsers[0].stored[&work].clone();
    two.act(0, |b| rename_link(b, &work, &id, "B"));
    two.round_of(0, &work, t);
    two.sync(0);
    assert_eq!(account_title(&two.browsers[0], &key), "B");
    two.act(1, |b| rename_link(b, &there, &peer, "C"));
    two.round_of(1, &there, t);
    two.sync(1);
    two.sync(0);
    assert_eq!(account_title(&two.browsers[0], &key), "C");
    two.act(0, |b| {
        b.move_space(&office, &home);
        if chain {
            b.move_space(&office, &third);
            b.store_bookmarks(&home);
        }
        b.stored.insert(work.clone(), old);
    });
    for _ in 0..=usize::from(repeat) {
        two.browsers[0].crash();
        two.round(0, Type::Profiles);
        two.round(0, Type::Spaces);
        two.round_of(0, &work, t);
        for _ in 0..3 { two.round_of(0, to, t); }
        assert_eq!(account_title(&two.browsers[0], &key), "C");
        assert_eq!(field(two.browsers[0].profiles[to].mark(&id).unwrap(), 11), "C");
    }
}

#[test]
fn older_source_file_cannot_rewrite_a_newer_copy() { stale_source(false, false); }
#[test]
fn older_source_file_and_a_second_move_before_sync() { stale_source(true, false); }
#[test]
fn older_source_file_and_lost_destination_acknowledgement() { stale_source(false, true); }

#[test]
fn an_offline_reorder_after_copy_is_an_edit() {
    let mut two = Two::with_work();
    let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    two.link(0, &work, Some(&office), "second");
    two.settle();
    let id = office_link(&two.browsers[0], &work);
    two.act(0, |b| {
        b.move_space(&office, &home);
        let p = b.profiles.get_mut(&home).unwrap();
        let folder = p.own("tangent.space_uuid", Some(&office)).unwrap();
        let last = to_order(&bytes(p.children(&folder)[1]));
        p.change(&id, |mut m| { m.set(16, write_position(from_order(&between(Some(&last), None), &id))); m });
    });
    two.settle();
    for (i, b) in two.browsers.iter().enumerate() {
        let p = &b.profiles[&two.id(i, Type::Profiles, "Personal")];
        let folder = p.own("tangent.space_uuid", Some(&two.id(i, Type::Spaces, "Office"))).unwrap();
        assert_eq!(field(p.children(&folder)[0], 11), "second");
    }
}

#[test]
fn abandoned_copy_is_not_the_base_of_an_import() {
    let mut two = Two::with_work();
    let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    let id = office_link(&two.browsers[0], &work);
    let key = account_link(&two.browsers[0], &work, &id);
    let t = Type::Bookmarks;
    two.act(0, |b| {
        b.copy_space(&office, &home);
        b.drop_folder(&office, &home);
        b.store_bookmarks(&home);
        b.crash();
    });
    two.round(0, Type::Profiles);
    two.round(0, Type::Spaces);
    two.round_of(0, &home, t);
    two.act(0, |b| b.profiles.get_mut(&home).unwrap().add(&id, BAR, 0, Some("https://import.example/"), "import"));
    assert_eq!(two.browsers[0].profiles[&home].parts[&t].entries[&t.hash(&id)].version, -1);
    two.round_of(0, &home, t);
    assert_eq!(account_title(&two.browsers[0], &key), "in the office");
}

#[test]
fn retiring_a_space_folder_spares_the_link_moved_to_the_bar() {
    for catalog_first in [false, true] {
        for restart in [false, true] {
            let mut two = Two::with_work();
            let t = Type::Bookmarks;
            let [work, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Work"));
            let office = two.id(0, Type::Spaces, "Office");
            let id = office_link(&two.browsers[0], &work);
            let key = account_link(&two.browsers[0], &work, &id);
            two.act(1, |b| {
                let id = office_link(b, &there);
                b.profiles.get_mut(&there).unwrap().change(&id, |mut m| { m.set(14, BAR); m });
            });
            two.round_of(1, &there, t);
            two.sync(1);
            two.sync(0);
            two.act(0, |b| {
                b.drop_space(&office);
                if restart {
                    b.store();
                    b.crash();
                }
            });
            if restart { two.round(0, Type::Profiles); }
            if catalog_first { two.round(0, Type::Spaces); }
            two.round_of(0, &work, t);
            if !catalog_first { two.round(0, Type::Spaces); }
            let record = two.browsers[0].engine.as_ref().unwrap().get(&key).unwrap().unwrap();
            assert!(!record.deleted, "catalog first {catalog_first}, restart {restart}");
            assert_eq!(record.value.unwrap()["parent"], "bar");
            let view = two.settle();
            assert_eq!(view.to_string().matches("in the office").count(), 1);
        }
    }
}

#[test]
fn removing_a_link_before_its_space_is_an_individual_deletion() {
    for erase in [false, true] {
        let mut two = Two::with_work();
        let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
        let office = two.id(0, Type::Spaces, "Office");
        let id = office_link(&two.browsers[0], &work);
        let key = account_link(&two.browsers[0], &work, &id);
        two.act(0, |b| {
            b.profiles.get_mut(&work).unwrap().remove(&id);
            if erase { b.drop_space(&office); } else { b.move_space(&office, &home); }
            b.store();
            b.crash();
        });
        two.round(0, Type::Profiles);
        two.round(0, Type::Spaces);
        two.round_of(0, &work, Type::Bookmarks);
        assert!(two.browsers[0].engine.as_ref().unwrap().get(&key).unwrap().unwrap().deleted, "erase {erase}");
    }
}

fn no_bookmark_base(copy: bool, rename: bool) {
    let mut two = Two::with_work();
    let t = Type::Bookmarks;
    let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    let id = office_link(&two.browsers[0], &work);
    let key = account_link(&two.browsers[0], &work, &id);
    let target = if copy { &home } else { &work };
    two.act(0, |b| {
        let engine = b.engine.as_ref().unwrap();
        assert!(engine.lost_edits().unwrap().is_empty());
        assert!(engine.db().execute("DELETE FROM app_bases WHERE profile=? AND part='item' AND local=?", [&work, &t.hash(&id)]).unwrap() > 0);
        if copy {
            b.move_space(&office, &home);
            // Chromium assigned a different position to the same link.
            b.profiles.get_mut(&home).unwrap().change(&id, |mut m| {
                m.set(16, write_position(from_order("fe", &id)));
                m
            });
        }
        if rename { rename_link(b, target, &id, "recover me"); }
    });
    assert_eq!(two.browsers[0].profiles[target].parts[&t].entries[&t.hash(&id)].version == -1, copy);
    two.round(0, Type::Spaces);
    for _ in 0..3 { two.round_of(0, target, t); }
    let b = &two.browsers[0];
    assert_eq!(account_title(b, &key), "in the office");
    let lost = b.engine.as_ref().unwrap().lost_edits().unwrap();
    assert_eq!(lost.len(), usize::from(rename), "{lost:?}");
    if rename { assert_eq!(lost[0].value.as_ref().unwrap()["title"], "recover me"); }
}

#[test]
fn missing_tracker_base_keeps_the_unsent_title() { no_bookmark_base(false, true); }
#[test]
fn missing_copy_base_keeps_the_unsent_title() { no_bookmark_base(true, true); }
#[test]
fn missing_copy_base_does_not_report_a_new_position() { no_bookmark_base(true, false); }

/// An upgrade alone does not distinguish an old move from an individual delete.
/// The file may still contain the old tombstone after the new build offered it.
#[test]
fn legacy_removal_needs_a_durable_delivery() {
    for save in [false, true] {
        let mut two = Two::with_work();
        let t = Type::Bookmarks;
        let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
        let office = two.id(0, Type::Spaces, "Office");
        let id = office_link(&two.browsers[0], &work);
        let key = account_link(&two.browsers[0], &work, &id);
        // The old build stored an unmarked removal. Its database predates the new table.
        two.act(0, |b| {
            b.move_space(&office, &home);
            for e in b.profiles.get_mut(&work).unwrap().marks().entries.values_mut() { e.retired = false; }
            b.store();
            b.engine.as_ref().unwrap().db().execute_batch("DROP TABLE IF EXISTS app_retirement").unwrap();
            b.crash();
        });
        for pass in 0..2 {
            two.round(0, Type::Profiles);
            two.round(0, Type::Spaces);
            two.round_of(0, &work, t);
            assert_eq!(account_title(&two.browsers[0], &key), "in the office");
            if pass == 0 {
                if save { two.browsers[0].store(); }
                two.browsers[0].crash();
            }
        }
        let db = two.browsers[0].engine.as_ref().unwrap().db();
        let first: i64 = db.query_row("SELECT number FROM app_retirement WHERE profile = ?", [&work], |r| r.get(0)).unwrap();
        assert_eq!(first == 0, save);
    }
}

#[test]
fn a_revived_link_can_be_deleted_individually() {
    let mut two = Two::with_work();
    let t = Type::Bookmarks;
    let [work, home] = ["Work", "Personal"].map(|p| two.id(0, Type::Profiles, p));
    let office = two.id(0, Type::Spaces, "Office");
    let id = office_link(&two.browsers[0], &work);
    let key = account_link(&two.browsers[0], &work, &id);
    two.act(0, |b| {
        b.move_space(&office, &home);
        b.move_space(&office, &work);
        b.profiles.get_mut(&work).unwrap().remove(&id);
        b.move_space(&office, &home);
    });
    two.round(0, Type::Spaces);
    two.round_of(0, &work, t);
    assert!(two.browsers[0].engine.as_ref().unwrap().get(&key).unwrap().unwrap().deleted);
}

/// A peer deletes a folder before hearing about its last child. This Mac needs
/// a destination for the child, and the peer can undo before it is ready.
fn waiting_for_folder(space: bool, restore: bool) {
    let mut two = Two::new();
    let [here, there] = [0, 1].map(|i| two.id(i, Type::Profiles, "Personal"));
    let [folder, link, other, later] = [(); 4].map(|_| new_id());
    let t = Type::Bookmarks;
    two.act(0, |b| {
        let p = b.profiles.get_mut(&here).unwrap();
        p.add(&folder, BAR, 0, None, "Books");
        p.add(&other, BAR, 1, None, "Unrelated");
    });
    two.settle();
    two.act(0, |b| {
        let p = b.profiles.get_mut(&here).unwrap();
        p.add(&link, &folder, 0, Some("https://book.example/"), "Page");
        p.name_tabs();
    });
    two.round_of(0, &here, t);
    if space {
        two.act(1, |b| b.new_space(&later, "Later", &there, 1));
        two.round(1, Type::Spaces);
    }
    two.act(1, |b| {
        let p = b.profiles.get_mut(&there).unwrap();
        let destination = if space { p.ensure("tangent.space_uuid", &later) } else { p.ensure("tangent.favorites", "1") };
        p.change(&folder, |mut m| { m.set(14, destination.as_str()); m });
    });
    two.round_of(1, &there, t);
    two.sync(1);
    two.act(1, |b| b.profiles.get_mut(&there).unwrap().remove(&folder));
    two.round_of(1, &there, t);
    two.sync(1);
    two.sync(0);
    let engine = two.browsers[0].engine.as_ref().unwrap();
    let gone = engine.get(&Key::new("item", "", &folder)).unwrap().unwrap();
    assert!(gone.deleted);
    assert_eq!(gone.parent, Some(if space { format!("space:{later}") } else { "favorites".into() }));
    if space {
        assert!(two.browsers[0].bridge.shared(engine, "space", &later).unwrap().is_none());
    }
    if !space && !restore {
        // Accept the delivery, but leave its request for Favorites unanswered.
        let b = &mut two.browsers[0];
        let bridge = b.connections.get_mut(&(here.clone(), t)).unwrap();
        let updates = bridge.updates(b.engine.as_mut().unwrap(), &here, t).unwrap();
        assert!(updates.needs_favorites);
        let p = b.profiles.get_mut(&here).unwrap();
        p.marks().number = updates.number;
        p.update(t, updates.entities);
    } else {
        two.round_of(0, &here, t);
    }
    let p = &two.browsers[0].profiles[&here];
    assert!(p.mark(&link).is_some(), "recursive removal while waiting for the destination");
    if !restore {
        // The unrelated deletion arrives while the destination is still missing.
        two.act(1, |b| b.profiles.get_mut(&there).unwrap().remove(&other));
        two.round_of(1, &there, t);
        two.sync(1);
        two.sync(0);
        two.round_of(0, &here, t);
        assert!(two.browsers[0].profiles[&here].mark(&other).is_none());
        assert!(two.browsers[0].profiles[&here].mark(&link).is_some());
        if space {
            two.round(0, Type::Spaces);
        }
        two.settle();
        let p = &two.browsers[0].profiles[&here];
        assert!(p.mark(&folder).is_none());
        assert!(p.mark(&other).is_none());
        assert!(p.mark(&link).is_some());
        return;
    }
    two.act(1, |b| {
        let p = b.profiles.get_mut(&there).unwrap();
        let destination = if space { p.ensure("tangent.space_uuid", &later) } else { p.ensure("tangent.favorites", "1") };
        p.add(&folder, &destination, 0, None, "Books");
    });
    two.round_of(1, &there, t);
    two.sync(1);
    two.sync(0);
    two.settle();
    for (b, of) in two.browsers.iter().zip([here, there]) {
        let p = &b.profiles[&of];
        assert_eq!(p.children(&folder).len(), 1);
        assert_eq!(field(p.children(&folder)[0], 10), link);
    }
}

#[test]
fn a_restored_folder_keeps_the_link_waiting_for_favorites() { waiting_for_folder(false, true); }
#[test]
fn a_restored_folder_keeps_the_link_waiting_for_an_unnamed_space() { waiting_for_folder(true, true); }
#[test]
fn another_deletion_arrives_while_the_link_waits() {
    waiting_for_folder(false, false);
    waiting_for_folder(true, false);
}
