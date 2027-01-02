#!/usr/bin/env bash
# Run a weather-pi Ansible playbook over SSH with Mitogen and the pinned
# collections. Usage: scripts/ansible.sh <provision|deploy> [ansible-playbook args...]
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ansible_dir="$repo_root/ansible"

die() {
    echo "ansible.sh: $*" >&2
    exit 1
}

playbook_name="${1:-}"
if [[ -z "$playbook_name" ]]; then
    die "usage: $0 <provision|deploy> [ansible-playbook args...]"
fi
shift

playbook="$ansible_dir/playbooks/$playbook_name.yml"
[[ -f "$playbook" ]] ||
    die "missing playbook '$playbook'"

command -v ansible-playbook >/dev/null 2>&1 ||
    die "ansible-playbook is not installed; run 'mise install' first"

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

mitogen_strategy_plugins="$("$ansible_python" -c \
    'import pathlib, ansible_mitogen; print(pathlib.Path(ansible_mitogen.__file__).parent / "plugins" / "strategy")' 2>/dev/null)" ||
    die "mitogen is not installed for Ansible; run 'mise install -f pipx:ansible-core'"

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
exec ansible-playbook -i "$inventory" "playbooks/$playbook_name.yml" "$@"
