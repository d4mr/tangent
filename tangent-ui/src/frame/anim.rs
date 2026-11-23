//! The chrome's motion: its vocabulary
//! and the one notify-loop primitive behind every time-based animation.
//!
//! Before this module, each animation hand-rolled the same 16ms
//! `cx.spawn(... loop { timer; update { notify; live-check } })` block paired
//! with an `Option<Instant>` clock. [`AnimClock`] owns both halves.
//!
//! The vocabulary is small on purpose. Chrome motion is critically damped:
//! it arrives and stops, it never bounces. Exits are faster than entries,
//! nothing holds input while it moves, and every motion restarts from what
//! is on screen when it is interrupted. The space switch (`SPACE_SLIDE_MS`
//! and the swipe spring) is protected and keeps its own timing.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Context, Task};

/// Press feedback lands inside this: the pointer goes down and the plate is
/// already pressed, well under the 80ms at which a press reads as lag.
pub(crate) const PRESS_IN_MS: f32 = 60.0;
/// The press springs back over this, whether or not mouse-up ever arrives
/// (host forwarding does not guarantee it, so a press is an impulse, never
/// a held state).
pub(crate) const PRESS_OUT_MS: f32 = 240.0;
/// How far a pressed plate gives: its squircle shrinks to this scale about
/// its centre while the content stays put.
pub(crate) const PRESS_SCALE: f32 = 0.97;
/// How much deeper a pressed plate's fill goes (alpha multiplier at peak).
pub(crate) const PRESS_DEEPEN: f32 = 0.8;
/// Hover arrives at once and trails off over this when the pointer leaves,
/// so a sweep down a list leaves a short wake instead of a strobe.
pub(crate) const HOVER_OUT_MS: f32 = 140.0;
/// A small state fade: a hairline, a ghost's row-to-tile morph, a bloom.
pub(crate) const FADE_MS: f32 = 120.0;
/// A menu or panel arriving: opacity with a [`PANEL_RISE`] travel from its
/// anchor.
pub(crate) const PANEL_ENTER_MS: f32 = 160.0;
/// A menu or panel leaving: the same path backwards, faster than it came.
pub(crate) const PANEL_EXIT_MS: f32 = 100.0;
/// The distance a menu or panel travels from its anchor (points).
pub(crate) const PANEL_RISE: f32 = 6.0;
/// Layout that changes the page's frame: the sidebar collapsing, the page
/// receding under a Peek.
pub(crate) const LAYOUT_MS: f32 = 190.0;
/// One revolution of a loading spinner.
pub(crate) const SPIN_MS: u64 = 820;

// The vocabulary's laws, checked by the compiler: exits are faster than
// entries, and a press reads as instant.
const _: () = assert!(PANEL_EXIT_MS < PANEL_ENTER_MS);
const _: () = assert!(PRESS_IN_MS < 80.0);

/// Critically damped arrival from rest: no overshoot, no ring. The curve for
/// something that moves on screen and settles (a press springing back).
/// Normalised to start at exactly 0 and end at exactly 1; input is clamped.
pub(crate) fn settle(t: f32) -> f32 {
    const OMEGA: f32 = 7.0;
    let step = |t: f32| 1.0 - (1.0 + OMEGA * t) * (-OMEGA * t).exp();
    step(t.clamp(0.0, 1.0)) / step(1.0)
}

/// Press depth `0..=1` at `elapsed_ms` after the press: up over
/// [`PRESS_IN_MS`] on [`eased_out_cubic`], back over [`PRESS_OUT_MS`] on
/// [`settle`]. Zero before the press and after it is over.
pub(crate) fn press_depth(elapsed_ms: f32) -> f32 {
    if !(0.0..PRESS_IN_MS + PRESS_OUT_MS).contains(&elapsed_ms) {
        0.0
    } else if elapsed_ms < PRESS_IN_MS {
        eased_out_cubic(elapsed_ms / PRESS_IN_MS)
    } else {
        1.0 - settle((elapsed_ms - PRESS_IN_MS) / PRESS_OUT_MS)
    }
}

/// A menu or panel's presence: whether it is open (the logical fact that
/// gates input and the native glass) and how far through its entry or exit
/// it is (the visual one). Replaces an `open: bool` so a closed surface can
/// stay mounted for its [`PANEL_EXIT_MS`] exit without holding input, and
/// drives its own frames through an [`AnimClock`].
///
/// Interruptible: reopening mid-exit (or closing mid-entry) starts from the
/// visibility on screen, never from either end, and takes the share of the
/// full duration that the remaining distance deserves.
pub(crate) struct Presence {
    open: bool,
    /// Visibility when `open` last flipped; the clock's stamp is when.
    from: f32,
    clock: AnimClock,
}

