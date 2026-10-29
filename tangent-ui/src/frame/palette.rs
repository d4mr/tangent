//! Command palette: open/close lifecycle, suggestions, commands, rendering.
//!
//! The palette is its own child entity ([`PaletteView`], E3 of the entity
//! split): it owns the mode/query/selection state that used to live in
//! [`WindowState`], the gpui-component [`InputState`] editing surface (and its
//! subscription), and its own open-bloom clock. Host omnibox suggestions stay
//! in the shared [`WindowState`] — the host pushes them via
//! `tangent_gpui_window_set_palette_suggestions`. The parent frame holds
//! `Entity<PaletteView>`, delegates open/close/key handling, and reacts to
//! [`PaletteEvent`]s: `Closed`/`Changed` repaint the root (landing frost,
//! New Tab button), `RunCommand` executes the cross-region commands that only
//! the root can run.

use super::*;
use crate::host_event::HostEvent;
use gpui_component::input::{Input, InputEvent, InputState, SelectAll};

/// Events the palette emits to its parent frame (`cx.subscribe` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum PaletteEvent {
    /// The palette just closed (⎋, scrim click, submit, or a command ran).
    /// The root repaints so the landing launcher and the New Tab button drop
    /// their active state.
    Closed,
    /// The query text changed. The landing page (root-rendered) deepens its
    /// focus frost with input length, so a child notify alone is not enough —
    /// the root must repaint too.
    Changed,
    /// A cross-region palette command was chosen. The view has ALREADY
    /// closed itself — palette_closed must reach the host before any command
    /// that re-grabs key focus — and the root executes the command via
    /// [`BrowserFrame::run_palette_command`].
    RunCommand(RootCommand),
}

/// Every palette command, in rank order. The label is presentation only:
/// dispatch matches on the variant, so no command can go silent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PaletteCommand {
    NewSpace,
    ToggleSidebar,
    CopyCurrentUrl,
    AddToReadingList,
    History,
    Downloads,
    PictureInPicture,
    Settings,
    Extensions,
}

/// The commands only the root can run: they touch root-owned regions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootCommand {
    NewSpace,
    ToggleSidebar,
    CopyCurrentUrl,
    History,
    Downloads,
}

/// Where one command runs.
enum CommandRoute {
    Host(HostEvent),
    Root(RootCommand),
}

impl PaletteCommand {
    const ALL: [PaletteCommand; 9] = [
        PaletteCommand::NewSpace,
        PaletteCommand::ToggleSidebar,
        PaletteCommand::CopyCurrentUrl,
        PaletteCommand::AddToReadingList,
        PaletteCommand::History,
        PaletteCommand::Downloads,
        PaletteCommand::PictureInPicture,
        PaletteCommand::Settings,
        PaletteCommand::Extensions,
    ];

