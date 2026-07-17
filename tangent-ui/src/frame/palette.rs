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
    /// A cross-region palette command was chosen (by label). The view has
    /// ALREADY closed itself — palette_closed must reach the host before any
    /// command that re-grabs key focus — and the root executes the command
    /// via [`BrowserFrame::run_palette_command`].
    RunCommand(String),
}

impl gpui::EventEmitter<PaletteEvent> for PaletteView {}

pub(super) struct PaletteView {
    /// Shared per-window state — read for tabs/account/archived/url_text and
    /// the host-pushed `palette_suggestions`; written only to keep the legacy
    /// `WindowState::palette_mode` mirror in sync (see [`Self::open`]). Never
    /// the root entity handle: the root may update this view, never the
    /// reverse.
    state: Rc<RefCell<WindowState>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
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
    /// This view's own favicon decode cache for the switch-to-tab suggestion
    /// rows (the root's `image_cache` is root-owned; a suggestion favicon
    /// decoding once per cache is negligible).
    favicon_cache: FaviconCache,
}

impl BrowserFrame {
    /// Open the command palette. Delegate with the historical signature —
    /// `tangent_gpui_window_open_palette` (lib.rs) and the chrome's URL-bar /
    /// New Tab click paths all call through the frame.
    pub fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        self.palette
            .update(cx, |palette, cx| palette.open(mode, window, cx));
        // The root paints the New Tab button's active state and the landing
        // launcher — a child notify alone doesn't dirty it.
        cx.notify();
    }

    /// Close the command palette. Delegate with the historical signature —
    /// `tangent_gpui_window_close_palette` (lib.rs) and the landing page call
    /// through the frame.
    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette.update(cx, |palette, cx| palette.close(cx));
        cx.notify();
    }

    /// Spawn a foreground timer that toggles the caret roughly twice a second
    /// while the palette is open. Held in `blink_clock`; stopping it (on
    /// close) cancels the loop. Degrades to a solid caret if the executor
    /// never pumps the timer in this embedded host.
    ///
    /// Root-owned: the callers are the rename/note/library editors (their
    /// carets read `BrowserFrame::blink_on`). The loop guard reads the
    /// `WindowState::palette_mode` write-through mirror ([`PaletteView`] keeps
    /// it in sync) because the `live` closure has no `cx` to reach the view.
    pub(super) fn start_caret_blink(&mut self, cx: &mut Context<Self>) {
        self.blink_clock.start_every(530, cx, |frame| {
            if frame.state.borrow().palette_mode == PaletteMode::Closed {
                frame.blink_on = true;
                return false;
            }
            frame.blink_on = !frame.blink_on;
            true
        });
    }

    /// Execute a cross-region palette command by its label — the arms that
    /// touch root-owned regions (sidebar animation, history panel entity,
    /// library, clipboard). Reached via [`PaletteEvent::RunCommand`]; the
    /// view already closed itself BEFORE emitting (palette_closed must fire
    /// before any command that re-grabs key focus), so this must not close
    /// again — a second close would emit a duplicate palette_closed.
    pub(super) fn run_palette_command(&mut self, label: &str, cx: &mut Context<Self>) {
        match label {
            "Toggle Sidebar" => self.toggle_sidebar_animated(cx),
            "Copy Current URL" => {
                let url = self.state.borrow().url_text.clone();
                if !url.is_empty() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(url));
                }
            }
            "History" => self.open_history_panel(cx),
            "Downloads" => self.open_library(crate::state::LibrarySection::Downloads, cx),
            _ => {}
        }
    }
}

