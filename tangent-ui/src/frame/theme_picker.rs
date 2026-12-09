//! Space theme picker: the seed swatch row, the OKLCH manifold field, the
//! wavy saturation dial, the rotating texture knob, presets, appearance.
//!
//! [`ThemePickerState`] owns the open/drag/selection state and talks to the
//! host only through its [`HostBridge`] clone. The root frame holds it,
//! delegates toggles, and advances it each tick, so live edits retint the
//! chrome on the same frame; the Secant picker draws its projection.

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
    AddSeed,
    RemoveSeed,
    /// A drag starting on `control`, whose window rect is `rect`.
    Begin { control: ThemeControl, rect: (f32, f32, f32, f32), x: f32, y: f32 },
    Move { x: f32, y: f32 },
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

impl Working {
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

/// Move a linked arrangement's depth by the one L delta the wave asks of the
/// active seed, bounded as a group by the first seed to reach `min_l..=max_l`,
/// so every pairwise delta-L survives without pushing any seed into the
/// split-polarity dead zone.
fn translate_linked_depth_in_band(seeds: &mut [SeedPos], active: usize, requested_l: f32, min_l: f32, max_l: f32) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let lo = seeds.iter().map(|seed| min_l - seed.l).fold(f32::NEG_INFINITY, f32::max);
    let hi = seeds.iter().map(|seed| max_l - seed.l).fold(f32::INFINITY, f32::min);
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
    translate_linked_depth_in_band(seeds, active, requested_l, oklch::PUCK_L_MIN, oklch::PUCK_L_MAX);
}

