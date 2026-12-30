# tinker-archive

A very fast archive extractor for Windows, macOS and Linux, with a command line and a desktop app.

It opens **ZIP, tar, gzip, 7z and RAR**. It only extracts: it does not create archives.

> 0.1.0 is the first release: see the [known gaps](#known-gaps-in-the-first-version), and [docs/PLAN.md](docs/PLAN.md) for
> what is built and what is next.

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

The app in the AppImage and in the tarball uses the system's `libfontconfig1`: without it the app does not start, though
`tka` does. The `.deb` brings it in. The AppImage also needs FUSE (`fusermount3`), or `--appimage-extract-and-run`.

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

### Known gaps in the first version

- Screen readers: there are no roles for headings, dialogs or the folder tree, and what is behind an open sheet can
  still be reached in browse mode. No screen reader has been tried.
- There is no Windows high-contrast theme.
- A typed password is held in a string of Slint's, which is freed but not wiped. The app empties the field when the
  sheet closes, and wipes its own copy.
- Before several archives are extracted at once there is no question about low space, only before one.
- Windows' text size is read when the app starts: a change takes effect at the next start.
- Some symbols and rare scripts in names can be drawn as blanks, where no font that was chosen has them. Mathematical
  and circled letters, which would be among them, are shown as ordinary letters, and the row says that the name has
  unusual characters. What is extracted has the name as it is.
- Linux: files cannot be dragged out, and can be dragged in only under X11.
- Characters that the app's own font lacks are drawn with a font that Slint picks without knowing the language: the
  Japanese comma can appear in its Chinese form, and a few accented letters have the accent too high.
- A click on an empty part of the password sheet takes the keyboard from the field: click the field to go on typing.

## Licence

tinker-archive's own code is MIT: see [LICENSE](LICENSE).

**Reading RAR uses the official UnRAR source, which is not MIT.** It is in [`crates/unrar`](crates/unrar) under
[its own licence](crates/unrar/LICENSE.md), which among other things forbids using it to build a RAR compressor. A binary
built with RAR support, which is the default, is distributed under both, and that file goes with it.

To build without it, so that everything is MIT-compatible and RAR files are reported as unsupported:

    cargo build --release -p tinker-archive-cli --no-default-features

Building with RAR needs a C++ compiler: Visual Studio's build tools, Xcode's command line tools, or g++.