impl Default for Presence {
    fn default() -> Self {
        Presence {
            open: false,
            from: 0.0,
            clock: AnimClock::new(),
        }
    }
}

impl Presence {
    /// Open or close; a no-op when already there. `this` finds the presence
    /// on its owner, so the frame loop can stop when the motion lands.
    pub(crate) fn set<T: 'static>(
        &mut self,
        open: bool,
        cx: &mut Context<T>,
        this: fn(&T) -> &Presence,
    ) {
        if open == self.open {
            return;
        }
        self.from = self.visibility();
        self.open = open;
        self.clock.start(cx, move |owner| this(owner).is_moving());
    }

    /// The logical state: an exiting surface is already closed. Input
    /// (dismiss backdrops, clicks) and native glass follow this.
    pub(crate) fn is_open(&self) -> bool {
        self.open
    }

    /// Visibility `0..=1`, eased: what the surface should look like now.
    pub(crate) fn visibility(&self) -> f32 {
        let target = if self.open { 1.0 } else { 0.0 };
        let full = if self.open { PANEL_ENTER_MS } else { PANEL_EXIT_MS };
        let span = (target - self.from).abs() * full;
        if span <= 0.0 {
            return target;
        }
        self.from + (target - self.from) * eased_out_cubic(self.clock.progress(span))
    }

    /// How far the current entry or exit has run, `0..=1`, linear (what an
    /// embedder that eases on its own reads): 1 once open, 0 once closed.
    /// Under Reduce Motion it is already there.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn progress(&self) -> f32 {
        let target = if self.open { 1.0 } else { 0.0 };
        let full = if self.open { PANEL_ENTER_MS } else { PANEL_EXIT_MS };
        let span = (target - self.from).abs() * full;
        if span <= 0.0 {
            return target;
        }
        self.from + (target - self.from) * self.clock.progress(span)
    }

    /// Whether to render at all: open, or still visibly leaving.
    pub(crate) fn is_mounted(&self) -> bool {
        self.open || self.visibility() > 0.0
    }

    /// Whether the entry or exit is still under way.
    pub(crate) fn is_moving(&self) -> bool {
        let visibility = self.visibility();
        if self.open { visibility < 1.0 } else { visibility > 0.0 }
    }
}

/// The house easing: cubic ease-out. Input is clamped to `0..=1`.
pub(crate) fn eased_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Quadratic ease-out: a gentler deceleration than [`eased_out_cubic`]. The
/// Peek's close melt and its un-recede run on it. Input is clamped to `0..=1`.
pub(crate) fn eased_out_quad(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(2)
}

/// How long [`eased_spring_out`] runs: its spring is within 0.1% of rest
/// by ~300ms.
pub(crate) const SPRING_OUT_MS: f32 = 320.0;

/// The Peek's open growth: the step response of an underdamped spring, damping
/// ratio 0.872, natural frequency 26.07 rad/s (SwiftUI's response 0.24s,
/// dampingFraction 0.87). Half the travel in 60ms, 99% by ~180ms, then a 0.4%
/// overshoot that settles back. `t` is progress over [`SPRING_OUT_MS`], clamped
/// to `0..=1`; the response is normalised so both ends are exact, and in
/// between it may exceed 1.
pub(crate) fn eased_spring_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    const DAMPING_RATIO: f32 = 0.872;
    const NATURAL_FREQUENCY: f32 = 26.07;
    let decay = DAMPING_RATIO * NATURAL_FREQUENCY;
    let damped_frequency = NATURAL_FREQUENCY * (1.0 - DAMPING_RATIO * DAMPING_RATIO).sqrt();
    let response = |t: f32| {
        let seconds = t * SPRING_OUT_MS / 1000.0;
        1.0 - (-decay * seconds).exp()
            * ((damped_frequency * seconds).cos()
                + decay / damped_frequency * (damped_frequency * seconds).sin())
    };
    response(t) / response(1.0)
}

/// Linear progress `0..=1` of a hand-timed motion that began at `started`
/// and runs `duration_ms`. Every chrome motion reads its time through here or
/// through an [`AnimClock`], so Reduce Motion has one meaning everywhere: the
/// motion reads finished and its first frame is its end state.
pub(crate) fn motion_progress(started: Instant, duration_ms: f32, reduce_motion: bool) -> f32 {
    if reduce_motion {
        return 1.0;
    }
    (started.elapsed().as_secs_f32() * 1000.0 / duration_ms).min(1.0)
}

/// How a [`Spring`] moves: stiffness and damping for a unit mass, and the
/// distance from its target (in the value's own units) under which it is at
/// rest. Build one with [`SpringConfig::new`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct SpringConfig {
    pub stiffness: f32,
    pub damping: f32,
    pub rest: f32,
}

