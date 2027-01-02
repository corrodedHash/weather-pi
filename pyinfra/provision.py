"""Provision the weather-pi system with pyinfra.

Runs the unattended upgrades, SD-card preservation, reverse SSH and weather-pi
system setup. Set ``WEATHER_PI_SKIP_ROLES`` to a comma-separated list of role
names to skip roles.
"""

from __future__ import annotations

import os
import re
import shlex
from pathlib import Path

from pyinfra import config, host, logger
from pyinfra.facts.deb import DebPackages
from pyinfra.facts.files import File, FileContents, FindFiles
from pyinfra.facts.server import Groups, Mounts
from pyinfra.operations import apt, files, python, server, systemd
from pyinfra.operations.util import any_changed

config.JINJA_ENV_KWARGS = {"trim_blocks": True}

TEMPLATES = Path(__file__).resolve().parent / "templates"
ROLE_NAMES = ("unattended_upgrades", "sd_preservation", "reverse_ssh", "weather_pi")
SKIP_ROLES = {
    role.strip()
    for role in os.environ.get("WEATHER_PI_SKIP_ROLES", "").split(",")
    if role.strip()
}
if unknown_roles := SKIP_ROLES.difference(ROLE_NAMES):
    raise ValueError(
        f"Unknown WEATHER_PI_SKIP_ROLES value(s): {', '.join(sorted(unknown_roles))}; "
        f"expected one of {', '.join(ROLE_NAMES)}"
    )


def _setting(key: str, default):
    value = host.data.get(key, default)
    return default if value is None else value


def _bool(value) -> bool:
    if isinstance(value, str):
        return value.strip().lower() in {"1", "true", "yes", "on"}
    return bool(value)


def _dir(path: str, mode: str = "0755", group: str = "root") -> None:
    files.directory(name=f"Create {path}", path=path, present=True, user="root", group=group, mode=mode)


def _template(template: str, dest: str, **kwargs):
    return files.template(
        name=f"Install {dest}",
        src=str(TEMPLATES / template),
        dest=dest,
        user="root",
        group=kwargs.pop("group", "root"),
        mode=kwargs.pop("mode", "0644"),
        **kwargs,
    )


def _install(*packages: str, **kwargs):
    missing = [package for package in packages if package not in host.get_fact(DebPackages)]
    if missing:
        return apt.packages(name=f"Install {', '.join(missing)}", packages=missing, **kwargs)
    return None


def _service(service: str, *, name: str | None = None, **kwargs):
    kwargs.setdefault("running", True)
    return systemd.service(name=name or f"Manage {service}", service=service, **kwargs)


def provision_unattended_upgrades() -> None:
    _install("unattended-upgrades", update=True)
    _template(
        "20auto-upgrades.j2", "/etc/apt/apt.conf.d/20auto-upgrades",
        unattended_upgrades_update_package_lists_interval=_setting(
            "unattended_upgrades_update_package_lists_interval", 7
        ),
    )
    _template(
        "52unattended-upgrades-local.j2", "/etc/apt/apt.conf.d/52unattended-upgrades-local",
        unattended_upgrades_automatic_reboot=_bool(
            _setting("unattended_upgrades_automatic_reboot", True)
        ),
        unattended_upgrades_automatic_reboot_time=_setting(
            "unattended_upgrades_automatic_reboot_time", "02:00"
        ),
    )
    for timer in ("apt-daily.timer", "apt-daily-upgrade.timer"):
        _service(timer, name=f"Enable and start {timer}", enabled=True)


