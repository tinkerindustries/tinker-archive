#!/usr/bin/env bash
# Makes an app bundle for development, so that the Finder can hand it files and the menu bar has its name. It is not a
# release: no icon, signed only for this machine. Packaging proper is phase 7.
#
#   crates/gui/scripts/bundle-macos.sh [folder to make it in]
#
# The system registers the bundle by itself within seconds, before it is ever opened, and offers it under Open With for
# the types below. No default application changes. To undo that:
#
#   /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -u <bundle>
#   rm -rf <bundle>
#
# By default in cargo's target folder. Keep it out of the temporary folder: the system does not learn which files an
# app there opens. Prints the bundle's path.

set -eu

cd "$(dirname "$0")/../../.."

cargo build --release --locked -p tinker-archive-gui >&2
target=$(cargo metadata --format-version 1 --no-deps | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
app="${1:-$target}/Tinker Archive.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target/release/tinker-archive" "$app/Contents/MacOS/tinker-archive"
cp LICENSE "$app/Contents/Resources/LICENSE"
# The build reads RAR, so UnRAR's licence goes with it.
cp crates/unrar/LICENSE.md "$app/Contents/Resources/UnRAR-LICENSE.md"

document() { # document <name> <extension>...
    local name=$1
    shift
    printf '    <dict>\n'
    printf '      <key>CFBundleTypeName</key><string>%s</string>\n' "$name"
    printf '      <key>CFBundleTypeRole</key><string>Viewer</string>\n'
    printf '      <key>LSHandlerRank</key><string>Alternate</string>\n'
    printf '      <key>CFBundleTypeExtensions</key><array>'
    printf '<string>%s</string>' "$@"
    printf '</array>\n    </dict>\n'
}

{
    cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>tinker-archive</string>
  <key>CFBundleIdentifier</key><string>dev.tinker-archive.app</string>
  <key>CFBundleName</key><string>Tinker Archive</string>
  <key>CFBundleDisplayName</key><string>Tinker Archive</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key><array>
PLIST
    document "ZIP archive" zip
    document "7z archive" 7z
    document "RAR archive" rar
    document "tar archive" tar
    document "gzip file" gz tgz
    printf '  </array>\n</dict></plist>\n'
} >"$app/Contents/Info.plist"

plutil -lint "$app/Contents/Info.plist" >&2
# The application menu takes its name, and "Hide", from here.
name=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleName' "$app/Contents/Info.plist")
if [ "$name" != "Tinker Archive" ]; then
    echo "the bundle is named $name" >&2
    exit 1
fi
codesign --force --sign - "$app" >&2
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
cat >&2 <<UNDO
The system registers this bundle by itself and offers it under Open With. No default application changes.
To undo that, run:
    $lsregister -u "$app"
    rm -rf "$app"
UNDO
printf '%s\n' "$app"
