//! Space theme picker: the seed swatch row, the OKLCH manifold field, the
//! wavy saturation dial, the rotating texture knob, presets, appearance.
//!
//! The picker is its own child entity ([`ThemePickerView`], E1 of the entity
//! split): it owns the open/drag/selection state that used to live in
//! [`WindowState`], renders itself (including the full-window drag capture
//! layer), and talks to the host only through its [`HostBridge`] clone. The
//! parent frame holds `Entity<ThemePickerView>`, delegates toggles, and
//! re-renders on [`ThemePickerEvent::Edited`] so live edits retint the chrome
//! on the same frame.

use super::*;
use crate::host_event::{HapticPattern, HostEvent};
use crate::oklch::{self};
use crate::state::SpaceThemePreview;
use crate::theme::{PRESETS, ThemePreset, preset_snap_hues};
use std::time::Instant;

/// Events the picker emits to its parent frame (`cx.subscribe` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum ThemePickerEvent {
    /// Open/closed changed. The root owns native overlay-glass z selection,
    /// so it must re-render even though this entity paints itself.
    VisibilityChanged,
    /// The active space's theme just changed (live drag or discrete edit).
    /// The frame re-resolves its chrome tokens from the space theme on
    /// render, so it must repaint now — a child notify alone would not
    /// dirty the parent.
    Edited,
}

impl gpui::EventEmitter<ThemePickerEvent> for ThemePickerView {}

// --- Geometry / motion constants --------------------------------------------

/// Diameter of the circular manifold field.
pub(super) const FIELD_SIZE: f32 = 256.0;
/// Diameter of the ACTIVE seed's puck; the others sit at three quarters.
pub(super) const FIELD_PUCK: f32 = 30.0;
/// The disc's paint grain: dots 3.5 pt apart on concentric rings, wide
/// enough to overlap into one continuous surface.
const FIELD_STEP: f32 = 3.5;
const FIELD_DOT: f32 = 6.0;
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
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePuck {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub paint: gpui::Hsla,
    pub selected: bool,
}

/// A preset's pot.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePot {
    pub name: &'static str,
    pub paint: gpui::Hsla,
    pub active: bool,
}

/// The picker's facts for the drawn picker.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThemePickerProjection {
    /// Open, not leaving.
    pub interactive: bool,
    pub visibility: f32,
    pub name: &'static str,
    pub dark: bool,
    /// The frame's stops, as the chip wears them.
    pub chip_stops: Vec<(f32, gpui::Hsla)>,
    pub chip_ink: gpui::Hsla,
    pub chip_quiet: gpui::Hsla,
    /// The disc's rim, evenly around from 3 o'clock, and its neutral centre.
    pub disc: Rc<[gpui::Hsla]>,
    pub disc_centre: gpui::Hsla,
    /// In paint order: the active puck last.
    pub pucks: Vec<ThemePuck>,
    pub linked: bool,
    pub count: usize,
    pub can_add: bool,
    /// Where the active seed sits on the depth wave, 0..=1.
    pub depth: f32,
    pub wave: Vec<gpui::Hsla>,
    pub thumb: gpui::Hsla,
    pub phase: f32,
    pub presets: Vec<ThemePot>,
    pub g: f32,
    /// The knob's displayed angle.
    pub angle: f32,
    pub translucency: f32,
}

/// A control a picker drag runs on.
#[cfg(feature = "secant-overlay")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ThemeControl {
    /// The disc, or one of its pucks.
    Field(Option<usize>),
    Depth,
    Knob,
    Glass,
}

/// A press or drag on the theme picker.
#[cfg(feature = "secant-overlay")]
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

/// Window-space bounds of the picker's drag surfaces, captured each paint by
/// [`ThemePickerView::picker_bounds_probe`]. Behind an `Rc<RefCell<..>>`
/// because paint closures cannot write entity fields — same pattern the old
/// `WindowState::picker_*_bounds` fields used, now scoped to this view.
#[derive(Default)]
struct PickerBounds {
    /// The circular manifold field.
    field: Option<Bounds<gpui::Pixels>>,
    /// The saturation dial track.
    dial: Option<Bounds<gpui::Pixels>>,
    /// The texture knob.
    knob: Option<Bounds<gpui::Pixels>>,
    /// The single Glass slider.
    translucency: Option<Bounds<gpui::Pixels>>,
    /// The Secant chrome supplies the rects, and GPUI's unseen paint must
    /// not overwrite them.
    #[cfg(feature = "secant-overlay")]
    from_chrome: bool,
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
/// active seed, bounded as a group by the first seed to reach the puck band,
/// so every pairwise delta-L survives.
fn translate_linked_depth(seeds: &mut [SeedPos], active: usize, requested_l: f32) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let lo = seeds.iter().map(|seed| oklch::PUCK_L_MIN - seed.l).fold(f32::NEG_INFINITY, f32::max);
    let hi = seeds.iter().map(|seed| oklch::PUCK_L_MAX - seed.l).fold(f32::INFINITY, f32::min);
    let delta = (requested_l - anchor.l).clamp(lo, hi);
    for seed in seeds {
        seed.l = (seed.l + delta).clamp(oklch::PUCK_L_MIN, oklch::PUCK_L_MAX);
    }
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
        cx: &mut Context<Self>,
    ) {
        self.theme_picker
            .update(cx, |picker, cx| picker.open_for_space(space_id, cx));
    }

    pub(crate) fn open_theme_picker_for_draft(&mut self, cx: &mut Context<Self>) {
        self.theme_picker
            .update(cx, |picker, cx| picker.open_for_draft(cx));
    }

    /// The active space's identity accent (split grouping etc.) — the same
    /// OKLCH accent derivation the resolved theme uses, so ad-hoc accents
    /// match `theme.accent` for the active space.
    pub(super) fn active_space_accent(&self) -> Option<gpui::Hsla> {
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
            Self { centre: oklch::DARK_BAND.0, rim: 0.62 }
        } else {
            Self { centre: oklch::LIGHT_BAND.1, rim: 0.55 }
        }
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

