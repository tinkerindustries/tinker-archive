#!/usr/bin/env bash
# Builds the Linux downloads, the AppImage, the .deb and the tarball, in a container of Ubuntu 22.04
# (docs/design/packaging.md, section 7). For Git Bash on Windows and for Linux.
#
#   packaging/release-linux.sh [--out DIR] [--dry-run] [--skip-tests] [--only appimage,deb,tarball]
#
#   --out DIR     Where the results go. Default: target/dist in the repository.
#   --dry-run     Allows a changed work tree or a missing tag, packs the tree as it is, and adds -dev.<commit> to the
#                 file names.
#   --skip-tests  Leaves out the checks of CLAUDE.md. Only with --dry-run.
#   --only LIST   Which packages to make.
#
# It needs bash, git and docker or podman, installs nothing on the machine, and never uploads, tags or publishes. It
# makes and changes only the image tinker-archive-build, the volume of the same name, one container that it removes,
# and the folder of --out.
#
# TKA_MAINTAINER, as "Name <address>", is who the .deb names as its maintainer. A release stops without it; a dry run
# names a placeholder that no mail reaches. CARGO_BUILD_JOBS is passed on.
#
# The script runs itself again inside the container, with --inside.

set -eu

stop() {
    echo "release-linux: $*" >&2
    exit 1
}

IMAGE=tinker-archive-build
VOLUME=tinker-archive-build
TRIPLE=x86_64-unknown-linux-gnu
# The libraries that are loaded while the app runs, which dpkg-shlibdeps cannot see: what LD_DEBUG=libs shows under X11
# and under Wayland. A keyboard and a pointer bring in libxkbcommon and libwayland-cursor under Wayland.
LOADED="libxkbcommon0, libxkbcommon-x11-0, libx11-6, libx11-xcb1, libxcursor1, libxi6, libwayland-client0, \
libwayland-cursor0"
# On Linux the app draws in software. OpenGL is loaded only when TKA_RENDERER=femtovg asks for it.
OPENGL="libwayland-egl1, libegl1, libgl1"

# The file name of a package: $1 is appimage, deb or tarball, $2 the version with a dry run's suffix.
download() {
    case $1 in
    appimage) echo "tinker-archive-$2-linux-x86_64.AppImage" ;;
    deb) echo "tinker-archive_$2-1_amd64.deb" ;;
    tarball) echo "tinker-archive-$2-linux-x86_64.tar.gz" ;;
    esac
}

# ---------------------------------------------------------------------------------------------- inside the container

