//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::host_event::HostEvent;
use gpui_component::input::Input;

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
            cx.new(|cx| InputState::new(window, cx).placeholder("Enter URL or search…"));
        let input_subscription = cx.subscribe_in(
            &input_state,
            window,
            |this: &mut LandingInputView, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.input = input.read(cx).value().to_string();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Focus => {
                    if !this.focused {
                        this.focused = true;
                        // Existing host lifecycle: claim keys/mouse routing,
                        // without changing PaletteView::mode.
                        this.bridge.emit(HostEvent::PaletteOpened);
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    this.release_keyboard_claim();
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
        cx.notify();
    }

    /// Escape, an outside click, or Landing disappearing moves focus back to
    /// the root after the current entity/effect stack unwinds. Releasing the
    /// host claim first makes this safe even if the eventual blur is skipped.
    pub(super) fn release_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focused {
            return;
        }
        self.release_keyboard_claim();
        let release_focus = self.release_focus.clone();
        window.defer(cx, move |window, cx| release_focus.focus(window, cx));
        cx.notify();
    }

    fn release_keyboard_claim(&mut self) {
        if self.focused {
            self.focused = false;
            self.bridge.emit(HostEvent::PaletteClosed);
        }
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme.borrow().clone();
        let has_input = !self.input.is_empty();
        components::menu_surface(&theme)
            .id("landing-new-tab")
            .w(px(560.0))
            .rounded(theme.radius.lg)
            .overflow_hidden()
            // Keep clicks within the real-page affordance from bubbling to
            // BrowserFrame's outside-click blur listener.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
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
                            .id("landing-production-input")
                            .flex_1()
                            .min_w_0()
                            .text_color(theme.text_primary)
                            .child(
                                Input::new(&self.input_state)
                                    .appearance(false)
                                    .bordered(false)
                                    .focus_bordered(false)
                                    .w_full(),
                            ),
                    ),
            )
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
                    .child("New Tab")
                    .child(
                        div()
                            .id("landing-new-tab-submit")
                            .flex()
                            .items_center()
                            .gap(theme.space.xs)
                            .px(theme.space.sm)
                            .h(px(22.0))
                            .rounded(theme.radius.sm)
                            .cursor_pointer()
                            .text_color(if has_input {
                                theme.text_primary
                            } else {
                                theme.text_muted
                            })
                            .hover(|button| button.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    if this.input.is_empty() {
                                        this.input_state
                                            .update(cx, |input, cx| input.focus(window, cx));
                                    } else {
                                        this.submit(window, cx);
                                    }
                                }),
                            )
                            .child(crate::icons::icon(
                                crate::icons::CORNER_DOWN_LEFT,
                                px(11.0),
                                theme.text_muted,
                            ))
                            .child("Go"),
                    ),
            )
    }
}

