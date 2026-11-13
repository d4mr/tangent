//! The window's paint-only UNDERLAY root.
//!
//! Sandwich compositing: web pages, every one of them rendered by Chromium's
//! single views compositor, sit ON TOP of this surface and BELOW the window's
//! other surface (the OVERLAY, [`BrowserFrame`]). The host inserts a second
//! NSView sorted below the compositor and attaches this root to it
//! (`tangent_gpui_window_attach_underlay` -> [`super::attach_underlay`]).
//! Everything that must be BEHIND a page is painted here, once, as ordinary
//! opaque/translucent fills; everything that must be in front of a page stays
//! on the overlay.
//!
//! This root owns NO input: no listeners and no focus. The host's overlay
//! NSView is the only input target.
//!
//! What it paints, from back to front:
//!
//! 1. The full-window frame fill — the theme's window-space gradient
//!    ([`Theme::frame_fill_stack`]) as ONE full-height stack. The overlay
//!    paints no frame fill anywhere; with the frame behind the pages there is
//!    no reason to slice it into gutter bands, and a translucent band painted
//!    twice (once here, once above) would double its alpha.
//! 2. The island's elevation: one rounded plate at the island rect
//!    ([`crate::state::island_edges`] at the LIVE `peek_recede`; the host
//!    applies the same value as a layer transform on the page, so the plate and
//!    the page coincide at every tick), an opaque body and the island's shadow.
//!    The page covers the body; it is visible only where a page is transparent
//!    or for the one-frame lag between this surface's tick and the
//!    compositor's. All four corners round at the island radius: the overlay's
//!    URL strip rounds its own top corners over the plate's top, and a
//!    square-topped plate would fill those two notches with an opaque chip on a
//!    translucent frame; the page's native bottom corners coincide with the
//!    plate's bottom ones.
//!
//! The plate is skipped when no page is expected in the island, Landing
//! (`empty_state`) and the create-space draft, so the overlay's glass material
//! there still lets the window backdrop through. In HTML5 fullscreen the root
//! paints nothing.
//!
//! Everything it paints is captured by [`UnderlayFacts::capture`], and the
//! frame tick ([`super::fire_window_frame`]) calls the SAME function to decide
//! whether this surface is dirty: the underlay is drawn only when a fact it
//! paints changed, never unconditionally per host tick.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Context, Hsla, IntoElement, ParentElement, Render, Styled, Window, div, px};

use crate::state::{WindowState, island_edges};
use crate::theme::Theme;

/// Every input of [`UnderlayFrame::render`], by value, comparable. The tick
/// path compares consecutive captures to find the dirty edge; the render
/// reads its geometry from the same capture. A paint input that is not in
/// here cannot be painted — that is the structure that keeps the layer from
/// going stale.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlayFacts {
    /// Window size in logical px (host-pushed `WindowState::width/height`).
    width: f32,
    height: f32,
    /// `WindowState::fullscreen_hides_chrome()`: paint nothing at all.
    chrome_hidden: bool,
    /// `WindowState::effective_sidebar_width()` — the island's left edge.
    sidebar_width: f32,
    /// The LIVE `peek_recede`; the plate follows it exactly as the page's
    /// native transform does.
    recede: f32,
    /// A native page is expected in the island: not Landing, not the draft.
    /// Without one the plate is skipped (see the module doc).
    page_expected: bool,
    /// The theme pieces the frame fill and the plate read.
    frame_stops: Vec<Hsla>,
    frame_offsets: Vec<f32>,
    frame_base: Hsla,
    island_radius: f32,
}

impl UnderlayFacts {
    pub(crate) fn capture(state: &WindowState, theme: &Theme) -> Self {
        Self {
            width: state.width as f32,
            height: state.height as f32,
            chrome_hidden: state.fullscreen_hides_chrome(),
            sidebar_width: state.effective_sidebar_width().into(),
            recede: state.peek_recede,
            page_expected: !state.empty_state && !state.space_draft_layout_active(),
            frame_stops: theme.frame_stops.clone(),
            frame_offsets: theme.frame_offsets.clone(),
            frame_base: theme.frame_base,
            island_radius: theme.metrics.island_radius.into(),
        }
    }

