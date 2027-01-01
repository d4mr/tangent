//! History is a page Tangent draws in a tab (`tangent://history`). What someone
//! searched for, picked and scrolled to belongs to the tab, and is there when
//! they come back to it. Chromium supplies the loaded visits for the current
//! generation and reconciles confirmed removals. Tabs that were archived are
//! marked on their visits, and can be listed alone.
use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};

use super::*;
use crate::host_event::HostEvent;
use crate::state::{ArmedVisit, HistoryEntry, HistoryView, TabKey, is_tangent_history_url};

/// The History page's accessible name, its heading, and its search field's
/// placeholder.
pub(crate) const HISTORY_PAGE_LABEL: &str = "Tangent History";
pub(crate) const HISTORY_LABEL: &str = "History";
pub(crate) const HISTORY_SEARCH_PLACEHOLDER: &str = "Search history…";
/// The button that loads the next older page of visits.
pub(crate) const HISTORY_SHOW_MORE: &str = "Show more";

/// One entry in the History page's list: a day heading or a visit row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryItem {
    Header {
        day: String,
        date: String,
    },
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
        Self {
            url: entry.url.clone(),
            archived,
            key,
        }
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
fn armed_index(page: &HistoryPage, state: &WindowState) -> Option<usize> {
    let armed = page.armed?;
    let last = state.history.len().checked_sub(1)?;
    let id = |entry| row_id(entry, page.view, state.history_midnight_unix_sec);
    Some(
        state
            .history
            .iter()
            .position(|entry| id(entry) == armed.id)
            .unwrap_or(armed.index.min(last)),
    )
}

/// What an empty page says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HistoryEmpty {
    pub title: &'static str,
    pub body: Option<&'static str>,
}

/// How far down a list someone scrolled, for when they come back to it. The
/// list on screen has the place itself and writes it here as it moves.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScrollPlace(pub Rc<Cell<f32>>);

/// Everything the History page shows, read from [`HistoryPanelState`] once
/// per frame for the Secant overlay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryProjection {
    pub input: String,
    /// Another one when `input` was set from outside the search field.
    pub field: u64,
    pub view: HistoryView,
    pub items: Vec<HistoryItem>,
    pub empty: HistoryEmpty,
    /// The host holds older visits: the list ends in "Show more".
    pub has_more: bool,
    pub loading: bool,
    /// The host adds new visits as they happen ([`HistoryPress::Follow`]).
    pub following: bool,
    pub generation: u64,
    pub scrolled: ScrollPlace,
    pub selecting: bool,
    pub selected: usize,
    pub confirm: Option<usize>,
}

/// A press, edit or key on the History page, routed back through
/// [`HistoryPanelState`]'s own paths.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryPress {
    Search(String),
    View(HistoryView),
    Select,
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
    /// Arm the row this far from the armed one.
    Arm(isize),
    /// Takes back the question, or else the picking.
    Escape,
}

/// One tab's History page. Selection is by [`HistoryTarget::key`]. The native
/// history service removes all visits to the same address, even when a result
/// appears on several days.
#[derive(Default)]
struct HistoryPage {
    input: String,
    field: u64,
    view: HistoryView,
    /// The row ↑↓ are on.
    armed: Option<ArmedVisit>,
    selecting: bool,
    selected: BTreeSet<String>,
    pending: BTreeSet<String>,
    scrolled: ScrollPlace,
}

impl HistoryPage {
    fn clear_selection(&mut self) {
        self.selecting = false;
        self.selected.clear();
        self.pending.clear();
    }
}

/// The History pages of one window's tabs. The window has one query at the
/// host and one list of results ([`WindowState::history`]): those of the tab
/// in `loaded`, which keeps them while another page shows.
pub(super) struct HistoryPanelState {
    /// Shared per-window state: which tab shows History, the history entries
    /// and the midnight boundary.
    state: Rc<RefCell<WindowState>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    pages: HashMap<TabKey, HistoryPage>,
    /// The tab whose History page this window showed in the last frame.
    shown: Option<TabKey>,
    /// The tab whose query the host answers.
    loaded: Option<TabKey>,
    /// What a command asked History to list, until its tab shows.
    asked: Option<HistoryView>,
    /// Counts the changes [`HistoryPage::field`] is told apart by.
    fields: u64,
    /// What the host was last told of the current query's list; each starts
    /// at its top.
    following: bool,
}

