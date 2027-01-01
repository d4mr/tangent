//! Space theme picker. The disc selects hue and relative chroma, the wave
//! selects depth. New stops start in harmony. Linking translates the current
//! arrangement, including any intervals the user made independently.
//! Only the host commits edits. A draft never leaves this window.

use super::*;
use crate::host_event::{HapticPattern, HostEvent};
use crate::oklch::{self};
use crate::state::SpaceThemePreview;
use crate::theme::{PRESETS, ThemePreset, preset_snap_hues};
use std::time::Instant;

// --- Geometry / motion constants --------------------------------------------

/// Diameter of the circular manifold field.
pub(super) const FIELD_SIZE: f32 = 256.0;
/// Diameter of the ACTIVE seed's puck; the others sit at three quarters.
pub(super) const FIELD_PUCK: f32 = 30.0;
/// Inset of the puck's travel radius from the field edge (keeps the large
/// puck from clipping against the circular boundary).
const FIELD_INSET: f32 = 24.0;
/// Hue snap half-band around preset hues, degrees.
const HUE_SNAP_DEG: f32 = 7.0;
/// The disc's centre detent, as a fraction of its travel radius.
const NEUTRAL_SNAP: f32 = 0.06;
/// How much richer than the frame's chroma curve the disc is drawn.
const DISC_RICHNESS: f32 = 1.8;
/// The depth wave's felt ticks across its travel.
const DEPTH_STEPS: f32 = 8.0;

/// Saturation dial height (it spans the panel) and vertically stable
/// pill-thumb geometry.
pub(super) const DIAL_H: f32 = 28.0;
const DIAL_THUMB_W: f32 = 8.0;
pub(super) const DIAL_THUMB_H: f32 = 20.0;
/// Whole-frame glass slider geometry (kept aligned with the saturation dial).
/// Spans the finish row from its column to the panel's right edge.
pub(super) const GLASS_W: f32 = 176.0;
pub(super) const GLASS_H: f32 = 20.0;
pub(super) const GLASS_THUMB: f32 = 16.0;
/// Wave amplitude at s = 1 (`A(s) = 6px·s`).
pub(super) const WAVE_AMP: f32 = 6.0;
/// Wavelength endpoints (`λ(s) = 30px − 10px·s`): denser AND taller right.
pub(super) const WAVE_LAMBDA_MAX: f32 = 30.0;
pub(super) const WAVE_LAMBDA_MIN: f32 = 20.0;
/// Swim rate while dragging, in cycles per second (φ advances 2π·0.45/s).
const WAVE_SWIM_HZ: f32 = 0.45;
/// Settle-to-rest duration after release, seconds (ease-out-quint).
const WAVE_SETTLE_SECS: f32 = 0.4;

/// Texture knob diameter and sweep (−135° at 7 o'clock to +135° at 5).
pub(super) const KNOB_SIZE: f32 = 44.0;
pub(super) const KNOB_SWEEP: f32 = 270.0;
pub(super) const KNOB_START: f32 = -135.0;
/// The five detent values `g` snaps to (the persisted `theme_grain`).
pub(super) const KNOB_DETENTS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
/// Magnetic capture half-band around a detent, degrees.
const KNOB_CAPTURE_DEG: f32 = 9.0;
/// Vertical drag-to-rotate rate: 1° per 1.2 px.
const KNOB_DEG_PER_PX: f32 = 1.0 / 1.2;
/// Pointer distance from the knob center at which a grab counts as "on the
/// ring" and drives the angle directly instead of vertical-drag-to-rotate.
const KNOB_RING_GRAB: f32 = 13.0;

/// Product cap shared by the picker, catalog, and FFI.
const UI_MAX_SEEDS: usize = SpaceTheme::MAX_SEEDS;

/// The picker's names.
pub(crate) const THEME_PICKER_TITLE: &str = "Theme";
pub(crate) const THEME_COLOUR_LABEL: &str = "Colour";
pub(crate) const THEME_DEPTH_LABEL: &str = "Depth";
pub(crate) const THEME_TEXTURE_LABEL: &str = "Texture";
pub(crate) const THEME_GLASS_LABEL: &str = "Glass";
pub(crate) const THEME_LINK_LABEL: &str = "Link Colours";
pub(crate) const THEME_REMOVE_LABEL: &str = "Remove Colour";
pub(crate) const THEME_ADD_LABEL: &str = "Add Colour";

/// A puck's name: its place in the gradient.
pub(crate) fn puck_label(index: usize) -> String {
    format!("Colour {}", index + 1)
}

/// A seed's puck, as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePuck {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub paint: crate::ui_types::Hsla,
    pub selected: bool,
}

/// A preset's pot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePot {
    pub name: &'static str,
    pub paint: crate::ui_types::Hsla,
    pub active: bool,
}

/// The picker's facts for the drawn picker.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePickerProjection {
    /// Open, not leaving.
    pub interactive: bool,
    pub compact: bool,
    pub visibility: f32,
    pub name: &'static str,
    pub dark: bool,
    /// The frame's stops, as the chip wears them.
    pub chip_stops: Vec<(f32, crate::ui_types::Hsla)>,
    pub chip_ink: crate::ui_types::Hsla,
    pub chip_quiet: crate::ui_types::Hsla,
    /// The disc's rim, evenly around from 3 o'clock, and its neutral centre.
    pub disc: Rc<[crate::ui_types::Hsla]>,
    pub disc_centre: crate::ui_types::Hsla,
    /// In paint order: the active puck last.
    pub pucks: Vec<ThemePuck>,
    pub linked: bool,
    pub count: usize,
    pub can_add: bool,
    /// Where the active seed sits on the depth wave, 0..=1.
    pub depth: f32,
    pub wave: Vec<crate::ui_types::Hsla>,
    pub thumb: crate::ui_types::Hsla,
    pub phase: f32,
    pub presets: Vec<ThemePot>,
    pub g: f32,
    /// The knob's displayed angle.
    pub angle: f32,
    pub translucency: f32,
}

/// A control a picker drag runs on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ThemeControl {
    /// The disc, or one of its pucks.
    Field(Option<usize>),
    Depth,
    Knob,
    Glass,
}

/// A press or drag on the theme picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ThemePress {
    Appearance(Appearance),
    Preset(usize),
    ToggleLink,
    Select(usize),
    Nudge(ThemeControl, f32, f32),
    AddSeed,
    RemoveSeed,
    /// A drag starting on `control`, whose window rect is `rect`.
    Begin {
        control: ThemeControl,
        rect: (f32, f32, f32, f32),
        x: f32,
        y: f32,
    },
    Move {
        x: f32,
        y: f32,
    },
    End,
    Dismiss,
}

