//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::host_event::HostEvent;

/// The new-tab field's measure: wide enough for a long URL at its display
/// size, narrow enough to read as one object in a 1440 pt window.
const LANDING_FIELD_W: f32 = 600.0;

pub(super) enum LandingInputEvent {
    Changed,
}

impl gpui::EventEmitter<LandingInputEvent> for LandingInputView {}

/// The Landing page's first-class new-tab field. This deliberately does not
/// reuse `PaletteView`: focusing it must never make the modal palette open (or
/// suppress window-drag zones), but it does reuse the palette's established
/// keyboard-claim events and the exact new-tab navigation event.
pub(super) struct LandingInputView {
    theme: Rc<RefCell<Theme>>,
    bridge: HostBridge,
    overlay_glass: super::overlay_glass::OverlayGlass,
    release_focus: FocusHandle,
    input: String,
    focused: bool,
    /// How many fresh fields Cmd+T asked for: a chrome drawing the field
    /// focuses its own afresh on each.
    #[cfg_attr(not(feature = "secant-overlay"), allow(dead_code))]
    fresh: u64,
    input_state: Entity<InputState>,
    _input_subscription: gpui::Subscription,
}

impl LandingInputView {
    pub(super) fn new(
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        overlay_glass: super::overlay_glass::OverlayGlass,
        release_focus: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_state =
            cx.new(|cx| InputState::new(window, cx).placeholder(super::page_identity::ADDRESS_PLACEHOLDER));
        let input_subscription = cx.subscribe_in(
            &input_state,
            window,
            |this: &mut LandingInputView, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.input = input.read(cx).value().to_string();
                    cx.emit(LandingInputEvent::Changed);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                // Focus is this field's keyboard claim: the frame derives the
                // host's claim from it.
                InputEvent::Focus => {
                    this.focused = true;
                    cx.emit(LandingInputEvent::Changed);
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.focused = false;
                    cx.emit(LandingInputEvent::Changed);
                    cx.notify();
                }
            },
        );
        Self {
            theme,
            bridge,
            overlay_glass,
            release_focus,
            input: String::new(),
            focused: false,
            fresh: 0,
            input_state,
            _input_subscription: input_subscription,
        }
    }

    pub(super) fn is_focused(&self) -> bool {
        self.focused
    }

    /// Cmd+T while Landing is visible focuses a fresh inline new-tab field.
    pub(super) fn focus_fresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.clear();
        self.fresh += 1;
        self.input_state.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.emit(LandingInputEvent::Changed);
        cx.notify();
    }

    /// Escape, an outside click, or Landing disappearing moves focus back to
    /// the root after the current entity/effect stack unwinds. The field
    /// stops claiming keys now, even if the eventual blur is skipped.
    pub(super) fn release_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focused {
            return;
        }
        self.focused = false;
        cx.emit(LandingInputEvent::Changed);
        let release_focus = self.release_focus.clone();
        window.defer(cx, move |window, cx| release_focus.focus(window, cx));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.input.is_empty() {
            return;
        }
        // Exact PaletteMode::NewTab submit contract. HostEvent delivery is
        // deferred FIFO, so no RefCell/AppCell borrow spans OpenGpuiUrl.
        self.bridge.emit(HostEvent::Navigate {
            target: "new_tab",
            input: self.input.clone(),
        });
        self.release_focus(window, cx);
    }
}

/// The field as a chrome drawing it (the Secant overlay) reads and works it:
/// this view stays the authority on its focus (the keyboard claim) and on
/// what a submit does.
#[cfg(feature = "secant-overlay")]
impl LandingInputView {
    pub(super) fn fresh(&self) -> u64 {
        self.fresh
    }

    /// The chrome's field took or let go the keyboard.
    pub(super) fn focused_in_chrome(&mut self, focused: bool, cx: &mut Context<Self>) {
        if self.focused != focused {
            self.focused = focused;
            cx.emit(LandingInputEvent::Changed);
            cx.notify();
        }
    }

    /// Enter in the chrome's field, with what it holds.
    pub(super) fn submit_from_chrome(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input = input;
        self.submit(window, cx);
    }
}

impl Render for LandingInputView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        components::menu_surface(&theme, &self.overlay_glass, theme.radius.panel)
            .id("landing-new-tab")
            .w(px(LANDING_FIELD_W))
            .h(px(components::FIELD_HEIGHT))
            .when(self.focused, |field| field.border_color(theme.accent.alpha(0.55)))
            .flex()
            .items_center()
            // The command bar's field: its inset, its gap.
            .px(theme.space.md + theme.space.lg)
            .gap(theme.space.lg)
            // Keep clicks within the real-page affordance from bubbling to
            // BrowserFrame's outside-click blur listener.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::icons::icon(
                crate::icons::SEARCH,
                components::field_text(&theme),
                if self.focused {
                    theme.text_secondary
                } else {
                    theme.text_muted
                },
            ))
            .child(
                div()
                    .id("landing-production-input")
                    .flex_1()
                    .min_w_0()
                    .text_color(theme.text_primary)
                    .child(components::caret_follows_text())
                    .child(components::field_input(&theme, &self.input_state)),
            )
    }
}

