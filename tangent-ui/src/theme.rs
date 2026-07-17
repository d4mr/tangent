//! Tangent's design-token system.
//!
//!
//! Derivation:
//!   stored seed -> manifold projection (`SpaceTheme::manifold_seed`) ->
//!   fixed 3-stop frame gradient (`oklch::derive_stops`, offsets
//!   [0, 0.55, 1]) -> contrast-aware text ramp, white-or-black interaction
//!   overlays picked by appearance, borders, shadows, and an OKLCH-derived
//!   accent.
//!
//! GPUI constraints that shaped this API (see patches/design.md for
//! file:line evidence):
//! - `gpui::linear_gradient` supports exactly TWO color stops
//!   (`Background.colors: [LinearColorStop; 2]`). Multi-seed gradients are
//!   therefore exposed as [`Theme::sidebar_segments`]: N-1 stacked 2-stop
//!   segments that compose an exact multi-stop vertical gradient.
//! - Grain is a pre-generated noise PNG (`assets/noise.png`, committed)
//!   tiled by `components::grain_overlay` with its layer opacity driven by
//!   [`Theme::grain`].

use crate::oklch::{self, Oklch};
use gpui::{
    hsla, linear_color_stop, linear_gradient, point, px, Background, BoxShadow, Hsla, Pixels,
};

/// Light or dark resolution of a space's seed colors.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Appearance {
    Light,
    #[default]
    Dark,
}

impl Appearance {
    pub fn is_dark(self) -> bool {
        self == Appearance::Dark
    }
}

/// The user-facing knobs of a space's look — everything else derives.
///
/// `seed_colors[0]` is the single constrained manifold seed (legacy themes
/// may carry extra entries; they are ignored and dropped on the next edit —
/// an empty vec falls back to the Midnight default). `grain` is the texture
/// knob's detent value in 0..=1. Wire format unchanged: seed hex strings +
/// grain + appearance through `SetSpaceTheme`.
///
/// `stop_offsets` is a legacy, inert field: gradient stops are now DERIVED
/// (fixed offsets `oklch::STOP_OFFSETS`), nothing reads user offsets anymore.
/// The field stays so `tangent_gpui_set_spaces`' offset-preserving plumbing
/// (outside this refactor's file boundary) keeps compiling; it carries no
/// meaning.
#[derive(Clone, Debug)]
pub struct SpaceTheme {
    pub seed_colors: Vec<Hsla>,
    pub stop_offsets: Vec<f32>,
    pub grain: f32,
    pub appearance: Appearance,
}

impl Default for SpaceTheme {
    fn default() -> Self {
        Self::default_dark()
    }
}

impl SpaceTheme {
    /// The default space look: **Midnight** — velvet indigo, seed `#1a1535`,
    /// no grain, dark ink.
    pub fn default_dark() -> Self {
        PRESETS[0].space_theme()
    }

    /// Recover the manifold position from the stored seed: the constrained
    /// seed plus the
    /// recovered saturation dial value `s`.
    ///
    /// This is the single entry point through which EVERY stored seed —
    /// including legacy HSL-band picks and the old `#211d2a` default (which
    /// exact-match upgrades to Midnight) — lands back on the manifold. The
    /// registry bytes are untouched until the user next edits; only the
    /// in-memory interpretation is projected.
    pub fn manifold_seed(&self) -> (Oklch, f32) {
        let default = &PRESETS[0];
        let raw = match self.seed_colors.first() {
            Some(seed) => *seed,
            None => {
                return (
                    oklch::seed_for_appearance(default.seed(), default.s, self.appearance),
                    default.s,
                )
            }
        };
        // The pre-manifold default was a muddy grey (C 0.025 — starved even
        // under the old system); users who never themed get the new default
        // rather than a faithful projection of the mud. Two spellings: the
        // host-stored hex `#211d2a`, and `#201d2a` — what the in-memory
        // legacy constant `hsla(255/360, 0.18, 0.14)` re-hexes to under f32
        // rounding (the red channel sits exactly on a rounding boundary).
        if matches!(hsla_to_rgb_hex(raw).as_str(), "#211d2a" | "#201d2a") {
            return (
                oklch::seed_for_appearance(default.seed(), default.s, self.appearance),
                default.s,
            );
        }
        let (seed, s) = oklch::project_stored(Oklch::from_hsla(raw));
        (oklch::seed_for_appearance(seed, s, self.appearance), s)
    }

    /// A short ring of presets as space themes, in order. Index 0 is the
    /// default (Midnight).
    pub fn preset_ring() -> Vec<SpaceTheme> {
        [
            "Midnight", "Deep Sea", "Pine", "Merlot", "Slate", "Linen",
        ]
        .iter()
        .filter_map(|name| PRESETS.iter().find(|preset| preset.name == *name))
        .map(ThemePreset::space_theme)
        .collect()
    }

    /// The **Linen** light preset: warm paper, light ink.
    pub fn preset_sand() -> Self {
        PRESETS
            .iter()
            .find(|preset| preset.name == "Linen")
            .expect("Linen preset exists")
            .space_theme()
    }

    /// The next preset after `self` in [`preset_ring`], matched by approximate
    /// seed equality. A theme that matches no preset (a custom manifold pick)
    /// advances to the first non-default preset so alt-click always visibly
    /// changes something.
    pub fn next_preset(&self) -> SpaceTheme {
        let ring = Self::preset_ring();
        let current = ring.iter().position(|p| p.approx_eq(self));
        match current {
            Some(ix) => ring[(ix + 1) % ring.len()].clone(),
            None => ring[1].clone(),
        }
    }

    /// Cheap fuzzy equality for preset matching (primary seed + grain +
    /// appearance — the whole theme derives from those three). Also used by
    /// the theme picker to highlight the preset chip matching the active
    /// space.
    pub fn approx_eq(&self, other: &SpaceTheme) -> bool {
        if self.appearance != other.appearance || (self.grain - other.grain).abs() > 0.02 {
            return false;
        }
        match (self.seed_colors.first(), other.seed_colors.first()) {
            (Some(a), Some(b)) => {
                (a.h - b.h).abs() < 0.01 && (a.s - b.s).abs() < 0.02 && (a.l - b.l).abs() < 0.02
            }
            (None, None) => true,
            _ => false,
        }
    }
}

/// A curated manifold point. The stored form is still
/// `(seed hex, grain, appearance)` — `l`/`s`/`h_deg` are the manifold
/// coordinates the seed hex derives from, kept so the picker can restore the
/// exact dial positions without a lossy hex round trip.
#[derive(Clone, Copy, Debug)]
pub struct ThemePreset {
    pub name: &'static str,
    /// Seed lightness (the puck's depth position maps here).
    pub l: f32,
    /// Saturation dial value 0..=1.
    pub s: f32,
    /// OKLCH hue, degrees.
    pub h_deg: f32,
    /// Texture knob detent value (one of 0, 0.25, 0.5, 0.75, 1).
    pub grain: f32,
    pub appearance: Appearance,
}