/// Window-space bounds of the picker's drag surfaces, which the drawn picker
/// supplies as a drag begins.
#[derive(Default)]
struct PickerBounds {
    /// The circular manifold field.
    field: Option<Bounds<crate::ui_types::Pixels>>,
    /// The saturation dial track.
    dial: Option<Bounds<crate::ui_types::Pixels>>,
    /// The texture knob.
    knob: Option<Bounds<crate::ui_types::Pixels>>,
    /// The single Glass slider.
    translucency: Option<Bounds<crate::ui_types::Pixels>>,
}

/// One seed's manifold position (the controls for that seed). The type lives in
/// `oklch` with the harmony constraint that shapes ARRANGEMENTS of them: the
/// picker moves pucks, it does not own color math.
use crate::oklch::ManifoldSeed as SeedPos;

/// The picker's working manifold positions for the active space, kept locally
/// while the popover is open. The stored seeds are a lossy projection of
/// these (hex quantization; chroma collapses at s = 0 and would erase the
/// hue), so edits update this first and derive the seeds from it — never the
/// reverse — until the space changes or the popover reopens.
#[derive(Clone)]
struct Working {
    target: ThemePickerTarget,
    /// The visible seed list, in gradient order (1..=[`UI_MAX_SEEDS`]).
    seeds: Vec<SeedPos>,
    /// Index of the ACTIVE seed — the one the manifold field and saturation
    /// dial edit, and the one whose puck carries the stronger ring.
    active: usize,
    /// Linked pucks translate together in OKLCH, preserving pairwise delta-L
    /// and shortest-arc delta-H. This is picker-local and defaults on.
    linked: bool,
    /// The depth a colourless pick has: the theme's own before the pick.
    quiet_l: f32,
    /// The person chose the depth on the wave, so a pick leaves it alone.
    own_depth: bool,
    /// Texture value 0..=1 — continuous during a knob drag, always one of
    /// [`KNOB_DETENTS`] at rest.
    g: f32,
    /// The one material strength 0..=1.
    translucency: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThemePickerTarget {
    Space(uuid::Uuid),
    Draft,
}

enum SeedEdit {
    Selection,
    Count,
    All,
}

impl Working {
    /// A pick on the disc, `reach` of the way to its rim: the hue and strength
    /// of the active colour, and its depth with them unless the depth is the
    /// person's own.
    fn colour(&mut self, appearance: Appearance, reach: f32, h_deg: f32) {
        let full = full_strength(appearance);
        let s = reach * full;
        if self.linked && self.seeds.len() > 1 {
            translate_linked_colour(&mut self.seeds, self.active, s, h_deg, full);
        } else {
            let pos = self.active_pos_mut();
            pos.s = s;
            pos.h_deg = h_deg;
        }
        self.follow_depth(appearance);
    }

    /// The disc shows strong colours, and a colour can only be strong at its
    /// own depth. So the depth goes from the theme's quiet one at the disc's
    /// centre to the colour's strongest at its rim: what is picked is what
    /// shows. A depth set on the wave stays.
    fn follow_depth(&mut self, appearance: Appearance) {
        if self.own_depth {
            return;
        }
        let band = FieldBand::for_appearance(appearance);
        let quiet = self.quiet_l;
        if self.linked {
            let hi = highest_l(appearance, self.seeds.len());
            let lead = followed_l(&self.active_pos(), appearance, quiet, band.min_l(), hi);
            for seed in &mut self.seeds {
                seed.l = followed_l(seed, appearance, quiet, band.min_l(), hi)
                    .clamp(lead - oklch::HARMONY_L_BAND, lead + oklch::HARMONY_L_BAND);
            }
        } else {
            let (lo, hi) = self.depth_limits(band);
            let pos = self.active_pos_mut();
            pos.l = followed_l(pos, appearance, quiet, lo, hi);
        }
    }

    /// A colour just added takes its own hue's depth; the others stay as they
    /// are stored.
    fn follow_new_depth(&mut self, appearance: Appearance) {
        let linked = std::mem::replace(&mut self.linked, false);
        self.follow_depth(appearance);
        self.linked = linked;
    }

    // Preserve the contrast band by limiting the moving stop. Never pull a
    // stationary stop along with it. Wide legacy intervals can be narrowed.
    fn depth_limits(&self, band: FieldBand) -> (f32, f32) {
        let (mut lo, mut hi) = (band.min_l(), band.max_l());
        for (i, seed) in self.seeds.iter().enumerate() {
            if i != self.active {
                lo = lo.max(seed.l - oklch::HARMONY_L_BAND);
                hi = hi.min(seed.l + oklch::HARMONY_L_BAND);
            }
        }
        if lo > hi { (hi, lo) } else { (lo, hi) }
    }

    fn depth(&mut self, band: FieldBand, l: f32) {
        self.own_depth = true;
        if self.linked {
            translate_linked_depth_in_band(
                &mut self.seeds,
                self.active,
                l,
                band.min_l(),
                band.max_l(),
            );
        } else {
            let (lo, hi) = self.depth_limits(band);
            self.active_pos_mut().l = l.clamp(lo, hi);
        }
    }

    /// The active seed's manifold position.
    fn active_pos(&self) -> SeedPos {
        self.seeds[self.active]
    }

    fn active_pos_mut(&mut self) -> &mut SeedPos {
        let ix = self.active;
        &mut self.seeds[ix]
    }
}

use crate::oklch::hue_delta;

/// The strength at the disc's rim.
fn full_strength(appearance: Appearance) -> f32 {
    if appearance.is_dark() {
        1.0
    } else {
        secant::color::LIGHT_FULL
    }
}

/// The highest depth a pick gives one of `count` linked colours. Full gradients
/// keep to one contrast band: in the dark, teal reaches its gamut boundary
/// later than violet does.
fn highest_l(appearance: Appearance, count: usize) -> f32 {
    if count > 1 && appearance.is_dark() {
        0.38 + oklch::HARMONY_L_BAND
    } else {
        FieldBand::for_appearance(appearance).max_l()
    }
}

/// The depth a pick gives `seed` ([`Working::follow_depth`]). In the light, the
/// rim is at the disc's own lightness, where the pick is the colour it shows.
fn followed_l(seed: &SeedPos, appearance: Appearance, quiet: f32, lo: f32, hi: f32) -> f32 {
    let quiet = quiet.clamp(lo, hi);
    let strongest = if appearance.is_dark() {
        seed.strongest_l(lo, hi)
    } else {
        disc_lightness(appearance).clamp(lo, hi)
    };
    quiet + (strongest - quiet) * (seed.s / full_strength(appearance)).min(1.0)
}

/// The depth every space starts from in `appearance`.
fn starting_l(appearance: Appearance) -> f32 {
    oklch::seed_for_appearance(PRESETS[0].seed(), PRESETS[0].s, appearance).l
}

/// What a stored theme says about its depth: the quiet depth its picks start
/// from, and whether the depth was set by hand. A preset, the depth every
/// space starts from and one a pick gave were not. Colours are stored rounded.
fn stored_depth(theme: &SpaceTheme, first: SeedPos) -> (f32, bool) {
    if PRESETS
        .iter()
        .any(|preset| theme.approx_eq(&preset.space_theme()))
    {
        return (first.l, false);
    }
    let band = FieldBand::for_appearance(theme.appearance);
    let start = starting_l(theme.appearance);
    let near = |l: f32| (first.l - l).abs() < 0.015;
    // One colour may be left of several.
    let picked = [1, UI_MAX_SEEDS].into_iter().any(|count| {
        let hi = highest_l(theme.appearance, count);
        near(followed_l(
            &first,
            theme.appearance,
            start,
            band.min_l(),
            hi,
        ))
    });
    (start, !near(start) && !picked)
}

/// Move a linked arrangement's depth by the one L delta the wave asks of the
/// active seed, bounded as a group by the first seed to reach `min_l..=max_l`,
/// so every pairwise delta-L survives without pushing any seed into the
/// split-polarity dead zone.
fn translate_linked_depth_in_band(
    seeds: &mut [SeedPos],
    active: usize,
    requested_l: f32,
    min_l: f32,
    max_l: f32,
) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let lo = seeds
        .iter()
        .map(|seed| min_l - seed.l)
        .fold(f32::NEG_INFINITY, f32::max);
    let hi = seeds
        .iter()
        .map(|seed| max_l - seed.l)
        .fold(f32::INFINITY, f32::min);
    let delta = if lo <= hi {
        (requested_l - anchor.l).clamp(lo, hi)
    } else {
        requested_l - anchor.l
    };
    for seed in seeds {
        seed.l = (seed.l + delta).clamp(min_l, max_l);
    }
}

