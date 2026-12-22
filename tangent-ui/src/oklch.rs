//! OKLCH color math for the opinionated theme system.
//!
//! This module is the numeric heart of the space-theme color system: exact
//! Oklab <-> sRGB conversions (Björn Ottosson's published constants), an sRGB
//! gamut probe, and the *aesthetic* constraint curve `C_max(L, H)` that makes
//! every reachable color livable: darks near the gamut ceiling, mids forced
//! dusty, lights creamy.
//!
//! Each SEED has exactly three continuous controls: hue `H` (degrees),
//! lightness `L` (in [`PUCK_L_MIN`]..=[`PUCK_L_MAX`]) and saturation `s`
//! (fraction of the allowed chroma budget). A theme carries a LIST of 1..=4
//! such seeds: one seed paints a flat frame, N seeds paint a gradient through
//! the seeds in listed order at implicit even offsets. The aesthetic guarantee
//! is PER-SEED: every seed individually passes [`constrain`]. Stored seeds (hex
//! strings from the host registry) re-enter the manifold via
//! [`project_stored`], each one independently.

use crate::theme::Appearance;
use crate::ui_types::Hsla;

/// A color in OKLCH (Oklab in cylindrical form). `l` in 0..=1, `c >= 0`,
/// `h_deg` in degrees (callers keep it in 0..360 but any value works — the
/// trig wraps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h_deg: f32,
}

// --- sRGB transfer -----------------------------------------------------------

pub(crate) fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

// --- Oklab <-> linear sRGB (Ottosson's published matrices) -------------------

pub(crate) fn oklab_to_linear_srgb(l: f32, a: f32, b: f32) -> (f32, f32, f32) {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    (
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    )
}

pub(crate) fn linear_srgb_to_oklab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
    let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
    let (l_, m_, s_) = (l.cbrt(), m.cbrt(), s.cbrt());
    (
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    )
}

impl Oklch {
    /// Non-linear sRGB components in 0..=1, channel-clamped (callers stay in
    /// gamut by construction; the clamp only absorbs float dust).
    pub fn to_srgb(self) -> (f32, f32, f32) {
        let h = self.h_deg.to_radians();
        let (a, b) = (self.c * h.cos(), self.c * h.sin());
        let (lr, lg, lb) = oklab_to_linear_srgb(self.l, a, b);
        (
            linear_to_srgb(lr.clamp(0.0, 1.0)),
            linear_to_srgb(lg.clamp(0.0, 1.0)),
            linear_to_srgb(lb.clamp(0.0, 1.0)),
        )
    }

    /// From non-linear sRGB components in 0..=1.
    pub fn from_srgb(r: f32, g: f32, b: f32) -> Self {
        let (l, a, bb) = linear_srgb_to_oklab(
            srgb_to_linear(r.clamp(0.0, 1.0)),
            srgb_to_linear(g.clamp(0.0, 1.0)),
            srgb_to_linear(b.clamp(0.0, 1.0)),
        );
        let c = a.hypot(bb);
        let h_deg = bb.atan2(a).to_degrees().rem_euclid(360.0);
        Oklch { l, c, h_deg }
    }

    /// To the chrome's HSL representation (opaque) via sRGB.
    pub fn to_hsla(self) -> Hsla {
        let (r, g, b) = self.to_srgb();
        let (h, s, l) = crate::theme::rgb_to_hsl(r, g, b);
        Hsla { h, s, l, a: 1.0 }
    }

    /// From the chrome's HSL representation (alpha ignored) via sRGB.
    pub fn from_hsla(color: Hsla) -> Self {
        let (r, g, b) = crate::theme::hsl_to_rgb(color.h, color.s, color.l);
        Self::from_srgb(r, g, b)
    }

    /// `"#rrggbb"` (the persisted seed format).
    pub fn to_hex(self) -> String {
        let (r, g, b) = self.to_srgb();
        let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
    }
}

// --- Gamut probe -------------------------------------------------------------

/// `(l, c, h)` is inside sRGB iff every linear channel lands in
/// `[-1e-4, 1.0001]` (the epsilon absorbs f32 matrix noise).
fn in_gamut(l: f32, c: f32, h_deg: f32) -> bool {
    let h = h_deg.to_radians();
    let (a, b) = (c * h.cos(), c * h.sin());
    let (r, g, bl) = oklab_to_linear_srgb(l, a, b);
    const EPS: f32 = 1e-4;
    (-EPS..=1.0 + EPS).contains(&r)
        && (-EPS..=1.0 + EPS).contains(&g)
        && (-EPS..=1.0 + EPS).contains(&bl)
}