/// Move a linked arrangement across the disc toward the active seed's new
/// (s, h): one group-bounded `s` delta (every pairwise delta-s survives) and
/// one shortest-arc hue rotation (hue is circular, so nothing is lost).
fn translate_linked_colour(seeds: &mut [SeedPos], active: usize, requested_s: f32, requested_h: f32) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let lo = seeds.iter().map(|seed| -seed.s).fold(f32::NEG_INFINITY, f32::max);
    let hi = seeds.iter().map(|seed| 1.0 - seed.s).fold(f32::INFINITY, f32::min);
    let s_delta = (requested_s - anchor.s).clamp(lo, hi);
    let h_delta = hue_delta(requested_h, anchor.h_deg);
    for seed in seeds {
        seed.s = (seed.s + s_delta).clamp(0.0, 1.0);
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
    pub(crate) fn open_theme_picker_for_space(
        &mut self,
        space_id: uuid::Uuid,
    ) {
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
            Self { centre: oklch::DARK_BAND.0, rim: oklch::DARK_SAFE_MAX }
        } else {
            // Stay inside LIGHT_BAND (0.72..=0.93) so Light mode can never drop
            // into the mid-band split-polarity zone, where Secant flips to
            // white icons on dark glass while the text stays black.
            Self { centre: oklch::LIGHT_BAND.1, rim: oklch::LIGHT_BAND.0 }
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

/// How light the disc is drawn for an appearance and current depth (0..=1).
/// Keeps every hue rich and legible while tracking the active depth so the
/// color directly under the puck genuinely matches the Space theme it picks.
fn disc_lightness(appearance: Appearance, depth: f32) -> f32 {
    let d = depth.clamp(0.0, 1.0);
    if appearance.is_dark() {
        0.34 + 0.24 * d
    } else {
        // Light depth travels airy (0.93) -> rich (0.72) left to right.
        0.90 - 0.18 * d
    }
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
            preview.window_offsets().into_iter().zip(preview.frame_stops.iter().copied()).collect()
        };
        let active = working.active_pos();
        let depth = FieldBand::for_appearance(space_theme.appearance).radius(active.l);
        // Quantize to 0.01 so the disc cache stays hot while idle.
        let disc_l = (disc_lightness(space_theme.appearance, depth) * 100.0).round() / 100.0;
        let disc = {
            let mut cached = self.chrome_disc.borrow_mut();
            match cached.as_ref() {
                Some((l, rim)) if *l == disc_l => rim.clone(),
                _ => {
                    let rim: Rc<[crate::ui_types::Hsla]> = (0..DISC_STOPS)
                        .map(|n| disc_tint(1.0, std::f32::consts::TAU * n as f32 / DISC_STOPS as f32, disc_l))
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
                ThemePuck {
                    index,
                    x: FIELD_SIZE * 0.5 + angle.cos() * seed.s * travel,
                    y: FIELD_SIZE * 0.5 + angle.sin() * seed.s * travel,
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
    pub(super) fn from_chrome(&mut self, press: ThemePress) {
        match press {
            ThemePress::Appearance(appearance) => self.set_picker_appearance(appearance),
            ThemePress::Preset(index) => {
                if let Some(preset) = PRESETS.get(index) {
                    self.apply_preset(*preset);
                }
            }
            ThemePress::ToggleLink => self.toggle_seed_link(),
            ThemePress::AddSeed => self.add_seed(),
            ThemePress::RemoveSeed => self.remove_last_seed(),
            ThemePress::Begin { control, rect: (x0, y0, w, h), x, y } => {
                let bounds = crate::ui_types::Bounds::new(crate::ui_types::point(px(x0), px(y0)), crate::ui_types::size(px(w), px(h)));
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
            ThemePress::Move { x, y } => self.move_picker_drag(crate::ui_types::point(px(x), px(y))),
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
        if self.state.borrow().presented_space(space_id).is_some() {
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
            (Some(target), Some(theme)) => Some(Working {
                target,
                seeds: theme
                    .manifold_seeds()
                    .into_iter()
                    .take(UI_MAX_SEEDS)
                    .map(|(seed, s)| SeedPos {
                        l: seed.l,
                        s,
                        h_deg: seed.h_deg,
                    })
                    .collect(),
                active: 0,
                linked: true,
                g: nearest_detent(theme.grain),
                translucency: theme.translucency.clamp(0.0, 1.0),
            }),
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

    fn emit_active_space_theme(&self, id: Option<uuid::Uuid>, theme: &SpaceTheme) {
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

    /// Write ALL working positions through to the active space's theme as the
    /// constrained seed list — a stored multi-seed theme round-trips whole
    /// (never collapsed to its primary). Does NOT emit to the host — live
    /// drags persist on release, discrete edits emit via the returned
    /// `(space id, theme)` themselves.
    ///
    /// **This is the harmony gateway.** Every path that changes a seed — puck
    /// drag, saturation dial, appearance flip, the + control — funnels here,
    /// so projecting the arrangement onto the harmony constraint at this one
    /// point is what makes "no stored arrangement is disharmonic" true rather
    /// than hopeful. The projection writes back into `working` before deriving
    /// the colors, so the pucks the user is watching and the bytes we persist
    /// are the same arrangement; a puck that snapped is visible feedback, not
    /// a hidden correction. The ACTIVE seed anchors the projection: whichever
    /// puck the user is holding keeps the hue they put it at, and the others
    /// move to stay in relation to it.
    ///
    /// Enforced on WRITE only, never on read: [`SpaceTheme::manifold_seeds`]
    /// still reports stored arrangements faithfully. Retro-harmonizing on read
    /// would silently rewrite deliberate arrangements authored before this
    /// constraint existed — the same policy `project_stored` follows for the
    /// per-seed manifold, for the same reason.
    fn write_working_seeds(&mut self) -> Option<(Option<uuid::Uuid>, SpaceTheme)> {
        let working = self.working.as_mut()?;
        let anchor = working.active;
        oklch::harmonize_seeds(&mut working.seeds, anchor);
        let seeds: Vec<crate::ui_types::Hsla> = working
            .seeds
            .iter()
            .map(|pos| pos.color().to_hsla())
            .collect();
        self.edit_target_space_theme(|theme| theme.seed_colors = seeds)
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
        if let Some(working) = self.working.as_mut() {
            for pos in &mut working.seeds {
                let reprojected = oklch::seed_for_appearance(pos.color(), pos.s, appearance);
                pos.l = reprojected.l;
            }
        }
        self.write_working_seeds();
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

    /// Append a color-theory-derived seed, capped at three. A pair starts as
    /// an analogous 36° relationship. A third continues an existing pleasant
    /// hue step (18°..=120°), falling back to a 60° step for near-duplicates or
    /// a harsh interval. L and `s` are averaged so the new hue has equal
    /// perceived brightness and equal vividness relative to its own gamut.
    fn add_seed(&mut self) {
        {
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
        }
        if let Some((id, theme)) = self.write_working_seeds() {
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
            working.active = working.active.min(working.seeds.len() - 1);
        }
        if let Some((id, theme)) = self.write_working_seeds() {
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
        }
        self.drag = Some(PickerDrag::ColorField);
        self.update_color_field(position);
    }

    /// Map a window-space pointer position onto the manifold field for the
    /// ACTIVE seed: angle -> hue, radius -> depth across the current
    /// appearance's [`FieldBand`]. Snaps hue to preset hues (±7°) with the alignment haptic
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

        if let Some(working) = self.working.as_mut() {
            if working.linked && working.seeds.len() > 1 {
                translate_linked_colour(&mut working.seeds, working.active, rho, hue);
            } else {
                let pos = working.active_pos_mut();
                pos.s = rho;
                pos.h_deg = hue;
            }
        }
        self.write_working_seeds();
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
        if working.linked && working.seeds.len() > 1 {
            translate_linked_depth_in_band(&mut working.seeds, working.active, l, band.min_l(), band.max_l());
        } else {
            working.active_pos_mut().l = l;
        }
        self.write_working_seeds();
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
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} != {b}");
    }

    #[test]
    fn linked_translation_preserves_oklch_relationships() {
        let mut seeds = vec![
            SeedPos {
                l: 0.28,
                s: 0.7,
                h_deg: 350.0,
            },
            SeedPos {
                l: 0.38,
                s: 0.6,
                h_deg: 15.0,
            },
            SeedPos {
                l: 0.48,
                s: 0.8,
                h_deg: 55.0,
            },
        ];
        let before = seeds.clone();
        translate_linked_depth(&mut seeds, 1, 0.58);
        let s = seeds[1].s;
        translate_linked_colour(&mut seeds, 1, s, 85.0);

        for ix in 1..seeds.len() {
            close(seeds[ix].l - seeds[0].l, before[ix].l - before[0].l);
            close(
                hue_delta(seeds[ix].h_deg, seeds[0].h_deg),
                hue_delta(before[ix].h_deg, before[0].h_deg),
            );
            close(seeds[ix].s, before[ix].s);
            let color = seeds[ix].color();
            assert!(color.c <= oklch::gamut_max_chroma(color.l, color.h_deg) + 1e-5);
        }
        close(seeds[1].l, 0.58);
        close(seeds[1].h_deg, 85.0);
    }

    #[test]
    fn linked_translation_clamps_as_a_group_at_the_puck_band() {
        let mut seeds = vec![
            SeedPos {
                l: 0.40,
                s: 0.5,
                h_deg: 10.0,
            },
            SeedPos {
                l: 0.88,
                s: 0.8,
                h_deg: 70.0,
            },
        ];
        translate_linked_depth(&mut seeds, 0, 0.90);
        translate_linked_colour(&mut seeds, 0, 1.0, 40.0);
        close(seeds[1].l, oklch::PUCK_L_MAX);
        close(seeds[1].l - seeds[0].l, 0.48);
        close(hue_delta(seeds[1].h_deg, seeds[0].h_deg), 60.0);
        // Chroma clamps as a group too: the rim stops the vivid seed and the
        // pair keeps its 0.3 spread.
        close(seeds[1].s, 1.0);
        close(seeds[0].s, 0.7);
    }

    /// The + control derives from the PRIMARY at the arrangement's own harmony
    /// step, and stops at the product cap. A new color is never picked freely.
    #[test]
    fn added_seed_extends_the_arrangement_harmony_step() {
        let first = SeedPos {
            l: 0.30,
            s: 0.60,
            h_deg: 350.0,
        };
        let second = derive_new_seed(&[first]).expect("second seed");
        close(
            hue_delta(second.h_deg, first.h_deg),
            oklch::HARMONY_DEFAULT_STEP,
        );
        // The primary's depth and vividness carry forward — the new stop is a
        // sibling of the identity color, not an independent pick.
        close(second.l, first.l);
        close(second.s, first.s);

        let third = derive_new_seed(&[first, second]).expect("third seed");
        close(
            hue_delta(third.h_deg, second.h_deg),
            oklch::HARMONY_DEFAULT_STEP,
        );
        assert!(derive_new_seed(&[first, second, third]).is_none());
    }

    /// Every write of a seed arrangement projects it onto the harmony
    /// constraint — this is the property the picker's whole gateway exists to
    /// hold, so assert it directly on arrangements a user could produce.
    #[test]
    fn harmony_projection_binds_hue_depth_and_vividness() {
        // A deliberately incoherent arrangement: unrelated hues, one stop far
        // brighter than the primary, one far more vivid.
        let mut seeds = vec![
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 20.0,
            },
            SeedPos {
                l: 0.85,
                s: 1.00,
                h_deg: 200.0,
            },
            SeedPos {
                l: 0.20,
                s: 0.05,
                h_deg: 95.0,
            },
        ];
        oklch::harmonize_seeds(&mut seeds, 0);

        // The primary is untouched: it is the space's identity.
        close(seeds[0].l, 0.30);
        close(seeds[0].s, 0.55);
        close(seeds[0].h_deg, 20.0);

        let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
        assert!(
            (oklch::HARMONY_ANALOGOUS.0..=oklch::HARMONY_ANALOGOUS.1).contains(&step.abs())
                || (oklch::HARMONY_SOFT_COMPLEMENT.0..=oklch::HARMONY_SOFT_COMPLEMENT.1)
                    .contains(&step.abs()),
            "adjacent step {step} is not a legal harmony interval"
        );
        // One step, applied uniformly — not a per-seed hue free-for-all.
        close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);

        for seed in &seeds[1..] {
            assert!(
                (seed.l - seeds[0].l).abs() <= oklch::HARMONY_L_BAND + 1e-5,
                "depth {} escaped the band around {}",
                seed.l,
                seeds[0].l
            );
            assert!(
                (seed.s - seeds[0].s).abs() <= oklch::HARMONY_S_BAND + 1e-5,
                "vividness {} escaped the band around {}",
                seed.s,
                seeds[0].s
            );
        }
    }

    /// Dragging ANY puck sets the arrangement's step, not just the primary's —
    /// otherwise the third puck's hue control would do nothing (its hue would
    /// be recomputed from a step it had no say in and snap straight back).
    #[test]
    fn any_dragged_puck_redefines_the_harmony_step() {
        let arrangement = || {
            vec![
                SeedPos {
                    l: 0.30,
                    s: 0.55,
                    h_deg: 0.0,
                },
                SeedPos {
                    l: 0.30,
                    s: 0.55,
                    h_deg: 36.0,
                },
                SeedPos {
                    l: 0.30,
                    s: 0.55,
                    h_deg: 72.0,
                },
            ]
        };

        // The user widens the arrangement by dragging the LAST puck. Its
        // offset is two steps from the primary, so the step it implies is half
        // the distance it travelled.
        let mut seeds = arrangement();
        seeds[2].h_deg = 140.0;
        oklch::harmonize_seeds(&mut seeds, 2);
        let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
        close(step, oklch::HARMONY_ANALOGOUS.1);
        close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);

        // Reaching the soft-complement family means asking for a step no
        // analogous clamp can absorb. Only the SECOND puck can express one
        // directly: it sits a single step out, so its offset IS the step,
        // while later pucks divide their travel by their index and top out
        // near 90°.
        let mut seeds = arrangement();
        seeds[1].h_deg = 160.0;
        oklch::harmonize_seeds(&mut seeds, 1);
        let step = hue_delta(seeds[1].h_deg, seeds[0].h_deg);
        assert!(
            (oklch::HARMONY_SOFT_COMPLEMENT.0..=oklch::HARMONY_SOFT_COMPLEMENT.1)
                .contains(&step.abs()),
            "step {step} should have snapped to the soft-complement interval"
        );
        close(hue_delta(seeds[2].h_deg, seeds[1].h_deg), step);
    }

    /// Hue travel is signed by the shortest arc, so a puck dragged
    /// counter-clockwise builds a counter-clockwise arrangement rather than
    /// being flipped to the long way round.
    #[test]
    fn harmony_preserves_the_direction_the_user_dragged() {
        let mut seeds = vec![
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 0.0,
            },
            SeedPos {
                l: 0.30,
                s: 0.55,
                h_deg: 36.0,
            },
        ];
        seeds[1].h_deg = 330.0;
        oklch::harmonize_seeds(&mut seeds, 1);
        assert!(
            hue_delta(seeds[1].h_deg, seeds[0].h_deg) < 0.0,
            "a counter-clockwise drag must not resolve clockwise"
        );
    }

    /// A single-seed theme has no relationship to constrain, and presets are
    /// single-seed: harmonizing must leave them exactly alone.
    #[test]
    fn single_seed_arrangements_pass_through_untouched() {
        let mut seeds = vec![SeedPos {
            l: 0.41,
            s: 0.63,
            h_deg: 271.0,
        }];
        oklch::harmonize_seeds(&mut seeds, 0);
        close(seeds[0].l, 0.41);
        close(seeds[0].s, 0.63);
        close(seeds[0].h_deg, 271.0);
    }
}

#[cfg(test)]
mod field_dots_tests {
    use super::FieldBand;
    use crate::theme::Appearance;

    /// The wave spans only its appearance's usable depths: no near-black end
    /// in a light space, no glare in a dark one. Every preset seed of an
    /// appearance is reachable on its wave.
    #[test]
    fn each_wave_spans_its_appearance_and_reaches_its_presets() {
        let dark = FieldBand::for_appearance(Appearance::Dark);
        let light = FieldBand::for_appearance(Appearance::Light);
        assert!(light.lightness(1.0) >= crate::oklch::LIGHT_BAND.0, "the light wave entered the split-polarity dead zone");
        assert!(dark.lightness(1.0) <= crate::oklch::DARK_SAFE_MAX, "the dark wave entered the split-polarity dead zone");
        for preset in crate::theme::PRESETS {
            let band = FieldBand::for_appearance(preset.appearance);
            let l = preset.seed().l;
            let back = band.lightness(band.radius(l));
            assert!((back - l).abs() < 1e-3, "{} is unreachable on its wave", preset.name);
        }
    }
}