impl BrowserFrame {
    /// The existing empty-state FFI setter calls this when Landing disappears,
    /// covering non-submit transitions (favorite activation, space switch,
    /// external tab creation) so a hidden input can never retain key routing.
    pub(crate) fn release_landing_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.landing_input
            .update(cx, |input, cx| input.release_focus(window, cx));
    }

    pub(super) fn render_ghost(
        &self,
        tab_id: uuid::Uuid,
        title: &str,
        favicon_png: Option<&std::sync::Arc<Vec<u8>>>,
        sidebar_width: gpui::Pixels,
        content_top: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let tab_id_string = tab_id.to_string();
        let display_title = if title.is_empty() {
            "This tab".to_string()
        } else {
            title.to_string()
        };
        let favicon = favicon_png.map(|png| self.cached_image(png));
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
                                        tab_id: tab_id_string.clone(),
                                    });
                                }),
                            )
                            .child("Bring it here"),
                    ),
            )
    }

    // --- Theme picker rendering --------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_landing(
        &self,
        // Live Today tabs no longer feed the favorites grid (favorites render
        // from the host's saved-rows projection alone); kept in the signature
        // for the caller's shape until landing needs live tabs again.
        _tabs: &[crate::state::Tab],
        saved: &[crate::state::SavedTab],
        space_name: &str,
        input: &str,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let seed = theme.frame_base;
        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        let radius = theme.metrics.island_radius;

        // Focus frost: typing deepens the glass 0.55 → 0.72 across 8 chars.
        // Glass v2 has no per-theme contrast clamp; the one colorless native
        // blur is the legibility mechanism beneath this tint.
        let q = input.chars().count().min(8) as f32;
        let frost = crate::theme::FROST_REST
            + (crate::theme::FROST_FOCUS - crate::theme::FROST_REST) * (q / 8.0);
        // Launcher strata recede the moment intent is typed (results cover them);
        // the greeting never flinches.
        let launcher_op = if input.is_empty() { 1.0 } else { 0.0 };

        // Arrival clocks.
        let elapsed_ms = self
            .landing_clock
            .started()
            .map(|a| a.elapsed().as_millis() as f32)
            .unwrap_or(1000.0);
        let ease = eased_out_cubic;
        let group_t = ease((elapsed_ms / 160.0).min(1.0));

        // Favorites are the host's single ordered saved-rows projection
        // (SyncSavedTabsToGpui): rows whose favorite bit is set — the live
        // pin when materialized, else the durable unloaded-favorite bit —
        // ordered by the walk ordinal `favorite_index`. Live `is_pinned` on
        // Today tabs is a visual bit only; it never feeds favorites
        // membership or order.
        struct Fav {
            event: HostEvent,
            url: String,
            favicon: Option<std::sync::Arc<Vec<u8>>>,
            loading: bool,
        }
        let fav_tile = |s: &crate::state::SavedTab| Fav {
            event: HostEvent::SavedTabActivated {
                saved_id: s.id.to_string(),
            },
            url: s.url.clone(),
            favicon: s.favicon_png.clone(),
            loading: false,
        };
        let mut favorites: Vec<&crate::state::SavedTab> =
            saved.iter().filter(|saved| saved.is_favorite).collect();
        favorites.sort_by_key(|saved| saved.favorite_index);
        let favs: Vec<Fav> = if favorites.is_empty() {
            saved
                .iter()
                .filter(|saved| !saved.is_favorite)
                .map(fav_tile)
                .collect()
        } else {
            favorites.into_iter().map(fav_tile).collect()
        };
        let favs: Vec<Fav> = favs.into_iter().take(8).collect();

        let mut frost_div = div()
            .absolute()
            .left(sidebar_width)
            .top(edge + bar_height)
            .right(edge)
            .bottom(edge)
            .rounded_bl(radius)
            .rounded_br(radius)
            .overflow_hidden()
            // Visibility is state, never animation. The embedded host can
            // delay a cold-start timer tick; keeping the surface opaque makes
            // a missed decorative frame harmless instead of a blank page.
            // Flat tinted glass, nothing else. The old 160° sheen
            // (surface_hover white → seed — a CROSS-COLOR fade whose sRGB
            // midpoints run through muddy gray) and the 210px top veil both
            // painted a smeary white-gray wash over the blur. Greeting legibility over hostile
            // desktops now rides the flat tint alone.
            .bg(seed.alpha(frost));

        // Top group: kicker (space, in accent_soft caps) + greeting.
        frost_div = frost_div.child(
            div()
                .absolute()
                .top(px(72.0))
                .left_0()
                .right_0()
                .flex()
                .flex_col()
                .items_center()
                .mt(px(10.0 * (1.0 - group_t)))
                .when(!space_name.is_empty(), |g| {
                    g.child(
                        div()
                            .h(px(14.0))
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.accent_soft)
                            .child(space_name.to_uppercase()),
                    )
                })
                .child(
                    div()
                        .mt(px(6.0))
                        .text_size(theme.text.greeting)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_primary)
                        .line_height(px(26.0))
                        .child(greeting_for_hour(self.state.borrow().local_hour)),
                ),
        );

        // First-class inline new-tab affordance. It occupies the same seat as
        // the old auto-opened palette, but is part of the page: no overlay,
        // scrim, palette mode, or drag-zone suppression.
        frost_div = frost_div.child(
            div()
                .absolute()
                .top(px(126.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(self.landing_input.clone()),
        );

        // Favorites grid (recedes while typing).
        if !favs.is_empty() && launcher_op > 0.0 {
            let mut grid = div()
                .absolute()
                .top(px(248.0))
                .left_0()
                .right_0()
                .flex()
                .flex_wrap()
                .justify_center()
                .gap(theme.space.lg);
            for (ix, fav) in favs.iter().enumerate() {
                let delay = (ix as f32 * 20.0).min(120.0);
                let tile_t = ease(((elapsed_ms - delay) / 140.0).clamp(0.0, 1.0));
                let host = format_url(&fav.url);
                let mono = host
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default();
                // Tile glyph: favicon bitmap or a monogram disc (never a globe).
                let glyph: gpui::AnyElement = if fav.loading {
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(theme.accent)
                        .into_any_element()
                } else if let Some(png) = &fav.favicon {
                    let image =
                        std::sync::Arc::new(Image::from_bytes(ImageFormat::Png, (**png).clone()));
                    img(image)
                        .size(px(24.0))
                        .rounded(theme.radius.xs)
                        .into_any_element()
                } else {
                    div()
                        .size(px(28.0))
                        .rounded_full()
                        .bg(theme.surface_hover)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(theme.text.space_title)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child(mono)
                        .into_any_element()
                };
                let event = fav.event.clone();
                grid = grid.child(
                    div()
                        .id(ElementId::Name(format!("landing-tile-{ix}").into()))
                        .w(px(76.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .mt(px(6.0 * (1.0 - tile_t)))
                        .cursor_pointer()
                        .child(
                            div()
                                .size(px(64.0))
                                .group("landing-tile")
                                .rounded(theme.radius.lg)
                                // Squircle plate + inside stroke replace the
                                // quad bg/border; hover swaps the whole plate
                                // (fill AND stroke) via group visibility.
                                .child(crate::squircle::rest_plate(
                                    "landing-tile",
                                    theme.radius.lg,
                                    Some(theme.tile_bg),
                                    Some((px(1.0), theme.border)),
                                ))
                                .child(crate::squircle::hover_plate(
                                    "landing-tile",
                                    theme.radius.lg,
                                    Some(theme.surface_hover),
                                    Some((px(1.0), theme.border_strong)),
                                ))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(glyph),
                        )
                        .child(
                            div()
                                .mt(px(4.0))
                                .h(px(14.0))
                                .max_w(px(76.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme.text.url_text)
                                .text_color(theme.text_muted)
                                .child(host),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, _| {
                                this.emit(event.clone());
                            }),
                        ),
                );
            }
            frost_div = frost_div.child(grid);
        }

        frost_div
    }
}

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
