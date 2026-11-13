//! The window's underlay: a paint-only surface with the full-window frame fill
//! and the island plate with its elevation, behind the page compositor, no
//! input, no text, no accessibility. Compiled only
//! with the `secant-underlay` feature and used only when
//! `TANGENT_SECANT_UNDERLAY=1` is set at launch; otherwise the GPUI underlay
//! is attached exactly as before.
//!
//! Exactness. Every input is one [`UnderlayFacts`] capture plus the shared
//! resolved theme, turned into an [`UnderlayPaint`] by the same theme calls
//! the GPUI render makes. The paints reproduce GPUI's pixels with the Secant
//! capabilities added for the port: GPUI's Oklab gradient
//! (`Interpolation::Gpui`), undithered; GPUI's shadow falloff
//! (`Falloff::Gpui`) shown under the plate as GPUI shows it; GPUI's colour
//! conversion (`Paint::hsla`); and GPUI's midpoint snapping. The parity gate
//! is `underlay_parity_tests.rs`.
//!
//! Timing. [`super::fire_window_frame`] runs the overlay first (its render
//! Timing. [`super::fire_window_frame`] runs the overlay first (its tick writes
//! the shared theme and runs the clocks), then ticks this surface with facts
//! captured after it, on the same host tick: the underlay shows the same theme
//! and recede the overlay drew. It draws only when the facts changed or a
//! previous present was skipped.

use std::ffi::c_void;
use std::ptr::NonNull;

use gpui::Hsla;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSRect, NSSize};
use secant::gpu::{GpuContext, Surface};
use secant::prelude::*;

use super::underlay::{UnderlayFacts, UnderlayPaint};
use crate::theme::FrameSlice;

/// Whether this launch asked for the Secant underlay.
pub(crate) fn requested() -> bool {
    std::env::var("TANGENT_SECANT_UNDERLAY").is_ok_and(|value| value == "1")
}

/// A GPUI colour as a Secant paint, converted with GPUI's own arithmetic.
fn paint(color: Hsla) -> Paint {
    Paint::hsla(color.h, color.s, color.l, color.a)
}

fn slice_fill(slice: &FrameSlice) -> Fill {
    match *slice {
        FrameSlice::Solid(color) => paint(color).into(),
        FrameSlice::Gradient([(color0, p0), (color1, p1)]) => Gradient::linear(180.0)
            .interpolation(Interpolation::Gpui)
            .undithered()
            .stop(p0, paint(color0))
            .stop(p1, paint(color1))
            .into(),
    }
}

/// The underlay as a Secant tree. Mirrors `UnderlayFrame::render`: a
/// full-size stack; the frame fill as a pinned column of bands, each growing
/// by its weight from a zero basis; the plate pinned at its rect.
pub(crate) fn element(paint_spec: &UnderlayPaint) -> El {
    let mut root = stack().fill_width().fill_height();
    if !paint_spec.frame.is_empty() {
        root = root.child(column().inset(0.0).children(paint_spec.frame.iter().map(|(slice, weight)| {
            el().fill_width().grow_by(*weight).shrink(1.0).basis(0.0).fill(slice_fill(slice))
        })));
    }
    if let Some(plate) = &paint_spec.plate {
        // GPUI rounds every authored length to device pixels before layout
        // (`to_taffy`), each on its own: the plate's left, top, width and
        // height, not its far edges. Secant lays out unrounded, so the
        // rounding is done here.
        let length = |value: f32| secant::pixel::round_half_toward_zero(value * paint_spec.scale) / paint_spec.scale;
        let (x, y, width, height) = plate.rect;
        root = root.child(
            el().left(length(x))
                .top(length(y))
                .size(length(width), length(height))
                .radius(plate.radius)
                .fill(paint(plate.color))
                .shadows(plate.shadows.iter().map(|shadow| {
                    // GPUI's blur_radius is the deviation; Secant's blur is
                    // twice it. GPUI paints the shadow under the element too.
                    Shadow::drop(shadow.offset.1, shadow.blur * 2.0)
                        .x(shadow.offset.0)
                        .spread(shadow.spread)
                        .paint(paint(shadow.color))
                        .falloff(Falloff::Gpui)
                        .show_under()
                })),
        );
    }
    root
}

fn root(cx: &mut Cx) -> El {
    element(&cx.read::<UnderlayPaint>())
}

/// A Secant `Ui` holding the underlay tree, for the host bridge and the
/// parity harness alike.
pub(crate) fn new_ui() -> Ui {
    // The theme only resolves roles; every paint here is a raw colour.
    Ui::new(ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark }, root)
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

/// What the tick decided, for the frame-sequence tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    /// Nothing it paints changed and nothing is owed.
    Clean,
    /// Drawn and presented.
    Presented,
    /// Drawn, but the surface skipped the present: owed on the next tick.
    Skipped,
}

/// The dirty edge, independent of any surface: which facts were last put
/// on screen, and whether a present is owed. The same rule as the GPUI
/// underlay's: draw when the capture differs from the last one presented or
/// the last present was skipped; commit the capture only once presented.
#[derive(Default)]
pub(crate) struct Schedule {
    shown: Option<UnderlayFacts>,
    owed: bool,
}

