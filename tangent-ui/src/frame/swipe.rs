//! Continuous space-swipe: the root-owned gesture state machine.
//!
//! One trackpad gesture arrives on the sidebar wrapper's scroll listener as
//! `TouchPhase::Started`, then `Moved` updates (fingers down), then `Ended`;
//! if macOS momentum follows, `Moved` updates marked momentum arrive, closed by a
//! SECOND zero-delta `Ended`. Momentum never moves the sheet, and an `Ended`
//! with no drag in flight is a no-op — which is exactly what makes the second
//! `Ended` harmless. Mouse wheels emit pure `Moved` streams with no
//! `Started`/`Ended`, so a heuristic fallback starts a gesture on the first
//! strong-horizontal move after >350ms of scroll silence and releases it
//! after ~90ms of silence (detected on the `swipe_clock` tick).
//!
//! While dragging, `progress` tracks the finger 1:1 in sidebar-widths
//! (positive = next/rightward space) and the root render morphs the whole
//! frame theme linearly in |progress| (`BrowserFrame::swipe_theme_override`).
//! Release applies the decision table ([`release_target`]); a commit emits
//! `HostEvent::SpaceSelected` AT RELEASE (not settle-end) and writes the
//! `WindowState::suppress_space_slide_for` mirror so the discrete
//! `space_slide` never replays the switch. The [`SwipeUi`] cell is shared
//! with the sidebar view to render the live neighbor-column sheet.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use uuid::Uuid;

use super::BrowserFrame;
use crate::state::BROWSER;
use crate::theme::Theme;
use crate::ui_types::TouchPhase;

// --- Physics constants -------------------------------------------------------

/// Rubber-band asymptote: dragging against a rail end can displace the sheet
/// at most this fraction of one sidebar width.
pub(crate) const BAND_LIMIT: f32 = 0.22;
/// Past this |progress| a release always commits.
pub(crate) const COMMIT_PROGRESS: f32 = 0.5;
/// A flick (velocity) commit still needs at least this much progress…
pub(crate) const FLICK_MIN_PROGRESS: f32 = 0.15;
/// …and at least this |velocity|, in progress-widths per second, in the SAME
/// direction as the displacement.
pub(crate) const FLICK_MIN_VELOCITY: f32 = 2.5;
/// Exponential-approach rate of the release spring (`1 - exp(-dt * RATE)`).
pub(crate) const SPRING_RATE: f32 = 16.0;
/// Decay rate of the seeded release velocity inside the spring.
pub(crate) const VELOCITY_DECAY: f32 = 12.0;
/// The settle is done within this distance of its target.
pub(crate) const SETTLE_EPSILON: f32 = 0.004;
/// Mouse-wheel fallback: a strong-horizontal move only STARTS a gesture after
/// this much scroll silence (so mid-scroll wheel noise can't begin one)…
const WHEEL_QUIET_START_MS: u128 = 350;
/// How long a fingers-down arm (TouchPhase::Started) stays valid waiting for
/// its first strong-horizontal Moved before it expires (fingers can rest a
/// beat before swiping; resting WITHOUT swiping must never make a gesture).
const SWIPE_ARM_TTL_MS: u128 = 1500;
/// …and this much silence releases it (checked on the swipe_clock tick).
const WHEEL_END_SILENCE_MS: u128 = 90;
/// Velocity EMA: `v = KEEP * v + (1 - KEEP) * sample`.
const VELOCITY_EMA_KEEP: f32 = 0.75;
/// Ceiling on a physics-tick dt so a stalled clock can't teleport the spring.
const MAX_TICK_DT: f32 = 0.05;

// --- State -------------------------------------------------------------------

pub(crate) enum SwipePhase {
    /// Fingers down (or wheel stream live): progress tracks the finger.
    Dragging,
    /// Released: the spring drives progress toward `target` (0.0 back to the
    /// anchor, ±1.0 onto the committed neighbor).
    Settling { target: f32 },
}

pub(crate) struct SpaceSwipe {
    /// The space the gesture started on (the window's active space then).
    pub anchor: Uuid,
    /// Sheet displacement in sidebar-widths, -1..1; positive = next/rightward
    /// space sliding in. Clamped to ±1 while dragging; the no-neighbor
    /// rubber-band is a display transform ([`Self::display_progress`]).
    pub progress: f32,
    /// EMA'd finger velocity in progress-widths/sec; seeds the release spring.
    pub velocity: f32,
    pub phase: SwipePhase,
    /// The neighbor a release committed to (set AT release, alongside the
    /// suppression-mirror write and the `SpaceSelected` emit).
    pub committed: Option<Uuid>,
    /// The theme on screen at gesture start (mid color-travel blends
    /// included) — the morph's fixed "from" end.
    pub from_theme: Theme,
    /// Neighbor themes in rail order, resolved ONCE at gesture start; `None`
    /// doubles as "no neighbor in that direction" (→ rubber-band).
    pub left_theme: Option<Theme>,
    pub right_theme: Option<Theme>,
    /// Last drag event while Dragging (wheel-silence release; velocity dt);
    /// last physics tick while Settling (spring dt).
    pub last_event: Instant,
    /// Started by the mouse-wheel heuristic (no Started/Ended bracket), so
    /// release comes from the silence timer, never from a TouchPhase. A
    /// trackpad drag must NOT silence-release: resting fingers emit nothing.
    pub wheel_driven: bool,
    /// Reduce Motion, read when the gesture began: the finger still drives
    /// the sheet (direct manipulation), but the release lands at once.
    pub reduce_motion: bool,
}