/// Maximum sRGB-gamut chroma at `(L, H)`: binary search, 24 iterations,
/// hi = 0.4 (no sRGB hue exceeds C 0.4). ~24 Oklab->RGB conversions; called
/// on picker interaction / theme resolve only, no caching needed.
pub fn gamut_max_chroma(l: f32, h_deg: f32) -> f32 {
    let (mut lo, mut hi) = (0.0_f32, 0.4_f32);
    for _ in 0..24 {
        let mid = (lo + hi) * 0.5;
        if in_gamut(l, mid, h_deg) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

// --- The constraint curve C_max(L, H) ---------------------------------------

/// Base chroma budget `B(L)`: piecewise-linear anchors, blue/violet reference
/// (`k = 1`). Peak in the rich-dark band (L 0.28–0.38), hard taper through the
/// neon-prone mids, gentle in the light band, backed off near black.
const B_ANCHORS: [(f32, f32); 10] = [
    (0.08, 0.022),
    (0.13, 0.045),
    (0.20, 0.080),
    (0.28, 0.105),
    (0.38, 0.105),
    (0.50, 0.080),
    (0.62, 0.062),
    (0.75, 0.055),
    (0.85, 0.050),
    (0.93, 0.035),
];

/// Hue correction `k(H)`: piecewise-linear on the hue circle (wrap-around).
/// Yellows/lime carry the harshest penalty; blues and violets get the full
/// budget.
const K_ANCHORS: [(f32, f32); 11] = [
    (25.0, 0.80),
    (55.0, 0.75),
    (85.0, 0.60),
    (110.0, 0.55),
    (145.0, 0.65),
    (175.0, 0.80),
    (230.0, 0.95),
    (265.0, 1.00),
    (300.0, 1.00),
    (330.0, 0.90),
    (355.0, 0.85),
];

/// The base budget `B(L)`. L outside [0.13, 0.93] clamps to the end anchors.
pub fn base_budget(l: f32) -> f32 {
    let first = B_ANCHORS[0];
    let last = B_ANCHORS[B_ANCHORS.len() - 1];
    if l <= first.0 {
        return first.1;
    }
    if l >= last.0 {
        return last.1;
    }
    for pair in B_ANCHORS.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        if l <= x1 {
            return y0 + (y1 - y0) * (l - x0) / (x1 - x0);
        }
    }
    last.1
}

/// The hue correction `k(H)`, wrap-around linear between anchors.
pub fn hue_budget(h_deg: f32) -> f32 {
    let mut h = h_deg.rem_euclid(360.0);
    let first = K_ANCHORS[0];
    // Wrap segment 355 deg -> 25 deg crosses 0.
    if h < first.0 {
        h += 360.0;
    }
    let wrap = (first.0 + 360.0, first.1);
    let mut prev = K_ANCHORS[0];
    for &anchor in K_ANCHORS.iter().skip(1).chain(std::iter::once(&wrap)) {
        if h <= anchor.0 {
            let (x0, y0) = prev;
            let (x1, y1) = anchor;
            return y0 + (y1 - y0) * (h - x0) / (x1 - x0);
        }
        prev = anchor;
    }
    1.0
}

/// The aesthetic ceiling: `min(k(H)·B(L), 0.96·gamut_max_chroma(L, H))`.
/// The gamut clamp only binds at dark teals / light blues and reds; everywhere
/// else the design budget is the constraint (neon is unreachable by design).
pub fn c_max(l: f32, h_deg: f32) -> f32 {
    (hue_budget(h_deg) * base_budget(l)).min(0.96 * gamut_max_chroma(l, h_deg))
}

/// The control manifold -> a concrete, always-in-gamut color:
/// `OKLCH(L, s·C_max(L, H), H)` with L clamped into the curve's domain.
pub fn constrain(l: f32, s: f32, h_deg: f32) -> Oklch {
    let l = l.clamp(PUCK_L_MIN, PUCK_L_MAX);
    let h_deg = h_deg.rem_euclid(360.0);
    Oklch {
        l,
        c: s.clamp(0.0, 1.0) * c_max(l, h_deg),
        h_deg,
    }
}

// --- The seed lightness band -------------------------------------------------

/// The lightness band a seed may take (airy to deep).
pub const PUCK_L_MAX: f32 = secant::color::SEED_L_MAX;
pub const PUCK_L_MIN: f32 = secant::color::SEED_L_MIN;

// --- The manifold seed & the harmony constraint -------------------------------
//
//
// The rule has three parts, all enforced together by [`harmonize_seeds`]:
//   * hue    — adjacent seeds sit one harmony STEP apart, the same signed
//              step across the whole arrangement, its magnitude snapped into
//              one of the two legal intervals below;
//   * depth  — every seed's L stays within [`HARMONY_L_BAND`] of the anchor's
//              (a gradient with one bright end and one near-black end reads as
//              a mistake, not a theme);
//   * vividness — every seed's dial `s` stays within [`HARMONY_S_BAND`] of the
//              anchor's. `s` is a FRACTION of the per-(L,H) chroma budget, so
//              equal `s` means equal perceived vividness across hues; that is
//              what keeps one stop from screaming next to a dusty neighbor.

/// Legal adjacent-hue interval for an ANALOGOUS arrangement, degrees: far
/// enough apart to read as a gradient, close enough to stay one color family.
pub const HARMONY_ANALOGOUS: (f32, f32) = (25.0, 45.0);

/// Legal adjacent-hue interval for a SOFT-COMPLEMENT arrangement, degrees.
/// Deliberately short of a true 180° complement — the exact opposite of a hue
/// is the one relationship that reads as vibration rather than contrast.
pub const HARMONY_SOFT_COMPLEMENT: (f32, f32) = (145.0, 170.0);

/// Maximum |ΔL| any seed may hold against the arrangement's anchor.
pub const HARMONY_L_BAND: f32 = 0.08;

/// Maximum |Δs| any seed may hold against the arrangement's anchor.
pub const HARMONY_S_BAND: f32 = 0.12;

/// The default step when a single-seed theme grows its second seed: the
/// middle of the analogous interval.
pub const HARMONY_DEFAULT_STEP: f32 = 36.0;

/// A position on the control manifold: the three continuous controls of ONE
/// seed. Distinct from [`Oklch`], which is the concrete color a position
/// resolves to — `s` is a fraction of the aesthetic chroma budget at `(l, h)`,
/// so the same `s` at two hues means the same perceived vividness, while the
/// same `c` would not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ManifoldSeed {
    /// Seed lightness, in the puck band [`PUCK_L_MIN`]..=[`PUCK_L_MAX`].
    pub l: f32,
    /// Saturation dial value 0..=1 — the fraction of `C_max(l, h)` taken.
    pub s: f32,
    /// OKLCH hue, degrees.
    pub h_deg: f32,
}

