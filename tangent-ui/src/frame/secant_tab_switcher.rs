//! The Ctrl+Tab tab switcher's look: a wide, soft-edged dark glass panel over
//! the dimmed window. Inside it, a coverflow fan of cards — one per open tab
//! of the space — shows the live page preview with the tab's favicon badge in
//! the top-left corner. The selected card sits centred and front-most; its
//! neighbours step down in size and opacity and tuck behind each other to
//! both sides. The fan never wraps: at either end of the ring the earlier
//! cards stack to the left (or the later ones to the right) and the other
//! side stays empty.
//!
//! Inside the panel at its bottom centre sits the pill: the selected tab's
//! favicon, its title truncated with an ellipsis, the ring's position dots
//! (the active dot wider and amber) and an `N / M` counter.
//!
//! Paint and hit-testing keys only: the frame's [`super::tab_switcher`] state
//! machine decides what is open and selected, and the overlay routes a press
//! on a card by its key (`card_key`).

use secant::prelude::*;
use secant_kit::chrome::{Glyph, glyph};

use super::secant_favicons;
use super::secant_host::paint;
use crate::state::Png;
use crate::theme::Theme;
use crate::ui_types::{Hsla, black, hsla};

/// Full-window stage key: the overlay publishes it as an input claim while
/// the switcher is open.
pub(crate) const STAGE: &str = "tab-switcher";
/// The rounded glass panel that frames the cards and the pill.
pub(crate) const PANEL: &str = "tab-switcher-panel";
/// The pill inside the panel under the carousel.
pub(crate) const PILL: &str = "tab-switcher-pill";

/// One card's key; the overlay maps a press inside it back to its ring index.
pub(crate) fn card_key(index: usize) -> String {
    format!("tab-switcher-card-{index}")
}

/// How many cards on either side of the selected one are drawn. The layout
/// never wraps: cards further around the ring are not part of the fan.
const FAN: i32 = 3;

/// Card scale, opacity and centre distance (in selected-card widths) by
/// distance from the selected card: the selected card, then each
/// progressively smaller, dimmer card tucked behind it.
const SCALE: [f32; 4] = [1.0, 0.90, 0.79, 0.69];
const OPACITY: [f32; 4] = [1.0, 0.94, 0.88, 0.80];
const SPACING: [f32; 4] = [0.0, 0.54, 0.89, 1.13];

