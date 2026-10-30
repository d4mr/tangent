//! Superellipse ("squircle") corner smoothing for the chrome's rounded plates.
//!
//! GPUI quads round their corners with circular arcs, which read slightly
//! "stamped" next to Apple's continuous corners. This module paints the same
//! rounded boxes as filled/stroked GPUI paths whose corners blend a shortened
//! circular arc into the straight edges through symmetric cubic Béziers —
//! Figma's corner-smoothing construction.
//!
//! The corner math is a direct port of figma-squircle
//! (<https://github.com/phamfoo/figma-squircle>, MIT), the reference
//! "Desperately seeking squircles" (Figma blog) implementation, and follows
//! the same approach gpui_squircle
//! (<https://github.com/astrum-chat/gpui_squircle>, MIT) uses to bring smooth
//! corners to GPUI — re-expressed against our fork's [`PathBuilder`] directly
//! so no SVG round-trip or extra dependency is needed.
//!
//! Everything paints through ONE shared smoothing constant
//! ([`CORNER_SMOOTHING`]) so every affordance carries the identical corner
//! family. Pointer-answering plates are [`StatePlate`]s; a look at zero
//! weight skips paint entirely, so tessellation cost only exists for plates
//! that are actually visible.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, ContentMask, DispatchPhase, Div, Edges, Element, ElementId, GlobalElementId,
    Hitbox, HitboxBehavior, Hsla, InspectorElementId, IntoElement, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Path, PathBuilder, Pixels, Point, Position,
    SharedString, Style, Styled, Window, canvas, div, linear_color_stop, linear_gradient, point,
    px,
};

/// One corner-smoothing constant for the whole chrome. 0 is a plain rounded
/// rect, 1 spends the entire smoothing budget; 0.6 is the subtle, Apple-like
/// setting (iOS icon corners measure ≈0.6 in Figma's parameterization).
pub const CORNER_SMOOTHING: f32 = 0.6;

/// Per-corner construction lengths, in figma-squircle's naming: walking into
/// a corner the path covers `p` of each edge — Bézier segments of `a`, `b`,
/// `c` along the edge (with `d` of cross-edge drop) on both sides of a
/// shortened circular arc of chord-component `arc_len`.
struct CornerMath {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    p: f32,
    arc_len: f32,
    radius: f32,
}

/// Resolve the smoothing geometry for one corner. `budget` is the most edge
/// length a corner may consume (half the shorter side); both the radius and
/// the smoothed extension clamp to it, exactly as figma-squircle does with
/// `preserveSmoothing: false`.
fn corner_math(radius: f32, smoothing: f32, budget: f32) -> CornerMath {
    let radius = radius.clamp(0.0, budget);
    if radius <= f32::EPSILON {
        return CornerMath {
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            p: 0.0,
            arc_len: 0.0,
            radius: 0.0,
        };
    }
    // A tight budget first eats the smoothing, then (never for our call
    // sites) the radius itself.
    let smoothing = smoothing.min(budget / radius - 1.0).clamp(0.0, 1.0);
    let p = ((1.0 + smoothing) * radius).min(budget);
    // The circular section shrinks from a quarter-arc (smoothing 0) toward
    // nothing (smoothing 1); `arc_len` is its chord's per-axis component.
    let arc_measure = 90.0 * (1.0 - smoothing);
    let arc_len = (arc_measure / 2.0_f32).to_radians().sin() * radius * std::f32::consts::SQRT_2;
    let angle_alpha = (90.0 - arc_measure) / 2.0;
    let p3_to_p4 = radius * (angle_alpha / 2.0_f32).to_radians().tan();
    let angle_beta = 45.0 * smoothing;
    let c = p3_to_p4 * angle_beta.to_radians().cos();
    let d = c * angle_beta.to_radians().tan();
    let b = ((p - arc_len - c - d) / 3.0).max(0.0);
    let a = 2.0 * b;
    CornerMath {
        a,
        b,
        c,
        d,
        p,
        arc_len,
        radius,
    }
}

