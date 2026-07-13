//! Tangent's design-token system.
//!
//!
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

use gpui::{
    Background, BoxShadow, Hsla, Pixels, hsla, linear_color_stop, linear_gradient, point, px,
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
/// `seed_colors` holds 1–4 colors (extra entries are ignored, an empty vec
/// falls back to the default violet). `grain` is 0..=1 and controls the
/// opacity of the noise overlay (0 = clean, 1 = heavy film grain).
///
/// `stop_offsets` positions each seed along the gradient (0 = top/left, 1 =
/// bottom/right), parallel to `seed_colors`. It is **GPUI-local**: the FFI
/// surface is colors-only (see `space_theme_from_ffi`), so the host never
/// sends offsets and `stop_offsets` is preserved across host re-pushes in
/// `tangent_gpui_set_spaces`. An empty vec (the FFI default) means "evenly
/// spaced"; use [`SpaceTheme::offsets`] to read the resolved positions.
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
    /// Today's look: single deep-violet seed, no grain.
    pub fn default_dark() -> Self {
        Self {
            seed_colors: vec![hsla(255.0 / 360.0, 0.18, 0.14, 1.0)],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance: Appearance::Dark,
        }
    }

    pub fn preset_teal() -> Self {
        Self {
            seed_colors: vec![
                hsla(190.0 / 360.0, 0.55, 0.40, 1.0),
                hsla(170.0 / 360.0, 0.45, 0.30, 1.0),
            ],
            stop_offsets: Vec::new(),
            grain: 0.25,
            appearance: Appearance::Dark,
        }
    }

    pub fn preset_pink() -> Self {
        Self {
            seed_colors: vec![
                hsla(340.0 / 360.0, 0.70, 0.82, 1.0),
                hsla(15.0 / 360.0, 0.75, 0.80, 1.0),
            ],
            stop_offsets: Vec::new(),
            grain: 0.30,
            appearance: Appearance::Light,
        }
    }

    pub fn preset_purple() -> Self {
        Self {
            seed_colors: vec![
                hsla(262.0 / 360.0, 0.50, 0.30, 1.0),
                hsla(285.0 / 360.0, 0.45, 0.26, 1.0),
                hsla(230.0 / 360.0, 0.40, 0.22, 1.0),
            ],
            stop_offsets: Vec::new(),
            grain: 0.20,
            appearance: Appearance::Dark,
        }
    }

    pub fn preset_orange() -> Self {
        Self {
            seed_colors: vec![
                hsla(28.0 / 360.0, 0.80, 0.42, 1.0),
                hsla(8.0 / 360.0, 0.65, 0.30, 1.0),
            ],
            stop_offsets: Vec::new(),
            grain: 0.35,
            appearance: Appearance::Dark,
        }
    }

    /// The ordered preset ring the interim alt-click affordance cycles
    /// through (until the real theme picker lands). Index 0 is the default.
    pub fn preset_ring() -> Vec<SpaceTheme> {
        vec![
            Self::default_dark(),
            Self::preset_teal(),
            Self::preset_pink(),
            Self::preset_purple(),
            Self::preset_orange(),
        ]
    }

    /// A single-seed space at a given hue (fixed saturation/lightness in the
    /// picker's working band). Used for the extra one-tap color swatches the
    /// theme picker offers alongside the curated multi-seed presets.
    pub fn single_seed(hue_degrees: f32, appearance: Appearance) -> SpaceTheme {
        SpaceTheme {
            seed_colors: vec![hsla(hue_degrees / 360.0, 0.55, 0.5, 1.0)],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance,
        }
    }

    /// Resolved stop positions parallel to `seed_colors`, each in 0..=1. Falls
    /// back to an even distribution when `stop_offsets` is unset (the FFI path)
    /// or its length no longer matches the seed count. Never empty (a single
    /// implicit stop resolves to `[0.0]`).
    pub fn offsets(&self) -> Vec<f32> {
        if !self.stop_offsets.is_empty() && self.stop_offsets.len() == self.seed_colors.len() {
            return self.stop_offsets.iter().map(|o| o.clamp(0.0, 1.0)).collect();
        }
        even_offsets(self.seed_colors.len().max(1))
    }

    /// The swatch strip the theme picker shows: the curated multi-seed presets
    /// followed by a handful of single-hue seeds. Clicking a swatch applies the
    /// whole [`SpaceTheme`] (colors + grain + appearance).
    pub fn picker_swatches() -> Vec<SpaceTheme> {
        let mut swatches = Self::preset_ring();
        swatches.extend([
            Self::single_seed(0.0, Appearance::Dark),   // red
            Self::single_seed(45.0, Appearance::Dark),  // amber
            Self::single_seed(140.0, Appearance::Dark), // green
            Self::single_seed(210.0, Appearance::Dark), // blue
            Self::single_seed(300.0, Appearance::Dark), // magenta
        ]);
        swatches
    }

    /// The next preset after `self` in [`preset_ring`], matched by approximate
    /// seed equality. A theme that matches no preset (e.g. a future custom
    /// theme) advances to the first non-default preset so alt-click always
    /// visibly changes something.
    pub fn next_preset(&self) -> SpaceTheme {
        let ring = Self::preset_ring();
        let current = ring.iter().position(|p| p.approx_eq(self));
        match current {
            Some(ix) => ring[(ix + 1) % ring.len()].clone(),
            None => ring[1].clone(),
        }
    }

    /// Cheap fuzzy equality for preset-ring matching (seed count + per-channel
    /// epsilon on colors, grain, and appearance). Also used by the theme
    /// picker to highlight the swatch matching the active space.
    pub fn approx_eq(&self, other: &SpaceTheme) -> bool {
        if self.appearance != other.appearance
            || (self.grain - other.grain).abs() > 0.02
            || self.seed_colors.len() != other.seed_colors.len()
        {
            return false;
        }
        let colors_match = self
            .seed_colors
            .iter()
            .zip(other.seed_colors.iter())
            .all(|(a, b)| {
                (a.h - b.h).abs() < 0.01
                    && (a.s - b.s).abs() < 0.02
                    && (a.l - b.l).abs() < 0.02
            });
        // A theme whose stops were repositioned no longer matches the evenly
        // spaced preset, so the swatch highlight correctly clears.
        let offsets_match = self
            .offsets()
            .iter()
            .zip(other.offsets().iter())
            .all(|(a, b)| (a - b).abs() < 0.01);
        colors_match && offsets_match
    }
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
    /// Noise-overlay strength 0..=1 (drives `components::grain_overlay`).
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
    /// Today's ad-hoc `mod theme` look, token-ized (dark violet, no grain).
    pub fn default_dark() -> Self {
        Self::resolve(&SpaceTheme::default_dark())
    }

    /// Derive the full token set from a space's seed colors.
    pub fn resolve(input: &SpaceTheme) -> Self {
        let dark = input.appearance.is_dark();

        let mut seeds: Vec<Hsla> = input.seed_colors.iter().copied().take(4).collect();
        if seeds.is_empty() {
            seeds.push(hsla(255.0 / 360.0, 0.18, 0.14, 1.0));
        }
        // Pair each seed with its stop offset, then sort by offset so the
        // gradient runs monotonically top->bottom even when the user has
        // dragged a stop past a neighbour (offsets cross; colors re-order).
        let mut offsets: Vec<f32> = input.offsets();
        offsets.truncate(seeds.len());
        if offsets.len() != seeds.len() {
            offsets = even_offsets(seeds.len());
        }
        let mut pairs: Vec<(Hsla, f32)> = seeds.iter().copied().zip(offsets).collect();
        pairs.sort_by(|a, b| a.1.total_cmp(&b.1));
        let frame_stops: Vec<Hsla> = pairs
            .iter()
            .map(|(seed, _)| derive_frame_surface(*seed, input.appearance))
            .collect();
        let frame_offsets: Vec<f32> = pairs.iter().map(|(_, offset)| *offset).collect();
        let frame_base = blend_all(&frame_stops);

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
        //    calm near-neutral (matches today's hsla(255°, .14, .13) exactly
        //    for the default seed).
        let palette_bg = if dark {
            hsla(frame_base.h, frame_base.s * 0.78, 0.13, 1.0)
        } else {
            hsla(frame_base.h, frame_base.s * 0.35, 0.97, 1.0)
        };

        // 5) Accent: the most saturated seed, normalized into a legible band.
        let accent_seed = seeds
            .iter()
            .copied()
            .max_by(|a, b| a.s.total_cmp(&b.s))
            .unwrap_or(frame_base);
        let accent = if dark {
            hsla(accent_seed.h, accent_seed.s.max(0.55), 0.64, 1.0)
        } else {
            hsla(accent_seed.h, accent_seed.s.max(0.55), 0.42, 1.0)
        };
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
            grain: input.grain.clamp(0.0, 1.0),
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
                let frac = if n <= 1 { 0.0 } else { i as f32 / (n - 1) as f32 };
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
    /// seeds; for 3-4 seeds prefer [`Theme::sidebar_segments`].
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

    /// Elevation for the content island (web-content hole) — a soft ambient
    /// drop into the frame so the page reads as a card.
    pub fn island_shadow(&self) -> Vec<BoxShadow> {
        vec![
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

/// Pull an arbitrary seed color into the frame-surface band for the given
/// appearance: hue is kept, saturation is tamed, lightness is pinned deep
/// (dark) or airy (light). This is what makes any picker color "work".
fn derive_frame_surface(seed: Hsla, appearance: Appearance) -> Hsla {
    // Clamp (not compress) so seeds already inside the band pass through
    // untouched — `default_dark()` must reproduce today's frame exactly.
    if appearance.is_dark() {
        Hsla {
            h: seed.h,
            s: seed.s.clamp(0.0, 0.55),
            l: seed.l.clamp(0.12, 0.22),
            a: 1.0,
        }
    } else {
        Hsla {
            h: seed.h,
            s: seed.s.clamp(0.0, 0.65),
            l: seed.l.clamp(0.78, 0.92),
            a: 1.0,
        }
    }
}

/// Component-wise average in HSL (hue averaged circularly).
fn blend_all(colors: &[Hsla]) -> Hsla {
    debug_assert!(!colors.is_empty());
    if colors.len() == 1 {
        return colors[0];
    }
    let n = colors.len() as f32;
    // Circular mean of hues so e.g. 350° and 10° blend to 0°, not 180°.
    let (sin_sum, cos_sum) = colors.iter().fold((0.0f32, 0.0f32), |(s, c), color| {
        let angle = color.h * std::f32::consts::TAU;
        (s + angle.sin(), c + angle.cos())
    });
    let mut h = sin_sum.atan2(cos_sum) / std::f32::consts::TAU;
    if h < 0.0 {
        h += 1.0;
    }
    Hsla {
        h,
        s: colors.iter().map(|c| c.s).sum::<f32>() / n,
        l: colors.iter().map(|c| c.l).sum::<f32>() / n,
        a: 1.0,
    }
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

/// RGB (0..=1) -> HSL (0..=1). Inverse of [`hsl_to_rgb`].
fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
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

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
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

    /// `Theme::default_dark()` must keep today's exact frame.rs `mod theme`
    /// values so integration is a pure refactor.
    #[test]
    fn default_dark_matches_legacy_palette() {
        let theme = Theme::default_dark();
        assert_eq!(theme.frame_base, hsla(255.0 / 360.0, 0.18, 0.14, 1.0));
        assert_eq!(theme.surface_hover, hsla(0.0, 0.0, 1.0, 0.06));
        assert_eq!(theme.surface_active, hsla(0.0, 0.0, 1.0, 0.14));
        assert_eq!(theme.input_bg, hsla(0.0, 0.0, 1.0, 0.08));
        assert_eq!(theme.border, hsla(0.0, 0.0, 1.0, 0.10));
        assert_eq!(theme.text_primary, hsla(0.0, 0.0, 0.95, 1.0));
        assert_eq!(theme.text_secondary, hsla(0.0, 0.0, 0.78, 1.0));
        assert_eq!(theme.text_muted, hsla(0.0, 0.0, 0.55, 1.0));
        assert_eq!(theme.overlay, hsla(0.0, 0.0, 0.0, 0.45));
        // palette_bg: h preserved, s = .18 * .78 ≈ .14, l = .13
        assert!((theme.palette_bg.s - 0.14).abs() < 0.005);
        assert!((theme.palette_bg.l - 0.13).abs() < 0.001);
        assert!(!theme.has_gradient());
    }

    #[test]
    fn multi_seed_produces_segments() {
        let theme = Theme::resolve(&SpaceTheme::preset_purple());
        assert!(theme.has_gradient());
        assert_eq!(theme.frame_stops.len(), 3);
        assert_eq!(theme.sidebar_segments().len(), 2);
    }

    #[test]
    fn seeds_are_tamed_into_the_frame_band() {
        // A neon seed must not produce a neon sidebar.
        let neon = SpaceTheme {
            seed_colors: vec![hsla(0.33, 1.0, 0.5, 1.0)],
            stop_offsets: Vec::new(),
            grain: 0.0,
            appearance: Appearance::Dark,
        };
        let theme = Theme::resolve(&neon);
        assert!(theme.frame_base.s <= 0.55);
        assert!(theme.frame_base.l <= 0.22);
    }

    #[test]
    fn light_appearance_flips_ink() {
        let theme = Theme::resolve(&SpaceTheme::preset_pink());
        assert!(relative_luminance(theme.frame_base) > 0.5);
        // Overlays become black-based.
        assert_eq!(theme.surface_hover.l, 0.0);
        assert!(theme.text_primary.l < 0.5);
    }
}
