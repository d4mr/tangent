//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::commands::{Arranged, Command};
use crate::host_event::HostEvent;

enum Completion {
    Command(Command),
    Tab(crate::state::Tab),
    Suggestion(crate::state::PaletteSuggestion),
}

/// The Landing page's first-class new-tab field. This deliberately does not
/// reuse [`palette::PaletteState`]: focusing it must never make the modal
/// palette open (or suppress window-drag zones), but it does reuse the
/// palette's keyboard-claim path, its host autocomplete (the one query
/// generation and the one suggestion list in [`WindowState`], which only
/// the surface holding the keyboard drives) and the exact new-tab events.
pub(super) struct LandingState {
    /// Shared per-window state: read for the open tabs and the host-pushed
    /// `palette_suggestions`, which each new query clears.
    state: Rc<RefCell<WindowState>>,
    bridge: HostBridge,
    input: String,
    focused: bool,
    /// How many fresh fields Cmd+T asked for: a chrome drawing the field
    /// focuses its own afresh on each.
    fresh: u64,
    /// The row ↑↓ or the pointer armed (1-based); 0 = none picked
    /// ([`Self::armed`]).
    selection: usize,
    /// The host is autocompleting this field's query. Set by each query
    /// sent, cleared by [`Self::end_query`], which stops the host once.
    querying: bool,
    /// What the root still has to carry out, in order.
    events: Vec<palette::PaletteEvent>,
}

/// The most rows the field shows: its list never scrolls.
const LANDING_ROWS: usize = 7;
/// The most open tabs among them, so searches and pages keep their room.
const LANDING_TABS: usize = 2;

impl LandingState {
    pub(super) fn new(state: Rc<RefCell<WindowState>>, bridge: HostBridge) -> Self {
        Self {
            state,
            bridge,
            input: String::new(),
            focused: false,
            fresh: 0,
            selection: 0,
            querying: false,
            events: Vec::new(),
        }
    }

    pub(super) fn is_focused(&self) -> bool {
        self.focused
    }

    pub(super) fn take_events(&mut self) -> Vec<palette::PaletteEvent> {
        std::mem::take(&mut self.events)
    }

    /// Cmd+T while Landing is visible focuses a fresh inline new-tab field.
    pub(super) fn focus_fresh(&mut self) {
        self.input.clear();
        self.selection = 0;
        self.end_query();
        self.fresh += 1;
    }

    /// Escape, an outside click, or Landing disappearing: the field stops
    /// claiming keys now, and its completions go with the keyboard.
    pub(super) fn release_focus(&mut self) {
        self.focused = false;
        self.selection = 0;
        self.end_query();
    }

    /// The field's query is `self.input` now: the host autocompletes it and
    /// pushes its matches (`WindowState::palette_suggestions`), as it does
    /// for the command bar. An empty query stops it.
    fn query(&mut self) {
        let generation = self.state.borrow_mut().next_palette_query();
        self.querying = !self.input.trim().is_empty();
        self.bridge.emit(HostEvent::PaletteQuery {
            input: self.input.clone(),
            generation,
        });
    }

    /// This field's autocomplete is over: its rows are dropped, a late push
    /// answers no live generation, and the host stops its providers. Does
    /// nothing unless a query of this field's is live, so it never ends one
    /// the command bar began.
    fn end_query(&mut self) {
        if std::mem::take(&mut self.querying) {
            self.state.borrow_mut().next_palette_query();
            self.bridge.emit(HostEvent::PaletteClosed);
        }
    }

    /// The one list used for display, keyboard selection and activation, in
    /// the command bar's order. An empty space has no page, so a command
    /// that acts on one is not offered.
    fn completions(&self) -> Arranged<Completion> {
        let query = self.input.trim().to_lowercase();
        if !self.focused || query.is_empty() {
            return Arranged {
                rows: Vec::new(),
                leads: false,
            };
        }
        let state = self.state.borrow();
        let mut ranked = palette::found_commands(&state, &query);
        ranked.named = ranked.named.filter(|command| !command.needs_page());
        ranked.near.retain(|command| !command.needs_page());
        ranked.far.clear();
        let spaces = state.presented_spaces();
        let tabs = palette::tabs_matching(
            spaces.iter().flat_map(|space| state.today_tabs(space.id)),
            &query,
            LANDING_TABS,
        );
        let pages = palette::pages(
            tabs,
            state.palette_suggestions.clone(),
            &query,
            |tab| palette::tab_fit(tab, &query) < palette::TabFit::Inside,
            Completion::Tab,
            Completion::Suggestion,
        );
        let mut found = crate::commands::arrange(pages, ranked, Completion::Command);
        found.rows.truncate(LANDING_ROWS);
        found
    }

