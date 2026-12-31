# GUI design

The desktop app for tinker-archive. This document is the specification: phase 5 builds it, and phase 7 follows
[packaging.md](packaging.md) for the shell menus, the installer and the icons. A phase that finds it wrong says so in
its PR. Plain statements are requirements. "Why" lines are not.

The spike that opens phase 5 has run on Windows and, in part, on Linux and macOS. Its findings are part of this
document, and [its report](gui-spike.md) has the evidence.

The interface already exists as compiling Slint in [`gui/ui/`](gui/ui/), and every picture here is rendered from it.
Phase 5 copies those files into `crates/gui/ui/` and connects them to the engine. Where this text and those files
disagree, this text wins.

1. [The idea](#1-the-idea)
2. [Window anatomy](#2-window-anatomy)
3. [Opening an archive](#3-opening-an-archive)
4. [Where files go](#4-where-files-go)
5. [Extracting](#5-extracting)
6. [Shell menu commands](#6-shell-menu-commands)
7. [Browsing and picking](#7-browsing-and-picking)
8. [Dragging out](#8-dragging-out)
9. [Files that already exist](#9-files-that-already-exist)
10. [Passwords](#10-passwords)
11. [Several archives](#11-several-archives)
12. [Every state](#12-every-state)
13. [Wording](#13-wording)
14. [Keyboard and focus](#14-keyboard-and-focus)
15. [Accessibility](#15-accessibility)
16. [Platforms](#16-platforms)
17. [Visual system](#17-visual-system)
18. [Settings, About and attribution](#18-settings-about-and-attribution)
19. [Components](#19-components)
20. [What the engine must provide](#20-what-the-engine-must-provide)
21. [What Slint can do](#21-what-slint-can-do)
22. [The phase 5 spike](#22-the-phase-5-spike)
23. [Acceptance checks](#23-acceptance-checks)
24. [Rejected](#24-rejected)
25. [Sources](#25-sources)

## 1. The idea

![An open archive](gui/png/03-archive-light.png)

A tinker's bench has a green cutting mat with a ruler printed along its edge. The top of every window is that mat. It
works like the label on a parcel: what this is, what is inside, where it is going, and one button. The ruler along its
bottom edge is the progress bar.

- **The label always tells the truth.** Before, it says what will happen and where. During, how far it is. After, what
  happened and where the files are. There is no other place to look: no status bar, no log, no notification.
- **One yellow thing.** Yellow marks the one button to press, and progress. Nothing else is yellow except the small
  status marks on the mat.
- **One button that follows the selection.** It says `Extract all`, then `Extract 2 items` once something is selected.
- **Looking inside costs nothing.** The contents are already there under the label.
- **Questions come from the label.** A question slides out from under the mat, over the contents. The app never opens a
  second window to ask something.

Calm means: nothing bounces, nothing pops up by itself after success, and nothing asks "are you sure" unless files would
be lost.

## 2. Window anatomy

| Part | What it holds |
|---|---|
| **Title** | The archive's name, 23px. Its extension is a quieter colour and is never cut off |
| **Facts** | One sentence: format, file count, unpacked size. Replaced by selection, progress or result. Wraps to two lines, never more |
| **Menu button** | Three dots, top right. Windows and Linux only. macOS uses the menu bar |
| **Destination** | `Extract to`, then the path, then `Change…`. Sometimes a note below |
| **Main button** | Yellow. While a job runs it is `Cancel` and not yellow |
| **Second button** | Only in states that need one, left of the main button. Under 560px wide it moves below it |
| **Rule** | The ruler ticks. Idle: faint ticks. Running: filled in yellow from the left |
| **Find field** | Always visible, first row of the contents |
| **Column headings** | Name, Size, Modified |
| **List** | The contents as a tree in one list |

Sizes are logical pixels, so high-DPI needs no special case. All art is vector except the installer images.

| Window | First size | Smallest |
|---|---|---|
| Empty | 560 x 400 | 400 x 300 |
| Archive, several archives | 720 x 540, then the last size used | 400 x 300 |
| Shell job | 440 x 150, or 440 x 460 while it asks something | 400 x 150 |

- Remember the size, not the position. Let the system place windows.
- When an empty window opens an archive and is smaller than 720 x 540, grow it to that, keeping its top left corner.
  Never shrink a window.
- When a sheet needs more height than there is, grow the window to fit it, up to the screen's working area. If the user
  makes it smaller, the sheet scrolls ([picture](gui/png/29-small-window-sheet-light.png)).

| Width | Change |
|---|---|
| 560px or more | Name, Size and Modified |
| Under 560px | Modified is hidden. The second button goes to its own row |
| Any | Name takes all spare width. Size is 82px; Modified is 132px, or wider where the system's dates need it, with a gap before them. Both right-aligned. Modified is also hidden where the window is narrower than its column and 400px more, so that long dates leave the names room |

![Smallest window](gui/png/22-small-window-light.png)

[Large window](gui/png/23-large-window-light.png), [two buttons in a small window](gui/png/30-small-window-two-buttons-light.png).

## 3. Opening an archive

| How | What happens |
|---|---|
| Double-click in the file manager | A window opens on that archive |
| Start the app with no file | The empty window. Its button and the whole mat work as targets |
| `Open an archive…`, `Ctrl+O` | The system file picker, several files allowed. Filter: `Archives`, then `All files` |
| Drop one file on a window | Opens there if that window has no job running, else in a new window |
| Drop several files | One window for all of them, see [section 11](#11-several-archives) |
| Drop a folder | Ignored, with `Drop archive files, not folders` in the facts line until the next action |

Steps:

1. Show the window at once with the name from the path and the likely destination. Do not wait for the engine.
2. Start listing on a worker thread. If nothing has come back after 150ms, the facts say `Opening…` and the Rule shows
   travelling ticks. Under 150ms, show nothing, so it does not flicker.
3. Fill the list. If exactly one top-level folder holds everything, show it already expanded.
4. Focus is on the main button from the first frame. `Enter` extracts, even before the listing is finished.

While files are held over a window, the whole window becomes the target
([picture](gui/png/02-drop-light.png)): `Open Iceland trip.zip`, or `Open 4 archives`. There is no smaller drop zone,
because the drop event has no position. The extension is not checked: detection is by content, after the drop.

Drops work on Windows, macOS, X11 and Wayland ([section 21](#21-what-slint-can-do)). A Wayland compositor may have no
drag and drop. The empty window then says `Open an archive` instead of `Drop an archive here`. Never invite a drop that
cannot work.

On Linux the other program may give its list of files only at the drop. The window then shows nothing while they are held
over it.

**Listing that needs the whole file** ([picture](gui/png/06-reading-light.png)). A tar.gz has no index.

- Rows appear as they are found, in batches at most every 100ms. Keep the selection, the current row and the scroll
  position when rows are added above ([section 7](#7-browsing-and-picking) says how).
- Facts: `Reading, 41,200 files so far`. The Rule shows compressed bytes read out of the file's size, so it is a real
  proportion.
- If this takes longer than 1 second, a note under the destination says `You don’t have to wait for the list`.
- Pressing `Extract all` stops the listing and extracts in one pass. It must not finish the listing first.
- Folder sizes grow as entries arrive. Sorting by size or date is allowed and re-sorts at most once a second.

## 4. Where files go

**The base folder** is the folder the archive is in. Use the Downloads folder instead if:

- the archive's folder cannot be written to, such as a DVD or a read-only share; or
- the archive is in the system's temporary folder, which is where browsers and mail apps put a file that was "opened".

**What lands there** follows the CLI's `auto` rule, using the same engine code:

- one top-level item lands directly in the base folder;
- more than one goes into a new folder named after the archive.

**If that name is taken, use the next free one**, such as `Iceland trip (1)`, and say so before anything starts:

![The name is taken](gui/png/03b-name-taken-light.png)

`Use that one` switches to the existing folder. Then files in it can clash, and [section 9](#9-files-that-already-exist)
applies. If the item is a single file, the note is `A new name, because report.pdf is already there.` and there is no
link.

*Why this differs from the CLI, which merges:* here the name is on screen before anything happens, so a new folder is no
surprise. Extracting the same archive twice should not end in a question about 1,284 files.

**`Change…`** opens the system folder picker, titled `Choose where to extract`, starting in the base folder. The choice
becomes the base for this window only. The same rules apply inside it, and the label shows the result. It does not start
extraction. Focus goes to the main button.

**How a path is shown.** Folders are separated by ` › `. The well-known folders use the system's own name: `Desktop`,
`Documents`, `Downloads`. Otherwise start at the drive or home folder. Too long: replace the front with `…`, always
keeping the last two parents and the item. The full path is the tooltip and the accessible label.

**Extracting a selection** uses the same rule on what is selected:

- Paths are kept relative to the closest folder that contains the whole selection. Selecting `docs/api/index.html` alone
  gives `index.html`. Selecting `docs/a.txt` and `docs/api/` gives `a.txt` and `api/`.
- One item lands directly in the base folder. Several go into a folder named after the archive.
- The label shows this as the selection changes.

**Until the listing is complete** the number of top-level items is unknown. Show the archive-named folder, and correct it
when the listing ends. If extraction starts first, the engine decides as it goes
([cli.md, "Archives that can only be read forwards"](cli.md#archives-that-can-only-be-read-forwards)) and the finished label shows where things really are.

**Space.** If declared sizes add up to more than the free space, ask before starting:
`Not enough space on Data (D:)` ([picture](gui/png/20-disk-space-light.png)).

## 5. Extracting

1. The user presses the main button, or `Enter`.
2. The label changes in place: `Extracting to`, the Rule starts, and the button becomes `Cancel`.
3. Facts, updated 10 times a second at most: `412 of 1,284 files, about 20 seconds left`.
4. The list stays usable: scroll, search, expand. Selecting is off until the job ends.
5. It ends in one of the states in [section 12](#12-every-state).

**A button never changes meaning under a finger.** When the main button's text changes because of a job starting or
ending, it ignores input for 400ms. When a job starts, focus moves to the list, so a second `Enter` cannot cancel. When
it ends, focus goes to the main button, unless the user has moved it.

**Progress** is bytes where the total is known, otherwise compressed bytes read. It never goes
backwards, with one exception: if the engine has to start an archive again (cli.md, section 4, step 4), progress starts
again with it.
If neither is known, use travelling ticks.

**Time left** appears after 3 seconds, once two estimates a second apart agree within 30%. Round it: nearest 5 seconds
under a minute, nearest minute above. The last step is `a few seconds left`. If it cannot be estimated, leave it out.

**When it finishes** ([picture](gui/png/08-finished-light.png)): the ruler is full, the facts say
`Extracted 1,284 files`, and the main button becomes `Show in Explorer`. So `Enter` `Enter` extracts and then opens the
folder. The window stays. Nothing opens by itself and there is no sound or notification. The user can go on picking
other files: any change of selection returns the label to its normal state.

- `Show in Explorer` opens the file manager with the landed item selected.
- With `Show the files in Explorer and close` chosen in Settings, the app does that and closes instead, but only when
  every file was extracted.
- If the job took more than 10 seconds and the window is not in front, ask for attention in the system's quiet way (a
  flashing taskbar button, one Dock bounce).

**Cancel** stops within a second. Finished files stay, unfinished ones are removed by the engine. The label offers
`Delete those files`, which removes only what this job created and then returns to the normal state. It deletes for
good, so its accessible description says `This can’t be undone`.

**Closing the window during a job** asks once: `Stop extracting?` See [section 13](#13-wording).

## 6. Shell menu commands

Phase 7 adds two commands on supported archives: [packaging.md, section 4](packaging.md#4-right-click-commands). Both
are opt-in and removed on uninstall, except that macOS lists them under `Services` by itself. The app has them already:
`tinker-archive --extract-here <archive>` and `tinker-archive --extract-to <archive>`, which the menu entries are to
run. Cancelling a password it asks for closes the window: nothing was written.

| Command | Result |
|---|---|
| `Extract here` | Contents go straight into the archive's folder, without a new folder. The CLI's `--folder never` |
| `Extract to folder` | Always one folder named after the archive, next to it. If the archive's only top-level item is a folder with that same name, use it and do not nest a second one. A taken name gets a number |

**What window they show: normally none.** The files appear in the folder the user is already looking at.

1. Start at once with no window.
2. If the job is still running after 500ms, show the small job window. It is the same label, without the contents.
3. When it finishes, close it, but not before it has been visible for 800ms.
4. If anything needs the user, show the window at once and keep it: a password, a clash, a failure, blocked items, a full
   disk or a limit.

![Job window](gui/png/25-shell-progress-light.png)

- A question makes the window taller ([picture](gui/png/26-shell-conflict-light.png)). Afterwards it returns to its size.
- `Choose another folder…` extracts into the folder that is picked, without another press. If the folder dialog is
  cancelled, the window still says what it said.
- After a problem the main button is `Show in Explorer` and the second is `Details`. `Details` turns this window into the
  normal archive window with the problem list.
- Settings for the base folder and for what happens at the end do not apply here. The command already said where.
- Several archives selected: one job window for all, titled `3 archives`.

**One process, several windows.** A new launch passes its files and command to the instance that is already running, then
exits. Requests with the same command that arrive within 400ms of each other join one window. *Why:* Explorer starts one
process per selected file. Without this, five archives give five windows competing for the disk.

- Use a per-user local socket or named pipe that other users cannot open. A message holds only a version, a command and
  paths. Check it like any other input: at most 1 MiB and 10,000 paths, all absolute.
- On Windows the pipe's name carries the user, the Windows session and whether the process is elevated, so an elevated
  instance takes no orders from ordinary programs. The newcomer checks the pipe's owner before it sends anything, and
  passes on the right to come to the front. On macOS and Linux the socket is in a folder only this user can open, and a
  lock file decides which process listens. The socket form has run on Linux.
- **The socket's path must be short.** macOS allows 103 bytes, and its per-user temporary folder takes 49. Use
  `tka-<uid>/` with files named by 8 hex digits of a fixed hash, and test the longest path against 104 on every
  platform. On macOS take that folder from `confstr(_CS_DARWIN_USER_TEMP_DIR)`, not `$TMPDIR`, which differs with
  whoever started the app. Never fall back to a folder that others can write to. If the socket cannot be made, log why
  and open a window as if alone, with the files.
- **The socket and lock files stay behind**, after a crash and after a normal exit, so every start copes with finding
  them. The system drops a lock when its process ends, however it ends. Take the lock first, then remove any old socket
  before binding. A process that finds the lock held connects, retrying for the 500ms if the socket is not there yet.
  Never delete the lock file: two instances could then each lock a different one.
- The exchange has two steps. The newcomer sends its request, the running instance answers `ACK`, and the newcomer sends
  `COMMIT` and exits. Only a committed request is acted on. *Why:* with one step, a newcomer that gave up waiting could
  still have its files opened a second time.
- If there is no `ACK` within 500ms, carry on alone.
- Each request that joins restarts the 400ms, up to 2 seconds in all.
- Before exiting, stop answering. If a request has had its `ACK` and not yet its `COMMIT`, stay for it, up to 1 second.
- The process exits when its last window closes and its last job ends. Nothing stays in the background.
- At most 2 jobs run at once across all windows, sharing one thread and memory budget. Others show `Waiting to start`.

## 7. Browsing and picking

![Two items selected](gui/png/04-selection-light.png)

**One list with folders that open in place.** *Why not one folder at a time, like Explorer:* that needs Back, Up and a
path bar, and it cannot select from two folders at once. Opening in place needs none of that, and it works at 400px.

- Each level is indented 14px, up to 10 levels. Deeper levels stay there.
- Folders come first, then files. Names sort the way people count (`2` before `10`), ignoring case. Rows that cannot
  be extracted come last, whatever the sort, as they are not part of what is being picked from.
- Folders show the total size of what is inside, and the newest date.
- If an archive has files in a folder but no entry for the folder itself, show the folder anyway.
- Files whose names start with a dot are shown.
- A ZIP's top-level `__MACOSX` folder is listed, with `Left out unless you select it` beside it. As in the CLI,
  `Extract all` leaves it out, and it does not count as a top-level item or in the totals.
- So are the `._name` AppleDouble files of a tar or ZIP made on a Mac, by the rule in [cli.md](cli.md#13-formats). The engine
  marks both kinds with `Entry::macos_metadata`.

**Columns.** Name, Size, Modified. Clicking a heading sorts by it; clicking again reverses it. Size and Modified start
with the largest and newest. Sorting applies inside each folder. No other columns, no resizing, no reordering.

- Sizes: powers of 1000, as in the CLI. Under 100 has one decimal (`14.2 MB`), 100 and over has none (`412 MB`). KB has
  no decimals. Unknown is empty.
- Dates: the system's short date and time, 24 or 12 hour as the system is set. No date is empty.

**Selecting.** There is one selection, shown both by the row's colour and by a tick box.

| Action | Result |
|---|---|
| Click a row | Selects only that row |
| `Ctrl`+click (`⌘` on macOS) | Adds or removes it |
| `Shift`+click | Selects from the last clicked row to this one |
| Click a tick box | Adds or removes it, without a key held |
| Click the arrow | Opens or closes the folder. The selection does not change |
| Click empty space, `Esc`, or `Clear` | Selects nothing |
| Double-click a folder | Opens or closes it |
| Double-click a file, or `Enter` on it | Extracts just that file |
| Right-click | Selects that row if it is not selected, then opens its menu |

- Tick boxes appear on the row under the pointer and the current row. Once anything is selected they appear on all rows.
  Their space is always reserved, so nothing moves.
- Selecting a folder selects everything in it. If part of it is then deselected, the folder shows a dash.
- The selection survives searching, sorting and closing folders.
- Row menu: `Extract`, `Select all`, `Open all inside`, `Close all folders`. The first uses the main button's text.

**Double-clicking a file never opens it.** It extracts it, and the finished label then offers `Show in Explorer`. *Why:*
other tools open a temporary copy, people edit it, and the edits are lost. An archive's contents are also untrusted, so
the app never starts them.

**Finding.** `Ctrl+F`, or just start typing while the list has focus.

![Search](gui/png/05-search-light.png)

- Matches any part of the name, ignoring case and accents. Several words must all match. If the text contains `/` or
  `\`, match the path instead.
- Results are one flat list with each item's folder beside its name. A long name is cut before the folder is.
- Results follow the current sort. Folders match too.
- `4 found`, or `Nothing found` in the field, with `No files match “gull”` in the empty list.
- Ticking results adds to the same selection, so someone can search twice and extract both finds together.
- The main button still says `Extract all` when nothing is selected, and still means the whole archive.

**100,000 entries.** The list is virtual: only visible rows exist. All of this must be true at 100,000:

| Action | Target |
|---|---|
| Scrolling and holding an arrow key | No dropped frames on the bench machine |
| Opening or closing a folder | Under 50ms |
| Each typed letter in Find | Under 100ms to new results |
| Sorting | Under 200ms |

- The model is a custom `slint::Model` in Rust that formats a row when it is asked for. Never build 100,000 formatted
  rows, and never `VecModel` them.
- Filtering and sorting run on a worker with a generation number. A result for an older query is dropped.
- Opening a folder reports inserted rows, not a reset, so the scroll position stays.
- Rows that arrive above the view are reported one row at a time. *Why:* when one inserted range is longer than the
  number of rows above the view, Slint 1.19.1 does not keep the top row where it is.

**Names.** Archive names are untrusted text.

- Name and extension are two text elements. The name is cut at its end and the extension always shows:
  `a-package-with-an-extremely-long-generated-name-3f….min.js`. The extension is the last one, or a known pair such as
  `.tar.gz` or `.min.js`. If it is over 12 characters, treat the whole as a name.
- Right-to-left names are shaped correctly and the row stays left-aligned, with the extension at the right
  ([picture](gui/png/24-names-light.png)). The app's own layout is not mirrored in the first version.
- Control characters, line breaks and text-direction controls (U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069,
  U+061C) are shown as `�`, and the row says `Name has hidden characters`. *Why:* a name made of `invoice`, U+202E and
  `fdp.exe` is drawn as `invoiceexe.pdf`, which hides that it is a program.
- Mathematical and enclosed letters and digits are shown as the ordinary ones they stand for, and the row says
  `Name has unusual characters`: nothing in such a name is hidden. Private-use, unassigned and noncharacter code points
  are shown as `�`, and the row says `Name has hidden characters`, as it does for a name with both. What is extracted
  keeps its name. *Why:* the software renderer can draw them as nothing, and a name in them then looks like only its
  extension. Scripts and emoji are left as they are.
- **Fonts.** The app's own font has Latin letters only. For the rest, Slint asks the system for one font for the script,
  and draws nothing where that font lacks the character. [`fonts.rs`](../../crates/gui/src/fonts.rs) closes the gap: it
  looks for such a character in every installed font, and gives Slint the font that has it. A character that no font has
  is shown as `�`, and the row says `Name has unusual characters`.
- **Han characters** and their punctuation differ between Japanese, Korean and Chinese, and Slint names no language to
  the fonts. The app decides for the archive that was opened last. Kana in one of its names, or in its own, means
  Japanese, and hangul means Korean. If no name tells, the first of the user's languages that is written with these
  characters decides, and then the system.
- The full name is the row's tooltip when it is cut.
- Use the same cleaning function for the title, tooltips, sheets, errors and accessible labels.

## 8. Dragging out

Dragging is a shortcut. **It is never the only way to do something**: the main button does the same job everywhere.

| Platform | First version |
|---|---|
| Windows | Yes, with the `drag` crate |
| macOS | Yes, with the `drag` crate |
| Linux | Yes, with code of our own: [`dnd.rs`](../../crates/gui/src/dnd.rs) |

On a Mac the drag starts and the app carries on. No real drag has been tried there by hand.

1. The user presses on a row and moves more than 8px. If the row is in the selection, the whole selection is dragged.
   Otherwise only that row is, and it becomes the selection.
2. The engine extracts those items to a private staging folder, through the normal sink, with every safety rule and the
   download mark.
3. If that takes over 150ms, the facts say `Getting 2 items ready to drag…`.
4. When they are ready and the button is still down, the system drag starts, carrying the staged files. The drag picture
   is the item's icon with its name, or `2 items`.
5. If the button was released too early, the facts say `Ready. Drag again, or press Extract.` The staged files are kept,
   so the second drag starts at once.

- **Windows: start the drag outside winit's event handler.** Post a message to the window and call `drag::start_drag`
  from a window subclass, wake the event loop every 30ms until it returns, then post the button release, which Windows
  keeps to itself. *Why:* started from a Slint callback or timer, the window draws nothing and no timer runs until the
  drag ends.
- **macOS: no detour.** Call `drag::start_drag` from Slint: timers and drawing carry on. Start it only while the button
  is down. A session started without it did not end by itself, and quitting waits for the drag to end ([report](gui-spike.md#2-and-4-dragging-out)).
- **Every system: start from a timer of no length.** Slint is then done with the move that began the drag. The system keeps
  the button's release to itself, so the app tells Slint that the pointer has left. Slint forgets the press only if it is
  not in the middle of a move.
- **Linux offers `text/uri-list` and nothing else.** File managers take that. A target in a sandbox that cannot see the
  temporary folder cannot read the files: that needs the document portal, which the app does not use.
- **X11:** the app is an XDND source on a connection and a thread of its own. winit's connection holds the pointer while
  the button is down, so the thread asks the server where the pointer is. `Escape` cancels. The list must fit in one
  request to the server, and a longer one fails the drag. The pointer keeps its shape.
- **Wayland:** the drag starts on winit's connection, from an event queue of our own, because the compositor wants the
  serial of the press. The compositor draws the picture and decides whether `Escape` cancels.
- **Wayland has one data device for the clipboard and for drags.** With two, GNOME's compositor tells the newest about a
  drag and KDE's the oldest. Slint's clipboard makes one of its own, so
  [`crates/smithay-clipboard`](../../crates/smithay-clipboard/src/lib.rs) takes the place of the crate that Slint uses.
  After an update of Slint, check that it still uses that crate.
- A button held through staging into a real drag has not been tried by hand
  ([report](gui-spike.md#hand-tests)). If it does not work, use the `Drag again` path every time.
- Over 1 GB unpacked, or unknown: do not stage. Facts: `Too large to drag. Press Extract instead.`
- A password or an error during staging uses the same sheets and states as extracting. If only some entries fail,
  nothing is dragged and the facts say `Couldn’t get that ready to drag. Press Extract instead.`
- Dragging always copies. The target application handles name clashes.
- Dropping staged files on the app's own window does nothing. Recognise them by their path.

*Why staging, when Windows can ask for the bytes at drop time:* then Explorer would write the files, not our sink. That
breaks the project's rule that every byte goes through the sink. It would also need separate code on each platform.

**Cleaning up.** Staging is `tinker-archive-<random>` in the system's temporary folder, readable only by this user. The
file manager may still be copying after it reports a drop. So: when the window closes, delete it only if every drag
from it ended as cancelled, or none started. Otherwise leave it, and at each start delete staging folders older than
24 hours. *Why only cancelled:* on Windows a target that refuses the files is still reported as a drop, and `drag` can
return an error after a drop that worked.

If dragging is not available, pressing and moving on a row does nothing, and no text in the app mentions dragging out.

## 9. Files that already exist

This happens only when files go into a folder that already has some: `Extract here`, `Use that one`, or one of two items
with the same path in an archive.

![Clash](gui/png/13-conflict-light.png)

- **Ask once, before starting.** With a complete listing, the app counts the clashes first. One answer covers the job.
- If the listing is not complete, the engine finds the first clash part-way. The sheet then says
  `“Budget.xlsx” is already in Downloads` and `Your answer applies to every file that is already there.` Other files
  carry on while it waits. Facts: `Waiting for your answer`.
- `Keep both` is first and has focus, because it cannot lose anything. New files are numbered as in the CLI:
  `Budget (1).xlsx`.
- `Replace` is last and says it cannot be undone.
- There is no answer per file. To choose individual files, cancel and select them in the list.
- `Cancel` in the sheet before starting returns to the normal state. Part-way, the sheet has no `Cancel`, because the
  one on the mat already stops the job.
- A folder where a file should go, or the other way round, is never replaced. That entry fails with a reason.
- After `Skip`: `Extracted 1,272 files. 12 were already there.`

## 10. Passwords

![Password](gui/png/11-password-light.png)

- **Ask only when needed.** If names are visible, list first, show a lock on each locked file, and add `locked` to the
  facts. Ask when the user extracts something locked. If the names are encrypted, ask on opening, and the list stays
  empty behind the sheet.
- The field has focus. `Enter` is `Unlock`. The eye button shows the password. `Unlock` is always enabled: with an empty
  field it moves focus to the field.
- **Wrong password:** keep the sheet, empty the field, focus it, and show the message below it. There is no limit on
  tries. If the engine cannot tell a wrong password from damage, use the second wording in [section 13](#13-wording).
- Once a password works, remember it for this window and try it silently on later entries and archives.
- If a later entry needs a different one, ask again: `“docs/a.txt” needs a different password`.
- `Cancel` before anything was extracted returns to the normal state. Later it is the same as cancelling the job.
- The password is a zeroed-on-drop buffer in Rust. Clear the text field as soon as it is read. Never store it, log it,
  put it in an error, or copy it (Slint already stops copying from a password field, but not while it is shown).
- A screen reader is told that this is a password field, and never its text.

## 11. Several archives

Opening or dropping several archives at once gives one window that lists them.

![Several archives](gui/png/14-batch-light.png)

- Each row: name, contents or problem, and where it will go. Every archive follows [section 4](#4-where-files-go)
  separately.
- The destination says `The folder each archive is in`. `Change…` sets one base folder for all.
- `Extract all` does those that can be opened. One that cannot be opened keeps its reason and does not stop the rest.
- They run one after another, in the order given. The Rule shows the total across all of them.
- Double-click or `Enter` on a row opens that archive in its own window. `Delete` removes the row from the list, not the
  file.
- Parts of one multi-volume archive become one row. A missing part is named.
- The facts count the results: `Extracted 3 of 4 archives. 1 has problems.`

**Passwords.** The sheet names the archive ([picture](gui/png/12-wrong-password-light.png)).
`Try this password on the other archives` is ticked. **The other archives carry on while it waits.** `Skip this archive`
leaves it with `Needs a password`, and `Enter` on that row asks again. If several need one, ask one at a time.

**Clashes.** One answer covers all the archives in the window.

**Room.** Before the first archive is started, what each needs is added up for each disk that files go to. If a disk has
less free than that, the sheet of [section 12](#12-every-state) for too little space asks once, for all of them. An
archive whose unpacked size is not known is left out of the sum.

## 12. Every state

"Main" is the main button. Texts are in [section 13](#13-wording).

| State | Label | Main | Second | Contents |
|---|---|---|---|---|
| [Empty](gui/png/01-empty-light.png) | The mat fills the window | `Open an archive…` | | |
| [Drop](gui/png/02-drop-light.png) | `Open Iceland trip.zip` | | | |
| Opening, over 150ms | `Opening…`, travelling ticks | `Extract all` | | Empty |
| [Reading all of a tar.gz](gui/png/06-reading-light.png) | `Reading, 41,200 files so far`, real progress | `Extract all` | | Rows arrive |
| [Browsing](gui/png/03-archive-light.png) | Format, count, size | `Extract all` | | List |
| [Name taken](gui/png/03b-name-taken-light.png) | A note with `Use that one` | `Extract all` | | List |
| [Selection](gui/png/04-selection-light.png) | `2 items selected, 663 MB.` `Clear` | `Extract 2 items` | | List |
| [Search](gui/png/05-search-light.png) | Unchanged | Unchanged | | Flat results |
| Archive with nothing in it | `ZIP, empty` | none | | `This archive is empty` |
| Locked: the file names are locked and no password was given | `7z, locked` | `Enter password…` | | `The file names are locked. Enter the password to see them.` |
| Listing stopped at a limit | `Stopped reading after 40,000 files. This unpacks to far more than expected.` | `Extract all` | | What was read |
| [Extracting](gui/png/07-extracting-light.png) | Count and time left | `Cancel` | | List |
| Cancelling, over 300ms | `Stopping…` | `Cancel`, disabled | | List |
| [Finished](gui/png/08-finished-light.png) | `Extracted 1,284 files`, full ruler | `Show in Explorer` | | List |
| [Cancelled](gui/png/09-cancelled-light.png) | `Cancelled after 412 of 1,284 files` | `Extract all` | `Delete those files` | List |
| [Partly failed](gui/png/10-partly-failed-light.png) | `Extracted 1,281 of 1,284 files. 3 have problems.` | `Show in Explorer` | `Back to contents` | Only the problems, each with its reason |
| [Password](gui/png/11-password-light.png), [wrong password](gui/png/12-wrong-password-light.png) | Unchanged | none | | Sheet |
| [Clash](gui/png/13-conflict-light.png) | Unchanged | none | | Sheet |
| [Corrupt, nothing readable](gui/png/15-corrupt-light.png) | `Can’t be opened` | `Open another…` | | Explanation |
| [Corrupt part-way](gui/png/16-damaged-part-way-light.png) | `Damaged after 812 files. Those can still be extracted.` | `Extract 812 files` | | What was read |
| [Unsupported](gui/png/17-unsupported-light.png) | `Can’t be opened` | `Open another…` | | Explanation, with what it seems to be |
| Missing part | `Part 3 is missing` | `Try again` | | Explanation naming the file |
| [Unsafe entries](gui/png/18-unsafe-light.png) | `2 unsafe items won’t be extracted.` | `Extract 7 files` | | Marked rows that cannot be selected |
| [Limit reached](gui/png/19-limit-light.png) | `Stopped after 3 files` | none | | Sheet |
| [Not enough space](gui/png/20-disk-space-light.png), before starting | Unchanged | none | | Sheet |
| [Disk full](gui/png/21-disk-full-light.png), during | `Stopped: Data (D:) is full. 412 of 1,284 files extracted.` | `Try again` | `Delete those files` | List |
| Archive removed while open | `This archive has been moved or deleted` | `Open another…` | | List stays, dimmed |
| Rows dragged, staging over 150ms | `Getting 2 items ready to drag…` | `Extract 2 items` | | List |
| Staged, after the button was let go | `Ready. Drag again, or press Extract.` | `Extract 2 items` | | List |
| Dragged, over 1 GB unpacked or unknown | `Too large to drag. Press Extract instead.` | `Extract 2 items` | | List |
| Dragged, and some of it could not be extracted | `Couldn’t get that ready to drag. Press Extract instead.` | `Extract 2 items` | | List |

Rules that go with the table:

- `Delete those files` appears only if this job created something. It deletes exactly that.
- `Try again` after a full disk continues: files this job already finished are not extracted again.
- **Limit.** The engine stops at its limits ([cli.md, "Safety"](cli.md#12-safety)). `Delete the files` is the main answer.
  `Continue anyway` removes that one limit for this archive and starts again from nothing, replacing what the first try
  wrote. `Esc` closes the sheet and leaves the state as cancelled.
- If declared sizes already break a limit, the same sheet appears before anything is written, with
  `This would unpack to far more than expected`, and the buttons are `Cancel` and `Continue anyway`.
- **Unsafe entries cannot be forced.** There is no override.
- If only one file was asked for and it failed, the facts give its reason directly.
- A row whose name is not shown as it is written says so: `Name has hidden characters`, or
  `Name has unusual characters` where only letters or digits are shown as ordinary ones, or where no font has a
  character ([section 7](#7-browsing-and-picking)).
- An archive found to be damaged only while it is extracted is partly failed too, and the facts say
  `Extracted 812 files. The archive is damaged, so the rest couldn’t be read.`
- **Problem list:** each file has one row. Over 1,000 problems, show 1,000 and `and 312 more`. The row menu has
  `Copy details`.
- No size limit is set by default, so a large archive is never treated as an attack. The 1000:1 ratio catches those.

## 13. Wording

Plain words and short sentences. Say what happened, then what to do. Never "error", "invalid", "failed to", "please" or
"sorry". No exclamation marks. Numbers use the system's separators.

Every string is in one module, `crates/gui/src/strings.rs`; the fixed words of the Slint files get them through the
`Words` global. *Why not `@tr()`:* most sentences are built in Rust from numbers and names, and `@tr()` reaches only the
Slint files. Translating the app means giving that module a second language.

`{explorer}` is `Explorer` on Windows and `Finder` on macOS. On Linux, `Show in {explorer}` becomes `Show in folder`.

**Buttons and links**

| Text | Where |
|---|---|
| `Open an archive…` | Empty window |
| `Extract all` / `Extract {n} items` / `Extract 1 item` | Main. For one selected file, `Extract 1 file` |
| `Extract {n} files` | Main, when some entries cannot be extracted |
| `Cancel` | A running job, and sheets |
| `Show in {explorer}` | Finished |
| `Try again`, `Open another…`, `Back to contents`, `Details`, `Delete those files` | Second and main buttons |
| `Change…`, `Clear`, `Use that one` | Links on the mat |

**Facts**

| State | Text |
|---|---|
| Browsing | `ZIP, 1,284 files, 3.2 GB unpacked`. Add `, locked` if passwords are needed. Leave out an unknown size. Formats: `ZIP`, `7z`, `RAR`, `tar`, `tar.gz`, `gzip` |
| Selection | `{n} items selected, {size}.` |
| Extracting | `{done} of {total} files, about {time} left`. Total unknown: `{done} files so far` |
| Finished | `Extracted {n} files`. With skips: `Extracted {n} files. {m} were already there.` One file: `Extracted {name}` |
| Finished, links not made | `Extracted {n} files. Windows didn’t allow {m} links.` |

**Sheets**

| Sheet | Heading | Text | Buttons, main first |
|---|---|---|---|
| Password | `This archive needs a password` | `You can see the file names, but the files are locked.` If names are encrypted: `Even the file names are locked.` | `Unlock`, `Cancel` |
| Password, several | `“{archive}” needs a password` | | `Unlock`, `Skip this archive`, `Cancel` |
| Wrong password | as above | `That password didn’t work. Check capitals and try again.` or `That password didn’t work, or the archive is damaged.` | as above |
| Clash | `{n} files are already in {folder}` | `Your answer applies to all of them. The other {m} files aren’t affected.` With one file there, the first sentence is left out | `Keep both`, `Skip`, `Replace`, `Cancel` |
| Low space | `Not enough space on {disk}` | `These files need {size} and there is {size} free.` | `Choose another folder…`, `Try anyway`, `Cancel` |
| Limit | `Stopped: this unpacks to far more than expected` | `{size} of archive had already become {size} of files. Archives like this are often made to fill up a disk. Continue only if you trust where it came from.` | `Delete the files`, `Continue anyway` |
| Memory limit | `This archive needs a lot of memory` | `It needs {size}. The app allows itself {size}.` | `Cancel`, `Continue anyway` |
| Close during a job | `Stop extracting?` | `Files that are already done stay in {folder}.` | `Keep going`, `Stop and close` |

**Problems, for the CLI's error kinds.** "Row" is the reason beside a file. "Page" fills the contents.

| Kind | Row | Page: heading, then text |
|---|---|---|
| `not_an_archive` | | `This isn’t an archive Tinker Archive can read`. `It looks like {guess}. Tinker Archive reads ZIP, 7z, RAR, tar and gzip.` |
| web page saved as an archive | | `This is a web page, not an archive`. `The download may have needed you to sign in. Open the link in a browser and download it again.` |
| `unsupported_format` | | As `not_an_archive` |
| `unsupported_method` | `Uses a compression method this app can’t read ({method})` | `This archive uses a method this app can’t read`. `The method is {method}. Another tool, such as 7-Zip, may open it.` |
| `corrupt` | `Damaged. The data doesn’t match its checksum` | `This archive is damaged`. `{detail}` `Downloading or copying it again is the most likely fix.` |
| `truncated` | | `This archive is damaged`. `The end of the file is missing. This usually means the download stopped early.` |
| `missing_volume` | | `Part {n} is missing`. `Put {file} in the same folder as the others, then try again.` |
| `password_required` | `Needs a password` | |
| `wrong_password` | `The password didn’t work for this file` | |
| `limit_exceeded` | | The sheet |
| `unsafe_name` | `Blocked. {reason}` | |
| `unsafe_link` | `Blocked. The link points outside the folder` | |
| `link_not_permitted` | `Windows didn’t allow this link. Turn on Developer Mode to allow it` | |
| `exists` | `A folder with this name is in the way` or `A file is in the way` | |
| `no_space` | `Not extracted. The disk was full` | |
| `io`, writing | `Couldn’t write this file. {system message}` | |
| `io`, removing | | Facts: `Stopped. {path} couldn’t be removed. {system message}` Main: `Show in {explorer}` |
| `io`, reading | | `This archive can’t be read`. `{system message}` `Check that the disk is connected and that you have access.` |
| `not_found` | | `This archive has been moved or deleted`. `{path}` |
| Folder not writable | | Facts: `You don’t have permission to add files to {folder}.` Main: `Choose another folder…` |

Reasons for `unsafe_name`: `It would be written outside the folder`, `It has a fixed location on the disk`,
`It names a drive or device`, `It contains a colon`, `This name is reserved by Windows`, `It ends in a dot or a space`,
`It contains a character Windows doesn’t allow`. In the list before extracting, leave out `Blocked.`.

## 14. Keyboard and focus

`Ctrl` is `⌘` on macOS. Slint maps `Control` that way itself.

| Key | Anywhere |
|---|---|
| `Ctrl+O` | Open |
| `Ctrl+E` | Extract selected |
| `Ctrl+Shift+E` | Extract all, whatever is selected |
| `Ctrl+D` | Change folder |
| `Ctrl+F` | Go to Find |
| `Ctrl+W` | Close the window |
| `Ctrl+Q` | Quit |
| `Ctrl+,` | Settings |
| `F10`, or `Alt` alone | Open the menu (Windows and Linux) |
| `F6` | Next area: label, Find, list |
| `Esc` | The first that applies: close the sheet, clear the search, clear the selection. It never cancels a job |

| Key | In the list |
|---|---|
| `↑` `↓` | Move the current row and select it |
| `Shift+↑` `Shift+↓` | Extend the selection |
| `Ctrl+↑` `Ctrl+↓` | Move without selecting |
| `Space` | Add or remove the current row |
| `→` | Open the folder, or go to its first item |
| `←` | Close the folder, or go to its parent |
| `*` | Open everything inside the current folder |
| `Home` `End` `PgUp` `PgDn` | Move. With `Shift`, select |
| `Ctrl+A` | Select all. In search results, all results |
| `Enter` | On a file: extract the selection. On a folder: open or close it |
| Menu key, `Shift+F10` | The row menu |
| Any letter or number | Go to Find with that character |

On macOS, `⌥→` opens everything inside.

In Find: `↓` or `Enter` goes to the first result, `Esc` clears it.

**Tab order:** menu button, `Clear`, `Change…`, `Use that one`, second button, main button, Find, column headings, list
(one stop), and round again. The list is a single stop, and arrows move within it. In a sheet: its controls in visual
order, then round again. With a job running, `Cancel` on the mat is part of that round.

- Opening a sheet focuses the password field, or the first button. Closing it returns focus to where it was.
- The focus ring appears only after keyboard use, 2px, outside the control. On the mat it is the mat's text colour.
- The current row has a 2px outline while the list has focus.
- `Ctrl+A` is handled by the list, not the menu bar, so it still selects text in a field.

**The mockup components do not do all of this yet.** Slint has no focus trap, and `inert` neither moves focus out of
what it disables nor stops menu shortcuts. Phase 5 makes these changes. The spike's `ProbeWindow` and `ProbeButton`
([`spike.slint`](https://github.com/tinkerindustries/tinker-archive/blob/cf28768069a83c48dc4f330f2f882d3eeb51e07d/spikes/gui/ui/spike.slint)) show working versions of the first six.

- A sheet takes focus in `init`: the password field, or the first button. Until then the arrow keys and `Space` still
  reach the list.
- Menu items are `enabled` only while no sheet is open, or `Ctrl+Shift+E` and `Ctrl+D` act behind it.
- A sheet's `FocusScope` has `focus-on-tab-navigation: false`, or it is an extra, unnamed tab stop.
- Remember which area had focus when a sheet opens, and focus it when the sheet closes. Otherwise focus is nowhere.
- Declare the menu button first and place it with `x`, or `Clear` comes before it in the Tab order.
- `AppWindow` cannot call `Contents.focus-find` or `reveal`, because `Contents` is inside an `if`. Give `Contents` a
  property and watch it with `changed`.
- `Label` is `inert` whenever a sheet is open, apart from `Cancel`. Without this, a clash during a job lets Tab reach
  the menu button.
- `HeaderCell` needs a `FocusScope`, or column headings are never focused.
- `list-key` returns `bool`, and Slint turns it into `EventResult`, which Rust cannot name.
- Modifier keys on their own are ignored before type-ahead.

## 15. Accessibility

| Element | Role | Label |
|---|---|---|
| Title | heading, level 1 | Full name, uncut |
| Facts | text | Its text |
| Spoken facts | text, polite live region, not visible | The facts, rationed as below |
| Destination | text | `Extract to`, then the full path |
| Main button | button | Its text |
| Rule | progress indicator, only during a job | The archive's name. Value: `36 percent` |
| Find | text input | `Find in this archive` |
| Column heading | button | `Sort by Size`, or `Size, sorted descending` |
| List | tree on Windows and Linux, list on macOS | `Contents of Iceland trip.zip`, with the item count |
| Row | tree item with its level, or list item | See below |
| Tick box, arrow, icon | none | Part of the row |
| Sheet | dialog, modal | Its heading, which is a heading too |
| Wrong-password message | text, assertive live region | Its text |

**Roles that Slint does not have.** Slint 1.19 has no heading, no dialog and no working tree. The Slint files mark such
elements with `accessible-id`, and [`spoken.rs`](../../crates/gui/src/spoken.rs) turns the marks into roles in the tree
that AccessKit gets. It also takes out what is behind an open sheet, so that browse mode cannot reach it.
`accesskit_winit` has no place to do this, so [`crates/accesskit_winit`](../../crates/accesskit_winit/README.md) is a
copy of it with one function more. *Why the list stays a list on macOS:* AccessKit tells macOS neither the level of a
row in an outline nor whether it is open. The current row is the list's `accessible-delegate-focus`, so a reader follows
the arrow keys.

**A row reads as one sentence:** name, kind if it is not a file, size, date, and what is special. For example
`Day 2 - Golden Circle, folder, 988 megabytes, level 1`, `Gullfoss panorama.jpg, 22.8 megabytes, 15 June 2026, level 2`,
`update.exe, blocked, it would be written outside the folder`. Selection and open or closed are separate properties, so
do not put them in the text. The level is in the text on macOS and Linux only: on Windows the tree item says it.
Each row also sets `accessible-item-index`, or a screen reader has no position to give (`0 of 8`).

- **Live text is rationed.** Facts change 10 times a second and every change of a live region is announced, so the
  visible facts are not one. A second `Text` holds what is spoken, with `opacity: 0` and `height: 1px`. Do not use
  `visible: false`, which silences it. Update it at the start, at 25, 50 and 75 percent, and at the end. Search results:
  500ms after the last letter.
- **Contrast** is measured by [`contrast.py`](gui/tools/contrast.py), which reads the theme file and fails if a pair is
  too low. Text needs 4.5:1. Outlines, meaningful icons and progress need 3:1. The closest are below; the lowest text
  pair is 4.9:1.

| Pair | Needs | Light | Dark |
|---|---|---|---|
| Quiet text on a selected row | 4.5 | 5.1 | 4.9 |
| Quiet text on the headings | 4.5 | 5.8 | 7.1 |
| Quiet text on the mat | 4.5 | 6.2 | 7.5 |
| Text on the mat | 4.5 | 8.6 | 11.8 |
| Text on yellow | 4.5 | 10.8 | 10.8 |
| Red text on the surface | 4.5 | 7.0 | 8.8 |
| Yellow progress on the mat | 3 | 5.7 | 7.9 |
| Idle ruler ticks on the mat | 3 | 3.5 | 3.8 |
| Control outlines | 3 | 3.9 | 4.6 |

- **Contrast themes** of Windows replace every colour of the app's with the theme's own six: window, text, selected, text
  on selected, disabled and link. The mat then has no colour of its own, and buttons, icon buttons and sheets get an
  outline. A theme that is turned on, changed or turned off is followed at once. `TKA_CONTRAST`, six colours with commas
  between them, shows one on any system, for tests and pictures.
- **Never colour alone.** Every status has an icon and words. Selection has a tick. Progress has a count.
- **Reduced motion.** Slint follows the system setting on Windows and Android only. The app reads it on macOS
  (`accessibilityDisplayShouldReduceMotion`) and GNOME (`enable-animations`) and sets `Theme.reduce-motion`. Then
  durations are zero and travelling ticks become still ones. Set it on Windows too: the travelling ticks use
  `animation-tick()`, which Slint does not stop.
- **Targets** are at least 24 x 24px. Rows are 30px, buttons 34px or more. Links on the mat have a taller hit area than
  their text.
- **Passwords.** Slint holds what is typed in a string of its own, and frees it without wiping it. From the first
  password sheet on, the app's allocator wipes every small block that is freed
  ([`wipe.rs`](../../crates/gui/src/wipe.rs)). The app also empties the field when the sheet closes, and wipes its own copy.
- **Checked so far:** the tree was read through Windows UI Automation before it had these roles, and through macOS
  NSAccessibility with them. No screen reader has been run: see [hand-checks.md](../hand-checks.md).

## 16. Platforms

| | Windows | macOS | Linux |
|---|---|---|---|
| Title bar | System | System | System, or Slint's own on Wayland without server decorations |
| Window title | `Iceland trip.zip - Tinker Archive` | `Iceland trip.zip` | As Windows |
| Menus | Three-dot button | Menu bar, no button | Three-dot button |
| Sheet buttons | Confirm first, right-aligned | Confirm last | Confirm last |
| File manager | `Explorer` | `Finder` | `Show in folder` |
| Settings | `Settings…` | `Settings…`, in the app menu | `Settings…` |
| Last window closed | Exits | Exits | Exits |
| Case of buttons and menus | Sentence case | Sentence case | Sentence case |
| Drop in | Yes | Yes | Yes. On Wayland, if the compositor has drag and drop |
| Drag out | Yes | Yes, not tried by hand | As drop in |
| Shell commands | Explorer menu | Finder, under `Services` | Nautilus, Dolphin, Nemo, Thunar |

- **The title bar is always the system's.** No custom one: it costs snapping, accessibility and window-menu behaviour,
  and the mat already gives the window its character.
- **Menu contents.** Three-dot: `Open…`, `Extract all`, `Extract selected`, `Change folder…`, `Settings…`,
  `About Tinker Archive`. macOS has these under File, Edit, Help and the app menu, as in `app-window.slint`. Every item
  is also reachable without the menu, except Settings and About.
- **Shortcuts live in the `MenuBar` element on every platform.** It is invisible outside macOS, and Slint still runs
  shortcuts of an invisible menu bar.
- **Windows 11's new right-click menu** shows only commands from apps with package identity. A plain registry command is
  under `Show more options`. Phase 7 starts with the registry, and may add a sparse package once there is a certificate.
- **macOS:** a double-clicked file arrives as `application:openURLs:`, not as an argument. Neither Slint nor winit handles
  it. winit installs its own application delegate and panics if it is replaced, so the app adds that method to winit's
  delegate class at run time ([`macos.rs`](../../crates/gui/src/macos.rs)). On a Mac, files arrived this way at
  start, while running, two at once and opened by their type. For opening by type, build the app outside the temporary
  folder: Launch Services did not know a test app that was built there.
- **macOS shell commands** are two Services of the app, neither a Finder Sync extension nor Quick Actions:
  [packaging.md](packaging.md#macos) has the reasons.
- **Windows text size.** Slint does not read it. The app does
  (`HKCU\Software\Microsoft\Accessibility\TextScaleFactor`, 100 to 225) and zooms the whole window: its scale factor is
  the screen's times the text size. It also sets the minimum window size itself, in physical pixels. The zoom enlarges
  everything, so at 150% the narrowest window is 600px on a 100% screen, and at 225% it is 900px. Open windows follow a
  change: Windows writes it to the registry and tells nobody, so the app waits for the key to change. Do not use `SLINT_SCALE_FACTOR`, which stops the window following DPI changes.
- **Linux:** the file picker comes from the desktop portal, and needs one to be installed.
- **Installer:** association, both shell commands and `tka` on `PATH` are separate choices, all off by default:
  [packaging.md, section 3](packaging.md#3-the-windows-installer).

## 17. Visual system

Every value is in [`theme.slint`](gui/ui/theme.slint). **No other file may contain a colour, a font size or a duration**,
except sizes that are part of one component's geometry.

**Colour**

| Token | Light | Dark | Use |
|---|---|---|---|
| `mat` | `#17513d` | `#14392d` | The label, the empty window |
| `mat-raised` | `#246350` | `#1f4a3b` | Quiet buttons on the mat |
| `mat-tick` | `#83a898` | `#6f9484` | Idle ruler |
| `on-mat`, `on-mat-muted` | `#f3f8f5`, `#c3d9ce` | `#f3f8f5`, `#b3ccc0` | Text on the mat |
| `signal`, `on-signal` | `#f4c63d`, `#1d1a05` | same | The main button, progress |
| `surface`, `surface-sunk` | `#fcfdfc`, `#eff3f0` | `#161c19`, `#1e2622` | Contents, headings |
| `row-hover`, `row-selected` | `#f0f4f1`, `#d5e8dd` | `#212a26`, `#234537` | Rows |
| `ink`, `ink-muted` | `#16211c`, `#52615a` | `#e7eeea`, `#a3b3ab` | Text |
| `line`, `control-border` | `#dbe3de`, `#74847b` | `#2e3933`, `#77877f` | Dividers, outlines |
| `accent-ink`, `folder` | `#14583f`, `#2f7a5d` | `#8fcfb1`, `#7fb79d` | Ticks, focus, folders |
| `danger-ink`, `warning-ink` | `#a42a1c`, `#7a4c00` | `#ff9f92`, `#f0c05a` | Problems, blocked |

The mat stays deep green in the light scheme: it is the app's face. The scheme follows the system and changes live
(phase 5 binds `Theme.dark` to `Palette.color-scheme`). There is no setting for it. The system's accent colour is not
used, because it could be anything and yellow has a meaning here.

**Type.** Atkinson Hyperlegible Next, Regular and SemiBold, bundled (SIL Open Font License 1.1, 130 KB). *Why:* it was
drawn so that `I l 1` and `O 0` cannot be confused, which is what file names need. For other scripts,
[section 7](#7-browsing-and-picking) says which font is used. The licence text ships with the app.

The font files are not quite the published ones: in those, accents float above `d f h k` and run through `t`, as in `ḋ`
and `ẗ`. [`accents.py`](../../crates/gui/scripts/accents.py) puts that right, and is run again when the font is updated.

| Use | Size | Weight |
|---|---|---|
| Empty window | 28 | 600 |
| Title | 23 | 600 |
| Sheet and page headings | 17 | 600 |
| Destination | 15 | 400, item 600 |
| Everything else | 14 | 400, buttons 600 |
| Column headings, notes | 12.5 | 400, sorted column 600 |

**Space.** 20px side margins. Rows 30px. Controls 34px, the main button 40px. Corners 4px, sheets 8px at the bottom only.
A shadow only under a sheet.

**Nothing depends on rotation or on a shadow.** The software renderer ignores `transform-rotation`, so the arrow of an
open folder is a second icon, not a turned one: `icons/caret-right-bold.svg` when closed, and
`icons/caret-down-bold.svg` (Phosphor Caret Down, bold) when open, chosen through `source`. The mockup still turns the
first one and phase 5 changes it. The sheet's shadow is decoration: the dimmed background is what sets the sheet apart.

**Icons.** Phosphor Icons (MIT), only those in use, as SVG tinted by `colorize`. A file's icon shows its broad kind: text,
picture, code, sound, video, archive, other. *Why not the system's file icons:* they need a file on disk or a call per
type, and they are slow and different everywhere.

**Motion**

| What | Time |
|---|---|
| Hover and press | 90ms |
| Rule filling between updates | 180ms |
| Sheet sliding down from the label, with the background dimming | 180ms, ease-out. Closing: 90ms |
| Travelling ticks | 1.6s for each pass |
| Opening folders, sorting, searching, changing the label's text | None |

**App icon.** A sheet of paper rising out of a yellow ruler, on the mat ([source](gui/app-icon.svg)). It says "taking
something out" without the usual zip or box.

![App icon at 128, 48, 32 and 16](gui/png/app-icon.png)

At 16px the ticks blur. [packaging.md, section 6](packaging.md#6-icons) has separate small versions with three ticks, a
macOS version with that system's standard margin, and the icons of archive files.

## 18. Settings, About and attribution

![Settings](gui/png/27-settings-light.png)

Two settings, applied at once and kept in one JSON file in the user's configuration folder. An unreadable file means
defaults, without a message.

| Setting | Choices | Default |
|---|---|---|
| `Extract to` | `The folder the archive is in`, `Ask me each time`, `Always {folder}` | The first |
| `When extraction finishes` | `Keep the window open`, `Show the files in Explorer and close` | The first |

With `Ask me each time` the destination says `You’ll be asked`, and the main button opens the folder picker and then
starts. Phase 7 adds a section with three tick boxes for the file manager, on Windows and Linux:
[packaging.md, section 5](packaging.md#5-the-switches-in-settings).

**About** has the version, the licence, Slint's attribution, and `Licences`, which opens the generated notices for all
dependencies, the font and the icons.

![About](gui/png/28-about-light.png)

**Slint's licence.** I read version 2.0 of the royalty-free licence in Slint's own repository at tag v1.19.1. Section 2
asks for one of:

- (a) the `AboutSlint` widget in an "About" screen or dialog "accessible from the top level menu of the Application"; or
- (b) the Slint attribution badge on a public web page, preferably the download page, easy to find.

**Do both.** (a) is the About sheet, opened from the three-dot menu or the macOS app menu. (b) is the badge in the
README, which is where people find the downloads, and in each release's notes. *Why both:* a three-dot button is our top
level menu, but someone could argue about it. The badge costs nothing and settles it. Use the `AboutSlint` widget as it
is: do not restyle, shrink or hide it.

The licence also forbids shipping Slint on its own, use in embedded systems, and an app that exposes Slint's API. None
apply.

## 19. Components

All in [`gui/ui/`](gui/ui/), compiling without warnings with `slint-viewer --check`, edition 1.19.

| Component | File | Data in | Callbacks |
|---|---|---|---|
| `AppWindow` | `app-window.slint` | `view`, `label`, `rows`, `current`, `ticks-on`, `query`, `sort-by`, `descending`, `archives`, `sheet` and `sheet-*`, `message-*`, `dropping`, `drop-text`, `can-drop`, `can-extract`, `has-selection`, `version` | One for each action below |
| `Label` | `label.slint` | The fields of `LabelText`, plus `narrow`, `inert`, `show-menu` | `primary`, `secondary`, `change`, `clear`, `note`, `menu` |
| `Rule` | `label.slint` | `progress` (below 0 is idle), `unknown`, `label`, `spoken` | |
| `Contents` | `contents.slint` | `rows`, `current`, `ticks-on`, `query`, `found-text`, `empty-text`, `sort-by`, `descending`, `dates`, `inert` | `find`, `sort`, `row-pressed(row, control, shift)`, `row-toggled`, `row-expanded`, `row-activated`, `key` |
| `EntryLine` | `contents.slint` | One `EntryRow` | Passed up by `Contents` |
| `ArchiveList` | `contents.slint` | `[ArchiveRow]` | `opened`, `removed` |
| `PasswordSheet` | `sheets.slint` | `heading`, `body`, `wrong`, `several` | `unlocked`, `skipped`, `dismissed` |
| `ConflictSheet` | `sheets.slint` | `heading`, `body`, `example`, `cancel` | `keep-both`, `skip`, `replace`, `dismissed` |
| `NoticeSheet` | `sheets.slint` | `heading`, `body`, `confirm`, `other`, `cancel` | `confirmed`, `other-clicked`, `dismissed` |
| `SettingsSheet`, `AboutSheet` | `sheets.slint` | Current values, `version` | `choose-folder`, `show-licences`, `dismissed` |
| `PushButton`, `IconButton`, `TextField`, `CheckRow`, `RadioRow`, `TickBox`, `FocusRing`, `Icon` | `controls.slint` | Text, state | `clicked` and similar |

**The view holds no logic.** `scenes.py` renders every state only by setting these properties, so it is also a worked
example of what Rust must supply. In Rust:

- `LabelText` comes from one pure function, `label(&WindowState) -> LabelText`. Unit test it for every row in
  [section 12](#12-every-state), without a window.
- `RowsModel` implements `slint::Model<Data = EntryRow>` over the tree, the sort, the filter and the open folders.
- One `WindowState` enum per window. A state that is not in section 12 should not be possible.
- Engine work runs on worker threads. Results reach the UI with `slint::Weak::upgrade_in_event_loop`. A 100ms timer
  polls the progress counters, only during a job.

**Still to add in phase 5.** The files show appearance and structure. These parts are described here but not in them:

- the 400ms guard on the main button, and the second, invisible `Text` for the live region
  ([section 15](#15-accessibility));
- the sheet's sliding, the row context menu, tooltips for cut names, `F6`, `F10` and the drag gesture;
- the focus and Tab order changes of [section 14](#14-keyboard-and-focus);
- the second folder arrow and binding `Theme.dark` ([section 17](#17-visual-system));
- `accessible-item-index` on rows, and saving settings.

The spike's Rust code for drops, dragging, files opened on macOS, the single instance, the row model and text size is
meant to be copied: see [the list](gui-spike.md#what-phase-5-should-copy). A window has only one winit event hook, so
drops and text size share it.

Remove the `force-focus` and `show-focus` properties, which exist only for still pictures.

**Slint details found while building it**

- Slint cuts text only at its end. This is why name and extension are separate elements.
- A property that depends on `root.width` makes a binding loop unless the layout below the window has explicit `x`, `y`,
  `width` and `height`. The files show where.
- `accessible-role` must be constant, so an element whose role changes is an `if` with a child.
- `row` is a reserved name inside a component. `EntryLine` uses `entry`.
- A `PopupWindow` cannot give its inner properties to the outside. Sheets are ordinary elements for this reason.

## 20. What the engine must provide

The numbers refer to [section 16 of cli.md](cli.md#16-what-the-engine-must-provide), which already asks for most of this. **Bold** is
new or stronger, and is what phase 5a delivers.

| Need | CLI item | For the GUI |
|---|---|---|
| Open, format, volumes, errors with a guess | 1, 8 | Same |
| Listing | 2 | Same, with the safety verdict and encrypted flag for each entry. **If it fails part-way, keep what was read and give the error too** |
| **Stop a listing and extract with the same open archive** | | Needed for `Extract all` during a long listing |
| Selection | 3 | **By entry index, up to 100,000 at once**, not only by pattern |
| **Base inside the archive** | 3 | Extract relative to a given folder path, not only a number of components |
| Placement | 4 | **Also: use the next free name if the item's name is taken, with the decision made late for forward-only formats** |
| **Placement preview** | | A function that writes nothing: these top-level names, complete or not, and this base folder, give this item name, and whether it was taken. It reads the base folder to find a free name. The same code as the sink |
| **Clash check** | 5 | Before starting, for a complete listing: how many targets exist, and the first. Reads metadata only |
| Clash callback | 5 | An answer for all. Other entries go on while it waits |
| Password provider | 6 | May wait a long time. **Only that archive waits, not other jobs** |
| Outcomes | 7 | Same, collected. Counts for skipped, blocked, failed |
| **What this job created** | 7 | A record of files and folders, and `discard` to delete exactly those. Never anything that existed before |
| **Continue after a stop** | | Run again, skipping what this job already finished |
| Progress | 9 | Same counters, read 10 times a second |
| Limits | 11 | **Say which limit was hit, with both numbers, and allow one to be lifted for a single run** |
| Cancel | 12 | Same, within a second. Also for listing |
| **Destination check** | | Can it be written, free bytes, and the volume's display name |
| **Shared budget** | | Several jobs in one process share threads and memory |
| **Shared text functions** | | Archive name without its suffix; the next free name; a clean display name |
| **Staging** | | Extract to a private folder with every sink rule and the download mark, for dragging |

`discard` belongs in the core, beside the sink, so that no front end deletes files itself.

With "next free name", a forward-only archive never needs the CLI's extra read to learn the layout. If the first top-level
name is taken, write to its next free name. If a second one appears, move that item under its original name into the
archive-named folder, whose own name is also the next free one.

## 21. What Slint can do

Checked on 29 December 2026 in Slint's source and documentation at tag v1.19.1, the newest release, and in winit 0.30.13,
which it uses. "Ran" means it ran on Windows 11, with the official `slint-viewer` 1.19.1 or in the
[spike](gui-spike.md), unless it names Linux. The Windows runs were in a disconnected session, with no cursor and no real
screen. The spike's script and its timings have run on macOS.

| Need | Finding | Status |
|---|---|---|
| Files dropped in | Slint's `DropArea` does **not** receive system drops on the winit backend, only on Qt. But `winit` reports `HoveredFile` and `DroppedFile`, and Slint passes them on through `Window::on_winit_window_event`, behind the `unstable-winit-030` feature. One event per file, no position. A zero-length timer started at the first one runs after the last | Ran on Windows and macOS: 1 and 20 files, from a program |
| Drop on Linux | winit 0.30 has it for X11. Its Wayland code has nothing, so the app does it ([section 8](#8-dragging-out)) | Ran on X11 with openbox, and on sway 1.9, Mutter 46 and KWin 5.27 without a screen: 1 and 20 files from GTK 3, GTK 4, Qt 5 and Qt 6, and from file managers. No full GNOME or KDE session was tried, nor KWin 6 |
| Dragging out on Linux | Neither Slint's winit backend nor the `drag` crate can, so the app does it ([section 8](#8-dragging-out)) | Ran on the same four, to the same programs. PCManFM on Wayland copies the files of its first drag again at each later one, whichever program they come from |
| Files dragged out | Slint: Qt backend only. The winit backend needs winit 0.31, which is in beta | Confirmed in source and in Slint issue 1967 |
| `drag` crate 2.2.0 | MIT or Apache-2.0. Windows and macOS from a winit window. Linux needs a GTK window, so it cannot be used. **The files must exist before the drag starts.** On Windows it must be started outside winit's handler, and only a cancelled result means nothing was taken ([section 8](#8-dragging-out)) | Ran on Windows and macOS without a button held |
| Virtual list | `ListView` creates only visible rows | Ran: the last of 100,000 and of 1,000,000 rows of 30px were placed correctly at 1.5x, in 0.19s including start. Scrolling 100,000 was measured in the [spike](gui-spike.md#5-scrolling-100000-rows). One inserted range above the view can move it ([section 7](#7-browsing-and-picking)) |
| Many rows, positions | Positions are 32-bit floats, exact to 2px at 30 million px | Fine to about 500,000 rows. Beyond that, check for uneven rows |
| Accessibility | AccessKit on all three. Roles for list, item, button, text field and progress. Live regions. `Tree` is in the list but "not provided yet". None for dialog or heading: the app adds them ([section 15](#15-accessibility)) | Ran: read through UI Automation and NSAccessibility. On Windows rows have no position without `accessible-item-index`. No screen reader has been run |
| Menus | `MenuBar` is native on Windows and macOS. Roles for the macOS app menu. Shortcuts work while it is hidden. Context menus | Confirmed in documentation. Compiles |
| File and folder pickers | Slint has none. `rfd` 0.18.0 (MIT) covers all three | Confirmed in its documentation |
| Several windows | One event loop serves every window and ends when the last one closes. No modal windows, so this design does not use any | Documented for `run_event_loop`. Not run |
| Light and dark | `Palette.color-scheme` follows the system | Confirmed. Both rendered |
| Reduced motion | Followed on Windows and Android only | Confirmed in source |
| Right-to-left text | Shaped correctly, and cutting it works since 1.19 | Ran: Arabic and Hebrew names |
| macOS "open file" | Neither Slint nor winit 0.30 passes it on. winit's documentation says to register your own application delegate, but 0.30.13 panics if its own is replaced. Adding the method to winit's delegate works ([section 16](#16-platforms)) | Ran on macOS, opening by type too |
| Focus behind a sheet | `inert` does not move focus out of what it disables, and menu shortcuts still run ([section 14](#14-keyboard-and-focus)) | Ran on Slint's testing backend |
| Fonts | Slint picks one for the script, by fontique. It names no language, and tells nobody when no font has a character. The app can add to the choice, behind the `unstable-fontique-012` feature ([section 7](#7-browsing-and-picking)) | Ran on macOS and Linux |
| Contrast themes | Not followed. The app reads them ([section 15](#15-accessibility)) | Drawn on macOS with `TKA_CONTRAST`. Under Wine a change of colours and of the text size is heard. Wine has no contrast themes |
| Windows text size | Neither Slint nor winit reads it. Zooming the window works ([section 16](#16-platforms)) | Ran at 1.5 |
| Display scale | The window redraws at 100, 150 and 200% when told the scale changed | Ran. A move between two real screens was not tried |
| Software renderer | Ignores `transform-rotation`. Draws the sheet's shadow | Ran: snapshots compared with FemtoVG's |
| Drawing on macOS | Slint draws from a `CADisplayLink`, not from winit's redraw request, so nothing can hook frames through that. Drawing does not depend on the app being active or the window focused. Nor does it stop when another window covers it completely, even while macOS reports it hidden ([report](gui-spike.md#is-the-window-redrawn-when-it-is-not-in-front)). Minimised and other Spaces were not tried | Ran on macOS, with both renderers |
| Taskbar or Dock progress | Not in Slint | Left out of the first version |

**Choices:** winit backend, not Qt (Qt would add a large dependency with its own licence duties, only for dragging).
Nothing in this design needs Skia. Style `fluent` everywhere, so that `ListView` and `ScrollView` look the same on every
platform.

**Renderer.** Compile in both the software renderer and FemtoVG, and choose between them in one place
(`select_backend` in the spike).

- **Windows: software.** A warm start to the first frame took 60ms against FemtoVG's 315ms, and scrolling in a
  1600 x 1000 window missed 2 frames of 9520 against 2577. These were measured in a disconnected session, not on a real
  screen ([machine, commands and spread](gui-spike.md#5-scrolling-100000-rows)).
- **Linux: software**, for its start-up time: 76ms warm against FemtoVG's 175ms. Scrolling in a 1600 x 1000 window was
  about equal, with 6 frames over 25ms against 10. Measured through Xwayland, not native Wayland, on one screen at scale 1
  ([results](gui-spike.md#linux)). High-DPI is not measured, so the one place that chooses must be able to take the
  number of physical pixels into account.
- **macOS: software by default.** A warm start took 139ms against FemtoVG's 266ms on an M5, and the target is 200ms. At
  the default window size there is about a quarter as much to draw as in a window filling the built-in screen, and even
  that window gets about 65 frames a second (FemtoVG: 120; [results](gui-spike.md#the-renderer-on-macos)).
- **macOS with a very large screen: FemtoVG**, so that software does not fall well below 60 frames a second. To start
  with, when the largest screen has more than 7 million physical pixels. This takes in a 16-inch MacBook Pro's own
  screen. macOS only for now, because on Windows FemtoVG was the one that dropped frames. An environment variable, not
  shown to users, overrides the choice, for tests and support. Phase 5 measures software at the default window size on a
  Mac, and at 4K if a screen is to hand, and may move the limit.

**Measured in phase 5** on an Apple M5 with a 3024 x 1964 screen and macOS 26.5.1, at commit 6393a9e, with
`cargo run --release -p tinker-archive-gui --example measure -- start` and the spike's `frames` test. Start took 166 to
175ms with software and 268 to 292ms with FemtoVG. At the default window size software takes about 4ms a frame and drops
none. At 1600 x 1000 it takes about 12.5ms: fast enough for 60 frames a second, not for 120. Software stays the default,
and the limit stays at 7 million pixels.

The app itself on the same machine, scrolling 100,000 rows (`cargo run --release -p tinker-archive-gui --example
measure -- scroll`, median milliseconds to draw a frame into a buffer, presenting not included):

| Window, in physical pixels | Scrolled by | Software | FemtoVG |
|---|---|---|---|
| 1440 x 1080, the default size | Three rows | 3.8 | 3.2 |
| 1440 x 1080, the default size | A page | 4.1 | 3.9 |
| 3200 x 1832 | Three rows | 13.0 | 6.7 |
| 3200 x 1832 | A page | 13.8 | 8.2 |

`unstable-winit-030` and `unstable-fontique-012` can change in a minor release, so pin `slint = "=1.19.1"` and update on purpose. When Slint moves to
winit 0.31, its own `DropArea` and `DragArea` should replace both workarounds. Keep each behind a small trait
(`FileDropSource`, `FileDragSource`) so that only one file changes.

## 22. The phase 5 spike

Do this before the rest of phase 5, in a throwaway branch. It needs no engine, so it may run beside phases 2 to 4. Test 8
can use a stand-in window, and test 4 a delay in place of staging. Record each result in the phase's PR.

It has run on Windows, tests 1, 5, 6 and 8 on Linux, and tests 1, 2, 3, 5, 6, 7 and 8 on macOS.
[The report](gui-spike.md) has each result and the hand tests still to do.

| # | Test | If it fails |
|---|---|---|
| 1 | One file, then 20 files, dropped from Explorer, Finder and an X11 file manager arrive through `on_winit_window_event`. Find how to tell when a group is complete (try one turn of the event loop) | On Windows or macOS, **stop and report**, as the plan says. On Linux, carry on without it: the picker and double-click still work |
| 2 | Windows and macOS: `drag::start_drag` from a Slint window with 3 existing files. Do the window, timers and later clicks still work during and after it? Windows runs its own loop inside the call | Ship without dragging out. Nothing else changes |
| 3 | macOS: a bundled app receives a double-clicked file, at start and while running, with `application:openURLs:` added to winit's delegate and Slint's event loop | Needed for macOS. Report it before going on |
| 4 | Dragging: press, wait 2 seconds while files are staged, then start the drag with the button still down | Use the "Drag again" path every time |
| 5 | Scroll 100,000 rows with a custom `Model`, wheel and held key. Record frame times | Report before building the list |
| 6 | Time from start to first frame, for FemtoVG and software rendering, cold and warm. Aim for under 200ms warm | Choose the faster one. This is what "instant" means here |
| 7 | NVDA and VoiceOver: rows, live region, password field, focus with a sheet open | Fix the labels, or note it as a gap |
| 8 | Second launch hands its files to the first, with 5 archives selected in Explorer | Each process works alone |
| 9 | Tab order and `inert` behave as in section 14. No focusable element behind a sheet | Fix in the components |
| 10 | Windows text size at 150%, and moving a window between 100% and 200% screens | Note it. Slint's code has no sign of reading the text size setting |

## 23. Acceptance checks

W, M and L are Windows, macOS and Linux. "Auto" can be a test without a screen.

| # | Check | On | Auto |
|---|---|---|---|
| 1 | Double-click a ZIP, press `Enter`: the files are beside the archive, and nothing else was asked | W M L | |
| 2 | `Enter` `Enter` extracts, then opens the file manager with the item selected | W M L | |
| 3 | Pressing `Enter` twice within 400ms does not cancel | W | yes |
| 4 | One top-level item lands directly. Several land in a folder named after the archive. The label said so before | W | yes |
| 5 | Extracting the same archive twice gives `name` and `name (1)` with no question. `Use that one` asks once | W | yes |
| 6 | An archive in a read-only folder, or in the temporary folder, goes to Downloads | W M L | yes |
| 7 | Drop one, then four archives. Drop a folder. Drop while a job runs | W M, L on X11 and Wayland | |
| 8 | On a Wayland compositor without drag and drop, no text mentions dropping | L | |
| 9 | A 10 GB tar.gz: the first rows within 1 second, and the window never freezes | W | |
| 10 | `Extract all` during that listing starts within 1 second, and the archive is read once | W | |
| 11 | 100,000 entries meet the targets in section 7 | W | partly |
| 12 | Select in two folders, search, select more, extract: exactly those, with the paths of section 4 | W | yes |
| 13 | A folder with some items deselected shows a dash, and extracts the right files | W | yes |
| 14 | Double-clicking a file extracts it and starts nothing | W | yes |
| 15 | Drag 1 file and 3 items to Explorer, Finder or a Linux file manager. On Windows and macOS they have the download mark | W M L | |
| 16 | With dragging turned off in a build, every other check still passes | W | |
| 17 | Clash: each answer gives the right files. `Keep both` has focus | W | yes |
| 18 | Cancel leaves no unfinished file. `Delete those files` leaves the folder as it was, including files that were there before | W M L | yes |
| 19 | Wrong password, then the right one. Encrypted names. The password is in no log, error or settings file | W | yes |
| 20 | Three archives, one with a password: the others finish while the sheet is open | W | yes |
| 21 | Every row of section 12 can be reached with a fixture, and its text is exactly as in section 13 | W | yes |
| 22 | Unsafe entries are marked before extraction, cannot be selected, and never appear on disk | W M L | yes |
| 23 | A 1000:1 archive stops with the sheet. `Delete the files` leaves nothing | W | yes |
| 24 | A full small disk: the message names it. After space is freed, `Try again` completes | W | |
| 25 | Closing during a job asks. `Stop and close` leaves no unfinished file | W | |
| 26 | `Extract here` on a small archive shows no window. On a slow one, a window that closes itself | W | |
| 27 | Five archives with `Extract to folder`: one window, five folders | W | |
| 28 | The whole of check 1, picking two files, and a password, with the keyboard only | W M L | |
| 29 | Tab order as in section 14. Nothing behind a sheet takes focus | W | |
| 30 | NVDA and VoiceOver read a row, progress at most 5 times a job, the result, and the wrong-password message | W M | |
| 31 | `contrast.py` passes | any | yes |
| 32 | With reduced motion on, nothing moves except the ruler's length | W M L | |
| 33 | Changing the system between light and dark changes an open window | W M L | |
| 34 | 400 x 300 and full screen at 100%, 150% and 200%: nothing clipped or overlapping | W M L | partly |
| 35 | Names: 255 characters, Arabic, Hebrew, Japanese, U+202E, line breaks. Extensions always visible | W M L | yes |
| 36 | Sheet buttons are in the platform's order. macOS has a full menu bar and no three-dot button | W M L | |
| 37 | About shows `AboutSlint` unchanged. The README has the badge. `Licences` includes the font and icons | W M L | |
| 38 | No engine call on the UI thread, checked with a slow fake engine: the window still moves and scrolls | W | yes |
| 39 | A damaged settings file gives defaults | W | yes |
| 40 | Another user cannot open the pipe or socket. A malformed message is ignored | W M L | yes |

## 24. Rejected

| Idea | Why not |
|---|---|
| A small window that grows when you ask to look inside | A click for something that costs nothing to show, and two layouts to build |
| Start extracting as soon as an archive is double-clicked | Fast, but wrong for everyone who wanted to look first, and untrusted files land unasked |
| Open the folder automatically at the end | Often it is already open behind the app. One `Enter` does it, and there is a setting |
| Opening files from inside the archive | Lost edits and untrusted content, see section 7 |
| Toolbar, status bar, folder pane, details pane | Each repeats something the label or list already says |
| Recent archives | A list of what someone opened is a privacy cost with little use |
| Testing an archive in the app | `tka t` does it. Few people need it. It can be a menu item later |
| Answers per file for clashes | Many decisions for a rare need. Selecting files does the same job |
| Slint's Qt backend | See section 21 |
| System notifications | Permissions, clutter, and the file manager already shows the result |

## 25. Sources

Read on 29 December 2026.

- Slint v1.19.1 source: `CHANGELOG.md`, `LICENSES/LicenseRef-Slint-Royalty-free-2.0.md`, `internal/backends/winit`,
  `internal/compiler/builtin_elements.rs`, `internal/common/enums.rs`, and `docs/astro` (drag and drop, focus, keyboard
  input, `ListView`, `AboutSlint`, `slint-viewer`). [github.com/slint-ui/slint](https://github.com/slint-ui/slint/tree/v1.19.1)
- [Slint: Drag and Drop](https://docs.slint.dev/latest/docs/slint/guide/development/drag-and-drop/),
  [Slint 1.17 release](https://slint.dev/blog/slint-1.17-released),
  [Slint issue 1967](https://github.com/slint-ui/slint/issues/1967)
- winit 0.30.13 source, and [winit pull request 4571](https://github.com/rust-windowing/winit/pull/4571)
- [drag-rs](https://github.com/crabnebula-dev/drag-rs), crate `drag` 2.2.0 source, and
  [rfd](https://github.com/PolyMeilex/rfd) 0.18.0 source
- [Microsoft: integrate a packaged app with File Explorer](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/integrate-packaged-app-with-file-explorer),
  read as a search summary only
- [Apple: Finder Sync](https://developer.apple.com/library/archive/documentation/General/Conceptual/ExtensibilityPG/Finder.html),
  read as a search summary only
- [Atkinson Hyperlegible Next](https://github.com/googlefonts/atkinson-hyperlegible-next) (OFL 1.1) and
  [Phosphor Icons](https://github.com/phosphor-icons/core) (MIT)
