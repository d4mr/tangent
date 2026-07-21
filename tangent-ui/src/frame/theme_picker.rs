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
use crate::oklch::{self, Oklch};
use crate::theme::{preset_snap_hues, ThemePreset, PRESETS};
use std::time::Instant;

/// Events the picker emits to its parent frame (`cx.subscribe` in
/// `create_window`; the subscription lives in `BrowserFrame::_subscriptions`).
pub(super) enum ThemePickerEvent {
    /// The active space's theme just changed (live drag or discrete edit).
    /// The frame re-resolves its chrome tokens from the space theme on
    /// render, so it must repaint now — a child notify alone would not
    /// dirty the parent.
    Edited,
}

impl gpui::EventEmitter<ThemePickerEvent> for ThemePickerView {}

// --- Geometry / motion constants --------------------------------------------

/// Diameter of the circular manifold field.
const FIELD_SIZE: f32 = 260.0;
/// Diameter of the primary puck.
const FIELD_PUCK: f32 = 44.0;
/// Inset of the puck's travel radius from the field edge (keeps the large
/// puck from clipping against the circular boundary).
const FIELD_INSET: f32 = 24.0;
/// Hue snap half-band around preset hues, degrees.
const HUE_SNAP_DEG: f32 = 7.0;

/// Saturation dial track size and thumb diameter.
const DIAL_W: f32 = 224.0;
const DIAL_H: f32 = 28.0;
const DIAL_THUMB: f32 = 16.0;
/// Whole-frame glass slider geometry (kept aligned with the saturation dial).
const GLASS_W: f32 = DIAL_W;
const GLASS_H: f32 = 20.0;
const GLASS_THUMB: f32 = DIAL_THUMB;
/// Wave amplitude at s = 1 (`A(s) = 6px·s`).
const WAVE_AMP: f32 = 6.0;
/// Wavelength endpoints (`λ(s) = 30px − 10px·s`): denser AND taller right.
const WAVE_LAMBDA_MAX: f32 = 30.0;
const WAVE_LAMBDA_MIN: f32 = 20.0;
/// Swim rate while dragging, in cycles per second (φ advances 2π·0.45/s).
const WAVE_SWIM_HZ: f32 = 0.45;
/// Settle-to-rest duration after release, seconds (ease-out-quint).
const WAVE_SETTLE_SECS: f32 = 0.4;

/// Texture knob diameter and sweep (−135° at 7 o'clock to +135° at 5).
const KNOB_SIZE: f32 = 44.0;
const KNOB_SWEEP: f32 = 270.0;
const KNOB_START: f32 = -135.0;
/// The five detent values `g` snaps to (the persisted `theme_grain`).
const KNOB_DETENTS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
/// Magnetic capture half-band around a detent, degrees.
const KNOB_CAPTURE_DEG: f32 = 9.0;
/// Vertical drag-to-rotate rate: 1° per 1.2 px.
const KNOB_DEG_PER_PX: f32 = 1.0 / 1.2;
/// Pointer distance from the knob center at which a grab counts as "on the
/// ring" and drives the angle directly instead of vertical-drag-to-rotate.
const KNOB_RING_GRAB: f32 = 13.0;

/// Live preview strip height.
const PREVIEW_H: f32 = 44.0;

/// Seed swatch chip side length.
const SWATCH_SIZE: f32 = 24.0;
/// Initial hue rotation of a seed appended by the "+" chip, degrees. Chosen
/// against the perceptual hue-drift threshold (~10° of spread reads as a
/// visibly different hue): comfortably above it so the new chip is
/// unmistakably distinct from its parent, small enough that the resulting
/// gradient still reads as one controlled sweep rather than a clash. (A
/// gradient WANTS deliberate drift — the no-drift rule applies to tint ramps
/// of one hue, not to multi-seed sweeps.)
const NEW_SEED_HUE_ROTATION: f32 = 24.0;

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
    /// The whole-frame translucency slider.
    translucency: Option<Bounds<gpui::Pixels>>,
    /// The advanced-materials sidebar glass slider.
    sidebar_glass: Option<Bounds<gpui::Pixels>>,
    /// The advanced-materials palette glass slider.
    palette_glass: Option<Bounds<gpui::Pixels>>,
}

/// One seed's manifold position.
#[derive(Clone, Copy)]
struct SeedPos {
    /// Seed lightness.
    l: f32,
    /// Saturation dial value 0..=1 — this seed's OWN dial position (per-seed
    /// `s` is what the stored per-seed hex recovers; a theme-wide shared `s`
    /// could not round-trip through storage).
    s: f32,
    /// OKLCH hue, degrees.
    h_deg: f32,
}

impl SeedPos {
    /// The constrained seed color at this position.
    fn seed(&self) -> Oklch {
        oklch::constrain(self.l, self.s, self.h_deg)
    }
}