fn pt(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

/// Build the smoothed rounded-rect outline for `bounds` into `builder`
/// (fill or stroke style) and tessellate it. `None` for degenerate bounds or
/// a failed build — callers simply paint nothing.
fn build_path(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    mut builder: PathBuilder,
) -> Option<Path<Pixels>> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x0 = f32::from(bounds.origin.x);
    let y0 = f32::from(bounds.origin.y);
    let (x1, y1) = (x0 + width, y0 + height);
    let budget = width.min(height) / 2.0;
    let m = corner_math(f32::from(radius), CORNER_SMOOTHING, budget);

    if m.radius <= 0.05 {
        builder.move_to(pt(x0, y0));
        builder.line_to(pt(x1, y0));
        builder.line_to(pt(x1, y1));
        builder.line_to(pt(x0, y1));
        builder.close();
        return builder.build().ok();
    }

    // Clockwise walk. Each corner is (corner point, unit edge direction INTO
    // the corner, unit edge direction OUT of it); the corner construction is
    // expressed in that local (e1, e2) basis so one body serves all four.
    // (corner point, unit edge direction INTO the corner, unit direction OUT).
    // Named because the bare tuple tripped clippy::type_complexity, and the
    // alias is more readable than the tuple was anyway.
    type Corner = (Point<Pixels>, (f32, f32), (f32, f32));
    let corners: [Corner; 4] = [
        (pt(x1, y0), (1.0, 0.0), (0.0, 1.0)),   // top-right
        (pt(x1, y1), (0.0, 1.0), (-1.0, 0.0)),  // bottom-right
        (pt(x0, y1), (-1.0, 0.0), (0.0, -1.0)), // bottom-left
        (pt(x0, y0), (0.0, -1.0), (1.0, 0.0)),  // top-left
    ];
    let at = |base: Point<Pixels>, e1: (f32, f32), e2: (f32, f32), u: f32, v: f32| {
        pt(
            f32::from(base.x) + u * e1.0 + v * e2.0,
            f32::from(base.y) + u * e1.1 + v * e2.1,
        )
    };

    // Start where the top-left corner hands over to the top edge.
    builder.move_to(pt(x0 + m.p, y0));
    for (corner, e1, e2) in corners {
        let start = at(corner, e1, e2, -m.p, 0.0);
        builder.line_to(start);
        // Edge → arc: cubic with both control points still on the edge.
        let enter_end = at(start, e1, e2, m.a + m.b + m.c, m.d);
        builder.cubic_bezier_to(
            enter_end,
            at(start, e1, e2, m.a, 0.0),
            at(start, e1, e2, m.a + m.b, 0.0),
        );
        // The shortened circular section (sweep = clockwise in y-down space).
        let arc_end = at(enter_end, e1, e2, m.arc_len, m.arc_len);
        builder.arc_to(
            point(px(m.radius), px(m.radius)),
            px(0.0),
            /* large_arc */ false,
            /* sweep */ true,
            arc_end,
        );
        builder.cubic_bezier_to(
            at(corner, e1, e2, 0.0, m.p),
            at(arc_end, e1, e2, m.d, m.c),
            at(arc_end, e1, e2, m.d, m.b + m.c),
        );
    }
    builder.close();
    builder.build().ok()
}

/// Paint the squircle fill and/or centered-inset stroke into `bounds`. Paint
/// cost is one small lyon tessellation per visible layer.
fn paint_plate(
    bounds: Bounds<Pixels>,
    radius: Pixels,
    fill: Option<Hsla>,
    stroke: Option<(Pixels, Hsla)>,
    window: &mut Window,
) {
    if let Some(color) = fill.filter(|color| color.a > 0.0)
        && let Some(path) = build_path(bounds, radius, PathBuilder::fill())
    {
        window.paint_path(path, color);
    }
    if let Some((width, color)) = stroke {
        let w = f32::from(width);
        if w > 0.0 && color.a > 0.0 {
            // Stroke centered on a half-width-inset outline == CSS's inside
            // border, matching the quad borders these plates replace.
            let inner = Bounds {
                origin: point(bounds.origin.x + px(w / 2.0), bounds.origin.y + px(w / 2.0)),
                size: gpui::size(bounds.size.width - width, bounds.size.height - width),
            };
            let inner_radius = px((f32::from(radius) - w / 2.0).max(0.0));
            if let Some(path) = build_path(inner, inner_radius, PathBuilder::stroke(width)) {
                window.paint_path(path, color);
            }
        }
    }
}

