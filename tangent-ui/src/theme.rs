//! Tangent's design-token system.
//!
//! Everything the chrome draws (colors, spacing, radii, type sizes, shadows)
//! resolves from a [`Theme`], which itself derives from a tiny [`SpaceTheme`]
//! input: a LIST of 1..=4 seed colors, each on the OKLCH manifold (see
//! `crate::oklch`), plus a grain detent and an appearance. No literal colors
//! belong anywhere outside this file.
//!
//! Derivation:
//!   stored seeds -> per-seed manifold projection
//!   (`SpaceTheme::manifold_seeds`) -> the frame surface: ONE seed paints a
//!   FLAT frame (the seed IS the surface); N seeds paint a vertical gradient
//!   through the seeds in listed order at implicit even offsets (no user
//!   offset control) -> contrast-aware text ramp, white-or-black interaction
//!   overlays picked by appearance, borders, shadows, and an OKLCH-derived
//!   accent from the primary (first) seed.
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
/// `seed_colors` is the ordered seed LIST (1..=4 entries; the picker's swatch
/// row edits it). Every seed individually projects onto the OKLCH manifold on
/// read ([`SpaceTheme::manifold_seeds`]) and is constrained on write. One
/// seed = a flat frame; N seeds = a gradient through them at even offsets —
/// gradient stop POSITIONS are always implicit, there is no user offset
/// control. An empty vec falls back to the Midnight default. `grain` is the
/// texture knob's detent value in 0..=1; `translucency` is the whole-frame
/// native-glass strength in 0..=1. `sidebar_glass` / `palette_glass` are the
/// per-surface material knobs (0 = that surface's baseline material; the
/// sidebar rides the frame glass and can only go glassier, the palette is
/// fully independent of the frame). The wire carries all six values through
/// `SetSpaceTheme`.
#[derive(Clone, Debug)]
pub struct SpaceTheme {
    pub seed_colors: Vec<Hsla>,
    pub grain: f32,
    pub appearance: Appearance,
    pub translucency: f32,
    pub sidebar_glass: f32,
    pub palette_glass: f32,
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

    /// The maximum seed count a theme carries (the FFI pushes 4 seed words;
    /// the picker's "+" chip stops here).
    pub const MAX_SEEDS: usize = 4;

    /// Recover the manifold position of EVERY stored seed: each constrained
    /// (after projection and appearance re-projection, both applied PER-SEED)
    /// paired with its recovered saturation dial value `s`. Always non-empty
    /// (an empty stored list yields the Midnight default), never longer than
    /// [`Self::MAX_SEEDS`].
    ///
    /// This is the single entry point through which every stored seed —
    /// including legacy HSL-band picks and the old single `#211d2a` default
    /// (which exact-match upgrades to Midnight) — lands back on the manifold.
    /// ALL seeds are read, not just the first: a stored multi-seed theme
    /// round-trips intact. The registry bytes are untouched until the user
    /// next edits; only the in-memory interpretation is projected.
    pub fn manifold_seeds(&self) -> Vec<(Oklch, f32)> {
        let default = &PRESETS[0];
        let default_seed = || {
            (
                oklch::seed_for_appearance(default.seed(), default.s, self.appearance),
                default.s,
            )
        };
        if self.seed_colors.is_empty() {
            return vec![default_seed()];
        }
        // The pre-manifold default was a single muddy grey (C 0.025 — starved
        // even under the old system); users who never themed get the new
        // default rather than a faithful projection of the mud. Two
        // spellings: the host-stored hex `#211d2a`, and `#201d2a` — what the
        // in-memory legacy constant `hsla(255/360, 0.18, 0.14)` re-hexes to
        // under f32 rounding (the red channel sits exactly on a rounding
        // boundary). Only a SINGLE-seed theme upgrades: a multi-seed list is
        // a deliberate arrangement, not the untouched default.
        if self.seed_colors.len() == 1
            && matches!(
                hsla_to_rgb_hex(self.seed_colors[0]).as_str(),
                "#211d2a" | "#201d2a"
            )
        {
            return vec![default_seed()];
        }
        self.seed_colors
            .iter()
            .take(Self::MAX_SEEDS)
            .map(|raw| {
                let (seed, s) = oklch::project_stored(Oklch::from_hsla(*raw));
                (oklch::seed_for_appearance(seed, s, self.appearance), s)
            })
            .collect()
    }

    /// The PRIMARY (first) seed's manifold position — the seed that drives
    /// the accent and preset matching. Convenience over
    /// [`Self::manifold_seeds`], which is never empty.
    pub fn manifold_seed(&self) -> (Oklch, f32) {
        self.manifold_seeds()[0]
    }

    /// A short ring of presets as space themes, in order. Index 0 is the
    /// default (Midnight).
    pub fn preset_ring() -> Vec<SpaceTheme> {
        ["Midnight", "Deep Sea", "Pine", "Merlot", "Slate", "Linen"]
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
        let mut next = match current {
            Some(ix) => ring[(ix + 1) % ring.len()].clone(),
            None => ring[1].clone(),
        };
        next.translucency = self.translucency;
        next.sidebar_glass = self.sidebar_glass;
        next.palette_glass = self.palette_glass;
        next
    }