impl SpringConfig {
    /// Apple's parameters: `response` is the undamped period in seconds and
    /// `damping_ratio` 1.0 is critical (no overshoot); below it the spring
    /// gives a little. At rest within a quarter unit, right for pixels;
    /// other units set their own `rest`.
    pub(crate) const fn new(response: f32, damping_ratio: f32) -> Self {
        let omega = std::f32::consts::TAU / response;
        SpringConfig {
            stiffness: omega * omega,
            damping: 2.0 * damping_ratio * omega,
            rest: 0.25,
        }
    }
}

/// Layout motion in pixels (rows making room, a dropped row settling): just
/// under critical, so it lands in ~200ms with the faintest give and no
/// visible bounce.
pub(crate) const LAYOUT_SPRING: SpringConfig = SpringConfig::new(0.265, 0.91);

/// A damped spring toward a target, integrated against wall time.
///
/// The value carries its velocity, so moving the target mid-flight bends the
/// motion instead of restarting it: a reversed motion turns around from
/// where it is at the speed it had. A spring at rest costs nothing and asks
/// for no frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    last: Option<Instant>,
}

impl Spring {
    /// A spring at rest on `value`.
    pub(crate) fn at(value: f32) -> Self {
        Spring {
            value,
            velocity: 0.0,
            target: value,
            last: None,
        }
    }

    pub(crate) fn value(&self) -> f32 {
        self.value
    }

    /// Aim at `target`, keeping the current value and velocity.
    pub(crate) fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Put the spring at rest on `value` at once.
    pub(crate) fn jump(&mut self, value: f32) {
        *self = Spring::at(value);
    }

    pub(crate) fn is_at_rest(&self) -> bool {
        self.velocity == 0.0 && self.value == self.target
    }

    /// Advance to `now`. Reduce Motion lands the spring on its target in one
    /// step. Returns whether it is still moving.
    pub(crate) fn step(&mut self, now: Instant, config: SpringConfig, reduce_motion: bool) -> bool {
        if reduce_motion || self.is_at_rest() {
            self.jump(self.target);
            return false;
        }
        // A stalled frame must not fling the spring: integrate at most 64ms,
        // in fixed 4ms substeps (semi-implicit Euler is stable there for any
        // response above ~20ms).
        let elapsed = self
            .last
            .map(|last| now.saturating_duration_since(last).as_secs_f32())
            .unwrap_or(1.0 / 120.0)
            .min(0.064);
        self.last = Some(now);
        let mut remaining = elapsed;
        while remaining > 0.0 {
            let dt = remaining.min(0.004);
            remaining -= dt;
            let force = -config.stiffness * (self.value - self.target) - config.damping * self.velocity;
            self.velocity += force * dt;
            self.value += self.velocity * dt;
        }
        if (self.value - self.target).abs() < config.rest && self.velocity.abs() < config.rest * 8.0 {
            self.jump(self.target);
            return false;
        }
        true
    }
}

/// Tick interval for animation frame pumps.
const FRAME_MS: u64 = 16;

/// A notify-loop driving a time-based animation: [`AnimClock::start`] stamps
/// the clock and spawns a 16ms notify task; the task stops itself when `live`
/// returns false. Dropping the clock (or calling [`AnimClock::stop`]) cancels
/// the task.
///
/// `live` runs once per tick with `&mut T` (the owning entity — historically
/// always `BrowserFrame`, now any view), so per-tick work
/// (easing a width, evicting hover state) lives in the closure; `cx.notify()`
/// is issued by the loop after every tick. `live` may touch this clock's
/// *stamp* through the frame (e.g. `frame.x_clock.clear_stamp()`) but must
/// never call `stop`/`start` on its own clock — that would drop the running
/// task from inside itself.
pub(crate) struct AnimClock {
    started: Option<Instant>,
    /// This run honours Reduce Motion (read from the app when it started):
    /// [`AnimClock::progress`] reads finished, so the first frame shows the
    /// end state and the loop's next tick ends it.
    reduced: bool,
    /// Cleared by the loop itself on exit so [`AnimClock::is_running`] stays
    /// accurate after a self-stop (the task can't reach its owning field).
    running: Rc<Cell<bool>>,
    task: Option<Task<()>>,
}

impl AnimClock {
    pub(crate) fn new() -> Self {
        AnimClock {
            started: None,
            reduced: false,
            running: Rc::new(Cell::new(false)),
            task: None,
        }
    }