/// The panel's dark glass, whatever the page behind it: the reference's
/// neutral-dark rounded panel over a dimmed window.
const PANEL_TOP: Hsla = hsla(0.0, 0.0, 0.275, 0.96);
const PANEL_BOTTOM: Hsla = hsla(0.0, 0.0, 0.255, 0.96);
/// The dark bezel that frames each card's page preview.
const BEZEL: Hsla = hsla(0.60, 0.06, 0.185, 1.0);
/// A card whose page preview has not landed yet: plain near-black, carrying
/// only its favicon.
const PLACEHOLDER: Hsla = hsla(0.0, 0.0, 0.105, 1.0);
/// How far the page preview sits inside its card's bezel.
const BEZEL_INSET: f32 = 7.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CardModel {
    pub title: String,
    pub favicon_png: Option<Png>,
    /// The live page preview the host captured for this tab, when one has
    /// arrived.
    pub preview_png: Option<Png>,
    /// The tab the window shows now.
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TabSwitcherModel {
    pub cards: Vec<CardModel>,
    pub selected: usize,
    /// Presence visibility `0..=1`.
    pub visibility: f32,
    /// Open for input; false while it leaves.
    pub opening: bool,
    pub dark: bool,
    pub scrim: Hsla,
    pub card_bg: Hsla,
    pub card_border: Hsla,
    pub pill_bg: Hsla,
    pub pill_border: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub accent: Hsla,
}

impl TabSwitcherModel {
    pub(crate) fn capture(projection: &super::tab_switcher::TabSwitcherProjection, theme: &Theme) -> Self {
        let dark = theme.appearance.is_dark();
        let cards = projection
            .cards
            .iter()
            .map(|card| CardModel {
                title: card.title.clone(),
                favicon_png: card.favicon_png.clone(),
                preview_png: card.preview_png.clone(),
                active: card.active,
            })
            .collect();
        let selected = projection.selected.min(projection.cards.len().saturating_sub(1));
        Self {
            cards,
            selected,
            visibility: projection.visibility,
            opening: projection.opening,
            dark,
            scrim: theme.overlay.alpha((theme.overlay.a * 0.32).min(0.20)),
            card_bg: theme.palette_bg,
            card_border: theme.border,
            pill_bg: hsla(0.0, 0.0, 1.0, 0.078),
            pill_border: hsla(0.0, 0.0, 1.0, 0.0),
            text_primary: hsla(0.0, 0.0, 0.98, 1.0),
            text_secondary: hsla(0.0, 0.0, 1.0, 0.62),
            accent: theme.accent,
        }
    }

    /// The counter the pill shows, `N / M` (1-based).
    pub(crate) fn counter(&self) -> String {
        format!("{} / {}", self.selected + 1, self.cards.len())
    }
}

/// The panel's rectangle in the window: just under half the window's width,
/// proportioned like the reference panel (about 31% of that width tall) and
/// centred. Every inner metric scales with the panel via [`scale_of`].
fn panel_box(width: f32, height: f32) -> (f32, f32, f32, f32) {
    let panel_w = (width * 0.48).clamp(300.0, 1200.0);
    let panel_h = (panel_w * 0.328).min((height - 24.0).max(160.0));
    let x = (width - panel_w) / 2.0;
    let y = (height - panel_h) / 2.0;
    (x, y, panel_w, panel_h)
}

/// The design is drawn at the reference panel width of 1090 pt; a panel of
/// another width scales every metric by this factor.
fn scale_of(panel_w: f32) -> f32 {
    (panel_w / 1090.0).clamp(0.34, 1.15)
}

/// Where a card's placeholder favicon sits: centred on the selected card,
/// top-right on cards after it and top-left on cards before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FaviconCorner {
    Centre,
    TopLeft,
    TopRight,
}

pub(crate) fn favicon_corner(index: usize, selected: usize) -> FaviconCorner {
    match index.cmp(&selected) {
        std::cmp::Ordering::Equal => FaviconCorner::Centre,
        std::cmp::Ordering::Less => FaviconCorner::TopLeft,
        std::cmp::Ordering::Greater => FaviconCorner::TopRight,
    }
}

/// Where one card lands in the carousel, in panel-local points, with a scale
/// and opacity about its centre. `depth` grows with distance from the
/// selected card (0 there) and sorts the paint order, farthest first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CardPlacement {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub opacity: f32,
    pub depth: f32,
    pub selected: bool,
}

/// Lay the ring out inside a panel `width` by `height` at presence
/// visibility `visibility`. The selected card is always centred; the cards
/// before it stack to the left and the cards after it to the right, never
/// wrapping around.
pub(crate) fn placements(cards: usize, selected: usize, width: f32, height: f32, visibility: f32) -> Vec<CardPlacement> {
    if cards == 0 {
        return Vec::new();
    }
    let visibility = visibility.clamp(0.0, 1.0);
    let card_w = width * 0.3183;
    let card_h = card_w * 0.622;
    let center_x = width / 2.0;
    let center_y = height * 0.387;
    let rise = (1.0 - visibility) * super::anim::PANEL_RISE * 2.0;
    let mut list = Vec::new();
    for index in 0..cards {
        let offset = index as i32 - selected as i32;
        let away = offset.abs() as usize;
        if away > FAN as usize {
            continue;
        }
        let w = card_w * SCALE[away];
        let h = card_h * SCALE[away];
        let side = if offset < 0 { -1.0 } else { 1.0 };
        let x = center_x + side * SPACING[away] * card_w - w / 2.0;
        let y = center_y - h / 2.0 + away as f32 * 1.5 * scale_of(width) + rise;
        list.push(CardPlacement {
            index,
            x,
            y,
            width: w,
            height: h,
            scale: 0.95 + 0.05 * visibility,
            opacity: OPACITY[away] * visibility,
            depth: (away as f32) / FAN as f32,
            selected: offset == 0,
        });
    }
    list.sort_by(|a, b| b.depth.total_cmp(&a.depth).then(a.index.cmp(&b.index)));
    list
}

