use core::convert::Infallible;

use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics_simulator::{
    BinaryColorTheme, OutputSettingsBuilder, SimulatorDisplay, Window,
};

use crate::{
    display::{Display, RefreshMode},
    effects::noop_display::NoopDisplay,
};

pub struct MyDisplay {
    window: Window,
    display: SimulatorDisplay<BinaryColor>,
}

impl Default for MyDisplay {
    fn default() -> Self {
        Self::new()
    }
}

impl MyDisplay {
    pub fn new() -> Self {
        let settings = OutputSettingsBuilder::new()
            .theme(BinaryColorTheme::OledBlue)
            .build();
        let window = Window::new("weather-pi", &settings);
        let display =
            SimulatorDisplay::<BinaryColor>::new(embedded_graphics::prelude::Size::new(250, 122));

        Self { window, display }
    }
}

impl Display for MyDisplay {
    fn set_refresh(&mut self, _mode: RefreshMode) {}

    fn target(
        &mut self,
    ) -> impl embedded_graphics::prelude::DrawTarget<Color = BinaryColor, Error = Infallible> {
        NoopDisplay::new(&mut self.display)
    }

    fn present(&mut self) {
        self.window.update(&self.display);
    }
}