impl ThemePreset {
    /// The constrained seed color.
    pub fn seed(&self) -> Oklch {
        oklch::constrain(self.l, self.s, self.h_deg)
    }

    /// The full stored theme this preset applies.
    pub fn space_theme(&self) -> SpaceTheme {
        SpaceTheme {
            seed_colors: vec![self.seed().to_hsla()],
            stop_offsets: Vec::new(),
            grain: self.grain,
            appearance: self.appearance,
        }
    }
}

/// The 12 presets, all on the manifold, shown as a 6×2 grid of gradient chips.
/// Index 0 is the default. The two neutrals (Graphite, Fog) are cool-tinted,
/// never grey-brown — that is what keeps them out of mud.
pub const PRESETS: [ThemePreset; 12] = [
    ThemePreset { name: "Midnight", l: 0.22, s: 0.70, h_deg: 288.0, grain: 0.00, appearance: Appearance::Dark },
    ThemePreset { name: "Deep Sea", l: 0.27, s: 0.90, h_deg: 235.0, grain: 0.25, appearance: Appearance::Dark },
    ThemePreset { name: "Pine", l: 0.28, s: 0.85, h_deg: 152.0, grain: 0.50, appearance: Appearance::Dark },
    ThemePreset { name: "Merlot", l: 0.26, s: 0.85, h_deg: 15.0, grain: 0.25, appearance: Appearance::Dark },
    ThemePreset { name: "Slate", l: 0.55, s: 0.80, h_deg: 265.0, grain: 0.25, appearance: Appearance::Dark },
    ThemePreset { name: "Mauve", l: 0.58, s: 0.80, h_deg: 335.0, grain: 0.25, appearance: Appearance::Dark },
    ThemePreset { name: "Sage", l: 0.62, s: 0.80, h_deg: 145.0, grain: 0.50, appearance: Appearance::Light },
    ThemePreset { name: "Clay", l: 0.62, s: 0.85, h_deg: 45.0, grain: 0.50, appearance: Appearance::Light },
    ThemePreset { name: "Linen", l: 0.90, s: 0.70, h_deg: 85.0, grain: 0.25, appearance: Appearance::Light },
    ThemePreset { name: "Shell", l: 0.87, s: 0.80, h_deg: 15.0, grain: 0.25, appearance: Appearance::Light },
    ThemePreset { name: "Graphite", l: 0.27, s: 0.28, h_deg: 265.0, grain: 0.25, appearance: Appearance::Dark },
    ThemePreset { name: "Fog", l: 0.89, s: 0.25, h_deg: 250.0, grain: 0.00, appearance: Appearance::Light },
];

/// Preset hues in degrees, deduplicated — the puck's hue snap set.
pub fn preset_snap_hues() -> Vec<f32> {
    let mut hues: Vec<f32> = Vec::new();
    for preset in &PRESETS {
        if !hues.iter().any(|h| (h - preset.h_deg).abs() < 0.5) {
            hues.push(preset.h_deg);
        }
    }
    hues
}

/// Even 0..=1 distribution for `n` stops: `[0.0]` for one, endpoints inclusive
/// otherwise (`[0, 0.5, 1]` for three).
pub fn even_offsets(n: usize) -> Vec<f32> {
    if n <= 1 {
        return vec![0.0];
    }
    (0..n).map(|i| i as f32 / (n - 1) as f32).collect()
}

/// Spacing scale, in logical pixels. Use these instead of ad-hoc px() calls.
#[derive(Clone, Copy, Debug)]
pub struct SpacingScale {
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub xl: Pixels,
}

impl Default for SpacingScale {
    fn default() -> Self {
        Self {
            xs: px(2.0),
            sm: px(4.0),
            md: px(8.0),
            lg: px(12.0),
            xl: px(16.0),
        }
    }
}

/// Corner-radius scale. `full` is a "pill" radius.
#[derive(Clone, Copy, Debug)]
pub struct RadiusScale {
    pub xs: Pixels,
    pub sm: Pixels,
    pub md: Pixels,
    pub lg: Pixels,
    pub full: Pixels,
}

impl Default for RadiusScale {
    fn default() -> Self {
        Self {
            xs: px(3.0),
            sm: px(4.0),
            md: px(6.0),
            lg: px(8.0),
            full: px(999.0),
        }
    }
}

/// Type scale for the chrome's text hierarchy.
#[derive(Clone, Copy, Debug)]
pub struct TypeScale {
    /// Sidebar tab-row title.
    pub sidebar_row: Pixels,
    /// Muted ALL-CAPS-ish section headers ("PINNED", "TODAY").
    pub section_header: Pixels,
    /// The space name in the sidebar header — the sidebar's strongest identity
    /// element, set clearly above tab-row size.
    pub space_title: Pixels,
    /// The stealth URL pill in the sidebar header.
    pub url_text: Pixels,
    /// Command-palette input line.
    pub palette_input: Pixels,
    /// Monospace code (the boost editor CSS field).
    pub code_text: Pixels,
    /// The empty-state greeting — the only chrome text above 14px.
    pub greeting: Pixels,
}

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            sidebar_row: px(12.0),
            section_header: px(10.0),
            space_title: px(13.0),
            url_text: px(11.0),
            palette_input: px(14.0),
            code_text: px(12.0),
            greeting: px(20.0),
        }
    }
}

/// Empty-state ("Landing") glass has exactly two intensities — the color IS
/// `frame_base`, only the strength varies, so these are f32 alphas not tokens.
pub const FROST_REST: f32 = 0.55;
/// Reached as the palette query grows (typing sharpens the glass).
pub const FROST_FOCUS: f32 = 0.72;

/// Fixed chrome metrics shared by rendering and content-bounds reporting
/// (frame.rs draws with these; state.rs `report_content_bounds` mirrors them
/// — keep the two in sync).
#[derive(Clone, Copy, Debug)]
pub struct FrameMetrics {
    /// The top bar over the viewport: nav cluster / centered URL / site
    /// controls. Doubles as the content island's top inset.
    pub top_bar_height: Pixels,
    pub edge_padding: Pixels,
    pub island_radius: Pixels,
    pub sidebar_row_height: Pixels,
}

impl Default for FrameMetrics {
    fn default() -> Self {
        Self {
            top_bar_height: px(36.0),
            edge_padding: px(8.0),
            island_radius: px(10.0),
            sidebar_row_height: px(28.0),
        }
    }
}

/// Fully-resolved design tokens. Everything the UI paints comes from here.
///
/// Cheap to clone; resolve once per space (or on slider change) and cache in
/// window state.
#[derive(Clone, Debug)]
pub struct Theme {
    pub appearance: Appearance,

