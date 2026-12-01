#!/usr/bin/env bash
# Checks the build marker of the trial build and assembles the trial package
# (build.yml; D-45; docs/design/walkthrough.md 3.1, check 3).
#
# Usage (from the repository root, after the default package is collected and
# the trial executable is built):
#   trial-package.sh <default-package-dir> <trial-executable> <trial-package-dir>
#
# 1. No file of the default package may contain the marker.
# 2. The trial package is assembled only when the marker was found in the
#    trial executable. While the application does not refer to the marker, the
#    compiler drops the unused string: then nothing is assembled, and the
#    workflow uploads no trial artifact.
# A search that fails (grep status above 1) fails the build: only a completed
# search that found nothing counts as "not found".
#
# Writes trial_package=true|false to $GITHUB_OUTPUT when that is set.
set -euo pipefail

marker='OPENUT-UNVERIFIED-COMMANDS-BUILD'
marker_const='TRIAL_BUILD_MARKER'
marker_source='crates/openut-command/src/unverified/mod.rs'
app_source='src'
readme='.github/trial-package/README-TRIAL.txt'

fail() {
  echo "::error::$1"
  exit 1
}

# found <what> <grep arguments...>: status 0 when grep selected something,
# 1 when the completed search selected nothing. Any other grep status ends
# the script.
found() {
  local what=$1 status=0
  shift
  LC_ALL=C grep "$@" >/dev/null || status=$?
  if [ "$status" -gt 1 ]; then
    fail "The search of $what failed (grep exited with $status)."
  fi
  return "$status"
}

[ "$#" -eq 3 ] || fail "Usage: trial-package.sh <default-package-dir> <trial-executable> <trial-package-dir>"
default_dir=$1
trial_exe=$2
trial_dir=$3

[ -d "$default_dir" ] || fail "The default package folder is missing: $default_dir"
[ -f "$trial_exe" ] || fail "The trial executable is missing: $trial_exe"
[ -f "$marker_source" ] || fail "The file that defines the marker is missing: $marker_source"
[ -d "$app_source" ] || fail "The application source folder is missing: $app_source"
[ -f "$readme" ] || fail "The trial package note is missing: $readme"
[ ! -e "$trial_dir" ] || fail "The trial package folder already exists: $trial_dir"

# The string searched for below must be the one the code defines.
if ! found "$marker_source" -F -- "\"$marker\"" "$marker_source"; then
  fail "$marker_source does not define the marker \"$marker\"."
fi

# Default package: no file may contain the marker.
status=0
hits=$(LC_ALL=C grep -rlaF -- "$marker" "$default_dir") || status=$?
if [ "$status" -eq 0 ]; then
  echo "$hits"
  fail "The default package contains the trial build marker ($marker)."
elif [ "$status" -ne 1 ]; then
  fail "The search of the default package failed (grep exited with $status)."
fi
echo "The default package does not contain the trial build marker."

trial_package=false
if found "the application source ($app_source)" -rF -- "$marker_const" "$app_source"; then
  # The trial executable prints the marker on its first line, so the string
  # stays in the file. Finding it there also shows that the search above works
  # on this kind of file.
  if ! found "the trial executable" -aF -- "$marker" "$trial_exe"; then
    fail "The trial executable does not contain the trial build marker ($marker)."
  fi
  echo "The trial executable contains the trial build marker."
  # Trial package: the default package with the trial executable.
  cp -r "$default_dir" "$trial_dir"
  cp "$trial_exe" "$trial_dir/$(basename "$trial_exe")"
  cp "$readme" "$trial_dir/README-TRIAL.txt"
  find "$trial_dir" -type f | sort
  trial_package=true
else
  echo "::warning::The application does not refer to $marker_const yet, so the marker cannot be in the trial executable. No trial package was assembled."
fi

if [ -n "${GITHUB_OUTPUT:-}" ]; then
  echo "trial_package=$trial_package" >> "$GITHUB_OUTPUT"
fi
echo "trial_package=$trial_package"