/// The picker's working manifold positions for the active space, kept locally
/// while the popover is open. The stored seeds are a lossy projection of
/// these (hex quantization; chroma collapses at s = 0 and would erase the
/// hue), so edits update this first and derive the seeds from it — never the
/// reverse — until the space changes or the popover reopens.
#[derive(Clone)]
struct Working {
    space_id: uuid::Uuid,
    /// The seed list, in gradient order (1..=[`SpaceTheme::MAX_SEEDS`]).
    seeds: Vec<SeedPos>,
    /// Index of the ACTIVE seed — the one the manifold field and saturation
    /// dial edit, and the one the swatch row highlights. Always in bounds.
    active: usize,
    /// Texture value 0..=1 — continuous during a knob drag, always one of
    /// [`KNOB_DETENTS`] at rest.
    g: f32,
    /// Whole-frame native glass strength 0..=1.
    translucency: f32,
    /// Sidebar material knob 0..=1 (0 = follow the frame glass).
    sidebar_glass: f32,
    /// Palette material knob 0..=1 (0 = the baseline menu material).
    palette_glass: f32,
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

/// Shortest circular distance from hue `a` to hue `b`, degrees in [-180, 180).
fn hue_delta(a: f32, b: f32) -> f32 {
    (a - b + 180.0).rem_euclid(360.0) - 180.0
}

/// The nearest knob detent to a continuous grain value.
fn nearest_detent(g: f32) -> f32 {
    *KNOB_DETENTS
        .iter()
        .min_by(|a, b| (g - **a).abs().total_cmp(&(g - **b).abs()))
        .expect("non-empty detents")
}

/// Screen-space unit direction for a knob angle (0° = 12 o'clock, clockwise
/// positive; −135° = 7 o'clock, +135° = 5 o'clock).
fn knob_dir(angle_deg: f32) -> (f32, f32) {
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

/// The active space's theme (a clone), or `None` when no space is active.
/// Free function because both the picker and the frame (sidebar accent) need
/// it without reaching into each other.
fn active_space_theme_in(state: &RefCell<WindowState>) -> Option<SpaceTheme> {
    let active = state.borrow().active_space_id?;
    BROWSER.with(|browser| {
        let browser = browser.borrow();
        browser
            .spaces
            .iter()
            .find(|space| space.id == active)
            .map(|space| space.theme.clone())
    })
}

impl BrowserFrame {
    /// Toggle the picker popover for this window. One-line delegate so the
    /// space/settings menus (`menus.rs`) keep calling through the frame.
    pub(super) fn toggle_theme_picker(&mut self, cx: &mut Context<Self>) {
        self.theme_picker.update(cx, |picker, cx| picker.toggle(cx));
    }

    /// The active space's theme (a clone), or `None` when no space is active.
    pub(super) fn active_space_theme(&self) -> Option<SpaceTheme> {
        active_space_theme_in(&self.state)
    }

    /// The active space's identity accent (split grouping etc.) — the same
    /// OKLCH accent derivation the resolved theme uses, so ad-hoc accents
    /// match `theme.accent` for the active space.
    pub(super) fn active_space_accent(&self) -> Option<gpui::Hsla> {
        let theme = self.active_space_theme()?;
        let (seed, _s) = theme.manifold_seed();
        Some(oklch::accent(seed, theme.appearance.is_dark()).to_hsla())
    }
}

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
    /// Whether the popover is open. Closed renders as `gpui::Empty`.
    open: bool,
    /// Which picker control is being dragged, if any. `Some` renders the
    /// view's full-window capture layer so the drag can travel over the
    /// web-content hole.
    drag: Option<PickerDrag>,
    /// Paint-probe-written control bounds (see [`PickerBounds`]).
    bounds: Rc<RefCell<PickerBounds>>,
    /// The picker's local manifold position (see [`Working`]). Re-synced from
    /// the stored seed on open and when the active space changes.
    working: Option<Working>,
    /// The preset hue the puck is currently snapped to, if any — used to fire
    /// the alignment haptic only on ENTERING a snap, not every move within it.
    snapped_hue: Option<f32>,
    /// True once the user has clicked the appearance control since the picker
    /// opened — suppresses the §2 auto-suggestion after puck drags.
    appearance_overridden: bool,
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
}

impl ThemePickerView {
    pub(super) fn new(
        state: Rc<RefCell<WindowState>>,
        theme: Rc<RefCell<Theme>>,
        bridge: HostBridge,
    ) -> Self {
        ThemePickerView {
            state,
            theme,
            bridge,
            open: false,
            drag: None,
            bounds: Rc::new(RefCell::new(PickerBounds::default())),
            working: None,
            snapped_hue: None,
            appearance_overridden: false,
            wave_drag_started: None,
            wave_settle: None,
            knob_prev_y: None,
            knob_capture: None,
        }
    }

    /// Whether the picker popover is open. The root's window-drag zone
    /// gating (frame/drag_regions.rs) reads it each render: the zones push
    /// empty while any overlay is up.
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Toggle the picker popover.
    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.appearance_overridden = false;
            self.sync_working();
        } else {
            self.reset_transients();
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.reset_transients();
        cx.notify();
    }

