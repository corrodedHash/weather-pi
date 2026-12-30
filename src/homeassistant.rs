//! Optional MQTT integration that exposes weather-pi to Home Assistant.
//!
//! Discovery payloads are built by pure helpers so they can be tested without
//! a broker. The blocking MQTT connection runs on its own thread and talks to
//! the apps through channels only.

use std::{
    sync::mpsc::{Receiver, Sender, TryRecvError},
    thread,
    time::Duration,
};

use rumqttc::{Client, Event, LastWill, MqttOptions, Packet, QoS, RecvTimeoutError};
use serde_derive::Deserialize;
use serde_json::{Value, json};

use crate::apps::{AppError, StateUpdate, counter::CounterCommand};

const STATUS_ONLINE: &str = "online";
const STATUS_OFFLINE: &str = "offline";
const BUTTON_PRESS_PAYLOAD: &str = "PRESS";
const KEEP_ALIVE: Duration = Duration::from_secs(30);
const LOOP_INTERVAL: Duration = Duration::from_millis(100);
const RECONNECT_MIN: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
const REQUEST_CAPACITY: usize = 64;
const DEVICE_IDENTIFIER: &str = "weather-pi";
const DEVICE_NAME: &str = "Weather Pi";

const fn default_broker_port() -> u16 {
    1883
}

fn default_base_topic() -> String {
    "weather-pi".to_owned()
}

fn default_discovery_prefix() -> String {
    "homeassistant".to_owned()
}

fn default_client_id() -> String {
    "weather-pi".to_owned()
}

/// Configuration for the optional Home Assistant MQTT integration
/// (`/etc/weather-pi/homeassistant.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HomeAssistantConfig {
    /// Hostname or IP address of the MQTT broker.
    pub broker_host: String,
    /// TCP port of the MQTT broker.
    #[serde(default = "default_broker_port")]
    pub broker_port: u16,
    /// Optional MQTT username.
    #[serde(default)]
    pub username: Option<String>,
    /// Optional MQTT password.
    #[serde(default)]
    pub password: Option<String>,
    /// Topic prefix for state and command topics.
    #[serde(default = "default_base_topic")]
    pub base_topic: String,
    /// Home Assistant MQTT discovery prefix.
    #[serde(default = "default_discovery_prefix")]
    pub discovery_prefix: String,
    /// MQTT client identifier.
    #[serde(default = "default_client_id")]
    pub client_id: String,
}

impl HomeAssistantConfig {
    /// Validates semantic constraints that serde cannot express.
    pub fn validate(&self) -> Result<(), AppError> {
        if self.broker_host.trim().is_empty() {
            return Err("homeassistant config `broker_host` must not be empty".into());
        }
        if self.broker_port == 0 {
            return Err("homeassistant config `broker_port` must be greater than zero".into());
        }
        validate_topic_base("base_topic", &self.base_topic)?;
        validate_topic_base("discovery_prefix", &self.discovery_prefix)?;
        if self.base_topic == self.discovery_prefix {
            return Err(
                "homeassistant config `base_topic` must differ from `discovery_prefix` to avoid colliding status topics"
                    .into(),
            );
        }
        if self.client_id.trim().is_empty() {
            return Err("homeassistant config `client_id` must not be empty".into());
        }
        if self.username.as_deref().is_some_and(str::is_empty) {
            return Err("homeassistant config `username` must not be empty when set".into());
        }
        if self.password.is_some() && self.username.is_none() {
            return Err("homeassistant config `password` requires `username`".into());
        }
        Ok(())
    }

    fn status_topic(&self) -> String {
        format!("{}/status", self.base_topic)
    }

    fn birth_topic(&self) -> String {
        format!("{}/status", self.discovery_prefix)
    }

    fn counter_state_topic(&self) -> String {
        format!("{}/counter/state", self.base_topic)
    }

    fn counter_increment_topic(&self) -> String {
        format!("{}/counter/increment", self.base_topic)
    }
}

