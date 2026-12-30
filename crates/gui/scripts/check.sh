#!/usr/bin/env bash
# Builds the app, runs its tests, tries two launches and takes its measurements, on macOS or Linux. Exits non-zero if anything fails.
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
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')

# Stops a program that hangs, so the script always ends. A Mac has no `timeout`.
limit() { perl -e 'alarm shift; exec @ARGV' "$@"; }

heard() { # heard <log> <name>
    grep -q -- "REQUEST Open .*$2" "$1" || { echo "not heard: $2"; return 1; }
}

# Two archives that hold one small file each.
two_archives() { # two_archives <folder>
    echo text >"$1/a.txt"
    tar -czf "$1/one.tar.gz" -C "$1" a.txt
    tar -czf "$1/two.tar.gz" -C "$1" a.txt
}

# The socket and lock that the launches below leave, which the app never removes. They are found by the instance name,
# so the app's own are not touched.
forget() { cargo run -q --release --locked -p tinker-archive-gui --example measure -- forget "check-$$"; }

# The socket: a second launch gives its file to the first and ends.
two_launches() {
    local bin="$target/release/tinker-archive" folder first status=0
    folder=$(mktemp -d)
    two_archives "$folder"
    TKA_INSTANCE="check-$$" TKA_TRACE_OPEN=1 "$bin" "$folder/one.tar.gz" >"$folder/log" &
    first=$!
    sleep 3
    TKA_INSTANCE="check-$$" limit 20 "$bin" "$folder/two.tar.gz" || status=1
    sleep 1
    kill "$first" 2>/dev/null || { echo "the first launch had ended"; status=1; }
    wait "$first" 2>/dev/null
    heard "$folder/log" one.tar.gz || status=1
    heard "$folder/log" two.tar.gz || status=1
    forget || status=1
    rm -rf "$folder"
    return $status
}

# macOS: a bundled app is handed files by the system, when it starts and while it runs.
bundle() {
    local app folder status=0
    app=$(crates/gui/scripts/bundle-macos.sh "$target") || return 1
    folder=$(mktemp -d)
    two_archives "$folder"
    open -n --env TKA_INSTANCE="check-$$" --env TKA_TRACE_OPEN=1 --stdout "$folder/log" -a "$app" \
        "$folder/one.tar.gz" || status=1
    sleep 5
    open -a "$app" "$folder/two.tar.gz" || status=1
    sleep 2
    heard "$folder/log" one.tar.gz || status=1
    heard "$folder/log" two.tar.gz || status=1
    # Only the program in this bundle, which this script made and started.
    pkill -f "$app/Contents/MacOS/" || status=1
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
        -u "$app" 2>/dev/null
    forget || status=1
    rm -rf "$folder"
    return $status
}

step "two launches, one instance" two_launches
if [ "$(uname -s)" = Darwin ]; then
    step "an app bundle is handed files" bundle
fi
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