/// The switcher's stage: scrim, the dark glass panel with the carousel inside
/// it, and the pill at the panel's bottom centre.
pub(crate) fn element(_cx: &mut Cx, model: &TabSwitcherModel, width: f32, height: f32) -> El {
    let vis = model.visibility.clamp(0.0, 1.0);
    let mut root = stack()
        .key(STAGE)
        .fill_width()
        .fill_height()
        .role(Role::Group)
        .label("Tab switcher");
    let scrim = model.scrim.alpha(model.scrim.a * vis);
    root = root.child(el().key("tab-switcher-scrim").inset(0.0).fill(paint(scrim)));
    let (px, py, pw, ph) = panel_box(width, height);
    let k = scale_of(pw);
    let mut panel = stack()
        .key(PANEL)
        .left(px)
        .top(py)
        .size(pw, ph)
        .radius((20.0 * k).clamp(10.0, 20.0))
        .squircle()
        .clip()
        .fill(Gradient::vertical().stop(0.0, paint(PANEL_TOP)).stop(1.0, paint(PANEL_BOTTOM)))
        .shadow(Shadow::drop(12.0 * k, 40.0 * k).paint(Paint::black(0.40)))
        .opacity(vis)
        .translate(0.0, (1.0 - vis) * super::anim::PANEL_RISE);
    if model.cards.is_empty() {
        return root.child(panel);
    }
    let places = placements(model.cards.len(), model.selected, pw, ph, vis);
    let mut cards = stack().fill_width().fill_height();
    for place in &places {
        if let Some(card) = model.cards.get(place.index) {
            cards = cards.child(card_element(card, place, model, &card_key(place.index), k));
        }
    }
    panel = panel.child(cards);
    panel = panel.child(pill(model, ph, k));
    root.child(panel)
}

fn favicon_or_globe(png: Option<&Png>, size: f32) -> El {
    match png.and_then(secant_favicons::bitmap) {
        Some(bitmap) => image(&bitmap).size(size, size).radius(size * 0.24).squircle().decorative(),
        None => icon(&glyph(Glyph::Globe)).size(size - 1.0, size - 1.0).ink(Paint::white(0.82)).decorative(),
    }
}