    fn label(self) -> &'static str {
        match self {
            PaletteCommand::NewSpace => "New Space",
            PaletteCommand::ToggleSidebar => "Toggle Sidebar",
            PaletteCommand::CopyCurrentUrl => "Copy Current URL",
            PaletteCommand::AddToReadingList => "Add to Reading List",
            PaletteCommand::History => "History",
            PaletteCommand::Downloads => "Downloads",
            PaletteCommand::PictureInPicture => "Picture in Picture",
            PaletteCommand::Settings => "Settings",
            PaletteCommand::Extensions => "Extensions",
        }
    }

    /// Search words, space separated, lowercase.
    fn keywords(self) -> &'static str {
        match self {
            PaletteCommand::NewSpace => "new space create workspace",
            PaletteCommand::ToggleSidebar => "toggle sidebar hide show panel",
            PaletteCommand::CopyCurrentUrl => "copy url link address",
            PaletteCommand::AddToReadingList => "reading list read later save article",
            PaletteCommand::History => "history visited recent browsing back",
            PaletteCommand::Downloads => "downloads files library saved disk",
            PaletteCommand::PictureInPicture => "pip video pop out floating picture",
            PaletteCommand::Settings => {
                "settings preferences options configure passwords autofill privacy"
            }
            PaletteCommand::Extensions => "extensions addons manage install",
        }
    }

    fn glyph(self) -> &'static str {
        match self {
            PaletteCommand::NewSpace => crate::icons::PLUS,
            PaletteCommand::ToggleSidebar => crate::icons::PANEL_LEFT,
            PaletteCommand::CopyCurrentUrl => crate::icons::LINK,
            PaletteCommand::AddToReadingList => crate::icons::BOOKMARK_PLUS,
            PaletteCommand::History => crate::icons::HISTORY,
            PaletteCommand::Downloads => crate::icons::SQUARE_LIBRARY,
            PaletteCommand::PictureInPicture => crate::icons::PIP,
            PaletteCommand::Settings => crate::icons::SETTINGS,
            PaletteCommand::Extensions => crate::icons::PUZZLE,
        }
    }

    /// Commands that write a durable record; a sealed window does not offer
    /// them.
    fn writes_durable(self) -> bool {
        matches!(self, PaletteCommand::NewSpace | PaletteCommand::AddToReadingList)
    }

    fn route(self) -> CommandRoute {
        match self {
            PaletteCommand::NewSpace => CommandRoute::Root(RootCommand::NewSpace),
            PaletteCommand::ToggleSidebar => CommandRoute::Root(RootCommand::ToggleSidebar),
            PaletteCommand::CopyCurrentUrl => CommandRoute::Root(RootCommand::CopyCurrentUrl),
            PaletteCommand::History => CommandRoute::Root(RootCommand::History),
            PaletteCommand::Downloads => CommandRoute::Root(RootCommand::Downloads),
            // Host adds the active tab's URL+title to the profile's ReadingList.
            PaletteCommand::AddToReadingList => CommandRoute::Host(HostEvent::ReadingListAdd),
            PaletteCommand::PictureInPicture => CommandRoute::Host(HostEvent::PipToggle),
            // Chromium's own WebUI pages carry the deep settings surface; the
            // host resolves these through the same navigate path as typed URLs.
            PaletteCommand::Settings => CommandRoute::Host(HostEvent::Navigate {
                target: "new_tab",
                input: "chrome://settings".into(),
            }),
            PaletteCommand::Extensions => CommandRoute::Host(HostEvent::Navigate {
                target: "new_tab",
                input: "chrome://extensions".into(),
            }),
        }
    }

    /// The query matches this command: its label or keywords contain it.
    fn matches(self, query_lc: &str) -> bool {
        query_lc.is_empty()
            || self.label().to_lowercase().contains(query_lc)
            || self.keywords().contains(query_lc)
    }

    /// The query IS one of the keywords, or a prefix of the label.
    fn strongly_matches(self, query_lc: &str) -> bool {
        self.keywords().split_whitespace().any(|word| word == query_lc)
            || self.label().to_lowercase().starts_with(query_lc)
    }
}

/// The commands a window offers, in rank order.
fn offered_commands(refuses_durable: bool) -> Vec<PaletteCommand> {
    PaletteCommand::ALL
        .into_iter()
        .filter(|command| !(refuses_durable && command.writes_durable()))
        .collect()
}

impl gpui::EventEmitter<PaletteEvent> for PaletteView {}

pub(super) struct PaletteView {
    /// Shared per-window state — read for tabs/account/url_text and the
    /// host-pushed `palette_suggestions`, which a new query clears. Never
    /// the root entity handle: the root may update this view, never the
    /// reverse.
    state: Rc<RefCell<WindowState>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
    /// Which palette (if any) is open. `Closed` renders as `gpui::Empty`.
    mode: PaletteMode,
    /// Mirror of the input component's text, kept in sync by the
    /// [`InputEvent::Change`] subscription so render/submit never need to
    /// read the input entity.
    input: String,
    /// Armed switch-to-tab suggestion row; 0 = none (Enter navigates).
    selection: usize,
    /// Palette focus bloom: stamped when the palette opens; drives the
    /// 120ms opacity+rise notify loop. Stopped on close.
    bloom_clock: AnimClock,
    /// Production GPUI text input used by the command palette. Clipboard,
    /// selection, IME composition, cursor movement, mouse selection, and the
    /// blinking caret all stay inside the reusable component instead of being
    /// reimplemented by Tangent's chrome.
    palette_input: Entity<InputState>,
    _input_subscription: gpui::Subscription,
}

