#!/bin/bash
# Test 1 of docs/design/gui.md section 22 on Linux under X11 (Xwayland in a Wayland session), plus
# the single-instance self-test.
#
#     spikes/gui/scripts/run-linux.sh
#
# Needs Rust 1.98 or later, a logged-in desktop session, pkg-config and the fontconfig headers
# (Debian and Ubuntu: pkg-config, libfontconfig-dev). Nothing is installed by this script. A window
# opens and closes by itself; the pointer is not touched.
# Every check prints PASS, FAIL or NEEDS HANDS. The whole output is also saved to a file.

set -u
cd "$(dirname "$0")/.."

if ! pkg-config --exists fontconfig 2>/dev/null; then
    echo "NEEDS HANDS build: install pkg-config and libfontconfig-dev, then run this again"
    exit 1
fi
if [ -z "${DISPLAY:-}" ]; then
    echo "NEEDS HANDS no DISPLAY: run this from a terminal in the desktop session"
    exit 1
fi

cargo build --release --locked || { echo "FAIL        build"; exit 1; }
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
bin="$target/release/gui-spike"
out="$target/spike-linux"
mkdir -p "$out"
report="$out/report.txt"

run() {
    echo
    echo "== $1"
    shift
    # Without WAYLAND_DISPLAY, winit uses X11, as the app has to for drops.
    timeout 90 env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET "$bin" "$@" 2>&1
    local status=$?
    [ "$status" -le 1 ] || echo "FAIL        $1: ended with status $status"
}

{
    echo "MACHINE     $(uname -srm), $(. /etc/os-release && echo "$PRETTY_NAME")"
    echo "MACHINE     session ${XDG_SESSION_TYPE:-unknown}, desktop ${XDG_CURRENT_DESKTOP:-unknown}"
    echo "MACHINE     $(rustc --version)"
    echo "MACHINE     commit $(git rev-parse --short HEAD 2>/dev/null)"
    run "Test 1: drops arrive as one group" drop --selftest
    run "Test 8 (extra): a second launch hands over" second --selftest
    echo
    echo "NEEDS HANDS a drag from the real file manager: env -u WAYLAND_DISPLAY $bin drop"
} | tee "$report"

failed=$(grep -c '^FAIL' "$report")
echo
echo "FAIL lines: $failed   NEEDS HANDS lines: $(grep -c '^NEEDS HANDS' "$report")"
echo "Saved to $report"
[ "$failed" -eq 0 ]
