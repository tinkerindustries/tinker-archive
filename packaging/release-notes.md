<!-- The text of a release's page. Copy it, fill in what is in angle brackets, and take out this line. -->

## Changes

<!-- From CHANGELOG.md. -->

## Downloads

Each holds the desktop app and the command line, `tka`. `SHA256SUMS` has a line for each.

| File | For |
|---|---|
| `tinker-archive-<version>-windows-x64-setup.exe` | Windows: installs for you alone, without administrator rights |
| `tinker-archive-<version>-windows-x64.zip` | Windows: the same files, nothing installed |
| `tinker-archive-<version>-macos-arm64.dmg` | macOS 11 or later, on Apple silicon |
| `tinker-archive_<version>-1_amd64.deb` | Ubuntu 22.04, Debian 12, or later |
| `tinker-archive-<version>-linux-x86_64.AppImage` | Other Linux with glibc 2.35 or later, in one file |
| `tinker-archive-<version>-linux-x86_64.tar.gz` | The same, unpacked |

> **These downloads are not signed yet**, so your system will warn you.
>
> - Windows: choose **More info**, then **Run anyway**. If Smart App Control is on, Windows blocks the app and offers no
>   way round it. Please don't turn Smart App Control off for this.
> - macOS 15 or later: open the app once and choose **Done**. Then open System Settings, Privacy & Security, scroll down
>   and choose **Open Anyway**.
> - Linux: the app in the AppImage and in the tarball needs `libfontconfig1` and
>   [a few libraries of X11 or Wayland](https://github.com/tinkerindustries/tinker-archive#what-linux-needs), which a
>   desktop usually has. The AppImage needs FUSE (`fusermount3`) or `--appimage-extract-and-run`.
> - Check a download: `certutil -hashfile FILE SHA256`, `shasum -a 256 FILE` or `sha256sum FILE`, against `SHA256SUMS`.

## Licences

tinker-archive's own code is under the MIT licence. **Reading RAR uses the official UnRAR source, which is not MIT**: it
has its own licence, which among other things forbids using it to make a RAR compressor. Every download holds that
licence and the notices of everything else that is in the programs.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

The app's interface is built with [Slint](https://slint.dev), under its Royalty-free licence.
