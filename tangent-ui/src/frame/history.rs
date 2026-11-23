//! History browse panel.
//!
//! The panel is its own child entity ([`HistoryPanelView`], E2 of the entity
//! split): it owns the open/search/selection state that used to live in
//! [`WindowState`] and drives its own open-bloom clock (it previously borrowed
//! the palette bloom clock's task slot). Its entry and exit are an
//! [`anim::Presence`] (docs/motion.md): it rises in, and on close falls
//! back out, faster, while input has already gone back to the page. History DATA (the entry list and the
//! host-pushed midnight boundary) stays in the shared [`WindowState`] — the
//! host pushes query results there via `tangent_gpui_window_set_history`. The
//! parent frame holds `Entity<HistoryPanelView>`, delegates open/key handling,
//! and re-renders on [`HistoryPanelEvent::Closed`].

use super::*;
use super::anim;
use crate::host_event::HostEvent;
use crate::state::HistoryPanel;
use gpui_component::input::{InputEvent, InputState};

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

/// Everything the History panel shows, read from [`HistoryPanelView`] once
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
/// [`HistoryPanelView`]'s own paths.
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
    /// Where the host puts the backdrop blur under the panel: over a native
    /// page GPUI's own blur has nothing to sample.
    overlay_glass: super::overlay_glass::OverlayGlass,
    /// The panel's live state, kept through the exit so the leaving panel
    /// still shows its rows; reset on every open. `None` = never opened.
    panel: Option<HistoryPanel>,
    /// Open or closed (the input fact), and the entry/exit it is in.
    presence: anim::Presence,
    /// Bumped on every `open()` so Secant focuses a freshly opened search field.
    opened: u64,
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
        overlay_glass: super::overlay_glass::OverlayGlass,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(HISTORY_SEARCH_PLACEHOLDER));
        let search_subscription = cx.subscribe(
            &search,
            |this: &mut HistoryPanelView, input, event, cx| match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    this.search_changed(text, cx);
                }
                InputEvent::PressEnter { .. } => this.open_armed(cx),
                InputEvent::Focus | InputEvent::Blur => {}
            },
        );
        HistoryPanelView {
            state,
            theme,
            bridge,
            overlay_glass,
            panel: None,
            presence: anim::Presence::default(),
            opened: 0,
            search,
            _search_subscription: search_subscription,
        }
    }

    fn search_changed(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(panel) = self.panel.as_mut() else {
            return;
        };
        if panel.input == text {
            return;
        }
        panel.input = text.clone();
        panel.selection = 0;
        self.query(text);
        cx.notify();
    }

    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    /// Open the panel: seed empty search state, grab keys (the host runs the
    /// initial query on history_opened), and rise in.
    pub(super) fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opened += 1;
        self.panel = Some(HistoryPanel {
            input: String::new(),
            selection: 0,
        });
        self.presence.set(true, cx, |view| &view.presence);
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        self.query(String::new());
        cx.notify();
    }

    /// Close the panel; release keys back to the page and tell the parent.
    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.presence.is_open() {
            return;
        }
        self.presence.set(false, cx, |view| &view.presence);
        self.bridge.emit(HostEvent::HistoryClosed);
        cx.emit(HistoryPanelEvent::Closed);
        cx.notify();
    }

    /// Silent close for a FOREIGN displacement (`open_library` displaces the
    /// history panel, and historically that displacement emitted nothing —
    /// the downloads panel takes over the host's key grab). Called by the
    /// root's `open_library` delegate.
    pub(super) fn force_close(&mut self, cx: &mut Context<Self>) {
        if !self.presence.is_open() {
            return;
        }
        self.presence.set(false, cx, |view| &view.presence);
        cx.notify();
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
    fn open_armed(&mut self, cx: &mut Context<Self>) {
        let target = {
            let s = self.state.borrow();
            self.panel
                .as_ref()
                .and_then(|p| s.history.get(p.selection.max(1) - 1).map(|e| e.url.clone()))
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
        self.history_key(&event.keystroke.key, cx);
    }

    fn history_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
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

    /// One press, edit or key on the Secant History panel, routed through
    /// the GPUI panel's own paths.
    pub(crate) fn history_from_chrome(&mut self, press: HistoryPress, cx: &mut Context<Self>) {
        match press {
            HistoryPress::Search(text) => self.search_changed(text, cx),
            HistoryPress::Arm(arm) => {
                if let Some(panel) = self.panel.as_mut()
                    && panel.selection != arm
                {
                    panel.selection = arm;
                    cx.notify();
                }
            }
            HistoryPress::Open(url) => {
                self.bridge.emit(HostEvent::HistoryOpen { url });
                self.close(cx);
            }
            HistoryPress::OpenArmed => self.open_armed(cx),
            HistoryPress::Delete(url) => {
                self.bridge.emit(HostEvent::HistoryDelete { url });
            }
            HistoryPress::ShowMore => self.show_more(),
            HistoryPress::Key(key) => self.history_key(&key, cx),
            HistoryPress::Close => self.close(cx),
        }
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
        let visibility = self.presence.visibility();
        let open = self.presence.is_open();
        let selection = panel.selection;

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
                    0 => "Today".to_string(),
                    1 => "Yesterday".to_string(),
                    n => format!("{n} days ago"),
                };
                rows.push(
                    components::section_header(theme, label)
                        // On the rows' leading edge: row inset plus row padding.
                        // The gaps are margins: padding would eat the
                        // header's own fixed height and clip its type.
                        .px(theme.space.md + theme.space.lg)
                        .mt(theme.space.sm)
                        .mb(theme.space.xs)
                        .into_any_element(),
                );
            }
            // With nothing armed, Enter opens the first visit
            // (`open_armed`), so the first visit looks armed: Enter always
            // acts on the row that looks selected.
            let armed = selection == ix + 1 || (selection == 0 && ix == 0);
            let url_open = entry.url.clone();
            let url_del = entry.url.clone();
            let host = entry.host.clone();
            let title = if entry.title.trim().is_empty() {
                entry.url.clone()
            } else {
                entry.title.clone()
            };
            // The command bar's row language (components::list_row): the
            // pointer arms the row it moves over, so keyboard and mouse share
            // the one highlight, and the armed row is the solid fill.
            let arm = ix + 1;
            let row = components::list_row(theme, format!("hist-{ix}"), armed)
                .group("hist-row")
                .relative()
                .role(gpui::Role::Button)
                .aria_label(title.clone())
                .aria_selected(armed)
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(panel) = this.panel.as_mut()
                        && panel.selection != arm
                    {
                        panel.selection = arm;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.bridge.emit(HostEvent::HistoryOpen {
                            url: url_open.clone(),
                        });
                        this.close(cx);
                    }),
                )
                // A visit carries no favicon (a host fact it lacks), so it
                // wears the command bar's page glyph, not a made-up monogram.
                .child(components::list_row_glyph(theme, crate::icons::GLOBE, armed))
                .child(components::list_row_title(theme, &title, &panel.input, armed))
                .child(components::list_row_detail(theme, host, armed).flex_1())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .invisible()
                        .group_hover("hist-row", |s| s.visible())
                        .child(
                            components::row_control(
                                theme,
                                "hist-del",
                                crate::icons::X,
                                components::list_row_quiet(theme, armed),
                            )
                            .role(gpui::Role::Button)
                            .aria_label(format!("Delete {title}"))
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
            rows.push(row.into_any_element());
        }

        let empty = history.is_empty();
        components::dismiss_backdrop("history-overlay")
            .bg(theme.overlay.alpha(theme.overlay.a * visibility))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(96.0))
            // A leaving panel takes no clicks: they belong to what is under it.
            .when(open, |backdrop| {
                backdrop.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close(cx)),
                )
            })
            .child(components::presented(
                components::list_panel(theme, &self.overlay_glass)
                    .id("history-panel")
                    .role(gpui::Role::Dialog)
                    .aria_label("History")
                    .max_h(px(480.0))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(components::search_field(theme, "history-search", &self.search))
                    .child(components::divider(theme))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .py(theme.space.md)
                            .overflow_hidden()
                            .when(empty, |c| {
                                c.child(
                                    div()
                                        .py(px(48.0))
                                        .flex()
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
                    .child(components::divider(theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(28.0))
                            // On the search's and the rows' leading edge.
                            .px(theme.space.md + theme.space.lg)
                            .text_size(theme.text.caption)
                            .text_color(theme.text_muted)
                            .child("History")
                            .child(key_hints(theme)),
                    ),
                &self.presence,
                components::PanelAnchor::Below,
            ))
    }
}

/// History's footer: Lucide glyphs and words, never unicode key symbols (the
/// font has no Escape glyph).
fn key_hints(theme: &Theme) -> gpui::Div {
    let hint = |keys: Vec<gpui::AnyElement>, label: &'static str| {
        div().flex().items_center().gap(theme.space.sm).child(div().flex().items_center().gap(theme.space.xs).children(keys)).child(label)
    };
    let glyph = |name| crate::icons::icon(name, px(11.0), theme.text_muted).into_any_element();
    div()
        .flex()
        .items_center()
        .gap(theme.space.lg)
        .child(hint(vec![glyph(crate::icons::ARROW_UP), glyph(crate::icons::ARROW_DOWN)], "Select"))
        .child(hint(vec![glyph(crate::icons::CORNER_DOWN_LEFT)], "Open"))
        .child(hint(vec!["esc".into_any_element()], "Close"))
}

impl Render for HistoryPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(panel) = self.panel.clone().filter(|_| self.presence.is_mounted()) else {
            return gpui::Empty.into_any_element();
        };
        // Scoped borrow, cloned out: no RefCell borrow may live across the
        // listeners built below.
        let theme = self.theme.borrow().clone();
        self.render_panel(&panel, &theme, cx).into_any_element()
    }
}