impl SpaceSwipe {
    /// The progress the UI renders: the raw finger progress when a neighbor
    /// exists in that direction, rubber-banded toward [`BAND_LIMIT`] when the
    /// gesture pulls against the end of the rail.
    pub(crate) fn display_progress(&self) -> f32 {
        let has_neighbor = if self.progress >= 0.0 {
            self.right_theme.is_some()
        } else {
            self.left_theme.is_some()
        };
        if has_neighbor {
            self.progress.clamp(-1.0, 1.0)
        } else {
            band(self.progress.abs()) * self.progress.signum()
        }
    }

    fn dragging(&self) -> bool {
        matches!(self.phase, SwipePhase::Dragging)
    }
}

/// The shared swipe cell: the root owns the machine; the sidebar view gets a
/// clone to render the sheet. `None` = no gesture live.
pub(crate) type SwipeUi = Rc<RefCell<Option<SpaceSwipe>>>;

// --- Pure physics helpers (unit-tested below) ---------------------------------

/// Rubber-band for overscroll against a rail end: monotonic in `x >= 0`,
/// asymptotes at [`BAND_LIMIT`], slope 1 at the origin (no seam when the
/// band engages).
pub(crate) fn band(x: f32) -> f32 {
    BAND_LIMIT * x / (x + BAND_LIMIT)
}

/// The release decision: where the sheet settles when the finger lifts.
/// Returns ±1.0 (commit onto the neighbor in progress's direction) or 0.0
/// (spring back). Commits when |progress| ≥ [`COMMIT_PROGRESS`], or on a
/// flick: |progress| ≥ [`FLICK_MIN_PROGRESS`] with |velocity| ≥
/// [`FLICK_MIN_VELOCITY`] in the SAME direction. No neighbor → always back.
pub(crate) fn release_target(progress: f32, velocity: f32, has_neighbor: bool) -> f32 {
    if !has_neighbor {
        return 0.0;
    }
    let sign = if progress >= 0.0 { 1.0 } else { -1.0 };
    if progress.abs() >= COMMIT_PROGRESS {
        return sign;
    }
    if progress.abs() >= FLICK_MIN_PROGRESS
        && velocity.abs() >= FLICK_MIN_VELOCITY
        && velocity * sign > 0.0
    {
        return sign;
    }
    0.0
}

/// One settle tick: exponential approach toward `target`, seeded with the
/// (decaying) release velocity so the sheet's motion is continuous through
/// the finger lift instead of stopping dead and restarting.
pub(crate) fn spring_step(progress: f32, target: f32, velocity: &mut f32, dt: f32) -> f32 {
    let carried = progress + *velocity * dt;
    *velocity *= (-dt * VELOCITY_DECAY).exp();
    carried + (target - carried) * (1.0 - (-dt * SPRING_RATE).exp())
}

/// One settle tick that honours Reduce Motion: with motion reduced the sheet
/// lands on its target in a single step instead of springing there.
pub(crate) fn settle_step(
    progress: f32,
    target: f32,
    velocity: &mut f32,
    dt: f32,
    reduce_motion: bool,
) -> f32 {
    if reduce_motion {
        *velocity = 0.0;
        return target;
    }
    spring_step(progress, target, velocity, dt)
}

/// The settle has arrived (within [`SETTLE_EPSILON`] of its target).
pub(crate) fn spring_done(progress: f32, target: f32) -> bool {
    (target - progress).abs() < SETTLE_EPSILON
}

// --- Pure input discipline --------------------------------------------------

/// Everything the scroll handler needs to classify one event. Durations are
/// supplied by the caller so the branch discipline stays independent of the
/// clock and of side effects.
#[derive(Clone, Copy)]
struct SwipeDecisionInputs {
    inert: bool,
    momentum: bool,
    phase: TouchPhase,
    dragging: bool,
    armed_age_ms: Option<u128>,
    scroll_silence_ms: Option<u128>,
    dx: f32,
    dy: f32,
}

/// A pure classification of one sidebar scroll event. The variants preserve
/// distinctions which matter to the effect layer: an inert-mode release does
/// not disarm, while an `Ended` release does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SwipeAction {
    Ignore,
    Arm,
    Disarm,
    BeginArmed,
    BeginWheel,
    Move,
    Release { disarm: bool },
}

/// Native touches keep their axis until lift, even across a pause longer
/// than the wheel timeout. A horizontal drag is owned by SwipePhase instead.
#[derive(Default)]
pub(super) enum SwipeAxis {
    #[default]
    Unphased,
    Pending(f32),
    Vertical,
}

fn swipe_decision(axis: &mut SwipeAxis, inputs: SwipeDecisionInputs) -> SwipeAction {
    // Inert release precedes the momentum guard in the production contract:
    // opening an overlay during a drag must never leave the sheet stuck.
    if inputs.inert {
        return if inputs.dragging {
            SwipeAction::Release { disarm: false }
        } else {
            SwipeAction::Ignore
        };
    }
    if inputs.momentum {
        return SwipeAction::Ignore;
    }

    let horizontal = inputs.dx.abs() > 1.6 * inputs.dy.abs();
    match inputs.phase {
        TouchPhase::Started => {
            // Even when a previous sheet is settling, wait for horizontal
            // intent before catching it. A vertical scroll must stay vertical.
            *axis = if !horizontal && inputs.dy != 0.0 {
                SwipeAxis::Vertical
            } else {
                SwipeAxis::Pending(inputs.dx)
            };
            SwipeAction::Arm
        }
        // The host transport has no separate cancel (kind 6 is "ended or
        // cancelled"), so a cancelled touch releases exactly like an ended one.
        TouchPhase::Ended | TouchPhase::Cancelled => {
            *axis = SwipeAxis::Unphased;
            if inputs.dragging {
                SwipeAction::Release { disarm: true }
            } else {
                SwipeAction::Disarm
            }
        }
        TouchPhase::Moved => {
            if inputs.dragging {
                return SwipeAction::Move;
            }
            // Bias diagonal motion toward reading. Ignore tiny horizontal
            // jitter at finger-down, accumulating deliberate slow swipes.
            const MIN_TRAVEL: f32 = 5.0;
            match axis {
                SwipeAxis::Vertical => return SwipeAction::Ignore,
                SwipeAxis::Pending(travel) => {
                    if !horizontal && inputs.dy != 0.0 {
                        *axis = SwipeAxis::Vertical;
                        return SwipeAction::Ignore;
                    }
                    *travel += inputs.dx;
                    if travel.abs() < MIN_TRAVEL {
                        return SwipeAction::Ignore;
                    }
                }
                SwipeAxis::Unphased if inputs.dx.abs() < MIN_TRAVEL => return SwipeAction::Ignore,
                SwipeAxis::Unphased => {}
            }
            let armed = inputs
                .armed_age_ms
                .is_some_and(|age| age < SWIPE_ARM_TTL_MS);
            let wheel_quiet = inputs
                .scroll_silence_ms
                .is_none_or(|silence| silence > WHEEL_QUIET_START_MS);
            if armed && horizontal {
                SwipeAction::BeginArmed
            } else if wheel_quiet && horizontal {
                SwipeAction::BeginWheel
            } else {
                SwipeAction::Ignore
            }
        }
    }
}