impl BrowserFrame {
    /// Open the command palette. Delegate with the historical signature —
    /// `tangent_gpui_window_open_palette` (lib.rs) and the chrome's URL-bar /
    /// New Tab click paths all call through the frame.
    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.space_draft.borrow().is_presented() {
            return;
        }
        // Cmd+T on Landing focuses the page's inline affordance. The modal
        // palette remains closed, preserving the window-drag zones.
        if mode == PaletteMode::NewTab && self.state.borrow().empty_state {
            if self.palette.read(cx).is_open() {
                self.palette.update(cx, |palette, cx| palette.close(cx));
            }
            self.landing_input
                .update(cx, |input, cx| input.focus_fresh(window, cx));
            cx.notify();
            return;
        }
        self.palette
            .update(cx, |palette, cx| palette.open(mode, window, cx));
        // The root paints the New Tab button's active state.
        cx.notify();
    }

    /// Close the command palette. Delegate with the historical signature used
    /// by `tangent_gpui_window_close_palette` (lib.rs).
    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette.update(cx, |palette, cx| palette.close(cx));
        cx.notify();
    }

    /// Execute a cross-region palette command — the arms that touch
    /// root-owned regions (sidebar animation, history panel entity, library,
    /// clipboard). Reached via [`PaletteEvent::RunCommand`]; the
    /// view already closed itself BEFORE emitting (palette_closed must fire
    /// before any command that re-grabs key focus), so this must not close
    /// again — a second close would emit a duplicate palette_closed.
    pub(super) fn run_palette_command(
        &mut self,
        command: RootCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            RootCommand::NewSpace => self.open_space_draft(window, cx),
            RootCommand::ToggleSidebar => self.toggle_sidebar_animated(cx),
            RootCommand::CopyCurrentUrl => {
                let url = self.state.borrow().url_text.clone();
                if !url.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                }
            }
            RootCommand::History => self.open_history_panel(window, cx),
            RootCommand::Downloads => {
                self.open_library(crate::state::LibrarySection::Downloads, window, cx)
            }
        }
    }
}

impl PaletteView {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let palette_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Enter URL or search…"));
        let input_subscription = cx.subscribe(
            &palette_input,
            |this: &mut PaletteView, input, event, cx| match event {
                InputEvent::Change => {
                    let value = input.read(cx).value().to_string();
                    this.input = value.clone();
                    this.selection = 0;
                    // Drive host omnibox autocomplete: the host runs its
                    // AutocompleteController and pushes back suggestions
                    // (WindowState.palette_suggestions).
                    let generation = this.state.borrow_mut().next_palette_query();
                    this.bridge.emit(HostEvent::PaletteQuery {
                        input: value,
                        generation,
                    });
                    cx.emit(PaletteEvent::Changed);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        PaletteView {
            state,
            theme,
            bridge,
            overlay_glass,
            mode: PaletteMode::Closed,
            input: String::new(),
            selection: 0,
            bloom_clock: AnimClock::new(),
            palette_input,
            _input_subscription: input_subscription,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.mode != PaletteMode::Closed
    }

    pub(super) fn mode(&self) -> PaletteMode {
        self.mode
    }

    pub(super) fn open(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = mode;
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
        let placeholder = match mode {
            PaletteMode::Navigate => "Enter URL or search…",
            PaletteMode::NewTab => "New tab URL…",
            PaletteMode::Closed => "",
        };
        let initial_value = self.input.clone();
        self.palette_input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial_value, window, cx);
            input.focus(window, cx);
        });
        if mode == PaletteMode::Navigate {
            // `set_value` deliberately resets selection. Dispatch the input
            // component's own SelectAll action after focus so Cmd-L preserves
            // native left/right collapse and replacement behavior.
            window.dispatch_action(Box::new(SelectAll), cx);
        }
        // §3.4 focus bloom: arm the open clock and a short notify loop that
        // dies once the 120ms opacity+rise (and the 400ms solid-caret window)
        // is spent.
        self.start_bloom(cx);
        cx.notify();
    }