impl ManifoldSeed {
    /// Find a strong depth within the reader's existing chroma curve.
    /// Above the dark plateau the budget falls as gamut grows, until
    /// they meet. Light seeds start past that point. Keep a sample of
    /// the current depth for colours already at the boundary.
    pub(crate) fn vivid(&mut self, lo: f32, hi: f32) {
        let mut left = 0.38_f32.clamp(lo, hi);
        let mut right = hi;
        for _ in 0..10 {
            let l = (left + right) * 0.5;
            if 0.96 * gamut_max_chroma(l, self.h_deg) < hue_budget(self.h_deg) * base_budget(l) {
                left = l;
            } else {
                right = l;
            }
        }
        let current = self.l.clamp(lo, hi);
        self.l = if c_max(current, self.h_deg) > c_max(left, self.h_deg) { current } else { left };
        self.s = 1.0;
    }

    /// The concrete, always-in-gamut color at this position.
    pub fn color(&self) -> Oklch {
        constrain(self.l, self.s, self.h_deg)
    }
}

/// Shortest circular distance from `b` to `a`, degrees in [-180, 180).
pub fn hue_delta(a: f32, b: f32) -> f32 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

/// Snap a raw adjacent-hue step onto the nearest legal harmony interval,
/// preserving its direction around the wheel. A step already inside an
/// interval passes through EXACTLY (the user's arrangement is not nudged for
/// nothing); anything else clamps to the nearer interval's near edge. A step
/// too small to read as two colors resolves to the analogous default rather
/// than collapsing the arrangement onto one hue.
pub fn snap_harmony_step(raw_step_deg: f32) -> f32 {
    let sign = if raw_step_deg < 0.0 { -1.0 } else { 1.0 };
    let magnitude = raw_step_deg.abs().min(180.0);
    if magnitude < 1.0 {
        return sign * HARMONY_DEFAULT_STEP;
    }
    let snap_into = |(lo, hi): (f32, f32)| magnitude.clamp(lo, hi);
    let analogous = snap_into(HARMONY_ANALOGOUS);
    let complement = snap_into(HARMONY_SOFT_COMPLEMENT);
    let snapped = if (magnitude - analogous).abs() <= (magnitude - complement).abs() {
        analogous
    } else {
        complement
    };
    sign * snapped
}

/// The arrangement's current harmony step, read from `anchor`'s offset off the
/// primary and divided by its index — so dragging ANY seed re-derives the step
/// for the whole arrangement, not just its own hue. A primary anchor (or a
/// single-seed arrangement) reports the step the second seed already holds.
fn arrangement_step(seeds: &[ManifoldSeed], anchor: usize) -> f32 {
    if seeds.len() < 2 {
        return HARMONY_DEFAULT_STEP;
    }
    let (from, index) = if anchor == 0 {
        (1, 1.0)
    } else {
        (anchor, anchor as f32)
    };
    snap_harmony_step(hue_delta(seeds[from].h_deg, seeds[0].h_deg) / index)
}

/// Project a seed arrangement onto the harmony constraint, holding `anchor`
/// (the seed the user is actually manipulating) fixed and moving the others.
/// For suggestions only. Reapplying this to independent edits would move
/// colours that the user explicitly left alone.
///
/// The PRIMARY (index 0) keeps its own depth and vividness always: it is the
/// space's identity, and an edit to a secondary must never drag the identity
/// with it. When the anchor IS a secondary, its `l`/`s` are pulled into the
/// primary's band like every other seed — the anchor's privilege is over HUE
/// (it sets the step) and nothing else.
pub fn harmonize_seeds(seeds: &mut [ManifoldSeed], anchor: usize) {
    if seeds.len() < 2 {
        if let Some(seed) = seeds.first_mut() {
            seed.l = seed.l.clamp(PUCK_L_MIN, PUCK_L_MAX);
            seed.s = seed.s.clamp(0.0, 1.0);
        }
        return;
    }
    let anchor = anchor.min(seeds.len() - 1);
    let step = arrangement_step(seeds, anchor);
    let primary = seeds[0];
    let (l_lo, l_hi) = (
        (primary.l - HARMONY_L_BAND).max(PUCK_L_MIN),
        (primary.l + HARMONY_L_BAND).min(PUCK_L_MAX),
    );
    let (s_lo, s_hi) = (
        (primary.s - HARMONY_S_BAND).max(0.0),
        (primary.s + HARMONY_S_BAND).min(1.0),
    );
    seeds[0].l = primary.l.clamp(PUCK_L_MIN, PUCK_L_MAX);
    seeds[0].s = primary.s.clamp(0.0, 1.0);
    for (index, seed) in seeds.iter_mut().enumerate().skip(1) {
        seed.h_deg = (primary.h_deg + step * index as f32).rem_euclid(360.0);
        seed.l = seed.l.clamp(l_lo, l_hi);
        seed.s = seed.s.clamp(s_lo, s_hi);
    }
}

/// The next seed a harmonic arrangement grows into: the primary's depth and
/// vividness carried forward at the arrangement's own hue step. Returns `None`
/// for an empty list (there is no primary to derive from).
pub fn derive_harmonic_seed(seeds: &[ManifoldSeed]) -> Option<ManifoldSeed> {
    let primary = *seeds.first()?;
    let step = arrangement_step(seeds, seeds.len().saturating_sub(1));
    Some(ManifoldSeed {
        l: primary.l,
        s: primary.s,
        h_deg: (primary.h_deg + step * seeds.len() as f32).rem_euclid(360.0),
    })
}

// --- Appearance bands & re-projection ----------------------------------------

/// The dark seed band (reaches down to deep obsidian black at L 0.08).
pub const DARK_BAND: (f32, f32) = secant::color::DARK_BAND;
/// Highest lightness a Dark-appearance seed may carry while staying solidly on
/// the white-ink side of APCA (at L 0.62, white ink reaches Lc ~66 > dark ink
/// Lc ~46, so both `tangent-ui` and Secant agree on dark polarity).
pub const DARK_SAFE_MAX: f32 = 0.62;
/// The light seed band. At L 0.72, dark ink reaches APCA Lc ~60.7 (> white ink
/// Lc ~50.8) and stays unambiguously dark-ink even at 100% glass translucency.
pub const LIGHT_BAND: (f32, f32) = secant::color::LIGHT_BAND;

