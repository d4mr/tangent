//! what a page load costs the chrome, measured on the production
//! [`BrowserFrame`] in a GPUI test window.
//!
//! `cargo test --release --lib render_cost -- --ignored --nocapture` prints
//! the numbers. It is ignored by default because it times real work: the
//! count of renders a push arms is asserted elsewhere
//! (`a_host_push_costs_one_render`).

use super::test_window::{self, mount};
use super::*;
use crate::state::Png;
use gpui::{TestAppContext, VisualTestContext};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TABS: usize = 40;
/// The host frame clock.
const TICK: Duration = Duration::from_micros(8_333);

fn favicon() -> Png {
    Arc::new(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../tangent-chromium/branding/theme/default_200_percent/tangent/product_logo_16.png"
        ))
        .to_vec(),
    ))
}

/// A window with [`TABS`] tabs, each with a favicon and a title long enough
/// to elide, the first four pinned and the middle one active.
fn seed(state: &mut WindowState) {
    let favicon = favicon();
    state.tabs = (0..TABS)
        .map(|n| crate::state::Tab {
            title: format!("Tab {n} - a page title long enough to elide"),
            url: format!("https://site-{n}.example/path/to/page"),
            favicon_png: Some(favicon.clone()),
            is_pinned: n < 4,
            ..test_window::tab(n)
        })
        .collect();
    state.active_tab_id = Some(state.tabs[TABS / 2].key.clone());
    state.url_text = state.tabs[TABS / 2].url.clone();
}

/// One host tick that found a pending repaint. Returns the CPU time spent.
fn render(cx: &mut VisualTestContext) -> Duration {
    let started = Instant::now();
    test_window::tick(cx);
    started.elapsed()
}

/// The host pushes a page load sees, in order: start loading, the committed
/// URL and title, the favicon, stop loading.
fn page_load_push(state: &mut WindowState, step: usize) {
    let active = TABS / 2;
    let tab = &mut state.tabs[active];
    match step % 4 {
        0 => tab.is_loading = true,
        1 => tab.title = format!("Loaded page {step}"),
        2 => tab.url = format!("https://site.example/{step}"),
        _ => tab.is_loading = false,
    }
}

struct Run {
    renders: usize,
    cpu: Duration,
}

/// A 2 s page load at one host push every 50 ms, ticked at 120 Hz until the
/// latch settles. `tail` is how many accepted frames one push arms.
fn page_load(cx: &mut VisualTestContext, state: &Rc<RefCell<WindowState>>, tail: u8) -> Run {
    const PUSHES: usize = 40;
    const PUSH_EVERY: usize = 6; // ticks: 6 * 8.3 ms = 50 ms
    let mut pending: u8 = 0;
    let mut run = Run {
        renders: 0,
        cpu: Duration::ZERO,
    };
    let mut tick = 0;
    loop {
        let pushing = tick < PUSHES * PUSH_EVERY;
        if pushing && tick % PUSH_EVERY == 0 {
            page_load_push(&mut state.borrow_mut(), tick / PUSH_EVERY);
            pending = pending.max(tail);
        }
        if pending > 0 {
            run.cpu += render(cx);
            run.renders += 1;
            pending -= 1;
        } else if !pushing {
            break;
        }
        tick += 1;
    }
    run
}

#[gpui::test]
#[ignore = "timing harness; run with --ignored --nocapture"]
fn render_cost_of_a_page_load(cx: &mut TestAppContext) {
    let (cx, state) = mount(cx, seed);
    // Warm the text, image and layout caches the way a live window has them.
    for _ in 0..30 {
        render(cx);
    }
    let mut samples: Vec<Duration> = (0..200).map(|_| render(cx)).collect();
    samples.sort();
    let p50 = samples[samples.len() / 2];
    let p99 = samples[samples.len() * 99 / 100];

    let before = page_load(cx, &state, 64);
    let after = page_load(cx, &state, 1);
    let wall = TICK * (40 * 6) as u32;
    println!("render-cost: {TABS} tabs, one render p50 {p50:?} p99 {p99:?}");
    for (name, run) in [("64-frame tail", &before), ("one render per push", &after)] {
        println!(
            "render-cost: 2 s page load, {name}: {} renders, {:?} chrome CPU ({:.1}% of a core)",
            run.renders,
            run.cpu,
            100.0 * run.cpu.as_secs_f64() / wall.as_secs_f64(),
        );
    }
}
