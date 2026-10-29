//! Command palette: open/close lifecycle, suggestions, commands, rendering.
//!
//! The palette is its own child entity ([`PaletteView`], E3 of the entity
//! split): it owns the mode/query/selection state that used to live in
//! [`WindowState`], the gpui-component [`InputState`] editing surface (and its
//! subscription), and its own entry ([`anim::Presence`]). Host omnibox suggestions stay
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
    /// A tab in another space was chosen. The view has closed; the root
    /// switches space through its one gateway (and its motion), then selects
    /// the tab, which the host queues behind the space.
    SwitchToTab {
        space: uuid::Uuid,
        target: crate::state::TabTarget,
    },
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
    /// The panel's entry: it fades in rising [`anim::PANEL_RISE`]. A close is
    /// a cut, so this resets with it.
    presence: anim::Presence,
    /// Production GPUI text input used by the command palette. Clipboard,
    /// selection, IME composition, cursor movement, mouse selection, and the
    /// blinking caret all stay inside the reusable component instead of being
    /// reimplemented by Tangent's chrome.
    palette_input: Entity<InputState>,
    _input_subscription: gpui::Subscription,
}

/// One palette row: an open-tab match, a suggestion or a command, in the
/// shared [`components::list_row`] language.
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
    components::list_row(theme, id, armed).on_mouse_move(cx.listener(move |this, _, _, cx| {
        if this.selection != arm {
            this.selection = arm;
            cx.notify();
        }
    }))
}

