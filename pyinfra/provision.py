"""Provision the weather-pi system with pyinfra.

Equivalent to the Ansible ``provision.yml`` playbook and its four roles:
unattended_upgrades, sd_preservation, reverse_ssh and weather_pi.

Set ``WEATHER_PI_SKIP_ROLES=reverse_ssh`` (comma-separated role names) to skip
roles, mirroring ``--skip-tags``.
"""

from __future__ import annotations

import os
import re
import shlex
from pathlib import Path

from pyinfra import config, host, logger
from pyinfra.api import FactBase
from pyinfra.facts.deb import DebPackages
from pyinfra.facts.files import File, FileContents
from pyinfra.facts.server import Groups, Mounts
from pyinfra.operations import apt, files, python, server, systemd
from pyinfra.operations.util import any_changed

TEMPLATES_DIR = Path(__file__).resolve().parent / "templates"


def _jinja_bool(value) -> bool:
    if isinstance(value, str):
        return value.strip().lower() in {"1", "true", "yes", "on"}
    return bool(value)


# Match Ansible's template module defaults/filters so an Ansible-provisioned
# Pi is a no-op on the first pyinfra trial run.
config.JINJA_ENV_KWARGS = {
    "trim_blocks": True,
    "keep_trailing_newline": True,
}
config.JINJA_FILTERS = {"bool": _jinja_bool}

ROLE_NAMES = {"unattended_upgrades", "sd_preservation", "reverse_ssh", "weather_pi"}
SKIP_ROLES = {
    role.strip()
    for role in os.environ.get("WEATHER_PI_SKIP_ROLES", "").split(",")
    if role.strip()
}
unknown_roles = SKIP_ROLES - ROLE_NAMES
if unknown_roles:
    raise ValueError(
        "Unknown WEATHER_PI_SKIP_ROLES value(s): "
        f"{', '.join(sorted(unknown_roles))}; expected one of {', '.join(sorted(ROLE_NAMES))}"
    )


class SwapPackageFiles(FactBase):
    """Return dpkg metadata files for the Pi's native zram implementations."""

    default = list

    def command(self) -> str:
        return (
            "find /var/lib/dpkg/info -maxdepth 1 -type f "
            "\\( -name 'rpi-swap.list' -o -name 'rpi-swap:*.list' "
            "-o -name 'systemd-zram-generator.list' "
            "-o -name 'systemd-zram-generator:*.list' \\) "
            "2>/dev/null || true"
        )

    def process(self, output: list[str]) -> list[str]:
        return [line.strip() for line in output if line.strip()]


class SwapUnitFiles(FactBase):
    """Return zram/dphys-swapfile unit files installed on disk."""

    default = list

    def command(self) -> str:
        return (
            "find /etc/systemd/system /usr/lib/systemd/system /lib/systemd/system "
            "-maxdepth 1 -type f "
            "\\( -name zramswap.service -o -name dphys-swapfile.service \\) "
            "2>/dev/null || true"
        )

    def process(self, output: list[str]) -> list[str]:
        return [line.strip() for line in output if line.strip()]


def setting(key: str, default):
    value = host.data.get(key, default)
    return default if value is None else value


