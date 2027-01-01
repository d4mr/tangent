//! What every Secant surface of a window shares (underlay and overlay):
//! the process's one Secant device, the theme's colours as Secant paints, the
//! dirty edge a surface draws on, and a `CAMetalLayer` on a host view with a
//! Secant surface on it.

use std::ffi::c_void;
use std::ptr::NonNull;

use crate::ui_types::Hsla;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSRect, NSSize};
use secant::gpu::{GpuContext, Pacing, Surface};
use secant::prelude::Paint;

/// A theme colour as a Secant paint, converted with [`crate::ui_types`]' own
/// arithmetic.
pub(crate) fn paint(color: Hsla) -> Paint {
    Paint::hsla(color.h, color.s, color.l, color.a)
}

/// The frame as one gradient: mixed the way the theme's CPU samples mix it
/// (`Interpolation::Gpui`), and dithered so its long, dark ramp does not band
/// over a bright wallpaper.
pub(crate) fn frame_fill(frame: &crate::theme::FramePaint) -> secant::prelude::Fill {
    use secant::prelude::{Gradient, Interpolation};
    frame
        .stops
        .iter()
        .fold(
            Gradient::linear(frame.angle_deg).interpolation(Interpolation::Gpui),
            |gradient, (at, color)| gradient.stop(*at, paint(*color)),
        )
        .into()
}

enum ContextSlot<T> {
    Empty,
    Initializing,
    Ready(T),
}

/// Process-global single-gateway slot for the shared GPU context.
///
/// Explicit state machine (`Empty -> Initializing -> Ready`, with `Err`/panic
/// rollback to `Empty`): concurrent callers join the in-flight initialization
/// instead of creating a second device or second init path.
struct ContextCell<T> {
    slot: std::sync::Mutex<ContextSlot<T>>,
    ready: std::sync::Condvar,
}

impl<T> ContextCell<T> {
    const fn new() -> Self {
        Self {
            slot: std::sync::Mutex::new(ContextSlot::Empty),
            ready: std::sync::Condvar::new(),
        }
    }

    fn release(&self) -> Option<T> {
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(&*guard, ContextSlot::Ready(_)) {
            match std::mem::replace(&mut *guard, ContextSlot::Empty) {
                ContextSlot::Ready(value) => Some(value),
                _ => None,
            }
        } else {
            None
        }
    }
}

impl<T: Clone> ContextCell<T> {
    fn get_or_init<E>(&self, init: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        {
            let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match &*guard {
                    ContextSlot::Ready(value) => return Ok(value.clone()),
                    ContextSlot::Initializing => {
                        guard = self.ready.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                    ContextSlot::Empty => {
                        *guard = ContextSlot::Initializing;
                        break;
                    }
                }
            }
        }

        // Ensures a failed or panicking init never strands waiters in
        // `Initializing`: the slot returns to `Empty` and wakes every waiter.
        struct ResetGuard<'a, T> {
            cell: &'a ContextCell<T>,
            armed: bool,
        }
        impl<T> Drop for ResetGuard<'_, T> {
            fn drop(&mut self) {
                if self.armed {
                    let mut guard = self.cell.slot.lock().unwrap_or_else(|e| e.into_inner());
                    if matches!(&*guard, ContextSlot::Initializing) {
                        *guard = ContextSlot::Empty;
                    }
                    self.cell.ready.notify_all();
                }
            }
        }

        let mut reset = ResetGuard {
            cell: self,
            armed: true,
        };
        let value = init()?;
        let mut guard = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        *guard = ContextSlot::Ready(value.clone());
        reset.armed = false;
        self.ready.notify_all();
        Ok(value)
    }
}

/// One device for every Secant surface in the process.
static CONTEXT: ContextCell<GpuContext> = ContextCell::new();

/// Drop the last cached queue while wgpu's thread-local lock tracking is
/// still alive. Letting it run in the TLS destructor can abort a debug host
/// that closes its only window from the welcome screen.
pub(super) fn release_idle_context() {
    drop(CONTEXT.release());
}