fn validate_topic_base(field: &str, value: &str) -> Result<(), AppError> {
    if value.is_empty()
        || value.starts_with('/')
        || value.ends_with('/')
        || value.contains("//")
        || value.contains(['+', '#'])
    {
        return Err(format!(
            "homeassistant config `{field}` must be a non-empty MQTT topic prefix without wildcards or empty segments"
        )
        .into());
    }
    Ok(())
}

/// Entities and commands the running app exposes to Home Assistant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Expose the counter sensor and increment button.
    pub counter: bool,
}

/// Handle used by apps to publish state updates to Home Assistant.
#[derive(Debug, Clone)]
pub struct Bridge {
    updates: Sender<StateUpdate>,
}

impl Bridge {
    /// Publishes a state update, logging and dropping it if the integration
    /// thread has stopped.
    pub fn update(&self, update: StateUpdate) {
        if self.updates.send(update).is_err() {
            tracing::warn!("Home Assistant integration stopped; state update dropped");
        }
    }
}

/// Starts the MQTT integration thread.
///
/// The returned [`Bridge`] must stay alive while the app runs, and `actions`
/// receives commands from Home Assistant.
pub fn spawn(
    config: HomeAssistantConfig,
    capabilities: Capabilities,
    counter_commands: Option<Sender<CounterCommand>>,
) -> Result<Bridge, AppError> {
    config.validate()?;
    let (updates_tx, updates_rx) = std::sync::mpsc::channel();
    thread::Builder::new()
        .name("homeassistant-mqtt".to_owned())
        .spawn(move || {
            run(
                &config,
                capabilities,
                counter_commands.as_ref(),
                &updates_rx,
            );
        })?;
    Ok(Bridge {
        updates: updates_tx,
    })
}

fn run(
    config: &HomeAssistantConfig,
    capabilities: Capabilities,
    counter_commands: Option<&Sender<CounterCommand>>,
    updates: &Receiver<StateUpdate>,
) {
    let status_topic = config.status_topic();
    let birth_topic = config.birth_topic();
    let increment_topic = config.counter_increment_topic();
    let state_topic = config.counter_state_topic();

    let mut options = MqttOptions::new(
        config.client_id.clone(),
        config.broker_host.clone(),
        config.broker_port,
    );
    options.set_keep_alive(KEEP_ALIVE);
    options.set_last_will(LastWill::new(
        status_topic.clone(),
        STATUS_OFFLINE,
        QoS::AtLeastOnce,
        true,
    ));
    if let Some(username) = &config.username {
        options.set_credentials(username, config.password.as_deref().unwrap_or(""));
    }

    let (client, mut connection) = Client::new(options, REQUEST_CAPACITY);
    let discovery = discovery_messages(config, capabilities);
    let mut counter_state: Option<u64> = None;
    let mut counter_dirty = false;
    let mut connected = false;
    let mut logged_error = false;
    let mut reconnect_delay = RECONNECT_MIN;

    loop {
        let event = if connected {
            match connection.recv_timeout(LOOP_INTERVAL) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            // While disconnected, block on the connection attempt instead of
            // using a short timeout: timing out would cancel an in-progress
            // connect (for example slow DNS resolution for `.local` brokers)
            // and restart it from scratch.
            match connection.recv() {
                Ok(event) => Some(event),
                Err(_) => break,
            }
        };

        // Drain app updates before handling the event so a ConnAck or HA birth
        // republishes the latest counter value rather than a stale one.
        match drain_updates(updates, &mut counter_state) {
            UpdateDrain::Continue => {}
            UpdateDrain::Dirty => counter_dirty = true,
            UpdateDrain::Disconnected => break,
        }

        match event {
            Some(Ok(Event::Incoming(Packet::ConnAck(_)))) => {
                connected = true;
                logged_error = false;
                reconnect_delay = RECONNECT_MIN;
                tracing::info!(
                    "Connected to Home Assistant MQTT broker {}:{}",
                    config.broker_host,
                    config.broker_port
                );
                subscribe(&client, &birth_topic, capabilities, &increment_topic);
                publish_all(
                    &client,
                    capabilities,
                    &discovery,
                    &status_topic,
                    &state_topic,
                    counter_state,
                );
                counter_dirty = false;
            }
            Some(Ok(Event::Incoming(Packet::Publish(message)))) => {
                handle_message(
                    &client,
                    &message,
                    config,
                    capabilities,
                    counter_commands,
                    &discovery,
                    counter_state,
                );
            }
            Some(Ok(_)) | None => {}
            Some(Err(error)) => {
                connected = false;
                if !logged_error {
                    tracing::warn!("Home Assistant MQTT connection error: {error}");
                    logged_error = true;
                }
                thread::sleep(reconnect_delay);
                reconnect_delay = next_reconnect_delay(reconnect_delay);
            }
        }

        if connected && counter_dirty {
            if let Some(count) = counter_state {
                counter_dirty = !try_publish(&client, &state_topic, count.to_string(), true);
            } else {
                counter_dirty = false;
            }
        }
    }
}

