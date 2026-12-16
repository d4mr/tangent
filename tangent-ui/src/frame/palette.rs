//! Command palette: open/close lifecycle, suggestions, commands, rendering.
//!
//! [`PaletteState`] owns the mode/query/selection state and its own entry
//! ([`anim::Presence`]); the Secant command bar owns the editing. Host omnibox
//! suggestions stay in the shared [`WindowState`] — the host pushes them via
//! `tangent_gpui_window_set_palette_suggestions`. The frame holds the state,
//! delegates open/close, and carries out the [`PaletteEvent`]s only the root
//! can run.

use super::*;
use crate::commands::Command;
use crate::host_event::{HostEvent, SplitSide};

use crate::state::VisibleTab;

/// A saved suggestion may have no live tab. Keep its durable identity
/// through filtering, keyboard arming, and activation.
#[derive(Clone)]
enum TabSuggestion {
    Open(crate::state::Tab),
    Saved(crate::state::SavedTab),
}

/// What the palette asks of the root, drained by
/// [`BrowserFrame::run_palette_events`].
pub(super) enum PaletteEvent {
    /// A command was chosen. The view has ALREADY closed itself —
    /// palette_closed must reach the host before any command that re-grabs
    /// key focus — and the root runs it through [`BrowserFrame::run_command`],
    /// the one executor the menu bar and the keyboard reach too.
    RunCommand(Command),
    /// A tab in another space was chosen. The view has closed; the root
    /// switches space through its one gateway (and its motion), then selects
    /// the tab, which the host queues behind the space.
    SwitchToTab {
        space: uuid::Uuid,
        target: crate::state::TabTarget,
    },
}

/// The command palette: a centered half-window modal with switch-to-tab
/// suggestions, host omnibox autocomplete, and command actions.
pub(super) struct PaletteState {
    /// Shared per-window state — read for tabs/account/url_text and the
    /// host-pushed `palette_suggestions`, which a new query clears.
    state: Rc<RefCell<WindowState>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// Which palette (if any) is open.
    mode: PaletteMode,
    /// The query, as the chrome's field last reported it.
    input: String,
    /// The row ↑↓ or the pointer armed; 0 = none picked ([`Self::armed`]).
    selection: usize,
    /// The panel's entry: it fades in rising [`anim::PANEL_RISE`]. A close is
    /// a cut, so this resets with it.
    presence: anim::Presence,
    /// What the root still has to carry out, in order.
    events: Vec<PaletteEvent>,
    /// How many times the palette has opened: a chrome drawing it starts
    /// its editing afresh on each opening.
    opened: u64,
}

impl BrowserFrame {
    /// Open the command palette. Delegate with the historical signature —
    /// `tangent_gpui_window_open_palette` (lib.rs) and the chrome's URL-bar /
    /// New Tab click paths all call through the frame.
    pub fn open_palette(&mut self, mode: PaletteMode) {
        if self.space_draft.borrow().is_presented() {
            return;
        }
        // Cmd+T on Landing focuses the page's inline affordance. The modal
        // palette remains closed, preserving the window-drag zones.
        if mode == PaletteMode::NewTab && self.state.borrow().empty_state {
            if self.palette.is_open() {
                self.palette.close();
            }
            self.landing_input.focus_fresh();
            return;
        }
        self.palette.open(mode);
    }

    /// Close the command palette. Delegate with the historical signature used
    /// by `tangent_gpui_window_close_palette` (lib.rs).
    pub fn close_palette(&mut self) {
        self.palette.close();
    }

    /// Carry out what the palette (and Landing's field, which picks the same
    /// rows) asked of the root, in the order it asked.
    pub(super) fn run_palette_events(&mut self) {
        let events: Vec<PaletteEvent> = self.palette.take_events().into_iter().chain(self.landing_input.take_events()).collect();
        for event in events {
            match event {
                // The palette, the menu bar and the keyboard share one executor.
                PaletteEvent::RunCommand(command) => self.run_command(command),
                PaletteEvent::SwitchToTab { space, target } => {
                    self.request_space_switch(space);
                    self.emit(HostEvent::TabSelected { target });
                }
            }
        }
    }
}

