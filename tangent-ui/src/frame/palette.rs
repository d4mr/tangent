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
        let events: Vec<PaletteEvent> = self
            .palette
            .take_events()
            .into_iter()
            .chain(self.landing_input.take_events())
            .collect();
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
        self.bridge.emit(HostEvent::PaletteQuery {
            input: value,
            generation,
        });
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
                query.is_empty()
                    || title.to_lowercase().contains(&query)
                    || url.to_lowercase().contains(&query)
            };
            let open = state
                .split_partners()
                .into_iter()
                .filter(|tab| matches(&tab.title, &tab.url))
                .cloned()
                .map(TabSuggestion::Open);
            let saved = state
                .saved_split_partners()
                .into_iter()
                .filter(|row| matches(&row.title, &row.url))
                .cloned()
                .map(TabSuggestion::Saved);
            return open.chain(saved).collect();
        }
        let tabs = if query.is_empty()
            || (self.mode == PaletteMode::Navigate && input == state.url_text)
        {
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
                    (VisibleTab::Live(_), VisibleTab::Live(target)) => {
                        Some(HostEvent::SplitCreate {
                            target: target.clone(),
                            side: Some(SplitSide::Right),
                            place_at_target: false,
                        })
                    }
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
                self.events.push(PaletteEvent::SwitchToTab {
                    space: tab.space_id,
                    target,
                });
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
        let target = match mode {
            PaletteMode::NewTab => "new_tab",
            _ => "active",
        };
        self.bridge.emit(HostEvent::Navigate { target, input });
        self.close();
    }

    /// Act on row `arm` (1-based, in [`Self::found`]'s order) as a click on
    /// it and Enter on it both do: a tab switches, a host suggestion loads
    /// its exact URL, a command runs. False when no row has that index.
    fn activate(&mut self, arm: usize) -> bool {
        match self.found().rows.into_iter().nth(arm - 1) {
            Some(Found::Tab(tab)) => self.choose_tab(&tab),
            Some(Found::Suggestion(sug)) if self.mode == PaletteMode::SplitWith => {
                self.split_open(sug.url)
            }
            Some(Found::Suggestion(sug)) => {
                let target = if self.mode == PaletteMode::NewTab {
                    "new_tab"
                } else {
                    "current"
                };
                self.bridge.emit(HostEvent::PaletteSuggestionChosen {
                    url: sug.url,
                    target,
                });
                self.close();
            }
            Some(Found::Command(command)) => self.run_command(command),
            None => return false,
        }
        true
    }

    /// What the query finds, in the order the bar shows it: the one list
    /// that is drawn, armed by ↑↓ and acted on.
    fn found(&self) -> crate::commands::Arranged<Found> {
        let query = self.input.trim().to_lowercase();
        let tabs = self.palette_tab_suggestions(&self.input);
        let mut pages = pages(
            tabs,
            self.host_suggestions(),
            &query,
            |tab| match tab {
                TabSuggestion::Open(tab) => {
                    self.mode == PaletteMode::SplitWith || tab_fit(tab, &query) < TabFit::Inside
                }
                TabSuggestion::Saved(_) => true,
            },
            Found::Tab,
            Found::Suggestion,
        );
        // An untouched address asks nothing yet: its rows keep their order.
        if self.input == self.state.borrow().url_text {
            pages.fitting.append(&mut pages.loose);
        }
        let mut found = crate::commands::arrange(pages, self.ranked_commands(), Found::Command);
        found.leads |= query.is_empty() && !found.rows.is_empty();
        found
    }

    fn ranked_commands(&self) -> crate::commands::Ranked {
        if self.mode == PaletteMode::SplitWith {
            return crate::commands::Ranked::default();
        }
        found_commands(&self.state.borrow(), &self.input.trim().to_lowercase())
    }

    /// The host's autocomplete rows this mode shows.
    fn host_suggestions(&self) -> Vec<crate::state::PaletteSuggestion> {
        self.state.borrow().palette_suggestions.clone()
    }

    /// "Split with…" opens `input` (typed text or a suggestion's URL) in a
    /// new tab as the trailing pane of a split with the shown tab, in one
    /// host transaction. With no tab that can anchor a split, nothing opens.
    fn split_open(&mut self, input: String) {
        let anchor = self
            .state
            .borrow()
            .split_anchor()
            .map(|tab| tab.key.clone());
        if let (Some(target), false) = (anchor, input.trim().is_empty()) {
            self.bridge.emit(HostEvent::SplitOpenUrl {
                target,
                input,
                side: SplitSide::Right,
            });
        }
        self.close();
    }

    /// The row Enter acts on, which is the one that looks selected: the row
    /// the keyboard or pointer picked, else the first. Nothing is armed for
    /// an empty list, while ⌘L still holds the page's own address (Enter
    /// goes to that address), or while the query is only on its way to a
    /// command: Enter then takes the words as typed.
    fn armed(&self) -> usize {
        match self.selection {
            0 if self.mode == PaletteMode::Navigate
                && !self.input.is_empty()
                && self.input == self.state.borrow().url_text =>
            {
                0
            }
            0 => usize::from(self.found().leads),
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

/// One thing the command bar's query found.
enum Found {
    Tab(TabSuggestion),
    Suggestion(crate::state::PaletteSuggestion),
    Command(Command),
}

/// The commands `query` (trimmed, lowercase) finds in a window as it is
/// now: the command bar's and Landing's one search. A command is offered
/// only where it would act.
pub(super) fn found_commands(state: &WindowState, query: &str) -> crate::commands::Ranked {
    let starts = |prefixes: &[&str]| prefixes.iter().any(|prefix| query.starts_with(prefix));
    let offered = crate::commands::palette_commands(state.seal.refuses_durable())
        .into_iter()
        .filter(|command| command.acts_in(state))
        .filter(|command| match command {
            // Keep diagnostics out of general navigation and toggle results.
            Command::SurfaceGallery => starts(&["surf", "gall", "promp"]),
            Command::ToggleFrameRateMonitor => starts(&["fp", "fr", "mon", "perf", "toggle f"]),
            Command::DevLab => starts(&["dev", "ui ", "lab", "deb", "play", "insp"]),
            // Before anything is typed, Settings stands for all its pages.
            Command::SettingsPage(_) => !query.is_empty(),
            _ => true,
        })
        .collect();
    crate::commands::rank(offered, query)
}

/// How well a query fits an open tab, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TabFit {
    /// The title or the site starts with it.
    Starts,
    /// A word of the title or a part of the site's name does.
    Word,
    /// It is only somewhere inside the title or the address.
    Inside,
    None,
}

/// How well `query` (trimmed, lowercase) fits `tab`.
pub(super) fn tab_fit(tab: &crate::state::Tab, query: &str) -> TabFit {
    let (title, url) = (tab.title.to_lowercase(), tab.url.to_lowercase());
    // Strip the scheme and "www." so "you" finds "https://www.youtube.com".
    let address = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(&url);
    let address = address.strip_prefix("www.").unwrap_or(address);
    let host = address.split(['/', '?', '#']).next().unwrap_or(address);
    // Without its ending: "com" is no part of a site's name.
    let host = host.rsplit_once('.').map_or(host, |(name, _)| name);
    if title.starts_with(query) || address.starts_with(query) {
        TabFit::Starts
    } else if crate::commands::begins_a_word(&title, query)
        || crate::commands::begins_a_word(host, query)
    {
        TabFit::Word
    } else if title.contains(query) || address.contains(query) {
        TabFit::Inside
    } else {
        TabFit::None
    }
}

/// The tabs among `tabs` that `query` (trimmed, lowercase) finds, best
/// first: the command bar's and Landing's one search.
pub(super) fn tabs_matching<'a>(
    tabs: impl Iterator<Item = &'a crate::state::Tab>,
    query: &str,
    limit: usize,
) -> Vec<crate::state::Tab> {
    let mut found: Vec<_> = tabs
        .map(|tab| (tab_fit(tab, query), tab))
        .filter(|(fit, _)| *fit != TabFit::None)
        .collect();
    found.sort_by_key(|(fit, _)| *fit);
    found
        .into_iter()
        .map(|(_, tab)| tab.clone())
        .take(limit)
        .collect()
}