inside() {
    umask 022
    local home=/home/build src=/home/build/src out=/home/build/out
    local target=$home/target
    cd "$src"
    export CARGO_TARGET_DIR=$target
    # What the checks build is thrown away: without these the volume holds gigabytes more.
    export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
    # Decimal, as docker counts.
    held() { du -s -h --si "$home" 2>/dev/null | cut -f1; }
    local checked=

    if [ "$SKIP" = no ]; then
        echo "== checks"
        # One build at a time in the volume. The last release build goes first, so this run's is made from nothing.
        rm -rf "$target/release-linux"
        cargo fmt --all --check
        cargo clippy --workspace --all-targets --locked -- -D warnings
        cargo test --workspace --locked
        cargo clippy --workspace --all-targets --locked --no-default-features -- -D warnings
        cargo test --workspace --locked --no-default-features
        # More than half of the volume, and nothing below uses it. Kept, it and the release build together pass 9 GB.
        checked="; after the checks, before their build was deleted, $(held)"
        rm -rf "$target/debug"
    fi

    echo "== build"
    local own=$target/release-linux
    export CARGO_TARGET_DIR=$own
    mkdir -p "$own"
    # The last prefix that fits is the one taken, so the longer come later.
    cat >"$own/release.toml" <<CONFIG
[target.$TRIPLE]
rustflags = [
    "--remap-path-prefix=$home=build",
    "--remap-path-prefix=$CARGO_HOME=cargo",
    "--remap-path-prefix=$src=.",
    "--remap-path-prefix=$target=target",
]
[profile.release]
debug = "line-tables-only"
strip = "none"
CONFIG
    set -- --release --locked --target "$TRIPLE" --config "$own/release.toml"
    cargo build "$@" -p tinker-archive-gui -p tinker-archive-cli
    cargo build "$@" -p tinker-archive-gui --example notices
    local built=$own/$TRIPLE/release

    local stage=$own/stage
    rm -rf "$stage" "$out"
    mkdir -p "$stage/programs" "$out"
    local symbols=$out/symbols/tinker-archive-$VERSION$SUFFIX-linux-x86_64
    mkdir -p "$symbols"
    local program
    for program in tinker-archive tka; do
        objcopy --only-keep-debug "$built/$program" "$symbols/$program.debug"
        cp "$built/$program" "$stage/programs/$program"
        objcopy --strip-unneeded --add-gnu-debuglink="$symbols/$program.debug" "$stage/programs/$program"
    done

    echo "== check the programs"
    local tka=$stage/programs/tka says
    says=$("$tka" --version)
    case " $says " in
    *" $VERSION "*) ;;
    *) stop "tka --version says '$says', not $VERSION" ;;
    esac
    # Samples of others, from the tests. Listing them shows that RAR is in.
    local sample
    for sample in test_read_format_rar.rar test_read_format_rar5_compressed.rar; do
        "$tka" list "crates/core/tests/data/rar/libarchive/$sample" >/dev/null || stop "tka cannot list $sample"
    done
    local newest
    for program in "$stage/programs/tinker-archive" "$tka"; do
        readelf -h "$program" | grep -q 'Type: *DYN' || stop "${program##*/} is not position independent"
        readelf -d "$program" | grep -q -E 'BIND_NOW|Flags:.* NOW' || stop "${program##*/} is not bound at start"
        newest=$(objdump -T "$program" | grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -V | tail -n 1)
        [ "$(printf '%s\n2.35\n' "$newest" | sort -V | tail -n 1)" = 2.35 ] ||
            stop "${program##*/} needs glibc $newest, newer than 2.35"
        ! grep -a -q -F "$home" "$program" || stop "${program##*/} holds a path of this machine"
        echo "   ${program##*/}: PIE, bound at start, glibc $newest"
    done

    echo "== the tree of files"
    local tree=$stage/tree
    local share=$tree/share
    mkdir -p "$tree/bin" "$share/applications" "$share/metainfo" "$share/man/man1" \
        "$share/bash-completion/completions" "$share/fish/vendor_completions.d" "$share/doc/tinker-archive" \
        "$share/icons/hicolor/scalable/apps" "$stage/zsh"
    cp "$stage/programs/tinker-archive" "$stage/programs/tka" "$tree/bin/"
    cp packaging/linux/tinker-archive.desktop "$share/applications/"
    local size
    for size in 16 24 32 48 64 128 256; do
        install -D -m 644 "packaging/icons/app-$size.png" "$share/icons/hicolor/${size}x$size/apps/tinker-archive.png"
    done
    cp docs/design/gui/app-icon.svg "$share/icons/hicolor/scalable/apps/tinker-archive.svg"
    local id date
    id=$(cat packaging/app-id)
    date=$(date -u -d "@$COMMIT_TIME" +%Y-%m-%d)
    sed -e "s/@ID@/$id/" -e "s/@VERSION@/$VERSION/" -e "s/@DATE@/$date/" packaging/linux/metainfo.xml \
        >"$share/metainfo/$id.metainfo.xml"
    cargo run --quiet "$@" -p tinker-archive-cli --example man -- "$stage/tka.1"
    gzip -9 -n -c "$stage/tka.1" >"$share/man/man1/tka.1.gz"
    "$tka" completions bash >"$share/bash-completion/completions/tka"
    "$tka" completions zsh >"$stage/zsh/_tka"
    "$tka" completions fish >"$share/fish/vendor_completions.d/tka.fish"
    # A dry run's package sorts below the release, so that the two can be told apart once installed.
    local deb_version=$VERSION-1
    [ -z "$SUFFIX" ] || deb_version="$VERSION~${SUFFIX#-}-1"
    local doc=$share/doc/tinker-archive
    cp packaging/linux/copyright "$doc/copyright"
    cp crates/unrar/LICENSE.md "$doc/UnRAR-LICENSE.md"
    "$built/examples/notices" >"$doc/THIRD-PARTY-NOTICES.txt"
    printf 'tinker-archive (%s) unstable; urgency=medium\n\n  * See CHANGELOG.md.\n\n -- %s  %s\n' \
        "$deb_version" "$MAINTAINER" "$(date -u -R -d "@$COMMIT_TIME")" | gzip -9 -n >"$doc/changelog.Debian.gz"

    desktop-file-validate "$share/applications/tinker-archive.desktop"
    appstreamcli validate --no-net "$share/metainfo/$id.metainfo.xml"

    # Every package must hold the licences. $1: what it is; $2: the list of what it holds.
    holds_licences() {
        local file
        for file in UnRAR-LICENSE.md THIRD-PARTY-NOTICES.txt copyright; do
            echo "$2" | grep -q "share/doc/tinker-archive/$file\$" || stop "the $1 is missing $file"
        done
    }
    local made="" file

    case ,$ONLY, in *,deb,*)
        echo "== deb"
        local deb=$stage/deb
        mkdir -p "$deb/DEBIAN" "$deb/usr/share/zsh/vendor-completions"
        cp -r "$tree/bin" "$tree/share" "$deb/usr/"
        cp "$stage/zsh/_tka" "$deb/usr/share/zsh/vendor-completions/_tka"
        install -D -m 644 packaging/linux/lintian-overrides "$deb/usr/share/lintian/overrides/tinker-archive"
        local needs
        mkdir -p "$stage/shlibs/debian"
        printf 'Source: tinker-archive\n\nPackage: tinker-archive\nArchitecture: amd64\n' >"$stage/shlibs/debian/control"
        needs=$(cd "$stage/shlibs" && dpkg-shlibdeps -O "$deb/usr/bin/tinker-archive" "$deb/usr/bin/tka" |
            sed -n 's/^shlibs:Depends=//p')
        [ -n "$needs" ] || stop "dpkg-shlibdeps names nothing"
        cat >"$deb/DEBIAN/control" <<CONTROL
