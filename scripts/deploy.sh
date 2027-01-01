#!/usr/bin/env bash
# Provision the weather-pi over SSH with Ansible: the application, reverse SSH
# service and unattended-upgrades.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ansible_dir="$repo_root/ansible"

die() {
    echo "deploy.sh: $*" >&2
    exit 1
}

command -v ansible-playbook >/dev/null 2>&1 ||
    die "ansible-playbook is not installed; run 'mise install' first"

resolve_ansible_python() {
    local ansible_playbook
    ansible_playbook="$(command -v ansible-playbook)"
    if [[ "$(basename "$(readlink -f "$ansible_playbook")")" == "mise" ]] &&
        command -v mise >/dev/null 2>&1; then
        ansible_playbook="$(cd "$repo_root" && mise which ansible-playbook 2>/dev/null)" ||
            die "could not resolve ansible-playbook through mise"
    fi
    ansible_playbook_path="$(readlink -f "$ansible_playbook" 2>/dev/null)" ||
        die "could not resolve the ansible-playbook path"
    ansible_python="$(dirname "$ansible_playbook_path")/python"
    [[ -x "$ansible_python" ]] ||
        die "could not find the Ansible Python interpreter at '$ansible_python'"
}
resolve_ansible_python

find_mitogen_strategy_plugins() {
    "$ansible_python" -c \
        'import pathlib, ansible_mitogen; print(pathlib.Path(ansible_mitogen.__file__).parent / "plugins" / "strategy")' 2>/dev/null
}

mitogen_missing_hint="mitogen is not installed for Ansible; run 'mise install -f pipx:ansible-core'"
if ! mitogen_strategy_plugins="$(find_mitogen_strategy_plugins)"; then
    # mise does not reinstall a tool when only its options change.
    # Refresh the project's Ansible environment once so existing installs pick
    # up the Mitogen dependency from mise.toml.
    if command -v mise >/dev/null 2>&1; then
        mise_ansible="$(cd "$repo_root" && mise which ansible-playbook 2>/dev/null || true)"
        if [[ -n "$mise_ansible" ]] &&
            [[ "$(readlink -f "$mise_ansible" 2>/dev/null)" == "$ansible_playbook_path" ]]; then
            echo "deploy.sh: refreshing pipx:ansible-core to install mitogen" >&2
            (cd "$repo_root" && mise install -f pipx:ansible-core >&2) ||
                die "$mitogen_missing_hint"
            resolve_ansible_python
            mitogen_strategy_plugins="$(find_mitogen_strategy_plugins)" ||
                die "$mitogen_missing_hint"
        else
            die "$mitogen_missing_hint"
        fi
    else
        die "$mitogen_missing_hint"
    fi
fi

export ANSIBLE_STRATEGY=mitogen_linear
export ANSIBLE_STRATEGY_PLUGINS="${mitogen_strategy_plugins}${ANSIBLE_STRATEGY_PLUGINS:+:$ANSIBLE_STRATEGY_PLUGINS}"

if [[ -n "${WEATHER_PI_INVENTORY:-}" ]]; then
    if [[ "$WEATHER_PI_INVENTORY" = /* ]]; then
        inventory="$WEATHER_PI_INVENTORY"
    else
        inventory="$repo_root/$WEATHER_PI_INVENTORY"
    fi
else
    inventory="$ansible_dir/inventory.yml"
fi

[[ -f "$inventory" ]] ||
    die "missing inventory '$inventory'; copy ansible/inventory.example.yml to ansible/inventory.yml and fill in the host, reverse-ssh and host-key values"

ansible-galaxy collection install -r "$ansible_dir/requirements.yml"

cd "$ansible_dir"
exec ansible-playbook -i "$inventory" playbooks/weather-pi.yml "$@"
