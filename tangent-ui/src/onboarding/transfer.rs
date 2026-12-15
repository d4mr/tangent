//! UI-local choices. The host owns the source files, plans and commit receipts.
//! An index only identifies an item in this window's current snapshot.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    Discover,
    Preview {
        source: usize,
    },
    Commit {
        source: usize,
        profile: String,
        space: String,
        groups: Vec<usize>,
        history: bool,
        passwords: bool,
        sessions: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    #[serde(default, deserialize_with = "read_icon")]
    pub icon: Option<secant::prelude::Bitmap>,
    pub browser: String,
    pub name: String,
    pub history: bool,
    #[serde(default)]
    pub sessions: bool,
}

// Decode once on receipt. Cloning the panel model shares the bitmap.
fn read_icon<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<secant::prelude::Bitmap>, D::Error> {
    let encoded = String::deserialize(d)?;
    if !encoded.is_ascii() || encoded.len() > 32768 || encoded.len() % 2 != 0 {
        return Ok(None);
    }
    let bytes = (0..encoded.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&encoded[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>();
    Ok(bytes
        .ok()
        .and_then(|b| secant::prelude::Bitmap::from_png(&b).ok()))
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Group {
    #[serde(default)]
    pub favorite_tiles: bool,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub colors: Vec<String>,
    pub name: String,
    pub count: usize,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub spaces: Vec<Space>,
}
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
pub struct Receipt {
    pub links: usize,
    #[serde(default)]
    pub favorites: usize,
    pub spaces: usize,
    pub profile: bool,
    pub overflow: usize,
    pub dropped: usize,
    pub history: usize,
    pub passwords: usize,
    #[serde(default)]
    pub sessions: usize,
    pub warning: String,
}
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Activity {
        active: bool,
    },
    Sources {
        sources: Vec<Source>,
    },
    Preview {
        groups: Vec<Group>,
        profiles: Vec<Profile>,
        warning: String,
        active: String,
        can_create: bool,
    },
    KeychainPrompt {
        browser: String,
        active: bool,
        #[serde(default)]
        unlocked: bool,
    },
    Finished(Receipt),
    Error {
        message: String,
    },
}
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum Page {
    #[default]
    Discovering,
    Browsers,
    Profiles,
    Arc,
    Reading,
    Review,
    Data,
    Destination,
    Keychain,
    Committing,
    Done,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    Browser(usize),
    Manual,
    ToggleProfile(usize),
    ToggleCollection(usize, usize),
    Source(usize),
    Group(usize),
    History,
    Passwords,
    Sessions,
    Destination,
    Data,
    Profile(usize),
    Space(usize),
    Split,
    NewSpace,
    NewProfile,
    Review,
    Commit,
    ConfirmKeychain,
    SkipSessionsAndCommit,
    Another,
    Retry,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ArcProfile {
    pub source: usize,
    pub selected: BTreeSet<usize>,
    pub groups: Vec<Group>,
    pub warning: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Transfer {
    pub arc: Vec<ArcProfile>,
    pub arc_batch: bool,
    pub profiles_created: usize,
    pub page: Page,
    pub sources: Vec<Source>,
    pub source: usize,
    pub imported: BTreeSet<usize>,
    pub groups: Vec<Group>,
    pub selected: BTreeSet<usize>,
    pub history: bool,
    pub passwords: bool,
    pub sessions: bool,
    pub keychain_prompt: Option<String>,
    pub unlocked_browsers: BTreeSet<String>,
    pub profiles: Vec<Profile>,
    pub profile: String,
    pub space: String,
    pub can_create: bool,
    pub warning: String,
    pub receipt: Receipt,
}
impl Transfer {
    pub fn current(&self) -> Option<&Source> {
        self.sources.get(self.source)
    }
    pub fn target(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == self.profile)
    }
    pub fn profile_label(&self) -> String {
        self.target().map(|p| p.name.clone()).unwrap_or_else(|| {
            self.current()
                .map(|s| {
                    if s.browser == "Arc" {
                        s.name.clone()
                    } else if s.name == "Default" {
                        s.browser.clone()
                    } else {
                        format!("{} · {}", s.browser, s.name)
                    }
                })
                .unwrap_or_default()
        })
    }
    pub fn space_label(&self) -> String {
        if self.space == "split" {
            let names: Vec<_> = self
                .selected
                .iter()
                .filter_map(|i| self.groups.get(*i))
                .filter(|g| !g.icon.is_empty())
                .map(|g| g.name.as_str())
                .collect();
            return match names.as_slice() {
                [] => "New space".into(),
                [one] => format!("New space · {one}"),
                [a, b] => format!("{a} & {b}"),
                _ => format!("{} Arc spaces", names.len()),
            };
        }
        if self.space == "new" {
            return "New space".into();
        }
        self.target()
            .and_then(|p| p.spaces.iter().find(|s| s.id == self.space))
            .map(|s| s.name.clone())
            .unwrap_or_default()
    }
    fn selection(&self) -> impl Iterator<Item = &Group> {
        self.selected.iter().filter_map(|i| self.groups.get(*i))
    }
    pub fn needs_space(&self) -> bool {
        self.selection().any(|g| !g.favorite_tiles)
    }
    pub fn count(&self) -> usize {
        self.selection()
            .filter(|g| !g.favorite_tiles)
            .map(|g| g.count)
            .sum()
    }
    pub fn favorite_count(&self) -> usize {
        self.selection()
            .filter(|g| g.favorite_tiles)
            .map(|g| g.count)
            .sum()
    }
    pub fn can_import(&self) -> bool {
        !self.profile.is_empty()
            && (!self.selected.is_empty() || self.passwords || self.history || self.sessions)
    }
    pub fn arc_has_sessions(&self) -> bool {
        self.arc
            .iter()
            .any(|p| self.sources.get(p.source).is_some_and(|s| s.sessions))
    }
    pub fn needs_keychain_for_sessions(&self) -> bool {
        if !self.sessions {
            return false;
        }
        if self.arc_batch {
            return self.arc_has_sessions();
        }
        self.current()
            .is_some_and(|s| s.sessions && !matches!(s.browser.as_str(), "Firefox" | "Zen"))
    }
    pub fn keychain_browser(&self) -> Option<&str> {
        if !self.needs_keychain_for_sessions() {
            return None;
        }
        if self.arc_batch {
            Some("Arc")
        } else {
            self.current().map(|s| s.browser.as_str())
        }
    }
    pub fn needs_keychain_handoff(&self) -> bool {
        self.keychain_browser()
            .is_some_and(|browser| !self.unlocked_browsers.contains(browser))
    }
    pub fn has_non_session_selection(&self) -> bool {
        if self.arc_batch {
            self.pending_arc().next().is_some()
        } else {
            !self.selected.is_empty() || self.passwords || self.history
        }
    }
    fn commit_review(&mut self) -> Option<Request> {
        if !self.can_import() {
            return None;
        }
        self.page = Page::Committing;
        Some(Request::Commit {
            source: self.source,
            profile: self.profile.clone(),
            space: self.space.clone(),
            groups: self.selected.iter().copied().collect(),
            history: self.history,
            passwords: self.passwords,
            sessions: self.sessions,
        })
    }
    pub fn pending_arc(&self) -> impl Iterator<Item = &ArcProfile> {
        self.arc
            .iter()
            .filter(|p| !p.selected.is_empty() && !self.imported.contains(&p.source))
    }
    fn next_arc_commit(&mut self) -> Option<Request> {
        let next = self
            .pending_arc()
            .next()
            .map(|p| (p.source, p.selected.iter().copied().collect()));
        let Some((source, groups)) = next else {
            self.page = Page::Done;
            return None;
        };
        let sessions = self.sessions
            && self
                .sources
                .get(source)
                .is_some_and(|s| s.sessions);
        self.source = source;
        self.page = Page::Committing;
        Some(Request::Commit {
            source: self.source,
            profile: "new".into(),
            space: "split".into(),
            groups,
            history: false,
            passwords: false,
            sessions,
        })
    }
    pub fn reply(&mut self, reply: Reply) -> Option<Request> {
        match (self.page, reply) {
            (Page::Discovering, Reply::Sources { sources }) => {
                self.sources = sources;
                self.page = Page::Browsers;
            }
            (
                Page::Reading,
                Reply::Preview {
                    groups,
                    profiles,
                    warning,
                    active,
                    can_create,
                },
            ) => {
                if self.arc_batch {
                    if !can_create {
                        self.arc_batch = false;
                        self.arc.clear();
                        self.warning =
                            "New profiles are disabled. Choose a profile to import into Tangent."
                                .into();
                        self.page = Page::Profiles;
                        return None;
                    }
                    self.arc.push(ArcProfile {
                        source: self.source,
                        selected: (0..groups.len()).collect(),
                        groups,
                        warning,
                    });
                    if let Some((next, _)) = self
                        .sources
                        .iter()
                        .enumerate()
                        .skip(self.source + 1)
                        .find(|(i, s)| s.browser == "Arc" && !self.imported.contains(i))
                    {
                        self.source = next;
                        return Some(Request::Preview { source: next });
                    }
                    self.sessions = self.arc_has_sessions();
                    self.page = Page::Arc;
                    return None;
                }
                self.groups = groups;
                // Customize previews the source again. Reuse the batch selection
                // only for the same snapshot, never apply stale group indices.
                self.warning = warning;
                self.selected = match self.arc.iter().find(|p| p.source == self.source) {
                    Some(p) if p.groups == self.groups => p.selected.clone(),
                    Some(_) => {
                        self.warning =
                            format!("Arc changed. Choose what to bring again. {}", self.warning);
                        BTreeSet::new()
                    }
                    None => (0..self.groups.len()).collect(),
                };
                self.profiles = profiles;
                self.can_create = can_create;
                self.history = false;
                self.passwords = false;
                self.sessions = self.current().is_some_and(|s| s.sessions);
                let target = self
                    .profiles
                    .iter()
                    .find(|p| p.spaces.iter().any(|s| s.id == active))
                    .or(self.profiles.first());
                self.profile = target.map(|p| p.id.clone()).unwrap_or_else(|| {
                    if can_create {
                        "new".into()
                    } else {
                        String::new()
                    }
                });
                self.space = if self.current().is_some_and(|s| s.browser == "Arc")
                    && self.groups.iter().any(|g| !g.icon.is_empty())
                {
                    "split".into()
                } else if target.is_some_and(|p| p.spaces.iter().any(|s| s.id == active)) {
                    active
                } else {
                    "new".into()
                };
                self.page = Page::Review;
            }
            (
                Page::Committing,
                Reply::KeychainPrompt {
                    browser,
                    active,
                    unlocked,
                },
            ) => {
                if unlocked {
                    self.unlocked_browsers.insert(browser.clone());
                }
                self.keychain_prompt = active.then_some(browser);
            }
            (Page::Committing, Reply::Finished(receipt)) => {
                self.keychain_prompt = None;
                self.imported.insert(self.source);
                if self.arc_batch {
                    let r = &mut self.receipt;
                    r.links += receipt.links;
                    r.favorites += receipt.favorites;
                    r.spaces += receipt.spaces;
                    r.overflow += receipt.overflow;
                    r.dropped += receipt.dropped;
                    r.sessions += receipt.sessions;
                    self.profiles_created += usize::from(receipt.profile);
                    if !receipt.warning.is_empty() {
                        r.warning.push_str(&format!(
                            "{} · {} ",
                            self.sources[self.source].name, receipt.warning
                        ));
                    }
                    return self.next_arc_commit();
                }
                self.receipt = receipt;
                self.page = Page::Done;
            }
            (Page::Discovering | Page::Reading | Page::Committing, Reply::Error { message }) => {
                self.keychain_prompt = None;
                if self.page == Page::Committing && self.arc_batch {
                    if self.profiles_created > 0 {
                        self.receipt.warning.push_str(&format!(
                            "Stopped at {}. {message} Earlier imports were kept.",
                            self.sources[self.source].name
                        ));
                        self.page = Page::Done;
                    } else {
                        self.warning = message;
                        self.page = Page::Arc;
                    }
                    return None;
                }
                if self.page == Page::Reading {
                    self.arc.clear();
                    self.arc_batch = false;
                }
                self.warning = message;
                self.page = if self.page == Page::Committing {
                    Page::Review
                } else {
                    Page::Browsers
                };
            }
            _ => {}
        }
        None
    }
    pub fn back(&mut self) {
        self.page = match self.page {
            Page::Data | Page::Destination => Page::Review,
            Page::Keychain => {
                if self.arc_batch {
                    Page::Arc
                } else {
                    Page::Review
                }
            }
            Page::Review | Page::Profiles | Page::Arc | Page::Done => {
                self.arc_batch = false;
                self.arc.clear();
                self.warning.clear();
                Page::Browsers
            }
            other => other,
        };
    }
    pub fn choose(&mut self, choice: Choice) -> Option<Request> {
        use Choice::*;
        match (self.page, choice) {
            (Page::Browsers, Browser(i)) => {
                let first = self.sources.get(i)?;
                let pending: Vec<_> = self
                    .sources
                    .iter()
                    .enumerate()
                    .filter(|(j, s)| s.browser == first.browser && !self.imported.contains(j))
                    .map(|(j, _)| j)
                    .collect();
                let &start = pending.first()?;
                self.warning.clear();
                self.passwords = false;
                self.sessions = false;
                if pending.len() == 1 && first.browser != "Arc" {
                    return self.choose(Source(start));
                }
                self.source = start;
                if first.browser == "Arc" {
                    self.arc.clear();
                    self.arc_batch = true;
                    self.page = Page::Reading;
                    return Some(Request::Preview { source: start });
                }
                self.page = Page::Profiles;
            }
            (Page::Arc, ToggleProfile(i)) => {
                let p = self.arc.get_mut(i)?;
                if p.selected.is_empty() {
                    p.selected.extend(0..p.groups.len());
                } else {
                    p.selected.clear();
                }
            }
            (Page::Arc, ToggleCollection(i, j)) => {
                let p = self.arc.get_mut(i)?;
                if j < p.groups.len() && !p.selected.remove(&j) {
                    p.selected.insert(j);
                }
            }
            (Page::Arc, Sessions) if self.arc_has_sessions() => self.sessions = !self.sessions,
            (Page::Arc, Manual) => {
                self.arc_batch = false;
                self.warning.clear();
                self.page = Page::Profiles;
                if self.arc.len() == 1 {
                    return self.choose(Source(self.arc[0].source));
                }
            }
            (Page::Arc, Commit) if self.pending_arc().next().is_some() => {
                self.warning.clear();
                if self.needs_keychain_handoff() {
                    self.page = Page::Keychain;
                    return None;
                }
                self.receipt = Receipt::default();
                self.profiles_created = 0;
                return self.next_arc_commit();
            }
            (Page::Profiles | Page::Browsers, Source(i))
                if i < self.sources.len() && !self.imported.contains(&i) =>
            {
                self.source = i;
                self.page = Page::Reading;
                self.warning.clear();
                return Some(Request::Preview { source: i });
            }
            (Page::Review, Destination) => self.page = Page::Destination,
            (Page::Review, Data) => self.page = Page::Data,
            (Page::Data, Group(i)) if i < self.groups.len() => {
                if !self.selected.remove(&i) {
                    self.selected.insert(i);
                }
            }
            (Page::Data, History) if self.current()?.history => self.history = !self.history,
            (Page::Data, Passwords) => self.passwords = !self.passwords,
            (Page::Data, Sessions) if self.current()?.sessions => self.sessions = !self.sessions,
            (Page::Destination, Profile(i)) => {
                let target = self.profiles.get(i)?;
                self.profile = target.id.clone();
                if self.space != "split" {
                    self.space = target
                        .spaces
                        .first()
                        .map(|s| s.id.clone())
                        .unwrap_or("new".into());
                }
            }
            (Page::Destination, NewProfile) if self.can_create => {
                self.profile = "new".into();
                if self.space != "split" {
                    self.space = "new".into();
                }
            }
            (Page::Destination, Space(i)) => self.space = self.target()?.spaces.get(i)?.id.clone(),
            (Page::Destination, NewSpace) => self.space = "new".into(),
            (Page::Destination, Split) if self.groups.iter().any(|g| !g.icon.is_empty()) => {
                self.space = "split".into()
            }
            (Page::Data | Page::Destination, Review) => self.page = Page::Review,
            (Page::Review, Commit) if self.can_import() => {
                if self.needs_keychain_handoff() {
                    self.page = Page::Keychain;
                    return None;
                }
                return self.commit_review();
            }
            (Page::Keychain, ConfirmKeychain) => {
                self.keychain_prompt = (!self.passwords)
                    .then(|| self.keychain_browser().map(str::to_owned))
                    .flatten();
                if self.arc_batch {
                    self.receipt = Receipt::default();
                    self.profiles_created = 0;
                    self.warning.clear();
                    return self.next_arc_commit();
                }
                return self.commit_review();
            }
            (Page::Keychain, SkipSessionsAndCommit) => {
                self.sessions = false;
                self.keychain_prompt = None;
                if self.arc_batch {
                    if self.pending_arc().next().is_some() {
                        self.receipt = Receipt::default();
                        self.profiles_created = 0;
                        self.warning.clear();
                        return self.next_arc_commit();
                    }
                    self.page = Page::Arc;
                    return None;
                }
                if self.can_import() {
                    return self.commit_review();
                }
                self.page = Page::Review;
            }
            (Page::Done, Another) => self.back(),
            (Page::Browsers, Retry) if self.imported.is_empty() => {
                self.warning.clear();
                self.page = Page::Discovering;
                return Some(Request::Discover);
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    pub fn sources() -> Reply {
        serde_json::from_str(
            r#"{"kind":"sources","sources":[
          {"browser":"Arc","name":"Personal","history":true},
          {"browser":"Dia","name":"Default","history":true},
          {"browser":"Chrome","name":"Work","history":true},
          {"browser":"Chrome","name":"Personal","history":false},
          {"browser":"Firefox","name":"default-release","history":true}
        ]}"#,
        )
        .unwrap()
    }
    pub fn preview() -> Reply {
        serde_json::from_str(r##"{"kind":"preview","groups":[
            {"name":"Studio","count":28,"icon":"phosphor:planet","colors":["#8975be","#3e519e"]},{"name":"Reading list","count":14,"icon":"phosphor:book","colors":["#46866f"]},{"name":"Favorites","count":6,"favorite_tiles":true}],
            "profiles":[{"id":"Default","name":"Personal","spaces":[{"id":"home","name":"Home"}]},
                {"id":"p1","name":"Work","spaces":[{"id":"studio","name":"Design"}]}],
            "active":"home","can_create":true,"warning":""}"##).unwrap()
    }
    pub fn finished() -> Reply {
        serde_json::from_str(
            r#"{"kind":"finished","links":42,"favorites":6,"spaces":2,"profile":false,"overflow":0,
          "dropped":0,"history":0,"passwords":0,"warning":""}"#,
        )
        .unwrap()
    }

    pub fn arc_sources() -> Reply {
        let Reply::Sources { mut sources } = sources() else {
            unreachable!()
        };
        let mut work = sources[0].clone();
        work.name = "Work".into();
        sources.insert(1, work);
        Reply::Sources { sources }
    }
    pub fn work_preview() -> Reply {
        let mut data = preview();
        if let Reply::Preview { groups, .. } = &mut data {
            groups.truncate(1);
            groups[0].name = "Projects".into();
            groups[0].icon = "phosphor:briefcase".into();
            groups[0].colors = vec!["#cc724a".into()];
        }
        data
    }
    #[test]
    fn arc_previews_every_profile_before_one_confirmation() {
        let mut t = Transfer::default();
        t.reply(arc_sources());
        assert!(matches!(
            t.choose(Choice::Browser(0)),
            Some(Request::Preview { source: 0 })
        ));
        assert!(matches!(
            t.reply(preview()),
            Some(Request::Preview { source: 1 })
        ));
        assert!(t.choose(Choice::Commit).is_none());
        assert!(t.reply(work_preview()).is_none());
        assert_eq!(t.page, Page::Arc);
        assert_eq!(t.arc[0].groups[0].colors.len(), 2);
        let mut manual = t.clone();
        manual.choose(Choice::Manual);
        assert_eq!(manual.page, Page::Profiles);
        assert!(!manual.arc_batch);
        let first = t.choose(Choice::Commit).unwrap();
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::json!({
                "action":"commit","source":0,"profile":"new","space":"split","groups":[0,1,2],"history":false,"passwords":false,"sessions":false
            })
        );
        assert!(matches!(
            t.reply(finished()),
            Some(Request::Commit { source: 1, .. })
        ));
        assert!(t.reply(finished()).is_none());
        assert_eq!(t.imported.len(), 2);
        assert_eq!(t.receipt.favorites, 12);
        assert_eq!(t.page, Page::Done);
        t.choose(Choice::Another);
        assert_eq!(t.page, Page::Browsers);
        assert!(!t.arc_batch);
    }
    #[test]
    fn arc_selection_filters_profiles_and_keeps_original_group_indices() {
        let mut t = Transfer::default();
        t.reply(arc_sources());
        t.choose(Choice::Browser(0));
        t.reply(preview());
        t.reply(work_preview());
        for choice in [
            Choice::ToggleProfile(0),
            Choice::ToggleProfile(1),
            Choice::ToggleCollection(0, 9),
            Choice::ToggleProfile(91),
        ] {
            assert!(t.choose(choice).is_none());
        }
        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Arc);
        t.choose(Choice::ToggleProfile(0));
        t.choose(Choice::ToggleCollection(0, 0));
        assert!(
            matches!(t.choose(Choice::Commit), Some(Request::Commit {source: 0, groups, ..}) if groups == [1,2])
        );
        assert!(t.reply(finished()).is_none());
        assert_eq!(t.imported, BTreeSet::from([0]));
        t.choose(Choice::Another);
        assert!(matches!(
            t.choose(Choice::Browser(0)),
            Some(Request::Preview { source: 1 })
        ));
        t.reply(work_preview());
        assert_eq!(t.page, Page::Arc);
        assert!(
            matches!(t.choose(Choice::Commit), Some(Request::Commit {source: 1, groups, ..}) if groups == [0])
        );
    }

    #[test]
    fn arc_single_profile_and_customize_honor_favorites_only() {
        let mut t = Transfer::default();
        t.reply(sources());
        t.choose(Choice::Browser(0));
        t.reply(preview());
        assert_eq!(t.page, Page::Arc);
        t.choose(Choice::ToggleProfile(0));
        t.choose(Choice::ToggleCollection(0, 2));
        assert!(
            matches!(t.clone().choose(Choice::Commit), Some(Request::Commit {groups, ..}) if groups == [2])
        );
        assert!(matches!(
            t.choose(Choice::Manual),
            Some(Request::Preview { source: 0 })
        ));
        let mut changed = t.clone();
        changed.reply(work_preview());
        assert!(!changed.can_import());
        t.reply(preview());
        assert_eq!(t.selected, BTreeSet::from([2]));
    }

    #[test]
    fn favorites_target_the_profile_even_when_a_space_has_the_same_name() {
        let mut t = Transfer::default();
        t.reply(sources());
        t.choose(Choice::Browser(0));
        t.reply(preview());
        t.choose(Choice::Manual);
        t.reply(preview());
        t.groups[0].name = "Favorites".into();
        t.choose(Choice::Data);
        t.choose(Choice::Group(1));
        assert!(t.needs_space());
        assert_eq!(t.count(), 28);
        t.choose(Choice::Group(0));
        t.choose(Choice::Review);
        assert!(!t.needs_space());
        assert_eq!(t.count(), 0);
        assert_eq!(t.favorite_count(), 6);
        assert!(
            matches!(t.choose(Choice::Commit), Some(Request::Commit { groups, profile, .. }) if groups == [2] && profile == "Default")
        );
    }
    #[test]
    fn review_is_the_only_write_and_only_sends_selected_fields() {
        let mut t = Transfer::default();
        t.reply(sources());
        assert!(matches!(
            t.choose(Choice::Browser(0)),
            Some(Request::Preview { source: 0 })
        ));
        t.reply(preview());
        t.choose(Choice::Manual);
        t.reply(preview());
        assert_eq!(t.count(), 42);
        assert_eq!(t.favorite_count(), 6);
        assert_eq!(t.space, "split");
        assert!(!t.history && !t.passwords);
        for pick in [
            Choice::Data,
            Choice::Group(2),
            Choice::History,
            Choice::Review,
            Choice::Destination,
            Choice::Profile(1),
            Choice::Space(0),
            Choice::Review,
        ] {
            assert!(t.choose(pick).is_none());
        }
        assert_eq!(t.count(), 42);
        let request = t.choose(Choice::Commit).unwrap();
        assert_eq!(
            serde_json::to_value(request).unwrap(),
            serde_json::json!({
                "action":"commit","source":0,"profile":"p1","space":"studio",
                "groups":[0,1],"history":true,"passwords":false,"sessions":false
            })
        );
        assert!(t.choose(Choice::Commit).is_none());
        t.back();
        assert_eq!(t.page, Page::Committing);
        t.reply(finished());
        t.choose(Choice::Another);
        assert!(t.choose(Choice::Browser(0)).is_none());
        assert_eq!(t.page, Page::Browsers);
    }

    #[test]
    fn profile_selection_empty_drafts_and_cancel() {
        let mut t = Transfer::default();
        t.reply(sources());
        t.choose(Choice::Browser(2));
        assert_eq!(t.page, Page::Profiles);
        t.choose(Choice::Source(3));
        t.reply(preview());
        assert_eq!(t.space, "home");
        t.choose(Choice::Data);
        for i in 0..3 {
            t.choose(Choice::Group(i));
        }
        t.choose(Choice::History);
        assert!(!t.history && !t.can_import());
        t.choose(Choice::Passwords);
        t.back();
        t.choose(Choice::Destination);
        t.choose(Choice::NewProfile);
        t.back();
        assert_eq!(t.profile, "new");
        assert_eq!(t.space, "new");
        assert!(t.choose(Choice::Commit).is_some());
        t.reply(Reply::Error {
            message: "Canceled".into(),
        });
        t.reply(finished());
        assert_eq!(t.page, Page::Review);
        assert!(t.imported.is_empty());
        assert!(t.passwords);
    }

    #[test]
    fn sessions_default_on_toggle_and_accumulate_in_receipts() {
        let mut t = Transfer::default();
        t.reply(
            serde_json::from_str(
                r#"{"kind":"sources","sources":[
                  {"browser":"Arc","name":"Personal","history":true,"sessions":true},
                  {"browser":"Arc","name":"Work","history":true,"sessions":true},
                  {"browser":"Firefox","name":"default-release","history":true,"sessions":true}
                ]}"#,
            )
            .unwrap(),
        );
        t.choose(Choice::Browser(0));
        t.reply(preview());
        t.reply(work_preview());
        assert_eq!(t.page, Page::Arc);
        assert!(t.sessions);
        assert!(t.needs_keychain_for_sessions());
        // Toggle off and back on.
        t.choose(Choice::Sessions);
        assert!(!t.sessions);
        t.choose(Choice::Sessions);
        assert!(t.sessions);

        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Keychain);
        t.back();
        assert_eq!(t.page, Page::Arc);
        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Keychain);

        let first = t.choose(Choice::ConfirmKeychain).unwrap();
        assert_eq!(t.page, Page::Committing);
        assert_eq!(t.keychain_prompt.as_deref(), Some("Arc"));
        assert!(matches!(first, Request::Commit { source: 0, sessions: true, .. }));
        t.reply(Reply::KeychainPrompt {
            browser: "Arc".into(),
            active: false,
            unlocked: true,
        });
        assert!(t.keychain_prompt.is_none());
        assert!(t.unlocked_browsers.contains("Arc"));
        let second = t
            .reply(Reply::Finished(Receipt {
                links: 10,
                sessions: 14,
                profile: true,
                ..Receipt::default()
            }))
            .unwrap();
        assert!(matches!(second, Request::Commit { source: 1, sessions: true, .. }));
        assert!(t
            .reply(Reply::Finished(Receipt {
                links: 5,
                sessions: 8,
                profile: true,
                ..Receipt::default()
            }))
            .is_none());
        assert_eq!(t.page, Page::Done);
        assert_eq!(t.receipt.sessions, 22);

        // Firefox: sessions default on without Keychain handoff, and sessions-only
        // import is allowed even when all collections are deselected.
        t.choose(Choice::Another);
        t.choose(Choice::Browser(2));
        t.reply(preview());
        assert_eq!(t.page, Page::Review);
        assert!(t.sessions);
        assert!(!t.needs_keychain_for_sessions());
        assert!(!t.needs_keychain_handoff());
        t.choose(Choice::Data);
        for i in 0..3 {
            t.choose(Choice::Group(i));
        }
        assert!(t.can_import());
        t.choose(Choice::Sessions);
        assert!(!t.sessions && !t.can_import());
        t.choose(Choice::Sessions);
        assert!(t.sessions && t.can_import());
        t.choose(Choice::Review);
        assert!(matches!(
            t.choose(Choice::Commit),
            Some(Request::Commit { source: 2, groups, sessions: true, .. }) if groups.is_empty()
        ));

        // SkipSessionsAndCommit on Page::Keychain commits everything else without sessions.
        let mut skip = Transfer::default();
        skip.reply(
            serde_json::from_str(
                r#"{"kind":"sources","sources":[
                  {"browser":"Chrome","name":"Default","history":true,"sessions":true}
                ]}"#,
            )
            .unwrap(),
        );
        skip.choose(Choice::Browser(0));
        skip.reply(preview());
        assert!(skip.choose(Choice::Commit).is_none());
        assert_eq!(skip.page, Page::Keychain);
        assert!(skip.has_non_session_selection());
        let req = skip.choose(Choice::SkipSessionsAndCommit).unwrap();
        assert!(matches!(req, Request::Commit { sessions: false, .. }));
        assert_eq!(skip.page, Page::Committing);
        assert!(skip.keychain_prompt.is_none());
    }
}