    /// Cheap fuzzy equality for preset matching (the full seed list + grain +
    /// appearance). Translucency is deliberately independent: changing the
    /// window glass must not erase the selected color preset. The list
    /// lengths must match: a multi-seed theme never equals a single-seed
    /// preset even when the primaries coincide. Also used by the theme picker
    /// to highlight the preset chip matching the active space.
    pub fn approx_eq(&self, other: &SpaceTheme) -> bool {
        if self.appearance != other.appearance || (self.grain - other.grain).abs() > 0.02 {
            return false;
        }
        self.seed_colors.len() == other.seed_colors.len()
            && self
                .seed_colors
                .iter()
                .zip(&other.seed_colors)
                .all(|(a, b)| {
                    (a.h - b.h).abs() < 0.01 && (a.s - b.s).abs() < 0.02 && (a.l - b.l).abs() < 0.02
                })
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

    /// The full stored theme this preset applies. Presets are single-seed
    /// one-tap themes: applying one replaces the whole seed list, so a preset
    /// always resolves to a FLAT frame in the preset's color.
    pub fn space_theme(&self) -> SpaceTheme {
        SpaceTheme {
            seed_colors: vec![self.seed().to_hsla()],
            grain: self.grain,
            appearance: self.appearance,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        }
    }
}

/// The 12 presets, all on the manifold, shown as a 6×2 grid of flat color chips
/// (a preset is a single-seed flat theme). Index 0 is the default. The two
/// neutrals (Graphite, Fog) are cool-tinted, never grey-brown, which is what
/// keeps them out of mud.
pub const PRESETS: [ThemePreset; 12] = [
    ThemePreset {
        name: "Midnight",
        l: 0.22,
        s: 0.70,
        h_deg: 288.0,
        grain: 0.00,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Deep Sea",
        l: 0.27,
        s: 0.90,
        h_deg: 235.0,
        grain: 0.25,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Pine",
        l: 0.28,
        s: 0.85,
        h_deg: 152.0,
        grain: 0.50,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Merlot",
        l: 0.26,
        s: 0.85,
        h_deg: 15.0,
        grain: 0.25,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Slate",
        l: 0.55,
        s: 0.80,
        h_deg: 265.0,
        grain: 0.25,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Mauve",
        l: 0.58,
        s: 0.80,
        h_deg: 335.0,
        grain: 0.25,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Sage",
        l: 0.62,
        s: 0.80,
        h_deg: 145.0,
        grain: 0.50,
        appearance: Appearance::Light,
    },
    ThemePreset {
        name: "Clay",
        l: 0.62,
        s: 0.85,
        h_deg: 45.0,
        grain: 0.50,
        appearance: Appearance::Light,
    },
    ThemePreset {
        name: "Linen",
        l: 0.90,
        s: 0.70,
        h_deg: 85.0,
        grain: 0.25,
        appearance: Appearance::Light,
    },
    ThemePreset {
        name: "Shell",
        l: 0.87,
        s: 0.80,
        h_deg: 15.0,
        grain: 0.25,
        appearance: Appearance::Light,
    },
    ThemePreset {
        name: "Graphite",
        l: 0.27,
        s: 0.28,
        h_deg: 265.0,
        grain: 0.25,
        appearance: Appearance::Dark,
    },
    ThemePreset {
        name: "Fog",
        l: 0.89,
        s: 0.25,
        h_deg: 250.0,
        grain: 0.00,
        appearance: Appearance::Light,
    },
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
    /// Stored whole-frame glass strength, clamped to 0..=1.
    pub translucency: f32,
    /// Stored sidebar-glass knob value (0 = follow the frame), 0..=1.
    pub sidebar_glass: f32,
    /// Stored palette-glass knob value (0 = the baseline menu material),
    /// 0..=1.
    pub palette_glass: f32,
    /// Contrast-derived opacity floor for the frame surface: the minimum
    /// alpha at which the chrome ink keeps APCA-equivalent Lc 60 over EVERY
    /// backdrop (oklch::min_alpha_for_contrast across all gradient stops).
    /// The frame's own alpha is already clamped by it; exposed so sibling
    /// glass surfaces over the raw desktop (the Landing frost) can clamp
    /// their own alphas by the same guarantee.
    pub frame_alpha_floor: f32,
    /// The sidebar column's surface alpha. Equal to the frame's clamped
    /// alpha unless the sidebar-glass knob pushes past the frame; then it
    /// may drop BELOW `frame_alpha_floor`, with `row_scrim` restoring the
    /// floor locally behind text rows.
    pub sidebar_alpha: f32,
    /// Per-row text scrim for the sidebar (frame-colored; alpha 0 = no scrim
    /// needed). Painted as each text row's base plate so row ink meets the
    /// contrast floor even when the sidebar surface itself is glassier than
    /// the floor allows.
    pub row_scrim: Hsla,
    /// `surface_hover` pre-composited OVER `row_scrim` — GPUI hover styles
    /// REPLACE the base background, so a hovered scrimmed row needs the
    /// combined fill as one color or the scrim vanishes under the pointer.
    pub row_scrim_hover: Hsla,
    /// `surface_active` pre-composited OVER `row_scrim` (selected rows).
    pub row_scrim_active: Hsla,
    /// The command-palette / menu glass tint alpha (components::menu_glass):
    /// the baseline recipe alpha eased down by `palette_glass`, clamped up
    /// by the palette surface's own contrast floor.
    pub palette_tint_alpha: f32,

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

    /// Derive the full token set from a space's stored theme: per-seed
    /// manifold projection, flat frame for one seed / even-offset gradient
    /// through N seeds, OKLCH accent from the primary seed, perceptual grain
    /// ramp.
    pub fn resolve(input: &SpaceTheme) -> Self {
        let dark = input.appearance.is_dark();
        let translucency = input.translucency.clamp(0.0, 1.0);
        let sidebar_glass = input.sidebar_glass.clamp(0.0, 1.0);
        let palette_glass = input.palette_glass.clamp(0.0, 1.0);

        // 1) Stored seeds -> constrained manifold seeds (+ recovered dial `s`
        // each), already re-projected across the appearance bands: the seeds
        // ARE the frame stops. One seed = a flat frame; N seeds = a gradient
        // through them at even offsets. Every reachable seed is already a
        // livable surface.
        let seeds = input.manifold_seeds();
        let (seed, _s) = seeds[0];

        // 1b) Ink polarity, derived from the EFFECTIVE surface — never from
        //     appearance alone. The stored appearance is the PRIOR (it is
        //     the designed polarity for every preset, including the mid-band
        //     ones where APCA scores text between the UI-component and
        //     normal-text bars); the polarity FLIPS only when the measured
        //     opaque contrast of the appearance ink is genuinely broken
        //     (below the Lc-30 UI-components bar — e.g. a near-white seed
        //     stored under Dark appearance) and the opposite ink measures
        //     better. Measured on the worst gradient stop.
        let ink_light_l = oklch::l_of_srgb_grey(0.95);
        let ink_dark_l = oklch::l_of_srgb_grey(0.10);
        let opaque_lc = |ink_l: f32| -> f32 {
            seeds
                .iter()
                .map(|(stop, _)| oklch::worst_case_lc(stop.l, 1.0, ink_l))
                .fold(f32::INFINITY, f32::min)
        };
        let app_ink_light = dark;
        let (app_ink_l, flip_ink_l) = if app_ink_light {
            (ink_light_l, ink_dark_l)
        } else {
            (ink_dark_l, ink_light_l)
        };
        let lc_app = opaque_lc(app_ink_l);
        let lc_flip = opaque_lc(flip_ink_l);
        let ink_light = if lc_app < oklch::LC_UI_MIN && lc_flip > lc_app {
            !app_ink_light
        } else {
            app_ink_light
        };

        // The painted surface is the ACCENT-TINTED stop, not the raw seed
        // (glass mixes 16%·translucency of accent in), so the authoritative
        // floor is recomputed on the tinted colors with the chosen ink.
        // (Polarity was decided on the raw seeds — the tint is far too small
        // to flip it — because the accent itself depends on the polarity.)
        let accent = oklch::accent(seed, ink_light).to_hsla();
        let accent_tint = 0.16 * translucency;
        let tinted_stops: Vec<Hsla> = seeds
            .iter()
            .map(|(seed, _)| lerp_hsla(seed.to_hsla(), accent, accent_tint))
            .collect();
        let ink_l = if ink_light { ink_light_l } else { ink_dark_l };
        let frame_alpha_floor = tinted_stops
            .iter()
            .map(|stop| {
                oklch::min_alpha_for_contrast(
                    Oklch::from_hsla(*stop).l,
                    ink_l,
                    oklch::LC_NORMAL_TEXT,
                )
            })
            .fold(0.0_f32, f32::max);

        // 1c) Frame glass, clamped by the floor. Zero translucency is
        //     exactly alpha 1, preserving the pre-glass render
        //     byte-for-byte; the slider's full range maps to alpha
        //     1 -> 0.18, but the floor wins — a surface may never go
        //     glassier than its ink can survive.
        let frame_alpha = (1.0 - 0.82 * translucency).max(frame_alpha_floor).min(1.0);
        // Sidebar surface: identical to the frame by default (knob at or
        // below the frame glass); past the frame value the knob ramps the
        // sidebar CONTINUOUSLY from the frame's (floor-clamped) alpha down
        // to max glass (0.18) — below the floor even — because its text
        // rows carry the row scrim (below) instead of a whole-surface
        // clamp.
        let sidebar_alpha = if sidebar_glass > translucency && translucency < 1.0 {
            let reach = (sidebar_glass - translucency) / (1.0 - translucency);
            frame_alpha + (0.18 - frame_alpha) * reach
        } else {
            frame_alpha
        };

        let frame_stops: Vec<Hsla> = tinted_stops
            .iter()
            .map(|stop| stop.alpha(frame_alpha))
            .collect();
        let frame_offsets = even_offsets(frame_stops.len());
        // The representative solid color: the seed itself for a flat theme,
        // the gradient's midpoint otherwise (the middle seed for odd counts,
        // the 50/50 mix of the middle pair for even).
        let frame_base = sample_stops(&frame_stops, 0.5);

        // 2) Interaction overlays: white ink under the light ramp, black
        //    under the dark — translucent so they sit on either solid or
        //    gradient. Keyed off the DERIVED polarity (1b), which equals the
        //    stored appearance for every in-band theme.
        let (hover, active, input_a, border_a, border_strong_a) = if ink_light {
            (0.06, 0.14, 0.08, 0.10, 0.18)
        } else {
            (0.05, 0.09, 0.06, 0.08, 0.14)
        };
        let ink = if ink_light { white() } else { black() };

        // 3) Contrast-aware text ramp against the resolved EFFECTIVE frame
        //    surface (polarity from 1b).
        let (text_primary, text_secondary, text_muted, text_disabled) = if ink_light {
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

        // 3b) The sidebar row scrim: when the sidebar surface runs glassier
        //     than the contrast floor, each text row backs itself with the
        //     frame color at exactly the alpha that restores the floor
        //     (scrim-over-surface coverage s + a - s*a = floor). Zero when
        //     the surface already meets the floor — the token is inert for
        //     every opaque/default theme.
        let scrim_alpha = if sidebar_alpha < frame_alpha_floor && sidebar_alpha < 1.0 {
            ((frame_alpha_floor - sidebar_alpha) / (1.0 - sidebar_alpha)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let surface_hover = ink.alpha(hover);
        let surface_active = ink.alpha(active);
        let row_scrim = frame_base.alpha(scrim_alpha);
        let row_scrim_hover = composite_over(surface_hover, row_scrim);
        let row_scrim_active = composite_over(surface_active, row_scrim);

        // 4) Panels: the palette keeps the frame's hue but flattens toward a
        //    calm near-neutral on the DERIVED ink's side, so panel plate and
        //    ramp can never disagree.
        let palette_bg = if ink_light {
            hsla(frame_base.h, frame_base.s * 0.78, 0.13, 1.0)
        } else {
            hsla(frame_base.h, frame_base.s * 0.35, 0.97, 1.0)
        };
        // 4b) Palette material: the menu-glass tint starts at the baseline
        //     recipe alpha (0.62 dark / 0.55 light — the contrast-tested
        //     values) and the palette knob eases it toward more glass, but
        //     never below the palette surface's own contrast floor. The
        //     floor is computed against a fully transparent blur input (the
        //     worst case: the panel over translucent chrome or the content
        //     hole before a capture frame arrives) — with opaque blur input
        //     the recipe's luminance clamp already guarantees the ink.
        let palette_l = Oklch::from_hsla(palette_bg).l;
        let panel_ink_l = if ink_light { ink_light_l } else { ink_dark_l };
        let palette_floor =
            oklch::min_alpha_for_contrast(palette_l, panel_ink_l, oklch::LC_NORMAL_TEXT);
        let palette_tint_base = if ink_light { 0.62 } else { 0.55 };
        let palette_tint_alpha = (palette_tint_base * (1.0 - palette_glass))
            .max(palette_floor)
            .min(1.0);

        // 5) Accent: the PRIMARY (first) seed's hue lifted into a legible
        //    band with a floored chroma boost (oklch::accent).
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
            translucency,
            sidebar_glass,
            palette_glass,
            frame_alpha_floor,
            sidebar_alpha,
            row_scrim,
            row_scrim_hover,
            row_scrim_active,
            palette_tint_alpha,
            top_bar_bg: frame_stops[0],
            viewport_top_bg: if input.appearance == Appearance::Light {
                hsla(0.0, 0.0, 1.0, frame_alpha)
            } else {
                hsla(0.0, 0.0, 0.125, frame_alpha)
            },
            edge_bg: *frame_stops.last().expect("non-empty"),
            frame_stops,
            frame_offsets,
            frame_base,
            grain: resolved_grain(input.grain),
            palette_bg,
            input_bg: ink.alpha(input_a),
            url_pill_bg: ink.alpha(input_a),
            surface_hover,
            surface_active,
            text_primary,
            text_secondary,
            text_muted,
            text_disabled,
            border: ink.alpha(border_a),
            border_strong: ink.alpha(border_strong_a),
            overlay: black().alpha(if ink_light { 0.45 } else { 0.25 }),
            shadow_color: black().alpha(if ink_light { 0.40 } else { 0.22 }),
            accent,
            accent_hover: hsla(accent.h, accent.s, (accent.l + 0.06).min(0.8), 1.0),
            accent_soft,
            on_accent,
            // Landing tiles sit on glass, not the frame — back input_bg with the
            // frame color first so they don't vanish against a busy desktop.
            tile_bg: hsla(
                frame_base.h,
                frame_base.s,
                if ink_light { 0.20 } else { 0.90 },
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

    /// Blend two resolved themes for the space-transition color travel. The
    /// continuous swipe morph (linear in finger progress, frame/swipe.rs) and
    /// the rail-click travel (eased on the SPACE_SLIDE_MS clock, frame.rs) both
    /// call this, so the two transitions traverse the same color path. All
    /// color mixing is OKLCH via [`lerp_hsla`]; geometry scales come from `to`
    /// (they are constant defaults).
    ///
    /// Gradient fidelity: the stops blend at the
    /// RICHER of the two stop counts, each endpoint resampled with the
    /// renderer's own sRGB mix ([`resample_stops_srgb`]) so inserted knots
    /// are collinear with what the GPU already paints — at t=0 the output is
    /// pixel-identical to `from`'s full gradient and at t=1 to `to`'s. (The
    /// old to-count resample collapsed a gradient source to a single stop
    /// the moment a swipe toward a flat theme began.)
    ///
    /// Ink travels too: the text ramp, borders, and interaction overlays
    /// interpolate on the same `t` instead of snapping to `to`. At swipe
    /// touch-down (progress ~0) the frame must still carry the SOURCE theme's
    /// ink, blending toward the destination only as the columns actually slide.
    /// OKLCH's achromatic hue-hold keeps the near-neutral inks from shimmering.
    /// Per-column ink in the sidebar sheet renders each column with its OWN
    /// space's theme; this blend is for the SHARED chrome (backdrop, top bar,
    /// rail, edge strips).
    pub fn lerp(from: &Theme, to: &Theme, t: f32) -> Theme {
        let mut out = to.clone();
        let n = from.frame_stops.len().max(to.frame_stops.len()).max(1);
        out.frame_stops = (0..n)
            .map(|i| {
                let frac = if n <= 1 {
                    0.0
                } else {
                    i as f32 / (n - 1) as f32
                };
                lerp_hsla(
                    resample_stops_srgb(&from.frame_stops, frac),
                    resample_stops_srgb(&to.frame_stops, frac),
                    t,
                )
            })
            .collect();
        out.frame_offsets = even_offsets(n);
        // Appearance is binary; flip at the travel's midpoint. (Nothing
        // paints from it directly — glass keys off palette luminance — but
        // the mirror must not read "light" over a still-dark frame.)
        out.appearance = if t < 0.5 {
            from.appearance
        } else {
            to.appearance
        };
        out.translucency = from.translucency + (to.translucency - from.translucency) * t;
        // Material scalars travel linearly; the scrim tokens travel as
        // colors so a scrimmed and an unscrimmed space blend without a pop.
        out.sidebar_glass = from.sidebar_glass + (to.sidebar_glass - from.sidebar_glass) * t;
        out.palette_glass = from.palette_glass + (to.palette_glass - from.palette_glass) * t;
        out.frame_alpha_floor =
            from.frame_alpha_floor + (to.frame_alpha_floor - from.frame_alpha_floor) * t;
        out.sidebar_alpha = from.sidebar_alpha + (to.sidebar_alpha - from.sidebar_alpha) * t;
        out.row_scrim = lerp_hsla(from.row_scrim, to.row_scrim, t);
        out.row_scrim_hover = lerp_hsla(from.row_scrim_hover, to.row_scrim_hover, t);
        out.row_scrim_active = lerp_hsla(from.row_scrim_active, to.row_scrim_active, t);
        out.palette_tint_alpha =
            from.palette_tint_alpha + (to.palette_tint_alpha - from.palette_tint_alpha) * t;
        // Surfaces.
        out.frame_base = lerp_hsla(from.frame_base, to.frame_base, t);
        out.top_bar_bg = lerp_hsla(from.top_bar_bg, to.top_bar_bg, t);
        out.viewport_top_bg = lerp_hsla(from.viewport_top_bg, to.viewport_top_bg, t);
        out.edge_bg = lerp_hsla(from.edge_bg, to.edge_bg, t);
        out.grain = from.grain + (to.grain - from.grain) * t;
        // Panels & inputs.
        out.palette_bg = lerp_hsla(from.palette_bg, to.palette_bg, t);
        out.input_bg = lerp_hsla(from.input_bg, to.input_bg, t);
        out.url_pill_bg = lerp_hsla(from.url_pill_bg, to.url_pill_bg, t);
        out.tile_bg = lerp_hsla(from.tile_bg, to.tile_bg, t);
        // Ink: text ramp, overlays, lines, depth.
        out.text_primary = lerp_hsla(from.text_primary, to.text_primary, t);
        out.text_secondary = lerp_hsla(from.text_secondary, to.text_secondary, t);
        out.text_muted = lerp_hsla(from.text_muted, to.text_muted, t);
        out.text_disabled = lerp_hsla(from.text_disabled, to.text_disabled, t);
        out.surface_hover = lerp_hsla(from.surface_hover, to.surface_hover, t);
        out.surface_active = lerp_hsla(from.surface_active, to.surface_active, t);
        out.border = lerp_hsla(from.border, to.border, t);
        out.border_strong = lerp_hsla(from.border_strong, to.border_strong, t);
        out.overlay = lerp_hsla(from.overlay, to.overlay, t);
        out.shadow_color = lerp_hsla(from.shadow_color, to.shadow_color, t);
        // Accent family.
        out.accent = lerp_hsla(from.accent, to.accent, t);
        out.accent_hover = lerp_hsla(from.accent_hover, to.accent_hover, t);
        out.accent_soft = lerp_hsla(from.accent_soft, to.accent_soft, t);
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
    /// consecutive stops (always the implicit even spacing: stop positions have
    /// no user control).
    ///
    /// GPUI's `Background` carries at most two color stops, so an N-seed
    /// gradient renders as N-1 children (`flex_col`), segment i filling
    /// seed[i] -> seed[i+1] with weight `offset[i+1] - offset[i]`. Returns one
    /// full-weight solid entry for a single stop.
    pub fn sidebar_segments(&self) -> Vec<(Background, f32)> {
        // The sidebar paints the same stop COLORS as the frame but at its
        // own surface alpha (the sidebar-glass knob can push past the frame;
        // equal by default, where this is a no-op).
        let stop = |color: Hsla| color.alpha(self.sidebar_alpha);
        if self.frame_stops.len() < 2 {
            return vec![(stop(self.frame_base).into(), 1.0)];
        }
        self.frame_stops
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let weight = (self.frame_offsets[i + 1] - self.frame_offsets[i]).max(0.0001);
                (
                    linear_gradient(
                        180.0,
                        linear_color_stop(stop(pair[0]), 0.0),
                        linear_color_stop(stop(pair[1]), 1.0),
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

    /// Strength is calibrated for SUBTLE depth, not a vignette. Combined edge intensity is now ≈0.13 black on
    /// dark themes / ≈0.07 on light (each layer contributes ~half its alpha
    /// at the outline), roughly a third of the old value, and the largest
    /// blur is small enough that most of the falloff completes within the
    /// visible gutters.
    ///
    /// The y offsets must stay well under [`FrameMetrics::edge_padding`]
    /// (8px): the cutout's bottom/right frame margins are exactly that
    /// strip, so an offset that pushes the shadow BODY past the island edge
    /// saturates the whole strip — a flat dark border "beyond the content's
    /// bottom edge" instead of a falloff that hugs it.
    pub fn island_shadow(&self) -> Vec<BoxShadow> {
        vec![
            // Barely-there ambient wash.
            BoxShadow {
                color: self.shadow_color.alpha(self.shadow_color.a * 0.16),
                offset: point(px(0.0), px(0.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
                inset: false,
            },
            // Soft drop.
            BoxShadow {
                color: self.shadow_color.alpha(self.shadow_color.a * 0.30),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(10.0),
                spread_radius: px(0.0),
                inset: false,
            },
            // A whisper of contact hugging the outline.
            BoxShadow {
                color: self.shadow_color.alpha(self.shadow_color.a * 0.18),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(2.0),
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

/// Interpolate two colors for the space-transition color travel, in OKLCH
/// ([`oklch::lerp`]: L/C linear, hue by shortest arc, achromatic endpoints hold
/// the other end's hue), alpha linear. Both transition clocks (the continuous
/// swipe morph and the rail-click travel) route their color mixing through
/// here, so a swiped and a clicked switch traverse the identical color path.
/// OKLCH keeps the travel perceptually straight, and its achromatic hue-hold is
/// what makes blending near-neutral INK safe (see [`Theme::lerp`]). Endpoints
/// return exactly (no round-trip drift): at t=0 this IS `a`, bit-for-bit.
pub fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let mut out = oklch::lerp(Oklch::from_hsla(a), Oklch::from_hsla(b), t).to_hsla();
    out.a = a.a + (b.a - a.a) * t;
    out
}

/// Source-over composite of `top` on `bottom` in non-linear sRGB (the
/// renderer's blend), returned as one flattened Hsla. Used to pre-compose the
/// sidebar row hover/selected fills over the row scrim: GPUI hover styles
/// REPLACE the base background, so the combined fill must ship as a single
/// color. With a fully transparent `bottom` this returns `top` exactly.
pub(crate) fn composite_over(top: Hsla, bottom: Hsla) -> Hsla {
    if bottom.a <= f32::EPSILON {
        return top;
    }
    let a = top.a + bottom.a * (1.0 - top.a);
    if a <= f32::EPSILON {
        return Hsla { a: 0.0, ..top };
    }
    let (tr, tg, tb) = hsl_to_rgb(top.h, top.s, top.l);
    let (br, bg, bb) = hsl_to_rgb(bottom.h, bottom.s, bottom.l);
    let mix = |t: f32, b: f32| (t * top.a + b * bottom.a * (1.0 - top.a)) / a;
    let (h, s, l) = rgb_to_hsl(mix(tr, br), mix(tg, bg), mix(tb, bb));
    Hsla { h, s, l, a }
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

/// Resample a stop list at `frac` (0..=1, stops evenly spaced) with the
/// RENDERER's mix — component-wise non-linear sRGB ([`mix_srgb`]), the same
/// interpolation gpui_wgpu applies between gradient stops. A knot inserted
/// this way is collinear with the painted gradient, so a stop list resampled
/// to a higher count renders pixel-identically to the original. This is what
/// lets [`Theme::lerp`] carry BOTH endpoint gradients at full fidelity from
/// frame zero of a swipe. (Contrast [`sample_stops`], the perceptual-space
/// sampler used at resolve time for the representative `frame_base`.)
fn resample_stops_srgb(stops: &[Hsla], frac: f32) -> Hsla {
    match stops {
        [] => gpui::hsla(0.0, 0.0, 0.0, 1.0),
        [only] => *only,
        _ => {
            let x = frac.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = (x.floor() as usize).min(stops.len() - 2);
            mix_srgb(stops[i], stops[i + 1], x - i as f32)
        }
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
    /// Resolve strip ink from the strip's background — the EFFECTIVE
    /// background: a translucent strip (glass themes) is judged by its
    /// worst-case composite over the unknown backdrop, in oklch L (the
    /// effective-background principle), not by its own color alone. For an
    /// opaque bg this reduces to the old luminance split: the polarity whose
    /// worst-case APCA-approximate contrast is higher wins.
    pub fn strip_ink(&self, bg: Hsla) -> StripInk {
        let bg_l = Oklch::from_hsla(bg).l;
        let light_ink_lc = oklch::worst_case_lc(bg_l, bg.a, oklch::l_of_srgb_grey(0.95));
        let dark_ink_lc = oklch::worst_case_lc(bg_l, bg.a, oklch::l_of_srgb_grey(0.10));
        if dark_ink_lc >= light_ink_lc {
            StripInk {
                text: gpui::hsla(0.0, 0.0, 0.28, 1.0),
                muted: gpui::hsla(0.0, 0.0, 0.45, 1.0),
                hover_fill: gpui::hsla(0.0, 0.0, 0.0, 0.05),
                active_fill: gpui::hsla(0.0, 0.0, 0.0, 0.09),
                border: gpui::hsla(0.0, 0.0, 0.0, 0.08),
            }
        } else {
            // One step STRONGER than the general chrome ramp (secondary at
            // rest, primary on hover/glyphs): the resting URL is the top
            // bar's one load-bearing text and `text_muted` (L 0.55) was
            // "too muted on dark themes" — ~4.9:1
            // on the default dark strip and far worse on mid-dark page
            // theme-colors. Secondary (L 0.78) is ~9.6:1 on the default
            // strip; near the 0.5-luminance cutoff no white-based ink can
            // reach 4.5:1, so this is the best the binary split affords.
            StripInk {
                text: self.text_primary,
                muted: self.text_secondary,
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

    /// A 3-seed gradient theme from constrained dark-band manifold picks
    /// (Midnight/Pine/Merlot seeds) — the multi-seed shape most tests
    /// exercise.
    fn three_seed_theme() -> SpaceTheme {
        SpaceTheme {
            seed_colors: vec![
                oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
                oklch::constrain(0.28, 0.85, 152.0).to_hsla(),
                oklch::constrain(0.26, 0.85, 15.0).to_hsla(),
            ],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        }
    }

    /// §4 (corrected model): the default theme is Midnight — ONE seed, so the
    /// frame is FLAT `#1a1535` everywhere (no derived top/bottom stops),
    /// accent `#a19be0`.
    #[test]
    fn default_dark_is_flat_midnight() {
        let theme = Theme::default_dark();
        assert_hexish(theme.frame_base, "#1a1535");
        assert_eq!(theme.frame_stops.len(), 1);
        assert_hexish(theme.frame_stops[0], "#1a1535");
        assert_hexish(theme.top_bar_bg, "#1a1535");
        assert_hexish(theme.edge_bg, "#1a1535");
        assert_eq!(theme.frame_offsets, vec![0.0]);
        assert_hexish(theme.accent, "#a19be0");
        assert_eq!(theme.grain, 0.0);
        // Ink/overlay recipe is unchanged by the color-system rewrite.
        assert_eq!(theme.surface_hover, hsla(0.0, 0.0, 1.0, 0.06));
        assert_eq!(theme.surface_active, hsla(0.0, 0.0, 1.0, 0.14));
        assert_eq!(theme.input_bg, hsla(0.0, 0.0, 1.0, 0.08));
        assert_eq!(theme.border, hsla(0.0, 0.0, 1.0, 0.10));
        assert_eq!(theme.text_primary, hsla(0.0, 0.0, 0.95, 1.0));
        assert_eq!(theme.overlay, hsla(0.0, 0.0, 0.0, 0.45));
        assert!(!theme.has_gradient(), "one seed = flat, no gradient");
    }

    /// N seeds resolve to a gradient through the seeds IN LISTED ORDER at
    /// even offsets; every stop is the seed itself (constrained), not a
    /// derived variant.
    #[test]
    fn multi_seed_theme_gradients_evenly() {
        // Two seeds: offsets [0, 1], base = the 50/50 midpoint.
        let two = Theme::resolve(&SpaceTheme {
            seed_colors: vec![
                oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
                oklch::constrain(0.27, 0.90, 235.0).to_hsla(),
            ],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        });
        assert_eq!(two.frame_stops.len(), 2);
        assert_eq!(two.frame_offsets, vec![0.0, 1.0]);
        assert_hexish(two.frame_stops[0], "#1a1535");
        assert_hexish(two.frame_stops[1], "#082a3b");
        assert!(two.has_gradient());

        // Three seeds: offsets [0, 0.5, 1]; the middle seed is frame_base.
        let three = Theme::resolve(&three_seed_theme());
        assert_eq!(three.frame_stops.len(), 3);
        assert_eq!(three.frame_offsets, vec![0.0, 0.5, 1.0]);
        assert_hexish(three.frame_stops[0], "#1a1535");
        assert_hexish(three.frame_stops[1], "#0c3119");
        assert_hexish(three.frame_stops[2], "#3f1319");
        assert_hexish(three.frame_base, "#0c3119");
        // Every stop individually satisfies the constraint manifold.
        for stop in &three.frame_stops {
            let seed = Oklch::from_hsla(*stop);
            assert!(seed.c <= oklch::c_max(seed.l, seed.h_deg) + 1e-3);
        }

        // Four seeds: offsets [0, 1/3, 2/3, 1].
        let four = Theme::resolve(&SpaceTheme {
            seed_colors: vec![
                oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
                oklch::constrain(0.27, 0.90, 235.0).to_hsla(),
                oklch::constrain(0.28, 0.85, 152.0).to_hsla(),
                oklch::constrain(0.26, 0.85, 15.0).to_hsla(),
            ],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        });
        assert_eq!(four.frame_stops.len(), 4);
        assert_eq!(four.frame_offsets, even_offsets(4));
        assert!((four.frame_offsets[1] - 1.0 / 3.0).abs() < 1e-6);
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
            assert!(
                (s - preset.s).abs() < 0.06,
                "{}: s {} != {}",
                preset.name,
                s,
                preset.s
            );
        }
    }

    /// §10: the old muddy SINGLE-seed default upgrades wholesale to Midnight;
    /// a multi-seed list containing the same bytes is a deliberate
    /// arrangement and does NOT upgrade.
    #[test]
    fn legacy_default_upgrades_to_midnight() {
        let legacy = SpaceTheme {
            seed_colors: vec![hsla(255.0 / 360.0, 0.18, 0.14, 1.0)],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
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
            ..legacy.clone()
        });
        assert_hexish(theme.frame_base, "#1a1535");

        // Multi-seed: no upgrade — the first seed projects faithfully.
        let multi = SpaceTheme {
            seed_colors: vec![stored, oklch::constrain(0.28, 0.85, 152.0).to_hsla()],
            ..legacy
        };
        let seeds = multi.manifold_seeds();
        assert_eq!(seeds.len(), 2);
        assert_hexish(seeds[0].0.to_hsla(), "#211d2a");
    }

    /// §10: any legacy seed projects onto the manifold — chroma lands under
    /// the budget, hue preserved. A neon seed must not produce a neon frame.
    #[test]
    fn legacy_seeds_project_onto_the_manifold() {
        let neon = SpaceTheme {
            seed_colors: vec![hsla(0.33, 1.0, 0.5, 1.0)],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        };
        let (seed, s) = neon.manifold_seed();
        assert!(seed.c <= oklch::c_max(seed.l, seed.h_deg) + 1e-5);
        assert!((s - 1.0).abs() < 1e-5, "hot seed pegs the dial");
        let raw = Oklch::from_hsla(neon.seed_colors[0]);
        assert!((seed.h_deg - raw.h_deg).abs() < 1e-3, "hue preserved");
    }

    /// A stored MULTI-seed theme round-trips whole: every seed is read and
    /// projected (never just the first), and re-serializing the projected seeds
    /// is byte-stable per channel.
    #[test]
    fn multi_seed_round_trip_preserves_all_seeds() {
        // Simulate the host round trip for each stored hex.
        let reparse = |color: Hsla| {
            let hex = hsla_to_rgb_hex(color);
            let n = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
            hsla_from_rgba_u32((n << 8) | 0xFF).unwrap()
        };
        let stored = three_seed_theme();
        let reloaded = SpaceTheme {
            seed_colors: stored.seed_colors.iter().map(|c| reparse(*c)).collect(),
            ..stored.clone()
        };
        let seeds = reloaded.manifold_seeds();
        assert_eq!(seeds.len(), 3, "all stored seeds are read, not just [0]");
        for ((projected, _s), original) in seeds.iter().zip(&stored.seed_colors) {
            // Projection of an already-constrained seed is a fixed point.
            assert_hexish(projected.to_hsla(), &hsla_to_rgb_hex(*original));
        }
        // A hot legacy seed hiding in the middle projects; its neighbors are
        // untouched.
        let mixed = SpaceTheme {
            seed_colors: vec![
                stored.seed_colors[0],
                hsla(0.33, 1.0, 0.5, 1.0), // neon green
                stored.seed_colors[2],
            ],
            ..stored.clone()
        };
        let seeds = mixed.manifold_seeds();
        assert_eq!(seeds.len(), 3);
        assert!(seeds[1].0.c <= oklch::c_max(seeds[1].0.l, seeds[1].0.h_deg) + 1e-5);
        assert_hexish(
            seeds[0].0.to_hsla(),
            &hsla_to_rgb_hex(stored.seed_colors[0]),
        );
        assert_hexish(
            seeds[2].0.to_hsla(),
            &hsla_to_rgb_hex(stored.seed_colors[2]),
        );
    }

    /// A dark seed under Light appearance re-projects across the bands
    /// (Midnight -> periwinkle paper), and light appearance flips the ink.
    /// Re-projection applies PER-SEED for multi-seed themes.
    #[test]
    fn light_appearance_reprojects_and_flips_ink() {
        let mut midnight = SpaceTheme::default_dark();
        midnight.appearance = Appearance::Light;
        let theme = Theme::resolve(&midnight);
        assert_hexish(theme.frame_base, "#dad9ef");
        assert_eq!(theme.frame_stops.len(), 1, "still flat under Light");
        assert!(relative_luminance(theme.frame_base) > 0.5);
        // Overlays become black-based; text ink darkens.
        assert_eq!(theme.surface_hover.l, 0.0);
        assert!(theme.text_primary.l < 0.5);

        // A native light preset resolves light without any re-projection.
        let linen = Theme::resolve(&SpaceTheme::preset_sand());
        assert!(relative_luminance(linen.frame_base) > 0.5);

        // Multi-seed: EVERY dark-band seed crosses to the light band.
        let mut multi = three_seed_theme();
        multi.appearance = Appearance::Light;
        let resolved = Theme::resolve(&multi);
        assert_eq!(resolved.frame_stops.len(), 3);
        for stop in &resolved.frame_stops {
            let seed = Oklch::from_hsla(*stop);
            assert!(
                seed.l >= oklch::LIGHT_BAND.0 - 0.01,
                "seed L {} not re-projected into the light band",
                seed.l
            );
        }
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
    fn translucency_preserves_opaque_zero_and_clamps_to_the_contrast_floor() {
        let opaque = Theme::resolve(&SpaceTheme::default_dark());
        assert_eq!(opaque.translucency, 0.0);
        assert_eq!(opaque.frame_base.a, 1.0);
        assert_eq!(opaque.viewport_top_bg.a, 1.0);
        assert_eq!(opaque.sidebar_alpha, 1.0);
        assert_eq!(opaque.row_scrim.a, 0.0, "no scrim on an opaque frame");
        assert_eq!(
            opaque.row_scrim_hover, opaque.surface_hover,
            "scrimless hover fill is exactly surface_hover"
        );

        let glass = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..SpaceTheme::default_dark()
        });
        assert_eq!(glass.translucency, 1.0);
        // Max glass no longer reaches the raw 0.18 surface: the frame alpha
        // clamps at the contrast-derived floor (the minimum alpha keeping
        // the light ink at APCA-approx Lc 60 over ANY backdrop). For the
        // Midnight seed that floor sits around 0.5.
        assert!((glass.frame_base.a - glass.frame_alpha_floor).abs() < 1e-6);
        assert!(
            glass.frame_alpha_floor > 0.18 && glass.frame_alpha_floor < 1.0,
            "floor {} out of range",
            glass.frame_alpha_floor
        );
        assert!(
            crate::oklch::worst_case_lc(
                Oklch::from_hsla(glass.frame_base).l,
                glass.frame_base.a,
                crate::oklch::l_of_srgb_grey(0.95),
            ) >= crate::oklch::LC_NORMAL_TEXT - 0.5,
            "clamped frame must keep the ink floor over any backdrop"
        );
        assert_ne!(
            hsla_to_rgb_hex(glass.frame_base),
            hsla_to_rgb_hex(opaque.frame_base),
            "glass surface must carry the derived accent tint"
        );
    }

    /// The sidebar-glass knob decouples the sidebar from the frame: past the
    /// frame's translucency it lowers the sidebar surface alpha BELOW the
    /// contrast floor, and the row scrim restores the floor locally
    /// (scrim-over-surface coverage == floor).
    #[test]
    fn sidebar_glass_goes_past_the_floor_with_a_row_scrim() {
        let theme = Theme::resolve(&SpaceTheme {
            translucency: 0.0,
            sidebar_glass: 1.0,
            ..SpaceTheme::default_dark()
        });
        // The frame itself stays opaque (translucency 0)…
        assert_eq!(theme.frame_base.a, 1.0);
        // …while the sidebar surface goes to max glass, unclamped.
        assert!((theme.sidebar_alpha - 0.18).abs() < 1e-6);
        assert!(theme.sidebar_alpha < theme.frame_alpha_floor);
        // The scrim restores the floor exactly where text sits.
        let a = theme.sidebar_alpha;
        let s = theme.row_scrim.a;
        let coverage = s + a - s * a;
        assert!(
            (coverage - theme.frame_alpha_floor).abs() < 1e-3,
            "coverage {coverage} != floor {}",
            theme.frame_alpha_floor
        );
        // Hover/selected fills carry the scrim (they REPLACE the base bg).
        assert!(theme.row_scrim_hover.a > theme.surface_hover.a);
        assert!(theme.row_scrim_active.a > theme.surface_active.a);
    }

    /// The palette knob eases the menu tint toward more glass but the tint
    /// never drops below the palette surface's own contrast floor; knob zero
    /// keeps the baseline recipe alpha for the dark ramp (0.62).
    #[test]
    fn palette_glass_clamps_at_the_palette_floor() {
        let base = Theme::resolve(&SpaceTheme::default_dark());
        assert!((base.palette_tint_alpha - 0.62).abs() < 1e-6);
        let glassy = Theme::resolve(&SpaceTheme {
            palette_glass: 1.0,
            ..SpaceTheme::default_dark()
        });
        assert!(glassy.palette_tint_alpha < base.palette_tint_alpha);
        assert!(
            crate::oklch::worst_case_lc(
                Oklch::from_hsla(glassy.palette_bg).l,
                glassy.palette_tint_alpha,
                Oklch::from_hsla(glassy.text_primary).l,
            ) >= crate::oklch::LC_NORMAL_TEXT - 0.5,
            "palette tint below its contrast floor"
        );
        // Light themes: the floor exceeds the legacy 0.55 baseline — the
        // clamp RAISES the resting tint so dark ink survives a black desktop
        // behind a translucent panel.
        let linen = Theme::resolve(&SpaceTheme::preset_sand());
        assert!(
            linen.palette_tint_alpha > 0.55,
            "light palette tint {} must clamp above the old baseline",
            linen.palette_tint_alpha
        );
    }

    /// Mid-band seeds (Slate-like L) cannot guarantee Lc 60 at ANY alpha
    /// under the approximation, so their glass clamps to (near) opaque —
    /// the slider degrades gracefully instead of shipping illegible chrome.
    #[test]
    fn mid_band_seeds_get_no_unsafe_glass() {
        let slate = PRESETS
            .iter()
            .find(|preset| preset.name == "Slate")
            .expect("Slate preset exists");
        let glass = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..slate.space_theme()
        });
        assert!(
            glass.frame_base.a >= 0.8,
            "mid-band surface alpha {} under its floor",
            glass.frame_base.a
        );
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
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        };
        assert!(custom.next_preset().approx_eq(&ring[1]));
        // A multi-seed theme NEVER matches a single-seed preset, even when
        // its primary coincides with one.
        let mut multi = SpaceTheme::default_dark();
        multi
            .seed_colors
            .push(oklch::constrain(0.28, 0.85, 152.0).to_hsla());
        assert!(!multi.approx_eq(&SpaceTheme::default_dark()));
        assert!(multi.next_preset().approx_eq(&ring[1]));
    }

    /// Ink legibility over the resolved frame, checked in OKLCH lightness
    /// (the perceptual-gap guide: dark bg L < 0.25 wants fg L > 0.75; light
    /// bg L > 0.85 wants fg L < 0.45; everything, including the mid band,
    /// keeps a floor gap). Runs the FLAT single-seed case for all 12 presets
    /// plus a mid-L custom flat seed — the band where legibility is tightest.
    #[test]
    fn ink_lightness_gap_clears_thresholds() {
        let oklch_l = |color: Hsla| Oklch::from_hsla(color).l;
        let check = |theme: &Theme, label: &str| {
            let fg = oklch_l(theme.text_primary);
            // Every frame stop is a background text can sit on (the sidebar
            // spans the whole gradient), so check them all plus the base.
            for bg in theme
                .frame_stops
                .iter()
                .copied()
                .chain(std::iter::once(theme.frame_base))
            {
                let bg = oklch_l(bg);
                if bg < 0.25 {
                    assert!(fg > 0.75, "{label}: fg L {fg} too dark for bg L {bg}");
                }
                if bg > 0.85 {
                    assert!(fg < 0.45, "{label}: fg L {fg} too light for bg L {bg}");
                }
                assert!(
                    (fg - bg).abs() >= 0.32,
                    "{label}: ink gap {} under floor (fg {fg}, bg {bg})",
                    (fg - bg).abs()
                );
            }
        };
        for preset in &PRESETS {
            check(&Theme::resolve(&preset.space_theme()), preset.name);
        }
        // Mid-band flat seed at full dial, dark ink (the auto-suggestion
        // boundary sits at L 0.62 — this is the darkest-ink-on-lightest-bg
        // corner a suggestion-following user can reach).
        let mid_dark = SpaceTheme {
            seed_colors: vec![oklch::constrain(0.58, 1.0, 335.0).to_hsla()],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        };
        check(&Theme::resolve(&mid_dark), "mid-L flat (dark ink)");
        // And the light-ink side of the mid band.
        let mid_light = SpaceTheme {
            seed_colors: vec![oklch::constrain(0.62, 1.0, 145.0).to_hsla()],
            grain: 0.0,
            appearance: Appearance::Light,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        };
        check(&Theme::resolve(&mid_light), "mid-L flat (light ink)");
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
    /// on the interior stop (even offsets put a 3-seed theme's at 0.5).
    #[test]
    fn adjacent_region_slices_agree_at_shared_boundaries() {
        let theme = Theme::resolve(&three_seed_theme());
        let offsets = theme.window_offsets();
        assert_eq!(offsets, vec![0.0, 0.5, 1.0]);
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

        // A boundary exactly ON the interior stop (0.5): both sides resolve
        // the stop color itself.
        let stack = theme.frame_fill_stack(px(0.3 * h), px(0.7 * h), px(h));
        assert_eq!(stack.len(), 2, "band crossing one stop splits in two");
        let above = theme.slice_stops(0.3, 0.5, &offsets);
        let below = theme.slice_stops(0.5, 0.7, &offsets);
        assert_close(eval_slice(&above, 1.0), theme.frame_stops[1]);
        assert_close(eval_slice(&below, 0.0), theme.frame_stops[1]);
    }

    /// A single-seed (flat) theme — the default — slices to the solid
    /// everywhere: every region paints exactly `frame_base`.
    #[test]
    fn solid_theme_slices_are_the_solid() {
        let theme = Theme::default_dark();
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

    /// At t=0 the transition blend IS the source theme: the full gradient (a
    /// 3-stop source blending toward a FLAT destination keeps all three stops,
    /// exactly) and the SOURCE ink.
    #[test]
    fn theme_lerp_t0_preserves_source_gradient_and_ink() {
        let from = Theme::resolve(&three_seed_theme());
        let to = Theme::resolve(&SpaceTheme::preset_sand()); // flat, light
        let out = Theme::lerp(&from, &to, 0.0);
        assert_eq!(out.frame_stops.len(), 3);
        for (blended, original) in out.frame_stops.iter().zip(&from.frame_stops) {
            assert_close(*blended, *original);
        }
        assert_eq!(out.frame_offsets, from.frame_offsets);
        assert!(out.has_gradient(), "gradient must survive frame zero");
        // Ink: bit-identical to the source ramp at progress 0.
        assert_eq!(out.text_primary, from.text_primary);
        assert_eq!(out.text_muted, from.text_muted);
        assert_eq!(out.border, from.border);
        assert_eq!(out.surface_hover, from.surface_hover);
        assert_eq!(out.appearance, from.appearance);
    }

    /// The other endpoint: at t=1 the blend paints the destination —
    /// resampled stops are collinear with the renderer's sRGB gradient mix,
    /// so a knot inserted into the destination's 2-stop gradient sits
    /// exactly on the painted color at that fraction.
    #[test]
    fn theme_lerp_t1_matches_destination_gradient() {
        let from = Theme::resolve(&three_seed_theme());
        let to = Theme::resolve(&SpaceTheme {
            seed_colors: vec![
                oklch::constrain(0.22, 0.70, 288.0).to_hsla(),
                oklch::constrain(0.27, 0.90, 235.0).to_hsla(),
            ],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
            sidebar_glass: 0.0,
            palette_glass: 0.0,
        });
        let out = Theme::lerp(&from, &to, 1.0);
        assert_eq!(out.frame_stops.len(), 3, "max stop count wins");
        assert_close(out.frame_stops[0], to.frame_stops[0]);
        // The inserted middle knot = the renderer's own mix at 0.5, so the
        // 3-stop list paints pixel-identically to the 2-stop original.
        assert_close(out.frame_stops[1], to.frame_color_at(0.5));
        assert_close(out.frame_stops[2], to.frame_stops[1]);
        assert_eq!(out.text_primary, to.text_primary);
        assert_eq!(out.appearance, to.appearance);
    }

    /// Mid-travel the ink actually travels: dark->light at t=0.5 has a text
    /// ramp strictly between the two endpoints', and every blended surface
    /// stays a valid color (no NaN through the achromatic hue-hold).
    #[test]
    fn theme_lerp_ink_travels_with_progress() {
        let from = Theme::default_dark(); // white ink
        let to = Theme::resolve(&SpaceTheme::preset_sand()); // black ink
        let mid = Theme::lerp(&from, &to, 0.5);
        assert!(
            mid.text_primary.l < from.text_primary.l && mid.text_primary.l > to.text_primary.l,
            "ink L {} not between endpoints",
            mid.text_primary.l
        );
        for color in [
            mid.text_primary,
            mid.text_secondary,
            mid.surface_hover,
            mid.border,
            mid.frame_base,
            mid.accent,
        ] {
            assert!(
                color.h.is_finite() && color.s.is_finite() && color.l.is_finite(),
                "non-finite blend: {color:?}"
            );
        }
    }

    /// Full-band slice weights partition the band (they drive flex grow
    /// factors) around the even interior stop (0.5 for three seeds).
    #[test]
    fn window_gradient_weights_partition() {
        let theme = Theme::resolve(&three_seed_theme());
        assert_close(theme.frame_color_at(0.0), theme.frame_stops[0]);
        assert_close(theme.frame_color_at(1.0), theme.frame_stops[2]);
        let stack = theme.frame_fill_stack(px(0.0), px(900.0), px(900.0));
        let total: f32 = stack.iter().map(|(_, weight)| weight).sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert_eq!(stack.len(), 2);
        assert!((stack[0].1 - 0.5).abs() < 1e-5);
        assert_eq!(theme.sidebar_segments().len(), 2);
    }
}