#[cfg(test)]
fn translate_linked_depth(seeds: &mut [SeedPos], active: usize, requested_l: f32) {
    translate_linked_depth_in_band(
        seeds,
        active,
        requested_l,
        oklch::PUCK_L_MIN,
        oklch::PUCK_L_MAX,
    );
}

/// Move a linked arrangement across the disc toward the active seed's new
/// (s, h): one group-bounded `s` delta (every pairwise delta-s survives) and
/// one shortest-arc hue rotation (hue is circular, so nothing is lost).
fn translate_linked_colour(
    seeds: &mut [SeedPos],
    active: usize,
    requested_s: f32,
    requested_h: f32,
    full: f32,
) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let lo = seeds
        .iter()
        .map(|seed| -seed.s)
        .fold(f32::NEG_INFINITY, f32::max);
    let hi = seeds
        .iter()
        .map(|seed| full - seed.s)
        .fold(f32::INFINITY, f32::min);
    let s_delta = (requested_s - anchor.s).clamp(lo, hi);
    let h_delta = hue_delta(requested_h, anchor.h_deg);
    for seed in seeds {
        seed.s = (seed.s + s_delta).clamp(0.0, full);
        seed.h_deg = (seed.h_deg + h_delta).rem_euclid(360.0);
    }
}

/// The + control's derivation: the arrangement's harmony step carried one
/// place further ([`oklch::derive_harmonic_seed`]), gated by the picker's own
/// product cap. A new color is DERIVED from the primary rather than picked, so
/// the second and third seeds are related to the first by construction — the
/// whole point of the harmony constraint.
fn derive_new_seed(seeds: &[SeedPos]) -> Option<SeedPos> {
    if seeds.is_empty() || seeds.len() >= UI_MAX_SEEDS {
        return None;
    }
    oklch::derive_harmonic_seed(seeds)
}

/// The nearest knob detent to a continuous in-progress grain value.
fn nearest_detent(g: f32) -> f32 {
    *KNOB_DETENTS
        .iter()
        .min_by(|a, b| (g - **a).abs().total_cmp(&(g - **b).abs()))
        .expect("non-empty detents")
}

/// Screen-space unit direction for a knob angle (0° = 12 o'clock, clockwise
/// positive; −135° = 7 o'clock, +135° = 5 o'clock).
pub(super) fn knob_dir(angle_deg: f32) -> (f32, f32) {
    let a = angle_deg.to_radians();
    (a.sin(), -a.cos())
}

/// The knob's displayed angle for value `g`: free-moving, but within ±9° of a
/// detent it lerps 70% toward it (the magnetic capture).
fn knob_display_angle(g: f32) -> f32 {
    let raw = KNOB_START + KNOB_SWEEP * g.clamp(0.0, 1.0);
    let nearest = KNOB_START + KNOB_SWEEP * nearest_detent(g);
    if (raw - nearest).abs() <= KNOB_CAPTURE_DEG {
        raw + 0.7 * (nearest - raw)
    } else {
        raw
    }
}

impl BrowserFrame {
    /// Host-driven space-menu entry point. It names the menu's target space, so
    /// an inactive rail item can be themed without changing viewport
    /// presentation.
    pub(crate) fn open_theme_picker_for_space(&mut self, space_id: uuid::Uuid) {
        self.theme_picker.open_for_space(space_id);
    }

    pub(crate) fn open_theme_picker_for_draft(&mut self) {
        self.theme_picker.open_for_draft();
    }

    /// The active space's identity accent (split grouping etc.) — the same
    /// OKLCH accent derivation the resolved theme uses, so ad-hoc accents
    /// match `theme.accent` for the active space.
    pub(super) fn active_space_accent(&self) -> Option<crate::ui_types::Hsla> {
        let state = self.state.borrow();
        let theme = state.presented_space(state.active_space_id?)?.theme;
        let (seed, _s) = theme.manifold_seed();
        Some(oklch::accent(seed, theme.appearance.is_dark()).to_hsla())
    }
}

/// The depth the wave spans for one appearance, left to right: deep toward
/// black in a dark space, airy toward white in a light one, both reaching
/// into the mid band where the mid-tone presets (Slate, Mauve, Sage, Clay)
/// sit. Depth is the wave's alone; the disc is colour (hue and chroma).
#[derive(Clone, Copy, Debug, PartialEq)]
struct FieldBand {
    centre: f32,
    rim: f32,
}

impl FieldBand {
    fn for_appearance(appearance: Appearance) -> Self {
        if appearance.is_dark() {
            Self {
                centre: oklch::DARK_BAND.0,
                rim: oklch::DARK_SAFE_MAX,
            }
        } else {
            // Stay inside LIGHT_BAND (0.72..=0.93) so Light mode can never drop
            // into the mid-band split-polarity zone, where Secant flips to
            // white icons on dark glass while the text stays black.
            Self {
                centre: oklch::LIGHT_BAND.1,
                rim: oklch::LIGHT_BAND.0,
            }
        }
    }

    fn min_l(self) -> f32 {
        self.centre.min(self.rim)
    }

    fn max_l(self) -> f32 {
        self.centre.max(self.rim)
    }

    /// Seed lightness at wave travel `t` (0 deep end, 1 the other).
    fn lightness(self, t: f32) -> f32 {
        self.centre + (self.rim - self.centre) * t.clamp(0.0, 1.0)
    }

