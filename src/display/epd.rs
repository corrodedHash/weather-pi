// Compiled on every target for lint coverage; only used as the backend on arm.
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]
use crate::{
    delay::UnixDelay,
    display::{Display, RefreshMode},
    effects::color_map_display::make_color_map_display,
};
use core::convert::Infallible;
use embedded_graphics::{pixelcolor::BinaryColor, prelude::DrawTarget};
use epd_waveshare::{epd2in13_v2::Display2in13, prelude::RefreshLut, prelude::WaveshareDisplay};
use rppal::{
    gpio::{Gpio, InputPin, OutputPin},
    spi::{SimpleHalSpiDevice, Spi},
};

pub struct MyDisplay {
    bus: SimpleHalSpiDevice,
    epd: epd_waveshare::epd2in13_v2::Epd2in13<
        SimpleHalSpiDevice,
        InputPin,
        OutputPin,
        OutputPin,
        UnixDelay,
    >,
    display: Display2in13,
}

impl Default for MyDisplay {
    fn default() -> Self {
        let gpio = Gpio::new().expect("Could not open GPIO");
        let busy_in = gpio.get(21).expect("Missing GPIO 21").into_input();
        let dc = gpio.get(16).expect("Missing GPIO 16").into_output_low();
        let rst = gpio.get(20).expect("Missing GPIO 20").into_output_low();

        Self::new(rppal::spi::Bus::Spi0, busy_in, dc, rst)
    }
}

impl MyDisplay {
    pub fn new(spi_bus: rppal::spi::Bus, busy_in: InputPin, dc: OutputPin, rst: OutputPin) -> Self {
        let spi = Spi::new(
            spi_bus,
            rppal::spi::SlaveSelect::Ss0,
            10_000_000,
            rppal::spi::Mode::Mode0,
        )
        .expect("Failed to initialize SPI");

        let mut spi_hal = SimpleHalSpiDevice::new(spi);
        // Setup EPD
        let mut delay = UnixDelay {};
        let epd = epd_waveshare::epd2in13_v2::Epd2in13::new(
            &mut spi_hal,
            busy_in,
            dc,
            rst,
            &mut delay,
            None,
        )
        .expect("Failed to initialize EPD");
        let mut display = Display2in13::default();
        display.set_rotation(epd_waveshare::prelude::DisplayRotation::Rotate270);
        Self {
            bus: spi_hal,
            epd,
            display,
        }
    }
}

impl Display for MyDisplay {
    fn set_refresh(&mut self, mode: RefreshMode) {
        let mut delay = UnixDelay {};
        let lut = match mode {
            RefreshMode::Full => RefreshLut::Full,
            RefreshMode::Quick => RefreshLut::Quick,
        };

        self.epd
            .set_refresh(&mut self.bus, &mut delay, lut)
            .expect("Failed to set EPD refresh mode");
    }

    fn target(&mut self) -> impl DrawTarget<Color = BinaryColor, Error = Infallible> {
        let color_map = |x| match x {
            BinaryColor::On => epd_waveshare::color::Color::Black,
            BinaryColor::Off => epd_waveshare::color::Color::White,
        };
        make_color_map_display(&mut self.display, color_map)
    }

    fn present(&mut self) {
        let mut delay = UnixDelay {};

        self.epd
            .update_and_display_frame(&mut self.bus, self.display.buffer(), &mut delay)
            .expect("Failed to update EPD frame");
    }
}
