//! [`Spring`]: retargeting carries velocity, stalls are capped, Reduce
//! Motion lands at once, and a spring comes exactly to rest.

use super::anim::{LAYOUT_SPRING, Spring, SpringConfig};
use std::time::{Duration, Instant};

/// Step `spring` at 120Hz from `start` for `frames`, returning every value.
fn run(spring: &mut Spring, start: Instant, frames: u32, config: SpringConfig) -> Vec<f32> {
    (1..=frames)
        .map(|frame| {
            spring.step(start + Duration::from_micros(8_333 * u64::from(frame)), config, false);
            spring.value()
        })
        .collect()
}

#[test]
fn a_retargeted_spring_turns_around_from_where_it_is() {
    let start = Instant::now();
    let mut spring = Spring::at(0.0);
    spring.set_target(100.0);
    let out = run(&mut spring, start, 6, LAYOUT_SPRING);
    let (before, last) = (out[4], out[5]);
    assert!(last > before && last < 100.0, "mid-flight at {last}");
    // Reversed: it keeps travelling the way it was going for a moment, then
    // comes back. A restart would move toward 0 at once.
    spring.set_target(0.0);
    spring.step(start + Duration::from_micros(8_333 * 7), LAYOUT_SPRING, false);
    assert!(spring.value() > last, "the reversal dropped the spring's velocity");
}

#[test]
fn a_stalled_frame_does_not_fling_the_spring() {
    let start = Instant::now();
    let mut spring = Spring::at(0.0);
    spring.set_target(100.0);
    spring.step(start, LAYOUT_SPRING, false);
    spring.step(start + Duration::from_secs(10), LAYOUT_SPRING, false);
    assert!(spring.value() < 100.0, "ten seconds integrated at once: {}", spring.value());
}

#[test]
fn reduce_motion_lands_on_the_target_at_once() {
    let mut spring = Spring::at(0.0);
    spring.set_target(100.0);
    assert!(!spring.step(Instant::now(), LAYOUT_SPRING, true));
    assert_eq!(spring.value(), 100.0);
    assert!(spring.is_at_rest());
}

#[test]
fn a_spring_comes_exactly_to_rest_and_critical_damping_never_overshoots() {
    let start = Instant::now();
    let critical = SpringConfig::new(0.3, 1.0);
    let mut spring = Spring::at(0.0);
    spring.set_target(100.0);
    let out = run(&mut spring, start, 120, critical);
    assert!(out.iter().all(|value| *value <= 100.0), "overshot: {out:?}");
    assert!(spring.is_at_rest(), "still moving after a second: {}", spring.value());
    assert_eq!(spring.value(), 100.0);
}

#[test]
fn a_kicked_spring_overshoots_its_rest_and_settles_back() {
    let start = Instant::now();
    let pop = SpringConfig {
        rest: 0.002,
        ..SpringConfig::new(0.3, 0.4)
    };
    let mut spring = Spring::at(1.0);
    spring.kick(2.4);
    let out = run(&mut spring, start, 240, pop);
    assert!(out.iter().any(|value| *value > 1.05), "the kick never showed: {out:?}");
    assert!(out.iter().any(|value| *value < 1.0), "no settle back through rest");
    assert_eq!(spring.value(), 1.0);
}
