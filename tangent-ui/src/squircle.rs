//! Superellipse ("squircle") corner math for the chrome's rounded plates.
//!
//! Circular corners read slightly "stamped" next to Apple's continuous ones.
//! This resolves the construction that blends a shortened circular arc into
//! the straight edges through symmetric cubic Béziers: Figma's corner
//! smoothing, a direct port of figma-squircle
//! (<https://github.com/phamfoo/figma-squircle>, MIT), the reference
//! "Desperately seeking squircles" (Figma blog) implementation.
//!
//! Every affordance shares the one [`CORNER_SMOOTHING`] constant, so they all
//! carry the identical corner family.

mod view;

pub use view::*;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
