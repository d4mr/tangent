//! The clock the chrome's motion, holds and guards are timed with: the
//! standard one. In tests it can also be moved ahead, so a test waits out a
//! motion without sleeping through it.
//!
//! Time a test spends on its own still counts, as it does for the product.
//! Work that waits for another thread or a socket is not timed by this.

#[cfg(test)]
pub use ahead::{Instant, ahead, sleep};
#[cfg(not(test))]
pub use std::time::Instant;

#[cfg(test)]
mod ahead {
    use std::cell::Cell;
    use std::ops::{Add, Sub};
    use std::time::Duration;

    thread_local! {
        /// How far this test's clock is ahead of the standard one.
        static AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    pub fn ahead() -> Duration {
        AHEAD.get()
    }

    /// [`std::thread::sleep`] for this clock: `time` has passed on return.
    pub fn sleep(time: Duration) {
        AHEAD.set(AHEAD.get() + time);
    }

    /// What the chrome uses of [`std::time::Instant`]. Its own type, so one
    /// clock's time can't be compared with the other's.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub struct Instant(std::time::Instant);

    impl Instant {
        pub fn now() -> Self {
            Self(std::time::Instant::now() + ahead())
        }

        pub fn elapsed(&self) -> Duration {
            Self::now().duration_since(*self)
        }

        pub fn duration_since(&self, earlier: Self) -> Duration {
            self.0.duration_since(earlier.0)
        }

        pub fn saturating_duration_since(&self, earlier: Self) -> Duration {
            self.0.saturating_duration_since(earlier.0)
        }

        pub fn checked_sub(&self, time: Duration) -> Option<Self> {
            self.0.checked_sub(time).map(Self)
        }
    }

    impl Add<Duration> for Instant {
        type Output = Self;
        fn add(self, time: Duration) -> Self {
            Self(self.0 + time)
        }
    }

    impl Sub<Duration> for Instant {
        type Output = Self;
        fn sub(self, time: Duration) -> Self {
            Self(self.0 - time)
        }
    }

    impl Sub for Instant {
        type Output = Duration;
        fn sub(self, earlier: Self) -> Duration {
            self.duration_since(earlier)
        }
    }

    #[test]
    fn sleeping_moves_this_threads_clock_and_takes_no_time() {
        let (real, clock) = (std::time::Instant::now(), Instant::now());
        let host = crate::frame::host_now();
        sleep(Duration::from_secs(3600));
        assert!(clock.elapsed() >= Duration::from_secs(3600));
        assert!(
            crate::frame::host_now() - host >= 3600.0,
            "the host clock follows"
        );
        assert!(real.elapsed() < Duration::from_secs(600));
        std::thread::spawn(|| assert_eq!(ahead(), Duration::ZERO))
            .join()
            .unwrap();
    }
}
