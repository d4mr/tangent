//! Client for the Tangent Sync Protocol. The specification is docs/sync-protocol.md, and
//! section numbers in this crate refer to it.
//!
//! The crate has no browser, window or network code. A host supplies a [`Transport`], keeps the
//! [`Session`] in the platform's secret store, reports local changes with [`Engine::edit`], and
//! applies what arrives from [`Engine::arrived`].

// The helpers in tests/common call this crate by its name.
#[cfg(test)]
extern crate self as tangent_sync;

pub mod account;
pub mod cookies;
pub mod crypto;
pub mod engine;
pub mod history;
mod join;
pub mod live;
pub mod record;
pub mod tree;
#[cfg(test)]
mod vectors;
pub mod wire;

pub use account::{Account, Device, Proofs, Session};
pub use cookies::{Cookie, Jar};
pub use engine::{Choice, Deletes, Engine, Progress, Question};
pub use history::{Difference, History};
pub use join::shown;
pub use live::{Host, Live};
pub use record::{Contents, Key, new_id, visit_deleted};
pub use wire::{Error, Transport};
