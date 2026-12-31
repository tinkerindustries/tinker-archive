# Plan

## Goal
The fastest practical extractor for ZIP, tar, gzip, 7z and RAR, as a CLI and a desktop app on Windows, macOS and Linux.
Extract only. MIT licensed, except the RAR component (`crates/unrar`), which has UnRAR's licence.

Not in scope: creating or editing archives. Later candidates: xz, zstd, bzip2, then rarer formats (ISO, CAB, DMG)
through an optional external 7-Zip library.

## Layout
    crates/core      tinker-archive-core: detection, types, safety, sink, scheduling, format backends
    crates/unrar     tinker-archive-unrar: the official UnRAR source and a read-only wrapper; not MIT
    crates/cli       tinker-archive-cli: the `tka` binary
    crates/gui       tinker-archive-gui: the desktop app (phase 5)
    crates/accesskit_winit     what a screen reader is told, in place of the crate that Slint uses; Apache-2.0
    crates/smithay-clipboard   the clipboard and dragging on Wayland, in place of the crate that Slint uses
    crates/testkit   fixtures and hostile-archive builders, never shipped
    crates/bench     benchmark harness, never shipped (phase 6)

Backends live in `crates/core/src/formats/{tar,gzip,zip,sevenz,rar}.rs` (or a directory of the same name). Phase 1 creates
and registers a stub for each, so phases 2 to 4 touch different files.

## Core contract
Phase 1 may refine the names, but must keep these properties:

- **Detection** is by content (magic bytes), with the extension only as a tie-breaker. `.tar.gz` is one archive, not two.
- **Backend** opens a source and returns an **Archive**, which can:
  - list entries by streaming them to a callback, since listing a tar.gz means reading all of it;
  - extract a selection into a sink, using a job context. Selection and removal of leading folders apply before the
    sink;
  - test a selection: the same decoding with no output;
  - write a selection to one writer, in archive order.
- **Entry**: raw path bytes and decoded path, kind (file, dir, symlink, hardlink), sizes when known, mtime, unix mode,
  encrypted flag. Listing can ask whether the sink would refuse the entry; both use the same check.
- **Job context**: thread count, memory budget, cancellation, password provider, and progress. Progress is atomic counters
  the front end polls, not a callback per file.
- **Sink**: the only code that creates files. It applies the safety rules, overwrite policy, metadata and the writer
  pool. A conflict can go to a callback, which holds up only that entry. For tar and gzip it decides late whether the
  output needs a folder named after the archive, since that is only known at the end (`docs/design/cli.md`, section 4).
- **Errors** are typed. A front end must be able to tell wrong password, corrupt data, unsupported method, unsafe entry,
  limit exceeded, I/O error and cancelled apart, and whether the error ended one entry or the archive. One bad entry
  does not hide the results of the others.

## Safety rules (enforced in the sink, tested in phase 1, relied on by every phase)
1. No output outside the destination: reject absolute paths, `..`, drive letters, UNC and device paths.
2. On Windows also reject alternate data streams (`:`), reserved names (`CON`, `NUL`, ...), trailing dots or spaces, and
   characters Windows does not allow in a name (`<`, `>`, `"`, `|`, `?`, `*` and control characters).
3. Never write through a link the archive created. Links are made last; a target that leaves the destination is rejected.
4. Enforce limits on actual output, not declared sizes: total bytes, entry count, and compression ratio. Configurable.
   Defaults: ratio 1000 once an archive has produced 1 GB, 5,000,000 entries, no limit on total bytes.
5. Two entries that land on the same path (including by case folding) follow the overwrite policy, never race.
6. Strip setuid, setgid and sticky bits. Do not restore ownership.
7. Carry the download mark across: `Zone.Identifier` on Windows, `com.apple.quarantine` on macOS.
8. A failed or cancelled entry leaves no partial file behind.

## Performance rules
- Independent work runs in parallel: ZIP entries and 7z blocks. Not RAR files: UnRAR decodes one at a time in a process
  (`docs/rar.md`).
- Sequential streams are pipelined: one decoder feeds many writers through bounded, recycled buffers.
- Small files are batched per worker. Creating and closing files is the bottleneck there, especially on Windows.
- Memory is bounded by the budget, never by archive size.
- Directories are created once and cached.