    /// Where a seed of lightness `l` sits on the wave; outside the range
    /// pins to the nearer end.
    fn radius(self, l: f32) -> f32 {
        ((l - self.centre) / (self.rim - self.centre)).clamp(0.0, 1.0)
    }
}

/// How light the disc is drawn for an appearance. The disc shows COLOUR (hue
/// and chroma), not the theme's depth: darkening the wheel toward the seed's
/// own low lightness turns yellows muddy and the centre gloomy, so the wheel
/// stays luminous and inviting while the pucks carry the real Space paint.
fn disc_lightness(appearance: Appearance) -> f32 {
    // 0.80 is the lightest at which every hue reaches the full light strength.
    if appearance.is_dark() { 0.72 } else { 0.80 }
}

/// The disc's paint at `rho` of its travel and angle `theta` (radians).
fn disc_tint(rho: f32, theta: f32, l: f32) -> crate::ui_types::Hsla {
    let mut paint = oklch::constrain(l, rho, theta.to_degrees());
    paint.c = (paint.c * DISC_RICHNESS).min(oklch::gamut_max_chroma(l, paint.h_deg));
    paint.to_hsla()
}

/// The space theme editor, one per window. Edits land in this window's
/// [`WindowState::space_theme_preview`] and reach the catalog only through the
/// host (`space_theme_changed`), which re-pushes the committed theme to every
/// window.
pub(super) struct ThemePickerState {
    /// Shared per-window state — read for `active_space_id`. Never the root
    /// entity handle: the root may update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    /// Root-owned ephemeral draft controller. Draft edits stay entirely local.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Whether the popover is open, and its entry and exit. Closed and
    /// landed, nothing shows.
    presence: super::anim::Presence,
    /// What the popover showed when it closed: it leaves as it looked, while
    /// `target` is already gone.
    leaving: Option<(SpaceTheme, Working)>,
    /// Space named by the menu that opened the picker. Kept separate from the
    /// viewport's active space so editing an inactive rail item is coherent.
    target: Option<ThemePickerTarget>,
    /// Which picker control is being dragged, if any. `Some` renders the
    /// view's full-window capture layer so the drag can travel over the
    /// web-content island.
    drag: Option<PickerDrag>,
    /// Paint-probe-written control bounds (see [`PickerBounds`]).
    bounds: Rc<RefCell<PickerBounds>>,
    /// The picker's local manifold position (see [`Working`]). Re-synced from
    /// the stored seed on open and when the active space changes.
    working: Option<Working>,
    /// The preset hue the puck is currently snapped to, if any — used to fire
    /// the alignment haptic only on ENTERING a snap, not every move within it.
    snapped_hue: Option<f32>,
    /// Whether the puck sits in the disc's neutral detent (same purpose).
    at_neutral: bool,
    /// The depth wave's last tick, for its ratchet haptic.
    depth_step: Option<u8>,
    /// When the saturation dial drag started (drives the wave's swim phase).
    wave_drag_started: Option<Instant>,
    /// Release settle: (release time, phase at release). The wave eases to
    /// the nearest whole cycle over 400 ms instead of freezing mid-wave.
    wave_settle: Option<(Instant, f32)>,
    /// Previous pointer y during a vertical knob drag (incremental deltas).
    knob_prev_y: Option<f32>,
    /// The detent index whose ±9° capture band the knob currently sits in —
    /// the alignment haptic fires on ENTERING a band only.
    knob_capture: Option<usize>,
    /// The disc's rim, for one display lightness.
    chrome_disc: RefCell<Option<(f32, Rc<[crate::ui_types::Hsla]>)>>,
}