/// Whether a settling swipe is finished. A spring-back ends on arrival; a
/// commit ends only once the host has made its target the active space.
/// Time is deliberately not an input: the host's terminal selection receipt
/// ([`BrowserFrame::swipe_selection_receipt`]) ends a refused commit.
fn settle_is_over(committed: Option<Uuid>, active: Option<Uuid>, spring_done: bool) -> bool {
    match committed {
        None => spring_done,
        Some(committed) => spring_done && active == Some(committed),
    }
}

fn wheel_silence_release_due(dragging: bool, wheel_driven: bool, silence_ms: u128) -> bool {
    dragging && wheel_driven && silence_ms >= WHEEL_END_SILENCE_MS
}

/// The rail-order neighbor of `anchor` in the given direction (`sign > 0` =
/// next/rightward), over the process-global space list.
fn neighbor_space_id(anchor: Uuid, sign: f32) -> Option<Uuid> {
    BROWSER.with(|browser| {
        let browser = browser.borrow();
        let pos = browser.spaces.iter().position(|space| space.id == anchor)?;
        if sign > 0.0 {
            browser.spaces.get(pos + 1).map(|space| space.id)
        } else {
            pos.checked_sub(1).map(|i| browser.spaces[i].id)
        }
    })
}

// --- The machine ---------------------------------------------------------------

impl BrowserFrame {
    /// One scroll on the sidebar, from whichever chrome took it: the single
    /// entry to the gesture machine.
    pub(in crate::frame) fn apply_swipe_scroll(
        &mut self,
        dx: f32,
        dy: f32,
        phase: TouchPhase,
        momentum: bool,
    ) {
        let (library_open, fullscreen) = {
            let s = self.state.borrow();
            (s.library.is_some(), s.fullscreen)
        };
        let draft_presented = self.space_draft.borrow().is_presented();
        let now = Instant::now();
        // Wheel-quiet tracker: updated on EVERY sidebar scroll event (ignored
        // ones included) so the heuristic's ">350ms quiet" means true silence.
        let scroll_silence_ms = self
            .swipe_scroll_last
            .map(|t| now.duration_since(t).as_millis());
        self.swipe_scroll_last = Some(now);

        let inputs = SwipeDecisionInputs {
            inert: library_open || fullscreen || draft_presented,
            momentum,
            phase,
            dragging: self.swipe_dragging(),
            armed_age_ms: self
                .swipe_armed
                .map(|armed| now.duration_since(armed).as_millis()),
            scroll_silence_ms,
            dx,
            dy,
        };
        let action = swipe_decision(&mut self.swipe_axis, inputs);
        self.apply_swipe_action(action, dx, now);
        self.stand_ahead(inputs.inert);
    }

    /// While fingers rest on the pad, or have moved sideways too little to
    /// be a swipe, the lists they can reach are built, so that the first
    /// frame of the swipe only moves them. Fingers that scroll the list, and
    /// a lifted hand, put them away again.
    fn stand_ahead(&mut self, inert: bool) {
        let side = match self.swipe_axis {
            SwipeAxis::Pending(travel) if !inert && self.swipe_armed.is_some() => {
                // Fingers to the left bring the next space, on the right.
                if travel == 0.0 { 0.0 } else { -travel.signum() }
            }
            _ => {
                self.sidebar.ahead = None;
                return;
            }
        };
        let columns = self.sidebar.ahead.map_or(0, |ahead| ahead.columns);
        self.sidebar.ahead = Some(super::sidebar::Ahead { side, columns });
        if columns == 0 {
            self.swipe_clock.ensure_running();
        }
    }

