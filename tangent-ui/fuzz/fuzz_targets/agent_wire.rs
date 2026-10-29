//! Socket bytes in arbitrary chunks: framing and command parsing never
//! panic, never yield a frame over the cap, and every frame either parses
//! or produces a protocol error.
#![no_main]

use libfuzzer_sys::fuzz_target;
use tangent_ui_fuzz::agent::classify::{Scope, classify};
use tangent_ui_fuzz::agent::wire::{Decoder, MAX_INBOUND_FRAME, encode, parse_command};

fuzz_target!(|data: &[u8]| {
    let mut decoder = Decoder::new();
    // The first byte picks the read size, so frames split across reads.
    let (chunk, rest) = match data.split_first() {
        Some((c, rest)) => ((*c as usize % 64) + 1, rest),
        None => return,
    };
    for piece in rest.chunks(chunk) {
        let Ok(frames) = decoder.push(piece) else { return };
        for frame in frames {
            assert!(frame.len() <= MAX_INBOUND_FRAME);
            assert!(!frame.contains(&0));
            match parse_command(&frame) {
                Ok(command) => {
                    for scope in [Scope::Browser, Scope::Page] {
                        let _ = classify(&command.method, scope);
                    }
                }
                Err(error) => {
                    let out = encode(&serde_json::json!({"error": {"code": error.code, "message": error.message}}));
                    assert_eq!(out.iter().filter(|b| **b == 0).count(), 1);
                }
            }
        }
    }
});
