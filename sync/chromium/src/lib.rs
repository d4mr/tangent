//! Connects a Chromium browser to the Tangent Sync Protocol.

pub mod archived;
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

pub use bridge::{Bridge, Committed, Entity, Updates, cache_guid};
pub use proto::{Field, Message};
pub use types::Type;

/// What this build calls itself. After an update the browser is given again what the build before
/// may not have been able to use, and the account is read again unless that build took everything
/// from it in the same way. Two Nightly builds have the same version, so packaging also gives each
/// its build number.
pub fn build() -> String {
    named(include_str!("../../../TANGENT_VERSION").trim(), option_env!("TANGENT_BUILD_NUMBER"))
}

fn named(version: &str, number: Option<&str>) -> String {
    number.map_or_else(|| version.into(), |number| format!("{version}+{number}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_builds_of_one_version_are_different_builds() {
        assert_ne!(
            super::named("0.2.0", Some("202612181358")),
            super::named("0.2.0", Some("202612181359"))
        );
        assert_ne!(
            super::named("0.2.0", Some("202612181358")),
            super::named("0.3.0", Some("202612181358"))
        );
        // A build that nobody packaged is named as before.
        assert_eq!(super::named("0.2.0", None), "0.2.0");
    }
}
