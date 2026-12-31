# Packaging and shell integration

The specification for phase 7. The build phase follows it; where it proves wrong, the PR says so. Plain statements are
requirements. "Why" lines are not, but read them before changing what they explain. **Not confirmed** marks what no
primary source or test settled; each has a check in [section 9](#9-acceptance-checks).

1. [What is offered](#1-what-is-offered)
2. [One switchboard](#2-one-switchboard)
3. [The Windows installer](#3-the-windows-installer)
4. [Right-click commands](#4-right-click-commands)
5. [The switches in Settings](#5-the-switches-in-settings)
6. [Icons](#6-icons)
7. [Release scripts](#7-release-scripts)
8. [Fixed identifiers](#8-fixed-identifiers)
9. [Acceptance checks](#9-acceptance-checks)
10. [What each machine needs](#10-what-each-machine-needs)
11. [Open questions](#11-open-questions)
12. [Rejected](#12-rejected)
13. [Sources](#13-sources)

## 1. What is offered

| File | Holds | Expected size |
|---|---|---|
| `tinker-archive-0.1.0-windows-x64-setup.exe` | App and `tka`, installed for this user | 10 to 12 MB |
| `tinker-archive-0.1.0-windows-x64.zip` | The same files, nothing installed | 12.3 MB |
| `tinker-archive-0.1.0-macos-arm64.dmg` | `Tinker Archive.app`, with `tka` inside | 12 to 18 MB |
| `tinker-archive-0.1.0-linux-x86_64.AppImage` | App and `tka` in one file | 14 to 20 MB |
| `tinker-archive_0.1.0-1_amd64.deb` | App and `tka` | 11.4 MB |
| `tinker-archive-0.1.0-linux-x86_64.tar.gz` | App and `tka`, for any other distribution | 14 to 20 MB |
| `SHA256SUMS` | One line for each file above | |

The Windows figures come from real release builds of the two programs (23.4 and 4.8 MB unpacked, 28.9 MB with the
notices), packed with Deflate (12.3 MB) and LZMA2 (8.2 MB, to which the installer adds its own program). The `.deb`'s is
that of a dry run on the Linux machine. The others are estimates.

**The app and `tka` always come together.** *Why:* `tka` adds about 2 MB, and separate downloads would double what has
to be tested and explained.

**Architectures.**

- Windows: x64. Windows 11 on Arm runs it by emulation. A native Arm64 build needs a machine to test it on.
- macOS: Apple silicon only. *Why:* macOS 26 is the last release for Intel Macs, there is no Intel Mac here to test on,
  and a universal app is twice the size. `LSMinimumSystemVersion` is 11.0, the first for Apple silicon, and is only
  tested on the Mac's own version.
- Linux: x86_64, built against glibc 2.35, so Ubuntu 22.04, Debian 12 and Fedora 36 or later. See
  [Linux](#linux-release-linuxsh).

### Where files go

**Windows**, in `%LOCALAPPDATA%\Programs\Tinker Archive`, for one user and without administrator rights:

    tinker-archive.exe
    bin\tka.exe
    docs\LICENSE.txt  UnRAR-LICENSE.md  THIRD-PARTY-NOTICES.txt
    completions\tka.ps1
    unins000.exe  unins000.dat

`bin` holds only `tka.exe`, so that `PATH` gains one command. The zip holds the same without `unins000.*`, in one folder
`tinker-archive-0.1.0`. Its settings are still in `%APPDATA%\Tinker Archive`, so it is "no installer", not "leaves no
trace", and the README says so.

**macOS**, in `Tinker Archive.app/Contents`: `MacOS/tinker-archive`, `Helpers/tka`, and in `Resources` the icons,
licences, notices, `tka.1` and completions.

**Linux.** The deb and the tarball share one tree, under `/usr` and `tinker-archive-0.1.0/` respectively:

    bin/tinker-archive  bin/tka
    share/applications/tinker-archive.desktop
    share/icons/hicolor/{16x16,24x24,32x32,48x48,64x64,128x128,256x256}/apps/tinker-archive.png
    share/icons/hicolor/scalable/apps/tinker-archive.svg
    share/metainfo/io.github.tinkerindustries.TinkerArchive.metainfo.xml
    share/man/man1/tka.1.gz
    share/bash-completion/completions/tka
    share/zsh/vendor-completions/_tka        (deb; site-functions/_tka in the tarball)
    share/fish/vendor_completions.d/tka.fish
    share/doc/tinker-archive/{copyright,changelog.Debian.gz,UnRAR-LICENSE.md,THIRD-PARTY-NOTICES.txt}

### Getting `tka` on PATH

| Download | How |
|---|---|
| Windows installer | A choice, off by default. Adds `…\bin` to the user's `Path` |
| Windows zip | By hand. The README says which folder |
| macOS | By hand: `sudo mkdir -p /usr/local/bin && sudo ln -s "/Applications/Tinker Archive.app/Contents/Helpers/tka" /usr/local/bin/tka` |
| deb | It is in `/usr/bin` |
| tarball | By hand: link `bin/tka` into `~/.local/bin` |
| AppImage | A link named `tka` to the AppImage. `AppRun` starts `tka` when `ARGV0` ends in `tka` |

## 2. One switchboard

**The app writes and removes every association and menu entry, on Windows and Linux.** The installer and the Settings
sheet both call the same code, a new module `crates/gui/src/integrate`.

    tinker-archive --integrate open,here,folder,path     exactly these on, the others off
    tinker-archive --integrate none
    tinker-archive --integrate refresh                   what is on now, written again for this program's place

*Why:* with a second list of keys in the installer, a switch turned on in Settings would survive an uninstall. One list
can also be tested without an installer. **Do not add a `[Registry]` section to the installer.**

- It runs before the single-instance check, shows no window, and exits with 0, or 1 and a line on stderr.
- It is for the installer and is not in the README. `path` exists on Windows only.
- **An entry is ours to remove only if its command names this program, or a program that no longer exists.** So removing
  the installed copy leaves the entries of a zip copy, and the reverse.
- A switch is on if its entries name this program. Turning it on takes over the entries of another copy.
- At each normal start, off the UI thread: if entries name a program that no longer exists, run `refresh`. *Why:* people
  move the zip's folder and the AppImage.
- Every function takes the root it works under: a registry key or a folder. Tests use a key of their own under
  `HKCU\Software\TinkerArchive-Test-<pid>`, which they delete, and a temporary folder.
- In an AppImage "this program" is `$APPIMAGE`, not the current executable, which is in a mount that disappears.

### File names that look like options

Today `request()` in `crates/gui/src/main.rs` takes `--extract-here` and `--extract-to` anywhere, drops everything that
starts with `-psn_`, and has no `--`. A file named `--extract-to` would change the command, and one named `--integrate`
could change the switches. The rules, for the build phase to put in:

- **Options come first.** The first argument that is not one of ours ends them. From there on everything is a file.
- **`--` ends them too** and is not itself a file. Only the first one does that.
- **`--integrate` counts only as the very first argument**, with exactly one after it. If that is missing or unknown, or
  more follows, it changes nothing and exits with 1.
- `-psn_…` is dropped only on macOS, and only before the first file and before `--`.
- **Every entry we write on Windows and Linux has `--` before the files.** No entry relies on the first rule alone.

All the formats allow it. The desktop entry standard has arguments separated by spaces, with `%F` as one of them, and
KDE and Nemo split their lines in the same way. Thunar puts quoted names in the place of `%F` and gives the line to
`/bin/sh`. A Nautilus script is a shell script. In Explorer's commands `--` is an argument like any other. This is from
the standard and the programs' code; checks 33 and 24 try it.

*Why it matters most in Nautilus:* it passes bare names, and of files of every kind. The others pass full paths, which
cannot start with `-`.

An AppImage's own start code looks at the first argument that starts with `--`, wherever it is, and obeys it if it is
one of its `--appimage-…` options. With `--` or our option in front, that is never a file. `AppRun` must pass `"$@"` on
unchanged. `tka` has had `--` from the start.

### What is written on Windows

All under `HKEY_CURRENT_USER`. `EXE` is the full path of `tinker-archive.exe`.

| Switch | Key under `Software` | Value | Data |
|---|---|---|---|
| `open` | `Classes\<ProgID>` | (default) | `ZIP archive`, `7z archive`, `RAR archive`, `tar archive`, `gzip file` |
| | `Classes\<ProgID>\DefaultIcon` | (default) | `"EXE",-<icon id>` |
| | `Classes\<ProgID>\shell\open\command` | (default) | `"EXE" -- "%1"` |
| | `Classes\<extension>\OpenWithProgids` | `<ProgID>` | empty string |
| | `TinkerArchive\Capabilities` | `ApplicationName`, `ApplicationDescription`, `ApplicationIcon` | `Tinker Archive`, `Opens and extracts ZIP, 7z, RAR, tar and gzip archives`, `"EXE",-1` |
| | `TinkerArchive\Capabilities\FileAssociations` | `<extension>` | `<ProgID>` |
| | `RegisteredApplications` | `Tinker Archive` | `Software\TinkerArchive\Capabilities` |
| `here` | `Classes\SystemFileAssociations\<extension>\shell\TinkerArchive.ExtractHere` | `MUIVerb`, `Icon`, `MultiSelectModel` | `Extract here`, `"EXE",-1`, `Player` |
| | the same with `\command` | (default) | `"EXE" --extract-here -- "%1"` |
| `folder` | as `here`, with `TinkerArchive.ExtractToFolder` | | `Extract to folder`, `"EXE" --extract-to -- "%1"` |
| `path` | `HKCU\Environment` | `Path` | `…\bin` added at the end |

| Extension | ProgID | Icon id |
|---|---|---|
| `.zip` | `TinkerArchive.Zip.1` | 11 |
| `.7z` | `TinkerArchive.SevenZip.1` | 12 |
| `.rar` | `TinkerArchive.Rar.1` | 13 |
| `.tar`, `.tgz` | `TinkerArchive.Tar.1` | 14 |
| `.gz` | `TinkerArchive.Gzip.1` | 15 |

- **Never write the default value of an extension's key, and never touch `UserChoice`.** The first would take over
  another program's association. The second is Windows' record of what the user chose.
- Remove exactly the keys and values above. Then, going up from each, remove a key that has no values and no subkeys
  left, and stop at `Classes`, `SystemFileAssociations` or `Software`. Never remove a key with anything in it.
- After a change call `SHChangeNotify(SHCNE_ASSOCCHANGED, …)`, without which Windows may not notice until a restart.
- **`Path`:** read it unexpanded, keep its type, compare segments ignoring case and a final `\`, add at the end only if
  absent, remove only that segment, and write only if something changed. Then broadcast `WM_SETTINGCHANGE` with
  `Environment`. If it cannot be read, stop: never replace a value that was not read.
- `.001` gets the two commands and no ProgID. *Why:* nothing owns `.001`, so offering to open it would in practice take
  it over, and many programs split files that way.

**How Windows treats defaults.** A program can offer itself; only the user chooses. On Windows 10 and 11 there is no
supported way to set a default silently, and Microsoft's page on the older method says it does not apply. After the
switch is on, the app is in `Open with` and in Settings, Default apps. Windows may ask at the next double-click. On
Windows 11 `ms-settings:defaultapps?registeredAppUser=Tinker%20Archive` opens the app's own page there; Windows 10 gets
`ms-settings:defaultapps`. The wording is therefore "Offer", never "Make default".

## 3. The Windows installer

**Inno Setup 7.1.1**, script `packaging/windows/setup.iss`.

| Tool | Licence and cost | Per user, no rights | Dark mode | Choices page | Verdict |
|---|---|---|---|---|---|
| **Inno Setup** 7.1.1, 28 October 2026 | Own permissive licence, any use. Commercial users are "requested" to buy a licence, which is "not strictly required" ([question 4](#11-open-questions)) | Yes | Yes, follows Windows | Built in | **Chosen** |
| NSIS 3.13, 27 September 2026 | zlib | Yes | Not mentioned on its site | Built in, more script | Second choice |
| WiX | MS-RL, plus a maintenance fee for users with revenue from US$10,000 a year | Yes, with care | None found | Own dialogs in XML | More work for an MSI nobody asked for |
| MSIX | Part of Windows | Yes | System's own | None | Must be signed to be handed out. No place for the choices |
| Velopack | MIT | Yes | One window | None | Made for one-click installs and updates. No place for the choices |

It compiles from a command line (`ISCC.exe`) and its notes for 6.5.1 and 7.1 list screen reader fixes. High-contrast
themes switch its custom styles off. Nobody here has tried it with a screen reader.

### Settings that matter

| Directive | Value | Why |
|---|---|---|
| `AppId` | See [section 8](#8-fixed-identifiers) | Never changes |
| `PrivilegesRequired` | `lowest`, and no `PrivilegesRequiredOverridesAllowed` | One kind of install. The switches are per user, so a machine-wide one would only half work |
| `DefaultDirName` | `{localappdata}\Programs\Tinker Archive` | |
| `DisableDirPage`, `DisableProgramGroupPage`, `DisableReadyPage`, `DisableWelcomePage` | `yes` | One page with real choices. `/DIR=` still sets the folder. **Not confirmed** with the page off: check 10 needs it |
| `SetupArchitecture`, `ArchitecturesAllowed` | `x64`, `x64compatible` | |
| `MinVersion` | `10.0.17763` | First with dark mode. Windows 10 is not tested |
| `WizardStyle` | `modern dynamic windows11` | Follows light and dark |
| `UsePreviousTasks` | `no` | The registry says what is on, see below |
| `CloseApplications`, `RestartApplications` | `yes`, `no` | Never `force`: it would cut off a running extraction |
| `ChangesAssociations`, `ChangesEnvironment` | `no` | The app tells Windows itself |
| `Compression`, `SolidCompression` | `lzma2/max`, `yes` | |
| `VersionInfoVersion`, `AppVersion` | From the script's command line | One source, see [section 7](#7-release-scripts) |

No licence page. *Why:* MIT and UnRAR's licence ask for no click, and a page everyone skips protects nobody. The
licences are installed, and About opens them.

### Pages

Pictures show the plan; Inno Setup's own drawing wins where it differs. Each has light above dark.

**1. Choices.** The only page before installing. Its button says `Install`, which has to be set in code when the Ready
page is off.

![Choices](packaging/png/setup-1-choices.png)

| Part | Text |
|---|---|
| Title of the window | `Set up Tinker Archive` |
| Heading, line below | `Choose what to add`. `All of it is off unless you tick it. Run Setup again to change it.` |
| Text | `Tinker Archive works without any of these. None of them changes which app opens your archives: Windows asks you about that itself.` |
| `Opening archives` | `Offer Tinker Archive for opening archives` |
| `Right-click menu of archives` | `Extract here`, `Extract to folder` |
| `Terminal` | `Make the tka command available (adds it to PATH)` |

**2. In use**, only if the app or `tka` is running during an upgrade. The page is Inno Setup's own, with our wording.

![In use](packaging/png/setup-2-in-use.png)

`Close them` asks the program to close, as its close button does. An app that is extracting then shows its own
`Stop extracting?`. If it stays open, Setup offers to try again. **Not confirmed:** how the app answers Windows' Restart
Manager; check 17.

**3. [Installing](packaging/png/setup-3-installing.png).** A few seconds.

**4. Finished.**

![Finished](packaging/png/setup-4-finished.png)

Both boxes start empty. `Choose default apps in Windows Settings` appears only if the first choice was ticked. A silent
install runs neither.

**Removing** asks once:

![Remove](packaging/png/setup-5-remove.png)

### Upgrade, repair and changing choices

They are the same thing: run Setup again, a newer or the same one.

- The choices page shows what is on **now**, read from the registry, not what the last Setup was told. *Why:* they may
  have been changed in the app since. When the choices page comes up for the first time, unless `/TASKS` or
  `/MERGETASKS` was given, call `WizardSelectTasks` with the current state. Not in `InitializeWizard`: Setup has not
  made the boxes by then, and the call does nothing. A silent install goes through the page too.
- After copying, `[Run]` calls `--integrate` with exactly the ticked choices, hidden, and waits. If it fails, Setup says
  `Tinker Archive is installed, but its Explorer entries could not be written.` and finishes normally.
- An older version over a newer one is allowed. There is no data to convert.

### Silent use

    tinker-archive-0.1.0-windows-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /TASKS="open,here,folder,path"
    "%LOCALAPPDATA%\Programs\Tinker Archive\unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART

Task names are `open`, `here`, `folder` and `path`. Without `/TASKS`, a first install adds none, and an upgrade keeps
what is on. `/LOG=file` and `/DIR=folder` work as usual. Exit code 0 is success.

### Uninstalling

1. `InitializeUninstall` tries to open `tinker-archive.exe` and `bin\tka.exe` for writing. Windows refuses that for a
   program that is running, which was tried here with `tka`. If one is refused, ask, and look again on `Try again`:

   ![Still running](packaging/png/setup-6-remove-running.png)

   Silent: stop with a non-zero exit code and remove nothing. *Why not `AppMutex`:* it needs code in both programs, and
   it would also make Setup tell people to close the app by hand, before it could offer to do it.
2. `[UninstallRun]` calls `--integrate none`.
3. Remove the files, the Start menu shortcut and the uninstall entry.
4. Delete `licences.txt` in `%APPDATA%\Tinker Archive`, which About writes again when it is opened, and the folder if it
   is then empty. **Leave `settings.json`.**

*Why the settings stay:* a zip copy uses the same file, and removing the installed copy must not reset it. The file
holds four preferences and nothing about archives, and installing again finds them. The question says that they stay, so
nobody has to guess. A box to delete them would be one more choice for very little.

**What stays:** `settings.json`, Explorer's own notes, such as its list of recently used programs, and `UserChoice` if
the user had made the app the default. Windows then asks again at the next double-click (**not confirmed**, check 15).

### Everything an install writes

- The files in [section 1](#where-files-go).
- `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Tinker Archive.lnk`. No desktop icon.
- `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{12F3EF01-88C1-44D8-8534-661A0C192308}_is1`, by Inno Setup.
- The ticked rows of [section 2](#what-is-written-on-windows).
- Later, by the app: `%APPDATA%\Tinker Archive\settings.json` and `licences.txt`.

## 4. Right-click commands

Two commands everywhere, worded as in gui.md: `Extract here` and `Extract to folder`. Both have the app's icon where the
system shows one. *Why the icon matters:* WinRAR and 7-Zip have an `Extract here` of their own.

| File | Windows | macOS | Dolphin | Nemo, Thunar | Nautilus |
|---|---|---|---|---|---|
| `.zip` `.7z` `.rar` `.tar` `.tgz` | Yes | Yes | Yes | Yes | On every file |
| `.gz`, so also `.tar.gz` | Yes | Yes | Yes | Yes | |
| `.7z.001`, `.zip.001` | Yes, only these two | No | No | Every `.001` | |
| `.part1.rar`, `.part2.rar` | Yes, as `.rar` | Yes | Yes | Yes | |
| `.r00`, `.z01` | No | No | No | No | |

- **Every part of a RAR set has the commands.** The engine finds the first part from any of them, and parts of one set
  selected together are one archive. Hiding them on part 2 would need a rule that can only go wrong.
- The menu goes by name, the engine by content. A file that is not an archive gets the app's usual explanation.
- **Several files:** each system either starts the app once with all of them or once for each. The app joins launches
  that arrive together ([gui.md, section 6](gui.md#6-shell-menu-commands)).

### Windows

**Now: the registry**, as in [section 2](#what-is-written-on-windows). On Windows 11 they are under `Show more options`,
or `Shift`+`F10`; Windows 10 shows them directly. Microsoft's page on the new menu says who is in it, not in so many words
who is left out (check 19).

- Under `SystemFileAssociations`, so they appear whichever program owns the type.
- `MultiSelectModel` is `Player`, which allows 100 files; without it the commands vanish at the 16th. Explorer starts
  the app once per file. Check 21 tries 16 and 100. If 100 do not join into one window, use `Document` and accept 15.
- For `.001` add `AppliesTo` = `System.FileName:~"*.7z.001" OR System.FileName:~"*.zip.001"`. Microsoft documents the
  value and the `*` wildcard, but not together (**not confirmed**, check 20). If it does not work, leave `.001` out.

**With a certificate: a sparse package.** It would put both commands in Windows 11's first menu, and add nothing else.

- It is a signed package that holds only a manifest and points at the installed folder. It needs
  `windows.fileExplorerContextMenus` in the manifest and a COM class with `IExplorerCommand`, which would be a small new
  DLL. `IExplorerCommand` gets the whole selection, so one launch covers any number of files.
- The installer would register it for the user and remove it. It needs Windows 10 build 19041 or later.
- Do not build it now. Keep the wording and the two commands' behaviour, so that it can take over later.

### macOS

**Neither a Finder Sync extension nor a Quick Action: the app offers two Services.**

| | Finder Sync | Quick Action | Service in `Info.plist` |
|---|---|---|---|
| Meant for | Folders kept in step with a server. Apple: "not intended as a general tool for modifying the Finder's user interface" | Actions on selected files | "Any application" with something to offer other apps |
| Appears | Only inside folders it watches | `Quick Actions` in the menu | `Services` in the menu |
| Needs | A second signed program in the app, and the user to turn it on | The same, or an Automator document whose format Apple does not document | An entry in `Info.plist` and one method in the app |
| Unsigned | Ad hoc signing is described for testing only. Reports of extensions that do not load are common | The same for an extension | Nothing extra: it is part of the app |
| When the app is deleted | Goes with it | An Automator document stays, and does nothing | Goes with it |

- `NSServices` in `Info.plist` has two entries, with `NSMessage` `extractHere` and `extractToFolder`, `NSPortName`
  `Tinker Archive`, the two titles, `NSRequiredContext` as an empty dictionary (without the key the service is not
  shown), and `NSSendFileTypes` with the archives' type identifiers.
- Take the identifiers from the Mac, with `mdls -name kMDItemContentType` on one file of each kind, and import the ones
  the system does not define itself. I expect `public.zip-archive`, `org.7-zip.7-zip-archive`, `com.rarlab.rar-archive`,
  `public.tar-archive`, `org.gnu.gnu-zip-archive` and `org.gnu.gnu-zip-tar-archive`.
- In `macos.rs`, set the application's services provider to an object with `extractHere:userData:error:` and
  `extractToFolder:userData:error:`. Read file URLs from the pasteboard, and pass them on as a `Request`, in a later
  turn of the event loop, as `application:openURLs:` does. A start for a service must not also show the empty window.
- **This is not strictly opt-in**, which gui.md asked for. The entries sit in a submenu that every app may add to, and
  each can be turned off in System Settings, Keyboard, Keyboard Shortcuts, Services. There is no documented way for an
  app to switch them, so there is no switch in our Settings.
- **Try this first**, before other macOS work: a bundle with one service, on the Mac (check 22). Apple's pages do not
  say in so many words that a service is in Finder's right-click menu or on from the start. If it is not, ship macOS
  without the commands and say so in the README. Do not fall back to Finder Sync.

`Open with` works as it does in the development bundle: `LSHandlerRank` `Alternate`, so no default changes.

### Linux

**No package adds menu entries.** The user turns them on in the app's Settings, for themselves. *Why:* a deb cannot ask,
and an AppImage has nothing that runs at install. For each file manager found on `PATH`:

| File manager | Written | Where the commands appear |
|---|---|---|
| Dolphin | `~/.local/share/kio/servicemenus/tinker-archive.desktop`, mode 755 | The menu itself |
| Nemo | `~/.local/share/nemo/actions/tinker-archive-extract-here.nemo_action` and `…-extract-to.nemo_action` | The menu itself |
| Nautilus | `~/.local/share/nautilus/scripts/Extract here` and `Extract to folder`, mode 755 | Under `Scripts`, on every file |
| Thunar | Two `<action>` blocks in `~/.config/Thunar/uca.xml` | The menu itself |

`$XDG_DATA_HOME` and `$XDG_CONFIG_HOME` are honoured. `PROGRAM` below is the full path, quoted for that file's format.

    # Dolphin. Actions lists only what is switched on.
    [Desktop Entry]
    Type=Service
    MimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-tar;application/gzip;application/x-compressed-tar;
    Actions=extractHere;extractTo;
    X-KDE-Priority=TopLevel

    [Desktop Action extractHere]
    Name=Extract here
    Icon=tinker-archive
    Exec="PROGRAM" --extract-here -- %F

    # Nemo
    [Nemo Action]
    Name=Extract here
    Exec="PROGRAM" --extract-here -- %F
    Icon-Name=tinker-archive
    Selection=notnone
    Extensions=zip;7z;rar;tar;gz;tgz;001;
    Dependencies=PROGRAM;

    # Nautilus. It runs a script in the folder being shown, with the names as arguments.
    #!/bin/sh
    exec "PROGRAM" --extract-here -- "$@"

    <!-- Thunar -->
    <action>
    	<icon>tinker-archive</icon>
    	<name>Extract here</name>
    	<unique-id>tinker-archive-extract-here</unique-id>
    	<command>"PROGRAM" --extract-here -- %F</command>
    	<description>Extract with Tinker Archive</description>
    	<patterns>*.zip;*.7z;*.rar;*.tar;*.gz;*.tgz;*.001</patterns>
    	<other-files/>
    </action>

- **Nautilus has no entry of its own for this.** Its extension interface needs a package (`python3-nautilus`) that is
  not there by default, and it changed between versions. Scripts are built in and have been stable. GNOME also has an
  `Extract` of its own.
- **Thunar's file belongs to the user.** Change it as text: insert before the last `</actions>`, or write a block of ours
  again where it is, remove only blocks with our two `unique-id`s, and leave every other byte alone. If there is no user
  file, start from the system's `/etc/xdg/Thunar/uca.xml`, which a user file replaces. If there is neither, or the list
  has no closing `</actions>`, change nothing and say which. Write a second file and rename it. Thunar reads it at its
  next start.
- KDE's page names `%U` for several files, which gives addresses and not paths; `%F` is in the desktop entry standard
  but not on that page (check 24).
- Check the MIME names on the Linux machine with `xdg-mime query filetype`.
- **A known limit:** from a folder whose name holds `%`, GLib does not start a program that a desktop file names, however
  the `%` is written.
- After a deb is removed, the entries of each user stay. Nemo hides its own, because of `Dependencies`. The README says
  to turn the switches off first.

**The desktop file**, `tinker-archive.desktop`, whose name matches the app id, so that Wayland finds the icon:

    [Desktop Entry]
    Type=Application
    Name=Tinker Archive
    GenericName=Archive extractor
    Comment=Open and extract ZIP, 7z, RAR, tar and gzip archives
    Exec=tinker-archive -- %F
    TryExec=tinker-archive
    Icon=tinker-archive
    Terminal=false
    Categories=Utility;Archiving;Compression;
    MimeType=application/zip;application/x-7z-compressed;application/vnd.rar;application/x-tar;application/gzip;application/x-compressed-tar;
    StartupWMClass=tinker-archive

The deb installs it, which puts the app in `Open with`. No package writes `mimeapps.list`, so no default changes, unless
the app is the only one for a type. Debian's own triggers refresh the caches; the package has no scripts.

**What an AppImage cannot do.** It is one file that nothing installs: no menu entry, icon, man page or completion until
something writes them. So for the AppImage and the tarball, the first switch in Settings writes
`~/.local/share/applications/tinker-archive.desktop`, with full paths, and the icon in `~/.local/share/icons`. If the
file moves, the app repairs the entries at its next start. It needs `fusermount3`, or `--appimage-extract-and-run`; the
current runtime no longer needs `libfuse2`.

## 5. The switches in Settings

**Worth having, and on Linux it is the only way in.** gui.md allowed one row. It is one section with three tick boxes
instead, because the three are separate choices and hiding them behind a button would add a second sheet.

![Settings on Windows](packaging/png/31-settings-explorer-light.png)

[Dark](packaging/png/31-settings-explorer-dark.png). Linux: [light](packaging/png/32-settings-linux-light.png),
[dark](packaging/png/32-settings-linux-dark.png).

| Part | Windows | Linux |
|---|---|---|
| Heading | `In Explorer` | `In the file manager` |
| `Offer this app for opening archives` | Always. While on, `Default apps…` beside it opens the Windows page of [section 2](#what-is-written-on-windows) | Not shown if a package installed the desktop file |
| `“Extract here” in the right-click menu` | Always | If a known file manager is found |
| `“Extract to folder” in the right-click menu` | Always | The same |
| Note below | Windows 11, while a command is on: `Windows 11 shows these under Show more options.` | `Added to Files and Dolphin. In Files they are under Scripts.` Name only those found. Thunar: `Thunar shows them after it restarts.` |

- macOS has no such section.
- Shown for installed copies too. The installer and this sheet change the same entries.
- Each box applies at once, off the UI thread, and is read from the system each time the sheet opens. It is not stored
  in `settings.json`.
- If it fails, the box goes back and the note says `That couldn’t be changed. {system message}`.
- `PATH` is not here: it is the installer's.
- With the note the sheet is about 150px taller. The window grows to fit, and a small one scrolls, as for any sheet.

The Slint is in [`gui/ui/sheets.slint`](gui/ui/sheets.slint), `SettingsSheet`, from `shell-heading` on. Copy that part
into `crates/gui/ui/sheets.slint` with its texts in `words.slint` and `strings.rs`. The mockup binds the boxes; the app
calls `shell-changed` from each.

## 6. Icons

Drawn by [`packaging/tools/icons.py`](packaging/tools/icons.py), as SVG in [`packaging/icons`](packaging/icons).

**The app.** At 16, 20 and 24px it has its own drawings on whole pixels, with three ticks.

![App icon](packaging/png/icons-app.png)

| Pixels | Drawing |
|---|---|
| 16 | `app-16.svg` |
| 20, the small icon at 125% | `app-20.svg` |
| 24 | `app-24.svg` |
| 32, 40, 48, 64, 128, 256 | `gui/app-icon.svg` |

**Archives.** A page that wears the app's label: the mat, with the ruler along its edge. The letters are for people
whose Explorer hides extensions. They start at 32px. Below that all five are the same drawing: `file-16.svg`,
`file-20.svg` and `file-24.svg`, one for each size, on whole pixels.

![File icons](packaging/png/icons-files.png)

They are used on Windows and macOS. **On Linux file icons belong to the icon theme**, so none are installed.

**macOS.** An 824px square in a 1024px canvas with the soft shadow that Apple's template has. The two numbers are the
long-standing template's; the current page of Apple's guidelines no longer gives them. Sizes 16 to 512, each at 1x and
2x, with [`app-macos-16.svg`](packaging/icons/app-macos-16.svg) for 16px at 1x. An `.icns` is enough. macOS 26 may set
older icons in a frame of its own (**not confirmed**, check 27); if that looks bad, make an Icon Composer file later.

![macOS icon](packaging/png/icons-macos.png)

**From SVG to `.ico`, `.icns` and PNG:** an example in `crates/gui`, `cargo run -p tinker-archive-gui --example icons`,
with `resvg` as a dev-dependency at the version Slint already brings. It writes `packaging/icons/`, which is committed,
so a release does not depend on drawing. In an `.ico` only the 256px picture is a PNG; the others are 32-bit bitmaps,
which every tool reads.

**Into the programs:** `winresource` (MIT, build only) in both `build.rs` files adds the icons under the ids of
[section 2](#what-is-written-on-windows), version details and a manifest. Today's programs have none of these. The
manifest says `asInvoker`, `longPathAware`, per-monitor DPI and Windows 10 or later. `tka.exe` has the app's icon only.

The installer's picture is `installer-side.svg`, given to Inno Setup as PNG at 100, 150 and 200%.

## 7. Release scripts

    packaging/release-windows.ps1
    packaging/release-macos.sh
    packaging/release-linux.sh

Run by hand on each machine. No CI and no GitHub Actions. **They never upload, tag or publish.** They write files into
one folder and print what to do next.

| Option (`-Name` in PowerShell) | Does |
|---|---|
| `--out DIR` | Where results go. Default: `dist` in cargo's target folder; on Linux `target/dist`, as cargo may not be there |
| `--dry-run` | Allows a changed work tree or a missing tag, and adds `-dev.<commit>` to file names. The `.deb`'s version is then `<version>~dev.<commit>-1`, which sorts below the release |
| `--skip-tests` | Leaves out the checks of `CLAUDE.md`. Refused without `--dry-run` |
| `--sign` | Signs, and stops if it cannot. Without it the script says `NOT SIGNED` at the end |
| `--only LIST` | Windows: `setup,zip`. Linux: `appimage,deb,tarball` |

**Who the downloads are from:** `The tinker-archive authors`, as the installer's publisher and the `.deb`'s maintainer.
The maintainer also needs an address, which `release-linux.sh` takes from `TKA_MAINTAINER`, as `Name <address>`. A
release stops without it, so that the placeholder of a dry run, `noreply@tinker-archive.invalid`, never goes out. 0.1.0
names the owner's no-reply address at GitHub, `8334960+mrgeoffrich@users.noreply.github.com`: problems go to the
repository's issues.

Each script:

1. Stops if a tool is missing, and lists all that are missing, with links. **It installs nothing on the machine.** The
   Linux one looks for `docker` or `podman`, and whether it answers; the rest is in its image.
2. Takes the version from `Cargo.toml`. Stops if the tree is changed or `HEAD` does not have the tag `v<version>`.
3. Runs the checks of `CLAUDE.md`.
4. Builds both programs, with `--locked`, in a target folder of their own under cargo's.
5. Makes the notices, man page and completions.
6. Checks the programs: `tka --version` is the version, RAR is in, and the platform's checks below.
7. Puts the files in place once, then makes every package from that one folder.
8. Lists each package's contents and stops if `UnRAR-LICENSE.md` or `THIRD-PARTY-NOTICES.txt` is missing.
9. Writes `SHA256SUMS-<platform>`, keeps the debug symbols in `symbols/`, and prints sizes and what is unsigned. The
   sums are of every download of this version that the folder holds, so that a run with `--only` leaves the others
   listed.

On the owner's PC the target folder is on F:, which is nearly full. For Windows use `-Out` and `CARGO_TARGET_DIR` on D:;
for Linux `--out` is enough.

**Version.** `version` in the workspace's `Cargo.toml` is the only place. A release is a PR that changes it and a new
`CHANGELOG.md`, then the tag, then the three scripts, then joining the `SHA256SUMS` parts. Nothing else holds a number.
Windows' four-part version is `0.1.0.0`.

### Flags

| | Flags | Checked by |
|---|---|---|
| All | `lto = "thin"`, as now. `--remap-path-prefix` for cargo's home, the repository and the target folder | No path of the build machine in the program |
| Windows | `-Ctarget-feature=+crt-static`, `-Ccontrol-flow-guard=yes`, `-Clink-arg=/CETCOMPAT`, `-Clink-arg=/PDBALTPATH:%_PDB%` | The import list has no `VCRUNTIME` or `MSVCP`. The header has CFG, ASLR and DEP |
| macOS | `MACOSX_DEPLOYMENT_TARGET=11.0` | `codesign --verify --deep --strict`, `otool -L` lists only system libraries |
| Linux | Rust's defaults (PIE, full RELRO), and UnRAR's own flags in `crates/unrar/build.rs` | `readelf`: PIE, `BIND_NOW`. No glibc symbol above 2.35 |

- **`+crt-static` is needed, not a nicety.** Today's programs import `MSVCP140.dll` and `VCRUNTIME140.dll`, so on a PC
  without Microsoft's redistributable they do not start.
- **Control Flow Guard: yes.** The programs read hostile files, partly in C++. A build here with the first three Windows
  flags worked: no redistributable, the CFG bit set, 23.4 MB against 23.1 for the app and 4.8 against 4.7 for `tka`, and
  the same exit codes on 40 RAR samples. Rust's standard library is prebuilt and has no such checks of its own. Whether
  UnRAR's objects have them (`dumpbin /loadconfig`) is for the build phase to check. So is the cost in speed, with
  `tka-bench` (check 30). Over 3% on any case, report it before deciding.
  Measured 2026-12-30 on a Ryzen 7 5800X with Windows 11, with other programs using the PC: `tka-bench run <folder>
  --full --no-others --tka plain=... --tka cfg=...`, 39 cases. The middle of the ratios, with the checks against
  without, was 1.008 of wall time and 1.000 of CPU time. Five cases were over 3% by both the median and the fastest
  run. In 15 more runs of each (`--only`) none was: the most by the median was 1.046, on a case of 17 ms whose fastest
  runs gave 1.002.
- Give the Windows flags with cargo's `--config`, not `RUSTFLAGS`, so that builds for daily work are not redone.
- Today's programs contain paths such as `F:/tools/cargo/registry`. On another machine that would be someone's name.

**Debug symbols.** Release programs are stripped. The `.pdb`, `.dSYM` and `.debug` files stay on the machine in
`symbols/`, named with the version, and are not offered for download. Set `debug = "line-tables-only"` with cargo's
`--config` in the scripts, so that they are useful.

### Notices

`crates/gui/build.rs` already writes them, and About opens them. Extend that, and add nothing beside it:

- Start from both packages, app and `tka`, so that one file serves everything.
- **Add the licence texts that are missing.** In the current Windows build 20 of 345 listed crates have no licence file
  in their package, `accesskit`, `taffy`, `vtable` and `clipboard-win` among them. Keep the standard texts of the
  licences used in `packaging/licences/<SPDX id>.txt`, use them for such crates with the authors cargo names, and **fail
  the build** if a crate has neither.
- List what is linked. The list also has crates the program does not contain, `skia-safe` for one, because
  `cargo metadata` covers the whole workspace. `cargo tree -e normal -p <package>` gives 308 for the app. Too long a
  list is harmless, so this is tidying.
- **Add the Rust standard library's notices**, `share/doc/rust/COPYRIGHT-library.html` of the toolchain. It is linked
  into every program and is not in cargo's list.
- Slint, UnRAR's `LICENSE.md`, the font's OFL and Phosphor are there already.
- `cargo run -p tinker-archive-gui --example notices` prints the text for the scripts.
- `UnRAR-LICENSE.md` is also its own file in every package, as `CLAUDE.md` asks.

### Man page and completions

- `crates/cli/examples/man.rs` takes the command from `src/args.rs`, renders it with `clap_mangen` (MIT or Apache-2.0,
  dev-dependency), and adds the sections cli.md names. One page, `tka(1)`. If `args.rs` cannot be included by path, give
  the crate a small library.
- Completions come from the built program: `tka completions bash`, and so on for `zsh`, `fish` and `powershell`.
- On Windows the PowerShell file is included and not switched on, since that means editing someone's profile. The README
  has the line.

### Windows: `release-windows.ps1`

Builds, signs the two programs if asked, makes the zip with a fixed file order, then runs
`ISCC.exe /DVersion=… /DStage=… /O<out> packaging\windows\setup.iss`. It looks for `ISCC.exe` in its usual folders, on
`PATH`, and in `TKA_ISCC`.

**Signing.** `TKA_SIGN_COMMAND` is a command with `$f` for the file. The script uses it on the two programs, and passes
it to `ISCC` as its sign tool, which signs Setup and the uninstaller. Signing Setup afterwards is not enough: its
temporary copies would stay unsigned. The command and any password come from the environment and are never printed.

### macOS: `release-macos.sh`

Builds the app bundle, then the dmg with `hdiutil create -format UDZO`, holding the app and a link to `/Applications`.
No background picture. Replace `bundle-macos.sh` with a call to this script's bundling step, so that `Info.plist` is
written in one place.

**Signing.** Without a certificate, `codesign --force --sign -`, `tka` first and then the app: Apple silicon runs
nothing unsigned. With one: `TKA_SIGN_IDENTITY` (a Developer ID), `--options runtime --timestamp`, then
`xcrun notarytool submit … --keychain-profile "$TKA_NOTARY_PROFILE" --wait` and `xcrun stapler staple` on the dmg.

### Linux: `release-linux.sh`

**Everything runs in a container of Ubuntu 22.04**, with `docker` or `podman`, on the owner's Windows PC or on a Linux
machine. The machine itself needs only bash, git and one of the two. *Why:* a program built on the Linux machine's
Ubuntu 26.04 would not start on anything older, and nothing has to be installed there.

**The image**, from `packaging/linux/Containerfile`, for `linux/amd64`:

| In it | Pinned by |
|---|---|
| `ubuntu:22.04` | Digest, now `sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f` |
| `build-essential`, `pkg-config`, `libfontconfig-dev`, `git`, `curl` | Ubuntu's own signatures. The versions are the day's |
| `dpkg-dev`, `lintian`, `appstream`, `desktop-file-utils` | The same |
| Rust, the version the release is built with, by `rustup-init` 1.29.4 | `sha256:dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13` |
| `appimagetool-x86_64.AppImage` 1.9.1 | `sha256:ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0` |
| `runtime-x86_64` of `type2-runtime` 20251108 | `sha256:2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d` |

- A wrong hash stops the build of the image. Changing a version is a change to this file, in a PR.
- A container has no FUSE, so unpack `appimagetool` in the image with `--appimage-extract` and run its `AppRun`.
- Rust is in `/opt`, and the work is done by an ordinary user, `build`, who owns `/home/build`. *Why:* tests about file
  permissions mean nothing as root.

**A run**, the same on both systems:

1. Build the image. After the first time that takes seconds.
2. Pack the source with `git -c tar.umask=022 archive HEAD` and pipe it into `docker run -i`, where it is unpacked into
   an emptied `/home/build/src`. The version, commit and commit time go in as environment variables, because there is no
   `.git` inside.
3. Check, build and package in the container, with cargo's home and target folder in `/home/build` too.
4. Bring the finished files out with `docker cp` into `--out`, then remove the container.

- *Why not mount the repository:* on Windows a mounted folder is slow and has no Unix file modes, and the `.git` of a
  worktree points to a place that does not exist inside. An archive has the modes and line endings that git recorded.
- **`/home/build` is a named volume, `tinker-archive-build`.** It keeps the crates and the target folder for the next
  run, and nothing of the build lies in a Windows folder, so none of it on F:. The script ends by printing what the image
  and the volume take, and the command that deletes the volume.
- **A run with checks holds one build at a time:** it deletes the last release build before them, and their debug build
  once they pass. Measured on the owner's PC on 2026-12-30: the image is 1.17 GB. With the checks' build kept, the volume
  of a full run was 9.09 GB, which with the image is more than the 10 GB allowed. A run without the checks leaves 4.4 GB.
  What a full run takes at the most since the deletions is not measured; the script prints what the volume held after
  the checks and what it holds at the end.
- With `--dry-run` a changed tree is packed as it is: fill a temporary index (`GIT_INDEX_FILE`) with
  `git read-tree HEAD` and `git add -A`, and archive what `git write-tree` returns. The real index and the stash are not
  touched.

**On Windows:**

    # Git Bash
    packaging/release-linux.sh --out D:/tinker-archive-release

    # PowerShell. Not plain `bash`, which can be WSL's
    & "C:\Program Files\Git\bin\bash.exe" packaging/release-linux.sh --out D:/tinker-archive-release

- Git Bash rewrites arguments such as `/home/build` into Windows paths. The script sets `MSYS_NO_PATHCONV=1`, and turns
  `--out` into the form `D:/…` with `cygpath -m`.
- **Give `--out` on D:.** Its default is in the repository, which is on F:. Only the finished files go there.
- The scripts keep LF, because `.gitattributes` says so for every text file, whatever `core.autocrlf` is.
- A file copied to Windows loses its executable mark. That changes nothing: a downloaded AppImage has none either, and
  the deb and the tarball keep theirs inside.
- Docker Desktop keeps images and volumes in one file on C:. It grows, and does not shrink by itself when the volume is
  deleted: it was 22.6 GB before the first build and 35.6 GB after the full runs, not all of which may be this build's.
  Removing the image also leaves about 1 GB in the build cache, which only `docker builder prune` takes away.

**Tried on the owner's PC**, from Git Bash: building the image, the checks and the packages in it, and packing a
changed tree. `cargo test` passes there without a display; the tests for 7-Zip, zsh and fish leave themselves out, as
those are not in the image. **Not tried:** `podman`, and a run on a Linux machine.

- **deb:** `dpkg-deb --build --root-owner-group` on the shared tree. `Depends` comes from `dpkg-shlibdeps`; add the
  libraries that are only loaded while running (`libxkbcommon0`, and the X11, Wayland and OpenGL ones the build phase
  finds with `LD_DEBUG=libs`). It found no OpenGL ones, as the app draws in software on Linux, so those are under
  `Recommends`, for `TKA_RENDERER=femtovg`. `Recommends: xdg-desktop-portal`, for the file pickers. `Section: utils`. RAR
  support is not free software in Debian's sense, so this is a package to download, not one for Debian.
- **AppImage:** `appimagetool` with the image's runtime file, `--runtime-file`. *Why:* otherwise the tool downloads
  whatever the runtime is that day.
- **Checks of the packages:** `lintian`, `appstreamcli validate --no-net` and `desktop-file-validate`, in the container.
- **tarball:** sorted names, owner 0, the commit's time.

Signing: none. `SHA256SUMS` is what there is.

### What people see while builds are unsigned

| System | What happens |
|---|---|
| Windows, SmartScreen | A blue window, `Windows protected your PC`. `More info`, then `Run anyway`. A browser may first ask whether to keep the file |
| Windows 11, Smart App Control on | The program is blocked, with no way to allow it |
| macOS 15 and later | A message that Apple could not check the app, with `Done` and `Move to Trash`. Then System Settings, Privacy & Security, `Open Anyway`, within about an hour, and a password. Control-click no longer helps |
| Linux | Nothing. The AppImage must be made executable |

**A certificate does not end this on Windows at once.** Microsoft says that files signed with ordinary and with EV
certificates are both still flagged until they have a reputation, which can take weeks. It does satisfy Smart App
Control. On macOS notarising ends it.

For the README, under a new heading `Download`:

> **These downloads are not signed yet**, so your system will warn you.
>
> - Windows: choose **More info**, then **Run anyway**. If Smart App Control is on, Windows blocks the app and offers no
>   way round it. Please don't turn Smart App Control off for this.
> - macOS 15 or later: open the app once and choose **Done**. Then open System Settings, Privacy & Security, scroll down
>   and choose **Open Anyway**.
> - Check a download: `certutil -hashfile FILE SHA256`, `shasum -a 256 FILE` or `sha256sum FILE`, against `SHA256SUMS`.

Also in the README: what each download is, how to get `tka` on `PATH`, that Windows 11 has the commands under
`Show more options` and macOS under `Services`, and how to remove everything, with the settings folder
`%APPDATA%\Tinker Archive` to delete by hand.

**Release notes** come from `packaging/release-notes.md`: what changed, the downloads, the warning above, that RAR
reading uses UnRAR under its own licence, and the Slint badge with its link, as in the README.

## 8. Fixed identifiers

**None of these can change after the first release.**

| What | Value |
|---|---|
| macOS bundle identifier | `io.github.tinkerindustries.TinkerArchive`, now `dev.tinker-archive.app` |
| AppStream id | The same |
| Inno Setup `AppId` | `{12F3EF01-88C1-44D8-8534-661A0C192308}`, made for this. In the script it starts with `{{` |
| ProgIDs | `TinkerArchive.Zip.1`, `.SevenZip.1`, `.Rar.1`, `.Tar.1`, `.Gzip.1` |
| Menu commands | `TinkerArchive.ExtractHere`, `TinkerArchive.ExtractToFolder` |
| Name in `RegisteredApplications` | `Tinker Archive` |
| Registry key | `HKCU\Software\TinkerArchive` |
| Icon ids in the program | 1, and 11 to 15 |
| Linux app id, desktop file, icon and package | `tinker-archive` |
| Settings folder | `Tinker Archive` on Windows and macOS, as now |
| Installer tasks | `open`, `here`, `folder`, `path` |

*Why the change on macOS:* `dev.tinker-archive.app` says that someone owns `tinker-archive.dev`, and nothing here shows
that. The proposed one rests on the GitHub name the repository already has. It is the only identifier that depends on a
domain ([question 1](#11-open-questions)). Before the first release nobody loses anything: settings are kept under the
app's name, not under this.

## 9. Acceptance checks

W, M and L are the three systems. **Auto** runs from a script or `cargo test`. **Person** needs someone to look or
click. **Install** needs something from [section 10](#10-what-each-machine-needs) first.

What a person still has to try, with exact steps, is in [hand-checks.md](../hand-checks.md).

| # | Check | On | How |
|---|---|---|---|
| 1 | A dry run makes every file of section 1, with those names, and `SHA256SUMS` matches | W M L | Auto, install |
| 2 | A script stops on a changed tree, a missing tag and a missing tool, and says which | W M L | Auto |
| 3 | Every package holds both licences and the notices. No crate is without a licence text | W M L | Auto |
| 4 | The flags of section 7 are in the programs, and no path of the build machine | W M L | Auto |
| 5 | The app and `tka` start on a Windows without Microsoft's redistributable | W | Person, Sandbox |
| 6 | `--integrate`: each switch writes exactly the table in section 2 and `none` removes exactly that, in a test key | W | Auto |
| 7 | `Path` tests: kept type, unexpanded variables, already there, last, only one, missing, unreadable | W | Auto |
| 8 | Entries of another copy are kept. Entries of a copy that is gone are repaired | W L | Auto |
| 9 | Installing with nothing ticked adds no association, command or `Path` entry | W | Auto, install |
| 10 | Install, use, uninstall into a test folder: before and after are the same, but for `settings.json`, which stays | W | Auto, install |
| 11 | The choices page: all off the first time, then what is on now, also after a change in Settings | W | Person, install |
| 12 | A silent upgrade keeps the switches. `/TASKS=""` turns them off | W | Auto, install |
| 13 | No program's default changed. `.zip` still opens with what it did | W | Person, install |
| 14 | The app is in `Open with` and Default apps, and the button opens its page | W | Person, install |
| 15 | Made the default, then uninstalled: double-click still leads somewhere sensible | W | Person, Sandbox |
| 16 | Setup in light, dark and high contrast, with the keyboard only, and with Narrator reading each box | W | Person, install |
| 17 | Upgrade while the app is idle, and while it extracts: it closes, or asks, and no file is cut off | W | Person, install |
| 18 | Uninstall while the app or `tka` runs: asks, and removes nothing until then. Silent: non-zero | W | Person, install |
| 19 | Both commands on each type of section 4, also when WinRAR or 7-Zip owns it | W | Person |
| 20 | `.001`: on `a.7z.001` and `a.zip.001`, not on `a.001` | W | Person |
| 21 | 1, 5, 16 and 100 archives selected: one window, all extracted. All parts of a RAR set: one archive | W | Person |
| 22 | Both services in Finder's menu, for one and several archives, app running or not, on from the start or not | M | Person |
| 23 | The dmg, downloaded with a browser: the steps in the README are what happens. `tka` from Terminal then works | M | Person |
| 24 | Dolphin, Nemo, Nautilus, Thunar: both commands, with spaces, quotes, `$` and `%` in names, and `--extract-to.zip`, one and several files | L | Person, install |
| 25 | Files written for each file manager are as in section 4. Thunar's other actions are byte for byte the same | L | Auto |
| 26 | The deb installs and removes cleanly in containers of Ubuntu 22.04 and 26.04. `lintian` has no errors that are not explained | L | Auto |
| 27 | Icons at 100, 125, 150 and 200%, in Explorer, the taskbar, Finder, the Dock and Linux menus | W M L | Person |
| 28 | In containers of Ubuntu 22.04 and Debian 12, with the libraries installed that the README names under "What Linux needs", which a bare one has not, from the AppImage (`APPIMAGE_EXTRACT_AND_RUN=1`) and the tarball: `tka --version`, also by the link, and `--integrate none`. The window opens on the Linux machine | L | Auto, then person |
| 29 | `man tka`, and `tka <Tab>` in bash, zsh and fish, after installing the deb | L | Person, install |
| 30 | `tka-bench` with and without Control Flow Guard, on a quiet machine | W | Auto |
| 31 | The Settings section: each box, a failure, and the smallest window | W L | Person, partly auto |
| 32 | No script uploads, tags or changes anything outside its folders, and its own image, container and volume | W M L | Read the scripts |
| 33 | Names that look like options, below | W M L | Auto |

**Check 33** is in `cargo test`, with files named `--integrate`, `none`, `--extract-here`, `--extract-to`, `--`,
`-psn_1.zip` and `--appimage-help`:

- `request()` with each of them after `--`, and after a first ordinary file: the command stays, and every name comes out
  as a file, in order. `--integrate none` after `--` or after a file is two files and changes nothing. `--integrate`
  alone, with an unknown word and with a third argument: exit code 1, nothing changed.
- Every entry the app writes, in the test key or the temporary folder: read the line back, put the names in where the
  system would, split it as that system does (`CommandLineToArgvW`, the desktop entry rules, `/bin/sh`), and give the
  result to `request()`. The command and the files must be right. For Nautilus, run the script itself with a
  stand-in for the program that prints its arguments. An entry without `--` fails the test.

### Trying the installer on the owner's PC

**Windows Sandbox is not switched on there** (`WindowsSandbox.exe` is absent; the PC has Windows 11 Pro, which supports
it). It gives a clean Windows that is thrown away, and suits checks 5, 9, 11 and 13 to 21. Turning it on needs an
administrator and a restart, so it is the owner's decision.

**Without it, checks 9, 10 and 12** can run with `packaging/windows/test-install.ps1`:

1. Refuse to start if the app is installed, or if any key of section 2 exists.
2. Save a copy of these, as text: `HKCU\Software\Classes`, `HKCU\Software\RegisteredApplications`,
   `HKCU\Software\TinkerArchive`, `HKCU\Environment`, the user's `Uninstall` key, and file lists of the test folder's
   parent, the Start menu and `%APPDATA%\Tinker Archive`. Copy the user's settings file aside, and put it back at the
   end.
3. Install silently to `D:\tka-install-test`, first with no choices, then with all four. Compare with the expected list.
4. Extract an archive with the installed `tka`, and with `--extract-here`.
5. Uninstall silently, save again and compare. `settings.json` must still be there. Report every difference, leave out
   only what Explorer writes itself, by name, and **repair nothing**: print the saved `Path` instead.

It changes the real registry for under a minute, so the owner is asked first. It does not need administrator rights.

## 10. What each machine needs

**Nothing has been installed for this document. The owner is asked before anything is.** Crates from crates.io are part
of the work: `winresource`, `clap_mangen` and `resvg`, all MIT or MIT and Apache-2.0, none in a shipped program.

| Machine | What | For | Size | Licence |
|---|---|---|---|---|
| Windows | **Inno Setup 7.1.1, x64** | The installer | 14.3 MB download | Inno Setup's own, free |
| Windows | Windows Sandbox (a Windows feature; administrator and restart) | Checks 5, 13 to 21 | Part of Windows, size not found | Windows' |
| Windows | Already there: Rust, Visual C++, the Windows SDK with `rc` and `signtool` | | | |
| Mac | Nothing expected: Rust and Xcode's command line tools are there | | | |
| Linux build, on the Windows PC | Nothing: Docker Desktop is there and runs Linux containers (29.10.2) | `release-linux.sh` | Image 1.17 GB. Volume, measured: 9.09 GB at the most while the checks' build was kept, 4.4 GB without the checks ([section 7](#linux-release-linuxsh)) | |
| Linux build, on the Linux machine | Nothing, if `docker` or `podman` is there. Otherwise build on the Windows PC | The same | The same | |
| In the image, not on a machine | The table in [section 7](#linux-release-linuxsh) | The same | In the figure above | Various free ones, some GPL. Only `appimagetool`'s runtime (MIT) and the linked parts of glibc and gcc are shipped |
| Linux | Dolphin, Nemo and Thunar, best in a virtual machine or a container with a display | Check 24 | Several hundred MB, estimate | GPL, not shipped |

I did not look at the Mac or the Linux machine, so whether the second has `docker` or `podman` is open. The scripts'
first step lists what is really missing.

## 11. Open questions

| # | For the owner | Recommendation |
|---|---|---|
| 1 | Do you own `tinker-archive.dev`, or want an identifier from another domain? | **Decided 2026-12-30:** `io.github.tinkerindustries.TinkerArchive`, final. It needs only that the GitHub name stays yours |
| 2 | May Inno Setup be installed on the Windows PC? | **Decided 2026-12-30:** yes, and 7.1.1 is installed, for the one user, beside an older Inno Setup 6, which the script must not use. The Linux image and its volume may be built in Docker there |
| 3 | Windows Sandbox for the tests? | Yes, once. It keeps most of the trying-out away from your own registry |
| 4 | Is this commercial work? Inno Setup asks for-profit organisations, and individuals in for-profit work, with over US$5,000 a year to buy a licence. Donations count | **Decided 2026-12-30:** not commercial, so no Inno Setup licence is needed |
| 5 | Certificates, later? | Not for the first release. Apple's is US$99 a year and ends the warnings there. Microsoft's Artifact Signing starts at US$9.99 a month, for organisations in some countries and individuals in the US and Canada; SmartScreen still warns until the app has a reputation. SignPath's free signing for open source does not allow proprietary parts, so UnRAR probably rules it out |
| 6 | Intel Macs? | No, as in section 1. A Rust target and `lipo` would add them, untested |

## 12. Rejected

| Idea | Why not |
|---|---|
| A machine-wide install | Administrator rights, and per-user switches that would not match |
| A folder page, a licence page, a desktop icon | Each is a question with one sensible answer |
| Associations set by the installer's own registry section | See section 2 |
| Setting the default app for the user | Windows does not allow it, and it is not ours to choose |
| Our icon on archives that another app opens | The same |
| Finder Sync | See section 4 |
| A `.tap` file for Thunar's archive plugin | Needs the plugin and root, and the plugin expects an app that also creates archives |
| `nautilus-python` | See section 4 |
| Entries installed for everyone by the deb | Not opt-in |
| `cargo-deb`, `cargo-packager` | The shared tree needs three commands. A tool would hide them |
| Flatpak, Snap, Homebrew, winget, Scoop | Worth doing once there are releases. Not part of this phase |
| Updating itself | The app makes no network requests. Keep that |

## 13. Sources

Read on 30 December 2026, except where a line says otherwise.

- Inno Setup: [downloads](https://jrsoftware.org/isdl.php), [licence](https://jrsoftware.org/files/is/license.txt),
  [who should buy one](https://jrsoftware.org/isorder.php),
  [what is new in 7](https://jrsoftware.org/files/is7-whatsnew.htm), and its manual on
  [`WizardStyle`](https://jrsoftware.org/inno-setup/documentation/topic_setup_wizardstyle.htm),
  [`PrivilegesRequired`](https://jrsoftware.org/inno-setup/documentation/topic_setup_privilegesrequired.htm),
  [`CloseApplications`](https://jrsoftware.org/inno-setup/documentation/topic_setup_closeapplications.htm),
  [`AppMutex`](https://jrsoftware.org/inno-setup/documentation/topic_setup_appmutex.htm),
  [`DisableReadyPage`](https://jrsoftware.org/inno-setup/documentation/topic_setup_disablereadypage.htm),
  [`SignTool`](https://jrsoftware.org/inno-setup/documentation/topic_setup_signtool.htm) and
  [Setup's](https://jrsoftware.org/inno-setup/documentation/topic_setupcmdline.htm) and
  [the uninstaller's](https://jrsoftware.org/inno-setup/documentation/topic_uninstcmdline.htm) switches
- [NSIS](https://nsis.sourceforge.io/Download) and [its licence](https://nsis.sourceforge.io/License);
  [WiX's fee](https://github.com/wixtoolset/wix/blob/main/OSMFEULA.txt);
  [Velopack](https://github.com/velopack/velopack);
  [unsigned MSIX packages](https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package) (15 April 2026)
- Microsoft on [default programs](https://learn.microsoft.com/en-us/windows/win32/shell/default-programs),
  [file types](https://learn.microsoft.com/en-us/windows/win32/shell/fa-file-types),
  [ProgIDs](https://learn.microsoft.com/en-us/windows/win32/shell/fa-progids),
  [`SystemFileAssociations`](https://learn.microsoft.com/en-us/windows/win32/shell/fa-associationarray),
  [menu commands and how many files they take](https://learn.microsoft.com/en-us/windows/win32/shell/context-menu-handlers),
  [query syntax](https://learn.microsoft.com/en-us/windows/win32/search/-search-3x-advancedquerysyntax) and
  [opening Default apps](https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-default-apps-settings) (29
  May 2026)
- Microsoft on
  [Explorer's new menu](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer)
  (17 July 2026),
  [identity for unpackaged apps](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/grant-identity-to-nonpackaged-apps)
  (3 October 2026),
  [SmartScreen](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) (17 August
  2026), [who may use Artifact Signing](https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart) (20
  November 2026) and
  [Windows Sandbox](https://learn.microsoft.com/en-us/windows/security/application-security/application-isolation/windows-sandbox/windows-sandbox-install),
  read as a search summary only
- Apple on
  [Finder Sync](https://developer.apple.com/library/archive/documentation/General/Conceptual/ExtensibilityPG/Finder.html),
  [making extensions](https://developer.apple.com/library/archive/documentation/General/Conceptual/ExtensibilityPG/ExtensionCreation.html),
  [Services](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/SysServices/Articles/properties.html)
  and
  [providing one](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/SysServices/Articles/providing.html).
  These four are in Apple's archive and are years old
- Apple on
  [Quick Actions](https://support.apple.com/guide/mac-help/perform-quick-actions-in-the-finder-on-mac-mchl97ff9142/mac),
  [the Services menu](https://support.apple.com/guide/mac-help/mchlp1012) (search summary only),
  [opening an unsigned app](https://support.apple.com/en-us/102445) (27 May 2026),
  [the end of Control-click](https://developer.apple.com/news/?id=saqachfa) (6 August 2024),
  [notarising](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow),
  [app icons](https://developer.apple.com/design/human-interface-guidelines/app-icons),
  [Rosetta](https://developer.apple.com/documentation/apple-silicon/about-the-rosetta-translation-environment) and
  [the price](https://developer.apple.com/programs/). That macOS 26 is the last for Intel is from
  [press reports](https://sixcolors.com/post/2025/06/macos-tahoe-is-the-last-release-to-support-intel/)
- [Dolphin service menus](https://develop.kde.org/docs/apps/dolphin/service-menus/),
  [Nemo's sample action](https://github.com/linuxmint/nemo/blob/master/files/usr/share/nemo/actions/sample.nemo_action),
  [Nautilus scripts](https://wiki.ubuntu.com/NautilusScriptsHowto) and
  [the code that runs them](https://github.com/GNOME/nautilus/blob/main/src/nautilus-files-view.c),
  [Thunar's custom actions](https://docs.xfce.org/xfce/thunar/custom-actions) and
  [their file](https://github.com/xfce-mirror/thunar/blob/master/thunar-uca/thunar-uca-model.c),
  [Thunar's archive plugin](https://docs.xfce.org/xfce/thunar/archive)
- [AppImage's variables](https://docs.appimage.org/packaging-guide/environment-variables.html),
  [appimagetool 1.9.1](https://github.com/AppImage/appimagetool/releases/tag/1.9.1),
  [its runtime](https://github.com/AppImage/type2-runtime/releases/tag/20251108) and
  [how that reads options](https://github.com/AppImage/type2-runtime/blob/main/src/runtime/runtime.c),
  [Debian policy](https://www.debian.org/doc/debian-policy/ch-files.html),
  [desktop entries](https://specifications.freedesktop.org/desktop-entry/latest/) and
  [their `Exec` line](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html), and
  [default applications](https://specifications.freedesktop.org/mime-apps/latest/)
- How menu lines become arguments: [KDE](https://github.com/KDE/kio/blob/master/src/core/desktopexecparser.cpp) and
  [Nemo](https://github.com/linuxmint/nemo/blob/master/libnemo-private/nemo-action.c)
- The hashes of section 7: GitHub's own for the two AppImage files,
  [rustup's](https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-unknown-linux-gnu/rustup-init.sha256), and Docker
  Hub's digest for `ubuntu:22.04`
- [SignPath's terms](https://signpath.org/terms.html)

Not read, because the pages did not load or turned scripts away: Microsoft's questions and answers on Smart App Control,
and the list of MIME types in `shared-mime-info`. "No way to allow it" rests on Microsoft's SmartScreen page, which
names none.

**Measured here** on Windows 11 build 26300 with Rust 1.99.1, at 8e3710f: sizes, imported libraries and header flags of
the release programs, with and without the flags of section 7. The command for the second:

    cargo build --release --locked -p tinker-archive-cli -p tinker-archive-gui --target x86_64-pc-windows-msvc --config 'target.x86_64-pc-windows-msvc.rustflags=["-Ctarget-feature=+crt-static","-Ccontrol-flow-guard=yes","-Clink-arg=/CETCOMPAT"]'