/// How light the disc is drawn for an appearance. The disc shows COLOUR, not
/// the theme's depth: a wheel drawn at the seed's own dark lightness reads as
/// mud, so every appearance draws it luminous and the puck carries the real
/// paint, dark or light, against it.
fn disc_lightness(appearance: Appearance) -> f32 {
    if appearance.is_dark() { 0.72 } else { 0.8 }
}

/// The disc's paint at `rho` of its travel and angle `theta` (radians).
fn disc_tint(rho: f32, theta: f32, l: f32) -> gpui::Hsla {
    let mut paint = oklch::constrain(l, rho, theta.to_degrees());
    paint.c = (paint.c * DISC_RICHNESS).min(oklch::gamut_max_chroma(l, paint.h_deg));
    paint.to_hsla()
}

/// The picker field's dots for one (side, display lightness): offsets from
/// the field centre and each dot's tint, computed once per change.
struct FieldDots {
    side: f32,
    l: f32,
    dots: Vec<(f32, f32, gpui::Hsla)>,
}

impl FieldDots {
    /// The cached grid when it matches, else a recomputed one stored in its
    /// place.
    fn for_field(cached: &mut Option<FieldDots>, side: f32, l: f32) -> &FieldDots {
        let stale = cached.as_ref().is_none_or(|dots| dots.side != side || dots.l != l);
        if stale {
            *cached = Some(FieldDots::compute(side, l));
        }
        cached.as_ref().expect("filled above")
    }

    /// Concentric rings rather than a square lattice: every ring's dots
    /// are evenly spaced around it, so the outermost ring draws a true
    /// circle (a lattice leaves a stair-stepped rim), and the dots overlap
    /// into one continuous surface of colour.
    fn compute(side: f32, l: f32) -> FieldDots {
        let radius = side * 0.5;
        let travel_radius = (radius - FIELD_INSET).max(1.0);
        let outer = (radius - FIELD_DOT * 0.5).max(0.0);
        let rings = (outer / FIELD_STEP).ceil().max(1.0) as usize;
        // Hue around, chroma outward: the centre is the neutral, the rim the
        // most vivid paint the gamut allows at that hue.
        // The frame's chroma curve is deliberately quiet; drawn at that
        // strength the wheel reads grey, so it is shown richer (inside the
        // gamut) and the puck carries the true paint.
        let tint = |distance: f32, theta: f32| disc_tint((distance / travel_radius).clamp(0.0, 1.0), theta, l);
        let mut dots = vec![(0.0, 0.0, tint(0.0, 0.0))];
        for ring in 1..=rings {
            let distance = outer * ring as f32 / rings as f32;
            // The rim ring is set tighter so its scallop vanishes.
            let spacing = if ring == rings { FIELD_STEP * 0.5 } else { FIELD_STEP };
            let count = ((std::f32::consts::TAU * distance) / spacing).ceil() as usize;
            for n in 0..count {
                let theta = std::f32::consts::TAU * n as f32 / count as f32;
                dots.push((distance * theta.cos(), distance * theta.sin(), tint(distance, theta)));
            }
        }
        FieldDots { side, l, dots }
    }
}

/// The space theme editor, one per window. Edits land in this window's
/// [`WindowState::space_theme_preview`] and reach the catalog only through the
/// host (`space_theme_changed`), which re-pushes the committed theme to every
/// window.
pub(super) struct ThemePickerView {
    /// Shared per-window state — read for `active_space_id`. Never the root
    /// entity handle: the root may update this view, never the reverse.
    state: Rc<RefCell<WindowState>>,
    /// The frame's resolved chrome tokens, written at the top of the root
    /// render. Cloned out under a scoped borrow at the top of this view's
    /// render helpers.
    theme: Rc<RefCell<Theme>>,
    /// Chrome→host event pipe (deferred FIFO — safe to emit at any depth).
    bridge: HostBridge,
    overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
    /// Root-owned ephemeral draft controller. Draft edits stay entirely local.
    space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    /// Whether the popover is open, and its entry and exit. Closed and
    /// landed renders as `gpui::Empty`.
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
    /// The field's dots for the last (side, saturation) painted. The field is
    /// a pure function of those two; recomputing ~1,000 gamut-mapped colours
    /// on every paint was per-frame work while the picker animated.
    field_dots: Rc<RefCell<Option<FieldDots>>>,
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
    #[cfg(feature = "secant-overlay")]
    chrome_disc: RefCell<Option<(f32, Rc<[gpui::Hsla]>)>>,
}

