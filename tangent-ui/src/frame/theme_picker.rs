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
use crate::state::SpaceThemePreview;
use crate::oklch::{self};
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
const FIELD_SIZE: f32 = 260.0;
/// Diameter of a seed puck in the manifold field.
const FIELD_PUCK: f32 = 38.0;
/// Inset of the puck's travel radius from the field edge (keeps the large
/// puck from clipping against the circular boundary).
const FIELD_INSET: f32 = 24.0;
/// Hue snap half-band around preset hues, degrees.
const HUE_SNAP_DEG: f32 = 7.0;

/// Saturation dial track size and vertically stable pill-thumb geometry.
const DIAL_W: f32 = 224.0;
const DIAL_H: f32 = 28.0;
const DIAL_THUMB_W: f32 = 8.0;
const DIAL_THUMB_H: f32 = 20.0;
/// Whole-frame glass slider geometry (kept aligned with the saturation dial).
const GLASS_W: f32 = DIAL_W;
const GLASS_H: f32 = 20.0;
const GLASS_THUMB: f32 = 16.0;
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

/// Product cap shared by the picker, catalog, and FFI.
const UI_MAX_SEEDS: usize = SpaceTheme::MAX_SEEDS;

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

/// Translate a linked seed arrangement toward one dragged pointer position.
/// One group-wide L delta is bounded by the first seed that reaches the puck
/// band, preserving every pairwise delta-L; one circular H delta rotates all
/// hues exactly. Chroma is intentionally re-derived by [`SeedPos::color`]
/// through Tangent's gamut-aware constraint.
fn translate_linked_seeds(
    seeds: &mut [SeedPos],
    active: usize,
    requested_l: f32,
    requested_h: f32,
) {
    let Some(anchor) = seeds.get(active).copied() else {
        return;
    };
    let min_delta = seeds
        .iter()
        .map(|seed| oklch::PUCK_L_MIN - seed.l)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_delta = seeds
        .iter()
        .map(|seed| oklch::PUCK_L_MAX - seed.l)
        .fold(f32::INFINITY, f32::min);
    let l_delta = (requested_l - anchor.l).clamp(min_delta, max_delta);
    let h_delta = hue_delta(requested_h, anchor.h_deg);
    for seed in seeds {
        seed.l = (seed.l + l_delta).clamp(oklch::PUCK_L_MIN, oklch::PUCK_L_MAX);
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
    let state = state.borrow();
    let active = state.active_space_id?;
    state.presented_space(active).map(|space| space.theme)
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

/// The picker field's dot grid for one (side, saturation): offsets from the
/// field centre and each dot's tint, computed once per change.
struct FieldDots {
    side: f32,
    saturation: f32,
    dots: Vec<(f32, f32, gpui::Hsla)>,
}

impl FieldDots {
    /// The cached grid when it matches, else a recomputed one stored in its
    /// place.
    fn for_field(cached: &mut Option<FieldDots>, side: f32, saturation: f32) -> &FieldDots {
        let stale = cached
            .as_ref()
            .is_none_or(|dots| dots.side != side || dots.saturation != saturation);
        if stale {
            *cached = Some(FieldDots::compute(side, saturation));
        }
        cached.as_ref().expect("filled above")
    }

    fn compute(side: f32, saturation: f32) -> FieldDots {
        let radius = side * 0.5;
        let travel_radius = (radius - FIELD_INSET).max(1.0);
        let step = 10.0_f32;
        let dots_each_side = (radius / step).ceil() as i32;
        let mut dots = Vec::new();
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
                let tint = oklch::constrain(oklch::puck_lightness(rho), saturation, theta)
                    .to_hsla()
                    .alpha(0.10 + 0.25 * fade);
                dots.push((dx, dy, tint));
            }
        }
        FieldDots {
            side,
            saturation,
            dots,
        }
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
    /// Whether the popover is open. Closed renders as `gpui::Empty`.
    open: bool,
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
        overlay_glass: Rc<RefCell<overlay_glass::OverlayGlassUi>>,
        space_draft: Rc<RefCell<space_ftux::SpaceDraftController>>,
    ) -> Self {
        ThemePickerView {
            state,
            theme,
            bridge,
            overlay_glass,
            space_draft,
            open: false,
            target: None,
            drag: None,
            bounds: Rc::new(RefCell::new(PickerBounds::default())),
            field_dots: Rc::new(RefCell::new(None)),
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

    pub(super) fn open_for_space(&mut self, space_id: uuid::Uuid, cx: &mut Context<Self>) {
        if self.state.borrow().presented_space(space_id).is_none() {
            return;
        }
        self.drop_preview();
        self.open = true;
        self.target = Some(ThemePickerTarget::Space(space_id));
        self.appearance_overridden = false;
        self.reset_transients();
        self.sync_working();
        cx.emit(ThemePickerEvent::VisibilityChanged);
        cx.notify();
    }

    pub(super) fn open_for_draft(&mut self, cx: &mut Context<Self>) {
        if !self.space_draft.borrow().is_open() {
            return;
        }
        self.drop_preview();
        self.open = true;
        self.target = Some(ThemePickerTarget::Draft);
        self.appearance_overridden = false;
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
        if !self.open {
            return;
        }
        self.open = false;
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
        self.appearance_overridden = true;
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
            let requested_l = oklch::puck_lightness(rho);
            if working.linked && working.seeds.len() > 1 {
                // Translate the whole arrangement by one bounded L delta so
                // every pairwise delta-L survives. Hue is circular, so one
                // shared shortest-arc rotation preserves every delta-H with
                // no boundary loss. Each seed's own `s` then re-enters through
                // `constrain`, which clamps chroma to that new L/H gamut.
                translate_linked_seeds(&mut working.seeds, working.active, requested_l, hue);
            } else {
                let pos = working.active_pos_mut();
                pos.l = requested_l;
                pos.h_deg = hue;
            }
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
        if width <= DIAL_THUMB_W {
            return;
        }
        let px_x: f32 = position.x.into();
        let Some(working) = self.working.as_mut() else {
            return;
        };
        working.active_pos_mut().s =
            ((px_x - origin_x - DIAL_THUMB_W * 0.5) / (width - DIAL_THUMB_W)).clamp(0.0, 1.0);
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
            PickerDrag::ColorField => {
                // §2 auto-suggestion: a drag ending in the light half
                // suggests Light ink — applied only while the user hasn't
                // explicitly chosen an appearance since opening the picker.
                // Keyed off the ACTIVE seed (the one the drag just moved).
                if !self.appearance_overridden
                    && let Some(working) = self.working.as_ref()
                {
                    let suggested = if working.active_pos().l >= 0.62 {
                        Appearance::Light
                    } else {
                        Appearance::Dark
                    };
                    self.edit_target_space_theme(|theme| theme.appearance = suggested);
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
                    match target {
                        PickerDrag::ColorField => probes.field = Some(bounds),
                        PickerDrag::Saturation => probes.dial = Some(bounds),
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
            .on_mouse_move(cx.listener(
                |this, event: &gpui::MouseMoveEvent, _, cx| match this.drag {
                    Some(PickerDrag::ColorField) => this.update_color_field(event.position, cx),
                    Some(PickerDrag::Saturation) => this.update_saturation(event.position, cx),
                    Some(PickerDrag::Knob { .. }) => this.update_knob(event.position, cx),
                    Some(target @ PickerDrag::Translucency) => {
                        this.update_glass_slider(target, event.position, cx)
                    }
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

    /// The popover, top to bottom: header, appearance, seed relationship row,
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
                    .p(theme.space.lg)
                    .flex()
                    .flex_col()
                    .gap(theme.space.lg)
                    .rounded(theme.radius.lg)
                    .border_color(theme.border)
                    // Clicks inside the popover must not reach the catcher.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(overlay_glass::panel_probe(
                        self.overlay_glass.clone(),
                        overlay_glass::OverlayGlassSurface::ThemePicker,
                        theme.radius.lg,
                    ))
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
                    .child(self.render_picker_seed_controls(working, theme, cx))
                    .child(self.render_picker_field(working, theme, cx))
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
    ) -> impl IntoElement + use<> {
        let is_dark = space_theme.appearance.is_dark();
        div()
            .flex()
            .gap(theme.space.xs)
            .p(px(3.0))
            .rounded(theme.radius.md)
            .bg(theme.input_bg)
            .border_1()
            .border_color(theme.border)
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
    ) -> impl IntoElement + use<> {
        let mut segment = div()
            .id(id)
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .rounded(theme.radius.sm)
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
                .text_color(theme.text_primary)
                .border_1()
                .border_color(theme.border);
        } else {
            segment = segment
                .text_color(theme.text_secondary)
                .hover(|style| style.bg(theme.surface_hover).text_color(theme.text_primary));
        }
        segment
    }

    /// Compact seed controls. The colors themselves live directly in the
    /// field; this row only exposes the relationship mode and count.
    fn render_picker_seed_controls(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let count = working.seeds.len();
        let control = |id: &'static str, glyph: &'static str, enabled: bool| {
            let mut button = div()
                .id(id)
                .size(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme.radius.sm)
                .border_1()
                .border_color(theme.border)
                .text_color(if enabled {
                    theme.text_secondary
                } else {
                    theme.text_muted.alpha(0.45)
                })
                .child(crate::icons::icon(
                    glyph,
                    px(12.0),
                    if enabled {
                        theme.text_secondary
                    } else {
                        theme.text_muted.alpha(0.45)
                    },
                ));
            if enabled {
                button = button.cursor_pointer().hover(|style| {
                    style
                        .bg(theme.surface_hover)
                        .border_color(theme.border_strong)
                });
            }
            button
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.sm)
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
                            .child(if working.linked { "Linked" } else { "Unlinked" }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    .child(
                        control("picker-colors-link", crate::icons::LINK, true)
                            .bg(if working.linked {
                                theme.surface_active
                            } else {
                                gpui::transparent_black()
                            })
                            .border_color(if working.linked {
                                theme.border_strong
                            } else {
                                theme.border
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.toggle_seed_link(cx)),
                            ),
                    )
                    .child(
                        control("picker-seed-remove", crate::icons::MINUS, count > 1).when(
                            count > 1,
                            |button| {
                                button.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.remove_last_seed(cx)),
                                )
                            },
                        ),
                    )
                    .child(
                        control("picker-seed-add", crate::icons::PLUS, count < UI_MAX_SEEDS).when(
                            count < UI_MAX_SEEDS,
                            |button| {
                                button.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.add_seed(cx)),
                                )
                            },
                        ),
                    ),
            )
    }

    /// The manifold field: the dotted canvas is a literal map of the reachable
    /// colors — each dot at (angle θ, radius ρ) is tinted with the constrained
    /// color `OKLCH(L(ρ), s·C_max, θ)` at the ACTIVE seed's `s`, so moving the
    /// saturation dial visibly re-tints the whole field, and the field always
    /// shows exactly and only what is reachable. Every visible seed is a
    /// draggable puck; the active one carries the stronger ring.
    fn render_picker_field(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = working.active_pos();
        let s = active.s;
        let field_dots = self.field_dots.clone();
        let dots = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let side = bounds.size.width.min(bounds.size.height);
                let centre =
                    gpui::point(bounds.origin.x + side * 0.5, bounds.origin.y + side * 0.5);
                let mut cached = field_dots.borrow_mut();
                let dots = FieldDots::for_field(&mut cached, side.into(), s);
                for &(dx, dy, tint) in &dots.dots {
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
            let radial = oklch::puck_radius(seed.l);
            let angle = seed.h_deg.to_radians();
            let x = FIELD_SIZE * 0.5 + angle.cos() * radial * travel_radius;
            let y = FIELD_SIZE * 0.5 + angle.sin() * radial * travel_radius;
            let mut puck = div()
                .id(ElementId::Name(format!("picker-puck-{ix}").into()))
                .absolute()
                .left(px(x - FIELD_PUCK * 0.5))
                .top(px(y - FIELD_PUCK * 0.5))
                .size(px(FIELD_PUCK))
                .rounded_full()
                .bg(seed.color().to_hsla())
                .border_2()
                .border_color(if selected {
                    gpui::white().alpha(0.94)
                } else {
                    gpui::white().alpha(0.58)
                })
                .cursor_crosshair()
                .child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .bottom(px(2.0))
                        .left(px(2.0))
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::black().alpha(0.12)),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_color_field_drag(Some(ix), event.position, cx);
                    }),
                );
            if selected {
                puck = puck
                    .shadow(theme.island_shadow())
                    .hover(|style| style.border_color(gpui::white()));
            } else {
                puck = puck.hover(|style| style.border_color(gpui::white().alpha(0.82)));
            }
            puck
        });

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
                .child(
                    div()
                        .absolute()
                        .top(px(1.0))
                        .right(px(1.0))
                        .bottom(px(1.0))
                        .left(px(1.0))
                        .rounded_full()
                        .border_1()
                        .border_color(gpui::white().alpha(0.08)),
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
    }

    fn render_picker_dial(
        &self,
        active: SeedPos,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
                let thumb_x = DIAL_THUMB_W * 0.5 + s * (width - DIAL_THUMB_W);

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
                if left_started && let Ok(path) = left.build() {
                    window.paint_path(path, accent);
                }
                if right_started && let Ok(path) = right.build() {
                    window.paint_path(path, rest);
                }

                // Fixed vertical extent: only x follows saturation. The wave
                // continues swimming independently behind this pill.
                window.paint_quad(gpui::quad(
                    gpui::Bounds::new(
                        gpui::point(
                            px(origin_x + thumb_x - DIAL_THUMB_W * 0.5),
                            px(mid_y - DIAL_THUMB_H * 0.5),
                        ),
                        gpui::size(px(DIAL_THUMB_W), px(DIAL_THUMB_H)),
                    ),
                    px(DIAL_THUMB_W * 0.5),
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
    fn render_picker_preview(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
    ) -> impl IntoElement + use<> {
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
    ) -> impl IntoElement + use<> {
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
                            .rounded(theme.radius.md)
                            .cursor_pointer()
                            .bg(chip_bg)
                            .border_2();
                        if active {
                            chip = chip.border_color(theme.text_primary).shadow_sm();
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

    /// The continuous 0..1 Glass slider. The track previews the same theme
    /// accent that remains as the tint over the colorless native blur; frame,
    /// sidebar, and palette derive their fixed curves from this value.
    fn render_glass_slider(
        &self,
        id: &'static str,
        label: &'static str,
        value: f32,
        target: PickerDrag,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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

    /// One material control. Frame and sidebar share its tint curve; palettes
    /// derive their fixed, slightly-less-glassy curve from the same value.
    fn render_picker_materials(
        &self,
        working: &Working,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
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
                "Glass",
                working.translucency,
                PickerDrag::Translucency,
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
        // The wheel-silence swipe gateway has no Context with which to update
        // this child entity synchronously. Its shared draft reducer still
        // closes first; the next animation paint consumes that tombstone and
        // drops every picker-local transient before it can target a later
        // draft generation.
        if self.target == Some(ThemePickerTarget::Draft) && !self.space_draft.borrow().is_open() {
            self.open = false;
            self.target = None;
            self.reset_transients();
            cx.emit(ThemePickerEvent::VisibilityChanged);
            return gpui::Empty.into_any_element();
        }
        // Keep the menu-target stable even when it is an inactive rail item.
        // External same-space pushes do not resync: local positions carry more
        // fidelity than their persisted hex projection.
        if self.working.as_ref().map(|w| w.target) != self.target {
            self.sync_working();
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
        translate_linked_seeds(&mut seeds, 1, 0.58, 85.0);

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
                s: 0.5,
                h_deg: 70.0,
            },
        ];
        translate_linked_seeds(&mut seeds, 0, 0.90, 40.0);
        close(seeds[1].l, oklch::PUCK_L_MAX);
        close(seeds[1].l - seeds[0].l, 0.48);
        close(hue_delta(seeds[1].h_deg, seeds[0].h_deg), 60.0);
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
    use super::FieldDots;

    /// the field's ~1,000 gamut-mapped dots were recomputed on every
    /// paint. They are a pure function of (side, saturation).
    #[test]
    fn the_field_recomputes_only_when_its_inputs_change() {
        let mut cached = None;
        let first = FieldDots::for_field(&mut cached, 240.0, 0.6).dots.as_ptr();
        let again = FieldDots::for_field(&mut cached, 240.0, 0.6).dots.as_ptr();
        assert_eq!(first, again, "an unchanged field was recomputed");

        let resaturated = FieldDots::for_field(&mut cached, 240.0, 0.3).dots.clone();
        assert_eq!(resaturated, FieldDots::compute(240.0, 0.3).dots);
        let resized = FieldDots::for_field(&mut cached, 200.0, 0.3).dots.clone();
        assert_eq!(resized, FieldDots::compute(200.0, 0.3).dots);
        assert_ne!(resaturated.len(), resized.len());
    }
}