    /// The first row, if it fits the words, until the keyboard or pointer
    /// picks another. With none, Enter takes the words as typed.
    fn armed(&self) -> usize {
        let found = self.completions();
        if self.selection == 0 {
            usize::from(found.leads)
        } else {
            self.selection.min(found.rows.len())
        }
    }

    fn activate(&mut self, arm: usize) -> bool {
        let Some(ix) = arm.checked_sub(1) else {
            return false;
        };
        match self.completions().rows.into_iter().nth(ix) {
            Some(Completion::Command(command)) => {
                self.events.push(palette::PaletteEvent::RunCommand(command))
            }
            Some(Completion::Tab(tab)) => {
                let target = tab.key;
                if self.state.borrow().active_space_id == Some(tab.space_id) {
                    self.bridge.emit(HostEvent::TabSelected { target });
                } else {
                    self.events.push(palette::PaletteEvent::SwitchToTab {
                        space: tab.space_id,
                        target,
                    });
                }
            }
            Some(Completion::Suggestion(suggestion)) => {
                self.bridge.emit(HostEvent::PaletteSuggestionChosen {
                    url: suggestion.url,
                    target: "new_tab",
                });
            }
            None => return false,
        }
        self.release_focus();
        true
    }

    fn submit(&mut self) {
        if self.input.is_empty() {
            return;
        }
        // An armed row acts instead of navigating, as its press does.
        let armed = self.armed();
        if armed > 0 && self.activate(armed) {
            return;
        }
        // Exact PaletteMode::NewTab submit contract. HostEvent delivery is
        // deferred FIFO, so no RefCell borrow spans the host's navigation.
        self.bridge.emit(HostEvent::Navigate {
            target: "new_tab",
            input: self.input.clone(),
        });
        self.release_focus();
    }
}

/// The Secant field reads and works this state: it stays the authority on
/// the field's focus (the keyboard claim) and on what a submit does.
impl LandingState {
    pub(super) fn fresh(&self) -> u64 {
        self.fresh
    }

    /// The chrome's field took or let go the keyboard. Taking it with
    /// words already in the field brings their completions back.
    pub(super) fn focused_in_chrome(&mut self, focused: bool) {
        if !focused {
            self.release_focus();
        } else if !std::mem::replace(&mut self.focused, true) && !self.input.trim().is_empty() {
            self.query();
        }
    }

    /// The chrome's field holds `value` now: the one path every edit takes.
    pub(super) fn input_from_chrome(&mut self, value: String) {
        if value != self.input {
            self.input = value;
            self.selection = 0;
            self.query();
        }
    }

    /// The chrome armed row `arm` (1-based), as the pointer or ↑↓ do.
    pub(super) fn arm_from_chrome(&mut self, arm: usize) {
        self.selection = arm;
    }

    /// The chrome's row `arm` (1-based) was pressed.
    pub(super) fn activate_from_chrome(&mut self, arm: usize) {
        self.activate(arm);
    }

    /// Enter in the chrome's field, with what it holds.
    pub(super) fn submit_from_chrome(&mut self, input: String) {
        self.input_from_chrome(input);
        self.submit();
    }

    /// The field's completions as a chrome draws them, in arming order.
    fn rows(&self) -> Vec<palette::PaletteRowFact> {
        let (spaces, active_space) = {
            let state = self.state.borrow();
            (state.presented_spaces(), state.active_space_id)
        };
        self.completions()
            .rows
            .into_iter()
            .map(|row| match row {
                Completion::Command(command) => palette::command_row(command, false),
                Completion::Tab(tab) => palette::tab_row(tab, &spaces, active_space),
                Completion::Suggestion(suggestion) => palette::suggestion_row(&suggestion),
            })
            .collect()
    }
}