    fn apply_swipe_action(&mut self, action: SwipeAction, dx: f32, now: Instant) {
        match action {
            SwipeAction::Ignore => {}
            SwipeAction::Arm => {
                // Fingers down. Do NOT create the gesture yet: MayBegin (folded
                // into the Began kind) fires whenever fingers merely REST on
                // the pad, including repeatedly during momentum, and a gesture
                // born with no movement would switch the window-drag zones off
                // and on. Wait for horizontal intent.
                self.swipe_armed = Some(now);
            }
            SwipeAction::Disarm => {
                self.swipe_armed = None;
            }
            SwipeAction::Release { disarm } => {
                if disarm {
                    self.swipe_armed = None;
                }
                // First Ended releases the drag. An Ended with no drag in
                // flight — the momentum stream's closer, or a stray — is a
                // no-op by construction.
                self.release_space_swipe();
                self.swipe_clock.ensure_running();
            }
            SwipeAction::Move => {
                self.apply_swipe_move(dx, now);
            }
            SwipeAction::BeginArmed => {
                // The armed fingers-down gesture's first strong-horizontal
                // move: begin for real (native-phase path).
                self.swipe_armed = None;
                if self.begin_space_swipe(false, crate::frame::anim::reduce_motion()) {
                    let distance = match self.swipe_axis {
                        SwipeAxis::Pending(travel) => travel,
                        _ => dx,
                    };
                    self.apply_swipe_move(distance, now);
                    self.swipe_clock.ensure_running();
                }
            }
            SwipeAction::BeginWheel => {
                // Mouse-wheel fallback (no Started/Ended bracket): the first
                // strong-horizontal move after real silence begins a wheel-
                // driven gesture; the clock's silence check releases it.
                if self.begin_space_swipe(true, crate::frame::anim::reduce_motion()) {
                    self.apply_swipe_move(dx, now);
                    self.swipe_clock.ensure_running();
                }
            }
        }
    }

    /// Whether a drag (phase Dragging) is currently in flight.
    fn swipe_dragging(&self) -> bool {
        self.swipe_ui
            .borrow()
            .as_ref()
            .is_some_and(|swipe| swipe.dragging())
    }

    /// Begin a gesture: resume an uncommitted swipe mid-settle (catching the
    /// sheet), restart fresh over a landed commit (fast serial swipes), or
    /// create a new one anchored at the active space with both neighbor
    /// themes resolved ONCE. Returns whether a drag is now in flight.
    fn begin_space_swipe(&mut self, wheel_driven: bool, reduce_motion: bool) -> bool {
        if self.space_draft.borrow().is_presented() {
            return false;
        }
        let Some(anchor) = self.state.borrow().active_space_id else {
            return false;
        };
        {
            let mut cell = self.swipe_ui.borrow_mut();
            if let Some(swipe) = cell.as_mut() {
                if swipe.committed.is_none() && swipe.anchor == anchor {
                    // Catch the sheet: an ongoing drag or an uncommitted
                    // spring-back resumes in place, themes intact.
                    swipe.phase = SwipePhase::Dragging;
                    swipe.wheel_driven = wheel_driven;
                    swipe.reduce_motion = reduce_motion;
                    swipe.last_event = Instant::now();
                    return true;
                }
                if swipe.committed != Some(anchor) {
                    // A commit is still waiting for its host push; a new
                    // gesture before it is ambiguous — ignore it. The host's
                    // terminal selection receipt ends the wait either way.
                    return false;
                }
                // The commit landed (active == committed): fall through to a
                // fresh start anchored on the new space.
            }
        }
        self.clear_space_swipe();
        // Neighbor themes resolved once, at gesture start; `None` doubles as
        // "no neighbor in that direction" for the rubber-band and decision.
        let (left_theme, right_theme) = {
            let spaces = self.state.borrow().presented_spaces();
            match spaces.iter().position(|space| space.id == anchor) {
                Some(pos) => (
                    pos.checked_sub(1).map(|i| Theme::resolve(&spaces[i].theme)),
                    spaces
                        .get(pos + 1)
                        .map(|space| Theme::resolve(&space.theme)),
                ),
                None => (None, None),
            }
        };
        // Shows restarts from momentum phases after a commit, at
        // RUST_LOG=debug.
        log::debug!("space swipe START wheel_driven={wheel_driven}");
        *self.swipe_ui.borrow_mut() = Some(SpaceSwipe {
            anchor,
            progress: 0.0,
            velocity: 0.0,
            phase: SwipePhase::Dragging,
            committed: None,
            // Whatever is on screen NOW (a mid-flight color travel included)
            // so the morph is continuous from the first finger-move.
            from_theme: self.theme.clone(),
            left_theme,
            right_theme,
            last_event: Instant::now(),
            wheel_driven,
            reduce_motion,
        });
        true
    }

    /// One drag update: progress += -dx / sidebar_width (natural direction:
    /// fingers LEFT → next space slides in), velocity EMA, clamp to ±1.
    fn apply_swipe_move(&mut self, dx: f32, now: Instant) {
        let sidebar_width = f32::from(self.state.borrow().sidebar_width).max(1.0);
        let mut cell = self.swipe_ui.borrow_mut();
        let Some(swipe) = cell.as_mut() else { return };
        if !swipe.dragging() {
            return;
        }
        let dp = -dx / sidebar_width;
        let dt = now
            .duration_since(swipe.last_event)
            .as_secs_f32()
            .max(0.001);
        swipe.last_event = now;
        swipe.velocity = VELOCITY_EMA_KEEP * swipe.velocity + (1.0 - VELOCITY_EMA_KEEP) * (dp / dt);
        // One space per gesture: raw progress is clamped to ±1 even on the
        // rubber-banded side (band(1.0) ≈ 0.18, 82% of the asymptote), so
        // dragging back never has to unwind an unbounded accumulator.
        swipe.progress = (swipe.progress + dp).clamp(-1.0, 1.0);
    }

