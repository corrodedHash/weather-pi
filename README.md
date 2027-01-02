# Weather PI

Control software for a Raspberry Pi Zero W with a Waveshare e-ink display. The
application watches the local network and draws the result on the panel.

The target device is a Raspberry Pi Zero W (the 512 MB Pi Zero with onboard
WiFi/Bluetooth; the Elpida `B4432BBPA-1D-F` RAM is stacked on the BCM2835 SoC).

## Requirements

- [mise](https://mise.jdx.dev/) for the task runner, `cross`, Ansible and the
  optional pyinfra trial deploy.
- The Ansible deploy runs with
  [Mitogen](https://mitogen.networkgenomics.com/) to avoid starting a fresh
  Python interpreter for every task on the Pi. Mitogen is pinned in
  `mise.toml` as a dependency of `ansible-core` and installed into its
  environment by `mise install`.
- [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the toolchain; the
  first build downloads it automatically.
- SDL2 development libraries (`libsdl2-dev` or equivalent) for the desktop
  simulator. Tests and the default build do not need SDL2.
- Podman for `mise run build:armv6` when building the armhf binary (the task
  selects Podman even if Docker is also installed).
- A Raspberry Pi Zero W running Raspberry Pi OS (32-bit) with WiFi, SSH and
  Python 3 already configured, for example through Raspberry Pi Imager's OS
  customisation plus the one-time Python install below.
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
mise run check        # cargo fmt/clippy/tests and Ansible lint
mise run lint:ansible # ansible-lint plus the command/raw allowlist
mise run sim          # run the greeter on the desktop simulator
mise run build:armv6  # release binary for armv6/armv7 (Pi Zero W, armhf)
mise run provision    # provision system setup on the Pi over SSH with Ansible
mise run deploy       # deploy the application to the Pi over SSH with Ansible
mise run provision:pyinfra  # trial the same provisioning with pyinfra
mise run deploy:pyinfra     # trial the same app deploy with pyinfra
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

On a fresh image, install Python 3 on the Pi once; Ansible modules need it.
The playbook does not install it automatically and fails with this instruction
if it is missing:

```sh
ssh weather-pi 'sudo apt-get update && sudo apt-get install -y python3'
```

Provision the Pi once, then deploy the application:

```sh
mise run build:armv6
mise run provision
mise run deploy
```

`mise run provision` runs `ansible/playbooks/provision.yml`, and
`mise run deploy` runs `ansible/playbooks/deploy.yml`. Both go through
`scripts/ansible.sh`, which installs the pinned collections from
`ansible/requirements.yml` and invokes `ansible-playbook` with Mitogen. The
playbooks enable `ansible.posix.profile_tasks`, so each run prints per-task
timings and a sorted `TASKS RECAP`.

Provisioning is the rare system-setup path. It installs and configures:

- the `weather-pi` service user and group, hardware groups and directories
- `iputils-ping` for the greeter watchdog and the SPI overlay enabled via
  `dtparam=spi=on` in `/boot/firmware/config.txt` (or `/boot/config.txt`); the
  playbook reboots once when the boot configuration changes
- `unattended-upgrades`, `/etc/apt/apt.conf.d/20auto-upgrades` (weekly
  package-list refresh) and `/etc/apt/apt.conf.d/52unattended-upgrades-local`,
  including a scheduled automatic reboot at 02:00 when updates require one
- zram swap: on releases with native zram support (`rpi-swap` or
  `systemd-zram-generator`), configures `rpi-swap` to keep swap in RAM and
  disables any conflicting `zramswap.service`; otherwise installs and
  configures `zram-tools` with `/etc/default/zramswap` (the SD-card
  `dphys-swapfile` swap service is disabled when present)
- `/etc/systemd/journald.conf.d/10-weather-pi-sd.conf` with a volatile, capped
  journal
- `/etc/fstab` root options `noatime,commit=600`, plus tmpfs entries for
  `/tmp` and `/var/tmp`
- `/etc/reverse-ssh/id_ed25519` (generated once if missing),
  `/etc/reverse-ssh/known_hosts` and `/etc/systemd/system/reverse-ssh.service`

It enables and starts `reverse-ssh.service`, `apt-daily.timer` and
`apt-daily-upgrade.timer` (plus `zramswap.service` on releases without native
zram support).

Deploying is the common path. It installs and configures:

- `/usr/bin/weather-pi`
- `/etc/weather-pi/greeter.toml` and `/etc/weather-pi/countdown.toml`
- `/usr/share/weather-pi/*.bmp`
- `/etc/systemd/system/weather-pi.service`

It enables and starts `weather-pi.service` and restarts it when the binary,
configuration, assets or unit change.

Roles are tagged with their role name. To provision the Pi before the reverse
SSH tunnel is set up, skip that role:

```sh
mise run provision --skip-tags reverse_ssh
```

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

## Trying the pyinfra equivalent

`pyinfra/` is a parallel implementation of the same provisioning and app deploy
for a one-off comparison. It does not replace the Ansible playbooks or tasks,
and needs no Python on the Pi.

`pyinfra/inventory.py` reuses `ansible/inventory.yml` (or the file selected by
`WEATHER_PI_INVENTORY`) and translates its Ansible connection and reverse-SSH
settings, so there is no second inventory to maintain. The pyinfra templates
and managed markers intentionally match the Ansible output, making a dry run
against an already-provisioned Pi close to a no-op.

Preview the app deploy first:

```sh
mise run build:armv6
mise run deploy:pyinfra -- --dry --diff
```

Then run it for real. Pyinfra asks for confirmation before applying changes;
pass `-y` to skip the prompt:

```sh
mise run deploy:pyinfra
```

Provisioning is available the same way:

```sh
mise run provision:pyinfra -- --dry --diff
mise run provision:pyinfra
```

To skip a provisioning role, set `WEATHER_PI_SKIP_ROLES` to a comma-separated
list of role names (`unattended_upgrades`, `sd_preservation`, `reverse_ssh`,
`weather_pi`):

```sh
WEATHER_PI_SKIP_ROLES=reverse_ssh mise run provision:pyinfra
```

`mise run lint:pyinfra` syntax-checks the pyinfra scripts and runs as part of
`mise run check`.

## Configuration

The application reads its configuration from `/etc/weather-pi`:

- `/etc/weather-pi/greeter.toml`
- `/etc/weather-pi/countdown.toml`

Releases before the rename used `/etc/skyscreen`; that directory is still read
as a fallback with a deprecation warning for one release.

`greeter.toml` lists watched addresses in greeting precedence order as
`[[watched_ips]]` entries with `ip` and `name` fields. The first connected entry
wins; when none are connected the display stays blank.
