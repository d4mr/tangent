//! History is a full-window Secant page. Chromium supplies the loaded
//! visits for the current generation and reconciles confirmed removals. Tabs
//! that were archived are marked on their visits, and can be listed alone.
use std::collections::BTreeSet;

use super::*;
use super::anim;
use crate::host_event::HostEvent;
use crate::state::{ArmedVisit, HistoryEntry, HistoryPanel, HistoryView};

/// The History dialog's accessible name, and its search field's placeholder.
pub(crate) const HISTORY_LABEL: &str = "History";
pub(crate) const HISTORY_SEARCH_PLACEHOLDER: &str = "Search history…";
/// The button that loads the next older page of visits.
pub(crate) const HISTORY_SHOW_MORE: &str = "Show more";

/// One entry in the History panel's list: a day heading or a visit row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryItem {
    Header { day: String, date: String },
    Row {
        /// The same for as long as the row stands for the same thing.
        id: u64,
        target: HistoryTarget,
        title: String,
        host: String,
        time: String,
        /// "Archived 9:48 PM" on a visit whose tab was.
        archived: Option<String>,
        icon: Option<crate::state::Png>,
        checked: bool,
        armed: bool,
    },
}

/// What a row stands for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryTarget {
    pub url: String,
    /// The archived tab a press brings back.
    pub archived: Option<String>,
    /// What selecting and removing go by: the address, which can be on several
    /// rows, or the archived tab where only those are listed.
    pub key: String,
}

impl HistoryTarget {
    fn of(entry: &HistoryEntry, view: HistoryView) -> Self {
        let archived = entry.archived.as_ref().map(|mark| mark.id.clone());
        let key = match (view, &archived) {
            (HistoryView::Archived, Some(id)) => id.clone(),
            _ => entry.url.clone(),
        };
        Self { url: entry.url.clone(), archived, key }
    }
}

/// Names `entry`'s row: an address has one on each day it was visited.
fn row_id(entry: &HistoryEntry, view: HistoryView, midnight: i64) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let (_, date, _) = super::library::history_labels(entry.visit_time_unix_sec, midnight);
    let mut hasher = DefaultHasher::new();
    (date, HistoryTarget::of(entry, view).key).hash(&mut hasher);
    hasher.finish()
}

/// Where the armed row is in `state` now. One that is gone leaves the arming
/// to the row in its place.
fn armed_index(panel: &HistoryPanel, state: &WindowState) -> Option<usize> {
    let armed = panel.armed?;
    let last = state.history.len().checked_sub(1)?;
    let id = |entry| row_id(entry, panel.view, state.history_midnight_unix_sec);
    Some(state.history.iter().position(|entry| id(entry) == armed.id).unwrap_or(armed.index.min(last)))
}

/// What an empty panel says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HistoryEmpty {
    pub title: &'static str,
    pub body: Option<&'static str>,
}

/// Everything the History panel shows, read from [`HistoryPanelState`] once
/// per frame for the Secant overlay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryProjection {
    /// Bumped on every `open()`: the Secant overlay focuses its search field
    /// on each new opening.
    pub opened: u64,
    pub interactive: bool,
    pub visibility: f32,
    pub input: String,
    pub view: HistoryView,
    pub items: Vec<HistoryItem>,
    pub empty: HistoryEmpty,
    /// The host holds older visits: the list ends in "Show more".
    pub has_more: bool,
    pub loading: bool,
    /// The host adds new visits as they happen ([`HistoryPress::Follow`]).
    pub following: bool,
    pub generation: u64,
    pub selecting: bool,
    pub selected: usize,
    pub confirm: Option<usize>,
}

/// A press, edit or key on the Secant History panel, routed back through
/// [`HistoryPanelState`]'s own paths.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryPress {
    Search(String),
    View(HistoryView),
    Select,
    Toggle(String),
    ToggleAll,
    RemoveSelected,
    Confirm,
    Cancel,
    Open(HistoryTarget),
    OpenArmed,
    Delete(String),
    ShowMore,
    /// Whether the list is at its top.
    Follow(bool),
    Key(String),
    Close,
}