impl ThemePickerView {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
        overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    ) -> Self {
        ThemePickerView {
            state,
            theme,
            bridge,
            overlay_glass,
            space_draft,
            presence: super::anim::Presence::default(),
            leaving: None,
            target: None,
            drag: None,
            bounds: Rc::new(RefCell::new(PickerBounds::default())),
            field_dots: Rc::new(RefCell::new(None)),
            working: None,
            snapped_hue: None,
            at_neutral: false,
            depth_step: None,
            wave_drag_started: None,
            wave_settle: None,
            knob_prev_y: None,
            knob_capture: None,
            #[cfg(feature = "secant-overlay")]
            chrome_disc: RefCell::new(None),
        }
    }

    /// The picker as it is drawn, while it is mounted: it leaves showing what
    /// it had.
    #[cfg(feature = "secant-overlay")]
    pub(super) fn chrome_projection(&self) -> Option<ThemePickerProjection> {
        let open = self.is_open();
        let (space_theme, working) = if open {
            (self.target_space_theme()?, self.working.clone()?)
        } else if self.presence.is_mounted() {
            self.leaving.clone()?
        } else {
            return None;
        };
        const DISC_STOPS: usize = 36;
        const WAVE_RUNS: usize = 16;
        let preview = Theme::resolve(&space_theme);
        let chip_stops: Vec<(f32, gpui::Hsla)> = if preview.frame_stops.len() < 2 {
            vec![(0.0, preview.frame_base)]
        } else {
            preview.window_offsets().into_iter().zip(preview.frame_stops.iter().copied()).collect()
        };
        let disc_l = disc_lightness(space_theme.appearance);
        let disc = {
            let mut cached = self.chrome_disc.borrow_mut();
            match cached.as_ref() {
                Some((l, rim)) if *l == disc_l => rim.clone(),
                _ => {
                    let rim: Rc<[gpui::Hsla]> = (0..DISC_STOPS)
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
        let active = working.active_pos();
        let wave = (0..WAVE_RUNS)
            .map(|n| {
                let depth = (n as f32 + 0.5) / WAVE_RUNS as f32;
                oklch::constrain(0.42 + 0.42 * depth, active.s.max(0.45), active.h_deg).to_hsla()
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
            depth: FieldBand::for_appearance(space_theme.appearance).radius(active.l),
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
    #[cfg(feature = "secant-overlay")]
    pub(super) fn from_chrome(&mut self, press: ThemePress, cx: &mut Context<Self>) {
        match press {
            ThemePress::Appearance(appearance) => self.set_picker_appearance(appearance, cx),
            ThemePress::Preset(index) => {
                if let Some(preset) = PRESETS.get(index) {
                    self.apply_preset(*preset, cx);
                }
            }
            ThemePress::ToggleLink => self.toggle_seed_link(cx),
            ThemePress::AddSeed => self.add_seed(cx),
            ThemePress::RemoveSeed => self.remove_last_seed(cx),
            ThemePress::Begin { control, rect: (x0, y0, w, h), x, y } => {
                let bounds = gpui::Bounds::new(gpui::point(px(x0), px(y0)), gpui::size(px(w), px(h)));
                let at = gpui::point(px(x), px(y));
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
                    ThemeControl::Field(seed) => self.begin_color_field_drag(seed, at, cx),
                    ThemeControl::Depth => self.begin_depth_drag(at, cx),
                    ThemeControl::Knob => self.begin_knob_drag(at, cx),
                    ThemeControl::Glass => self.begin_glass_drag(PickerDrag::Translucency, at, cx),
                }
            }
            ThemePress::Move { x, y } => self.move_picker_drag(gpui::point(px(x), px(y)), cx),
            ThemePress::End => self.end_picker_drag(cx),
            ThemePress::Dismiss => self.close(cx),
        }
    }

    /// The live drag follows the pointer.
    fn move_picker_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(PickerDrag::ColorField) => self.update_color_field(position, cx),
            Some(PickerDrag::Depth) => self.update_depth(position, cx),
            Some(PickerDrag::Knob { .. }) => self.update_knob(position, cx),
            Some(target @ PickerDrag::Translucency) => self.update_glass_slider(target, position, cx),
            None => {}
        }
    }

    /// Whether the picker popover is open. The root's window-drag zone
    /// gating (frame/drag_regions.rs) reads it each render: the zones push
    /// empty while any overlay is up.
    pub(super) fn is_open(&self) -> bool {
        self.presence.is_open()
    }

    pub(super) fn open_for_space(&mut self, space_id: uuid::Uuid, cx: &mut Context<Self>) {
        if self.state.borrow().presented_space(space_id).is_some() {
            self.open_on(ThemePickerTarget::Space(space_id), cx);
        }
    }

    pub(super) fn open_for_draft(&mut self, cx: &mut Context<Self>) {
        if self.space_draft.borrow().is_open() {
            self.open_on(ThemePickerTarget::Draft, cx);
        }
    }

    fn open_on(&mut self, target: ThemePickerTarget, cx: &mut Context<Self>) {
        self.drop_preview();
        self.presence.set(true, cx, |picker: &Self| &picker.presence);
        self.leaving = None;
        self.target = Some(target);
        self.reset_transients();
        self.sync_working();
        cx.emit(ThemePickerEvent::VisibilityChanged);
        cx.notify();
    }

    pub(super) fn close_for_draft(&mut self, cx: &mut Context<Self>) {
        if self.target == Some(ThemePickerTarget::Draft) {
            self.close(cx);
        }
    }

    pub(super) fn force_close(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_open() {
            return;
        }
        self.leaving = self.target_space_theme().zip(self.working.clone());
        self.presence.set(false, cx, |picker: &Self| &picker.presence);
        self.target = None;
        self.drop_preview();
        self.reset_transients();
        cx.emit(ThemePickerEvent::VisibilityChanged);
        cx.notify();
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
        let seeds: Vec<gpui::Hsla> = working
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
    fn set_picker_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Apply a whole preset (seed + saturation + grain detent + appearance).
    /// Presets are single-seed one-tap themes: the tap replaces the WHOLE
    /// seed list, so the result is a flat frame in the preset's color.
    fn apply_preset(&mut self, preset: ThemePreset, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- Seed controls -------------------------------------------------------

    fn toggle_seed_link(&mut self, cx: &mut Context<Self>) {
        if let Some(working) = self.working.as_mut() {
            working.linked = !working.linked;
            cx.notify();
        }
    }

    /// Append a color-theory-derived seed, capped at three. A pair starts as
    /// an analogous 36° relationship. A third continues an existing pleasant
    /// hue step (18°..=120°), falling back to a 60° step for near-duplicates or
    /// a harsh interval. L and `s` are averaged so the new hue has equal
    /// perceived brightness and equal vividness relative to its own gamut.
    fn add_seed(&mut self, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Remove the last seed (minimum one), matching the compact +/- control.
    fn remove_last_seed(&mut self, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The manifold field --------------------------------------------------

    fn begin_color_field_drag(
        &mut self,
        seed_index: Option<usize>,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let (Some(ix), Some(working)) = (seed_index, self.working.as_mut())
            && ix < working.seeds.len()
        {
            working.active = ix;
        }
        self.drag = Some(PickerDrag::ColorField);
        self.update_color_field(position, cx);
    }

    /// Map a window-space pointer position onto the manifold field for the
    /// ACTIVE seed: angle -> hue, radius -> depth across the current
    /// appearance's [`FieldBand`]. Snaps hue to preset hues (±7°) with the alignment haptic
    /// on entering a snap.
    fn update_color_field(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The depth wave -----------------------------------------------------

    fn begin_depth_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.drag = Some(PickerDrag::Depth);
        self.wave_settle = None;
        self.wave_drag_started = Some(Instant::now());
        self.depth_step = None;
        self.update_depth(position, cx);
    }

    /// Map the pointer x onto the wave and set the ACTIVE seed's depth
    /// within the appearance's band (a linked arrangement moves together).
    /// Crossing each of the wave's [`DEPTH_STEPS`] ticks is an alignment
    /// haptic, so depth has a felt grain.
    fn update_depth(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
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
        let l = FieldBand::for_appearance(appearance).lightness(t);
        let Some(working) = self.working.as_mut() else {
            return;
        };
        if working.linked && working.seeds.len() > 1 {
            translate_linked_depth(&mut working.seeds, working.active, l);
        } else {
            working.active_pos_mut().l = l;
        }
        self.write_working_seeds();
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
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

    fn begin_knob_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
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
        self.update_knob(position, cx);
    }

    /// Drive the knob: pointer angle when the grab started on the ring,
    /// vertical drag-to-rotate (drag up = clockwise, 1° per 1.2 px)
    /// otherwise. Free-moving during the drag; the alignment haptic fires on
    /// entering a detent's ±9° capture band; release hard-snaps.
    fn update_knob(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The material (glass) sliders ---------------------------------------
    //
    // One slider drives frame, sidebar, and palette derivation. The two legacy
    // ABI/persistence fields mirror it but have no surfaced control.

    fn begin_glass_drag(
        &mut self,
        target: PickerDrag,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(target);
        self.update_glass_slider(target, position, cx);
    }

    fn update_glass_slider(
        &mut self,
        target: PickerDrag,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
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
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- Drag lifecycle ------------------------------------------------------

    /// Release a picker drag: settle per-control state (wave settle, knob
    /// detent snap, appearance auto-suggestion) and persist the final theme.
    fn end_picker_drag(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();
    }

    /// A zero-cost probe that records the on-screen bounds of a picker control
    /// every paint into this view's [`PickerBounds`] cell, so the drag capture
    /// layer can map an absolute pointer position onto that control. Paint
    /// closures cannot write entity fields — hence the `Rc<RefCell<..>>` +
    /// `try_borrow_mut` (paint can run while a render helper still holds a
    /// borrow). Overlays its (relative) parent.
    fn picker_bounds_probe(&self, target: PickerDrag) -> impl IntoElement + use<> {
        let cell = self.bounds.clone();
        gpui::canvas(
            move |bounds, _window, _cx| {
                if let Ok(mut probes) = cell.try_borrow_mut() {
                    #[cfg(feature = "secant-overlay")]
                    if probes.from_chrome {
                        return;
                    }
                    match target {
                        PickerDrag::ColorField => probes.field = Some(bounds),
                        PickerDrag::Depth => probes.dial = Some(bounds),
                        PickerDrag::Knob { .. } => probes.knob = Some(bounds),
                        PickerDrag::Translucency => probes.translucency = Some(bounds),
                    }
                }
            },
            |_bounds, _prepaint, _window, _cx| {},
        )
        .absolute()
        .inset_0()
    }

    /// While a picker drag is live, a full-window transparent layer owned by
    /// THIS view tracks the pointer (the drag can travel over the web-content
    /// island; the host forwards the full stream while a GPUI press is
    /// captured) and maps absolute positions through the probed control
    /// bounds. Replaces the root frame's old `.when(picker_dragging, …)`
    /// window-level listener block.
    fn render_drag_capture(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("theme-picker-drag-capture")
            .absolute()
            .inset_0()
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                this.move_picker_drag(event.position, cx)
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
            )
    }

    /// The popover is a palette, not a form: the mix you are making sits on
    /// top as a paint chip, the colour disc below it is the paint itself,
    /// and everything else is a gesture on those two. No header, no section
    /// titles, no percentages: the chip, the disc and the wave show the
    /// values. Only the two finishes whose effect is not visible on the
    /// chip (Texture, Glass) carry a word.
    fn render_picker(
        &self,
        space_theme: &SpaceTheme,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let open = self.is_open();
        let panel = components::menu_surface(theme, &self.overlay_glass, theme.radius.panel)
                    .id("theme-picker")
                    .role(gpui::Role::Dialog)
                    .aria_label(THEME_PICKER_TITLE)
                    .absolute()
                    .left(theme.space.md)
                    .bottom(px(48.0))
                    .w(px(FIELD_SIZE) + theme.space.xl * 2.0)
                    .p(theme.space.xl)
                    .flex()
                    .flex_col()
                    .gap(theme.space.xl)
                    // Clicks inside the popover must not reach the catcher.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Nor a right press reach a row hidden under the panel:
                    // the catcher does not occlude.
                    .when(open, |panel| panel.on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()))
                    .child(self.render_picker_chip(space_theme, working, theme, cx))
                    .child(self.render_picker_field(space_theme, working, theme, cx))
                    .child(self.render_picker_dial(working.active_pos(), space_theme.appearance, theme, cx))
                    .child(self.render_picker_presets(space_theme, theme, cx))
                    .child(self.render_picker_finish(working, theme, cx))
                    // Leaving: the panel is a picture of itself, not a control.
                    .when(!open, |panel| panel.child(div().absolute().inset_0().occlude()));
        let layer = components::dismiss_backdrop("theme-picker-layer").when(open, |layer| {
            layer.on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
        });
        layer.child(components::presented(panel, &self.presence, components::PanelAnchor::Below))
    }

    /// The paint chip: the resolved frame exactly as the space will wear it
    /// (the seed gradient at its even offsets, grain at its detent), with
    /// the theme's name set in the chip's own ink, so contrast is judged on
    /// real type rather than skeleton bars. Its corner holds the two
    /// appearances as swatches of this same colour mixed dark and mixed
    /// light: choosing one is choosing a paint, not flipping a mode.
    fn render_picker_chip(
        &self,
        space_theme: &SpaceTheme,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let preview = Theme::resolve(space_theme);
        let name = PRESETS
            .iter()
            .find(|preset| space_theme.approx_eq(&preset.space_theme()))
            .map(|preset| preset.name)
            .unwrap_or("Custom");
        let is_dark = space_theme.appearance.is_dark();
        let _ = working;
        // One pill, two glyphs, a plate that slides to the chosen one.
        const SEG: f32 = 30.0;
        const PILL_PAD: f32 = 3.0;
        let segment = |appearance: Appearance, glyph: &'static str| {
            let chosen = appearance.is_dark() == is_dark;
            div()
                .id(if appearance.is_dark() { "picker-appearance-dark" } else { "picker-appearance-light" })
                .role(gpui::Role::Button)
                .aria_label(if appearance.is_dark() { "Dark" } else { "Light" })
                .aria_selected(chosen)
                .relative()
                .size(px(SEG))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .child(crate::icons::icon(
                    glyph,
                    px(15.0),
                    if chosen { preview.text_primary } else { preview.text_secondary },
                ))
                .when(!chosen, |segment| {
                    segment.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set_picker_appearance(appearance, cx)
                        }),
                    )
                })
        };
        let plate_left = |dark: bool| if dark { PILL_PAD + SEG } else { PILL_PAD };
        let toggle = div()
            .relative()
            .flex()
            .p(px(PILL_PAD))
            .rounded_full()
            .bg(preview.text_primary.alpha(0.1))
            .border_1()
            .border_color(preview.text_primary.alpha(0.08))
            .child(
                div()
                    .absolute()
                    .top(px(PILL_PAD))
                    .size(px(SEG))
                    .rounded_full()
                    .bg(preview.text_primary.alpha(0.16))
                    .border_1()
                    .border_color(preview.text_primary.alpha(0.18))
                    .shadow(theme.panel_shadow())
                    .left(px(plate_left(is_dark)))
                    .with_animation(
                        ElementId::Name(format!("picker-appearance-plate-{is_dark}").into()),
                        Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint()),
                        move |plate, delta| {
                            let (from, to) = (plate_left(!is_dark), plate_left(is_dark));
                            plate.left(px(from + (to - from) * delta))
                        },
                    ),
            )
            .child(segment(Appearance::Light, crate::icons::SUN))
            .child(segment(Appearance::Dark, crate::icons::MOON));
        let mut chip = div()
            .w_full()
            .h(theme.space.xl * 4.0)
            .relative()
            .rounded(theme.radius.lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            // Inside the 1pt border, so one point tighter to stay concentric.
            .child(components::rounded_space_fill(&preview, theme.radius.lg - px(1.0)));
        if preview.grain > 0.0 {
            chip = chip.child(components::grain_overlay(&preview));
        }
        chip.child(
            div()
                .absolute()
                .inset_0()
                .p(theme.space.lg)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id("picker-name")
                        .role(gpui::Role::Status)
                        .aria_label(name)
                        .text_size(theme.text.space_title * 1.25)
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(preview.text_primary)
                        .child(name),
                )
                .child(toggle),
        )
    }

    /// The colour disc and, in the square's empty corners, the three
    /// relationship controls (link, fewer, more) that used to be a labelled
    /// row of their own.
    fn render_picker_field(
        &self,
        space_theme: &SpaceTheme,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let disc_l = disc_lightness(space_theme.appearance);
        let field_dots = self.field_dots.clone();
        let paint = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let side = bounds.size.width.min(bounds.size.height);
                let centre =
                    gpui::point(bounds.origin.x + side * 0.5, bounds.origin.y + side * 0.5);
                let mut cached = field_dots.borrow_mut();
                let dots = FieldDots::for_field(&mut cached, side.into(), disc_l);
                let r = FIELD_DOT * 0.5;
                for &(dx, dy, tint) in &dots.dots {
                    let origin = gpui::point(centre.x + px(dx - r), centre.y + px(dy - r));
                    window.paint_quad(gpui::quad(
                        gpui::Bounds::new(origin, gpui::size(px(FIELD_DOT), px(FIELD_DOT))),
                        px(r),
                        tint,
                        0.0,
                        gpui::transparent_black(),
                        gpui::BorderStyle::default(),
                    ));
                }
            },
        )
        .size_full();

        let travel_radius = FIELD_SIZE * 0.5 - FIELD_INSET;
        // Paint inactive pucks first and the active puck last so the selected
        // color always remains grab-able when nearby seeds overlap.
        let puck_order = (0..working.seeds.len())
            .filter(|ix| *ix != working.active)
            .chain(std::iter::once(working.active));
        let pucks = puck_order.map(|ix| {
            let seed = working.seeds[ix];
            let selected = ix == working.active;
            let radial = seed.s;
            let angle = seed.h_deg.to_radians();
            let x = FIELD_SIZE * 0.5 + angle.cos() * radial * travel_radius;
            let y = FIELD_SIZE * 0.5 + angle.sin() * radial * travel_radius;
            // A drop of the paint itself, lifted off the disc: a white rim
            // (heavier on the active drop) and a soft contact shadow.
            let size = if selected { FIELD_PUCK } else { FIELD_PUCK * 0.75 };
            div()
                .id(ElementId::Name(format!("picker-puck-{ix}").into()))
                .role(gpui::Role::Button)
                .aria_label(puck_label(ix))
                .aria_selected(selected)
                .absolute()
                .left(px(x - size * 0.5))
                .top(px(y - size * 0.5))
                .size(px(size))
                .rounded_full()
                .bg(seed.color().to_hsla())
                .border(if selected { px(3.0) } else { px(2.0) })
                .border_color(gpui::white().alpha(if selected { 0.96 } else { 0.7 }))
                .shadow(theme.panel_shadow())
                .cursor_grab()
                .hover(|style| style.border_color(gpui::white()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_color_field_drag(Some(ix), event.position, cx);
                    }),
                )
        });

        let count = working.seeds.len();
        let corner = |id: &'static str, label: &'static str, glyph: &'static str, on: bool| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .when(id == "picker-colors-link", |button| button.aria_selected(on))
                .size(theme.space.xl * 1.75)
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .when(on, |button| button.bg(theme.surface_active))
                .hover(|style| style.bg(theme.surface_hover))
                .child(crate::icons::icon(
                    glyph,
                    theme.text.sidebar_row,
                    if on {
                        theme.text_primary
                    } else {
                        theme.text_secondary
                    },
                ))
        };

        div()
            .relative()
            .size(px(FIELD_SIZE))
            .child(
                div()
                    .id("picker-color-field")
                    .role(gpui::Role::Group)
                    .aria_label(THEME_COLOUR_LABEL)
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .cursor_crosshair()
                    .child(paint)
                    // Light falls on the disc from above and its rim catches
                    // it, so the paint reads as a lens, not a cut-out.
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .bg(gpui::linear_gradient(
                                180.0,
                                gpui::linear_color_stop(gpui::white().alpha(0.16), 0.0),
                                gpui::linear_color_stop(gpui::white().alpha(0.0), 0.55),
                            ))
                            .border_1()
                            .border_color(gpui::white().alpha(0.22)),
                    )
                    .child(self.picker_bounds_probe(PickerDrag::ColorField))
                    .children(pucks)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_color_field_drag(None, event.position, cx);
                        }),
                    ),
            )
            // Link and fewer mean nothing for one colour, so they are not
            // drawn until there is a second.
            .when(count > 1, |square| {
                square.child(
                    div().absolute().left_0().bottom_0().child(
                        corner("picker-colors-link", THEME_LINK_LABEL, crate::icons::LINK, working.linked)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_seed_link(cx)
                                }),
                            ),
                    ),
                )
            })
            .child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .flex()
                    .when(count > 1, |corners| {
                        corners.child(
                            corner("picker-seed-remove", THEME_REMOVE_LABEL, crate::icons::MINUS, false).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.remove_last_seed(cx)
                                }),
                            ),
                        )
                    })
                    .when(count < UI_MAX_SEEDS, |corners| {
                        corners.child(
                            corner("picker-seed-add", THEME_ADD_LABEL, crate::icons::PLUS, false).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.add_seed(cx)
                                }),
                            ),
                        )
                    }),
            )
    }

    /// The depth wave: the active seed's own paint swept from the band's
    /// deep end to its bright end, drawn as a living line (it swims while
    /// dragged and settles on release). The thumb is a drop of the chosen
    /// paint, the same drop the disc's puck is.
    fn render_picker_dial(
        &self,
        active: SeedPos,
        appearance: Appearance,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let band = FieldBand::for_appearance(appearance);
        let t = band.radius(active.l);
        let (phase, animating) = self.wave_phase();
        let paint = active.color().to_hsla();
        let shadow = theme.panel_shadow();
        let wave = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if animating {
                    window.request_animation_frame();
                }
                let origin_x: f32 = bounds.origin.x.into();
                let width: f32 = bounds.size.width.into();
                let mid_y: f32 = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
                let lambda = (WAVE_LAMBDA_MAX + WAVE_LAMBDA_MIN) * 0.5;
                let wave_y = |x: f32| {
                    mid_y + WAVE_AMP * 0.7 * (std::f32::consts::TAU * x / lambda + phase).sin()
                };
                let thumb_x = DIAL_THUMB_H * 0.5 + t * (width - DIAL_THUMB_H);
                // Short stroked runs, each in the paint at its own depth; the
                // run past the thumb is the same ramp, quieter.
                const RUN: f32 = 6.0;
                let mut x = 0.0_f32;
                while x < width {
                    let end = (x + RUN).min(width);
                    let mut run = gpui::PathBuilder::stroke(px(3.0));
                    run.move_to(gpui::point(px(origin_x + x), px(wave_y(x))));
                    let mut sx = x + 2.0;
                    while sx < end {
                        run.line_to(gpui::point(px(origin_x + sx), px(wave_y(sx))));
                        sx += 2.0;
                    }
                    run.line_to(gpui::point(px(origin_x + end), px(wave_y(end))));
                    // Drawn in a lightness range the panel can show (the deep
                    // end of a dark band would vanish into a dark panel); the
                    // thumb carries the true paint.
                    let depth = ((x + end) * 0.5 / width).clamp(0.0, 1.0);
                    let tint = oklch::constrain(0.42 + 0.42 * depth, active.s.max(0.45), active.h_deg)
                        .to_hsla();
                    let tint = if (x + end) * 0.5 > thumb_x { tint.alpha(0.45) } else { tint };
                    if let Ok(path) = run.build() {
                        window.paint_path(path, tint);
                    }
                    x = end;
                }
                let r = DIAL_THUMB_H * 0.5;
                let thumb = gpui::Bounds::new(
                    gpui::point(px(origin_x + thumb_x - r), px(mid_y - r)),
                    gpui::size(px(DIAL_THUMB_H), px(DIAL_THUMB_H)),
                );
                window.paint_drop_shadows(thumb, gpui::Corners::all(px(r)), &shadow);
                window.paint_quad(gpui::quad(
                    thumb,
                    px(r),
                    paint,
                    px(2.5),
                    gpui::white().alpha(0.96),
                    gpui::BorderStyle::default(),
                ));
            },
        )
        .size_full();

        div()
            .id("picker-depth-wave")
            .role(gpui::Role::Group)
            .aria_label(THEME_DEPTH_LABEL)
            .relative()
            .w_full()
            .h(px(DIAL_H))
            .cursor_pointer()
            .child(self.picker_bounds_probe(PickerDrag::Depth))
            .child(wave)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_depth_drag(event.position, cx);
                }),
            )
    }

    /// The twelve presets as two rows of paint pots. A preset is a single
    /// flat seed, so each pot is exactly the frame it applies; the chosen
    /// one stands in a ring of the panel's ink, held off it by a hair of
    /// the panel itself.
    fn render_picker_presets(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let pot = theme.space.xl * 2.0;
        let pot_of = |preset: ThemePreset| {
            let active = space_theme.approx_eq(&preset.space_theme());
            div()
                .id(ElementId::Name(format!("picker-preset-{}", preset.name).into()))
                .role(gpui::Role::Button)
                .aria_label(preset.name)
                .aria_selected(active)
                .size(pot)
                .p(px(2.0))
                .rounded_full()
                .border_2()
                .border_color(if active {
                    theme.text_primary
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
                .when(!active, |ring| {
                    ring.hover(|style| style.border_color(theme.border_strong))
                })
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .bg(preset.seed().to_hsla())
                        .border_1()
                        .border_color(theme.border),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| this.apply_preset(preset, cx)),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(theme.space.md)
            .children(PRESETS.chunks(PRESETS.len().div_ceil(2)).map(|row| {
                div()
                    .flex()
                    .justify_between()
                    .children(row.iter().map(|preset| pot_of(*preset)))
            }))
    }

    /// The two finishes, side by side under one rule: Texture (the grain
    /// knob) and Glass (the material slider).
    fn render_picker_finish(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let column = |label: &'static str, control: gpui::AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(theme.space.sm)
                .child(components::section_header(theme, label))
                .child(div().h(px(KNOB_SIZE)).flex().items_center().child(control))
        };
        div()
            .relative()
            .flex()
            .justify_between()
            .pt(theme.space.lg)
            .child(components::divider(theme).absolute().top_0().left_0().right_0())
            .child(column(
                "Texture",
                self.render_picker_texture(working.g, theme, cx).into_any_element(),
            ))
            .child(column(
                "Glass",
                self.render_glass_slider(working.translucency, theme, cx)
                    .into_any_element(),
            ))
    }

    /// The texture knob: 270° sweep, five magnetic detents, tick
    /// dots lit up to the current value.
    fn render_picker_texture(
        &self,
        g: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let display_angle = knob_display_angle(g);
        let accent = theme.accent;
        let rest = theme.border_strong;
        let tick_dim = theme.border;
        let pointer_color = theme.text_primary;
        let knob_canvas = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let center = gpui::point(
                    f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5,
                    f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5,
                );
                let ring_r = KNOB_SIZE * 0.5 - 5.0;
                let arc = |from_deg: f32, to_deg: f32, width: f32| {
                    let mut path = gpui::PathBuilder::stroke(px(width));
                    let steps = (((to_deg - from_deg).abs() / 3.0).ceil() as usize).max(1);
                    for i in 0..=steps {
                        let a = from_deg + (to_deg - from_deg) * (i as f32 / steps as f32);
                        let (dx, dy) = knob_dir(a);
                        let pt =
                            gpui::point(px(center.x + dx * ring_r), px(center.y + dy * ring_r));
                        if i == 0 {
                            path.move_to(pt);
                        } else {
                            path.line_to(pt);
                        }
                    }
                    path.build().ok()
                };
                // Outer ring (the full sweep), then the filled arc up to the
                // current (magnetically displayed) angle.
                if let Some(path) = arc(KNOB_START, -KNOB_START, 2.0) {
                    window.paint_path(path, rest);
                }
                if display_angle > KNOB_START + 0.5
                    && let Some(path) = arc(KNOB_START, display_angle, 2.0)
                {
                    window.paint_path(path, accent);
                }
                // Pointer: a 2×10 px line from the hub toward the rim.
                let (dx, dy) = knob_dir(display_angle);
                let mut pointer = gpui::PathBuilder::stroke(px(2.0));
                pointer.move_to(gpui::point(
                    px(center.x + dx * (ring_r - 13.0)),
                    px(center.y + dy * (ring_r - 13.0)),
                ));
                pointer.line_to(gpui::point(
                    px(center.x + dx * (ring_r - 3.0)),
                    px(center.y + dy * (ring_r - 3.0)),
                ));
                if let Ok(path) = pointer.build() {
                    window.paint_path(path, pointer_color);
                }
                // Detent tick dots just outside the ring, lit when g has
                // reached them.
                for detent in KNOB_DETENTS {
                    let (dx, dy) = knob_dir(KNOB_START + KNOB_SWEEP * detent);
                    let tick_r = ring_r + 4.0;
                    let lit = g >= detent - 1e-3;
                    window.paint_quad(gpui::quad(
                        gpui::Bounds::new(
                            gpui::point(
                                px(center.x + dx * tick_r - 1.25),
                                px(center.y + dy * tick_r - 1.25),
                            ),
                            gpui::size(px(2.5), px(2.5)),
                        ),
                        px(1.25),
                        if lit { accent } else { tick_dim },
                        0.0,
                        gpui::transparent_black(),
                        gpui::BorderStyle::default(),
                    ));
                }
            },
        )
        .size_full();

        div()
            .id("picker-texture-knob")
            .role(gpui::Role::Group)
            .aria_label(THEME_TEXTURE_LABEL)
            .relative()
            .size(px(KNOB_SIZE))
            .cursor_pointer()
            .child(self.picker_bounds_probe(PickerDrag::Knob { angular: false }))
            .child(knob_canvas)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.begin_knob_drag(event.position, cx);
                }),
            )
    }

    /// The continuous 0..1 Glass slider. The track previews the same theme
    /// accent that remains as the tint over the colorless native blur; frame,
    /// sidebar, and palette derive their fixed curves from this value.
    fn render_glass_slider(
        &self,
        value: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let value = value.clamp(0.0, 1.0);
        let thumb_left = value * (GLASS_W - GLASS_THUMB);
        let track_top = px((GLASS_H - 4.0) * 0.5);
        div()
            .child(
                div()
                    .id("picker-translucency-slider")
                    .role(gpui::Role::Group)
                    .aria_label(THEME_GLASS_LABEL)
                    .relative()
                    .w(px(GLASS_W))
                    .h(px(GLASS_H))
                    .cursor_pointer()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(track_top)
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.border_strong),
                    )
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(track_top)
                            .w(px(GLASS_THUMB * 0.5 + thumb_left))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(thumb_left))
                            .top(px((GLASS_H - GLASS_THUMB) * 0.5))
                            .size(px(GLASS_THUMB))
                            .rounded_full()
                            .bg(gpui::white())
                            .shadow(theme.island_shadow()),
                    )
                    .child(self.picker_bounds_probe(PickerDrag::Translucency))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_glass_drag(PickerDrag::Translucency, event.position, cx);
                        }),
                    ),
            )
    }
}

