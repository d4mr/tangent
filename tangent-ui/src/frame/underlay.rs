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
//! 1. The full-window frame fill, the theme's gradient and grain
//!    ([`Theme::frame_paint`]) as ONE element. The overlay paints no frame fill
//!    anywhere: a translucent fill painted twice (once here, once above) would
//!    double its alpha.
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

use crate::ui_types::Hsla;

use crate::devtools_dock::{DevToolsDock, PaneFacts, page_layout, shown_ratio_on, stacked_bar_top};
use crate::state::{TOP_BAR_HEIGHT, WindowState, island_edges};
use crate::theme::{FrameFinish, FramePaint, Theme};

/// Every input of [`UnderlayPaint`], by value, comparable. The tick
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
    /// The LIVE `peek_recede`; the plates follow it exactly as the page's
    /// native transform does.
    recede: f32,
    /// A native page is expected in the island: not Landing, not the draft.
    /// Without one the plates are skipped (see the module doc).
    page_expected: bool,
    /// Live split and docked-DevTools pane facts: each card gets its own
    /// plate so the 8pt divider gaps show the ONE continuous full-window
    /// frame gradient and grain with zero opaque slab across the gap.
    page_panes: PaneFacts,
    devtools_dock: DevToolsDock,
    /// The theme pieces the frame fill and the plates read.
    frame_stops: Vec<Hsla>,
    frame_offsets: Vec<f32>,
    frame_base: Hsla,
    frame_finish: FrameFinish,
    grain: f32,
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
            page_panes: state.shown_pane_facts(),
            devtools_dock: state.devtools_dock,
            frame_stops: theme.frame_stops.clone(),
            frame_offsets: theme.frame_offsets.clone(),
            frame_base: theme.frame_base,
            frame_finish: theme.frame_finish,
            grain: theme.grain,
            island_radius: theme.metrics.island_radius.into(),
        }
    }

    /// Whether the full-window frame fill is painted (false only in
    /// fullscreen, where the page owns the whole window).
    pub(crate) fn paints_frame(&self) -> bool {
        !self.chrome_hidden
    }

    /// The single-island plate rect `(x, y, width, height)` at the live recede,
    /// or `None` when no plate is painted (fullscreen, Landing, draft).
    #[cfg(test)]
    pub(crate) fn plate_rect(&self) -> Option<(f32, f32, f32, f32)> {
        if self.chrome_hidden || !self.page_expected {
            return None;
        }
        let (left, top, right, bottom) =
            island_edges(self.width, self.height, self.sidebar_width, self.recede);
        Some((left, top, (right - left).max(0.0), (bottom - top).max(0.0)))
    }

    /// Per-card plate rects `(x, y, width, height)` at the live recede.
    ///
    /// A single page with no docked DevTools yields one rect (the whole
    /// island). A split view (side-by-side or stacked) or docked DevTools
    /// yields one rect per card, leaving every 8pt divider gap completely open
    /// so the ONE continuous full-window Secant frame shows seamlessly through
    /// the separator with identical translucency, gradient, and grain.
    pub(crate) fn plate_rects(&self) -> Vec<(f32, f32, f32, f32)> {
        if self.chrome_hidden || !self.page_expected {
            return Vec::new();
        }
        let (fl, ft, fr, fb) = island_edges(self.width, self.height, self.sidebar_width, 0.0);
        let (rl, rt, rr, rb) = island_edges(self.width, self.height, self.sidebar_width, self.recede);
        let (fw, fh) = ((fr - fl).max(0.0), (fb - ft).max(0.0));
        let (rw, rh) = ((rr - rl).max(0.0), (rb - rt).max(0.0));
        if self.page_panes.split_ratio.is_none() && !self.page_panes.devtools[0] {
            return vec![(rl, rt, rw, rh)];
        }
        let flush_page = (
            fl.round() as i32,
            (ft + TOP_BAR_HEIGHT).round() as i32,
            fw.round().max(0.0) as i32,
            (fh - TOP_BAR_HEIGHT).round().max(0.0) as i32,
        );
        let panes = page_layout(flush_page, self.page_panes, self.devtools_dock);
        let stacked_lower_top = self
            .page_panes
            .split_ratio
            .filter(|_| self.page_panes.stacked)
            .map(|ratio| {
                let shown = shown_ratio_on(ratio, flush_page, true);
                stacked_bar_top(flush_page, shown) as f32
            });
        let map_recede = |(x, y, w, h): (f32, f32, f32, f32)| -> (f32, f32, f32, f32) {
            if self.recede == 0.0 || fw <= 0.0 || fh <= 0.0 {
                return (x, y, w.max(0.0), h.max(0.0));
            }
            let sx = rw / fw;
            let sy = rh / fh;
            (rl + (x - fl) * sx, rt + (y - ft) * sy, (w * sx).max(0.0), (h * sy).max(0.0))
        };
        let mut cards = Vec::with_capacity(4);
        let count = if self.page_panes.split_ratio.is_some() { 2 } else { 1 };
        for (index, pane) in panes.iter().take(count).enumerate() {
            if pane.page_w <= 0 || pane.page_h <= 0 {
                continue;
            }
            let bar_top = if index == 1 { stacked_lower_top.unwrap_or(ft) } else { ft };
            let px = pane.page_x as f32;
            let py = pane.page_y as f32;
            let pw = pane.page_w as f32;
            let ph = pane.page_h as f32;
            if !pane.has_devtools() {
                cards.push(map_recede((px, bar_top, pw, (py + ph - bar_top).max(0.0))));
            } else {
                let dx = pane.devtools_x as f32;
                let dy = pane.devtools_y as f32;
                let dw = pane.devtools_w as f32;
                let dh = pane.devtools_h as f32;
                if pane.is_column() {
                    let min_x = px.min(dx);
                    let max_x = (px + pw).max(dx + dw);
                    cards.push(map_recede((min_x, bar_top, max_x - min_x, (py - bar_top).max(0.0))));
                    cards.push(map_recede((px, py, pw, ph)));
                    cards.push(map_recede((dx, dy, dw, dh)));
                } else {
                    cards.push(map_recede((px, bar_top, pw, (py + ph - bar_top).max(0.0))));
                    cards.push(map_recede((dx, dy, dw, dh)));
                }
            }
        }
        if cards.is_empty() {
            cards.push((rl, rt, rw, rh));
        }
        cards
    }
}