def provision_sd_preservation() -> None:
    fstab = str(_setting("sd_preservation_fstab_path", "/etc/fstab"))
    commit_interval = str(_setting("sd_preservation_root_commit_interval", 600))
    journal_size = str(_setting("sd_preservation_journal_runtime_max_use", "32M"))
    tmp_sizes = {
        "/tmp": str(_setting("sd_preservation_tmp_size", "32M")),
        "/var/tmp": str(_setting("sd_preservation_var_tmp_size", "16M")),
    }

    packages = host.get_fact(DebPackages)
    has_rpi_swap = "rpi-swap" in packages
    native_zram = has_rpi_swap or "systemd-zram-generator" in packages
    unit_args = [r"\(", "-name", "zramswap.service", "-o", "-name", "dphys-swapfile.service", r"\)"]
    installed_services = {
        Path(path).name
        for directory in ("/etc/systemd/system", "/usr/lib/systemd/system", "/lib/systemd/system")
        for path in host.get_fact(FindFiles, path=directory, maxdepth=1, args=unit_args)
    }

    if native_zram:
        if "zramswap.service" in installed_services:
            _service(
                "zramswap.service", name="Disable conflicting zram-tools service",
                running=False, enabled=False,
            )
        if has_rpi_swap:
            _dir("/etc/rpi/swap.conf.d")
            _template("rpi-swap.conf.j2", "/etc/rpi/swap.conf.d/10-weather-pi-sd.conf")
    else:
        zram_install = _install("zram-tools", update=True, cache_time=3600)
        if zram_install is not None:
            systemd.daemon_reload(
                name="Reload systemd after installing zram-tools",
                _if=zram_install.did_change,
            )
        zram_config = _template(
            "zramswap.j2", "/etc/default/zramswap",
            sd_preservation_zram_algorithm=_setting("sd_preservation_zram_algorithm", "zstd"),
            sd_preservation_zram_percent=_setting("sd_preservation_zram_percent", 50),
            sd_preservation_zram_priority=_setting("sd_preservation_zram_priority", 100),
        )
        _service("zramswap.service", name="Enable and start zramswap.service", enabled=True)
        _service(
            "zramswap.service", name="Restart zramswap.service after configuration change",
            restarted=True, _if=zram_config.did_change,
        )

    if "dphys-swapfile.service" in installed_services:
        _service(
            "dphys-swapfile.service", name="Disable swap file service on the SD card",
            running=False, enabled=False,
        )

    _dir("/etc/systemd/journald.conf.d")
    journald_config = _template(
        "journald-sd.conf.j2", "/etc/systemd/journald.conf.d/10-weather-pi-sd.conf",
        sd_preservation_journal_runtime_max_use=journal_size,
    )
    _service(
        "systemd-journald.service", name="Restart systemd-journald after configuration change",
        restarted=True, _if=journald_config.did_change,
    )

    lines = host.get_fact(FileContents, path=fstab) or []
    root_line = next(
        (line for line in lines if re.search(r"^\s*[^#\s]\S*\s+/\s+ext4\s+", line)), ""
    )
    if not root_line:
        raise ValueError(
            f"No ext4 entry for / found in {fstab}; refusing to guess root mount options."
        )

    options = root_line.split()[3].split(",")
    updated_options = list(options)
    if "noatime" not in updated_options:
        updated_options.append("noatime")
    commit_index = next((i for i, o in enumerate(updated_options) if o.startswith("commit=")), None)
    desired_commit = f"commit={commit_interval}"
    if commit_index is None:
        updated_options.append(desired_commit)
    else:
        updated_options[commit_index] = desired_commit
    root_ops = []
    if updated_options != options:
        root_ops.append(
            files.replace(
                name="Update root mount options",
                path=fstab,
                text=r"^([[:space:]]*[^[:space:]]+[[:space:]]+/[[:space:]]+ext4[[:space:]]+)[^[:space:]]+",
                replace=rf"\1{','.join(updated_options)}",
                backup=True,
                extended_regex=True,
            )
        )

    for mount_path, size in tmp_sizes.items():
        files.line(
            name=f"Ensure {mount_path} is a tmpfs entry in {fstab}",
            path=fstab,
            line=rf"^[[:space:]]*[^[:space:]]+[[:space:]]+{mount_path}[[:space:]]+",
            replace=(
                f"tmpfs {mount_path} tmpfs "
                f"defaults,noatime,nosuid,nodev,mode=1777,size={size} 0 0"
            ),
            backup=True,
            ensure_newline=True,
            extended_regex=True,
        )

    mounts = host.get_fact(Mounts)
    for mount_path in tmp_sizes:
        if mounts.get(mount_path, {}).get("type") != "tmpfs":
            server.shell(name=f"Mount {mount_path}", commands=[shlex.join(["mount", mount_path])])

    if root_ops:
        server.shell(
            name="Remount root filesystem",
            commands=["mount -o remount /"],
            _if=any_changed(*root_ops),
        )


REVERSE_SSH_ERROR = (
    "Set reverse_ssh_host, reverse_ssh_user, reverse_ssh_remote_port and "
    "reverse_ssh_host_key (or reverse_ssh_known_hosts) in the inventory."
)


def _port(value) -> int:
    try:
        port = int(value)
    except (TypeError, ValueError):
        raise ValueError(REVERSE_SSH_ERROR) from None
    if not 1 <= port <= 65535:
        raise ValueError(REVERSE_SSH_ERROR)
    return port


def _show_public_key(path: str) -> bool:
    lines = host.get_fact(FileContents, path=path)
    if lines:
        logger.info(
            "Reverse-SSH public key (enroll on the VPS if not done already): %s",
            "\n".join(lines).strip(),
        )
    return False


