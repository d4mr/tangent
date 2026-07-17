//! Empty-state landing page and the ghost viewport.

use super::*;
use crate::host_event::HostEvent;

impl BrowserFrame {
    pub(super) fn render_ghost(
        &self,
        tab_id: uuid::Uuid,
        title: &str,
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
        // Covers the (empty) content region. TODO(tangent): render the tab's
        // last snapshot blurred behind this once snapshot capture lands; a
        // solid frame tone stands in until then.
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
            .gap(px(10.0))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.text_primary)
                    .child(display_title),
            )
            .child(
                div()
                    .text_color(theme.text_muted)
                    .child("Open in another window"),
            )
            .child(
                div()
                    .id("ghost-bring-back")
                    .mt(px(6.0))
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(theme.radius.md)
                    .bg(theme.surface_active)
                    .hover(|s| s.bg(theme.input_bg))
                    .cursor_pointer()
                    .text_color(theme.text_primary)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, _cx| {
                            this.emit(HostEvent::TabBringBack {
                                tab_id: tab_id_string.clone(),
                            });
                        }),
                    )
                    .child("Bring it back"),
            )
    }

    // --- Theme picker rendering --------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_landing(
        &self,
        tabs: &[crate::state::Tab],
        saved: &[crate::state::SavedTab],
        archived: &[crate::state::ArchivedTab],
        space_name: &str,
        palette_input: &str,
        sidebar_width: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = &self.theme;
        let seed = theme.frame_base;
        let edge = theme.metrics.edge_padding;
        let bar_height = theme.metrics.top_bar_height;
        let radius = theme.metrics.island_radius;

        // Focus frost: typing deepens the glass 0.55 → 0.72 across 8 chars.
        let q = palette_input.chars().count().min(8) as f32;
        let frost = crate::theme::FROST_REST
            + (crate::theme::FROST_FOCUS - crate::theme::FROST_REST) * (q / 8.0);
        // Launcher strata recede the moment intent is typed (results cover them);
        // the greeting never flinches.
        let launcher_op = if palette_input.is_empty() { 1.0 } else { 0.0 };

        // Arrival clocks.
        let elapsed_ms = self
            .landing_clock
            .started()
            .map(|a| a.elapsed().as_millis() as f32)
            .unwrap_or(1000.0);
        let ease = eased_out_cubic;
        let group_t = ease((elapsed_ms / 160.0).min(1.0));

        // Favorites: pinned tabs, else the space's saved tabs. Unify into
        // (event, url, title, favicon, loading) so the tile is source-agnostic.
        struct Fav {
            event: HostEvent,
            url: String,
            favicon: Option<std::sync::Arc<Vec<u8>>>,
            loading: bool,
        }
        let mut favorites: Vec<Fav> = tabs
            .iter()
            .filter(|t| t.is_pinned)
            .map(|t| Fav {
                event: HostEvent::TabSelected {
                    tab_id: t.id.to_string(),
                },
                url: t.url.clone(),
                favicon: t.favicon_png.clone(),
                loading: t.is_loading,
            })
            .collect();
        let mut persistent_favorites: Vec<&crate::state::SavedTab> =
            saved.iter().filter(|saved| saved.is_favorite).collect();
        persistent_favorites.sort_by_key(|saved| saved.favorite_index);
        for saved in persistent_favorites {
            let index = (saved.favorite_index as usize).min(favorites.len());
            favorites.insert(
                index,
                Fav {
                    event: HostEvent::SavedTabActivated {
                        saved_id: saved.id.to_string(),
                        url: saved.url.clone(),
                    },
                    url: saved.url.clone(),
                    favicon: saved.favicon_png.clone(),
                    loading: false,
                },
            );
        }
        let favs: Vec<Fav> = if favorites.is_empty() {
            saved
                .iter()
                .filter(|saved| !saved.is_favorite)
                .map(|s| Fav {
                    event: HostEvent::SavedTabActivated {
                        saved_id: s.id.to_string(),
                        url: s.url.clone(),
                    },
                    url: s.url.clone(),
                    favicon: s.favicon_png.clone(),
                    loading: false,
                })
                .collect()
        } else {
            favorites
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
                                .rounded(theme.radius.lg)
                                .bg(theme.tile_bg)
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| {
                                    s.bg(theme.surface_hover).border_color(theme.border_strong)
                                })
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

        // Recently-archived reopen chips (the forgiveness row), bottom-pinned.
        if !archived.is_empty() && launcher_op > 0.0 {
            let mut chips = div().flex().justify_center().gap(theme.space.md);
            for (ix, a) in archived.iter().take(3).enumerate() {
                let title = a.title.clone();
                chips = chips.child(
                    div()
                        .id(ElementId::Name(format!("landing-arch-{ix}").into()))
                        .flex()
                        .items_center()
                        .h(px(24.0))
                        .px(px(10.0))
                        .rounded(theme.radius.full)
                        .bg(theme.tile_bg)
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.surface_hover))
                        .text_size(theme.text.url_text)
                        .text_color(theme.text_secondary)
                        .child(
                            div()
                                .max_w(px(160.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(if title.is_empty() {
                                    format_url(&a.url)
                                } else {
                                    title
                                }),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.emit(HostEvent::TabReopenArchived { index: ix });
                                this.close_palette(cx);
                            }),
                        ),
                );
            }
            frost_div = frost_div.child(
                div()
                    .absolute()
                    .bottom(px(40.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme.space.sm)
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("RECENTLY ARCHIVED"),
                    )
                    .child(chips),
            );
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
