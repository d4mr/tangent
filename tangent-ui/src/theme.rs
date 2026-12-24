//! Tangent's design-token system.
//!
//! Everything the chrome draws (colors, spacing, radii, type sizes, shadows)
//! resolves from a [`Theme`], which itself derives from a tiny [`SpaceTheme`]
//! input: a LIST of 1..=3 seed colors, each on the OKLCH manifold (see
//! `crate::oklch`), plus a grain detent and an appearance. No literal colors
//! belong anywhere outside this file.
//!
//! Derivation:
//!   stored seeds -> per-seed manifold projection
//!   (`SpaceTheme::manifold_seeds`) -> the frame surface: ONE seed is the
//!   surface, painted with a subtle 135° drift ([`FrameFinish`]); N seeds
//!   paint a vertical gradient through the seeds in listed order at implicit
//!   even offsets (no user offset control) -> contrast-aware text ramp,
//!   white-or-black interaction overlays picked by appearance, borders,
//!   shadows, and an OKLCH-derived accent from the primary (first) seed.
//!
//! The window paints the frame as ONE multi-stop gradient with Secant's GPU
//! grain ([`Theme::frame_paint`]), in [`Theme::grain`]'s `.grain()` units.

use crate::oklch::{self, Oklch};

#[cfg(test)]
thread_local! {
    /// How many resolutions actually ran (the memo's misses), for its tests.
    static UNCACHED_RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
use crate::ui_types::{BoxShadow, Hsla, Pixels, hsla, point, px};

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
/// `seed_colors` is the ordered seed LIST (1..=3 entries; the picker's swatch
/// row edits it). Every seed individually projects onto the OKLCH manifold on
/// read ([`SpaceTheme::manifold_seeds`]) and is constrained on write. One
/// seed = a flat frame; N seeds = a gradient through them at even offsets —
/// gradient stop POSITIONS are always implicit, there is no user offset
/// control. An empty vec falls back to the Midnight default. `grain` is the
/// texture knob's detent value in 0..=1; `translucency` is the one Glass
/// strength in 0..=1.
#[derive(Clone, Debug, PartialEq)]
pub struct SpaceTheme {
    pub seed_colors: Vec<Hsla>,
    pub grain: f32,
    pub appearance: Appearance,
    pub translucency: f32,
}

impl Default for SpaceTheme {
    fn default() -> Self {
        Self::default_dark()
    }
}

impl SpaceTheme {
    /// The default space look: **Midnight**, indigo-black lacquer, seed
    /// `#0f0f21`, no grain, dark ink.
    pub fn default_dark() -> Self {
        PRESETS[0].space_theme()
    }

    /// The maximum seed count a theme carries (the FFI pushes 3 seed words;
    /// the picker's "+" chip stops here).
    pub const MAX_SEEDS: usize = 3;

    /// Recover the manifold position of EVERY stored seed: each constrained
    /// (after projection and appearance re-projection, both applied PER-SEED)
    /// paired with its recovered saturation dial value `s`. Always non-empty
    /// (an empty stored list yields the Midnight default), never longer than
    /// [`Self::MAX_SEEDS`].
    ///
    /// This is the single entry point through which every stored seed lands
    /// back on the manifold. ALL seeds are read, not just the first: a stored
    /// multi-seed theme round-trips intact.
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
        self.seed_colors
            .iter()
            .take(Self::MAX_SEEDS)
            .map(|raw| {
                let (seed, s) = oklch::project_stored(Oklch::from_hsla(*raw));
                let seed = oklch::seed_for_appearance(seed, s, self.appearance);
                (seed, s.min(secant::color::full(seed.l)))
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

    /// Apply a preset's color/appearance/grain recipe without touching the
    /// independently owned Glass knob. This is the sole preset-replacement
    /// transform used by the picker.
    pub fn apply_preset(&mut self, preset: ThemePreset) {
        let translucency = self.translucency.clamp(0.0, 1.0);
        *self = preset.space_theme();
        self.translucency = translucency;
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
        }
    }
}

/// The 12 presets, all on the manifold, shown as a 6×2 grid of flat color chips
/// (a preset is a single-seed flat theme). Index 0 is the default. The two
/// neutrals (Graphite, Fog) are cool-tinted, never grey-brown, which is what
/// keeps them out of mud.
pub const PRESETS: [ThemePreset; 12] = [
    // Midnight is the default, so its depth sets the impression of the whole
    // product: L 0.18, deep. It carries about half the chroma budget there and
    // turns from violet toward indigo ink: black lacquer with colour in it, not
    // a violet panel.
    ThemePreset {
        name: "Midnight",
        l: 0.18,
        s: 0.52,
        h_deg: 280.0,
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
        l: 0.74,
        s: 0.80,
        h_deg: 145.0,
        grain: 0.50,
        appearance: Appearance::Light,
    },
    ThemePreset {
        name: "Clay",
        l: 0.74,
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

/// Fixed, non-user-selectable theme for sealed incognito windows. The
/// near-black ultraviolet hue and high grain are intentionally outside the
/// calmer user preset family, making the privacy boundary visible at a glance.
pub const INCOGNITO_PRESET: ThemePreset = ThemePreset {
    name: "Violet Vault",
    l: 0.16,
    s: 1.0,
    h_deg: 318.0,
    grain: 0.75,
    appearance: Appearance::Dark,
};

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
    /// Every plate inside a panel: a row's hover or armed fill, a field, a
    /// button.
    pub md: Pixels,
    pub lg: Pixels,
    /// Every floating panel (menus, pickers, the command bar, cards, Peek)
    /// wears the island's own corner ([`crate::state::ISLAND_RADIUS`]).
    pub panel: Pixels,
    pub full: Pixels,
}

impl Default for RadiusScale {
    fn default() -> Self {
        Self {
            xs: px(3.0),
            sm: px(4.0),
            md: px(6.0),
            lg: px(8.0),
            panel: px(crate::state::ISLAND_RADIUS),
            full: px(999.0),
        }
    }
}

/// Type scale for the chrome's text hierarchy.
#[derive(Clone, Copy, Debug)]
pub struct TypeScale {
    /// Sidebar tab-row title.
    pub sidebar_row: Pixels,
    /// The smallest type: counts, hosts, hints, a tooltip under a rail dot.
    /// Section headers are row-sized ([`crate::components::section_header`]).
    pub caption: Pixels,
    /// The space name in the sidebar header — the sidebar's strongest identity
    /// element, set clearly above tab-row size.
    pub space_title: Pixels,
    /// The stealth URL pill in the sidebar header.
    pub url_text: Pixels,
    /// Command-palette input line.
    pub palette_input: Pixels,
    /// The empty-state greeting — the only chrome text above 14px.
    pub greeting: Pixels,
}

impl Default for TypeScale {
    fn default() -> Self {
        Self {
            sidebar_row: px(12.0),
            caption: px(10.0),
            space_title: px(13.0),
            url_text: px(11.0),
            palette_input: px(14.0),
            greeting: px(20.0),
        }
    }
}

/// Fixed chrome metrics shared by rendering and content-bounds reporting.
/// The strip and gutter values are px views of the state.rs geometry
/// constants ([`crate::state::TOP_BAR_HEIGHT`] /
/// [`crate::state::EDGE_PADDING`]) — one source, so the paint and the
/// reported page placement cannot drift.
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
            top_bar_height: px(crate::state::TOP_BAR_HEIGHT),
            edge_padding: px(crate::state::EDGE_PADDING),
            island_radius: px(crate::state::ISLAND_RADIUS),
            sidebar_row_height: px(28.0),
        }
    }
}

/// Semantic chrome ink roles. Renderers choose meaning; [`Theme::ink`]
/// remains the single gateway that maps that meaning onto the resolved text
/// ramp. Keeping this projection here prevents two renderers for the same
/// row fact (for example Saved and Today) from choosing raw tokens
/// independently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InkRole {
    RowTitleActive,
    RowTitleInactive,
    RowTitleDormant,
    RowTitleViewedElsewhere,
    SecondaryChrome,
}

/// Fully-resolved design tokens. Everything the UI paints comes from here.
///
/// Cheap to clone; resolve once per space (or on slider change) and cache in
/// window state.
#[derive(Clone, Debug)]
pub struct Theme {
    pub appearance: Appearance,
    /// Continuous light-backdrop weight in `0.0..=1.0` (`0.0` dark, `1.0` light).
    /// Interpolates linearly during space swipes and rail-click color travels so
    /// macOS's behind-window `CABackdropLayer` luminance clamp blends continuously
    /// with the finger instead of snapping on release/commit.
    pub backdrop_lightness: f32,
    /// Stored glass strength (the ONE material knob), clamped to 0..=1.
    /// The WINDOW derives from it: the frame paints its tint at
    /// `secant_kit::chrome::frame_cover` and the sidebar rides the frame exactly. Floating
    /// overlays (palette / menus / picker) are PINNED and do not ride it —
    /// see resolve step 4b.
    pub translucency: f32,
    /// The command-palette / menu glass tint alpha (components::menu_glass):
    /// the fixed contrast-tested recipe alpha (0.62 dark / 0.55 light),
    /// independent of the glass knob (see resolve step 4b).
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
    /// How the stops are painted: the line's angle, a single-seed frame's
    /// drift, and the dark backdrop compensation. Travels with [`Theme::lerp`],
    /// so a space switch has no midpoint pop.
    pub frame_finish: FrameFinish,
    /// The URL strip when it reads as the TOP OF THE VIEWPORT: a neutral
    /// page-top color, not a frame color: white in light, a typical dark-page
    /// tone in dark.
    pub viewport_top_bg: Hsla,
    /// RESOLVED grain in Secant `.grain()` units: already through the
    /// per-appearance ramp (light `0.114·g^1.4`, dark `0.33·g`), NOT the
    /// stored detent `g` (that lives
    /// in [`SpaceTheme::grain`]). See [`resolved_grain`].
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
    /// The space's four identity tones. Small identity marks consume this
    /// through its named roles instead of deriving themselves from the seed.
    pub identity: IdentityRamp,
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
    /// Resolve one semantic ink role through the theme's single text ramp.
    ///
    /// Several roles intentionally share a token today. They remain distinct
    /// roles so a future visual adjustment is made here once rather than at
    /// every renderer, and so call sites never encode token policy.
    pub fn ink(&self, role: InkRole) -> Hsla {
        match role {
            InkRole::RowTitleActive => self.text_primary,
            InkRole::RowTitleInactive => self.text_secondary,
            InkRole::RowTitleDormant | InkRole::RowTitleViewedElsewhere => self.text_muted,
            InkRole::SecondaryChrome => self.text_muted,
        }
    }

    /// The default look: Midnight (velvet indigo, no grain, dark ink).
    pub fn default_dark() -> Self {
        Self::resolve(&SpaceTheme::default_dark())
    }

    /// Derive the full token set from a space's stored theme: per-seed
    /// manifold projection, flat frame for one seed / even-offset gradient
    /// through N seeds, OKLCH accent from the primary seed, perceptual grain
    /// ramp.
    ///
    /// Memoized: a render resolves the frame's target theme and one per
    /// sidebar column, every frame, from inputs that change only when a space
    /// is edited. The memo keys on the whole `SpaceTheme`, so an edited theme
    /// can never be served a stale resolution.
    pub fn resolve(input: &SpaceTheme) -> Self {
        thread_local! {
            static RESOLVED: std::cell::RefCell<std::collections::VecDeque<(SpaceTheme, Theme)>> =
                const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
        }
        // The sidebar asks for every space of the profile in each frame, so
        // this has room for 64 spaces in both appearances. Whatever wasn't
        // asked for the longest goes first: a swipe's blends and the values
        // under a picker's drag, which are new in each frame.
        const ENTRIES: usize = 128;
        if let Some(hit) = RESOLVED.with(|memo| {
            let mut memo = memo.borrow_mut();
            let at = memo.iter().rposition(|(key, _)| key == input)?;
            let entry = memo.remove(at)?;
            let theme = entry.1.clone();
            memo.push_back(entry);
            Some(theme)
        }) {
            return hit;
        }
        let theme = Self::resolve_uncached(input);
        RESOLVED.with(|memo| {
            let mut memo = memo.borrow_mut();
            if memo.len() == ENTRIES {
                memo.pop_front();
            }
            memo.push_back((input.clone(), theme.clone()));
        });
        theme
    }

