#!/bin/bash
# Tests 1, 2, 3 and 7 of docs/design/gui.md section 22 on macOS, the single-instance self-test, and
# whether a window that is not in front is still redrawn.
#
#     spikes/gui/scripts/run-macos.sh
#
# Needs Rust 1.98 or later and a logged-in desktop session. Windows open and close by themselves;
# do not type or click while they do. No permissions are asked for. The app bundle it builds for
# test 3 is unregistered again at the end.
# Every check prints PASS, FAIL or NEEDS HANDS. The whole output is also saved to a file.

set -u
cd "$(dirname "$0")/.."

cargo build --release --locked || { echo "FAIL        build"; exit 1; }
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
bin="$target/release/gui-spike"
out="$target/spike-macos"
mkdir -p "$out/files"
report="$out/report.txt"

# Nothing is drawn while the display sleeps. This wakes it and keeps it on until the script ends.
caffeinate -du -w $$ &

# Stops a program that hangs, so the script always ends.
limit() { perl -e 'alarm shift; exec @ARGV' "$@"; }

run() {
    echo
    echo "== $1"
    shift
    limit 90 "$bin" "$@" 2>&1
    local status=$?
    # 0 and 1 are a finished run; anything else is a crash or a hang.
    [ "$status" -le 1 ] || echo "FAIL        $1: ended with status $status"
}

check() { # check <log> <pattern> <name>
    if grep -q -- "$2" "$1"; then echo "PASS        $3"; else echo "FAIL        $3"; fi
}

test3() {
    echo
    echo "== Test 3: a bundled app is handed files"
    local app="$out/Tinker Spike.app" log="$out/openfile.log" files="$out/files"
    rm -rf "$app" "$log"
    mkdir -p "$app/Contents/MacOS"
    cp "$bin" "$app/Contents/MacOS/gui-spike"
    cat >"$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>gui-spike</string>
  <key>CFBundleIdentifier</key><string>dev.tinker-archive.spike</string>
  <key>CFBundleName</key><string>Tinker Spike</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key><array>
    <dict>
      <key>CFBundleTypeName</key><string>ZIP archive</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Alternate</string>
      <key>LSItemContentTypes</key><array><string>public.zip-archive</string></array>
    </dict>
    <dict>
      <key>CFBundleTypeName</key><string>Spike file</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSHandlerRank</key><string>Owner</string>
      <key>CFBundleTypeExtensions</key><array><string>tkaspike</string></array>
    </dict>
  </array>
</dict></plist>
PLIST
    codesign --force --sign - "$app" 2>&1 | sed 's/^/INFO        codesign: /'
    echo one >"$files/one.zip"
    echo two >"$files/two words ü.zip"
    echo three >"$files/three.zip"
    echo four >"$files/four.tkaspike"

    open -n -a "$app" "$files/one.zip" || echo "FAIL        open at start"
    sleep 4
    open -a "$app" "$files/two words ü.zip" || echo "FAIL        open while running"
    sleep 2
    open -a "$app" "$files/three.zip" "$files/one.zip" || echo "FAIL        open two files"
    sleep 2
    # As a double click does: the system picks the app from the file's type.
    open "$files/four.tkaspike" || echo "FAIL        open by file type"
    for _ in $(seq 1 40); do
        grep -q QUIT "$log" 2>/dev/null && break
        sleep 1
    done

    if [ -f "$log" ]; then
        sed 's/^/INFO        app log: /' "$log"
        check "$log" "WATCH ok" "application:openURLs: was added to winit's delegate"
        check "$log" "FILES starting one.zip" "a file that starts the app arrives"
        check "$log" "FILES running two words" "a file opened while the app runs arrives"
        check "$log" "FILES running .*three.zip" "two files opened at once arrive"
        check "$log" "FILES running four.tkaspike" "opening a file by its type reaches the app"
        if [ "$(grep -c ' START' "$log")" = 1 ]; then
            echo "PASS        one instance received all of them"
        else
            echo "FAIL        one instance received all of them: $(grep -c ' START' "$log") starts"
        fi
    else
        echo "FAIL        the bundled app wrote no log"
    fi
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u "$app" 2>/dev/null
}

{
    echo "MACHINE     $(uname -srm), macOS $(sw_vers -productVersion), $(sysctl -n machdep.cpu.brand_string)"
    echo "MACHINE     $(rustc --version)"
    echo "MACHINE     commit $(git rev-parse --short HEAD 2>/dev/null)"
    run "Test 1: drops arrive as one group" drop --selftest
    run "Tests 2 and 4: dragging out" dragout --auto
    test3
    run "Test 7: what VoiceOver is given" a11y
    run "Drawing while not in front" behind
    run "Test 8 (extra): a second launch hands over" second --selftest
    echo
    echo "NEEDS HANDS see the hand-test list in docs/design/gui-spike.md for what only a person can do"
} | tee "$report"

failed=$(grep -c '^FAIL' "$report")
echo
echo "FAIL lines: $failed   NEEDS HANDS lines: $(grep -c '^NEEDS HANDS' "$report")"
echo "Saved to $report"
[ "$failed" -eq 0 ]