## Validation
There is no CI, by choice: do not add GitHub Actions workflows. The author of a PR runs the checks in `CLAUDE.md` on
Windows. The coordinator then has the same commit checked on the Mac (`shiny`) and the Linux machine
(`shade-XPS-15-9530`), and merges only when all three pass. Results go in a comment on the PR.

## Phases

| # | Phase | Depends on | Status |
|---|---|---|---|
| 1 | Foundation: workspace, core contract, sink, tar, gzip, CLI | - | done |
| 2 | ZIP | 1 | done (#8) |
| 3 | 7z | 1 | done (#7) |
| 4 | RAR | 1 | done (#12) |
| 5a | Engine support for the app | 1 | done (#11) |
| 5 | Desktop app | 1 to 4, 5a | done (#15, #17), apart from what needs a person: dragging with a real mouse, a screen reader, the [spike](design/gui-spike.md)'s hand tests and checks on real screens |
| 6 | Benchmarks, parallel gzip, tuning | 1 to 4 | done (#14, #16); parallel gzip [measured and not adopted](benchmarks.md#parallel-decoding-of-one-large-gzip-stream) |
| 7 | Packaging and shell integration | 5, 6 | built (#20, #21; [design](design/packaging.md)): menu entries, icons, notices, man page and the release scripts, apart from [what needs a person](hand-checks.md): Setup's pages, the file managers, the downloads and how it looks |

Phases 2 to 4 and 5a run side by side, then 5 and 6, then 7. The spike that opens phase 5 needs no engine, so it may also
run beside 2 to 4.

### Design tracks
Design comes before code for anything a person touches. Each track produces a document that the build phases follow.
If a build phase finds the design is wrong, it says so in its PR rather than quietly differing.

- **CLI design** (`docs/design/cli.md`): needed by phase 1, and by 2 to 4 for passwords, volumes and errors.
- **GUI design** (`docs/design/gui.md` with mockups): needed by phases 5a and 5.
- **Packaging design** (`docs/design/packaging.md` with pictures): needed by phase 7.

### 1. Foundation
Workspace, contract above, the sink with every safety rule, tar (ustar, pax, GNU long names, sparse files or a clear
"unsupported" error), gzip (multi-member, `zlib-rs`), tar.gz as one pipeline.
CLI, complete as specified in `docs/design/cli.md`, which wins where it differs from this summary, so that phases 2 to 4
rarely touch `crates/cli`: `tka x` (extract, also when no command is given), `tka l` (list), `tka t` (test), with `-o`,
`--include`, `--exclude`, `--overwrite ask|fail|skip|replace|rename`, `--threads`, `--password-file`,
`--password-stdin`, `--json`, a progress bar on a terminal, and documented exit codes. A password is never accepted as a
plain argument. By default, an archive with one top-level item extracts here; otherwise into a folder named after the
archive.
**Done when:** output matches system `tar` on a real tree, and each safety rule has a hostile-archive test.

### 2. ZIP
Own central-directory reader and parallel extraction. `libdeflate` for entries that fit the buffer budget, `zlib-rs`
streaming for larger ones. Stored, deflate, deflate64, bzip2, zstd, LZMA and xz methods where an MIT-compatible
decoder exists. ZIP64, AES and ZipCrypto, UTF-8 and CP437 names, data descriptors, prefixed data (self-extracting
files), split archives or a clear error. Reject overlapping entries (the "better zip bomb").
By default `tka x` leaves out the `__MACOSX/` folder that Finder adds, and says so in the result line.
**Done when:** output matches 7-Zip across methods, and extraction time falls as threads are added.

### 3. 7z
`sevenz-rust2` reads the headers; the decoders are chained here (`lzma-rust2` and each method's crate), so that memory,
threads and errors are ours. Parallel across blocks; multithreaded LZMA2 when the archive allows it, without
oversubscribing cores. LZMA, LZMA2, PPMd, BZip2, Deflate, Zstd, LZ4, Brotli, BCJ, BCJ2, ARM64 filters, AES with encrypted
headers, `.001` volumes. Selecting one file decodes only its block.
**Done when:** output matches 7-Zip across methods, with memory inside the budget.

### 4. RAR
The official UnRAR source in its own crate, behind the `rar` feature and a private adapter, so it can be replaced or left
out. It runs in test mode and writes nothing: every byte goes through the sink. RAR4, RAR5 and RAR7, solid, multi-part
(old and new naming), encrypted data and headers, links. Samples come from other projects, since nothing here may create
RAR archives; expected names and hashes are recorded, and 7-Zip, which has a decoder of its own, is compared where
present. `docs/rar.md` says why `rars`, the first choice, is not used.
**Done when:** output matches the record and 7-Zip over the corpus. Any mismatch is written up in `docs/rar.md` with a
recommendation.

### 5a. Engine support for the app
What the app needs from the core beyond the CLI: the items in bold in `docs/design/gui.md`, section 20. It changes the
core contract, the sink and the scheduling, and leaves `formats/` to phases 2 to 4 except for tar and gzip.
- Placement: a preview as a pure function that shares its code with the sink, and "use the next free name if taken",
  decided late for tar and gzip.
- Listing: stop it and extract from the same open archive. If it fails part-way, keep what was read and give the error.
- Selection by entry index, up to 100,000 at once, and extraction relative to a folder inside the archive.
- Before starting: a count of files that already exist, and a check of the destination (writable, free space, volume
  name).
- A record of what a job created, a `discard` that deletes exactly that, and continuing a stopped job without repeating
  finished files.
- Limits that report which one was hit, with both numbers, and can be lifted one at a time for one run.
- Several jobs in one process sharing a thread and memory budget. A job waiting for a password holds up no other.
- Staging to a private folder through the sink, for dragging out.
- Shared functions: archive name without its suffix, next free name, clean display name.

**Done when:** each item has a test on tar and tar.gz, those that depend on the format are in a suite that any backend
can be run through, `discard` is shown never to touch a file that was there before, and the CLI's tests pass unchanged.

### 5. Desktop app
Built to `docs/design/gui.md`, starting from the Slint files in `docs/design/gui/ui/`. Spike first, as listed in section
22 of that document. It covers drop-in, drag-out, startup and scrolling speed, screen readers, and files opened from
Finder. Neither Slint nor winit passes those on, and winit's application delegate cannot be replaced, so the app adds
`application:openURLs:` to it, which the spike showed working. If drop-in does not work on
Windows or macOS, stop and report before building on it. On Linux its absence is not a reason to stop. Drag-out is
optional everywhere, and nothing may depend on it.
Then: open or drop an archive, browse as a tree with sort and search, extract all or a selection, password prompt,
overwrite prompt, progress with cancel, readable errors, light and dark, keyboard access.
All engine work is off the UI thread. A 100,000-entry archive scrolls smoothly.
Meet the conditions of Slint's royalty-free licence: the `AboutSlint` widget in the About screen, and the Slint badge in
the README and release notes.
**Done when:** the main flows work on Windows with screenshots, and the app builds and starts on macOS and Linux.
`crates/gui` needs Rust 1.95, which Slint does; the engine and `tka` stay at 1.93 and build without it.
[Pictures of the app](design/gui/app). `crates/gui/scripts/check.sh` builds, tests and measures it on macOS and Linux.

### 6. Benchmarks, parallel gzip, tuning
Harness comparing against 7-Zip, UnRAR and system tar on: many small files, one large file, mixed, solid and non-solid.
Consider decoding non-solid RAR in several worker processes (`docs/rar.md`).
Reports medians, spread, peak memory, machine and versions. Parallel decoding of large single-member gzip: evaluate
`gzippy` and `rapidgzip`, adopt one only if it is correct and measurably faster. Then profile and fix the worst cases.
Fuzz targets for every parser: seeded mutation tests in the normal suite, `crates/core/tests/damaged.rs` and
`rar.rs`, run longer with `TKA_FUZZ_CASES`.
**Done when:** `docs/benchmarks.md` has reproducible results, including the cases we lose.

### 7. Packaging and shell integration
Built to `docs/design/packaging.md`, which wins where it differs from this summary.
A release script per platform, run locally: Windows installer and portable zip, macOS app and dmg, Linux AppImage, deb and tarball.
File associations and "Extract here" / "Extract to folder" (the app's `--extract-here` and `--extract-to`; the Linux
desktop file is `tinker-archive.desktop`) in Explorer, Finder and common Linux file managers, all opt-in and removed on
uninstall (macOS lists its two under `Services` by itself). On Windows 11 these commands are under "Show more options"
unless the app has package identity, which needs a certificate. Man page built and shell completions installed.
Third-party licence notices generated in the build. Signing is wired up but optional, since it needs certificates.
**Done when:** a dry run on each machine produces its artefacts, and install, extract and uninstall work on Windows.
