#!/usr/bin/env bash
# Builds the macOS download: "Tinker Archive.app", with tka inside, in a .dmg (docs/design/packaging.md, section 7).
#
#   packaging/release-macos.sh [--out DIR] [--dry-run] [--skip-tests] [--sign]
#   packaging/release-macos.sh --bundle-only [DIR]
#
#   --out DIR     Where the results go. Default: dist in cargo's target folder.
#   --dry-run     Allows a changed work tree or a missing tag, and adds -dev.<commit> to the file names.
#   --skip-tests  Leaves out the checks of CLAUDE.md. Only with --dry-run.
#   --sign        Signs with the Developer ID in TKA_SIGN_IDENTITY, and has Apple notarise the .dmg with the keychain
#                 profile in TKA_NOTARY_PROFILE. Stops if it cannot.
#   --bundle-only Makes only the app bundle, for development, in DIR or cargo's target folder, and prints its path.
#                 crates/gui/scripts/bundle-macos.sh does this.
#
# It installs nothing, and never uploads, tags or publishes. Without --sign the bundle is signed for this machine only,
# which Apple silicon needs to run it at all.
#
# It has to run with the bash of macOS, which is 3.2.

set -eu

cd "$(dirname "$0")/.."

out= dry=no skip=no sign=no bundle_only=no bundle_in=
while [ $# -gt 0 ]; do
    case $1 in
    --out) out=${2:?--out needs a folder} && shift ;;
    --dry-run) dry=yes ;;
    --skip-tests) skip=yes ;;
    --sign) sign=yes ;;
    --bundle-only)
        bundle_only=yes
        bundle_in=${2:-}
        [ $# -gt 1 ] && shift
        ;;
    *)
        echo "release-macos: unknown option $1" >&2
        exit 2
        ;;
    esac
    shift
done

stop() {
    echo "release-macos: $*" >&2
    exit 1
}

[ "$skip" = no ] || [ "$dry" = yes ] || stop "--skip-tests goes only with --dry-run"

# Every tool that is missing, at once. Nothing is installed.
missing=
need() { # need <program> <where it comes from>
    command -v "$1" >/dev/null 2>&1 || missing="$missing
  $1: $2"
}
need git "xcode-select --install"
need cargo "https://rustup.rs"
need rustc "https://rustup.rs"
need codesign "part of macOS"
need plutil "part of macOS"
need xcrun "xcode-select --install"
[ -x /usr/libexec/PlistBuddy ] || missing="$missing
  /usr/libexec/PlistBuddy: part of macOS"
if [ "$bundle_only" = no ]; then
    need hdiutil "part of macOS"
    need otool "xcode-select --install"
    need shasum "part of macOS"
fi
if [ "$sign" = yes ]; then
    [ -n "${TKA_SIGN_IDENTITY:-}" ] || missing="$missing
  TKA_SIGN_IDENTITY: the name of a Developer ID Application certificate"
    [ -n "${TKA_NOTARY_PROFILE:-}" ] || missing="$missing
  TKA_NOTARY_PROFILE: a profile made with 'xcrun notarytool store-credentials'"
