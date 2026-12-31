# tinker-archive

A very fast archive extractor for Windows, macOS and Linux, with a command line and a desktop app.

It opens **ZIP, tar, gzip, 7z and RAR**. It only extracts: it does not create archives.

> See the [known gaps](#known-gaps), and [docs/PLAN.md](docs/PLAN.md) for what is built and what is next.

The website is [archive.tinkerindustries.co](https://archive.tinkerindustries.co), made from [`website`](website).

## Download

From the [latest release](https://github.com/tinkerindustries/tinker-archive/releases/latest). Each file holds the desktop
app and the command line, `tka`, and `SHA256SUMS` is beside them:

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
> - Check a download: `certutil -hashfile FILE SHA256`, `shasum -a 256 FILE` or `sha256sum FILE`, against `SHA256SUMS`.

### What Linux needs

The app in the AppImage and in the tarball uses these libraries of the system. Without them it does not start, though
`tka` does. A desktop usually has them, and the `.deb` brings them in. The names are those of Debian and Ubuntu:

- always: `libfontconfig1`
- under X11: `libx11-6`, `libx11-xcb1`, `libxcursor1`, `libxi6` and `libxkbcommon-x11-0`
- under Wayland: `libwayland-client0`, `libwayland-cursor0` and `libxkbcommon0`

The AppImage also needs FUSE (`fusermount3`), or `--appimage-extract-and-run`.

### `tka` in a terminal

- Windows installer: tick `Make the tka command available` in Setup.
- Windows zip: add the folder's `bin` to your `Path`. For completion in PowerShell, add to your profile the line
  `. 'C:\where\you\put\it\completions\tka.ps1'`.
- macOS:
  `sudo mkdir -p /usr/local/bin && sudo ln -s "/Applications/Tinker Archive.app/Contents/Helpers/tka" /usr/local/bin/tka`
- deb: it is there already.
- tarball: link `bin/tka` into `~/.local/bin`.
- AppImage: make a link named `tka` to the file.

### In the file manager

`Extract here` and `Extract to folder` are added by you: on Windows by Setup or the app's Settings, and on Linux by the
app's Settings. Windows 11 shows them under **Show more options**. On macOS they come with the app, in the Finder's menu
under **Services**.

### Removing it

- Windows installer: Settings, Apps, Installed apps. Windows zip: turn the switches off in the app's Settings, then
  delete the folder.
- macOS: move the app to the Bin.
- Linux: turn the switches off in the app's Settings first, then remove the package or the files.

Your settings stay, so that installing again finds them. To delete them too, remove the folder
`%APPDATA%\Tinker Archive` on Windows, `~/Library/Application Support/Tinker Archive` on macOS, or
`~/.config/tinker-archive` on Linux.

## The desktop app

    cargo build --release -p tinker-archive-gui

It needs Rust 1.95, and on Linux `pkg-config` and `libfontconfig-dev`. The program is `tinker-archive`. On macOS,
`crates/gui/scripts/bundle-macos.sh` makes an app bundle for development, so that the Finder can hand it files.

On Windows and Linux, the app's Settings can add `Extract here` and `Extract to folder` to the file manager's menu, and
offer the app for opening archives. All are off until you turn them on. On macOS the two commands are under `Services`
in the Finder's menu, once the app is bundled. The downloads are made by the scripts in [`packaging`](packaging), run by
hand on each system.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png)](https://slint.dev)

The app's interface is built with [Slint](https://slint.dev), under its Royalty-free licence.

### Known gaps

- No screen reader has been tried. The app gives headings, sheets and the folder tree their roles, and hides what is
  behind an open sheet.
- The Windows contrast themes, and following a change of theme or text size while the app runs, have not been tried on
  a real Windows desktop.
- Dragging files in and out on Linux has been tried by script, under X11, sway, and the compositors of GNOME and KDE. It
  has not been tried by hand in a full desktop, or with programs in a sandbox such as Flatpak.
- No real drag out has been tried by hand on macOS or Windows.
- Names written only in Han characters do not show whether they are Japanese or Chinese. They are drawn in the form of
  the user's own language, or of the system's choice.

## Licence

tinker-archive's own code is MIT: see [LICENSE](LICENSE).

**Reading RAR uses the official UnRAR source, which is not MIT.** It is in [`crates/unrar`](crates/unrar) under
[its own licence](crates/unrar/LICENSE.md), which among other things forbids using it to build a RAR compressor. A binary
built with RAR support, which is the default, is distributed under both, and that file goes with it.

To build without it, so that everything is MIT-compatible and RAR files are reported as unsupported:

    cargo build --release -p tinker-archive-cli --no-default-features

Building with RAR needs a C++ compiler: Visual Studio's build tools, Xcode's command line tools, or g++.
