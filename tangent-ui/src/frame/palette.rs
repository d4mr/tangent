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
use crate::commands::Command;
use crate::host_event::HostEvent;
use gpui_component::input::{InputEvent, InputState, SelectAll};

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
    /// A command was chosen. The view has ALREADY closed itself —
    /// palette_closed must reach the host before any command that re-grabs
    /// key focus — and the root runs it through [`BrowserFrame::run_command`],
    /// the one executor the menu bar and the keyboard reach too.
    RunCommand(Command),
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

/// One palette row: an open-tab match, a suggestion or a command.
///
/// There is one highlight, never two: the pointer arms the row it MOVES over
/// (a list re-laying out under a resting pointer arms nothing), so the
/// keyboard and the mouse share a single selection and Enter always acts on
/// the row that looks selected. `arm` is the row's selection index.
fn palette_row(
    theme: &Theme,
    id: String,
    arm: usize,
    armed: bool,
    cx: &mut Context<PaletteView>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(ElementId::Name(id.into()))
        .flex()
        .items_center()
        .gap(theme.space.md)
        .h(px(36.0))
        .mx(theme.space.sm)
        .px(px(10.0))
        .rounded(theme.radius.md)
        .cursor_pointer()
        .text_size(theme.text.sidebar_row)
        .text_color(if armed {
            theme.text_primary
        } else {
            theme.text_secondary
        })
        .when(armed, |row| row.bg(theme.surface_active))
        .on_mouse_move(cx.listener(move |this, _, _, cx| {
            if this.selection != arm {
                this.selection = arm;
                cx.notify();
            }
        }))
}

/// A row's leading 16px slot: a glyph centred where a favicon would sit, so
/// every title in the list starts on one edge.
fn row_glyph(theme: &Theme, glyph: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.0))
        .child(crate::icons::icon(glyph, px(14.0), theme.text_muted))
}

/// A row's title, with the typed query picked out where it occurs: the eye
/// lands on why this row matched.
fn row_title(theme: &Theme, text: &str, query: &str) -> impl IntoElement {
    let text: gpui::SharedString = text.to_owned().into();
    let highlights = match_range(&text, query).map(|range| {
        (
            range,
            gpui::HighlightStyle {
                color: Some(theme.text_primary),
                font_weight: Some(gpui::FontWeight::SEMIBOLD),
                ..Default::default()
            },
        )
    });
    div()
        .flex_none()
        .max_w(px(320.0))
        .min_w_0()
        .truncate()
        .child(gpui::StyledText::new(text).with_highlights(highlights))
}

/// The muted text after a title (a host, "Search").
fn row_detail(theme: &Theme, text: impl Into<gpui::SharedString>) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(theme.text.section_header)
        .text_color(theme.text_muted)
        .child(text.into())
}

/// The armed row's trailing return glyph: what Enter will do, said where it
/// will happen.
fn return_hint(theme: &Theme) -> impl IntoElement {
    crate::icons::icon(crate::icons::CORNER_DOWN_LEFT, px(12.0), theme.text_muted)
}