    /// Apply the release decision (Ended, or the wheel-silence tick): flip to
    /// Settling, and ON COMMIT — at release, not settle-end — set `committed`,
    /// write the `suppress_space_slide_for` mirror, and emit `SpaceSelected`.
    pub(in crate::frame) fn release_space_swipe(&mut self) {
        let commit = {
            let mut cell = self.swipe_ui.borrow_mut();
            let Some(swipe) = cell.as_mut() else { return };
            if !swipe.dragging() {
                return;
            }
            let has_neighbor = if swipe.progress >= 0.0 {
                swipe.right_theme.is_some()
            } else {
                swipe.left_theme.is_some()
            };
            let target = release_target(swipe.progress, swipe.velocity, has_neighbor);
            swipe.phase = SwipePhase::Settling { target };
            swipe.last_event = Instant::now();
            (target != 0.0).then_some((target, swipe.anchor))
        };
        let Some((target, anchor)) = commit else {
            return;
        };
        // Commit target from the CURRENT rail order (a space created/removed
        // mid-gesture re-routes here; a vanished neighbor settles back).
        match neighbor_space_id(anchor, target) {
            Some(space_id) => {
                if let Some(swipe) = self.swipe_ui.borrow_mut().as_mut() {
                    swipe.committed = Some(space_id);
                }
                // Suppression mirror BEFORE the (deferred-FIFO) emit: by the
                // time the host's set_active_space push arrives, the flag is
                // in place and the discrete space_slide stays un-armed.
                self.state.borrow_mut().suppress_space_slide_for = Some(space_id);
                self.request_space_switch(space_id);
            }
            None => {
                if let Some(swipe) = self.swipe_ui.borrow_mut().as_mut() {
                    swipe.phase = SwipePhase::Settling { target: 0.0 };
                }
            }
        }
    }

    /// One frame of the swipe: wheel-silence release, the settle spring,
    /// external-switch cancel, and teardown. Returns whether it still moves.
    pub(in crate::frame) fn swipe_tick(&mut self) -> bool {
        enum After {
            Keep,
            Release,
            Clear,
        }
        if self.swipe_ui.borrow().is_none() {
            return self.sidebar.advance_ahead();
        }
        let now = Instant::now();
        let after = {
            let active = self.state.borrow().active_space_id;
            let mut cell = self.swipe_ui.borrow_mut();
            let Some(swipe) = cell.as_mut() else {
                return false;
            };
            if active != Some(swipe.anchor) && active != swipe.committed {
                // An active-space push that is neither our anchor nor our
                // commit target = an external switch (rail click, host) —
                // the gesture is moot; cancel it.
                After::Clear
            } else {
                match swipe.phase {
                    SwipePhase::Dragging => {
                        if wheel_silence_release_due(
                            true,
                            swipe.wheel_driven,
                            now.duration_since(swipe.last_event).as_millis(),
                        ) {
                            After::Release
                        } else {
                            After::Keep
                        }
                    }
                    SwipePhase::Settling { target } => {
                        let dt = now
                            .duration_since(swipe.last_event)
                            .as_secs_f32()
                            .min(MAX_TICK_DT);
                        swipe.last_event = now;
                        swipe.progress = settle_step(
                            swipe.progress,
                            target,
                            &mut swipe.velocity,
                            dt,
                            swipe.reduce_motion,
                        );
                        if settle_is_over(
                            swipe.committed,
                            active,
                            spring_done(swipe.progress, target),
                        ) {
                            After::Clear
                        } else {
                            After::Keep
                        }
                    }
                }
            }
        };
        match after {
            After::Keep => true,
            After::Release => {
                // Wheel silence: the drag releases; the clock stays alive to
                // drive the settle it just armed.
                self.release_space_swipe();
                true
            }
            After::Clear => {
                self.clear_space_swipe();
                false
            }
        }
    }

    /// The host's terminal receipt for a `SpaceSelected`. A swipe's commit ends
    /// here when the host refused it: the sheet springs back to its anchor and
    /// the suppression mirror is dropped. A committed receipt needs nothing:
    /// the active-space push ends the settle. The wait has no time limit:
    /// ending it early would let a late push animate the switch a second time.
    pub(in crate::frame) fn swipe_selection_receipt(
        &mut self,
        target: Uuid,
        outcome: crate::SpaceSelectionRequestOutcome,
    ) {
        if outcome == crate::SpaceSelectionRequestOutcome::Committed {
            return;
        }
        {
            let mut cell = self.swipe_ui.borrow_mut();
            let Some(swipe) = cell
                .as_mut()
                .filter(|swipe| swipe.committed == Some(target))
            else {
                return;
            };
            swipe.committed = None;
            swipe.phase = SwipePhase::Settling { target: 0.0 };
            swipe.last_event = Instant::now();
        }
        self.state.borrow_mut().suppress_space_slide_for = None;
    }

    /// Teardown: drop the gesture and clear the suppression mirror. The swipe
    /// machine is the mirror's ONLY writer, so unconditionally clearing here
    /// makes a leak (a commit whose host push never landed) impossible; on
    /// the normal path `set_active_space` already `take()`s it and this is a
    /// no-op.
    pub(in crate::frame) fn clear_space_swipe(&mut self) {
        log::debug!("space swipe CLEAR");
        self.swipe_ui.borrow_mut().take();
        self.state.borrow_mut().suppress_space_slide_for = None;
    }

