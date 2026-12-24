#!/usr/bin/env bash
# Install the weather-pi binary, configuration, assets and systemd unit on a
# Raspberry Pi running Raspberry Pi OS over SSH, then restart the service.
#
# Build the armhf binary first with `mise run build:armv6`.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

HOST="${WEATHER_PI_HOST:-weather-pi}"
BINARY="${WEATHER_PI_BINARY:-target/arm-unknown-linux-gnueabihf/release/weather-pi}"

die() {
    echo "deploy.sh: $*" >&2
    exit 1
}

for tool in ssh rsync; do
    command -v "$tool" >/dev/null 2>&1 || die "required tool '$tool' is not installed"
done
[[ -x "$BINARY" ]] || die "missing $BINARY; run 'mise run build:armv6' first"

ssh_opts=(-o BatchMode=yes -o ConnectTimeout=10)
if [[ -n "${WEATHER_PI_SSH_OPTS:-}" ]]; then
    read -r -a extra_opts <<<"$WEATHER_PI_SSH_OPTS"
    ssh_opts+=("${extra_opts[@]}")
fi

ssh_cmd=(ssh "${ssh_opts[@]}" "$HOST")

rsync_rsh="ssh"
for opt in "${ssh_opts[@]}"; do
    printf -v quoted '%q' "$opt"
    rsync_rsh+=" $quoted"
done
rsync_cmd=(rsync -a --chown=root:root --rsync-path="sudo -n rsync" -e "$rsync_rsh")

echo "==> Checking $HOST over SSH"
if ! "${ssh_cmd[@]}" true; then
    die "cannot reach '$HOST' over SSH; check the host alias and that the device is online"
fi

echo "==> Creating directories and service user"
"${ssh_cmd[@]}" 'bash -s' <<'REMOTE'
set -e
sudo -n mkdir -p /etc/weather-pi /usr/share/weather-pi
if ! id -u weather-pi >/dev/null 2>&1; then
    sudo -n useradd --system --home-dir /var/lib/weather-pi --create-home \
        --shell /usr/sbin/nologin weather-pi
fi
for group in spi gpio; do
    if getent group "$group" >/dev/null; then
        sudo -n usermod -aG "$group" weather-pi
    fi
done
REMOTE

echo "==> Installing binary"
"${rsync_cmd[@]}" --chmod=F755 "$BINARY" "$HOST:/tmp/weather-pi"
"${ssh_cmd[@]}" 'sudo -n install -D -m 0755 /tmp/weather-pi /usr/bin/weather-pi && rm -f /tmp/weather-pi'

echo "==> Installing configuration, assets and service"
"${rsync_cmd[@]}" assets/greeter.toml assets/countdown.toml "$HOST:/etc/weather-pi/"
"${rsync_cmd[@]}" assets/heart.bmp assets/heart_full.bmp assets/dickbutt.bmp "$HOST:/usr/share/weather-pi/"
"${rsync_cmd[@]}" assets/weather-pi.service "$HOST:/etc/systemd/system/weather-pi.service"

echo "==> Enabling and restarting weather-pi.service"
if ! "${ssh_cmd[@]}" 'sudo -n systemctl daemon-reload && sudo -n systemctl enable weather-pi.service && sudo -n systemctl restart weather-pi.service && sudo -n systemctl is-active --quiet weather-pi.service'; then
    "${ssh_cmd[@]}" 'sudo -n systemctl status --no-pager --lines=20 weather-pi.service' || true
    die "weather-pi.service failed to start"
fi

echo "==> Deployed to $HOST"
