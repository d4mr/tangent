//! Space theme picker: gradient stops, harmony, grain, appearance.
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

/// Window-space bounds of the picker's drag surfaces, captured each paint by
/// [`ThemePickerView::picker_bounds_probe`]. Behind an `Rc<RefCell<..>>`
/// because paint closures cannot write entity fields — same pattern the old
/// `WindowState::picker_*_bounds` fields used, now scoped to this view.
#[derive(Default)]
struct PickerBounds {
    /// The hue/saturation color field.
    field: Option<Bounds<gpui::Pixels>>,
    /// The grain track.
    grain: Option<Bounds<gpui::Pixels>>,
    /// The gradient stop bar.
    stop_bar: Option<Bounds<gpui::Pixels>>,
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
    /// The preset hue the puck is currently snapped to, if any — used to fire
    /// the alignment haptic only on ENTERING a snap, not every move within it.
    snapped_hue: Option<f32>,
    /// Which gradient stop the picker edits: the color field and remove
    /// control act on `seed_colors[selected_stop]`.
    selected_stop: usize,
    link_stops: bool,
    /// Previous normalized pointer x during a stop drag, so link-mode moves
    /// apply an incremental delta rather than an absolute position.
    stop_drag_prev: Option<f32>,
    /// The offset a dragged stop is currently snapped to (edge/neighbour), so
    /// the alignment haptic fires only on ENTERING a snap.
    stop_snap: Option<f32>,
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

