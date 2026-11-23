//! The swipe machine's `BrowserFrame` entry points.

use std::time::Instant;

use uuid::Uuid;

use super::super::*;
use super::*;
use crate::ui_types::TouchPhase;

impl BrowserFrame {
    /// The sidebar wrapper's scroll listener: phase-driven per the T2 stream
    /// contract (module docs). Every event lands here; the guards inside
    /// decide what it means.
    pub(in crate::frame) fn handle_space_swipe_scroll(
        &mut self,
        event: &gpui::ScrollEvent,
        cx: &mut Context<Self>,
    ) {
        let momentum = self.state.borrow().scroll_is_momentum;
        let (dx, dy) = match event.delta {
            gpui::ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            gpui::ScrollDelta::Lines(l) => (l.x * 20.0, l.y * 20.0),
        };
        self.apply_swipe_scroll(dx, dy, event.touch_phase.into(), momentum, cx);
    }

    /// One scroll on the sidebar, from whichever chrome took it: the single
    /// entry to the gesture machine.
    pub(in crate::frame) fn apply_swipe_scroll(
        &mut self,
        dx: f32,
        dy: f32,
        phase: TouchPhase,
        momentum: bool,
        cx: &mut Context<Self>,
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

        let action = swipe_decision(SwipeDecisionInputs {
            inert: library_open || fullscreen || draft_presented,
            momentum,
            phase,
            swipe_live: self.swipe_ui.borrow().is_some(),
            dragging: self.swipe_dragging(),
            armed_age_ms: self
                .swipe_armed
                .map(|armed| now.duration_since(armed).as_millis()),
            scroll_silence_ms,
            dx,
            dy,
        });

        match action {
            SwipeAction::Ignore => {}
            SwipeAction::Arm => {
                // Fingers down. Do NOT create the gesture yet: MayBegin — folded into the Began kind — fires
                // whenever fingers merely REST on the pad, including
                // repeatedly during momentum, and a swipe_ui born with no
                // movement thrashes the drag-zone gate (START/CLEAR storm in
                // the debug log). Only a sheet already on screen resumes
                // immediately (catching a settling sheet keeps its feel);
                // otherwise ARM, and the first strong-horizontal Moved
                // begins the gesture.
                self.swipe_armed = Some(now);
            }
            SwipeAction::Resume => {
                if self.begin_space_swipe(false, cx.reduce_motion()) {
                    cx.notify();
                }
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
                self.swipe_clock
                    .ensure_running(cx, |frame| frame.swipe_tick());
                cx.notify();
            }
            SwipeAction::Move => {
                self.apply_swipe_move(dx, now);
                cx.notify();
            }
            SwipeAction::BeginArmed => {
                // The armed fingers-down gesture's first strong-horizontal
                // move: begin for real (native-phase path).
                self.swipe_armed = None;
                if self.begin_space_swipe(false, cx.reduce_motion()) {
                    self.apply_swipe_move(dx, now);
                    self.swipe_clock
                        .ensure_running(cx, |frame| frame.swipe_tick());
                    cx.notify();
                }
            }
            SwipeAction::BeginWheel => {
                // Mouse-wheel fallback (no Started/Ended bracket): the first
                // strong-horizontal move after real silence begins a wheel-
                // driven gesture; the clock's silence check releases it.
                if self.begin_space_swipe(true, cx.reduce_motion()) {
                    self.apply_swipe_move(dx, now);
                    self.swipe_clock
                        .ensure_running(cx, |frame| frame.swipe_tick());
                    cx.notify();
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
        // Swipe-start diagnostic: catches ghost restarts from post-commit momentum
        // phases. RUST_LOG=debug.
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
                self.request_space_switch(space_id, None);
            }
            None => {
                if let Some(swipe) = self.swipe_ui.borrow_mut().as_mut() {
                    swipe.phase = SwipePhase::Settling { target: 0.0 };
                }
            }
        }
    }

    /// The `swipe_clock` tick body: wheel-silence release, the settle spring,
    /// external-switch cancel, and teardown. Returns whether the clock stays
    /// alive; the AnimClock loop notifies after every tick.
    pub(in crate::frame) fn swipe_tick(&mut self) -> bool {
        enum After {
            Keep,
            Release,
            Clear,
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

    /// The host's terminal receipt for a `SpaceSelected`. A swipe's commit
    /// ends here when the host refused it: the sheet springs back to its
    /// anchor and the suppression mirror is dropped. A committed receipt
    /// needs nothing: the active-space push ends the settle. This replaces a
    /// 400 ms hold timer that tore the swipe down under a slow commit, so
    /// the late push then armed the discrete slide too.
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
    ///, and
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