    fn resolve_uncached(input: &SpaceTheme) -> Self {
        #[cfg(test)]
        UNCACHED_RESOLVES.with(|count| count.set(count.get() + 1));
        let dark = input.appearance.is_dark();
        // The one material knob controls every translucent chrome surface.
        let translucency = input.translucency.clamp(0.0, 1.0);

        // 1) Stored seeds -> constrained manifold seeds (+ recovered dial `s`
        // each), already re-projected across the appearance bands: the seeds
        // ARE the frame stops. One seed = a flat frame; N seeds = a gradient
        // through them at even offsets. Every reachable seed is already a
        // livable surface.
        let seeds = input.manifold_seeds();
        let (seed, seed_s) = seeds[0];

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

        // The accent depends on the polarity, which was decided on the raw
        // seeds.
        let accent = oklch::accent(seed, ink_light).to_hsla();
        // THE MATERIAL KNOB CHANGES OPACITY, NEVER COLOR. The stops are the
        // seeds, exactly as the manifold resolved them, so the frame is as deep
        // at 100% glass as at 0%. Legibility on glass comes from the blur (the
        // host's colourless gaussian backdrop), not from a tint.
        let tinted_stops: Vec<Hsla> = seeds.iter().map(|(seed, _)| seed.to_hsla()).collect();

        // 1c) Frame glass — ONE unclamped tint curve. Zero translucency is
        //     exactly alpha 1, preserving the opaque render byte-for-byte; at
        //     the default the frame has the cover of a floating card's glass
        //     (docs/materials.md). The least tint lives ON THE CURVE
        //     (its max), not in any per-theme contrast clamp: with the
        //     backdrop now a pure colorless gaussian blur (the host's
        //     TangentBlurredView), the BLUR is the legibility mechanism —
        //     Warp's model — and the old per-theme minimum-alpha floors and
        //     scrims are gone. The oklch contrast module stays for ink
        //     polarity (1b above); only its alpha-clamping application died.
        let frame_alpha = secant_kit::chrome::frame_cover(dark, translucency);

        // The painted stop list is the perceptual path between the seeds, not
        // the seeds alone — see [`perceptual_knots`]. Every knot carries the
        // one frame alpha, so the gradient's alpha is constant and the
        // renderer's linear alpha blend along it is exact.
        let frame_stops: Vec<Hsla> = perceptual_knots(&tinted_stops)
            .into_iter()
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
        //    surface (polarity from 1b). Start from the established neutral
        //    greys, preserve each one's converted OKLCH L exactly, then add a
        //    tiny amount of frame-base hue. The per-token gamut clamp matters
        //    most at the light/dark endpoints.
        let neutral_ink = if ink_light {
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
        let frame_hue = Oklch::from_hsla(frame_base).h_deg;
        let tint_ink = |neutral: Hsla, chroma: f32| {
            let neutral_oklch = Oklch::from_hsla(neutral);
            Oklch {
                l: neutral_oklch.l,
                c: chroma.min(oklch::gamut_max_chroma(neutral_oklch.l, frame_hue)),
                h_deg: frame_hue,
            }
            .to_hsla()
        };
        // The four levels above are FIXED lightnesses. Picking the ink
        // direction against LC_UI_MIN (step 1b) only guarantees that
        // text_primary is legible; the quieter levels keep their constant L no
        // matter where the surface actually sits, and on a mid-lightness frame
        // that puts text_muted a few points from its background.
        //
        // Quiet is a design intent; illegible is a defect. Each level keeps its
        // intended L unless that L fails its floor on THIS surface, and is
        // otherwise pushed away from the surface, never past the level above
        // it, so the ramp keeps its order and primary stays the strongest ink.
        //
        // On thin dark glass that surface is the glass over a mid-grey
        // desktop, not the opaque colour: over a white one the quiet words of
        // a near-black Space would drown.
        let surface_l = if dark {
            FrameFinish::resolve(1, true).seen_l(frame_base, (secant_kit::host_band(true).0 + secant_kit::host_band(true).1) * 0.5)
        } else {
            Oklch::from_hsla(frame_base).l
        };
        // The bar is LC_UI_MIN, not LC_NORMAL_TEXT. A mid-lightness surface
        // physically cannot carry Lc 60 — at L 0.525 even pure black tops out
        // near 39 — which is exactly why the flip trigger is documented
        // against 30 and mid-band surfaces "legitimately sit between 30 and
        // 60". Correcting toward 60 would drag every level to the endpoint and
        // flatten the ramp. So: keep the intended lightness, and move only the
        // levels that are actually BROKEN on this surface, only far enough.
        let limit = if ink_light { 1.0 } else { 0.0 };
        // The most contrast this surface can carry from the ink's own side.
        // Sage and Clay sit at L 0.62 with dark ink, which reaches only Lc 51.1
        // there: the design's polarity choice, not a fault.
        let reachable = oklch::worst_case_lc(surface_l, 1.0, limit);

        // PLACE the ramp across that range rather than flooring it at one end.
        // A floor can only push UP, so on a low-headroom surface it drags every
        // token to the same value, and the active and inactive rows look the
        // same. The tokens need to move APART, and some of them have to move
        // down to do it.
        //
        // The fractions are read off a dark frame, where the designed greys
        // already produce a ramp that reads correctly: Midnight reaches 102 /
        // 76.5 / 46.6 out of 110, i.e. about 0.93 / 0.70 / 0.42. Applying those
        // to each surface's reachable range reproduces dark almost exactly and
        // gives Sage a spread ramp instead of one flat colour.
        let place = |fraction: f32, min_lc: f32| (reachable * fraction).max(min_lc);
        let ramp_ink = |desired: Hsla, target_lc: f32, min_lc: f32| -> Hsla {
            let start = Oklch::from_hsla(desired);
            // Walk the axis on the ink's side, surface to endpoint, never
            // across the surface, and take the L whose contrast is closest to
            // the target. Unlike a floor this can move a token DOWN, which is
            // what separates a compressed ramp. The far side is not an option
            // even when it scores: on a mid surface (a Dark-appearance space at
            // L 0.59) near-black reaches the quiet target too, and would put a
            // black muted ink under light primary ink. Two passes, because
            // closest-to-target alone can land a hair UNDER a hard floor.
            // Legibility is never traded for proximity: prefer the admissible
            // candidate nearest the target, and only if the surface admits none
            // at all fall back to its most contrasty point.
            let steps = 128;
            let candidates = (0..=steps).map(|step| {
                surface_l + (limit - surface_l) * (step as f32 / steps as f32)
            });
            let mut best_l = None;
            let mut best_err = f32::INFINITY;
            let mut fallback_l = start.l;
            let mut fallback_lc = f32::NEG_INFINITY;
            for candidate in candidates {
                let lc = oklch::worst_case_lc(surface_l, 1.0, candidate);
                if lc > fallback_lc {
                    fallback_lc = lc;
                    fallback_l = candidate;
                }
                if lc < min_lc {
                    continue;
                }
                let err = (lc - target_lc).abs();
                if err < best_err {
                    best_err = err;
                    best_l = Some(candidate);
                }
            }
            let best_l = best_l.unwrap_or(fallback_l);
            Oklch { l: best_l, ..start }.to_hsla()
        };
        // Muted is SECONDARY CHROME (the New Tab row, empty-state copy), not
        // the inactive tab titles, which inherit primary, so it can be
        // strengthened without touching the active/inactive tab ramp.
        //
        // Aim for LC_QUIET_TEXT, spend up to 75% of the surface's headroom
        // getting there, never fall under the legibility floor. Roomy frames
        // are unaffected and land on 46; the fraction only binds on
        // low-headroom surfaces like Sage, where less would leave New Tab on
        // the bare floor of 30.
        let muted_target = (reachable * 0.75).clamp(oklch::LC_UI_MIN, LC_QUIET_TEXT);
        let (text_primary, text_secondary, text_muted, text_disabled) = (
            tint_ink(
                ramp_ink(neutral_ink.0, place(0.93, LC_QUIET_TEXT), oklch::LC_UI_MIN),
                0.006,
            ),
            tint_ink(
                ramp_ink(
                    neutral_ink.1,
                    ((muted_target + reachable) * 0.5).max(muted_target),
                    oklch::LC_UI_MIN,
                ),
                0.014,
            ),
            tint_ink(
                ramp_ink(neutral_ink.2, muted_target, oklch::LC_UI_MIN),
                0.022,
            ),
            tint_ink(
                ramp_ink(
                    neutral_ink.3,
                    place(0.30, oklch::LC_UI_MIN),
                    oklch::LC_UI_MIN,
                ),
                0.016,
            ),
        );

        // Interaction plates go through the OKLCH constraint, like every other
        // colour in the system, instead of being neutral alpha.
        //
        // Pure black at low alpha darkens what is beneath and keeps its hue.
        // Pure WHITE at low alpha desaturates toward grey, so on a saturated
        // dark frame the active row would go muddy, and because the sidebar is
        // translucent it would look different against different wallpaper.
        // Neutral ink cannot be predictable over an unknown backdrop.
        //
        // `constrain` places the plate on the same aesthetic manifold the seeds
        // use, so its chroma follows c_max(L, H), the curve that already knows
        // yellows carry less than violets, rather than a number picked here. A
        // surface asks for a small fraction of that budget; it is a plate, not
        // an accent.
        const OVERLAY_CHROMA_FRACTION: f32 = 0.22;
        // `constrain` clamps L into the aesthetic band (0.13..=0.93), so
        // these ask for the endpoints and receive the band's edges. At 5-14%
        // alpha that clamp is imperceptible and keeps ONE definition of where
        // colour is allowed to live.
        let overlay_ink = oklch::constrain(
            if ink_light { 0.97 } else { 0.05 },
            OVERLAY_CHROMA_FRACTION,
            frame_hue,
        )
        .to_hsla();
        let surface_hover = overlay_ink.alpha(hover);
        let surface_active = overlay_ink.alpha(active);

        // 4) Panels: ONE graphite material for every floating surface, on the
        // DERIVED ink's side so plate and ramp can never disagree. The space
        // reaches it as a whisper of hue: with the frame's full saturation
        // every menu would wear the space's tint. Richness comes from depth
        // (blur, edge, elevation).
        let frame_chroma = Oklch::from_hsla(frame_base).c;
        let palette_bg = if ink_light {
            Oklch {
                l: 0.215,
                c: (frame_chroma * 0.30).min(0.018),
                h_deg: frame_hue,
            }
        } else {
            Oklch {
                l: 0.972,
                c: (frame_chroma * 0.15).min(0.007),
                h_deg: frame_hue,
            }
        }
        .to_hsla();
        // 4b) Palette material: PINNED, overlays do not ride the glass knob.
        // The knob styles the WINDOW; a palette/menu/picker is a floating
        // surface whose backing must not depend on what it happens to hover
        // over. Over the sidebar the under-stack at high glass is nearly all
        // window transparency, so an eased overlay tint would read as a hole
        // straight to the desktop. The glass feel over overlays comes from the
        // blur backdrop, not from shedding paint: with
        // `components::menu_glass`'s tight luma clamp the backdrop lends
        // colour, never letterforms.
        let palette_tint_alpha: f32 = if ink_light { 0.74 } else { 0.70 };

        // 5) Accent: the PRIMARY (first) seed's hue lifted into a legible band
        // with a floored chroma boost (oklch::accent). 5b) The identity ramp:
        // the space's four tones, resolved once here so no consumer re-derives
        // one from the seed. The soft accent is the first of the roles.
        let identity = IdentityRamp::resolve(seed, seed_s);
        let accent_soft = identity.mark(Oklch::from_hsla(frame_base).l);
        let on_accent = on_accent(accent);

        Self {
            appearance: input.appearance,
            backdrop_lightness: if input.appearance == Appearance::Light { 1.0 } else { 0.0 },
            translucency,
            palette_tint_alpha,
            viewport_top_bg: if input.appearance == Appearance::Light {
                hsla(0.0, 0.0, 1.0, frame_alpha)
            } else {
                hsla(0.0, 0.0, 0.125, frame_alpha)
            },
            frame_stops,
            frame_offsets,
            frame_base,
            frame_finish: FrameFinish::resolve(seeds.len(), dark),
            grain: resolved_grain(input.grain, input.appearance),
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
            identity,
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

    /// The oklch lightness of the frame surface — the argument every identity
    /// role takes. One accessor so no caller re-derives it (and so a caller
    /// painting a mark on a DIFFERENT surface has an obvious signature telling
    /// it to pass that surface's lightness instead).
    pub fn surface_l(&self) -> f32 {
        Oklch::from_hsla(self.frame_base).l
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
    /// Gradient fidelity: the stops blend at the RICHER of the two stop counts,
    /// each endpoint resampled with the renderer's own mix ([`sample_stops`])
    /// so inserted knots are collinear with what the GPU already paints: at t=0
    /// the output is pixel-identical to `from`'s full gradient and at t=1 to
    /// `to`'s.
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
                    sample_stops(&from.frame_stops, frac),
                    sample_stops(&to.frame_stops, frac),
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
        // Material scalars travel linearly.
        out.backdrop_lightness =
            from.backdrop_lightness + (to.backdrop_lightness - from.backdrop_lightness) * t;
        out.translucency = from.translucency + (to.translucency - from.translucency) * t;
        out.palette_tint_alpha =
            from.palette_tint_alpha + (to.palette_tint_alpha - from.palette_tint_alpha) * t;
        // Surfaces.
        out.frame_base = lerp_hsla(from.frame_base, to.frame_base, t);
        out.frame_finish = FrameFinish::lerp(from.frame_finish, to.frame_finish, t);
        out.viewport_top_bg = lerp_hsla(from.viewport_top_bg, to.viewport_top_bg, t);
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
        // Identity ramp: every tone travels, so a mark held at one role stays
        // at that role for the whole transition instead of jumping at the
        // midpoint with the polarity flip.
        out.identity = IdentityRamp {
            tinted_light: lerp_hsla(from.identity.tinted_light, to.identity.tinted_light, t),
            mid_tone: lerp_hsla(from.identity.mid_tone, to.identity.mid_tone, t),
            shaded: lerp_hsla(from.identity.shaded, to.identity.shaded, t),
            shaded_dark: lerp_hsla(from.identity.shaded_dark, to.identity.shaded_dark, t),
        };
        // Accent family.
        out.accent = lerp_hsla(from.accent, to.accent, t);
        out.accent_hover = lerp_hsla(from.accent_hover, to.accent_hover, t);
        out.accent_soft = lerp_hsla(from.accent_soft, to.accent_soft, t);
        // Keep the Save-button label legible against the traveling accent.
        out.on_accent = on_accent(out.accent);
        out
    }

    /// EXACT multi-stop vertical gradient as stacked 2-stop segments, each
    /// paired with a flex weight so callers size them by the gap between
    /// consecutive stops (always the implicit even spacing: stop positions have
    /// no user control).
    ///
    /// A [`FrameSlice`] carries at most two color stops, so an N-seed gradient
    /// renders as N-1 children, segment i filling seed[i] -> seed[i+1] with
    /// weight `offset[i+1] - offset[i]`. Returns one full-weight solid entry
    /// for a single stop.
    pub fn sidebar_segments(&self) -> Vec<(FrameSlice, f32)> {
        // The sidebar rides the frame material exactly, so the stops paint
        // as-is.
        if self.frame_stops.len() < 2 {
            return vec![(FrameSlice::Solid(self.frame_base), 1.0)];
        }
        self.frame_stops
            .windows(2)
            .enumerate()
            .map(|(i, pair)| {
                let weight = (self.frame_offsets[i + 1] - self.frame_offsets[i]).max(0.0001);
                (FrameSlice::Gradient([(pair[0], 0.0), (pair[1], 1.0)]), weight)
            })
            .collect()
    }

    /// The sidebar fill as bands over one shape's full height: each band's
    /// vertical extent `[t0, t1]` (fractions of the height) and its gradient
    /// laid over the WHOLE height, stops at `t0` and `t1`. Painting each
    /// gradient across the whole shape and clipping it to its band gives a
    /// rounded shape the exact multi-stop fill with the shape's own corners,
    /// where stacked square segments would poke past them.
    pub fn fill_bands(&self) -> Vec<(f32, f32, FrameSlice)> {
        if self.frame_stops.len() < 2 {
            return vec![(0.0, 1.0, FrameSlice::Solid(self.frame_base))];
        }
        let offsets = self.window_offsets();
        self.frame_stops
            .windows(2)
            .zip(offsets.windows(2))
            .map(|(pair, t)| (t[0], t[1], FrameSlice::Gradient([(pair[0], t[0]), (pair[1], t[1])])))
            .collect()
    }

    // --- Window-space frame fill (seamless region slicing) -------------------
    //
    // The frame IS one full-window gradient: the UNDERLAY paints it once behind
    // every page (frame/underlay.rs). The slicing below is for a region that
    // must match that fill's colour at its own window-y without being the fill.
    // Each such region slices the SAME window-space vertical gradient to its
    // own bounds: the color it paints at a window-y is identical to the
    // underlay's, so its boundary has no seam.
    //
    // The window-space gradient: `frame_stops` laid vertically with the first
    // stop at the window top and the last at the bottom
    // ([`Theme::window_offsets`], the same normalization the flex weights in
    // [`Theme::sidebar_segments`] imply, so a full-height stack of those
    // renders exactly this gradient).
    //
    // Slices are exact by RE-PARAMETERIZATION, not color sampling: a slice
    // keeps the original stop colors and moves the stop PERCENTAGES (possibly
    // outside 0..=1: the renderer's shaders.wgsl `gradient_color` resolves `(t
    // - p0) / (p1 - p0)` and only then clamps), so the GPU interpolates the
    // identical math a full-height gradient would, in the identical color
    // space.

    /// Normalized window-space stop positions: `frame_offsets` rescaled so
    /// the first stop sits at the window top (0) and the last at the bottom
    /// (1), ascending. Falls back to an even spread when offsets are
    /// missing/degenerate.
    pub(crate) fn window_offsets(&self) -> Vec<f32> {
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
    /// the same mix the renderer applies between gradient stops (its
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
        mix_oklab(self.frame_stops[i], self.frame_stops[i + 1], u)
    }

    /// The frame's stops along its gradient line, with the finish's drift
    /// and before any backdrop compensation: what the frame should look like.
    fn finished_stops(&self) -> Vec<(f32, Hsla)> {
        let finish = self.frame_finish;
        if !self.has_gradient() {
            return vec![(0.0, self.frame_base), (1.0, finish.drifted(self.frame_base, 1.0))];
        }
        self.window_offsets()
            .into_iter()
            .zip(self.frame_stops.iter().copied())
            .map(|(at, stop)| (at, finish.drifted(stop, at)))
            .collect()
    }

    /// The full-window frame as the underlay paints it, directly over the
    /// host's blurred backdrop: one gradient, its stops compensated for the
    /// dark backdrop floor ([`FrameFinish::tint`]), and the grain.
    pub fn frame_paint(&self) -> FramePaint {
        let finish = self.frame_finish;
        FramePaint {
            angle_deg: finish.angle_deg,
            stops: self
                .finished_stops()
                .into_iter()
                .map(|(at, stop)| (at, finish.tint(stop)))
                .collect(),
            grain: self.grain,
        }
    }

    /// The frame for a card painted OVER the frame (the Library's sliding
    /// strip). Its backdrop is the frame itself, already at its target over
    /// a black desktop, so it takes the target colors: the compensated tint
    /// would composite a step lighter. Its grain is scaled by its cover so
    /// that, on the frame's own noise lattice, the two layers add up to the
    /// frame's grain rather than doubling it.
    pub fn frame_card_paint(&self) -> FramePaint {
        FramePaint {
            angle_deg: self.frame_finish.angle_deg,
            stops: self.finished_stops(),
            grain: self.grain * self.frame_base.a,
        }
    }

    /// The window-space frame gradient sliced to the horizontal band `[y0,
    /// y1]`, as (fill, flex weight) entries to stack top-to-bottom. The band
    /// splits at every interior gradient stop, so the composition is EXACT for
    /// any stop count: at any window-y this stack and any other region's slice
    /// resolve the identical color, the invariant that makes separately-painted
    /// frame regions read as one surface. One full-weight solid entry for a
    /// solid theme.
    pub fn frame_fill_stack(&self, y0: Pixels, y1: Pixels, window_height: Pixels) -> Vec<(FrameSlice, f32)> {
        self.frame_fill_slices(f32::from(y0), f32::from(y1), f32::from(window_height))
    }

    /// [`Theme::frame_fill_stack`] in plain lengths: each slice a solid
    /// color or the two `(color, percentage)` stops of a top-to-bottom Oklab
    /// gradient, with its weight. The one source of the band math, which
    /// each renderer maps to its own paints.
    pub fn frame_fill_slices(&self, y0: f32, y1: f32, window_height: f32) -> Vec<(FrameSlice, f32)> {
        if !self.has_gradient() {
            return vec![(FrameSlice::Solid(self.frame_base), 1.0)];
        }
        let height = window_height.max(1.0);
        let t0 = (y0 / height).clamp(0.0, 1.0);
        let t1 = (y1 / height).clamp(0.0, 1.0);
        let band = t1 - t0;
        if band <= f32::EPSILON {
            return vec![(FrameSlice::Solid(self.frame_color_at(t0)), 1.0)];
        }
        let offsets = self.window_offsets();
        let mut cuts = vec![t0];
        cuts.extend(offsets.iter().copied().filter(|&o| o > t0 && o < t1));
        cuts.push(t1);
        let slices: Vec<(FrameSlice, f32)> = cuts
            .windows(2)
            .filter(|pair| pair[1] - pair[0] > f32::EPSILON)
            .map(|pair| {
                (
                    FrameSlice::Gradient(self.slice_stops(pair[0], pair[1], &offsets)),
                    (pair[1] - pair[0]) / band,
                )
            })
            .collect();
        if slices.is_empty() {
            return vec![(FrameSlice::Solid(self.frame_color_at(t0)), 1.0)];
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
    /// [`Theme::frame_fill_slices`] so tests can evaluate the math without
    /// reaching into a renderer's fill type.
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

    /// This theme with a frame that lets nothing through: for someone who
    /// asked macOS for less transparency or more contrast.
    pub fn solid(mut self) -> Self {
        self.translucency = 0.0;
        self.viewport_top_bg.a = 1.0;
        self.frame_base.a = 1.0;
        for stop in &mut self.frame_stops {
            stop.a = 1.0;
        }
        self
    }

    /// Elevation for the complete page card: black at 0.25, 3pt radius, (0,
    /// 1pt) offset, zero spread. Painted by the underlay's island plate and by
    /// miniature island previews.
    pub fn island_shadow(&self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: black().alpha(0.25),
            offset: point(Pixels::default(), px(1.0)),
            blur_radius: px(3.0),
            spread_radius: Pixels::default(),
            inset: false,
        }]
    }

    /// Elevation for the Peek card over its scrim: a tight centred edge, gone
    /// by ~8pt, under a soft, deep, low-opacity drop, so the card reads as
    /// lifted off the receded window rather than cut out of it.
    pub fn peek_card_shadow(&self) -> Vec<BoxShadow> {
        vec![
            BoxShadow {
                color: black().alpha(0.26),
                offset: point(px(0.0), px(28.0)),
                blur_radius: px(72.0),
                spread_radius: px(-10.0),
                inset: false,
            },
            BoxShadow {
                color: black().alpha(0.24),
                offset: point(Pixels::default(), Pixels::default()),
                blur_radius: px(8.0),
                spread_radius: Pixels::default(),
                inset: false,
            },
        ]
    }

    /// The visible boundary between the sidebar and the page card: the frame's
    /// colour with 10% white in display sRGB, so its perceptual step shrinks as
    /// the theme gets lighter.
    pub fn page_plate(&self) -> Hsla {
        let (r, g, b) = hsl_to_rgb(self.frame_base.h, self.frame_base.s, self.frame_base.l);
        let (h, s, l) = rgb_to_hsl(r * 0.90 + 0.10, g * 0.90 + 0.10, b * 0.90 + 0.10);
        // Carry the frame's ALPHA through. `frame_base` encodes the Glass knob
        // as its alpha, and hardcoding 1.0 here made the
        // empty page fully opaque -- the plate lightening is a change of
        // COLOUR, never of transparency.
        hsla(h, s, l, self.frame_base.a)
    }

    /// Sheer luminous veil for the empty-space Landing card (and its matching
    /// top strip cap) over the already-painted window frame underlay.
    ///
    /// The underlay paints the full-window translucent frame gradient behind
    /// Landing; a second `frame_base.a` fill on top would compound to `1 - (1 -
    /// a)^2` and hide the blurred desktop. A low-alpha white veil keeps a
    /// subtle card separation from the sidebar while preserving the full
    /// background translucency, gradient, and grain.
    pub fn landing_plate(&self) -> Hsla {
        let dark = relative_luminance(self.frame_base) < 0.5;
        hsla(0.0, 0.0, 1.0, if dark { 0.05 } else { 0.10 })
    }

    /// Elevation for floating panels (command palette, menus): a soft key
    /// shadow for height and a tight contact shadow that seats the edge.
    pub fn panel_shadow(&self) -> Vec<BoxShadow> {
        let dark = relative_luminance(self.palette_bg) < 0.5;
        vec![
            BoxShadow {
                color: black().alpha(if dark { 0.28 } else { 0.12 }),
                offset: point(px(0.0), px(14.0)),
                blur_radius: px(36.0),
                spread_radius: px(-8.0),
                inset: false,
            },
            BoxShadow {
                color: black().alpha(if dark { 0.14 } else { 0.06 }),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(6.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }

    /// The Peek scrim's colour before its recede alpha: the frame's own hue,
    /// with chroma and lightness capped so a saturated frame does not tint the
    /// page behind a Peek, and dark on a light space too.
    pub fn scrim_base(&self) -> Hsla {
        let frame = Oklch::from_hsla(self.frame_color_at(0.5));
        Oklch {
            l: frame.l.min(0.24),
            c: frame.c.min(0.024),
            h_deg: frame.h_deg,
        }
        .to_hsla()
    }

    /// The Peek's margin controls: (pill, hovered button plate, ink). Solid and
    /// dark, so they read on any scrim.
    pub fn peek_control(&self) -> (Hsla, Hsla, Hsla) {
        let hue = Oklch::from_hsla(self.frame_base).h_deg;
        let disc = |l: f32| {
            Oklch {
                l,
                c: 0.012,
                h_deg: hue,
            }
            .to_hsla()
        };
        (disc(0.17), disc(0.26), hsla(0.0, 0.0, 0.96, 1.0))
    }
}

// --- The gradient contract ---------------------------------------------------

/// Contrast floor for ink that carries READING text (primary, secondary and
/// muted). `LC_UI_MIN` is the "not broken" bar and is too low here. On a dark
/// frame muted reaches Lc 46 with no help, and that reads correctly, so this is
/// measured rather than chosen.
pub const LC_QUIET_TEXT: f32 = 46.0;

/// Maximum hue travel, in degrees, the renderer is asked to cover in ONE hop.
///
/// Oklab is a RECTANGULAR space: interpolating it walks a straight chord
/// through the (a, b) plane, and a chord between two well-separated hues
/// passes close to the neutral axis — the midpoint desaturates. That is
/// better than sRGB's sag in lightness, but it is not the perceptual travel
/// the color system promises, and the harmony constraint makes the bad case
/// REACHABLE ON PURPOSE: a soft-complement arrangement puts adjacent seeds
/// up to 170° apart.
///
/// So the frame gradient does not hand the renderer a long hop at all. The
/// stop list it paints is the POLAR OKLCH path ([`oklch::lerp`], which holds
/// chroma and rotates hue) sampled at knots no further apart than this, and
/// the renderer's job between knots is a short Oklab hop whose chord error is
/// negligible (a 20° hop's chord sits within 1.5% of the arc). Perceptual
/// travel where it matters, one cheap GPU interpolation where it doesn't.
const MAX_HUE_HOP_DEG: f32 = 30.0;

/// Expand a seed list into the knot list the frame actually paints: the polar
/// OKLCH path between consecutive seeds, sampled densely enough that no single
/// renderer hop exceeds [`MAX_HUE_HOP_DEG`]. Returns the seeds unchanged when
/// one hop already suffices (the common analogous case), so a flat or gently
/// stepped theme carries no extra stops.
///
/// Every segment gets the SAME subdivision count, which keeps the expanded
/// list evenly spaced. That is load bearing: [`sample_stops`] — the resampler
/// behind `frame_base` and the swipe morph — reads a stop list as evenly
/// spaced, and a piecewise-even list would silently mis-sample it.
fn perceptual_knots(seeds: &[Hsla]) -> Vec<Hsla> {
    if seeds.len() < 2 {
        return seeds.to_vec();
    }
    let widest = seeds
        .windows(2)
        .map(|pair| {
            let (a, b) = (Oklch::from_hsla(pair[0]), Oklch::from_hsla(pair[1]));
            // An achromatic endpoint contributes no hue travel: `oklch::lerp`
            // holds the other end's hue rather than sweeping through a stored
            // hue that is quantization noise.
            if a.c < oklch::ACHROMATIC_EPS || b.c < oklch::ACHROMATIC_EPS {
                0.0
            } else {
                oklch::hue_delta(b.h_deg, a.h_deg).abs()
            }
        })
        .fold(0.0_f32, f32::max);
    let hops = (widest / MAX_HUE_HOP_DEG).ceil().max(1.0) as usize;
    if hops == 1 {
        return seeds.to_vec();
    }
    let mut knots = Vec::with_capacity((seeds.len() - 1) * hops + 1);
    knots.push(seeds[0]);
    for pair in seeds.windows(2) {
        let (from, to) = (Oklch::from_hsla(pair[0]), Oklch::from_hsla(pair[1]));
        // Two strong light colours stay as strong between them.
        let strength = [from, to].map(|end| secant::color::dial(end.l, end.c, end.h_deg)).into_iter().fold(1.0, f32::max);
        for hop in 1..=hops {
            let knot = oklch::lerp(from, to, hop as f32 / hops as f32);
            // Interior knots are SURFACES the user looks at, so they answer to
            // the aesthetic budget, not merely to the sRGB gamut. Holding
            // chroma across a long travel would otherwise smuggle a color past
            // the constraint curve: a violet -> green sweep crosses the yellows,
            // where the budget is at its harshest (k = 0.55), and a midpoint
            // carrying the endpoints' chroma there is precisely the neon the
            // curve exists to make unreachable. The travel holds chroma as far
            // as the budget allows and no further.
            knots.push(
                Oklch {
                    c: knot.c.min(oklch::constrain(knot.l, strength, knot.h_deg).c),
                    ..knot
                }
                .to_hsla()
                .alpha(pair[1].a),
            );
        }
    }
    knots
}

/// One slice of the window's frame fill ([`Theme::frame_fill_slices`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameSlice {
    Solid(Hsla),
    /// A top-to-bottom gradient between two `(color, percentage)` stops;
    /// percentages may fall outside 0..=1 (the renderer clamps the resolved
    /// fraction, CSS behavior past the end stops).
    Gradient([(Hsla, f32); 2]),
}

/// One full-window frame fill, as plain numbers: a gradient line at a CSS
/// angle, its `(position, color)` stops, and the grain in Secant's units.
#[derive(Clone, Debug, PartialEq)]
pub struct FramePaint {
    pub angle_deg: f32,
    pub stops: Vec<(f32, Hsla)>,
    pub grain: f32,
}

/// How a theme's frame stops are painted. Every field is a scalar so
/// [`Theme::lerp`] can carry it continuously: a swipe between a dark and a
/// light space, or between a flat and a multi-seed one, has no step at its
/// midpoint even though the appearance itself flips there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameFinish {
    /// The gradient line's CSS angle: 135 (top-left to bottom-right) for a
    /// single seed, 180 (top to bottom) for the user's own multi-seed sweep.
    pub angle_deg: f32,
    /// Added to OKLCH L at the far end of the line.
    pub drift_l: f32,
    /// Multiplies OKLCH C at the far end of the line.
    pub drift_c: f32,
    /// Added to the OKLCH hue at the far end of the line, in degrees.
    pub drift_h: f32,
    /// How much of the dark backdrop floor [`FrameFinish::tint`] solves out:
    /// 1 on a dark theme, 0 on a light one.
    pub floor_share: f32,
}

/// The strongest channel a dark frame's tint is raised to on thin glass: about
/// that of a floating card's tint, so that a bright desktop leaves the sidebar
/// as dark as a white page leaves a card.
const THIN_TINT_MAX: f32 = 0.52;

impl FrameFinish {
    fn resolve(seed_count: usize, dark: bool) -> Self {
        let (angle_deg, drift_l, drift_c, drift_h) = match (seed_count, dark) {
            (0 | 1, true) => (135.0, 0.012, 1.03, 14.0),
            (0 | 1, false) => (135.0, -0.012, 1.03, 10.0),
            _ => (180.0, 0.0, 1.0, 0.0),
        };
        Self { angle_deg, drift_l, drift_c, drift_h, floor_share: if dark { 1.0 } else { 0.0 } }
    }

    fn lerp(from: Self, to: Self, t: f32) -> Self {
        if t <= 0.0 {
            return from;
        }
        if t >= 1.0 {
            return to;
        }
        let mix = |a: f32, b: f32| a + (b - a) * t;
        Self {
            angle_deg: mix(from.angle_deg, to.angle_deg),
            drift_l: mix(from.drift_l, to.drift_l),
            drift_c: mix(from.drift_c, to.drift_c),
            drift_h: mix(from.drift_h, to.drift_h),
            floor_share: mix(from.floor_share, to.floor_share),
        }
    }

    /// `stop` drifted `along` (0..=1) the gradient line. The start of the
    /// line and a finish with no drift return the stop bit-for-bit. Chroma
    /// answers to the aesthetic budget, as every other frame knot does, but
    /// never drops below the stop's own.
    fn drifted(self, stop: Hsla, along: f32) -> Hsla {
        if along <= 0.0 || (self.drift_l == 0.0 && self.drift_c == 1.0 && self.drift_h == 0.0) {
            return stop;
        }
        let base = Oklch::from_hsla(stop);
        let l = (base.l + self.drift_l * along).clamp(0.0, 1.0);
        let h_deg = (base.h_deg + self.drift_h * along).rem_euclid(360.0);
        let c = (base.c * (1.0 + (self.drift_c - 1.0) * along)).min(oklch::c_max(l, h_deg).max(base.c));
        Oklch { l, c, h_deg }.to_hsla().alpha(stop.a)
    }

    /// The color to paint at `target.a` so that, over the dark host's backdrop
    /// floor, the composite IS `target`.
    ///
    /// The host clamps a dark window's blurred backdrop up to a floor, so a
    /// raw `target` at partial cover composites toward that near-black and
    /// the frame grows darker and greyer as Glass rises. Solving the blend
    /// (`target = cover·tint + (1 − cover)·floor`, per encoded sRGB channel,
    /// where the compositor blends) keeps the depth exact on a black desktop
    /// and lets a bright wallpaper warm it. Thin glass can't carry a strong
    /// colour whole: the light it adds for a black desktop it adds over a white
    /// one too, under the words. So the tint stops at [`THIN_TINT_MAX`], and the
    /// frame is darker on black, but never another colour. Opaque and light
    /// frames are returned untouched; `floor_share` fades the solve across a dark↔light
    /// travel.
    fn tint(self, target: Hsla) -> Hsla {
        let cover = target.a;
        if self.floor_share <= 0.0 || cover >= 1.0 || cover <= 0.0 {
            return target;
        }
        let floor = (1.0 - cover) * dark_backdrop_floor();
        let (r, g, b) = hsl_to_rgb(target.h, target.s, target.l);
        let wanted = [r, g, b].map(|c| ((c - floor) / cover).max(0.0));
        let most = wanted.into_iter().fold(f32::EPSILON, f32::max);
        let kept = (THIN_TINT_MAX.max(r).max(g).max(b) / most).min(1.0);
        let [r, g, b] = [0, 1, 2].map(|i| {
            let c = [r, g, b][i];
            c + (wanted[i] * kept - c) * self.floor_share
        });
        let (h, s, l) = rgb_to_hsl(r, g, b);
        Hsla { h, s, l, a: cover }
    }

    /// The Oklab lightness of the frame `target` where the host's blur has
    /// lightness `backdrop_l`.
    fn seen_l(self, target: Hsla, backdrop_l: f32) -> f32 {
        let tint = self.tint(target);
        let under = oklch::linear_to_srgb(backdrop_l.powi(3));
        let (r, g, b) = hsl_to_rgb(tint.h, tint.s, tint.l);
        let [r, g, b] = [r, g, b].map(|c| tint.a * c + (1.0 - tint.a) * under);
        let (h, s, l) = rgb_to_hsl(r, g, b);
        Oklch::from_hsla(Hsla { h, s, l, a: 1.0 }).l
    }
}

/// The dark host backdrop's floor as an encoded sRGB channel, from the band
/// the host clamps to (`secant_kit::host_band`, Oklab L, so `L³` is linear).
fn dark_backdrop_floor() -> f32 {
    oklch::linear_to_srgb(secant_kit::host_band(true).0.powi(3))
}

// --- The identity ramp -------------------------------------------------------

/// A space's four identity tones.
///
/// A small identity mark that derives itself from the raw seed holds a private
/// opinion about chroma ceilings and lightness that no other element shares,
/// and they drift. A ramp resolved ONCE per theme and consumed through named
/// roles is how every button and label stays coherent.
///
/// Tones come from [`oklch::identity_ramp`], so each one carries the aesthetic
/// chroma budget at ITS own lightness rather than the seed's chroma dragged
/// somewhere it would go neon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IdentityRamp {
    pub tinted_light: Hsla,
    pub mid_tone: Hsla,
    pub shaded: Hsla,
    pub shaded_dark: Hsla,
}

impl IdentityRamp {
    /// Resolve the ramp for a seed at manifold position `(seed, s)`.
    pub fn resolve(seed: Oklch, s: f32) -> Self {
        let [tinted_light, mid_tone, shaded, shaded_dark] = oklch::identity_ramp(seed, s);
        Self {
            tinted_light: tinted_light.to_hsla(),
            mid_tone: mid_tone.to_hsla(),
            shaded: shaded.to_hsla(),
            shaded_dark: shaded_dark.to_hsla(),
        }
    }

    /// The four tones, light to dark.
    pub fn tones(&self) -> [Hsla; 4] {
        [
            self.tinted_light,
            self.mid_tone,
            self.shaded,
            self.shaded_dark,
        ]
    }

    /// **Role: prominent identity mark.** The active space's rail icon, a ghost
    /// slot's identity tint, any small element whose job is "this belongs to
    /// THIS space" at full emphasis. The tone FURTHEST from the surface it will
    /// be painted on.
    ///
    /// `surface_l` is the oklch lightness of that surface, usually
    /// [`Theme::surface_l`]. Roles are selected against the MEASURED surface
    /// rather than against a light/dark flag, because the flag says nothing in
    /// the mid band: Slate's frame sits at L 0.55, where a role that assumed a
    /// polarity would pick a tone scoring Lc 17 against its own frame.
    pub fn mark(&self, surface_l: f32) -> Hsla {
        self.side(surface_l)
            .into_iter()
            .max_by(|a, b| {
                Self::separation(*a, surface_l).total_cmp(&Self::separation(*b, surface_l))
            })
            .expect("side is never empty")
    }

    /// **Role: recessive identity mark.** The same element at rest: an inactive
    /// rail dot, a low-emphasis identity wash. The NEAREST tone ON THE SAME
    /// SIDE that still clears the UI-component contrast bar, so "quiet" costs
    /// emphasis and never legibility. Where the surface leaves only one legible
    /// tone (a mid-band frame), this IS [`Self::mark`], and the rest/active
    /// distinction is carried by the element's size and shape.
    pub fn mark_quiet(&self, surface_l: f32) -> Hsla {
        let side = self.side(surface_l);
        side.iter()
            .copied()
            .filter(|tone| {
                oklch::worst_case_lc(surface_l, 1.0, Oklch::from_hsla(*tone).l) >= oklch::LC_UI_MIN
            })
            .min_by(|a, b| {
                Self::separation(*a, surface_l).total_cmp(&Self::separation(*b, surface_l))
            })
            .unwrap_or_else(|| self.mark(surface_l))
    }

    /// The tones lying on ONE side of the surface, the side with the most room.
    /// Both roles must come from the same side or the morph between them
    /// crosses the surface itself, and an element mid-transition disappears
    /// into its own background.
    fn side(&self, surface_l: f32) -> Vec<Hsla> {
        let (lighter, darker): (Vec<Hsla>, Vec<Hsla>) = self
            .tones()
            .into_iter()
            .partition(|tone| Oklch::from_hsla(*tone).l >= surface_l);
        let reach = |side: &[Hsla]| {
            side.iter()
                .map(|tone| Self::separation(*tone, surface_l))
                .fold(0.0_f32, f32::max)
        };
        if darker.is_empty() || (!lighter.is_empty() && reach(&lighter) >= reach(&darker)) {
            lighter
        } else {
            darker
        }
    }

    /// **Role: identity mark at a continuous emphasis** `prominence` (0 =
    /// [`Self::mark_quiet`], 1 = [`Self::mark`]). For elements that MORPH
    /// between the two states rather than switching, like the rail's dot↔icon
    /// transition. Travels in OKLCH, the same path every other Tangent color
    /// transition takes.
    pub fn mark_at(&self, surface_l: f32, prominence: f32) -> Hsla {
        lerp_hsla(
            self.mark_quiet(surface_l),
            self.mark(surface_l),
            prominence.clamp(0.0, 1.0),
        )
    }

    /// How far a tone sits from the surface, in oklch lightness.
    fn separation(tone: Hsla, surface_l: f32) -> f32 {
        (Oklch::from_hsla(tone).l - surface_l).abs()
    }
}

// --- Derivation helpers ------------------------------------------------------

/// The strongest grain on a light frame, in Secant `.grain()` units. Secant's
/// grain is a darkening multiply (each texel darkens the surface in proportion
/// to its own value, never lightens it), so a light surface shows every level
/// of it: at `0.114` the 1.0 detent is a cotton-paper tooth, not grey sand.
pub const GRAIN_LIGHT_MAX: f32 = 0.114;

/// The strongest grain on a dark frame. The same multiply on a surface a few
/// levels above black only moves it by a few levels, so the dark ramp needs
/// a larger `a` to register at all: `0.33` gives the 0.75 detent a ~2 level
/// velvet film and the 0.25/0.50 detents a visible tooth, still with zero
/// white specks (multiply cannot lighten).
pub const GRAIN_DARK_MAX: f32 = 0.33;

/// The grain ramp, per appearance, in Secant `.grain()` units.
/// Light is perceptual (`g^1.4`, which spreads the visible change across all
/// detents on a surface where every level shows); dark is linear, because the
/// multiply already compresses it near black and an exponent would leave the
/// low detents invisible.
fn resolved_grain(g: f32, appearance: Appearance) -> f32 {
    let g = g.clamp(0.0, 1.0);
    match appearance {
        Appearance::Light => GRAIN_LIGHT_MAX * g.powf(1.4),
        Appearance::Dark => GRAIN_DARK_MAX * g,
    }
}

/// Label ink for a fill of `accent`: black or white, whichever contrasts more.
/// The WCAG crossover sits near luminance 0.18, not 0.5. Pure inks are what
/// make the better of the two at least 4.58:1 on any fill; near-black and
/// near-white bottom out near 4:1.
fn on_accent(accent: Hsla) -> Hsla {
    let (dark, light) = (hsla(0.0, 0.0, 0.0, 1.0), hsla(0.0, 0.0, 1.0, 1.0));
    let y = relative_luminance(accent);
    let contrast = |ink: Hsla| {
        let i = relative_luminance(ink);
        (i.max(y) + 0.05) / (i.min(y) + 0.05)
    };
    if contrast(dark) >= contrast(light) { dark } else { light }
}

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

/// Component-wise mix in **rectangular Oklab**, the renderer's gradient
/// interpolation, so CPU samples of the frame gradient match GPU-painted
/// gradient neighbors. Endpoints return the stop exactly (no round-trip).
///
/// This mirrors the wgpu renderer's `shaders.wgsl` step for step, and the steps
/// are load bearing: `hsla_to_rgba` -> Oklab, mix all four components (alpha
/// included, exactly as the shader's `mix(color0, color1, t)` does), then back.
/// A midpoint computed any other way is a different color from the one the GPU
/// paints two pixels away, which is the seam [`Theme::frame_color_at`] exists
/// to prevent.
///
/// **There is deliberately NO gamma decode here.** The shader hands
/// `hsla_to_rgba`'s output straight to `linear_srgb_to_oklab` with no transfer
/// function: the color target is `Bgra8Unorm`, NOT an `*Srgb` format, so those
/// values reach the display unchanged and are display-space, not light-linear.
/// A decode and encode around the Oklab step would be colorimetrically proper
/// and would still put a visible seam wherever a CPU-sampled solid meets a
/// GPU-painted gradient.
///
/// The rest of the color system treats an `Hsla` as display-space sRGB
/// (`Oklch::from_hsla` decodes), which is correct for the STOPS: they are
/// painted verbatim onto a non-sRGB target. Only the path BETWEEN stops belongs
/// to the renderer, and only there do we mimic it.
///
/// Rectangular (not polar) is deliberate: it is what the shader does, and what
/// CSS `in oklab` does. Polar OKLCH ([`lerp_hsla`]) holds chroma across the arc
/// and belongs to color TRAVEL (the space-transition morph), where the eye
/// tracks one moving color rather than a static ramp.
fn mix_oklab(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let to_oklab = |color: Hsla| {
        let (r, g, bl) = hsl_to_rgb(color.h, color.s, color.l);
        oklch::linear_srgb_to_oklab(r, g, bl)
    };
    let (al, aa, ab) = to_oklab(a);
    let (bl, ba, bb) = to_oklab(b);
    let mix = |x: f32, y: f32| x + (y - x) * t;
    let (r, g, bl) = oklch::oklab_to_linear_srgb(mix(al, bl), mix(aa, ba), mix(ab, bb));
    let (h, s, l) = rgb_to_hsl(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), bl.clamp(0.0, 1.0));
    Hsla {
        h,
        s,
        l,
        a: mix(a.a, b.a),
    }
}

/// Sample a stop list at `frac` (0..=1, stops evenly spaced) with the
/// RENDERER's mix ([`mix_oklab`]). A knot inserted this way is collinear with
/// the painted gradient, so a stop list resampled to a higher count renders
/// pixel-identically to the original, which is what lets [`Theme::lerp`] carry
/// BOTH endpoint gradients at full fidelity from frame zero of a swipe, and
/// what makes the representative `frame_base` the color the GPU actually paints
/// at the frame's midpoint.
fn sample_stops(stops: &[Hsla], frac: f32) -> Hsla {
    match stops {
        [] => hsla(0.0, 0.0, 0.0, 1.0),
        [only] => *only,
        _ => {
            let x = frac.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = (x.floor() as usize).min(stops.len() - 2);
            mix_oklab(stops[i], stops[i + 1], x - i as f32)
        }
    }
}

/// Ink colors for the frame's URL row, chosen to contrast the row's actual
/// material including its glass alpha. The material can sit over any desktop,
/// so polarity is resolved from the effective composite rather than hue alone.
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
}

impl Theme {
    /// Resolve URL-row ink from the row's material, the EFFECTIVE background: a
    /// translucent frame (glass themes) is judged by its worst-case composite
    /// over the unknown backdrop, in oklch L, not by its own color alone: the
    /// polarity whose worst-case APCA-approximate contrast is higher wins.
    pub fn strip_ink(&self, bg: Hsla) -> StripInk {
        let bg_l = Oklch::from_hsla(bg).l;
        let light_ink_lc = oklch::worst_case_lc(bg_l, bg.a, oklch::l_of_srgb_grey(0.95));
        let dark_ink_lc = oklch::worst_case_lc(bg_l, bg.a, oklch::l_of_srgb_grey(0.10));
        if dark_ink_lc >= light_ink_lc {
            StripInk {
                text: hsla(0.0, 0.0, 0.28, 1.0),
                muted: hsla(0.0, 0.0, 0.45, 1.0),
                hover_fill: hsla(0.0, 0.0, 0.0, 0.05),
                active_fill: hsla(0.0, 0.0, 0.0, 0.09),
            }
        } else {
            // Light ink is pinned to the effective material pole. Primary stays
            // at L 0.95. The URL-rest/placeholder step is L 0.86: strong enough
            // to clear the normal-text bar on saturated mid-L page colours as
            // well as the default Glass material over a bright backdrop.
            // Hover/active remain white at 0.06/0.14.
            StripInk {
                text: hsla(0.0, 0.0, 0.95, 1.0),
                muted: hsla(0.0, 0.0, 0.86, 1.0),
                hover_fill: hsla(0.0, 0.0, 1.0, 0.06),
                active_fill: hsla(0.0, 0.0, 1.0, 0.14),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Every preset's primary-button label clears WCAG AA on its accent, at
    /// rest and midway through a space switch to every other preset.
    #[test]
    fn on_accent_is_legible_on_every_accent() {
        let contrast = |a: Hsla, b: Hsla| {
            let (a, b) = (relative_luminance(a), relative_luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        let themes: Vec<Theme> = PRESETS
            .iter()
            .map(|p| Theme::resolve(&p.space_theme()))
            .collect();
        for (i, from) in themes.iter().enumerate() {
            let ratio = contrast(from.on_accent, from.accent);
            assert!(ratio >= 4.5, "{}: {ratio:.2}:1", PRESETS[i].name);
            for (j, to) in themes.iter().enumerate() {
                let mid = Theme::lerp(from, to, 0.5);
                let ratio = contrast(mid.on_accent, mid.accent);
                assert!(
                    ratio >= 4.5,
                    "{} -> {} midway: {ratio:.2}:1",
                    PRESETS[i].name,
                    PRESETS[j].name,
                );
            }
        }
    }

    #[test]
    fn semantic_ink_roles_have_one_closed_mapping() {
        let theme = Theme::default_dark();
        assert_eq!(theme.ink(InkRole::RowTitleActive), theme.text_primary);
        assert_eq!(theme.ink(InkRole::RowTitleInactive), theme.text_secondary);
        assert_eq!(theme.ink(InkRole::RowTitleDormant), theme.text_muted);
        assert_eq!(
            theme.ink(InkRole::RowTitleViewedElsewhere),
            theme.text_muted
        );
        assert_eq!(theme.ink(InkRole::SecondaryChrome), theme.text_muted);

        assert_ne!(
            theme.ink(InkRole::RowTitleActive),
            theme.ink(InkRole::RowTitleInactive),
            "active and inactive row titles must remain distinct"
        );
        assert_ne!(
            theme.ink(InkRole::RowTitleInactive),
            theme.ink(InkRole::RowTitleDormant),
            "live and dormant row titles must remain distinct"
        );
    }

    #[test]
    fn durable_theme_shape_has_three_seeds() {
        assert_eq!(SpaceTheme::MAX_SEEDS, 3);
    }

    /// Every ink level must clear its floor on the surface it actually sits on.
    /// Sweep the whole L axis: a fixed-L ramp passes on dark and light frames
    /// and fails in the middle.
    #[test]
    fn every_ink_level_clears_its_floor_on_every_surface_lightness() {
        let mut worst: Option<(f32, &str, f32)> = None;
        for step in 0..=40 {
            let l = step as f32 / 40.0;
            let seed = Oklch {
                l,
                c: 0.04,
                h_deg: 95.0,
            }
            .to_hsla();
            let theme = Theme::resolve(&SpaceTheme {
                seed_colors: vec![seed],
                grain: 0.0,
                appearance: if l < 0.5 {
                    Appearance::Dark
                } else {
                    Appearance::Light
                },
                translucency: 0.0,
            });
            let surface_l = Oklch::from_hsla(theme.frame_base).l;
            for (name, ink, floor) in [
                ("primary", theme.text_primary, oklch::LC_UI_MIN),
                ("secondary", theme.text_secondary, oklch::LC_UI_MIN),
                ("muted", theme.text_muted, oklch::LC_UI_MIN),
                ("disabled", theme.text_disabled, oklch::LC_UI_MIN),
            ] {
                let lc = oklch::worst_case_lc(surface_l, 1.0, Oklch::from_hsla(ink).l);
                if lc < floor {
                    let margin = floor - lc;
                    if worst.is_none_or(|(w, _, _)| margin > w) {
                        worst = Some((margin, name, surface_l));
                    }
                }
            }
        }
        assert!(
            worst.is_none(),
            "ink level below its contrast floor: {worst:?} (margin, level, surface L)"
        );
    }

    /// The ramp must stay ORDERED on every surface: primary is the loudest ink,
    /// disabled the quietest. A floor applied per-token could otherwise lift a
    /// quiet token past a loud one.
    ///
    /// And every level sits on primary's SIDE of the surface. Contrast is a
    /// magnitude, so a level on the far side passes every Lc check while
    /// showing black words in a light-ink sidebar.
    #[test]
    fn the_ink_ramp_never_inverts() {
        for step in 0..=40 {
            let l = step as f32 / 40.0;
            for app in [Appearance::Dark, Appearance::Light] {
                let seed = Oklch {
                    l,
                    c: 0.04,
                    h_deg: 95.0,
                }
                .to_hsla();
                let th = Theme::resolve(&SpaceTheme {
                    seed_colors: vec![seed],
                    grain: 0.0,
                    appearance: app,
                    translucency: 0.0,
                });
                let s = Oklch::from_hsla(th.frame_base).l;
                let lc = |c: Hsla| oklch::worst_case_lc(s, 1.0, Oklch::from_hsla(c).l);
                let (p, sec, m) = (
                    lc(th.text_primary),
                    lc(th.text_secondary),
                    lc(th.text_muted),
                );
                let above = Oklch::from_hsla(th.text_primary).l > s;
                for (name, ink) in [
                    ("secondary", th.text_secondary),
                    ("muted", th.text_muted),
                    ("disabled", th.text_disabled),
                ] {
                    let ink_l = Oklch::from_hsla(ink).l;
                    assert_eq!(
                        ink_l > s,
                        above,
                        "{name} L {ink_l:.3} is across surface {s:.3} from primary ({app:?})"
                    );
                }
                assert!(
                    p >= sec - 0.5 && p >= m - 0.5,
                    "primary {p:.1} is weaker than secondary {sec:.1} / muted {m:.1} \
                     at surface {s:.3} ({app:?})"
                );
            }
        }
    }

    /// Tangent's page plate is the Space theme composited with 10% white in
    /// display sRGB. The perceptual delta is deliberately theme-dependent
    /// rather than held to an APCA floor.
    #[test]
    fn the_page_plate_tracks_arcs_theme_derived_surface() {
        for preset in &PRESETS {
            let theme = Theme::resolve(&preset.space_theme());
            let (r, g, b) = hsl_to_rgb(theme.frame_base.h, theme.frame_base.s, theme.frame_base.l);
            let (h, s, l) = rgb_to_hsl(r * 0.90 + 0.10, g * 0.90 + 0.10, b * 0.90 + 0.10);
            let expected = hsla(h, s, l, 1.0);
            let actual = theme.page_plate();
            for (label, got, want) in [
                ("h", actual.h, expected.h),
                ("s", actual.s, expected.s),
                ("l", actual.l, expected.l),
                ("a", actual.a, expected.a),
            ] {
                assert!(
                    (got - want).abs() < 1e-5,
                    "{}: page-plate {label} {got} != 10% white composite {want}",
                    preset.name
                );
            }
        }
    }

    #[test]
    fn incognito_theme_is_fixed_and_outside_user_presets() {
        assert_eq!(INCOGNITO_PRESET.name, "Violet Vault");
        assert_eq!(INCOGNITO_PRESET.appearance, Appearance::Dark);
        assert!((INCOGNITO_PRESET.l - 0.16).abs() < f32::EPSILON);
        assert!((INCOGNITO_PRESET.s - 1.0).abs() < f32::EPSILON);
        assert!((INCOGNITO_PRESET.h_deg - 318.0).abs() < f32::EPSILON);
        assert!((INCOGNITO_PRESET.grain - 0.75).abs() < f32::EPSILON);
        assert!(
            PRESETS
                .iter()
                .all(|preset| preset.name != INCOGNITO_PRESET.name),
            "the sealed theme must not enter the user-selectable preset ring"
        );
    }

    /// The painted stop list is evenly spaced, spans the full sweep, and lands
    /// each of the `seed_count` seeds exactly on its own even offset with the
    /// expected color. Every knot between them is interior travel.
    #[track_caller]
    fn assert_seed_anchored(theme: &Theme, seed_count: usize, seed_hexes: &[&str]) {
        let stops = theme.frame_stops.len();
        assert_eq!(theme.frame_offsets.len(), stops);
        assert_eq!(theme.frame_offsets, even_offsets(stops), "knots stay even");
        assert_eq!(
            (stops - 1) % (seed_count - 1),
            0,
            "{stops} stops cannot anchor {seed_count} seeds"
        );
        let hops = (stops - 1) / (seed_count - 1);
        for (index, hex) in seed_hexes.iter().enumerate() {
            assert_hexish(theme.frame_stops[index * hops], hex);
            let expected_offset = index as f32 / (seed_count - 1) as f32;
            assert!(
                (theme.frame_offsets[index * hops] - expected_offset).abs() < 1e-5,
                "seed {index} drifted off its offset"
            );
        }
    }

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
        }
    }

    /// The default theme is Midnight: ONE seed, so the frame is FLAT `#0f0f21`
    /// everywhere, accent `#989ee2`.
    #[test]
    fn default_dark_is_flat_midnight() {
        let theme = Theme::default_dark();
        assert_hexish(theme.frame_base, "#0f0f21");
        assert_eq!(theme.frame_stops.len(), 1);
        assert_hexish(theme.frame_stops[0], "#0f0f21");
        assert_eq!(theme.frame_offsets, vec![0.0]);
        assert_hexish(theme.accent, "#989ee2");
        assert_eq!(theme.grain, 0.0);
        // Interaction overlays are CONSTRAINED, not neutral: a white plate
        // desaturates a saturated frame toward grey, and with the sidebar
        // translucent it desaturates the desktop behind it too. Assert the
        // alphas, and that the plate carries the frame's hue rather than being
        // colourless.
        assert_eq!(theme.surface_hover.a, 0.06);
        assert_eq!(theme.surface_active.a, 0.14);
        assert_eq!(theme.input_bg.a, 0.08);
        assert_eq!(theme.border.a, 0.10);
        let frame_hue = Oklch::from_hsla(theme.frame_base).h_deg;
        let plate = Oklch::from_hsla(theme.surface_active);
        assert!(
            plate.c > 0.0,
            "a colourless plate is what washed the purple frame to grey"
        );
        assert!(
            (plate.h_deg - frame_hue).abs() < 1.0,
            "plate must carry the frame's hue"
        );
        assert!(plate.l >= 0.92, "light ink lightens on a dark frame");
        let primary = Oklch::from_hsla(theme.text_primary);
        // The ink ramp is PLACED on this surface's reachable contrast rather
        // than pinned to a fixed grey, so assert what the token promises:
        // near-maximum contrast on a dark frame.
        let surface_l = Oklch::from_hsla(theme.frame_base).l;
        let primary_lc = oklch::worst_case_lc(surface_l, 1.0, primary.l);
        let reachable = oklch::worst_case_lc(surface_l, 1.0, 1.0);
        assert!(
            primary_lc >= reachable * 0.90,
            "primary Lc {primary_lc} should be near this surface's reachable {reachable}"
        );
        assert!((primary.c - 0.006).abs() < 2e-5);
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
        });
        // The SEEDS are the endpoints and the interior anchors of the painted
        // stop list; the list itself carries the perceptual knots between them
        // ([`perceptual_knots`]), so its length is a function of how far the
        // hues travel, not of the seed count. What must hold is that the list
        // is evenly spaced and that each seed still lands exactly on its own
        // even offset — that is what makes the gradient pass THROUGH the
        // colors the user picked.
        assert_seed_anchored(&two, 2, &["#1a1535", "#082a3b"]);
        assert!(two.has_gradient());

        // Three seeds: the middle seed sits at 0.5 and is frame_base.
        let three = Theme::resolve(&three_seed_theme());
        assert_seed_anchored(&three, 3, &["#1a1535", "#0c3119", "#3f1319"]);
        assert_hexish(three.frame_base, "#0c3119");
        // Every stop individually satisfies the constraint manifold.
        for stop in &three.frame_stops {
            let seed = Oklch::from_hsla(*stop);
            assert!(seed.c <= oklch::c_max(seed.l, seed.h_deg) + 1e-3);
        }
    }

    /// Every preset seed keeps its hex (±1/255).
    #[test]
    fn presets_keep_their_hexes() {
        let expected: [(&str, &str); 12] = [
            ("Midnight", "#0f0f21"),
            ("Deep Sea", "#082a3b"),
            ("Pine", "#0c3119"),
            ("Merlot", "#3f1319"),
            ("Slate", "#617194"),
            ("Mauve", "#8d7086"),
            ("Sage", "#a0b0a0"),
            ("Clay", "#c0a397"),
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
            assert!(
                [0.0, 0.25, 0.5, 0.75, 1.0]
                    .iter()
                    .any(|d| (preset.grain - d).abs() < 1e-6)
            );
        }
        assert!(PRESETS.iter().any(|p| p.appearance == Appearance::Light));
        assert!(PRESETS.iter().any(|p| p.appearance == Appearance::Dark));
    }

    /// Light and Dark themes must NEVER enter a split-polarity zone where
    /// Secant flips to white ink / dark glass while `tangent-ui` stays black
    /// text (or vice versa), across every preset, every reachable depth, and
    /// every glass translucency.
    #[test]
    fn tangent_and_secant_polarities_always_agree() {
        let check = |label: &str, space: &SpaceTheme| {
            let resolved = Theme::resolve(space);
            let spec = crate::frame::secant_overlay::theme_spec(&resolved);
            let secant_theme = secant::theme::Theme::resolve(spec);
            let want_dark = space.appearance.is_dark();
            assert_eq!(
                secant_theme.dark, want_dark,
                "{label}: secant::theme::Theme.dark ({}) disagreed with appearance {:?}",
                secant_theme.dark, space.appearance
            );
            let text_is_light = Oklch::from_hsla(resolved.text_primary).l > 0.5;
            assert_eq!(
                text_is_light, want_dark,
                "{label}: tangent-ui text_primary polarity ({text_is_light}) disagreed with appearance {:?}",
                space.appearance
            );
            let (lo, hi) = crate::frame::secant_overlay::composite_band(&resolved, want_dark);
            let secant_ink = secant_theme.ink_over(secant::theme::Ink::Primary, lo, hi).color;
            let secant_ink_light = secant_ink.l > 0.5;
            assert_eq!(
                secant_ink_light, want_dark,
                "{label}: secant Ink::Primary over ({lo:.3}..{hi:.3}) flipped polarity (L={:.3})",
                secant_ink.l
            );
        };

        for preset in &PRESETS {
            for translucency in [0.0_f32, 0.5, 1.0] {
                let mut space = preset.space_theme();
                space.translucency = translucency;
                check(&format!("preset {} glass={translucency}", preset.name), &space);
            }
        }
        // Sweep extreme depths (including legacy mid-band L=0.55 under Light!)
        for appearance in [Appearance::Light, Appearance::Dark] {
            for l in [0.08_f32, 0.17, 0.45, 0.55, 0.62, 0.68, 0.72, 0.82, 0.93] {
                for h_deg in [15.0_f32, 85.0, 145.0, 235.0, 280.0] {
                    for translucency in [0.0_f32, 0.75, 1.0] {
                        let space = SpaceTheme {
                            seed_colors: vec![oklch::constrain(l, 1.0, h_deg).to_hsla()],
                            grain: 0.0,
                            appearance,
                            translucency,
                        };
                        check(
                            &format!("{appearance:?} raw_l={l} h={h_deg} glass={translucency}"),
                            &space,
                        );
                    }
                }
            }
        }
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

    /// Any stored seed projects onto the manifold: chroma lands under the
    /// budget, hue preserved. A neon seed must not produce a neon frame.
    #[test]
    fn stored_seeds_project_onto_the_manifold() {
        let neon = SpaceTheme {
            seed_colors: vec![hsla(0.33, 1.0, 0.5, 1.0)],
            grain: 0.0,
            appearance: Appearance::Dark,
            translucency: 0.0,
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
        assert_hexish(theme.frame_base, "#d2d4e5");
        assert_eq!(theme.frame_stops.len(), 1, "still flat under Light");
        assert!(relative_luminance(theme.frame_base) > 0.5);
        // Overlays flip to the dark end of the manifold; text ink darkens.
        // 0.13 rather than 0 because `constrain` clamps L to the aesthetic
        // band -- the manifold deliberately excludes pure black and white,
        // and at 5-14% alpha that difference is imperceptible.
        assert!(Oklch::from_hsla(theme.surface_hover).l <= 0.14);
        assert!(theme.text_primary.l < 0.5);

        // A native light preset resolves light without any re-projection.
        let linen = Theme::resolve(&SpaceTheme::preset_sand());
        assert!(relative_luminance(linen.frame_base) > 0.5);

        // Multi-seed: EVERY dark-band seed crosses to the light band.
        let mut multi = three_seed_theme();
        multi.appearance = Appearance::Light;
        let resolved = Theme::resolve(&multi);
        for stop in &resolved.frame_stops {
            let seed = Oklch::from_hsla(*stop);
            assert!(
                seed.l >= oklch::LIGHT_BAND.0 - 0.01,
                "seed L {} not re-projected into the light band",
                seed.l
            );
        }
    }

    /// The grain ramp, in Secant `.grain()` units, per appearance: light
    /// 0.114·g^1.4 (paper tooth, never grey sand), dark 0.33·g (linear, so the
    /// low detents register under the multiply). Midnight stays grain-free so
    /// existing spaces keep matching their preset chip.
    #[test]
    fn grain_ramp_is_perceptual() {
        let layer = |g: f32, appearance: Appearance| {
            let mut theme = SpaceTheme::default_dark();
            theme.appearance = appearance;
            theme.grain = g;
            Theme::resolve(&theme).grain
        };
        for (appearance, detents) in [
            (Appearance::Light, [0.0163, 0.0432, 0.0761, 0.1140]),
            (Appearance::Dark, [0.0825, 0.1650, 0.2475, 0.3300]),
        ] {
            assert_eq!(layer(0.0, appearance), 0.0);
            for (g, want) in [0.25, 0.50, 0.75, 1.00].into_iter().zip(detents) {
                let got = layer(g, appearance);
                assert!((got - want).abs() < 0.0005, "{appearance:?} {g}: {got} != {want}");
            }
        }
        assert_eq!(PRESETS[0].grain, 0.0);
        assert_eq!(Theme::default_dark().frame_paint().grain, 0.0);
    }

    /// A dark↔light swipe carries the resolved grain linearly: no pop at the
    /// appearance flip.
    #[test]
    fn grain_lerps_across_appearances() {
        let dark = Theme::resolve(&SpaceTheme { grain: 0.75, ..SpaceTheme::default_dark() });
        let mut light_in = SpaceTheme { grain: 0.75, ..SpaceTheme::default_dark() };
        light_in.appearance = Appearance::Light;
        let light = Theme::resolve(&light_in);
        let at = |t: f32| Theme::lerp(&dark, &light, t).grain;
        for t in [0.0, 0.25, 0.49, 0.5, 0.51, 0.75, 1.0] {
            let want = dark.grain + (light.grain - dark.grain) * t;
            assert!((at(t) - want).abs() < 1e-6, "t={t}: {} != {want}", at(t));
        }
    }

    fn glass(theme: SpaceTheme, translucency: f32) -> Theme {
        Theme::resolve(&SpaceTheme { translucency, ..theme })
    }

    /// `stop` composited over an encoded sRGB backdrop, as 0..=255 channels.
    fn over(stop: Hsla, backdrop: [f32; 3]) -> [f32; 3] {
        let (r, g, b) = hsl_to_rgb(stop.h, stop.s, stop.l);
        let mix = |c: f32, under: f32| (stop.a * c + (1.0 - stop.a) * under) * 255.0;
        [mix(r, backdrop[0]), mix(g, backdrop[1]), mix(b, backdrop[2])]
    }

    fn assert_channels(actual: [f32; 3], expected: [f32; 3], tolerance: f32, what: &str) {
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() <= tolerance, "{what}: {actual:?} vs {expected:?}");
        }
    }

    /// A single seed drifts along a 135° line: a step lighter in dark and a
    /// step darker in light, a little more chroma, and on in hue. The start
    /// of the line is the seed itself.
    #[test]
    fn a_single_seed_frame_drifts_diagonally() {
        for (space, dl, dh) in [
            (SpaceTheme::default_dark(), 0.012, 14.0),
            (SpaceTheme::preset_sand(), -0.012, 10.0),
        ] {
            let theme = Theme::resolve(&space);
            assert!(!theme.has_gradient(), "the stored stops stay one flat seed");
            let paint = theme.frame_paint();
            assert_eq!(paint.angle_deg, 135.0);
            assert_eq!(paint.stops.len(), 2);
            assert_eq!(paint.stops[0], (0.0, theme.frame_base));
            let (top, bottom) = (Oklch::from_hsla(theme.frame_base), Oklch::from_hsla(paint.stops[1].1));
            assert_eq!(paint.stops[1].0, 1.0);
            assert!((bottom.l - (top.l + dl)).abs() < 0.002, "L {} from {}", bottom.l, top.l);
            assert!((oklch::hue_delta(bottom.h_deg, top.h_deg) - dh).abs() < 1.5, "hue {} from {}", bottom.h_deg, top.h_deg);
            assert!(bottom.c >= top.c * 0.97 && bottom.c <= top.c * 1.05, "C {} from {}", bottom.c, top.c);
        }
    }

    /// The user's own multi-seed sweep is untouched: vertical, every stop
    /// exactly where the theme put it.
    #[test]
    fn a_multi_seed_frame_keeps_its_vertical_gradient() {
        let theme = Theme::resolve(&three_seed_theme());
        let paint = theme.frame_paint();
        assert_eq!(paint.angle_deg, 180.0);
        let expected: Vec<(f32, Hsla)> = theme.window_offsets().into_iter().zip(theme.frame_stops.iter().copied()).collect();
        assert_eq!(paint.stops, expected);
    }

    /// The finish travels with the theme: no step anywhere along a
    /// dark-to-light travel, including the midpoint where the appearance
    /// flips, and both ends are the endpoints' own paint.
    #[test]
    fn the_frame_finish_has_no_pop_across_a_dark_to_light_travel() {
        let from = glass(SpaceTheme::default_dark(), 0.46);
        let to = glass(SpaceTheme::preset_sand(), 0.46);
        assert_eq!(Theme::lerp(&from, &to, 0.0).frame_paint(), from.frame_paint());
        assert_eq!(Theme::lerp(&from, &to, 1.0).frame_finish, to.frame_finish);

        let channels = |t: f32| {
            let paint = Theme::lerp(&from, &to, t).frame_paint();
            paint.stops.iter().map(|(_, stop)| over(*stop, [0.0; 3])).collect::<Vec<_>>()
        };
        let (before, after) = (channels(0.4999), channels(0.5001));
        for (a, b) in before.iter().zip(&after) {
            assert_channels(*a, *b, 0.5, "the midpoint");
        }
        let steps = 400;
        let mut previous = channels(0.0);
        for step in 1..=steps {
            let next = channels(step as f32 / steps as f32);
            for (a, b) in previous.iter().zip(&next) {
                assert_channels(*a, *b, 2.5, "a travel step");
            }
            previous = next;
        }
    }

    /// A flat frame travelling to a multi-seed one starts as the flat
    /// frame's diagonal and ends as the sweep's vertical.
    #[test]
    fn the_frame_finish_travels_between_flat_and_multi_seed() {
        let flat = Theme::default_dark();
        let multi = Theme::resolve(&three_seed_theme());
        let start = Theme::lerp(&flat, &multi, 0.0).frame_paint();
        assert_eq!(start.angle_deg, 135.0);
        assert_close(start.stops[0].1, flat.frame_paint().stops[0].1);
        assert_close(start.stops.last().unwrap().1, flat.frame_paint().stops[1].1);
        let end = Theme::lerp(&flat, &multi, 1.0).frame_paint();
        assert_eq!(end.angle_deg, 180.0);
        assert_close(end.stops[0].1, multi.frame_paint().stops[0].1);
        assert_close(end.stops.last().unwrap().1, multi.frame_paint().stops.last().unwrap().1);
    }

    /// The floor the tint solves against is the host's clamp, not a copy.
    #[test]
    fn the_dark_floor_is_the_hosts_clamp() {
        assert!((dark_backdrop_floor() - 0.00662).abs() < 0.0001, "{}", dark_backdrop_floor());
    }

    /// Midnight at the default glass: exactly its own color over a black
    /// desktop, and the wallpaper's own warm brown over a saturated orange one
    /// (as the host's clamp delivers it).
    #[test]
    fn the_dark_tint_reproduces_the_target_over_the_floor() {
        let theme = glass(SpaceTheme::default_dark(), 0.46);
        let cover = theme.frame_base.a;
        assert!((cover - 0.2417).abs() < 1e-4);
        assert_eq!(hsla_to_rgb_hex(theme.frame_base), "#0f0f21");
        let tint = theme.frame_paint().stops[0].1;
        assert_eq!(tint.a, cover, "the solve keeps the cover");

        let floor = dark_backdrop_floor();
        assert_channels(over(tint, [floor; 3]), [15.0, 15.0, 33.0], 0.5, "over black");
        let orange = [99.0 / 255.0, 41.0 / 255.0, 0.0];
        assert_channels(over(tint, orange), [88.0, 45.0, 32.0], 1.0, "over orange");
    }

    /// A strongly coloured Space keeps its hue where thin glass can't carry
    /// all of its colour: violet is never mauve.
    #[test]
    fn a_strong_colour_keeps_its_hue_on_thin_glass() {
        for hex in [0x3b2a5cff, 0x1d4a2fff, 0x5e3517ff, 0x544913ff] {
            let theme = glass(SpaceTheme { seed_colors: vec![hsla_from_rgba_u32(hex).unwrap()], ..SpaceTheme::default_dark() }, 0.46);
            let [r, g, b] = over(theme.frame_paint().stops[0].1, [dark_backdrop_floor(); 3]).map(|c| c / 255.0);
            let hue = |color: Hsla| Oklch::from_hsla(color).h_deg;
            let (h, s, l) = rgb_to_hsl(r, g, b);
            let turned = oklch::hue_delta(hue(Hsla { h, s, l, a: 1.0 }), hue(theme.frame_base)).abs();
            assert!(turned < 6.0, "{hex:08x}: the hue turned by {turned}");
        }
    }

    /// The sidebar's words read over the brightest desktop the host lets
    /// through, in the default Space and in strongly coloured ones.
    #[test]
    fn words_read_on_thin_dark_glass_over_a_white_desktop() {
        for hex in [0x0f0f21ff, 0x3b2a5cff, 0x1d4a2fff, 0x5e3517ff, 0x544913ff] {
            let theme = glass(SpaceTheme { seed_colors: vec![hsla_from_rgba_u32(hex).unwrap()], ..SpaceTheme::default_dark() }, 0.46);
            let on = theme.frame_finish.seen_l(theme.frame_base, secant_kit::host_band(true).1);
            let lc = |ink: Hsla| oklch::lc_approx(Oklch::from_hsla(ink).l, on).abs();
            let words = [theme.text_primary, theme.text_secondary, theme.text_muted].map(lc);
            assert!(words[0] >= 70.0 && words[1] >= 55.0 && words[2] >= oklch::LC_UI_MIN, "{hex:08x} on {on:.2}: {words:.0?}");
        }
    }

    /// Opaque glass and light themes paint the target itself.
    #[test]
    fn opaque_and_light_frames_are_not_compensated() {
        let opaque = Theme::default_dark();
        assert_eq!(opaque.frame_paint().stops[0].1, opaque.frame_base);
        let light = glass(SpaceTheme::preset_sand(), 0.46);
        assert_eq!(light.frame_paint().stops[0].1, light.frame_base);
    }

    /// The Library's card lies over the frame, so it paints the target: over
    /// a black desktop card-on-frame IS the frame. The compensated tint would
    /// composite a visible step lighter.
    #[test]
    fn the_card_over_the_frame_matches_the_frame() {
        let theme = glass(SpaceTheme::default_dark(), 0.46);
        let floor = dark_backdrop_floor();
        let frame = theme.frame_paint();
        let card = theme.frame_card_paint();
        assert_eq!(card.angle_deg, frame.angle_deg);
        for ((_, under), (_, top)) in frame.stops.iter().zip(&card.stops) {
            let shown = over(*under, [floor; 3]).map(|c| c / 255.0);
            assert_channels(over(*top, shown), over(*under, [floor; 3]), 0.5, "card on frame");
        }
    }

    /// The card's grain and the frame's, on one lattice, sum to the frame's.
    #[test]
    fn the_card_grain_does_not_double_the_frames() {
        let theme = glass(SpaceTheme { grain: 0.5, ..SpaceTheme::default_dark() }, 0.46);
        let (frame, card) = (theme.frame_paint().grain, theme.frame_card_paint().grain);
        let cover = theme.frame_base.a;
        assert!(((1.0 - cover) * frame + card - frame).abs() < 1e-6);
    }

    #[test]
    fn glass_v2_preserves_opaque_zero_and_uses_the_unclamped_frame_curve() {
        let opaque = Theme::resolve(&SpaceTheme::default_dark());
        assert_eq!(opaque.translucency, 0.0);
        assert_eq!(opaque.frame_base.a, 1.0);
        assert_eq!(opaque.viewport_top_bg.a, 1.0);

        let glass = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..SpaceTheme::default_dark()
        });
        assert_eq!(glass.translucency, 1.0);
        assert!((glass.frame_base.a - 0.10).abs() < 1e-6);
        assert!(
            glass
                .frame_stops
                .iter()
                .all(|stop| (stop.a - 0.10).abs() < 1e-6)
        );
        // The material knob moves ALPHA and nothing else: a deep theme stays
        // exactly as deep at full glass, so the RGB is required to be identical
        // and only `a` differs.
        assert_eq!(
            hsla_to_rgb_hex(glass.frame_base),
            hsla_to_rgb_hex(opaque.frame_base),
            "the material knob must change opacity only, never colour"
        );
        // Solid is the frame at no glass.
        let solid = glass.solid();
        assert_eq!((solid.translucency, &solid.frame_stops, solid.frame_paint()), (0.0, &opaque.frame_stops, opaque.frame_paint()));
        assert_eq!((solid.frame_base, solid.viewport_top_bg), (opaque.frame_base, opaque.viewport_top_bg));
    }

