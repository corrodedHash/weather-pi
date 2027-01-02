use std::{
    convert::Infallible,
    io,
    net::Ipv4Addr,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError},
    thread::{self, JoinHandle},
    time::Duration,
};

use embedded_graphics::{
    draw_target::DrawTarget,
    image::Image,
    pixelcolor::BinaryColor,
    prelude::{Dimensions, Drawable, Point},
};

use crate::{
    apps::{AppConfig, AppError},
    display::{Display, RefreshMode},
    effects::{alpha_display::make_alpha_display, radial_display::make_radial_display},
};

/// Number of consecutive differing ping results required before a state change
/// is reported, after the initial state has been established.
const DEBOUNCE_THRESHOLD: u8 = 3;
/// How long to wait for a ping reply. Phone Wi-Fi power save can delay replies
/// by up to ~750 ms.
const PING_TIMEOUT: Duration = Duration::from_millis(1_500);
/// How long to pause before retrying after failing to spawn `ping`.
const PING_SPAWN_RETRY_DELAY: Duration = Duration::from_secs(120);
/// How long to batch simultaneous network events.
const EVENT_BATCH_TIMEOUT: Duration = Duration::from_millis(300);

/// A watched address and the person to greet when it connects.
#[derive(Debug, serde_derive::Deserialize, PartialEq, Eq)]
pub struct WatchedIp {
    /// Address watched with `ping`.
    pub ip: Ipv4Addr,
    /// Person name shown in the greeting.
    pub name: String,
}

/// Configuration for the greeter app (`greeter.toml`).
#[derive(Debug, Default, serde_derive::Deserialize, PartialEq, Eq)]
pub struct GreeterConfig {
    /// Watched addresses and names, in greeting precedence order.
    pub watched_ips: Vec<WatchedIp>,
    /// Path to the bitmap revealed when a watched address appears.
    pub heart_bmp_path: String,
    /// Number of reveal animation steps.
    pub steps: u64,
}

impl GreeterConfig {
    /// Desktop simulator defaults so `mise run sim` works without `/etc`.
    #[cfg(any(all(target_arch = "x86_64", feature = "simulator"), test))]
    #[must_use]
    pub fn simulator_default() -> Self {
        Self {
            watched_ips: vec![WatchedIp {
                ip: Ipv4Addr::LOCALHOST,
                name: "Simulator".to_owned(),
            }],
            heart_bmp_path: "./assets/heart_full.bmp".to_owned(),
            steps: 12,
        }
    }
}

impl AppConfig for GreeterConfig {
    #[cfg(all(target_arch = "x86_64", feature = "simulator"))]
    fn simulator_default() -> Self {
        Self::simulator_default()
    }

    fn validate(&self) -> Result<(), AppError> {
        if self.watched_ips.is_empty() {
            return Err("greeter config `watched_ips` must not be empty".into());
        }
        for (index, watched) in self.watched_ips.iter().enumerate() {
            if watched.name.trim().is_empty() {
                return Err(format!(
                    "greeter config `watched_ips[{index}].name` must not be empty"
                )
                .into());
            }
            if self.watched_ips[..index]
                .iter()
                .any(|other| other.ip == watched.ip)
            {
                return Err(format!(
                    "greeter config `watched_ips` contains duplicate IP {}",
                    watched.ip
                )
                .into());
            }
        }
        if self.steps == 0 {
            return Err("greeter config `steps` must be greater than zero".into());
        }
        Ok(())
    }
}

/// Transition reported by the network watchdog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkEventType {
    /// The address became reachable.
    Connected,
    /// The address stopped responding.
    Left,
}

/// A reachability change for one watched address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetworkEvent {
    /// Watched address.
    pub ip: Ipv4Addr,
    /// What happened to it.
    pub ev: NetworkEventType,
}

/// In-memory state machine for currently connected addresses.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct GreeterState {
    connected_ips: Vec<Ipv4Addr>,
}

impl GreeterState {
    /// Addresses currently considered connected.
    #[must_use]
    pub fn connected_ips(&self) -> &[Ipv4Addr] {
        &self.connected_ips
    }