    /// The active space's brightened seed color, for accents (split grouping,
    /// etc.). `None` when no space is active or it has no seed color.
    pub(super) fn active_space_accent(&self) -> Option<gpui::Hsla> {
        let theme = self.active_space_theme()?;
        let seed = theme.seed_colors.first().copied()?;
        Some(gpui::hsla(
            seed.h,
            seed.s.max(0.45),
            (seed.l + 0.18).min(0.7),
            1.0,
        ))
    }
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
            snapped_hue: None,
            selected_stop: 0,
            link_stops: false,
            stop_drag_prev: None,
            stop_snap: None,
        }
    }

    /// Toggle the picker popover.
    pub(super) fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.selected_stop = 0;
        } else {
            self.drag = None;
            self.snapped_hue = None;
            self.stop_drag_prev = None;
            self.stop_snap = None;
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.drag = None;
        self.snapped_hue = None;
        self.stop_drag_prev = None;
        self.stop_snap = None;
        cx.notify();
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
        });
    }

    /// Appearance segmented control — updates and persists immediately.
    fn set_picker_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        if let Some((id, theme)) = self.edit_active_space_theme(|t| t.appearance = appearance) {
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Apply a whole preset swatch (colors + grain + appearance). Resets the
    /// selected stop since the seed set (and its count) changes wholesale.
    fn apply_preset(&mut self, preset: SpaceTheme, cx: &mut Context<Self>) {
        if let Some((id, theme)) = self.edit_active_space_theme(|t| *t = preset) {
            self.selected_stop = 0;
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Preset hues the puck snaps to (the swatches' primary seed hues).
    fn snap_hues() -> Vec<f32> {
        SpaceTheme::picker_swatches()
            .iter()
            .filter_map(|swatch| swatch.seed_colors.first().map(|seed| seed.h))
            .collect()
    }

    fn begin_color_field_drag(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(PickerDrag::ColorField);
        self.update_color_field(position, cx);
    }

    fn begin_grain_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        self.drag = Some(PickerDrag::Grain);
        self.update_grain(position, cx);
    }

    /// Map a window-space pointer position onto the hue/saturation field and
    /// live-retint the active space's primary seed. Snaps to preset hues and
    /// fires the alignment haptic on entering a snap.
    fn update_color_field(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds.borrow().field else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let origin_y: f32 = bounds.origin.y.into();
        let width: f32 = bounds.size.width.into();
        let height: f32 = bounds.size.height.into();
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let px_y: f32 = position.y.into();
        let center_x = origin_x + width * 0.5;
        let center_y = origin_y + height * 0.5;
        let dx = px_x - center_x;
        let dy = px_y - center_y;
        // Leave room for the large orb at the edge. Without this inset its
        // outer half gets clipped by the circular field at full luminosity.
        let travel_radius = (width.min(height) * 0.5 - 24.0).max(1.0);
        let radius = (dx.hypot(dy) / travel_radius).clamp(0.0, 1.0);
        let mut hue = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
        let saturation = 0.72 + radius * 0.26;

        // Snap the hue to the nearest preset hue within a small band.
        let snapped_to = Self::snap_hues()
            .into_iter()
            .find(|snap| (hue - snap).abs() < 0.02);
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

        let lightness = 0.16 + radius * 0.70;
        let spread = ((48.0 - 24.0 * radius.powi(3)) / 360.0).clamp(0.0, 1.0);
        self.edit_active_space_theme(|theme| {
            let count = theme.seed_colors.len().clamp(1, 3);
            theme.seed_colors = match count {
                1 => vec![gpui::hsla(hue, saturation, lightness, 1.0)],
                2 => vec![
                    gpui::hsla((hue + spread).rem_euclid(1.0), saturation, lightness, 1.0),
                    gpui::hsla(hue, saturation, lightness, 1.0),
                ],
                _ => vec![
                    gpui::hsla((hue + spread).rem_euclid(1.0), saturation, lightness, 1.0),
                    gpui::hsla(hue, saturation, lightness, 1.0),
                    gpui::hsla((hue - spread).rem_euclid(1.0), saturation, lightness, 1.0),
                ],
            };
            theme.stop_offsets = (0..count)
                .map(|index| {
                    if count == 1 {
                        0.5
                    } else {
                        index as f32 / (count - 1) as f32
                    }
                })
                .collect();
        });
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Reference-style −/+ behavior: change the number of harmonic orbs while
    /// keeping the large primary orb fixed.  A newly revealed companion is
    /// immediately offset in hue, so it never appears hidden beneath the
    /// primary until the next drag.
    fn change_harmony_count(&mut self, delta: isize, cx: &mut Context<Self>) {
        let current = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        let old_count = current.seed_colors.len().clamp(1, 3);
        let new_count = (old_count as isize + delta).clamp(1, 3) as usize;
        if old_count == new_count {
            return;
        }
        let primary_index = if old_count == 1 { 0 } else { 1 };
        let primary = current
            .seed_colors
            .get(primary_index)
            .copied()
            .unwrap_or_else(|| gpui::hsla(0.70, 0.72, 0.58, 1.0));
        let radius = ((primary.l - 0.16) / 0.70).clamp(0.0, 1.0);
        let spread = ((48.0 - 24.0 * radius.powi(3)) / 360.0).clamp(0.0, 1.0);
        let companion = |direction: f32| {
            gpui::hsla(
                (primary.h + spread * direction).rem_euclid(1.0),
                primary.s,
                primary.l,
                1.0,
            )
        };
        let colors = match new_count {
            1 => vec![primary],
            2 => vec![companion(1.0), primary],
            _ => vec![companion(1.0), primary, companion(-1.0)],
        };
        if let Some((id, theme)) = self.edit_active_space_theme(move |theme| {
            theme.seed_colors = colors;
            theme.stop_offsets = crate::theme::even_offsets(new_count);
        }) {
            self.selected_stop = if new_count == 1 { 0 } else { 1 };
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Generic,
            });
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    // --- Gradient stop bar -------------------------------------------------

    /// Select which stop the color field / remove control acts on.
    fn select_stop(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected_stop = index;
        cx.notify();
    }

    /// Toggle the move-together link (drag one stop -> shift all preserving
    /// spacing). A generic haptic marks the mode flip.
    fn toggle_link_stops(&mut self, cx: &mut Context<Self>) {
        self.link_stops = !self.link_stops;
        self.bridge.emit(HostEvent::Haptic {
            pattern: HapticPattern::Generic,
        });
        cx.notify();
    }

    /// Add a stop at `offset` carrying the selected stop's color (up to the
    /// 3-seed harmonic cap). At the cap, selects the nearest existing stop instead. The
    /// new stop becomes selected; the change persists immediately.
    fn add_stop_at(&mut self, offset: f32, cx: &mut Context<Self>) {
        let offset = offset.clamp(0.0, 1.0);
        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        let offsets = theme.offsets();
        if theme.seed_colors.len() >= 3 {
            // At the cap: select the nearest stop rather than adding.
            let nearest = offsets
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (*a - offset).abs().total_cmp(&(*b - offset).abs()))
                .map(|(ix, _)| ix)
                .unwrap_or(0);
            self.select_stop(nearest, cx);
            return;
        }
        let selected = self
            .selected_stop
            .min(theme.seed_colors.len().saturating_sub(1));
        let color = theme
            .seed_colors
            .get(selected)
            .copied()
            .unwrap_or_else(|| gpui::hsla(0.0, 0.0, 0.5, 1.0));
        let mut seeds = theme.seed_colors.clone();
        let mut new_offsets = offsets;
        seeds.push(color);
        new_offsets.push(offset);
        let new_index = seeds.len() - 1;
        if let Some((id, theme)) = self.edit_active_space_theme(move |t| {
            t.seed_colors = seeds;
            t.stop_offsets = new_offsets;
        }) {
            self.selected_stop = new_index;
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::Alignment,
            });
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// The `+` control: add a stop in the widest gap (its midpoint), so the new
    /// marker lands somewhere useful rather than on top of an existing one.
    fn add_stop_in_widest_gap(&mut self, cx: &mut Context<Self>) {
        let offset = match self.active_space_theme() {
            Some(theme) => {
                let mut offsets = theme.offsets();
                offsets.sort_by(f32::total_cmp);
                // Consider the endpoints so a gap against 0 or 1 counts too.
                let mut bounds = vec![0.0];
                bounds.extend(offsets.iter().copied());
                bounds.push(1.0);
                bounds
                    .windows(2)
                    .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
                    .map(|w| (w[0] + w[1]) / 2.0)
                    .unwrap_or(0.5)
            }
            None => return,
        };
        self.add_stop_at(offset, cx);
    }

    /// Remove the selected stop (never below one). Selection clamps to the new
    /// range; the change persists immediately.
    fn remove_selected_stop(&mut self, cx: &mut Context<Self>) {
        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        if theme.seed_colors.len() <= 1 {
            return;
        }
        let index = self.selected_stop.min(theme.seed_colors.len() - 1);
        let mut seeds = theme.seed_colors.clone();
        let mut offsets = theme.offsets();
        seeds.remove(index);
        offsets.remove(index);
        let new_selected = index.min(seeds.len() - 1);
        if let Some((id, theme)) = self.edit_active_space_theme(move |t| {
            t.seed_colors = seeds;
            t.stop_offsets = offsets;
        }) {
            self.selected_stop = new_selected;
            self.emit_active_space_theme(id, &theme);
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    fn begin_stop_drag(
        &mut self,
        index: usize,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(PickerDrag::Stop(index));
        self.selected_stop = index;
        self.stop_drag_prev = None;
        self.stop_snap = None;
        self.update_stop_drag(position, cx);
    }

    /// Map the pointer x onto the stop bar and reposition. In link mode every
    /// stop shifts by the same (edge-clamped) delta; otherwise the dragged stop
    /// moves and snaps to the edges or a neighbour, firing the alignment haptic
    /// on entering a snap.
    fn update_stop_drag(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let (index, link) = match self.drag {
            Some(PickerDrag::Stop(index)) => (index, self.link_stops),
            _ => return,
        };
        let Some(bounds) = self.bounds.borrow().stop_bar else {
            return;
        };
        let mut origin_x: f32 = bounds.origin.x.into();
        let mut width: f32 = bounds.size.width.into();
        // Marker centres travel between the inset gradient endpoints, not the
        // outer edges of the control's hit target.
        origin_x += 6.5;
        width -= 13.0;
        if width <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let norm = ((px_x - origin_x) / width).clamp(0.0, 1.0);

        let theme = match self.active_space_theme() {
            Some(theme) => theme,
            None => return,
        };
        let mut offsets = theme.offsets();
        if index >= offsets.len() {
            return;
        }

        if link {
            // Shift all stops by the incremental delta, clamped so none leave
            // the [0,1] band (spacing preserved). Fire alignment when clamping
            // pins the group against an edge.
            let prev = self.stop_drag_prev.unwrap_or(norm);
            let delta = norm - prev;
            let min_off = offsets.iter().copied().fold(f32::INFINITY, f32::min);
            let max_off = offsets.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let clamped = delta.clamp(-min_off, 1.0 - max_off);
            for off in offsets.iter_mut() {
                *off = (*off + clamped).clamp(0.0, 1.0);
            }
            self.stop_drag_prev = Some(norm);
            if delta.abs() > 1e-4 && (clamped - delta).abs() > 1e-4 {
                self.bridge.emit(HostEvent::Haptic {
                    pattern: HapticPattern::Alignment,
                });
            }
        } else {
            // Snap to the edges or any other stop within a small band.
            let mut target = norm;
            let candidates: Vec<f32> = std::iter::once(0.0)
                .chain(std::iter::once(1.0))
                .chain(
                    offsets
                        .iter()
                        .enumerate()
                        .filter(|(ix, _)| *ix != index)
                        .map(|(_, off)| *off),
                )
                .collect();
            let snapped = candidates
                .iter()
                .copied()
                .filter(|snap| (target - snap).abs() < 0.03)
                .min_by(|a, b| (target - a).abs().total_cmp(&(target - b).abs()));
            if let Some(snap) = snapped {
                target = snap;
            }
            let previous = self.stop_snap;
            let entered = match (previous, snapped) {
                (None, Some(_)) => true,
                (Some(prev), Some(snap)) => (prev - snap).abs() > 1e-4,
                _ => false,
            };
            self.stop_snap = snapped;
            if entered {
                self.bridge.emit(HostEvent::Haptic {
                    pattern: HapticPattern::Alignment,
                });
            }
            offsets[index] = target;
        }

        self.edit_active_space_theme(move |t| t.stop_offsets = offsets);
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Map a window-space pointer x onto the grain track and live-retint. Fires
    /// the level-change haptic when a detent boundary is crossed.
    fn update_grain(&mut self, position: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(bounds) = self.bounds.borrow().grain else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        if width <= 0.0 {
            return;
        }
        let px_x: f32 = position.x.into();
        let grain = ((px_x - origin_x) / width).clamp(0.0, 1.0);

        // Read the pre-edit grain so we can detect a detent crossing, then write.
        let previous = match self.active_space_theme() {
            Some(theme) => theme.grain,
            None => return,
        };
        self.edit_active_space_theme(|theme| theme.grain = grain);
        const DETENTS: [f32; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];
        let crossed = DETENTS.iter().any(|&detent| {
            (previous < detent && grain >= detent) || (previous > detent && grain <= detent)
        });
        if crossed {
            self.bridge.emit(HostEvent::Haptic {
                pattern: HapticPattern::LevelChange,
            });
        }
        cx.emit(ThemePickerEvent::Edited);
        cx.notify();
    }

    /// Release a picker drag: clear drag state and persist the final theme.
    fn end_picker_drag(&mut self, cx: &mut Context<Self>) {
        let was_dragging = self.drag.take().is_some();
        self.snapped_hue = None;
        self.stop_drag_prev = None;
        self.stop_snap = None;
        if !was_dragging {
            return;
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
                        PickerDrag::Grain => probes.grain = Some(bounds),
                        // The index is irrelevant to the probe — any `Stop`
                        // records the single stop-bar rect.
                        PickerDrag::Stop(_) => probes.stop_bar = Some(bounds),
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
                    Some(PickerDrag::Grain) => this.update_grain(event.position, cx),
                    Some(PickerDrag::Stop(_)) => this.update_stop_drag(event.position, cx),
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

    fn render_picker(
        &self,
        space_theme: &SpaceTheme,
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
                    .child(self.render_picker_color_field(space_theme, theme, cx))
                    .child(self.render_picker_stop_bar(space_theme, theme, cx))
                    .child(self.render_picker_swatches(space_theme, theme, cx))
                    .child(self.render_picker_grain(space_theme, theme, cx))
                    .with_animation(
                        "theme-picker-enter",
                        Animation::new(Duration::from_millis(170))
                            .with_easing(gpui::ease_out_quint()),
                        |panel, delta| panel.opacity(delta).bottom(px(42.0 + 6.0 * delta)),
                    ),
            )
    }

    /// The headline gradient stop bar: a live preview of the multi-stop
    /// gradient with a draggable marker per seed color, plus a control row
    /// (move-together link, remove, add). This is the picker's core mechanic —
    /// it edits a MULTI-STOP gradient, not a single color.
    fn render_picker_stop_bar(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let bar_width = 260.0_f32;
        let bar_height = 24.0_f32;
        let handle = 13.0_f32;

        let seeds: Vec<gpui::Hsla> = if space_theme.seed_colors.is_empty() {
            vec![gpui::hsla(0.0, 0.0, 0.5, 1.0)]
        } else {
            space_theme.seed_colors.clone()
        };
        let offsets = space_theme.offsets();
        let stop_count = seeds.len();
        let selected = self.selected_stop.min(stop_count.saturating_sub(1));
        let link = self.link_stops;

        // Background: sorted stops rendered as horizontal weighted segments
        // (GPUI's Background holds only two stops), with solid pads before the
        // first / after the last stop so a shifted group reads correctly.
        let mut sorted: Vec<(gpui::Hsla, f32)> =
            seeds.iter().copied().zip(offsets.iter().copied()).collect();
        sorted.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut segments: Vec<(gpui::Background, f32)> = Vec::new();
        if let (Some(&first), Some(&last)) = (sorted.first(), sorted.last()) {
            if first.1 > 0.0 {
                segments.push((first.0.into(), first.1));
            }
            for pair in sorted.windows(2) {
                let width = (pair[1].1 - pair[0].1).max(0.0);
                if width > 0.0 {
                    segments.push((
                        gpui::linear_gradient(
                            90.0,
                            gpui::linear_color_stop(pair[0].0, 0.0),
                            gpui::linear_color_stop(pair[1].0, 1.0),
                        ),
                        width,
                    ));
                }
            }
            if last.1 < 1.0 {
                segments.push((last.0.into(), 1.0 - last.1));
            }
            if segments.is_empty() {
                segments.push((first.0.into(), 1.0));
            }
        } else {
            // A theme with zero stops violates SpaceTheme's invariant; render
            // a neutral bar rather than panicking mid-draw if one ever slips
            // through (a draw panic kills the whole window).
            segments.push((theme.surface_hover.into(), 1.0));
        }
        let bar_bg = div()
            .absolute()
            .left(px(handle * 0.5))
            .right(px(handle * 0.5))
            .top_0()
            .bottom_0()
            .flex()
            .flex_row()
            .rounded(theme.radius.md)
            .overflow_hidden()
            .children(segments.into_iter().map(|(bg, weight)| {
                div()
                    .h_full()
                    .flex_grow(weight)
                    .flex_shrink(1.0)
                    .flex_basis(px(0.0))
                    .bg(bg)
            }));

        // A draggable marker per seed color, positioned at its offset. The
        // selected marker gets a bright ring; others a subtle one.
        let markers = seeds.iter().enumerate().map(|(index, seed)| {
            let is_selected = index == selected;
            let left = offsets[index].clamp(0.0, 1.0) * (bar_width - handle);
            let mut marker = div()
                .id(ElementId::Name(format!("picker-stop-{index}").into()))
                .absolute()
                .left(px(left))
                .top(px((bar_height - handle) / 2.0))
                .size(px(handle))
                .rounded_full()
                .bg(gpui::hsla(seed.h, seed.s, 0.5, 1.0))
                .border_2()
                .cursor_pointer()
                .shadow(theme.island_shadow())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.begin_stop_drag(index, event.position, cx);
                    }),
                );
            if is_selected {
                marker = marker.border_color(gpui::hsla(0.0, 0.0, 1.0, 1.0));
            } else {
                marker = marker.border_color(gpui::hsla(0.0, 0.0, 1.0, 0.55));
            }
            marker
        });

        let bar = div()
            .id("picker-stop-bar")
            .relative()
            .w(px(bar_width))
            .h(px(bar_height))
            .cursor_pointer()
            .child(bar_bg)
            .child(self.picker_bounds_probe(PickerDrag::Stop(0)))
            // Click on empty bar area adds a stop at that offset (up to 3).
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let offset = match this.bounds.borrow().stop_bar {
                        Some(bounds) => {
                            let origin_x: f32 = f32::from(bounds.origin.x) + handle * 0.5;
                            let width: f32 = f32::from(bounds.size.width) - handle;
                            if width > 0.0 {
                                let px_x: f32 = event.position.x.into();
                                ((px_x - origin_x) / width).clamp(0.0, 1.0)
                            } else {
                                0.5
                            }
                        }
                        None => 0.5,
                    };
                    this.add_stop_at(offset, cx);
                }),
            )
            .children(markers);

        // Control row: move-together link toggle | stop count | remove / add.
        let can_remove = stop_count > 1;
        let can_add = stop_count < 3;
        let mut link_pill = div()
            .id("picker-stop-link")
            .flex()
            .items_center()
            .gap(theme.space.xs)
            .h(px(20.0))
            .px(theme.space.sm)
            .rounded(theme.radius.sm)
            .cursor_pointer()
            .text_size(theme.text.section_header)
            .font_weight(gpui::FontWeight::MEDIUM)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_link_stops(cx);
                }),
            )
            .child(crate::icons::icon(
                crate::icons::LINK,
                px(12.0),
                if link {
                    theme.text_primary
                } else {
                    theme.text_muted
                },
            ))
            .child("Move together");
        if link {
            link_pill = link_pill
                .bg(theme.surface_active)
                .text_color(theme.text_primary);
        } else {
            link_pill = link_pill
                .text_color(theme.text_secondary)
                .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_primary));
        }

        let mut remove =
            components::icon_button("picker-stop-remove", crate::icons::X, theme, can_remove);
        if can_remove {
            remove = remove.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.remove_selected_stop(cx);
                }),
            );
        }
        let mut add =
            components::icon_button("picker-stop-add", crate::icons::PLUS, theme, can_add);
        if can_add {
            add = add.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.add_stop_in_widest_gap(cx);
                }),
            );
        }

        let controls = div()
            .flex()
            .items_center()
            .justify_between()
            .child(link_pill)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme.space.xs)
                    .child(remove)
                    .child(add),
            );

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
                            .child("Gradient"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{stop_count} stop{}",
                                if stop_count == 1 { "" } else { "s" }
                            )),
                    ),
            )
            .child(bar)
            .child(controls)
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

    /// Harmonic color field from the supplied picker: angle chooses hue,
    /// radius controls luminosity and spread, and the primary 44px orb is the
    /// only thing that visually dominates.  The faint radial dot field gives
    /// enough spatial feedback without leaving a loud rainbow disc behind.
    fn render_picker_color_field(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let field_size = 260.0_f32;
        let seeds = if space_theme.seed_colors.is_empty() {
            vec![gpui::hsla(0.0, 0.85, 0.55, 1.0)]
        } else {
            space_theme.seed_colors.iter().copied().take(3).collect()
        };
        let dot_color = theme.text_muted;
        let dots = gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let side = bounds.size.width.min(bounds.size.height);
                let centre =
                    gpui::point(bounds.origin.x + side * 0.5, bounds.origin.y + side * 0.5);
                let radius: f32 = (side * 0.5).into();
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
                        let origin = gpui::point(centre.x + px(dx - 0.8), centre.y + px(dy - 0.8));
                        window.paint_quad(gpui::quad(
                            gpui::Bounds::new(origin, gpui::size(px(1.6), px(1.6))),
                            px(0.8),
                            dot_color.alpha(0.05 + fade * 0.12),
                            0.0,
                            gpui::transparent_black(),
                            gpui::BorderStyle::default(),
                        ));
                    }
                }
            },
        )
        .size_full();

        let primary_index = if seeds.len() == 1 { 0 } else { 1 };
        let mut handle_order: Vec<usize> = (0..seeds.len()).collect();
        handle_order.sort_by_key(|index| *index == primary_index);
        let handles = handle_order.into_iter().map(|index| {
            let seed = seeds[index];
            let primary = index == primary_index;
            let radial = ((seed.l - 0.16) / 0.70).clamp(0.0, 1.0);
            let angle = seed.h * std::f32::consts::TAU;
            let travel_radius = field_size * 0.5 - 24.0;
            let x = field_size * 0.5 + angle.cos() * radial * travel_radius;
            let y = field_size * 0.5 + angle.sin() * radial * travel_radius;
            let handle_size = if primary { 44.0 } else { 28.0 };
            div()
                .id(ElementId::Name(format!("picker-harmony-{index}").into()))
                .absolute()
                .left(px(x - handle_size * 0.5))
                .top(px(y - handle_size * 0.5))
                .size(px(handle_size))
                .rounded_full()
                .bg(seed)
                .border_2()
                .border_color(gpui::white().alpha(if primary { 0.94 } else { 0.76 }))
                .shadow(theme.island_shadow())
                .when(primary, |orb| {
                    orb.cursor_crosshair()
                        .hover(|style| style.border_color(gpui::white()))
                })
        });

        let count = space_theme.seed_colors.len().clamp(1, 3);
        let can_add = count < 3;
        let can_remove = count > 1;
        let controls = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(theme.space.xs)
            .p(px(3.0))
            .rounded_full()
            .bg(theme.input_bg)
            .child(
                components::icon_button(
                    "picker-harmony-remove",
                    crate::icons::MINUS,
                    theme,
                    can_remove,
                )
                .when(can_remove, |button| {
                    button.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.change_harmony_count(-1, cx)),
                    )
                }),
            )
            .child(
                div()
                    .w(px(70.0))
                    .text_align(gpui::TextAlign::Center)
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(format!(
                        "{count} color{}",
                        if count == 1 { "" } else { "s" }
                    )),
            )
            .child(
                components::icon_button("picker-harmony-add", crate::icons::PLUS, theme, can_add)
                    .when(can_add, |button| {
                        button.on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.change_harmony_count(1, cx)),
                        )
                    }),
            );

        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(theme.space.sm)
            .child(
                div()
                    .id("picker-color-field")
                    .relative()
                    .size(px(field_size))
                    .rounded_full()
                    .overflow_hidden()
                    .cursor_crosshair()
                    .bg(theme.input_bg.alpha(0.48))
                    .border_1()
                    .border_color(theme.border)
                    .child(dots)
                    .child(self.picker_bounds_probe(PickerDrag::ColorField))
                    .children(handles)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_color_field_drag(event.position, cx);
                        }),
                    ),
            )
            .child(controls)
    }

    fn render_picker_swatches(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let swatches = SpaceTheme::picker_swatches();
        div()
            .flex()
            .flex_col()
            .gap(theme.space.sm)
            .child(
                div()
                    .text_size(theme.text.section_header)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_secondary)
                    .child("Presets"),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .children(swatches.into_iter().enumerate().map(|(index, swatch)| {
                        let active = space_theme.approx_eq(&swatch);
                        let swatch_bg: gpui::Background = match swatch.seed_colors.as_slice() {
                            [] => gpui::hsla(0.0, 0.0, 0.5, 1.0).into(),
                            [only] => (*only).into(),
                            [first, .., last] => gpui::linear_gradient(
                                180.0,
                                gpui::linear_color_stop(*first, 0.0),
                                gpui::linear_color_stop(*last, 1.0),
                            ),
                        };
                        let mut chip = div()
                            .id(ElementId::Name(format!("picker-swatch-{index}").into()))
                            .w(px(45.0))
                            .h(px(27.0))
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .bg(swatch_bg)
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
                                this.apply_preset(swatch.clone(), cx);
                            }),
                        )
                    })),
            )
    }

    fn render_picker_grain(
        &self,
        space_theme: &SpaceTheme,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let grain = space_theme.grain.clamp(0.0, 1.0);
        let track_width = 260.0_f32;
        let thumb = 14.0_f32;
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
                            .child("Texture"),
                    )
                    .child(
                        div()
                            .text_size(theme.text.section_header)
                            .text_color(theme.text_secondary)
                            .child(format!("{}%", (grain * 100.0).round() as i32)),
                    ),
            )
            .child(
                div()
                    .id("picker-grain-track")
                    .relative()
                    .w(px(track_width))
                    .h(px(20.0))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.begin_grain_drag(event.position, cx);
                        }),
                    )
                    .child(self.picker_bounds_probe(PickerDrag::Grain))
                    // Base track line.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(8.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.input_bg),
                    )
                    // Filled portion up to the current value.
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(8.0))
                            .h(px(4.0))
                            .w(px((track_width * grain).max(0.0)))
                            .rounded_full()
                            .bg(theme.accent),
                    )
                    // Draggable thumb.
                    .child(
                        div()
                            .absolute()
                            .left(px(
                                (track_width * grain - thumb / 2.0).clamp(0.0, track_width - thumb)
                            ))
                            .top(px((20.0 - thumb) / 2.0))
                            .size(px(thumb))
                            .rounded_full()
                            .bg(theme.text_primary)
                            .border_1()
                            .border_color(theme.border_strong)
                            .shadow(theme.island_shadow()),
                    ),
            )
    }
}

impl Render for ThemePickerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return gpui::Empty.into_any_element();
        }
        let Some(space_theme) = self.active_space_theme() else {
            return gpui::Empty.into_any_element();
        };
        // Scoped borrow, cloned out: no RefCell borrow may live across the
        // listeners/animations built below.
        let theme = self.theme.borrow().clone();
        let mut layer = self.render_picker(&space_theme, &theme, cx);
        if self.drag.is_some() {
            layer = layer.child(self.render_drag_capture(cx));
        }
        layer.into_any_element()
    }
}