/// Where `query` first occurs in `text`, ignoring case. `None` when it does
/// not, or when lowercasing moved byte offsets (a highlight must land on the
/// characters it names, or not at all).
fn match_range(text: &str, query: &str) -> Option<std::ops::Range<usize>> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return None;
    }
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return None;
    }
    let start = lower.find(&query)?;
    let end = start + query.len();
    (text.is_char_boundary(start) && text.is_char_boundary(end)).then_some(start..end)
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
        let query = self.input.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .py(theme.space.xs)
                .border_t_1()
                .border_color(theme.border)
                .children(suggestions.into_iter().enumerate().map(|(ix, sug)| {
                    use crate::state::PaletteSuggestionKind::*;
                    // The glyph says what the row does; the detail says where
                    // it goes. A search names its engine's verb, a page its
                    // host.
                    let (glyph, detail) = match sug.kind {
                        Search => (crate::icons::SEARCH, "Search".to_string()),
                        History => (crate::icons::HISTORY, format_url(&sug.url)),
                        Url => (crate::icons::GLOBE, format_url(&sug.url)),
                    };
                    let url = sug.url.clone();
                    let arm = tab_count + ix + 1;
                    let armed = selection == arm;
                    palette_row(theme, format!("palette-sug-{ix}"), arm, armed, cx)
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
                        .child(row_glyph(theme, glyph))
                        .child(row_title(theme, &sug.title, &query))
                        .child(row_detail(theme, detail))
                        .when(armed, |row| row.child(return_hint(theme)))
                }))
                .into_any_element(),
        )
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
        crate::commands::palette_commands(self.state.borrow().seal.refuses_durable())
    }

    /// Commands matching the query — the EXACT filter
    /// `render_palette_commands` renders, shared so the ↑↓ arming index and
    /// the rendered rows can never disagree.
    fn filtered_commands(&self, input: &str) -> Vec<Command> {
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
                .children(matches.into_iter().enumerate().map(|(ix, command)| {
                    let row = crate::commands::row(command);
                    let label = row.label_str();
                    let glyph = row
                        .palette
                        .map_or(crate::icons::SEARCH, |entry| entry.glyph);
                    let key = row.key.map(crate::commands::Key::glyphs);
                    // Armed when ↑↓ or the pointer walked here, or — with
                    // nothing armed — when the query IS this command (strong
                    // match), so Enter's target is always visible.
                    let arm = arm_base + ix + 1;
                    let armed = selection == arm || (selection == 0 && strong == Some(command));
                    palette_row(theme, format!("palette-cmd-{ix}"), arm, armed, cx)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.run_command(command, cx);
                            }),
                        )
                        .child(row_glyph(theme, glyph))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(row_title(theme, &label, input)),
                        )
                        // The same key the menu bar shows: both read the
                        // command table.
                        .children(key.map(|key| {
                            div()
                                .text_size(theme.text.section_header)
                                .text_color(theme.text_muted)
                                .child(key)
                        }))
                        .when(armed, |row| row.child(return_hint(theme)))
                }))
                .into_any_element(),
        )
    }

    /// Close the palette, then hand the command to the root's one executor
    /// ([`PaletteEvent::RunCommand`]).
    fn run_command(&mut self, command: Command, cx: &mut Context<Self>) {
        // Close FIRST so palette_closed is ordered before any command emitted
        // through the shared bridge FIFO.
        self.close(cx);
        cx.emit(PaletteEvent::RunCommand(command));
    }

    /// A tab's leading favicon slot for the suggestion rows — thin adapter
    /// over [`components::FaviconSlot`], resolving the host-pushed PNG through
    /// this view's own decode cache.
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
                .child(components::search_field(
                    theme,
                    "palette-production-input",
                    &self.palette_input,
                ))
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
                                let arm = ix + 1;
                                let armed = selection == arm;
                                let target = tab.key.clone();
                                palette_row(
                                    theme,
                                    format!("palette-suggestion-{ix}"),
                                    arm,
                                    armed,
                                    cx,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.bridge.emit(HostEvent::TabSelected {
                                            target: target.clone(),
                                        });
                                        this.close(cx);
                                    }),
                                )
                                .child(components::FaviconSlot::for_tab(theme, tab))
                                .child(row_title(theme, &tab.title, input))
                                .child(row_detail(theme, format_url(&tab.url)))
                                // Always said, armed or not: Enter on this
                                // row changes tabs, it does not load a page.
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(theme.text.section_header)
                                        .text_color(theme.text_muted)
                                        .child("Switch to Tab"),
                                )
                                .when(armed, |row| row.child(return_hint(theme)))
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
                            let (tabs, auto, cmds) = self.arming_counts();
                            if tabs + auto + cmds > 0 {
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
mod tests {
    use super::match_range;

    #[test]
    fn the_typed_query_is_found_whatever_its_case() {
        assert_eq!(match_range("GitHub Issues", "hub"), Some(3..6));
        assert_eq!(match_range("GitHub Issues", "  ISS "), Some(7..10));
        assert_eq!(match_range("GitHub", ""), None);
        assert_eq!(match_range("GitHub", "lab"), None);
    }

    /// A highlight must land on the characters it names. Where lowercasing
    /// changes byte lengths the offsets no longer line up, so there is none.
    #[test]
    fn no_highlight_where_case_folding_moves_the_bytes() {
        assert_eq!(match_range("İstanbul guide", "guide"), None);
        assert_eq!(match_range("café menu", "menu"), Some(6..10));
    }
}
