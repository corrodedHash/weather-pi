//! In-memory display used by unit tests.
//!
//! Rendering code is generic over `DrawTarget`, so tests can draw into a
//! [`MockDisplay`] without touching the EPD, SDL, or a window.

use core::convert::Infallible;

use embedded_graphics::{
    Pixel,
    pixelcolor::BinaryColor,
    prelude::{Dimensions, DrawTarget},
    primitives::Rectangle,
};

use crate::display::{Display, RefreshMode};

/// An in-memory binary display with present/refresh bookkeeping.
#[derive(Debug)]
pub struct MockDisplay {
    width: u32,
    height: u32,
    pixels: Vec<BinaryColor>,
    refresh: RefreshMode,
    presents: usize,
}

impl MockDisplay {
    /// Creates a blank display of the given pixel dimensions.
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![BinaryColor::Off; (width * height) as usize],
            refresh: RefreshMode::Full,
            presents: 0,
        }
    }

    /// Returns the pixel at `(x, y)` if it is inside the display.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<BinaryColor> {
        if x >= self.width || y >= self.height {
            return None;
        }
        Some(self.pixels[(y * self.width + x) as usize])
    }

    /// Number of pixels currently turned on.
    #[must_use]
    pub fn lit_pixels(&self) -> usize {
        self.pixels
            .iter()
            .filter(|pixel| **pixel == BinaryColor::On)
            .count()
    }

    /// Refresh mode last passed to [`Display::set_refresh`].
    #[must_use]
    pub const fn refresh(&self) -> RefreshMode {
        self.refresh
    }

    /// Number of times [`Display::present`] was called.
    #[must_use]
    pub const fn presents(&self) -> usize {
        self.presents
    }

    fn set_pixel(&mut self, x: i32, y: i32, color: BinaryColor) {
        if x < 0 || y < 0 {
            return;
        }
        let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else {
            return;
        };
        if let Some(index) = y
            .checked_mul(self.width)
            .and_then(|row| row.checked_add(x))
            .and_then(|index| usize::try_from(index).ok())
            && index < self.pixels.len()
        {
            self.pixels[index] = color;
        }
    }
}

impl DrawTarget for MockDisplay {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(point, color) in pixels {
            self.set_pixel(point.x, point.y, color);
        }
        Ok(())
    }
}

impl Dimensions for MockDisplay {
    fn bounding_box(&self) -> Rectangle {
        Rectangle::new(
            embedded_graphics::prelude::Point::zero(),
            embedded_graphics::prelude::Size::new(self.width, self.height),
        )
    }
}

/// Draw target returned by [`MockDisplay`] while implementing [`Display`].
///
/// Drawing through the target mutates the same pixels as drawing directly.
pub struct MockTarget<'a> {
    display: &'a mut MockDisplay,
}

impl DrawTarget for MockTarget<'_> {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        self.display.draw_iter(pixels)
    }
}

impl Dimensions for MockTarget<'_> {
    fn bounding_box(&self) -> Rectangle {
        self.display.bounding_box()
    }
}

impl Display for MockDisplay {
    fn set_refresh(&mut self, mode: RefreshMode) {
        self.refresh = mode;
    }

    fn target(&mut self) -> impl DrawTarget<Color = BinaryColor, Error = Infallible> {
        MockTarget { display: self }
    }

    fn present(&mut self) {
        self.presents += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::MockDisplay;
    use crate::display::{Display, RefreshMode};
    use embedded_graphics::{pixelcolor::BinaryColor, prelude::DrawTarget};

    #[test]
    fn display_trait_tracks_refresh_frames_and_pixels() {
        let mut display = MockDisplay::new(2, 2);
        display.set_refresh(RefreshMode::Quick);
        {
            let mut target = display.target();
            target.clear(BinaryColor::On).unwrap();
        }
        display.present();

        assert_eq!(display.refresh(), RefreshMode::Quick);
        assert_eq!(display.presents(), 1);
        assert_eq!(display.pixel(0, 0), Some(BinaryColor::On));
        assert_eq!(display.pixel(2, 0), None);
        assert_eq!(display.lit_pixels(), 4);
    }
}