/// Single gateway for the process's shared [`GpuContext`]. Also populates the
/// `Bgra8Unorm` Metal render-pipeline cache inside that context so the first
/// window attach hits cached pipelines instead of compiling shaders on the UI
/// thread.
fn context() -> Result<GpuContext, String> {
    CONTEXT.get_or_init(|| {
        let context = GpuContext::new()?;
        drop(secant::gpu::Renderer::new_in(
            &context,
            secant::gpu::wgpu::TextureFormat::Bgra8Unorm,
        ));
        Ok(context)
    })
}

/// Start the single [`context`] gateway and Secant's process-wide font
/// `OnceLock`s (`SFNSMono`, `DEFAULT_SYMBOLS`) ahead of the first window.
/// Safe to run on a background worker thread; never creates a second context.
pub(super) fn prewarm() {
    if let Err(err) = context() {
        log::warn!("secant_host::prewarm: GPU context warm-up failed: {err}");
    }
    drop(secant::Ui::new(
        secant::theme::ThemeSpec {
            seed: secant::color::Seed::new(0.30, 0.0, 0.0),
            appearance: secant::theme::Appearance::Dark,
        },
        |_| secant::el(),
    ));
}

/// One frame of `ui` at `width` x `height` points and `now` on the host
/// clock: the frame every surface presents. Secant is embed-first, so the
/// host's time is the only clock its springs, fades and timers run on.
pub(crate) fn host_frame(
    ui: &mut secant::Ui,
    width: f64,
    height: f64,
    now: f64,
) -> &secant::scene::Scene {
    ui.frame_at(width as f32, height as f32, now)
}

/// What a tick decided, for the frame-sequence tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    /// Nothing it paints changed and nothing is owed.
    Clean,
    /// Drawn and presented.
    Presented,
    /// Drawn, but the surface skipped the present: owed on the next tick.
    Skipped,
}

/// What a surface still needs from the host's clock after a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Demand {
    /// Nothing moves on its own: the clock may sleep.
    Idle,
    /// A frame is owed now.
    NextVsync,
    /// The surface's clock next moves something in this many milliseconds.
    After(u32),
}

/// One surface's tick, as the host's clock reads it. A drawn tick asks for
/// one more: what it showed may be a fact that moves with time (a transient's
/// age), and only a tick that finds nothing new lets the clock sleep.
pub(crate) fn report(tick: Tick, demand: Demand) -> super::SurfaceReport {
    super::SurfaceReport {
        drew: tick == Tick::Presented,
        next_vsync: tick != Tick::Clean || demand == Demand::NextVsync,
        wake_in_ms: match demand {
            Demand::After(ms) => ms,
            _ => 0,
        },
    }
}

/// The dirty edge, independent of any surface: which facts were last put on
/// screen, and whether a present is owed: draw when the capture differs from
/// the last one presented or the last present was skipped; commit the capture
/// only once presented.
pub(crate) struct Schedule<F> {
    shown: Option<F>,
    owed: bool,
    /// When the surface's own clock next moves something (a spring, a
    /// fade, a timer, the caret), on the host clock: a frame is owed then
    /// even with unchanged facts.
    wake_at: Option<f64>,
    /// The window is off screen: nothing is drawn, and what changed is owed
    /// once it shows.
    hidden: bool,
}

impl<F> Default for Schedule<F> {
    fn default() -> Self {
        Self {
            shown: None,
            owed: false,
            wake_at: None,
            hidden: false,
        }
    }
}

impl<F> Schedule<F> {
    /// The host's occlusion fact, read at the top of each tick.
    pub(crate) fn set_visible(&mut self, visible: bool) {
        if self.hidden && visible {
            self.owed = true;
        }
        self.hidden = !visible;
    }

    /// An input frame ran since the last tick: the surface's clock is what
    /// that frame (at `at`) left it, not what the last drawn frame did.
    pub(crate) fn rearm(&mut self, at: f64, wake_in: Option<f32>) {
        self.wake_at = wake_in.map(|wait| at + wait as f64);
    }

    /// What the host's clock must do for this surface after a tick at `now`.
    pub(crate) fn demand(&self, now: f64) -> Demand {
        if self.hidden {
            return Demand::Idle;
        }
        if self.owed {
            return Demand::NextVsync;
        }
        match self.wake_at {
            None => Demand::Idle,
            Some(at) if now >= at => Demand::NextVsync,
            Some(at) => Demand::After((((at - now) * 1000.0).ceil() as u32).max(1)),
        }
    }
}