impl ThemePickerState {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        bridge: HostBridge,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    ) -> Self {
        ThemePickerState {
            state,
            bridge,
            space_draft,
            presence: super::anim::Presence::default(),
            leaving: None,
            target: None,
            drag: None,
            bounds: Rc::new(RefCell::new(PickerBounds::default())),
            working: None,
            snapped_hue: None,
            at_neutral: false,
            depth_step: None,
            wave_drag_started: None,
            wave_settle: None,
            knob_prev_y: None,
            knob_capture: None,
            chrome_disc: RefCell::new(None),
        }
    }

    /// The picker as it is drawn, while it is mounted: it leaves showing what
    /// it had.
    pub(super) fn chrome_projection(&self) -> Option<ThemePickerProjection> {
        let open = self.is_open();
        let (space_theme, working) = if open {
            (self.target_space_theme()?, self.working.clone()?)
        } else if self.presence.is_mounted() {
            self.leaving.clone()?
        } else {
            return None;
        };
        // Secant's GPU gradient carries at most 16 stops (`MAX_STOPS`): 15
        // rim samples plus the closing wrap stop at 1.0 = 16 stops exact,
        // covering all 360° with zero truncation.
        const DISC_STOPS: usize = 15;
        const WAVE_RUNS: usize = 16;
        let preview = Theme::resolve(&space_theme);
        let chip_stops: Vec<(f32, crate::ui_types::Hsla)> = if preview.frame_stops.len() < 2 {
            vec![(0.0, preview.frame_base)]
        } else {
            preview
                .window_offsets()
                .into_iter()
                .zip(preview.frame_stops.iter().copied())
                .collect()
        };
        let active = working.active_pos();
        let depth = FieldBand::for_appearance(space_theme.appearance).radius(active.l);
        let disc_l = disc_lightness(space_theme.appearance);
        let disc = {
            let mut cached = self.chrome_disc.borrow_mut();
            match cached.as_ref() {
                Some((l, rim)) if *l == disc_l => rim.clone(),
                _ => {
                    let rim: Rc<[crate::ui_types::Hsla]> = (0..DISC_STOPS)
                        .map(|n| {
                            disc_tint(
                                1.0,
                                std::f32::consts::TAU * n as f32 / DISC_STOPS as f32,
                                disc_l,
                            )
                        })
                        .collect();
                    *cached = Some((disc_l, rim.clone()));
                    rim
                }
            }
        };
        let travel = FIELD_SIZE * 0.5 - FIELD_INSET;
        let pucks = (0..working.seeds.len())
            .filter(|ix| *ix != working.active)
            .chain(std::iter::once(working.active))
            .map(|index| {
                let seed = working.seeds[index];
                let angle = seed.h_deg.to_radians();
                let reach = (seed.s / full_strength(space_theme.appearance)).min(1.0) * travel;
                ThemePuck {
                    index,
                    x: FIELD_SIZE * 0.5 + angle.cos() * reach,
                    y: FIELD_SIZE * 0.5 + angle.sin() * reach,
                    paint: seed.color().to_hsla(),
                    selected: index == working.active,
                }
            })
            .collect();
        let wave = (0..WAVE_RUNS)
            .map(|n| {
                let t = (n as f32 + 0.5) / WAVE_RUNS as f32;
                let l = if space_theme.appearance.is_dark() {
                    0.30 + 0.42 * t
                } else {
                    0.90 - 0.18 * t
                };
                oklch::constrain(l, active.s.max(0.55), active.h_deg).to_hsla()
            })
            .collect();
        let count = working.seeds.len();
        Some(ThemePickerProjection {
            interactive: open,
            compact: self.state.borrow().height < 690.0,
            visibility: self.presence.visibility(),
            name: PRESETS
                .iter()
                .find(|preset| space_theme.approx_eq(&preset.space_theme()))
                .map_or("Custom", |preset| preset.name),
            dark: space_theme.appearance.is_dark(),
            chip_stops,
            chip_ink: preview.text_primary,
            chip_quiet: preview.text_secondary,
            disc,
            disc_centre: disc_tint(0.0, 0.0, disc_l),
            pucks,
            linked: working.linked,
            count,
            can_add: count < UI_MAX_SEEDS,
            depth,
            wave,
            thumb: active.color().to_hsla(),
            phase: self.wave_phase().0,
            presets: PRESETS
                .iter()
                .map(|preset| ThemePot {
                    name: preset.name,
                    paint: preset.seed().to_hsla(),
                    active: space_theme.approx_eq(&preset.space_theme()),
                })
                .collect(),
            g: working.g,
            angle: knob_display_angle(working.g),
            translucency: working.translucency,
        })
    }

    /// A press or drag on the picker.
    pub(super) fn take_press(&mut self, press: ThemePress) {
        match press {
            ThemePress::Appearance(appearance) => self.set_picker_appearance(appearance),
            ThemePress::Preset(index) => {
                if let Some(preset) = PRESETS.get(index) {
                    self.apply_preset(*preset);
                }
            }
            ThemePress::Select(index) => {
                if let Some(w) = self.working.as_mut().filter(|w| index < w.seeds.len()) {
                    w.active = index;
                }
            }
            ThemePress::Nudge(control, dx, dy) => self.nudge(control, dx, dy),
            ThemePress::ToggleLink => self.toggle_seed_link(),
            ThemePress::AddSeed => self.add_seed(),
            ThemePress::RemoveSeed => self.remove_last_seed(),
            ThemePress::Begin {
                control,
                rect: (x0, y0, w, h),
                x,
                y,
            } => {
                let bounds = crate::ui_types::Bounds::new(
                    crate::ui_types::point(px(x0), px(y0)),
                    crate::ui_types::size(px(w), px(h)),
                );
                let at = crate::ui_types::point(px(x), px(y));
                {
                    let mut probes = self.bounds.borrow_mut();
                    match control {
                        ThemeControl::Field(_) => probes.field = Some(bounds),
                        ThemeControl::Depth => probes.dial = Some(bounds),
                        ThemeControl::Knob => probes.knob = Some(bounds),
                        ThemeControl::Glass => probes.translucency = Some(bounds),
                    }
                }
                match control {
                    ThemeControl::Field(seed) => self.begin_color_field_drag(seed, at),
                    ThemeControl::Depth => self.begin_depth_drag(at),
                    ThemeControl::Knob => self.begin_knob_drag(at),
                    ThemeControl::Glass => self.begin_glass_drag(PickerDrag::Translucency, at),
                }
            }
            ThemePress::Move { x, y } => {
                self.move_picker_drag(crate::ui_types::point(px(x), px(y)))
            }
            ThemePress::End => self.end_picker_drag(),
            ThemePress::Dismiss => self.close(),
        }
    }

    /// The live drag follows the pointer.
    fn move_picker_drag(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        match self.drag {
            Some(PickerDrag::ColorField) => self.update_color_field(position),
            Some(PickerDrag::Depth) => self.update_depth(position),
            Some(PickerDrag::Knob { .. }) => self.update_knob(position),
            Some(target @ PickerDrag::Translucency) => self.update_glass_slider(target, position),
            None => {}
        }
    }

    /// Whether the picker popover is open. The root's window-drag zone
    /// gating (frame/drag_regions.rs) reads it each render: the zones push
    /// empty while any overlay is up.
    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    pub(super) fn open_for_space(&mut self, space_id: uuid::Uuid) {
        // An Incognito window's look is fixed.
        let presented = {
            let state = self.state.borrow();
            !state.seal.refuses_durable() && state.presented_space(space_id).is_some()
        };
        if presented {
            self.open_on(ThemePickerTarget::Space(space_id));
        }
    }

    pub(super) fn open_for_draft(&mut self) {
        if self.space_draft.borrow().is_open() {
            self.open_on(ThemePickerTarget::Draft);
        }
    }

    fn open_on(&mut self, target: ThemePickerTarget) {
        self.drop_preview();
        self.presence.set(true);
        self.leaving = None;
        self.target = Some(target);
        self.reset_transients();
        self.sync_working();
    }

    pub(super) fn close_for_draft(&mut self) {
        if self.target == Some(ThemePickerTarget::Draft) {
            self.close();
        }
    }

    pub(super) fn force_close(&mut self) {
        self.close();
    }

    fn close(&mut self) {
        if !self.is_open() {
            return;
        }
        self.leaving = self.target_space_theme().zip(self.working.clone());
        self.presence.set(false);
        self.target = None;
        self.drop_preview();
        self.reset_transients();
    }

    /// Forget this window's uncommitted theme edit: the window presents the
    /// host's committed theme again.
    fn drop_preview(&self) {
        self.state.borrow_mut().space_theme_preview = None;
    }

    fn reset_transients(&mut self) {
        self.drag = None;
        self.snapped_hue = None;
        self.at_neutral = false;
        self.depth_step = None;
        self.wave_drag_started = None;
        self.wave_settle = None;
        self.knob_prev_y = None;
        self.knob_capture = None;
    }

    /// Recover the working manifold positions from the active space's stored
    /// theme (`manifold_seeds`: ALL stored seeds, each projected; grain lands
    /// on the nearest detent). The first seed starts active. `None` when no
    /// space is active.
    fn sync_working(&mut self) {
        let target = self.target;
        self.working = match (target, self.target_space_theme()) {
            (Some(target), Some(theme)) => {
                let seeds: Vec<SeedPos> = theme
                    .manifold_seeds()
                    .into_iter()
                    .take(UI_MAX_SEEDS)
                    .map(|(seed, s)| SeedPos {
                        l: seed.l,
                        s,
                        h_deg: seed.h_deg,
                    })
                    .collect();
                let (quiet_l, own_depth) = stored_depth(&theme, seeds[0]);
                Some(Working {
                    target,
                    seeds,
                    active: 0,
                    linked: true,
                    quiet_l,
                    own_depth,
                    g: nearest_detent(theme.grain),
                    translucency: theme.translucency.clamp(0.0, 1.0),
                })
            }
            _ => None,
        };
    }

    /// Edit the target's theme: a space's lands in this window's preview, a
    /// draft's in the draft controller. Returns the space id and the resulting
    /// theme so callers can serialize a `space_theme_changed` event. `None`
    /// when the target is gone.
    fn edit_target_space_theme(
        &self,
        edit: impl FnOnce(&mut SpaceTheme),
    ) -> Option<(Option<uuid::Uuid>, SpaceTheme)> {
        let target = self.working.as_ref().map(|w| w.target).or(self.target)?;
        match target {
            ThemePickerTarget::Space(target) => {
                let mut state = self.state.borrow_mut();
                let mut theme = state.presented_space(target)?.theme;
                edit(&mut theme);
                theme.translucency = theme.translucency.clamp(0.0, 1.0);
                state.space_theme_preview = Some(SpaceThemePreview {
                    space_id: target,
                    theme: theme.clone(),
                });
                Some((Some(target), theme))
            }
            ThemePickerTarget::Draft => {
                let mut controller = self.space_draft.borrow_mut();
                let changed = controller.edit(|draft| {
                    edit(&mut draft.theme);
                    let glass = draft.theme.translucency.clamp(0.0, 1.0);
                    draft.theme.translucency = glass;
                });
                changed.then(|| (None, controller.draft().unwrap().theme.clone()))
            }
        }
    }

    /// The menu-target space's theme (a clone).
    fn target_space_theme(&self) -> Option<SpaceTheme> {
        match self.target? {
            ThemePickerTarget::Space(target) => self
                .state
                .borrow()
                .presented_space(target)
                .map(|space| space.theme),
            ThemePickerTarget::Draft => self
                .space_draft
                .borrow()
                .draft()
                .map(|draft| draft.theme.clone()),
        }
    }

    pub(super) fn emit_active_space_theme(&self, id: Option<uuid::Uuid>, theme: &SpaceTheme) {
        let Some(id) = id else {
            return;
        };
        self.bridge.emit(HostEvent::SpaceThemeChanged {
            space_id: id.to_string(),
            colors: theme
                .seed_colors
                .iter()
                .map(|c| crate::theme::hsla_to_rgb_hex(*c))
                .collect(),
            grain: theme.grain,
            appearance: theme.appearance,
            translucency: theme.translucency,
        });
    }

    /// The only arrangement writer. Independent edits must preserve even
    /// out-of-band legacy bytes. Rebuilding a neighbour from its projected
    /// puck can change its hex value without moving it on screen.
    fn write_working_seeds(&self, edit: SeedEdit) -> Option<(Option<uuid::Uuid>, SpaceTheme)> {
        let w = self.working.as_ref()?;
        let current = self.target_space_theme()?;
        let mut seeds = if current.seed_colors.is_empty() {
            vec![current.manifold_seed().0.to_hsla()]
        } else {
            current.seed_colors
        };
        match edit {
            SeedEdit::Count => {
                seeds.truncate(w.seeds.len());
                seeds.extend(
                    w.seeds[seeds.len()..]
                        .iter()
                        .map(|pos| pos.color().to_hsla()),
                );
            }
            SeedEdit::Selection if !w.linked => {
                *seeds.get_mut(w.active)? = w.active_pos().color().to_hsla();
            }
            SeedEdit::All | SeedEdit::Selection => {
                seeds = w.seeds.iter().map(|pos| pos.color().to_hsla()).collect();
            }
        }
        self.edit_target_space_theme(|theme| theme.seed_colors = seeds)
    }

    fn commit_selection(&self) {
        if let Some((id, theme)) = self.write_working_seeds(SeedEdit::Selection) {
            self.emit_active_space_theme(id, &theme);
        }
    }

    fn nudge(&mut self, control: ThemeControl, dx: f32, dy: f32) {
        let Some(theme) = self.target_space_theme() else {
            return;
        };
        let Some(w) = self.working.as_mut() else {
            return;
        };
        let delta = dx + dy;
        match control {
            ThemeControl::Field(index) => {
                if let Some(i) = index.filter(|i| *i < w.seeds.len()) {
                    w.active = i;
                }
                let pos = w.active_pos();
                w.colour(
                    theme.appearance,
                    (pos.s / full_strength(theme.appearance) + dy * 0.05).clamp(0.0, 1.0),
                    (pos.h_deg + dx * 5.0).rem_euclid(360.0),
                );
            }
            ThemeControl::Depth => {
                let band = FieldBand::for_appearance(theme.appearance);
                w.depth(
                    band,
                    band.lightness(band.radius(w.active_pos().l) + delta * 0.05),
                );
            }
            ThemeControl::Knob | ThemeControl::Glass => {
                if control == ThemeControl::Knob {
                    w.g = nearest_detent(w.g + 0.25 * delta);
                } else {
                    w.translucency = (w.translucency + 0.05 * delta).clamp(0.0, 1.0);
                }
                let (g, glass) = (w.g, w.translucency);
                if let Some((id, result)) = self.edit_target_space_theme(|t| match control {
                    ThemeControl::Knob => t.grain = g,
                    _ => t.translucency = glass,
                }) {
                    self.emit_active_space_theme(id, &result);
                }
                return;
            }
        }
        self.commit_selection();
    }

    /// Appearance segmented control — updates and persists immediately.
    /// Marks the appearance as user-chosen (suppressing the puck-drag
    /// auto-suggestion) and re-projects EVERY working seed across the
    /// appearance bands so the stored list stays
    /// band-matched.
    fn set_picker_appearance(&mut self, appearance: Appearance) {
        self.bridge.emit(HostEvent::Haptic {
            pattern: HapticPattern::LevelChange,
        });
        let before = self
            .target_space_theme()
            .map_or(appearance, |theme| theme.appearance);
        if let Some(working) = self.working.as_mut() {
            // An untouched theme keeps its depth across; a picked colour is
            // as strong in the other appearance.
            let picked = (working.active_pos().l - working.quiet_l).abs() > 1e-3;
            for pos in &mut working.seeds {
                let reprojected = oklch::seed_for_appearance(pos.color(), pos.s, appearance);
                pos.l = reprojected.l;
                if picked {
                    pos.s *= full_strength(appearance) / full_strength(before);
                }
                pos.s = pos.s.min(full_strength(appearance));
            }
            working.quiet_l = if picked {
                starting_l(appearance)
            } else {
                working.active_pos().l
            };
            if picked {
                let linked = std::mem::replace(&mut working.linked, true);
                working.follow_depth(appearance);
                working.linked = linked;
            }
        }
        self.write_working_seeds(SeedEdit::All);
        if let Some((id, theme)) = self.edit_target_space_theme(|t| t.appearance = appearance) {
            self.emit_active_space_theme(id, &theme);
        }
    }

    /// Apply a whole preset (seed + saturation + grain detent + appearance).
    /// Presets are single-seed one-tap themes: the tap replaces the WHOLE
    /// seed list, so the result is a flat frame in the preset's color.
    fn apply_preset(&mut self, preset: ThemePreset) {
        self.bridge.emit(HostEvent::Haptic {
            pattern: HapticPattern::Alignment,
        });
        let target = self.target;
        if let (Some(target), Some((id, theme))) = (
            target,
            self.edit_target_space_theme(|t| {
                // Presets replace the COLOR; the one material strength survives.
                t.apply_preset(preset);
            }),
        ) {
            self.working = Some(Working {
                target,
                seeds: vec![SeedPos {
                    l: preset.l.clamp(oklch::PUCK_L_MIN, oklch::PUCK_L_MAX),
                    s: preset.s,
                    h_deg: preset.h_deg,
                }],
                active: 0,
                linked: true,
                quiet_l: preset.l.clamp(oklch::PUCK_L_MIN, oklch::PUCK_L_MAX),
                own_depth: false,
                g: preset.grain,
                translucency: theme.translucency,
            });
            self.emit_active_space_theme(id, &theme);
        }
    }

    // --- Seed controls -------------------------------------------------------

    fn toggle_seed_link(&mut self) {
        if let Some(working) = self.working.as_mut() {
            working.linked = !working.linked;
        }
    }

    /// Suggest a harmonic colour without changing existing stops.
    fn add_seed(&mut self) {
        {
            let Some(appearance) = self.target_space_theme().map(|theme| theme.appearance) else {
                return;
            };
            let Some(working) = self.working.as_mut() else {
                return;
            };
            if working.seeds.len() >= UI_MAX_SEEDS {
                return;
            }
            let Some(pos) = derive_new_seed(&working.seeds) else {
                return;
            };
            working.seeds.push(pos);
            working.active = working.seeds.len() - 1;
            working.follow_new_depth(appearance);
        }
        if let Some((id, theme)) = self.write_working_seeds(SeedEdit::Count) {
            self.emit_active_space_theme(id, &theme);
        }
    }

    /// Remove the last seed (minimum one), matching the compact +/- control.
    fn remove_last_seed(&mut self) {
        {
            let Some(working) = self.working.as_mut() else {
                return;
            };
            if working.seeds.len() <= 1 {
                return;
            }
            working.seeds.pop();
            working.linked |= working.seeds.len() == 1;
            working.active = working.active.min(working.seeds.len() - 1);
        }
        if let Some((id, theme)) = self.write_working_seeds(SeedEdit::Count) {
            self.emit_active_space_theme(id, &theme);
        }
    }

    // --- The manifold field --------------------------------------------------

    fn begin_color_field_drag(
        &mut self,
        seed_index: Option<usize>,
        position: crate::ui_types::Point<crate::ui_types::Pixels>,
    ) {
        if let (Some(ix), Some(working)) = (seed_index, self.working.as_mut())
            && ix < working.seeds.len()
        {
            working.active = ix;
            // Selecting a puck near its edge must not be a colour edit.
            self.drag = Some(PickerDrag::ColorField);
            return;
        }
        self.drag = Some(PickerDrag::ColorField);
        self.update_color_field(position);
    }

    /// Map a window-space pointer position onto the manifold field for the
    /// ACTIVE seed: angle -> hue, radius -> saturation. Snaps hue to preset hues (±7°) with the alignment haptic
    /// on entering a snap.
    fn update_color_field(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        let Some(bounds) = self.bounds.borrow().field else {
            return;
        };
        if self.working.is_none() {
            return;
        }
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let center_x = f32::from(bounds.origin.x) + width * 0.5;
        let center_y = f32::from(bounds.origin.y) + height * 0.5;
        let dx = f32::from(position.x) - center_x;
        let dy = f32::from(position.y) - center_y;
        let travel_radius = (width.min(height) * 0.5 - FIELD_INSET).max(1.0);
        let mut rho = (dx.hypot(dy) / travel_radius).clamp(0.0, 1.0);
        // The centre is a detent: the neutral (no colour) catches the puck.
        let neutral = rho < NEUTRAL_SNAP;
        if neutral {
            rho = 0.0;
        }
        let mut hue = dy.atan2(dx).to_degrees().rem_euclid(360.0);

        // Snap the hue to the nearest preset hue within the ±7° band.
        let snapped_to = preset_snap_hues()
            .into_iter()
            .find(|snap| hue_delta(hue, *snap).abs() < HUE_SNAP_DEG);
        if let Some(snap) = snapped_to {
            hue = snap;
        }
        let previous = self.snapped_hue;
        let entered_snap = match (previous, snapped_to) {
            (None, Some(_)) => true,
            (Some(prev), Some(snap)) => (prev - snap).abs() > 1e-4,
            _ => false,
        };
        self.snapped_hue = snapped_to;
        let entered_neutral = neutral && !self.at_neutral;
        self.at_neutral = neutral;
        if entered_snap || entered_neutral {
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Alignment,
            });
        }

        let Some(appearance) = self.target_space_theme().map(|theme| theme.appearance) else {
            return;
        };
        if let Some(working) = self.working.as_mut() {
            working.colour(appearance, rho, hue);
        }
        self.write_working_seeds(SeedEdit::Selection);
    }

    // --- The depth wave -----------------------------------------------------

    fn begin_depth_drag(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        self.drag = Some(PickerDrag::Depth);
        self.wave_settle = None;
        self.wave_drag_started = Some(Instant::now());
        self.depth_step = None;
        self.update_depth(position);
    }

    /// Map the pointer x onto the wave and set the ACTIVE seed's depth
    /// within the appearance's band (a linked arrangement moves together).
    /// Crossing each of the wave's [`DEPTH_STEPS`] ticks is an alignment
    /// haptic, so depth has a felt grain.
    fn update_depth(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        let Some(bounds) = self.bounds.borrow().dial else {
            return;
        };
        let Some(appearance) = self.target_space_theme().map(|theme| theme.appearance) else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= DIAL_THUMB_W {
            return;
        }
        let t = ((f32::from(position.x) - origin_x - DIAL_THUMB_W * 0.5) / (width - DIAL_THUMB_W))
            .clamp(0.0, 1.0);
        let step = (t * DEPTH_STEPS).round() as u8;
        if self.depth_step.is_some_and(|prev| prev != step) {
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Alignment,
            });
        }
        self.depth_step = Some(step);
        let band = FieldBand::for_appearance(appearance);
        let l = band.lightness(t);
        let Some(working) = self.working.as_mut() else {
            return;
        };
        working.depth(band, l);
        self.write_working_seeds(SeedEdit::Selection);
    }

    /// The wave's current phase and whether it is animating (swimming during
    /// a drag, or settling to the nearest whole cycle after release).
    fn wave_phase(&self) -> (f32, bool) {
        const TAU: f32 = std::f32::consts::TAU;
        if let Some(started) = self.wave_drag_started {
            return (started.elapsed().as_secs_f32() * TAU * WAVE_SWIM_HZ, true);
        }
        if let Some((released, phase0)) = self.wave_settle {
            let t = released.elapsed().as_secs_f32() / WAVE_SETTLE_SECS;
            if t < 1.0 {
                let eased = 1.0 - (1.0 - t).powi(5); // ease-out-quint
                let target = (phase0 / TAU).round() * TAU;
                return (phase0 + (target - phase0) * eased, true);
            }
        }
        (0.0, false)
    }

    // --- The texture knob ----------------------------------------------------

    fn begin_knob_drag(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        let angular = match self.bounds.borrow().knob {
            Some(bounds) => {
                let cx_ = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
                let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
                let dx = f32::from(position.x) - cx_;
                let dy = f32::from(position.y) - cy;
                dx.hypot(dy) >= KNOB_RING_GRAB
            }
            None => false,
        };
        self.drag = Some(PickerDrag::Knob { angular });
        self.knob_prev_y = Some(position.y.into());
        self.update_knob(position);
    }

    /// Drive the knob: pointer angle when the grab started on the ring,
    /// vertical drag-to-rotate (drag up = clockwise, 1° per 1.2 px)
    /// otherwise. Free-moving during the drag; the alignment haptic fires on
    /// entering a detent's ±9° capture band; release hard-snaps.
    fn update_knob(&mut self, position: crate::ui_types::Point<crate::ui_types::Pixels>) {
        let Some(PickerDrag::Knob { angular }) = self.drag else {
            return;
        };
        let Some(bounds) = self.bounds.borrow().knob else {
            return;
        };
        let Some(g0) = self.working.as_ref().map(|working| working.g) else {
            return;
        };
        let py: f32 = position.y.into();
        let mut g = g0;
        if angular {
            let center_x = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
            let center_y = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let dx = f32::from(position.x) - center_x;
            let dy = py - center_y;
            // 0° at 12 o'clock, clockwise positive; the sweep's dead zone at
            // the bottom clamps to the nearer end.
            let angle = dx.atan2(-dy).to_degrees().clamp(KNOB_START, -KNOB_START);
            g = (angle - KNOB_START) / KNOB_SWEEP;
        } else {
            let prev = self.knob_prev_y.unwrap_or(py);
            g = (g + (prev - py) * KNOB_DEG_PER_PX / KNOB_SWEEP).clamp(0.0, 1.0);
            self.knob_prev_y = Some(py);
        }

        // Alignment haptic on ENTERING a detent's magnetic band.
        let raw_angle = KNOB_START + KNOB_SWEEP * g;
        let capture = KNOB_DETENTS.iter().position(|detent| {
            (raw_angle - (KNOB_START + KNOB_SWEEP * detent)).abs() <= KNOB_CAPTURE_DEG
        });
        if capture.is_some() && capture != self.knob_capture {
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Alignment,
            });
        }
        self.knob_capture = capture;

        if let Some(working) = self.working.as_mut() {
            working.g = g;
        }
        self.edit_target_space_theme(|theme| theme.grain = g);
    }

    // --- The material (glass) sliders ---------------------------------------
    //
    // One slider drives frame, sidebar, and palette derivation. The two legacy
    // ABI/persistence fields mirror it but have no surfaced control.

    fn begin_glass_drag(
        &mut self,
        target: PickerDrag,
        position: crate::ui_types::Point<crate::ui_types::Pixels>,
    ) {
        self.drag = Some(target);
        self.update_glass_slider(target, position);
    }

    fn update_glass_slider(
        &mut self,
        target: PickerDrag,
        position: crate::ui_types::Point<crate::ui_types::Pixels>,
    ) {
        let bounds = {
            let probes = self.bounds.borrow();
            match target {
                PickerDrag::Translucency => probes.translucency,
                _ => None,
            }
        };
        let Some(bounds) = bounds else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= GLASS_THUMB {
            return;
        }
        let value = ((f32::from(position.x) - origin_x - GLASS_THUMB * 0.5)
            / (width - GLASS_THUMB))
            .clamp(0.0, 1.0);
        if let Some(working) = self.working.as_mut()
            && target == PickerDrag::Translucency
        {
            working.translucency = value;
        }
        if let Some((id, theme)) = self.edit_target_space_theme(|theme| {
            if target == PickerDrag::Translucency {
                theme.translucency = value;
            }
        }) {
            // Native material visibility depends on the authoritative value,
            // so glass edits publish live rather than exposing raw clear
            // window pixels until mouse-up.
            self.emit_active_space_theme(id, &theme);
        }
    }

    // --- Drag lifecycle ------------------------------------------------------

    /// Release a picker drag: settle per-control state (wave settle, knob
    /// detent snap, appearance auto-suggestion) and persist the final theme.
    fn end_picker_drag(&mut self) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        self.snapped_hue = None;
        self.knob_prev_y = None;
        match drag {
            // The disc spans only the current appearance's depths, so a
            // drag never implies the other appearance; the chip's swatches
            // are the one place appearance changes.
            PickerDrag::ColorField => {}
            PickerDrag::Depth => {
                let (phase, _) = self.wave_phase();
                self.wave_drag_started = None;
                self.wave_settle = Some((Instant::now(), phase));
            }
            PickerDrag::Knob { .. } => {
                // g is ALWAYS a detent value after release.
                let mut snapped = None;
                if let Some(working) = self.working.as_mut() {
                    working.g = nearest_detent(working.g);
                    snapped = Some(working.g);
                }
                self.knob_capture = None;
                if let Some(g) = snapped {
                    self.edit_target_space_theme(|theme| theme.grain = g);
                }
            }
            PickerDrag::Translucency => {}
        }
        if let (Some(theme), Some(id)) = (
            self.target_space_theme(),
            self.working.as_ref().map(|working| match working.target {
                ThemePickerTarget::Space(id) => Some(id),
                ThemePickerTarget::Draft => None,
            }),
        ) {
            self.emit_active_space_theme(id, &theme);
        }
    }
}

impl ThemePickerState {
    /// The entry or exit is still moving.
    pub(super) fn is_moving(&self) -> bool {
        self.presence.is_moving()
    }

    /// What a frame settles before it paints. True when this frame closed a
    /// picker whose draft ended, which then paints nothing.
    pub(super) fn advance(&mut self) -> bool {
        if !self.is_open() {
            if !self.presence.is_mounted() {
                self.leaving = None;
            }
            return false;
        }
        // The wheel-silence swipe gateway does not reach this picker. Its
        // shared draft reducer still closes first; the next advance consumes
        // that tombstone and drops every picker-local transient before it
        // can target a later draft generation.
        if self.target == Some(ThemePickerTarget::Draft) && !self.space_draft.borrow().is_open() {
            self.presence.set(false);
            self.target = None;
            self.reset_transients();
            return true;
        }
        // Keep the menu-target stable even when it is an inactive rail item.
        // External same-space pushes do not resync: local positions carry more
        // fidelity than their persisted hex projection.
        if self.working.as_ref().map(|w| w.target) != self.target {
            self.sync_working();
        }
        false
    }
}

#[cfg(test)]
mod tests;
