# tinker-archive

A very fast archive extractor for Windows, macOS and Linux, with a command line and a desktop app.

It opens **ZIP, tar, gzip, 7z and RAR**. It only extracts: it does not create archives.

> Early development. See [docs/PLAN.md](docs/PLAN.md) for what is built and what is next.

## Download

No release has been made yet. A release will be these files, each holding the desktop app and the command line, `tka`,
with `SHA256SUMS` beside them:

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

## What a person still has to try

None of this has been tried yet: it needs eyes, a real file manager or a real install. Numbers are those of the checks
in [docs/design/packaging.md](docs/design/packaging.md), section 9.

### Windows

Build first, in PowerShell 7, from the repository. `D:\try` is any empty folder.

    $env:CARGO_TARGET_DIR = 'D:\try\target'
    packaging\release-windows.ps1 -DryRun -SkipTests -Out D:\try\out

**A. Install, upgrade and remove, by script (checks 9, 10, 12).** Close Tinker Archive first.

    packaging\windows\test-install.ps1 -Setup (Get-Item D:\try\out\*-setup.exe) -ChangeMyRegistry

It installs for real, for about two minutes, and needs no administrator rights:

- In the registry, `HKEY_CURRENT_USER` only: the file types and menu entries under `Software\Classes` for `.zip`, `.7z`,
  `.rar`, `.tar`, `.tgz`, `.gz` and `.001` (no default app changes), `Software\TinkerArchive`, one value in
  `Software\RegisteredApplications`, the uninstall entry, and `D:\tka-install-test\bin` on your `Path`.
- Files: a Start menu shortcut, `D:\tka-install-test`, and `%APPDATA%\Tinker Archive`, where your settings are copied
  aside and put back.

The uninstaller, which is what is being tested, takes it all away again. The script refuses to start if anything of the
app's is already there. It ends with `All as expected.`, or lists every difference, repairs nothing and keeps your old
`Path` in `D:\tka-install-test-results`.

**B. Setup by hand (checks 11, 13, 14, 16).**

1. Note which app opens a `.zip`. Run the setup file, choose `More info`, `Run anyway`. The first time all four boxes
   are empty.
2. Tick all four, `Install`, and on the last page tick `Choose default apps in Windows Settings`: the app's own page
   opens.
3. Double-click a `.zip`: the app of step 1 still opens it. `Open with` lists Tinker Archive.
4. In the app's Settings, turn `Extract here` off. Run Setup again: that box is empty, the other three are ticked.
5. Once more with Windows in dark mode, in a high-contrast theme, with the keyboard only, and with Narrator reading each
   box.

**C. While it runs (checks 17, 18).**

1. With the app open and idle, run Setup again: it lists the app, and `Close them` closes it.
2. Start extracting a large archive and run Setup: the app asks `Stop extracting?`, and no file is left half written.
3. With the app open, remove it from Installed apps: it says `Tinker Archive or tka is still running.` and removes
   nothing until you close it.

**D. Explorer's menu (checks 19 to 21).** With both commands ticked. On Windows 11 they are under `Show more options`.

1. Both commands on a `.zip`, `.7z`, `.rar`, `.tar`, `.tar.gz`, `.tgz` and `.gz`, also for a type that WinRAR or 7-Zip
   owns.
2. They show on `a.7z.001` and `a.zip.001`, and not on `a.001`.
3. Select 1, 5, 16 and then 100 archives and choose `Extract to folder`: one window each time, everything extracted.
   Select all parts of a RAR set: it is read as one archive.

**E. Looks (checks 27, 31).** Icons in Explorer and the taskbar at 100, 125, 150 and 200%. In Settings, tick and untick
each box, also with the window at its smallest.

**F. A clean Windows (checks 5, 15).** In Windows Sandbox, run the installer: the app and `tka --version` start. Make
the app the default for `.zip`, uninstall, and double-click a `.zip`: Windows asks which app to use.

### macOS

**G. Finder's menu (check 22).** `crates/gui/scripts/bundle-macos.sh ~/Applications`, then right-click one archive, and
several: `Extract here` and `Extract to folder` are under `Services` or `Quick Actions`, with the app open and closed,
and again after logging out and in.

**H. The download (check 23).** `packaging/release-macos.sh --dry-run --out ~/try`. Upload the `.dmg` somewhere private
and download it with a browser, so that macOS marks it, and follow the steps under [Download](#download) to open it.
Then make the `tka` link and run `tka --version` in Terminal.

### Linux

Build first: `packaging/release-linux.sh --dry-run --out ~/try`.

**I. File managers (check 24).** Install the `.deb` and turn both commands on in the app's Settings. In Files, Dolphin,
Nemo and Thunar: both commands on one file and on several, with names holding spaces, quotes, `$` and `%`, and one
called `--extract-to.zip`.

**J. The desktop (checks 27 to 29).** The AppImage opens a window, after `chmod +x`. After installing the `.deb`: the
icon is right in the menu and on the taskbar, `man tka` shows the page, and `tka <Tab>` completes in bash, zsh and fish.

## Licence

tinker-archive's own code is MIT: see [LICENSE](LICENSE).

**Reading RAR uses the official UnRAR source, which is not MIT.** It is in [`crates/unrar`](crates/unrar) under
[its own licence](crates/unrar/LICENSE.md), which among other things forbids using it to build a RAR compressor. A binary
built with RAR support, which is the default, is distributed under both, and that file goes with it.

To build without it, so that everything is MIT-compatible and RAR files are reported as unsupported:

    cargo build --release -p tinker-archive-cli --no-default-features

Building with RAR needs a C++ compiler: Visual Studio's build tools, Xcode's command line tools, or g++.
