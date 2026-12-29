#!/usr/bin/env bash
# Builds the app, runs its tests and takes its measurements, on macOS or Linux. Exits non-zero if anything fails.
#
#   crates/gui/scripts/check.sh [folder for the pictures]
#
# Windows open while it runs, so it needs a desktop session: leave the machine unlocked and do not touch it.
# Everything it writes goes to cargo's target folder, the folder given, and temporary folders that it removes.

set -u

cd "$(dirname "$0")/../../.." || exit 2

failed=()

step() {
    local name=$1
    shift
    printf '\n== %s\n' "$name"
    if "$@"; then
        printf -- '-- %s: ok\n' "$name"
    else
        printf -- '-- %s: FAILED\n' "$name"
        failed+=("$name")
    fi
}

printf '%s\n' "$(uname -srm)" "$(rustc --version)" "$(git log -1 --format='%h %s')"

step "build" cargo build --release --locked -p tinker-archive-gui --all-targets
if [ ${#failed[@]} -ne 0 ]; then
    exit 1
fi
# Not a release build: the tests find elements by Slint's debug info, which `build.rs` leaves out of one.
step "tests" cargo test --locked -p tinker-archive-gui
# A Mac that dozes off draws nothing.
awake=()
if command -v caffeinate >/dev/null; then
    awake=(caffeinate -du)
fi
step "start, open, extract, the list" ${awake[@]+"${awake[@]}"} \
    cargo run --release --locked -p tinker-archive-gui --example measure
if [ $# -ge 1 ]; then
    step "pictures" cargo run --release --locked -p tinker-archive-gui --example screenshots -- "$1"
fi

printf '\n'
if [ ${#failed[@]} -ne 0 ]; then
    printf 'FAILED: %s\n' "${failed[*]}"
    exit 1
fi
printf 'all passed\n'
