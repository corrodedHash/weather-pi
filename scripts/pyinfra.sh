#!/usr/bin/env bash
# Run a weather-pi pyinfra deploy over SSH using the existing Ansible inventory.
# Usage: scripts/pyinfra.sh <provision|deploy> [pyinfra args...]
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pyinfra_dir="$repo_root/pyinfra"

die() {
    echo "pyinfra.sh: $*" >&2
    exit 1
}

deploy_name="${1:-}"
if [[ -z "$deploy_name" ]]; then
    die "usage: $0 <provision|deploy> [pyinfra args...]"
fi
shift

deploy_file="$pyinfra_dir/$deploy_name.py"
[[ -f "$deploy_file" ]] ||
    die "missing pyinfra deploy '$deploy_file'"

pyinfra_path=""
if command -v mise >/dev/null 2>&1; then
    pyinfra_path="$(cd "$repo_root" && mise which pyinfra 2>/dev/null || true)"
fi
if [[ -n "$pyinfra_path" && -x "$pyinfra_path" ]]; then
    pyinfra_cmd=("$pyinfra_path")
elif command -v pyinfra >/dev/null 2>&1; then
    pyinfra_cmd=("$(command -v pyinfra)")
else
    die "pyinfra is not installed; run 'mise install' first"
fi

if [[ -n "${WEATHER_PI_INVENTORY:-}" ]]; then
    if [[ "$WEATHER_PI_INVENTORY" = /* ]]; then
        inventory="$WEATHER_PI_INVENTORY"
    else
        inventory="$repo_root/$WEATHER_PI_INVENTORY"
    fi
else
    inventory="$repo_root/ansible/inventory.yml"
fi

[[ -f "$inventory" ]] ||
    die "missing inventory '$inventory'; set WEATHER_PI_INVENTORY or create ansible/inventory.yml (the pyinfra inventory reuses it)"

cd "$repo_root"
exec "${pyinfra_cmd[@]}" \
    "$pyinfra_dir/inventory.py" \
    "$deploy_file" \
    "$@"
