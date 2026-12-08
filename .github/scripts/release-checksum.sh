#!/usr/bin/env bash
# Shared by the release workflow and untagged checksum regression tests.
set -euo pipefail

if [[ "$#" != 2 ]]; then
  echo 'usage: release-checksum.sh <release-plan.json> <installer-basename>' >&2
  exit 2
fi

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
plan="$1"
installer="$2"

sha256sum --binary -- "$installer" > "$installer.sha256"
node "$script_dir/release-check.mjs" checksum "$plan" "$installer.sha256"