impl PaletteView {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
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
                    this.bridge.emit(HostEvent::PaletteQuery { input: value });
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
            mode: PaletteMode::Closed,
            input: String::new(),
            selection: 0,
            bloom_clock: AnimClock::new(),
            palette_input,
            _input_subscription: input_subscription,
            favicon_cache: FaviconCache(Rc::new(RefCell::new(std::collections::HashMap::new()))),
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.mode != PaletteMode::Closed
    }

    pub(super) fn mode(&self) -> PaletteMode {
        self.mode
    }

    /// The live query text (mirrored from the input component). The root
    /// reads it for the landing page's focus frost.
    pub(super) fn input_text(&self) -> &str {
        &self.input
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
        {
            let mut state = self.state.borrow_mut();
            // Write-through mirror: `WindowState::palette_mode` stays in sync
            // for the one foreign reader left, the loop guard in
            // `BrowserFrame::start_caret_blink` (rename/note/library carets).
            state.palette_mode = mode;
            state.palette_suggestions.clear();
        }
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
        self.bridge.emit(HostEvent::PaletteOpened);
        cx.notify();
    }

    /// Close the palette. Deliberately NOT idempotence-guarded: the host's
    /// `tangent_gpui_window_close_palette` has always received a
    /// palette_closed echo even when the palette was already closed
    /// (palette_closed → C++ StopPaletteAutocomplete; the deferred FIFO
    /// covers the reentrancy).
    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.mode = PaletteMode::Closed;
        // Write-through mirror — see `open`.
        self.state.borrow_mut().palette_mode = PaletteMode::Closed;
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
            // The empty state has nothing behind the palette — it is the
            // page. Escape must not strand the user on blank frost.
            "escape" if !self.state.borrow().empty_state => self.close(cx),
            "escape" => {}
            // The reusable input emits PressEnter; handling it there avoids
            // submitting twice when its key binding also receives this event.
            "enter" | "return" => {}
            "down" | "up" => {
                // ↑↓ arms across EVERY section in visual order: open-tab
                // matches, host autocomplete rows, command actions, archived
                // reopens. `arming_counts` mirrors each section's render
                // filter exactly so the index math never drifts.
                let (tabs, auto, cmds, arch) = self.arming_counts();
                let count = tabs + auto + cmds + arch;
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
            .tabs_for_space(active_space_id)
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
        // command rows run, archived rows reopen. Ranges follow the visual
        // section order (see `arming_counts`).
        if selection > 0 {
            let (tabs, auto, cmds, _arch) = self.arming_counts();
            let ix = selection - 1;
            if ix < tabs {
                if let Some(tab) = self.palette_tab_suggestions(&input).get(ix) {
                    self.bridge.emit(HostEvent::TabSelected {
                        tab_id: tab.id.to_string(),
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
                let label = self
                    .filtered_command_labels(&input)
                    .into_iter()
                    .nth(ix - tabs - auto);
                if let Some(label) = label {
                    self.run_command(&label, cx);
                    return;
                }
            } else if let Some(&index) = self
                .filtered_archived_indices(&input)
                .get(ix - tabs - auto - cmds)
            {
                self.bridge.emit(HostEvent::TabReopenArchived { index });
                self.close(cx);
                return;
            }
        }
        // A strong command match outranks search: "pip" runs Picture in
        // Picture, it doesn't Google pip.
        if let Some(command) = self.strong_command_match(&input) {
            self.run_command(&command, cx);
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

    fn strong_command_match(&self, input: &str) -> Option<String> {
        let q = input.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        self.palette_command_defs()
            .into_iter()
            .find_map(|(label, kw, _)| {
                let label_lc = label.to_lowercase();
                if kw.split_whitespace().any(|w| w == q) || label_lc.starts_with(&q) {
                    Some(label)
                } else {
                    None
                }
            })
    }

    /// (label, keywords, glyph) for every palette command in rank order.
    fn palette_command_defs(&self) -> Vec<(String, String, &'static str)> {
        let mut commands: Vec<(String, String, &'static str)> = vec![
            (
                "New Space",
                "new space create workspace",
                crate::icons::PLUS,
            ),
            (
                "Toggle Sidebar",
                "toggle sidebar hide show panel",
                crate::icons::PANEL_LEFT,
            ),
            (
                "Copy Current URL",
                "copy url link address",
                crate::icons::LINK,
            ),
            (
                "Boost This Site",
                "boost css customize site style",
                crate::icons::SLIDERS,
            ),
            (
                "Add to Reading List",
                "reading list read later save article",
                crate::icons::BOOKMARK_PLUS,
            ),
            (
                "New Note",
                "new note quick capture write jot",
                crate::icons::STICKY_NOTE,
            ),
            (
                "History",
                "history visited recent browsing back",
                crate::icons::HISTORY,
            ),
            (
                "Downloads",
                "downloads files library saved disk",
                crate::icons::DOWNLOAD,
            ),
            (
                "Picture in Picture",
                "pip video pop out floating picture",
                crate::icons::PIP,
            ),
            (
                "Settings",
                "settings preferences options configure passwords autofill privacy",
                crate::icons::SETTINGS,
            ),
            (
                "Extensions",
                "extensions addons manage install",
                crate::icons::PUZZLE,
            ),
        ]
        .into_iter()
        .map(|(l, k, g)| (l.to_string(), k.to_string(), g))
        .collect();
        if let Some(account) = self.state.borrow().account.as_ref() {
            if account.signed_in {
                commands.push((
                    "Account Settings".into(),
                    "account settings sync google profile sign out".into(),
                    crate::icons::USER_ROUND,
                ));
            } else {
                commands.push((
                    "Sign in to Google".into(),
                    "sign in account google sync login".into(),
                    crate::icons::USER_ROUND,
                ));
            }
        }
        commands
    }

    /// Command labels matching the query — the EXACT filter
    /// `render_palette_commands` renders, shared so the ↑↓ arming index and
    /// the rendered rows can never disagree.
    fn filtered_command_labels(&self, input: &str) -> Vec<String> {
        let q = input.trim().to_lowercase();
        self.palette_command_defs()
            .iter()
            .filter(|(label, kw, _)| {
                q.is_empty() || label.to_lowercase().contains(&q) || kw.contains(&q)
            })
            .map(|(label, _, _)| label.clone())
            .collect()
    }

    /// Original archive indices matching the query — the EXACT filter (and
    /// cap) `render_palette_archived` renders.
    fn filtered_archived_indices(&self, input: &str) -> Vec<usize> {
        let q = input.trim().to_lowercase();
        self.state
            .borrow()
            .archived_tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.url.to_lowercase().contains(&q)
            })
            .take(5)
            .map(|(index, _)| index)
            .collect()
    }

    /// Per-section armable row counts in visual order:
    /// (open-tab matches, host autocomplete, commands, archived).
    fn arming_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.palette_tab_suggestions(&self.input).len(),
            self.state.borrow().palette_suggestions.len(),
            self.filtered_command_labels(&self.input).len(),
            self.filtered_archived_indices(&self.input).len(),
        )
    }

    fn render_palette_commands(
        &self,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let commands = self.palette_command_defs();
        let strong = self.strong_command_match(input);
        let q = input.trim().to_lowercase();
        let matches: Vec<&(String, String, &'static str)> = commands
            .iter()
            .filter(|(label, kw, _)| {
                q.is_empty() || label.to_lowercase().contains(&q) || kw.contains(&q)
            })
            .collect();
        if matches.is_empty() {
            return None;
        }
        // ↑↓ arming continues into this section after tabs + autocomplete.
        let (tabs, auto, _, _) = self.arming_counts();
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
                        .map(|(ix, (label, _, glyph))| {
                            let label = label.to_string();
                            let glyph = *glyph;
                            let action = label.clone();
                            // Armed when ↑↓ walked here, or — with no arming
                            // active — when the query IS this command (strong
                            // match), so Enter's target is always visible.
                            let armed = selection == arm_base + ix + 1
                                || (selection == 0 && strong.as_deref() == Some(label.as_str()));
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
                                        this.run_command(&action, cx);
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

    fn render_palette_archived(
        &self,
        input: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let archived = self.state.borrow().archived_tabs.clone();
        if archived.is_empty() {
            return None;
        }
        let q = input.trim().to_lowercase();
        // Keep the ORIGINAL index (the host reopens by index) while filtering.
        let matches: Vec<(usize, crate::state::ArchivedTab)> = archived
            .into_iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.url.to_lowercase().contains(&q)
            })
            .take(5)
            .collect();
        if matches.is_empty() {
            return None;
        }
        // ↑↓ arming continues into this final section.
        let (tabs, auto, cmds, _) = self.arming_counts();
        let arm_base = tabs + auto + cmds;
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
                        .map(|(row_ix, (index, tab))| {
                            let is_armed = selection == arm_base + row_ix + 1;
                            let mut row = div()
                                .id(ElementId::Name(format!("palette-archived-{index}").into()))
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
                                        this.bridge.emit(HostEvent::TabReopenArchived { index });
                                        this.close(cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(16.0))
                                        .child(crate::icons::icon(
                                            crate::icons::ROTATE_CW,
                                            px(13.0),
                                            theme.text_muted,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .max_w(px(280.0))
                                        .text_color(theme.text_primary)
                                        .child(tab.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_size(theme.text.section_header)
                                        .text_color(theme.text_muted)
                                        .child("Archived"),
                                );
                            if is_armed {
                                row = row.bg(theme.surface_active).text_color(theme.text_primary);
                            } else {
                                row = row.hover(|s| s.bg(theme.surface_hover));
                            }
                            row
                        }),
                )
                .into_any_element(),
        )
    }

    /// Dispatch a palette command by its label, then close the palette.
    /// Pure host-emit commands run here; cross-region commands (root-owned
    /// regions: sidebar, history panel, library, clipboard) are forwarded to
    /// the root via [`PaletteEvent::RunCommand`].
    fn run_command(&mut self, label: &str, cx: &mut Context<Self>) {
        // Close FIRST so palette_closed (gpui_wants_keys_ = false) fires BEFORE
        // any command that re-grabs key focus (e.g. Boost opens an editor whose
        // boost_editor_requested sets gpui_wants_keys_ = true — it must win).
        // The bridge FIFO also orders the root-run commands' emits after it.
        self.close(cx);
        match label {
            "New Space" => self.bridge.emit(HostEvent::SpaceCreateRequested),
            // Host resolves the active origin + current boost, then pushes back
            // via open_boost_editor to show the panel.
            "Boost This Site" => self.bridge.emit(HostEvent::BoostEditorRequested),
            // Host adds the active tab's URL+title to the profile's ReadingList.
            "Add to Reading List" => self.bridge.emit(HostEvent::ReadingListAdd),
            // Host inserts an empty note in the active space + calls open_note.
            "New Note" => self.bridge.emit(HostEvent::NoteCreate),
            "Sign in to Google" => self.bridge.emit(HostEvent::AccountSignin),
            "Account Settings" => self.bridge.emit(HostEvent::AccountSettings),
            "Picture in Picture" => self.bridge.emit(HostEvent::PipToggle),
            // Chromium's own WebUI pages carry the deep settings surface; the
            // host resolves these through the same navigate path as typed URLs.
            "Settings" => self.bridge.emit(HostEvent::Navigate {
                target: "new_tab",
                input: "chrome://settings".into(),
            }),
            "Extensions" => self.bridge.emit(HostEvent::Navigate {
                target: "new_tab",
                input: "chrome://extensions".into(),
            }),
            // Cross-region commands: the ROOT executes these via
            // `BrowserFrame::run_palette_command`.
            "Toggle Sidebar" | "Copy Current URL" | "History" | "Downloads" => {
                cx.emit(PaletteEvent::RunCommand(label.to_string()));
            }
            _ => {}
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
                .map(|png| self.favicon_cache.get_or_insert(png))
        };
        components::FaviconSlot::new(
            theme,
            ElementId::Name(format!("favicon-loader-{}", tab.id).into()),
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
        inline_over_island: bool,
        sidebar_width: gpui::Pixels,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let suggestions = self.palette_tab_suggestions(input);
        // §3.4 focus bloom: over 120ms the panel fades 0→1 and rises 6px, and
        // (overlay mode) the scrim fades in on the same eased t. Base top is
        // unified at 96px for both modes so the bloom masks any residual jump.
        let bloom_e = eased_out_cubic(self.bloom_clock.progress(120.0));
        let rise = px(-6.0 * (1.0 - bloom_e));
        // Empty state: the palette floats over the ISLAND only — no dimming
        // overlay, no outside-click dismiss; the sidebar stays interactive.
        let mut overlay = if inline_over_island {
            div()
                .id("palette-overlay")
                .absolute()
                .left(sidebar_width)
                .top_0()
                .right_0()
                .bottom_0()
                .flex()
                .flex_col()
                .items_center()
                // Landing: seated below the greeting lockup, not at the
                // overlay-mode 96 — the empty-state palette is a composed page
                // element, not a popup. 170 (window-rel) clears the kicker +
                // greeting group (island-y ~126).
                .pt(px(170.0))
        } else {
            components::dismiss_backdrop("palette-overlay")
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
                )
        };
        overlay = overlay.child(
            components::menu_surface(theme)
                .id("palette")
                .w(px(560.0))
                .relative()
                .top(rise)
                // The panel is application state, not animation state. A
                // cold embedded timer may deliver its next tick late; keep
                // the palette visible on its first valid frame and reserve
                // the bloom clock for decorative rise/scrim motion.
                .bg(theme.palette_bg.alpha(if theme.appearance.is_dark() {
                    0.68
                } else {
                    0.76
                }))
                .backdrop_blur(px(20.0))
                .rounded(theme.radius.lg)
                .overflow_hidden()
                // Clicks inside the palette must not reach the overlay's
                // close-on-click handler.
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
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
                                let tab_id = tab.id;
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
                                                tab_id: tab_id.to_string(),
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
                // Archived tabs matching the query, reopenable.
                .children(self.render_palette_archived(input, theme, cx))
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
                        .child(if suggestions.is_empty() {
                            if inline_over_island {
                                "↵ Go"
                            } else {
                                "↵ Go  ⎋ Close"
                            }
                        } else {
                            "↑↓ Select  ↵ Go  ⎋ Close"
                        }),
                ),
        );
        overlay
    }

    /// The palette's location field. Its editing surface is the reusable GPUI
    /// component; this wrapper only supplies Tangent's search affordance and
    /// chrome sizing.
    fn render_palette_input_row(&self, theme: &Theme) -> impl IntoElement {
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
        let (empty_state, sidebar_width) = {
            let s = self.state.borrow();
            (s.empty_state, s.effective_sidebar_width())
        };
        let input = self.input.clone();
        // Empty state: the palette is an INLINE element over the island — no
        // dimming overlay, no outside-click dismiss, and the sidebar
        // (favorites/saved) stays fully clickable.
        self.render_command_palette(self.mode, &input, empty_state, sidebar_width, &theme, cx)
            .into_any_element()
    }
}