/// Tabs, then the host's answers, sorted by whether `query` (trimmed,
/// lowercase) fits them. The host answers a word like "about" with its own
/// internal pages: those fit only an address being typed.
pub(super) fn pages<Tab, T>(
    tabs: Vec<Tab>,
    suggestions: Vec<crate::state::PaletteSuggestion>,
    query: &str,
    fits: impl Fn(&Tab) -> bool,
    tab: impl Fn(Tab) -> T,
    suggestion: impl Fn(crate::state::PaletteSuggestion) -> T,
) -> crate::commands::Pages<T> {
    let (fitting, loose): (Vec<_>, Vec<_>) = tabs.into_iter().partition(fits);
    let (answers, internal): (Vec<_>, Vec<_>) = suggestions.into_iter().partition(|sug| {
        sug.kind != crate::state::PaletteSuggestionKind::Url
            || !sug.url.starts_with("chrome://")
            || sug.url.starts_with(query)
            || query.contains(':')
    });
    crate::commands::Pages {
        fitting: fitting
            .into_iter()
            .map(&tab)
            .chain(answers.into_iter().map(&suggestion))
            .collect(),
        loose: loose
            .into_iter()
            .map(&tab)
            .chain(internal.into_iter().map(&suggestion))
            .collect(),
    }
}