impl<F: PartialEq> Schedule<F> {
    pub(crate) fn matches_shown(&self, facts: &F) -> bool {
        self.shown.as_ref() == Some(facts)
    }

    pub(crate) fn wants(&self, facts: &F, now: f64) -> bool {
        !self.hidden
            && (self.owed || !self.matches_shown(facts) || self.wake_at.is_some_and(|at| now >= at))
    }

    /// `wake_in`: the surface's [`secant::Ui::wake_in`] after this frame,
    /// seconds from `now`.
    pub(crate) fn done(
        &mut self,
        facts: F,
        presented: bool,
        now: f64,
        wake_in: Option<f32>,
    ) -> Tick {
        self.owed = !presented;
        self.wake_at = wake_in.map(|wait| now + wait as f64);
        if presented {
            self.shown = Some(facts);
            Tick::Presented
        } else {
            // The UI may have consumed new facts even though its surface
            // skipped. Re-supply on retry, including an A -> B -> A change.
            self.shown = None;
            Tick::Skipped
        }
    }

    /// The surface's size changed, or what it shows did for another
    /// reason: what is on screen is stale.
    pub(crate) fn invalidate(&mut self) {
        self.owed = true;
    }
}

/// The pacing that presents the way the host's layer asks, when the current
/// one does not. A layer marked `presentsWithTransaction` must be presented
/// from the CPU after its command buffer is scheduled.
fn pacing_for_host(pacing: Pacing, with_transaction: bool) -> Option<Pacing> {
    (pacing.transaction != with_transaction).then_some(Pacing {
        transaction: with_transaction,
        ..pacing
    })
}

fn pixels(points: f64, scale: f32) -> u32 {
    (points * scale as f64).round().max(1.0) as u32
}

pub(super) mod trace;

/// A transparent `CAMetalLayer` added on top of a host view's layer, and a
/// Secant surface on it.
pub(crate) struct HostLayer {
    /// Which of the window's surfaces this is, for the frame trace.
    name: &'static str,
    trace_frames: bool,
    size: (f64, f64, f32),
    // Fields drop in order: the surface before the layer it draws into.
    surface: Surface,
    layer: Retained<AnyObject>,
}

impl HostLayer {
    /// Add the layer to `view`'s layer, last (on top of its sublayers).
    ///
    /// # Safety
    /// `view` must be the live host NSView; it outlives this layer (the
    /// window's destroy detaches it first).
    pub(crate) unsafe fn attach(
        name: &'static str,
        view: NonNull<c_void>,
        width: f64,
        height: f64,
        scale: f32,
    ) -> Result<Self, String> {
        let view = view.as_ptr().cast::<AnyObject>();
        // Safety: `view` is a live NSView per the caller; these are plain
        // NSView/CALayer property calls on the main thread.
        let layer = unsafe {
            let _: () = msg_send![view, setWantsLayer: true];
            let host_layer: *mut AnyObject = msg_send![view, layer];
            if host_layer.is_null() {
                return Err("the host view has no layer".to_string());
            }
            let layer: Retained<AnyObject> = msg_send![class!(CAMetalLayer), new];
            let bounds: NSRect = msg_send![host_layer, bounds];
            let _: () = msg_send![&*layer, setOpaque: false];
            let _: () = msg_send![&*layer, setFrame: bounds];
            // kCALayerWidthSizable | kCALayerHeightSizable: follow the view.
            let _: () = msg_send![&*layer, setAutoresizingMask: (1u32 << 1) | (1u32 << 4)];
            let _: () = msg_send![&*layer, setContentsScale: scale as f64];
            let with_transaction =
                std::env::var_os("TANGENT_PRESENT_WITH_TRANSACTION").is_some_and(|v| v != "0");
            let _: () = msg_send![&*layer, setPresentsWithTransaction: with_transaction];
            let _: () = msg_send![host_layer, addSublayer: &*layer];
            (layer, with_transaction)
        };
        let (layer, with_transaction) = layer;
        let context = context()?;
        // Safety: a valid CAMetalLayer, retained by `self` for as long as
        // the surface lives (declared after it, so dropped after it).
        // Encode before acquiring a drawable. Direct presentation uses
        // Metal’s three drawables for backpressure. Only transaction-bound
        // layers need the extra guard against waiting on their own commit.
        let mut surface = unsafe {
            Surface::from_core_animation_layer_with_pacing(
                &context,
                Retained::as_ptr(&layer).cast_mut().cast(),
                pixels(width, scale),
                pixels(height, scale),
                Pacing {
                    acquire_late: true,
                    transaction: with_transaction,
                    ..Pacing::default()
                },
            )
        }?;
        let trace_frames = trace::on();
        surface.measure_gpu(trace::gpu());
        Ok(Self {
            name,
            trace_frames,
            size: (width, height, scale),
            surface,
            layer,
        })
    }

