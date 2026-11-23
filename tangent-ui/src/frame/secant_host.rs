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

/// One band of the frame fill, as GPUI paints it: its Oklab gradient
/// (`Interpolation::Gpui`), undithered.
pub(crate) fn slice_fill(slice: &crate::theme::FrameSlice) -> secant::prelude::Fill {
    use secant::prelude::{Gradient, Interpolation};
    match *slice {
        crate::theme::FrameSlice::Solid(color) => paint(color).into(),
        crate::theme::FrameSlice::Gradient([(color0, p0), (color1, p1)]) => Gradient::linear(180.0)
            .interpolation(Interpolation::Gpui)
            .undithered()
            .stop(p0, paint(color0))
            .stop(p1, paint(color1))
            .into(),
    }
}

thread_local! {
    /// One device for every Secant surface in the process (the GPUI side
    /// keeps its own; wgpu 29 and 30 cannot share one).
    static CONTEXT: std::cell::RefCell<Option<GpuContext>> = const { std::cell::RefCell::new(None) };
}

fn context() -> Result<GpuContext, String> {
    CONTEXT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(context) = slot.as_ref() {
            return Ok(context.clone());
        }
        let context = GpuContext::new()?;
        *slot = Some(context.clone());
        Ok(context)
    })
}

/// One frame of `ui` at `width` x `height` points and `now` on the host
/// clock: the frame every surface presents. Secant is embed-first, so the
/// host's time is the only clock its springs, fades and timers run on.
pub(crate) fn host_frame(ui: &mut secant::Ui, width: f64, height: f64, now: f64) -> &secant::scene::Scene {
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
        Self { shown: None, owed: false, wake_at: None, hidden: false }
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
    pub(crate) fn wants(&self, facts: &F, now: f64) -> bool {
        !self.hidden && (self.owed || self.shown.as_ref() != Some(facts) || self.wake_at.is_some_and(|at| now >= at))
    }

    /// `wake_in`: the surface's [`secant::Ui::wake_in`] after this frame,
    /// seconds from `now`.
    pub(crate) fn done(&mut self, facts: F, presented: bool, now: f64, wake_in: Option<f32>) -> Tick {
        self.owed = !presented;
        self.wake_at = wake_in.map(|wait| now + wait as f64);
        if presented {
            self.shown = Some(facts);
            Tick::Presented
        } else {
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
    (pacing.transaction != with_transaction).then_some(Pacing { transaction: with_transaction, ..pacing })
}

fn pixels(points: f64, scale: f32) -> u32 {
    (points * scale as f64).round().max(1.0) as u32
}

/// A transparent `CAMetalLayer` added on top of a host view's layer, and a
/// Secant surface on it.
pub(crate) struct HostLayer {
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
    pub(crate) unsafe fn attach(view: NonNull<c_void>, width: f64, height: f64, scale: f32) -> Result<Self, String> {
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
            let _: () = msg_send![host_layer, addSublayer: &*layer];
            layer
        };
        let context = context()?;
        // Safety: a valid CAMetalLayer, retained by `self` for as long as
        // the surface lives (declared after it, so dropped after it).
        let surface = unsafe {
            Surface::from_core_animation_layer_in(
                &context,
                Retained::as_ptr(&layer).cast_mut().cast(),
                pixels(width, scale),
                pixels(height, scale),
            )
        }?;
        Ok(Self { size: (width, height, scale), surface, layer })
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
        self.surface.resize(pixels(width, scale), pixels(height, scale));
        true
    }

    /// Present one frame of `ui` at the layer's size, at `now` on the host
    /// clock ([`super::host_now`]). Returns whether the surface presented it.
    pub(crate) fn present(&mut self, ui: &mut secant::Ui, now: f64) -> bool {
        self.follow_host_present_mode();
        let (width, height, scale) = self.size;
        let scene = host_frame(ui, width, height, now);
        self.surface.present(scene, scale)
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

    /// Present as `sibling`, another layer on the host's view, does. The
    /// overlay attaches after the host set the mode on the layers it found.
    pub(crate) fn present_like(&self, sibling: &AnyObject) {
        // Safety: both are live CALayers; the property is read only from a
        // CAMetalLayer, and written on this layer, which is one.
        unsafe {
            let metal: bool = msg_send![sibling, isKindOfClass: class!(CAMetalLayer)];
            if metal {
                let with_transaction: bool = msg_send![sibling, presentsWithTransaction];
                let _: () = msg_send![&*self.layer, setPresentsWithTransaction: with_transaction];
            }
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

    /// Forget a host texture and its hold on the `IOSurface`.
    pub(crate) fn remove_texture(&mut self, texture: &secant::prelude::ExternalTexture) {
        self.surface.remove_texture(texture);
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

    /// The `CALayer` itself, to tell it from its siblings.
    pub(crate) fn layer(&self) -> &AnyObject {
        &self.layer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The surface's own clock owes frames too: unchanged facts draw once
    /// the time the last frame asked to wake at comes, every tick while it
    /// asks for none (animating), and never once nothing will move.
    #[test]
    fn the_schedule_draws_when_the_surface_clock_wakes() {
        let mut schedule = Schedule::default();
        let mut log = Vec::new();
        let mut tick = |schedule: &mut Schedule<u32>, now: f64, wake_in: Option<f32>| {
            let tick = if schedule.wants(&0, now) { schedule.done(0, true, now, wake_in) } else { Tick::Clean };
            log.push(tick);
        };
        tick(&mut schedule, 0.0, Some(0.5)); // first frame; a timer in 0.5 s
        tick(&mut schedule, 0.25, Some(0.5)); // not yet
        tick(&mut schedule, 0.5, Some(0.0)); // due; now animating
        tick(&mut schedule, 0.51, Some(0.0)); // every tick while it moves
        tick(&mut schedule, 0.52, None); // settled
        tick(&mut schedule, 9.0, None); // still
        use Tick::*;
        assert_eq!(log, [Presented, Clean, Presented, Presented, Presented, Clean]);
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
        assert_eq!(schedule.demand(10.2499), Demand::After(1), "never a zero-length wait");
        assert_eq!(schedule.demand(10.25), Demand::NextVsync, "due");
        schedule.done(0, true, 10.0, Some(0.0));
        assert_eq!(schedule.demand(10.0), Demand::NextVsync, "animating");
        schedule.done(0, false, 10.0, None);
        assert_eq!(schedule.demand(10.0), Demand::NextVsync, "a skipped present is owed");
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
        assert!(schedule.wants(&0, 2.0), "shown: a frame is owed even for the same facts");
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
        assert!(!pacing_for_host(bound, false).expect("the host opted out").transaction);
        assert!(pacing_for_host(direct, false).is_none());
    }

    /// An idle tick tells the host nothing happened and nothing is coming;
    /// only a drawn tick touches Core Animation.
    #[test]
    fn an_idle_tick_reports_no_mutation_and_no_vsync() {
        let idle = report(Tick::Clean, Demand::Idle);
        assert_eq!((idle.drew, idle.next_vsync, idle.wake_in_ms), (false, false, 0));
        let timed = report(Tick::Clean, Demand::After(40));
        assert_eq!((timed.drew, timed.next_vsync, timed.wake_in_ms), (false, false, 40));
        let drawn = report(Tick::Presented, Demand::Idle);
        assert_eq!((drawn.drew, drawn.next_vsync), (true, true), "one more tick to see it settled");
        let skipped = report(Tick::Skipped, Demand::NextVsync);
        assert_eq!((skipped.drew, skipped.next_vsync), (false, true));
    }
}