Package: tinker-archive
Version: $deb_version
Architecture: amd64
Maintainer: $MAINTAINER
Installed-Size: $(du -k -s "$deb/usr" | cut -f1)
Depends: $needs, $LOADED
Recommends: xdg-desktop-portal, $OPENGL
Section: utils
Priority: optional
Homepage: https://github.com/tinkerindustries/tinker-archive
Description: opens and extracts ZIP, 7z, RAR, tar and gzip archives
 Tinker Archive opens an archive, shows what is in it, and extracts all of it or
 what you choose. It only extracts: it does not create archives.
 .
 The command line, tka, comes with it. Reading RAR uses the UnRAR source, which
 has a licence of its own.
CONTROL
        file=$(download deb "$VERSION$SUFFIX")
        dpkg-deb --build --root-owner-group "$deb" "$out/$file" >/dev/null
        holds_licences deb "$(dpkg-deb -c "$out/$file")"
        lintian --fail-on error "$out/$file"
        made="$made $file"
        ;;
    esac

    case ,$ONLY, in *,appimage,*)
        echo "== AppImage"
        local appdir=$stage/AppDir
        mkdir -p "$appdir/usr/share/zsh/vendor-completions"
        cp -r "$tree/bin" "$tree/share" "$appdir/usr/"
        cp "$stage/zsh/_tka" "$appdir/usr/share/zsh/vendor-completions/_tka"
        install -m 755 packaging/linux/AppRun "$appdir/AppRun"
        cp packaging/linux/tinker-archive.desktop "$appdir/"
        cp packaging/icons/app-256.png "$appdir/tinker-archive.png"
        ln -s tinker-archive.png "$appdir/.DirIcon"
        file=$(download appimage "$VERSION$SUFFIX")
        ARCH=x86_64 SOURCE_DATE_EPOCH=$COMMIT_TIME /opt/appimagetool/AppRun --no-appstream \
            --runtime-file /opt/runtime-x86_64 "$appdir" "$out/$file"
        rm -rf "$stage/unpacked"
        mkdir -p "$stage/unpacked"
        (cd "$stage/unpacked" && "$out/$file" --appimage-extract >/dev/null)
        holds_licences AppImage "$(cd "$stage/unpacked" && find . -type f)"
        made="$made $file"
        ;;
    esac

    case ,$ONLY, in *,tarball,*)
        echo "== tarball"
        local top=tinker-archive-$VERSION
        rm -rf "$stage/tarball"
        mkdir -p "$stage/tarball/$top/share/zsh/site-functions"
        cp -r "$tree/bin" "$tree/share" "$stage/tarball/$top/"
        cp "$stage/zsh/_tka" "$stage/tarball/$top/share/zsh/site-functions/_tka"
        file=$(download tarball "$VERSION$SUFFIX")
        tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$COMMIT_TIME" -C "$stage/tarball" -cf - "$top" |
            gzip -9 -n >"$out/$file"
        holds_licences tarball "$(tar -tzf "$out/$file")"
        made="$made $file"
        ;;
    esac

    echo
    for file in $made; do
        printf '  %8s KB  %s\n' "$(du -k "$out/$file" | cut -f1)" "$file"
    done
    echo "The volume $VOLUME holds $(held)$checked." >"$home/space"
}

if [ "${1:-}" = --inside ]; then
    inside
    exit 0
fi

# ------------------------------------------------------------------------------------------------------ on the machine

cd "$(dirname "$0")/.."

out= dry=no skip=no only=appimage,deb,tarball
while [ $# -gt 0 ]; do
    case $1 in
    --out) out=${2:?--out needs a folder} && shift ;;
    --dry-run) dry=yes ;;
    --skip-tests) skip=yes ;;
    --only) only=${2:?--only needs a list} && shift ;;
    --sign) stop "there is nothing to sign on Linux: SHA256SUMS is what there is" ;;
    *)
        echo "release-linux: unknown option $1" >&2
        exit 2
        ;;
    esac
    shift
