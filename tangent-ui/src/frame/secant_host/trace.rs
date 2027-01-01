//! Opt-in TANGENT_TRACE_PRESENT records. `Tangent present` lines are read by
//! scripts/scroll-frames.py, `TangentFrame` lines (one per host tick, with
//! what it cost) by scripts/frame-table.py.
use secant::gpu::{Drawn, Surface};
use std::cell::RefCell;
use std::fmt::Write;
use std::time::{Duration, Instant};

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
    let stats = surface.stats();
    eprintln!(
        "TrayGpu layers={} passes={} chains={} uploads={} canvas={}",
        stats.layers, stats.passes, stats.chains, stats.image_uploads, stats.canvas
    );
    eprintln!(
        "Tangent present layer={layer:p} frame={} cpu_us={cpu} acquire_us={} gpu_us={} sent={sent:.6} shown={completed:?}",
        timing.frame,
        timing.acquire.as_micros(),
        timing.gpu.unwrap_or_default().as_micros()
    );
}

/// One host tick, and the input frames since the one before.
#[derive(Default)]
struct Frame {
    parts: Vec<(&'static str, Duration)>,
    input: (u32, Duration, Duration),
    surfaces: String,
}

thread_local! {
    static ON: bool = std::env::var_os("TANGENT_TRACE_PRESENT").is_some();
    static FRAME: RefCell<Frame> = RefCell::default();
}

/// Time the GPU too. TANGENT_TRACE_PRESENT=cpu leaves that out, to show what
/// the measurement itself costs.
pub(super) fn gpu() -> bool {
    on() && std::env::var("TANGENT_TRACE_PRESENT").as_deref() != Ok("cpu")
}

pub(in crate::frame) fn on() -> bool {
    ON.with(|on| *on)
}

/// Run `work`, a named part of the host tick, and add its time to the record.
pub(in crate::frame) fn part<T>(name: &'static str, work: impl FnOnce() -> T) -> T {
    if !on() {
        return work();
    }
    let started = Instant::now();
    let done = work();
    FRAME.with_borrow_mut(|frame| frame.parts.push((name, started.elapsed())));
    done
}

/// Run `work`, the frame an input settles in before the host's next tick.
pub(in crate::frame) fn input<T>(work: impl FnOnce() -> T) -> T {
    if !on() {
        return work();
    }
    let started = Instant::now();
    let done = work();
    let spent = started.elapsed();
    FRAME.with_borrow_mut(|frame| {
        frame.input.0 += 1;
        frame.input.1 += spent;
        frame.input.2 = frame.input.2.max(spent);
    });
    done
}

/// What one surface's present cost, and how much of its tree ran again.
pub(super) fn surface(
    name: &str,
    surface: &Surface,
    before: secant::Stats,
    ui: &secant::Ui,
    total: Duration,
) {
    let (timing, stats, times, now) = (
        surface.timing(),
        surface.stats(),
        ui.frame_times(),
        ui.stats(),
    );
    let (width, height) = surface.size();
    let stats = if surface.drawn() == Drawn::Nothing {
        Default::default()
    } else {
        stats
    };
    FRAME.with_borrow_mut(|frame| {
        let _ = write!(
            frame.surfaces,
            " {name}[total={} view={} layout={} paint={} acquire={} encode={} submit={} gpu={} drawn={:.4} passes={} chains={} layers={} canvas={} draws={} uploads={} builds={} memo={} reused={} built={} kept={} measures={} shapes={}]",
            total.as_micros(), times.view.as_micros(), times.layout.as_micros(), times.paint.as_micros(),
            timing.acquire.as_micros(), timing.encode.as_micros(), timing.submit.as_micros(),
            timing.gpu.unwrap_or_default().as_micros(),
            stats.pixels as f64 / (width as f64 * height as f64),
            stats.passes, stats.chains, stats.layers, stats.canvas as u8, stats.draw_calls, stats.image_uploads,
            now.builds - before.builds, now.memo_runs - before.memo_runs, now.memo_reuses - before.memo_reuses, now.nodes_built - before.nodes_built,
            now.nodes_kept - before.nodes_kept, now.measures - before.measures, now.shapes - before.shapes,
        );
    });
}

/// Run one window's host tick and record it.
pub(in crate::frame) fn tick(
    window: usize,
    work: impl FnOnce() -> super::super::SurfaceReport,
) -> super::super::SurfaceReport {
    if !on() {
        return work();
    }
    // Safety: the argument-free Core Animation clock.
    let at = unsafe { CACurrentMediaTime() };
    let started = Instant::now();
    FRAME.with_borrow_mut(|frame| {
        frame.parts.clear();
        frame.surfaces.clear();
    });
    let report = work();
    FRAME.with_borrow_mut(|frame| {
        let mut line = format!(
            "TangentFrame win={window:x} t={at:.6} work={} next={} wake={} inputs={} input={} input_max={}",
            started.elapsed().as_micros(), report.next_vsync as u8, report.wake_in_ms,
            frame.input.0, frame.input.1.as_micros(), frame.input.2.as_micros(),
        );
        frame.input = Default::default();
        for (name, spent) in &frame.parts {
            let _ = write!(line, " {name}={}", spent.as_micros());
        }
        line.push_str(&frame.surfaces);
        eprintln!("{line}");
    });
    report
}

pub(in crate::frame) fn sidebar(ui: &secant::Ui, visit: u64) {
    use secant::scene::Prim;
    let mut alpha = vec![1.0];
    let mut mask = 0.0_f32;
    let mut rows = Vec::new();
    for p in &ui.scene().prims {
        match p {
            Prim::Layer(l) => {
                if let Some(m) = l.mask {
                    mask = mask.max(m.strength);
                }
                alpha.push(alpha.last().unwrap() * l.opacity);
            }
            Prim::EndLayer => {
                alpha.pop();
            }
            Prim::Text(t) if t.shaped.shown.starts_with("Tray-") && t.origin[0] < 300. => {
                rows.push((t.xf.apply(t.origin)[1], t.color[3] * alpha.last().unwrap()));
            }
            _ => {}
        }
    }
    let times = ui.frame_times();
    eprintln!(
        "TrayPaint time={:.6} panel={} mask={mask:.4} view={} layout={} paint={} rows={rows:?}",
        ui.now(),
        ui.rect_of_key("sidebar-hover-panel").is_some(),
        times.view.as_micros(),
        times.layout.as_micros(),
        times.paint.as_micros()
    );
    let key = format!("{}-{visit}", secant_kit::chrome::SIDEBAR_BODY);
    if let Some(scroll) = ui.scroll_state(&key) {
        let times = ui.frame_times();
        eprintln!(
            "Tangent sidebar offset={} max={} view_us={} layout_us={} paint_us={}",
            scroll.offset,
            scroll.max,
            times.view.as_micros(),
            times.layout.as_micros(),
            times.paint.as_micros()
        );
    }
}
