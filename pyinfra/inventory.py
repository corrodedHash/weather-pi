"""Pyinfra inventory for weather-pi.

Loads the committed ``pyinfra/inventory.yml`` (or the file named by
``WEATHER_PI_INVENTORY``), a mapping of one host name to pyinfra host data.
"""

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

import yaml

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_INVENTORY = Path(__file__).resolve().parent / "inventory.yml"


def _fail(message: str) -> None:
    raise SystemExit(f"inventory.py: {message}")


def _inventory_path() -> Path:
    configured = os.environ.get("WEATHER_PI_INVENTORY")
    if not configured:
        return DEFAULT_INVENTORY
    path = Path(configured).expanduser()
    return path if path.is_absolute() else REPO_ROOT / path


def build_inventory() -> list[tuple[str, dict[str, Any]]]:
    path = _inventory_path()
    if not path.is_file():
        _fail(
            f"missing inventory '{path}'; create pyinfra/inventory.yml "
            "or set WEATHER_PI_INVENTORY"
        )

    try:
        data = yaml.safe_load(path.read_text()) or {}
    except OSError as exc:
        _fail(f"cannot read inventory '{path}': {exc}")
    except yaml.YAMLError as exc:
        _fail(f"invalid YAML in inventory '{path}': {exc}")
    if not isinstance(data, dict):
        _fail(f"inventory '{path}' must be a YAML mapping")
    if len(data) != 1:
        names = ", ".join(sorted(str(name) for name in data)) or "none"
        _fail(f"expected exactly one target host in '{path}', found: {names}")

    name, values = next(iter(data.items()))
    if not isinstance(values, dict):
        _fail(f"host '{name}' in '{path}' must be a mapping of host data")
    host_vars = dict(values)
    host_vars.setdefault("_sudo", True)
    host_vars.setdefault("inventory_hostname", str(name))
    return [(str(name), host_vars)]


weather_pi = build_inventory()