    /// Applies an event and returns whether the visible state changed.
    pub fn handle_event(&mut self, event: NetworkEvent) -> bool {
        match event.ev {
            NetworkEventType::Connected => {
                if self.connected_ips.contains(&event.ip) {
                    return false;
                }
                self.connected_ips.push(event.ip);
                true
            }
            NetworkEventType::Left => {
                if self.connected_ips.contains(&event.ip) {
                    self.connected_ips.retain(|ip| *ip != event.ip);
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// Per-address debounce state.
#[derive(Debug)]
struct PingEntry {
    ip: Ipv4Addr,
    last_sent: Option<bool>,
    debounce_count: u8,
}

/// Converts per-ping results into debounced network events.
#[derive(Debug)]
struct PingDebouncer {
    entries: Vec<PingEntry>,
}

impl PingDebouncer {
    fn new(ips: &[Ipv4Addr]) -> Self {
        Self {
            entries: ips
                .iter()
                .copied()
                .map(|ip| PingEntry {
                    ip,
                    last_sent: None,
                    debounce_count: 0,
                })
                .collect(),
        }
    }

    fn observe(&mut self, index: usize, reachable: bool) -> Option<NetworkEvent> {
        let entry = self.entries.get_mut(index)?;
        let send_event = match entry.last_sent {
            None => true,
            Some(previous) if previous == reachable => {
                entry.debounce_count = 0;
                false
            }
            Some(_) => {
                entry.debounce_count = entry.debounce_count.saturating_add(1);
                if entry.debounce_count >= DEBOUNCE_THRESHOLD {
                    entry.debounce_count = 0;
                    true
                } else {
                    false
                }
            }
        };

        if send_event {
            entry.last_sent = Some(reachable);
            Some(NetworkEvent {
                ip: entry.ip,
                ev: if reachable {
                    NetworkEventType::Connected
                } else {
                    NetworkEventType::Left
                },
            })
        } else {
            None
        }
    }
}

/// Spawns the background ping thread and returns its handle.
///
/// Events are sent through `channel`; dropping the receiver stops the thread
/// on its next send.
pub fn spawn_watchdog(
    channel: SyncSender<NetworkEvent>,
    ips: &[Ipv4Addr],
) -> io::Result<JoinHandle<()>> {
    if ips.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "watched_ips must not be empty",
        ));
    }

    let mut ping_commands = ips
        .iter()
        .map(|ip| {
            let mut command = Command::new("ping");
            command
                .arg("-c1")
                .arg(format!("-W{}", PING_TIMEOUT.as_secs_f64()))
                .arg(ip.to_string())
                .stdout(Stdio::piped());
            command
        })
        .collect::<Vec<_>>();
    let mut debouncer = PingDebouncer::new(ips);

    thread::Builder::new()
        .name("ping-watchdog".to_owned())
        .spawn(move || {
            loop {
                let children = match ping_commands
                    .iter_mut()
                    .map(Command::spawn)
                    .collect::<io::Result<Vec<Child>>>()
                {
                    Ok(children) => children,
                    Err(error) => {
                        tracing::error!("Could not start ping command: {error}");
                        tracing::error!("Sleeping for 120 seconds");
                        thread::sleep(PING_SPAWN_RETRY_DELAY);
                        continue;
                    }
                };

                for (index, mut child) in children.into_iter().enumerate() {
                    let status = match child.wait() {
                        Ok(status) => status,
                        Err(error) => {
                            tracing::error!("Error running ping command: {error}");
                            return;
                        }
                    };
                    let Some(event) = debouncer.observe(index, status.success()) else {
                        continue;
                    };
                    tracing::debug!("{event:#?}");
                    if channel.send(event).is_err() {
                        tracing::error!("Channel closed, thread returning");
                        return;
                    }
                }
            }
        })
}

/// Clears the frame and publishes it.
fn clear_frame<D: Display>(display: &mut D) -> Result<(), AppError> {
    display.set_refresh(RefreshMode::Full);
    {
        let mut target = display.target();
        target.clear(BinaryColor::Off)?;
    }
    display.present();
    Ok(())
}

/// Draws the greeting text onto any draw target.
pub fn render_greeting<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    text: &str,
) -> Result<(), AppError> {
    target.clear(BinaryColor::Off)?;
    let font = u8g2_fonts::FontRenderer::new::<u8g2_fonts::fonts::u8g2_font_fub25_tr>();
    let text_position = target.bounding_box().center();
    font.render_aligned(
        text,
        text_position,
        u8g2_fonts::types::VerticalPosition::Center,
        u8g2_fonts::types::HorizontalAlignment::Center,
        u8g2_fonts::types::FontColor::Transparent(BinaryColor::On),
        target,
    )?;
    Ok(())
}

/// Position that centers `bitmap` inside `target`.
fn centered_position<D: DrawTarget>(target: &D, bitmap: &tinybmp::Bmp<'_, BinaryColor>) -> Point {
    let target_center = target.bounding_box().center();
    let bitmap_center = bitmap.bounding_box().center();
    Point::new(
        target_center.x - bitmap_center.x,
        target_center.y - bitmap_center.y,
    )
}

/// Draws one reveal step of the heart bitmap, expanding outwards from its center.
pub fn render_reveal_step<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    bitmap: &tinybmp::Bmp<'_, BinaryColor>,
    step: u64,
    steps: u64,
) -> Result<(), AppError> {
    if step >= steps {
        return render_full_heart(target, bitmap);
    }

    let center = target.bounding_box().center();
    let bitmap_size = bitmap.bounding_box().size;
    let width = u64::from(bitmap_size.width);
    let height = u64::from(bitmap_size.height);
    let max_distance_squared = (width * width + height * height) / 4;
    let numerator = u128::from(max_distance_squared) * u128::from(step);
    let denominator = u128::from(steps.max(1));
    let radius_squared = u64::try_from(numerator / denominator).unwrap_or(max_distance_squared);

    let position = centered_position(target, bitmap);
    let image = Image::new(bitmap, position);
    let mut alpha = make_alpha_display(target, BinaryColor::Off);
    let mut radial = make_radial_display(&mut alpha, center, radius_squared);
    image.draw(&mut radial)?;
    Ok(())
}