/// Re-project a seed across the appearance bands preserving relative depth,
/// and clamp out of the split-polarity dead zone (0.62..0.72, plus 0.45..0.72
/// in Light mode) where dark and light inks fight each other:
/// - In Light mode: dark-band seeds mirror bijectively into [`LIGHT_BAND`], and
///   any mid-band seed below `LIGHT_BAND.0` lifts to `LIGHT_BAND.0` (0.72) so
///   Light chrome can never flip Secant to dark glass / white icons while
///   `tangent-ui` stays black text.
/// - In Dark mode: light-band seeds mirror bijectively into [`DARK_BAND`], and
///   any dead-zone seed above [`DARK_SAFE_MAX`] clamps down to `DARK_SAFE_MAX`
///   (0.62), leaving dark mid-tone presets (`Slate` 0.55, `Mauve` 0.58) intact.
pub fn seed_for_appearance(seed: Oklch, s: f32, appearance: Appearance) -> Oklch {
    let (dark_lo, dark_hi) = DARK_BAND;
    let (light_lo, light_hi) = LIGHT_BAND;
    let new_l = if appearance.is_dark() {
        if (light_lo..=light_hi).contains(&seed.l) {
            let u = ((light_hi - seed.l) / (light_hi - light_lo)).clamp(0.0, 1.0);
            dark_lo + u * (dark_hi - dark_lo)
        } else if seed.l > DARK_SAFE_MAX {
            DARK_SAFE_MAX
        } else {
            return seed;
        }
    } else if (dark_lo..=dark_hi).contains(&seed.l) {
        let u = ((seed.l - dark_lo) / (dark_hi - dark_lo)).clamp(0.0, 1.0);
        light_hi - u * (light_hi - light_lo)
    } else if seed.l < light_lo {
        light_lo
    } else {
        return seed;
    };
    constrain(new_l, s, seed.h_deg)
}

// --- Stored-seed projection onto the manifold --------------------------------

/// Project an arbitrary stored color onto the manifold: lightness clamps into
/// the legal puck band, hue is preserved exactly, chroma projects radially
/// (constant L, H) onto `[0, C_max]` — the perceptually gentlest correction.
/// Returns the constrained seed and the recovered dial value `s`.
pub fn project_stored(raw: Oklch) -> (Oklch, f32) {
    let l = raw.l.clamp(PUCK_L_MIN, PUCK_L_MAX);
    let ceiling = c_max(l, raw.h_deg);
    let s = if ceiling < 1e-4 {
        0.0
    } else {
        (raw.c / ceiling).clamp(0.0, 1.0)
    };
    (
        Oklch {
            l,
            c: s * ceiling,
            h_deg: raw.h_deg,
        },
        s,
    )
}

// --- Interpolation -----------------------------------------------------------

/// Below this chroma a color is treated as achromatic in [`lerp`]: its stored
/// hue is quantization noise (a ±1/255 channel wobble on a grey moves C by
/// ~0.002 with an arbitrary hue), so blends must not sweep through it.
pub const ACHROMATIC_EPS: f32 = 0.005;

/// Perceptual blend between two colors — THE mix for every space-transition
/// color travel (the continuous swipe morph and the rail-click travel
/// both route through this via `theme::lerp_hsla`, so the two transitions
/// match by construction). L and C interpolate linearly; hue takes the
/// SHORTEST arc around the wheel. Achromatic endpoints (C <
/// [`ACHROMATIC_EPS`]) hold the OTHER end's hue — a grey fading toward a
/// color must not rotate through its own meaningless stored hue (both
/// achromatic: hue is irrelevant, `a`'s is kept). `t` clamps to 0..=1;
/// endpoints return exactly.
///
/// Two in-gamut endpoints do NOT guarantee an in-gamut path: a dark-green ->
/// dark-red travel crosses dark yellows, whose sRGB chroma ceiling dips
/// below both endpoints'. Chroma therefore projects onto
/// [`gamut_max_chroma`] at the blended `(L, H)` — the hue- and
/// lightness-preserving correction (`project_stored`'s policy), instead of
/// leaving `to_srgb`'s channel clamp to distort the mid-travel color.
pub fn lerp(a: Oklch, b: Oklch, t: f32) -> Oklch {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let a_achromatic = a.c < ACHROMATIC_EPS;
    let b_achromatic = b.c < ACHROMATIC_EPS;
    let h_deg = if a_achromatic && !b_achromatic {
        b.h_deg
    } else if b_achromatic {
        // Two distinct reasons, one expression: if only `b` is achromatic then
        // `a`'s hue is the meaningful one; if BOTH are, neither hue means
        // anything and `a`'s is kept arbitrarily.
        a.h_deg
    } else {
        let mut dh = (b.h_deg - a.h_deg).rem_euclid(360.0);
        if dh > 180.0 {
            dh -= 360.0;
        }
        (a.h_deg + dh * t).rem_euclid(360.0)
    };
    let l = a.l + (b.l - a.l) * t;
    let c = (a.c + (b.c - a.c) * t).min(gamut_max_chroma(l, h_deg));
    Oklch { l, c, h_deg }
}

// --- Glass contrast (APCA-approximate, all in oklch L) -----------------------
//
// The glass-material system needs one question answered without knowing what
// is behind the window: "how opaque must a tinted surface be so its ink stays
// legible over ANY backdrop?" All of it runs in oklch lightness. For pure
// greys Oklab's L is EXACTLY Y^(1/3) (the LMS matrix rows each sum to 1), so
// an achromatic APCA approximation maps cleanly onto L — and per the color
// system's contrast rule, chroma has negligible contrast effect, so treating
// ink/surface pairs by their L alone is the sanctioned approximation.

