//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::host_event::HostEvent;
use gpui_component::input::Input;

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
    release_focus: FocusHandle,
    input: String,
    focused: bool,
    input_state: Entity<InputState>,
    _input_subscription: gpui::Subscription,
}

impl LandingInputView {
    pub(super) fn new(
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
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
            release_focus,
            input: String::new(),
            focused: false,
            input_state,
            _input_subscription: input_subscription,
        }
    }

    pub(super) fn input_text(&self) -> &str {
        &self.input
    }

    pub(super) fn is_focused(&self) -> bool {
        self.focused
    }

    /// Cmd+T while Landing is visible focuses a fresh inline new-tab field.
    pub(super) fn focus_fresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.clear();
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

impl Render for LandingInputView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        components::menu_surface(&theme)
            .id("landing-new-tab")
            .w(px(LANDING_FIELD_W))
            .h(theme.space.xl * 3.5)
            .rounded(theme.radius.lg * 1.5)
            .when(self.focused, |field| field.border_color(theme.accent.alpha(0.55)))
            .flex()
            .items_center()
            .px(theme.space.xl)
            .gap(theme.space.lg)
            .text_size(theme.text.palette_input * 1.3)
            // Keep clicks within the real-page affordance from bubbling to
            // BrowserFrame's outside-click blur listener.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::icons::icon(
                crate::icons::SEARCH,
                theme.text.palette_input * 1.3,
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
                    .child(
                        Input::new(&self.input_state)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false)
                            .w_full(),
                    ),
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

    /// The empty-state Landing: one typographic composition on the space's
    /// own plate. A display-size greeting, the new-tab field beneath it, and
    /// the space's favorites, nothing else: no kicker repeating the sidebar,
    /// no footer, no copy explaining itself. The group sits on the optical
    /// centre (two fifths down), so an empty first run reads as composed
    /// rather than unfinished, and a full one keeps the same anchor.
    ///
    /// Arrival: each stratum rises 8 pt and fades in on the house ease-out,
    /// 30 ms apart, all home inside the frame's 400 ms landing clock.
    pub(super) fn render_landing(
        &self,
        saved: &[crate::state::SavedTab],
        input: &str,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        let radius = theme.metrics.island_radius;

        let elapsed_ms = self.landing_clock.elapsed_ms().unwrap_or(f32::INFINITY);
        let arrival = |delay_ms: f32| {
            eased_out_cubic(((elapsed_ms - delay_ms) / LANDING_ARRIVAL_MS).clamp(0.0, 1.0))
        };
        let rise = theme.space.md;

        // Favorites are the host's single ordered saved-rows projection
        // (SyncSavedTabsToGpui): rows whose favorite bit is set, ordered by
        // the walk ordinal `favorite_index`. Without favorites the space's
        // saved rows stand in, so a space is never shown emptier than it is.
        let mut favorites: Vec<&crate::state::SavedTab> =
            saved.iter().filter(|saved| saved.is_favorite).collect();
        favorites.sort_by_key(|saved| saved.favorite_index);
        if favorites.is_empty() {
            favorites = saved
                .iter()
                .filter(|saved| !saved.is_favorite && !saved.is_folder)
                .collect();
        }
        favorites.truncate(LANDING_MAX_TILES);

        let greeting_t = arrival(0.0);
        // Offsets are relative positioning, never margins: an arriving
        // stratum moves alone, without shoving the ones below it.
        let greeting = div()
            .relative()
            .top(rise * (1.0 - greeting_t))
            .opacity(greeting_t)
            .text_size(theme.text.greeting * 2.0)
            .line_height(theme.text.greeting * 2.4)
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_primary)
            .child(greeting_for_hour(self.state.borrow().local_hour));

        let field_t = arrival(LANDING_STAGGER_MS);
        let field = div()
            .mt(theme.space.xl * 2.0)
            .relative()
            .top(rise * (1.0 - field_t))
            .opacity(field_t)
            .child(self.landing_input.clone());

        // Typing is intent elsewhere: the tiles step back (they stay in
        // layout, so the composition never jumps under the caret).
        let tiles_recede = if input.is_empty() { 1.0 } else { 0.0 };
        let tiles = div()
            .mt(theme.space.xl * 3.0)
            .flex()
            .justify_center()
            .gap(theme.space.md)
            .opacity(tiles_recede)
            .children(favorites.into_iter().enumerate().map(|(ix, saved)| {
                let delay = LANDING_STAGGER_MS * 2.0 + (ix as f32 * 25.0).min(120.0);
                let tile_t = arrival(delay);
                let host = format_url(&saved.url);
                // The row's own name (favorites are named rows); the host
                // only when it has none.
                let label = if saved.title.trim().is_empty() {
                    host.clone()
                } else {
                    saved.title.trim().to_string()
                };
                let event = HostEvent::SavedTabActivated {
                    target: saved.target(),
                };
                let glyph: gpui::AnyElement = match &saved.favicon_png {
                    Some(png) => img(png.clone())
                        .size(theme.space.xl * 1.5)
                        .rounded(theme.radius.sm)
                        .into_any_element(),
                    // A monogram, never a globe.
                    None => div()
                        .text_size(theme.text.greeting)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(
                            host.chars()
                                .next()
                                .map(|c| c.to_uppercase().to_string())
                                .unwrap_or_default(),
                        )
                        .into_any_element(),
                };
                let tile = theme.space.xl * 3.5;
                div()
                    .id(ElementId::Name(format!("landing-tile-{ix}").into()))
                    .group("landing-tile")
                    .w(tile + theme.space.lg)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme.space.md)
                    .relative()
                    .top(rise * (1.0 - tile_t))
                    .opacity(tile_t)
                    .cursor_pointer()
                    .child(
                        div()
                            .relative()
                            .size(tile)
                            .flex()
                            .items_center()
                            .justify_center()
                            // Squircle plates, swapped whole on hover.
                            .child(crate::squircle::rest_plate(
                                "landing-tile",
                                theme.radius.lg * 1.5,
                                Some(theme.tile_bg),
                                Some((px(1.0), theme.border)),
                            ))
                            .child(crate::squircle::hover_plate(
                                "landing-tile",
                                theme.radius.lg * 1.5,
                                Some(theme.surface_hover),
                                Some((px(1.0), theme.border_strong)),
                            ))
                            .child(glyph),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .text_size(theme.text.url_text)
                            .text_color(theme.text_muted)
                            .group_hover("landing-tile", |ink| {
                                ink.text_color(theme.text_secondary)
                            })
                            .child(div().max_w_full().truncate().child(label)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _| this.emit(event.clone())),
                    )
            }));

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
            .child(tiles)
            .child(div().flex_grow(3.0))
    }
}

/// One stratum's arrival: rise and fade, ms.
const LANDING_ARRIVAL_MS: f32 = 220.0;
/// The gap between strata (greeting, field, first tile), ms.
const LANDING_STAGGER_MS: f32 = 30.0;
/// One row of tiles at the field's measure.
const LANDING_MAX_TILES: usize = 8;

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
