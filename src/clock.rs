//! Time abstraction injected into apps so their loops can be tested.

use std::time::Duration;

use chrono::{DateTime, FixedOffset, Local};

/// Source of the current time and sleeping.
pub trait Clock {
    /// Returns the current local time as a fixed-offset timestamp.
    fn now(&self) -> DateTime<FixedOffset>;

    /// Sleeps for `duration`.
    fn sleep(&self, duration: Duration);
}

/// Real system clock backended by `chrono::Local` and `std::thread::sleep`.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<FixedOffset> {
        Local::now().fixed_offset()
    }

    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