/// What the underlay paints, as plain numbers: the frame fill and the island
/// card plates with their elevation, derived from one [`UnderlayFacts`] capture
/// and the theme. The Secant underlay (`secant_underlay.rs`) draws from this;
/// it carries no framework type but the colors' `Hsla`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct UnderlayPaint {
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// The full-window frame fill; `None` when nothing is painted
    /// (fullscreen).
    pub(crate) frame: Option<FramePaint>,
    pub(crate) plates: Vec<UnderlayPlate>,
}

/// One island card plate: an opaque rounded rect with the island's elevation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlayPlate {
    /// `(x, y, width, height)`, logical px.
    pub(crate) rect: (f32, f32, f32, f32),
    pub(crate) radius: f32,
    pub(crate) color: Hsla,
    pub(crate) shadows: Vec<UnderlayShadow>,
}

/// One drop shadow; `blur` is the Gaussian's deviation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct UnderlayShadow {
    pub(crate) color: Hsla,
    pub(crate) offset: (f32, f32),
    pub(crate) blur: f32,
    pub(crate) spread: f32,
}

impl UnderlayPaint {
    pub(crate) fn new(facts: &UnderlayFacts, theme: &Theme) -> Self {
        let frame = facts.paints_frame().then(|| theme.frame_paint());
        let shadows: Vec<UnderlayShadow> = theme
            .island_shadow()
            .into_iter()
            .filter(|shadow| !shadow.inset)
            .map(|shadow| UnderlayShadow {
                color: shadow.color,
                offset: (shadow.offset.x.into(), shadow.offset.y.into()),
                blur: shadow.blur_radius.into(),
                spread: shadow.spread_radius.into(),
            })
            .collect();
        let plates = facts
            .plate_rects()
            .into_iter()
            .map(|(x, y, width, height)| {
                // Opaque backing sampled at the card's vertical midpoint.
                let mid = (y + height * 0.5) / facts.height.max(1.0);
                let mut color = theme.frame_color_at(mid);
                color.a = 1.0;
                UnderlayPlate {
                    rect: (x, y, width, height),
                    radius: facts.island_radius,
                    color,
                    shadows: shadows.clone(),
                }
            })
            .collect();
        Self { width: facts.width, height: facts.height, frame, plates }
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
        state.sidebar_width = crate::ui_types::px(260.0);
        assert_ne!(before, facts_for(&state));
        state.sidebar_width = crate::ui_types::px(200.0);
        assert_eq!(before, facts_for(&state));
        let mut light = Theme::default_dark();
        light.frame_base = crate::ui_types::white();
        assert_ne!(before, UnderlayFacts::capture(&state, &light));
    }