fn next_reconnect_delay(delay: Duration) -> Duration {
    (delay * 2).min(RECONNECT_MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncomingMessage {
    HomeAssistantBirth,
    IncrementCounter,
    Ignore,
}

fn classify_message(
    config: &HomeAssistantConfig,
    capabilities: Capabilities,
    topic: &str,
    payload: &[u8],
) -> IncomingMessage {
    if topic == config.birth_topic().as_str() && payload == b"online" {
        IncomingMessage::HomeAssistantBirth
    } else if capabilities.counter
        && topic == config.counter_increment_topic().as_str()
        && payload == BUTTON_PRESS_PAYLOAD.as_bytes()
    {
        IncomingMessage::IncrementCounter
    } else {
        IncomingMessage::Ignore
    }
}

fn handle_message(
    client: &Client,
    message: &rumqttc::Publish,
    config: &HomeAssistantConfig,
    capabilities: Capabilities,
    counter_commands: Option<&Sender<CounterCommand>>,
    discovery: &[(String, String)],
    counter_state: Option<u64>,
) {
    match classify_message(
        config,
        capabilities,
        &message.topic,
        message.payload.as_ref(),
    ) {
        IncomingMessage::HomeAssistantBirth => {
            tracing::debug!("Home Assistant online; republishing discovery");
            publish_all(
                client,
                capabilities,
                discovery,
                &config.status_topic(),
                &config.counter_state_topic(),
                counter_state,
            );
        }
        IncomingMessage::IncrementCounter => {
            if let Some(commands) = counter_commands {
                if commands.send(CounterCommand::Increment).is_err() {
                    tracing::warn!("Counter command receiver stopped");
                }
            } else {
                tracing::warn!("Home Assistant counter command received without a command channel");
            }
        }
        IncomingMessage::Ignore => {}
    }
}

enum UpdateDrain {
    Continue,
    Dirty,
    Disconnected,
}

fn drain_updates(updates: &Receiver<StateUpdate>, counter_state: &mut Option<u64>) -> UpdateDrain {
    let mut dirty = false;
    loop {
        match updates.try_recv() {
            Ok(StateUpdate::Counter(count)) => {
                *counter_state = Some(count);
                dirty = true;
            }
            Err(TryRecvError::Empty) => {
                return if dirty {
                    UpdateDrain::Dirty
                } else {
                    UpdateDrain::Continue
                };
            }
            Err(TryRecvError::Disconnected) => return UpdateDrain::Disconnected,
        }
    }
}

fn subscribe(
    client: &Client,
    birth_topic: &str,
    capabilities: Capabilities,
    increment_topic: &str,
) {
    if let Err(error) = client.try_subscribe(birth_topic, QoS::AtLeastOnce) {
        tracing::warn!("Could not subscribe to {birth_topic}: {error}");
    }
    if capabilities.counter
        && let Err(error) = client.try_subscribe(increment_topic, QoS::AtLeastOnce)
    {
        tracing::warn!("Could not subscribe to {increment_topic}: {error}");
    }
}

fn publish_all(
    client: &Client,
    capabilities: Capabilities,
    discovery: &[(String, String)],
    status_topic: &str,
    state_topic: &str,
    counter_state: Option<u64>,
) {
    for (topic, payload) in discovery {
        let _ = try_publish(client, topic, payload.clone(), true);
    }
    let _ = try_publish(client, status_topic, STATUS_ONLINE, true);
    if capabilities.counter {
        if let Some(count) = counter_state {
            let _ = try_publish(client, state_topic, count.to_string(), true);
        }
    } else {
        // Clear retained counter state from a previous run of the counter app.
        let _ = try_publish(client, state_topic, String::new(), true);
    }
}

#[must_use]
fn try_publish(client: &Client, topic: &str, payload: impl Into<Vec<u8>>, retain: bool) -> bool {
    match client.try_publish(topic, QoS::AtLeastOnce, retain, payload) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!("Could not publish MQTT message to {topic}: {error}");
            false
        }
    }
}

