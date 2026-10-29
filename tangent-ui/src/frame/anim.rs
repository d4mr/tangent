//! The one notify-loop primitive behind every time-based chrome animation.
//!
//! Before this module, each animation hand-rolled the same 16ms
//! `cx.spawn(... loop { timer; update { notify; live-check } })` block paired
//! with an `Option<Instant>` clock. [`AnimClock`] owns both halves.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, Context, Task};

/// The house easing: cubic ease-out. Input is clamped to `0..=1`.
pub(crate) fn eased_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Cubic ease-in: the mirror of [`eased_out_cubic`], for motion that should
/// ACCELERATE into its end (the Peek's close melt into its link). Input is
/// clamped to `0..=1`.
pub(crate) fn eased_in_cubic(t: f32) -> f32 {
    t.clamp(0.0, 1.0).powi(3)
}

/// Spring ease-out with a small overshoot — the Peek's open growth. A damped cosine normalised so the
/// curve starts at exactly 0 and ends at exactly 1: it reaches the settled
/// value about two fifths of the way in, overshoots by roughly 2.5% near the
/// midpoint and eases back. Input is clamped to `0..=1`; output may exceed 1
/// in between, never at the ends.
pub(crate) fn eased_spring_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    const DAMPING: f32 = 5.5;
    const FREQUENCY: f32 = 4.0;
    let damped = |t: f32| 1.0 - (-DAMPING * t).exp() * (FREQUENCY * t).cos();
    damped(t) / damped(1.0)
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

/// A damped spring toward a target that may move at any time. Retargeting
/// keeps the current value AND velocity, so a motion reversed mid-flight
/// turns around with momentum instead of restarting from an endpoint — the
/// property time-based eases cannot have. Integrated in fixed 4ms substeps
/// against real elapsed time, so a slow frame lands where a fast one would.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Spring {
    pub(crate) value: f32,
    pub(crate) target: f32,
    velocity: f32,
    last: Option<Instant>,
}

impl Spring {
    /// Stiffness (1/s²) and damping (1/s) of the house spring: about 300ms to
    /// settle across a unit distance with a ~1% overshoot.
    const STIFFNESS: f32 = 380.0;
    const DAMPING: f32 = 34.0;

    pub(crate) fn at(value: f32) -> Self {
        Spring {
            value,
            target: value,
            velocity: 0.0,
            last: None,
        }
    }

    /// Aim at `target`. Value and velocity carry over.
    pub(crate) fn retarget(&mut self, target: f32) {
        if target != self.target {
            self.target = target;
            self.last = None;
        }
    }

    /// Jump to `value` at rest.
    pub(crate) fn snap(&mut self, value: f32) {
        *self = Spring::at(value);
    }

    /// Advance to now. Reduce Motion lands on the target at once. Returns
    /// whether the spring is still moving.
    pub(crate) fn tick(&mut self, reduce_motion: bool) -> bool {
        if reduce_motion {
            self.snap(self.target);
            return false;
        }
        let now = Instant::now();
        // The first tick after a retarget integrates one frame, never the
        // time since the spring last rested.
        let dt = self
            .last
            .map_or(0.016, |last| now.duration_since(last).as_secs_f32())
            .min(0.05);
        self.last = Some(now);
        const STEP: f32 = 0.004;
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(STEP);
            let force = Self::STIFFNESS * (self.target - self.value) - Self::DAMPING * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
            left -= h;
        }
        if (self.target - self.value).abs() < 0.0015 && self.velocity.abs() < 0.02 {
            self.snap(self.target);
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

    /// A spring reversed mid-flight keeps moving the way it was going for a
    /// moment (its momentum), then turns: it never jumps or restarts.
    #[test]
    fn a_retargeted_spring_carries_its_velocity() {
        use super::Spring;
        let mut spring = Spring::at(0.0);
        spring.retarget(1.0);
        for _ in 0..6 {
            spring.tick(false);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        let mid = spring.value;
        assert!(mid > 0.05 && mid < 1.0, "{mid}");
        spring.retarget(0.0);
        spring.tick(false);
        assert!(spring.value >= mid - 0.02, "jumped back: {mid} -> {}", spring.value);
        for _ in 0..200 {
            if !spring.tick(false) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        assert_eq!(spring.value, 0.0);
    }

    #[test]
    fn a_reduced_spring_lands_at_once() {
        let mut spring = super::Spring::at(0.0);
        spring.retarget(1.0);
        assert!(!spring.tick(true));
        assert_eq!(spring.value, 1.0);
    }

    #[gpui::test]
    fn without_reduce_motion_the_clock_animates(cx: &mut TestAppContext) {
        let (reduced, progress) = started_clock(cx, false);
        assert!(!reduced);
        assert!(progress < 1.0, "{progress}");
    }
}