    fn reset_transients(&mut self) {
        self.drag = None;
        self.snapped_hue = None;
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
        let active = self.state.borrow().active_space_id;
        self.working = match (active, self.active_space_theme()) {
            (Some(space_id), Some(theme)) => Some(Working {
                space_id,
                seeds: theme
                    .manifold_seeds()
                    .into_iter()
                    .map(|(seed, s)| SeedPos {
                        l: seed.l,
                        s,
                        h_deg: seed.h_deg,
                    })
                    .collect(),
                active: 0,
                g: nearest_detent(theme.grain),
                translucency: theme.translucency.clamp(0.0, 1.0),
                sidebar_glass: theme.sidebar_glass.clamp(0.0, 1.0),
                palette_glass: theme.palette_glass.clamp(0.0, 1.0),
            }),
            _ => None,
        };
    }

    /// Mutate the active space's theme in place; returns the space id and the
    /// resulting theme so callers can serialize a `space_theme_changed` event.
    /// `None` when there is no active space.
    fn edit_active_space_theme(
        &self,
        edit: impl FnOnce(&mut SpaceTheme),
    ) -> Option<(uuid::Uuid, SpaceTheme)> {
        let active = self.state.borrow().active_space_id?;
        BROWSER.with(|browser| {
            let mut browser = browser.borrow_mut();
            let space = browser.spaces.iter_mut().find(|space| space.id == active)?;
            edit(&mut space.theme);
            Some((active, space.theme.clone()))
        })
    }

    /// The active space's theme (a clone), or `None` when no space is active.
    fn active_space_theme(&self) -> Option<SpaceTheme> {
        active_space_theme_in(&self.state)
    }