    /// Close the palette. Deliberately NOT idempotence-guarded: the host's
    /// `tangent_gpui_window_close_palette` has always received a
    /// palette_closed echo even when the palette was already closed
    /// (palette_closed → C++ StopPaletteAutocomplete; the deferred FIFO
    /// covers the reentrancy).
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.mode = PaletteMode::Closed;
        // ⎋ is a scissor cut — no exit animation, just clear the bloom state.
        self.bloom_clock.stop();
        self.bridge.emit(HostEvent::PaletteClosed);
        cx.emit(PaletteEvent::Closed);
        cx.notify();
    }

    /// Stamp the bloom clock and drive ~16ms notifies for the palette bloom,
    /// alive only while the open animation (and the solid-caret window) is
    /// still running.
    fn start_bloom(&mut self, cx: &mut Context<Self>) {
        self.bloom_clock
            .start(cx, |view| view.bloom_clock.progress(420.0) < 1.0);
    }

    /// Keystrokes while the palette is open: ⎋ closes, ↑↓ arm a suggestion
    /// row. Text editing, clipboard commands, selection, cursor movement,
    /// Enter, and IME are owned by gpui-component's [`InputState`] (keys reach
    /// it via `frame::dispatch_keystroke`'s simulated-IME fallback).
    pub(super) fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => self.close(cx),
            // The reusable input emits PressEnter; handling it there avoids
            // submitting twice when its key binding also receives this event.
            "enter" | "return" => {}
            "down" | "up" => {
                // ↑↓ arms across EVERY section in visual order: open-tab
                // matches, host autocomplete rows, command actions.
                // `arming_counts` mirrors each section's render filter
                // exactly so the index math never drifts.
                let (tabs, auto, cmds) = self.arming_counts();
                let count = tabs + auto + cmds;
                if keystroke.key == "down" {
                    self.selection = (self.selection + 1).min(count);
                } else {
                    self.selection = self.selection.saturating_sub(1);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    /// Open tabs matching the palette input, best-first. Prefix matches beat
    /// substring matches; title matches beat URL matches. Pure — recomputed at
    /// render and at submit.
    fn palette_tab_suggestions(&self, input: &str) -> Vec<crate::state::Tab> {
        const MAX_SUGGESTIONS: usize = 5;
        let query = input.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        let state = self.state.borrow();
        // Search the ACTIVE space's tabs only — the pre-swipe behavior
        // (`state.tabs` now carries the whole profile, space-tagged).
        // Searching across every space's tabs is a possible future
        // improvement; it would need row badging so a cross-space match
        // reads as "switches space" rather than a plain tab switch.
        let Some(active_space_id) = state.active_space_id else {
            return Vec::new();
        };
        let mut scored: Vec<(u8, crate::state::Tab)> = state
            .today_tabs(active_space_id)
            .filter_map(|tab| {
                let title = tab.title.to_lowercase();
                let url = tab.url.to_lowercase();
                // Strip the scheme so "you" matches "https://youtube.com".
                let host_path = url
                    .strip_prefix("https://")
                    .or_else(|| url.strip_prefix("http://"))
                    .unwrap_or(&url);
                let score = if title.starts_with(&query) || host_path.starts_with(&query) {
                    0
                } else if title.contains(&query) {
                    1
                } else if host_path.contains(&query) {
                    2
                } else {
                    return None;
                };
                Some((score, tab.clone()))
            })
            .collect();
        scored.sort_by_key(|(score, _)| *score);
        scored
            .into_iter()
            .map(|(_, tab)| tab)
            .take(MAX_SUGGESTIONS)
            .collect()
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let (mode, input, selection) = (self.mode, self.input.clone(), self.selection);
        if input.is_empty() {
            self.close(cx);
            return;
        }
        // An armed row acts instead of navigating, mirroring its click
        // handler: tab rows switch, autocomplete rows load their exact URL,
        // command rows run. Ranges follow the visual section order (see
        // `arming_counts`).
        if selection > 0 {
            let (tabs, auto, cmds) = self.arming_counts();
            let ix = selection - 1;
            if ix < tabs {
                if let Some(tab) = self.palette_tab_suggestions(&input).get(ix) {
                    self.bridge.emit(HostEvent::TabSelected {
                        target: tab.key.clone(),
                    });
                    self.close(cx);
                    return;
                }
            } else if ix < tabs + auto {
                let armed_autocomplete = self
                    .state
                    .borrow()
                    .palette_suggestions
                    .get(ix - tabs)
                    .map(|sug| sug.url.clone());
                if let Some(url) = armed_autocomplete {
                    let target = if mode == PaletteMode::NewTab {
                        "new_tab"
                    } else {
                        "current"
                    };
                    self.bridge
                        .emit(HostEvent::PaletteSuggestionChosen { url, target });
                    self.close(cx);
                    return;
                }
            } else if ix < tabs + auto + cmds {
                let command = self
                    .filtered_commands(&input)
                    .into_iter()
                    .nth(ix - tabs - auto);
                if let Some(command) = command {
                    self.run_command(command, cx);
                    return;
                }
            }
        }
        // A strong command match outranks search: "pip" runs Picture in
        // Picture, it doesn't Google pip.
        if let Some(command) = self.strong_command_match(&input) {
            self.run_command(command, cx);
            return;
        }
        let target = match mode {
            PaletteMode::NewTab => "new_tab",
            _ => "active",
        };
        self.bridge.emit(HostEvent::Navigate { target, input });
        self.close(cx);
    }

    /// Host omnibox autocomplete rows (history / search / URL completion),
    /// rendered below the open-tab matches. Picking one navigates to its exact
    /// URL via `palette_suggestion_chosen`.
    fn render_palette_autocomplete(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let suggestions = self.state.borrow().palette_suggestions.clone();
        let new_tab_mode = self.mode == PaletteMode::NewTab;
        if suggestions.is_empty() {
            return None;
        }
        let target = if new_tab_mode { "new_tab" } else { "current" };
        // ↑↓ arming continues past the open-tab matches into these rows.
        let tab_count = self.palette_tab_suggestions(&self.input).len();
        let selection = self.selection;
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(suggestions.into_iter().enumerate().map(|(ix, sug)| {
                    use crate::state::PaletteSuggestionKind::*;
                    let (glyph, hint) = match sug.kind {
                        Search => (crate::icons::SEARCH, "Search"),
                        History => (crate::icons::ROTATE_CW, "History"),
                        Url => (crate::icons::GLOBE, ""),
                    };
                    let url = sug.url.clone();
                    let is_armed = selection == tab_count + ix + 1;
                    let mut row = div()
                        .id(ElementId::Name(format!("palette-sug-{ix}").into()))
                        .flex()
                        .items_center()
                        .gap(theme.space.sm)
                        .h(px(34.0))
                        .mx(theme.space.xs)
                        .px(px(10.0))
                        .rounded(theme.radius.sm)
                        .cursor_pointer()
                        .text_size(theme.text.sidebar_row)
                        .text_color(theme.text_secondary)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.bridge.emit(HostEvent::PaletteSuggestionChosen {
                                    url: url.clone(),
                                    target,
                                });
                                this.close(cx);
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(16.0))
                                .child(crate::icons::icon(glyph, px(14.0), theme.text_muted)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .max_w(px(300.0))
                                .text_color(theme.text_primary)
                                .child(sug.title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(if hint.is_empty() {
                                    format_url(&sug.url)
                                } else {
                                    hint.to_string()
                                }),
                        );
                    if is_armed {
                        row = row.bg(theme.surface_active).text_color(theme.text_primary);
                    } else {
                        row = row.hover(|s| s.bg(theme.surface_hover));
                    }
                    row
                }))
                .into_any_element(),
        )
    }

    /// A "strong" command match: the query IS one of a command's keywords, or
    /// a prefix of its label. Strong matches outrank search — Enter runs the
    /// command instead of navigating (papercut: "pip" used to Google "pip").
    fn strong_command_match(&self, input: &str) -> Option<PaletteCommand> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.offered_commands()
            .into_iter()
            .find(|command| command.strongly_matches(&q))
    }

    fn offered_commands(&self) -> Vec<PaletteCommand> {
        offered_commands(self.state.borrow().seal.refuses_durable())
    }

    /// Commands matching the query — the EXACT filter
    /// `render_palette_commands` renders, shared so the ↑↓ arming index and
    /// the rendered rows can never disagree.
    fn filtered_commands(&self, input: &str) -> Vec<PaletteCommand> {
        let q = input.trim().to_lowercase();
        self.offered_commands()
            .into_iter()
            .filter(|command| command.matches(&q))
            .collect()
    }

    /// Per-section armable row counts in visual order:
    /// (open-tab matches, host autocomplete, commands). Mirrors the render
    /// filters exactly so ↑↓ can never arm a row that is not on screen.
    fn arming_counts(&self) -> (usize, usize, usize) {
        (
            self.palette_tab_suggestions(&self.input).len(),
            self.state.borrow().palette_suggestions.len(),
            self.filtered_commands(&self.input).len(),
        )
    }

    fn render_palette_commands(
        &self,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let strong = self.strong_command_match(input);
        let matches = self.filtered_commands(input);
        if matches.is_empty() {
            return None;
        }
        // ↑↓ arming continues into this section after tabs + autocomplete.
        let (tabs, auto, _) = self.arming_counts();
        let arm_base = tabs + auto;
        let selection = self.selection;
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(
                    matches
                        .into_iter()
                        .enumerate()
                        .map(|(ix, command)| {
                            let label = command.label();
                            let glyph = command.glyph();
                            // Armed when ↑↓ walked here, or — with no arming
                            // active — when the query IS this command (strong
                            // match), so Enter's target is always visible.
                            let armed = selection == arm_base + ix + 1
                                || (selection == 0 && strong == Some(command));
                            div()
                                .id(ElementId::Name(format!("palette-cmd-{ix}").into()))
                                .flex()
                                .items_center()
                                .gap(theme.space.sm)
                                .h(px(34.0))
                                .mx(theme.space.xs)
                                .px(px(10.0))
                                .rounded(theme.radius.sm)
                                .cursor_pointer()
                                .text_size(theme.text.sidebar_row)
                                .text_color(if armed {
                                    theme.text_primary
                                } else {
                                    theme.text_secondary
                                })
                                .when(armed, |row| row.bg(theme.surface_active))
                                .hover(|s| s.bg(theme.surface_hover))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.run_command(command, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(16.0))
                                        .child(crate::icons::icon(
                                            glyph,
                                            px(14.0),
                                            theme.text_muted,
                                        )),
                                )
                                .child(div().flex_1().child(label))
                        }),
                )
                .into_any_element(),
        )
    }

    /// Dispatch a palette command, then close the palette. Host commands
    /// emit here; root commands (sidebar, history panel, library, clipboard)
    /// go to the root via [`PaletteEvent::RunCommand`].
    fn run_command(&mut self, command: PaletteCommand, cx: &mut Context<Self>) {
        // Close FIRST so palette_closed is ordered before any command emitted
        // through the shared bridge FIFO.
        self.close(cx);
        match command.route() {
            CommandRoute::Host(event) => self.bridge.emit(event),
            CommandRoute::Root(root) => cx.emit(PaletteEvent::RunCommand(root)),
        }
    }

    /// A tab's leading favicon slot for the suggestion rows — thin adapter
    /// over [`components::FaviconSlot`], resolving the host-pushed PNG through
    /// this view's own decode cache.
    fn render_favicon_slot(&self, tab: &crate::state::Tab, theme: &Theme) -> gpui::AnyElement {
        let image = if tab.is_loading {
            // Loading wins over a cached favicon; skip the cache lookup.
            None
        } else {
            tab.favicon_png
                .as_ref()
                .map(|png| png.clone())
        };
        components::FaviconSlot::new(
            theme,
            ElementId::Name(format!("favicon-loader-{}", tab.key.uuid()).into()),
        )
        .image(image)
        .loading(tab.is_loading)
        .gutter(true)
        .into_any_element()
    }

    fn render_command_palette(
        &self,
        mode: PaletteMode,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let suggestions = self.palette_tab_suggestions(input);
        // §3.4 focus bloom: over 120ms the panel fades 0→1 and rises 6px, and
        // the scrim fades in on the same eased t.
        let bloom_e = eased_out_cubic(self.bloom_clock.progress(120.0));
        let rise = px(-6.0 * (1.0 - bloom_e));
        let mut overlay = components::dismiss_backdrop("palette-overlay")
            .bg(theme.overlay.alpha(theme.overlay.a * bloom_e))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close(cx);
                }),
            );
        overlay = overlay.child(
            components::menu_surface(theme)
                .id("palette")
                .w(px(560.0))
                .relative()
                .top(rise)
                // The panel is the SHARED menu glass exactly as menu_surface
                // built it: dual-kawase 40px backdrop blur + saturation +
                // the luminance clamp (the contrast-tested recipe). The old
                // flat `palette_bg` tint + 20px blur overrides predated that
                // recipe and let content behind the panel peer through.
                //
                // The panel is application state, not animation state. A
                // cold embedded timer may deliver its next tick late; keep
                // the palette visible on its first valid frame and reserve
                // the bloom clock for decorative rise/scrim motion.
                .rounded(theme.radius.lg)
                .overflow_hidden()
                // Clicks inside the palette must not reach the overlay's
                // close-on-click handler.
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(overlay_glass::panel_probe(
                    self.overlay_glass.clone(),
                    overlay_glass::OverlayGlassSurface::Palette,
                    theme.radius.lg,
                ))
                .child(self.render_palette_input_row(theme))
                .when(!suggestions.is_empty(), |palette| {
                    let selection = self.selection;
                    palette.child(
                        div()
                            .flex()
                            .flex_col()
                            .py(theme.space.xs)
                            .border_t_1()
                            .border_color(theme.border)
                            .children(suggestions.iter().enumerate().map(|(ix, tab)| {
                                let is_armed = selection == ix + 1;
                                let target = tab.key.clone();
                                let mut row = div()
                                    .id(ElementId::Name(format!("palette-suggestion-{ix}").into()))
                                    .flex()
                                    .items_center()
                                    .gap(theme.space.sm)
                                    .h(px(34.0))
                                    .mx(theme.space.xs)
                                    .px(px(10.0))
                                    .rounded(theme.radius.sm)
                                    .cursor_pointer()
                                    .text_size(theme.text.sidebar_row)
                                    .text_color(theme.text_secondary)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.bridge.emit(HostEvent::TabSelected {
                                                target: target.clone(),
                                            });
                                            this.close(cx);
                                        }),
                                    )
                                    .child(self.render_favicon_slot(tab, theme))
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .flex_none()
                                            .max_w(px(260.0))
                                            .child(tab.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(theme.text.section_header)
                                            .text_color(theme.text_muted)
                                            .child(format_url(&tab.url)),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(theme.text.section_header)
                                            .text_color(theme.text_muted)
                                            .child("Switch to Tab"),
                                    );
                                if is_armed {
                                    row =
                                        row.bg(theme.surface_active).text_color(theme.text_primary);
                                } else {
                                    row = row.hover(|s| s.bg(theme.surface_hover));
                                }
                                row
                            })),
                    )
                })
                .children(self.render_palette_autocomplete(theme, cx))
                // Command actions (New Space / Toggle Sidebar / Copy URL).
                .children(self.render_palette_commands(input, theme, cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(28.0))
                        .px(px(14.0))
                        .border_t_1()
                        .border_color(theme.border)
                        .text_color(theme.text_muted)
                        .child(match mode {
                            PaletteMode::Navigate => "Navigate",
                            PaletteMode::NewTab => "New Tab",
                            PaletteMode::Closed => "",
                        })
                        .child({
                            // Key hints as Lucide glyphs (icons.rs), not
                            // unicode text: 11px icons on the section-header
                            // hint size, icon→label gaps from the spacing
                            // scale. Escape has no lucide glyph — it stays a
                            // small "esc" word on the same hint size.
                            let hint_icon = |name: &'static str| {
                                crate::icons::icon(name, px(11.0), theme.text_muted)
                            };
                            let mut hints = div().flex().items_center().gap(theme.space.lg);
                            if !suggestions.is_empty() {
                                hints = hints.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme.space.sm)
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(theme.space.xs)
                                                .child(hint_icon(crate::icons::ARROW_UP))
                                                .child(hint_icon(crate::icons::ARROW_DOWN)),
                                        )
                                        .child("Select"),
                                );
                            }
                            hints = hints.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme.space.sm)
                                    .child(hint_icon(crate::icons::CORNER_DOWN_LEFT))
                                    .child("Go"),
                            );
                            hints = hints.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme.space.sm)
                                    .child(div().text_size(theme.text.section_header).child("esc"))
                                    .child("Close"),
                            );
                            hints
                        }),
                ),
        );
        overlay
    }

    /// The palette's location field. Its editing surface is the reusable GPUI
    /// component; this wrapper only supplies Tangent's search affordance and
    /// chrome sizing.
    fn render_palette_input_row(&self, theme: &Theme) -> impl IntoElement + use<> {
        div()
            .flex()
            .items_center()
            .h(px(48.0))
            .px(px(14.0))
            .text_size(theme.text.palette_input)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(18.0))
                    .mr(theme.space.md)
                    .child(crate::icons::icon(
                        crate::icons::SEARCH,
                        px(15.0),
                        theme.text_muted,
                    )),
            )
            .child(
                div()
                    .id("palette-production-input")
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.text_primary)
                    .child(crate::components::caret_follows_text())
                    .child(
                        Input::new(&self.palette_input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
            )
    }
}