impl BrowserFrame {
    /// Show History in the tab the current space has it open in, or a new
    /// one, with the keyboard in its search field.
    pub(super) fn open_history(&mut self, view: HistoryView) {
        self.history_panel.ask(view);
        self.open_drawn_page("tangent://history", is_tangent_history_url);
    }
}

impl HistoryPanelState {
    pub(super) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Self {
        HistoryPanelState {
            state,
            bridge,
            pages: HashMap::new(),
            shown: None,
            loaded: None,
            asked: None,
            fields: 0,
            following: true,
        }
    }

    fn ask(&mut self, view: HistoryView) {
        self.asked = Some(view);
        // Whatever the last press here couldn't do can be tried again now.
        self.state.borrow_mut().host_notice = None;
    }

    /// Follows the tab that shows History, once per frame. True when what a
    /// command asked for shows now.
    pub(super) fn follow_tab(&mut self) -> bool {
        let shown = {
            let state = self.state.borrow();
            self.pages
                .retain(|key, _| state.tabs.iter().any(|tab| &tab.key == key));
            state.shown_history_tab().cloned()
        };
        if self
            .loaded
            .as_ref()
            .is_some_and(|key| !self.pages.contains_key(key))
        {
            self.loaded = None;
            self.bridge.emit(HostEvent::HistoryClosed);
        }
        let came = shown != self.shown;
        if came && self.shown.is_some() && self.shown == self.loaded {
            // Nobody sees the list. It catches up when they come back.
            self.follow(false);
        }
        self.shown = shown;
        let Some(key) = self.shown.clone() else {
            return false;
        };
        let asked = self.asked.take();
        let page = self.pages.entry(key).or_default();
        // An answer that was on its way can have been for a page that went.
        let mut stale = came && (self.loaded != self.shown || self.state.borrow().history_loading);
        if let Some(view) = asked {
            page.clear_selection();
            // History as it was left, unless it lists something else. What was
            // just archived is in the list however it was searched before.
            if page.view != view || view == HistoryView::Archived && !page.input.is_empty() {
                page.view = view;
                page.input.clear();
                self.fields += 1;
                page.field = self.fields;
                stale = true;
            }
        }
        if stale {
            self.query();
        }
        asked.is_some()
    }

    /// The page in the shown tab, once the host has been asked for its list.
    fn page(&self) -> Option<&HistoryPage> {
        let key = self.shown.as_ref().filter(|_| self.shown == self.loaded)?;
        self.pages.get(key)
    }

    fn page_mut(&mut self) -> Option<&mut HistoryPage> {
        let key = self.shown.as_ref().filter(|_| self.shown == self.loaded)?;
        self.pages.get_mut(key)
    }

    fn search_changed(&mut self, text: String) {
        let Some(page) = self.page_mut().filter(|page| page.input != text) else {
            return;
        };
        page.input = text;
        page.clear_selection();
        self.query();
    }

    fn show(&mut self, view: HistoryView) {
        let Some(page) = self.page_mut().filter(|page| page.view != view) else {
            return;
        };
        page.view = view;
        page.clear_selection();
        self.query();
    }

    fn view(&self) -> HistoryView {
        self.page().map_or(HistoryView::All, |page| page.view)
    }

    /// Those of `keys` that are still listed: another window, or the page
    /// opening again, can take a row away meanwhile.
    fn listed(&self, keys: &BTreeSet<String>) -> BTreeSet<String> {
        if keys.is_empty() {
            return BTreeSet::new();
        }
        let view = self.view();
        let state = self.state.borrow();
        state
            .history
            .iter()
            .map(|entry| HistoryTarget::of(entry, view).key)
            .filter(|key| keys.contains(key))
            .collect()
    }