    // --- Frame surfaces -----------------------------------------------------
    /// Derived gradient stops, top to bottom (>= 1). One entry = solid frame.
    /// Sorted by [`Theme::frame_offsets`] so the vertical sweep is monotonic.
    pub frame_stops: Vec<Hsla>,
    /// Position of each `frame_stops` entry along the sweep (0 = top, 1 =
    /// bottom), parallel and ascending. Drives per-segment heights in
    /// [`Theme::sidebar_segments`].
    pub frame_offsets: Vec<f32>,
    /// Representative solid frame color (blend of the stops). Use where a
    /// single Hsla is required: the island corner ring, edge strips against
    /// a solid frame, fallbacks.
    pub frame_base: Hsla,
    /// Top strip over the content area (== the top of the gradient).
    pub top_bar_bg: Hsla,
    /// The URL strip when it reads as the TOP OF THE VIEWPORT: a neutral
    /// page-top color, not a frame color: white in light, a typical dark-page
    /// tone in dark.
    pub viewport_top_bg: Hsla,
    /// Bottom/right edge strips (== the bottom of the gradient).
    pub edge_bg: Hsla,
    /// RESOLVED noise-overlay strength for `components::grain_overlay` (which
    /// multiplies it by its 0.30 legacy max): already through the perceptual
    /// ramp — `(0.13/0.30)·g^1.4` — NOT the stored detent `g` (that lives in
    /// [`SpaceTheme::grain`]). See [`GRAIN_LAYER_MAX`].
    pub grain: f32,

    // --- Panels & inputs ----------------------------------------------------
    /// Command-palette panel.
    pub palette_bg: Hsla,
    /// Quiet inline inputs and the stealth URL pill.
    pub input_bg: Hsla,
    pub url_pill_bg: Hsla,

    // --- Interaction overlays (translucent, luminance-picked) ---------------
    pub surface_hover: Hsla,
    pub surface_active: Hsla,

    // --- Text ramp ----------------------------------------------------------
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub text_disabled: Hsla,

    // --- Lines, depth, accent ------------------------------------------------
    pub border: Hsla,
    pub border_strong: Hsla,
    /// Full-window scrim behind the palette.
    pub overlay: Hsla,
    /// Base shadow tint (island + palette shadows derive from it).
    pub shadow_color: Hsla,
    /// The space's identity color, normalized for legibility (focus rings,
    /// selection tint, active-space dot).
    pub accent: Hsla,
    /// Hover state of an accent-FILLED control (the Save button): a filled
    /// control needs a brighter accent, not a translucent ink overlay, to avoid
    /// dissolving on hover.
    pub accent_hover: Hsla,
    /// A lightened, saturation-floored accent for ghost slots and soft
    /// identity marks where full accent would be too loud.
    pub accent_soft: Hsla,
    /// Legible label ink to sit ON `accent` (Save button, filled chips):
    /// near-black on a light accent, near-white on a dark one.
    pub on_accent: Hsla,
    /// Notification badge fill — red stays red in both appearances (a
    /// cross-platform signal, not a theme surface).
    pub badge_bg: Hsla,
    /// Badge text (white).
    pub badge_text: Hsla,
    /// Empty-state ("Landing") tile surface: frame-colored 55% backing so tiles
    /// stay legible against a busy desktop showing through the glass.
    pub tile_bg: Hsla,

    // --- Scales ---------------------------------------------------------------
    pub space: SpacingScale,
    pub radius: RadiusScale,
    pub text: TypeScale,
    pub metrics: FrameMetrics,
}

impl Default for Theme {
    fn default() -> Self {
        Self::default_dark()
    }
}

impl Theme {
    /// The default look: Midnight (velvet indigo, no grain, dark ink).
    pub fn default_dark() -> Self {
        Self::resolve(&SpaceTheme::default_dark())
    }

    /// Derive the full token set from a space's stored theme: manifold
    /// projection, fixed 3-stop gradient, OKLCH accent, perceptual grain ramp.
    pub fn resolve(input: &SpaceTheme) -> Self {
        let dark = input.appearance.is_dark();

        // 1) Stored seed -> constrained manifold seed (+ recovered dial `s`),
        //    already re-projected across the appearance bands — then the
        //    whole 3-stop frame gradient derives from it. The constraint
        //    curve replaced the old HSL "frame band" clamp: every reachable
        //    seed is already a livable surface.
        let (seed, s) = input.manifold_seed();
        let stops = oklch::derive_stops(seed, s);
        let frame_stops: Vec<Hsla> = stops.iter().map(|stop| stop.to_hsla()).collect();
        let frame_offsets = oklch::STOP_OFFSETS.to_vec();
        // The mid stop IS the representative color (it dominates the
        // sidebar's optical center) — no blending.
        let frame_base = frame_stops[1];

        // 2) Interaction overlays: white on dark surfaces, black on light —
        //    translucent so they sit on either solid or gradient.
        let (hover, active, input_a, border_a, border_strong_a) = if dark {
            (0.06, 0.14, 0.08, 0.10, 0.18)
        } else {
            (0.05, 0.09, 0.06, 0.08, 0.14)
        };
        let ink = if dark { white() } else { black() };

        // 3) Contrast-aware text ramp against the resolved frame base.
        let (text_primary, text_secondary, text_muted, text_disabled) = if dark {
            (
                hsla(0.0, 0.0, 0.95, 1.0),
                hsla(0.0, 0.0, 0.78, 1.0),
                hsla(0.0, 0.0, 0.55, 1.0),
                hsla(0.0, 0.0, 0.40, 1.0),
            )
        } else {
            (
                hsla(0.0, 0.0, 0.10, 1.0),
                hsla(0.0, 0.0, 0.28, 1.0),
                hsla(0.0, 0.0, 0.45, 1.0),
                hsla(0.0, 0.0, 0.62, 1.0),
            )
        };

        // 4) Panels: the palette keeps the frame's hue but flattens toward a
        //    calm near-neutral.
        let palette_bg = if dark {
            hsla(frame_base.h, frame_base.s * 0.78, 0.13, 1.0)
        } else {
            hsla(frame_base.h, frame_base.s * 0.35, 0.97, 1.0)
        };

        // 5) Accent: the seed's hue lifted into a legible band with a floored
        //    chroma boost (oklch::accent).
        let accent = oklch::accent(seed, dark).to_hsla();
        // Soft accent: floor saturation, lift lightness — for ghost slots and
        // low-emphasis identity marks (review #3 P1-4).
        let accent_soft = hsla(
            accent.h,
            accent.s.max(0.45),
            (accent.l + 0.10).min(0.72),
            1.0,
        );
        // Ink that sits ON the accent: pick by the accent's own luminance so
        // the Save label / filled chips stay legible on any space color.
        let on_accent = if relative_luminance(accent) > 0.5 {
            hsla(0.0, 0.0, 0.10, 1.0)
        } else {
            hsla(0.0, 0.0, 0.97, 1.0)
        };

        Self {
            appearance: input.appearance,
            top_bar_bg: frame_stops[0],
            viewport_top_bg: if input.appearance == Appearance::Light {
                hsla(0.0, 0.0, 1.0, 1.0)
            } else {
                hsla(0.0, 0.0, 0.125, 1.0)
            },
            edge_bg: *frame_stops.last().expect("non-empty"),
            frame_stops,
            frame_offsets,
            frame_base,
            grain: resolved_grain(input.grain),
            palette_bg,
            input_bg: ink.alpha(input_a),
            url_pill_bg: ink.alpha(input_a),
            surface_hover: ink.alpha(hover),
            surface_active: ink.alpha(active),
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            border: ink.alpha(border_a),
            border_strong: ink.alpha(border_strong_a),
            overlay: black().alpha(if dark { 0.45 } else { 0.25 }),
            shadow_color: black().alpha(if dark { 0.40 } else { 0.22 }),
            accent,
            accent_hover: hsla(accent.h, accent.s, (accent.l + 0.06).min(0.8), 1.0),
            accent_soft,
            on_accent,
            // Landing tiles sit on glass, not the frame — back input_bg with the
            // frame color first so they don't vanish against a busy desktop.
            tile_bg: hsla(
                frame_base.h,
                frame_base.s,
                if dark { 0.20 } else { 0.90 },
                0.55,
            ),
            // Badge red — fixed across appearances (hsla(4/360, 0.72, 0.50)).
            badge_bg: hsla(4.0 / 360.0, 0.72, 0.50, 1.0),
            badge_text: hsla(0.0, 0.0, 1.0, 1.0),
            space: SpacingScale::default(),
            radius: RadiusScale::default(),
            text: TypeScale::default(),
            metrics: FrameMetrics::default(),
        }
    }