/// An open tab's row: its title and favicon, and the space it lives in
/// when that is not the shown one.
pub(super) fn tab_row(
    tab: crate::state::Tab,
    spaces: &[crate::state::Space],
    active_space: Option<uuid::Uuid>,
) -> PaletteRowFact {
    PaletteRowFact {
        kind: PaletteRowKind::Tab,
        detail: spaces
            .iter()
            .find(|space| Some(tab.space_id) != active_space && space.id == tab.space_id)
            .map(|space| space.name.clone()),
        title: tab.title,
        words: Some(crate::state::shown_address(&tab.url)),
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
    PaletteRowFact {
        kind,
        title: sug.title.clone(),
        words: Some(match sug.kind {
            Search => sug.title.clone(),
            History | Url => crate::state::shown_address(&sug.url),
        }),
        detail,
        shortcut: None,
        favicon: None,
        glyph: None,
    }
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
    /// What the field holds once the row is taken over to edit: its search
    /// or its address. None for a command.
    pub words: Option<String>,
    pub detail: Option<String>,
    pub shortcut: Option<String>,
    pub favicon: Option<crate::state::Png>,
    pub glyph: Option<secant_kit::chrome::Glyph>,
}

pub(super) fn command_row(command: Command, webkit_active: bool) -> PaletteRowFact {
    let row = crate::commands::row(command);
    let title = if command == Command::ToggleWebKit && webkit_active {
        String::from("Switch back to Chromium")
    } else {
        row.label_str().to_string()
    };
    PaletteRowFact {
        kind: PaletteRowKind::Command,
        title,
        words: None,
        detail: None,
        shortcut: row.key.map(crate::commands::Key::glyphs),
        favicon: None,
        glyph: Some(command_glyph(command)),
    }
}

/// Every command's bespoke chrome glyph in the command bar.
pub(super) fn command_glyph(command: Command) -> secant_kit::chrome::Glyph {
    use secant_kit::chrome::Glyph;
    match command {
        Command::NewSpace => Glyph::SpaceNew,
        Command::ToggleSidebar | Command::ToggleUrlBarPlacement => Glyph::Sidebar,
        Command::CopyCurrentUrl => Glyph::Link,
        Command::History | Command::ArchivedHistory => Glyph::History,
        Command::Downloads => Glyph::Download,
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
        Command::Settings | Command::SettingsPage(_) | Command::ArchiveSetting => Glyph::Cog,
        Command::SavedData(kind) => super::secant_saved_data::section_icon(kind),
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
    /// The person armed it, with the arrows or the pointer.
    pub picked: bool,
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
        let webkit_active = self.state.borrow().page_engine == crate::state::PageEngine::WebKit;
        let rows = self
            .found()
            .rows
            .into_iter()
            .map(|found| match found {
                Found::Suggestion(sug) => suggestion_row(&sug),
                Found::Command(command) => command_row(command, webkit_active),
                Found::Tab(TabSuggestion::Open(tab)) => tab_row(tab, &spaces, active_space),
                Found::Tab(TabSuggestion::Saved(row)) => PaletteRowFact {
                    kind: PaletteRowKind::Tab,
                    detail: Some(
                        if row.is_favorite {
                            "Favorites"
                        } else {
                            "Saved"
                        }
                        .into(),
                    ),
                    favicon: self.state.borrow().saved_favicon(&row),
                    words: Some(crate::state::shown_address(&row.url)),
                    title: row.title,
                    shortcut: None,
                    glyph: None,
                },
            })
            .collect();
        Some(PaletteProjection {
            opened: self.opened,
            mode: self.mode,
            input,
            rows,
            armed: self.armed(),
            picked: self.selection > 0,
            arrival: self.presence.progress(),
        })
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A menu item that acts on a page must not stay lit in an empty space.
    #[test]
    fn a_command_acts_only_where_it_has_something_to_act_on() {
        use crate::commands::Ordinal;
        use crate::frame::{behaviour_gate::sidebar_seed, test_frame};
        let (_frame, state) = test_frame::mount(sidebar_seed);
        let check = |commands: &[Command], acts: bool| {
            for command in commands {
                assert_eq!(command.acts_in(&state.borrow()), acts, "{command:?}");
            }
        };
        let page = [
            Command::CopyCurrentUrl,
            Command::FindInPage,
            Command::CloseTab,
            Command::SaveTab,
            Command::Print,
        ];
        let tabs = [
            Command::SelectTab(Ordinal::Nth(0)),
            Command::NextTab,
            Command::AddSplitView,
        ];
        let always = [
            Command::NewTab,
            Command::OpenLocation,
            Command::History,
            Command::Settings,
            Command::ToggleSidebar,
            Command::ReopenClosedTab,
        ];
        state.borrow_mut().empty_state = false;
        check(&page, true);
        check(&tabs, true);
        check(&always, true);
        state.borrow_mut().empty_state = true;
        check(&page, false);
        state.borrow_mut().tabs.clear();
        state.borrow_mut().saved_tabs.clear();
        check(&page, false);
        check(&tabs, false);
        for forward in [true, false] {
            assert!(
                state.borrow().tab_cycle_selection(forward).is_none(),
                "Control-Tab without a tab"
            );
        }
        check(&always, true);
    }
}