fi
[ -z "$missing" ] || stop "missing:$missing"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || stop "no version in Cargo.toml"
# The bundle identifier. It is written in this one file.
identifier=$(cat packaging/app-id)
target=$(cargo metadata --format-version 1 --no-deps --locked |
    sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
[ -n "$target" ] || stop "cargo metadata names no target folder"

export MACOSX_DEPLOYMENT_TARGET=11.0

# A document type the app offers to open.
document() { # document <name> <icon> <extension>...
    local name=$1 icon=$2
    shift 2
    printf '    <dict>\n'
    printf '      <key>CFBundleTypeName</key><string>%s</string>\n' "$name"
    printf '      <key>CFBundleTypeIconFile</key><string>%s</string>\n' "$icon"
    printf '      <key>CFBundleTypeRole</key><string>Viewer</string>\n'
    printf '      <key>LSHandlerRank</key><string>Alternate</string>\n'
    printf '      <key>CFBundleTypeExtensions</key><array>'
    printf '<string>%s</string>' "$@"
    printf '</array>\n    </dict>\n'
}

# A type the system does not define itself.
imported() { # imported <identifier> <name> <extension>
    printf '    <dict>\n'
    printf '      <key>UTTypeIdentifier</key><string>%s</string>\n' "$1"
    printf '      <key>UTTypeDescription</key><string>%s</string>\n' "$2"
    printf '      <key>UTTypeConformsTo</key><array><string>public.data</string><string>public.archive</string></array>\n'
    printf '      <key>UTTypeTagSpecification</key>\n'
    printf '      <dict><key>public.filename-extension</key><array><string>%s</string></array></dict>\n' "$3"
    printf '    </dict>\n'
}

# The files the services are offered for.
types="public.zip-archive org.7-zip.7-zip-archive com.rarlab.rar-archive public.tar-archive
    org.gnu.gnu-zip-archive org.gnu.gnu-zip-tar-archive"

service() { # service <method> <title>
    printf '    <dict>\n'
    printf '      <key>NSMessage</key><string>%s</string>\n' "$1"
    printf '      <key>NSPortName</key><string>Tinker Archive</string>\n'
    printf '      <key>NSMenuItem</key><dict><key>default</key><string>%s</string></dict>\n' "$2"
    # Without this key, even empty, the service is not shown.
    printf '      <key>NSRequiredContext</key><dict/>\n'
    printf '      <key>NSSendFileTypes</key><array>'
    # Split into one string a type.
    printf '<string>%s</string>' $types
    printf '</array>\n    </dict>\n'
}

info_plist() {
    cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>tinker-archive</string>
  <key>CFBundleIdentifier</key><string>$identifier</string>
  <key>CFBundleName</key><string>Tinker Archive</string>
  <key>CFBundleDisplayName</key><string>Tinker Archive</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleIconFile</key><string>tinker-archive.icns</string>
  <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key><array>
PLIST
    document "ZIP archive" file-zip.icns zip
    document "7z archive" file-7z.icns 7z
    document "RAR archive" file-rar.icns rar
    document "tar archive" file-tar.icns tar
    document "gzip file" file-gz.icns gz tgz
    printf '  </array>\n  <key>UTImportedTypeDeclarations</key><array>\n'
    imported org.7-zip.7-zip-archive "7z archive" 7z
    imported com.rarlab.rar-archive "RAR archive" rar
    printf '  </array>\n  <key>NSServices</key><array>\n'
    service extractHere "Extract here"
    service extractToFolder "Extract to folder"
    printf '  </array>\n</dict></plist>\n'
}

# Makes the bundle at $1 from what cargo built with the arguments that follow: the folder of the programs is $built.
bundle() {
    local app=$1
    shift
    cargo build "$@" -p tinker-archive-gui -p tinker-archive-cli >&2
    cargo build "$@" -p tinker-archive-gui --example notices >&2
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources/completions"
    local resources="$app/Contents/Resources"
    cp "$built/tinker-archive" "$app/Contents/MacOS/tinker-archive"
    cp "$built/tka" "$app/Contents/Helpers/tka"
    cp packaging/icons/tinker-archive.icns packaging/icons/file-*.icns "$resources/"
    cp LICENSE "$resources/LICENSE"
    # The build reads RAR, so UnRAR's licence goes with it.
    cp crates/unrar/LICENSE.md "$resources/UnRAR-LICENSE.md"
    "$built/examples/notices" >"$resources/THIRD-PARTY-NOTICES.txt"
    cargo run --quiet "$@" -p tinker-archive-cli --example man -- "$resources/tka.1" >&2
    "$built/tka" completions bash >"$resources/completions/tka.bash"
    "$built/tka" completions zsh >"$resources/completions/_tka"
    "$built/tka" completions fish >"$resources/completions/tka.fish"

    info_plist >"$app/Contents/Info.plist"
    plutil -lint "$app/Contents/Info.plist" >&2
    # The application menu takes its name, and "Hide", from here.
    local name
    name=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleName' "$app/Contents/Info.plist")
    [ "$name" = "Tinker Archive" ] || stop "the bundle is named $name"
}

# tka first: the signature of the app covers it.
sign_bundle() { # sign_bundle <app> <codesign options>...
    local app=$1
    shift
    codesign --force "$@" "$app/Contents/Helpers/tka" >&2
    codesign --force "$@" "$app" >&2
}

if [ "$bundle_only" = yes ]; then
    built=$target/release
    app="${bundle_in:-$target}/Tinker Archive.app"
    bundle "$app" --release --locked
    sign_bundle "$app" --sign -
    lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
    cat >&2 <<UNDO
The system registers this bundle by itself and offers it under Open With. No default application changes.
To undo that, run:
    $lsregister -u "$app"
    rm -rf "$app"
UNDO
    printf '%s\n' "$app"
    exit 0
fi

[ "$(uname -m)" = arm64 ] || stop "the download is for Apple silicon, and this Mac is $(uname -m)"
triple=aarch64-apple-darwin

commit=$(git rev-parse --short=10 HEAD)
if [ "$dry" = no ]; then
    [ -z "$(git status --porcelain)" ] || stop "the work tree is changed:
$(git status --porcelain)"
    git tag --points-at HEAD | grep -q -x "v$version" || stop "HEAD does not have the tag v$version"
    suffix=
else
    suffix=-dev.$commit
fi

if [ "$skip" = no ]; then
    echo "== checks"
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked
    cargo clippy --workspace --all-targets --locked --no-default-features -- -D warnings
    cargo test --workspace --locked --no-default-features
fi

mkdir -p "${out:-$target/dist}"
out=$(cd "${out:-$target/dist}" && pwd)

echo "== build"
repo=$(pwd)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
# A target folder of the release's own, so that nothing built for daily work is taken or redone.
own=$target/release-macos
mkdir -p "$own"
export CARGO_TARGET_DIR="$own"
unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
# A file, not arguments: no quoting to get wrong. The last prefix that fits is the one taken, so the longer come later.
quoted() {
    printf '"%s"' "$(printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g')"
}
cat >"$own/release.toml" <<CONFIG
[target.$triple]
rustflags = [
    $(quoted "--remap-path-prefix=$HOME=home"),
    $(quoted "--remap-path-prefix=$cargo_home=cargo"),
    $(quoted "--remap-path-prefix=$repo=."),
    $(quoted "--remap-path-prefix=$target=target"),
    $(quoted "--remap-path-prefix=$own=target"),
]
[profile.release]
debug = "line-tables-only"
split-debuginfo = "packed"
strip = "symbols"
CONFIG

built=$own/$triple/release
stage=$own/stage
rm -rf "$stage"
mkdir -p "$stage"
app="$stage/Tinker Archive.app"
bundle "$app" --release --locked --target "$triple" --config "$own/release.toml"
ln -s /Applications "$stage/Applications"

echo "== check the programs"
tka="$app/Contents/Helpers/tka"
if [ "$sign" = yes ]; then
    sign_bundle "$app" --options runtime --timestamp --sign "$TKA_SIGN_IDENTITY"
else
    sign_bundle "$app" --sign -
fi
codesign --verify --deep --strict "$app" || stop "the signature does not verify"
says=$("$tka" --version)
case " $says " in
*" $version "*) ;;
*) stop "tka --version says '$says', not $version" ;;
esac
# Samples of others, from the tests. Listing them shows that RAR is in.
for sample in test_read_format_rar.rar test_read_format_rar5_compressed.rar; do
    "$tka" list "crates/core/tests/data/rar/libarchive/$sample" >/dev/null || stop "tka cannot list $sample"