    /// True when the frame has more than one stop, so one solid color cannot
    /// paint it.
    pub fn has_gradient(&self) -> bool {
        self.frame_stops.len() > 1
    }

    /// Blend two resolved themes for the space-switch color travel: the
    /// surface colors, accent, and grain interpolate from `from` to `to` on the
    /// slide's eased `t`; geometry, text ramp, and near-neutral line tokens snap
    /// to `to` (lerping near-neutral ink shimmers text). Hue takes the shortest
    /// arc so a red→violet switch sweeps through magenta, never through green.
    pub fn lerp(from: &Theme, to: &Theme, t: f32) -> Theme {
        let mut out = to.clone();
        let n = to.frame_stops.len();
        out.frame_stops = (0..n)
            .map(|i| {
                let frac = if n <= 1 {
                    0.0
                } else {
                    i as f32 / (n - 1) as f32
                };
                lerp_hsla(sample_stops(&from.frame_stops, frac), to.frame_stops[i], t)
            })
            .collect();
        out.frame_base = lerp_hsla(from.frame_base, to.frame_base, t);
        out.top_bar_bg = lerp_hsla(from.top_bar_bg, to.top_bar_bg, t);
        out.viewport_top_bg = lerp_hsla(from.viewport_top_bg, to.viewport_top_bg, t);
        out.edge_bg = lerp_hsla(from.edge_bg, to.edge_bg, t);
        out.accent = lerp_hsla(from.accent, to.accent, t);
        out.accent_soft = lerp_hsla(from.accent_soft, to.accent_soft, t);
        out.grain = from.grain + (to.grain - from.grain) * t;
        // Keep the Save-button label legible against the traveling accent.
        out.on_accent = if relative_luminance(out.accent) > 0.5 {
            hsla(0.0, 0.0, 0.10, 1.0)
        } else {
            hsla(0.0, 0.0, 0.97, 1.0)
        };
        out
    }

    /// A single-`Background` approximation of the frame surface: solid for
    /// one stop, a 2-stop top-to-bottom gradient otherwise. Exact for <= 2
    /// seeds; for 3-4 seeds prefer [`Theme::sidebar_segments`]. NOTE: this
    /// spans whatever element it fills — frame REGIONS must instead slice
    /// the window-space gradient ([`Theme::frame_fill_band`] /
    /// [`Theme::frame_fill_stack`]) or they seam against their neighbors.
    pub fn frame_background(&self) -> Background {
        match self.frame_stops.as_slice() {
            [only] => (*only).into(),
            stops => linear_gradient(
                180.0,
                linear_color_stop(stops[0], 0.0),
                linear_color_stop(*stops.last().expect("non-empty"), 1.0),
            ),
        }
    }

