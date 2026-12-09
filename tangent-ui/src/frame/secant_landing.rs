//! Landing drawn by Secant: the empty space's plate,
//! its greeting and the new-tab field, over the GPUI Landing's projection
//! ([`LandingProjection`]).
//!
//! The frame's root stays the authority on whether Landing shows, its
//! arrival, the field's keyboard claim and what Enter does: Cmd+T there
//! asks for a fresh field (this one takes focus on each), the field's focus
//! is reported to it ([`RootRequest::LandingFocused`]) and Enter submits
//! through it ([`RootRequest::LandingSubmit`]), which opens the tab.

use std::rc::Rc;

use crate::ui_types::Hsla;
use secant::prelude::*;
use secant_kit::Kit;
use secant_kit::chrome::{Glyph, glyph};

use super::landing::LandingProjection;
use super::secant_host::paint;
use super::secant_sidebar::{Host, RootRequest};
use crate::theme::Theme;

/// The field's key: focus follows it.
pub(crate) const FIELD: &str = "landing-field";
/// The field's glass slab: the glass the overlay publishes for it.
pub(crate) const GLASS: &str = "landing-new-tab";

/// GPUI's field: its measure, height and type.
const FIELD_W: f32 = 600.0;
const FIELD_H: f32 = crate::components::FIELD_HEIGHT;

/// Landing for one window: the projection and where its plate sits.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LandingModel {
    pub landing: LandingProjection,
    /// The plate's left, top, right inset and bottom inset, in points.
    pub left: f32,
    pub top: f32,
    pub inset: f32,
    pub radius: f32,
    pub plate: Hsla,
    pub focus_edge: Hsla,
    /// The greeting's size and line height, the gap above the field, the
    /// arrival's rise, the field's text size and inset.
    pub greeting: (f32, f32),
    pub gap: f32,
    pub rise: f32,
    pub field_text: f32,
    pub field_inset: f32,
    pub field_gap: f32,
}

impl LandingModel {
    pub(crate) fn capture(landing: LandingProjection, theme: &Theme, sidebar_width: f32, has_top_bar: bool) -> Self {
        let edge: f32 = theme.metrics.edge_padding.into();
        let bar: f32 = if has_top_bar { theme.metrics.top_bar_height.into() } else { 0.0 };
        let greeting: f32 = theme.text.greeting.into();
        Self {
            landing,
            left: sidebar_width,
            top: edge + bar,
            inset: edge,
            radius: theme.metrics.island_radius.into(),
            plate: super::page_card_surface(theme, super::PageCardSurface::Glass),
            focus_edge: theme.accent.alpha(0.55),
            greeting: (greeting * 2.0, greeting * 2.4),
            gap: f32::from(theme.space.xl) * 2.0,
            rise: theme.space.md.into(),
            field_text: crate::components::field_text(theme).into(),
            field_inset: f32::from(theme.space.md) + f32::from(theme.space.lg),
            field_gap: theme.space.lg.into(),
        }
    }
}

/// Landing's plate over the empty island, the pair on its optical centre
/// (two parts above, three below), each arriving as GPUI's does.
pub(crate) fn element(cx: &mut Cx, model: &LandingModel, host: &Rc<Host>) -> El {
    let landing = &model.landing;
    let [greeting_t, field_t] = landing.arrival;
    // A fresh field for each Cmd+T: what it holds starts empty.
    let query = cx.state(&format!("landing-query-{}", landing.fresh), String::new);
    let submit = host.clone();
    let words = field(query.clone())
        .key(FIELD)
        .grow()
        .font_size(model.field_text)
        .focus_ring(false)
        .placeholder(super::page_identity::ADDRESS_PLACEHOLDER)
        .label(super::page_identity::ADDRESS_PLACEHOLDER)
        .on_submit(move |act| {
            let input = query.get(act);
            // GPUI's: an empty field ignores Enter and keeps the keyboard.
            if input.is_empty() {
                return;
            }
            submit.request(RootRequest::LandingSubmit(input));
            act.blur();
        })
        // Escape lets the keyboard go (and is still the root's, which
        // releases the field the same way).
        .shortcut_through("escape", |act| act.blur());
    let mut slab = row()
        .key(GLASS)
        .size(FIELD_W, FIELD_H)
        .radius(model.radius)
        .squircle()
        .material(cx, secant_kit::Material::Thick)
        .padding_xy(model.field_inset, 0.0)
        .gap(model.field_gap)
        .align(Align::Center)
        .child(
            icon(&glyph(Glyph::Search))
                .size(model.field_text, model.field_text)
                .ink(if landing.focused { Ink::Quiet } else { Ink::Faint })
                .decorative(),
        )
        .child(words);
    if landing.focused {
        slab = slab.border(1.0, paint(model.focus_edge));
    }
    let arriving = |el: El, t: f32| if t < 1.0 { el.opacity(t).translate(0.0, model.rise * (1.0 - t)) } else { el };
    let greeting = text(landing.greeting)
        .font_size(model.greeting.0)
        .line_height(model.greeting.1 / model.greeting.0)
        .weight(500.0)
        .ink(Ink::Primary);
    let pair = column()
        .fill_width()
        .fill_height()
        .align(Align::Center)
        .child(el().grow_by(2.0))
        .child(arriving(greeting, greeting_t))
        .child(el().height(model.gap))
        .child(arriving(slab, field_t))
        .child(el().grow_by(3.0));
    // A press on the plate outside the field lets the keyboard go; the press is
    // still the page's.
    let r = model.radius;
    stack()
        .left(model.left)
        .top(model.top)
        .right(model.inset)
        .bottom(model.inset)
        .radii([0.0, 0.0, r, r])
        .clip()
        .fill(paint(model.plate))
        .on_press_through(|act| act.blur())
        .child(pair)
}