/// The paint surface: a canvas that fills its container. Layout cost is one
/// leaf node.
fn plate_canvas(
    radius: Pixels,
    fill: Option<Hsla>,
    stroke: Option<(Pixels, Hsla)>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| paint_plate(bounds, radius, fill, stroke, window),
    )
    .size_full()
}

/// A static squircle plate: absolutely fills its (position-relative) parent,
/// painting behind whatever children follow it. Use where the old code said
/// `.bg(..)` / `.border_color(..)` on the box itself.
pub fn plate(radius: Pixels, fill: Option<Hsla>, stroke: Option<(Pixels, Hsla)>) -> Div {
    div()
        .absolute()
        .inset_0()
        .child(plate_canvas(radius, fill, stroke))
}

/// A squircle outline swept left-to-right through `colors`. GPUI path
/// backgrounds expose two color stops, so a multi-color sweep paints one
/// full-outline gradient per adjacent pair and clips it to that pair's
/// horizontal interval. The clips meet at the exact shared color, producing
/// one continuous 1..=N-stop border without flattening the palette to an
/// average. One color takes the cheaper solid-stroke path.
pub fn palette_stroke(radius: Pixels, width: Pixels, colors: Vec<Hsla>) -> Div {
    div().absolute().inset_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let stroke_width = f32::from(width);
                if stroke_width <= 0.0 || colors.is_empty() {
                    return;
                }
                let inner = Bounds {
                    origin: point(
                        bounds.origin.x + px(stroke_width / 2.0),
                        bounds.origin.y + px(stroke_width / 2.0),
                    ),
                    size: gpui::size(bounds.size.width - width, bounds.size.height - width),
                };
                let inner_radius = px((f32::from(radius) - stroke_width / 2.0).max(0.0));
                let Some(path) = build_path(inner, inner_radius, PathBuilder::stroke(width)) else {
                    return;
                };
                if colors.len() == 1 {
                    window.paint_path(path, colors[0]);
                    return;
                }

                let segment_count = colors.len() - 1;
                for (index, pair) in colors.windows(2).enumerate() {
                    let from = index as f32 / segment_count as f32;
                    let to = (index + 1) as f32 / segment_count as f32;
                    let clip = Bounds {
                        origin: point(bounds.origin.x + bounds.size.width * from, bounds.origin.y),
                        size: gpui::size(bounds.size.width * (to - from), bounds.size.height),
                    };
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        window.paint_path(
                            path.clone(),
                            // Favicon-derived stops are arbitrary hues, which
                            // is exactly where an sRGB walk sags through a
                            // desaturated midpoint. Same gradient contract as
                            // the frame (`theme::GRADIENT_SPACE`).
                            linear_gradient(
                                90.0,
                                linear_color_stop(pair[0], from),
                                linear_color_stop(pair[1], to),
                            )
                            .color_space(crate::theme::GRADIENT_SPACE),
                        );
                    });
                }
            },
        )
        .size_full(),
    )
}

/// One look of a [`StatePlate`]: its fill and/or stroke.
#[derive(Clone, Copy, Default)]
struct Layer {
    fill: Option<Hsla>,
    stroke: Option<(Pixels, Hsla)>,
}

impl Layer {
    fn paint(self, bounds: Bounds<Pixels>, radius: Pixels, weight: f32, window: &mut Window) {
        if weight <= 0.004 {
            return;
        }
        let scaled = |color: Hsla| color.alpha((color.a * weight).min(1.0));
        let stroke = self.stroke.map(|(width, color)| (width, scaled(color)));
        paint_plate(bounds, radius, self.fill.map(scaled), stroke, window);
    }
}

