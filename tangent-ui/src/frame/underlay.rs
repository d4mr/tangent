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

use crate::devtools_dock::{DevToolsDock, PaneFacts, page_layout};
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
    split_preview: i32,
    /// The LIVE `peek_recede`; the plates follow it exactly as the page's
    /// native transform does.
    recede: f32,
    /// A native page is expected in the island: not Landing, not the draft.
    /// Without one the plates are skipped (see the module doc).
    page_expected: bool,
    /// Whether the main island wears a top bar above the page.
    has_top_bar: bool,
    /// Live split and docked-DevTools pane facts: each card gets its own
    /// plate so the 8pt divider gaps show the ONE continuous full-window
    /// frame gradient and grain with zero opaque slab across the gap.
    page_panes: PaneFacts,
    devtools_dock: DevToolsDock,
    /// Open extension side panel width (points) docked on the right of the
    /// island across an 8pt open space-frame gap, `None` when closed.
    /// Animated extension side panel `(shown_width, gap)` carved from the
    /// island's right edge.
    extension_side_panel_w: Option<(f32, f32)>,
    /// Each shown pane's URL bar / page background color (opaque fallback
    /// when a pane is widening faster than Chromium's Viz compositor can
    /// submit a wider frame, preventing dark/black resize tearing).
    pane_colors: [Option<Hsla>; 4],
    /// Panes displaying a Secant-rendered native page (`tangent://settings`)
    /// that use translucent Space-tinted glass (`PageCardSurface::Glass`) so
    /// the live Space gradient, grain, and macOS desktop vibrancy shine through.
    pane_glass: [bool; 4],
    /// Neutral page fill matching `secant_kit::chrome::page_fill` when a
    /// pane has not reported a `url_bar_color` (or for a docked DevTools card).
    default_page_color: Hsla,
    /// The theme pieces the frame fill and the plates read.
    frame_stops: Vec<Hsla>,
    frame_offsets: Vec<f32>,
    frame_base: Hsla,
    frame_finish: FrameFinish,
    grain: f32,
    island_radius: f32,
}

pub(crate) fn default_page_fill(theme: &Theme) -> Hsla {
    if theme.appearance.is_dark() {
        let hue = crate::oklch::Oklch::from_hsla(theme.frame_base).h_deg;
        crate::oklch::Oklch {
            l: 0.13,
            c: 0.004,
            h_deg: hue,
        }
        .to_hsla()
    } else {
        crate::oklch::Oklch {
            l: 0.995,
            c: 0.0,
            h_deg: 0.0,
        }
        .to_hsla()
    }
}

fn capture_pane_colors(state: &WindowState) -> [Option<Hsla>; 4] {
    let mut colors = [state.url_bar_color, None, None, None];
    if let Some(panes) = state.split_panes() {
        for (i, pane) in panes.iter().enumerate() {
            colors[i] = if state.active_tab_id.as_ref() == Some(&pane.key) {
                state.url_bar_color.or(pane.url_bar_color)
            } else {
                pane.url_bar_color
            };
        }
    }
    colors
}

fn capture_pane_glass(state: &WindowState) -> [bool; 4] {
    let mut glass = [false; 4];
    if !state.empty_state {
        if let Some(panes) = state.split_panes() {
            for (i, pane) in panes.iter().enumerate() {
                glass[i] = crate::state::is_secant_native_page_url(&pane.url);
            }
        } else {
            glass[0] = state.tabs.iter().any(|tab| {
                Some(&tab.key) == state.active_tab_id.as_ref()
                    && crate::state::is_secant_native_page_url(&tab.url)
            });
        }
    }
    glass
}

/// A card's `(x, y, width, height)`, and its pane's index.
type PlateSpec = ((f32, f32, f32, f32), Option<usize>);