    /// EXACT multi-stop vertical gradient as stacked 2-stop segments, each
    /// paired with a flex weight so callers size them by the gap between
    /// consecutive stops (honoring dragged stop positions, not just even
    /// spacing).
    ///
    /// GPUI's `Background` carries at most two color stops, so an N-seed
    /// gradient renders as N-1 children (`flex_col`), segment i filling
    /// seed[i] -> seed[i+1] with weight `offset[i+1] - offset[i]`. Returns one
    /// full-weight solid entry for a single stop.
    pub fn sidebar_segments(&self) -> Vec<(Background, f32)> {
        if self.frame_stops.len() < 2 {
            return vec![(self.frame_base.into(), 1.0)];
        }
        self.frame_stops
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let weight = (self.frame_offsets[i + 1] - self.frame_offsets[i]).max(0.0001);
                (
                    linear_gradient(
                        180.0,
                        linear_color_stop(pair[0], 0.0),
                        linear_color_stop(pair[1], 1.0),
                    ),
                    weight,
                )
            })
            .collect()
    }

    // --- Window-space frame fill (seamless region slicing) -------------------
    //
    // The web-content island is a transparent HOLE in the GPUI layer, so the
    // frame cannot be one full-window gradient div — it is painted as
    // separate regions (sidebar column, top gutter, edge strips, island
    // corners). Each region therefore slices the SAME window-space vertical
    // gradient to its own bounds: the color any region paints at a window-y
    // is identical, so shared boundaries have no seams.
    //
    // The window-space gradient: `frame_stops` laid vertically with the first
    // stop at the window top and the last at the bottom
    // ([`Theme::window_offsets`], the same normalization the flex weights in
    // [`Theme::sidebar_segments`] imply, so a full-height stack of those
    // renders exactly this gradient).
    //
    // Slices are exact by RE-PARAMETERIZATION, not color sampling: a slice
    // keeps the original stop colors and moves the stop PERCENTAGES
    // (possibly outside 0..=1 — the renderer supports that: gpui_wgpu
    // shaders.wgsl `gradient_color` resolves `(t - p0) / (p1 - p0)` and only
    // then clamps), so the GPU interpolates the identical math a full-height
    // gradient would, in the identical color space.

    /// Normalized window-space stop positions: `frame_offsets` rescaled so
    /// the first stop sits at the window top (0) and the last at the bottom
    /// (1), ascending. Falls back to an even spread when offsets are
    /// missing/degenerate.
    fn window_offsets(&self) -> Vec<f32> {
        let n = self.frame_stops.len();
        if self.frame_offsets.len() != n || n < 2 {
            return even_offsets(n.max(1));
        }
        let first = self.frame_offsets[0];
        let span = self.frame_offsets[n - 1] - first;
        if span <= f32::EPSILON {
            return even_offsets(n);
        }
        self.frame_offsets
            .iter()
            .map(|offset| ((offset - first) / span).clamp(0.0, 1.0))
            .collect()
    }

    /// The window-space frame color at vertical fraction `t` (0 = window
    /// top, 1 = bottom). Interpolates component-wise in non-linear sRGB —
    /// the same mix the renderer applies between gradient stops (gpui_wgpu
    /// shaders.wgsl, sRGB color space) — so a solid sampled here sits
    /// seamlessly beside a gradient-filled region. For surfaces that can
    /// only carry one color (the island's corner ring).
    pub fn frame_color_at(&self, t: f32) -> Hsla {
        if self.frame_stops.len() < 2 {
            return self.frame_base;
        }
        let offsets = self.window_offsets();
        let t = if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let i = segment_index(&offsets, t);
        let span = offsets[i + 1] - offsets[i];
        let u = if span <= f32::EPSILON {
            1.0
        } else {
            ((t - offsets[i]) / span).clamp(0.0, 1.0)
        };
        mix_srgb(self.frame_stops[i], self.frame_stops[i + 1], u)
    }

    /// A single-`Background` slice of the window-space frame gradient for a
    /// thin horizontal band spanning window-ys `[y0, y1]` (the 8px top and
    /// bottom frame strips). Solid themes return `frame_base` — bit-exact
    /// with the old per-region solids. Gradient themes get the containing
    /// segment's stop colors with re-parameterized percentages, which is
    /// EXACT wherever the band lies inside one gradient segment — always
    /// true for 2-stop themes, and true for multi-stop themes unless a
    /// dragged stop lands INSIDE the band (i.e. within the strip's ~8px of
    /// the window edge); the residual there is a clamped tail bounded by
    /// the band height, and the band's boundary against the segment it
    /// samples stays exact. Use [`Theme::frame_fill_stack`] for tall
    /// regions, which is exact for any stop count.
    pub fn frame_fill_band(&self, y0: Pixels, y1: Pixels, window_height: Pixels) -> Background {
        if !self.has_gradient() {
            return self.frame_base.into();
        }
        let height = f32::from(window_height).max(1.0);
        let t0 = (f32::from(y0) / height).clamp(0.0, 1.0);
        let t1 = (f32::from(y1) / height).clamp(0.0, 1.0);
        if t1 - t0 <= f32::EPSILON {
            return self.frame_color_at(t0).into();
        }
        self.slice_background(t0, t1, &self.window_offsets())
    }

    /// The window-space frame gradient sliced to the horizontal band `[y0,
    /// y1]`, as (fill, flex weight) entries to stack top-to-bottom. The band
    /// splits at every interior gradient stop, so the composition is EXACT for
    /// any stop count: at any window-y this stack and any other region's slice
    /// resolve the identical color, the invariant that makes separately-painted
    /// frame regions read as one surface. One full-weight solid entry for a
    /// solid theme.
    pub fn frame_fill_stack(
        &self,
        y0: Pixels,
        y1: Pixels,
        window_height: Pixels,
    ) -> Vec<(Background, f32)> {
        if !self.has_gradient() {
            return vec![(self.frame_base.into(), 1.0)];
        }
        let height = f32::from(window_height).max(1.0);
        let t0 = (f32::from(y0) / height).clamp(0.0, 1.0);
        let t1 = (f32::from(y1) / height).clamp(0.0, 1.0);
        let band = t1 - t0;
        if band <= f32::EPSILON {
            return vec![(self.frame_color_at(t0).into(), 1.0)];
        }
        let offsets = self.window_offsets();
        let mut cuts = vec![t0];
        cuts.extend(offsets.iter().copied().filter(|&o| o > t0 && o < t1));
        cuts.push(t1);
        let slices: Vec<(Background, f32)> = cuts
            .windows(2)
            .filter(|pair| pair[1] - pair[0] > f32::EPSILON)
            .map(|pair| {
                (
                    self.slice_background(pair[0], pair[1], &offsets),
                    (pair[1] - pair[0]) / band,
                )
            })
            .collect();
        if slices.is_empty() {
            return vec![(self.frame_color_at(t0).into(), 1.0)];
        }
        slices
    }

    /// The re-parameterized 2-stop slice for a piece `[a, b]` (window
    /// fractions) lying within one gradient segment: the segment's own stop
    /// colors, with percentages placed so the renderer's
    /// `(t - p0) / (p1 - p0)` resolves to the segment-local fraction the
    /// full window gradient would use at the same y. Percentages may fall
    /// outside 0..=1; the shader clamps the RESOLVED fraction, which is the
    /// CSS behavior past the end stops. Split from
    /// [`Theme::slice_background`] so tests can evaluate the math without
    /// reaching into `gpui::Background`'s private fields.
    fn slice_stops(&self, a: f32, b: f32, offsets: &[f32]) -> [(Hsla, f32); 2] {
        let i = segment_index(offsets, (a + b) * 0.5);
        let segment_span = offsets[i + 1] - offsets[i];
        if segment_span <= f32::EPSILON {
            // Degenerate (coincident stops): constant color.
            return [
                (self.frame_stops[i + 1], 0.0),
                (self.frame_stops[i + 1], 1.0),
            ];
        }
        let piece = b - a;
        [
            (self.frame_stops[i], (offsets[i] - a) / piece),
            (self.frame_stops[i + 1], (offsets[i + 1] - a) / piece),
        ]
    }

    fn slice_background(&self, a: f32, b: f32, offsets: &[f32]) -> Background {
        let [(color0, p0), (color1, p1)] = self.slice_stops(a, b, offsets);
        linear_gradient(
            180.0,
            linear_color_stop(color0, p0),
            linear_color_stop(color1, p1),
        )
    }

    pub fn island_shadow(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: self.shadow_color.alpha(self.shadow_color.a * 0.35),
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(40.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: self.shadow_color,
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(22.0),
                spread_radius: px(0.0),
                inset: false,
            },
            BoxShadow {
                color: self.shadow_color.alpha(self.shadow_color.a * 0.5),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(3.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }

    /// Elevation for floating panels (command palette, menus).
    pub fn panel_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: self.shadow_color,
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(32.0),
            spread_radius: px(-4.0),
            inset: false,
        }]
    }
}

// --- Derivation helpers ------------------------------------------------------

/// Max effective grain: layer opacity 0.13 × the texture's ~0.85 per-pixel
/// alpha peak ≈ 0.11 — soft film grain, "paper, never static".
pub const GRAIN_LAYER_MAX: f32 = 0.13;

/// Mirrors `components::GRAIN_MAX_OPACITY` (the multiplier `grain_overlay`
/// applies to [`Theme::grain`]). components.rs is owned by another workstream
/// right now, so [`resolved_grain`] pre-divides by this instead of changing
/// that constant; when that module reopens, fold [`GRAIN_LAYER_MAX`] into it
/// and make [`Theme::grain`] the layer opacity directly.
const COMPONENTS_GRAIN_SCALE: f32 = 0.30;