impl Render for PaletteView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.mode == PaletteMode::Closed {
            return gpui::Empty.into_any_element();
        }
        // Scoped borrows, cloned out: no RefCell borrow may live across the
        // listeners built below.
        let theme = self.theme.borrow().clone();
        let input = self.input.clone();
        self.render_command_palette(self.mode, &input, &theme, cx)
            .into_any_element()
    }
}

#[cfg(test)]
mod command_tests {
    use super::{CommandRoute, PaletteCommand, offered_commands};

    /// commands were matched by English label with a `_ => {}` arm, so
    /// a renamed label went silently dead. Each variant now routes, and the
    /// labels stay distinct so a click names one command.
    #[test]
    fn every_command_routes_and_labels_are_distinct() {
        let mut labels: Vec<&str> = PaletteCommand::ALL.iter().map(|c| c.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), PaletteCommand::ALL.len());
        for command in PaletteCommand::ALL {
            match command.route() {
                CommandRoute::Host(_) | CommandRoute::Root(_) => {}
            }
        }
    }

    #[test]
    fn a_sealed_window_offers_no_durable_command() {
        let sealed = offered_commands(true);
        assert!(!sealed.contains(&PaletteCommand::NewSpace));
        assert!(!sealed.contains(&PaletteCommand::AddToReadingList));
        assert!(sealed.contains(&PaletteCommand::PictureInPicture));
        assert_eq!(offered_commands(false).len(), PaletteCommand::ALL.len());
    }

    #[test]
    fn a_keyword_strongly_matches_its_command() {
        assert!(PaletteCommand::PictureInPicture.strongly_matches("pip"));
        assert!(PaletteCommand::History.strongly_matches("hist"));
        assert!(!PaletteCommand::History.strongly_matches("story"));
    }
}
