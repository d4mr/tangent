//! Arbitrary JSON through every event and result policy: the scrubber never
//! panics, and scrubbing is idempotent (a second pass changes nothing, so
//! nothing the first pass forwarded is still credential-shaped).
#![no_main]

use libfuzzer_sys::fuzz_target;
use tangent_ui_fuzz::agent::scrub::{EVENTS, RESULTS, Scrubber};

fuzz_target!(|data: &[u8]| {
    let Some((pick, json)) = data.split_first() else { return };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(json) else { return };
    let (method, is_event) = if *pick & 1 == 0 {
        (EVENTS[*pick as usize % EVENTS.len()].0, true)
    } else {
        (RESULTS[*pick as usize % RESULTS.len()].0, false)
    };
    let once = if is_event {
        match Scrubber::new().event(method, value) {
            Some(v) => v,
            None => return,
        }
    } else {
        Scrubber::new().result(method, value)
    };
    let twice = if is_event {
        Scrubber::new().event(method, once.clone()).expect("a forwarded event forwards again")
    } else {
        Scrubber::new().result(method, once.clone())
    };
    assert_eq!(once, twice, "{method}");
});