/// A raised key's material: a lit gradient body (`top` to `bottom`), a `ring`
/// hairline, a `rim` of light along its top edge and a `shadow` under it.
/// Hover lifts it (lighter, the shadow reaching further); a press sinks it
/// (darker, rim and shadow gone) as the plate gives.
#[derive(Clone, Copy)]
pub struct Raised {
    pub top: Hsla,
    pub bottom: Hsla,
    pub ring: Hsla,
    pub rim: Hsla,
    pub shadow: Hsla,
}

impl Raised {
    fn paint(self, bounds: Bounds<Pixels>, radius: Pixels, hover: f32, depth: f32, window: &mut Window) {
        let lift = hover * (1.0 - depth);
        let shade = |c: Hsla| c.blend(gpui::white().alpha(0.06 * lift)).blend(gpui::black().alpha(0.1 * depth));
        let gradient = |a: Hsla, b: Hsla, end: f32| linear_gradient(180.0, linear_color_stop(a, 0.0), linear_color_stop(b, end));
        let (color, offset) = (self.shadow.opacity((1.0 + 0.3 * lift) * (1.0 - 0.8 * depth)), point(px(0.0), px(1.0 + 0.5 * lift - depth)));
        let shadow = gpui::BoxShadow { color, offset, blur_radius: px(2.0 + 2.0 * lift), spread_radius: px(0.0), inset: false };
        window.paint_drop_shadows(bounds, gpui::Corners::all(radius), &[shadow]);
        if let Some(body) = build_path(bounds, radius, PathBuilder::fill()) {
            window.paint_path(body, gradient(shade(self.top), shade(self.bottom), 1.0));
        }
        paint_plate(bounds, radius, None, Some((px(1.0), self.ring)), window);
        // The rim lights the top edge and dies away down the sides.
        let inner = Bounds { origin: bounds.origin + point(px(0.5), px(0.5)), size: bounds.size - gpui::size(px(1.0), px(1.0)) };
        if let Some(rim) = build_path(inner, radius - px(0.5), PathBuilder::stroke(px(1.0))) {
            window.paint_path(rim, gradient(self.rim.opacity(1.0 - depth), self.rim.alpha(0.0), 0.45));
        }
    }
}

/// The squircle plate that answers the pointer: its rest look gives way to
/// its hover look the instant the pointer arrives and trails back over
/// [`anim::HOVER_OUT_MS`] when it leaves, and a press shrinks the plate to
/// [`anim::PRESS_SCALE`] and deepens its fill within [`anim::PRESS_IN_MS`],
/// then springs back on its own. The press is an impulse, not a held state:
/// host forwarding does not guarantee mouse-up, and a pressed look that
/// waits for one sticks (the reason the old `.active()` fills were removed).
///
/// Hover is the plate's own hitbox, which fills its position-relative
/// parent, so it reads exactly as `group_hover` on that parent did: children
/// that occlude (a close control) take it, others share it. The motion is
/// element state keyed by `key` under the parent's id, so a parent that
/// swaps one plate for another under the same key (a row becoming selected
/// on press) carries the press through the swap.
///
/// [`anim::HOVER_OUT_MS`]: crate::frame::anim::HOVER_OUT_MS
/// [`anim::PRESS_SCALE`]: crate::frame::anim::PRESS_SCALE
/// [`anim::PRESS_IN_MS`]: crate::frame::anim::PRESS_IN_MS
pub struct StatePlate {
    key: ElementId,
    radius: Pixels,
    rest: Layer,
    hover: Layer,
    /// Painted instead of the two looks: a key that lifts and sinks.
    raised: Option<Raised>,
}

/// Per-plate motion, carried frame to frame in GPUI element state.
struct PlateMotion {
    hovered: bool,
    /// When the pointer last left, while the hover look is trailing off.
    left: Option<Instant>,
    /// When the last press landed; written by the mouse-down listener.
    pressed: Rc<Cell<Option<Instant>>>,
}

