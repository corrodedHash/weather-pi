//! Applications that can be run by the `weather-pi` binary.
//!
//! An app is loaded with its TOML config (or a simulator default), receives a
//! [`crate::display::Display`] plus its injected dependencies, and draws frames
//! through the display abstraction. Rendering helpers are generic over
//! [`embedded_graphics::DrawTarget`] so they can be tested without hardware.

use std::error::Error;

use serde::de::DeserializeOwned;

pub mod countdown;
pub mod counter;
pub mod greeter;

/// Error type returned by app entry points.
pub type AppError = Box<dyn Error>;

/// State change an app reports to an optional integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateUpdate {
    /// Current value of the counter app.
    Counter(u64),
}

/// Contract for an app's TOML configuration.
pub trait AppConfig: DeserializeOwned {
    /// Desktop simulator defaults so `mise run sim` works without `/etc`.
    #[cfg(all(target_arch = "x86_64", feature = "simulator"))]
    fn simulator_default() -> Self;

    /// Validates semantic constraints that serde cannot express.
    fn validate(&self) -> Result<(), AppError>;
}

/// Commands accepted on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Run the network-presence greeter.
    Greeter,
    /// Run the countdown timer.
    Countdown,
    /// Run the incrementable counter.
    Counter,
}

impl Command {
    /// All supported commands, in display order.
    pub const ALL: [Self; 3] = [Self::Greeter, Self::Countdown, Self::Counter];

    /// Parses a command name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "greeter" => Some(Self::Greeter),
            "countdown" => Some(Self::Countdown),
            "counter" => Some(Self::Counter),
            _ => None,
        }
    }

    /// Name used on the command line and as the config file stem.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Greeter => "greeter",
            Self::Countdown => "countdown",
            Self::Counter => "counter",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Command;

    #[test]
    fn parses_known_commands() {
        assert_eq!(Command::parse("greeter"), Some(Command::Greeter));
        assert_eq!(Command::parse("countdown"), Some(Command::Countdown));
        assert_eq!(Command::parse("counter"), Some(Command::Counter));
        assert_eq!(Command::parse("unknown"), None);
    }

    #[test]
    fn names_round_trip_through_parse() {
        for command in [Command::Greeter, Command::Countdown, Command::Counter] {
            assert_eq!(Command::parse(command.name()), Some(command));
        }
    }
}