impl Schedule {
    pub(crate) fn wants(&self, facts: &UnderlayFacts) -> bool {
        self.owed || self.shown.as_ref() != Some(facts)
    }

    pub(crate) fn done(&mut self, facts: UnderlayFacts, presented: bool) -> Tick {
        self.owed = !presented;
        if presented {
            self.shown = Some(facts);
            Tick::Presented
        } else {
            Tick::Skipped
        }
    }

    /// The surface's size changed: what is on screen is stale.
    pub(crate) fn invalidate(&mut self) {
        self.owed = true;
    }
}

/// One window's Secant underlay: its own `CAMetalLayer` on the host's
/// underlay view, a surface on the process's Secant device, and the tree.
pub(crate) struct SecantUnderlay {
    ui: Ui,
    schedule: Schedule,
    size: (f64, f64, f32),
    // Fields drop in order: the surface before the layer it draws into.
    surface: Surface,
    layer: Retained<AnyObject>,
}

fn pixels(points: f64, scale: f32) -> u32 {
    (points * scale as f64).round().max(1.0) as u32
}

impl SecantUnderlay {
    /// Put a transparent `CAMetalLayer` on `view` (the host's underlay view,
    /// sorted below the page compositor) and a Secant surface on it. The host
    /// keeps only the last sublayer of this view after the attach and sets
    /// `presentsWithTransaction` on it, so this layer must be the one added
    /// last.
    ///
    /// # Safety
    /// `view` must be the live host NSView; it outlives this underlay (the
    /// window's destroy drops it first).
    pub(crate) unsafe fn attach(view: NonNull<c_void>, width: f64, height: f64, scale: f32) -> Result<Self, String> {
        let view = view.as_ptr().cast::<AnyObject>();
        // Safety: `view` is a live NSView per the caller; these are plain
        // NSView/CALayer property calls on the main thread.
        let layer = unsafe {
            let _: () = msg_send![view, setWantsLayer: true];
            let host_layer: *mut AnyObject = msg_send![view, layer];
            if host_layer.is_null() {
                return Err("the underlay view has no layer".to_string());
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
        Ok(Self { ui: new_ui(), schedule: Schedule::default(), size: (width, height, scale), surface, layer })
    }

    /// Device pixels per point of this surface.
    pub(crate) fn scale(&self) -> f32 {
        self.size.2
    }

    /// The host resized the window or moved it to another display.
    pub(crate) fn set_size_and_scale(&mut self, width: f64, height: f64, scale: f32) {
        if self.size == (width, height, scale) {
            return;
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
        self.schedule.invalidate();
    }

    /// One host tick, after the overlay's frame: draw if the facts changed
    /// or a present is owed.
    pub(crate) fn tick(&mut self, facts: UnderlayFacts, paint_spec: UnderlayPaint) -> Tick {
        if !self.schedule.wants(&facts) {
            return Tick::Clean;
        }
        let (width, height, scale) = self.size;
        self.ui.provide(paint_spec);
        // Nothing here moves on Secant's clock: every motion arrives as facts.
        let scene = self.ui.frame(width as f32, height as f32, 0.0);
        let presented = self.surface.present(scene, scale);
        self.schedule.done(facts, presented)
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::WindowState;
    use crate::theme::Theme;

    fn facts(recede: f32) -> UnderlayFacts {
        let mut state = WindowState::new(1280.0, 800.0, std::ptr::null_mut(), None, None);
        state.peek_recede = recede;
        UnderlayFacts::capture(&state, &Theme::default_dark())
    }

    /// A frame sequence through the dirty edge: the first frame draws, a
    /// still frame does not, a changed frame does, a skipped present is
    /// retried on the next tick even with unchanged facts (and only commits
    /// once presented), and a resize owes a redraw of unchanged facts.
    #[test]
    fn the_schedule_draws_exactly_the_frames_that_need_it() {
        let mut schedule = Schedule::default();
        let mut log = Vec::new();
        let mut tick = |schedule: &mut Schedule, facts: UnderlayFacts, presents: bool| {
            let tick = if schedule.wants(&facts) { schedule.done(facts, presents) } else { Tick::Clean };
            log.push(tick);
        };
        tick(&mut schedule, facts(0.0), true); // first frame
        tick(&mut schedule, facts(0.0), true); // still
        tick(&mut schedule, facts(0.5), false); // changed, present skipped
        tick(&mut schedule, facts(0.5), true); // owed: retried
        tick(&mut schedule, facts(0.5), true); // still
        schedule.invalidate(); // resized
        tick(&mut schedule, facts(0.5), true); // owed: redrawn
        tick(&mut schedule, facts(1.0), false); // skipped ...
        tick(&mut schedule, facts(0.5), true); // ... back to what was shown: still owed
        tick(&mut schedule, facts(0.5), true);
        use Tick::*;
        assert_eq!(log, [Presented, Clean, Skipped, Presented, Clean, Presented, Skipped, Presented, Clean]);
    }
}