/// Draws the fully revealed heart bitmap.
pub fn render_full_heart<D: DrawTarget<Color = BinaryColor, Error = Infallible>>(
    target: &mut D,
    bitmap: &tinybmp::Bmp<'_, BinaryColor>,
) -> Result<(), AppError> {
    let position = centered_position(target, bitmap);
    let image = Image::new(bitmap, position);
    let mut alpha = make_alpha_display(target, BinaryColor::Off);
    image.draw(&mut alpha)?;
    Ok(())
}

fn apply_event(state: &mut GreeterState, event: NetworkEvent) -> bool {
    if event.ev == NetworkEventType::Connected && state.connected_ips().contains(&event.ip) {
        tracing::warn!("IP {} entered twice", event.ip);
    }
    state.handle_event(event)
}

/// Picks the greeting for the currently connected watched addresses.
fn greeting(config: &GreeterConfig, connected_ips: &[Ipv4Addr]) -> Option<String> {
    config
        .watched_ips
        .iter()
        .find(|watched| connected_ips.contains(&watched.ip))
        .map(|watched| format!("Hallo\n{}!", watched.name))
}

/// Outcome of rendering the current greeter state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderOutcome {
    /// The full greeting and reveal animation were drawn.
    Finished,
    /// A network event arrived and interrupted rendering before it finished.
    Interrupted(NetworkEvent),
}

fn render_state<D: Display, F>(
    display: &mut D,
    state: &GreeterState,
    config: &GreeterConfig,
    bitmap: &tinybmp::Bmp<'_, BinaryColor>,
    mut poll_event: F,
) -> Result<RenderOutcome, AppError>
where
    F: FnMut() -> Result<Option<NetworkEvent>, AppError>,
{
    if let Some(event) = poll_event()? {
        return Ok(RenderOutcome::Interrupted(event));
    }

    let Some(greeting) = greeting(config, state.connected_ips()) else {
        clear_frame(display)?;
        return Ok(RenderOutcome::Finished);
    };

    display.set_refresh(RefreshMode::Full);
    {
        let mut target = display.target();
        render_greeting(&mut target, &greeting)?;
    }
    display.present();
    if let Some(event) = poll_event()? {
        return Ok(RenderOutcome::Interrupted(event));
    }

    display.set_refresh(RefreshMode::Quick);
    for step in 1..=config.steps {
        {
            let mut target = display.target();
            render_reveal_step(&mut target, bitmap, step, config.steps)?;
        }
        display.present();
        if let Some(event) = poll_event()? {
            return Ok(RenderOutcome::Interrupted(event));
        }
    }
    Ok(RenderOutcome::Finished)
}

