//! A Secant-rendered surface inside the Chromium-owned chrome view.
//!
//! This is a probe, not product UI: it answers whether Secant can draw into
//! a view it does not own, on the host's clock, beside GPUI. It is compiled
//! only with the `secant-probe` feature and does nothing unless
//! `TANGENT_SECANT=1` is set at launch.
//!
//! It adds its own transparent `CAMetalLayer` above GPUI's in the host view
//! and draws one card into it on each host frame tick. It takes no input.
//! The layer is added on a later tick, never during window creation: the
//! host prunes all but the last sublayer once, right after creation, to drop
//! wgpu's probe layer, and a layer added then would displace GPUI's.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::Instant;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSRect, NSSize};
use secant::gpu::Surface;
use secant::prelude::*;

/// Host ticks to wait before attaching, so the host's one-time layer pruning
/// has run.
const ATTACH_AFTER_TICKS: u32 = 30;

struct Probe {
    ui: Ui,
    surface: Surface,
    layer: Retained<AnyObject>,
    size: (f64, f64, f32),
    last: Instant,
    presented: bool,
    ticks: u32,
    captured: bool,
}

enum Slot {
    Waiting(u32),
    Live(Box<Probe>),
    /// Attaching failed once; do not retry every frame.
    Failed,
}

thread_local! {
    static PROBES: RefCell<HashMap<usize, Slot>> = RefCell::new(HashMap::new());
}

fn enabled() -> bool {
    std::env::var("TANGENT_SECANT").is_ok_and(|value| value == "1")
}

#[derive(Clone, Default)]
struct Facts {
    width: u32,
    height: u32,
    scale: f32,
}

fn card(cx: &mut Cx) -> El {
    let facts = cx.read::<Facts>();
    column().fill_width().fill_height().justify(Justify::End).align(Align::Center).padding(28.0).child(
        row()
            .label("Secant probe")
            .fill(Tok::Raised)
            .border(1.0, Tok::Border)
            .radius(14.0)
            .padding_xy(16.0, 11.0)
            .gap(11.0)
            .align(Align::Center)
            .child(el().size(10.0, 10.0).radius(5.0).fill(Tok::Accent))
            .child(text("Drawn by Secant").weight(650.0))
            .child(
                text(format!(
                    "inside the Chromium-owned view · {}×{} at {}x",
                    facts.width, facts.height, facts.scale
                ))
                .ink(Ink::Quiet),
            ),
    )
}

/// Attach a transparent Metal layer above GPUI's in the host view.
///
/// # Safety
/// `ns_view` must be the live host NSView.
unsafe fn attach(ns_view: NonNull<c_void>, width: f64, height: f64, scale: f32) -> Result<Probe, String> {
    let view = ns_view.as_ptr().cast::<AnyObject>();
    // Safety: `view` is a live NSView per the caller; these are plain
    // CALayer property accessors.
    let layer = unsafe {
        let host_layer: *mut AnyObject = msg_send![view, layer];
        if host_layer.is_null() {
            return Err("the host view has no layer".to_string());
        }
        let layer: Retained<AnyObject> = msg_send![class!(CAMetalLayer), new];
        let bounds: NSRect = msg_send![host_layer, bounds];
        let _: () = msg_send![&*layer, setOpaque: false];
        let _: () = msg_send![&*layer, setFrame: bounds];
        let _: () = msg_send![&*layer, setContentsScale: scale as f64];
        // The control run: attach everything but keep the layer hidden, so a
        // capture shows the window exactly as it is without Secant.
        if std::env::var("TANGENT_SECANT_CONTROL").is_ok_and(|value| value == "1") {
            let _: () = msg_send![&*layer, setHidden: true];
        }
        let _: () = msg_send![host_layer, addSublayer: &*layer];
        layer
    };
    let pixels = |points: f64| (points * scale as f64).round().max(1.0) as u32;
    // Safety: the layer is a valid CAMetalLayer, retained by the probe for
    // as long as the surface lives (fields drop in declaration order: the
    // surface before the layer).
    let surface = unsafe {
        Surface::from_core_animation_layer(Retained::as_ptr(&layer).cast_mut().cast(), pixels(width), pixels(height))
    }?;
    let theme = ThemeSpec { seed: Seed::new(0.26, 0.7, 265.0), appearance: Appearance::Dark };
    Ok(Probe {
        ui: Ui::new(theme, card),
        surface,
        layer,
        size: (0.0, 0.0, 0.0),
        last: Instant::now(),
        presented: false,
        ticks: 0,
        captured: false,
    })
}

