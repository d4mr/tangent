//! The agent endpoint: external agents drive Tangent over CDP.
//!
//! Rust owns every fact the endpoint adds (pairings, live client sessions,
//! which tabs each session attached) and every decision about hostile socket
//! input. C++ only reaches Chromium: it attaches a `DevToolsAgentHostClient`,
//! dispatches what Rust forwards, and reports what Chromium sends back.
//!
//! The modules that parse or rewrite hostile input (`wire`, `classify`,
//! `scrub`) depend on nothing but `std` and `serde_json` and refer to each
//! other through `super::`, so the fuzz crate (`tangent-ui/fuzz`) compiles
//! them by path without building the browser chrome.

pub mod bridge;
pub mod classify;
pub mod endpoint;
pub mod indicators;
pub mod pairing;
pub mod peer;
pub mod scrub;
pub mod server;
pub mod targets;
pub mod wire;

#[cfg(test)]
pub(crate) mod protocol;
