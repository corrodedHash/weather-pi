//! Time abstraction injected into apps so their loops can be tested.

use std::time::Duration;

use jiff::ZonedDateTime;

/// Source of the current time and sleeping.
pub trait Clock {
    /// Returns the current time in the system time zone.
    fn now(&self) -> ZonedDateTime;

    /// Sleeps for `duration`.
    fn sleep(&self, duration: Duration);
}

/// Real system clock backed by `jiff::ZonedDateTime::now` and `std::thread::sleep`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> ZonedDateTime {
        ZonedDateTime::now()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