    /// Whether the full-window frame fill is painted (false only in
    /// fullscreen, where the page owns the whole window).
    pub(crate) fn paints_frame(&self) -> bool {
        !self.chrome_hidden
    }

    /// The island plate `(x, y, width, height)` at the live recede, or
    /// `None` when no plate is painted (fullscreen, Landing, draft).
    pub(crate) fn plate_rect(&self) -> Option<(f32, f32, f32, f32)> {
        if self.chrome_hidden || !self.page_expected {
            return None;
        }
        let (left, top, right, bottom) =
            island_edges(self.width, self.height, self.sidebar_width, self.recede);
        Some((left, top, (right - left).max(0.0), (bottom - top).max(0.0)))
    }
}

/// What the underlay paints, as plain numbers: the frame fill's slices and
/// the island plate with its elevation, derived from one [`UnderlayFacts`]
/// capture and the theme by the same calls [`UnderlayFrame::render`] makes.
/// The Secant underlay (`secant_underlay.rs`) draws from this; it carries no
/// framework type but the colors' `Hsla`.
#[cfg(feature = "secant-underlay")]
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct UnderlayPaint {
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// Device pixels per point of the surface it is drawn for. GPUI rounds
    /// authored lengths to device pixels before layout (`to_taffy`); the
    /// Secant tree mirrors that, so it needs the scale.
    pub(crate) scale: f32,
    /// The full-window frame fill, top to bottom, `(slice, flex weight)`;
    /// empty when nothing is painted (fullscreen).
    pub(crate) frame: Vec<(crate::theme::FrameSlice, f32)>,
    pub(crate) plate: Option<UnderlayPlate>,
}

/// The island plate: an opaque rounded rect with the island's elevation.
#[cfg(feature = "secant-underlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlayPlate {
    /// `(x, y, width, height)`, logical px.
    pub(crate) rect: (f32, f32, f32, f32),
    pub(crate) radius: f32,
    pub(crate) color: Hsla,
    pub(crate) shadows: Vec<UnderlayShadow>,
}

/// One drop shadow; `blur` is the Gaussian's deviation.
#[cfg(feature = "secant-underlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlayShadow {
    pub(crate) color: Hsla,
    pub(crate) offset: (f32, f32),
    pub(crate) blur: f32,
    pub(crate) spread: f32,
}

#[cfg(feature = "secant-underlay")]
impl UnderlayPaint {
    pub(crate) fn new(facts: &UnderlayFacts, theme: &Theme, scale: f32) -> Self {
        let frame = if facts.paints_frame() {
            theme.frame_fill_slices(0.0, facts.height, facts.height)
        } else {
            Vec::new()
        };
        let plate = facts.plate_rect().map(|(x, y, width, height)| {
            // As the GPUI render: opaque, sampled at the plate's midpoint.
            let mid = (y + height * 0.5) / facts.height.max(1.0);
            let mut color = theme.frame_color_at(mid);
            color.a = 1.0;
            UnderlayPlate {
                rect: (x, y, width, height),
                radius: facts.island_radius,
                color,
                shadows: theme
                    .island_shadow()
                    .into_iter()
                    .filter(|shadow| !shadow.inset)
                    .map(|shadow| UnderlayShadow {
                        color: shadow.color,
                        offset: (shadow.offset.x.into(), shadow.offset.y.into()),
                        blur: shadow.blur_radius.into(),
                        spread: shadow.spread_radius.into(),
                    })
                    .collect(),
            }
        });
        Self { width: facts.width, height: facts.height, scale, frame, plate }
    }
}

/// The underlay's root entity. Holds only the window's shared state and the
/// shared resolved theme (written by the overlay root at the top of every
/// one of its renders); no listeners, no focus, no ids.
pub(crate) struct UnderlayFrame {
    state: Rc<RefCell<WindowState>>,
    theme: Rc<RefCell<Theme>>,
}

impl UnderlayFrame {
    pub(crate) fn new(state: Rc<RefCell<WindowState>>, theme: Rc<RefCell<Theme>>) -> Self {
        Self { state, theme }
    }
}

impl Render for UnderlayFrame {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Scoped borrows, cloned out; nothing below may dispatch anywhere,
        // but the house rule (no RefCell borrow across element construction)
        // holds here as everywhere.
        let theme = self.theme.borrow().clone();
        let facts = UnderlayFacts::capture(&self.state.borrow(), &theme);

