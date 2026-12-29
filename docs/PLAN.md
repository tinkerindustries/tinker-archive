# Plan

## Goal
The fastest practical extractor for ZIP, tar, gzip, 7z and RAR, as a CLI and a desktop app on Windows, macOS and Linux.
Extract only. MIT licensed.

Not in scope: creating or editing archives. Later candidates: xz, zstd, bzip2, then rarer formats (ISO, CAB, DMG)
through an optional external 7-Zip library.

## Layout
    crates/core      tinker-archive-core: detection, types, safety, sink, scheduling, format backends
    crates/cli       tinker-archive-cli: the `tka` binary
    crates/gui       tinker-archive-gui: the desktop app (phase 5)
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
- Independent work runs in parallel: ZIP entries, 7z blocks, non-solid RAR files.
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
| 1 | Foundation: workspace, core contract, sink, tar, gzip, CLI | - | engine in review; CLI to follow |
| 2 | ZIP | 1 | todo |
| 3 | 7z | 1 | todo |
| 4 | RAR | 1 | todo |
| 5 | Desktop app | 1 to 4 | todo |
| 6 | Benchmarks, parallel gzip, tuning | 1 to 4 | todo |
| 7 | Packaging and shell integration | 5, 6 | todo |

Phases 2 to 4 run side by side, then 5 and 6, then 7.

### Design tracks
Design comes before code for anything a person touches. Each track produces a document that the build phases follow.
If a build phase finds the design is wrong, it says so in its PR rather than quietly differing.

- **CLI design** (`docs/design/cli.md`): needed by phase 1, and by 2 to 4 for passwords, volumes and errors.
- **GUI design** (`docs/design/gui.md` with mockups): needed by phase 5, and by 7 for the shell menus and installer.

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
streaming for larger ones. Stored, deflate, deflate64, bzip2, zstd and LZMA methods where an MIT-compatible decoder exists. ZIP64,
AES and ZipCrypto, UTF-8 and CP437 names, data descriptors, prefixed data (self-extracting files), split archives or a
clear error. Reject overlapping entries (the "better zip bomb").
By default `tka x` leaves out the `__MACOSX/` folder that Finder adds, and says so in the result line.
**Done when:** output matches 7-Zip across methods, and extraction time falls as threads are added.

### 3. 7z
`sevenz-rust2`, feeding the sink. Parallel across blocks; multithreaded LZMA2 when the archive allows it, without
oversubscribing cores. LZMA, LZMA2, PPMd, BZip2, Deflate, Zstd, LZ4, Brotli, BCJ, BCJ2, ARM64 filters, AES with encrypted
headers, `.001` volumes. Selecting one file decodes only its block.
**Done when:** output matches 7-Zip across methods, with memory inside the budget.

### 4. RAR
`rars` behind a private adapter, so it can be replaced. RAR4, RAR5 and RAR7, solid, multi-part (old and new naming), encrypted data
and headers, links. Differential tests against official UnRAR through the `unrar` crate as a dev-dependency only.
**Done when:** output matches UnRAR over the corpus. Any mismatch is written up in `docs/rar.md` with a recommendation.

### 5. Desktop app
Built to `docs/design/gui.md`. Spike first: files dropped in from, and dragged out to, Explorer and Finder with Slint. If Slint cannot do drop-in, stop
and report before building on it. Then: open or drop an archive, browse as a tree with sort and search, extract all or a
selection, password prompt, overwrite prompt, progress with cancel, readable errors, light and dark, keyboard access.
All engine work is off the UI thread. A 100,000-entry archive scrolls smoothly.
Meet the conditions of Slint's royalty-free licence, including attribution.
**Done when:** the main flows work on Windows with screenshots, and the app builds and starts on macOS and Linux.

### 6. Benchmarks, parallel gzip, tuning
Harness comparing against 7-Zip, UnRAR and system tar on: many small files, one large file, mixed, solid and non-solid.
Reports medians, spread, peak memory, machine and versions. Parallel decoding of large single-member gzip: evaluate
`gzippy` and `rapidgzip`, adopt one only if it is correct and measurably faster. Then profile and fix the worst cases.
Fuzz targets for every parser.
**Done when:** `docs/benchmarks.md` has reproducible results, including the cases we lose.

### 7. Packaging and shell integration
A release script per platform, run locally: Windows installer and portable zip, macOS app and dmg, Linux AppImage, deb and tarball.
File associations and "Extract here" / "Extract to folder" in Explorer, Finder and common Linux file managers, all
opt-in and removed on uninstall. Man page built and shell completions installed. Third-party licence notices generated
in the build. Signing is wired up but optional, since it needs certificates.
**Done when:** a dry run on each machine produces its artefacts, and install, extract and uninstall work on Windows.