impl BrowserFrame {
    /// The existing empty-state FFI setter calls this when Landing disappears,
    /// covering non-submit transitions (favorite activation, space switch,
    /// external tab creation) so a hidden input can never retain key routing.
    pub(crate) fn release_landing_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.landing_input
            .update(cx, |input, cx| input.release_focus(window, cx));
    }

    pub(super) fn render_ghost(
        &self,
        target: crate::state::TabTarget,
        title: &str,
        favicon_png: Option<&crate::state::Png>,
        sidebar_width: gpui::Pixels,
        content_top: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let tab_id = target.uuid();
        let display_title = if title.is_empty() {
            "This tab".to_string()
        } else {
            title.to_string()
        };
        let favicon = favicon_png.cloned();
        // Covers the empty content island. The card is pure GPUI; no native
        // contents view remains attached in RemoteActive.
        div()
            .id("ghost-viewport")
            .absolute()
            .left(sidebar_width)
            .top(content_top)
            .right_0()
            .bottom_0()
            .bg(theme.palette_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(320.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .p(px(24.0))
                    .rounded(theme.radius.lg)
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                crate::components::FaviconSlot::new(
                                    theme,
                                    ElementId::Name(
                                        format!("remote-active-favicon-{tab_id}").into(),
                                    ),
                                )
                                .image(favicon),
                            )
                            .text_sm()
                            .text_color(theme.text_primary)
                            .child(display_title),
                    )
                    .child(
                        div()
                            .text_color(theme.text_muted)
                            .child("Active in another window"),
                    )
                    .child(
                        div()
                            .id("ghost-bring-back")
                            .group("ghost-bring-back")
                            .mt(px(6.0))
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded(theme.radius.md)
                            // Squircle plates (visibility-swapped on hover)
                            // instead of quad fills — crate::squircle.
                            .child(crate::squircle::rest_plate(
                                "ghost-bring-back",
                                theme.radius.md,
                                Some(theme.surface_active),
                                None,
                            ))
                            .child(crate::squircle::hover_plate(
                                "ghost-bring-back",
                                theme.radius.md,
                                Some(theme.input_bg),
                                None,
                            ))
                            .cursor_pointer()
                            .text_color(theme.text_primary)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, _cx| {
                                    // Ordinary tab selection is the transfer op. The
                                    // committed projection clears this overlay.
                                    this.emit(HostEvent::TabSelected {
                                        target: target.clone(),
                                    });
                                }),
                            )
                            .child("Bring it here"),
                    ),
            )
    }

    /// The empty-state Landing: a greeting and the new-tab field on the
    /// space's own plate, nothing else. Favorites already live in the
    /// sidebar's grid, so the page never repeats them; no kicker repeats
    /// the space name, no copy explains the page. The pair sits on the
    /// optical centre (two fifths down).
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
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn landing_projection(&self, cx: &App) -> Option<LandingProjection> {
        let (empty, hour) = {
            let state = self.state.borrow();
            (state.empty_state, state.local_hour)
        };
        if !empty || self.space_draft.borrow().is_presented() {
            return None;
        }
        let (greeting, field) = self.landing_arrivals();
        let input = self.landing_input.read(cx);
        Some(LandingProjection {
            greeting: greeting_for_hour(hour),
            arrival: [greeting, field],
            fresh: input.fresh(),
            focused: input.is_focused(),
        })
    }

    /// The chrome's Landing field took or let go the keyboard.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn landing_focused_in_chrome(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.landing_input.update(cx, |input, cx| input.focused_in_chrome(focused, cx));
    }

    /// Enter in the chrome's Landing field.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn landing_submit_from_chrome(&mut self, input: String, window: &mut Window, cx: &mut Context<Self>) {
        self.landing_input.update(cx, |landing, cx| landing.submit_from_chrome(input, window, cx));
    }

    pub(super) fn render_landing(&self, sidebar_width: gpui::Pixels) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        let radius = theme.metrics.island_radius;
        let rise = theme.space.md;
        let (greeting_t, field_t) = self.landing_arrivals();

        // Offsets are relative positioning, never margins: an arriving
        // stratum moves alone, without shoving the one below it.
        let greeting = div()
            .relative()
            .top(rise * (1.0 - greeting_t))
            .opacity(greeting_t)
            .text_size(theme.text.greeting * 2.0)
            .line_height(theme.text.greeting * 2.4)
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(greeting_for_hour(self.state.borrow().local_hour));

        let field = div()
            .mt(theme.space.xl * 2.0)
            .relative()
            .top(rise * (1.0 - field_t))
            .opacity(field_t)
            .child(self.landing_input.clone());

        // Flat tinted glass, nothing else. Visibility is state, never animation: the plate paints
        // at once, so a missed decorative frame on a cold start is harmless.
        div()
            .absolute()
            .left(sidebar_width)
            .top(edge + bar_height)
            .right(edge)
            .bottom(edge)
            .rounded_bl(radius)
            .rounded_br(radius)
            .overflow_hidden()
            .bg(page_card_surface(theme, PageCardSurface::Glass))
            .flex()
            .flex_col()
            .items_center()
            // Two parts above, three below: the optical centre.
            .child(div().flex_grow(2.0))
            .child(greeting)
            .child(field)
            .child(div().flex_grow(3.0))
    }
}

/// Landing as a chrome draws it ([`BrowserFrame::landing_projection`]).
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingProjection {
    pub greeting: &'static str,
    /// The greeting's and the field's arrivals, eased `0..=1`.
    pub arrival: [f32; 2],
    /// How many fresh fields Cmd+T asked for.
    pub fresh: u64,
    /// The field holds the keyboard.
    pub focused: bool,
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