impl UnderlayFacts {
    pub(crate) fn capture(state: &WindowState, theme: &Theme) -> Self {
        Self {
            width: state.width as f32,
            height: state.height as f32,
            chrome_hidden: state.fullscreen_hides_chrome(),
            sidebar_width: state.effective_sidebar_width().into(),
            split_preview: state.split_preview,
            recede: state.peek_recede,
            page_expected: !state.empty_state && !state.space_draft_layout_active(),
            has_top_bar: state.has_top_bar(),
            page_panes: state.shown_pane_facts(),
            devtools_dock: state.devtools_dock,
            extension_side_panel_w: state
                .extension_side_panel_metrics()
                .map(|(shown_w, gap, _)| (shown_w as f32, gap as f32)),
            pane_colors: capture_pane_colors(state),
            pane_glass: capture_pane_glass(state),
            default_page_color: default_page_fill(theme),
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

    /// Per-card plate specs `((x, y, width, height), pane_index)` at the live
    /// recede. `pane_index` is `Some(0|1)` for a page/bar card (filled with
    /// that pane's URL bar color or `default_page_color`) and `None` for a
    /// docked DevTools card (filled with `default_page_color`).
    ///
    /// A single page with no docked DevTools yields one rect (the whole
    /// island). A split view (side-by-side or stacked) or docked DevTools
    /// yields one rect per card, leaving every 8pt divider gap completely open
    /// so the ONE continuous full-window Secant frame shows seamlessly through
    /// the separator with identical translucency, gradient, and grain.
    fn plate_specs(&self) -> Vec<PlateSpec> {
        if self.chrome_hidden || !self.page_expected {
            return Vec::new();
        }
        let (fl, ft, fr, fb) = island_edges(self.width, self.height, self.sidebar_width, 0.0);
        let (rl, rt, rr, rb) =
            island_edges(self.width, self.height, self.sidebar_width, self.recede);
        let (fw, fh) = ((fr - fl).max(0.0), (fb - ft).max(0.0));
        let (rw, rh) = ((rr - rl).max(0.0), (rb - rt).max(0.0));
        let map_recede = |(x, y, w, h): (f32, f32, f32, f32)| -> (f32, f32, f32, f32) {
            if self.recede == 0.0 || fw <= 0.0 || fh <= 0.0 {
                return (x, y, w.max(0.0), h.max(0.0));
            }
            let sx = rw / fw;
            let sy = rh / fh;
            (
                rl + (x - fl) * sx,
                rt + (y - ft) * sy,
                (w * sx).max(0.0),
                (h * sy).max(0.0),
            )
        };
        let panel_metrics = self
            .extension_side_panel_w
            .filter(|&(w, gap)| (w + gap) > 0.0 && fw > (w + gap));
        let page_fw = panel_metrics.map_or(fw, |(w, gap)| (fw - w - gap).max(0.0));
        let panel_w = panel_metrics.and_then(|(w, _)| (w > 0.0).then_some(w));
        if self.page_panes.split_ratio.is_none() && !self.page_panes.devtools[0] {
            let offset = self.split_preview as f32;
            let page = (fl + offset.max(0.), ft, page_fw - offset.abs(), fh);
            let mut cards = vec![(map_recede(page), Some(0))];
            if let Some(pw) = panel_w {
                cards.push((map_recede((fr - pw, ft, pw, fh)), None));
            }
            return cards;
        }
        let bar_h = if self.has_top_bar {
            TOP_BAR_HEIGHT
        } else {
            0.0
        };
        let flush_page = (
            fl.round() as i32,
            (ft + bar_h).round() as i32,
            page_fw.round().max(0.0) as i32,
            (fh - bar_h).round().max(0.0) as i32,
        );
        let panes = page_layout(flush_page, self.page_panes, self.devtools_dock);
        let mut cards = Vec::with_capacity(4);
        let count = self.page_panes.count();
        for (index, pane) in panes.iter().take(count).enumerate() {
            if pane.page_w <= 0 || pane.page_h <= 0 {
                continue;
            }
            let bar_top = if self.page_panes.stacked && index > 0 {
                pane.page_y as f32 - bar_h
            } else {
                ft
            };
            let px = pane.page_x as f32;
            let py = pane.page_y as f32;
            let pw = pane.page_w as f32;
            let ph = pane.page_h as f32;
            if !pane.has_devtools() {
                cards.push((
                    map_recede((px, bar_top, pw, (py + ph - bar_top).max(0.0))),
                    Some(index),
                ));
            } else {
                let dx = pane.devtools_x as f32;
                let dy = pane.devtools_y as f32;
                let dw = pane.devtools_w as f32;
                let dh = pane.devtools_h as f32;
                if pane.is_column() {
                    let min_x = px.min(dx);
                    let max_x = (px + pw).max(dx + dw);
                    if py - bar_top > 0.5 {
                        cards.push((
                            map_recede((min_x, bar_top, max_x - min_x, (py - bar_top).max(0.0))),
                            Some(index),
                        ));
                    }
                    cards.push((map_recede((px, py, pw, ph)), Some(index)));
                    cards.push((map_recede((dx, dy, dw, dh)), None));
                } else {
                    cards.push((
                        map_recede((px, bar_top, pw, (py + ph - bar_top).max(0.0))),
                        Some(index),
                    ));
                    cards.push((map_recede((dx, dy, dw, dh)), None));
                }
            }
        }
        if cards.is_empty() {
            cards.push(((rl, rt, rw, rh), Some(0)));
        }
        if let Some(pw) = panel_w {
            cards.push((map_recede((fr - pw, ft, pw, fh)), None));
        }
        cards
    }

    #[cfg(test)]
    pub(crate) fn plate_rects(&self) -> Vec<(f32, f32, f32, f32)> {
        self.plate_specs()
            .into_iter()
            .map(|(rect, _)| rect)
            .collect()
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
    /// True for Secant-rendered translucent glass pages (`tangent://settings`)
    /// where the plate itself IS the visible surface (drawn flush to `rect`).
    /// False for Chromium/WebKit web pages, where the opaque backing is inset
    /// slightly behind the shadow caster so it never fringes around the
    /// compositor's anti-aliased rounded corners.
    pub(crate) glass: bool,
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
            .plate_specs()
            .into_iter()
            .map(|((x, y, width, height), pane_index)| {
                let glass_plate =
                    pane_index.is_some_and(|i| facts.pane_glass.get(i).copied().unwrap_or(false));
                let color = if glass_plate {
                    super::page_card_surface(theme, super::PageCardSurface::Glass)
                } else {
                    // Opaque backing matching the pane's URL bar / page color
                    // (falling back to the neutral page fill) so widening a card
                    // faster than Chromium's Viz compositor reveals a seamless
                    // URL-bar-colored fill instead of a dark frame tear.
                    let mut color = pane_index
                        .and_then(|i| facts.pane_colors.get(i).copied().flatten())
                        .unwrap_or(facts.default_page_color);
                    color.a = 1.0;
                    color
                };
                UnderlayPlate {
                    rect: (x, y, width, height),
                    radius: facts.island_radius,
                    color,
                    glass: glass_plate,
                    shadows: shadows.clone(),
                }
            })
            .collect();
        Self {
            width: facts.width,
            height: facts.height,
            frame,
            plates,
        }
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
        assert_eq!(
            super::UnderlayPaint::new(&facts_for(&state), &theme).frame,
            None
        );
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
        assert_eq!(
            gap_x,
            crate::devtools_dock::PANE_GAP as f32,
            "exact 8pt open gap between split panes: {plates:?}"
        );
        assert_eq!(
            plates[0].1, plates[1].1,
            "both cards align at the top of their bars"
        );
        assert_eq!(
            plates[0].3, plates[1].3,
            "both cards span full island height"
        );

        state.page_panes.stacked = true;
        let stacked = facts_for(&state);
        assert_ne!(side_by_side, stacked, "layout change dirties underlay");
        let stacked_plates = stacked.plate_rects();
        assert_eq!(
            stacked_plates.len(),
            2,
            "two stacked pane cards: {stacked_plates:?}"
        );
        let gap_y = stacked_plates[1].1 - (stacked_plates[0].1 + stacked_plates[0].3);
        assert_eq!(
            gap_y,
            crate::devtools_dock::PANE_GAP as f32,
            "exact 8pt open horizontal gap: {stacked_plates:?}"
        );
    }

    /// Each card's underlay plate uses that pane's opaque URL bar color (or
    /// the theme's neutral page fill when unknown) instead of the dark space
    /// frame color, so rapid sidebar expansion fills any exposed gutter
    /// seamlessly with the URL bar color rather than a black tear strip.
    #[test]
    fn plate_uses_url_bar_color_or_default_page_fill_for_single_and_split() {
        let dark = Theme::default_dark();
        let light = Theme::resolve(&crate::theme::SpaceTheme {
            appearance: crate::theme::Appearance::Light,
            ..crate::theme::SpaceTheme::default_dark()
        });
        let white_bar = crate::ui_types::hsla(0.0, 0.0, 1.0, 0.5);
        let teal_bar = crate::ui_types::hsla(0.5, 0.6, 0.4, 1.0);

        let mut state = WindowState::new(1440.0, 900.0, std::ptr::null_mut(), None, None);
        let unset_dark = UnderlayFacts::capture(&state, &dark);
        let paint_dark = super::UnderlayPaint::new(&unset_dark, &dark);
        assert_eq!(paint_dark.plates.len(), 1);
        assert_eq!(paint_dark.plates[0].color.a, 1.0);
        assert_eq!(paint_dark.plates[0].color, super::default_page_fill(&dark));

        let unset_light = UnderlayFacts::capture(&state, &light);
        let paint_light = super::UnderlayPaint::new(&unset_light, &light);
        assert_eq!(
            paint_light.plates[0].color,
            super::default_page_fill(&light)
        );
        assert!(
            paint_light.plates[0].color.l > 0.95,
            "light theme default page fill is white"
        );

        state.url_bar_color = Some(white_bar);
        let with_bar = UnderlayFacts::capture(&state, &dark);
        assert_ne!(
            unset_dark, with_bar,
            "url_bar_color change must dirty underlay"
        );
        let paint_with_bar = super::UnderlayPaint::new(&with_bar, &dark);
        assert_eq!(paint_with_bar.plates[0].color, white_bar.alpha(1.0));

        // 2-pane split: each pane gets its own URL bar color.
        let profile = crate::state::ProfileKey::new("p");
        let space_id = uuid::Uuid::from_bytes([1; 16]);
        let left_key = crate::state::TabKey::new(profile.clone(), uuid::Uuid::from_bytes([2; 16]));
        let right_key = crate::state::TabKey::new(profile, uuid::Uuid::from_bytes([3; 16]));
        let left_tab = crate::state::Tab {
            key: left_key.clone(),
            title: "Left".into(),
            url: "https://left.example".into(),
            favicon_png: None,
            is_loading: false,
            is_audible: false,
            is_muted: false,
            split_group: 7,
            space_id,
            capture_flags: 0,
            can_go_back: false,
            can_go_forward: false,
            security_level: crate::state::SecurityLevel::Neutral,
            url_bar_color: Some(white_bar),
            split_stacked: false,
            in_other_window: false,
        };
        let mut right_tab = left_tab.clone();
        right_tab.key = right_key;
        right_tab.title = "Right".into();
        right_tab.url_bar_color = Some(teal_bar);
        state.tabs = vec![left_tab, right_tab];
        state.active_tab_id = Some(left_key);
        state.page_panes.split_ratio = Some(0.5);

        let split_facts = UnderlayFacts::capture(&state, &dark);
        let split_paint = super::UnderlayPaint::new(&split_facts, &dark);
        assert_eq!(split_paint.plates.len(), 2);
        assert_eq!(split_paint.plates[0].color, white_bar.alpha(1.0));
        assert_eq!(split_paint.plates[1].color, teal_bar.alpha(1.0));
    }
}