/// Selection is by [`HistoryTarget::key`]. The native history service removes
/// all visits to the same address, even when a result appears on several days.
pub(super) struct HistoryPanelState {
    /// Shared per-window state — read for the history entries and the
    /// midnight boundary; opening also displaces the sibling editors there.
    state: Rc<RefCell<WindowState>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// The panel's live state, kept through the exit so the leaving panel
    /// still shows its rows; reset on every open. `None` = never opened.
    panel: Option<HistoryPanel>,
    /// Open or closed (the input fact), and the entry/exit it is in.
    presence: anim::Presence,
    /// Bumped on every `open()` so Secant focuses a freshly opened search field.
    opened: u64,
    /// What the host was last told of the current query's list; each starts
    /// at its top.
    following: bool,
    selecting: bool,
    selected: BTreeSet<String>,
    pending: BTreeSet<String>,
}

impl BrowserFrame {
    /// Open the History browse panel. One-line delegate so the palette
    /// command (`palette.rs`) keeps calling through the frame.
    pub(super) fn open_history_panel(&mut self, view: HistoryView) {
        self.close_transient_ui();
        self.history_panel.open(view);
    }
}

impl HistoryPanelState {
    pub(super) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Self {
        HistoryPanelState {
            state,
            bridge,
            panel: None,
            presence: anim::Presence::default(),
            opened: 0,
            following: true,
            selecting: false,
            selected: BTreeSet::new(),
            pending: BTreeSet::new(),
        }
    }

    /// The entry or exit is still moving.
    pub(super) fn is_moving(&self) -> bool {
        self.presence.is_moving()
    }

