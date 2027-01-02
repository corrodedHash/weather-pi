"""Pyinfra inventory that reuses the existing Ansible inventory.

The file is a Python inventory for pyinfra, but it does not duplicate the host
or reverse-SSH settings: it reads ``ansible/inventory.yml`` (or the file named
by ``WEATHER_PI_INVENTORY``) and translates the Ansible connection/variable
names into pyinfra's host data.
"""

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

import yaml

REPO_ROOT = Path(__file__).resolve().parent.parent
ANSIBLE_DIR = REPO_ROOT / "ansible"

# Variables copied from the Ansible inventory into pyinfra host data.
# Leading underscore: pyinfra treats every non-underscore top-level tuple/list as
# an inventory group.
_REVERSE_SSH_VARS = (
    "reverse_ssh_host",
    "reverse_ssh_port",
    "reverse_ssh_user",
    "reverse_ssh_remote_bind",
    "reverse_ssh_remote_port",
    "reverse_ssh_local_host",
    "reverse_ssh_local_port",
    "reverse_ssh_host_key",
    "reverse_ssh_known_hosts",
)


def _fail(message: str) -> None:
    raise SystemExit(f"inventory.py: {message}")


def _inventory_path() -> Path:
    configured = os.environ.get("WEATHER_PI_INVENTORY")
    if not configured:
        return ANSIBLE_DIR / "inventory.yml"

    path = Path(configured).expanduser()
    if not path.is_absolute():
        path = REPO_ROOT / path
    return path


def _load_file(path: Path) -> dict[str, Any]:
    try:
        data = yaml.safe_load(path.read_text()) or {}
    except OSError as exc:
        _fail(f"cannot read inventory '{path}': {exc}")
    except yaml.YAMLError as exc:
        _fail(f"invalid YAML in inventory '{path}': {exc}")

    if not isinstance(data, dict):
        _fail(f"inventory '{path}' must be a YAML mapping")
    return data


def _collect_hosts(data: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """Collect hosts and inherited vars from the common Ansible YAML shapes."""

    hosts: dict[str, dict[str, Any]] = {}

    def walk(node: dict[str, Any], inherited: dict[str, Any]) -> None:
        group_vars = dict(inherited)
        local_vars = node.get("vars")
        if isinstance(local_vars, dict):
            group_vars.update(local_vars)

        host_map = node.get("hosts")
        if isinstance(host_map, dict):
            for name, values in host_map.items():
                host_vars = dict(group_vars)
                if isinstance(values, dict):
                    host_vars.update(values)
                hosts.setdefault(str(name), {}).update(host_vars)

        for key, value in node.items():
            if key in {"hosts", "vars"} or not isinstance(value, dict):
                continue
            walk(value, group_vars)

    for root in data.values():
        if isinstance(root, dict):
            walk(root, {})

    return hosts


def _host_data(name: str, ansible_vars: dict[str, Any], inventory_path: Path) -> dict[str, Any]:
    merged = dict(ansible_vars)

    # Ansible also supports adjacent host_vars/<name>.yml. Pick up any values
    # there (for example reverse-SSH settings) if present.
    host_vars_file = inventory_path.parent / "host_vars" / f"{name}.yml"
    if host_vars_file.is_file():
        file_vars = _load_file(host_vars_file)
        if isinstance(file_vars, dict):
            merged.update(file_vars)

    data: dict[str, Any] = {
        "_sudo": True,
        "inventory_hostname": name,
    }

    host = merged.get("ansible_host", name)
    if host is not None:
        data["ssh_hostname"] = str(host)
    if merged.get("ansible_user"):
        data["ssh_user"] = str(merged["ansible_user"])
    if merged.get("ansible_port") not in (None, ""):
        data["ssh_port"] = int(merged["ansible_port"])
    if merged.get("ansible_ssh_private_key_file"):
        data["ssh_key"] = str(merged["ansible_ssh_private_key_file"])
    if merged.get("ansible_ssh_known_hosts_file"):
        data["ssh_known_hosts_file"] = str(merged["ansible_ssh_known_hosts_file"])

    for key in _REVERSE_SSH_VARS:
        if key in merged and merged[key] is not None:
            data[key] = merged[key]

    return data


def build_inventory() -> list[tuple[str, dict[str, Any]]]:
    path = _inventory_path()
    if not path.is_file():
        _fail(
            f"missing inventory '{path}'; copy your Ansible inventory to "
            "ansible/inventory.yml (or set WEATHER_PI_INVENTORY)"
        )

    data = _load_file(path)
    hosts = _collect_hosts(data)
    if not hosts:
        _fail(f"no hosts found in Ansible inventory '{path}'")
    if len(hosts) > 1:
        names = ", ".join(sorted(hosts))
        _fail(f"expected exactly one target host in '{path}', found: {names}")

    name, ansible_vars = next(iter(hosts.items()))
    return [(name, _host_data(name, ansible_vars, path))]


weather_pi = build_inventory()
