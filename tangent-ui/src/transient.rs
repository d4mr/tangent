//! Time-bounded transient UI state — the structural fix for the
//! stuck-transient-flag bug family.
//!
//! The pattern that bit twice (37315f5's hover sheet, then the
//! `dl_hover_gone` window-drag tombstone): transient state stored as a bare
//! `bool`/`Option<Instant>` where SET rides an event that always arrives
//! (hover-true, gesture start) and CLEAR depends on an event that sometimes
//! doesn't (hover-false skipped by a teleporting pointer, a pump that never
//! ran). The flag latches, and whatever predicate reads it lies for the rest
//! of the session.
//!
//! [`Transient<T>`] makes that staleness unrepresentable: the value is
//! stored WITH its arm [`Instant`] and a per-field TTL, and every read goes
//! through [`Transient::get`]/[`Transient::is_live`], which return nothing
//! once the TTL has elapsed. There is no way to read a stale value — a
//! missed clear is bounded by construction, not by discipline.
//!
//! Usage rules (see the "Transient UI state" idiom in docs/idioms.md):
//! - The TTL bounds the GONE/tombstone side only. An actively-maintained
//!   state (a hover the pointer is still inside) must be re-armed on every
//!   pump tick that can prove it true — expiry is the dead-maintainer
//!   backstop, never the mechanism that ends a live state.
//! - Hover tombstones and grace windows sit in the 220–400ms range;
//!   anything longer needs a written justification at the field.

use std::time::{Duration, Instant};

/// A value that can only be read while fresh: `Option<(T, Instant)>` plus a
/// TTL fixed at construction. [`Transient::arm`] stamps "now",
/// [`Transient::get`] returns the value only while `elapsed < ttl`.
pub(crate) struct Transient<T> {
    slot: Option<(T, Instant)>,
    ttl: Duration,
}

impl<T> Transient<T> {
    /// A dark (unarmed) transient with the field's constant TTL.
    pub(crate) const fn new(ttl: Duration) -> Self {
        Transient { slot: None, ttl }
    }

    /// Store `value` stamped at "now". Re-arming an already-live transient
    /// resets its clock — this is how pump ticks keep an actively-maintained
    /// state alive.
    pub(crate) fn arm(&mut self, value: T) {
        self.arm_at(value, Instant::now());
    }

    fn arm_at(&mut self, value: T, at: Instant) {
        self.slot = Some((value, at));
    }

    /// Drop the value (the happy-path clear event arrived).
    pub(crate) fn clear(&mut self) {
        self.slot = None;
    }

    /// The value, iff it is still within its TTL. A `Transient` armed with a
    /// zero TTL is never readable (`elapsed >= 0` always holds).
    pub(crate) fn get(&self) -> Option<&T> {
        self.slot
            .as_ref()
            .filter(|(_, at)| at.elapsed() < self.ttl)
            .map(|(value, _)| value)
    }

    /// Whether a live (unexpired) value is present — the predicate form of
    /// [`Transient::get`].
    pub(crate) fn is_live(&self) -> bool {
        self.get().is_some()
    }

    /// Drain the slot iff it holds an EXPIRED value, returning it — for
    /// pumps that want to observe expiry (and free the payload) without ever
    /// being able to observe the stale value as live. Returns `None` while
    /// the value is still live or the slot is already empty.
    pub(crate) fn take_expired(&mut self) -> Option<T> {
        match &self.slot {
            Some((_, at)) if at.elapsed() >= self.ttl => {
                self.slot.take().map(|(value, _)| value)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TTL: Duration = Duration::from_millis(250);

    /// An `Instant` already older than `TTL` — expiry without sleeping.
    fn long_ago() -> Instant {
        Instant::now() - (TTL + TTL)
    }

    #[test]
    fn unarmed_reads_dark() {
        let t: Transient<u32> = Transient::new(TTL);
        assert_eq!(t.get(), None);
        assert!(!t.is_live());
    }

    #[test]
    fn armed_reads_live_until_ttl_then_dark() {
        let mut t: Transient<u32> = Transient::new(TTL);
        t.arm(7);
        assert_eq!(t.get(), Some(&7));
        assert!(t.is_live());
        // Structural expiry: the same slot armed in the past is unreadable —
        // no pump, no clear, no discipline involved.
        t.arm_at(7, long_ago());
        assert_eq!(t.get(), None);
        assert!(!t.is_live());
    }

    #[test]
    fn rearm_resets_the_clock() {
        let mut t: Transient<&'static str> = Transient::new(TTL);
        t.arm_at("stale", long_ago());
        assert!(!t.is_live());
        // A fresh arm on an expired slot revives it with a new stamp.
        t.arm("fresh");
        assert_eq!(t.get(), Some(&"fresh"));
        assert!(t.is_live());
    }

    #[test]
    fn clear_goes_dark_immediately() {
        let mut t: Transient<u32> = Transient::new(TTL);
        t.arm(1);
        assert!(t.is_live());
        t.clear();
        assert_eq!(t.get(), None);
        assert!(t.take_expired().is_none(), "clear leaves nothing to drain");
    }

    #[test]
    fn zero_ttl_is_never_readable() {
        let mut t: Transient<u32> = Transient::new(Duration::ZERO);
        t.arm(9);
        assert_eq!(t.get(), None);
        assert!(!t.is_live());
        // ... but the expired payload is still observable exactly once.
        assert_eq!(t.take_expired(), Some(9));
        assert_eq!(t.take_expired(), None);
    }

    #[test]
    fn take_expired_only_drains_expired() {
        let mut t: Transient<u32> = Transient::new(TTL);
        t.arm(3);
        assert_eq!(t.take_expired(), None, "live values are not drainable");
        assert!(t.is_live(), "a failed drain leaves the value in place");
        t.arm_at(3, long_ago());
        assert_eq!(t.take_expired(), Some(3));
        assert_eq!(t.take_expired(), None, "drain is one-shot");
    }
}
