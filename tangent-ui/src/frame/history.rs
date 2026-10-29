//! History browse panel.
//!
//! The panel is its own child entity ([`HistoryPanelView`], E2 of the entity
//! split): it owns the open/search/selection state that used to live in
//! [`WindowState`] and drives its own open-bloom clock (it previously borrowed
//! the palette bloom clock's task slot). History DATA (the entry list and the
//! host-pushed midnight boundary) stays in the shared [`WindowState`] — the
//! host pushes query results there via `tangent_gpui_window_set_history`. The
//! parent frame holds `Entity<HistoryPanelView>`, delegates open/key handling,
//! and re-renders on [`HistoryPanelEvent::Closed`].

use super::*;
use crate::host_event::HostEvent;
use crate::state::HistoryPanel;
use gpui_component::input::{Input, InputEvent, InputState};

/// Events the panel emits to its parent frame (`cx.subscribe` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum HistoryPanelEvent {
    /// The panel just closed (⎋, scrim click, or a row opened).
    Closed,
}

impl gpui::EventEmitter<HistoryPanelEvent> for HistoryPanelView {}

pub(super) struct HistoryPanelView {
    /// Shared per-window state — read for the history entries and the
    /// midnight boundary; opening also displaces the sibling editors there.
    /// Never the root entity handle: the root may update this view, never
    /// the reverse.
    state: Rc<RefCell<WindowState>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of render.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// The open panel's live state; `None` renders as `gpui::Empty`.
    panel: Option<HistoryPanel>,
    /// Short notify loop for the 120ms open bloom — this view's OWN clock
    /// (the panel used to ride the palette bloom clock's task slot).
    bloom_clock: AnimClock,
    /// The search field: gpui-component's editor, so paste, cursor movement,
    /// selection and IME work. Its `Change` is the one query source.
    search: Entity<InputState>,
    _search_subscription: gpui::Subscription,
}

impl BrowserFrame {
    /// Open the History browse panel. One-line delegate so the palette
    /// command (`palette.rs`) keeps calling through the frame.
    pub(super) fn open_history_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_panel
            .update(cx, |panel, cx| panel.open(window, cx));
    }
}

impl HistoryPanelView {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search history…"));
        let search_subscription = cx.subscribe(
            &search,
            |this: &mut HistoryPanelView, input, event, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    let Some(panel) = this.panel.as_mut() else {
                        return;
                    };
                    if panel.input == text {
                        return;
                    }
                    panel.input = text.clone();
                    panel.selection = 0;
                    this.query(text);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_armed(cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        HistoryPanelView {
            state,
            theme,
            bridge,
            panel: None,
            bloom_clock: AnimClock::new(),
            search,
            _search_subscription: search_subscription,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.panel.is_some()
    }

    /// Open the panel: seed empty search state, grab keys (the host runs the
    /// initial query on history_opened), start the open-bloom notify loop.
    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = HistoryPanel {
            input: String::new(),
            selection: 0,
            opened_at: std::time::Instant::now(),
        };
        self.panel = Some(panel);
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        // 16ms notify loop for the 120ms bloom (dies shortly after; the bloom
        // eases off this panel's own `opened_at`).
        self.bloom_clock.start(cx, |view| {
            view.panel
                .as_ref()
                .map(|p| p.opened_at.elapsed().as_millis() < 160)
                .unwrap_or(false)
        });
        self.query(String::new());
        cx.notify();
    }

    /// Close the panel; release keys back to the page and tell the parent.
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.panel.take().is_none() {
            return;
        }
        self.bloom_clock.stop();
        self.bridge.emit(HostEvent::HistoryClosed);
        cx.emit(HistoryPanelEvent::Closed);
        cx.notify();
    }

    /// Silent close for a FOREIGN displacement (`open_library` displaces the
    /// history panel, and historically that displacement emitted nothing —
    /// the downloads panel takes over the host's key grab). Called by the
    /// root's `open_library` delegate.
    pub(super) fn force_close(&mut self, cx: &mut Context<Self>) {
        if self.panel.take().is_none() {
            return;
        }
        self.bloom_clock.stop();
        cx.notify();
    }

    /// Ask the host for `text`'s results; any earlier query's are now stale.
    fn query(&self, text: String) {
        let generation = self.state.borrow_mut().next_history_query();
        self.bridge.emit(HostEvent::HistoryQuery { text, generation });
    }

    /// Open the armed row (the first when none is armed) and close.
    fn open_armed(&mut self, cx: &mut Context<Self>) {
        let target = {
            let s = self.state.borrow();
            self.panel.as_ref().and_then(|p| {
                s.history
                    .get(p.selection.max(1) - 1)
                    .map(|e| e.url.clone())
            })
        };
        if let Some(url) = target {
            self.bridge.emit(HostEvent::HistoryOpen { url });
            self.close(cx);
        }
    }