done
[ "$skip" = no ] || [ "$dry" = yes ] || stop "--skip-tests goes only with --dry-run"
[ -n "${TKA_MAINTAINER:-}" ] || [ "$dry" = yes ] ||
    stop "TKA_MAINTAINER is not set: who maintains the packages, as \"Name <address>\". Only --dry-run goes without"
for package in $(printf '%s' "$only" | tr , ' '); do
    case $package in
    appimage | deb | tarball) ;;
    *) stop "--only knows appimage, deb and tarball, not $package" ;;
    esac
done

missing=
command -v git >/dev/null 2>&1 || missing="$missing
  git: https://git-scm.com/downloads"
engine=
for candidate in docker podman; do
    if command -v "$candidate" >/dev/null 2>&1; then
        engine=$candidate
        break
    fi
done
if [ -z "$engine" ]; then
    missing="$missing
  docker or podman: https://docs.docker.com/get-docker/ or https://podman.io"
elif ! "$engine" info >/dev/null 2>&1; then
    missing="$missing
  a running $engine: '$engine info' does not answer"
fi
[ -z "$missing" ] || stop "missing:$missing"

# Git Bash would turn the container's paths into Windows ones.
run_engine() {
    MSYS_NO_PATHCONV=1 "$engine" "$@"
}

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || stop "no version in Cargo.toml"
commit=$(git rev-parse --short=10 HEAD)
commit_time=$(git log -1 --format=%ct)
if [ "$dry" = no ]; then
    [ -z "$(git status --porcelain)" ] || stop "the work tree is changed:
$(git status --porcelain)"
    git tag --points-at HEAD | grep -q -x "v$version" || stop "HEAD does not have the tag v$version"
    suffix=
else
    suffix=-dev.$commit
fi

mkdir -p "${out:-target/dist}"
out=$(cd "${out:-target/dist}" && pwd)
if command -v cygpath >/dev/null 2>&1; then
    out=$(cygpath -m "$out")
fi

echo "== image"
run_engine build --platform linux/amd64 -t "$IMAGE" -f packaging/linux/Containerfile packaging/linux

# What is packed: the commit, or in a dry run the tree as it is, by way of an index of its own, so that neither the
# real index nor the stash is touched.
temporary=$(mktemp -d)
container=tinker-archive-release-$$
cleanup() {
    run_engine rm -f "$container" >/dev/null 2>&1 || true
    rm -rf "$temporary"
}
trap cleanup EXIT
packed=HEAD
if [ "$dry" = yes ]; then
    packed=$(
        export GIT_INDEX_FILE="$temporary/index"
        git read-tree HEAD && git add -A && git write-tree
    )
fi

echo "== build in the container"
# The files get the time they are unpacked at, not the commit's: cargo goes by times, and what it built last time is
# still in the volume.
git -c tar.umask=022 archive --format=tar "$packed" |
    run_engine run -i --name "$container" --platform linux/amd64 -v "$VOLUME:/home/build" \
        -e "VERSION=$version" -e "SUFFIX=$suffix" -e "COMMIT_TIME=$commit_time" -e "SKIP=$skip" -e "ONLY=$only" \
        ${CARGO_BUILD_JOBS:+-e "CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"} \
        -e "MAINTAINER=${TKA_MAINTAINER:-The tinker-archive authors <noreply@tinker-archive.invalid>}" \
        "$IMAGE" bash -c 'rm -rf src && mkdir src && tar -x -m -C src && exec bash src/packaging/release-linux.sh --inside'
# No sums while the files are being replaced: a copy that fails leaves none rather than wrong ones.
rm -f "$out/SHA256SUMS-linux"
run_engine cp "$container:/home/build/out/." "$out"
# Of every package of this version that the folder holds, as it is now: --only leaves the others where they were.
(
    cd "$out"
    set --
    for package in appimage deb tarball; do
        file=$(download "$package" "$version$suffix")
        [ ! -f "$file" ] || set -- "$@" "$file"
    done
    [ $# -gt 0 ] || stop "there is no package in $out"
    sums=$(sha256sum "$@")
    # Git Bash puts a * before each name, the other systems' files have two spaces.
    printf '%s\n' "$sums" | sed 's/ \*/  /' >SHA256SUMS-linux
)

echo "In $out, with SHA256SUMS-linux and symbols/"
echo "Nothing was uploaded, tagged or published. Next: try the files, then join the SHA256SUMS parts."
echo "Space taken: the image $IMAGE is $(run_engine images --format '{{.Size}}' "$IMAGE")."
run_engine cp "$container:/home/build/space" - | tar -xO
echo "The crates and the build are kept in a volume for the next run. To delete it:"
echo "    $engine volume rm $VOLUME"
