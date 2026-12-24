# Weather PI

Control software for a Raspberry Pi Zero with a Waveshare e-ink display. The
application watches the local network and draws the result on the panel.

## Requirements

- [mise](https://mise.jdx.dev/) for the task runner and `cross`.
- [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the nightly the code
  needs; the first build downloads it automatically.
- Docker or Podman for `cross` when building the armhf binary.
- A Raspberry Pi running Raspberry Pi OS (32-bit) with WiFi and SSH already
  configured, for example through Raspberry Pi Imager's OS customisation.

## Flashing the SD card

Use a normal Raspberry Pi OS Lite (32-bit) image. In Raspberry Pi Imager's
customisation dialog set:

- hostname, e.g. `weather-pi`
- username `weather-pi` (or set `WEATHER_PI_HOST=user@host` when deploying)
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
mise run deploy       # copy binary, config, assets and service over SSH
```

`./build.sh` remains as a wrapper around `mise run build:armv6`.

## Installing on the Pi

```sh
mise run build:armv6
mise run deploy
```

`deploy` uses the SSH host alias `weather-pi` by default. Override it with:

```sh
WEATHER_PI_HOST=weather-pi.local mise run deploy
WEATHER_PI_HOST=pi@weather-pi.local mise run deploy
WEATHER_PI_SSH_OPTS="-i ~/.ssh/weather_pi" mise run deploy
```

It installs:

- `/usr/bin/weather-pi`
- `/etc/weather-pi/greeter.toml` and `/etc/weather-pi/countdown.toml`
- `/usr/share/weather-pi/*.bmp`
- `/etc/systemd/system/weather-pi.service`

and enables/restarts `weather-pi.service`, which runs `weather-pi greeter` as
the `weather-pi` user.

Check the service with:

```sh
ssh weather-pi 'systemctl status weather-pi.service'
```

The binary reports its version and target triple:

```sh
weather-pi --version
```

## Configuration

The application reads its configuration from `/etc/weather-pi`:

- `/etc/weather-pi/greeter.toml`
- `/etc/weather-pi/countdown.toml`

Releases before the rename used `/etc/skyscreen`; that directory is still read
as a fallback with a deprecation warning for one release.
