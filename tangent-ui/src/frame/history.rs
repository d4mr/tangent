//! History browse panel.
//!
//! [`HistoryPanelState`] owns the open/search/selection state and its entry
//! and exit, an [`anim::Presence`] (docs/motion.md): it rises in, and on close
//! falls back out, faster, while input has already gone back to the page.
//! History DATA (the entry list and the host-pushed midnight boundary) stays
//! in the shared [`WindowState`], where the host pushes query results via
//! `tangent_gpui_window_set_history`. The Secant panel draws
//! [`HistoryPanelState::projection`] and sends its presses back through
//! [`HistoryPanelState::history_from_chrome`].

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
    Header(String),
    Row {
        /// 1-based arming index matching `HistoryPanel::selection`.
        arm: usize,
        url: String,
        title: String,
        host: String,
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
}

/// A press, edit or key on the Secant History panel, routed back through
/// [`HistoryPanelState`]'s own paths.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HistoryPress {
    Search(String),
    Arm(usize),
    Open(String),
    OpenArmed,
    Delete(String),
    ShowMore,
    Key(String),
    Close,
}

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
}

impl BrowserFrame {
    /// Open the History browse panel. One-line delegate so the palette
    /// command (`palette.rs`) keeps calling through the frame.
    pub(super) fn open_history_panel(&mut self) {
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
        self.query(text);
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Open the panel: seed empty search state, grab keys (the host runs the
    /// initial query on history_opened), and rise in.
    pub(super) fn open(&mut self) {
        self.opened += 1;
        self.panel = Some(HistoryPanel {
            input: String::new(),
            selection: 0,
        });
        self.presence.set(true);
        self.query(String::new());
    }

    /// Close the panel and release keys back to the page.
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
            (state.history_query_generation, state.history_has_more)
        };
        if has_more {
            self.bridge.emit(HostEvent::HistoryQuery { text: panel.input.clone(), generation, more: true });
        }
    }

    /// Open the armed row (the first when none is armed) and close.
    fn open_armed(&mut self) {
        let target = {
            let s = self.state.borrow();
            self.panel
                .as_ref()
                .and_then(|p| s.history.get(p.selection.max(1) - 1).map(|e| e.url.clone()))
        };
        if let Some(url) = target {
            self.bridge.emit(HostEvent::HistoryOpen { url });
            self.close();
        }
    }

    fn history_key(&mut self, key: &str) {
        match key {
            "escape" => {
                self.close();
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
        let (history, midnight, has_more) = {
            let s = self.state.borrow();
            (s.history.clone(), s.history_midnight_unix_sec, s.history_has_more)
        };
        let selection = panel.selection;
        let mut items = Vec::new();
        let mut last_bucket: i64 = -999;
        for (ix, entry) in history.iter().enumerate() {
            let v = entry.visit_time_unix_sec;
            let bucket = if midnight == 0 || v >= midnight {
                0
            } else {
                1 + ((midnight - v - 1) / 86400)
            };
            if bucket != last_bucket {
                last_bucket = bucket;
                let label = match bucket {
                    0 => "Today".to_string(),
                    1 => "Yesterday".to_string(),
                    n => format!("{n} days ago"),
                };
                items.push(HistoryItem::Header(label));
            }
            let armed = selection == ix + 1 || (selection == 0 && ix == 0);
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
                armed,
            });
        }
        Some(HistoryProjection {
            opened: self.opened,
            interactive: self.presence.is_open(),
            visibility: self.presence.visibility(),
            input: panel.input.clone(),
            items,
            has_more,
        })
    }

    /// One press, edit or key on the Secant History panel.
    pub(crate) fn history_from_chrome(&mut self, press: HistoryPress) {
        match press {
            HistoryPress::Search(text) => self.search_changed(text),
            HistoryPress::Arm(arm) => {
                if let Some(panel) = self.panel.as_mut()
                    && panel.selection != arm
                {
                    panel.selection = arm;
                }
            }
            HistoryPress::Open(url) => {
                self.bridge.emit(HostEvent::HistoryOpen { url });
                self.close();
            }
            HistoryPress::OpenArmed => self.open_armed(),
            HistoryPress::Delete(url) => {
                self.bridge.emit(HostEvent::HistoryDelete { url });
            }
            HistoryPress::ShowMore => self.show_more(),
            HistoryPress::Key(key) => self.history_key(&key),
            HistoryPress::Close => self.close(),
        }
    }

}
