//! Connects a Chromium browser to the Tangent Sync Protocol.

pub mod bridge;
pub mod connection;
mod items;
pub mod observed;
mod own;
pub mod position;
mod proto;
pub mod settings;
pub mod tabs;
pub mod types;

pub use bridge::{Bridge, Committed, Entity, Given, Updates, cache_guid};
pub use proto::{Field, Message};
pub use types::Type;
