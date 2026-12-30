#![cfg_attr(
    // Keep modules compiling on hosts without a display backend; only arm and
    // simulator builds can actually run apps.
    not(any(
        target_arch = "arm",
        all(target_arch = "x86_64", feature = "simulator"),
        test
    )),
    allow(dead_code)
)]

mod apps;
mod clock;
#[cfg(not(all(target_arch = "x86_64", feature = "simulator")))]
mod config;
mod delay;
mod display;
mod effects;
mod homeassistant;

use std::{
    process::ExitCode,
    sync::mpsc::{self, Receiver},
};

use apps::{AppError, Command, StateUpdate};
use clock::SystemClock;
use display::Display;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage(program: &str) {
    eprintln!("Usage: {program} <command>");
    eprintln!("       {program} --version");
    eprintln!();
    let commands = Command::ALL
        .iter()
        .map(|command| command.name())
        .collect::<Vec<_>>()
        .join(", ");
    eprintln!("Commands: {commands}");
}

#[cfg(all(target_arch = "x86_64", feature = "simulator"))]
fn load_config<T: apps::AppConfig>(name: &str) -> Result<T, AppError> {
    tracing::info!("Using simulator defaults for {name}");
    let config = T::simulator_default();
    config.validate()?;
    Ok(config)
}

#[cfg(not(all(target_arch = "x86_64", feature = "simulator")))]
fn load_config<T: apps::AppConfig>(name: &str) -> Result<T, AppError> {
    let config: T = config::load_into(name)?;
    config.validate()?;
    Ok(config)
}

#[cfg(not(all(target_arch = "x86_64", feature = "simulator")))]
fn load_homeassistant_config() -> Result<Option<homeassistant::HomeAssistantConfig>, AppError> {
    let config = config::load_optional_into::<homeassistant::HomeAssistantConfig>("homeassistant")?;
    Ok(config)
}

enum Integration {
    Disabled,
    Enabled {
        bridge: homeassistant::Bridge,
        counter_commands: Option<Receiver<apps::counter::CounterCommand>>,
    },
}

impl Integration {
    fn report_counter(&self, count: u64) {
        if let Self::Enabled { bridge, .. } = self {
            bridge.update(StateUpdate::Counter(count));
        }
    }

    const fn counter_commands(&self) -> Option<&Receiver<apps::counter::CounterCommand>> {
        match self {
            Self::Disabled => None,
            Self::Enabled {
                counter_commands, ..
            } => counter_commands.as_ref(),
        }
    }
}

fn start_integration(
    config: Option<&homeassistant::HomeAssistantConfig>,
    capabilities: homeassistant::Capabilities,
) -> Result<Integration, AppError> {
    let Some(config) = config else {
        return Ok(Integration::Disabled);
    };
    let (counter_command_sender, counter_commands) = if capabilities.counter {
        let (sender, receiver) = mpsc::channel();
        (Some(sender), Some(receiver))
    } else {
        (None, None)
    };
    let bridge = homeassistant::spawn(config.clone(), capabilities, counter_command_sender)?;
    Ok(Integration::Enabled {
        bridge,
        counter_commands,
    })
}

fn run_app<D: Display>(display: &mut D, command: Command) -> Result<(), AppError> {
    #[cfg(all(target_arch = "x86_64", feature = "simulator"))]
    let homeassistant_config: Option<homeassistant::HomeAssistantConfig> = None;
    #[cfg(not(all(target_arch = "x86_64", feature = "simulator")))]
    let homeassistant_config = load_homeassistant_config()?;

    match command {
        Command::Greeter => {
            let config: apps::greeter::GreeterConfig = load_config(Command::Greeter.name())?;
            let _integration = start_integration(
                homeassistant_config.as_ref(),
                homeassistant::Capabilities::default(),
            )?;
            let (sender, receiver) = mpsc::sync_channel(20);
            let _watchdog = apps::greeter::spawn_watchdog(sender, &config.watched_ips)?;
            apps::greeter::run(display, &config, &receiver)
        }
        Command::Countdown => {
            let config: apps::countdown::CountdownConfig = load_config(Command::Countdown.name())?;
            let _integration = start_integration(
                homeassistant_config.as_ref(),
                homeassistant::Capabilities::default(),
            )?;
            apps::countdown::run(display, &config, &SystemClock)
        }
        Command::Counter => {
            let config: apps::counter::CounterConfig = load_config(Command::Counter.name())?;
            let integration = start_integration(
                homeassistant_config.as_ref(),
                homeassistant::Capabilities { counter: true },
            )?;
            let commands = integration
                .counter_commands()
                .map_or(apps::counter::CommandSource::Disabled, |receiver| {
                    apps::counter::CommandSource::Channel(receiver)
                });
            apps::counter::run(display, &config, commands, |count| {
                integration.report_counter(count);
            })
        }
    }
}

#[cfg(target_arch = "arm")]
fn run(command: Command) -> Result<(), AppError> {
    let mut display = display::MyDisplay::default();
    run_app(&mut display, command)
}

#[cfg(all(target_arch = "x86_64", feature = "simulator"))]
fn run(command: Command) -> Result<(), AppError> {
    let mut display = display::MyDisplay::default();
    run_app(&mut display, command)
}

#[cfg(not(any(
    target_arch = "arm",
    all(target_arch = "x86_64", feature = "simulator")
)))]
fn run(_command: Command) -> Result<(), AppError> {
    Err("no display backend for this target; build with --features simulator on x86_64".into())
}

fn main() -> ExitCode {
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .finish();

    if tracing::subscriber::set_global_default(subscriber).is_err() {
        eprintln!("Unable to set global default subscriber");
        return ExitCode::FAILURE;
    }

    let args: Vec<String> = std::env::args().collect();
    let Some(program) = args.first() else {
        eprintln!("Unable to determine program name");
        return ExitCode::FAILURE;
    };
    let Some(argument) = args.get(1) else {
        usage(program);
        return ExitCode::FAILURE;
    };

    if matches!(argument.as_str(), "--version" | "-V") {
        println!("weather-pi {VERSION} ({})", std::env::consts::ARCH);
        return ExitCode::SUCCESS;
    }

    let Some(command) = Command::parse(argument) else {
        eprintln!("Unknown command: {argument}");
        usage(program);
        return ExitCode::FAILURE;
    };

    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            eprintln!("Error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AppError, Command, display::test_support::MockDisplay, run_app};

    #[test]
    fn app_dispatcher_accepts_a_mock_display() {
        let dispatcher: fn(&mut MockDisplay, Command) -> Result<(), AppError> = run_app;
        let reference: fn(&mut MockDisplay, Command) -> Result<(), AppError> = run_app;
        assert!(std::ptr::fn_addr_eq(dispatcher, reference));
    }
}