    /// Ask the host for the shown page's results, from their top; any earlier
    /// query's are now stale.
    fn query(&mut self) {
        let Some(target) = self.shown.clone() else {
            return;
        };
        let Some(page) = self.pages.get_mut(&target) else {
            return;
        };
        page.armed = None;
        page.scrolled = ScrollPlace::default();
        let (text, archived) = (page.input.clone(), page.view == HistoryView::Archived);
        self.following = true;
        self.loaded = Some(target.clone());
        let generation = self.state.borrow_mut().next_history_query();
        self.bridge.emit(HostEvent::HistoryQuery {
            target,
            text,
            generation,
            more: false,
            archived,
        });
    }

    /// Ask the host for the next older page of the current query. It answers
    /// with the whole loaded window under the same generation, so what is
    /// shown stays put until then.
    fn show_more(&self) {
        let (Some(target), Some(page)) = (self.shown.clone(), self.page()) else {
            return;
        };
        let (generation, has_more) = {
            let state = self.state.borrow();
            (
                state.history_query_generation,
                state.history_has_more && !state.history_loading,
            )
        };
        if has_more {
            self.state.borrow_mut().history_loading = true;
            self.bridge.emit(HostEvent::HistoryQuery {
                target,
                text: page.input.clone(),
                generation,
                more: true,
                archived: page.view == HistoryView::Archived,
            });
        }
    }

    /// Tell the host whether the list is at its top, once per change.
    fn follow(&mut self, following: bool) {
        if std::mem::replace(&mut self.following, following) != following {
            let generation = self.state.borrow().history_query_generation;
            self.bridge.emit(HostEvent::HistoryFollow {
                generation,
                following,
            });
        }
    }

    /// Arm the row `step` away from the armed one; before the first is none.
    fn arm(&mut self, step: isize) {
        let shared = self.state.clone();
        let state = shared.borrow();
        let Some(page) = self.page_mut() else {
            return;
        };
        let next = match armed_index(page, &state) {
            Some(index) => index.checked_add_signed(step),
            None => (step > 0).then_some(0),
        };
        page.armed = next.and_then(|index| {
            let index = index.min(state.history.len().checked_sub(1)?);
            let id = row_id(
                &state.history[index],
                page.view,
                state.history_midnight_unix_sec,
            );
            Some(ArmedVisit { id, index })
        });
    }

    /// Open the armed row (the first when none is armed).
    fn open_armed(&mut self) {
        let target = {
            let s = self.state.borrow();
            self.page().and_then(|p| {
                s.history
                    .get(armed_index(p, &s).unwrap_or(0))
                    .map(|e| HistoryTarget::of(e, p.view))
            })
        };
        if let Some(target) = target {
            self.history_from_chrome(HistoryPress::Open(target));
        }
    }

    /// Everything the History page shows, while a tab shows it.
    pub(crate) fn projection(&self) -> Option<HistoryProjection> {
        let page = self.page()?;
        let selected = self.listed(&page.selected);
        let pending = self.listed(&page.pending).len();
        let state = self.state.borrow();
        let history = &state.history;
        let mut items = Vec::with_capacity(history.len());
        let mut last_date = String::new();
        let icons: std::collections::HashMap<_, _> = state
            .tabs
            .iter()
            .filter_map(|tab| Some((tab.url.as_str(), tab.favicon_png.as_ref()?)))
            .collect();
        let armed = armed_index(page, &state);
        for (ix, entry) in history.iter().enumerate() {
            let (day, date, time) = super::library::history_labels(
                entry.visit_time_unix_sec,
                state.history_midnight_unix_sec,
            );
            if date != last_date {
                last_date = date.clone();
                items.push(HistoryItem::Header { day, date });
            }
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            let target = HistoryTarget::of(entry, page.view);
            items.push(HistoryItem::Row {
                id: row_id(entry, page.view, state.history_midnight_unix_sec),
                title,
                host: entry.host.clone(),
                icon: icons.get(entry.url.as_str()).copied().cloned(),
                time,
                // Where only archived tabs are listed, the time is this one.
                archived: entry
                    .archived
                    .as_ref()
                    .filter(|_| page.view == HistoryView::All)
                    .map(|mark| {
                        super::library::archived_label(mark.unix_sec, entry.visit_time_unix_sec)
                    }),
                checked: selected.contains(&target.key),
                target,
                armed: armed == Some(ix),
            });
        }
        Some(HistoryProjection {
            input: page.input.clone(),
            field: page.field,
            view: page.view,
            items,
            empty: empty(page, &state),
            has_more: state.history_has_more,
            generation: state.history_query_generation,
            loading: state.history_loading,
            following: self.following,
            scrolled: page.scrolled.clone(),
            selecting: page.selecting,
            selected: selected.len(),
            confirm: (pending > 0).then_some(pending),
        })
    }

