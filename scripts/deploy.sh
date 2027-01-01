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

# ansible-core 2.22 imports cryptography's deprecated DSA classes at startup,
# printing a harmless CryptographyDeprecationWarning on every run. Ignore only
# that warning until an ansible-core release with the upstream fix is available
# (https://github.com/ansible/ansible/issues/88014).
export PYTHONWARNINGS="${PYTHONWARNINGS:+$PYTHONWARNINGS,}ignore:DSA is deprecated:UserWarning"

cd "$ansible_dir"
exec ansible-playbook -i "$inventory" playbooks/weather-pi.yml "$@"