/// What Landing offers under its field, each with its own keys: places an
/// empty space still leads to. Only those this window offers show.
const LANDING_ACTIONS: [crate::commands::Command; 3] = [
    crate::commands::Command::History,
    crate::commands::Command::Downloads,
    crate::commands::Command::Settings,
];

impl BrowserFrame {
    /// The existing empty-state FFI setter calls this when Landing disappears,
    /// covering non-submit transitions (favorite activation, space switch,
    /// external tab creation) so a hidden input can never retain key routing.
    pub(crate) fn release_landing_input(&mut self) {
        self.landing_input.release_focus();
    }

    /// The empty-state Landing: a greeting and the new-tab field on the
    /// space's own plate, with a quiet line of places to go under it.
    /// Favorites already live in the sidebar's grid, so the page never
    /// repeats them; no kicker repeats the space name, no copy explains
    /// the page. The pair sits on the optical centre (two fifths down).
    /// Typing brings the field's completions (open tabs, then the host's
    /// searches and pages) over that line.
    ///
    /// Arrival: the greeting, then the field 30 ms later, each rising 8 pt
    /// and fading in on the house ease-out, home inside the frame's 400 ms
    /// landing clock.
    /// The greeting's and the field's arrivals, each `0..=1` eased.
    fn landing_arrivals(&self) -> (f32, f32) {
        let elapsed_ms = self.landing_clock.elapsed_ms().unwrap_or(f32::INFINITY);
        let arrival = |delay_ms: f32| {
            eased_out_cubic(((elapsed_ms - delay_ms) / LANDING_ARRIVAL_MS).clamp(0.0, 1.0))
        };
        (arrival(0.0), arrival(LANDING_STAGGER_MS))
    }

    /// Landing as a chrome draws it, while it shows (the space empty, no
    /// draft): what `render_landing` shows and the field's state.
    pub(crate) fn landing_projection(&self) -> Option<LandingProjection> {
        let (empty, hour, sealed) = {
            let state = self.state.borrow();
            (
                state.empty_state,
                state.local_hour,
                state.seal.refuses_durable(),
            )
        };
        if !empty || self.space_draft.borrow().is_presented() {
            return None;
        }
        let (greeting, field) = self.landing_arrivals();
        let input = &self.landing_input;
        let offered = crate::commands::palette_commands(sealed);
        Some(LandingProjection {
            greeting: greeting_for_hour(hour),
            arrival: [greeting, field],
            fresh: input.fresh(),
            focused: input.is_focused(),
            rows: input.rows(),
            armed: input.armed(),
            picked: input.selection > 0,
            input: input.input.clone(),
            actions: LANDING_ACTIONS
                .into_iter()
                .filter(|action| offered.contains(action))
                .collect(),
        })
    }

    /// The chrome's Landing field took or let go the keyboard.
    pub(crate) fn landing_focused_in_chrome(&mut self, focused: bool) {
        self.landing_input.focused_in_chrome(focused);
    }

    /// Enter in the chrome's Landing field.
    pub(crate) fn landing_submit_from_chrome(&mut self, input: String) {
        self.landing_input.submit_from_chrome(input);
    }

    /// The chrome's Landing field holds `input` now.
    pub(crate) fn landing_input_from_chrome(&mut self, input: String) {
        self.landing_input.input_from_chrome(input);
    }

    /// The chrome armed Landing's row `arm` (1-based).
    pub(crate) fn landing_arm_from_chrome(&mut self, arm: usize) {
        self.landing_input.arm_from_chrome(arm);
    }

    /// The chrome's Landing row `arm` (1-based) was pressed.
    pub(crate) fn landing_activate_from_chrome(&mut self, arm: usize) {
        self.landing_input.activate_from_chrome(arm);
    }
}