    /// One press, edit or key on the History page.
    pub(crate) fn history_from_chrome(&mut self, press: HistoryPress) {
        let asking = match self.page() {
            Some(page) => !self.listed(&page.pending).is_empty(),
            None => return,
        };
        if asking
            && !matches!(
                press,
                HistoryPress::Confirm
                    | HistoryPress::Cancel
                    | HistoryPress::Escape
                    | HistoryPress::Search(_)
                    | HistoryPress::Follow(_)
            )
        {
            return;
        }
        let view = self.view();
        match press {
            HistoryPress::Search(text) => return self.search_changed(text),
            HistoryPress::View(view) => return self.show(view),
            HistoryPress::OpenArmed => return self.open_armed(),
            HistoryPress::ShowMore => return self.show_more(),
            HistoryPress::Follow(following) => return self.follow(following),
            HistoryPress::Arm(step) => return self.arm(step),
            HistoryPress::Open(HistoryTarget { url, archived, .. })
                if !self.page().is_some_and(|page| page.selecting) =>
            {
                return self.bridge.emit(HostEvent::HistoryOpen { url, archived });
            }
            HistoryPress::Confirm => {
                let keys: Vec<String> = self
                    .page()
                    .map(|page| self.listed(&page.pending))
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                if keys.is_empty() {
                    return;
                }
                let generation = self.state.borrow().history_query_generation;
                let (urls, tabs) = match view {
                    HistoryView::All => (keys, Vec::new()),
                    HistoryView::Archived => (Vec::new(), keys),
                };
                self.bridge.emit(HostEvent::HistoryDelete {
                    urls,
                    tabs,
                    generation,
                });
            }
            _ => {}
        }
        let all: BTreeSet<String> = if press == HistoryPress::ToggleAll {
            self.state
                .borrow()
                .history
                .iter()
                .map(|row| HistoryTarget::of(row, view).key)
                .collect()
        } else {
            BTreeSet::new()
        };
        let Some(page) = self.page_mut() else {
            return;
        };
        match press {
            HistoryPress::Select if !page.selecting => page.selecting = true,
            HistoryPress::Select | HistoryPress::Confirm => page.clear_selection(),
            HistoryPress::Open(HistoryTarget { key, .. }) if page.selecting => {
                if !page.selected.remove(&key) {
                    page.selected.insert(key);
                }
            }
            HistoryPress::ToggleAll => {
                page.selected = if page.selected == all {
                    BTreeSet::new()
                } else {
                    all
                }
            }
            HistoryPress::Delete(key) => page.pending = BTreeSet::from([key]),
            HistoryPress::RemoveSelected => page.pending.clone_from(&page.selected),
            HistoryPress::Cancel => page.pending.clear(),
            HistoryPress::Escape if asking => page.pending.clear(),
            HistoryPress::Escape => page.clear_selection(),
            _ => {}
        }
    }
}

fn empty(page: &HistoryPage, state: &WindowState) -> HistoryEmpty {
    let says = |title, body| HistoryEmpty { title, body };
    match page.view {
        HistoryView::All if page.input.is_empty() => says("No browsing history", None),
        HistoryView::All => says("No matching history", None),
        HistoryView::Archived if state.history_archive_unreadable => says(
            "Archived tabs can’t be shown",
            Some("Tangent can’t read the list right now. Unused tabs stay open meanwhile."),
        ),
        HistoryView::Archived if state.seal.refuses_durable() => says(
            "No archived tabs",
            Some("Tabs in a private window are never archived."),
        ),
        HistoryView::Archived if page.input.is_empty() => says(
            "No archived tabs",
            Some("Tabs you archive, or don’t use for a while, are listed here."),
        ),
        HistoryView::Archived => says("No matching archived tabs", None),
    }
}