        // No id, no listeners, no focus: this root must never claim input.
        let root = div().size_full().relative();
        if !facts.paints_frame() {
            return root;
        }
        let height = px(facts.height);
        let root = root.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .children(super::frame_fill_children(&theme, px(0.0), height, height)),
        );
        let Some((x, y, width, plate_height)) = facts.plate_rect() else {
            return root;
        };
        // Opaque frame colour sampled at the plate's vertical midpoint: the
        // body is covered by the page, so gradient fidelity inside it does
        // not matter, and an opaque fill is what keeps the plate's own shadow
        // body (gpui paints the blurred rect under the element) from
        // showing through.
        let mid = (y + plate_height * 0.5) / facts.height.max(1.0);
        let mut plate = theme.frame_color_at(mid);
        plate.a = 1.0;
        root.child(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(width))
                .h(px(plate_height))
                .rounded(px(facts.island_radius))
                .bg(plate)
                .shadow(theme.island_shadow()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::UnderlayFacts;
    use crate::state::{PEEK_RECEDE_INSET, WindowState, island_edges};
    use crate::theme::Theme;

    fn facts_for(state: &WindowState) -> UnderlayFacts {
        UnderlayFacts::capture(state, &Theme::default_dark())
    }

    /// HTML5 fullscreen: the page owns the whole window, so the underlay
    /// paints neither the frame fill nor the plate.
    #[test]
    fn fullscreen_paints_nothing() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        state.fullscreen = true;
        let facts = facts_for(&state);
        assert!(!facts.paints_frame());
        assert_eq!(facts.plate_rect(), None);
    }

    /// The plate is the island at the LIVE recede — the same value the host
    /// applies as the page's layer transform — so plate and page coincide at
    /// every tick, flush and receded alike.
    #[test]
    fn the_plate_follows_the_live_recede() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        for recede in [0.0_f32, 0.4, 1.0] {
            state.peek_recede = recede;
            let facts = facts_for(&state);
            assert!(facts.paints_frame());
            let (left, top, right, bottom) = island_edges(
                1440.0,
                900.0,
                state.effective_sidebar_width().into(),
                recede,
            );
            assert_eq!(
                facts.plate_rect(),
                Some((left, top, right - left, bottom - top)),
                "recede {recede}"
            );
        }
        let flush = {
            state.peek_recede = 0.0;
            facts_for(&state).plate_rect().unwrap()
        };
        let receded = {
            state.peek_recede = 1.0;
            facts_for(&state).plate_rect().unwrap()
        };
        assert_eq!(receded.0 - flush.0, PEEK_RECEDE_INSET);
        assert_eq!(flush.2 - receded.2, 2.0 * PEEK_RECEDE_INSET);
    }

    /// Landing and the create-space draft put GLASS in the island (the
    /// overlay's `page_card_surface(Glass)`), which must keep seeing the
    /// window backdrop: no opaque plate is painted under them. The frame fill
    /// still is — it is the frame.
    #[test]
    fn no_plate_under_landing_or_the_draft() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        state.empty_state = true;
        let landing = facts_for(&state);
        assert!(landing.paints_frame());
        assert_eq!(landing.plate_rect(), None);

        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        assert!(state.begin_space_draft_layout());
        let draft = facts_for(&state);
        assert!(draft.paints_frame());
        assert_eq!(draft.plate_rect(), None);
        assert!(state.end_space_draft_layout());
        assert!(facts_for(&state).plate_rect().is_some());
    }

    /// The tick's dirty check is a plain comparison of captures: equal
    /// inputs are not dirty, and every painted input is an input.
    #[test]
    fn captures_compare_by_painted_inputs() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let before = facts_for(&state);
        assert_eq!(before, facts_for(&state));
        state.peek_recede = 0.5;
        assert_ne!(before, facts_for(&state));
        state.peek_recede = 0.0;
        state.sidebar_width = gpui::px(260.0);
        assert_ne!(before, facts_for(&state));
        state.sidebar_width = gpui::px(200.0);
        assert_eq!(before, facts_for(&state));
        let mut light = Theme::default_dark();
        light.frame_base = gpui::white();
        assert_ne!(before, UnderlayFacts::capture(&state, &light));
    }
}