impl PaletteState {
    pub(super) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Self {
        PaletteState {
            state,
            bridge,
            mode: PaletteMode::Closed,
            input: String::new(),
            selection: 0,
            presence: anim::Presence::default(),
            events: Vec::new(),
            opened: 0,
        }
    }

    fn take_events(&mut self) -> Vec<PaletteEvent> {
        std::mem::take(&mut self.events)
    }

    /// The entry is still moving.
    pub(super) fn is_moving(&self) -> bool {
        self.presence.is_moving()
    }

    /// The query is now `value`: the one path every edit takes.
    fn input_changed(&mut self, value: String) {
        self.input = value.clone();
        self.selection = 0;
        // Drive host omnibox autocomplete (in "Split with…" too: a typed URL or
        // search opens as the trailing pane): the host runs its
        // AutocompleteController and pushes back suggestions
        // (WindowState.palette_suggestions).
        let generation = self.state.borrow_mut().next_palette_query();
        self.bridge.emit(HostEvent::PaletteQuery { input: value, generation });
    }

    pub(super) fn is_open(&self) -> bool {
        self.mode != PaletteMode::Closed
    }

    pub(super) fn mode(&self) -> PaletteMode {
        self.mode
    }

    pub(super) fn open(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.opened += 1;
        self.selection = 0;
        self.input = if mode == PaletteMode::Navigate {
            // Cmd-L and a URL-strip click edit the current address, just
            // like a native location field. Select-all keeps replacement
            // one keystroke away while preserving the visible URL.
            self.state.borrow().url_text.clone()
        } else {
            String::new()
        };
        self.state.borrow_mut().palette_suggestions.clear();
        self.presence.set(true);
    }

    /// Close the palette. Deliberately NOT idempotence-guarded: the host's
    /// `tangent_gpui_window_close_palette` has always received a
    /// palette_closed echo even when the palette was already closed
    /// (palette_closed → C++ StopPaletteAutocomplete; the deferred FIFO
    /// covers the reentrancy).
    pub(super) fn close(&mut self) {
        self.mode = PaletteMode::Closed;
        // ⎋ is a scissor cut: no exit animation.
        self.presence = anim::Presence::default();
        self.bridge.emit(HostEvent::PaletteClosed);
    }

    /// Open tabs matching the palette input, best-first. Prefix matches beat
    /// substring matches; title matches beat URL matches. Pure — recomputed at
    /// render and at submit.
    fn palette_tab_suggestions(&self, input: &str) -> Vec<TabSuggestion> {
        const MAX_SUGGESTIONS: usize = 5;
        let query = input.trim().to_lowercase();
        let state = self.state.borrow();
        let Some(active_space_id) = state.active_space_id else {
            return Vec::new();
        };
        if self.mode == PaletteMode::SplitWith {
            let matches = |title: &str, url: &str| {
                query.is_empty() || title.to_lowercase().contains(&query) || url.to_lowercase().contains(&query)
            };
            let open = state.split_partners().into_iter()
                .filter(|tab| matches(&tab.title, &tab.url)).cloned().map(TabSuggestion::Open);
            let saved = state.saved_split_partners().into_iter()
                .filter(|row| matches(&row.title, &row.url)).cloned().map(TabSuggestion::Saved);
            return open.chain(saved).collect();
        }
        let tabs = if query.is_empty() || (self.mode == PaletteMode::Navigate && input == state.url_text) {
            state.other_spaces_tabs(MAX_SUGGESTIONS)
        } else {
            tabs_matching(state.today_tabs(active_space_id), &query, MAX_SUGGESTIONS)
        };
        tabs.into_iter().map(TabSuggestion::Open).collect()
    }

