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
