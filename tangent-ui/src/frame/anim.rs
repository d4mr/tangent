//! The one notify-loop primitive behind every time-based chrome animation.
//!
//! Before this module, each animation hand-rolled the same 16ms
//! `cx.spawn(... loop { timer; update { notify; live-check } })` block paired
//! with an `Option<Instant>` clock. [`AnimClock`] owns both halves.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Context, Task};

/// The house easing: cubic ease-out. Input is clamped to `0..=1`.
pub(crate) fn eased_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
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
    /// Cleared by the loop itself on exit so [`AnimClock::is_running`] stays
    /// accurate after a self-stop (the task can't reach its owning field).
    running: Rc<Cell<bool>>,
    task: Option<Task<()>>,
}

impl AnimClock {
    pub(crate) fn new() -> Self {
        AnimClock {
            started: None,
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
        self.spawn(FRAME_MS, cx, live);
    }

    /// [`AnimClock::start`] at a custom tick interval (the caret blink's
    /// 530ms half-period).
    pub(crate) fn start_every<T: 'static>(
        &mut self,
        interval_ms: u64,
        cx: &mut Context<T>,
        live: impl FnMut(&mut T) -> bool + 'static,
    ) {
        self.started = Some(Instant::now());
        self.spawn(interval_ms, cx, live);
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
    }

    /// True while the spawned loop is still ticking (self-stops count).
    pub(crate) fn is_running(&self) -> bool {
        self.task.is_some() && self.running.get()
    }

    pub(crate) fn started(&self) -> Option<Instant> {
        self.started
    }

    /// Stamp "now" without touching the task.
    pub(crate) fn stamp(&mut self) {
        self.started = Some(Instant::now());
    }

    /// Clear the stamp without touching the task.
    pub(crate) fn clear_stamp(&mut self) {
        self.started = None;
    }

    /// Raw linear progress `0..=1` against `duration_ms`. An unstamped clock
    /// reads 1.0 ("animation finished") so rest-state renders need no branch.
    pub(crate) fn progress(&self, duration_ms: f32) -> f32 {
        self.started
            .map(|started| (started.elapsed().as_secs_f32() * 1000.0 / duration_ms).min(1.0))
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
                let keep_going = this.update(cx, |frame, cx| {
                    let keep_going = live(frame);
                    cx.notify();
                    keep_going
                });
                if !matches!(keep_going, Ok(true)) {
                    running.set(false);
                    break;
                }
            }
        }));
    }
}
