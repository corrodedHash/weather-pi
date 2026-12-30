use std::{convert::Infallible, sync::mpsc::Receiver};

use embedded_graphics::{draw_target::DrawTarget, pixelcolor::BinaryColor};

use crate::{
    apps::{AppConfig, AppError},
    display::{Display, RefreshMode},
};

/// Command sent to the counter app by an optional integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterCommand {
    /// Increment the displayed count.
    Increment,
}

/// Source of commands for the counter app.
#[derive(Debug, Clone, Copy)]
pub enum CommandSource<'a> {
    /// Commands arrive through an integration channel.
    Channel(&'a Receiver<CounterCommand>),
    /// No integration is enabled; render the initial value and stay idle.
    Disabled,
}

/// Configuration for the counter app (`counter.toml`).
#[derive(Debug, Default, serde_derive::Deserialize, PartialEq, Eq)]
pub struct CounterConfig {
    /// Value shown before any increment commands arrive.
    #[serde(default)]
    pub initial_count: u64,
}

impl CounterConfig {
    /// Desktop simulator defaults so `mise run sim` works without `/etc`.
    #[cfg(any(all(target_arch = "x86_64", feature = "simulator"), test))]
    #[must_use]
    pub const fn simulator_default() -> Self {
        Self { initial_count: 0 }
    }
}

impl AppConfig for CounterConfig {
    #[cfg(all(target_arch = "x86_64", feature = "simulator"))]
    fn simulator_default() -> Self {
        Self::simulator_default()
    }

    fn validate(&self) -> Result<(), AppError> {
        Ok(())
    }
}

/// In-memory counter state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CounterState {
    count: u64,
}

impl CounterState {
    /// Creates a counter starting at `count`.
    #[must_use]
    pub const fn new(count: u64) -> Self {
        Self { count }
    }

    /// Returns the current count.
    #[must_use]
    pub const fn count(self) -> u64 {
        self.count
    }

    /// Increments the counter without overflowing and returns the new value.
    pub const fn increment(&mut self) -> u64 {
        self.count = self.count.saturating_add(1);
        self.count
    }
}

/// Renders the current count onto any draw target.
pub fn render_count<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    count: u64,
) -> Result<(), AppError> {
    target.clear(BinaryColor::Off)?;
    let font = u8g2_fonts::FontRenderer::new::<u8g2_fonts::fonts::u8g2_font_fub25_tr>();
    let text = count.to_string();
    let text_position = target.bounding_box().center();
    font.render_aligned(
        text.as_str(),
        text_position,
        u8g2_fonts::types::VerticalPosition::Center,
        u8g2_fonts::types::HorizontalAlignment::Center,
        u8g2_fonts::types::FontColor::Transparent(BinaryColor::On),
        target,
    )?;
    Ok(())
}

/// Renders and presents one counter frame.
pub fn render_frame<D: Display>(display: &mut D, count: u64) -> Result<(), AppError> {
    {
        let mut target = display.target();
        render_count(&mut target, count)?;
    }
    display.present();
    Ok(())
}

/// Runs the counter forever, incrementing on each incoming command.
///
/// Count changes are reported through `report` so the caller can publish them
/// without the app depending on any external integration.
pub fn run<D: Display, F: FnMut(u64)>(
    display: &mut D,
    config: &CounterConfig,
    commands: CommandSource<'_>,
    mut report: F,
) -> Result<(), AppError> {
    config.validate()?;
    let mut state = CounterState::new(config.initial_count);
    display.set_refresh(RefreshMode::Full);
    render_frame(display, state.count())?;
    report(state.count());

    loop {
        let command = match commands {
            CommandSource::Channel(receiver) => receiver.recv()?,
            CommandSource::Disabled => wait_forever(),
        };
        match command {
            CounterCommand::Increment => {
                let count = state.increment();
                display.set_refresh(RefreshMode::Quick);
                render_frame(display, count)?;
                report(count);
            }
        }
    }
}

fn wait_forever() -> ! {
    loop {
        std::thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::{
        CommandSource, CounterCommand, CounterConfig, CounterState, render_count, render_frame, run,
    };
    use crate::{
        apps::AppConfig,
        display::{RefreshMode, test_support::MockDisplay},
    };

    #[test]
    fn sample_config_parses() {
        let config = config::Config::builder()
            .add_source(config::File::from_str(
                include_str!("../../assets/counter.toml"),
                config::FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<CounterConfig>()
            .unwrap();

        assert_eq!(config.initial_count, 0);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn simulator_default_is_usable() {
        let config = CounterConfig::simulator_default();
        assert_eq!(config.initial_count, 0);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn state_increments_and_saturates() {
        let mut state = CounterState::new(u64::MAX - 1);
        assert_eq!(state.increment(), u64::MAX);
        assert_eq!(state.increment(), u64::MAX);
        assert_eq!(state.count(), u64::MAX);
    }

    #[test]
    fn renders_count_to_a_draw_target() {
        let mut display = MockDisplay::new(250, 122);
        render_count(&mut display, 42).unwrap();
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn frame_presents_count() {
        let mut display = MockDisplay::new(250, 122);
        render_frame(&mut display, 7).unwrap();
        assert_eq!(display.presents(), 1);
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn run_reports_initial_count_then_increments() {
        let (sender, receiver) = mpsc::channel();
        sender.send(CounterCommand::Increment).unwrap();
        sender.send(CounterCommand::Increment).unwrap();
        drop(sender);

        let mut display = MockDisplay::new(250, 122);
        let mut reported = Vec::new();
        let error = run(
            &mut display,
            &CounterConfig::default(),
            CommandSource::Channel(&receiver),
            |count| {
                reported.push(count);
            },
        )
        .unwrap_err();

        assert_ne!(error.to_string(), "");
        assert_eq!(reported, vec![0, 1, 2]);
        assert_eq!(display.presents(), 3);
        assert_eq!(display.refresh(), RefreshMode::Quick);
    }
}