    fn search_changed(&mut self, text: String) {
        let Some(panel) = self.panel.as_mut() else {
            return;
        };
        if panel.input == text {
            return;
        }
        panel.input = text.clone();
        panel.armed = None;
        self.clear_selection();
        self.query(text);
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Start a fresh search on each visit to the page.
    pub(super) fn open(&mut self, view: HistoryView) {
        self.opened += 1;
        self.clear_selection();
        // Whatever the last press here couldn't do can be tried again now.
        self.state.borrow_mut().host_notice = None;
        self.panel = Some(HistoryPanel {
            input: String::new(),
            view,
            armed: None,
        });
        self.presence.set(true);
        self.query(String::new());
    }

    fn show(&mut self, view: HistoryView) {
        let Some(panel) = self.panel.as_mut().filter(|panel| panel.view != view) else {
            return;
        };
        panel.view = view;
        panel.armed = None;
        let text = panel.input.clone();
        self.clear_selection();
        self.query(text);
    }

    fn view(&self) -> HistoryView {
        self.panel.as_ref().map_or(HistoryView::All, |panel| panel.view)
    }

    /// Those of `keys` that are still listed: another window, or the page
    /// opening again, can take a row away meanwhile.
    fn listed(&self, keys: &BTreeSet<String>) -> BTreeSet<String> {
        if keys.is_empty() {
            return BTreeSet::new();
        }
        let view = self.view();
        let state = self.state.borrow();
        state.history.iter().map(|entry| HistoryTarget::of(entry, view).key).filter(|key| keys.contains(key)).collect()
    }

    fn clear_selection(&mut self) {
        self.selecting = false;
        self.selected.clear();
        self.pending.clear();
    }

    fn close(&mut self) {
        if !self.presence.is_open() {
            return;
        }
        self.presence.set(false);
        self.bridge.emit(HostEvent::HistoryClosed);
    }

    /// Closed by what opens in its place. The host hears of it as of any
    /// close: it reads history for an open panel only.
    pub(super) fn force_close(&mut self) {
        self.close();
    }

    /// Ask the host for `text`'s results; any earlier query's are now stale.
    fn query(&mut self, text: String) {
        self.following = true;
        let generation = self.state.borrow_mut().next_history_query();
        let archived = self.view() == HistoryView::Archived;
        self.bridge
            .emit(HostEvent::HistoryQuery { text, generation, more: false, archived });
    }

    /// Ask the host for the next older page of the current query. It answers
    /// with the whole loaded window under the same generation, so what is
    /// shown stays put until then.
    fn show_more(&self) {
        let Some(panel) = self.panel.as_ref().filter(|_| self.presence.is_open()) else {
            return;
        };
        let (generation, has_more) = {
            let state = self.state.borrow();
            (state.history_query_generation, state.history_has_more && !state.history_loading)
        };
        if has_more {
            self.state.borrow_mut().history_loading = true;
            self.bridge.emit(HostEvent::HistoryQuery { text: panel.input.clone(), generation, more: true, archived: panel.view == HistoryView::Archived });
        }
    }

    /// Tell the host whether the list is at its top, once per change.
    fn follow(&mut self, following: bool) {
        if std::mem::replace(&mut self.following, following) != following {
            let generation = self.state.borrow().history_query_generation;
            self.bridge.emit(HostEvent::HistoryFollow { generation, following });
        }
    }

    /// Arm the row `step` away from the armed one; before the first is none.
    fn arm(&mut self, step: isize) {
        let Some(panel) = self.panel.as_mut() else {
            return;
        };
        let state = self.state.borrow();
        let next = match armed_index(panel, &state) {
            Some(index) => index.checked_add_signed(step),
            None => (step > 0).then_some(0),
        };
        panel.armed = next.and_then(|index| {
            let index = index.min(state.history.len().checked_sub(1)?);
            let id = row_id(&state.history[index], panel.view, state.history_midnight_unix_sec);
            Some(ArmedVisit { id, index })
        });
    }

    /// Open the armed row (the first when none is armed) and close.
    fn open_armed(&mut self) {
        let target = {
            let s = self.state.borrow();
            self.panel
                .as_ref()
                .and_then(|p| s.history.get(armed_index(p, &s).unwrap_or(0)).map(|e| HistoryTarget::of(e, p.view)))
        };
        if let Some(target) = target {
            self.history_from_chrome(HistoryPress::Open(target));
        }
    }

    fn history_key(&mut self, key: &str) {
        match key {
            "escape" => {
                if !self.listed(&self.pending).is_empty() {
                    self.pending.clear();
                } else if self.selecting {
                    self.clear_selection();
                } else {
                    self.close();
                }
            }
            "down" => self.arm(1),
            "up" => self.arm(-1),
            _ => (),
        }
    }

    /// Everything the Secant History panel shows while mounted.
    pub(crate) fn projection(&self) -> Option<HistoryProjection> {
        let panel = self.panel.as_ref().filter(|_| self.presence.is_mounted())?;
        let selected = self.listed(&self.selected);
        let pending = self.listed(&self.pending).len();
        let state = self.state.borrow();
        let history = &state.history;
        let mut items = Vec::with_capacity(history.len());
        let mut last_date = String::new();
        let icons: std::collections::HashMap<_, _> = state.tabs.iter()
            .filter_map(|tab| Some((tab.url.as_str(), tab.favicon_png.as_ref()?))).collect();
        let armed = armed_index(panel, &state);
        for (ix, entry) in history.iter().enumerate() {
            let (day, date, time) = super::library::history_labels(entry.visit_time_unix_sec, state.history_midnight_unix_sec);
            if date != last_date {
                last_date = date.clone();
                items.push(HistoryItem::Header { day, date });
            }
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            let target = HistoryTarget::of(entry, panel.view);
            items.push(HistoryItem::Row {
                id: row_id(entry, panel.view, state.history_midnight_unix_sec),
                title,
                host: entry.host.clone(),
                icon: icons.get(entry.url.as_str()).copied().cloned(),
                time,
                // Where only archived tabs are listed, the time is this one.
                archived: entry.archived.as_ref().filter(|_| panel.view == HistoryView::All)
                    .map(|mark| super::library::archived_label(mark.unix_sec, entry.visit_time_unix_sec)),
                checked: selected.contains(&target.key),
                target,
                armed: armed == Some(ix),
            });
        }
        Some(HistoryProjection {
            opened: self.opened,
            interactive: self.presence.is_open(),
            visibility: self.presence.visibility(),
            input: panel.input.clone(),
            view: panel.view,
            items,
            empty: empty(panel, &state),
            has_more: state.history_has_more,
            generation: state.history_query_generation,
            loading: state.history_loading,
            following: self.following,
            selecting: self.selecting,
            selected: selected.len(),
            confirm: (pending > 0).then_some(pending),
        })
    }

    /// One press, edit or key on the Secant History panel.
    pub(crate) fn history_from_chrome(&mut self, press: HistoryPress) {
        if !self.is_open() {
            return;
        }
        if !self.listed(&self.pending).is_empty() && !matches!(press, HistoryPress::Confirm | HistoryPress::Cancel |
            HistoryPress::Close | HistoryPress::Key(_) | HistoryPress::Search(_) | HistoryPress::Follow(_)) {
            return;
        }
        match press {
            HistoryPress::Search(text) => self.search_changed(text),
            HistoryPress::View(view) => self.show(view),
            HistoryPress::Select => {
                if self.selecting {
                    self.clear_selection();
                } else {
                    self.selecting = true;
                }
            }
            HistoryPress::Toggle(key) if self.selecting => {
                if !self.selected.remove(&key) {
                    self.selected.insert(key);
                }
            }
            HistoryPress::Toggle(_) => {}
            HistoryPress::ToggleAll => {
                let view = self.view();
                let all = self.state.borrow().history.iter().map(|row| HistoryTarget::of(row, view).key).collect();
                self.selected = if self.selected == all { BTreeSet::new() } else { all };
            }
            HistoryPress::Open(target) if self.selecting => self.history_from_chrome(HistoryPress::Toggle(target.key)),
            HistoryPress::Open(HistoryTarget { url, archived, .. }) => {
                self.bridge.emit(HostEvent::HistoryOpen { url, archived });
                self.close();
            }
            HistoryPress::OpenArmed => self.open_armed(),
            HistoryPress::Delete(key) => self.pending = BTreeSet::from([key]),
            HistoryPress::RemoveSelected => self.pending.clone_from(&self.selected),
            HistoryPress::Cancel => self.pending.clear(),
            HistoryPress::Confirm => {
                let keys: Vec<String> = self.listed(&self.pending).into_iter().collect();
                if keys.is_empty() {
                    return;
                }
                let generation = self.state.borrow().history_query_generation;
                self.clear_selection();
                let (urls, tabs) = match self.view() {
                    HistoryView::All => (keys, Vec::new()),
                    HistoryView::Archived => (Vec::new(), keys),
                };
                self.bridge.emit(HostEvent::HistoryDelete { urls, tabs, generation });
            }
            HistoryPress::ShowMore => self.show_more(),
            HistoryPress::Follow(following) => self.follow(following),
            HistoryPress::Key(key) => self.history_key(&key),
            HistoryPress::Close => self.close(),
        }
    }
}

fn empty(panel: &HistoryPanel, state: &WindowState) -> HistoryEmpty {
    let says = |title, body| HistoryEmpty { title, body };
    match panel.view {
        HistoryView::All if panel.input.is_empty() => says("No browsing history", None),
        HistoryView::All => says("No matching history", None),
        HistoryView::Archived if state.history_archive_unreadable => says(
            "Archived tabs can’t be shown",
            Some("Tangent can’t read the list right now. Unused tabs stay open meanwhile."),
        ),
        HistoryView::Archived if state.seal.refuses_durable() => {
            says("No archived tabs", Some("Tabs in a private window are never archived."))
        }
        HistoryView::Archived if panel.input.is_empty() => {
            says("No archived tabs", Some("Tabs you archive, or don’t use for a while, are listed here."))
        }
        HistoryView::Archived => says("No matching archived tabs", None),
    }
}