    fn choose_tab(&mut self, tab: &TabSuggestion) {
        if self.mode == PaletteMode::SplitWith {
            let partner = match tab {
                TabSuggestion::Open(tab) => VisibleTab::Live(tab.key.clone()),
                TabSuggestion::Saved(row) => VisibleTab::Saved(row.key()),
            };
            let state = self.state.borrow();
            if let Some(anchor) = state.split_anchor_entry() {
                let event = match (&anchor, &partner) {
                    (VisibleTab::Live(_), VisibleTab::Live(target)) => Some(HostEvent::SplitCreate {
                        target: target.clone(), side: Some(SplitSide::Right), place_at_target: false,
                    }),
                    _ => state.sidebar_split_event(&anchor, &partner),
                };
                if let Some(event) = event {
                    self.bridge.emit(event);
                }
            }
        } else if let TabSuggestion::Open(tab) = tab {
            let target = tab.key.clone();
            if self.state.borrow().active_space_id == Some(tab.space_id) {
                self.bridge.emit(HostEvent::TabSelected { target });
            } else {
                self.events.push(PaletteEvent::SwitchToTab { space: tab.space_id, target });
            }
        }
        self.close();
    }

    fn submit(&mut self) {
        let (mode, input, selection) = (self.mode, self.input.clone(), self.armed());
        if input.is_empty() && selection == 0 {
            self.close();
            return;
        }
        // An armed row acts instead of navigating, as its click does.
        if selection > 0 && self.activate(selection) {
            return;
        }
        // "Split with…": typed text is a URL or a search for the trailing
        // pane, never a command.
        if mode == PaletteMode::SplitWith {
            self.split_open(input);
            return;
        }
        // A strong command match outranks search: "pip" runs Picture in
        // Picture, it doesn't Google pip.
        if let Some(command) = self.strong_command_match(&input) {
            self.run_command(command);
            return;
        }
        let target = match mode {
            PaletteMode::NewTab => "new_tab",
            _ => "active",
        };
        self.bridge.emit(HostEvent::Navigate { target, input });
        self.close();
    }

    /// Act on row `arm` (1-based, in `arming_counts`' visual order) as a
    /// click on it and Enter on it both do: a tab switches, a host
    /// suggestion loads its exact URL, a command runs. False when no row
    /// has that index.
    fn activate(&mut self, arm: usize) -> bool {
        let ((tabs, auto, _), ix, input) = (self.arming_counts(), arm - 1, self.input.clone());
        if ix < tabs {
            let Some(tab) = self.palette_tab_suggestions(&input).get(ix).cloned() else { return false };
            self.choose_tab(&tab);
        } else if ix < tabs + auto {
            let Some(url) = self.host_suggestions().get(ix - tabs).map(|sug| sug.url.clone()) else { return false };
            if self.mode == PaletteMode::SplitWith {
                self.split_open(url);
                return true;
            }
            let target = if self.mode == PaletteMode::NewTab { "new_tab" } else { "current" };
            self.bridge.emit(HostEvent::PaletteSuggestionChosen { url, target });
            self.close();
        } else if let Some(command) = self.filtered_commands(&input).into_iter().nth(ix - tabs - auto) {
            self.run_command(command);
        } else {
            return false;
        }
        true
    }