    /// During first run the overlay lives in a centered AppKit panel while
    /// the underlay and page layout retain the browser's actual tile size.
    pub(crate) fn host_bounds(&self) -> Option<(f64, f64)> {
        // Safety: the layer is retained and read synchronously on the UI thread.
        unsafe {
            let host: *mut AnyObject = msg_send![&*self.layer, superlayer];
            let bounds: NSRect = msg_send![host.as_ref()?, bounds];
            (bounds.size.width > 0. && bounds.size.height > 0.)
                .then_some((bounds.size.width, bounds.size.height))
        }
    }

    /// The host resized the window or moved it to another display. Returns
    /// whether anything changed.
    pub(crate) fn set_size_and_scale(&mut self, width: f64, height: f64, scale: f32) -> bool {
        if self.size == (width, height, scale) {
            return false;
        }
        self.size = (width, height, scale);
        // Safety: a retained CALayer; plain property writes.
        unsafe {
            let _: () = msg_send![&*self.layer, setContentsScale: scale as f64];
            let _: () = msg_send![
                &*self.layer,
                setDrawableSize: NSSize::new(pixels(width, scale) as f64, pixels(height, scale) as f64)
            ];
        }
        self.surface
            .resize(pixels(width, scale), pixels(height, scale));
        true
    }

    /// Present one frame of `ui` at the layer's size, at `now` on the host
    /// clock ([`super::host_now`]). Returns whether the surface presented it.
    pub(crate) fn present(&mut self, ui: &mut secant::Ui, now: f64) -> bool {
        self.follow_host_present_mode();
        let (width, height, scale) = self.size;
        if !self.surface.ready_to_present() {
            return false; // Schedule keeps the latest frame owed.
        }
        let started = self
            .trace_frames
            .then(|| (std::time::Instant::now(), ui.stats()));
        let scene = host_frame(ui, width, height, now);
        let presented = self.surface.present(scene, scale);
        if presented && let Some((start, before)) = started {
            trace::surface(self.name, &self.surface, before, ui, start.elapsed());
            trace::present(Retained::as_ptr(&self.layer), &self.surface, start);
        }
        presented
    }

    pub(crate) fn tracing(&self) -> bool {
        self.trace_frames
    }

    /// The host decides whether a window's Metal layers present with the
    /// Core Animation transaction, by setting the layer's property after
    /// the attach. The surface's present path has to match it.
    fn follow_host_present_mode(&mut self) {
        // Safety: a retained CAMetalLayer; a plain property read.
        let with_transaction: bool = unsafe { msg_send![&*self.layer, presentsWithTransaction] };
        if let Some(pacing) = pacing_for_host(self.surface.pacing(), with_transaction) {
            self.surface.set_pacing(pacing);
        }
    }

    /// A host `IOSurface` as `texture`, zero-copy; see
    /// [`Surface::set_io_surface`]. On `Err` the previous frame stays bound.
    ///
    /// # Safety
    /// `surface` must be null (an error) or a live `IOSurfaceRef` for the
    /// length of this call.
    pub(crate) unsafe fn set_io_surface(
        &mut self,
        texture: &secant::prelude::ExternalTexture,
        surface: *mut c_void,
    ) -> Result<secant::prelude::ExternalTexture, String> {
        // Safety: forwarded from the caller.
        unsafe { self.surface.set_io_surface(texture, surface) }
    }