fn discovery_messages(
    config: &HomeAssistantConfig,
    capabilities: Capabilities,
) -> Vec<(String, String)> {
    let mut messages = vec![(
        discovery_topic(config, "binary_sensor", "running"),
        running_payload(config).to_string(),
    )];
    if capabilities.counter {
        messages.push((
            discovery_topic(config, "sensor", "counter"),
            counter_payload(config).to_string(),
        ));
        messages.push((
            discovery_topic(config, "button", "counter_increment"),
            increment_button_payload(config).to_string(),
        ));
    } else {
        // Clear discovery entries retained from a previous run of the counter
        // app so switching `weather_pi_app` does not leave stale entities.
        messages.push((discovery_topic(config, "sensor", "counter"), String::new()));
        messages.push((
            discovery_topic(config, "button", "counter_increment"),
            String::new(),
        ));
    }
    messages
}

fn discovery_topic(config: &HomeAssistantConfig, component: &str, object_id: &str) -> String {
    format!(
        "{}/{component}/{DEVICE_IDENTIFIER}/{object_id}/config",
        config.discovery_prefix
    )
}

fn device() -> Value {
    json!({
        "identifiers": [DEVICE_IDENTIFIER],
        "name": DEVICE_NAME,
        "manufacturer": "weather-pi",
        "model": "Raspberry Pi Zero e-ink display",
        "sw_version": env!("CARGO_PKG_VERSION"),
    })
}

fn running_payload(config: &HomeAssistantConfig) -> Value {
    json!({
        "name": "Running",
        "unique_id": "weather_pi_running",
        "state_topic": config.status_topic(),
        "payload_on": STATUS_ONLINE,
        "payload_off": STATUS_OFFLINE,
        "device_class": "running",
        "entity_category": "diagnostic",
        "device": device(),
    })
}

fn counter_payload(config: &HomeAssistantConfig) -> Value {
    json!({
        "name": "Counter",
        "unique_id": "weather_pi_counter",
        "state_topic": config.counter_state_topic(),
        "availability_topic": config.status_topic(),
        "payload_available": STATUS_ONLINE,
        "payload_not_available": STATUS_OFFLINE,
        "icon": "mdi:counter",
        "device": device(),
    })
}