    /// Render-side theme morph: while a swipe is live, the frame theme is
    /// `lerp(from_theme, neighbor_theme, |progress|)` — LINEAR in progress,
    /// no easing, so color tracks the finger 1:1. All color mixing is OKLCH
    /// (`Theme::lerp` -> `theme::lerp_hsla` -> `oklch::lerp` — the same path
    /// the rail-click travel takes, so the two transitions match), and
    /// at progress 0 the blend IS the source theme bit-for-bit, full
    /// gradient and ink included. This blended theme paints the SHARED
    /// chrome (backdrop, top bar, rail, edge strips); the sheet's columns
    /// each carry their OWN space's ink (sidebar.rs `theme_tokens`).
    /// Returns `None` when no swipe is live (the caller falls through to
    /// the space_slide travel / target theme). Also the render-side
    /// external-switch check: an active space that is neither anchor nor
    /// commit target cancels the gesture.
    pub(in crate::frame) fn swipe_theme_override(&mut self) -> Option<Theme> {
        let cancel = {
            let active = self.state.borrow().active_space_id;
            let cell = self.swipe_ui.borrow();
            let swipe = cell.as_ref()?;
            active != Some(swipe.anchor) && active != swipe.committed
        };
        if cancel {
            self.clear_space_swipe();
            return None;
        }
        let cell = self.swipe_ui.borrow();
        let swipe = cell.as_ref()?;
        let p = swipe.display_progress();
        let neighbor = if p >= 0.0 {
            swipe.right_theme.as_ref()
        } else {
            swipe.left_theme.as_ref()
        };
        Some(match neighbor {
            Some(to) => Theme::lerp(&swipe.from_theme, to, p.abs().min(1.0)),
            // Rubber-banding against the end of the rail: no neighbor, no
            // color travel — the frame holds the gesture-start theme.
            None => swipe.from_theme.clone(),
        })
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn reduce_motion_lands_the_settle_in_one_step() {
        let mut velocity = 2.0;
        assert_eq!(
            super::settle_step(0.4, 1.0, &mut velocity, 0.016, true),
            1.0
        );
        assert_eq!(velocity, 0.0);

        let mut velocity = 2.0;
        let moving = super::settle_step(0.4, 1.0, &mut velocity, 0.016, false);
        assert!(moving > 0.4 && moving < 1.0, "{moving}");
    }

    /// No amount of waiting ends a commit: only its push, or the host's
    /// refusal, does. Ending it early would clear the slide suppression, and
    /// the late push would animate the space switch a second time.
    #[test]
    fn a_commit_settles_on_its_push_never_on_a_clock() {
        let (anchor, target) = (Uuid::from_u128(1), Uuid::from_u128(2));
        assert!(!settle_is_over(Some(target), Some(anchor), true));
        assert!(!settle_is_over(Some(target), Some(target), false));
        assert!(settle_is_over(Some(target), Some(target), true));
        // A spring-back (no commit, or a refused one) ends on arrival.
        assert!(settle_is_over(None, Some(anchor), true));
        assert!(!settle_is_over(None, Some(anchor), false));
    }

    use super::*;

    struct TestRng(u64);

    impl TestRng {
        fn new(seed: u64) -> Self {
            Self(seed.max(1))
        }

        fn next(&mut self) -> u64 {
            // Deterministic xorshift64: tiny, dependency-free, and every
            // failing stream is reproducible from the loop seed.
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn one_in(&mut self, denominator: u64) -> bool {
            self.next().is_multiple_of(denominator)
        }

        fn phase(&mut self) -> TouchPhase {
            match self.next() % 3 {
                0 => TouchPhase::Started,
                1 => TouchPhase::Moved,
                _ => TouchPhase::Ended,
            }
        }

        fn delta(&mut self) -> f32 {
            (self.next() % 33) as f32 - 16.0
        }
    }

    #[derive(Default)]
    struct DisciplineModel {
        now_ms: u128,
        last_scroll_ms: Option<u128>,
        armed_at_ms: Option<u128>,
        axis: SwipeAxis,
        live: bool,
        dragging: bool,
        wheel_driven: bool,
        last_drag_ms: u128,
        begins: usize,
        releases: usize,
    }

    impl DisciplineModel {
        fn scroll(
            &mut self,
            gap_ms: u128,
            phase: TouchPhase,
            momentum: bool,
            inert: bool,
            dx: f32,
            dy: f32,
        ) -> SwipeAction {
            self.now_ms += gap_ms;
            let inputs = SwipeDecisionInputs {
                inert,
                momentum,
                phase,
                dragging: self.dragging,
                armed_age_ms: self.armed_at_ms.map(|armed| self.now_ms - armed),
                scroll_silence_ms: self.last_scroll_ms.map(|last| self.now_ms - last),
                dx,
                dy,
            };
            let action = swipe_decision(&mut self.axis, inputs);
            // Production updates this for every event, including inert and
            // momentum events, before applying the classified effect.
            self.last_scroll_ms = Some(self.now_ms);
            self.apply(action);
            action
        }

        fn apply(&mut self, action: SwipeAction) {
            match action {
                SwipeAction::Ignore => {}
                SwipeAction::Arm => self.armed_at_ms = Some(self.now_ms),
                SwipeAction::Disarm => self.armed_at_ms = None,
                SwipeAction::BeginArmed => {
                    self.armed_at_ms = None;
                    self.live = true;
                    self.dragging = true;
                    self.wheel_driven = false;
                    self.last_drag_ms = self.now_ms;
                    self.begins += 1;
                }
                SwipeAction::BeginWheel => {
                    // An expired arm deliberately remains stored, matching
                    // the production branch; only BeginArmed consumes it.
                    self.live = true;
                    self.dragging = true;
                    self.wheel_driven = true;
                    self.last_drag_ms = self.now_ms;
                    self.begins += 1;
                }
                SwipeAction::Move => self.last_drag_ms = self.now_ms,
                SwipeAction::Release { disarm } => {
                    if disarm {
                        self.armed_at_ms = None;
                    }
                    self.dragging = false;
                    self.releases += 1;
                }
            }
        }

        fn tick(&mut self, gap_ms: u128) -> Option<SwipeAction> {
            self.now_ms += gap_ms;
            if wheel_silence_release_due(
                self.dragging,
                self.wheel_driven,
                self.now_ms - self.last_drag_ms,
            ) {
                let action = SwipeAction::Release { disarm: false };
                self.apply(action);
                Some(action)
            } else {
                None
            }
        }
    }

    fn is_begin(action: SwipeAction) -> bool {
        matches!(action, SwipeAction::BeginArmed | SwipeAction::BeginWheel)
    }

    // --- phase discipline properties ---------------------------------------

    #[test]
    fn vertical_scroll_cannot_turn_into_a_swipe_until_lift() {
        for dy in [-20.0, 20.0] {
            let mut model = DisciplineModel {
                live: true,
                ..Default::default()
            };
            model.scroll(0, TouchPhase::Started, false, false, 0.0, 0.0);
            model.scroll(1, TouchPhase::Moved, false, false, 1.0, 0.0);
            model.scroll(1, TouchPhase::Moved, false, false, 0.0, dy);
            for gap in [8, WHEEL_QUIET_START_MS + 1, SWIPE_ARM_TTL_MS + 1] {
                for dx in [-200.0, 200.0] {
                    assert_eq!(
                        model.scroll(gap, TouchPhase::Moved, false, false, dx, 0.0),
                        SwipeAction::Ignore
                    );
                }
            }
            assert!(!model.dragging);
            model.scroll(1, TouchPhase::Ended, false, false, 0.0, 0.0);
            model.scroll(1, TouchPhase::Started, false, false, 0.0, 0.0);
            for _ in 0..4 {
                assert_eq!(
                    model.scroll(5, TouchPhase::Moved, false, false, 1.0, 0.0),
                    SwipeAction::Ignore
                );
            }
            assert_eq!(
                model.scroll(5, TouchPhase::Moved, false, false, 1.0, 0.0),
                SwipeAction::BeginArmed
            );
        }
    }

    #[test]
    fn generated_begins_require_horizontal_nonzero_moved() {
        for seed in 1..=64 {
            let mut rng = TestRng::new(seed);
            let mut model = DisciplineModel::default();
            for event_index in 0..512 {
                let phase = rng.phase();
                let momentum = rng.one_in(4);
                let inert = rng.one_in(16);
                let dx = rng.delta();
                let dy = rng.delta();
                let action =
                    model.scroll((rng.next() % 2_001) as u128, phase, momentum, inert, dx, dy);
                if is_begin(action) {
                    assert!(
                        matches!(phase, TouchPhase::Moved)
                            && !momentum
                            && !inert
                            && dx != 0.0
                            && dx.abs() > dy.abs(),
                        "seed={seed} event={event_index} action={action:?} phase={phase:?} momentum={momentum} inert={inert} dx={dx} dy={dy}"
                    );
                }
            }
        }
    }

    #[test]
    fn generated_rest_only_streams_never_begin() {
        for seed in 1..=64 {
            let mut rng = TestRng::new(seed ^ 0xa11c_e5ed);
            let mut model = DisciplineModel::default();
            for event_index in 0..512 {
                let momentum = rng.one_in(3);
                let action = model.scroll(
                    (rng.next() % 2_001) as u128,
                    TouchPhase::Started,
                    momentum,
                    false,
                    rng.delta(),
                    rng.delta(),
                );
                assert!(
                    !is_begin(action),
                    "seed={seed} event={event_index} action={action:?}"
                );
            }
            assert_eq!(model.begins, 0, "seed={seed}");
            assert!(!model.live, "rest-only stream created a sheet, seed={seed}");
        }
    }

    #[test]
    fn generated_begun_streams_reach_release_on_ended_or_wheel_silence() {
        for seed in 1..=64 {
            let mut rng = TestRng::new(seed ^ 0xb0ed_ded0);
            let mut model = DisciplineModel::default();

            // Guarantee that every generated case exercises a real begin;
            // the empty tracker makes this the wheel-quiet fallback.
            assert_eq!(
                model.scroll(0, TouchPhase::Moved, false, false, 8.0, 1.0),
                SwipeAction::BeginWheel
            );
            for _ in 0..256 {
                let phase = rng.phase();
                let action = model.scroll(
                    (rng.next() % 601) as u128,
                    phase,
                    rng.one_in(4),
                    rng.one_in(20),
                    rng.delta(),
                    rng.delta(),
                );
                if matches!(action, SwipeAction::Release { .. }) {
                    assert!(!model.dragging);
                }
            }

            if model.dragging {
                if model.wheel_driven {
                    let silence = model.now_ms - model.last_drag_ms;
                    if silence < WHEEL_END_SILENCE_MS {
                        let before_due = WHEEL_END_SILENCE_MS - silence - 1;
                        assert_eq!(model.tick(before_due), None, "seed={seed}");
                    }
                    let silence = model.now_ms - model.last_drag_ms;
                    assert_eq!(
                        model.tick(WHEEL_END_SILENCE_MS.saturating_sub(silence)),
                        Some(SwipeAction::Release { disarm: false }),
                        "seed={seed}"
                    );
                } else {
                    assert_eq!(
                        model.scroll(0, TouchPhase::Ended, false, false, 0.0, 0.0),
                        SwipeAction::Release { disarm: true },
                        "seed={seed}"
                    );
                }
            }

            assert!(model.begins > 0, "seed={seed}");
            assert!(model.releases > 0, "seed={seed}");
            assert!(!model.dragging, "unterminated drag, seed={seed}");
        }
    }

    #[test]
    fn generated_expired_arms_never_begin_armed() {
        for seed in 1..=512 {
            let mut rng = TestRng::new(seed ^ 0x7a11_e7e5);
            let mut model = DisciplineModel::default();
            assert_eq!(
                model.scroll(0, TouchPhase::Started, false, false, 0.0, 0.0),
                SwipeAction::Arm
            );

            let expired_age = SWIPE_ARM_TTL_MS + (rng.next() % 1_501) as u128;
            let recent_ignored_event = rng.one_in(2);
            let recent_gap = (rng.next() % (WHEEL_QUIET_START_MS as u64 + 1)) as u128;
            if recent_ignored_event {
                model.scroll(
                    expired_age - recent_gap,
                    TouchPhase::Moved,
                    true,
                    false,
                    0.0,
                    0.0,
                );
            }
            let action = model.scroll(
                if recent_ignored_event {
                    recent_gap
                } else {
                    expired_age
                },
                TouchPhase::Moved,
                false,
                false,
                9.0,
                1.0,
            );
            assert_ne!(action, SwipeAction::BeginArmed, "seed={seed}");
            assert_eq!(
                action,
                if recent_ignored_event {
                    SwipeAction::Ignore
                } else {
                    SwipeAction::BeginWheel
                },
                "seed={seed}"
            );
        }
    }

    #[test]
    fn generated_momentum_events_never_arm_begin_resume_or_move() {
        for seed in 1..=64 {
            let mut rng = TestRng::new(seed ^ 0xfeed_face);
            let mut model = DisciplineModel::default();
            for event_index in 0..512 {
                let action = model.scroll(
                    (rng.next() % 2_001) as u128,
                    rng.phase(),
                    true,
                    rng.one_in(16),
                    rng.delta(),
                    rng.delta(),
                );
                assert!(
                    matches!(action, SwipeAction::Ignore | SwipeAction::Release { .. }),
                    "seed={seed} event={event_index} action={action:?}"
                );
            }
        }
    }

    #[test]
    fn maybegin_rest_storm_only_rearms_and_never_begins() {
        let mut model = DisciplineModel::default();
        for event_index in 0..2_048 {
            assert_eq!(
                model.scroll(
                    (event_index % 17) as u128,
                    TouchPhase::Started,
                    false,
                    false,
                    0.0,
                    0.0,
                ),
                SwipeAction::Arm,
                "event={event_index}"
            );
        }
        assert_eq!(model.begins, 0);
        assert!(!model.live);
        assert!(!model.dragging);
    }

    // --- band ---------------------------------------------------------------

    #[test]
    fn band_starts_at_zero() {
        assert_eq!(band(0.0), 0.0);
    }

    #[test]
    fn band_is_monotonic() {
        let mut prev = -f32::EPSILON;
        for i in 0..=1000 {
            let x = i as f32 * 0.01; // 0 .. 10 widths
            let b = band(x);
            assert!(b > prev, "band not increasing at x={x}: {b} <= {prev}");
            prev = b;
        }
    }

    #[test]
    fn band_asymptotes_below_limit() {
        assert!(band(1_000_000.0) < BAND_LIMIT);
        assert!(band(1_000_000.0) > BAND_LIMIT * 0.999);
        // Within the gesture's actual clamp the band is well shy of the limit.
        assert!(band(1.0) < BAND_LIMIT * 0.85);
    }

    // --- release decision table ----------------------------------------------

    #[test]
    fn release_20_percent_no_momentum_settles_back() {
        assert_eq!(release_target(0.2, 0.0, true), 0.0);
        assert_eq!(release_target(-0.2, 0.0, true), 0.0);
    }

    #[test]
    fn release_55_percent_commits() {
        assert_eq!(release_target(0.55, 0.0, true), 1.0);
        assert_eq!(release_target(-0.55, 0.0, true), -1.0);
    }

    #[test]
    fn release_20_percent_with_flick_commits() {
        assert_eq!(release_target(0.2, 3.0, true), 1.0);
        assert_eq!(release_target(-0.2, -3.0, true), -1.0);
    }

    #[test]
    fn release_wrong_sign_velocity_settles_back() {
        assert_eq!(release_target(0.2, -3.0, true), 0.0);
        assert_eq!(release_target(-0.2, 3.0, true), 0.0);
    }

    #[test]
    fn release_below_flick_floor_settles_back() {
        // Fast but barely displaced: under FLICK_MIN_PROGRESS never commits.
        assert_eq!(release_target(0.1, 10.0, true), 0.0);
        // Displaced but slow: under FLICK_MIN_VELOCITY never flick-commits.
        assert_eq!(release_target(0.2, 2.0, true), 0.0);
    }

    #[test]
    fn release_without_neighbor_always_settles_back() {
        assert_eq!(release_target(0.9, 10.0, false), 0.0);
        assert_eq!(release_target(-0.9, -10.0, false), 0.0);
    }

    // --- spring ----------------------------------------------------------------

    #[test]
    fn spring_converges_to_target() {
        let dt = 1.0 / 60.0;
        let mut p = 0.55;
        let mut v = 0.0;
        let mut ticks = 0;
        while !spring_done(p, 1.0) {
            p = spring_step(p, 1.0, &mut v, dt);
            ticks += 1;
            assert!(ticks < 240, "spring failed to converge: p={p}");
        }
        // ~exp(-t*16) from 0.45 away: done in well under a second.
        assert!(ticks < 60, "spring too slow: {ticks} ticks");
    }

    #[test]
    fn spring_back_converges_to_zero() {
        let dt = 1.0 / 60.0;
        let mut p = -0.3;
        let mut v = 0.0;
        for _ in 0..120 {
            p = spring_step(p, 0.0, &mut v, dt);
        }
        assert!(spring_done(p, 0.0), "did not settle back: p={p}");
    }

    #[test]
    fn spring_seeds_release_velocity() {
        let dt = 1.0 / 60.0;
        let mut v_still = 0.0;
        let mut v_flick = 3.0;
        let step_still = spring_step(0.2, 1.0, &mut v_still, dt);
        let step_flick = spring_step(0.2, 1.0, &mut v_flick, dt);
        // The flick's carried velocity moves the first tick further, and the
        // seeded velocity decays rather than persisting forever.
        assert!(step_flick > step_still);
        assert!(v_flick < 3.0 && v_flick > 0.0);
    }

    #[test]
    fn spring_done_threshold() {
        assert!(spring_done(0.9961, 1.0));
        assert!(!spring_done(0.9959, 1.0));
        assert!(spring_done(0.003, 0.0));
        assert!(!spring_done(0.005, 0.0));
    }
}