def provision_unattended_upgrades() -> None:
    automatic_reboot = setting("unattended_upgrades_automatic_reboot", True)
    automatic_reboot_time = setting("unattended_upgrades_automatic_reboot_time", "02:00")
    update_interval = setting("unattended_upgrades_update_package_lists_interval", 7)

    if "unattended-upgrades" not in host.get_fact(DebPackages):
        apt.packages(
            name="Install unattended-upgrades",
            packages=["unattended-upgrades"],
            update=True,
        )

    files.template(
        name="Configure periodic APT updates and unattended upgrades",
        src=str(TEMPLATES_DIR / "20auto-upgrades.j2"),
        dest="/etc/apt/apt.conf.d/20auto-upgrades",
        user="root",
        group="root",
        mode="0644",
        unattended_upgrades_update_package_lists_interval=update_interval,
    )

    files.template(
        name="Configure unattended-upgrades reboot policy",
        src=str(TEMPLATES_DIR / "52unattended-upgrades-local.j2"),
        dest="/etc/apt/apt.conf.d/52unattended-upgrades-local",
        user="root",
        group="root",
        mode="0644",
        unattended_upgrades_automatic_reboot=automatic_reboot,
        unattended_upgrades_automatic_reboot_time=automatic_reboot_time,
    )

    for timer in ("apt-daily.timer", "apt-daily-upgrade.timer"):
        systemd.service(
            name=f"Enable and start {timer}",
            service=timer,
            running=True,
            enabled=True,
        )