/// APCA "normal text" pass threshold (|Lc| >= 60).
pub const LC_NORMAL_TEXT: f32 = 60.0;

/// APCA "UI components" pass threshold (|Lc| >= 30) — the bar below which an
/// ink polarity is considered BROKEN on its surface (used as the flip
/// trigger; mid-band surfaces legitimately sit between 30 and 60 for text
/// and keep their designed polarity).
pub const LC_UI_MIN: f32 = 30.0;

/// oklch L of a pure sRGB grey with channel value `v` (0..=1). Used to place
/// the theme's ink ramp (defined in HSL greys) on the oklch L axis.
pub fn l_of_srgb_grey(v: f32) -> f32 {
    srgb_to_linear(v.clamp(0.0, 1.0)).cbrt()
}

/// Signed APCA-approximate lightness contrast between ink and background, both
/// given as oklch L. Positive = dark ink on a lighter background, negative =
/// light ink on a darker one (APCA's sign convention). Uses the achromatic
/// identity Y = L^3 and APCA's published exponent pairs (0.56/0.57 normal
/// polarity, 0.65/0.62 reverse) with the 1.14 scale; the soft black-level clamp
/// is dropped, a conservative simplification (it only ever REDUCES reported
/// contrast near black). For scale: bg 0.85 / ink 0.45 -> ~+58, bg 0.25 / ink
/// 0.75 -> ~-59.
pub fn lc_approx(l_ink: f32, l_bg: f32) -> f32 {
    let y_ink = l_ink.clamp(0.0, 1.0).powi(3);
    let y_bg = l_bg.clamp(0.0, 1.0).powi(3);
    if y_bg >= y_ink {
        1.14 * (y_bg.powf(0.56) - y_ink.powf(0.57)) * 100.0
    } else {
        1.14 * (y_bg.powf(0.65) - y_ink.powf(0.62)) * 100.0
    }
}

/// The effective background L of a surface (L `surface_l`, opacity `alpha`)
/// composited over a backdrop of L `backdrop_l` — the linear blend in oklch
/// L space. This is the "effective background" every glass ink decision must
/// be made against; the surface's own color alone lies once alpha < 1.
pub fn effective_l(surface_l: f32, alpha: f32, backdrop_l: f32) -> f32 {
    let alpha = alpha.clamp(0.0, 1.0);
    alpha * surface_l + (1.0 - alpha) * backdrop_l
}

/// Worst-case |Lc| of `ink_l` over the surface across EVERY backdrop
/// (backdrop L sweeps the full 0..=1 — the desktop behind the window is
/// unknowable). The effective background sweeps the interval
/// [alpha*surface_l, alpha*surface_l + (1-alpha)]; |lc_approx| over that
/// interval is minimized either at an endpoint or where the effective L
/// crosses the ink (contrast ~0), so those three probes bound it.
pub fn worst_case_lc(surface_l: f32, alpha: f32, ink_l: f32) -> f32 {
    let lo = effective_l(surface_l, alpha, 0.0);
    let hi = effective_l(surface_l, alpha, 1.0);
    let mut worst = lc_approx(ink_l, lo).abs().min(lc_approx(ink_l, hi).abs());
    if (lo..=hi).contains(&ink_l) {
        worst = 0.0;
    }
    worst
}

// --- Accent ------------------------------------------------------------------

/// The space's identity color for focus rings / active dot / Save button: the
/// seed's hue lifted to a legible lightness, chroma boosted 1.6× with a 0.10
/// floor and a 0.9·gamut ceiling.
///
/// A near-neutral seed has no hue worth lifting: the floor would turn Linen's
/// cream into a dull ochre on every primary button. Below [`ACCENT_NEUTRAL_C`]
/// the accent is the theme's own ink instead (near-black on a light frame,
/// near-white on a dark one), blended continuously across that band so dragging
/// saturation never snaps the accent.
pub fn accent(seed: Oklch, dark: bool) -> Oklch {
    let l = if dark { 0.72 } else { 0.46 };
    let c = (1.6 * seed.c)
        .max(0.10)
        .min(0.9 * gamut_max_chroma(l, seed.h_deg));
    let colored = Oklch {
        l,
        c,
        h_deg: seed.h_deg,
    };
    let ink = Oklch {
        l: if dark { 0.92 } else { 0.22 },
        c: 0.0,
        h_deg: seed.h_deg,
    };
    let (lo, hi) = ACCENT_NEUTRAL_C;
    let t = ((seed.c - lo) / (hi - lo)).clamp(0.0, 1.0);
    lerp(ink, colored, t * t * (3.0 - 2.0 * t))
}

/// The seed-chroma band across which [`accent`] moves from the theme's ink
/// (at or below the low end) to the lifted seed hue (at or above the high).
pub const ACCENT_NEUTRAL_C: (f32, f32) = (0.015, 0.035);

// --- The identity ramp -------------------------------------------------------

/// Lightness anchors of a space's identity ramp, light to dark. Four tones is
/// the smallest set that can serve both polarities at two emphases: on a dark
/// frame the top two carry the marks, on a light frame the bottom two do.
pub const IDENTITY_RAMP_L: [f32; 4] = [0.88, 0.66, 0.42, 0.26];

/// Vividness floor for the identity ramp. The ramp exists to say WHICH space
/// something belongs to, so it holds a readable amount of the seed's color
/// even when the seed itself is a near-neutral — an identity mark that
/// resolves to grey identifies nothing.
pub const IDENTITY_RAMP_MIN_S: f32 = 0.45;

