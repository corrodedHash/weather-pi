//! Display abstraction used by the apps.
//!
//! Apps interact with a [`Display`] instead of the concrete EPD or simulator
//! types. This keeps the hardware boundary small and lets tests inject an
//! in-memory implementation.

use core::convert::Infallible;

use embedded_graphics::{pixelcolor::BinaryColor, prelude::DrawTarget};

pub mod epd;

#[cfg(test)]
pub mod test_support;

#[cfg(all(target_arch = "x86_64", feature = "simulator"))]
pub mod sim;

/// E-ink refresh strategy requested by an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshMode {
    /// Full refresh, clearing ghosting.
    Full,
    /// Fast partial refresh.
    Quick,
}

/// A drawable, presentable display.
///
/// A frame is drawn into [`Display::target`], then published with
/// [`Display::present`]. Callers must drop the target before calling
/// `present`.
pub trait Display {
    /// Selects the refresh mode used by the next [`Display::present`].
    fn set_refresh(&mut self, mode: RefreshMode);

    /// Returns the draw target for the current frame buffer.
    fn target(&mut self) -> impl DrawTarget<Color = BinaryColor, Error = Infallible>;

    /// Publishes the current frame buffer to the display.
    fn present(&mut self);
}

#[cfg(target_arch = "arm")]
pub use epd::MyDisplay;

#[cfg(all(target_arch = "x86_64", feature = "simulator"))]
pub use sim::MyDisplay;