    /// Use the layer’s device for an inline render pass.
    pub(crate) fn gpu_surface(&mut self) -> &mut Surface {
        &mut self.surface
    }

    /// Forget a host texture and its hold on the `IOSurface`.
    pub(crate) fn remove_texture(&mut self, texture: &secant::prelude::ExternalTexture) {
        self.surface.remove_texture(texture);
    }

    /// Release cached staging and offscreen GPU textures (when hidden or static).
    pub(crate) fn trim(&mut self) {
        self.surface.trim();
    }

    /// Whether the backing window is currently occluded off-screen.
    pub(crate) fn is_occluded(&self) -> bool {
        self.surface.is_occluded()
    }

    /// Take the layer off the host view (the window is going away).
    pub(crate) fn detach(self) {
        let Self { surface, layer, .. } = self;
        drop(surface);
        // Safety: a retained CALayer; removing it from its superlayer is
        // always valid.
        unsafe {
            let _: () = msg_send![&*layer, removeFromSuperlayer];
        }
    }

    /// Device pixels per point.
    pub(crate) fn scale(&self) -> f32 {
        self.size.2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unchanged facts draw once the time the last frame asked to wake at
    /// comes, every tick while animating, and never once nothing will move.
    #[test]
    fn the_schedule_draws_when_the_surface_clock_wakes() {
        let mut schedule = Schedule::default();
        let mut log = Vec::new();
        let mut tick = |schedule: &mut Schedule<u32>, now: f64, wake_in: Option<f32>| {
            let tick = if schedule.wants(&0, now) {
                schedule.done(0, true, now, wake_in)
            } else {
                Tick::Clean
            };
            log.push(tick);
        };
        tick(&mut schedule, 0.0, Some(0.5)); // first frame; a timer in 0.5 s
        tick(&mut schedule, 0.25, Some(0.5)); // not yet
        tick(&mut schedule, 0.5, Some(0.0)); // due; now animating
        tick(&mut schedule, 0.51, Some(0.0)); // every tick while it moves
        tick(&mut schedule, 0.52, None); // settled
        tick(&mut schedule, 9.0, None); // still
        use Tick::*;
        assert_eq!(
            log,
            [Presented, Clean, Presented, Presented, Presented, Clean]
        );
    }

    /// The clock sleeps exactly when nothing is owed: an idle surface asks
    /// for nothing, a timer for a delayed wake, a spring for the next vsync.
    #[test]
    fn the_schedule_tells_the_clock_what_it_needs() {
        let mut schedule = Schedule::<u32>::default();
        schedule.done(0, true, 10.0, None);
        assert_eq!(schedule.demand(10.0), Demand::Idle);
        schedule.done(0, true, 10.0, Some(0.25));
        assert_eq!(schedule.demand(10.0), Demand::After(250));
        assert_eq!(
            schedule.demand(10.2499),
            Demand::After(1),
            "never a zero-length wait"
        );
        assert_eq!(schedule.demand(10.25), Demand::NextVsync, "due");
        schedule.done(0, true, 10.0, Some(0.0));
        assert_eq!(schedule.demand(10.0), Demand::NextVsync, "animating");
        schedule.done(0, false, 10.0, None);
        assert_eq!(
            schedule.demand(10.0),
            Demand::NextVsync,
            "a skipped present is owed"
        );
    }

    /// A hidden window draws nothing and asks for nothing, and owes one
    /// frame when it shows again, whatever changed meanwhile.
    #[test]
    fn a_hidden_surface_neither_draws_nor_ticks() {
        let mut schedule = Schedule::<u32>::default();
        schedule.done(0, true, 0.0, Some(0.0));
        schedule.set_visible(false);
        assert!(!schedule.wants(&1, 1.0), "changed, but hidden");
        assert_eq!(schedule.demand(1.0), Demand::Idle);
        schedule.set_visible(true);
        assert!(
            schedule.wants(&0, 2.0),
            "shown: a frame is owed even for the same facts"
        );
        assert_eq!(schedule.demand(2.0), Demand::NextVsync);
    }

    /// The surface follows the host's mode, and a matching one is left alone
    /// (changing pacing reconfigures the surface).
    #[test]
    fn the_present_path_follows_the_hosts_layer() {
        let direct = Pacing::default();
        let bound = pacing_for_host(direct, true).expect("the host asked for the transaction");
        assert!(bound.transaction);
        assert_eq!(bound.drawables, direct.drawables, "only the mode changes");
        assert!(pacing_for_host(bound, true).is_none());
        assert!(
            !pacing_for_host(bound, false)
                .expect("the host opted out")
                .transaction
        );
        assert!(pacing_for_host(direct, false).is_none());
    }

    /// An idle tick tells the host nothing happened and nothing is coming;
    /// only a drawn tick touches Core Animation.
    #[test]
    fn an_idle_tick_reports_no_mutation_and_no_vsync() {
        let idle = report(Tick::Clean, Demand::Idle);
        assert_eq!(
            (idle.drew, idle.next_vsync, idle.wake_in_ms),
            (false, false, 0)
        );
        let timed = report(Tick::Clean, Demand::After(40));
        assert_eq!(
            (timed.drew, timed.next_vsync, timed.wake_in_ms),
            (false, false, 40)
        );
        let drawn = report(Tick::Presented, Demand::Idle);
        assert_eq!(
            (drawn.drew, drawn.next_vsync),
            (true, true),
            "one more tick to see it settled"
        );
        let skipped = report(Tick::Skipped, Demand::NextVsync);
        assert_eq!((skipped.drew, skipped.next_vsync), (false, true));
    }

    /// Concurrent prewarm and window-attach callers share one gateway: the
    /// initializer runs once, the second caller waits for it, and both get the
    /// exact same instance.
    #[test]
    fn context_cell_joins_in_flight_prewarm_with_single_init() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        let cell = Arc::new(ContextCell::<Arc<usize>>::new());
        let init_calls = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(Barrier::new(2));
        let proceed = Arc::new(Barrier::new(2));

        let c1 = cell.clone();
        let calls1 = init_calls.clone();
        let entered1 = entered.clone();
        let proceed1 = proceed.clone();
        let worker = std::thread::spawn(move || {
            c1.get_or_init(|| -> Result<Arc<usize>, &'static str> {
                calls1.fetch_add(1, Ordering::SeqCst);
                entered1.wait();
                proceed1.wait();
                Ok(Arc::new(42))
            })
        });