def provision_reverse_ssh() -> None:
    remote_host = str(_setting("reverse_ssh_host", "")).strip()
    remote_user = str(_setting("reverse_ssh_user", "")).strip()
    port = _port(_setting("reverse_ssh_port", 22))
    remote_port = _port(_setting("reverse_ssh_remote_port", ""))
    remote_host_key = str(_setting("reverse_ssh_host_key", "")).strip()
    known_hosts = str(_setting("reverse_ssh_known_hosts", "")).strip()
    if not (remote_host and remote_user and (remote_host_key or known_hosts)):
        raise ValueError(REVERSE_SSH_ERROR)

    service_name = str(_setting("reverse_ssh_service_name", "reverse-ssh"))
    service_user = str(_setting("reverse_ssh_service_user", "reverse-ssh"))
    service_group = str(_setting("reverse_ssh_service_group", "reverse-ssh"))
    state_dir = str(_setting("reverse_ssh_state_dir", "/etc/reverse-ssh"))
    identity = str(_setting("reverse_ssh_identity_file", f"{state_dir}/id_ed25519"))
    known_hosts_file = str(_setting("reverse_ssh_known_hosts_file", f"{state_dir}/known_hosts"))
    hostname = str(_setting("inventory_hostname", host.name))
    remote_bind = str(_setting("reverse_ssh_remote_bind", "127.0.0.1"))
    local_host = str(_setting("reverse_ssh_local_host", "localhost"))
    local_port = _setting("reverse_ssh_local_port", 22)

    server.group(name="Create reverse-ssh service group", group=service_group, system=True)
    server.user(
        name="Create reverse-ssh service user", user=service_user, group=service_group,
        system=True, shell="/usr/sbin/nologin", home="/nonexistent",
        create_home=False, ensure_home=False,
    )
    _dir(state_dir, mode="0750", group=service_group)

    if not host.get_fact(File, path=identity):
        server.shell(name="Generate reverse-ssh identity", commands=[
            shlex.join((
                "ssh-keygen", "-q", "-t", "ed25519", "-N", "",
                "-C", f"reverse-ssh@{hostname}", "-f", identity,
            ))
        ])

    for path, mode in ((identity, "0600"), (f"{identity}.pub", "0644")):
        files.file(
            name=f"Secure {Path(path).name}", path=path,
            user=service_user, group=service_group, mode=mode,
        )

    python.call(name="Show reverse-ssh public key", function=_show_public_key, path=f"{identity}.pub")

    ssh_vars = dict(
        reverse_ssh_host=remote_host, reverse_ssh_port=port, reverse_ssh_user=remote_user,
        reverse_ssh_remote_bind=remote_bind, reverse_ssh_remote_port=remote_port,
        reverse_ssh_local_host=local_host, reverse_ssh_local_port=local_port,
    )
    known_hosts_op = _template(
        "known_hosts.j2", known_hosts_file, mode="0640", group=service_group, **ssh_vars,
        reverse_ssh_host_key=remote_host_key, reverse_ssh_known_hosts=known_hosts,
    )
    unit_op = _template(
        "reverse-ssh.service.j2", f"/etc/systemd/system/{service_name}.service", **ssh_vars,
        reverse_ssh_service_user=service_user, reverse_ssh_service_group=service_group,
        reverse_ssh_identity_file=identity, reverse_ssh_known_hosts_file=known_hosts_file,
    )
    systemd.daemon_reload(
        name="Reload systemd after reverse-ssh unit change", _if=unit_op.did_change
    )
    _service(f"{service_name}.service", name="Enable and start reverse-ssh.service", enabled=True)
    _service(
        f"{service_name}.service", name="Restart reverse-ssh.service after changes",
        restarted=True, _if=any_changed(known_hosts_op, unit_op),
    )


def provision_weather_pi() -> None:
    # Keep the service account distinct from the Imager login user (weather-pi).
    service_user = str(_setting("weather_pi_service_user", "weather-pi-svc"))
    service_group = str(_setting("weather_pi_service_group", "weather-pi-svc"))
    hardware_groups = _setting("weather_pi_hardware_groups", ["spi", "gpio"])
    boot_config_paths = _setting(
        "weather_pi_boot_config_paths", ["/boot/firmware/config.txt", "/boot/config.txt"]
    )

    _install("iputils-ping", update=True)

    existing_groups = set(host.get_fact(Groups))
    available_groups = [group for group in hardware_groups if group in existing_groups]
    server.group(name="Create weather-pi service group", group=service_group, system=True)
    server.user(
        name="Create weather-pi service user", user=service_user, group=service_group,
        system=True, home="/var/lib/weather-pi", create_home=True, shell="/usr/sbin/nologin",
        groups=available_groups or None, append=True,
    )

    boot_config = next(
        (path for path in boot_config_paths if host.get_fact(File, path=path)), None
    )
    if boot_config is None:
        raise ValueError(f"No boot configuration found in {', '.join(boot_config_paths)}")
    boot_lines = host.get_fact(FileContents, path=boot_config) or []
    if not any(re.match(r"^[ \t]*dtparam=spi=on[ \t]*$", line) for line in boot_lines):
        spi_op = files.block(
            name="Enable SPI in the boot configuration", path=boot_config,
            content="[all]\ndtparam=spi=on",
            marker="# {mark} PYINFRA MANAGED BLOCK weather-pi SPI",
        )
        server.reboot(
            name="Reboot to apply boot configuration", reboot_timeout=300,
            _if=spi_op.did_change,
        )

    for directory in ("/etc/weather-pi", "/usr/share/weather-pi"):
        _dir(directory)


for name, provision in (
    ("unattended_upgrades", provision_unattended_upgrades),
    ("sd_preservation", provision_sd_preservation),
    ("reverse_ssh", provision_reverse_ssh),
    ("weather_pi", provision_weather_pi),
):
    if name not in SKIP_ROLES:
        provision()