    /// A "strong" command match: the query is one of a command's own names
    /// (`PaletteEntry::names`). Strong matches outrank search — Enter runs the
    /// command instead of navigating (papercut: "pip" used to Google "pip") —
    /// and nothing weaker does, so everyday words still search.
    fn strong_command_match(&self, input: &str) -> Option<Command> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.offered_commands()
            .into_iter()
            .find(|command| command.strongly_matches(&q))
    }

    fn offered_commands(&self) -> Vec<Command> {
        if self.mode == PaletteMode::SplitWith {
            return Vec::new();
        }
        let state = self.state.borrow();
        // A split command is offered only where it would act.
        let (can_split, in_split) = (state.can_add_split(), state.split_shown().is_some());
        // Reset only when the panes are not already equal (the host's ratio).
        let pair = in_split && state.page_panes.count() == 2;
        let uneven = pair && state.page_panes.split_ratio.is_some_and(|ratio| (ratio - 0.5).abs() > 0.005);
        crate::commands::palette_commands(state.seal.refuses_durable())
            .into_iter()
            .filter(|command| match command {
                Command::AddSplitView => can_split,
                Command::SeparateSplit | Command::FocusOtherPane => in_split,
                Command::SwapSplitSides => pair,
                Command::ResetSplitRatio => uneven,
                _ => true,
            })
            .collect()
    }

    /// The host's autocomplete rows this mode shows.
    fn host_suggestions(&self) -> Vec<crate::state::PaletteSuggestion> {
        self.state.borrow().palette_suggestions.clone()
    }

    /// "Split with…" opens `input` (typed text or a suggestion's URL) in a
    /// new tab as the trailing pane of a split with the shown tab, in one
    /// host transaction. With no tab that can anchor a split, nothing opens.
    fn split_open(&mut self, input: String) {
        let anchor = self.state.borrow().split_anchor().map(|tab| tab.key.clone());
        if let (Some(target), false) = (anchor, input.trim().is_empty()) {
            self.bridge.emit(HostEvent::SplitOpenUrl { target, input, side: SplitSide::Right });
        }
        self.close();
    }

    /// Commands matching the query — the EXACT filter
    /// `render_palette_commands` renders, shared so the ↑↓ arming index and
    /// the rendered rows can never disagree.
    fn filtered_commands(&self, input: &str) -> Vec<Command> {
        let q = input.trim().to_lowercase();
        self.offered_commands()
            .into_iter()
            .filter(|command| {
                if *command == Command::About && !q.starts_with("ab") {
                    return false;
                }
                if *command == Command::SurfaceGallery && !(q.starts_with("surf") || q.starts_with("gall") || q.starts_with("promp")) {
                    return false;
                }
                // Keep diagnostics out of general navigation and toggle results.
                if *command == Command::ToggleFrameRateMonitor
                    && !["fp", "fr", "mon", "perf", "toggle f"].iter().any(|prefix| q.starts_with(prefix))
                {
                    return false;
                }
                if *command == Command::DevLab && !(q.starts_with("dev") || q.starts_with("ui ") || q.starts_with("lab") || q.starts_with("deb") || q.starts_with("play") || q.starts_with("insp")) {
                    return false;
                }
                command.matches(&q)
            })
            .collect()
    }

    /// Per-section armable row counts in visual order:
    /// (open-tab matches, host autocomplete, commands). Mirrors the render
    /// filters exactly so ↑↓ can never arm a row that is not on screen.
    fn arming_counts(&self) -> (usize, usize, usize) {
        (
            self.palette_tab_suggestions(&self.input).len(),
            self.host_suggestions().len(),
            self.filtered_commands(&self.input).len(),
        )
    }

    /// The row Enter acts on, which is the one that looks selected: the row
    /// the keyboard or pointer picked, else a command the query names
    /// outright, else the first. Nothing is armed for an empty list, or while
    /// ⌘L still holds the page's own address: Enter goes to that address.
    fn armed(&self) -> usize {
        let (tabs, auto, cmds) = self.arming_counts();
        let strong = self.strong_command_match(&self.input)
            .and_then(|command| self.filtered_commands(&self.input).iter().position(|c| *c == command));
        match self.selection {
            0 if self.mode == PaletteMode::Navigate && !self.input.is_empty() && self.input == self.state.borrow().url_text => 0,
            0 => strong.map_or(usize::from(tabs + auto + cmds > 0), |ix| tabs + auto + ix + 1),
            picked => picked,
        }
    }

    /// Close the palette, then hand the command to the root's one executor
    /// ([`PaletteEvent::RunCommand`]).
    fn run_command(&mut self, command: Command) {
        // Close FIRST so palette_closed is ordered before any command emitted
        // through the shared bridge FIFO.
        self.close();
        self.events.push(PaletteEvent::RunCommand(command));
    }

}