/// Runs the greeter forever, consuming network events from `events`.
pub fn run<D: Display>(
    display: &mut D,
    config: &GreeterConfig,
    events: &Receiver<NetworkEvent>,
) -> Result<(), AppError> {
    config.validate()?;

    let bitmap_data = std::fs::read(&config.heart_bmp_path)?;
    let bitmap = tinybmp::Bmp::<BinaryColor>::from_slice(&bitmap_data).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid bitmap: {error:?}"),
        )
    })?;

    clear_frame(display)?;
    let mut state = GreeterState::default();
    let mut needs_render = false;
    let mut pending_event = None;
    loop {
        let mut changes_made = false;
        let interrupted = pending_event.is_some();
        if let Some(event) = pending_event.take() {
            changes_made |= apply_event(&mut state, event);
        } else {
            let first = events.recv()?;
            changes_made |= apply_event(&mut state, first);
        }

        if interrupted {
            while let Ok(event) = events.try_recv() {
                changes_made |= apply_event(&mut state, event);
            }
        } else {
            // Siphon out simultaneous network events.
            loop {
                match events.recv_timeout(EVENT_BATCH_TIMEOUT) {
                    Ok(event) => changes_made |= apply_event(&mut state, event),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("network event channel closed".into());
                    }
                }
            }
        }

        if changes_made {
            needs_render = true;
        }
        if !needs_render {
            continue;
        }
        needs_render = false;

        let outcome = render_state(display, &state, config, &bitmap, || {
            match events.try_recv() {
                Ok(event) => Ok(Some(event)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err("network event channel closed".into()),
            }
        })?;
        if let RenderOutcome::Interrupted(event) = outcome {
            pending_event = Some(event);
            needs_render = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{net::Ipv4Addr, path::Path};

    const TEST_TOML: &str = r#"
steps = 2
heart_bmp_path = "./assets/heart_full.bmp"

[[watched_ips]]
ip = "192.168.178.21"
name = "Lukas"

[[watched_ips]]
ip = "192.168.178.26"
name = "Kim"
"#;

    use super::{
        DEBOUNCE_THRESHOLD, GreeterConfig, GreeterState, NetworkEvent, NetworkEventType,
        PingDebouncer, RenderOutcome, WatchedIp, greeting, render_full_heart, render_greeting,
        render_reveal_step, render_state, spawn_watchdog,
    };
    use crate::{
        apps::AppConfig,
        display::{RefreshMode, test_support::MockDisplay},
    };

    fn ip(last: u8) -> Ipv4Addr {
        Ipv4Addr::new(192, 168, 178, last)
    }

    fn test_bitmap() -> tinybmp::Bmp<'static, embedded_graphics::pixelcolor::BinaryColor> {
        tinybmp::Bmp::from_slice(include_bytes!("../../assets/heart_full.bmp")).unwrap()
    }

    fn cropped_heart_bitmap() -> tinybmp::Bmp<'static, embedded_graphics::pixelcolor::BinaryColor> {
        tinybmp::Bmp::from_slice(include_bytes!("../../assets/heart.bmp")).unwrap()
    }

    fn sample_config() -> GreeterConfig {
        config::Config::builder()
            .add_source(config::File::from_str(TEST_TOML, config::FileFormat::Toml))
            .build()
            .unwrap()
            .try_deserialize::<GreeterConfig>()
            .unwrap()
    }

    #[test]
    fn sample_config_parses() {
        let config = sample_config();

        assert_eq!(config.watched_ips.len(), 2);
        assert_eq!(
            config.watched_ips[0],
            WatchedIp {
                ip: ip(21),
                name: "Lukas".to_owned(),
            }
        );
        assert_eq!(
            config.watched_ips[1],
            WatchedIp {
                ip: ip(26),
                name: "Kim".to_owned(),
            }
        );
        assert_eq!(config.steps, 2);
        assert_ne!(config.heart_bmp_path, "");
    }

    #[test]
    fn simulator_default_is_usable() {
        let config = GreeterConfig::simulator_default();
        assert_eq!(config.watched_ips.len(), 1);
        assert_ne!(config.watched_ips[0].name, "");
        assert!(config.steps > 0);
        assert_ne!(config.heart_bmp_path, "");
    }

    #[test]
    fn simulator_default_uses_existing_heart_asset() {
        let simulator = GreeterConfig::simulator_default();
        assert!(Path::new(&simulator.heart_bmp_path).is_file());
    }

    #[test]
    fn state_tracks_connect_and_leave_events() {
        let mut state = GreeterState::default();
        let connected = NetworkEvent {
            ip: ip(10),
            ev: NetworkEventType::Connected,
        };
        assert!(state.handle_event(connected));
        assert!(!state.handle_event(connected));
        assert_eq!(state.connected_ips(), &[ip(10)]);

        let left = NetworkEvent {
            ip: ip(10),
            ev: NetworkEventType::Left,
        };
        assert!(state.handle_event(left));
        assert!(!state.handle_event(left));
        assert_eq!(state.connected_ips().len(), 0);
    }

    #[test]
    fn debouncer_sends_initial_and_sustained_changes_only() {
        let ips = [ip(10)];
        let mut debouncer = PingDebouncer::new(&ips);

        assert_eq!(
            debouncer.observe(0, true),
            Some(NetworkEvent {
                ip: ip(10),
                ev: NetworkEventType::Connected,
            })
        );
        assert_eq!(debouncer.observe(0, true), None);

        for _ in 0..(DEBOUNCE_THRESHOLD - 1) {
            assert_eq!(debouncer.observe(0, false), None);
        }
        assert_eq!(
            debouncer.observe(0, false),
            Some(NetworkEvent {
                ip: ip(10),
                ev: NetworkEventType::Left,
            })
        );
    }

    #[test]
    fn renders_greeting_to_a_draw_target() {
        let mut display = MockDisplay::new(250, 122);
        render_greeting(&mut display, "Hallo\nLukas!").unwrap();
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn greeting_follows_configured_order_and_names() {
        let config = sample_config();
        assert_eq!(greeting(&config, &[]), None);
        assert_eq!(
            greeting(&config, &[ip(21)]),
            Some("Hallo\nLukas!".to_owned())
        );
        assert_eq!(greeting(&config, &[ip(26)]), Some("Hallo\nKim!".to_owned()));
        assert_eq!(
            greeting(&config, &[ip(26), ip(21)]),
            Some("Hallo\nLukas!".to_owned())
        );

        let reordered = GreeterConfig {
            watched_ips: vec![
                WatchedIp {
                    ip: ip(26),
                    name: "Kim".to_owned(),
                },
                WatchedIp {
                    ip: ip(21),
                    name: "Lukas".to_owned(),
                },
            ],
            ..sample_config()
        };
        assert_eq!(
            greeting(&reordered, &[ip(26), ip(21)]),
            Some("Hallo\nKim!".to_owned())
        );

        let renamed = GreeterConfig {
            watched_ips: vec![WatchedIp {
                ip: ip(26),
                name: "Alex".to_owned(),
            }],
            ..sample_config()
        };
        assert_eq!(
            greeting(&renamed, &[ip(26)]),
            Some("Hallo\nAlex!".to_owned())
        );
    }

    #[test]
    fn centers_cropped_heart_bitmap_like_full_width_asset() {
        let cropped = cropped_heart_bitmap();
        let full = test_bitmap();
        let mut cropped_display = MockDisplay::new(250, 122);
        render_full_heart(&mut cropped_display, &cropped).unwrap();
        let mut full_display = MockDisplay::new(250, 122);
        render_full_heart(&mut full_display, &full).unwrap();

        let offset_x = (250 - 135) / 2;
        for y in 0..122 {
            for x in 0..135 {
                assert_eq!(
                    cropped_display.pixel(offset_x + x, y),
                    full_display.pixel(offset_x + x, y),
                    "pixel ({}, {y})",
                    offset_x + x
                );
            }
        }
    }

    #[test]
    fn reveal_steps_are_progressive() {
        let bitmap = test_bitmap();

        let mut partial = MockDisplay::new(250, 122);
        render_reveal_step(&mut partial, &bitmap, 1, 2).unwrap();
        let mut last = MockDisplay::new(250, 122);
        render_reveal_step(&mut last, &bitmap, 2, 2).unwrap();
        let mut full = MockDisplay::new(250, 122);
        render_full_heart(&mut full, &bitmap).unwrap();

        assert!(partial.lit_pixels() > 0);
        assert!(partial.lit_pixels() < last.lit_pixels());
        assert_eq!(last.lit_pixels(), full.lit_pixels());
    }

    #[test]
    fn validates_config() {
        assert!(GreeterConfig::simulator_default().validate().is_ok());

        let empty_ips = GreeterConfig {
            watched_ips: Vec::new(),
            ..GreeterConfig::simulator_default()
        };
        assert!(empty_ips.validate().is_err());

        let empty_name = GreeterConfig {
            watched_ips: vec![WatchedIp {
                ip: ip(10),
                name: "   ".to_owned(),
            }],
            ..GreeterConfig::simulator_default()
        };
        assert!(empty_name.validate().is_err());

        let duplicate_ips = GreeterConfig {
            watched_ips: vec![
                WatchedIp {
                    ip: ip(10),
                    name: "Kim".to_owned(),
                },
                WatchedIp {
                    ip: ip(10),
                    name: "Lukas".to_owned(),
                },
            ],
            ..GreeterConfig::simulator_default()
        };
        assert!(duplicate_ips.validate().is_err());

        let zero_steps = GreeterConfig {
            steps: 0,
            ..GreeterConfig::simulator_default()
        };
        assert!(zero_steps.validate().is_err());
    }

    #[test]
    fn watchdog_rejects_empty_ip_list() {
        let (sender, _receiver) = std::sync::mpsc::sync_channel(1);
        assert!(spawn_watchdog(sender, &[]).is_err());
    }

    #[test]
    fn empty_state_clears_and_presents() {
        let mut display = MockDisplay::new(250, 122);
        let bitmap = test_bitmap();
        render_state(
            &mut display,
            &GreeterState::default(),
            &sample_config(),
            &bitmap,
            || Ok(None),
        )
        .unwrap();
        assert_eq!(display.presents(), 1);
        assert_eq!(display.refresh(), RefreshMode::Full);
        assert_eq!(display.lit_pixels(), 0);
    }

    #[test]
    fn connected_state_draws_greeting_and_animation() {
        let mut state = GreeterState::default();
        assert!(state.handle_event(NetworkEvent {
            ip: ip(21),
            ev: NetworkEventType::Connected,
        }));
        let mut display = MockDisplay::new(250, 122);
        let bitmap = test_bitmap();
        let outcome =
            render_state(&mut display, &state, &sample_config(), &bitmap, || Ok(None)).unwrap();
        assert_eq!(outcome, RenderOutcome::Finished);
        assert_eq!(display.presents(), 3);
        assert_eq!(display.refresh(), RefreshMode::Quick);
        assert!(display.lit_pixels() > 0);
    }

    #[test]
    fn render_state_interrupts_animation_on_network_event() {
        let mut state = GreeterState::default();
        assert!(state.handle_event(NetworkEvent {
            ip: ip(21),
            ev: NetworkEventType::Connected,
        }));
        let mut display = MockDisplay::new(250, 122);
        let bitmap = test_bitmap();
        let left = NetworkEvent {
            ip: ip(21),
            ev: NetworkEventType::Left,
        };
        let mut polls = 0;
        let outcome = render_state(&mut display, &state, &sample_config(), &bitmap, || {
            polls += 1;
            if polls == 3 { Ok(Some(left)) } else { Ok(None) }
        })
        .unwrap();

        assert_eq!(outcome, RenderOutcome::Interrupted(left));
        assert_eq!(display.presents(), 2);
    }

    #[test]
    fn connected_unknown_ips_clear_display() {
        let mut state = GreeterState::default();
        for last in [10, 11] {
            assert!(state.handle_event(NetworkEvent {
                ip: ip(last),
                ev: NetworkEventType::Connected,
            }));
        }
        let mut display = MockDisplay::new(250, 122);
        let bitmap = test_bitmap();
        render_state(&mut display, &state, &sample_config(), &bitmap, || Ok(None)).unwrap();
        assert_eq!(display.presents(), 1);
        assert_eq!(display.lit_pixels(), 0);
    }
}