/// The four identity tones for a seed at manifold position `(seed, s)`, light
/// to dark. Every tone runs through [`constrain`], so the ramp inherits the
/// aesthetic budget at ITS own lightness rather than carrying the seed's
/// chroma to a lightness where that chroma would go neon.
pub fn identity_ramp(seed: Oklch, s: f32) -> [Oklch; 4] {
    let s = s.clamp(0.0, 1.0).max(IDENTITY_RAMP_MIN_S);
    IDENTITY_RAMP_L.map(|l| constrain(l, s, seed.h_deg))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_hex(hex: &str) -> Oklch {
        let hex = hex.trim_start_matches('#');
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap() as f32 / 255.0;
        Oklch::from_srgb(byte(0), byte(2), byte(4))
    }

    /// Per-channel byte distance between two `#rrggbb` strings.
    fn hex_distance(a: &str, b: &str) -> u8 {
        let bytes = |s: &str| -> [i16; 3] {
            let s = s.trim_start_matches('#');
            [0, 2, 4].map(|i| i16::from_str_radix(&s[i..i + 2], 16).unwrap())
        };
        let (a, b) = (bytes(a), bytes(b));
        (0..3)
            .map(|i| (a[i] - b[i]).unsigned_abs() as u8)
            .max()
            .unwrap()
    }

    #[track_caller]
    fn assert_hex(color: Oklch, expected: &str) {
        let got = color.to_hex();
        assert!(
            hex_distance(&got, expected) <= 1,
            "{got} != {expected} (L={} C={} H={})",
            color.l,
            color.c,
            color.h_deg
        );
    }

    /// Reference OKLCH measurements decode to their known values.
    #[test]
    fn reference_measurements_decode() {
        let arc = from_hex("#131022");
        assert!((arc.l - 0.187).abs() < 0.005, "L {}", arc.l);
        assert!((arc.c - 0.036).abs() < 0.003, "C {}", arc.c);
        assert!((arc.h_deg - 290.0).abs() < 2.0, "H {}", arc.h_deg);

        let old_default = from_hex("#211d2a");
        assert!((old_default.l - 0.241).abs() < 0.005);
        assert!((old_default.c - 0.025).abs() < 0.003);
        assert!((old_default.h_deg - 298.6).abs() < 2.0);
    }

    /// sRGB -> OKLCH -> sRGB round trip is byte-stable.
    #[test]
    fn srgb_round_trip() {
        for hex in [
            "#000000", "#ffffff", "#1a1535", "#e3ddd2", "#ff0000", "#00ff88",
        ] {
            assert_hex(from_hex(hex), hex);
        }
    }

    /// Known samples of the constraint curve, exact to ±1/255.
    #[test]
    fn constraint_curve_hits_the_reference_samples() {
        let samples: [(f32, f32, f32, &str); 12] = [
            (0.24, 0.85, 285.0, "#1d1742"),
            (0.30, 0.85, 195.0, "#0f3434"),
            (0.28, 0.85, 150.0, "#0e3118"),
            (0.26, 0.85, 20.0, "#3f1416"),
            (0.55, 0.85, 265.0, "#607196"),
            (0.60, 0.85, 145.0, "#738673"),
            (0.58, 0.85, 330.0, "#8c6f89"),
            (0.90, 0.85, 85.0, "#e4ddcf"),
            (0.85, 0.85, 295.0, "#cfc9e7"),
            (0.86, 0.85, 10.0, "#e6c8cc"),
            (0.28, 0.25, 265.0, "#232936"),
            (0.90, 0.30, 85.0, "#e0ded9"),
        ];
        for (l, s, h, expected) in samples {
            assert_hex(constrain(l, s, h), expected);
        }
    }

    /// The default seed (the whole flat frame under the one-seed model).
    #[test]
    fn default_seed_matches_spec() {
        let seed = constrain(0.22, 0.70, 288.0);
        assert_hex(seed, "#1a1535");
        assert!((seed.c - 0.0604).abs() < 0.001);
    }

    /// Midnight toggled Light re-projects into the light band and back.
    #[test]
    fn light_reprojection_matches_the_reference() {
        let seed = constrain(0.22, 0.70, 288.0);
        let light = seed_for_appearance(seed, 0.70, Appearance::Light);
        let expected_u = (0.22 - DARK_BAND.0) / (DARK_BAND.1 - DARK_BAND.0);
        let expected_l = LIGHT_BAND.1 - expected_u * (LIGHT_BAND.1 - LIGHT_BAND.0);
        assert!((light.l - expected_l).abs() < 0.001, "L {} vs {expected_l}", light.l);
        assert!(light.l >= LIGHT_BAND.0 && light.l <= LIGHT_BAND.1);

        // The projection is a band bijection: toggling back restores depth.
        let back = seed_for_appearance(light, 0.70, Appearance::Dark);
        assert!((back.l - 0.22).abs() < 1e-3);

        // Dark mid-band seeds (<= DARK_SAFE_MAX) stay put in Dark mode, while
        // Light mode lifts them to the LIGHT_BAND floor so light chrome never
        // enters the split-polarity zone where Secant flips white while text
        // stays black.
        let mid_seed = constrain(0.55, 0.80, 265.0);
        assert_eq!(
            seed_for_appearance(mid_seed, 0.80, Appearance::Dark),
            mid_seed
        );
        let lifted_light = seed_for_appearance(mid_seed, 0.80, Appearance::Light);
        assert!(
            (lifted_light.l - LIGHT_BAND.0).abs() < 1e-5,
            "mid-band seed in Light mode must lift to LIGHT_BAND.0, got {}",
            lifted_light.l
        );
        let dead_zone_dark = seed_for_appearance(constrain(0.68, 0.80, 265.0), 0.80, Appearance::Dark);
        assert!(
            (dead_zone_dark.l - DARK_SAFE_MAX).abs() < 1e-5,
            "dead-zone seed in Dark mode must clamp to DARK_SAFE_MAX, got {}",
            dead_zone_dark.l
        );
    }

    /// Accents of four presets.
    #[test]
    fn accent_matches_the_reference_examples() {
        let cases: [(f32, f32, f32, &str); 4] = [
            (0.22, 0.70, 288.0, "#a19be0"), // Midnight
            (0.28, 0.85, 152.0, "#73b785"), // Pine
            (0.26, 0.85, 15.0, "#e1878e"),  // Merlot
            (0.55, 0.80, 265.0, "#86a4e4"), // Slate
        ];
        for (l, s, h, expected) in cases {
            assert_hex(accent(constrain(l, s, h), true), expected);
        }
    }

    /// The old default projects to a quiet indigo near Graphite.
    #[test]
    fn old_default_projects_gently() {
        let (seed, s) = project_stored(from_hex("#211d2a"));
        assert!((s - 0.27).abs() < 0.02, "s {s}");
        assert!((seed.h_deg - 298.6).abs() < 2.0);
        // Chroma is preserved (it was already under the ceiling).
        assert_hex(seed, "#211d2a");
    }

    /// An oversaturated stored pick lands on the ceiling, hue intact.
    #[test]
    fn hot_legacy_seed_clamps_chroma_only() {
        let neon = from_hex("#00ff00");
        let (seed, s) = project_stored(neon);
        assert!((s - 1.0).abs() < 1e-6);
        assert!((seed.h_deg - neon.h_deg).abs() < 1e-3);
        // Green's L (~0.87) is inside the band, so only chroma moves, down to
        // the ceiling.
        assert!((seed.l - neon.l).abs() < 1e-6);
        assert!(seed.c < neon.c);
        assert!(seed.c <= c_max(seed.l, seed.h_deg) + 1e-5);
    }

    /// Round-trip stability: constrain -> hex -> parse -> project is a fixed
    /// point within 1/255 per channel, over the whole manifold.
    #[test]
    fn round_trip_is_stable() {
        // Deterministic LCG so failures reproduce.
        let mut lcg = 0x1234_5678_u32;
        let mut rand = move || {
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (lcg >> 8) as f32 / 16_777_216.0
        };
        for _ in 0..100 {
            let l = PUCK_L_MIN + rand() * (PUCK_L_MAX - PUCK_L_MIN);
            let s = rand();
            let h = rand() * 360.0;
            let seed = constrain(l, s, h);
            let hex = seed.to_hex();
            let (projected, _s) = project_stored(from_hex(&hex));
            assert!(
                hex_distance(&hex, &projected.to_hex()) <= 1,
                "unstable at L={l} s={s} H={h}: {hex} -> {}",
                projected.to_hex()
            );
        }
    }

    /// A near-neutral seed's accent is the theme's ink, and the move to the
    /// lifted hue is continuous: no saturation step snaps the accent.
    #[test]
    fn neutral_seeds_take_the_ink_as_accent() {
        for dark in [false, true] {
            let at = |c: f32| accent(Oklch { l: 0.5, c, h_deg: 80.0 }, dark);
            let ink = at(ACCENT_NEUTRAL_C.0);
            assert!(ink.c < 1e-4, "neutral accent kept chroma {}", ink.c);
            assert!((ink.l - if dark { 0.92 } else { 0.22 }).abs() < 1e-4);
            assert!(at(ACCENT_NEUTRAL_C.1).c > 0.08, "the band's top is the lifted hue");
            let mut prev = at(0.0);
            for step in 1..=60 {
                let next = at(step as f32 * 0.001);
                let jump = (next.l - prev.l).abs() + (next.c - prev.c).abs();
                assert!(jump < 0.06, "accent snapped by {jump} at c={}", step as f32 * 0.001);
                prev = next;
            }
        }
    }

    /// Spot checks: the min() picks the gamut clamp where the budget touches
    /// it, the design budget elsewhere.
    #[test]
    fn budget_vs_gamut_headroom() {
        // Mid band: budget 3-5x below gamut (neon impossible).
        assert!(gamut_max_chroma(0.60, 300.0) > 3.0 * c_max(0.60, 300.0));
        // Dark teal: gamut clamp binds.
        let teal = c_max(0.30, 190.0);
        assert!((teal - 0.96 * gamut_max_chroma(0.30, 190.0)).abs() < 1e-4);
        // Dark blue: budget binds and takes about half the gamut.
        let blue = c_max(0.30, 265.0);
        assert!((blue - hue_budget(265.0) * base_budget(0.30)).abs() < 1e-4);
        assert!(blue < 0.6 * gamut_max_chroma(0.30, 265.0));
    }

    // --- lerp (the space-transition blend) -----------------------------------

    /// Endpoints are exact (no round-trip drift at t=0/1) and out-of-range t
    /// clamps — a swipe's progress 0 must paint the source theme bit-for-bit.
    #[test]
    fn lerp_endpoints_are_exact() {
        let a = constrain(0.22, 0.70, 288.0);
        let b = constrain(0.90, 0.70, 85.0);
        assert_eq!(lerp(a, b, 0.0), a);
        assert_eq!(lerp(a, b, 1.0), b);
        assert_eq!(lerp(a, b, -0.5), a);
        assert_eq!(lerp(a, b, 1.5), b);
    }

    /// The travel between two presets (Midnight -> Linen, the contrasting
    /// dark->light pair; Pine -> Merlot, the red/green pair) stays inside sRGB
    /// at every sample, moves monotonically in lightness, and never overshoots
    /// the endpoint chromas: no detour through a color louder than either
    /// theme.
    #[test]
    fn lerp_between_presets_stays_on_gamut_and_monotonic() {
        let pairs = [
            // Midnight -> Linen (dark indigo -> warm paper).
            (constrain(0.22, 0.70, 288.0), constrain(0.90, 0.70, 85.0)),
            // Pine -> Merlot: the short hue arc crosses dark yellows whose
            // gamut ceiling dips below both endpoints' chroma — the blend's
            // chroma projection is what keeps this leg on-gamut.
            (constrain(0.28, 0.85, 152.0), constrain(0.26, 0.85, 15.0)),
        ];
        for (a, b) in pairs {
            let c_cap = a.c.max(b.c) + 1e-6;
            let mut prev = lerp(a, b, 0.0);
            for i in 1..=20 {
                let t = i as f32 / 20.0;
                let mixed = lerp(a, b, t);
                assert!(
                    in_gamut(mixed.l, mixed.c, mixed.h_deg),
                    "off-gamut at t={t}: {mixed:?}"
                );
                // L monotone toward b (non-strict: endpoints may tie).
                assert!(
                    (mixed.l - prev.l) * (b.l - a.l) >= -1e-6,
                    "L not monotonic at t={t}"
                );
                // C bounded by the endpoints (the gamut projection may pull
                // it below the linear path, never above).
                assert!(mixed.c <= c_cap, "C overshoot at t={t}: {}", mixed.c);
                prev = mixed;
            }
            // Midpoint lands between the endpoint lightnesses.
            let mid = lerp(a, b, 0.5);
            assert!((mid.l - (a.l + b.l) * 0.5).abs() < 1e-5);
        }
    }

    /// Hue takes the SHORTEST arc, wrapping through 0 degrees when that is
    /// the short way round.
    #[test]
    fn lerp_hue_takes_shortest_arc() {
        let a = Oklch {
            l: 0.5,
            c: 0.08,
            h_deg: 350.0,
        };
        let b = Oklch {
            l: 0.5,
            c: 0.08,
            h_deg: 10.0,
        };
        let mid = lerp(a, b, 0.5);
        assert!(
            (mid.h_deg - 0.0)
                .rem_euclid(360.0)
                .min(360.0 - (mid.h_deg).rem_euclid(360.0))
                < 1e-3,
            "midpoint hue {} should wrap through 0",
            mid.h_deg
        );
        // And never through the far side.
        let quarter = lerp(a, b, 0.25);
        let d = (quarter.h_deg - 355.0).abs();
        assert!(d.min(360.0 - d) < 1e-3, "quarter hue {}", quarter.h_deg);
    }

    /// Achromatic endpoints hold the other end's hue: a grey blending toward
    /// a color tints along THAT color's hue for every t, never through the
    /// grey's noise hue; two greys blend without hue motion (and without
    /// NaN).
    #[test]
    fn lerp_achromatic_endpoints_hold_the_others_hue() {
        let grey = Oklch {
            l: 0.30,
            c: 0.001,
            h_deg: 123.0,
        };
        let color = constrain(0.85, 0.85, 295.0);
        for i in 1..20 {
            let t = i as f32 / 20.0;
            assert_eq!(lerp(grey, color, t).h_deg, color.h_deg);
            assert_eq!(lerp(color, grey, t).h_deg, color.h_deg);
        }
        let grey2 = Oklch {
            l: 0.90,
            c: 0.0,
            h_deg: 41.0,
        };
        let mid = lerp(grey, grey2, 0.5);
        assert!(mid.h_deg.is_finite() && mid.c < ACHROMATIC_EPS);
        assert!((mid.l - 0.60).abs() < 1e-6);
    }

    // --- glass contrast (the alpha-floor math) --------------------------------

    /// The APCA approximation reproduces two reference pairs at (about) the
    /// Lc-60 line, with the correct polarity signs.
    #[test]
    fn lc_approx_matches_quick_guide_anchors() {
        // Light background, dark ink: positive, about a pass.
        let light = lc_approx(0.45, 0.85);
        assert!(light > 0.0);
        assert!((light - 58.0).abs() < 4.0, "light-bg anchor Lc {light}");
        // Dark background, light ink: negative, about a pass.
        let dark = lc_approx(0.75, 0.25);
        assert!(dark < 0.0);
        assert!((dark.abs() - 59.0).abs() < 4.0, "dark-bg anchor Lc {dark}");
        // Extremes: black-on-white far above any threshold.
        assert!(lc_approx(0.0, 1.0) > 100.0);
        assert!(lc_approx(1.0, 0.0) < -95.0);
    }

    /// A glass surface is only as legible as its WORST backdrop: raising
    /// alpha pins the effective background to the surface, so worst-case
    /// contrast is non-decreasing in alpha, and ink that lands inside the
    /// reachable range has no worst case at all.
    #[test]
    fn worst_case_lc_is_monotone_in_alpha_and_zero_inside_the_range() {
        let ink_light = l_of_srgb_grey(0.95); // theme text_primary, dark ramp

        // Monotone in alpha over a midnight-like dark surface.
        let mut previous = worst_case_lc(0.22, 0.0, ink_light);
        for step in 1..=10 {
            let alpha = step as f32 / 10.0;
            let lc = worst_case_lc(0.22, alpha, ink_light);
            assert!(lc >= previous, "alpha {alpha}: {lc} < {previous}");
            previous = lc;
        }

        // Ink inside the effective range zeroes the worst case.
        assert_eq!(worst_case_lc(0.5, 0.2, 0.55), 0.0);
    }

    /// k(H) wraps across 0 degrees (355 -> 25 segment).
    #[test]
    fn hue_budget_wraps() {
        assert!((hue_budget(25.0) - 0.80).abs() < 1e-5);
        assert!((hue_budget(355.0) - 0.85).abs() < 1e-5);
        let at_zero = hue_budget(0.0);
        // Linear between (355, 0.85) and (385, 0.80): 0.85 - 0.05 * 5/30.
        assert!((at_zero - (0.85 - 0.05 * 5.0 / 30.0)).abs() < 1e-4);
        assert!((hue_budget(10.0) - hue_budget(370.0)).abs() < 1e-6);
    }
}