    #[test]
    fn overlay_tint_is_pinned_and_never_rides_the_glass_knob() {
        // Overlays float over unknowable backing (over the sidebar at high
        // glass the under-stack is nearly pure window transparency), so their
        // tint must be knob-independent — the glass knob styles the window,
        // never the surfaces above it.
        let base = Theme::resolve(&SpaceTheme::default_dark());
        assert!((base.palette_tint_alpha - 0.74).abs() < 1e-6);
        let glassy = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..SpaceTheme::default_dark()
        });
        assert_eq!(glassy.palette_tint_alpha, base.palette_tint_alpha);

        let linen = Theme::resolve(&SpaceTheme::preset_sand());
        assert!((linen.palette_tint_alpha - 0.70).abs() < 1e-6);
        let linen_glass = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..SpaceTheme::preset_sand()
        });
        assert_eq!(linen_glass.palette_tint_alpha, linen.palette_tint_alpha);
    }

    #[test]
    fn xs_page_card_shadow_is_crisp_and_glass_invariant_in_both_appearances() {
        for appearance in [Appearance::Dark, Appearance::Light] {
            let mut reference = None;
            for glass in [0.0, 0.37, 1.0] {
                let mut input = SpaceTheme::default_dark();
                input.appearance = appearance;
                input.translucency = glass;
                let theme = Theme::resolve(&input);
                let shadows = theme.island_shadow();
                assert_eq!(shadows.len(), 1, "{appearance:?} at glass {glass}");
                let shadow = &shadows[0];
                assert_eq!(shadow.offset.x, Pixels::default());
                assert_eq!(f32::from(shadow.offset.y), 1.0);
                assert_eq!(f32::from(shadow.blur_radius), 3.0);
                assert_eq!(f32::from(shadow.spread_radius), 0.0);
                assert!(!shadow.inset);
                assert_eq!(shadow.color, black().alpha(0.25));

                let value = (
                    shadow.color,
                    shadow.offset,
                    shadow.blur_radius,
                    shadow.spread_radius,
                    shadow.inset,
                );
                if let Some(reference) = reference {
                    assert_eq!(
                        value, reference,
                        "{appearance:?} shadow changed at glass {glass}"
                    );
                } else {
                    reference = Some(value);
                }
            }
        }
    }

    #[test]
    fn mid_band_seeds_use_the_same_unclamped_curve() {
        let slate = PRESETS
            .iter()
            .find(|preset| preset.name == "Slate")
            .expect("Slate preset exists");
        let glass = Theme::resolve(&SpaceTheme {
            translucency: 1.0,
            ..slate.space_theme()
        });
        assert!((glass.frame_base.a - 0.10).abs() < 1e-6);
    }

    #[test]
    fn preset_ring_keeps_its_order() {
        let ring = SpaceTheme::preset_ring();
        assert_eq!(ring.len(), 6);
        assert!(ring[0].approx_eq(&SpaceTheme::default_dark()));
        // A multi-seed theme NEVER matches a single-seed preset, even when
        // its primary coincides with one.
        let mut multi = SpaceTheme::default_dark();
        multi
            .seed_colors
            .push(oklch::constrain(0.28, 0.85, 152.0).to_hsla());
        assert!(!multi.approx_eq(&SpaceTheme::default_dark()));
    }

    #[test]
    fn applying_a_preset_preserves_glass() {
        let preset = PRESETS
            .iter()
            .find(|preset| preset.name == "Linen")
            .copied()
            .expect("Linen preset exists");
        let mut theme = SpaceTheme::default_dark();
        theme.translucency = 0.63;

        theme.apply_preset(preset);

        assert!(theme.approx_eq(&preset.space_theme()));
        assert_eq!(theme.translucency, 0.63);
    }

    #[test]
    fn default_draft_glass_frame_ink_survives_a_bright_backdrop() {
        let input = SpaceTheme {
            translucency: 0.46,
            ..SpaceTheme::default_dark()
        };
        let theme = Theme::resolve(&input);
        // The default is flat, so this is the exact material painted by both
        // top bands. Composite it over the brightest the host lets a white
        // desktop be.
        let material = theme.frame_color_at(0.03);
        let effective_bg_l = oklch::effective_l(Oklch::from_hsla(material).l, material.a, secant_kit::host_band(true).1);
        let ink = theme.strip_ink(material);
        for (label, color) in [("top-bar ink", ink.text), ("URL placeholder", ink.muted)] {
            let lc = oklch::lc_approx(Oklch::from_hsla(color).l, effective_bg_l).abs();
            assert!(
                lc >= oklch::LC_NORMAL_TEXT,
                "{label} Lc {lc} below normal-text threshold over bright backdrop"
            );
        }
    }

    #[test]
    fn page_strip_ink_clears_normal_text_threshold_on_bright_and_saturated_pages() {
        let theme = Theme::default_dark();
        let pages = [
            ("white", hsla(0.0, 0.0, 1.0, 1.0)),
            ("saturated blue", hsla(0.61, 0.92, 0.46, 1.0)),
        ];
        for (page_name, page) in pages {
            let page_l = Oklch::from_hsla(page).l;
            let ink = theme.strip_ink(page);
            for (ink_name, color) in [("primary", ink.text), ("muted", ink.muted)] {
                let lc = oklch::lc_approx(Oklch::from_hsla(color).l, page_l).abs();
                assert!(
                    lc >= oklch::LC_NORMAL_TEXT,
                    "{ink_name} strip ink Lc {lc} below normal-text threshold on {page_name}"
                );
            }
        }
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
        };
        check(&Theme::resolve(&mid_dark), "mid-L flat (dark ink)");
        // And the light-ink side of the mid band.
        let mid_light = SpaceTheme {
            seed_colors: vec![oklch::constrain(0.62, 1.0, 145.0).to_hsla()],
            grain: 0.0,
            appearance: Appearance::Light,
            translucency: 0.0,
        };
        check(&Theme::resolve(&mid_light), "mid-L flat (light ink)");
    }

    /// Replicates the renderer's per-pixel gradient resolve for a slice
    /// (the wgpu renderer's shaders.wgsl `gradient_color` under Oklab):
    /// local element fraction `u` -> stop re-parameterization -> clamp ->
    /// Oklab mix. Evaluating a slice here at a window-y must equal evaluating
    /// any OTHER region's slice at the same window-y.
    fn eval_slice(stops: &[(Hsla, f32); 2], u: f32) -> Hsla {
        let (c0, p0) = stops[0];
        let (c1, p1) = stops[1];
        let s = ((u - p0) / (p1 - p0)).clamp(0.0, 1.0);
        mix_oklab(c0, c1, s)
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

    /// An INDEPENDENT transcription of the wgpu renderer's `shaders.wgsl`,
    /// rewritten in Rust and deliberately NOT calling any of the functions
    /// under test. A mirror test that consults only the thing it mirrors proves
    /// nothing.
    ///
    /// Transcribed steps, from `prepare_gradient_color` and `gradient_color`:
    ///   color0/1 = hsla_to_rgba(stop)      // NO transfer function applied
    ///   oklab    = linear_srgb_to_oklab(color)
    ///   mixed    = mix(oklab0, oklab1, t)  // all four components, incl. alpha
    ///   out      = oklab_to_linear_srgb(mixed)
    /// The target is `Bgra8Unorm`, so `out` is what reaches the display.
    fn shader_oklab_mix(a: Hsla, b: Hsla, t: f32) -> (f32, f32, f32, f32) {
        // Transcribed from shaders.wgsl `hsla_to_rgba`.
        fn hsla_to_rgba(c: Hsla) -> (f32, f32, f32) {
            let h = c.h * 6.0;
            let chroma = (1.0 - (2.0 * c.l - 1.0).abs()) * c.s;
            let x = chroma * (1.0 - ((h % 2.0) - 1.0).abs());
            let m = c.l - chroma / 2.0;
            let (r, g, b) = if (0.0..1.0).contains(&h) {
                (chroma, x, 0.0)
            } else if h < 2.0 {
                (x, chroma, 0.0)
            } else if h < 3.0 {
                (0.0, chroma, x)
            } else if h < 4.0 {
                (0.0, x, chroma)
            } else if h < 5.0 {
                (x, 0.0, chroma)
            } else {
                (chroma, 0.0, x)
            };
            (r + m, g + m, b + m)
        }
        // Transcribed from shaders.wgsl `linear_srgb_to_oklab`.
        fn to_oklab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
            let l = 0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b;
            let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
            let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
            let (l_, m_, s_) = (l.cbrt(), m.cbrt(), s.cbrt());
            (
                0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
                1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
                0.025_904_037 * l_ + 0.782_771_76 * m_ - 0.808_675_77 * s_,
            )
        }
        // Transcribed from shaders.wgsl `oklab_to_linear_srgb`.
        fn from_oklab(l: f32, a: f32, b: f32) -> (f32, f32, f32) {
            let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
            let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
            let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
            let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
            (
                4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3,
                -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3,
                -0.004_196_086 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
            )
        }
        let (ar, ag, ab_) = hsla_to_rgba(a);
        let (br, bg, bb_) = hsla_to_rgba(b);
        let (al, aa, abb) = to_oklab(ar, ag, ab_);
        let (bl, ba, bbb) = to_oklab(br, bg, bb_);
        let mix = |x: f32, y: f32| x + (y - x) * t;
        let (out_r, out_g, out_b) = from_oklab(mix(al, bl), mix(aa, ba), mix(abb, bbb));
        (out_r, out_g, out_b, mix(a.a, b.a))
    }

    /// The ramp is PLACED on each surface's reachable contrast rather than
    /// being fixed lightnesses. What must hold is that it stays in gamut and
    /// keeps its requested chroma.
    #[test]
    fn ink_ramp_stays_in_gamut_at_its_requested_chroma() {
        let requested_chroma: [f32; 4] = [0.006, 0.014, 0.022, 0.016];
        for space in [SpaceTheme::default_dark(), SpaceTheme::preset_sand()] {
            let theme = Theme::resolve(&space);
            let hue = Oklch::from_hsla(theme.frame_base).h_deg;
            for (token, chroma) in [
                theme.text_primary,
                theme.text_secondary,
                theme.text_muted,
                theme.text_disabled,
            ]
            .into_iter()
            .zip(requested_chroma)
            {
                let actual = Oklch::from_hsla(token);
                let gamut_limit = oklch::gamut_max_chroma(actual.l, hue);
                assert!(
                    actual.c <= gamut_limit + 2e-5,
                    "token C {} exceeds gamut limit {gamut_limit}",
                    actual.c
                );
                assert!(
                    (actual.c - chroma.min(gamut_limit)).abs() < 2e-5,
                    "token C {} is not its requested chroma {chroma}",
                    actual.c
                );
            }
        }
    }

    #[test]
    fn cpu_mirror_reproduces_the_shader_channel_for_channel() {
        let cases = [
            // A neutral ramp, where a gamma decode shows most.
            (hsla(0.0, 0.0, 0.2, 1.0), hsla(0.0, 0.0, 0.8, 1.0)),
            // A real frame pair: two constrained seeds a harmony step apart.
            (
                oklch::constrain(0.28, 0.85, 288.0).to_hsla(),
                oklch::constrain(0.28, 0.85, 324.0).to_hsla(),
            ),
            // Glass: a shared sub-1 alpha must travel linearly like the rest.
            (
                oklch::constrain(0.42, 0.9, 25.0).to_hsla().alpha(0.4),
                oklch::constrain(0.42, 0.9, 195.0).to_hsla().alpha(0.4),
            ),
        ];
        // A gamma decode/encode around the Oklab step is colorimetrically
        // proper, and wrong here because the shader does not do it. That
        // variant must miss the shader by a visible margin, or this test could
        // not tell the two apart.
        let (na, nb) = (hsla(0.0, 0.0, 0.2, 1.0), hsla(0.0, 0.0, 0.8, 1.0));
        let gamma_decoded_mid = {
            let to_oklab = |c: Hsla| {
                let (r, g, b) = hsl_to_rgb(c.h, c.s, c.l);
                oklch::linear_srgb_to_oklab(
                    oklch::srgb_to_linear(r),
                    oklch::srgb_to_linear(g),
                    oklch::srgb_to_linear(b),
                )
            };
            let (al, aa, ab) = to_oklab(na);
            let (bl, ba, bb) = to_oklab(nb);
            let (r, _, _) =
                oklch::oklab_to_linear_srgb((al + bl) * 0.5, (aa + ba) * 0.5, (ab + bb) * 0.5);
            oklch::linear_to_srgb(r.clamp(0.0, 1.0))
        };
        let (shader_mid_r, _, _, _) = shader_oklab_mix(na, nb, 0.5);
        assert!(
            (gamma_decoded_mid - shader_mid_r).abs() > 0.04,
            "the gamma-decoded variant must remain measurably WRONG \
             ({gamma_decoded_mid} vs shader {shader_mid_r}); if this ever \
             passes, this test has stopped discriminating"
        );

        for (a, b) in cases {
            for step in 0..=10 {
                let t = step as f32 / 10.0;
                let got = mix_oklab(a, b, t);
                let (er, eg, eb, ea) = shader_oklab_mix(a, b, t);
                let (gr, gg, gb) = hsl_to_rgb(got.h, got.s, got.l);
                // Endpoints return the stop verbatim, which the shader also
                // does (t clamps), so they must agree there too.
                for (label, actual, expected) in [
                    ("r", gr, er),
                    ("g", gg, eg),
                    ("b", gb, eb),
                    ("a", got.a, ea),
                ] {
                    assert!(
                        (actual - expected.clamp(0.0, 1.0)).abs() < 1e-5,
                        "channel {label} at t={t}: cpu {actual} != shader {expected} \
                         for {a:?} -> {b:?}"
                    );
                }
            }
        }
    }

    /// Component-wise mix in non-linear sRGB, for comparison only: the thing
    /// `mix_oklab` must measurably beat.
    fn mix_srgb_legacy(a: Hsla, b: Hsla, t: f32) -> Hsla {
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

    /// EVERY frame gradient is a [`FrameSlice`] with the stops the CPU mirror
    /// ([`mix_oklab`]) samples: the one conversion to a renderer's fill then
    /// applies the Oklab contract, and `ui_types` tests that conversion. A
    /// gradient that bypassed it would paint a different color from the
    /// adjacent solid region, the exact seam window-space slicing prevents.
    #[test]
    fn every_frame_gradient_declares_the_contract() {
        let theme = Theme::resolve(&three_seed_theme());
        let stops = &theme.frame_stops;
        for (i, (segment, _weight)) in theme.sidebar_segments().iter().enumerate() {
            assert_eq!(*segment, FrameSlice::Gradient([(stops[i], 0.0), (stops[i + 1], 1.0)]));
        }
        let offsets = theme.window_offsets();
        for (i, (t0, t1, band)) in theme.fill_bands().into_iter().enumerate() {
            assert_eq!((t0, t1), (offsets[i], offsets[i + 1]));
            assert_eq!(band, FrameSlice::Gradient([(stops[i], t0), (stops[i + 1], t1)]));
        }
        for (fill, _) in theme.frame_fill_stack(px(0.0), px(900.0), px(900.0)) {
            assert!(matches!(fill, FrameSlice::Gradient(_)), "a frame slice lost its stops");
        }
    }

    /// Two vivid, well-separated stops meet in a DESATURATED SAG when walked in
    /// non-linear sRGB: a color no one picked, sitting in the middle of a
    /// gradient theme.
    ///
    /// A single Oklab hop does NOT fix the sag: Oklab is rectangular, so a
    /// chord between opposite hues still passes near the neutral axis. The fix
    /// is the KNOT PATH, the polar OKLCH travel sampled at hops the renderer
    /// can cover without visible chord error. So the comparison is against what
    /// the frame actually paints, not against `mix_oklab` in isolation.
    #[test]
    fn the_painted_path_does_not_sag_the_way_srgb_does() {
        // The worst case the harmony constraint can actually produce: a
        // soft-complement pair at maximum vividness.
        let a = oklch::constrain(0.42, 0.95, 25.0).to_hsla();
        let b = oklch::constrain(0.42, 0.95, 25.0 + 170.0).to_hsla();
        let knots = perceptual_knots(&[a, b]);
        assert!(knots.len() > 2, "a 170 deg travel must be subdivided");

        let painted_mid = Oklch::from_hsla(sample_stops(&knots, 0.5));
        let srgb_mid = Oklch::from_hsla(mix_srgb_legacy(a, b, 0.5));
        let ends_c = Oklch::from_hsla(a).c;
        assert!(
            painted_mid.c > srgb_mid.c * 2.0,
            "painted midpoint C {} should dominate sRGB's {}",
            painted_mid.c,
            srgb_mid.c
        );
        // "Holds chroma" means holds every bit the AESTHETIC BUDGET allows at
        // the hue it is passing through — not the endpoints' chroma verbatim.
        // This travel crosses the limes, where the budget is at its harshest
        // (k = 0.55), so the honest guarantee is that the midpoint sits ON the
        // ceiling rather than sagging below it. (Endpoint chroma is `ends_c`;
        // the ceiling here is materially lower, and that is by design.)
        let ceiling = oklch::c_max(painted_mid.l, painted_mid.h_deg);
        assert!(
            painted_mid.c > ceiling * 0.95,
            "midpoint C {} sagged below its budget ceiling {ceiling} (endpoints {ends_c})",
            painted_mid.c
        );
        // Lightness stays level too: the endpoints share an L, so the midpoint
        // has no business dipping toward black.
        let ends_l = Oklch::from_hsla(a).l;
        assert!(
            (painted_mid.l - ends_l).abs() < 0.02,
            "painted midpoint L {painted_mid:?} drifted from {ends_l}"
        );

        // And the renderer's own short hop between adjacent knots must track
        // the perceptual path closely — that is what buys the right to let the
        // GPU interpolate at all.
        for pair in knots.windows(2) {
            let gpu = Oklch::from_hsla(mix_oklab(pair[0], pair[1], 0.5));
            let perceptual = Oklch::from_hsla(lerp_hsla(pair[0], pair[1], 0.5));
            assert!(
                (gpu.c - perceptual.c).abs() < perceptual.c * 0.05,
                "hop chord error too large: {gpu:?} vs {perceptual:?}"
            );
        }
    }

    /// The representative solid IS the color the GPU paints at the frame's
    /// midpoint. It backs every single-color fallback, so any disagreement
    /// shows up as an element that does not match the frame it is cut into.
    #[test]
    fn frame_base_is_the_painted_midpoint() {
        for theme in [
            Theme::resolve(&three_seed_theme()),
            Theme::default_dark(),
            Theme::resolve(&SpaceTheme::preset_sand()),
        ] {
            assert_close(theme.frame_base, theme.frame_color_at(0.5));
        }
    }

    /// Preset application writes `seed_colors` WITHOUT passing through the
    /// picker's harmony gateway. That is only sound because a preset is a
    /// single seed, and a single seed has no relationship to constrain. A
    /// multi-seed preset would need the gateway.
    #[test]
    fn presets_are_single_seed_so_they_cannot_bypass_harmony() {
        for preset in PRESETS {
            assert_eq!(
                preset.space_theme().seed_colors.len(),
                1,
                "{} is multi-seed: route preset application through the \
                 harmony gateway, or the arrangement is unconstrained",
                preset.name
            );
        }
        // The short ring holds the same presets.
        for theme in SpaceTheme::preset_ring() {
            assert_eq!(theme.seed_colors.len(), 1);
        }
        let mut custom = three_seed_theme();
        custom.apply_preset(PRESETS[1]);
        assert_eq!(
            custom.seed_colors.len(),
            1,
            "applying a preset must REPLACE the arrangement, not extend it"
        );
    }

    /// The identity ramp is ordered light-to-dark, stays inside the aesthetic
    /// budget at each of its own lightnesses, and carries the space's hue —
    /// checked across every preset, because a role that breaks on one theme
    /// breaks the space that chose it.
    #[test]
    fn identity_ramp_is_ordered_budgeted_and_on_hue() {
        for preset in PRESETS {
            let space = preset.space_theme();
            let (seed, s) = space.manifold_seed();
            let ramp = IdentityRamp::resolve(seed, s);
            let tones = [
                ramp.tinted_light,
                ramp.mid_tone,
                ramp.shaded,
                ramp.shaded_dark,
            ]
            .map(Oklch::from_hsla);

            for pair in tones.windows(2) {
                assert!(
                    pair[0].l > pair[1].l,
                    "{} ramp is not ordered light-to-dark",
                    preset.name
                );
            }
            for tone in tones {
                assert!(
                    tone.c <= oklch::c_max(tone.l, tone.h_deg) + 1e-4,
                    "{} tone escaped the aesthetic budget",
                    preset.name
                );
                assert!(
                    oklch::hue_delta(tone.h_deg, seed.h_deg).abs() < 1.0,
                    "{} tone drifted off the seed hue",
                    preset.name
                );
                assert!(tone.c > 0.0, "{} tone lost the identity", preset.name);
            }
        }
    }

    /// A role must resolve to a tone that READS on the surface it is painted
    /// on, in both polarities and at both emphases. Measured on the opaque
    /// frame at the UI-component bar.
    #[test]
    fn identity_roles_stay_legible_on_every_preset_frame() {
        for preset in PRESETS {
            let theme = Theme::resolve(&preset.space_theme());
            let frame_l = Oklch::from_hsla(theme.frame_base).l;
            for prominence in [0.0, 0.5, 1.0] {
                let mark = Oklch::from_hsla(theme.identity.mark_at(theme.surface_l(), prominence));
                let lc = oklch::worst_case_lc(frame_l, 1.0, mark.l);
                assert!(
                    lc >= oklch::LC_UI_MIN,
                    "{} identity mark at {prominence} scores only {lc}",
                    preset.name
                );
            }
            // Emphasis must be MONOTONE: a mark never gets closer to its
            // surface as prominence rises, and the morph between the two roles
            // never crosses the surface (which would make an element vanish
            // mid-transition). Distinguishability itself is not asserted —
            // Slate's frame sits at L 0.55, where the ramp genuinely has only
            // one legible step and rest/active are carried by the element's
            // size and shape instead.
            let frame_l = theme.surface_l();
            let separation =
                |p: f32| (Oklch::from_hsla(theme.identity.mark_at(frame_l, p)).l - frame_l).abs();
            let mut previous = separation(0.0);
            for step in 1..=10 {
                let next = separation(step as f32 / 10.0);
                assert!(
                    next >= previous - 1e-4,
                    "{} emphasis is not monotone at {step}",
                    preset.name
                );
                previous = next;
            }
            let side_of =
                |p: f32| Oklch::from_hsla(theme.identity.mark_at(frame_l, p)).l >= frame_l;
            assert_eq!(
                side_of(0.0),
                side_of(1.0),
                "{} roles straddle the surface",
                preset.name
            );
        }
    }

    /// The seamless-frame invariant: two adjacent regions slicing the same
    /// window-space gradient resolve IDENTICAL colors at their shared
    /// boundary y — checked for the 8px edge strips against a full-height
    /// column, for a boundary inside a segment, and for a boundary exactly
    /// on an interior stop (the theme's middle seed sits at 0.5).
    #[test]
    fn adjacent_region_slices_agree_at_shared_boundaries() {
        let theme = Theme::resolve(&three_seed_theme());
        let offsets = theme.window_offsets();
        assert_eq!(offsets, even_offsets(theme.frame_stops.len()));
        // The interior seed's index in the knot list — the stop the
        // half-window boundary lands exactly on.
        let middle = (theme.frame_stops.len() - 1) / 2;
        assert!((offsets[middle] - 0.5).abs() < 1e-5);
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
        let last = offsets.len() - 1;
        let bottom = theme.slice_stops(1.0 - edge, 1.0, &offsets);
        let last_segment = theme.slice_stops(offsets[last - 1], offsets[last], &offsets);
        let at_boundary = eval_slice(&bottom, 0.0);
        assert_close(
            at_boundary,
            eval_slice(
                &last_segment,
                (1.0 - edge - offsets[last - 1]) / (offsets[last] - offsets[last - 1]),
            ),
        );
        assert_close(at_boundary, theme.frame_color_at(1.0 - edge));

        // A boundary INSIDE one segment: two regions splitting the first
        // segment in half meet exactly.
        let mid_first = offsets[1] * 0.5;
        let above = theme.slice_stops(0.0, mid_first, &offsets);
        let below = theme.slice_stops(mid_first, offsets[1], &offsets);
        assert_close(eval_slice(&above, 1.0), eval_slice(&below, 0.0));
        assert_close(eval_slice(&above, 1.0), theme.frame_color_at(mid_first));

        // A boundary exactly ON an interior stop: both sides resolve the stop
        // color itself, and a band spanning one stop splits in two.
        let stack = theme.frame_fill_stack(
            px(offsets[middle - 1] * h),
            px(offsets[middle + 1] * h),
            px(h),
        );
        assert_eq!(stack.len(), 2, "band crossing one stop splits in two");
        let above = theme.slice_stops(offsets[middle - 1], offsets[middle], &offsets);
        let below = theme.slice_stops(offsets[middle], offsets[middle + 1], &offsets);
        assert_close(eval_slice(&above, 1.0), theme.frame_stops[middle]);
        assert_close(eval_slice(&below, 0.0), theme.frame_stops[middle]);
    }

    /// A single-seed (flat) theme — the default — slices to the solid
    /// everywhere: every region paints exactly `frame_base`.
    #[test]
    fn solid_theme_slices_are_the_solid() {
        let theme = Theme::default_dark();
        assert!(!theme.has_gradient());
        let stack = theme.frame_fill_stack(px(0.0), px(900.0), px(900.0));
        assert_eq!(stack.len(), 1);
        assert_eq!(stack[0].0, FrameSlice::Solid(theme.frame_base));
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
        assert_eq!(
            out.frame_stops.len(),
            from.frame_stops.len().max(to.frame_stops.len())
        );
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
        });
        let out = Theme::lerp(&from, &to, 1.0);
        let n = from.frame_stops.len().max(to.frame_stops.len());
        assert_eq!(out.frame_stops.len(), n, "max stop count wins");
        assert_close(out.frame_stops[0], to.frame_stops[0]);
        assert_close(
            *out.frame_stops.last().unwrap(),
            *to.frame_stops.last().unwrap(),
        );
        // Every inserted knot IS the renderer's own sample at that fraction,
        // so the up-resampled list paints pixel-identically to the original.
        for (i, stop) in out.frame_stops.iter().enumerate() {
            assert_close(*stop, to.frame_color_at(i as f32 / (n - 1) as f32));
        }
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
    /// factors): one slice per painted segment, each weighted by its share of
    /// the sweep, summing to exactly 1.
    #[test]
    fn window_gradient_weights_partition() {
        let theme = Theme::resolve(&three_seed_theme());
        assert_close(theme.frame_color_at(0.0), theme.frame_stops[0]);
        assert_close(
            theme.frame_color_at(1.0),
            *theme.frame_stops.last().unwrap(),
        );
        let segments = theme.frame_stops.len() - 1;
        let stack = theme.frame_fill_stack(px(0.0), px(900.0), px(900.0));
        let total: f32 = stack.iter().map(|(_, weight)| weight).sum();
        assert!((total - 1.0).abs() < 1e-5);
        assert_eq!(stack.len(), segments);
        for (_, weight) in &stack {
            assert!((weight - 1.0 / segments as f32).abs() < 1e-5);
        }
        assert_eq!(theme.sidebar_segments().len(), segments);
    }
}