fn card_element(card: &CardModel, place: &CardPlacement, model: &TabSwitcherModel, key: &str, k: f32) -> El {
    let (w, h) = (place.width, place.height);
    let inset = (BEZEL_INSET * k).max(3.0);
    let iw = (w - inset * 2.0).max(1.0);
    let ih = (h - inset * 2.0).max(1.0);
    let corner = favicon_corner(place.index, model.selected);
    let (preview, badge): (El, Option<El>) = match card.preview_png.as_ref().and_then(secant_favicons::bitmap) {
        Some(bitmap) => {
            let shot = image(&bitmap)
                .key(format!("{key}-preview"))
                .left(0.0)
                .top(0.0)
                .size(iw, ih)
                .fit(Fit::Cover)
                .decorative();
            let badge = row()
                .left((10.0 * k).max(5.0))
                .top((10.0 * k).max(5.0))
                .size((24.0 * k).clamp(14.0, 24.0), (24.0 * k).clamp(14.0, 24.0))
                .radius((7.0 * k).clamp(4.0, 7.0))
                .squircle()
                .align(Align::Center)
                .justify(Justify::Center)
                .fill(Paint::black(0.46))
                .hairline(Paint::white(0.20))
                .child(favicon_or_globe(card.favicon_png.as_ref(), (16.0 * k).clamp(10.0, 16.0)))
                .decorative();
            (shot, Some(badge))
        }
        None => {
            // No preview yet: a plain near-black card carrying only its
            // favicon — centred on the selected card, in the corner facing
            // away from the carousel's middle on the others.
            let tile = match corner {
                FaviconCorner::Centre => (44.0 * k).clamp(20.0, 44.0),
                _ => (24.0 * k).clamp(14.0, 24.0),
            };
            let face = favicon_or_globe(card.favicon_png.as_ref(), tile);
            let mut holder = row().child(face);
            holder = match corner {
                FaviconCorner::Centre => holder
                    .key(format!("{key}-favicon"))
                    .left(0.0)
                    .top(0.0)
                    .right(0.0)
                    .bottom(0.0)
                    .align(Align::Center)
                    .justify(Justify::Center),
                FaviconCorner::TopLeft => {
                    let pad = (10.0 * k).max(5.0);
                    holder.key(format!("{key}-favicon")).left(pad).top(pad)
                }
                FaviconCorner::TopRight => {
                    let pad = (10.0 * k).max(5.0);
                    holder.key(format!("{key}-favicon")).right(pad).top(pad)
                }
            };
            let plain = stack()
                .key(format!("{key}-placeholder"))
                .left(0.0)
                .top(0.0)
                .size(iw, ih)
                .fill(paint(PLACEHOLDER))
                .child(holder)
                .decorative();
            (plain, None)
        }
    };
    let mut screen = stack()
        .key(format!("{key}-screen"))
        .left(inset)
        .top(inset)
        .size(iw, ih)
        .radius((8.0 * k).clamp(5.0, 8.0))
        .squircle()
        .clip()
        .child(preview);
    if let Some(badge) = badge {
        screen = screen.child(badge);
    }
    let shadow = if place.selected {
        Shadow::drop(10.0 * k, 30.0 * k).paint(Paint::black(0.52))
    } else {
        Shadow::drop(4.0 * k, 14.0 * k).paint(Paint::black(0.34))
    };
    stack()
        .key(key)
        .left(place.x)
        .top(place.y)
        .size(w, h)
        .radius((14.0 * k).clamp(8.0, 14.0))
        .squircle()
        .clip()
        .fill(paint(BEZEL))
        .shadow(shadow)
        .scale(place.scale)
        .opacity(place.opacity)
        .animate(secant::motion::SMOOTH)
        .child(screen)
        .role(Role::Button)
        .label(card.title.clone())
}

fn pill(model: &TabSwitcherModel, panel_h: f32, k: f32) -> El {
    let Some(card) = model.cards.get(model.selected) else {
        return row().decorative();
    };
    let count = model.cards.len();
    let window = if count <= 5 {
        0..count
    } else {
        let start = model.selected.saturating_sub(2).min(count - 5);
        start..start + 5
    };
    let dots = row().gap((4.0 * k).max(2.0)).align(Align::Center).children(window.map(|index| {
        let on = index == model.selected;
        el()
            .width(if on { (16.0 * k).max(9.0) } else { (5.0 * k).max(3.0) })
            .height((6.0 * k).max(3.5))
            .radius((3.0 * k).max(2.0))
            .fill(paint(if on { model.accent } else { model.text_secondary.alpha(0.38) }))
            .decorative()
    }));
    let face_size = (26.0 * k).clamp(14.0, 26.0);
    let face = row()
        .size(face_size, face_size)
        .radius((8.0 * k).clamp(4.0, 8.0))
        .squircle()
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(Paint::white(0.92))
        .child(favicon_or_globe(card.favicon_png.as_ref(), (20.0 * k).clamp(11.0, 20.0)))
        .decorative();
    let height = (54.0 * k).clamp(26.0, 54.0);
    let capsule = row()
        .key(PILL)
        .height(height)
        .padding_sides([(12.0 * k).max(5.0), (16.0 * k).max(7.0), (12.0 * k).max(5.0), (18.0 * k).max(8.0)])
        .gap((11.0 * k).max(5.0))
        .align(Align::Center)
        .radius(height / 2.0)
        .squircle()
        .fill(paint(model.pill_bg))
        .shadow(Shadow::drop(2.0 * k, 10.0 * k).paint(Paint::black(0.26)))
        .child(face)
        .child(
            text(card.title.clone())
                .font_size((15.0 * k).clamp(9.5, 15.0))
                .weight(650.0)
                .ink(paint(model.text_primary))
                .max_width((230.0 * k).clamp(80.0, 230.0))
                .truncate(),
        )
        .child(dots)
        .child(
            text(model.counter())
                .font_size((13.5 * k).clamp(8.5, 13.5))
                .weight(600.0)
                .ink(paint(model.text_secondary)),
        );
    row()
        .left(0.0)
        .right(0.0)
        .top(panel_h - (14.0 * k).max(6.0) - height)
        .justify(Justify::Center)
        .child(capsule)
}