/// The perceptual grain ramp: layer opacity = `0.13 · g^1.4`,
/// expressed in `grain_overlay`'s `grain × 0.30` units. The exponent spreads
/// the visible change across all detents instead of cramming it into the
/// first quarter; the ceiling drop (0.30 → 0.13) turns the old "way too
/// strong" grain into paper.
fn resolved_grain(g: f32) -> f32 {
    (GRAIN_LAYER_MAX / COMPONENTS_GRAIN_SCALE) * g.clamp(0.0, 1.0).powf(1.4)
}

/// WCAG-ish relative luminance of an HSL color (0 = black, 1 = white).
/// Exposed for host-side contrast checks (e.g. picking icon tint over a
/// user-chosen accent).
pub fn relative_luminance(color: Hsla) -> f32 {
    let (r, g, b) = hsl_to_rgb(color.h, color.s, color.l);
    fn linearize(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linearize(r) + 0.7152 * linearize(g) + 0.0722 * linearize(b)
}

/// Interpolate two colors for the space-switch travel. Hue takes the shortest
/// arc around the wheel; saturation/lightness/alpha are linear.
pub fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let mut dh = b.h - a.h;
    if dh > 0.5 {
        dh -= 1.0;
    } else if dh < -0.5 {
        dh += 1.0;
    }
    Hsla {
        h: (a.h + dh * t).rem_euclid(1.0),
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// Index `i` of the gradient segment `[offsets[i], offsets[i + 1]]`
/// containing window fraction `t` (ties resolve to the later segment;
/// out-of-range clamps to the end segments). `offsets` is ascending with at
/// least two entries.
fn segment_index(offsets: &[f32], t: f32) -> usize {
    match offsets.iter().rposition(|&offset| offset <= t) {
        Some(i) => i.min(offsets.len() - 2),
        None => 0,
    }
}

/// Component-wise mix in non-linear sRGB — the renderer's gradient
/// interpolation (sRGB color space) — so CPU samples of the frame gradient
/// match GPU-painted gradient neighbors. Endpoints return the stop exactly
/// (no RGB round-trip).
fn mix_srgb(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let (ar, ag, ab) = hsl_to_rgb(a.h, a.s, a.l);
    let (br, bg, bb) = hsl_to_rgb(b.h, b.s, b.l);
    let mix = |x: f32, y: f32| x + (y - x) * t;
    let (h, s, l) = rgb_to_hsl(mix(ar, br), mix(ag, bg), mix(ab, bb));
    Hsla {
        h,
        s,
        l,
        a: mix(a.a, b.a),
    }
}

/// Sample a gradient-stop list at `frac` (0..=1) with linear interpolation, so
/// two stop-lists of different lengths can be blended by resampling the shorter
/// one against the target's stop count.
fn sample_stops(stops: &[Hsla], frac: f32) -> Hsla {
    match stops {
        [] => gpui::hsla(0.0, 0.0, 0.0, 1.0),
        [only] => *only,
        _ => {
            let x = frac.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = x.floor() as usize;
            let j = (i + 1).min(stops.len() - 1);
            lerp_hsla(stops[i], stops[j], x - i as f32)
        }
    }
}

/// Ink colors for the URL strip, chosen to CONTRAST the strip's actual
/// background — which is the page's theme-color, not the space ink. Without
/// this a light page (Google, Wikipedia, most of the web) paints white glyphs
/// and white text on a near-white strip.
#[derive(Clone, Copy)]
pub struct StripInk {
    /// Nav glyphs + the URL text on hover (primary).
    pub text: Hsla,
    /// The stealth URL text at rest.
    pub muted: Hsla,
    /// Hover fill behind strip controls.
    pub hover_fill: Hsla,
    /// Pressed / held fill behind strip controls (deeper than hover).
    pub active_fill: Hsla,
    /// The strip's bottom hairline.
    pub border: Hsla,
}

impl Theme {
    /// Resolve strip ink from the strip's background. Light bg -> black-based
    /// ink; dark bg -> the space's default (white-based) tokens.
    pub fn strip_ink(&self, bg: Hsla) -> StripInk {
        if relative_luminance(bg) > 0.5 {
            StripInk {
                text: gpui::hsla(0.0, 0.0, 0.28, 1.0),
                muted: gpui::hsla(0.0, 0.0, 0.45, 1.0),
                hover_fill: gpui::hsla(0.0, 0.0, 0.0, 0.05),
                active_fill: gpui::hsla(0.0, 0.0, 0.0, 0.09),
                border: gpui::hsla(0.0, 0.0, 0.0, 0.08),
            }
        } else {
            StripInk {
                text: self.text_secondary,
                muted: self.text_muted,
                hover_fill: self.surface_hover,
                active_fill: self.surface_active,
                border: self.border,
            }
        }
    }
}

/// Decode a packed `0xRRGGBBAA` seed color (as pushed over FFI) into an
/// [`Hsla`]. `0` is the "unset" sentinel and yields `None` so the caller drops
/// it (an all-zero word is transparent black, never a real seed).
pub fn hsla_from_rgba_u32(rgba: u32) -> Option<Hsla> {
    if rgba == 0 {
        return None;
    }
    let r = ((rgba >> 24) & 0xFF) as f32 / 255.0;
    let g = ((rgba >> 16) & 0xFF) as f32 / 255.0;
    let b = ((rgba >> 8) & 0xFF) as f32 / 255.0;
    let a = (rgba & 0xFF) as f32 / 255.0;
    let (h, s, l) = rgb_to_hsl(r, g, b);
    Some(Hsla { h, s, l, a })
}

/// Encode an [`Hsla`] as a `"#rrggbb"` string (alpha dropped) for the
/// `space_theme_changed` event payload the host persists.
pub fn hsla_to_rgb_hex(color: Hsla) -> String {
    let (r, g, b) = hsl_to_rgb(color.h, color.s, color.l);
    let to_byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", to_byte(r), to_byte(g), to_byte(b))
}

/// RGB (0..=1) -> HSL (0..=1). Inverse of [`hsl_to_rgb`]. `pub(crate)` for
/// the OKLCH module's `Oklch <-> Hsla` conversions.
pub(crate) fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l); // achromatic
    }
    let d = max - min;
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h /= 6.0;
    (h, s, l)
}

pub(crate) fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    fn hue_to_rgb(p: f32, q: f32, mut t: f32) -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    }
    (
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    )
}

fn white() -> Hsla {
    hsla(0.0, 0.0, 1.0, 1.0)
}

fn black() -> Hsla {
    hsla(0.0, 0.0, 0.0, 1.0)
}

trait HslaExt {
    fn alpha(self, a: f32) -> Hsla;
}

