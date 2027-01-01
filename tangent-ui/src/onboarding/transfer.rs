//! UI-local choices. The host owns the source files, plans and commit receipts.
//! An index only identifies an item in this window's current snapshot.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    OpenAccount,
    CheckStorage,
    OpenStorage,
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
        password_file: bool,
        sessions: bool,
        /// The person just pressed the button. An earlier "Deny" and an
        /// earlier Primary Password answer count only until then.
        fresh: bool,
        /// Another profile of the same import follows.
        more: bool,
    },
    /// Only what the last commit of this source left out, to the same place.
    Retry {
        source: usize,
        fresh: bool,
        more: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Source {
    #[serde(default, deserialize_with = "crate::ui_types::read_icon")]
    pub icon: Option<secant::prelude::Bitmap>,
    pub browser: String,
    pub name: String,
    pub history: bool,
    #[serde(default)]
    pub sessions: bool,
    /// A password store exists. Nothing has looked inside.
    #[serde(default)]
    pub logins: bool,
}
impl Source {
    /// Whether the browser keeps its secrets behind a macOS Keychain item.
    pub fn uses_keychain(&self) -> bool {
        !matches!(self.browser.as_str(), "Firefox" | "Zen")
    }
    /// Helium turns its password manager off, so it has no passwords to bring.
    pub fn saves_passwords(&self) -> bool {
        self.browser != "Helium"
    }
    /// What a person calls this profile. A lone unnamed one is the browser.
    pub fn label(&self) -> &str {
        if self.name == "Default" {
            &self.browser
        } else {
            &self.name
        }
    }
}

/// Whether the browser has spaces itself. Open tabs of the others come over
/// as one space.
pub fn has_own_spaces(browser: &str) -> bool {
    matches!(browser, "Arc" | "Dia" | "Vivaldi" | "Zen")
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
    /// Encrypted by its browser. What it holds, not how much, is known
    /// before the approval.
    #[serde(default)]
    pub locked: Option<Item>,
    /// A space of its own in its browser, or the browser's open tabs. It
    /// becomes a space here. The rest become folders.
    #[serde(default)]
    pub space: bool,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Tabs,
    Bookmarks,
    Passwords,
    PasswordFile,
    SignIns,
    History,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The person pressed Deny, or closed the macOS prompt.
    Denied,
    NoKey,
    KeyError,
    WrongKey,
    Unreadable,
    PrimaryPassword,
    Canceled,
    /// Some entries are damaged or can't be saved. The rest arrived.
    Skipped,
    /// The cookie store would delete other sign-ins to take these.
    NoRoom,
    Destination,
}
/// Something the person chose that didn't arrive.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Left {
    pub item: Item,
    pub reason: Reason,
    #[serde(default)]
    pub count: usize,
    /// The host kept what it needs to do only this part again.
    #[serde(default)]
    pub retry: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Receipt {
    pub links: usize,
    pub favorites: usize,
    pub spaces: usize,
    pub profile: bool,
    pub overflow: usize,
    pub dropped: usize,
    pub history: usize,
    pub passwords: usize,
    /// Already in Tangent, and left as they were.
    pub passwords_kept: usize,
    pub sessions: usize,
    /// Sites whose cookies in Tangent the import would have replaced. They
    /// were left out whole, and trying again would not change that.
    pub sessions_kept: usize,
    pub warning: String,
    pub left: Vec<Left>,
}
impl Receipt {
    /// Whether anything of this source is now in Tangent, or was already.
    pub fn arrived(&self) -> bool {
        self.links
            + self.favorites
            + self.spaces
            + self.dropped
            + self.history
            + self.passwords
            + self.passwords_kept
            + self.sessions
            + self.sessions_kept
            > 0
            || self.profile
    }
}
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    StorageItem {
        name: String,
    },
    StorageReady,
    Account {
        available: bool,
    },
    CheckingMail {
        active: bool,
    },
    Activity {
        active: bool,
    },
    /// The close button of an import opened from Settings.
    Close,
    /// Whether another window is importing. When it stops, what it changed:
    /// the profiles there are, and where each source of ours last went.
    Elsewhere {
        active: bool,
        #[serde(default)]
        profiles: Option<Vec<Profile>>,
        #[serde(default)]
        earlier: Vec<String>,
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
        /// The Tangent profile an earlier import of this source went to.
        #[serde(default)]
        earlier: String,
    },
    KeychainPrompt {
        browser: String,
        active: bool,
        #[serde(default)]
        unlocked: bool,
    },
    /// Where the macOS prompt is, in this view: left, top, width, height.
    /// Nothing while no prompt is found.
    PromptFrame {
        #[serde(default)]
        frame: Option<[f32; 4]>,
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
    Summary,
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
    PasswordFile,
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
    SkipProtected,
    Another,
    Retry,
    TryAgain,
}

/// One source profile on the summary page.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub source: usize,
    pub included: bool,
    pub selected: BTreeSet<usize>,
    pub groups: Vec<Group>,
    pub warning: String,
    pub earlier: String,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Transfer {
    // Every profile of the chosen browser is previewed before one
    // confirmation. Customize edits a single one instead.
    pub drafts: Vec<Draft>,
    pub batch: bool,
    /// Sources the running commit still has to send, in order.
    queue: Vec<usize>,
    /// The running commit repeats only what was left out.
    retrying: bool,
    skip_protected: bool,
    pub profiles_created: usize,
    pub page: Page,
    pub sources: Vec<Source>,
    pub source: usize,
    pub imported: BTreeSet<usize>,
    /// What each source left out, until a retry brings it over.
    pub left: BTreeMap<usize, Vec<Left>>,
    pub groups: Vec<Group>,
    pub selected: BTreeSet<usize>,
    pub history: bool,
    pub passwords: bool,
    pub password_file: bool,
    pub sessions: bool,
    pub keychain_prompt: Option<String>,
    pub unlocked_browsers: BTreeSet<String>,
    pub profiles: Vec<Profile>,
    pub active: String,
    /// The Tangent profile an earlier import of this source went to, on the
    /// pages of a single source.
    pub earlier: String,
    /// Another window is importing. Only one does at a time.
    pub elsewhere: bool,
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
    /// The browser of the profiles on the page.
    pub fn browser(&self) -> &str {
        self.current().map_or("", |s| s.browser.as_str())
    }
    pub fn target(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == self.profile)
    }
    fn active_profile(&self) -> Option<&Profile> {
        self.profiles
            .iter()
            .find(|p| p.spaces.iter().any(|s| s.id == self.active))
            .or(self.profiles.first())
    }
    pub fn profile_label(&self) -> String {
        self.target()
            .map(|p| p.name.clone())
            .unwrap_or_else(|| self.new_profile_name(self.source))
    }
    /// What the host calls a profile it makes for this source.
    fn new_profile_name(&self, source: usize) -> String {
        self.sources.get(source).map_or(String::new(), |s| {
            if s.browser == "Arc" {
                s.name.clone()
            } else if s.name == "Default" {
                s.browser.clone()
            } else {
                format!("{} · {}", s.browser, s.name)
            }
        })
    }
    fn named(&self, id: &str) -> Option<&str> {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.as_str())
    }
    /// The one thing to know before pressing Import, if there is one: why it
    /// can't start, or what an import into a Tangent in use does that a person
    /// wouldn't expect. `in_use` is an import opened from Settings.
    pub fn notice(&self, in_use: bool) -> Option<String> {
        let browser = self.browser();
        if self.elsewhere {
            return Some(
                "Another Tangent window is importing. You can import here when it’s done.".into(),
            );
        }
        let picked: Vec<(usize, String, &str)> = match self.page {
            Page::Summary => self
                .pending()
                .map(|d| (d.source, self.destination(&d.earlier), d.earlier.as_str()))
                .collect(),
            Page::Review => vec![(self.source, self.profile.clone(), self.earlier.as_str())],
            _ => return None,
        };
        for (_, to, earlier) in &picked {
            if let Some(before) = self.named(earlier)
                && to != earlier
            {
                return Some(match self.named(to) {
                    Some(here) => format!(
                        "Last time this went to the profile “{before}”. Everything is added again to “{here}”."
                    ),
                    None => format!(
                        "Last time this went to the profile “{before}”. Everything is added again to a new one."
                    ),
                });
            }
        }
        if in_use {
            for (source, to, _) in &picked {
                let name = self.new_profile_name(*source);
                if to == "new" && self.profiles.iter().any(|p| p.name == name) {
                    return Some(format!(
                        "Tangent already has a profile named “{name}”. Importing adds a second one."
                    ));
                }
            }
        }
        let to = picked
            .iter()
            .find(|(_, to, earlier)| to == earlier)
            .and_then(|(_, to, _)| self.named(to))?;
        Some(if picked.len() == 1 {
            format!(
                "You’ve imported {browser} into “{to}” before. Only new links are added, but ones you deleted since come back."
            )
        } else {
            format!(
                "You’ve imported {browser} before. Only new links are added, but ones you deleted since come back."
            )
        })
    }
    pub fn space_label(&self) -> String {
        if self.space == "split" {
            let names: Vec<_> = self
                .selected
                .iter()
                .filter_map(|i| self.groups.get(*i))
                .filter(|g| g.space)
                .map(|g| g.name.as_str())
                .collect();
            return match names.as_slice() {
                [] => "New space".into(),
                [one] => format!("New space · {one}"),
                [a, b] => format!("{a} & {b}"),
                _ => format!("{} {} spaces", names.len(), self.browser()),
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
    pub fn locked_selection(&self) -> bool {
        self.selection().any(|g| g.locked.is_some())
    }
    pub fn can_import(&self) -> bool {
        !self.profile.is_empty()
            && (!self.selected.is_empty()
                || self.takes_logins(self.source)
                || self.takes_sessions(self.source)
                || self.password_file
                || self.history)
    }
    fn takes_logins(&self, source: usize) -> bool {
        self.passwords && self.sources.get(source).is_some_and(|s| s.logins)
    }
    fn takes_sessions(&self, source: usize) -> bool {
        self.sessions && self.sources.get(source).is_some_and(|s| s.sessions)
    }
    /// Whether a page offers passwords and sign-ins at all.
    pub fn has_logins(&self) -> bool {
        self.drafts.iter().any(|d| self.sources[d.source].logins)
    }
    pub fn has_sessions(&self) -> bool {
        self.drafts.iter().any(|d| self.sources[d.source].sessions)
    }
    /// Profiles on the summary page that something will be imported from.
    pub fn pending(&self) -> impl Iterator<Item = &Draft> {
        self.drafts.iter().filter(|d| {
            d.included
                && !self.imported.contains(&d.source)
                && (!d.selected.is_empty()
                    || self.takes_logins(d.source)
                    || self.takes_sessions(d.source))
        })
    }
    /// Whether the choice includes data its browser encrypts. All of it
    /// opens with the one key a single approval gives us.
    pub fn needs_keychain(&self) -> bool {
        if !self.current().is_some_and(Source::uses_keychain) {
            return false;
        }
        if self.retrying {
            return self
                .retryable()
                .iter()
                .flat_map(|s| &self.left[s])
                .any(|l| {
                    l.retry && matches!(l.reason, Reason::Denied | Reason::NoKey | Reason::KeyError)
                });
        }
        if self.batch {
            return self.pending().any(|d| {
                self.takes_logins(d.source)
                    || self.takes_sessions(d.source)
                    || d.selected.iter().any(|&i| d.groups[i].locked.is_some())
            });
        }
        self.takes_logins(self.source)
            || self.takes_sessions(self.source)
            || self.locked_selection()
    }
    pub fn needs_keychain_handoff(&self) -> bool {
        self.needs_keychain() && !self.unlocked_browsers.contains(self.browser())
    }
    /// What the approval opens, for the sentence on the approval page.
    pub fn protected_items(&self) -> Vec<Item> {
        let (mut logins, mut sessions, mut tabs, mut bookmarks) = (false, false, false, false);
        let mut add = |source: usize, groups: &[Group], selected: &BTreeSet<usize>| {
            logins |= self.takes_logins(source);
            sessions |= self.takes_sessions(source);
            for group in selected.iter().filter_map(|&i| groups.get(i)) {
                tabs |= group.locked == Some(Item::Tabs);
                bookmarks |= group.locked == Some(Item::Bookmarks);
            }
        };
        if self.batch {
            self.pending()
                .for_each(|d| add(d.source, &d.groups, &d.selected));
        } else {
            add(self.source, &self.groups, &self.selected);
        }
        [
            (logins, Item::Passwords),
            (sessions, Item::SignIns),
            (tabs, Item::Tabs),
            (bookmarks, Item::Bookmarks),
        ]
        .into_iter()
        .filter_map(|(yes, item)| yes.then_some(item))
        .collect()
    }
    /// Whether anything is left when the person doesn't approve.
    pub fn has_open_selection(&self) -> bool {
        if self.batch {
            self.pending()
                .any(|d| d.selected.iter().any(|&i| d.groups[i].locked.is_none()))
        } else {
            self.selection().any(|g| g.locked.is_none()) || self.password_file || self.history
        }
    }
    /// Sources of the page's browser whose missing parts can be repeated.
    fn retryable(&self) -> Vec<usize> {
        self.left
            .iter()
            .filter(|(source, left)| {
                left.iter().any(|l| l.retry)
                    && self
                        .sources
                        .get(**source)
                        .is_some_and(|s| s.browser == self.browser())
            })
            .map(|(source, _)| *source)
            .collect()
    }
    pub fn can_retry(&self) -> bool {
        !self.retryable().is_empty()
    }
    pub fn browser_has_leftovers(&self, browser: &str) -> bool {
        self.left.iter().any(|(source, left)| {
            left.iter().any(|l| l.retry)
                && self
                    .sources
                    .get(*source)
                    .is_some_and(|s| s.browser == browser)
        })
    }
    /// Arc's profiles, and several of any browser, stay apart in Tangent. A
    /// single one of another browser joins the profile the person is in.
    fn separate(&self) -> bool {
        let browser = self.browser();
        browser == "Arc" || self.sources.iter().filter(|s| s.browser == browser).count() > 1
    }
    fn destination(&self, earlier: &str) -> String {
        if self.profiles.iter().any(|p| p.id == earlier) {
            return earlier.to_owned();
        }
        match self.active_profile() {
            Some(profile) if !self.separate() => profile.id.clone(),
            _ => "new".into(),
        }
    }
    /// The Tangent profile's name when everything on the page goes to one
    /// that exists.
    pub fn joins(&self) -> Option<&str> {
        let [draft] = self.drafts.as_slice() else {
            return None;
        };
        let id = self.destination(&draft.earlier);
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.as_str())
    }
    fn open_groups(&self, groups: &[Group], selected: &BTreeSet<usize>) -> Vec<usize> {
        selected
            .iter()
            .copied()
            .filter(|&i| !(self.skip_protected && groups[i].locked.is_some()))
            .collect()
    }
    fn commit_review(&mut self) -> Option<Request> {
        if !self.can_import() {
            return None;
        }
        self.page = Page::Committing;
        self.receipt = Receipt::default();
        self.profiles_created = 0;
        self.left.remove(&self.source);
        Some(Request::Commit {
            source: self.source,
            profile: self.profile.clone(),
            space: self.space.clone(),
            groups: self.open_groups(&self.groups, &self.selected),
            history: self.history,
            passwords: self.takes_logins(self.source) && !self.skip_protected,
            password_file: self.password_file,
            sessions: self.takes_sessions(self.source) && !self.skip_protected,
            fresh: true,
            more: false,
        })
    }
    fn begin(&mut self) -> Option<Request> {
        self.warning.clear();
        if !self.batch {
            return self.commit_review();
        }
        self.receipt = Receipt::default();
        self.profiles_created = 0;
        self.queue = self
            .pending()
            .filter(|d| {
                !self.skip_protected || d.selected.iter().any(|&i| d.groups[i].locked.is_none())
            })
            .map(|d| d.source)
            .collect();
        for source in self.queue.clone() {
            self.left.remove(&source);
        }
        self.next_commit(true)
    }
    fn next_commit(&mut self, fresh: bool) -> Option<Request> {
        if self.queue.is_empty() {
            self.page = Page::Done;
            return None;
        }
        self.source = self.queue.remove(0);
        self.page = Page::Committing;
        if self.retrying {
            return Some(Request::Retry {
                source: self.source,
                fresh,
                more: !self.queue.is_empty(),
            });
        }
        let draft = self.drafts.iter().find(|d| d.source == self.source)?;
        Some(Request::Commit {
            source: self.source,
            profile: self.destination(&draft.earlier),
            space: "split".into(),
            groups: self.open_groups(&draft.groups, &draft.selected),
            history: false,
            passwords: self.takes_logins(self.source) && !self.skip_protected,
            password_file: false,
            sessions: self.takes_sessions(self.source) && !self.skip_protected,
            fresh,
            more: !self.queue.is_empty(),
        })
    }
    fn finished(&mut self, receipt: Receipt) -> Option<Request> {
        self.keychain_prompt = None;
        if receipt.arrived() || receipt.left.is_empty() {
            self.imported.insert(self.source);
        }
        self.profiles_created += usize::from(receipt.profile);
        let name = self
            .current()
            .map(|s| s.label().to_owned())
            .unwrap_or_default();
        let several = self.batch && self.drafts.len() > 1;
        let r = &mut self.receipt;
        r.links += receipt.links;
        r.favorites += receipt.favorites;
        r.spaces += receipt.spaces;
        r.overflow += receipt.overflow;
        r.dropped += receipt.dropped;
        r.history += receipt.history;
        r.passwords += receipt.passwords;
        r.passwords_kept += receipt.passwords_kept;
        r.sessions += receipt.sessions;
        r.sessions_kept += receipt.sessions_kept;
        if !receipt.warning.is_empty() {
            let warning = receipt.warning.trim_end();
            if several {
                r.warning.push_str(&format!("{name}: {warning} "));
            } else {
                r.warning.push_str(warning);
            }
        }
        if receipt.left.is_empty() {
            self.left.remove(&self.source);
        } else {
            self.left.insert(self.source, receipt.left);
        }
        self.next_commit(false)
    }
    fn failed(&mut self, message: String) {
        self.keychain_prompt = None;
        match self.page {
            Page::Committing => {
                self.queue.clear();
                if self.retrying || self.receipt.arrived() || self.profiles_created > 0 {
                    let name = self
                        .current()
                        .map(|s| s.label().to_owned())
                        .unwrap_or_default();
                    self.receipt.warning.push_str(&format!(
                        "Stopped at {name}. {message} Earlier imports were kept."
                    ));
                    self.page = Page::Done;
                    return;
                }
                self.warning = message;
                self.page = if self.batch {
                    Page::Summary
                } else {
                    Page::Review
                };
            }
            Page::Reading => {
                self.drafts.clear();
                self.batch = false;
                self.warning = message;
                self.page = Page::Browsers;
            }
            _ => {
                self.warning = message;
                self.page = Page::Browsers;
            }
        }
    }
    /// The other import began, or ended by any means.
    fn elsewhere(&mut self, active: bool, profiles: Option<Vec<Profile>>, earlier: &[String]) {
        self.elsewhere = active;
        if active {
            // Pressed in the same moment. Nothing has started here.
            if self.page == Page::Committing {
                self.keychain_prompt = None;
                self.queue.clear();
                self.page = match (self.retrying, self.batch) {
                    (true, _) => Page::Done,
                    (_, true) => Page::Summary,
                    _ => Page::Review,
                };
            }
            return;
        }
        if let Some(profiles) = profiles {
            self.profiles = profiles;
        }
        for draft in &mut self.drafts {
            if let Some(now) = earlier.get(draft.source) {
                draft.earlier = now.clone();
            }
        }
        // A place chosen by hand stays, unless it's gone.
        let now = earlier.get(self.source).cloned().unwrap_or_default();
        if !self.batch
            && (now != self.earlier || (self.profile != "new" && self.target().is_none()))
        {
            self.earlier = now;
            self.aim();
        }
    }
    /// Where a single source goes until the person chooses otherwise.
    fn aim(&mut self) {
        self.profile = self.destination(&self.earlier);
        if self.profile == "new" && !self.can_create {
            self.profile = self
                .active_profile()
                .map_or(String::new(), |p| p.id.clone());
        }
        self.space = if self.has_spaces() { "split" } else { "new" }.into();
    }
    pub fn reply(&mut self, reply: Reply) -> Option<Request> {
        match (self.page, reply) {
            (
                _,
                Reply::Elsewhere {
                    active,
                    profiles,
                    earlier,
                },
            ) => self.elsewhere(active, profiles, &earlier),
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
                    earlier,
                },
            ) => {
                self.profiles = profiles;
                self.active = active;
                self.can_create = can_create;
                if self.batch {
                    self.drafts.push(Draft {
                        source: self.source,
                        included: true,
                        selected: (0..groups.len()).collect(),
                        groups,
                        warning,
                        earlier,
                    });
                    let browser = self.browser().to_owned();
                    if let Some((next, _)) = self
                        .sources
                        .iter()
                        .enumerate()
                        .skip(self.source + 1)
                        .find(|(i, s)| s.browser == browser && !self.imported.contains(i))
                    {
                        self.source = next;
                        return Some(Request::Preview { source: next });
                    }
                    self.passwords = self.has_logins();
                    self.sessions = self.has_sessions();
                    if !can_create
                        && self
                            .drafts
                            .iter()
                            .any(|d| self.destination(&d.earlier) == "new")
                    {
                        self.batch = false;
                        self.drafts.clear();
                        self.warning =
                            "New profiles are disabled. Choose a profile to import into Tangent."
                                .into();
                        self.page = Page::Profiles;
                        return None;
                    }
                    self.page = Page::Summary;
                    return None;
                }
                self.groups = groups;
                // Customize previews the source again. Reuse the selection
                // only for the same snapshot, never apply stale group indices.
                self.warning = warning;
                let draft = self
                    .drafts
                    .iter()
                    .find(|d| d.source == self.source)
                    .cloned();
                self.selected = match &draft {
                    Some(d) if !d.included => BTreeSet::new(),
                    Some(d) if d.groups == self.groups => d.selected.clone(),
                    Some(_) => {
                        self.warning = format!(
                            "{} changed. Choose what to bring again. {}",
                            self.browser(),
                            self.warning
                        );
                        BTreeSet::new()
                    }
                    None => (0..self.groups.len()).collect(),
                };
                self.history = false;
                self.password_file = false;
                if draft.is_none() {
                    self.passwords = self.current().is_some_and(|s| s.logins);
                    self.sessions = self.current().is_some_and(|s| s.sessions);
                }
                self.earlier = earlier;
                self.aim();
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
            (Page::Committing, Reply::Finished(receipt)) => return self.finished(receipt),
            (Page::Discovering | Page::Reading | Page::Committing, Reply::Error { message }) => {
                self.failed(message);
            }
            _ => {}
        }
        None
    }
    pub fn back(&mut self) {
        self.page = match self.page {
            Page::Data | Page::Destination => Page::Review,
            Page::Keychain if self.batch => Page::Summary,
            Page::Keychain => Page::Review,
            // Customize started from the summary.
            Page::Review | Page::Profiles if !self.drafts.is_empty() => {
                self.batch = true;
                self.warning.clear();
                Page::Summary
            }
            Page::Review | Page::Profiles | Page::Summary | Page::Done => {
                self.batch = false;
                self.retrying = false;
                self.drafts.clear();
                self.warning.clear();
                Page::Browsers
            }
            other => other,
        };
    }
    pub fn choose(&mut self, choice: Choice) -> Option<Request> {
        use Choice::*;
        if self.elsewhere && matches!(choice, Commit | ConfirmKeychain | SkipProtected | TryAgain) {
            return None;
        }
        match (self.page, choice) {
            (Page::Browsers, Browser(i)) => {
                let browser = self.sources.get(i)?.browser.clone();
                let pending = self
                    .sources
                    .iter()
                    .enumerate()
                    .find(|(j, s)| s.browser == browser && !self.imported.contains(j))
                    .map(|(j, _)| j);
                self.warning.clear();
                let Some(start) = pending else {
                    // Everything was imported except what can be tried again.
                    if self.browser_has_leftovers(&browser) {
                        self.source = i;
                        self.receipt = Receipt::default();
                        self.profiles_created = 0;
                        self.page = Page::Done;
                    }
                    return None;
                };
                self.password_file = false;
                self.history = false;
                self.skip_protected = false;
                self.retrying = false;
                self.source = start;
                self.drafts.clear();
                self.batch = true;
                self.page = Page::Reading;
                return Some(Request::Preview { source: start });
            }
            (Page::Summary, ToggleProfile(i)) => {
                let source = &self.sources[self.drafts.get(i)?.source];
                let keeps = source.logins || source.sessions;
                let d = &mut self.drafts[i];
                if d.groups.is_empty() && !keeps {
                    return None;
                }
                d.included = !d.included;
                if d.included && d.selected.is_empty() {
                    d.selected.extend(0..d.groups.len());
                }
            }
            (Page::Summary, ToggleCollection(i, j)) => {
                let source = &self.sources[self.drafts.get(i)?.source];
                let keeps = source.logins || source.sessions;
                let d = &mut self.drafts[i];
                if j >= d.groups.len() {
                    return None;
                }
                if !d.included {
                    d.included = true;
                    d.selected = BTreeSet::from([j]);
                } else if !d.selected.remove(&j) {
                    d.selected.insert(j);
                }
                d.included = !d.selected.is_empty() || keeps;
            }
            (Page::Summary, Passwords) if self.has_logins() => self.passwords = !self.passwords,
            (Page::Summary, Sessions) if self.has_sessions() => self.sessions = !self.sessions,
            (Page::Summary, Manual) => {
                self.batch = false;
                self.warning.clear();
                self.page = Page::Profiles;
                if let [only] = self.drafts.as_slice() {
                    let source = only.source;
                    return self.choose(Source(source));
                }
            }
            (Page::Summary, Commit) if self.pending().next().is_some() => {
                self.skip_protected = false;
                if self.needs_keychain_handoff() {
                    self.page = Page::Keychain;
                    return None;
                }
                return self.begin();
            }
            (Page::Profiles, Source(i))
                if i < self.sources.len()
                    && !self.imported.contains(&i)
                    && self.sources[i].browser == self.browser() =>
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
            (Page::Data, Passwords) if self.current()?.logins => self.passwords = !self.passwords,
            (Page::Data, PasswordFile) => self.password_file = !self.password_file,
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
            (Page::Destination, Split) if self.has_spaces() => self.space = "split".into(),
            (Page::Data | Page::Destination, Review) => self.page = Page::Review,
            (Page::Review, Commit) if self.can_import() => {
                self.skip_protected = false;
                if self.needs_keychain_handoff() {
                    self.page = Page::Keychain;
                    return None;
                }
                return self.commit_review();
            }
            (Page::Keychain, ConfirmKeychain) => {
                // The file picker opens first when a file was asked for.
                self.keychain_prompt =
                    (!self.password_file || self.batch).then(|| self.browser().to_owned());
                return self.begin();
            }
            (Page::Keychain, SkipProtected) => {
                self.keychain_prompt = None;
                if self.has_open_selection() {
                    self.skip_protected = true;
                    return self.begin();
                }
                self.back();
            }
            (Page::Done, TryAgain) => {
                self.queue = self.retryable();
                if self.queue.is_empty() {
                    return None;
                }
                self.retrying = true;
                self.receipt.warning.clear();
                if self.needs_keychain_handoff() {
                    self.keychain_prompt = Some(self.browser().to_owned());
                }
                return self.next_commit(true);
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
    /// Whether "one space for each" differs from "one new space".
    pub fn has_spaces(&self) -> bool {
        has_own_spaces(self.browser()) && self.groups.iter().any(|g| g.space)
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    fn json(text: &str) -> Reply {
        serde_json::from_str(text).unwrap()
    }
    pub fn sources() -> Reply {
        json(
            r#"{"kind":"sources","sources":[
          {"browser":"Arc","name":"Personal","history":true},
          {"browser":"Dia","name":"Default","history":true},
          {"browser":"Chrome","name":"Work","history":true},
          {"browser":"Chrome","name":"Personal","history":false},
          {"browser":"Firefox","name":"default-release","history":true}
        ]}"#,
        )
    }
    pub fn preview() -> Reply {
        json(
            r##"{"kind":"preview","groups":[
            {"name":"Studio","count":28,"space":true,"icon":"phosphor:planet","colors":["#8975be","#3e519e"]},
            {"name":"Reading list","count":14,"space":true,"icon":"phosphor:book","colors":["#46866f"]},
            {"name":"Favorites","count":6,"favorite_tiles":true}],
            "profiles":[{"id":"Default","name":"Personal","spaces":[{"id":"home","name":"Home"}]},
                {"id":"p1","name":"Work","spaces":[{"id":"studio","name":"Design"}]}],
            "active":"home","can_create":true,"warning":""}"##,
        )
    }
    pub fn finished() -> Reply {
        json(
            r#"{"kind":"finished","links":42,"favorites":6,"spaces":2,"profile":false,"overflow":0,
          "dropped":0,"history":0,"passwords":0,"warning":""}"#,
        )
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
    /// Every supported kind of source, with everything it can have.
    pub fn full_sources() -> Reply {
        json(
            r#"{"kind":"sources","sources":[
          {"browser":"Dia","name":"Default","history":true,"sessions":true,"logins":true},
          {"browser":"Chrome","name":"Work","history":true,"sessions":true,"logins":true},
          {"browser":"Chrome","name":"Personal","history":true,"sessions":true,"logins":true},
          {"browser":"Firefox","name":"default-release","history":true,"sessions":true,"logins":true}
        ]}"#,
        )
    }
    /// Helium reports no password store, whatever its files are.
    pub fn helium_sources() -> Reply {
        json(
            r#"{"kind":"sources","sources":[
          {"browser":"Helium","name":"Default","history":true,"sessions":true,"logins":false}
        ]}"#,
        )
    }
    /// Current Chrome and Dia encrypt their tabs. Bookmarks may be plain.
    pub fn locked_preview() -> Reply {
        json(
            r#"{"kind":"preview","groups":[
            {"name":"Personal","count":0,"space":true,"icon":"phosphor:bookmarks","locked":"tabs"},
            {"name":"Bookmarks","count":31}],
            "profiles":[{"id":"Default","name":"Personal","spaces":[{"id":"home","name":"Home"}]}],
            "active":"home","can_create":true,"warning":""}"#,
        )
    }
    pub fn denied() -> Reply {
        json(
            r#"{"kind":"finished","links":31,"spaces":1,"left":[
            {"item":"passwords","reason":"denied","retry":true},
            {"item":"sign_ins","reason":"denied","retry":true},
            {"item":"tabs","reason":"denied","retry":true}]}"#,
        )
    }

    fn open(sources: Reply, browser: usize, previews: Vec<Reply>) -> Transfer {
        let mut t = Transfer::default();
        t.reply(sources);
        assert!(matches!(
            t.choose(Choice::Browser(browser)),
            Some(Request::Preview { .. })
        ));
        let last = previews.len() - 1;
        for (i, preview) in previews.into_iter().enumerate() {
            assert_eq!(t.reply(preview).is_none(), i == last);
        }
        t
    }
    fn value(request: Option<Request>) -> serde_json::Value {
        serde_json::to_value(request.unwrap()).unwrap()
    }

    #[test]
    fn every_profile_is_previewed_before_one_confirmation() {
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
        assert_eq!(t.page, Page::Summary);
        assert_eq!(t.drafts[0].groups[0].colors.len(), 2);
        let mut manual = t.clone();
        manual.choose(Choice::Manual);
        assert_eq!(manual.page, Page::Profiles);
        assert!(!manual.batch);
        manual.back();
        assert_eq!(manual.page, Page::Summary);
        assert!(manual.batch);
        assert_eq!(
            value(t.choose(Choice::Commit)),
            serde_json::json!({
                "action":"commit","source":0,"profile":"new","space":"split","groups":[0,1,2],
                "history":false,"passwords":false,"password_file":false,"sessions":false,"fresh":true,"more":true
            })
        );
        assert!(matches!(
            t.reply(finished()),
            Some(Request::Commit {
                source: 1,
                fresh: false,
                more: false,
                ..
            })
        ));
        assert!(t.reply(finished()).is_none());
        assert_eq!(t.imported.len(), 2);
        assert_eq!(t.receipt.favorites, 12);
        assert_eq!(t.page, Page::Done);
        t.choose(Choice::Another);
        assert_eq!(t.page, Page::Browsers);
        assert!(!t.batch);
    }
    #[test]
    fn selection_filters_profiles_and_keeps_original_group_indices() {
        let mut t = open(arc_sources(), 0, vec![preview(), work_preview()]);
        for choice in [
            Choice::ToggleProfile(0),
            Choice::ToggleProfile(1),
            Choice::ToggleCollection(0, 9),
            Choice::ToggleProfile(91),
        ] {
            assert!(t.choose(choice).is_none());
        }
        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Summary);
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
        assert_eq!(t.page, Page::Summary);
        assert!(
            matches!(t.choose(Choice::Commit), Some(Request::Commit {source: 1, groups, ..}) if groups == [0])
        );
    }

    #[test]
    fn single_profile_and_customize_honor_favorites_only() {
        let mut t = open(sources(), 0, vec![preview()]);
        assert_eq!(t.page, Page::Summary);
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
        // Customize starts from what the summary promised.
        assert_eq!((t.profile.as_str(), t.space.as_str()), ("new", "split"));
    }

    #[test]
    fn favorites_target_the_profile_even_when_a_space_has_the_same_name() {
        let mut t = open(sources(), 1, vec![preview()]);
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
        let mut t = open(sources(), 1, vec![preview()]);
        t.choose(Choice::Manual);
        t.reply(preview());
        assert_eq!(t.count(), 42);
        assert_eq!(t.favorite_count(), 6);
        assert_eq!(t.space, "split");
        assert!(!t.history && !t.password_file);
        for pick in [
            Choice::Data,
            Choice::Group(2),
            Choice::History,
            Choice::Passwords,
            Choice::Review,
            Choice::Destination,
            Choice::Profile(1),
            Choice::NewSpace,
            Choice::Space(0),
            Choice::Review,
        ] {
            assert!(t.choose(pick).is_none());
        }
        assert_eq!(t.count(), 42);
        assert_eq!(
            value(t.choose(Choice::Commit)),
            serde_json::json!({
                "action":"commit","source":1,"profile":"p1","space":"studio","groups":[0,1],
                "history":true,"passwords":false,"password_file":false,"sessions":false,"fresh":true,"more":false
            })
        );
        assert!(t.choose(Choice::Commit).is_none());
        t.back();
        assert_eq!(t.page, Page::Committing);
        t.reply(finished());
        t.choose(Choice::Another);
        assert!(t.choose(Choice::Browser(1)).is_none());
        assert_eq!(t.page, Page::Browsers);
    }

    #[test]
    fn customize_one_of_several_profiles_empty_drafts_and_errors() {
        let mut t = open(sources(), 2, vec![preview(), preview()]);
        t.choose(Choice::Manual);
        assert_eq!(t.page, Page::Profiles);
        // Another browser's profile isn't on this page.
        assert!(t.choose(Choice::Source(4)).is_none());
        t.choose(Choice::Source(3));
        t.reply(preview());
        assert_eq!(t.profile, "new");
        t.choose(Choice::Data);
        for i in 0..3 {
            t.choose(Choice::Group(i));
        }
        t.choose(Choice::History);
        assert!(!t.history && !t.can_import());
        t.choose(Choice::PasswordFile);
        t.back();
        t.choose(Choice::Destination);
        t.choose(Choice::Profile(0));
        t.choose(Choice::NewSpace);
        t.choose(Choice::NewProfile);
        t.back();
        assert_eq!(t.profile, "new");
        assert_eq!(t.space, "new");
        assert!(matches!(
            t.choose(Choice::Commit),
            Some(Request::Commit {
                password_file: true,
                passwords: false,
                ..
            })
        ));
        t.reply(Reply::Error {
            message: "That profile is no longer available.".into(),
        });
        t.reply(finished());
        assert_eq!(t.page, Page::Review);
        assert!(t.imported.is_empty());
        assert!(t.password_file);
    }

    #[test]
    fn one_approval_covers_everything_a_browser_encrypts() {
        let mut t = open(full_sources(), 1, vec![locked_preview(), locked_preview()]);
        assert!(t.passwords && t.sessions && t.needs_keychain_handoff());
        assert_eq!(
            t.protected_items(),
            [Item::Passwords, Item::SignIns, Item::Tabs]
        );
        // Each of the three alone needs it. Without any of them nothing does.
        t.choose(Choice::Passwords);
        t.choose(Choice::Sessions);
        assert_eq!(t.protected_items(), [Item::Tabs]);
        assert!(t.needs_keychain_handoff());
        t.choose(Choice::ToggleCollection(0, 0));
        t.choose(Choice::ToggleCollection(1, 0));
        assert!(!t.needs_keychain_handoff());
        t.choose(Choice::Passwords);
        assert!(t.needs_keychain_handoff());

        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Keychain);
        t.back();
        assert_eq!(t.page, Page::Summary);
        t.choose(Choice::Commit);
        let first = t.choose(Choice::ConfirmKeychain);
        assert_eq!(t.keychain_prompt.as_deref(), Some("Chrome"));
        assert_eq!(
            value(first),
            serde_json::json!({
                "action":"commit","source":1,"profile":"new","space":"split","groups":[1],
                "history":false,"passwords":true,"password_file":false,"sessions":false,"fresh":true,"more":true
            })
        );
        t.reply(Reply::KeychainPrompt {
            browser: "Chrome".into(),
            active: false,
            unlocked: true,
        });
        assert!(t.keychain_prompt.is_none());
        let second = t.reply(Reply::Finished(Receipt {
            links: 10,
            passwords: 14,
            profile: true,
            ..Receipt::default()
        }));
        assert!(matches!(
            second,
            Some(Request::Commit {
                source: 2,
                passwords: true,
                fresh: false,
                ..
            })
        ));
        assert!(!t.needs_keychain_handoff());
        assert!(
            t.reply(Reply::Finished(Receipt {
                links: 5,
                passwords: 8,
                profile: true,
                ..Receipt::default()
            }))
            .is_none()
        );
        assert_eq!(t.page, Page::Done);
        assert_eq!((t.receipt.passwords, t.profiles_created), (22, 2));
    }

    #[test]
    fn firefox_needs_no_approval_and_can_bring_passwords_alone() {
        let mut t = open(full_sources(), 3, vec![preview()]);
        assert!(t.passwords && t.sessions && !t.needs_keychain());
        assert_eq!(t.joins(), Some("Personal"));
        for j in 0..3 {
            t.choose(Choice::ToggleCollection(0, j));
        }
        assert!(t.drafts[0].included);
        t.choose(Choice::Sessions);
        assert!(matches!(
            t.clone().choose(Choice::Commit),
            Some(Request::Commit { source: 3, groups, passwords: true, sessions: false, profile, .. })
                if groups.is_empty() && profile == "Default"
        ));
        t.choose(Choice::Passwords);
        assert!(t.pending().next().is_none());
        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Summary);
    }

    #[test]
    fn helium_asks_for_its_key_for_sign_ins_and_never_for_passwords() {
        let mut t = open(helium_sources(), 0, vec![preview()]);
        assert!(!t.has_logins() && !t.passwords && t.sessions);
        assert!(t.needs_keychain_handoff());
        assert_eq!(t.protected_items(), [Item::SignIns]);
        // Its open tabs become one space, as from Chrome.
        assert!(!has_own_spaces(t.browser()));
        t.choose(Choice::Passwords);
        assert!(!t.passwords);
        t.choose(Choice::Sessions);
        assert!(!t.needs_keychain());
        assert!(matches!(
            t.choose(Choice::Commit),
            Some(Request::Commit {
                passwords: false,
                sessions: false,
                ..
            })
        ));
    }

    #[test]
    fn import_without_the_approval_leaves_out_what_needs_it() {
        let mut t = open(full_sources(), 0, vec![locked_preview()]);
        t.choose(Choice::Commit);
        assert_eq!(t.page, Page::Keychain);
        assert!(matches!(
            t.choose(Choice::SkipProtected),
            Some(Request::Commit { groups, passwords: false, sessions: false, .. }) if groups == [1]
        ));
        // Nothing else chosen: back to the choice instead of an empty import.
        let mut t = open(full_sources(), 0, vec![locked_preview()]);
        t.choose(Choice::ToggleCollection(0, 1));
        t.choose(Choice::Commit);
        assert!(!t.has_open_selection());
        assert!(t.choose(Choice::SkipProtected).is_none());
        assert_eq!(t.page, Page::Summary);
        assert!(t.choose(Choice::Commit).is_none());
        assert!(matches!(
            t.choose(Choice::ConfirmKeychain),
            Some(Request::Commit { groups, passwords: true, sessions: true, .. }) if groups == [0]
        ));
    }

    #[test]
    fn a_denied_part_can_be_tried_again_and_only_that_part() {
        let mut t = open(full_sources(), 1, vec![locked_preview(), locked_preview()]);
        t.choose(Choice::Commit);
        t.choose(Choice::ConfirmKeychain);
        assert!(matches!(
            t.reply(denied()),
            Some(Request::Commit { source: 2, .. })
        ));
        // Nothing of the second arrived, so it can be chosen again too.
        t.reply(Reply::Finished(Receipt {
            left: vec![Left {
                item: Item::Passwords,
                reason: Reason::Denied,
                count: 0,
                retry: true,
            }],
            ..Receipt::default()
        }));
        assert_eq!(t.page, Page::Done);
        assert_eq!(t.imported, BTreeSet::from([1]));
        assert!(t.can_retry());
        let mut later = t.clone();
        assert!(matches!(
            t.choose(Choice::TryAgain),
            Some(Request::Retry {
                source: 1,
                fresh: true,
                more: true
            })
        ));
        assert_eq!(t.keychain_prompt.as_deref(), Some("Chrome"));
        assert!(matches!(
            t.reply(Reply::Finished(Receipt {
                passwords: 3,
                ..Receipt::default()
            })),
            Some(Request::Retry {
                source: 2,
                fresh: false,
                more: false
            })
        ));
        t.reply(Reply::Finished(Receipt {
            passwords: 4,
            profile: true,
            ..Receipt::default()
        }));
        assert_eq!(t.page, Page::Done);
        assert_eq!((t.receipt.links, t.receipt.passwords), (31, 7));
        assert!(!t.can_retry() && t.left.is_empty());
        assert_eq!(t.imported, BTreeSet::from([1, 2]));

        // The offer survives a look at the other browsers.
        later.imported.insert(2);
        later.choose(Choice::Another);
        assert!(later.choose(Choice::Browser(1)).is_none());
        assert_eq!(later.page, Page::Done);
        assert!(matches!(
            later.choose(Choice::TryAgain),
            Some(Request::Retry { source: 1, .. })
        ));
    }

    #[test]
    fn a_later_import_goes_to_the_same_profile() {
        let mut data = preview();
        if let Reply::Preview { earlier, .. } = &mut data {
            *earlier = "p1".into();
        }
        let mut t = open(sources(), 0, vec![data]);
        assert_eq!(t.joins(), Some("Work"));
        assert!(matches!(
            t.choose(Choice::Commit),
            Some(Request::Commit { profile, .. }) if profile == "p1"
        ));
        // It's gone: a new one, as the first time.
        let mut data = preview();
        if let Reply::Preview { earlier, .. } = &mut data {
            *earlier = "deleted".into();
        }
        let mut t = open(sources(), 0, vec![data]);
        assert!(matches!(
            t.choose(Choice::Commit),
            Some(Request::Commit { profile, .. }) if profile == "new"
        ));
    }

    fn went_to(profile: &str) -> Reply {
        let mut data = preview();
        if let Reply::Preview { earlier, .. } = &mut data {
            *earlier = profile.into();
        }
        data
    }

    #[test]
    fn what_a_repeated_import_does_is_said_before_import_is_pressed() {
        // Never here: nothing to say, in first setup or from Settings.
        let t = open(sources(), 1, vec![preview()]);
        assert_eq!((t.notice(false), t.notice(true)), (None, None));
        // To the same place.
        let mut t = open(sources(), 1, vec![went_to("p1")]);
        let again = "You’ve imported Dia into “Work” before. Only new links are added, but ones you deleted since come back.";
        assert_eq!(t.notice(true).as_deref(), Some(again));
        // To another one, chosen under Customize. One sentence at a time.
        t.choose(Choice::Manual);
        t.reply(went_to("p1"));
        assert_eq!(t.notice(true).as_deref(), Some(again));
        t.choose(Choice::Destination);
        assert_eq!(t.notice(true), None);
        t.choose(Choice::Profile(0));
        t.choose(Choice::Review);
        assert_eq!(
            t.notice(true).as_deref(),
            Some(
                "Last time this went to the profile “Work”. Everything is added again to “Personal”."
            )
        );
        t.choose(Choice::Destination);
        t.choose(Choice::NewProfile);
        t.choose(Choice::Review);
        assert_eq!(
            t.notice(true).as_deref(),
            Some(
                "Last time this went to the profile “Work”. Everything is added again to a new one."
            )
        );
        // Its profile is gone. This is a first time again.
        assert_eq!(
            open(sources(), 1, vec![went_to("deleted")]).notice(true),
            None
        );
        // Arc's Personal becomes a profile of its own beside the one here.
        let t = open(sources(), 0, vec![preview()]);
        assert_eq!(
            t.notice(true).as_deref(),
            Some("Tangent already has a profile named “Personal”. Importing adds a second one.")
        );
        assert_eq!(t.notice(false), None);
    }

    #[test]
    fn one_window_imports_at_a_time_and_the_other_catches_up() {
        let over = || Reply::Elsewhere {
            active: false,
            profiles: Some(vec![
                Profile {
                    id: "Default".into(),
                    name: "Personal".into(),
                    spaces: vec![],
                },
                Profile {
                    id: "made".into(),
                    name: "Arc".into(),
                    spaces: vec![],
                },
            ]),
            earlier: vec!["made".into()],
        };
        let began = || Reply::Elsewhere {
            active: true,
            profiles: None,
            earlier: vec![],
        };
        let mut t = open(sources(), 0, vec![preview()]);
        assert!(t.reply(began()).is_none());
        assert!(t.notice(false).unwrap().contains("Another Tangent window"));
        assert!(t.choose(Choice::Commit).is_none());
        assert_eq!(t.page, Page::Summary);
        t.reply(over());
        // The same browser went to a new profile there. It doesn't get two.
        assert!(
            matches!(t.choose(Choice::Commit), Some(Request::Commit { profile, .. }) if profile == "made")
        );
        // Pressed at the same moment: refused, and back with the choices.
        t.reply(began());
        assert_eq!(t.page, Page::Summary);
        assert!(t.imported.is_empty() && t.keychain_prompt.is_none());
        t.reply(over());
        assert!(t.choose(Choice::Commit).is_some());

        // Under Customize a place chosen by hand stays, unless it's gone.
        let mut t = open(sources(), 1, vec![preview()]);
        t.choose(Choice::Manual);
        t.reply(preview());
        t.choose(Choice::Destination);
        t.choose(Choice::Profile(1));
        t.choose(Choice::Review);
        let mut kept = t.clone();
        kept.reply(began());
        kept.reply(Reply::Elsewhere {
            active: false,
            profiles: Some(kept.profiles.clone()),
            earlier: vec![],
        });
        assert_eq!(kept.profile, "p1");
        t.reply(began());
        t.reply(over());
        assert_eq!((t.profile.as_str(), t.page), ("Default", Page::Review));

        // Trying again waits as well, and its offer stays.
        let mut t = open(full_sources(), 0, vec![locked_preview()]);
        t.choose(Choice::Commit);
        t.choose(Choice::ConfirmKeychain);
        t.reply(denied());
        t.reply(began());
        assert!(t.choose(Choice::TryAgain).is_none());
        t.reply(over());
        assert!(matches!(
            t.choose(Choice::TryAgain),
            Some(Request::Retry { more: false, .. })
        ));
        t.reply(began());
        assert!(t.page == Page::Done && t.can_retry());
    }

    #[test]
    fn sites_left_alone_are_counted_for_every_profile_and_not_missing() {
        let mut t = open(full_sources(), 1, vec![preview(), preview()]);
        t.choose(Choice::Commit);
        t.choose(Choice::ConfirmKeychain);
        t.reply(
            serde_json::from_str(r#"{"kind":"finished","sessions":2,"sessions_kept":3}"#).unwrap(),
        );
        t.reply(serde_json::from_str(r#"{"kind":"finished","sessions_kept":1}"#).unwrap());
        assert_eq!((t.receipt.sessions, t.receipt.sessions_kept), (2, 4));
        assert!(t.left.is_empty() && !t.can_retry());
        assert_eq!(t.imported, BTreeSet::from([1, 2]));
    }

    #[test]
    fn profiles_choose_a_destination_when_new_ones_are_disabled() {
        let managed = || {
            let mut data = preview();
            if let Reply::Preview { can_create, .. } = &mut data {
                *can_create = false;
            }
            data
        };
        let mut t = open(arc_sources(), 0, vec![managed(), managed()]);
        assert_eq!(t.page, Page::Profiles);
        assert!(t.warning.contains("New profiles are disabled"));
        t.choose(Choice::Source(1));
        t.reply(managed());
        assert_eq!((t.page, t.profile.as_str()), (Page::Review, "Default"));
    }
}