impl IntoElement for StatePlate {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for StatePlate {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.key.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        // Absolutely fills its position-relative parent.
        let style = Style {
            position: Position::Absolute,
            inset: Edges::all(px(0.0).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> Hitbox {
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        use crate::frame::anim;
        let Some(id) = id else { return };
        let reduce_motion = cx.reduce_motion();
        let hovered = hitbox.is_hovered(window);
        let now = Instant::now();
        let (rest, hover, raised, radius) = (self.rest, self.hover, self.raised, self.radius);
        let hitbox_id = hitbox.id;
        window.with_element_state(id, |state: Option<PlateMotion>, window| {
            let mut state = state.unwrap_or_else(|| PlateMotion {
                hovered,
                left: None,
                pressed: Rc::default(),
            });
            if state.hovered && !hovered && !reduce_motion {
                state.left = Some(now);
            }
            if hovered {
                state.left = None;
            }
            state.hovered = hovered;

            let since_ms = |at: Instant| now.saturating_duration_since(at).as_secs_f32() * 1000.0;
            let hover_weight = if hovered {
                1.0
            } else {
                state.left.map_or(0.0, |left| {
                    1.0 - anim::eased_out_cubic(since_ms(left) / anim::HOVER_OUT_MS)
                })
            };
            if hover_weight <= 0.0 {
                state.left = None;
            }
            let pressed_ms = state.pressed.get().map(since_ms);
            let depth = pressed_ms.map_or(0.0, anim::press_depth);
            // Over only once the whole press has played: its first frame can
            // land at the press instant itself, where the depth is still 0.
            if pressed_ms.is_some_and(|ms| ms >= anim::PRESS_IN_MS + anim::PRESS_OUT_MS) {
                state.pressed.set(None);
            }

            // The press gives about the plate's centre; Reduce Motion keeps
            // the deepening (feedback) and drops the travel.
            let scale = if reduce_motion {
                1.0
            } else {
                1.0 - (1.0 - anim::PRESS_SCALE) * depth
            };
            let inset = gpui::size(
                bounds.size.width * (1.0 - scale) / 2.0,
                bounds.size.height * (1.0 - scale) / 2.0,
            );
            let pressed_bounds = Bounds {
                origin: point(bounds.origin.x + inset.width, bounds.origin.y + inset.height),
                size: gpui::size(
                    bounds.size.width - inset.width * 2.0,
                    bounds.size.height - inset.height * 2.0,
                ),
            };
            let deepen = 1.0 + anim::PRESS_DEEPEN * depth;
            if let Some(raised) = raised {
                raised.paint(pressed_bounds, radius, hover_weight, depth, window);
            } else {
                rest.paint(pressed_bounds, radius, (1.0 - hover_weight) * deepen, window);
                hover.paint(pressed_bounds, radius, hover_weight * deepen, window);
            }

            let current_view = window.current_view();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && hitbox_id.is_hovered(window) != hovered {
                    cx.notify(current_view);
                }
            });
            let pressed = state.pressed.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && hitbox_id.is_hovered(window)
                {
                    pressed.set(Some(Instant::now()));
                    cx.notify(current_view);
                }
            });
            if state.left.is_some() || state.pressed.get().is_some() {
                window.request_animation_frame();
            }
            ((), state)
        });
    }
}

/// A plate keyed for one group that wears `rest` until hovered and `hover`
/// while hovered, with the trail and press of [`StatePlate`]. Either look
/// may be absent (transparent). Keyed by `group`, so a parent rebuilding
/// its plate with different looks (selected or not) keeps its motion.
pub fn state_plate(
    group: impl Into<SharedString>,
    radius: Pixels,
    rest: Option<Hsla>,
    hover: Option<Hsla>,
) -> StatePlate {
    StatePlate {
        key: ElementId::Name(group.into()),
        radius,
        rest: Layer { fill: rest, stroke: None },
        hover: Layer { fill: hover, stroke: None },
        raised: None,
    }
}

/// A [`StatePlate`] wearing the [`Raised`] key material.
pub fn raised_plate(group: impl Into<SharedString>, radius: Pixels, material: Raised) -> StatePlate {
    StatePlate { key: ElementId::Name(group.into()), radius, rest: Layer::default(), hover: Layer::default(), raised: Some(material) }
}