#[cfg(test)]
mod resolve_memo_tests {
    use super::{SpaceTheme, Theme, UNCACHED_RESOLVES};

    fn misses() -> usize {
        UNCACHED_RESOLVES.with(|count| count.get())
    }

    /// An unchanged theme resolves once, not once a render.
    #[test]
    fn an_unchanged_theme_resolves_once_and_an_edit_resolves_again() {
        let mut space = SpaceTheme::preset_ring()[1].clone();
        space.grain = 0.37;
        let before = misses();
        let first = Theme::resolve(&space);
        for _ in 0..10 {
            Theme::resolve(&space);
        }
        assert_eq!(misses() - before, 1);

        space.translucency = (space.translucency + 0.25).min(1.0);
        let edited = Theme::resolve(&space);
        assert_eq!(misses() - before, 2);
        assert_eq!(
            format!("{:?}", edited),
            format!("{:?}", Theme::resolve_uncached(&space))
        );
        assert_ne!(format!("{:?}", edited), format!("{:?}", first));
    }

    /// The sidebar's facts, as each frame takes them, with 20 spaces and a
    /// theme on top that is new in each frame, as in a swipe.
    #[test]
    fn twenty_spaces_resolve_in_the_first_frame_only() {
        use crate::frame::sidebar_model::SidebarModel;
        use crate::state::{BROWSER, Space, WindowState};
        use crate::theme::Appearance;
        let space = |n: u32| Space {
            host_bound: true,
            id: uuid::Uuid::from_u128(n as u128 + 1),
            name: format!("Space {n}"),
            icon: String::new(),
            profile_id: "Default".into(),
            theme: SpaceTheme { grain: n as f32 / 40., ..SpaceTheme::default_dark() },
        };
        let state = WindowState::new(1280., 800., std::ptr::null_mut(), None, None);
        let frame = |appearance: Appearance| {
            BROWSER.with(|browser| {
                browser.borrow_mut().spaces =
                    (0..20).map(space).map(|mut space| { space.theme.appearance = appearance; space }).collect();
            });
            let before = misses();
            assert_eq!(SidebarModel::capture(&state).spaces.len(), 20);
            misses() - before
        };
        assert_eq!(frame(Appearance::Dark), 20);
        assert_eq!(frame(Appearance::Light), 20);
        for step in 0..200 {
            Theme::resolve(&SpaceTheme { translucency: step as f32 / 200., grain: 0.99, ..SpaceTheme::default_dark() });
            assert_eq!(frame(Appearance::Dark) + frame(Appearance::Light), 0, "frame {step}");
        }
    }
}