/// The tabs among `tabs` that `query` (trimmed, lowercase) finds, best
/// first: a title or address that starts with it, then a title holding it,
/// then an address holding it. The command bar's and Landing's one search.
pub(super) fn tabs_matching<'a>(tabs: impl Iterator<Item = &'a crate::state::Tab>, query: &str, limit: usize) -> Vec<crate::state::Tab> {
    let mut scored: Vec<(u8, &crate::state::Tab)> = tabs
        .filter_map(|tab| {
            let title = tab.title.to_lowercase();
            let url = tab.url.to_lowercase();
            // Strip the scheme so "you" matches "https://youtube.com".
            let host_path = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(&url);
            let score = if title.starts_with(query) || host_path.starts_with(query) {
                0
            } else if title.contains(query) {
                1
            } else if host_path.contains(query) {
                2
            } else {
                return None;
            };
            Some((score, tab))
        })
        .collect();
    scored.sort_by_key(|(score, _)| *score);
    scored.into_iter().map(|(_, tab)| tab.clone()).take(limit).collect()
}

/// An open tab's row: its title and favicon, and the space it lives in
/// when that is not the shown one.
pub(super) fn tab_row(tab: crate::state::Tab, spaces: &[crate::state::Space], active_space: Option<uuid::Uuid>) -> PaletteRowFact {
    PaletteRowFact {
        kind: PaletteRowKind::Tab,
        detail: spaces.iter().find(|space| Some(tab.space_id) != active_space && space.id == tab.space_id).map(|space| space.name.clone()),
        title: tab.title,
        shortcut: None,
        favicon: tab.favicon_png,
        glyph: None,
    }
}

/// A host autocomplete row: a search by its words, a page by its title
/// over its site.
pub(super) fn suggestion_row(sug: &crate::state::PaletteSuggestion) -> PaletteRowFact {
    use crate::state::PaletteSuggestionKind::*;
    let (kind, detail) = match sug.kind {
        Search => (PaletteRowKind::Search, None),
        History => (PaletteRowKind::History, Some(format_url(&sug.url))),
        Url => (PaletteRowKind::Url, Some(format_url(&sug.url))),
    };
    PaletteRowFact { kind, title: sug.title.clone(), detail, shortcut: None, favicon: None, glyph: None }
}

/// What a palette row is, for a chrome drawing it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaletteRowKind {
    Tab,
    Search,
    History,
    Url,
    Command,
}

/// One palette row as a chrome draws it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteRowFact {
    pub kind: PaletteRowKind,
    pub title: String,
    pub detail: Option<String>,
    pub shortcut: Option<String>,
    pub favicon: Option<crate::state::Png>,
    pub glyph: Option<secant_kit::chrome::Glyph>,
}

/// Every command's bespoke chrome glyph in the command bar.
pub(super) fn command_glyph(command: Command) -> secant_kit::chrome::Glyph {
    use secant_kit::chrome::Glyph;
    match command {
        Command::NewSpace => Glyph::SpaceNew,
        Command::ToggleSidebar | Command::ToggleUrlBarPlacement => Glyph::Sidebar,
        Command::CopyCurrentUrl => Glyph::Link,
        Command::History => Glyph::History,
        Command::Downloads => Glyph::Library,
        Command::NextTab => Glyph::TabNext,
        Command::PreviousTab => Glyph::TabPrevious,
        Command::ReopenClosedTab => Glyph::Undo,
        Command::SaveTab => Glyph::BookmarkAdd,
        Command::CloseTab => Glyph::Close,
        Command::FindInPage => Glyph::Search,
        Command::TranslatePage => Glyph::Translate,
        Command::Reload => Glyph::Reload,
        Command::Print => Glyph::Printer,
        Command::NewWindow => Glyph::WindowNew,
        Command::ZoomIn => Glyph::ZoomIn,
        Command::ZoomOut => Glyph::ZoomOut,
        Command::ActualSize => Glyph::ZoomActual,
        Command::DeveloperTools => Glyph::Code,
        Command::ToggleFrameRateMonitor => Glyph::Bolt,
        Command::PictureInPicture => Glyph::PictureInPicture,
        Command::Settings => Glyph::Cog,
        Command::SavedData(kind) => match kind {
            crate::commands::SavedData::Passwords => Glyph::Lock,
            crate::commands::SavedData::Addresses => Glyph::MapPin,
            crate::commands::SavedData::Payments => Glyph::Clipboard,
        },
        Command::Service(page) => match page {
            crate::commands::ServicePage::Account => Glyph::UserRound,
            crate::commands::ServicePage::Feedback => Glyph::Clipboard,
            crate::commands::ServicePage::Bug => Glyph::TriangleAlert,
            crate::commands::ServicePage::Feature => Glyph::Bolt,
        },
        Command::About => Glyph::Info,
        Command::SurfaceGallery => Glyph::Grid,
        Command::DevLab => Glyph::Sliders,
        Command::Extensions => Glyph::Puzzle,
        Command::ToggleWebKit => Glyph::Compass,
        Command::AddSplitView => Glyph::Split,
        Command::SeparateSplit => Glyph::SplitApart,
        Command::SwapSplitSides => Glyph::Swap,
        Command::FocusOtherPane => Glyph::SplitFocus,
        Command::ResetSplitRatio => Glyph::SplitEqual,
        Command::NewTab | Command::SelectTab(_) => Glyph::Tab,
        Command::OpenLocation => Glyph::Search,
        Command::FocusPrompts | Command::SelectSpace(_) => Glyph::Bolt,
    }
}