/// A space's dot beside its name: the tone its own armed rows wear
/// ([`components::list_armed_fill`] there), so the colour you are about to
/// switch into is the colour you saw.
fn space_dot(space: &crate::state::Space) -> gpui::Div {
    let (seed, chroma) = space.theme.manifold_seed();
    let tone = crate::theme::IdentityRamp::resolve(seed, chroma).shaded;
    div().flex_none().size(px(8.0)).rounded_full().bg(tone)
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
            cx.new(|cx| InputState::new(window, cx).placeholder(super::page_identity::ADDRESS_PLACEHOLDER));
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
            presence: anim::Presence::default(),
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
        let initial_value = self.input.clone();
        self.palette_input.update(cx, |input, cx| {
            input.set_value(initial_value, window, cx);
            input.focus(window, cx);
        });
        if mode == PaletteMode::Navigate {
            // `set_value` deliberately resets selection. Dispatch the input
            // component's own SelectAll action after focus so Cmd-L preserves
            // native left/right collapse and replacement behavior.
            window.dispatch_action(Box::new(SelectAll), cx);
        }
        self.presence.set(true, cx, |view| &view.presence);
        cx.notify();
    }

    /// Close the palette. Deliberately NOT idempotence-guarded: the host's
    /// `tangent_gpui_window_close_palette` has always received a
    /// palette_closed echo even when the palette was already closed
    /// (palette_closed → C++ StopPaletteAutocomplete; the deferred FIFO
    /// covers the reentrancy).
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.mode = PaletteMode::Closed;
        // ⎋ is a scissor cut: no exit animation.
        self.presence = anim::Presence::default();
        self.bridge.emit(HostEvent::PaletteClosed);
        cx.emit(PaletteEvent::Closed);
        cx.notify();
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
                let armed = self.armed();
                self.selection = if keystroke.key == "down" { (armed + 1).min(count) } else { armed.saturating_sub(1) };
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
        let state = self.state.borrow();
        let Some(active_space_id) = state.active_space_id else {
            return Vec::new();
        };
        // Nothing typed yet (⌘L still holds the page's own address): the
        // window's other spaces' open tabs, each row saying which space.
        if query.is_empty() || (self.mode == PaletteMode::Navigate && input == state.url_text) {
            return state.other_spaces_tabs(MAX_SUGGESTIONS);
        }
        // A typed query searches the active space's tabs.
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

    /// Switch to a suggested tab, through the root when it lives in another
    /// space.
    fn choose_tab(&mut self, tab: &crate::state::Tab, cx: &mut Context<Self>) {
        let target = tab.key.clone();
        if self.state.borrow().active_space_id == Some(tab.space_id) {
            self.bridge.emit(HostEvent::TabSelected { target });
        } else {
            cx.emit(PaletteEvent::SwitchToTab { space: tab.space_id, target });
        }
        self.close(cx);
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let (mode, input, selection) = (self.mode, self.input.clone(), self.armed());
        if input.is_empty() && selection == 0 {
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
                    self.choose_tab(tab, cx);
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
        let selection = self.armed();
        let query = self.input.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .children(suggestions.into_iter().enumerate().map(|(ix, sug)| {
                    use crate::state::PaletteSuggestionKind::*;
                    // The glyph says what the row does; a page also says
                    // where it goes. A search needs no caption: its glyph
                    // and its words are the whole story.
                    let (glyph, detail) = match sug.kind {
                        Search => (crate::icons::SEARCH, None),
                        History => (crate::icons::HISTORY, Some(format_url(&sug.url))),
                        Url => (crate::icons::GLOBE, Some(format_url(&sug.url))),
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
                        .child(components::list_row_glyph(theme, glyph, armed))
                        .child(components::list_row_title(theme, &sug.title, &query, armed))
                        .children(detail.map(|detail| components::list_row_detail(theme, detail, armed).flex_1()))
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

    /// The row Enter acts on, which is the one that looks selected: the row
    /// the keyboard or pointer picked, else a command the query names
    /// outright, else the first. Only an empty list arms nothing.
    fn armed(&self) -> usize {
        let (tabs, auto, cmds) = self.arming_counts();
        let strong = self.strong_command_match(&self.input)
            .and_then(|command| self.filtered_commands(&self.input).iter().position(|c| *c == command));
        match self.selection {
            0 => strong.map_or(usize::from(tabs + auto + cmds > 0), |ix| tabs + auto + ix + 1),
            picked => picked,
        }
    }

    fn render_palette_commands(
        &self,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let matches = self.filtered_commands(input);
        if matches.is_empty() {
            return None;
        }
        // ↑↓ arming continues into this section after tabs + autocomplete.
        let (tabs, auto, _) = self.arming_counts();
        let arm_base = tabs + auto;
        let selection = self.armed();
        Some(
            div()
                .flex()
                .flex_col()
                .children(matches.into_iter().enumerate().map(|(ix, command)| {
                    let row = crate::commands::row(command);
                    let label = row.label_str();
                    let glyph = row
                        .palette
                        .map_or(crate::icons::SEARCH, |entry| entry.glyph);
                    let key = row.key.map(crate::commands::Key::glyphs);
                    let arm = arm_base + ix + 1;
                    let armed = selection == arm;
                    palette_row(theme, format!("palette-cmd-{ix}"), arm, armed, cx)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.run_command(command, cx);
                            }),
                        )
                        .child(components::list_row_glyph(theme, glyph, armed))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(components::list_row_title(theme, label, input, armed)),
                        )
                        // The same key the menu bar shows (both read the
                        // command table), said on the armed row only.
                        .children(key.filter(|_| armed).map(|key| components::list_row_detail(theme, key, armed).flex_none()))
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

    /// The open bar: the input, then open-tab matches, host suggestions and
    /// commands under one hairline.
    fn render_command_palette(
        &self,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let suggestions = self.palette_tab_suggestions(input);
        let (tabs, auto, cmds) = self.arming_counts();
        let has_results = tabs + auto + cmds > 0;
        // The scrim fades in with the panel.
        let visibility = self.presence.visibility();
        let mut overlay = components::dismiss_backdrop("palette-overlay")
            .bg(theme.overlay.alpha(theme.overlay.a * visibility))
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
        overlay = overlay.child(components::presented(
            components::list_panel(theme, &self.overlay_glass)
                .id("palette")
                // The panel is the SHARED menu glass exactly as menu_surface
                // built it: dual-kawase backdrop blur + saturation +
                // the luminance clamp (the contrast-tested recipe). The old
                // flat `palette_bg` tint + 20px blur overrides predated that
                // recipe and let content behind the panel peer through.
                //
                // The panel is application state, not animation state. A
                // cold embedded timer may deliver its next tick late; keep
                // the palette visible on its first valid frame and reserve
                // the bloom clock for decorative rise/scrim motion.
                .overflow_hidden()
                // Clicks inside the palette must not reach the overlay's
                // close-on-click handler.
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(components::search_field(
                    theme,
                    "palette-production-input",
                    &self.palette_input,
                ))
                // One hairline, under the input, and only over results. The
                // sections below run on without rules: their glyphs already
                // say which is which.
                .when(has_results, |palette| {
                    palette.child(div().h(px(1.0)).mb(theme.space.md).bg(theme.border))
                })
                .when(!suggestions.is_empty(), |palette| {
                    let selection = self.armed();
                    let (spaces, active_space) = {
                        let state = self.state.borrow();
                        (state.presented_spaces(), state.active_space_id)
                    };
                    palette.child(
                        div()
                            .flex()
                            .flex_col()
                            .children(suggestions.iter().enumerate().map(|(ix, tab)| {
                                let arm = ix + 1;
                                let armed = selection == arm;
                                let chosen = tab.clone();
                                let elsewhere = spaces
                                    .iter()
                                    .find(|space| Some(tab.space_id) != active_space && space.id == tab.space_id);
                                palette_row(
                                    theme,
                                    format!("palette-suggestion-{ix}"),
                                    arm,
                                    armed,
                                    cx,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| this.choose_tab(&chosen, cx)),
                                )
                                // The row's gap spaces it; no slot gutter on top.
                                .child(components::FaviconSlot::for_tab(theme, tab).gutter(false).size(px(components::LIST_ROW_SLOT)))
                                .child(components::list_row_title(theme, &tab.title, input, armed))
                                .child(div().flex_1())
                                // A row in another space keeps its space's dot,
                                // faint at rest. The armed row says what Enter
                                // does: change tabs (and spaces), not load.
                                .children(elsewhere.map(|space| space_dot(space).opacity(if armed { 1.0 } else { 0.5 })))
                                .children(armed.then(|| {
                                    let action = elsewhere.map_or("Switch to Tab".into(), |space| space.name.clone());
                                    components::list_row_detail(theme, action, armed).flex_none()
                                }))
                            })),
                    )
                })
                .children(self.render_palette_autocomplete(theme, cx))
                // Command actions (New Space / Toggle Sidebar / Copy URL).
                .children(self.render_palette_commands(input, theme, cx))
                // The list breathes as much below its last row as the armed
                // fill is inset from the panel's sides.
                .when(has_results, |palette| palette.pb(theme.space.md)),
            &self.presence,
            components::PanelAnchor::Below,
        ));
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
        self.render_command_palette(&input, &theme, cx)
            .into_any_element()
    }
}
