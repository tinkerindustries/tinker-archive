# GUI spike: results

The ten tests of [`gui.md` section 22](gui.md#22-the-phase-5-spike). The code was in `spikes/gui/`
and was removed once the app had what was worth keeping: it is
[in the history at cf28768](https://github.com/tinkerindustries/tinker-archive/tree/cf28768069a83c48dc4f330f2f882d3eeb51e07d/spikes/gui), where its
[README](https://github.com/tinkerindustries/tinker-archive/blob/cf28768069a83c48dc4f330f2f882d3eeb51e07d/spikes/gui/README.md) says how to run each test. The commands below are run there.

[`gui.md`](gui.md) now includes these findings and is what phase 5 builds from. This report is their evidence.

**Nothing found so far stops phase 5.** These need work before or during it:

- The mockup components do not keep focus or shortcuts inside a sheet (test 9).
- Dragging out freezes the window unless it is started in one particular way (test 2).
- Rows do not tell a screen reader their position, and the facts cannot be the live region (test 7).
- The design's plan for "open file" on macOS could not work as written. Adding the method to winit's delegate does
  (test 3).
- macOS has room for only a short socket path (test 8).
- The renderer should be the software one, which does not draw the open-folder arrow as the mockup makes it. On macOS
  FemtoVG takes over on a very large screen (test 6).

Run on 29 December 2026 on Windows 11 build 26300, AMD Ryzen 7 5800X, 64 GB, RTX 4080 SUPER, with Slint 1.19.1 and
winit 0.30.13, built by Rust 1.99.1 and checked with 1.98.0. Another session then ran commit 252d213 on
[Linux](#linux): tests 1 and 8, and the timings of tests 5 and 6, with 0 failed. A third ran two commits on
[macOS](#macos): 4a9578d, then 01ade8f, on which the script had 0 failed and the frame timings finished. The spike's
program has not changed since 01ade8f.

**Read every Windows result with this in mind:** the Windows session was disconnected the whole time. There was no mouse
cursor and no real screen, and a test window could not take the keyboard. The tests drove the spike's own windows with
messages, OLE calls and Slint's testing backend. No setting on the PC was changed and nothing was installed.

## Summary

| # | Test | Result | Evidence | Consequence |
|---|---|---|---|---|
| 1 | Files dropped in | **Windows, X11, macOS: works** | 1 and then 20 files dropped onto the window by a program, not by a file manager: one group each, names and order intact | Keep the design. One turn of the event loop completes a group |
| 2 | Dragging out | **Windows: works, started outside winit's handler. macOS: starts and keeps running**, no real drag | From a Slint callback or timer: no timer ticks and no frames during the drag. From a window message, with a thread waking the loop: both carry on | Copy `dragout.rs`. Section 8's cleanup rule changes |
| 3 | macOS opens a file | **Works**, though not the planned way | winit 0.30 installs its own application delegate and panics if it is replaced. With the method added to it, files arrived at start, while running, two at once and opened by type | Copy `macos_open.rs` |
| 4 | Drag after 2 s of staging | **Windows: likely, needs hands** | The row is still pressed after 2 s. A real button held into a real drag was not possible | Keep the design and its "Drag again" path |
| 5 | Scrolling 100,000 rows | **Software: smooth at 60 Hz. FemtoVG: drops frames in a large window on Windows, holds 120 Hz on macOS** | At 1600 x 1000 on Windows, frames over 25 ms: FemtoVG 2577 of 9520, software 2. In a window filling a Mac's 3024 x 1964 screen: FemtoVG a frame every 8.3 ms, software every 15 to 16 ms | The list design holds. Sorting goes on a worker |
| 6 | Start to first frame | **Software passes 200 ms warm. FemtoVG only on Linux** | Warm, median, software and FemtoVG: Windows 60 and 315 ms, Linux 76 and 175 ms, macOS 139 and 266 ms | Software. FemtoVG on macOS with a very large screen |
| 7 | Screen readers | **Windows, macOS: mostly works.** No screen reader was run | Read through UI Automation and NSAccessibility: rows, list, progress and password are right. On Windows rows have no position | Add `accessible-item-index`. Separate live text |
| 8 | Second launch | **Windows, Linux, macOS: works**, after a fix for macOS | Five launches at once hand over and arrive as one group. Only this user can open the pipe or socket | Copy `single*.rs` |
| 9 | Tab order and `inert` | **Fails with the mockup components.** Fixes work | Focus stays behind every sheet, keys and shortcuts act through it, column headings cannot be reached | Fix the components as listed below |
| 10 | Text size and screen scale | **Scale: works. Text size: Slint ignores it, a zoom works** | Redrawn correctly at 100, 150 and 200%. At a 1.5 zoom, clicks and the minimum size are right | Copy `textscale.rs` |

## 1. Files dropped in

`drop --selftest` starts a second process that does what Explorer does: `DoDragDrop` with the shell's own data object,
dropped on the window under the (virtual) cursor. 1 file arrived as one group after 368 ms and 20 files after 383 ms,
both including the start of the second process. Names with `ü` and Hebrew letters arrived intact, in order.

**Grouping:** winit sends one `DroppedFile` per file, all from one native call. A zero-length timer started at the first
one fires after the last one. The same holds for `HoveredFile`.

On [Linux](#linux) a second X11 client speaking XDND did the same.

**Not proven:** the file managers' own drag loops and hit testing (hand tests 1 and 8), and anything on macOS, where the
script calls winit's drop methods with a private pasteboard.

A window has **one** winit event hook. `dropin.rs` and `textscale.rs` each take it, so phase 5 needs one hook that
serves both.

## 2 and 4. Dragging out

`drag::start_drag` runs OLE's message loop and returns only when the drag is over. Slint code runs inside winit's event
handler, and winit holds back events while a handler runs. Measured over a drag held for 1.5 s, with a 50 ms timer and
an animation running:

| Drag started from | Timer ticks | Frames |
|---|---|---|
| A Slint callback or timer | 0 | 0 |
| A window message to our own window, nothing else waking the loop | 0 | 1 |
| The same, with a thread posting to the event loop every 30 ms | 25 | 50 |

After every variant, timers and frames resumed. `dragout.rs` does the third:

1. `SetWindowSubclass` and a posted message start the drag outside winit's handler.
2. A thread wakes the event loop every 30 ms until the drag ends.
3. OLE eats the button release, so one is posted afterwards. Without it the row stays pressed.

Two facts change section 8:

- **"Dropped" does not mean taken.** A window that refuses the drop still gets `DRAGDROP_S_DROP`, with effect 0, and
  `drag` reports that as `Dropped`. Only `Cancelled` reliably means nothing was taken.
- **An error does not mean not taken.** `drag` asks for the cursor after `DoDragDrop` and returns an error without
  calling back if that fails, as it did in the disconnected session.

The gesture (press, move 8 px) and the arrival of the files on a drop target passed with posted messages. **Not
proven:** a drag with a real button held, after real staging (hand test 2). The download mark on dragged files was not
part of this spike.

On macOS, `drag::start_drag` returned at once, and in the 1.5 s the session was open there were 29 timer ticks, 14
posted events and 171 frames (29, 15 and 175 at 01ade8f). No detour is needed there.

No button was held, so the session was still open when the checks were done, and at 4a9578d the test then never
exited. The cause, from the code: winit quits with `[NSApp stop:]`, which AppKit acts on only when its own run loop has
control again, and the drag's tracking holds it until the mouse is released. So an app told to quit during a drag quits
when the drag ends. With a held button that is a short wait. A session that starts after the button has already gone up
waits for the next mouse event, and on a Mac nobody is touching, none comes. The app keeps drawing meanwhile. 01ade8f
confirmed it: `quit during a drag session: had not taken effect after 5 s; ending the process`.

## 3. macOS: files opened from Finder

gui.md says to register our own application delegate, as winit's documentation suggests. In winit 0.30.13 that is not
possible: it sets its delegate when the event loop is created, and `ApplicationDelegate::get` panics with "tried to get
a delegate that was not the one Winit has registered".

`macos_open.rs` instead adds `application:openURLs:` to winit's delegate class at run time, then sets the delegate again
so that AppKit notices. `scripts/run-macos.sh` builds a `.app` bundle and checks a file at start, one while running, two
at once and one opened by its type. All four passed on macOS 26.

At 4a9578d opening by type failed with Launch Services error -10814: no application claimed the test's own extension.
That bundle was built under `$TMPDIR`. Built in the home folder, at 01ade8f, it passed, so the temporary folder was the
cause.

## 5. Scrolling 100,000 rows

`frames --runs 20`, one renderer and size at a time. Each run is a new process with a 100,000-row custom `Model`, all
folders open, and 120 frames each of: a wheel scrolling 3 rows a frame, a fling of 100 rows a frame, `Down` held and
`PageDown` held. CPU busy from other sessions' builds: 29 to 47%, as recorded before and after each size.

Two times are taken. **Frame to frame** shows dropped frames: at 60 Hz a gap over 25 ms is one. **Work** is from the
input to the end of drawing. FemtoVG's work time sits near one refresh even when almost nothing changes, so it probably
includes waiting for the display: do not read it as CPU cost.

720 x 540, milliseconds, median of 20 runs (lowest):

| Scenario | FemtoVG, frame to frame | FemtoVG, work | Software, frame to frame | Software, work |
|---|---|---|---|---|
| Wheel | 16.6 (16.5) | 14.3 (8.6) | 16.3 (16.2) | 2.3 (1.8) |
| Fling | 16.7 (16.5) | 15.5 (15.0) | 16.3 (16.2) | 3.2 (2.7) |
| Held `Down` | 16.7 (16.6) | 14.9 (12.9) | 16.3 (16.3) | 2.4 (2.0) |
| Held `PageDown` | 16.8 (16.5) | 15.6 (15.2) | 16.3 (16.2) | 3.2 (2.6) |
| Frames over 25 ms, all runs | 128 of 9520 | | 37 of 9520 | |

1600 x 1000:

| Scenario | FemtoVG, frame to frame | FemtoVG, work | Software, frame to frame | Software, work |
|---|---|---|---|---|
| Wheel | 16.6 (16.6) | 14.0 (8.3) | 16.3 (16.2) | 4.1 (3.3) |
| Fling | 33.8 (29.8) | 32.0 (28.1) | 16.3 (16.2) | 6.6 (5.6) |
| Held `Down` | 16.6 (16.5) | 14.4 (11.7) | 16.3 (16.2) | 4.3 (3.6) |
| Held `PageDown` | 20.2 (19.4) | 18.5 (17.9) | 16.3 (16.2) | 5.2 (4.5) |
| Frames over 25 ms, all runs | 2577 of 9520 | | 2 of 9520 | |

3200 x 2000, the size of that window on a 200% screen, 10 runs. CPU busy: software 68% before and 48% after, FemtoVG
41% and 19%.

| Scenario | FemtoVG, frame to frame | FemtoVG, work | Software, frame to frame | Software, work |
|---|---|---|---|---|
| Wheel | 16.6 (16.5) | 13.0 (10.7) | 16.3 (16.2) | 10.4 (9.0) |
| Fling | 83.7 (80.8) | 79.5 (76.8) | 19.9 (19.1) | 16.1 (15.3) |
| Held `Down` | 16.6 (16.5) | 13.3 (11.6) | 16.3 (16.2) | 8.3 (7.1) |
| Held `PageDown` | 24.7 (21.9) | 21.7 (19.9) | 16.3 (16.2) | 10.6 (9.4) |
| Frames over 25 ms, all runs | 1816 of 4760 | | 366 of 4760 | |

The other limits of section 7, input to the next frame, at 720 x 540. The sort and search ran on the UI thread here.

| Action | FemtoVG, median (lowest) | Software, median (lowest) | Limit |
|---|---|---|---|
| Close, open a folder | 2 (1), 18 (17) | 15 (14), 15 (14) | 50 |
| Sort by size | 34 (31) | 25 (19) | 200 |
| Sort by name | 116 (92) | 121 (90) | 200 |
| Each typed letter | 27 to 28 (22 to 25) | 16 to 19 (11 to 13) | 100 |

Building the 100,000 entries took 44 ms and sorting and opening them all about 100 ms. All are within the limits, but
sorting by name takes over 100 ms of the UI thread, so it goes to a worker as section 7 says. `tree.rs` sorts
everything once and then filters that order, so a typed letter does no sorting.

**Not proven:** these frames were presented to a disconnected session, not to a screen, at 60 Hz. The GPU's path to a
real monitor is different, so FemtoVG may do better there. Run `frames` again unlocked. Input came through
`dispatch_event`, not the system's queue.

### Frame times on macOS

At 4a9578d every run timed out, at both sizes, by hand too. The test waited for winit to report a redraw request. On
macOS 14 and later Slint 1.19.1 draws from a `CADisplayLink` (`frame_throttle/apple_display_link.rs`), which calls
Slint's own drawing and asks winit for nothing. The one request AppKit makes when a window is first shown is why
`startup` still got its frame. Neither the size nor being behind other windows was the cause, and the drag-out test's
hang is a different thing: it counts frames from the renderer and counted 171.

The test now notices a frame as the renderer draws it (`--probe` does the same elsewhere), makes itself the active app
and counts frames later than 1.5 refreshes of the screen. At 01ade8f it finished with no time-outs:
`frames --runs 20 --size 1600x1000` on the Mac [below](#macos), a window of 3024 x 1832 physical pixels on a 120 Hz
screen, where a refresh is 8.3 ms. **The Mac was not quiet:** its load was 4.4 to 32 during the runs. Median
milliseconds:

| Scenario | FemtoVG, frame to frame | FemtoVG, work | Software, frame to frame | Software, work |
|---|---|---|---|---|
| Wheel | 8.34 | 0.93 | 15.01 | 13.51 |
| Fling | 8.33 | 2.46 | 15.27 | 13.87 |
| Held `Down` | 8.32 | 0.92 | 14.66 | 13.47 |
| Held `PageDown` | 8.33 | 1.84 | 15.96 | 13.77 |
| Frames over 25 ms, all runs | 0 of 9520 | | 75 of 9520 | |
| Frames over 1.5 refreshes (12.5 ms) | 10 of 9520 | | 8013 of 9520 | |

| Input to the next frame | FemtoVG | Software | Limit |
|---|---|---|---|
| Close a folder | 6.4 | 16.0 | 50 |
| Open a folder | 6.6 | 20.3 | 50 |
| Sort by size | 10.3 | 24.5 | 200 |
| Sort by name | 41.3 | 57.6 | 200 |
| Each typed letter | 7.9 to 15.7 | 23.9 to 24.5 | 100 |
| Clear the search | 7.2 | 23.7 | none set |

All are within the limits of section 7. FemtoVG held 120 Hz in spite of the load. Software draws about 63 to 68 frames a
second in a window that size, so there it does not meet section 7's "no dropped frames" on a 120 Hz screen.

### Is the window redrawn when it is not in front?

This matters for progress during an extraction. **Yes.** A changed property makes Slint unpause the window's display
link, which draws at the next tick. Nothing on that path asks whether the app is active or the window has the focus, so
the failure above cannot happen to the app, which does not wait to be told to draw.

The `behind` test measured it at 01ade8f, on the Mac [below](#macos), with both renderers. A window changes something 10
times a second and counts the changes drawn in 2 s, while another program's window covers it:

| Arrangement | Changes drawn |
|---|---|
| Half covered, not focused | 19 or 20 of 20 |
| Fully covered, reported hidden | All of them: FemtoVG 20 of 20, software 19 of 19 |
| Uncovered again | All of them |

So a covered window goes on being drawn, **even while macOS reports it as hidden**. Slint 1.19.1 holds a frame back only
if the renderer says it could not present it (`winitwindowadapter.rs`), and neither of these did. Do not count on a
covered window costing nothing.

**Not tried:** a minimised window, one on another Space, a sleeping display, and whether macOS slows a hidden app's work
over a long job (App Nap).

## 6. Start to first frame

`startup --runs 25`, from before the process is spawned until the parent reads that the first frame was presented. The
window is the mockup's archive view, 720 x 540. The program is the whole spike, 20.3 MB. CPU busy from other sessions'
builds: 46% before, 31% after. Milliseconds:

| Renderer | Launch | Median | Lowest | Highest | From `main`, median |
|---|---|---|---|---|---|
| Software | Warm | 60 | 57 | 63 | 48 |
| Software | New copy | 306 | 294 | 803 | 52 |
| FemtoVG | Warm | 315 | 289 | 1737 | 303 |
| FemtoVG | New copy | 584 | 518 | 929 | 292 |

"New copy" is a program file that has just been written, as after an update: the extra quarter second is spent before
`main`, presumably on the virus scan. Neither is a cold start after a reboot, which was not measured. An earlier run
with the CPU at 100% gave warm medians of 151 ms (software) and 704 ms (FemtoVG).

**Recommendation for Windows: software.** It starts five times as fast, and it scrolled better at all three sizes
(test 5). FemtoVG's time is spent inside the process, after `main`.

**Linux: software too**, for its start-up time. Scrolling was about equal ([Linux](#linux)). That was one screen at scale
1, so keep the choice in one place, where it can depend on the number of physical pixels.

**macOS: software by default, FemtoVG on a very large screen** ([below](#the-renderer-on-macos)). Keep both renderers
compiled in.

The software renderer draws the mockups almost the same (`snap` at 720 x 540), with one difference that matters:
**the arrow of an open folder stays closed.** It is turned with `transform-rotation`, which the software renderer
ignores. Use a second icon, `caret-down-bold.svg`. Small text is also spaced slightly less evenly.

It does draw the sheet's drop shadow. An earlier version of this report said it did not. That came from comparing the
pictures by eye, and was wrong: in both snapshots the pixels below the sheet darken and fade alike.

Tests 1, 2, 7 and 10 ran with FemtoVG only, and nothing on Windows was measured on a high-DPI screen or a real monitor.

**macOS**, 4a9578d, `startup --runs 25`, on the Mac [below](#macos): 1512 x 982 points at scale 2 (3024 x 1964), 120 Hz,
on AC power, unlocked, nobody touching it. Every launch drew a frame. Milliseconds:

| Renderer | Launch | Median | Lowest | Highest | From `main`, median |
|---|---|---|---|---|---|
| Software | Warm | 139 | 108 | 151 | 135 |
| Software | New copy | 674 | 624 | 1208 | 153 |
| FemtoVG | Warm | 266 | 232 | 297 | 263 |
| FemtoVG | New copy | 806 | 773 | 915 | 282 |

### The renderer on macOS

**Software is the default.** The reasons:

- It starts in 139 ms warm against FemtoVG's 266, and the target is under 200.
- At the default window size it has about a quarter of the pixels of the [frame timings](#frame-times-on-macos) to draw:
  1440 x 1080 against 3024 x 1832.
- With the window filling the built-in screen it still gives about 65 frames a second.

**FemtoVG is used when the screen is so large that software would fall well below 60.** To start with: when the largest
screen has more than 7 million physical pixels, counting points times scale, which is what gets drawn. The one place
that chooses does this, on macOS only for now, because on Windows it was FemtoVG that dropped frames. An environment
variable, not shown to users, overrides the choice, for tests and support. That place runs before there is an event
loop, and winit lists screens only from a running one, so it has to ask macOS itself (`NSScreen`).

What this accepts, and what is open:

- A window filling the built-in screen drops frames against its 120 Hz.
- A 16-inch MacBook Pro's own screen, 3456 x 2234, is 7.7 million pixels. It gets FemtoVG, and with it a start that is
  likely to be over 200 ms.
- Frames at the default window size were not measured on the Mac.

Phase 5 measures software at the default window size on the Mac, and at 4K if a screen is to hand, and may move the
limit.

## 7. Screen readers

`a11y` shows the mockup window in one process and reads it from another through UI Automation, as Narrator and NVDA do.
NVDA is not installed and Narrator was not turned on, so **nothing here says what is spoken**.

Right as they are:

- Rows are list items that read as the design's sentence, with selected and expanded states. The list is named.
- Expand on a folder and Invoke on the main button reach the app.
- Progress is a progress bar named after the archive, with the value `36 percent`.
- The password field says it is one. Its value and text read as dots, one per character, never the password.
- The sheet is a group named by its heading. The wrong-password message is assertive and raises an event when it
  appears.

To fix:

- **Rows report no position** (`0 of 8`). With `accessible-item-index` set they report `1 of 3` and so on, checked on a
  separate list.
- **The facts raise an event on every change** (5 changes, 5 events), and they change 10 times a second during a job.
  The visible facts must not be the live region. A second `Text` with `opacity: 0` and `height: 1px` is announced, and
  so is one 0 px wide inside a clip. `visible: false` is **not**.
- With a sheet open, 11 rows and controls behind it are still listed as enabled. The design already records this gap.

Keyboard focus as a reader sees it was **not** tested: the window could not take the keyboard from a disconnected
session. Focus itself is test 9. macOS is checked by the script, and VoiceOver by hand test 5.

## 8. Second launch

`second --selftest` runs real processes against each other:

- Five launches with nothing running: one stays, four hand over and exit, and all five files arrive as one group.
- Launches 250 ms apart join, those 700 ms apart do not, and different commands stay apart.
- Six kinds of malformed message get no answer, and a message not followed by `COMMIT` is not acted on.
- With a frozen first instance, a launch carries on alone after 500 ms. After the first instance is killed, the next
  takes over.
- The pipe's owner and only DACL entry are the user's own SID.

The protocol needs two steps: the newcomer sends, the running instance answers `ACK`, the newcomer sends `COMMIT` and
exits. With one step, a newcomer that gave up after 500 ms could still have its files opened a second time.

On [Linux](#linux) all 15 checks of the Unix socket form passed.

On [macOS](#macos) 11 checks failed, all with `path must be shorter than SUN_LEN`. A socket's path there may be 103
bytes, and the per-user temporary folder takes 49. A folder named `tinker-archive-spike-<uid>` and a test's long name
did not fit. The app's own names would have fit, at about 87 bytes, with nothing to make sure of it. Now:

- the folder is `tkas-<uid>` (`tka-<uid>` in phase 5) and the files are 8 hex digits of a hash of the name;
- on macOS the folder above comes from `confstr`, not `$TMPDIR`, so that launches given different variables still find
  each other;
- the longest path is 79 bytes of 104, which a unit test checks on every platform;
- if the socket cannot be made, the app says why and opens its own window with its files. The spike's window used to
  drop them.

At 01ade8f every check passed on macOS, among them four of five launches handing over, a launch during exit, taking
over from a killed instance, and going alone after 504 ms with a frozen one. The folder is `tkas-501`, mode 700.

**Not proven:** an attempt by another user (only the DACL and the folder's mode were read back), Explorer starting five
processes through a file verb (that needs registered verbs, phase 7), and coming to the front (hand test 3).

**Found by the Linux run:** the test left its `.lock` and `.sock` files in the folder the app would use. The spike now
has a folder of its own and removes what it made. The app's files stay behind in the same way, so phase 5 has to cope
with them at start: see [gui.md section 6](gui.md#6-shell-menu-commands).

## 9. Tab order and `inert`

Run on Slint's testing backend against the mockup components, with all six sheets. What fails, and what fixes it:

| Finding | Fix |
|---|---|
| Focus does not move into any sheet. The arrow keys and `Space` still reach the list | The sheet takes focus in `init`: the password field, or the first button |
| `Ctrl+Shift+E` and `Ctrl+D` act behind every sheet | The menu items' `enabled` includes "no sheet is open" |
| Each sheet has an extra, unnamed tab stop, its `FocusScope` | `focus-on-tab-navigation: false` on it |
| "Conflict during a job" lets Tab reach the menu button | `Label` is `inert` whenever a sheet is open, apart from `Cancel` |
| Focus is nowhere after a sheet closes | Remember the area when it opens, and focus it on close |
| Column headings are never focused | `HeaderCell` needs a `FocusScope` |
| `Clear` comes before the menu button | Declare the menu button first and place it with `x` |
| `AppWindow` cannot call `Contents.focus-find` or `reveal`: it is inside an `if` | A property that `Contents` watches with `changed` |
| `list-key` returns `EventResult`, which Slint does not export to Rust | Return `bool` and translate in Slint |
| The list's key handler also receives `Ctrl` on its own | Ignore modifier keys before type-ahead |

The fixes for focus in sheets, shortcuts, the extra stop, giving focus back, the order and `changed` were tried in the
spike's `ProbeWindow` (in `ui/spike.slint`) and work there. The others are small and were not tried. The mockup files
were not changed. Shift+Tab, Tab staying inside five of the sheets, and the list being one
stop already work.

The same test found that **rows inserted above the view can make it jump.** When one inserted range is longer than the
number of rows above the view, Slint 1.19.1 does not keep the top row where it is. Section 3 needs that during a long
listing. Reporting the range one row at a time works (`tree.rs`). Pressing and moving on a row does not scroll the list.

## 10. Text size and screen scale

The window was sent `WM_DPICHANGED`, which is what Windows sends when a window moves to a screen with another scale. At
200, 100, 150 and 100% it redrew at that scale with the same logical size and layout. **Not proven:** a move between two
real screens.

Slint 1.19.1 and winit 0.30.13 never read the Windows text size. `SLINT_SCALE_FACTOR` is not a way out: it replaces the
screen's scale and stops the window following DPI changes. `textscale.rs` reads the setting and zooms the whole window
by it. At 1.5 everything grew together, a click landed on its button, and the zoom survived a move to 200%. It must also
set the minimum window size itself, or the window can be dragged down to two thirds of it.

The zoom enlarges everything, not only text. At 150% the narrowest window is 600 px wide on a 100% screen, and at 225%
it is 900 px. The setting is read once: a change while the app runs was not handled.

## What phase 5 should copy

All paths were under `spikes/gui/`, as at the commit above.

| What | From | Note |
|---|---|---|
| Drops, grouped | `src/dropin.rs` | Share the window's one winit hook |
| Dragging out | `src/dragout.rs` | |
| Files opened on macOS | `src/macos_open.rs` | |
| One instance | `src/single.rs`, `src/single_windows.rs`, `src/single_unix.rs` | |
| The row model | `src/tree.rs` (`RowsModel`) | One sort of everything, search as one pass. Sorting belongs on a worker |
| Text size | `src/textscale.rs` | |
| Renderer snapshots | `src/t6_snap.rs` | To check the renderers against each other |
| Focus in sheets | `ProbeWindow` and `ProbeButton` in `ui/spike.slint` | Recipes, to apply to the mockup components |
| A tab order test | `src/t9_focus.rs` | For acceptance check 29 |
| Backend choice | `select_backend` in `src/lib.rs` | The one place that chooses. `software`; phase 5 adds the [macOS rule](#the-renderer-on-macos) |

## Changes made to gui.md

| Section | Change |
|---|---|
| 6, Second launch | Add the `ACK` and `COMMIT` steps. The pipe name carries the user, the Windows session and whether it is elevated, so an elevated instance takes no orders from ordinary programs. The newcomer checks the pipe's owner and passes on the right to come to the front. Grouping restarts with each request, up to 2 s |
| 8, Dragging out | Start outside winit's handler, keep the loop awake, post the release. Keep the staging folder unless the drag was `Cancelled`. Ignore drops of the app's own staged files, by path |
| 14, Keyboard | The fixes of test 9 |
| 15, Accessibility | Rows carry `accessible-item-index`. The facts are not a live region. A separate, fully transparent text is |
| 16 or 17 | Text size zooms the window, and is read at start |
| 19, Components | Phase 5 also adds a focus stop on headings, `changed` properties for focus and reveal, `bool` from `list-key`, and binds `Theme.dark` to the system scheme |
| 21, What Slint can do | macOS "open file": winit's delegate cannot be replaced. Text size is not read. A long insert above a `ListView`'s view moves it |
| 17, Visual system | Nothing depends on rotation or a shadow. The open folder has its own arrow, `caret-down-bold.svg` |
| 6, Second launch | From the Linux run: the socket and lock files stay behind, and every start copes with them |
| 6, Second launch | From the Mac run: a short socket path, from `confstr`, and the files are kept if it cannot be made |
| 8, 15, 16, 21 | From the Mac run: what has now run there |
| 21 | From the Mac timings: start-up there, and how Slint draws, which is not through winit's redraw request |
| 21, Choices | Both renderers, chosen in one place: software, and FemtoVG on macOS with a very large screen |
| 8, 16, 21, 22 | From the second Mac run: quitting during a drag, opening by type, drawing while covered, frame times |
| 7, Browsing | Rows added above the view are reported one at a time (test 9) |
| 7, Targets | "No frame over 16ms" cannot be met frame to frame at 60 Hz, where a frame is 16.7ms. Say "no dropped frames" |
| 22, test 3 | "With `application:openURLs:` added to winit's delegate", not "with our own application delegate". The same in [`PLAN.md`](../PLAN.md) phase 5 |

## Hand tests

Build once with `cargo build --release` in `spikes/gui`. Run in an unlocked session.

**Windows** (`target\release\gui-spike.exe`)

1. `gui-spike.exe drop`. From Explorer drag one file, then 20 selected files, onto the window, then close it. It should
   print one group of 1 and one group of 20.
2. `gui-spike.exe dragout`. Press a row, hold still for 3 seconds, drag to the desktop and release. The file appears and
   the run prints `PASS drag by hand`. Click a row: it reacts. Drag again: it starts at once. Close the window.
3. `gui-spike.exe second window`. Cover the window with Explorer, then drag any file onto `gui-spike.exe` there. The
   window should come to the front and list the file.
4. Optional, Narrator: `gui-spike.exe a11y --hold`, then `Win+Ctrl+Enter`. Over half a minute you should hear the facts
   change, a password field, and the wrong-password message.

No hands needed, but worth running unlocked: `dragout --auto` (checks what `drag` returns), `a11y` (checks focus) and
`frames` (real refresh rate).

**macOS**, after `scripts/run-macos.sh`

5. `gui-spike a11y --hold` with VoiceOver on (`Cmd+F5`): as test 4.
6. `gui-spike drop`: drag one file, then several, from Finder.
7. `gui-spike dragout`: as test 2, to the desktop.

**Linux**, after `scripts/run-linux.sh`

8. `env -u WAYLAND_DISPLAY gui-spike drop`: drag one file, then several, from the file manager.

## Linux

Commit 252d213, run by another session, which reported these results. Ubuntu 26.04.1, i7-13700H (20 threads), Intel Iris
Xe (Mesa), one 1920 x 1200 screen at scale 1.0 and 60 Hz, unlocked. A GNOME Wayland session with the app on Xwayland.
Rust 1.99.1. Another process used about one core. The program is 35.7 MB.

**Test 1, X11: pass.** 1 file arrived as one group after 132 ms, 20 files as one group after 119 ms, with order and
non-ASCII names intact. The source was a second X11 client speaking XDND 5.

**Test 8, Unix socket: all 15 checks pass.** Among them: five launches with nothing running, joining and separating by
time, different commands apart, malformed messages, a sender gone before `COMMIT`, folder mode 700, a launch during
exit, taking over from a killed instance, and going alone after 501 ms with a frozen one.

**Start to first frame**, `startup`, 15 runs, milliseconds, median (lowest to highest):

| Renderer | Warm | New copy |
|---|---|---|
| Software | 76 (61 to 113) | 92 (67 to 105) |
| FemtoVG | 175 (139 to 213) | 170 (141 to 225) |

**Scrolling 100,000 rows**, `frames`, 5 runs, 1600 x 1000. Work per frame in milliseconds, median and 99th percentile:

| Scenario | Software, median | FemtoVG, median | Software, 99th | FemtoVG, 99th |
|---|---|---|---|---|
| Wheel | 7.16 | 5.36 | 10.11 | 8.70 |
| Fling | 7.71 | 7.68 | 13.04 | 17.50 |
| Held `Down` | 6.94 | 5.13 | 9.64 | 7.69 |
| Held `PageDown` | 7.79 | 7.73 | 10.59 | 11.19 |

Frames over 25 ms in all runs: software 6, FemtoVG 10. Sorting by name took 74 ms with software and 76 ms with FemtoVG.

**Not proven:** anything at a scale above 1, or on native Wayland. The software renderer's median from frame to frame,
16.0 to 16.1 ms, is shorter than the 16.68 ms refresh, so it may not be locked to it, and nobody looked for tearing.
FemtoVG's 0.15 ms for opening a folder looks like an artefact of the measurement.

## macOS

Run by another session, which reported these results, on macOS 26.5.1, Apple M5, with a 1512 x 982 point screen at scale
2 and 120 Hz. First `scripts/run-macos.sh` at 4a9578d (Rust 1.98.0, screen unlocked and lid open, but idle for 30
minutes). Then at 01ade8f, built in the home folder: the script exited 0 with 0 `FAIL` and 3 `NEEDS HANDS`.

| Test | 4a9578d | 01ade8f |
|---|---|---|
| 1, drops | Pass: 1 file and 20 files each as one group, after 53 and 57 ms, non-ASCII names intact | Pass |
| 2 and 4, dragging out | The automatic checks passed. The test then hung | Pass: 29 timer ticks, 15 events and 175 frames during the session. [Quitting waits for the drag](#2-and-4-dragging-out) |
| 3, open file | Pass, except opening by file type | Pass, [by type too](#3-macos-files-opened-from-finder) |
| 7, accessibility | Pass: all 8 rows read as the design's sentence, the list is named, progress has its value, the password field is secure, the sheet has its heading, and no rows behind the sheet are listed | Pass |
| 8, second launch | 11 failures: the socket path was too long | [All pass](#8-second-launch) |
| Drawing while not in front | Not written yet | [Drawn, even when fully covered](#is-the-window-redrawn-when-it-is-not-in-front) |

The script exited 0 in spite of 14 failed lines. It now exits 1 if anything failed, as the Linux one does.

Timings: [start-up](#6-start-to-first-frame) at 4a9578d and [frames](#frame-times-on-macos) at 01ade8f. At 4a9578d,
building the 100,000 entries took about 13 ms, and sorting and opening them 32 to 38 ms.

## Running on macOS and Linux

On the branch of this spike:

    spikes/gui/scripts/run-macos.sh
    spikes/gui/scripts/run-linux.sh

The macOS script covers tests 1, 2, 3, 7 and 8, and `behind` ([above](#is-the-window-redrawn-when-it-is-not-in-front)).
The Linux script covers tests 1 and 8, and needs `pkg-config` and
`libfontconfig-dev`. Each check prints `PASS`, `FAIL` or `NEEDS HANDS`.

Build somewhere under the home folder: from a temporary folder, opening by file type fails.
Neither script measures the renderers. For that, after a script has built the program, run in `spikes/gui`, on an
unlocked screen that is awake (on macOS, `caffeinate -du` in front of each command sees to that):

    ./target/release/gui-spike startup --runs 25
    ./target/release/gui-spike frames --runs 20 --size 1600x1000

On the Mac above, that size gives a window of 3024 x 1832 pixels, the most one can have there.