done
for program in "$app/Contents/MacOS/tinker-archive" "$tka"; do
    # Only the system's own libraries.
    others=$(otool -L "$program" | tail -n +2 | grep -v -E '^[[:space:]](/usr/lib/|/System/Library/)' || true)
    [ -z "$others" ] || stop "$(basename "$program") needs what a plain Mac does not have:
$others"
    for folder in "$HOME" "$cargo_home" "$repo" "$target"; do
        if grep -a -q -F -- "$folder" "$program"; then
            stop "$(basename "$program") holds a path of this machine: $folder"
        fi
    done
done

echo "== dmg"
name=tinker-archive-$version$suffix-macos-arm64
dmg=$out/$name.dmg
hdiutil create -volname "Tinker Archive" -srcfolder "$stage" -format UDZO -ov "$dmg" >&2
if [ "$sign" = yes ]; then
    codesign --force --timestamp --sign "$TKA_SIGN_IDENTITY" "$dmg" >&2
    xcrun notarytool submit "$dmg" --keychain-profile "$TKA_NOTARY_PROFILE" --wait
    xcrun stapler staple "$dmg"
fi

# What the image really holds.
mounted=$own/mounted
mkdir -p "$mounted"
hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$mounted" >&2
trap 'hdiutil detach "$mounted" >/dev/null 2>&1 || true' EXIT
(cd "$mounted" && find . -type f | sort | sed 's/^/   /')
for file in LICENSE UnRAR-LICENSE.md THIRD-PARTY-NOTICES.txt; do
    [ -s "$mounted/Tinker Archive.app/Contents/Resources/$file" ] || stop "the dmg is missing $file"
done
hdiutil detach "$mounted" >&2
trap - EXIT

symbols=$out/symbols/$name
mkdir -p "$symbols"
for program in tinker-archive tka; do
    rm -rf "$symbols/$program.dSYM"
    # Cargo leaves a link to it beside the program.
    cp -R -L "$built/$program.dSYM" "$symbols/$program.dSYM"
done

(cd "$out" && shasum -a 256 "$name.dmg" >SHA256SUMS-macos)

echo
echo "In $out"
for file in "$dmg" "$app/Contents/MacOS/tinker-archive" "$tka"; do
    printf '  %8s KB  %s\n' "$(du -k "$file" | cut -f1)" "$(basename "$file")"
done
echo "  SHA256SUMS-macos, symbols/"
if [ "$sign" = no ]; then
    echo "NOT SIGNED: macOS will refuse to open it until the person who downloaded it allows it in System Settings."
fi
echo "Nothing was uploaded, tagged or published. Next: try the .dmg, then join the SHA256SUMS parts."