impl HslaExt for Hsla {
    fn alpha(mut self, a: f32) -> Hsla {
        self.a = a.clamp(0.0, 1.0);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_hexish(color: Hsla, expected: &str) {
        let got = hsla_to_rgb_hex(color);
        let bytes = |s: &str| -> [i16; 3] {
            let s = s.trim_start_matches('#');
            [0, 2, 4].map(|i| i16::from_str_radix(&s[i..i + 2], 16).unwrap())
        };
        let (a, b) = (bytes(&got), bytes(expected));
        assert!(
            (0..3).all(|i| (a[i] - b[i]).abs() <= 1),
            "{got} != {expected}"
        );
    }

    /// §4: the default theme is Midnight — seed `#1a1535`, derived stops
    /// `#21213f → #1a1535 → #140627`, accent `#a19be0`, fixed offsets.
    #[test]
    fn default_dark_is_midnight() {
        let theme = Theme::default_dark();
        assert_hexish(theme.frame_base, "#1a1535");
        assert_eq!(theme.frame_stops.len(), 3);
        assert_hexish(theme.frame_stops[0], "#21213f");
        assert_hexish(theme.frame_stops[2], "#140627");
        assert_eq!(theme.frame_offsets, vec![0.0, 0.55, 1.0]);
        assert_hexish(theme.accent, "#a19be0");
        assert_eq!(theme.grain, 0.0);
        // Ink/overlay recipe is unchanged by the color-system rewrite.
        assert_eq!(theme.surface_hover, hsla(0.0, 0.0, 1.0, 0.06));
        assert_eq!(theme.surface_active, hsla(0.0, 0.0, 1.0, 0.14));
        assert_eq!(theme.input_bg, hsla(0.0, 0.0, 1.0, 0.08));
        assert_eq!(theme.border, hsla(0.0, 0.0, 1.0, 0.10));
        assert_eq!(theme.text_primary, hsla(0.0, 0.0, 0.95, 1.0));
        assert_eq!(theme.overlay, hsla(0.0, 0.0, 0.0, 0.45));
        assert!(theme.has_gradient());
    }

    /// Every preset seed keeps its hex (±1/255).
    #[test]
    fn presets_keep_their_hexes() {
        let expected: [(&str, &str); 12] = [
            ("Midnight", "#1a1535"),
            ("Deep Sea", "#082a3b"),
            ("Pine", "#0c3119"),
            ("Merlot", "#3f1319"),
            ("Slate", "#617194"),
            ("Mauve", "#8d7086"),
            ("Sage", "#7b8c7a"),
            ("Clay", "#9c7f72"),
            ("Linen", "#e3ddd2"),
            ("Shell", "#e8cdce"),
            ("Graphite", "#202635"),
            ("Fog", "#d6dbe1"),
        ];
        assert_eq!(PRESETS.len(), expected.len());
        for (preset, (name, hex)) in PRESETS.iter().zip(expected) {
            assert_eq!(preset.name, name);
            assert_hexish(preset.seed().to_hsla(), hex);
            // Grain is always a knob detent.
            assert!([0.0, 0.25, 0.5, 0.75, 1.0]
                .iter()
                .any(|d| (preset.grain - d).abs() < 1e-6));
        }
        assert!(PRESETS.iter().any(|p| p.appearance == Appearance::Light));
        assert!(PRESETS.iter().any(|p| p.appearance == Appearance::Dark));
    }

    /// Preset themes are fixed points of the store->load projection: seed ->
    /// hex -> parse -> manifold -> hex is byte-stable.
    #[test]
    fn preset_round_trip_is_stable() {
        for preset in &PRESETS {
            let theme = preset.space_theme();
            let hex = hsla_to_rgb_hex(theme.seed_colors[0]);
            // Simulate the host round trip: parse the hex back to a seed.
            let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
            let parsed = hsla_from_rgba_u32((n << 8) | 0xFF).unwrap();
            let reloaded = SpaceTheme {
                seed_colors: vec![parsed],
                ..theme.clone()
            };
            let (seed, s) = reloaded.manifold_seed();
            assert_hexish(seed.to_hsla(), &hex);
            // The seed hex is byte-stable (above); the recovered dial value
            // wobbles with hex quantization of low-chroma seeds (±1/255 per
            // channel moves C by ~0.002, i.e. s by up to ~0.06 where the
            // budget is small).
            assert!((s - preset.s).abs() < 0.06, "{}: s {} != {}", preset.name, s, preset.s);
        }
    }

    /// §10: the old muddy default upgrades wholesale to Midnight.
    #[test]
    fn legacy_default_upgrades_to_midnight() {
        let legacy = SpaceTheme {
            seed_colors: vec![hsla(255.0 / 360.0, 0.18, 0.14, 1.0)],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance: Appearance::Dark,
        };
        // The in-memory constant re-hexes as #201d2a under f32 rounding; the
        // host-stored bytes are #211d2a. Both must upgrade.
        assert_eq!(hsla_to_rgb_hex(legacy.seed_colors[0]), "#201d2a");
        let theme = Theme::resolve(&legacy);
        assert_hexish(theme.frame_base, "#1a1535");

        // The stored-bytes spelling (what the host actually pushes).
        let stored = hsla_from_rgba_u32(0x211d2aff).unwrap();
        assert_eq!(hsla_to_rgb_hex(stored), "#211d2a");
        let theme = Theme::resolve(&SpaceTheme {
            seed_colors: vec![stored],
            ..legacy
        });
        assert_hexish(theme.frame_base, "#1a1535");
    }

    /// §10: any legacy seed projects onto the manifold — chroma lands under
    /// the budget, hue preserved. A neon seed must not produce a neon frame.
    #[test]
    fn legacy_seeds_project_onto_the_manifold() {
        let neon = SpaceTheme {
            seed_colors: vec![hsla(0.33, 1.0, 0.5, 1.0)],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance: Appearance::Dark,
        };
        let (seed, s) = neon.manifold_seed();
        assert!(seed.c <= oklch::c_max(seed.l, seed.h_deg) + 1e-5);
        assert!((s - 1.0).abs() < 1e-5, "hot seed pegs the dial");
        let raw = Oklch::from_hsla(neon.seed_colors[0]);
        assert!((seed.h_deg - raw.h_deg).abs() < 1e-3, "hue preserved");
    }

    /// A dark seed under Light appearance re-projects across the bands
    /// (Midnight -> periwinkle paper), and light appearance flips the ink.
    #[test]
    fn light_appearance_reprojects_and_flips_ink() {
        let mut midnight = SpaceTheme::default_dark();
        midnight.appearance = Appearance::Light;
        let theme = Theme::resolve(&midnight);
        assert_hexish(theme.frame_base, "#dad9ef");
        assert_hexish(theme.frame_stops[0], "#e4e6fa");
        assert_hexish(theme.frame_stops[2], "#cec7de");
        assert!(relative_luminance(theme.frame_base) > 0.5);
        // Overlays become black-based; text ink darkens.
        assert_eq!(theme.surface_hover.l, 0.0);
        assert!(theme.text_primary.l < 0.5);

        // A native light preset resolves light without any re-projection.
        let linen = Theme::resolve(&SpaceTheme::preset_sand());
        assert!(relative_luminance(linen.frame_base) > 0.5);
    }

    /// §8: the grain ramp — resolved layer opacity is 0.13·g^1.4 (expressed
    /// in components' grain×0.30 units), max effective ~0.11.
    #[test]
    fn grain_ramp_is_perceptual() {
        let layer = |g: f32| {
            let mut theme = SpaceTheme::default_dark();
            theme.grain = g;
            Theme::resolve(&theme).grain * 0.30
        };
        assert_eq!(layer(0.0), 0.0);
        assert!((layer(0.25) - 0.019).abs() < 0.001);
        assert!((layer(0.50) - 0.049).abs() < 0.001);
        assert!((layer(0.75) - 0.087).abs() < 0.001);
        assert!((layer(1.00) - 0.130).abs() < 0.001);
        // Effective (× the texture's 0.85 alpha peak) stays ≤ 0.11.
        assert!(layer(1.0) * 0.85 <= 0.111);
    }

    #[test]
    fn preset_ring_cycles_the_spec_order() {
        let ring = SpaceTheme::preset_ring();
        assert_eq!(ring.len(), 6);
        assert!(ring[0].approx_eq(&SpaceTheme::default_dark()));
        // Ring advances and wraps.
        let next = SpaceTheme::default_dark().next_preset();
        assert!(next.approx_eq(&ring[1]));
        assert!(ring[5].next_preset().approx_eq(&ring[0]));
        // A custom theme advances to the first non-default preset.
        let custom = SpaceTheme {
            seed_colors: vec![oklch::constrain(0.3, 0.5, 200.0).to_hsla()],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance: Appearance::Dark,
        };
        assert!(custom.next_preset().approx_eq(&ring[1]));
    }

    /// Replicates the renderer's per-pixel gradient resolve for a slice
    /// (gpui_wgpu shaders.wgsl `gradient_color`, sRGB color space): local
    /// element fraction `u` -> stop re-parameterization -> clamp -> sRGB
    /// mix. Evaluating a slice here at a window-y must equal evaluating any
    /// OTHER region's slice at the same window-y.
    fn eval_slice(stops: &[(Hsla, f32); 2], u: f32) -> Hsla {
        let (c0, p0) = stops[0];
        let (c1, p1) = stops[1];
        let s = ((u - p0) / (p1 - p0)).clamp(0.0, 1.0);
        mix_srgb(c0, c1, s)
    }

    #[track_caller]
    fn assert_close(a: Hsla, b: Hsla) {
        assert!(
            (a.h - b.h).abs() < 1e-4
                && (a.s - b.s).abs() < 1e-4
                && (a.l - b.l).abs() < 1e-4
                && (a.a - b.a).abs() < 1e-4,
            "{a:?} != {b:?}"
        );
    }

    /// The seamless-frame invariant: two adjacent regions slicing the same
    /// window-space gradient resolve IDENTICAL colors at their shared
    /// boundary y — checked for the 8px edge strips against a full-height
    /// column, for a boundary inside a segment, and for a boundary exactly
    /// on the interior stop (now always at 0.55).
    #[test]
    fn adjacent_region_slices_agree_at_shared_boundaries() {
        let theme = Theme::default_dark(); // every theme is 3 stops now
        let offsets = theme.window_offsets();
        assert_eq!(offsets, vec![0.0, 0.55, 1.0]);
        let h = 900.0_f32;
        let edge = 8.0 / h;

        // Top gutter [0, edge] against the sidebar column's first segment
        // at y = edge (the gutter/sidebar boundary line).
        let gutter = theme.slice_stops(0.0, edge, &offsets);
        let first_segment = theme.slice_stops(offsets[0], offsets[1], &offsets);
        let at_boundary = eval_slice(&gutter, 1.0);
        assert_close(
            at_boundary,
            eval_slice(&first_segment, edge / (offsets[1] - offsets[0])),
        );
        assert_close(at_boundary, theme.frame_color_at(edge));

        // Bottom strip [1 - edge, 1] against the column's last segment.
        let bottom = theme.slice_stops(1.0 - edge, 1.0, &offsets);
        let last_segment = theme.slice_stops(offsets[1], offsets[2], &offsets);
        let at_boundary = eval_slice(&bottom, 0.0);
        assert_close(
            at_boundary,
            eval_slice(
                &last_segment,
                (1.0 - edge - offsets[1]) / (offsets[2] - offsets[1]),
            ),
        );
        assert_close(at_boundary, theme.frame_color_at(1.0 - edge));

        // A boundary INSIDE a segment: regions [0, 0.3] and [0.3, 0.5].
        let above = theme.slice_stops(0.0, 0.3, &offsets);
        let below = theme.slice_stops(0.3, 0.5, &offsets);
        assert_close(eval_slice(&above, 1.0), eval_slice(&below, 0.0));
        assert_close(eval_slice(&above, 1.0), theme.frame_color_at(0.3));

        // A boundary exactly ON the interior stop (0.55): both sides resolve
        // the stop color itself.
        let stack = theme.frame_fill_stack(px(0.3 * h), px(0.7 * h), px(h));
        assert_eq!(stack.len(), 2, "band crossing one stop splits in two");
        let above = theme.slice_stops(0.3, 0.55, &offsets);
        let below = theme.slice_stops(0.55, 0.7, &offsets);
        assert_close(eval_slice(&above, 1.0), theme.frame_stops[1]);
        assert_close(eval_slice(&below, 0.0), theme.frame_stops[1]);
    }

    /// The 1-stop machinery still slices to a solid (no producer emits solid
    /// themes anymore, but the window-slicing contract keeps covering it).
    #[test]
    fn solid_theme_slices_are_the_solid() {
        let mut theme = Theme::default_dark();
        theme.frame_stops = vec![theme.frame_base];
        theme.frame_offsets = vec![0.0];
        assert!(!theme.has_gradient());
        assert_eq!(
            theme
                .frame_fill_band(px(0.0), px(8.0), px(900.0))
                .as_solid(),
            Some(theme.frame_base)
        );
        let stack = theme.frame_fill_stack(px(0.0), px(900.0), px(900.0));
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].0.as_solid(), Some(theme.frame_base));
        assert_eq!(stack[0].1, 1.0);
        assert_eq!(theme.frame_color_at(0.37), theme.frame_base);
    }

    /// Full-band slice weights partition the band (they drive flex grow
    /// factors) around the fixed 0.55 interior stop.
    #[test]
    fn window_gradient_weights_partition() {
        let theme = Theme::default_dark();
        assert_close(theme.frame_color_at(0.0), theme.frame_stops[0]);
        assert_close(theme.frame_color_at(1.0), theme.frame_stops[2]);
        let stack = theme.frame_fill_stack(px(0.0), px(900.0), px(900.0));
        let total: f32 = stack.iter().map(|(_, weight)| weight).sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert_eq!(stack.len(), 2);
        assert!((stack[0].1 - 0.55).abs() < 1e-5);
        assert_eq!(theme.sidebar_segments().len(), 2);
    }
}