impl Probe {
    fn tick(&mut self, ns_view: NonNull<c_void>, width: f64, height: f64, scale: f32) {
        let pixels = |points: f64| (points * scale as f64).round().max(1.0) as u32;
        let resized = self.size != (width, height, scale);
        if resized {
            self.size = (width, height, scale);
            let view = ns_view.as_ptr().cast::<AnyObject>();
            // Safety: the host view is live for the duration of a frame tick.
            unsafe {
                let host_layer: *mut AnyObject = msg_send![view, layer];
                if !host_layer.is_null() {
                    let bounds: NSRect = msg_send![host_layer, bounds];
                    let _: () = msg_send![&*self.layer, setFrame: bounds];
                }
                let _: () = msg_send![&*self.layer, setContentsScale: scale as f64];
                let _: () = msg_send![
                    &*self.layer,
                    setDrawableSize: NSSize::new(pixels(width) as f64, pixels(height) as f64)
                ];
            }
            self.surface.resize(pixels(width), pixels(height));
            self.ui.provide(Facts { width: width as u32, height: height as u32, scale });
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f32().min(0.1);
        self.last = now;
        // Draw only when something changed: a still card costs nothing.
        if resized || !self.presented || self.ui.animating() {
            let scene = self.ui.frame(width as f32, height as f32, dt);
            self.presented = self.surface.present(scene, scale);
        }
        self.ticks += 1;
        if !self.captured && self.ticks == 360 {
            self.captured = true;
            if let Ok(path) = std::env::var("TANGENT_SECANT_CAPTURE") {
                match capture_window(ns_view, &path) {
                    Ok((w, h)) => log::info!("secant probe: captured the window ({w}x{h}) to {path}"),
                    Err(problem) => log::error!("secant probe: capture failed: {problem}"),
                }
                let tree = self.ui.tree_json();
                let _ = std::fs::write(format!("{path}.tree.json"), tree.to_string());
            }
        }
    }
}

/// Drive the probe for one host frame. No-op unless enabled.
pub(crate) fn tick(ns_view: NonNull<c_void>, width: f64, height: f64, scale: f32) {
    if !enabled() || width < 1.0 || height < 1.0 {
        return;
    }
    PROBES.with(|probes| {
        // A re-entrant tick (nested run loop) skips rather than double-borrow.
        let Ok(mut probes) = probes.try_borrow_mut() else { return };
        let slot = probes.entry(ns_view.as_ptr() as usize).or_insert(Slot::Waiting(0));
        match slot {
            Slot::Waiting(ticks) if *ticks < ATTACH_AFTER_TICKS => *ticks += 1,
            Slot::Waiting(_) => {
                // Safety: the host passes its live NSView on every frame tick.
                *slot = match unsafe { attach(ns_view, width, height, scale) } {
                    Ok(probe) => {
                        log::info!("secant probe: attached a Secant surface to the chrome view");
                        Slot::Live(Box::new(probe))
                    }
                    Err(problem) => {
                        log::error!("secant probe: could not attach: {problem}");
                        Slot::Failed
                    }
                };
            }
            Slot::Live(probe) => probe.tick(ns_view, width, height, scale),
            Slot::Failed => {}
        }
    });
}

/// The window is going away: drop the surface and take the layer out while
/// the view is still alive.
pub(crate) fn remove(ns_view: NonNull<c_void>) {
    PROBES.with(|probes| {
        let Ok(mut probes) = probes.try_borrow_mut() else { return };
        if let Some(Slot::Live(probe)) = probes.remove(&(ns_view.as_ptr() as usize)) {
            let Probe { surface, layer, .. } = *probe;
            drop(surface);
            // Safety: a retained CALayer; removing it from its superlayer is
            // always valid.
            unsafe {
                let _: () = msg_send![&*layer, removeFromSuperlayer];
            }
        }
    });
}

/// Save what the window shows to a PNG. A process may capture its own
/// windows without the screen-recording permission.
fn capture_window(ns_view: NonNull<c_void>, path: &str) -> Result<(u32, u32), String> {
    type Capture = unsafe extern "C" fn(NSRect, u32, u32, u32) -> *mut c_void;
    unsafe extern "C" {
        fn CGImageGetWidth(image: *mut c_void) -> usize;
        fn CGImageGetHeight(image: *mut c_void) -> usize;
        fn CGImageGetBytesPerRow(image: *mut c_void) -> usize;
        fn CGImageGetDataProvider(image: *mut c_void) -> *mut c_void;
        fn CGDataProviderCopyData(provider: *mut c_void) -> *mut c_void;
        fn CFDataGetBytePtr(data: *mut c_void) -> *const u8;
        fn CFDataGetLength(data: *mut c_void) -> isize;
        fn CFRelease(object: *const c_void);
    }
    // Safety: plain CoreGraphics calls on objects created and released here;
    // the view is live for the duration of a frame tick.
    unsafe {
        // The SDK marks this unavailable in favor of ScreenCaptureKit, which
        // needs a permission; look it up at run time.
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"CGWindowListCreateImage".as_ptr());
        if symbol.is_null() {
            return Err("CGWindowListCreateImage is gone from this system".to_string());
        }
        let capture: Capture = std::mem::transmute(symbol);
        let view = ns_view.as_ptr().cast::<AnyObject>();
        let window: *mut AnyObject = msg_send![view, window];
        if window.is_null() {
            return Err("the chrome view is not in a window".to_string());
        }
        let number: isize = msg_send![window, windowNumber];
        // A null rect means "the window's own bounds"; option 8 = including
        // this window only; image option 1 = ignore the window frame shadow.
        let null_rect = NSRect::new(
            objc2_foundation::NSPoint::new(f64::INFINITY, f64::INFINITY),
            NSSize::new(0.0, 0.0),
        );
        let image = capture(null_rect, 1 << 3, number as u32, 1);
        if image.is_null() {
            return Err("the window could not be captured".to_string());
        }
        let (width, height, stride) =
            (CGImageGetWidth(image), CGImageGetHeight(image), CGImageGetBytesPerRow(image));
        let data = CGDataProviderCopyData(CGImageGetDataProvider(image));
        if data.is_null() {
            CFRelease(image);
            return Err("the captured image has no pixel data".to_string());
        }
        let bytes = std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for row in 0..height {
            // Window captures are BGRA.
            for pixel in bytes[row * stride..row * stride + width * 4].chunks_exact(4) {
                rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
            }
        }
        CFRelease(data);
        CFRelease(image);
        let image = secant::gpu::Image { width: width as u32, height: height as u32, rgba };
        image.write_png(path)?;
        Ok((width as u32, height as u32))
    }
}