    /// Keystrokes while the panel is open: ↑↓ arm a row, ⎋ closes. Text
    /// editing and Enter belong to the search [`InputState`] (keys reach it
    /// through `frame::dispatch_keystroke`), which emits the query and opens
    /// the armed row.
    pub(super) fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        match keystroke.key.as_str() {
            "escape" => {
                self.close(cx);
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
        cx.notify();
    }

    /// The open panel: search field over time-grouped, deletable visit rows,
    /// over a dismiss scrim.
    fn render_panel(
        &self,
        panel: &HistoryPanel,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (history, midnight) = {
            let s = self.state.borrow();
            (s.history.clone(), s.history_midnight_unix_sec)
        };
        // Bloom: opacity 0→1 + rise 6px over 120ms.
        let t = (panel.opened_at.elapsed().as_secs_f32() * 1000.0 / 120.0).min(1.0);
        let e = eased_out_cubic(t);
        let selection = panel.selection;

        let input_row = div()
            .flex()
            .items_center()
            .h(px(48.0))
            .px(px(14.0))
            .gap(theme.space.sm)
            .child(crate::icons::icon(
                crate::icons::HISTORY,
                px(16.0),
                theme.accent,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme.text.palette_input)
                    .text_color(theme.text_primary)
                    .child(crate::components::caret_follows_text())
                    .child(
                        Input::new(&self.search)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
            );

        // Time-grouped result rows.
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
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
                    0 => "TODAY".to_string(),
                    1 => "YESTERDAY".to_string(),
                    n => format!("{n} DAYS AGO"),
                };
                rows.push(
                    div()
                        .px(px(14.0))
                        .pt(theme.space.sm)
                        .pb(theme.space.xs)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(label)
                        .into_any_element(),
                );
            }
            let armed = selection == ix + 1;
            let url_open = entry.url.clone();
            let url_del = entry.url.clone();
            let host = entry.host.clone();
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            let mono = host
                .chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            let mut row = div()
                .id(ElementId::Name(format!("hist-{ix}").into()))
                .group("hist-row")
                .relative()
                .flex()
                .items_center()
                .h(px(34.0))
                .mx(theme.space.xs)
                .px(px(10.0))
                .rounded(theme.radius.sm)
                .cursor_pointer()
                .text_size(theme.text.sidebar_row)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.bridge.emit(HostEvent::HistoryOpen {
                            url: url_open.clone(),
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
                        .mr(theme.space.md)
                        .rounded_full()
                        .bg(theme.surface_hover)
                        .text_size(theme.text.section_header)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(mono),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(px(300.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_color(theme.text_secondary)
                        .child(title),
                )
                .child(
                    div()
                        .flex_1()
                        .ml(theme.space.sm)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(theme.text.section_header)
                        .text_color(theme.text_muted)
                        .child(host),
                )
                .child(
                    div()
                        .flex_none()
                        .ml(theme.space.sm)
                        .flex()
                        .items_center()
                        .invisible()
                        .group_hover("hist-row", |s| s.visible())
                        .child(
                            div()
                                .id("hist-del")
                                .size(px(18.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme.radius.sm)
                                .hover(|s| s.bg(theme.surface_hover))
                                .child(crate::icons::icon(
                                    crate::icons::X,
                                    px(13.0),
                                    theme.text_muted,
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.bridge.emit(HostEvent::HistoryDelete {
                                            url: url_del.clone(),
                                        });
                                    }),
                                ),
                        ),
                );
            if armed {
                row = row.bg(theme.surface_active);
            } else {
                row = row.hover(|s| s.bg(theme.surface_hover));
            }
            rows.push(row.into_any_element());
        }

        let empty = history.is_empty();
        components::dismiss_backdrop("history-overlay")
            .bg(theme.overlay.alpha(theme.overlay.a * e))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                components::menu_surface(theme)
                    .id("history-panel")
                    .relative()
                    .top(px(-6.0 * (1.0 - e)))
                    .opacity(e)
                    .w(px(560.0))
                    .h(px(480.0))
                    .flex()
                    .flex_col()
                    .rounded(theme.radius.lg)
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input_row)
                    .child(div().h(px(1.0)).bg(theme.border))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .py(theme.space.xs)
                            .overflow_hidden()
                            .when(empty, |c| {
                                c.child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(theme.text.sidebar_row)
                                        .text_color(theme.text_muted)
                                        .child(if panel.input.is_empty() {
                                            "Your history will appear here"
                                        } else {
                                            "No matching history"
                                        }),
                                )
                            })
                            .children(rows),
                    )
                    .child(div().h(px(1.0)).bg(theme.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            .px(px(14.0))
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child("History")
                            .child("↑↓ Select  ↵ Open  ⎋ Close"),
                    ),
            )
    }
}

impl Render for HistoryPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(panel) = self.panel.clone() else {
            return gpui::Empty.into_any_element();
        };
        // Scoped borrow, cloned out: no RefCell borrow may live across the
        // listeners built below.
        let theme = self.theme.borrow().clone();
        self.render_panel(&panel, &theme, cx).into_any_element()
    }
}