/// The open palette, as a chrome draws it: the rows in arming order and
/// the armed one (1-based, 0 for none).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaletteProjection {
    pub opened: u64,
    pub mode: PaletteMode,
    pub input: String,
    pub rows: Vec<PaletteRowFact>,
    pub armed: usize,
    /// The panel's entry, linear `0..=1`: the palette's presence (its bloom).
    pub arrival: f32,
}

/// The Secant command bar reads the palette here and acts through these paths.
impl PaletteState {
    pub(super) fn projection(&self) -> Option<PaletteProjection> {
        if !self.is_open() {
            return None;
        }
        let input = self.input.clone();
        let (spaces, active_space) = {
            let state = self.state.borrow();
            (state.presented_spaces(), state.active_space_id)
        };
        let mut rows: Vec<PaletteRowFact> = self.palette_tab_suggestions(&input).into_iter().map(|tab| match tab {
            TabSuggestion::Open(tab) => tab_row(tab, &spaces, active_space),
            TabSuggestion::Saved(row) => PaletteRowFact {
                kind: PaletteRowKind::Tab,
                detail: Some(if row.is_favorite { "Favorites" } else { "Saved" }.into()),
                favicon: self.state.borrow().saved_favicon(&row),
                title: row.title,
                shortcut: None,
                glyph: None,
            },
        }).collect();
        rows.extend(self.host_suggestions().iter().map(suggestion_row));
        let webkit_active = self.state.borrow().page_engine == crate::state::PageEngine::WebKit;
        rows.extend(self.filtered_commands(&input).into_iter().map(|command| {
            let row = crate::commands::row(command);
            let title = if command == Command::ToggleWebKit && webkit_active {
                String::from("Switch back to Chromium")
            } else {
                row.label_str().to_string()
            };
            PaletteRowFact {
                kind: PaletteRowKind::Command,
                title,
                detail: None,
                shortcut: row.key.map(crate::commands::Key::glyphs),
                favicon: None,
                glyph: Some(command_glyph(command)),
            }
        }));
        Some(PaletteProjection { opened: self.opened, mode: self.mode, input, rows, armed: self.armed(), arrival: self.presence.progress() })
    }

    /// The chrome's query is now `value`.
    pub(super) fn input_from_chrome(&mut self, value: String) {
        if self.is_open() && value != self.input {
            self.input_changed(value);
        }
    }

    /// The chrome armed row `arm` (1-based), as the pointer or ↑↓ do here.
    pub(super) fn arm_from_chrome(&mut self, arm: usize) {
        if self.is_open() && self.selection != arm {
            self.selection = arm;
        }
    }

    /// Enter in the chrome's field.
    pub(super) fn submit_from_chrome(&mut self) {
        if self.is_open() {
            self.submit();
        }
    }

    /// The chrome's row `arm` (1-based) was pressed.
    pub(super) fn activate_from_chrome(&mut self, arm: usize) {
        if self.is_open() && arm > 0 {
            self.activate(arm);
        }
    }
}
