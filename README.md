# Weather PI

Control software for a Raspberry Pi Zero with a Waveshare e-ink display. The
application runs one app at a time (`greeter`, `countdown` or `counter`) and
draws its state on the panel. An optional MQTT integration exposes the device
to Home Assistant.

## Requirements

- [mise](https://mise.jdx.dev/) for the task runner, `cross` and Ansible.
- [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the toolchain; the
  first build downloads it automatically.
- SDL2 development libraries (`libsdl2-dev` or equivalent) for the desktop
  simulator. Tests and the default build do not need SDL2.
- Docker or Podman for `cross` when building the armhf binary.
- A Raspberry Pi running Raspberry Pi OS (32-bit) with WiFi and SSH already
  configured, for example through Raspberry Pi Imager's OS customisation.
- A VPS with the reverse SSH forwarding account and sshd configuration already
  set up outside this repository.

## Flashing the SD card

Use a normal Raspberry Pi OS Lite (32-bit) image. In Raspberry Pi Imager's
customisation dialog set:

- hostname, e.g. `weather-pi`
- username `weather-pi`
- WiFi SSID, password and country
- SSH enabled with your public key

Imager writes those settings onto the boot partition. The Pi joins WiFi and
accepts SSH on first boot without a custom image build.

## Tasks

```sh
mise install
mise run check        # cargo fmt --check, clippy and tests
mise run sim          # run the greeter on the desktop simulator
mise run build:armv6  # release binary for armv6/armv7 (Pi Zero, armhf)
mise run deploy       # provision the Pi over SSH with Ansible
```

`./build.sh` remains as a wrapper around `mise run build:armv6`.

## Provisioning the Pi

Copy the example inventory and fill in the device and reverse SSH settings:

```sh
cp ansible/inventory.example.yml ansible/inventory.yml
```

`ansible/inventory.yml` is gitignored. Set:

- `ansible_host` and `ansible_user`: the SSH destination for the Pi (LAN/mDNS
  name, IP address or `~/.ssh/config` alias)
- `reverse_ssh_host`, `reverse_ssh_port` and `reverse_ssh_user`: the VPS and
  forwarding account
- `reverse_ssh_remote_port`: the loopback port on the VPS forwarded to port 22
  on the Pi
- `reverse_ssh_host_key`: the VPS SSH host public key, pinned in
  `/etc/reverse-ssh/known_hosts`

Build the binary and run the playbook:

```sh
mise run build:armv6
mise run deploy
```

`mise run deploy` runs `scripts/deploy.sh`, which invokes
`ansible-playbook ansible/playbooks/weather-pi.yml`. It installs and configures:

- `/usr/bin/weather-pi`
- `/etc/weather-pi/greeter.toml`, `/etc/weather-pi/countdown.toml` and
  `/etc/weather-pi/counter.toml`
- `/usr/share/weather-pi/*.bmp`
- `/etc/systemd/system/weather-pi.service`, running `weather_pi_app` (default
  `greeter`)
- optionally `/etc/weather-pi/homeassistant.toml` when MQTT broker variables
  are configured
- `unattended-upgrades`, `/etc/apt/apt.conf.d/20auto-upgrades` and
  `/etc/apt/apt.conf.d/52unattended-upgrades-local`, including a scheduled
  automatic reboot at 02:00 when updates require one
- `/etc/reverse-ssh/id_ed25519` (generated once if missing),
  `/etc/reverse-ssh/known_hosts` and `/etc/systemd/system/reverse-ssh.service`

It enables and starts `weather-pi.service`, `reverse-ssh.service`,
`apt-daily.timer` and `apt-daily-upgrade.timer`.

The playbook prints the device's reverse SSH public key. If it is not enrolled
on the VPS yet, add `/etc/reverse-ssh/id_ed25519.pub` (readable on the Pi with
`sudo cat /etc/reverse-ssh/id_ed25519.pub`) to the forwarding account's
`authorized_keys` with the VPS-side `restrict,port-forwarding,permitlisten`
options. The VPS is not managed by this repository.

Override the inventory path when needed:

```nu
$env.WEATHER_PI_INVENTORY = "ansible/inventory.pi.yml"; mise run deploy
```

Check the services with:

```sh
ssh weather-pi 'systemctl status weather-pi.service reverse-ssh.service'
ssh weather-pi 'sudo journalctl -u reverse-ssh.service -n 50 --no-pager'
```

The binary reports its version and target architecture:

```sh
weather-pi --version
```

## Configuration

The application reads its configuration from `/etc/weather-pi`:

- `/etc/weather-pi/greeter.toml`
- `/etc/weather-pi/countdown.toml`
- `/etc/weather-pi/counter.toml` (`initial_count`; the counter is kept in
  memory and resets on restart)
- optionally `/etc/weather-pi/homeassistant.toml` (see below; sample in
  `assets/homeassistant.toml`)

Releases before the rename used `/etc/skyscreen`; that directory is still read
as a fallback with a deprecation warning for one release.

## Home Assistant integration

The optional MQTT integration publishes Home Assistant MQTT discovery payloads
and state updates, and listens for commands. It is enabled only when
`/etc/weather-pi/homeassistant.toml` exists; without it the apps run as before.

In Home Assistant, enable the MQTT integration and a broker (for example the
Mosquitto add-on). Create a dedicated broker user, then configure the Pi via
your Ansible inventory:

```yaml
weather_pi_app: counter
weather_pi_homeassistant_broker_host: homeassistant.local
weather_pi_homeassistant_broker_port: 1883
weather_pi_homeassistant_username: weather-pi
weather_pi_homeassistant_password: change-me
```

`weather_pi_app` can be `greeter`, `countdown` or `counter`. The password is
written to `/etc/weather-pi/homeassistant.toml` with mode `0640` owned by
`root:weather-pi`; consider storing the inventory with Ansible Vault.

With discovery enabled, Home Assistant creates a `Weather Pi` device with:

- a **Running** binary sensor that stays on while the MQTT connection is
  alive, and goes off via the broker's last-will message if the binary or its
  network connection dies;
- while the `counter` app is selected: a **Counter** sensor and an
  **Increment counter** button. Pressing the button (or calling
  `button.press`) publishes `PRESS` to `<base_topic>/counter/increment`
  (default `weather-pi/counter/increment`), and the app increments the number
  on the e-ink display and publishes the new value to
  `<base_topic>/counter/state`.

State and command topics use the configured `base_topic` (default
`weather-pi`), including the availability topic `<base_topic>/status`
(`online`/`offline`, retained). Discovery uses the configured
`discovery_prefix` (default `homeassistant`), which must differ from
`base_topic` so the status and birth topics do not collide. Limit the broker
user with ACLs to `<base_topic>/#` plus its own discovery topics if desired.
The Pi currently uses plain MQTT on the local network without TLS, so keep the
broker on the LAN rather than exposing it publicly.