    /// Stamp the clock at "now" and (re)spawn the 16ms notify loop.
    pub(crate) fn start<T: 'static>(
        &mut self,
        cx: &mut Context<T>,
        live: impl FnMut(&mut T) -> bool + 'static,
    ) {
        self.started = Some(Instant::now());
        self.reduced = cx.reduce_motion();
        self.spawn(FRAME_MS, cx, live);
    }

    /// Spawn the notify loop if it isn't already running, WITHOUT touching
    /// the stamp — the render-side gating pattern, where the clock may have
    /// been stamped earlier (or belongs to external state entirely).
    pub(crate) fn ensure_running<T: 'static>(
        &mut self,
        cx: &mut Context<T>,
        live: impl FnMut(&mut T) -> bool + 'static,
    ) {
        if !self.is_running() {
            self.spawn(FRAME_MS, cx, live);
        }
    }

    /// Cancel the loop (dropping the task) and clear the stamp.
    pub(crate) fn stop(&mut self) {
        self.task = None;
        self.running.set(false);
        self.started = None;
        self.reduced = false;
    }

    /// True while the spawned loop is still ticking (self-stops count).
    pub(crate) fn is_running(&self) -> bool {
        self.task.is_some() && self.running.get()
    }

    /// True when this run honours the system's Reduce Motion setting: it
    /// shows its end state at once instead of moving.
    pub(crate) fn reduced(&self) -> bool {
        self.reduced
    }

    pub(crate) fn started(&self) -> Option<Instant> {
        self.started
    }

    /// Stamp "now" without touching the task, reading Reduce Motion for
    /// this run as [`AnimClock::start`] does.
    pub(crate) fn stamp(&mut self, cx: &App) {
        self.started = Some(Instant::now());
        self.reduced = cx.reduce_motion();
    }

    /// Milliseconds since the stamp, for arrivals that stagger several
    /// pieces off one clock. A reduced run reads as long finished, so every
    /// piece is already home.
    pub(crate) fn elapsed_ms(&self) -> Option<f32> {
        self.started.map(|started| {
            if self.reduced {
                f32::INFINITY
            } else {
                started.elapsed().as_secs_f32() * 1000.0
            }
        })
    }

    /// Clear the stamp without touching the task.
    pub(crate) fn clear_stamp(&mut self) {
        self.started = None;
    }

    /// Raw linear progress `0..=1` against `duration_ms`. An unstamped clock
    /// reads 1.0 ("animation finished") so rest-state renders need no branch.
    pub(crate) fn progress(&self, duration_ms: f32) -> f32 {
        self.started
            .map(|started| motion_progress(started, duration_ms, self.reduced))
            .unwrap_or(1.0)
    }

    fn spawn<T: 'static>(
        &mut self,
        interval_ms: u64,
        cx: &mut Context<T>,
        mut live: impl FnMut(&mut T) -> bool + 'static,
    ) {
        let running = Rc::new(Cell::new(true));
        self.running = running.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(interval_ms))
                    .await;
                // A tick is a GPUI dispatch like any host entry: hold a
                // DispatchGuard around the entity update so any host event
                // the tick emits (`call_host`) is DEFERRED until the
                // AppCell borrow is released, then drained by the guard's
                // drop. Without it a tick-emitted event reached the host
                // synchronously from inside the update; the host's own
                // reducers ran at once (WorkspaceCoordinator::Enqueue drains
                // synchronously) and their push setters re-entered GPUI
                // under the live borrow — panics swallowed by the FFI
                // firewall, the transaction half-applied.
                let keep_going = {
                    let _guard = crate::frame::DispatchGuard::enter();
                    this.update(cx, |frame, cx| {
                        let keep_going = live(frame);
                        cx.notify();
                        keep_going
                    })
                };
                // Under the Secant overlay no GPUI draw clears the dirty
                // flag `notify` wakes on: what this tick moved asks itself.
                #[cfg(feature = "secant-overlay")]
                crate::frame::wake_unseen_windows();
                if !matches!(keep_going, Ok(true)) {
                    running.set(false);
                    break;
                }
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::AnimClock;
    use gpui::{AppContext as _, TestAppContext};

    struct Holder {
        clock: AnimClock,
    }

    fn started_clock(cx: &mut TestAppContext, reduce_motion: bool) -> (bool, f32) {
        cx.update(|cx| cx.set_reduce_motion(reduce_motion));
        let holder = cx.new(|_| Holder {
            clock: AnimClock::new(),
        });
        holder.update(cx, |holder, cx| {
            holder.clock.start(cx, |_| true);
            (holder.clock.reduced(), holder.clock.progress(300.0))
        })
    }

    #[gpui::test]
    fn reduce_motion_shows_the_end_state_at_once(cx: &mut TestAppContext) {
        assert_eq!(started_clock(cx, true), (true, 1.0));
    }

    #[gpui::test]
    fn without_reduce_motion_the_clock_animates(cx: &mut TestAppContext) {
        let (reduced, progress) = started_clock(cx, false);
        assert!(!reduced);
        assert!(progress < 1.0, "{progress}");
    }
}