/// `black` is used by the panel's shadow through `Paint::black`; keep the
/// shared helper import honest for tests that compare panel colours.
#[allow(dead_code)]
const _: Hsla = black();

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::SpaceTheme;

    fn projection(cards: usize, selected: usize) -> super::super::tab_switcher::TabSwitcherProjection {
        super::super::tab_switcher::TabSwitcherProjection {
            cards: (0..cards)
                .map(|i| crate::state::TabSwitcherCard {
                    title: format!("Tab {}", i + 1),
                    url: format!("https://www.site-{}.example/page", i + 1),
                    favicon_png: None,
                    preview_png: None,
                    accent: None,
                    active: i == 0,
                })
                .collect(),
            selected,
            visibility: 1.0,
            opening: true,
        }
    }

    #[test]
    fn the_selected_card_sits_centred_and_front_most_and_neighbours_fan_out() {
        let width = 1140.0;
        let height = 390.0;
        let places = placements(5, 2, width, height, 1.0);
        assert_eq!(places.len(), 5);
        let centre = places.last().expect("selected is drawn last");
        assert!(centre.selected && centre.index == 2);
        assert_eq!(centre.scale, 1.0);
        assert_eq!(centre.opacity, 1.0);
        assert!((centre.x + centre.width / 2.0 - width / 2.0).abs() < 1e-3);
        assert!(centre.width > centre.height && (centre.width / centre.height - 1.61).abs() < 0.02, "landscape preview card");
        let left = places.iter().find(|p| p.index == 1).unwrap();
        let right = places.iter().find(|p| p.index == 3).unwrap();
        assert!(left.x < centre.x && right.x > centre.x);
        assert!(left.width < centre.width && right.width < centre.width);
        assert!(left.opacity < centre.opacity && right.opacity < centre.opacity);
        assert_eq!(left.width, right.width);
        // The neighbour tucks behind the selected card: its centre is less
        // than one card width away, so a strip of it shows beside the middle.
        assert!(centre.x - left.x < left.width + centre.width, "cards overlap instead of standing apart");
        // Farther cards are smaller and dimmer still.
        let far_left = places.iter().find(|p| p.index == 0).unwrap();
        let far_right = places.iter().find(|p| p.index == 4).unwrap();
        assert!(far_left.width < left.width && far_right.width < right.width);
        assert!(far_left.opacity < left.opacity && far_right.opacity < right.opacity);
        // Painting order puts the selected card in front, then its nearer
        // neighbours over the farther ones.
        let order: Vec<usize> = places.iter().map(|p| p.index).collect();
        assert_eq!(order.last(), Some(&2));
        assert!(order.iter().position(|&i| i == 1).unwrap() > order.iter().position(|&i| i == 0).unwrap());
        assert!(order.iter().position(|&i| i == 3).unwrap() > order.iter().position(|&i| i == 4).unwrap());
    }

    #[test]
    fn the_fan_never_wraps_end_of_ring_stacks_to_the_left() {
        // 7 / 7: the selected last card stays centred; earlier cards stack
        // left; the right side is empty.
        let width = 1140.0;
        let height = 390.0;
        let places = placements(7, 6, width, height, 1.0);
        let centre = places.iter().find(|p| p.selected).unwrap();
        assert_eq!(centre.index, 6);
        assert!((centre.x + centre.width / 2.0 - width / 2.0).abs() < 1e-3);
        assert!(places.iter().all(|p| p.index <= 6));
        let right: Vec<_> = places.iter().filter(|p| p.x > centre.x).collect();
        assert!(right.is_empty(), "nothing fans to the right of the last card");
        let shown: Vec<usize> = places.iter().filter(|p| !p.selected).map(|p| p.index).collect();
        assert!(!shown.is_empty() && shown.iter().all(|&i| i < 6));
        assert!(shown.contains(&5), "the card before the last is shown beside it");
        for place in places.iter().filter(|p| !p.selected) {
            assert!(place.x + place.width / 2.0 < centre.x, "every earlier card sits left of centre");
        }
        // The start mirrors it: the selected first card has nothing to its left.
        let start = placements(7, 0, width, height, 1.0);
        let centre = start.iter().find(|p| p.selected).unwrap();
        assert!(start.iter().filter(|p| !p.selected).all(|p| p.x + p.width / 2.0 > centre.x));
    }

    #[test]
    fn only_neighbours_in_the_fan_are_drawn() {
        let places = placements(12, 6, 1140.0, 390.0, 1.0);
        assert!(places.len() <= (FAN as usize * 2) + 1);
        assert!(places.iter().all(|p| (p.index as i32 - 6).abs() <= FAN));
    }

    #[test]
    fn opening_starts_smaller_dimmer_and_lifted_then_settles() {
        let at_rest = placements(3, 0, 1140.0, 390.0, 1.0);
        let entered = placements(3, 0, 1140.0, 390.0, 0.5);
        let centre_rest = at_rest.iter().find(|p| p.selected).unwrap();
        let centre_entered = entered.iter().find(|p| p.selected).unwrap();
        assert!(centre_entered.opacity < centre_rest.opacity);
        assert!(centre_entered.scale < centre_rest.scale);
        assert!(centre_entered.y > centre_rest.y, "rises into place");
        let gone = placements(3, 0, 1140.0, 390.0, 0.0);
        assert!(gone.iter().all(|p| p.opacity == 0.0));
    }

    #[test]
    fn the_panel_is_a_compact_glass_panel_centred_in_the_window() {
        let (x, y, w, h) = panel_box(1900.0, 1150.0);
        assert!(w > 1900.0 * 0.4 && w < 1900.0 * 0.6, "just under half the window: {w}");
        assert!(h > 1150.0 * 0.2 && h < 1150.0 * 0.32, "about a quarter of the height: {h}");
        assert!(x > 0.0 && x + w < 1900.0);
        assert!((y + h / 2.0 - 575.0).abs() < 1e-3, "centred vertically");
    }

    #[test]
    fn the_placeholder_favicon_faces_away_from_the_carousel_centre() {
        assert_eq!(favicon_corner(2, 2), FaviconCorner::Centre, "the selected card centres its favicon");
        assert_eq!(favicon_corner(1, 2), FaviconCorner::TopLeft, "cards left of the selection");
        assert_eq!(favicon_corner(0, 2), FaviconCorner::TopLeft);
        assert_eq!(favicon_corner(3, 2), FaviconCorner::TopRight, "cards right of the selection");
        assert_eq!(favicon_corner(4, 2), FaviconCorner::TopRight);
    }

    #[test]
    fn the_backdrop_veil_is_subtle() {
        let theme = Theme::default_dark();
        let model = TabSwitcherModel::capture(&projection(3, 0), &theme);
        assert!(model.scrim.a <= 0.20, "the page behind stays clearly visible: {}", model.scrim.a);
        assert!(model.scrim.a > 0.05, "still a veil");
    }

    #[test]
    fn the_pill_shows_the_selected_tab_and_its_place_in_the_ring() {
        let model = TabSwitcherModel::capture(&projection(5, 2), &Theme::default_dark());
        assert_eq!(model.counter(), "3 / 5");
        assert_eq!(scale_of(1090.0), 1.0, "the reference panel width is the design unit");
        assert_eq!(model.cards[2].title, "Tab 3");
        assert!(model.cards[0].active && !model.cards[1].active);
        assert!(model.opening);
        assert!(model.text_primary.l > 0.9 && model.pill_bg.a < 0.2, "light pill text on dark glass");
        assert_eq!(model.accent, Theme::default_dark().accent, "the active dot carries the accent");
    }

    #[test]
    fn a_placeholder_card_is_plain_black_not_tinted_by_the_site() {
        let mut with_accent = projection(1, 0);
        with_accent.cards[0].accent = Some(hsla(0.6, 0.8, 0.5, 1.0));
        with_accent.cards[0].url = "https://green.example/".into();
        for appearance in [crate::theme::Appearance::Dark, crate::theme::Appearance::Light] {
            let theme = Theme::resolve(&SpaceTheme { appearance, ..SpaceTheme::default_dark() });
            let model = TabSwitcherModel::capture(&with_accent, &theme);
            assert!(model.cards[0].preview_png.is_none());
            assert!(PLACEHOLDER.s < 0.001, "no site colour: {}", PLACEHOLDER.s);
            assert!(PLACEHOLDER.l < 0.15, "near-black: {}", PLACEHOLDER.l);
        }
    }
}

