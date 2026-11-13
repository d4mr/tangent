//! What every Secant surface of a window shares (underlay and overlay):
//! the process's one Secant device, the theme's colours as Secant paints, the
//! dirty edge a surface draws on, and a `CAMetalLayer` on a host view with a
//! Secant surface on it.

use std::ffi::c_void;
use std::ptr::NonNull;

use gpui::Hsla;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSRect, NSSize};
use secant::gpu::{GpuContext, Surface};
use secant::prelude::Paint;

/// A theme colour as a Secant paint, converted with [`crate::ui_types`]' own
/// arithmetic.
pub(crate) fn paint(color: Hsla) -> Paint {
    Paint::hsla(color.h, color.s, color.l, color.a)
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

/// The dirty edge, independent of any surface: which facts were last put on
/// screen, and whether a present is owed: draw when the capture differs from
/// the last one presented or the last present was skipped; commit the capture
/// only once presented.
pub(crate) struct Schedule<F> {
    shown: Option<F>,
    owed: bool,
}

impl<F> Default for Schedule<F> {
    fn default() -> Self {
        Self { shown: None, owed: false }
    }
}

impl<F: PartialEq> Schedule<F> {
    pub(crate) fn wants(&self, facts: &F) -> bool {
        self.owed || self.shown.as_ref() != Some(facts)
    }

    pub(crate) fn done(&mut self, facts: F, presented: bool) -> Tick {
        self.owed = !presented;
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

    /// Present one frame of `ui` at the layer's size. Returns whether the
    /// surface presented it.
    pub(crate) fn present(&mut self, ui: &mut secant::Ui) -> bool {
        let (width, height, scale) = self.size;
        // Nothing here moves on Secant's clock: every motion arrives as facts.
        let scene = ui.frame(width as f32, height as f32, 0.0);
        self.surface.present(scene, scale)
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

    /// The `CALayer` itself, to tell it from its siblings.
    #[cfg(feature = "secant-overlay")]
    pub(crate) fn layer(&self) -> &AnyObject {
        &self.layer
    }
}
