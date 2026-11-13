//! The paths climb out of fuzz/src/agent, which must exist for the OS to
//! resolve them; an inline `mod agent {}` in lib.rs names a directory that
//! does not.

#[path = "../../../src/agent/classify.rs"]
pub mod classify;
#[path = "../../../src/agent/endpoint.rs"]
pub mod endpoint;
#[path = "../../../src/agent/indicators.rs"]
pub mod indicators;
#[path = "../../../src/agent/pairing.rs"]
pub mod pairing;
#[path = "../../../src/agent/peer.rs"]
pub mod peer;
#[path = "../../../src/agent/scrub.rs"]
pub mod scrub;
#[path = "../../../src/agent/targets.rs"]
pub mod targets;
#[path = "../../../src/agent/wire.rs"]
pub mod wire;
