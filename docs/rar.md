# RAR

How tinker-archive reads RAR, why it does it this way, what has been checked and what has not.

1. [How it works](#1-how-it-works)
2. [Why not `rars`](#2-why-not-rars)
3. [Safety](#3-safety)
4. [Several jobs at once](#4-several-jobs-at-once)
5. [A separate process](#5-a-separate-process)
6. [Corpus and coverage](#6-corpus-and-coverage)
7. [Differences and limits](#7-differences-and-limits)
8. [Speed](#8-speed)
9. [Replacing or removing UnRAR](#9-replacing-or-removing-unrar)

## 1. How it works

The decoder is RARLAB's official UnRAR source, unchanged, in `crates/unrar`. It has its own licence, which is not MIT:
see `crates/unrar/LICENSE.md`, and ship that file with every binary that has RAR support. `crates/unrar/README.md`
records the version, the download address and its SHA-256, and how to update.

| Layer | Where | Does |
|---|---|---|
| UnRAR | `crates/unrar/vendor` | Reads headers, decrypts, decompresses, checks CRC32 and BLAKE2 |
| Shim | `crates/unrar/cpp` | A C interface over UnRAR's DLL code. Turns exceptions into error codes |
| Wrapper | `crates/unrar/src` | A safe Rust interface that can only read, and the gate (section 4) |
| Adapter | `crates/core/src/formats/rar/adapter.rs` | The only part of the engine that knows the decoder |
| Backend | `crates/core/src/formats/rar` | Volumes, passwords, memory, order of decoding, links |

The cargo feature `rar` (on by default) brings in the first three. Without it everything still builds, is wholly
MIT-compatible, and a RAR archive gives `unsupported_format`.

UnRAR runs in its test mode: it decodes and checks, and hands each block to a callback. The engine's sink creates every
file, directory and link, so RAR output goes through the same name, link, limit and overwrite checks as every other
format.

Entries are decoded one at a time, in archive order, while the sink's writer threads create and write the files.
Non-solid entries are **not** decoded in parallel, which the plan first asked for: UnRAR keeps its error state and some
tables in unprotected globals, so two decoders in one process are not safe. UnRAR still uses several threads inside one
large entry, and is given one thread when there is little to decode ([speed](#8-speed)). Section 5 is how parallel
decoding could be had.

## 2. Why not `rars`

The plan named the `rars` crate (0.13.6) if it proved to decode correctly. It was evaluated against official UnRAR on
about 230 samples and gave no wrong bytes for any intact archive. The differences were in links, in some damaged
samples where `rars` was stricter, in two names, and in old archives with comments (section 7).

It is not used, shipped, vendored or depended on, tests included, for a reason that has nothing to do with how well it
works. We compared its RAR 1.5 decoder (`src/codec/rar13.rs`) with UnRAR's `unpack15.cpp`. The two have the same
structure, and many functions correspond by name (`short_lz`, `long_lz`, `huff_decode`, `get_flags_buf`, `corr_huff`
and `ShortLZ`, `LongLZ`, `HuffDecode`, `GetFlagsBuf`, `CorrHuff`). A specification published alongside the crate
(`bitplane/rar-research`) refers in its history to files of a copy of UnRAR. From this we could not establish that the
code has an origin compatible with this project's licence. That is all we are saying: it is not legal advice, nor a
finding about what anyone did.

Other choices: `rar-rs` says in its README that it contains files derived from `rars`; `rar-reader` and libarchive
cannot decrypt. So the official source is used, openly and under its own terms.

UnRAR's two conditions, which the project keeps: it is never used to build a RAR compressor or to re-create the
compression algorithm, and its licence paragraph is in `crates/unrar/LICENSE.md` and in the comments of the code
around it. No part of the project, tests included, creates RAR archives.

## 3. Safety

UnRAR is C++ that reads hostile input, and it has had serious bugs before. RARLAB's notes for the version used (7.30)
include fixes for a crash by recursion, an out-of-bounds read and link handling in the library. **Keeping it current is
the most important safety measure here.** `unrar_sys`, the usual crate, held 7.1.0 when this was written, which is why
the source is vendored directly.

- **Nothing is written by UnRAR.** It creates files only with its test flag off. The shim sets the flag wherever it
  decodes, never asks for extraction, and offers no function that could.
- **Names, links, times and modes** are read from the headers and treated like any other archive's. UnRAR's own link
  and path code is not reached.
- **Exceptions** are caught at every function of the shim and become error codes. Rust panics in the callback are
  caught before they can unwind into C++, and carried on once the call has returned.
- **Memory.** The dictionary size is taken from the headers, and that much is reserved from the job's budget before
  decoding starts, or the job fails with the amount needed. UnRAR is also given the budget as its own limit, and its
  request to go past it is refused.
- **Volumes and passwords** are answered from the callback. UnRAR never prompts; a missing volume is an error that
  names it.
- **Cancellation** is checked on every block of data, between headers, and while waiting for a turn.
- **Service records** (NTFS streams, access lists, owners, comments) are skipped. None is applied to what is written.

Compiler hardening: MSVC `/GS` and `/sdl`; gcc and clang `-fstack-protector-strong`, `-fstack-clash-protection` and
`_FORTIFY_SOURCE=2`. One is left out: `_GLIBCXX_ASSERTIONS` would turn any harmless one-past-the-end indexing in UnRAR
into an abort, and it could not be tried here. Control Flow Guard needs a linker flag that a dependency's build script
cannot pass, so the Windows release script adds it ([packaging.md](design/packaging.md), section 7). Other Windows
builds do not have it.

gcc and clang also get `-fno-strict-aliasing`, as UnRAR reads its byte buffers through wider types. It was measured with
gcc 16.1 on Windows, the library alone testing each of four samples in turn with and without it, 11 rounds: between
0.99 and 1.00 times as long with the flag.

### Damaged input

`damaged_archives_do_no_harm` in `crates/core/tests/rar.rs` flips bits, cuts and changes lengths in every sample under 20 KB, with
header checksums repaired in part of the cases so that the damage gets past the first check. It asserts that nothing
panics, hangs, leaves the destination or leaves a partial file. A normal test run does 30 cases per sample.

Run by hand on Windows with MSVC's AddressSanitizer over the shim and all of UnRAR:

- 600 further cases on each of 53 samples, about 32,000, 28 minutes: no report. This was before the gate and the
  old-header changes.
- After those changes, the whole of `tests/rar.rs` with 200 cases on each of 56 samples, about 11,000: all pass, no
  report.

Run by hand on Linux at commit `00f5bcc`, with AddressSanitizer, its leak checker and UndefinedBehaviorSanitizer, using
g++ 15.2.0 on Ubuntu 26.04.1 and an i7-13700H:

- 200 cases per sample, 393 s: no report from AddressSanitizer or the leak checker.
- UndefinedBehaviorSanitizer reported 13 places, all in `vendor/unrar` (below).

Run by hand again at commit `c5b3de5`, on Linux and on macOS: nothing from AddressSanitizer, and on macOS one further
place from UndefinedBehaviorSanitizer (below).

To run it on Windows (Git Bash), with the Visual Studio 2022 tools:

    TKA_UNRAR_SANITIZE=address RUSTFLAGS="-Clink-arg=-INFERASANLIBS" \
      cargo test -p tinker-archive-core --test rar --target x86_64-pc-windows-msvc --no-run
    # Copy clang_rt.asan_dynamic-x86_64.dll, from the bin\Hostx64\x64 folder of the toolset that linked
    # (another version's copy does not work), next to the test program, then:
    TKA_FUZZ_CASES=600 TKA_FUZZ_FIRST=30 path/to/rar-*.exe damaged_archives --nocapture

On Linux, where the runtimes have to be named because `rustc` passes `-nodefaultlibs`:

    TKA_UNRAR_SANITIZE=address,undefined \
      RUSTFLAGS="-Clink-arg=-fsanitize=address,undefined -Clink-arg=-lasan -Clink-arg=-lubsan" \
      ASAN_OPTIONS=verify_asan_link_order=0 UBSAN_OPTIONS=print_stacktrace=1 TKA_FUZZ_CASES=200 \
      cargo test -p tinker-archive-core --test rar --locked --target x86_64-unknown-linux-gnu

On macOS the Clang runtimes have to be named as files, with an rpath to the folder they are in:

    CLANG_RT="$(clang -print-resource-dir)/lib/darwin"
    TKA_UNRAR_SANITIZE=address,undefined \
      RUSTFLAGS="-Clink-arg=$CLANG_RT/libclang_rt.asan_osx_dynamic.dylib \
        -Clink-arg=$CLANG_RT/libclang_rt.ubsan_osx_dynamic.dylib -Clink-arg=-Wl,-rpath,$CLANG_RT" \
      UBSAN_OPTIONS=print_stacktrace=1 TKA_FUZZ_CASES=200 \
      cargo test -p tinker-archive-core --test rar --locked --target "$(rustc -vV | sed -n 's/^host: //p')"

On Linux the reports came without stacks under `cargo test`; running the built test program directly, with the same
variables, gave them. On macOS they came with stacks under `cargo test` too.

`TKA_FUZZ_TRACE=1` prints each case before it runs, so that a crash names its input.

### What UndefinedBehaviorSanitizer reports

All 14 places are in UnRAR, whose files stay unchanged.

**A header type outside its enum** (`archive.hpp:87`, `arcread.cpp:53`, `128`, `706`, `743`, and on macOS
`archive.cpp:227`), from damaged headers.
`arcread.cpp:700` reads the type in a RAR 5 header as a 64-bit number, casts it to `HEADER_TYPE` and then limits it with
`Min(..., HEAD_UNKNOWN)`. The cast comes first and the comparison is made as `int`, so a value with bit 31 set counts as
negative and passes the limit (tried with MSVC; gcc and clang promote the same way). It then equals none of the known
types, and the block is treated as unknown; `Archive::IsArchive`, at `archive.cpp:227`, only compares it with
`HEAD_MAIN` and `HEAD_CRYPT`. C++ does not define the cast of such a value. gcc and clang take it that an
enum holds only its range when given `-fstrict-enums`, which is not passed.

**Misaligned access** (`rawint.hpp:22`, `33`, `55`, `73`, `88`; `suballoc.cpp:25`, `33`; `unpack50mt.cpp:521`). This is
deliberate. `os.hpp` defines `ALLOW_MISALIGNED`, which it says "increases speed in some operations", for x86, x86-64
and AArch64.

- In `rawint.hpp` and `unpack50mt.cpp`, the macro selects reading and writing whole words through a cast pointer. The
  other branch of each, taken without it, goes byte by byte.
- The lines in `suballoc.cpp` are not behind the macro themselves. It packs the PPMd structures (`#pragma pack(1)`),
  which leaves units of 20 bytes, so that a pointer of a free list may be aligned to 4 bytes only.

**arm64, the Mac included, takes the same paths.** `__aarch64__` alone turns the macro on: the `!defined(BIG_ENDIAN)`
before it binds only to the Windows test. x86-64 and AArch64 both allow unaligned access to ordinary memory, which is why
this works. The language still leaves it undefined, so a compiler may assume alignment. This is from reading the source.

The same casts also break C++'s strict aliasing rule, which the sanitiser does not check and which gcc and clang rely on
when optimising. UnRAR's own makefile builds with `-O2` and no flag against that.

No compiler flag makes either kind of report well defined. The source defines the macro itself, so `build.rs` cannot
switch it off, and `-fno-strict-enums` is already the default.

## 4. Several jobs at once

The desktop app runs several jobs in one process, and they share UnRAR. A gate in the wrapper lets one thread in at a
time, in the order they arrived. Waiting for it ends when the job is cancelled.

So that a job waiting for a person does not stop the others:

- Passwords are asked for outside the gate, and before memory is reserved for the decoder.
- Before an entry is decoded, the sink says whether its file would raise an overwrite question. If so, the question is
  asked then, outside the gate.
- Listing takes the gate for up to 256 headers at a time.

The limits that remain:

- While one job decodes a large entry, another job's listing or extraction waits for that entry to finish.
- A slow destination holds the decoder: when the writers fall behind, decoding waits inside the gate. A consumer of
  `-O` output that stops reading holds up every other RAR job until it reads again or its job is cancelled.
- A file that another program creates between the check and the decoding can still raise a question in the middle of an
  entry, and the gate is held until it is answered.
- A second password, for a later entry that the first does not open, is asked while the job holds its memory
  reservation.
- Trying a password on a RAR 3 or 4 archive can mean decoding an entry, inside the gate.

## 5. A separate process

UnRAR could run in a helper process that sends headers and data back over a pipe.

**Benefit.** A memory fault in UnRAR would kill the helper and fail one job, not the application. Without a sandbox it
is not a security boundary, since the helper has the user's rights; with one (a restricted token or AppContainer on
Windows, seccomp and Landlock on Linux, the sandbox profile on macOS) exploited code could do little, since it needs
only to read the volumes and write to the pipe. Several helpers would also decode non-solid archives in parallel.

**Cost.** A second program to build, sign and ship, or a hidden mode of the first; a protocol for headers, data,
passwords, volumes and cancelling; a copy of all output through a pipe; and a sandbox for each of three systems.

**What parallel decoding might gain**, estimated by running 64 decodes of one sample with several `tka t` processes at
once on the 8-core machine of section 8:

| Sample | 2 at once | 4 | 8 |
|---|---|---|---|
| RAR 4, PPMd and LZ, 242 MB | 2.0× | 2.6× | 2.9× |
| RAR 4, LZ, 20 MB | 1.5× | 2.6× | 4.4× |
| RAR, audio data, 5 MB | 1.7× | 3.1× | 5.1× |
| RAR 4, PPMd solid, 1.7 MB | 2.2× | 4.6× | 6.8× |

Perhaps 3 to 5 times for a non-solid archive of many entries of similar size. That is an upper bound: it leaves out the
pipe, and the disk may be the limit. Solid archives and archives with one dominant entry would gain nothing.

**Recommendation.** Worth doing, as one design for both containment and speed, in phase 6: workers first, then the
sandbox. Not in this phase. Until then, keeping UnRAR current matters most.

Phase 6 looked again and did not build it: see [benchmarks.md](benchmarks.md#non-solid-rar-in-worker-processes).

## 6. Corpus and coverage

The samples are in `crates/core/tests/data/rar`, with sources and licences in its README. All were made by other
projects with WinRAR or RAR; official UnRAR cannot create archives. `expected.txt` records the names, kinds, sizes,
times, modes, checksums and SHA-256 of everything in each, and `every_sample_gives_what_is_recorded` compares.
`seven_zip_decodes_the_same_bytes` compares the data with 7-Zip's own RAR decoder where 7-Zip is installed.

The record was made with the same decoder that is being tested, so it catches change, not an error UnRAR already had.
7-Zip is the independent check.

**Covered:** RAR 1.5 and 2.0 (small), RAR 3/4 and RAR 5; stored and compressed; solid; PPMd; some filters; multi-part
sets named `.partN.rar` and `.rar`/`.r00`; encrypted data and encrypted headers in RAR 4 and 5; symbolic links, hard
links, file copies, a Windows junction; Unix modes; times to 100 ns; Unicode names, both encodings; old-style comments
and service blocks. Tests also make self-extracting files by putting a program header in front of a sample, and damaged,
cut-off and oversized-dictionary variants by changing bytes.

**Not covered. These are untested, whatever UnRAR does with them:**

- **RAR 7** features (dictionaries over 4 GiB, the new compression version): no sample. Only the refusal of a huge
  dictionary is tested, on a header that was altered to claim one.
- Large real dictionaries, large files (nothing realistic over a few MB), archives with many thousands of entries.
- All RAR 3 filters one by one (delta, audio, RGB, Itanium) and the RAR 2.0 audio mode. `filter`, `arm` and
  `filtered_entry` samples cover some filters.
- A junction with a relative target, so only its refusal is tested.
- Volume sets longer than four parts, and recovery volumes (which are not used).
- Real self-extracting files from WinRAR's modules, except as differences below.
- NTFS alternate streams and access lists (skipped).
- Symbolic links being made on Windows: the machine used could not create them.
- macOS: nothing here has been built or run on it.
- Linux since commit `00f5bcc`.

**Linux** has built and run it at `00f5bcc`: no compiler warnings; the same output under the `C.UTF-8` and `C` locales
for all 63 archives tried; every multi-part set opens from any part; and 7zz 24.09 decodes the same bytes. One test
failed there. Its two causes are fixed since, and the fixes have not been run there.

A wider comparison was made by hand with 208 archives from the same three projects, which are not committed: 155 opened
by both `tka t` and 7-Zip 19.00, 41 by neither, 10 only by `tka`, 2 only by 7-Zip (below).

## 7. Differences and limits

| What | Why | Recommendation |
|---|---|---|
| `rar3-seektest.sfx` and `rar5-crc.sfx` (zeros, then a RAR) are "not an archive". 7-Zip and UnRAR open them | A RAR is looked for inside a file only if it starts like a Windows, Linux or macOS program | Keep. Otherwise any data file that holds an archive somewhere would open as one |
| 10 archives that 7-Zip 19.00 rejects open: nine of libarchive's (unusual extra fields, a growing window, links) and `rar5-symlink-unix.rar` | UnRAR accepts them, and checks their data | Keep |
| RAR 1.5 to 4 archives with a comment on a file, or some old service blocks, make UnRAR's DLL report damage though every file is sound. Its program counts errors and goes on | UnRAR checks such a header twice, the second time over bytes the checksum leaves out | Handled in the shim, which reads the headers again and accepts only these two complaints; other header damage is still an error. Worth telling RARLAB; nothing has been sent. A file with a comment that is also split over volumes may still be reported damaged (no sample) |
| RAR 4 names not stored as Unicode, from Unix, that are valid UTF-8, are read as UTF-8. UnRAR on Windows reads them in the DOS code page | Unix tools store the bytes of their locale | Keep |
| Other RAR 4 names not stored as Unicode depend on the machine's code page on Windows | The archive does not record one | Keep. Linux and other Unixes write the stored bytes |
| On macOS, such a name that is not UTF-8 is read as code page 437, as a ZIP name is | APFS refuses it as it is, and UnRAR's own reading there stops at the first byte that is not UTF-8 | A name in another code page comes out as different characters. Rename it |
| With encrypted headers the stored bytes of such a name cannot be had, so on Linux and macOS UnRAR's reading is used, which can cut the name short | The shim reads them from the file, where they are encrypted | Leave. It takes a very old archive with `-hp` |
| `:` in a name, and `\` in a RAR 5 name, become `_` on Windows | UnRAR's rule; Windows cannot hold them | Keep |
| RAR 3 and 4 with a different password on some files: one password is found per run, and the others report `wrong_password` | Only decoding can try a password there | Keep. It is rare |
| A RAR 3 or 4 password with characters beyond U+FFFF (emoji, mathematical letters) is taken as WinRAR takes it, in UTF-16. An archive made with such a password by RAR on Linux or macOS would not open; this is inferred from UnRAR's code, with no sample | UnRAR makes these keys from 16 bits of each unit, and its wide characters are 32 bits there | Keep. WinRAR is where such archives are likelier to come from |
| `d.txt` in libarchive's `rar4_encrypted` sample fails | It has a password of its own that is not known; 7-Zip agrees | None |
| Old versions of files (`name;1`) are extracted beside the newest. UnRAR's program leaves them out unless asked | They are listed as entries, and what is listed is extracted | Keep, and revisit if it surprises |
| A junction with an absolute target is refused | It would point outside the destination | Keep |
| Archive and file comments are not shown | No place for them in the interface yet | Leave |
| On Linux and macOS an archive whose own path is not valid UTF-8 cannot be opened | UnRAR takes wide strings | Fix in the shim if anyone meets it |
| A compressed RAR 3 or 4 entry reserves 256 MiB beyond its dictionary, so a small `--max-memory` refuses archives that would fit | Whether PPMd is used, and its size, is only known inside the data | Keep |
| `--threads` changes little except for large entries | Entries are decoded one at a time | Section 5 |

## 8. Speed

**No claim that tinker-archive is faster than WinRAR is supported, and none should be made.** WinRAR was not available,
and there is no large realistic RAR data here (the project may not make any). Since the decoder is the one WinRAR's
author publishes, there is no reason to expect it to decode an entry faster; differences would come from around it.

These measurements are from a script, not the bench harness, which is phase 6.

Machine: AMD Ryzen 7 5800X (8 cores, 16 threads), 64 GB, NVMe and SATA SSDs, Windows 11, shared with other work.
Release build of `tka`; UnRAR 7.30 command line built from the vendored source with `cl /O2 /MT` (not RARLAB's binary);
7-Zip 19.00. Median wall time of 7 to 25 runs, in ms, with each `x` into a new directory in the system temp folder.

    tka t A                       tka x A -o OUT
    unrar t -idq A                unrar x -idq -y A OUT\
    7z t -bso0 -bsp0 A            7z x -bso0 -bsp0 -y -oOUT A

| Sample (unpacked size) | tka t | unrar t | 7z t | tka x | unrar x | 7z x |
|---|---|---|---|---|---|---|
| `rar_ppmd_lzss_conversion` (242 MB, very compressible) | 61 | 114 | 203 | 106 | 211 | 335 |
| `rar_multi_lzss_blocks` (20 MB, very compressible) | 23 | 81 | 39 | 33 | 83 | 46 |
| `Rar.Audio_program` (5 MB) | 34 | 75 | **32** | 31 | 66 | 33 |
| `Rar5.mixed.best_solid` (1.7 MB) | 17 | 51 | **15** | 22 | 68 | 25 |
| `Rar4.mixed.ppm_solid` (1.7 MB) | 46 | 87 | **42** | 50 | 115 | **48** |
| `Rar5.mixed.normal` (1.7 MB) | 23 | 68 | **20** | 30 | 78 | 30 |
| `rar5_solid` (26 KB) | 16 | 59 | **15** | 24 | 76 | 25 |

Read with care:

- That UnRAR build takes 53 ms to start and do nothing (`tka --version`: 11 ms). Take that off and, on `t`, it and
  `tka` are close, as the shared decoder suggests. Its small-file figures say nothing about decoding.
- **Where `tka` loses:** 7-Zip is as fast or a few ms faster on the smaller samples.
- On `x` of the 242 MB sample `tka` stays ahead after the start-up is taken off (about 95 against 160 ms), presumably
  because it writes on another thread while decoding. It is one very compressible sample.
- One thread instead of the default took 120 ms rather than 58 on the 242 MB sample, and made no clear difference on
  the others.

**UnRAR's threads on small archives.** Each time it opens an archive to extract or test, UnRAR may start up to 8 threads
to decode RAR 5 and up to 8 to check what it decoded. It is now given one when less than 8 MB is to be decoded. The same
PC, one build with the count set from outside, 1 to 16, run in turn, 30 to 40 rounds:

| Sample (unpacked size) | 1 thread | more threads |
|---|---|---|
| RAR 5 of one small file (90 KB) | 11 ms | 13 to 14 ms |
| RAR 5 with a filter (1.2 MB) | 13 ms | 14 to 15 ms |
| RAR 4, solid PPMd (1.7 MB) | 33 ms | 34 to 37 ms |
| RAR 4 (20 MB): test / extract | 17 / 24 ms | 15 / 21 ms with 8 or 16 |
| RAR 4 (242 MB): test | 89 ms | 56 ms with 16 |

So threads cost about 2 ms and pay on 20 MB; 8 MB is an estimate of where they cross, between samples. The threads that
decode RAR 5 could not be measured at a size where they matter: the largest RAR 5 sample here is 1.2 MB.

## 9. Replacing or removing UnRAR

To use another decoder, rewrite `crates/core/src/formats/rar/adapter.rs` behind the same interface, and point the
`rar` feature at it. The backend, the tests and the corpus stay.

To drop RAR: build with `--no-default-features` (`cargo build --release -p tinker-archive-cli --no-default-features`),
which needs no C++ compiler. To remove it from the project, delete `crates/unrar` and `formats/rar`, and the `rar`
features in the two `Cargo.toml` files.