def provision_sd_preservation() -> None:
    fstab_path = str(setting("sd_preservation_fstab_path", "/etc/fstab"))
    root_commit_interval = str(setting("sd_preservation_root_commit_interval", 600))
    journal_runtime_max_use = str(setting("sd_preservation_journal_runtime_max_use", "32M"))
    zram_algorithm = setting("sd_preservation_zram_algorithm", "zstd")
    zram_percent = setting("sd_preservation_zram_percent", 50)
    zram_priority = setting("sd_preservation_zram_priority", 100)
    tmp_size = str(setting("sd_preservation_tmp_size", "32M"))
    var_tmp_size = str(setting("sd_preservation_var_tmp_size", "16M"))

    package_files = host.get_fact(SwapPackageFiles)
    unit_files = host.get_fact(SwapUnitFiles)
    installed_services = {Path(path).name for path in unit_files}

    native_zram = bool(package_files)
    has_rpi_swap = any(
        re.match(r"^rpi-swap(:.*)?\.list$", Path(path).name) for path in package_files
    )

    if native_zram:
        if "zramswap.service" in installed_services:
            systemd.service(
                name="Disable conflicting zram-tools service",
                service="zramswap.service",
                running=False,
                enabled=False,
            )

        if has_rpi_swap:
            files.directory(
                name="Create rpi-swap drop-in directory",
                path="/etc/rpi/swap.conf.d",
                present=True,
                user="root",
                group="root",
                mode="0755",
            )
            files.template(
                name="Configure rpi-swap to keep swap in RAM",
                src=str(TEMPLATES_DIR / "rpi-swap.conf.j2"),
                dest="/etc/rpi/swap.conf.d/10-weather-pi-sd.conf",
                user="root",
                group="root",
                mode="0644",
            )
    else:
        if "zram-tools" not in host.get_fact(DebPackages):
            zram_install = apt.packages(
                name="Install zram-tools",
                packages=["zram-tools"],
                update=True,
                cache_time=3600,
            )
            systemd.daemon_reload(
                name="Reload systemd after installing zram-tools",
                _if=zram_install.did_change,
            )

        zram_config = files.template(
            name="Configure zram swap",
            src=str(TEMPLATES_DIR / "zramswap.j2"),
            dest="/etc/default/zramswap",
            user="root",
            group="root",
            mode="0644",
            sd_preservation_zram_algorithm=zram_algorithm,
            sd_preservation_zram_percent=zram_percent,
            sd_preservation_zram_priority=zram_priority,
        )

        systemd.service(
            name="Enable and start zramswap.service",
            service="zramswap.service",
            running=True,
            enabled=True,
        )

        systemd.service(
            name="Restart zramswap.service after configuration change",
            service="zramswap.service",
            running=True,
            restarted=True,
            _if=zram_config.did_change,
        )

    if "dphys-swapfile.service" in installed_services:
        systemd.service(
            name="Disable swap file service on the SD card",
            service="dphys-swapfile.service",
            running=False,
            enabled=False,
        )

    files.directory(
        name="Create journald drop-in directory",
        path="/etc/systemd/journald.conf.d",
        present=True,
        user="root",
        group="root",
        mode="0755",
    )

    journald_config = files.template(
        name="Configure volatile journald",
        src=str(TEMPLATES_DIR / "journald-sd.conf.j2"),
        dest="/etc/systemd/journald.conf.d/10-weather-pi-sd.conf",
        user="root",
        group="root",
        mode="0644",
        sd_preservation_journal_runtime_max_use=journal_runtime_max_use,
    )

    systemd.service(
        name="Restart systemd-journald after configuration change",
        service="systemd-journald.service",
        running=True,
        restarted=True,
        _if=journald_config.did_change,
    )

    fstab_lines = host.get_fact(FileContents, path=fstab_path) or []
    root_line = next(
        (
            line
            for line in fstab_lines
            if re.search(r"^\s*[^#\s]\S*\s+/\s+ext4\s+", line)
        ),
        "",
    )
    if not root_line:
        raise ValueError(
            f"No ext4 entry for / found in {fstab_path}; refusing to guess root mount options."
        )

    root_options = root_line.split()[3]
    option_list = root_options.split(",")
    root_ops = []

    if "noatime" not in option_list:
        root_ops.append(
            files.replace(
                name="Add noatime to root mount options",
                path=fstab_path,
                text=(
                    r"^([[:space:]]*[^[:space:]]+[[:space:]]+/[[:space:]]+"
                    r"ext4[[:space:]]+)([^[:space:]]+)(.*)$"
                ),
                replace=r"\1\2,noatime\3",
                backup=True,
                extended_regex=True,
            )
        )

    commit_option = next(
        (option for option in option_list if option.startswith("commit=")),
        None,
    )
    if commit_option != f"commit={root_commit_interval}":
        if commit_option is not None:
            root_ops.append(
                files.replace(
                    name="Update commit interval on root mount options",
                    path=fstab_path,
                    text=(
                        r"^([[:space:]]*[^[:space:]]+[[:space:]]+/[[:space:]]+"
                        r"ext4[[:space:]]+[^[:space:]]*?)commit=[^,[:space:]]*"
                    ),
                    replace=rf"\1commit={root_commit_interval}",
                    backup=True,
                    extended_regex=True,
                )
            )
        else:
            root_ops.append(
                files.replace(
                    name="Add commit interval to root mount options",
                    path=fstab_path,
                    text=(
                        r"^([[:space:]]*[^[:space:]]+[[:space:]]+/[[:space:]]+"
                        r"ext4[[:space:]]+)([^[:space:]]+)(.*)$"
                    ),
                    replace=rf"\1\2,commit={root_commit_interval}\3",
                    backup=True,
                    extended_regex=True,
                )
            )

    for mount_path, size in (("/tmp", tmp_size), ("/var/tmp", var_tmp_size)):
        files.line(
            name=f"Ensure {mount_path} is a tmpfs entry in /etc/fstab",
            path=fstab_path,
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
    for mount_path in ("/tmp", "/var/tmp"):
        if mounts.get(mount_path, {}).get("type") != "tmpfs":
            server.shell(
                name=f"Mount {mount_path}",
                commands=[shlex.join(["mount", mount_path])],
            )

    if root_ops:
        server.shell(
            name="Remount root filesystem",
            commands=["mount -o remount /"],
            _if=any_changed(*root_ops),
        )


def provision_reverse_ssh() -> None:
    reverse_ssh_host = str(setting("reverse_ssh_host", "")).strip()
    reverse_ssh_port_raw = setting("reverse_ssh_port", 22)
    reverse_ssh_user = str(setting("reverse_ssh_user", "")).strip()
    reverse_ssh_remote_bind = str(setting("reverse_ssh_remote_bind", "127.0.0.1"))
    reverse_ssh_remote_port_raw = setting("reverse_ssh_remote_port", "")
    reverse_ssh_local_host = str(setting("reverse_ssh_local_host", "localhost"))
    reverse_ssh_local_port = setting("reverse_ssh_local_port", 22)
    reverse_ssh_host_key = str(setting("reverse_ssh_host_key", "")).strip()
    reverse_ssh_known_hosts = str(setting("reverse_ssh_known_hosts", "")).strip()

    validation_error = (
        "Set reverse_ssh_host, reverse_ssh_user, reverse_ssh_remote_port and "
        "reverse_ssh_host_key (or reverse_ssh_known_hosts) in the inventory."
    )
    try:
        reverse_ssh_port = int(reverse_ssh_port_raw)
        reverse_ssh_remote_port = int(reverse_ssh_remote_port_raw)
    except (TypeError, ValueError):
        raise ValueError(validation_error) from None

    if (
        not reverse_ssh_host
        or not reverse_ssh_user
        or str(reverse_ssh_remote_port_raw).strip() == ""
        or not 1 <= reverse_ssh_port <= 65535
        or not 1 <= reverse_ssh_remote_port <= 65535
        or not (reverse_ssh_host_key or reverse_ssh_known_hosts)
    ):
        raise ValueError(validation_error)

    service_name = str(setting("reverse_ssh_service_name", "reverse-ssh"))
    service_user = str(setting("reverse_ssh_service_user", "reverse-ssh"))
    service_group = str(setting("reverse_ssh_service_group", "reverse-ssh"))
    state_dir = str(setting("reverse_ssh_state_dir", "/etc/reverse-ssh"))
    identity_file = str(
        setting("reverse_ssh_identity_file", f"{state_dir}/id_ed25519")
    )
    known_hosts_file = str(
        setting("reverse_ssh_known_hosts_file", f"{state_dir}/known_hosts")
    )
    inventory_hostname = str(setting("inventory_hostname", host.name))

    server.group(
        name="Create reverse-ssh service group",
        group=service_group,
        system=True,
    )

    server.user(
        name="Create reverse-ssh service user",
        user=service_user,
        group=service_group,
        system=True,
        shell="/usr/sbin/nologin",
        home="/nonexistent",
        create_home=False,
        ensure_home=False,
    )

    files.directory(
        name="Create reverse-ssh configuration directory",
        path=state_dir,
        present=True,
        user="root",
        group=service_group,
        mode="0750",
    )

    if not host.get_fact(File, path=identity_file):
        server.shell(
            name="Generate reverse-ssh identity",
            commands=[
                shlex.join(
                    [
                        "ssh-keygen",
                        "-q",
                        "-t",
                        "ed25519",
                        "-N",
                        "",
                        "-C",
                        f"reverse-ssh@{inventory_hostname}",
                        "-f",
                        identity_file,
                    ]
                )
            ],
        )

    files.file(
        name="Secure reverse-ssh identity file",
        path=identity_file,
        user=service_user,
        group=service_group,
        mode="0600",
    )
    files.file(
        name="Secure reverse-ssh public key file",
        path=f"{identity_file}.pub",
        user=service_user,
        group=service_group,
        mode="0644",
    )

    def show_reverse_ssh_public_key(public_key_file: str) -> bool:
        lines = host.get_fact(FileContents, path=public_key_file)
        if lines:
            logger.info(
                "Reverse-SSH public key (enroll on the VPS if not done already): %s",
                "\n".join(lines).strip(),
            )
        return False

    python.call(
        name="Show reverse-ssh public key",
        function=show_reverse_ssh_public_key,
        public_key_file=f"{identity_file}.pub",
    )

    known_hosts_op = files.template(
        name="Install reverse-ssh known_hosts",
        src=str(TEMPLATES_DIR / "known_hosts.j2"),
        dest=known_hosts_file,
        user="root",
        group=service_group,
        mode="0640",
        reverse_ssh_host=reverse_ssh_host,
        reverse_ssh_port=reverse_ssh_port,
        reverse_ssh_host_key=reverse_ssh_host_key,
        reverse_ssh_known_hosts=reverse_ssh_known_hosts,
    )

    unit_op = files.template(
        name="Install reverse-ssh systemd unit",
        src=str(TEMPLATES_DIR / "reverse-ssh.service.j2"),
        dest=f"/etc/systemd/system/{service_name}.service",
        user="root",
        group="root",
        mode="0644",
        reverse_ssh_host=reverse_ssh_host,
        reverse_ssh_port=reverse_ssh_port,
        reverse_ssh_user=reverse_ssh_user,
        reverse_ssh_remote_bind=reverse_ssh_remote_bind,
        reverse_ssh_remote_port=reverse_ssh_remote_port,
        reverse_ssh_local_host=reverse_ssh_local_host,
        reverse_ssh_local_port=reverse_ssh_local_port,
        reverse_ssh_service_user=service_user,
        reverse_ssh_service_group=service_group,
        reverse_ssh_identity_file=identity_file,
        reverse_ssh_known_hosts_file=known_hosts_file,
    )

    systemd.daemon_reload(
        name="Reload systemd after reverse-ssh unit change",
        _if=unit_op.did_change,
    )

    systemd.service(
        name="Enable and start reverse-ssh.service",
        service=f"{service_name}.service",
        running=True,
        enabled=True,
    )

    systemd.service(
        name="Restart reverse-ssh.service after changes",
        service=f"{service_name}.service",
        running=True,
        restarted=True,
        _if=any_changed(known_hosts_op, unit_op),
    )


def provision_weather_pi() -> None:
    service_user = str(setting("weather_pi_service_user", "weather-pi"))
    service_group = str(setting("weather_pi_service_group", "weather-pi"))
    hardware_groups = setting("weather_pi_hardware_groups", ["spi", "gpio"])
    boot_config_paths = setting(
        "weather_pi_boot_config_paths",
        ["/boot/firmware/config.txt", "/boot/config.txt"],
    )

    if "iputils-ping" not in host.get_fact(DebPackages):
        apt.packages(
            name="Install runtime dependencies",
            packages=["iputils-ping"],
            update=True,
        )

    existing_groups = set(host.get_fact(Groups))
    available_groups = [
        group for group in hardware_groups if group in existing_groups
    ]

    server.group(
        name="Create weather-pi service group",
        group=service_group,
        system=True,
    )

    server.user(
        name="Create weather-pi service user",
        user=service_user,
        group=service_group,
        system=True,
        home="/var/lib/weather-pi",
        create_home=True,
        shell="/usr/sbin/nologin",
        groups=available_groups or None,
        append=True,
    )

    boot_config = next(
        (
            path
            for path in boot_config_paths
            if host.get_fact(File, path=path)
        ),
        None,
    )
    if boot_config is None:
        raise ValueError(
            f"No boot configuration found in {', '.join(boot_config_paths)}"
        )

    boot_lines = host.get_fact(FileContents, path=boot_config) or []
    spi_enabled = any(
        re.match(r"^[ \t]*dtparam=spi=on[ \t]*$", line) for line in boot_lines
    )

    if not spi_enabled:
        spi_op = files.block(
            name="Enable SPI in the boot configuration",
            path=boot_config,
            content="[all]\ndtparam=spi=on",
            marker="# {mark} ANSIBLE MANAGED BLOCK weather-pi SPI",
        )
        server.reboot(
            name="Reboot to apply boot configuration",
            reboot_timeout=300,
            _if=spi_op.did_change,
        )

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


if "unattended_upgrades" not in SKIP_ROLES:
    provision_unattended_upgrades()

if "sd_preservation" not in SKIP_ROLES:
    provision_sd_preservation()

if "reverse_ssh" not in SKIP_ROLES:
    provision_reverse_ssh()

if "weather_pi" not in SKIP_ROLES:
    provision_weather_pi()
