//! History is a full-window Secant page. Chromium supplies the loaded
//! visits for the current generation and reconciles confirmed removals.
use std::collections::BTreeSet;

use super::*;
use super::anim;
use crate::host_event::HostEvent;
use crate::state::HistoryPanel;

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
        /// 1-based arming index matching `HistoryPanel::selection`.
        arm: usize,
        url: String,
        title: String,
        host: String,
        time: String,
        icon: Option<crate::state::Png>,
        checked: bool,
        armed: bool,
    },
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
    pub items: Vec<HistoryItem>,
    /// The host holds older visits: the list ends in "Show more".
    pub has_more: bool,
    pub loading: bool,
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
    Select,
    Toggle(String),
    ToggleAll,
    RemoveSelected,
    Confirm,
    Cancel,
    Open(String),
    OpenArmed,
    Delete(String),
    ShowMore,
    Key(String),
    Close,
}

/// Selection is by URL. The native history service removes all visits
/// to the same address, even when a result appears on several days.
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
    selecting: bool,
    selected: BTreeSet<String>,
    pending: BTreeSet<String>,
}

impl BrowserFrame {
    /// Open the History browse panel. One-line delegate so the palette
    /// command (`palette.rs`) keeps calling through the frame.
    pub(super) fn open_history_panel(&mut self) {
        self.close_transient_ui();
        self.history_panel.open();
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
        panel.selection = 0;
        self.clear_selection();
        self.query(text);
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Start a fresh search on each visit to the page.
    pub(super) fn open(&mut self) {
        self.opened += 1;
        self.clear_selection();
        self.panel = Some(HistoryPanel {
            input: String::new(),
            selection: 0,
        });
        self.presence.set(true);
        self.query(String::new());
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

    /// Silent close for a FOREIGN displacement (`open_library` displaces the
    /// history panel, and historically that displacement emitted nothing —
    /// the downloads panel takes over the host's key grab). Called by the
    /// root's `open_library` delegate.
    pub(super) fn force_close(&mut self) {
        if !self.presence.is_open() {
            return;
        }
        self.presence.set(false);
    }

    /// Ask the host for `text`'s results; any earlier query's are now stale.
    fn query(&self, text: String) {
        let generation = self.state.borrow_mut().next_history_query();
        self.bridge
            .emit(HostEvent::HistoryQuery { text, generation, more: false });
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
            self.bridge.emit(HostEvent::HistoryQuery { text: panel.input.clone(), generation, more: true });
        }
    }

    /// Open the armed row (the first when none is armed) and close.
    fn open_armed(&mut self) {
        let target = {
            let s = self.state.borrow();
            self.panel
                .as_ref()
                .and_then(|p| s.history.get(p.selection.min(s.history.len()).max(1) - 1).map(|e| e.url.clone()))
        };
        if let Some(url) = target {
            self.history_from_chrome(HistoryPress::Open(url));
        }
    }

    fn history_key(&mut self, key: &str) {
        match key {
            "escape" => {
                if !self.pending.is_empty() {
                    self.pending.clear();
                } else if self.selecting {
                    self.clear_selection();
                } else {
                    self.close();
                }
                return;
            }
            "down" => {
                let n = self.state.borrow().history.len();
                if let Some(p) = self.panel.as_mut() {
                    p.selection = (p.selection + 1).min(n);
                }
            }
            "up" => {
                if let Some(p) = self.panel.as_mut() {
                    p.selection = p.selection.saturating_sub(1);
                }
            }
            _ => return,
        }
    }

    /// Everything the Secant History panel shows while mounted.
    pub(crate) fn projection(&self) -> Option<HistoryProjection> {
        let panel = self.panel.as_ref().filter(|_| self.presence.is_mounted())?;
        let state = self.state.borrow();
        let history = &state.history;
        let mut items = Vec::with_capacity(history.len());
        let mut last_date = String::new();
        let icons: std::collections::HashMap<_, _> = state.tabs.iter()
            .filter_map(|tab| Some((tab.url.as_str(), tab.favicon_png.as_ref()?))).collect();
        for (ix, entry) in history.iter().enumerate() {
            let (day, date, time) = super::library::history_labels(entry.visit_time_unix_sec, state.history_midnight_unix_sec);
            if date != last_date {
                last_date = date.clone();
                items.push(HistoryItem::Header { day, date });
            }
            let armed = panel.selection.min(history.len()) == ix + 1;
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            items.push(HistoryItem::Row {
                arm: ix + 1,
                url: entry.url.clone(),
                title,
                host: entry.host.clone(),
                icon: icons.get(entry.url.as_str()).copied().cloned(),
                time,
                checked: self.selected.contains(&entry.url),
                armed,
            });
        }
        Some(HistoryProjection {
            opened: self.opened,
            interactive: self.presence.is_open(),
            visibility: self.presence.visibility(),
            input: panel.input.clone(),
            items,
            has_more: state.history_has_more,
            generation: state.history_query_generation,
            loading: state.history_loading,
            selecting: self.selecting,
            selected: self.selected.len(),
            confirm: (!self.pending.is_empty()).then_some(self.pending.len()),
        })
    }

    /// One press, edit or key on the Secant History panel.
    pub(crate) fn history_from_chrome(&mut self, press: HistoryPress) {
        if !self.is_open() {
            return;
        }
        if !self.pending.is_empty() && !matches!(press, HistoryPress::Confirm | HistoryPress::Cancel |
            HistoryPress::Close | HistoryPress::Key(_) | HistoryPress::Search(_)) {
            return;
        }
        match press {
            HistoryPress::Search(text) => self.search_changed(text),
            HistoryPress::Select => {
                if self.selecting {
                    self.clear_selection();
                } else {
                    self.selecting = true;
                }
            }
            HistoryPress::Toggle(url) if self.selecting => {
                if !self.selected.remove(&url) {
                    self.selected.insert(url);
                }
            }
            HistoryPress::Toggle(_) => {}
            HistoryPress::ToggleAll => {
                let all = self.state.borrow().history.iter().map(|row| row.url.clone()).collect();
                self.selected = if self.selected == all { BTreeSet::new() } else { all };
            }
            HistoryPress::Open(url) if self.selecting => self.history_from_chrome(HistoryPress::Toggle(url)),
            HistoryPress::Open(url) => {
                self.bridge.emit(HostEvent::HistoryOpen { url });
                self.close();
            }
            HistoryPress::OpenArmed => self.open_armed(),
            HistoryPress::Delete(url) => self.pending = BTreeSet::from([url]),
            HistoryPress::RemoveSelected => self.pending.clone_from(&self.selected),
            HistoryPress::Cancel => self.pending.clear(),
            HistoryPress::Confirm => {
                let state = self.state.borrow();
                if self.pending.is_empty() || !self.pending.iter().all(|url| state.history.iter().any(|row| &row.url == url)) {
                    return;
                }
                let generation = state.history_query_generation;
                drop(state);
                let urls = std::mem::take(&mut self.pending).into_iter().collect();
                self.clear_selection();
                self.bridge.emit(HostEvent::HistoryDelete { urls, generation });
            }
            HistoryPress::ShowMore => self.show_more(),
            HistoryPress::Key(key) => self.history_key(&key),
            HistoryPress::Close => self.close(),
        }
    }
}