    fn emit_active_space_theme(&self, id: uuid::Uuid, theme: &SpaceTheme) {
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
            sidebar_glass: theme.sidebar_glass,
            palette_glass: theme.palette_glass,
        });
    }

    /// Write ALL working positions through to the active space's theme as the
    /// constrained seed list — a stored multi-seed theme round-trips whole
    /// (never collapsed to its primary). Does NOT emit to the host — live
    /// drags persist on release, discrete edits emit via the returned
    /// `(space id, theme)` themselves.
    fn write_working_seeds(&mut self) -> Option<(uuid::Uuid, SpaceTheme)> {
        let seeds: Vec<gpui::Hsla> = self
            .working
            .as_ref()?
            .seeds
            .iter()
            .map(|pos| pos.seed().to_hsla())
            .collect();
        self.edit_active_space_theme(|theme| theme.seed_colors = seeds)
    }

    /// Appearance segmented control — updates and persists immediately.
    /// Marks the appearance as user-chosen (suppressing the puck-drag
    /// auto-suggestion) and re-projects EVERY working seed across the
    /// appearance bands so the stored list stays
    /// band-matched.
    fn set_picker_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        self.appearance_overridden = true;
        if let Some(working) = self.working.as_mut() {
            for pos in &mut working.seeds {
                let reprojected = oklch::seed_for_appearance(pos.seed(), pos.s, appearance);
                pos.l = reprojected.l;
            }
        }
        self.write_working_seeds();
        if let Some((id, theme)) = self.edit_active_space_theme(|t| t.appearance = appearance) {
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Apply a whole preset (seed + saturation + grain detent + appearance).
    /// Presets are single-seed one-tap themes: the tap replaces the WHOLE
    /// seed list, so the result is a flat frame in the preset's color.
    fn apply_preset(&mut self, preset: ThemePreset, cx: &mut Context<Self>) {
        if let Some((id, theme)) = self.edit_active_space_theme(|t| {
            // Presets replace the COLOR; the material knobs are independent
            // and survive a preset tap.
            let translucency = t.translucency;
            let sidebar_glass = t.sidebar_glass;
            let palette_glass = t.palette_glass;
            *t = preset.space_theme();
            t.translucency = translucency;
            t.sidebar_glass = sidebar_glass;
            t.palette_glass = palette_glass;
        }) {
            self.working = Some(Working {
                space_id: id,
                seeds: vec![SeedPos {
                    l: preset.l.clamp(oklch::PUCK_L_MIN, oklch::PUCK_L_MAX),
                    s: preset.s,
                    h_deg: preset.h_deg,
                }],
                active: 0,
                g: preset.grain,
                translucency: theme.translucency,
                sidebar_glass: theme.sidebar_glass,
                palette_glass: theme.palette_glass,
            });
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The seed swatch row -------------------------------------------------

    /// Select a swatch chip: the manifold field's puck and the saturation
    /// dial re-sync to that seed on the next render. Pure picker state — the
    /// theme itself is unchanged, so nothing persists or emits.
    fn select_seed(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(working) = self.working.as_mut() {
            if ix < working.seeds.len() && working.active != ix {
                working.active = ix;
                cx.notify();
            }
        }
    }

    /// Append a new seed via the "+" chip (capped at
    /// [`SpaceTheme::MAX_SEEDS`]): initialized from the ACTIVE seed, hue
    /// rotated by [`NEW_SEED_HUE_ROTATION`] so it is visibly distinct, and
    /// constrained like any other manifold position. Inheriting the parent's
    /// `s` (a fraction of each hue's own chroma ceiling) keeps the new seed's
    /// perceived vividness equal to its parent's even at the rotated hue.
    /// The new seed becomes active. Persists and emits immediately (a
    /// discrete edit, like a preset tap).
    fn add_seed(&mut self, cx: &mut Context<Self>) {
        {
            let Some(working) = self.working.as_mut() else {
                return;
            };
            if working.seeds.len() >= SpaceTheme::MAX_SEEDS {
                return;
            }
            let mut pos = working.active_pos();
            pos.h_deg = (pos.h_deg + NEW_SEED_HUE_ROTATION).rem_euclid(360.0);
            working.seeds.push(pos);
            working.active = working.seeds.len() - 1;
        }
        if let Some((id, theme)) = self.write_working_seeds() {
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Remove one seed chip (min 1 seed — the affordance is hidden at one).
    /// The active index follows the surviving list. Persists and emits
    /// immediately.
    fn remove_seed(&mut self, ix: usize, cx: &mut Context<Self>) {
        {
            let Some(working) = self.working.as_mut() else {
                return;
            };
            if working.seeds.len() <= 1 || ix >= working.seeds.len() {
                return;
            }
            working.seeds.remove(ix);
            if working.active > ix {
                working.active -= 1;
            } else {
                working.active = working.active.min(working.seeds.len() - 1);
            }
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
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(PickerDrag::ColorField);
        self.update_color_field(position, cx);
    }

    /// Map a window-space pointer position onto the manifold field for the
    /// ACTIVE seed: angle -> hue, radius -> depth. Snaps hue to preset hues (±7°) with the alignment haptic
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
        let rho = (dx.hypot(dy) / travel_radius).clamp(0.0, 1.0);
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
        if entered_snap {
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Alignment,
            });
        }

        if let Some(working) = self.working.as_mut() {
            let pos = working.active_pos_mut();
            pos.l = oklch::puck_lightness(rho);
            pos.h_deg = hue;
        }
        self.write_working_seeds();
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The saturation dial -------------------------------------------------

    fn begin_saturation_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(PickerDrag::Saturation);
        self.wave_settle = None;
        self.wave_drag_started = Some(Instant::now());
        self.update_saturation(position, cx);
    }

    /// Map the pointer x onto the dial track and live re-derive the ACTIVE
    /// seed's chroma through the constraint curve at its current (L, H) —
    /// the dial edits that seed's own `s`; the other seeds keep theirs.
    fn update_saturation(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds.borrow().dial else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= DIAL_THUMB {
            return;
        }
        let px_x: f32 = position.x.into();
        let Some(working) = self.working.as_mut() else {
            return;
        };
        working.active_pos_mut().s =
            ((px_x - origin_x - DIAL_THUMB * 0.5) / (width - DIAL_THUMB)).clamp(0.0, 1.0);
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
        self.edit_active_space_theme(|theme| theme.grain = g);
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- The material (glass) sliders ---------------------------------------
    //
    // Three sliders share one x -> 0..1 machinery: the whole-frame glass
    // (the original translucency), and the advanced-materials sidebar /
    // palette knobs. Each stores through the same catalog wire; the theme
    // resolve clamps every value by its contrast floor at render time, so a
    // raw knob position can never ship illegible chrome.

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
                PickerDrag::SidebarGlass => probes.sidebar_glass,
                PickerDrag::PaletteGlass => probes.palette_glass,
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
        if let Some(working) = self.working.as_mut() {
            match target {
                PickerDrag::Translucency => working.translucency = value,
                PickerDrag::SidebarGlass => working.sidebar_glass = value,
                PickerDrag::PaletteGlass => working.palette_glass = value,
                _ => {}
            }
        }
        if let Some((id, theme)) = self.edit_active_space_theme(|theme| match target {
            PickerDrag::Translucency => theme.translucency = value,
            PickerDrag::SidebarGlass => theme.sidebar_glass = value,
            PickerDrag::PaletteGlass => theme.palette_glass = value,
            _ => {}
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
            PickerDrag::ColorField => {
                // §2 auto-suggestion: a drag ending in the light half
                // suggests Light ink — applied only while the user hasn't
                // explicitly chosen an appearance since opening the picker.
                // Keyed off the ACTIVE seed (the one the drag just moved).
                if !self.appearance_overridden {
                    if let Some(working) = self.working.as_ref() {
                        let suggested = if working.active_pos().l >= 0.62 {
                            Appearance::Light
                        } else {
                            Appearance::Dark
                        };
                        self.edit_active_space_theme(|theme| theme.appearance = suggested);
                    }
                }
            }
            PickerDrag::Saturation => {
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
                    self.edit_active_space_theme(|theme| theme.grain = g);
                }
            }
            PickerDrag::Translucency | PickerDrag::SidebarGlass | PickerDrag::PaletteGlass => {}
        }
        if let Some(theme) = self.active_space_theme() {
            // Bind BEFORE the if-let: an `if let ... = self.state.borrow()...`
            // scrutinee temporary keeps the borrow alive for the whole block,
            // and emit reads this same state (the bridge wraps it) — a live
            // borrow across it is the BorrowError crash class we already
            // fixed once (crashed 00:39/01:06 as abort).
            let id = self.state.borrow().active_space_id;
            if let Some(id) = id {
                self.emit_active_space_theme(id, &theme);
            }
        }
        cx.notify();
    }

    /// A zero-cost probe that records the on-screen bounds of a picker control
    /// every paint into this view's [`PickerBounds`] cell, so the drag capture
    /// layer can map an absolute pointer position onto that control. Paint
    /// closures cannot write entity fields — hence the `Rc<RefCell<..>>` +
    /// `try_borrow_mut` (paint can run while a render helper still holds a
    /// borrow). Overlays its (relative) parent.
    fn picker_bounds_probe(&self, target: PickerDrag) -> impl IntoElement {
        let cell = self.bounds.clone();
        gpui::canvas(
            move |bounds, _window, _cx| {
                if let Ok(mut probes) = cell.try_borrow_mut() {
                    match target {
                        PickerDrag::ColorField => probes.field = Some(bounds),
                        PickerDrag::Saturation => probes.dial = Some(bounds),
                        PickerDrag::Knob { .. } => probes.knob = Some(bounds),
                        PickerDrag::Translucency => probes.translucency = Some(bounds),
                        PickerDrag::SidebarGlass => probes.sidebar_glass = Some(bounds),
                        PickerDrag::PaletteGlass => probes.palette_glass = Some(bounds),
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
    /// hole; the host forwards the full stream while a GPUI press is
    /// captured) and maps absolute positions through the probed control
    /// bounds. Replaces the root frame's old `.when(picker_dragging, …)`
    /// window-level listener block.
    fn render_drag_capture(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("theme-picker-drag-capture")
            .absolute()
            .inset_0()
            .on_mouse_move(cx.listener(
                |this, event: &gpui::MouseMoveEvent, _, cx| match this.drag {
                    Some(PickerDrag::ColorField) => this.update_color_field(event.position, cx),
                    Some(PickerDrag::Saturation) => this.update_saturation(event.position, cx),
                    Some(PickerDrag::Knob { .. }) => this.update_knob(event.position, cx),
                    Some(
                        target @ (PickerDrag::Translucency
                        | PickerDrag::SidebarGlass
                        | PickerDrag::PaletteGlass),
                    ) => this.update_glass_slider(target, event.position, cx),
                    None => {}
                },
            ))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.end_picker_drag(cx)),
            )
    }

    /// The popover, top to bottom: header, appearance, the seed swatch row,
    /// the manifold field, the saturation dial, the live preview strip,
    /// presets, texture. Field and dial edit the ACTIVE swatch.
    fn render_picker(
        &self,
        space_theme: &SpaceTheme,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        components::dismiss_backdrop("theme-picker-layer")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            )
            .child(
                components::menu_surface(theme)
                    .id("theme-picker")
                    .absolute()
                    .left(theme.space.md)
                    .bottom(px(48.0))
                    .w(px(288.0))
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .rounded(px(14.0))
                    .border_color(theme.border_strong)
                    // Clicks inside the popover must not reach the catcher.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .h(px(24.0))
                            .child(
                                div()
                                    .text_size(theme.text.sidebar_row)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_primary)
                                    .child("Space theme"),
                            )
                            .child(
                                components::icon_button(
                                    "theme-picker-close",
                                    crate::icons::X,
                                    theme,
                                    true,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.close(cx)),
                                ),
                            ),
                    )
                    .child(self.render_picker_appearance(space_theme, theme, cx))
                    .child(self.render_picker_swatches(working, theme, cx))
                    .child(self.render_picker_field(working.active_pos(), theme, cx))
                    .child(self.render_picker_dial(working.active_pos(), theme, cx))
                    .child(self.render_picker_preview(space_theme, theme))
                    .child(self.render_picker_presets(space_theme, theme, cx))
                    .child(self.render_picker_texture(working.g, theme, cx))
                    .child(self.render_picker_materials(working, theme, cx))
                    .with_animation(
                        "theme-picker-enter",
                        Animation::new(Duration::from_millis(170))
                            .with_easing(gpui::ease_out_quint()),
                        |panel, delta| panel.opacity(delta).bottom(px(42.0 + 6.0 * delta)),
                    ),
            )
    }

    fn render_picker_appearance(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_dark = space_theme.appearance.is_dark();
        div()
            .flex()
            .gap(theme.space.xs)
            .p(px(3.0))
            .rounded(px(9.0))
            .bg(theme.input_bg)
            .child(self.render_appearance_segment(
                "picker-appearance-dark",
                "Dark",
                Appearance::Dark,
                is_dark,
                theme,
                cx,
            ))
            .child(self.render_appearance_segment(
                "picker-appearance-light",
                "Light",
                Appearance::Light,
                !is_dark,
                theme,
                cx,
            ))
    }

    fn render_appearance_segment(
        &self,
        id: &'static str,
        label: &'static str,
        appearance: Appearance,
        active: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut segment = div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .rounded(px(7.0))
            .cursor_pointer()
            .text_size(theme.text.section_header)
            .font_weight(gpui::FontWeight::MEDIUM)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.set_picker_appearance(appearance, cx)),
            )
            .child(label);
        if active {
            segment = segment
                .bg(theme.surface_active)
                .text_color(theme.text_primary);
        } else {
            segment = segment
                .text_color(theme.text_secondary)
                .hover(|style| style.bg(theme.surface_hover).text_color(theme.text_primary));
        }
        segment
    }

    fn render_picker_swatches(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let count = working.seeds.len();
        div()
            .flex()
            .flex_col()
            .gap(theme.space.sm)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Colors"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(if count == 1 {
                                "Flat".to_string()
                            } else {
                                format!("{count}-color gradient")
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    // Top padding keeps the outset "×" badges inside the
                    // popover's clip.
                    .pt(px(4.0))
                    .children(working.seeds.iter().enumerate().map(|(ix, pos)| {
                        let active = ix == working.active;
                        let group = format!("picker-swatch-{ix}");
                        let mut chip = div()
                            .id(ElementId::Name(format!("picker-seed-{ix}").into()))
                            .group(group.clone())
                            .relative()
                            .size(px(SWATCH_SIZE))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(pos.seed().to_hsla())
                            .border_2();
                        if active {
                            chip = chip
                                .border_color(theme.text_primary)
                                .shadow(theme.island_shadow());
                        } else {
                            chip = chip
                                .border_color(theme.border)
                                .hover(|style| style.border_color(theme.text_secondary));
                        }
                        chip = chip.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| this.select_seed(ix, cx)),
                        );
                        if count > 1 {
                            chip = chip.child(
                                div()
                                    .id(ElementId::Name(format!("picker-seed-remove-{ix}").into()))
                                    .absolute()
                                    .top(px(-5.0))
                                    .right(px(-5.0))
                                    .size(px(13.0))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(theme.palette_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                                    .cursor_pointer()
                                    .invisible()
                                    .group_hover(group, |style| style.visible())
                                    .child(crate::icons::icon(
                                        crate::icons::X,
                                        px(8.0),
                                        theme.text_secondary,
                                    ))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.remove_seed(ix, cx);
                                        }),
                                    ),
                            );
                        }
                        chip
                    }))
                    .when(count < SpaceTheme::MAX_SEEDS, |row| {
                        row.child(
                            div()
                                .id("picker-seed-add")
                                .size(px(SWATCH_SIZE))
                                .rounded(px(8.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.border_strong)
                                .text_color(theme.text_secondary)
                                .hover(|style| {
                                    style
                                        .bg(theme.surface_hover)
                                        .border_color(theme.text_secondary)
                                })
                                .child(crate::icons::icon(
                                    crate::icons::PLUS,
                                    px(12.0),
                                    theme.text_secondary,
                                ))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.add_seed(cx)),
                                ),
                        )
                    }),
            )
    }

    /// The manifold field: the dotted canvas is a literal map of the reachable
    /// colors — each dot at (angle θ, radius ρ) is tinted with the constrained
    /// color `OKLCH(L(ρ), s·C_max, θ)` at the ACTIVE seed's `s`, so moving the
    /// saturation dial visibly re-tints the whole field, and the field always
    /// shows exactly and only what is reachable. One 44px puck showing the
    /// exact current color of the active seed.
    fn render_picker_field(
        &self,
        active: SeedPos,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = active.s;
        let dots = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let side = bounds.size.width.min(bounds.size.height);
                let centre =
                    gpui::point(bounds.origin.x + side * 0.5, bounds.origin.y + side * 0.5);
                let radius: f32 = (side * 0.5).into();
                let travel_radius = (radius - FIELD_INSET).max(1.0);
                let step = 10.0_f32;
                let dots_each_side = (radius / step).ceil() as i32;
                for row in -dots_each_side..=dots_each_side {
                    for col in -dots_each_side..=dots_each_side {
                        let dx = col as f32 * step;
                        let dy = row as f32 * step;
                        let distance = dx.hypot(dy);
                        if distance > radius - 5.0 {
                            continue;
                        }
                        let fade = (1.0 - distance / radius).powf(0.55);
                        let rho = (distance / travel_radius).clamp(0.0, 1.0);
                        let theta = dy.atan2(dx).to_degrees().rem_euclid(360.0);
                        let tint = oklch::constrain(oklch::puck_lightness(rho), s, theta)
                            .to_hsla()
                            .alpha(0.10 + 0.25 * fade);
                        let origin = gpui::point(centre.x + px(dx - 0.8), centre.y + px(dy - 0.8));
                        window.paint_quad(gpui::quad(
                            gpui::Bounds::new(origin, gpui::size(px(1.6), px(1.6))),
                            px(0.8),
                            tint,
                            0.0,
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                    }
                }
            },
        )
        .size_full();

        // The puck: exact current color, white ring, crosshair.
        let radial = oklch::puck_radius(active.l);
        let angle = active.h_deg.to_radians();
        let travel_radius = FIELD_SIZE * 0.5 - FIELD_INSET;
        let x = FIELD_SIZE * 0.5 + angle.cos() * radial * travel_radius;
        let y = FIELD_SIZE * 0.5 + angle.sin() * radial * travel_radius;
        let puck = div()
            .id("picker-puck")
            .absolute()
            .left(px(x - FIELD_PUCK * 0.5))
            .top(px(y - FIELD_PUCK * 0.5))
            .size(px(FIELD_PUCK))
            .rounded_full()
            .bg(active.seed().to_hsla())
            .border_2()
            .border_color(gpui::white().alpha(0.94))
            .shadow(theme.island_shadow())
            .cursor_crosshair()
            .hover(|style| style.border_color(gpui::white()));

        div().flex().justify_center().child(
            div()
                .id("picker-color-field")
                .relative()
                .size(px(FIELD_SIZE))
                .rounded_full()
                .overflow_hidden()
                .cursor_crosshair()
                .bg(theme.input_bg.alpha(0.48))
                .border_1()
                .border_color(theme.border)
                .child(dots)
                .child(self.picker_bounds_probe(PickerDrag::ColorField))
                .child(puck)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_color_field_drag(event.position, cx);
                    }),
                ),
        )
    }

    /// The saturation dial: a sine track whose amplitude encodes
    /// the ACTIVE seed's `s` — dead flat at 0, a lively wave at 1 — swimming
    /// while dragged, settling to rest on release. The thumb rides the path.
    fn render_picker_dial(
        &self,
        active: SeedPos,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = active.s;
        let (phase, animating) = self.wave_phase();
        let accent = theme.accent;
        let rest = theme.border_strong;
        let thumb_fill = theme.text_primary;
        let wave = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if animating {
                    window.request_animation_frame();
                }
                let origin_x: f32 = bounds.origin.x.into();
                let width: f32 = bounds.size.width.into();
                let mid_y: f32 = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
                let amplitude = WAVE_AMP * s;
                let lambda = WAVE_LAMBDA_MAX - (WAVE_LAMBDA_MAX - WAVE_LAMBDA_MIN) * s;
                let wave_y =
                    |x: f32| mid_y + amplitude * (std::f32::consts::TAU * x / lambda + phase).sin();
                let thumb_x = DIAL_THUMB * 0.5 + s * (width - DIAL_THUMB);

                // Two stroked polylines split at the thumb: accent to its
                // left, quiet line to its right. Sampled every 2 px.
                let mut left = gpui::PathBuilder::stroke(px(2.0));
                let mut right = gpui::PathBuilder::stroke(px(2.0));
                let (mut left_started, mut right_started) = (false, false);
                let mut x = 0.0_f32;
                loop {
                    let x_clamped = x.min(width);
                    let pt = gpui::point(px(origin_x + x_clamped), px(wave_y(x_clamped)));
                    if x_clamped <= thumb_x {
                        if left_started {
                            left.line_to(pt);
                        } else {
                            left.move_to(pt);
                            left_started = true;
                        }
                    }
                    if x_clamped >= thumb_x {
                        if right_started {
                            right.line_to(pt);
                        } else {
                            right.move_to(pt);
                            right_started = true;
                        }
                    }
                    if x >= width {
                        break;
                    }
                    x += 2.0;
                }
                if left_started {
                    if let Ok(path) = left.build() {
                        window.paint_path(path, accent);
                    }
                }
                if right_started {
                    if let Ok(path) = right.build() {
                        window.paint_path(path, rest);
                    }
                }

                // The thumb rides the path.
                let ty = wave_y(thumb_x);
                window.paint_quad(gpui::quad(
                    gpui::Bounds::new(
                        gpui::point(
                            px(origin_x + thumb_x - DIAL_THUMB * 0.5),
                            px(ty - DIAL_THUMB * 0.5),
                        ),
                        gpui::size(px(DIAL_THUMB), px(DIAL_THUMB)),
                    ),
                    px(DIAL_THUMB * 0.5),
                    thumb_fill,
                    1.0,
                    rest,
                    gpui::BorderStyle::default(),
                ));
            },
        )
        .size_full();

        div()
            .flex()
            .flex_col()
            .gap(theme.space.xs)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Saturation"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_secondary)
                            .child(format!("{}%", (s * 100.0).round() as i32)),
                    ),
            )
            .child(
                div().flex().justify_center().child(
                    div()
                        .id("picker-saturation-dial")
                        .relative()
                        .w(px(DIAL_W))
                        .h(px(DIAL_H))
                        .cursor_pointer()
                        .child(self.picker_bounds_probe(PickerDrag::Saturation))
                        .child(wave)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.begin_saturation_drag(event.position, cx);
                            }),
                        ),
                ),
            )
    }

    /// The live preview strip (replaces the old gradient stop bar): the
    /// resolved frame surface — flat for one seed, the even-offset seed
    /// gradient otherwise — plus grain at the current settings, with a
    /// miniature sidebar skeleton so ink contrast is visible, not just paint.
    /// Non-interactive.
    fn render_picker_preview(&self, space_theme: &SpaceTheme, theme: &Theme) -> impl IntoElement {
        let preview = Theme::resolve(space_theme);
        let pill = |width: f32| {
            div()
                .h(px(6.0))
                .w(px(width))
                .rounded_full()
                .bg(preview.text_muted.alpha(0.55))
        };
        let mut strip = div()
            .w_full()
            .h(px(PREVIEW_H))
            .relative()
            .rounded(theme.radius.lg)
            .overflow_hidden()
            .border_1()
            .border_color(theme.border)
            .child(
                div().absolute().inset_0().flex().flex_col().children(
                    preview
                        .sidebar_segments()
                        .into_iter()
                        .map(|(segment, weight)| {
                            div()
                                .w_full()
                                .flex_grow(weight)
                                .flex_shrink(1.0)
                                .flex_basis(px(0.0))
                                .bg(segment)
                        }),
                ),
            );
        if preview.grain > 0.0 {
            strip = strip.child(components::grain_overlay(&preview));
        }
        strip.child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(5.0))
                .pl(px(10.0))
                .child(pill(92.0))
                .child(pill(64.0))
                .child(pill(78.0)),
        )
    }

    /// The 12 presets as a 6×2 grid of flat color chips — a preset
    /// is a single-seed FLAT theme now, so its chip is exactly the frame it
    /// applies.
    fn render_picker_presets(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_name = PRESETS
            .iter()
            .find(|preset| space_theme.approx_eq(&preset.space_theme()))
            .map(|preset| preset.name)
            .unwrap_or("Custom");
        div()
            .flex()
            .flex_col()
            .gap(theme.space.sm)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Presets"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(active_name),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .children(PRESETS.iter().map(|preset| {
                        let preset = *preset;
                        let active = space_theme.approx_eq(&preset.space_theme());
                        // Chip = the preset's flat frame color (a preset IS a
                        // single flat seed).
                        let chip_bg = preset.seed().to_hsla();
                        let mut chip = div()
                            .id(ElementId::Name(
                                format!("picker-preset-{}", preset.name).into(),
                            ))
                            .w(px(36.0))
                            .h(px(24.0))
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .bg(chip_bg)
                            .border_2();
                        if active {
                            chip = chip
                                .border_color(theme.text_primary)
                                .shadow(theme.island_shadow());
                        } else {
                            chip = chip
                                .border_color(theme.border)
                                .hover(|style| style.border_color(theme.text_secondary));
                        }
                        chip.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.apply_preset(preset, cx);
                            }),
                        )
                    })),
            )
    }

    /// The texture knob: 270° sweep, five magnetic detents, tick
    /// dots lit up to the current value. Knob left, label + percentage right.
    fn render_picker_texture(
        &self,
        g: f32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                if display_angle > KNOB_START + 0.5 {
                    if let Some(path) = arc(KNOB_START, display_angle, 2.0) {
                        window.paint_path(path, accent);
                    }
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
            .flex()
            .items_center()
            .gap(theme.space.lg)
            .child(
                div()
                    .id("picker-texture-knob")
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
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child("Texture"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(format!("{}%", (g * 100.0).round() as i32)),
                    ),
            )
    }

    /// One continuous 0..1 glass slider (frame / sidebar / palette). The
    /// track previews the same theme accent that remains as the tint over
    /// the native material. The knob shows its RAW stored value; the theme
    /// resolve clamps the painted surface by its contrast floor, so the top
    /// of a slider's travel may saturate visually — the stored value still
    /// round-trips.
    fn render_glass_slider(
        &self,
        id: &'static str,
        label: &'static str,
        value: f32,
        target: PickerDrag,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let value = value.clamp(0.0, 1.0);
        let thumb_left = value * (GLASS_W - GLASS_THUMB);
        div()
            .flex()
            .flex_col()
            .gap(theme.space.sm)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text_secondary)
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(format!("{}%", (value * 100.0).round() as i32)),
                    ),
            )
            .child(
                div().flex().justify_center().child(
                    div()
                        .id(id)
                        .relative()
                        .w(px(GLASS_W))
                        .h(px(GLASS_H))
                        .cursor_pointer()
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(px((GLASS_H - 4.0) * 0.5))
                                .h(px(4.0))
                                .rounded_full()
                                .bg(theme.border_strong),
                        )
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px((GLASS_H - 4.0) * 0.5))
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
                                .bg(theme.text_primary)
                                .border_1()
                                .border_color(theme.accent),
                        )
                        .child(self.picker_bounds_probe(target))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.begin_glass_drag(target, event.position, cx);
                            }),
                        ),
                ),
            )
    }

    /// The "advanced materials" group: per-surface glass. Frame glass is the
    /// original translucency slider (relabeled); sidebar and palette get
    /// their own knobs, decoupled from the frame (deliverable of the
    /// glass-material redesign: overlay materials must never be gated behind
    /// frame translucency).
    fn render_picker_materials(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("MATERIALS"),
            )
            .child(self.render_glass_slider(
                "picker-translucency-slider",
                "Frame glass",
                working.translucency,
                PickerDrag::Translucency,
                theme,
                cx,
            ))
            .child(self.render_glass_slider(
                "picker-sidebar-glass-slider",
                "Sidebar glass",
                working.sidebar_glass,
                PickerDrag::SidebarGlass,
                theme,
                cx,
            ))
            .child(self.render_glass_slider(
                "picker-palette-glass-slider",
                "Palette glass",
                working.palette_glass,
                PickerDrag::PaletteGlass,
                theme,
                cx,
            ))
    }
}

impl Render for ThemePickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return gpui::Empty.into_any_element();
        }
        // Re-sync the working position when the active space changed under
        // the open popover (space switch). External same-space theme pushes
        // do NOT resync: the local working values are higher fidelity than
        // their hex projection.
        let active = self.state.borrow().active_space_id;
        if self.working.as_ref().map(|w| w.space_id) != active {
            self.sync_working();
        }
        let (Some(space_theme), Some(working)) = (self.active_space_theme(), self.working.clone())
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