/// A plate painted only while `group` is hovered (the squircle replacement
/// for `.hover(|s| s.bg(..))`): a [`StatePlate`] with no rest look. The
/// group must be the plate's position-relative parent.
pub fn hover_plate(
    group: impl Into<SharedString>,
    radius: Pixels,
    fill: Option<Hsla>,
    stroke: Option<(Pixels, Hsla)>,
) -> StatePlate {
    StatePlate {
        key: ElementId::Name(group.into()),
        radius,
        rest: Layer::default(),
        hover: Layer { fill, stroke },
        raised: None,
    }
}

/// The rest-state partner of [`hover_plate`] when hover REPLACES the rest
/// fill rather than adding to it (stacking two translucent plates would
/// double-darken): a [`StatePlate`] with no hover look. Prefer one
/// [`state_plate`] carrying both looks.
pub fn rest_plate(
    group: impl Into<SharedString>,
    radius: Pixels,
    fill: Option<Hsla>,
    stroke: Option<(Pixels, Hsla)>,
) -> StatePlate {
    StatePlate {
        key: ElementId::NamedInteger(group.into(), 0),
        radius,
        rest: Layer { fill, stroke },
        hover: Layer::default(),
        raised: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn corner_lengths_span_exactly_p() {
        // The two cubics and the arc chord must hand over seamlessly: their
        // per-axis spans sum to the smoothed corner extent `p` on both edges.
        for (radius, budget) in [(4.0, 14.0), (8.0, 32.0), (9.0, 20.0), (10.0, 200.0)] {
            let m = corner_math(radius, CORNER_SMOOTHING, budget);
            let span = m.a + m.b + m.c + m.d + m.arc_len;
            assert!(
                (span - m.p).abs() < 1e-3,
                "span {span} != p {} (r {radius})",
                m.p
            );
            for value in [m.a, m.b, m.c, m.d, m.p, m.arc_len] {
                assert!(value >= 0.0);
            }
            assert!(m.p <= budget + 1e-3);
        }
    }

    #[test]
    fn tight_budget_clamps_smoothing_then_radius() {
        // Budget below (1 + smoothing) * radius: smoothing gives way first.
        let m = corner_math(10.0, CORNER_SMOOTHING, 12.0);
        assert!((m.radius - 10.0).abs() < 1e-6);
        assert!(m.p <= 12.0 + 1e-3);
        // Budget below the radius itself: the radius clamps too.
        let m = corner_math(10.0, CORNER_SMOOTHING, 6.0);
        assert!((m.radius - 6.0).abs() < 1e-6);
        // Degenerate radius stays finite and inert.
        let m = corner_math(0.0, CORNER_SMOOTHING, 6.0);
        assert_eq!(m.p, 0.0);
    }

    fn bounds(w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(w), px(h)),
        }
    }

    #[test]
    fn builds_fill_and_stroke_paths_for_chrome_shapes() {
        // The real call sites: favorites tile, sidebar row, landing tile.
        for (w, h, r) in [(64.0, 40.0, 9.0), (200.0, 28.0, 4.0), (64.0, 64.0, 8.0)] {
            assert!(build_path(bounds(w, h), px(r), PathBuilder::fill()).is_some());
            assert!(build_path(bounds(w, h), px(r), PathBuilder::stroke(px(1.0))).is_some());
        }
    }

    #[test]
    fn degenerate_shapes_never_panic() {
        assert!(build_path(bounds(0.0, 40.0), px(9.0), PathBuilder::fill()).is_none());
        assert!(build_path(bounds(64.0, -1.0), px(9.0), PathBuilder::fill()).is_none());
        // Zero radius falls back to a plain rectangle path.
        assert!(build_path(bounds(64.0, 40.0), px(0.0), PathBuilder::fill()).is_some());
        // Radius larger than the shape clamps instead of overflowing.
        assert!(build_path(bounds(10.0, 10.0), px(50.0), PathBuilder::fill()).is_some());
    }
}