impl ThemePickerView {
    /// What a frame settles before it paints. True when this frame closed a
    /// picker whose draft ended, which then paints nothing.
    pub(super) fn advance(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_open() {
            if !self.presence.is_mounted() {
                self.leaving = None;
            }
            return false;
        }
        // The wheel-silence swipe gateway has no Context with which to update
        // this child entity synchronously. Its shared draft reducer still
        // closes first; the next animation paint consumes that tombstone and
        // drops every picker-local transient before it can target a later
        // draft generation.
        if self.target == Some(ThemePickerTarget::Draft) && !self.space_draft.borrow().is_open() {
            self.presence.set(false, cx, |picker: &Self| &picker.presence);
            self.target = None;
            self.reset_transients();
            cx.emit(ThemePickerEvent::VisibilityChanged);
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

impl Render for ThemePickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.advance(cx) {
            return gpui::Empty.into_any_element();
        }
        if !self.is_open() {
            if !self.presence.is_mounted() {
                return gpui::Empty.into_any_element();
            }
            let Some((space_theme, working)) = self.leaving.clone() else {
                return gpui::Empty.into_any_element();
            };
            let theme = self.theme.borrow().clone();
            return self.render_picker(&space_theme, &working, &theme, cx).into_any_element();
        }
        let (Some(space_theme), Some(working)) = (self.target_space_theme(), self.working.clone())
        else {
            return gpui::Empty.into_any_element();
        };
        // Scoped borrow, cloned out: no RefCell borrow may live across the
        // listeners/animations built below.
        let theme = self.theme.borrow().clone();
        let mut layer = self.render_picker(&space_theme, &working, &theme, cx);
        if self.drag.is_some() {
            layer = layer.child(self.render_drag_capture(cx));
        }
        layer.into_any_element()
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
    use super::{FieldBand, FieldDots, disc_lightness};
    use crate::theme::Appearance;

    /// the field's ~1,000 gamut-mapped dots were recomputed on every
    /// paint. They are a pure function of (side, display lightness).
    #[test]
    fn the_field_recomputes_only_when_its_inputs_change() {
        let dark = disc_lightness(Appearance::Dark);
        let light = disc_lightness(Appearance::Light);
        let mut cached = None;
        let first = FieldDots::for_field(&mut cached, 240.0, dark).dots.as_ptr();
        let again = FieldDots::for_field(&mut cached, 240.0, dark).dots.as_ptr();
        assert_eq!(first, again, "an unchanged field was recomputed");

        let resized = FieldDots::for_field(&mut cached, 200.0, dark).dots.clone();
        assert_eq!(resized, FieldDots::compute(200.0, dark).dots);
        let relit = FieldDots::for_field(&mut cached, 200.0, light).dots.clone();
        assert_eq!(relit, FieldDots::compute(200.0, light).dots);
        assert_ne!(relit, resized, "an appearance change kept the old disc");
    }

    /// The wave spans only its appearance's usable depths: no near-black end
    /// in a light space, no glare in a dark one. Every preset seed of an
    /// appearance is reachable on its wave.
    #[test]
    fn each_wave_spans_its_appearance_and_reaches_its_presets() {
        let dark = FieldBand::for_appearance(Appearance::Dark);
        let light = FieldBand::for_appearance(Appearance::Light);
        assert!(light.lightness(1.0) >= 0.5, "the light wave went dark");
        assert!(dark.lightness(1.0) <= 0.65, "the dark wave went pale");
        for preset in crate::theme::PRESETS {
            let band = FieldBand::for_appearance(preset.appearance);
            let l = preset.seed().l;
            let back = band.lightness(band.radius(l));
            assert!((back - l).abs() < 1e-3, "{} is unreachable on its wave", preset.name);
        }
    }
}