fn increment_button_payload(config: &HomeAssistantConfig) -> Value {
    json!({
        "name": "Increment counter",
        "unique_id": "weather_pi_counter_increment",
        "command_topic": config.counter_increment_topic(),
        "payload_press": BUTTON_PRESS_PAYLOAD,
        "availability_topic": config.status_topic(),
        "payload_available": STATUS_ONLINE,
        "payload_not_available": STATUS_OFFLINE,
        "device": device(),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Capabilities, HomeAssistantConfig, IncomingMessage, RECONNECT_MIN, UpdateDrain,
        classify_message, discovery_messages, drain_updates, next_reconnect_delay,
    };
    use crate::apps::StateUpdate;
    use serde_json::Value;
    use std::{sync::mpsc, time::Duration};

    fn config() -> HomeAssistantConfig {
        HomeAssistantConfig {
            broker_host: "homeassistant.local".to_owned(),
            broker_port: 1883,
            username: Some("weather-pi".to_owned()),
            password: Some("secret".to_owned()),
            base_topic: "weather-pi".to_owned(),
            discovery_prefix: "homeassistant".to_owned(),
            client_id: "weather-pi".to_owned(),
        }
    }

    #[test]
    fn sample_config_parses_and_validates() {
        let parsed = config::Config::builder()
            .add_source(config::File::from_str(
                include_str!("../assets/homeassistant.toml"),
                config::FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<HomeAssistantConfig>()
            .unwrap();

        assert!(parsed.validate().is_ok());
        assert_eq!(parsed.broker_host, "homeassistant.local");
        assert_eq!(parsed.broker_port, 1883);
        assert_eq!(parsed.base_topic, "weather-pi");
    }

    #[test]
    fn minimal_config_uses_defaults() {
        let parsed = config::Config::builder()
            .add_source(config::File::from_str(
                r#"broker_host = "broker.local""#,
                config::FileFormat::Toml,
            ))
            .build()
            .unwrap()
            .try_deserialize::<HomeAssistantConfig>()
            .unwrap();

        assert!(parsed.validate().is_ok());
        assert_eq!(parsed.broker_port, 1883);
        assert_eq!(parsed.username, None);
        assert_eq!(parsed.password, None);
        assert_eq!(parsed.base_topic, "weather-pi");
        assert_eq!(parsed.discovery_prefix, "homeassistant");
        assert_eq!(parsed.client_id, "weather-pi");
    }

    #[test]
    fn validates_config_fields() {
        let valid = config();
        assert!(valid.validate().is_ok());

        let mut invalid = valid.clone();
        invalid.broker_host = " ".to_owned();
        assert!(invalid.validate().is_err());

        let mut invalid = valid.clone();
        invalid.broker_port = 0;
        assert!(invalid.validate().is_err());

        let mut invalid = valid.clone();
        invalid.base_topic = "weather/+/status".to_owned();
        assert!(invalid.validate().is_err());

        let mut invalid = valid.clone();
        invalid.username = Some(String::new());
        assert!(invalid.validate().is_err());

        let mut invalid = valid;
        invalid.username = None;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn rejects_base_topic_matching_discovery_prefix() {
        let mut invalid = config();
        invalid.base_topic = "homeassistant".to_owned();
        invalid.discovery_prefix = "homeassistant".to_owned();

        let error = invalid.validate().unwrap_err();
        assert!(error.to_string().contains("discovery_prefix"));
    }

    #[test]
    fn classifies_home_assistant_birth() {
        let config = config();
        assert_eq!(
            classify_message(
                &config,
                Capabilities::default(),
                "homeassistant/status",
                b"online"
            ),
            IncomingMessage::HomeAssistantBirth
        );
        assert_eq!(
            classify_message(
                &config,
                Capabilities::default(),
                "homeassistant/status",
                b"offline"
            ),
            IncomingMessage::Ignore
        );
    }

    #[test]
    fn classifies_counter_command_only_when_enabled() {
        let config = config();
        let enabled = Capabilities { counter: true };
        assert_eq!(
            classify_message(&config, enabled, "weather-pi/counter/increment", b"PRESS"),
            IncomingMessage::IncrementCounter
        );
        assert_eq!(
            classify_message(&config, enabled, "weather-pi/counter/increment", b"press"),
            IncomingMessage::Ignore
        );
        assert_eq!(
            classify_message(
                &config,
                Capabilities::default(),
                "weather-pi/counter/increment",
                b"PRESS"
            ),
            IncomingMessage::Ignore
        );
        assert_eq!(
            classify_message(&config, enabled, "weather-pi/other", b"PRESS"),
            IncomingMessage::Ignore
        );
    }

    #[test]
    fn reconnect_delay_doubles_and_caps() {
        assert_eq!(next_reconnect_delay(RECONNECT_MIN), Duration::from_secs(2));
        assert_eq!(
            next_reconnect_delay(Duration::from_secs(20)),
            Duration::from_secs(30)
        );
        assert_eq!(
            next_reconnect_delay(Duration::from_secs(30)),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn running_sensor_is_always_published() {
        let messages = discovery_messages(&config(), Capabilities::default());
        let (topic, payload) = &messages[0];
        assert_eq!(
            topic,
            "homeassistant/binary_sensor/weather-pi/running/config"
        );
        assert_eq!(
            messages
                .iter()
                .filter(|(_, payload)| !payload.is_empty())
                .count(),
            1
        );

        let payload: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(payload["state_topic"], "weather-pi/status");
        assert_eq!(payload["payload_on"], "online");
        assert_eq!(payload["payload_off"], "offline");
        assert_eq!(payload["device_class"], "running");
        assert_eq!(payload["device"]["identifiers"][0], "weather-pi");
    }

    #[test]
    fn counter_discovery_is_cleared_when_disabled() {
        let messages = discovery_messages(&config(), Capabilities::default());
        for topic in [
            "homeassistant/sensor/weather-pi/counter/config",
            "homeassistant/button/weather-pi/counter_increment/config",
        ] {
            let (_, payload) = messages
                .iter()
                .find(|(message_topic, _)| message_topic == topic)
                .unwrap();
            assert_eq!(payload, "");
        }
    }

    #[test]
    fn counter_capability_adds_sensor_and_button() {
        let messages = discovery_messages(&config(), Capabilities { counter: true });
        assert_eq!(messages.len(), 3);

        let sensor = messages
            .iter()
            .find(|(topic, _)| topic == "homeassistant/sensor/weather-pi/counter/config")
            .unwrap();
        let sensor: Value = serde_json::from_str(&sensor.1).unwrap();
        assert_eq!(sensor["state_topic"], "weather-pi/counter/state");
        assert_eq!(sensor["availability_topic"], "weather-pi/status");
        assert_eq!(sensor["device"]["name"], "Weather Pi");

        let button = messages
            .iter()
            .find(|(topic, _)| topic == "homeassistant/button/weather-pi/counter_increment/config")
            .unwrap();
        let button: Value = serde_json::from_str(&button.1).unwrap();
        assert_eq!(button["command_topic"], "weather-pi/counter/increment");
        assert_eq!(button["payload_press"], "PRESS");
    }

    #[test]
    fn custom_topics_are_used_in_payloads() {
        let mut config = config();
        config.base_topic = "home/weather".to_owned();
        config.discovery_prefix = "ha".to_owned();

        let messages = discovery_messages(&config, Capabilities { counter: true });
        assert!(
            messages
                .iter()
                .any(|(topic, _)| topic == "ha/button/weather-pi/counter_increment/config")
        );
        let sensor: Value = serde_json::from_str(
            &messages
                .iter()
                .find(|(topic, _)| topic.starts_with("ha/sensor/"))
                .unwrap()
                .1,
        )
        .unwrap();
        assert_eq!(sensor["state_topic"], "home/weather/counter/state");
        assert_eq!(sensor["availability_topic"], "home/weather/status");
    }

    #[test]
    fn drains_updates_and_reports_disconnect() {
        let (sender, receiver) = mpsc::channel();
        sender.send(StateUpdate::Counter(3)).unwrap();
        drop(sender);

        let mut counter = None;
        assert!(matches!(
            drain_updates(&receiver, &mut counter),
            UpdateDrain::Disconnected
        ));
        assert_eq!(counter, Some(3));
    }

    #[test]
    fn drains_latest_update_as_dirty() {
        let (sender, receiver) = mpsc::channel();
        sender.send(StateUpdate::Counter(1)).unwrap();
        sender.send(StateUpdate::Counter(2)).unwrap();

        let mut counter = None;
        assert!(matches!(
            drain_updates(&receiver, &mut counter),
            UpdateDrain::Dirty
        ));
        assert_eq!(counter, Some(2));
        assert!(matches!(
            drain_updates(&receiver, &mut counter),
            UpdateDrain::Continue
        ));
    }
}
