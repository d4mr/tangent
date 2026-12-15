//! Opt-in TANGENT_TRACE_PRESENT records consumed by scripts/scroll-frames.py.
use secant::gpu::Surface;
use std::time::Instant;

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {
    fn CACurrentMediaTime() -> f64;
}

pub(super) fn present(layer: *const objc2::runtime::AnyObject, surface: &Surface, start: Instant) {
    let timing = surface.timing();
    let cpu = start.elapsed().as_micros();
    // Safety: the argument-free Core Animation clock shares Metal's time base.
    let sent = unsafe { CACurrentMediaTime() };
    let completed = surface.take_presented();
    eprintln!("Tangent present layer={layer:p} frame={} cpu_us={cpu} acquire_us={} gpu_us={} sent={sent:.6} shown={completed:?}",
        timing.frame, timing.acquire.as_micros(), timing.gpu.unwrap_or_default().as_micros());
}

pub(in crate::frame) fn sidebar(ui: &secant::Ui, visit: u64) {
    let key = format!("{}-{visit}", secant_kit::chrome::SIDEBAR_BODY);
    if let Some(scroll) = ui.scroll_state(&key) {
        let times = ui.frame_times();
        eprintln!("Tangent sidebar offset={} max={} view_us={} layout_us={} paint_us={}",
            scroll.offset, scroll.max, times.view.as_micros(), times.layout.as_micros(), times.paint.as_micros());
    }
}