        // Wait until worker is inside the initializer, then launch a waiter.
        entered.wait();
        let c2 = cell.clone();
        let calls2 = init_calls.clone();
        let waiter = std::thread::spawn(move || {
            c2.get_or_init(|| -> Result<Arc<usize>, &'static str> {
                calls2.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(99))
            })
        });

        // Let the worker finish; the waiter must receive the worker's Arc.
        std::thread::sleep(std::time::Duration::from_millis(20));
        proceed.wait();
        let from_worker = worker.join().unwrap().unwrap();
        let from_waiter = waiter.join().unwrap().unwrap();
        assert_eq!(init_calls.load(Ordering::SeqCst), 1);
        assert!(Arc::ptr_eq(&from_worker, &from_waiter));
        assert_eq!(*from_waiter, 42);
    }

    /// A failed or panicking prewarm rolls back to `Empty` so a later window
    /// request still flows through the single gateway without wedging.
    #[test]
    fn context_cell_recovers_from_failure_and_panic_and_release() {
        let cell = ContextCell::<usize>::new();
        assert_eq!(cell.get_or_init(|| Err("transient")), Err("transient"));

        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = cell.get_or_init(|| -> Result<usize, &'static str> {
                panic!("boom");
            });
        }));
        assert!(panicked.is_err());

        assert_eq!(cell.get_or_init(|| Ok::<usize, &'static str>(7)), Ok(7));
        assert_eq!(cell.get_or_init(|| Ok::<usize, &'static str>(8)), Ok(7));
        assert_eq!(cell.release(), Some(7));
        assert_eq!(cell.release(), None);
        assert_eq!(cell.get_or_init(|| Ok::<usize, &'static str>(9)), Ok(9));
    }
}