/// Landing as a chrome draws it ([`BrowserFrame::landing_projection`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingProjection {
    pub greeting: &'static str,
    /// The greeting's and the field's arrivals, eased `0..=1`.
    pub arrival: [f32; 2],
    /// How many fresh fields Cmd+T asked for.
    pub fresh: u64,
    /// The field holds the keyboard.
    pub focused: bool,
    /// The field's completions in arming order: open tabs, then the host's
    /// searches and pages. Empty unless it holds the keyboard and a query.
    pub rows: Vec<palette::PaletteRowFact>,
    /// The armed row (1-based, 0 for none): Enter acts on it.
    pub armed: usize,
    /// The person armed it, with the arrows or the pointer.
    pub picked: bool,
    /// The query the rows answer.
    pub input: String,
    /// The places offered under the field.
    pub actions: Vec<crate::commands::Command>,
}

/// One stratum's arrival: rise and fade, ms.
const LANDING_ARRIVAL_MS: f32 = 220.0;
/// The gap between the greeting's and the field's arrivals, ms.
const LANDING_STAGGER_MS: f32 = 30.0;

/// Time-aware greeting for the empty-state Landing. Chrome copy, not user
/// data — no name, no punctuation. Out-of-range (unset = 255) → evening, the
/// widest plausible band.
fn greeting_for_hour(hour: u8) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        22..=23 | 0..=4 => "Late night",
        _ => "Good evening",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{PaletteSuggestion, PaletteSuggestionKind, Space};

    const OTHER: uuid::Uuid = uuid::Uuid::from_u128(0x07e2);

    /// Every host event since the last call, as `type` and the fields the
    /// field's contract names.
    fn sent() -> Vec<String> {
        test_frame::take_events()
            .iter()
            .map(|json| {
                let event: serde_json::Value = serde_json::from_str(json).unwrap();
                let field = |name: &str| {
                    event
                        .get(name)
                        .map(|value| format!(" {name}={value}"))
                        .unwrap_or_default()
                };
                format!(
                    "{}{}{}{}{}",
                    event["type"].as_str().unwrap(),
                    field("input"),
                    field("generation"),
                    field("url"),
                    field("target")
                )
            })
            .filter(|event| !event.starts_with("keyboard_claim_changed"))
            .collect()
    }

    /// The host answers the live query, as `window_set_palette_suggestions`
    /// does for the generation it was asked.
    fn answer(state: &Rc<RefCell<WindowState>>, rows: &[(&str, &str, PaletteSuggestionKind)]) {
        state.borrow_mut().palette_suggestions = rows
            .iter()
            .map(|(title, url, kind)| PaletteSuggestion {
                title: (*title).into(),
                url: (*url).into(),
                kind: *kind,
            })
            .collect();
    }

    /// Landing with its field holding the keyboard, as Cmd+T leaves it.
    fn focused() -> (BrowserFrame, Rc<RefCell<WindowState>>) {
        let (mut frame, state) = test_frame::mount(|state| state.empty_state = true);
        frame.open_palette(PaletteMode::NewTab);
        frame.landing_focused_in_chrome(true);
        frame.advance_unseen();
        sent();
        (frame, state)
    }

    fn titles(frame: &BrowserFrame) -> Vec<String> {
        frame
            .landing_projection()
            .unwrap()
            .rows
            .into_iter()
            .map(|row| row.title)
            .collect()
    }

    /// Each edit asks the host to autocomplete, under a new generation, and
    /// its answer shows as the field's rows with the first armed.
    #[test]
    fn typing_queries_the_host_and_shows_its_rows() {
        let (mut frame, state) = focused();
        frame.landing_input_from_chrome("r".into());
        frame.landing_input_from_chrome("ru".into());
        assert_eq!(
            sent(),
            [
                "palette_query input=\"r\" generation=1",
                "palette_query input=\"ru\" generation=2"
            ]
        );
        assert!(titles(&frame).is_empty());
        answer(
            &state,
            &[
                (
                    "rust",
                    "https://www.google.com/search?q=rust",
                    PaletteSuggestionKind::Search,
                ),
                (
                    "Rust",
                    "https://www.rust-lang.org/",
                    PaletteSuggestionKind::History,
                ),
            ],
        );
        let landing = frame.landing_projection().unwrap();
        assert_eq!(
            landing
                .rows
                .iter()
                .map(|row| (row.kind, row.title.as_str()))
                .collect::<Vec<_>>(),
            [
                (palette::PaletteRowKind::Search, "rust"),
                (palette::PaletteRowKind::History, "Rust")
            ]
        );
        assert_eq!(landing.rows[1].detail.as_deref(), Some("rust-lang.org"));
        assert_eq!(landing.armed, 1);
    }

    #[test]
    fn a_support_command_leaves_explicit_search_available() {
        let (mut frame, state) = focused();
        // On its way to the command, the word is still a search on Enter.
        frame.landing_input_from_chrome("bug".into());
        assert_eq!(
            (titles(&frame), frame.landing_projection().unwrap().armed),
            (vec!["Report a Bug".to_string()], 0)
        );
        answer(
            &state,
            &[
                (
                    "bug",
                    "https://search.example/b",
                    PaletteSuggestionKind::Search,
                ),
                (
                    "Bug Tracker",
                    "https://bugs.example/",
                    PaletteSuggestionKind::History,
                ),
            ],
        );
        assert_eq!(
            (titles(&frame), frame.landing_projection().unwrap().armed),
            (
                ["bug", "Report a Bug", "Bug Tracker"]
                    .map(String::from)
                    .to_vec(),
                1
            )
        );
        frame.landing_input_from_chrome("bug report".into());
        answer(
            &state,
            &[(
                "Search for bug report",
                "https://search.example/bug",
                PaletteSuggestionKind::Search,
            )],
        );
        assert_eq!(titles(&frame), ["Report a Bug", "Search for bug report"]);
        frame.landing_arm_from_chrome(2);
        sent();
        frame.landing_submit_from_chrome("bug report".into());
        assert_eq!(
            sent(),
            [
                r#"palette_suggestion_chosen url="https://search.example/bug" target="new_tab""#,
                "palette_closed"
            ]
        );
    }

    /// Cmd+T in an empty space reaches this field, so the places the command
    /// bar leads to are here too, and nothing that needs a page.
    #[test]
    fn an_empty_space_finds_commands_but_none_for_a_page() {
        let (mut frame, state) = focused();
        for (typed, title) in [
            ("about", "About Tangent"),
            ("passwords", "Saved Passwords"),
            ("addresses", "Saved Addresses"),
            ("payments", "Payment Methods"),
            ("settings", "Settings"),
        ] {
            frame.landing_input_from_chrome(typed.into());
            answer(
                &state,
                &[(
                    typed,
                    "https://search.example/",
                    PaletteSuggestionKind::Search,
                )],
            );
            assert_eq!(titles(&frame)[..2], [title, typed]);
            assert_eq!(frame.landing_projection().unwrap().armed, 1);
        }
        for typed in [
            "find in page",
            "reload",
            "close tab",
            "print",
            "developer tools",
        ] {
            frame.landing_input_from_chrome(typed.into());
            assert!(titles(&frame).is_empty(), "{typed:?}: {:?}", titles(&frame));
        }
        frame.landing_input_from_chrome("about".into());
        frame.run_root_requests(vec![secant_sidebar::RootRequest::LandingSubmit(
            "about".into(),
        )]);
        assert!(state.borrow().about_open);
    }

    /// Enter opens the armed row at its exact URL in a new tab; ↓ moves
    /// which row that is. The field lets the keyboard go and its query ends.
    #[test]
    fn enter_opens_the_armed_row() {
        let (mut frame, state) = focused();
        frame.landing_input_from_chrome("ru".into());
        answer(
            &state,
            &[
                (
                    "rust",
                    "https://www.google.com/search?q=rust",
                    PaletteSuggestionKind::Search,
                ),
                (
                    "Rust",
                    "https://www.rust-lang.org/",
                    PaletteSuggestionKind::History,
                ),
            ],
        );
        frame.landing_arm_from_chrome(2);
        assert_eq!(frame.landing_projection().unwrap().armed, 2);
        sent();
        frame.landing_submit_from_chrome("ru".into());
        assert_eq!(
            sent(),
            [
                "palette_suggestion_chosen url=\"https://www.rust-lang.org/\" target=\"new_tab\"",
                "palette_closed"
            ]
        );
        assert!(!frame.landing_input.is_focused());
        assert!(state.borrow().palette_suggestions.is_empty());
    }

    /// With no rows (the host has not answered, or has nothing) Enter takes
    /// the words as typed.
    #[test]
    fn enter_without_rows_submits_the_query() {
        let (mut frame, _state) = focused();
        frame.landing_input_from_chrome("tangent browser".into());
        sent();
        frame.landing_submit_from_chrome("tangent browser".into());
        assert_eq!(
            sent(),
            [
                "navigate input=\"tangent browser\" target=\"new_tab\"",
                "palette_closed"
            ]
        );
    }

    /// A pressed row acts on that row, whichever is armed.
    #[test]
    fn a_pressed_row_opens_that_row() {
        let (mut frame, state) = focused();
        frame.landing_input_from_chrome("ru".into());
        answer(
            &state,
            &[
                (
                    "rust",
                    "https://www.google.com/search?q=rust",
                    PaletteSuggestionKind::Search,
                ),
                (
                    "Rust",
                    "https://www.rust-lang.org/",
                    PaletteSuggestionKind::History,
                ),
            ],
        );
        sent();
        frame.landing_activate_from_chrome(1);
        assert_eq!(
            sent(),
            [
                "palette_suggestion_chosen url=\"https://www.google.com/search?q=rust\" target=\"new_tab\"",
                "palette_closed"
            ]
        );
        // A row that is not there does nothing.
        frame.landing_activate_from_chrome(9);
        assert!(sent().is_empty());
    }

    /// Letting the keyboard go drops the rows and stops the host once; the
    /// words stay, and taking the keyboard back asks for them again.
    #[test]
    fn blur_ends_the_query_and_focus_brings_it_back() {
        let (mut frame, state) = focused();
        frame.landing_input_from_chrome("ru".into());
        answer(
            &state,
            &[(
                "rust",
                "https://www.google.com/search?q=rust",
                PaletteSuggestionKind::Search,
            )],
        );
        sent();
        frame.landing_focused_in_chrome(false);
        assert_eq!(sent(), ["palette_closed"]);
        assert!(titles(&frame).is_empty());
        // A push answering the ended query is stale: its generation is past.
        assert!(state.borrow().palette_query_generation > 1);
        frame.landing_focused_in_chrome(false);
        assert!(sent().is_empty());
        frame.landing_focused_in_chrome(true);
        assert_eq!(sent(), ["palette_query input=\"ru\" generation=3"]);
    }

    /// Clearing the field stops the host through the query itself, so
    /// nothing is left to end when the keyboard goes.
    #[test]
    fn an_emptied_field_has_no_query_to_end() {
        let (mut frame, _state) = focused();
        frame.landing_input_from_chrome("r".into());
        frame.landing_input_from_chrome(String::new());
        assert_eq!(
            sent(),
            [
                "palette_query input=\"r\" generation=1",
                "palette_query input=\"\" generation=2"
            ]
        );
        frame.landing_focused_in_chrome(false);
        assert!(sent().is_empty());
    }

    /// Cmd+L over Landing: the command bar opens and the field blurs. A
    /// field that never queried must not end the query the bar then runs.
    #[test]
    fn a_quiet_field_never_ends_the_command_bars_query() {
        let (mut frame, state) = focused();
        frame.open_palette(PaletteMode::Navigate);
        frame.landing_focused_in_chrome(false);
        frame.run_root_requests(vec![secant_sidebar::RootRequest::PaletteInput("ru".into())]);
        assert_eq!(sent(), ["palette_query input=\"ru\" generation=1"]);
        assert_eq!(state.borrow().palette_query_generation, 1);
    }

    /// An open tab the words find is a row before the host's, naming its
    /// space; Enter on it switches there through the root.
    #[test]
    fn an_open_tab_in_another_space_is_a_row() {
        let (mut frame, state) = focused();
        BROWSER.with(|browser| {
            browser.borrow_mut().spaces.push(Space {
                host_bound: true,
                id: OTHER,
                name: "Home".into(),
                icon: String::new(),
                profile_id: "Default".into(),
                theme: SpaceTheme::default_dark(),
            });
        });
        let mut tab = test_frame::tab(1);
        tab.title = "Rust Book".into();
        tab.space_id = OTHER;
        state.borrow_mut().tabs.push(tab);
        frame.landing_input_from_chrome("rust".into());
        answer(
            &state,
            &[(
                "rust",
                "https://www.google.com/search?q=rust",
                PaletteSuggestionKind::Search,
            )],
        );
        let landing = frame.landing_projection().unwrap();
        assert_eq!(
            landing
                .rows
                .iter()
                .map(|row| (row.kind, row.title.as_str(), row.detail.as_deref()))
                .collect::<Vec<_>>(),
            [
                (palette::PaletteRowKind::Tab, "Rust Book", Some("Home")),
                (palette::PaletteRowKind::Search, "rust", None),
            ]
        );
        sent();
        frame.run_root_requests(vec![secant_sidebar::RootRequest::LandingSubmit(
            "rust".into(),
        )]);
        let events = test_frame::take_events();
        assert!(
            events.iter().any(|json| json.contains("\"tab_selected\"")
                && json.contains("00000000-0000-0000-0000-000000000002")),
            "{events:?}"
        );
        assert!(events.iter().any(|json| json.contains("palette_closed")));
    }

    /// A tab with the word deep in its address does not lead, and neither do
    /// the host's internal pages.
    #[test]
    fn rows_follow_how_well_they_fit() {
        let (mut frame, state) = focused();
        let mut loose = test_frame::tab(1);
        (loose.title, loose.url) = (
            "Cloud storage plans".into(),
            "https://one.example/about/plans".into(),
        );
        state.borrow_mut().tabs.push(loose);
        frame.landing_input_from_chrome("abou".into());
        assert_eq!(
            frame.landing_projection().unwrap().armed,
            0,
            "nothing fits yet: Enter takes the words"
        );
        for (typed, expected) in [
            (
                "abou",
                [
                    "abou",
                    "About Tangent",
                    "Cloud storage plans",
                    "chrome://flags",
                ],
            ),
            (
                "about",
                [
                    "About Tangent",
                    "about",
                    "Cloud storage plans",
                    "chrome://flags",
                ],
            ),
        ] {
            frame.landing_input_from_chrome(typed.into());
            answer(
                &state,
                &[
                    (
                        typed,
                        "https://search.example/",
                        PaletteSuggestionKind::Search,
                    ),
                    (
                        "chrome://flags",
                        "chrome://flags/",
                        PaletteSuggestionKind::Url,
                    ),
                ],
            );
            assert_eq!(titles(&frame), expected);
            assert_eq!(frame.landing_projection().unwrap().armed, 1);
        }
        state.borrow_mut().tabs[0].title = "About us".into();
        assert_eq!(
            titles(&frame),
            ["About Tangent", "About us", "about", "chrome://flags"]
        );
        // Typing the address itself makes the internal page the answer.
        frame.landing_input_from_chrome("chrome://fl".into());
        answer(
            &state,
            &[(
                "chrome://flags",
                "chrome://flags/",
                PaletteSuggestionKind::Url,
            )],
        );
        assert_eq!(
            (titles(&frame), frame.landing_projection().unwrap().armed),
            (vec!["chrome://flags".to_string()], 1)
        );
    }

    /// The field shows at most [`LANDING_ROWS`] rows, so its list never
    /// scrolls, and a blurred field shows none.
    #[test]
    fn rows_are_capped_and_need_the_keyboard() {
        let (mut frame, state) = focused();
        frame.landing_input_from_chrome("a".into());
        let many: Vec<(String, String)> = (0..12)
            .map(|n| (format!("a{n}"), format!("https://a{n}.example/")))
            .collect();
        answer(
            &state,
            &many
                .iter()
                .map(|(title, url)| (title.as_str(), url.as_str(), PaletteSuggestionKind::Url))
                .collect::<Vec<_>>(),
        );
        assert_eq!(titles(&frame).len(), LANDING_ROWS);
        // Arming past the last row holds at the last.
        frame.landing_arm_from_chrome(40);
        assert_eq!(frame.landing_projection().unwrap().armed, LANDING_ROWS);
        frame.landing_focused_in_chrome(false);
        assert!(titles(&frame).is_empty());
    }
}
