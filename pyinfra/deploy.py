"""Deploy the weather-pi application with pyinfra.

Equivalent to the Ansible ``weather_pi_app`` role / ``playbooks/deploy.yml``.
"""

from __future__ import annotations

import os
from pathlib import Path

from pyinfra.operations import files, systemd
from pyinfra.operations.util import any_changed

REPO_ROOT = Path(__file__).resolve().parent.parent
ASSETS_DIR = REPO_ROOT / "assets"
BINARY = REPO_ROOT / "target/arm-unknown-linux-gnueabihf/release/weather-pi"

if not BINARY.is_file() or not os.access(BINARY, os.X_OK):
    raise RuntimeError(f"Missing {BINARY}; run 'mise run build:armv6' first")

files.directory(
    name="Create weather-pi configuration directory",
    path="/etc/weather-pi",
    present=True,
    user="root",
    group="root",
    mode="0755",
)

files.directory(
    name="Create weather-pi asset directory",
    path="/usr/share/weather-pi",
    present=True,
    user="root",
    group="root",
    mode="0755",
)

changed_ops = [
    files.put(
        name="Install weather-pi binary",
        src=str(BINARY),
        dest="/usr/bin/weather-pi",
        user="root",
        group="root",
        mode="0755",
    ),
]

for config_name in ("greeter.toml", "countdown.toml"):
    changed_ops.append(
        files.put(
            name=f"Install weather-pi configuration {config_name}",
            src=str(ASSETS_DIR / config_name),
            dest=f"/etc/weather-pi/{config_name}",
            user="root",
            group="root",
            mode="0644",
        ),
    )

for bmp_path in sorted(ASSETS_DIR.glob("*.bmp")):
    changed_ops.append(
        files.put(
            name=f"Install weather-pi asset {bmp_path.name}",
            src=str(bmp_path),
            dest=f"/usr/share/weather-pi/{bmp_path.name}",
            user="root",
            group="root",
            mode="0644",
        ),
    )

unit_op = files.put(
    name="Install weather-pi systemd unit",
    src=str(ASSETS_DIR / "weather-pi.service"),
    dest="/etc/systemd/system/weather-pi.service",
    user="root",
    group="root",
    mode="0644",
)
changed_ops.append(unit_op)

systemd.daemon_reload(
    name="Reload systemd after weather-pi unit change",
    _if=unit_op.did_change,
)

systemd.service(
    name="Enable and start weather-pi.service",
    service="weather-pi.service",
    running=True,
    enabled=True,
)

systemd.service(
    name="Restart weather-pi.service after changes",
    service="weather-pi.service",
    running=True,
    restarted=True,
    _if=any_changed(*changed_ops),
)
