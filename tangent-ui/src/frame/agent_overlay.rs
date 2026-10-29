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

/// One shape of the overlay, in window points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    Element(Rect),
    Selection(Rect),
    Cursor(Point),
}

/// The overlay's shapes for a page at `page` (window points: x, y, width,
/// height) showing `shown` (view DIPs). Shapes wholly outside the page are
/// dropped; the layer clips the rest.
pub(crate) fn shapes(page: (i32, i32, i32, i32), shown: &TabIndicators) -> Vec<Shape> {
    let (px0, py0, w, h) = (page.0 as f64, page.1 as f64, page.2 as f64, page.3 as f64);
    let inside_rect = |r: &Rect| r.x < w && r.y < h && r.x + r.width > 0.0 && r.y + r.height > 0.0;
    let place = |r: Rect| Rect { x: px0 + r.x, y: py0 + r.y, ..r };
    let mut out = Vec::new();
    if let Some(r) = shown.element.filter(inside_rect) {
        out.push(Shape::Element(place(r)));
    }
    if let Some(r) = shown.selection.filter(inside_rect) {
        out.push(Shape::Selection(place(r)));
    }
    if let Some(p) = shown.cursor.filter(|p| p.x >= 0.0 && p.y >= 0.0 && p.x <= w && p.y <= h) {
        out.push(Shape::Cursor(Point { x: px0 + p.x, y: py0 + p.y }));
    }
    out
}

fn outline(r: Rect, ink: Hsla, fill: Hsla, width: f32) -> Div {
    div()
        .absolute()
        .left(px(r.x as f32))
        .top(px(r.y as f32))
        .w(px(r.width as f32))
        .h(px(r.height as f32))
        .border(px(width))
        .border_color(ink)
        .bg(fill)
        .rounded(px(3.0))
}

/// The layer for one window: empty unless the tab it displays is driven.
pub(crate) fn layer(state: &WindowState, theme: &Theme) -> Div {
    let mut layer = div().absolute().inset_0();
    let Some(key) = state.active_tab_id.as_ref() else {
        return layer;
    };
    let indicators = crate::agent::bridge::indicators();
    let Some(shown) = indicators.get(&key.uuid().to_string()) else {
        return layer;
    };
    let page = state.page_rect();
    // Clip to the page: a box the agent scrolled half out of view must not
    // paint over the chrome.
    let mut clip = div()
        .absolute()
        .left(px(page.0 as f32))
        .top(px(page.1 as f32))
        .w(px(page.2 as f32))
        .h(px(page.3 as f32))
        .overflow_hidden();
    let origin = Point { x: page.0 as f64, y: page.1 as f64 };
    let local = |r: Rect| Rect { x: r.x - origin.x, y: r.y - origin.y, ..r };
    for shape in shapes(page, shown) {
        clip = clip.child(match shape {
            Shape::Element(r) => outline(local(r), theme.accent, theme.accent.opacity(0.08), 2.0),
            Shape::Selection(r) => outline(local(r), theme.accent_soft, theme.accent_soft.opacity(0.18), 1.5),
            Shape::Cursor(p) => {
                let half = CURSOR_DIAMETER as f64 / 2.0;
                div()
                    .absolute()
                    .left(px((p.x - origin.x - half) as f32))
                    .top(px((p.y - origin.y - half) as f32))
                    .size(px(CURSOR_DIAMETER))
                    .rounded_full()
                    .bg(theme.accent)
                    .border(px(2.0))
                    .border_color(theme.on_accent)
            }
        });
    }
    layer = layer.child(clip);
    layer
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(cursor: Option<Point>, element: Option<Rect>, selection: Option<Rect>) -> TabIndicators {
        TabIndicators { target_id: "T".into(), cursor, element, selection }
    }

    #[test]
    fn view_dips_are_placed_at_the_pages_origin() {
        let page = (248, 44, 1000, 800);
        let out = shapes(
            page,
            &shown(
                Some(Point { x: 10.0, y: 20.0 }),
                Some(Rect { x: 1.0, y: 2.0, width: 30.0, height: 40.0 }),
                None,
            ),
        );
        assert_eq!(out, vec![
            Shape::Element(Rect { x: 249.0, y: 46.0, width: 30.0, height: 40.0 }),
            Shape::Cursor(Point { x: 258.0, y: 64.0 }),
        ]);
    }

    #[test]
    fn what_lies_outside_the_page_is_not_drawn() {
        let page = (0, 0, 100, 100);
        let out = shapes(
            page,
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
        assert!(shapes((0, 0, 100, 100), &shown(None, None, None)).is_empty());
    }
}
