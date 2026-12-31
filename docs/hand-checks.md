# What a person still has to try

Apart from A, none of this has been tried yet: it needs eyes, a real file manager or a real install. Numbers are those
of the checks in [design/packaging.md](design/packaging.md), section 9.

## Windows

Build first, in PowerShell 7, from the repository. `D:\try` is any empty folder.

    $env:CARGO_TARGET_DIR = 'D:\try\target'
    packaging\release-windows.ps1 -DryRun -SkipTests -Out D:\try\out

**A. Install, upgrade and remove, by script (checks 9, 10, 12).** Done on 30 December 2026, on Windows 11: the first run
found that an upgrade turned every choice off, and with that put right all is as expected. Again after any change to the
installer or to `--integrate`. Close Tinker Archive first.

    packaging\windows\test-install.ps1 -Setup (Get-Item D:\try\out\*-setup.exe) -ChangeMyRegistry

It installs for real, for two to three minutes, and needs no administrator rights:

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

**K. Contrast themes and text size.** With the app open on an archive, and then again with a sheet open:

1. In Settings, `Accessibility`, `Contrast themes`, turn on each of the four in turn, then none. The open window follows
   each time. All text can be read, the selected row, the ticks and the focus can be seen, and every button has an
   outline. Afterwards the colours are the app's own again, light or dark as Windows is.
2. In `Accessibility`, `Text size`, choose 150%, then 225%, then 100%, with `Apply` each time. The open window follows,
   and nothing is clipped.

## macOS

**G. Finder's menu (check 22).** `crates/gui/scripts/bundle-macos.sh ~/Applications`, then right-click one archive, and
several: `Extract here` and `Extract to folder` are under `Services` or `Quick Actions`, with the app open and closed,
and again after logging out and in.

**H. The download (check 23).** `packaging/release-macos.sh --dry-run --out ~/try`. Upload the `.dmg` somewhere private
and download it with a browser, so that macOS marks it, and follow the steps under [Download](../README.md#download) to open it.
Then make the `tka` link and run `tka --version` in Terminal.

## Linux

Build first: `packaging/release-linux.sh --dry-run --out ~/try`.

**I. File managers (check 24).** Install the `.deb` and turn both commands on in the app's Settings. In Files, Dolphin,
Nemo and Thunar: both commands on one file and on several, with names holding spaces, quotes, `$` and `%`, and one
called `--extract-to.zip`.

**J. The desktop (checks 27 to 29).** The AppImage opens a window, after `chmod +x`. After installing the `.deb`: the
icon is right in the menu and on the taskbar, `man tka` shows the page, and `tka <Tab>` completes in bash, zsh and fish.

**M. Dragging on Linux (check 15 of [design/gui.md](design/gui.md)).** In a full GNOME session and a full KDE session, on
Wayland and on X11, with a real mouse:

1. Drag an archive from the file manager onto the window: it opens.
2. Drag one file, and then three items, from the list to the file manager and to the desktop. The files arrive, and the
   window goes on answering.
3. Press Escape during a drag: nothing is copied, and the next drag works.
4. Copy a name in another program and paste it into the password field, before and after a drag.
5. Drag a file to a program installed with Flatpak, and note what it does.

## All three

**N. Dragging out, on Windows and macOS (check 15).** Drag one file, and then three items, to Explorer or the Finder, and
the same again at once from the same window. Every drag starts, the files arrive with the download mark, and a click on
a row afterwards selects it. Then drag something that takes over a second to get ready, with the button held throughout.

**L. Screen readers (check 30 of [design/gui.md](design/gui.md)).** NVDA and Narrator on Windows, VoiceOver on macOS,
Orca on Linux. Open an archive with folders in it, and one with a password:

1. The archive's name is read as a heading, and heading navigation (`H` in NVDA's browse mode) finds it.
2. With the arrow keys in the list, each row is read once: name, size, date, its level, and whether it is open and
   selected.
3. When a sheet opens, it is read as a dialog with its heading. Nothing behind it can be reached, in browse mode too.
   When it closes, the reader is back where it was.
4. A wrong password is read out at once. Progress is read at most five times in a job, and then the result.
