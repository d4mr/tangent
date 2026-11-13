//! The agent overlay: where an agent's cursor is, the element it last targeted,
//! and the caret or text selection of the tab this window displays.
//!
//! The chrome paints it over the page and outside the page's compositor frame,
//! so an agent's own screenshot never contains it. It is paint only: no ids, no
//! listeners and no input claims, so every click still reaches the page.
//!
//! It draws only the facts the endpoint published ([`agent::bridge::indicators`])
//! and animates nothing between them. The endpoint's core thread bumps a
//! generation when they change; [`follow_endpoint`] turns that into a
//! repaint on the UI thread's frame tick.

use std::cell::Cell;

use gpui::{Div, Hsla, ParentElement, Styled, div, px};

use crate::agent::indicators::{Point, Rect, TabIndicators};
use crate::state::{TabKey, WindowState};
use crate::theme::Theme;

thread_local! {
    static SEEN_GENERATION: Cell<u64> = const { Cell::new(0) };
}

/// Called once per host frame on the UI thread: repaint every window, and
/// bring the pairing sheet up to date, when the endpoint published something
/// new. One atomic load when nothing did.
pub(crate) fn follow_endpoint() {
    let generation = crate::agent::bridge::ui_generation();
    let moved = SEEN_GENERATION.with(|seen| seen.replace(generation)) != generation;
    if moved {
        super::notify_all_windows();
    }
    super::agent_pairing::follow(moved);
}

/// Whether an agent drives this tab: the tab row's mark.
pub(crate) fn is_driven(key: &TabKey) -> bool {
    crate::agent::bridge::indicators().contains_key(&key.uuid().to_string())
}

const CURSOR_DIAMETER: f32 = 12.0;

/// One shape of the overlay, in the page's view DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    Element(Rect),
    Selection(Rect),
    Cursor(Point),
}

/// The overlay's shapes for a page `size` (width, height) showing `shown`.
/// Shapes wholly outside the page are dropped; the layer clips the rest.
pub(crate) fn shapes((w, h): (f64, f64), shown: &TabIndicators) -> Vec<Shape> {
    let inside_rect = |r: &Rect| r.x < w && r.y < h && r.x + r.width > 0.0 && r.y + r.height > 0.0;
    let mut out = Vec::new();
    if let Some(r) = shown.element.filter(inside_rect) {
        out.push(Shape::Element(r));
    }
    if let Some(r) = shown.selection.filter(inside_rect) {
        out.push(Shape::Selection(r));
    }
    if let Some(p) = shown.cursor.filter(|p| p.x >= 0.0 && p.y >= 0.0 && p.x <= w && p.y <= h) {
        out.push(Shape::Cursor(p));
    }
    out
}

/// The outline's corner: a hairline box, barely softened.
pub(crate) const OUTLINE_RADIUS: f32 = 3.0;

/// One mark as it is drawn: a box at `rect` (x, y, width, height from the
/// page's origin), its fill, and a border of `width` inside it. `pill` rounds
/// it fully, else [`OUTLINE_RADIUS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Mark {
    pub rect: (f32, f32, f32, f32),
    pub pill: bool,
    pub fill: Hsla,
    pub border: Hsla,
    pub width: f32,
}

/// What the layer paints for one window: the page rect it clips to, and the
/// marks in paint order.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct AgentOverlayPaint {
    /// The page's rect in window points; `None` when no driven tab shows.
    pub page: Option<(f32, f32, f32, f32)>,
    pub marks: Vec<Mark>,
}

impl AgentOverlayPaint {
    /// The paint for `state`'s displayed tab, from the endpoint's facts.
    pub(crate) fn capture(state: &WindowState, theme: &Theme) -> Self {
        let Some(key) = state.active_tab_id.as_ref() else {
            return Self::default();
        };
        let indicators = crate::agent::bridge::indicators();
        Self::new(state, theme, indicators.get(&key.uuid().to_string()))
    }

    /// The paint when the displayed tab shows `shown` (`None`: not driven).
    pub(crate) fn new(state: &WindowState, theme: &Theme, shown: Option<&TabIndicators>) -> Self {
        let Some(shown) = shown else {
            return Self::default();
        };
        let page = state.page_rect();
        let marks = shapes((page.2 as f64, page.3 as f64), shown)
            .into_iter()
            .map(|shape| match shape {
                Shape::Element(r) => Mark {
                    rect: (r.x as f32, r.y as f32, r.width as f32, r.height as f32),
                    pill: false,
                    fill: theme.accent.opacity(0.08),
                    border: theme.accent,
                    width: 2.0,
                },
                Shape::Selection(r) => Mark {
                    rect: (r.x as f32, r.y as f32, r.width as f32, r.height as f32),
                    pill: false,
                    fill: theme.accent_soft.opacity(0.18),
                    border: theme.accent_soft,
                    width: 1.5,
                },
                Shape::Cursor(p) => {
                    let half = CURSOR_DIAMETER as f64 / 2.0;
                    Mark {
                        rect: ((p.x - half) as f32, (p.y - half) as f32, CURSOR_DIAMETER, CURSOR_DIAMETER),
                        pill: true,
                        fill: theme.accent,
                        border: theme.on_accent,
                        width: 2.0,
                    }
                }
            })
            .collect();
        Self { page: Some((page.0 as f32, page.1 as f32, page.2 as f32, page.3 as f32)), marks }
    }
}

fn mark(m: &Mark) -> Div {
    let (x, y, w, h) = m.rect;
    let div = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .bg(m.fill)
        .border(px(m.width))
        .border_color(m.border);
    if m.pill { div.rounded_full() } else { div.rounded(px(OUTLINE_RADIUS)) }
}

/// The layer for one window: empty unless the tab it displays is driven.
pub(crate) fn layer(state: &WindowState, theme: &Theme) -> Div {
    gpui_layer(&AgentOverlayPaint::capture(state, theme))
}

/// The GPUI layer for `paint`.
pub(crate) fn gpui_layer(paint: &AgentOverlayPaint) -> Div {
    let layer = div().absolute().inset_0();
    let Some((x, y, w, h)) = paint.page else {
        return layer;
    };
    // Clip to the page: a box the agent scrolled half out of view must not
    // paint over the chrome.
    let clip = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).overflow_hidden();
    layer.child(clip.children(paint.marks.iter().map(mark)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(cursor: Option<Point>, element: Option<Rect>, selection: Option<Rect>) -> TabIndicators {
        TabIndicators { target_id: "T".into(), cursor, element, selection }
    }

    #[test]
    fn what_lies_outside_the_page_is_not_drawn() {
        let out = shapes(
            (100.0, 100.0),
            &shown(
                Some(Point { x: 150.0, y: 10.0 }),
                Some(Rect { x: 0.0, y: -50.0, width: 10.0, height: 20.0 }),
                Some(Rect { x: 90.0, y: 90.0, width: 30.0, height: 30.0 }),
            ),
        );
        // The selection straddles the edge and is kept (the layer clips it);
        // the cursor and the scrolled-away element are gone.
        assert_eq!(out, vec![Shape::Selection(Rect { x: 90.0, y: 90.0, width: 30.0, height: 30.0 })]);
    }

    #[test]
    fn nothing_known_draws_nothing() {
        assert!(shapes((100.0, 100.0), &shown(None, None, None)).is_empty());
    }
}
