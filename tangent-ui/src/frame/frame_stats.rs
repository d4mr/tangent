//! Frame-cadence instrumentation, on only with `TANGENT_FRAME_STATS=1` in
//! the environment (read once). The host drives one frame per vsync
//! (ui::DisplayLinkMac) through `frame::fire_window_frame`,
//! which observes the host tick here. Two outputs, both at `info`:
//! every gap longer than 1.75 refresh intervals is a dropped frame and is
//! logged as it happens (tick number, gap, the interval it was measured
//! against), and every 600 ticks a summary: ticks, dropped, p50/p99 gap.
//! The refresh interval is the previous batch's median gap (8ms until the
//! first batch), so the same build reads a 60Hz and a 120Hz panel correctly
//! and a coalesced backlog tick never poisons it.

use std::cell::RefCell;
use std::time::{Duration, Instant};

struct Stats {
    enabled: bool,
    ticks: u64,
    last: Option<Instant>,
    interval: Duration,
    gaps_ms: Vec<f32>,
    dropped: u32,
}

thread_local! {
    static STATS: RefCell<Stats> = RefCell::new(Stats {
        enabled: std::env::var_os("TANGENT_FRAME_STATS").is_some(),
        ticks: 0,
        last: None,
        interval: Duration::from_millis(8),
        gaps_ms: Vec::new(),
        dropped: 0,
    });
}

/// Whether `TANGENT_FRAME_STATS` is set (per-frame receipts elsewhere
/// gate on it too, so they cost nothing in a normal run).
pub(crate) fn enabled() -> bool {
    STATS.with(|stats| stats.borrow().enabled)
}

/// One HOST frame tick (overlay + underlay together).
pub(crate) fn observe_host_tick() {
    STATS.with(|stats| {
        let mut s = stats.borrow_mut();
        if !s.enabled {
            return;
        }
        s.ticks += 1;
        let tick = s.ticks;
        let now = Instant::now();
        let Some(last) = s.last.replace(now) else {
            return;
        };
        let gap = now - last;
        // A gap well beyond any refresh interval is an idle stretch (nothing
        // needed a frame) — ignore so the summary reflects
        // animation, not idle.
        if gap > Duration::from_millis(250) {
            return;
        }
        let gap_ms = gap.as_secs_f32() * 1000.0;
        s.gaps_ms.push(gap_ms);
        let interval_ms = s.interval.as_secs_f32() * 1000.0;
        if gap_ms > 1.75 * interval_ms {
            s.dropped += 1;
            log::info!(
                "frame-stats: dropped at tick {tick}: gap {gap_ms:.1}ms \
                 (interval {interval_ms:.1}ms)"
            );
        }
        if s.gaps_ms.len() >= 600 {
            let mut sorted = std::mem::take(&mut s.gaps_ms);
            sorted.sort_by(|a, b| a.total_cmp(b));
            let p = |q: f32| sorted[((sorted.len() - 1) as f32 * q) as usize];
            s.interval = Duration::from_secs_f32((p(0.5) / 1000.0).max(0.004));
            log::info!(
                "frame-stats: {} ticks, {} dropped, gap p50 {:.1}ms p99 {:.1}ms \
                 (interval {interval_ms:.1}ms)",
                sorted.len(),
                s.dropped,
                p(0.5),
                p(0.99)
            );
            s.dropped = 0;
        }
    });
}