#[cfg(test)]
mod png_tests {
    use super::*;
    use crate::frame::secant_about::tests::{over_wallpaper, snapshot};

    fn sample_card(index: usize, title: &str, url: &str, preview: Option<Png>) -> crate::state::TabSwitcherCard {
        crate::state::TabSwitcherCard {
            title: title.into(),
            url: url.into(),
            favicon_png: None,
            preview_png: preview,
            accent: None,
            active: index == 0,
        }
    }

    /// The carousel and its pill over a desktop, to PNG: `TANGENT_SECANT_PNG_DIR`
    /// names the directory.
    #[test]
    #[ignore = "writes PNGs; run on demand"]
    fn tab_switcher_pngs() {
        let mut gpu = secant::gpu::Headless::new().expect("a GPU");
        let titles = ["Ardia · Room to browse", "Tangent — Every arc deserves", "Hacker News", "GitHub · tangent", "Mail", "Design notes", "Unity"];
        let urls = [
            "https://ardia.example/",
            "https://tangent.place/",
            "https://news.ycombinator.com/",
            "https://github.com/d4mr/tangent",
            "https://mail.example.com/",
            "https://notes.example.com/",
            "https://unity.com/",
        ];
        for (name, selected, count) in [("dark", 1, 5), ("end", 6, 7)] {
            let theme = Theme::default_dark();
            let cards = (0..count).map(|index| sample_card(index, titles[index], urls[index], None)).collect();
            let projection = super::super::tab_switcher::TabSwitcherProjection { cards, selected, visibility: 1.0, opening: true };
            let model = TabSwitcherModel::capture(&projection, &theme);
            let body = model.clone();
            let mut ui = Ui::new(
                ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark },
                move |cx| over_wallpaper(true, element(cx, &body, 1280.0, 800.0)),
            );
            ui.set_reduced_motion(true);
            ui.settle(1280.0, 800.0, 1.0 / 60.0, 60);
            snapshot(&mut gpu, &ui, (1280.0, 800.0), &format!("tab-switcher-{name}"));
        }
    }
}