    /// Grain and the finish are painted, so a change to either alone must
    /// redraw: the stored stops do not move when they do.
    #[test]
    fn grain_and_the_finish_are_painted_inputs() {
        let state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let before = facts_for(&state);
        let mut grainy = Theme::default_dark();
        grainy.grain = 0.05;
        assert_ne!(before, UnderlayFacts::capture(&state, &grainy));
        let mut drifted = Theme::default_dark();
        drifted.frame_finish.drift_h += 1.0;
        assert_ne!(before, UnderlayFacts::capture(&state, &drifted));
        let mut floored = Theme::default_dark();
        floored.frame_finish.floor_share = 0.5;
        assert_ne!(before, UnderlayFacts::capture(&state, &floored));
    }

    /// Fullscreen carries no frame paint; a window carries the theme's.
    #[test]
    fn the_paint_is_the_themes_frame() {
        let theme = Theme::default_dark();
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let paint = super::UnderlayPaint::new(&facts_for(&state), &theme);
        assert_eq!(paint.frame, Some(theme.frame_paint()));
        state.fullscreen = true;
        assert_eq!(super::UnderlayPaint::new(&facts_for(&state), &theme).frame, None);
    }

    /// A side-by-side or stacked split paints one card plate per pane and
    /// leaves the 8pt separator gap completely open so the ONE continuous
    /// full-window Secant frame shines through with identical translucency
    /// and grain.
    #[test]
    fn split_underlay_leaves_divider_gap_open_to_the_continuous_frame() {
        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        state.page_panes.split_ratio = Some(0.5);
        let side_by_side = facts_for(&state);
        let plates = side_by_side.plate_rects();
        assert_eq!(plates.len(), 2, "two distinct pane cards: {plates:?}");
        let gap_x = plates[1].0 - (plates[0].0 + plates[0].2);
        assert_eq!(gap_x, crate::devtools_dock::PANE_GAP as f32, "exact 8pt open gap between split panes: {plates:?}");
        assert_eq!(plates[0].1, plates[1].1, "both cards align at the top of their bars");
        assert_eq!(plates[0].3, plates[1].3, "both cards span full island height");

        state.page_panes.stacked = true;
        let stacked = facts_for(&state);
        assert_ne!(side_by_side, stacked, "layout change dirties underlay");
        let stacked_plates = stacked.plate_rects();
        assert_eq!(stacked_plates.len(), 2, "two stacked pane cards: {stacked_plates:?}");
        let gap_y = stacked_plates[1].1 - (stacked_plates[0].1 + stacked_plates[0].3);
        assert_eq!(gap_y, crate::devtools_dock::PANE_GAP as f32, "exact 8pt open horizontal gap: {stacked_plates:?}");
    }
}
