# Benchmarks

`tka` measured against the other extractors on the same machine. The baselines of phase 6 were taken before any
tuning. The one to go by is from a **quiet Linux laptop with a current 7-Zip**. A Windows PC and a Mac, both busy with
other work, were measured too: the PC has an old 7-Zip and the Mac has none. What has been tuned since is
[further down](#tuning).

## The short of it

On the Linux run below, in the full mode, against 7-Zip 24.09:

- **Ahead:** ZIP (1.4 to 5.7 times as fast), `.tar.gz` (1.3 to 2.8 times), 7z with many LZMA2 blocks (3.2 to 5.3 times),
  and the largest RAR sample (2.2 to 2.5 times). Plain tar is level to 1.5 times.
- **Level:** many small files from 7z, PPMd, and one block of data that does not compress.
- **Behind:** 7z that is one solid LZMA2 block (7-Zip is 1.03 to 1.14 times as fast on text, 1.10 on a mixed tree),
  the same with a 256 MB dictionary (1.17 to 1.19), and RAR samples of a few milliseconds (1.3 to 1.8).
- **Memory:** `tka` has the higher peak wherever it works on several things at once: 376 MB against 11 to extract a
  252 MB ZIP, 923 against 521 with a 256 MB dictionary.

The Windows and Mac runs further down point the same way where they have the same tools, by other margins.

## Where `tka` loses

Linux, medians of wall time. CPU is user plus system time; peak is the most memory the process held.

| Case | Data | `tka` | 7-Zip 24.09 | 7-Zip is | CPU, `tka` / 7-Zip | Peak, `tka` / 7-Zip |
|---|---|---|---|---|---|---|
| 7z LZMA2, one block: extract | 400 MB, one file | 900 ms | 870 ms | 1.03× as fast | 5.0 / 4.1 s | 638 / 524 MB |
| the same: test | | 897 ms | 790 ms | 1.14× | 4.9 / 4.1 s | 638 / 524 MB |
| 7z LZMA2, one block: extract | 400 MB, 40 files | 935 ms | 876 ms | 1.07× | 5.1 / 4.2 s | 640 / 526 MB |
| the same: test | | 907 ms | 800 ms | 1.13× | 5.0 / 4.1 s | 640 / 526 MB |
| 7z LZMA2, 256 MB dictionary: extract | 400 MB, 40 files | 3.30 s | 2.82 s | 1.17× | 5.2 / 4.3 s | 923 / 521 MB |
| the same: test | | 3.28 s | 2.75 s | 1.19× | 5.0 / 4.2 s | 923 / 521 MB |
| 7z LZMA2, one block: extract | 252 MB mixed tree | 806 ms | 736 ms | 1.10× | 2.6 / 1.9 s | 460 / 392 MB |
| RAR, solid PPMd: extract | 1.6 MB sample | 42 ms | 32 ms | 1.3× | 49 / 32 ms | 15 / 11 MB |
| the same: test | | 39 ms | 29 ms | 1.3× | 42 / 29 ms | 14 / 11 MB |
| RAR5 with a filter: extract | 1.1 MB sample | 19 ms | 11 ms | 1.7× | 30 / 10 ms | 14 / 11 MB |
| the same: test | | 16 ms | 10 ms | 1.6× | 21 / 10 ms | 13 / 11 MB |

The processor time on the 7z rows points at the LZMA2 decoder: see [a faster LZMA2 decoder](#a-faster-lzma2-decoder).
The RAR samples are so small that a few milliseconds decide them.

## All cases, Linux

- Dell XPS 15 9530: Intel Core i7-13700H (20 threads), 32 GB, corpus and output on an SK hynix PC801 NVMe drive (ext4)
- Ubuntu 26.04.1, kernel 7.0, `powersave` governor with the balanced profile, on mains
- `tka` at `4c6eaf1`; 7-Zip 24.09, GNU tar 1.35, Info-ZIP UnZip 6.00. No UnRAR
- `tka-bench run DIR --full`, seed 1, 29 December 2026
- Quiet: nothing is marked busy, and other programs used 0.23 cores on average (0.56 at most). 17 of 93 results are
  marked because their runs differed much. The processor slowed itself for heat at times during the run (1022 core and
  511 package throttle events, up to 93 °C). Swap was full

The times in brackets are how long the tool took as a multiple of `tka`'s. `~` the runs differed much. Every figure is
in [benchmarks/linux-2026-12-29.md](benchmarks/linux-2026-12-29.md).

| Case | Size | tka | 7-Zip | tar | unzip |
|---|---|---|---|---|---|
| small/tar x | 19 MB | 70 ms ~ | 93 ms (1.32×) | 68 ms (0.97×) ~ | - |
| small/tar.gz x | 19 MB | 106 ms | 141 ms (1.33×) ~ | 110 ms (1.04×) | - |
| small/zip-deflate x | 19 MB | 88 ms | 219 ms (2.50×) | - | 218 ms (2.48×) |
| small/zip-stored x | 19 MB | 77 ms ~ | 107 ms (1.39×) | - | 157 ms (2.05×) |
| small/7z-lzma2 x | 19 MB | 256 ms | 257 ms (1.00×) | - | - |
| small/7z-lzma2-blocks x | 19 MB | 259 ms | 253 ms (0.98×) | - | - |
| large/tar x | 400 MB | 96 ms | 106 ms (1.10×) | 179 ms (1.86×) | - |
| large/tar t | 400 MB | 48 ms ~ | 54 ms (1.14×) ~ | - | - |
| large/tar.gz x | 400 MB | 1.05 s | 2.36 s (2.25×) | 1.79 s (1.71×) | - |
| large/tar.gz t | 400 MB | 1.03 s | 2.30 s (2.24×) | - | - |
| large/zip-deflate x | 400 MB | 1.09 s | 2.40 s (2.19×) | - | 2.79 s (2.54×) |
| large/zip-deflate t | 400 MB | 1.03 s | 2.31 s (2.24×) | - | 2.70 s (2.62×) |
| large/7z-lzma2 x | 400 MB | 900 ms | 870 ms (0.97×) | - | - |
| large/7z-lzma2 t | 400 MB | 897 ms | 790 ms (0.88×) | - | - |
| random/tar x | 256 MB | 67 ms ~ | 72 ms (1.06×) | 120 ms (1.79×) | - |
| random/tar.gz x | 256 MB | 60 ms ~ | 168 ms (2.79×) | 565 ms (9.41×) | - |
| random/zip-stored x | 256 MB | 79 ms | 131 ms (1.66×) | - | 1.10 s (13.95×) |
| random/7z-lzma2 x | 256 MB | 204 ms | 213 ms (1.05×) | - | - |
| mixed/tar x | 252 MB | 73 ms ~ | 110 ms (1.50×) | 139 ms (1.89×) | - |
| mixed/tar.gz x | 252 MB | 477 ms | 1.03 s (2.16×) | 926 ms (1.94×) | - |
| mixed/zip-deflate x | 252 MB | 186 ms ~ | 1.07 s (5.74×) | - | 1.50 s (8.06×) |
| mixed/zip-stored x | 252 MB | 77 ms | 164 ms (2.15×) | - | 1.12 s (14.60×) |
| mixed/7z-lzma2 x | 252 MB | 806 ms | 736 ms (0.91×) | - | - |
| mixed/7z-lzma2-blocks x | 252 MB | 549 ms | 1.75 s (3.18×) | - | - |
| parts/7z-lzma2 x | 400 MB | 935 ms | 876 ms (0.94×) | - | - |
| parts/7z-lzma2 t | 400 MB | 907 ms | 800 ms (0.88×) | - | - |
| parts/7z-lzma2-blocks x | 400 MB | 682 ms | 3.42 s (5.01×) | - | - |
| parts/7z-lzma2-blocks t | 400 MB | 639 ms | 3.35 s (5.25×) | - | - |
| parts/7z-lzma2-256m x | 400 MB | 3.30 s | 2.82 s (0.86×) | - | - |
| parts/7z-lzma2-256m t | 400 MB | 3.28 s | 2.75 s (0.84×) | - | - |
| ppmd/7z-ppmd t | 32 MB | 4.64 s | 4.59 s (0.99×) | - | - |
| rar-multi-lzss/rar x | 19 MB | 23 ms | 26 ms (1.12×) ~ | - | - |
| rar-multi-lzss/rar t | 19 MB | 16 ms | 23 ms (1.43×) ~ | - | - |
| rar-ppmd-solid/rar x | 1.6 MB | 42 ms | 32 ms (0.77×) ~ | - | - |
| rar-ppmd-solid/rar t | 1.6 MB | 39 ms ~ | 29 ms (0.74×) ~ | - | - |
| rar-multivolume/rar x | 230 MB | 77 ms | 190 ms (2.46×) | - | - |
| rar-multivolume/rar t | 230 MB | 65 ms ~ | 144 ms (2.21×) | - | - |
| rar-filtered/rar x | 1.1 MB | 19 ms ~ | 11 ms (0.55×) | - | - |
| rar-filtered/rar t | 1.1 MB | 16 ms | 10 ms (0.62×) | - | - |

`tka`'s peak on the small cases is about what the harness itself held (11 MB), which is the least this can read on Linux.

## All cases, Windows

- AMD Ryzen 7 5800X (8 cores, 16 threads), 64 GB
- Windows 11 (10.0.26300), corpus and output on a Samsung 970 EVO Plus NVMe drive (NTFS), Defender real-time protection on
- `tka` with the engine of `c2a180d`, release build, Rust 1.99.1
- 7-Zip 19.00 (2019, **old**), bsdtar 3.8.9 (`tar` of Windows), Info-ZIP UnZip 6.00 (from Git), UnRAR 6.00 (2020)
- `tka-bench run DIR --full`, seed 1, 29 December 2026

The times in brackets are how long the tool took as a multiple of `tka`'s. `!` the machine was busy, `~` the runs
differed much. Every figure, with the spread, processor time, memory and threads of each, is in
[benchmarks/windows-2026-12-29.md](benchmarks/windows-2026-12-29.md).

| Case | Size | tka | 7-Zip | tar | unzip | unrar |
|---|---|---|---|---|---|---|
| small/tar x | 19 MB | 2.39 s ! | 2.79 s (1.17×) ! | 2.84 s (1.19×) ! | - | - |
| small/tar.gz x | 19 MB | 2.39 s ! | 2.75 s (1.15×) !~ | 2.40 s (1.01×) ! | - | - |
| small/zip-deflate x | 19 MB | 2.49 s ! | 4.09 s (1.64×) !~ | - | 12.93 s (5.19×) ! | - |
| small/zip-stored x | 19 MB | 2.52 s ! | 3.84 s (1.52×) !~ | - | 12.46 s (4.94×) ! | - |
| small/7z-lzma2 x | 19 MB | 2.52 s !~ | 3.70 s (1.47×) ! | - | - | - |
| small/7z-lzma2-blocks x | 19 MB | 2.46 s ! | 3.74 s (1.52×) ! | - | - | - |
| large/tar x | 400 MB | 149 ms !~ | 191 ms (1.29×) !~ | 203 ms (1.37×) !~ | - | - |
| large/tar t | 400 MB | 84 ms !~ | 89 ms (1.06×) !~ | - | - | - |
| large/tar.gz x | 400 MB | 1.03 s ! | 2.77 s (2.70×) ! | 1.18 s (1.15×) ! | - | - |
| large/tar.gz t | 400 MB | 1.06 s ! | 2.64 s (2.48×) ! | - | - | - |
| large/zip-deflate x | 400 MB | 1.18 s !~ | 2.85 s (2.41×) ! | - | 3.09 s (2.63×) ! | - |
| large/zip-deflate t | 400 MB | 958 ms ! | 2.46 s (2.57×) ! | - | 2.51 s (2.62×) !~ | - |
| large/7z-lzma2 x | 400 MB | 1.05 s ! | 873 ms (0.83×) ! | - | - | - |
| large/7z-lzma2 t | 400 MB | 876 ms ! | 721 ms (0.82×) ! | - | - | - |
| random/tar x | 256 MB | 112 ms !~ | 158 ms (1.41×) ! | 177 ms (1.58×) ! | - | - |
| random/tar.gz x | 256 MB | 111 ms !~ | 717 ms (6.46×) ! | 173 ms (1.56×) !~ | - | - |
| random/zip-stored x | 256 MB | 155 ms ! | 223 ms (1.44×) ! | - | 1.11 s (7.18×) ! | - |
| random/7z-lzma2 x | 256 MB | 277 ms ! | 219 ms (0.79×) ~ | - | - | - |
| mixed/tar x | 252 MB | 769 ms | 1.38 s (1.79×) ~ | 1.21 s (1.58×) ~ | - | - |
| mixed/tar.gz x | 252 MB | 1.08 s !~ | 2.28 s (2.11×) !~ | 1.76 s (1.63×) !~ | - | - |
| mixed/zip-deflate x | 252 MB | 872 ms ! | 2.92 s (3.35×) !~ | - | 6.41 s (7.35×) ! | - |
| mixed/zip-stored x | 252 MB | 767 ms ! | 1.83 s (2.39×) !~ | - | 5.86 s (7.65×) ! | - |
| mixed/7z-lzma2 x | 252 MB | 1.44 s | 2.01 s (1.39×) | - | - | - |
| mixed/7z-lzma2-blocks x | 252 MB | 1.12 s | 2.67 s (2.38×) | - | - | - |
| parts/7z-lzma2 x | 400 MB | 898 ms | 829 ms (0.92×) | - | - | - |
| parts/7z-lzma2 t | 400 MB | 958 ms !~ | 741 ms (0.77×) ! | - | - | - |
| parts/7z-lzma2-blocks x | 400 MB | 570 ms ! | 3.35 s (5.87×) !~ | - | - | - |
| parts/7z-lzma2-blocks t | 400 MB | 581 ms ! | 3.24 s (5.57×) ! | - | - | - |
| parts/7z-lzma2-256m x | 400 MB | 3.02 s ! | 2.31 s (0.77×) ! | - | - | - |
| parts/7z-lzma2-256m t | 400 MB | 3.64 s ! | 2.86 s (0.78×) ! | - | - | - |
| ppmd/7z-ppmd t | 32 MB | 5.20 s !~ | 6.75 s (1.30×) !~ | - | - | - |
| rar-multi-lzss/rar x | 19 MB | 25 ms ! | 36 ms (1.45×) ! | - | - | 75 ms (3.01×) ! |
| rar-multi-lzss/rar t | 19 MB | 20 ms ! | 32 ms (1.55×) ! | - | - | 71 ms (3.47×) ! |
| rar-ppmd-solid/rar x | 1.6 MB | 52 ms ! | 50 ms (0.95×) ! | - | - | 99 ms (1.89×) ! |
| rar-ppmd-solid/rar t | 1.6 MB | 47 ms !~ | 41 ms (0.86×) !~ | - | - | 91 ms (1.93×) !~ |
| rar-multivolume/rar x | 230 MB | failed | failed | - | - | 250 ms ! |
| rar-multivolume/rar t | 230 MB | 77 ms ! | 210 ms (2.72×) ! | - | - | 191 ms (2.47×) ! |
| rar-filtered/rar x | 1.1 MB | 21 ms ! | 18 ms (0.90×) ! | - | - | 63 ms (3.06×) ! |
| rar-filtered/rar t | 1.1 MB | 18 ms ! | 17 ms (0.91×) ! | - | - | 63 ms (3.39×) ! |

Against this old 7-Zip, `tka` is behind on one-block LZMA2 (1.2 to 1.3 times as long), on a 256 MB dictionary (1.3),
on data that does not compress from 7z (1.26) and on the two smallest RAR samples (up to 1.16). A difference under about
1.2 times is not settled by this run.

`failed` in the RAR multivolume row: that sample holds a symbolic link, which Windows would not let `tka` make, and which
7-Zip writes as a file. The harness has since been changed to have every tool leave the link out; with that, on 30
December, `tka` took 95 ms, 7-Zip 199 ms and UnRAR 218 ms (7 runs, `tka` with the engine of `main` after PR #13).

### How busy the PC was

Other programs used more than one core before many of the runs: in the small-file cases, typically 3.5 to 8 of the 16
threads. Just after the run, an emulator alone was holding 4.5. The harness marks such results `!`, and 92 of the 101
results have some mark. Tools are run in turn, so
a busy spell falls on all of them, and the ratios hold up better than the times. Still, take the times as upper bounds
and rerun on a quiet machine before leaning on a small difference.

### What the many small files measure

5,000 files of 19 MB in all take `tka` 2.4 to 2.5 s from every format, ZIP, 7z and tar alike. That is Windows creating
files, with the virus scanner looking at each, and not decoding. `tka` uses up to 16 writing threads and is still the
fastest, by a modest margin.

## All cases, macOS

- Apple M5 (4 performance and 6 efficiency cores), 32 GB, internal SSD (APFS), macOS 26.5.1
- bsdtar 3.5.3 and Info-ZIP UnZip 6.00 of the system. No 7-Zip and no UnRAR, so the testkit wrote the 7z archives
- `tka-bench run DIR --full` at `4c6eaf1`, 29 December 2026 (UTC), 13 minutes
- Busy: 51 of 52 rows are marked. Other programs used a median of 2.8 of the 10 cores

`tka` was ahead of `tar` and `unzip` in every case where they ran:

| Case | `tka` | System tool | It took | CPU, `tka` / it | Peak, `tka` / it |
|---|---|---|---|---|---|
| many small files, tar | 281 ms | `tar` 408 ms | 1.45× | 1.44 / 0.37 s | 17 / 3.1 MB |
| many small files, tar.gz | 292 ms | `tar` 413 ms | 1.42× | 1.50 / 0.40 s | 17 / 3.2 MB |
| many small files, ZIP | 290 ms | `unzip` 699 ms | 2.41× | 1.45 / 0.66 s | 12 / 2.7 MB |
| many small files, ZIP stored | 309 ms | `unzip` 619 ms | 2.01× | 1.53 / 0.60 s | 11 / 2.6 MB |
| one large file, tar | 312 ms | `tar` 591 ms | 1.89× | 0.25 / 0.46 s | 24 / 3.0 MB |
| one large file, tar.gz | 678 ms | `tar` 917 ms | 1.35× | 0.84 / 0.79 s | 24 / 3.2 MB |
| one large file, ZIP | 930 ms | `unzip` 2.36 s | 2.53× | 0.85 / 2.26 s | 9.2 / 2.5 MB |
| the same: test | 667 ms | `unzip` 2.04 s | 3.06× | 0.67 / 2.04 s | 9.1 / 2.4 MB |
| random data, tar | 155 ms | `tar` 375 ms | 2.41× | 0.11 / 0.33 s | 24 / 3.0 MB |
| random data, tar.gz | 159 ms | `tar` 182 ms | 1.14× | 0.13 / 0.13 s | 25 / 3.2 MB |
| random data, ZIP stored | 159 ms | `unzip` 910 ms | 5.73× | 0.10 / 0.84 s | 9.0 / 2.4 MB |
| mixed tree, tar | 292 ms | `tar` 564 ms | 1.93× | 1.00 / 0.51 s | 73 / 3.1 MB |
| mixed tree, tar.gz | 456 ms | `tar` 608 ms | 1.33× | 1.13 / 0.55 s | 65 / 3.3 MB |
| mixed tree, ZIP | 261 ms | `unzip` 1.55 s | 5.94× | 1.20 / 1.47 s | 378 / 2.6 MB |
| mixed tree, ZIP stored | 280 ms | `unzip` 1.14 s | 4.07× | 1.12 / 1.08 s | 27 / 2.5 MB |

Every case, with `tka`'s 7z and RAR times, is in [benchmarks/macos-2026-12-29.md](benchmarks/macos-2026-12-29.md).

Three things in it:

- **The one-block 7z cases are not comparable with Windows.** Without 7-Zip the testkit writes those 400 MB as 8 LZMA2
  parts of 50 MiB with a 1 MiB dictionary, and `tka` read them on **one thread** (3.3 to 3.5 s): it sized its allowance
  from the dictionary. That has been [fixed](#tuning).
- **Memory:** 378 MB to extract a 252 MB ZIP. Also [changed](#tuning).
- **Many small files cost processor time:** 1.44 s on 12 threads for 281 ms of wall time, where `tar` needs 0.37 s in
  all. `tka` still finishes first.

Spotlight probably read the harness's own files during this run; the harness now keeps it off them.

## The sink before and after PR #13

PR #13 made the sink keep one more 8-byte hash for each name it writes, which had not been timed.

Many small files, the two builds run in turn in one session, 30 December, 10 runs each:

| From | `c2a180d` | after PR #13 |
|---|---|---|
| tar | 2.18 s | 2.23 s |
| tar.gz | 2.22 s | 2.12 s |
| ZIP, deflate | 2.12 s | 2.16 s |
| ZIP, stored | 2.15 s | 2.16 s |
| 7z, one block | 2.09 s | 2.14 s |
| 7z, many blocks | 2.22 s | 2.21 s |

**No difference that this PC can resolve.** Run by run, the newer build took 0.95 to 1.04 times as long as the older
(median of the pairs), and was the slower one in 3 to 6 rounds of 10. A cost of 2 or 3% would not show here.

An earlier attempt had it up to 6% slower. It ran the two builds in the same order in every round, a fault of the harness
that has been fixed, so those figures are not used. To repeat this on a quiet machine, build `tka` at both commits and
run:

    tka-bench run DIR --full --runs 25 --no-others --only small/ --tka old=OLD/tka --tka new=NEW/tka

On the quiet Linux machine that was done, 25 runs each. **No slowdown to be seen**, though the runs of the tar and ZIP
cases spread widely (11 to 44%), so only `.tar.gz` and 7z would show a few percent:

| From | `c2a180d` | after PR #13 |
|---|---|---|
| tar | 65 ms | 61 ms |
| tar.gz | 104 ms | 104 ms |
| ZIP, deflate | 86 ms | 83 ms |
| ZIP, stored | 64 ms | 61 ms |
| 7z, one block | 251 ms | 257 ms |
| 7z, many blocks | 258 ms | 253 ms |

## Tuning

What was changed after the baselines, led by what they showed. All of it was timed with the harness on the Windows PC,
**which was busy**, the build before and the build after in turn (`--no-others --tka before=… --tka after=…`), so only
the ratio within one run means anything. [Linux](#on-linux) and [the Mac](#on-the-mac) have since run it too, and each
found something the PC had not. No limit or safety rule was changed.

### All of it, against `main` before

The full mode, `main` at `3f468db` against the tuned engine. **No case came out slower beyond the noise.** These moved;
every row is in [benchmarks/windows-2026-12-29-tuned.md](benchmarks/windows-2026-12-29-tuned.md):

| Case | `main` | Tuned | Peak memory |
|---|---|---|---|
| 7z of 256 MB of random bytes | 316 ms | 259 ms (0.82×) | 362 → 342 MB |
| 7z LZMA2, 256 MB dictionary: test | 3.13 s | 2.81 s (0.90×) | 1035 → 707 MB |
| the same: extract | 3.59 s | 3.47 s (0.97×) | 1036 → 707 MB |
| 7z LZMA2, one block, 400 MB: extract | 894 ms | 908 ms (1.02×) | 640 → 563 MB |
| ZIP of a mixed tree, 252 MB, with the 4 MB limit [since replaced](#whole-zip-entries) | 795 ms | 682 ms (0.86×, noisy) | 377 → 35 MB |
| 7z of a mixed tree, many blocks | 1.09 s | 1.02 s (0.93×) | 261 → 206 MB |
| many small files, 7z | 1.90 s | 1.89 s (0.99×) | 100 → 66 MB |
| many small files, tar | 1.78 s | 1.76 s (0.99×) | 73 → 41 MB |
| mixed tree, tar | 733 ms | 736 ms (1.00×) | 73 → 41 MB |

The changes one by one follow, each against the build just before it.

### 7z under a smaller memory budget

How much an LZMA2 part holds while it waits was estimated from the dictionary alone. It now comes from the sizes the
header gives, so more parts fit side by side under the same budget. `large/7z-lzma2`, test:

| `--max-memory` | Before | After | Peak |
|---|---|---|---|
| 400M | 4.19 s | 2.32 s | 25 → 223 MB |
| 600M | 2.25 s | 1.68 s | 292 → 333 MB |

### 7z parts larger than planned for

The Mac's case: 8 parts of 50 MiB behind a 1 MiB dictionary, which the testkit writes, were read on one thread because
the allowance was sized from the dictionary. It now grows when the parts turn out larger, only as far as the budget
allows and leaving a quarter of it free. Made with the testkit on the PC (`--7z` naming nothing):

| Case | Before | After | Peak |
|---|---|---|---|
| extract | 1.81 s | 790 ms | 242 → 495 MB |
| test | 1.76 s | 713 ms | 226 → 494 MB |
| extract, `--max-memory 400M` | 1.79 s | 1.32 s | 242 → 292 MB |
| test, `--max-memory 400M` | 1.88 s | 1.29 s | 226 → 276 MB |

### 7z with many blocks

On Linux, with 20 threads, the estimate of a part from the header (above) made 40 files in blocks of 40 MB 3 to 5% slower
(663 → 687 ms to extract, 657 → 683 ms to test) and raised their peak from 174 to 265 MB; in the overall run it was 8
and 5%. With the smaller estimate, each block was given threads inside it, which the blocks running side by side had
been doing without. A block of 40 MB with a 16 MB dictionary is one part, since 7-Zip cuts a stream every 64 MB, so
those threads had nothing to do. A block no larger than that distance is now left to one thread, unless it is the only
block. On the Windows PC with `--threads 20`, 21 rounds:

| Case | Before the estimate | With it | Now |
|---|---|---|---|
| 40 files, 10 blocks: extract | 537 ms, 245 MiB | 553 ms, 309 MiB | 540 ms, 227 MiB |
| the same: test | 518 ms, 227 MiB | 532 ms, 307 MiB | 521 ms, 243 MiB |

The gain under `--max-memory` is as it was: 400 MB in one block extracts in 3.25 s before the estimate and 2.16 s now
with `--max-memory 400M`, 2.14 and 1.45 s with `600M`.

Linux confirms it, with its own 20 threads. Before the estimate, with it and now: 661, 696 and 663 ms to extract the 40
files, 660, 700 and 664 ms to test them, in 174, 266 and 173 MB. The mixed tree in many blocks went from 551 to 542 ms
and from 174 to 114 MB, and `--max-memory 400M` stayed at 2.32 s.

### Less memory for 7z

The thread that reads the archive now decodes the first part itself, as it goes, instead of holding it whole, and packed
data is kept in pieces of 1 MiB that are freed as they are used.

| Case | Time | Peak |
|---|---|---|
| one block, 400 MB, one file: extract | 992 → 965 ms | 639 → 565 MB |
| one block, 400 MB, 40 files: extract | 939 → 936 ms | 642 → 566 MB |
| 256 MB dictionary: extract | 3.51 → 3.51 s | 1037 → 707 MB |
| 256 MB dictionary: test | 3.29 → 3.25 s | 1035 → 707 MB |
| mixed tree: extract | 1.41 → 1.40 s | 461 → 422 MB |
| 256 MB of random bytes: extract | 268 → 222 ms | 362 → 341 MB |

7-Zip still needs about 520 MB where `tka` needs 707, with the 256 MB dictionary. What remains is that 7-Zip decodes
into the dictionary itself, which `lzma-rust2` does not offer.

### Writer buffers and whole ZIP entries

The sink had up to 256 buffers of 256 KiB, and now has 128. A ZIP entry was decoded whole in memory up to 256 MB, and
now up to 4 MB; larger ones are streamed.

| Case | Time | Peak |
|---|---|---|
| many small files, tar | 1.85 → 1.87 s | 73 → 41 MB |
| many small files, 7z | 1.97 → 2.02 s | 98 → 66 MB |
| mixed tree, tar | 727 → 714 ms | 73 → 41 MB |
| mixed tree, ZIP | 821 → 704 ms (noisy) | 375 → 36 MB |
| one large ZIP entry: extract | 1.05 → 1.04 s | 8.6 MB both |

64 buffers would save another 16 to 32 MB and was tried first. Many small files from 7z then took longer: 1.07 times in
one run of 30 rounds and 1.02 times in another, slower than with 256 in 23 rounds of the 30. 128 could not be told from
256. The 4 MB limit on ZIP entries cost speed in places, and has been replaced.

### Whole ZIP entries

A ZIP entry decoded in one step, with libdeflate, takes about five sixths of the processor time of a streamed one. It
takes the memory for both sides of it, and `main` let every thread hold up to 256 MB a side. With a 4 MB limit the memory
went, and so did the speed wherever few large entries are decoded at a time. On Linux, three ZIPs of 232 MB of text, 15
rounds in turn:

| ZIP, 4 MB limit against the build before | 20 threads: test / extract | 4 threads: test / extract | Peak at 4 threads |
|---|---|---|---|
| 60 entries of 8 MB | 129 → 134 / 150 → 143 ms | 229 → 366 / 270 → 406 ms | 57 → 13 MB |
| 20 of 24 MB | 140 → 155 / 169 → 170 ms | 252 → 370 / 302 → 403 ms | 151 → 13 MB |
| 8 of 60 MB | 205 → 226 / 232 → 257 ms | 313 → 362 / 359 → 410 ms | 361 → 13 MB |

Now large deflate entries are decoded whole while all of those being decoded so hold **no more than 384 MB, packed and
unpacked, and are no more than four, eight on macOS**. Any other is streamed.

**How the two numbers were found.** Both were measured, not reasoned. The size, on Linux with 4 threads, 25 alternated
rounds, test / extract in ms and the peak in MiB, four entries at once:

| ZIP | `main` | 128 MB | 192 MB | 384 MB |
|---|---|---|---|---|
| 60 entries of 8 MB | 240 / 278 (57) | 245 / 279 (57) | 245 / 280 (57) | 246 / 279 (57) |
| 20 of 24 MB | 269 / 303 (151) | 310 / 340 (116) | 269 / 305 (151) | 271 / 305 (151) |
| 8 of 60 MB | 322 / 369 (361) | 399 / 418 (100) | 389 / 409 (187) | 328 / 360 (361) |

What four threads work on at once has to fit, and that is about 350 MB for entries of 60 MB.

The number of entries matters the other way on two of the three systems:

| Case | 4 entries | 8 entries |
|---|---|---|
| Linux, 20 threads, mixed tree, extract | 173 ms, 218 MB | 190 ms, 377 MB (`main`: 192 ms, 376 MB) |
| Windows, 16 threads, 60 of 8 MB, extract, times `main`'s | 0.75 | 0.82 (16 entries: 0.99) |
| the same: test | 0.74 | 0.79 (16 entries: 0.99) |
| Mac, 18 entries of 2 to 48 MB, test (`main`: 92 ms) | 108 to 113 ms | 94 ms, with 384 MB |

On the Mac neither a larger size nor a larger number did it alone: 192 MB with eight entries took 110 ms. Why more
entries cost time on Windows and Linux was not looked into.

**What it gives.** Linux, against `main`, 20 threads, 25 and 40 runs:

| Case | `main` | Now | Peak, `main` / now |
|---|---|---|---|
| 60 of 8 MB: test / extract | 161 / 192 ms | 145 / 168 ms | 260 / 81 MiB |
| 20 of 24 MB | 168 / 229 ms | 154 / 175 ms | 728 / 174 MiB |
| 8 of 60 MB | 225 / 249 ms | 245 / 266 ms | 716 / 367 MiB |
| mixed tree, extract | 192 ms | 173 ms | 376 / 218 MB |
| 18 of 2 to 48 MB: extract | 160 ms | 158 ms | 398 / 166 MB |
| the same: test | 145 ms | 147 ms | 397 / 182 MB |

The final build on the Windows PC, as multiples of `main`'s time, a paired script, 17 rounds, while something else was
building on it (so the same case differs from the session above: 60 of 8 MB extracted in 0.93 here and 0.75 there):

| ZIP | Threads | Test | Extract | Peak, `main` / now |
|---|---|---|---|---|
| 60 of 8 MB | 16 | 0.83 | 0.93 | 209 / 76 MiB |
| 20 of 24 MB | 16 | 0.96 | 0.83 | 580 / 168 MiB |
| 8 of 60 MB | 16 | 1.00 | 0.74 | 711 / 365 MiB |
| 8 of 60 MB | 4 | 1.01 | 0.99 | 359 / 359 MiB |
| 2 of 60 MB | 16 | 1.02 | | 183 / 183 MiB |
| 1 of 200 MB | 16 | 1.00 | | 297 / 298 MiB |
| mixed tree | 16 | | 0.99 | 376 / 218 MiB |
| 18 of 2 to 48 MB | 16 | 1.00 | 0.94 | 392 / 204 MiB |

On the Mac, with four entries and either 192 or 384 MB, the mixed tree took 236 ms where `main` took 239, in 220 MB for
380.

**What is still slower than `main`:** 8 entries of 60 MB on Linux's 20 threads, by 1 to 12% in half the memory, and an
entry over 384 MB by itself, packed and unpacked together, which is streamed. Extraction of the medium entries with the
final values has not been timed on the Mac.

### Writer threads started when there is work

A writer thread starts when those running are all busy, not 16 at once. It saves about 1 ms on an archive of a few
files: a RAR sample of one file extracted in 18.7 and 17.9 ms against 19.4 and 18.8 (two sessions of a script, 100 and
200 runs each). The harness's 15 rounds cannot tell that apart (20 against 19 ms); many files and large ones take the
same time.

### On Linux

The Linux laptop above ran the same builds, quiet (0.24 cores of other work), though it reached 97 °C and slowed itself
at times. Confirmed:

| Case | Before | After | Peak |
|---|---|---|---|
| 256 MB dictionary: extract | 3.29 s | 3.21 s | 923 → 595 MB |
| the same: test | 3.28 s | 3.15 s | |
| large and `parts` 7z, one block | | | about 640 → 555 MB |
| 7z parts larger than planned for: extract | 1.86 s | 0.90 s | 242 → 494 MB |
| the same: test | 1.85 s | 0.88 s | |
| the same with `--max-memory 400M` | 1.86 s | 1.30 to 1.31 s | 291 MB after |
| one-block 7z, test, `--max-memory 400M` | 4.07 s | 2.30 s | |
| the same with `600M` | 2.29 s | 1.63 s | |
| mixed tree, ZIP, with the 4 MB limit | 190 ms | 167 ms | 377 → 34 MB |

Writer threads started when there is work took small RAR samples from 23, 19 and 43 ms to 20, 17 and 39, inside the
spread, and from 26 and 34 threads to 11 and 19. Everything else was within the noise, apart from two losses:
[whole ZIP entries](#whole-zip-entries) and [7z with many blocks](#7z-with-many-blocks). It also showed that a RAR sample
of 1.1 MB took 17 ms by default, 12 to 13 ms with `--threads 1`, and `7zz` 10 ms. Since [UnRAR is given one
thread](rar.md#8-speed) for so little, it takes 13 ms, 13 of processor time instead of 23, on 3 threads instead of 19.

### On the Mac

The M5 above ran the tuned engine at `833c95e` against `main` at `3f468db`, busy in the overall run (2 to 5 cores of
other work). The testkit wrote its 7z archives, so its one-block cases are the 8 parts behind a 1 MiB dictionary that
`main` read on one thread.

| Case | `main` | Tuned | Peak memory |
|---|---|---|---|
| 7z, one block, 400 MB: extract | 3.39 s | 765 ms | 27 → 508 MB |
| the same: test | 3.33 s | 570 ms | 25 → 498 MB |
| 7z of 40 files in one block: extract | 3.56 s | 778 ms | about 500 MB tuned |
| the same: test | 3.46 s | 577 ms | |
| mixed tree, 7z, one block | 975 ms | 683 ms | 311 → 432 MB |
| mixed tree, 7z, many blocks | 1.11 s | 727 ms | 241 → 382 MB |
| mixed tree, ZIP | 273 ms | 301 ms | 378 → 33 MB |

Peaks also fell from 73 to 41 MB (mixed tree, tar), 62 to 41 MB (tar.gz) and 17 to 13 MB (many small files, tar and
tar.gz), and rose from 15 to 22 MB to extract the large `.tar.gz`. Every other time was within the noise. **The mixed ZIP
was slower**, again in 21 runs that were not marked busy (289 → 320 ms, 1.11×). The cause was that large ZIP entries were
no longer decoded whole: a later build took 276 ms with all of them streamed, 236 with [the shared
limit](#whole-zip-entries) and 244 with every one whole, where `main` took 239.

Allowing a 7z part to be larger than planned for, on its own: extract 3.72 s → 845 ms, test 3.16 s → 539 ms; with
`--max-memory 400M`, 3.74 → 1.20 s (346 MB) and 3.16 s → 852 ms (323 MB).

Fewer threads were faster on many small files. Medians in milliseconds with `--threads`, which limits the threads that
decode and those that write alike:

| Case | 10 | 6 | 4 | 2 |
|---|---|---|---|---|
| many small files, tar | 288 | 266 | 224 | 249 |
| many small files, tar.gz | 281 | 242 | 227 | 220 |
| many small files, ZIP | 293 | 250 | 210 | 253 |
| many small files, ZIP stored | 301 | 271 | 218 | 246 |
| many small files, 7z, one block | 311 | 271 | 232 | 246 |
| many small files, 7z, many blocks | 301 | 272 | 238 | 234 |
| mixed tree, tar | 318 | 255 | 265 | 286 |
| mixed tree, ZIP | 335 | 315 | 341 | 409 |

The rows of small files and the mixed tar were noisy. Four threads took 40 to 60% of the processor time of ten. Which of
the two it was is the next section.

### Files written at once on a Mac

The same M5, one build in which the number of threads writing could be set, decoding left as it was; in ZIP the same
threads do both. Medians in milliseconds, 50 runs where marked `*`, else 15, each through a wrapper that adds 3.3 ms:

| Case | 10 writing | 6 | 4 | 2 | `--threads 4` |
|---|---|---|---|---|---|
| many small files, tar `*` | 309 | 261 | 225 | 247 | 230 |
| many small files, tar.gz `*` | 316 | 285 | 247 | 256 | 250 |
| many small files, ZIP | 298 | 267 | 219 | 259 | 221 |
| many small files, ZIP stored | 312 | 268 | 221 | 247 | 229 |
| many small files, 7z, one block | 309 | 270 | 225 | 235 | 226 |
| many small files, 7z, many blocks | 301 | 280 | 233 | 238 | 228 |
| mixed tree, tar `*` | 243 | 226 | 210 | 228 | 213 |
| mixed tree, tar.gz `*` | 441 | 421 | 409 | 408 | 408 |
| mixed tree, ZIP `*` | 266 | 256 | 259 | 314 | 260 |
| mixed tree, ZIP stored `*` | 265 | 256 | 228 | 244 | 218 |

Four threads writing did all that `--threads 4` did: every case of many small files took 22 to 29% less time than with
ten. So on macOS there are at most **4 writer threads**, and a file of 1 MiB or less that a worker writes itself, as in
ZIP, waits for one of **4 places** before it is created and gives it back once it is closed (`sink/gate.rs`). The ZIP
workers are not fewer, because they decode as well, and large entries want every core. An entry that asks about a
conflict gives its place up first. Windows and Linux are as before. This has not yet been timed on a Mac as it was built.

### Tried and left alone

- **Fewer writer threads.** With 2, 4, 8 and 16 threads, many small files and a mixed tar took the same time within the
  noise, with about a quarter less processor time at 2 and 4. A mixed ZIP was 17% slower at 2. Left at up to 16 on
  Windows and Linux, where nothing was measured in favour of fewer; [a Mac](#files-written-at-once-on-a-mac) has 4.
- **`-fno-strict-aliasing` for UnRAR** was added: it costs nothing ([`rar.md`](rar.md)).

## What could still be done

### A faster LZMA2 decoder

The one-block 7z cases are limited by the decoder, and what makes 7-Zip's faster is its assembly. The raw LZMA2 stream of
the 400 MB sample, decoded on one thread, five rounds in turn, 30 December:

| Decoder | Linux, quiet | Windows PC, busy |
|---|---|---|
| `lzma-rust2` 0.27, as `tka` uses it | 4.06 s | 3.96 to 5.03 s |
| 7-Zip (`t -mmt=1`, which decodes and checks) | 3.29 s | |
| `liblzma` (xz 5.8.3), built by gcc, with its assembly | 3.12 s | |
| `liblzma`, built by MSVC, so without assembly | | 4.36 to 4.99 s |
| The LZMA SDK's C decoder, without assembly | | 3.93 to 5.11 s |
| The LZMA SDK's decoder with its x86-64 assembly | | 2.75 to 3.55 s |

`lzma-rust2` is as good as the C it follows, so a newer version of it would gain nothing. Both ways of getting assembly
would be C code reading untrusted input, and neither is taken up for now.

- **Vendor the SDK's decoder** (`LzmaDec.c`, `Lzma2Dec.c` and `LzmaDecOpt`, about 3,200 lines, public domain). One to two
  days with its tests. Expected: about 1.4 times as fast per thread as now on x86-64 (measured on Windows, round by
  round: 1.44); it has assembly for arm64 too, unmeasured. It would also decode into a buffer that serves as the
  dictionary, which takes away the rest of the memory that 7-Zip saves. Against it: C and assembly behind `unsafe` of
  our own, and on Linux on x86-64 the assembly needs the `asmc` or UASM assembler to build.
- **Use `liblzma`** (XZ Utils, C, 0BSD licence) through the `liblzma` crate (MIT or Apache-2.0), which builds it with the
  C compiler that ZIP and zstd already need. Measured on Linux: 1.30 times as fast as now, per thread. Its assembly is
  inline, so gcc and clang use it with no assembler to install, and it is for x86-64 only: **MSVC builds and Apple
  silicon would gain nothing**, which makes this a gain for Linux and Intel Macs. It would take:
  - for raw LZMA2, which is what 7z mostly holds: the crate's raw decoder with the LZMA2 filter in place of
    `Lzma2Reader`, in the reading thread and in each unit decoded beside it;
  - for LZMA (older 7z, ZIP method 14): the raw decoder with the LZMA1 filter, stopping at the size the archive states
    where a stream has no end mark. `liblzma` refuses streams with `lc + lp` over 4, which 7-Zip can write, so
    `lzma-rust2` would stay for those;
  - a reader over its stream interface, its memory counted against the budget, and the damaged-archive tests run again.
    About a day. No `unsafe` of our own. Pin the version: XZ 5.6.0 and 5.6.1 carried a backdoor.

Neither may be the first thing to try. On Windows 30 to 44% of the samples of an LZMA2 decode are memory copying in the
C runtime, and 91 to 95% of those come from one function, `LzDecoder::repeat` in `lzma-rust2`, which calls `memmove`
once for every match. Copying short matches in place would be a change upstream, in safe Rust, that helps every build
that pays for the call. How much it would recover is not known: a far match misses the cache however it is copied, and
the share was not measured on Linux or the Mac.

### Profile-guided builds

The same code, built with a record of where it spends its time. 30 December, the Windows PC, partly busy: `tka` built
from `cc2d598` both ways, trained on a full corpus of another seed and 59 RAR samples that are not measured, then the
harness in full mode, the two alternated, 15 runs, the uneven cases again at 31 and as pairs. Only the Rust is covered:
UnRAR, libdeflate, zstd and the C runtime are compiled by MSVC and get no profile. "In Rust" is the share of samples of
running threads.

| Case | Time, profile-guided / ordinary | In Rust |
|---|---|---|
| large `.tar.gz`: extract, test | 0.89, 0.89 | 80 to 95% |
| large ZIP: extract, test | 0.91, 0.90 | 80 to 92% |
| medium ZIPs: extract, test | 0.93, 0.93 to 0.98 | 62 to 71% |
| 7z of 40 files in blocks: extract, test | 0.94, 0.95 | 57 to 69% |
| mixed tree, `.tar.gz` | 0.95 | 34% |
| 7z, one block, dictionaries to 256 MB | 0.96 to 0.98 | 51 to 68% |
| mixed tree, 7z | 0.95 to 1.00 | 52 to 60% |
| PPMd | 0.96, then 1.01 | 98% |
| many small files | 0.99 to 1.03 | 1 to 5% |
| mixed tree, ZIP | 0.99 to 1.05 (test 1.00) | under 1% |
| RAR samples | 0.95 to 1.01 | 3% or less |

Peak memory did not change and the program was 10% smaller. No case was reliably more than 2% slower.

**Worth adopting with the release scripts, on two conditions,** neither measured yet: Linux and the Mac show the same
gains, and training on the quick corpus does as well as on the full one, which took 15 minutes. The measured archives
come from the generator that made the training ones, which favours the profile. The app was not tried.

### Parallel decoding of one large gzip stream

**Measured, not adopted.** A `.tar.gz` is one gzip member, which `tka` decodes on one thread with `zlib-rs`.
`rapidgzip-core` 0.3.2 (BSD-3-Clause and MIT, pure Rust) decodes such a stream on several.

**The decoder by itself**, in [a throwaway program](experiments/parallel-gzip/README.md), against `zlib-rs` as `tka`
uses it: 30 December, the Windows PC while busy, 7 rounds in turn, output thrown away. It gave the same bytes and
checksum on 27 files of good and damaged gzip and refused every damaged one; unlike `tka` and `gzip` it also refuses
zeros after the last member. Time as a multiple of `zlib-rs`, and peak memory, where `zlib-rs` needs 4 MB:

| Data (compression) | 4 threads | 8 threads | 16 threads |
|---|---|---|---|
| the corpus's large text (2.2 to 1) | 0.33, 50 MB | 0.23, 97 MB | 0.23, 170 MB |
| the corpus's mixed tree (1.6 to 1) | 0.48, 51 MB | 0.38, 88 MB | 0.40, 160 MB |
| source code, 711 MB (5.4 to 1) | 0.51, 121 MB | 0.43, 223 MB | 0.45, 376 MB |
| compiled programs, 798 MB (3.5 to 1) | 0.92, 144 MB | 0.88, 247 MB | 0.93, 374 MB |
| web server log (9 to 1) | 1.43, 143 MB | 1.26, 274 MB | 1.30, 539 MB |
| long runs of zeros (15 to 1) | 2.30, 198 MB | 2.15, 388 MB | 2.26, 896 MB |
| longer runs of zeros (55 to 1) | 3.93, 211 MB | 5.06, 332 MB | 6.46, 442 MB |

**In `tka`**, the same day and PC: a throwaway build that used it on 8 threads for a file of at least 16 MB whose stated
size and first MiB expand at most six times, against `main` at `d7304cb`, alternated, 9 to 21 rounds (5 to extract the
source tree), medians of the ratios pair by pair:

| Input (compression) | Extract | Test | Peak to extract, `main` / parallel |
|---|---|---|---|
| large text, `.tar.gz` (2.2 to 1) | 0.40 (753 → 302 ms) | 0.29 | 23 / 133 MiB |
| the same text as a lone `.gz` | 0.40 | 0.29 | 23 / 134 MiB |
| mixed tree, 2,088 files (1.6 to 1) | 0.86 | 0.42 | 41 / 154 MiB |
| compiled programs, 1.2 GB in 179 files (3.2 to 1) | 0.94 | 0.88 | 34 / 198 MiB |
| source code, 630 MB in 45,000 files (4.8 to 1) | 0.98 (29.5 → 29.2 s) | 0.66 | 49 / 269 MiB |
| random bytes (1.0 to 1) | **1.57** (78 → 117 ms) | 1.58 | 23 / 37 MiB |
| web server logs (9.1 to 1, left to `zlib-rs`) | 1.01 | 0.99 | 24 / 28 MiB |
| 5,000 small files (under 16 MB, left to `zlib-rs`) | 0.99 | | 41 / 41 MiB |

The bar was extraction at least 25% faster on two kinds of real `.tar.gz`, none more than 2% slower, and memory within
the budget. **One kind passes, the large file.** Elsewhere writing the files, which Windows also scans, takes the time,
and decoding already ran beside it. Testing and listing, which write nothing, would gain more. Linux and macOS, where
creating a file costs less, were not measured.

**What another attempt has to solve**, besides that:

- **A panic in one of the crate's threads hangs the decode.** The result that thread owed never comes, and the rest
  waits for it: no error, and the blocked read cannot be cancelled. Shown with an input source that panics 60 MB into a
  189 MB file: no worker left and still waiting after 10 s. A read *error* comes back as one. No file was found that
  makes it panic, and none was looked for. Ending the job instead needs a change to the crate, so vendoring it.
- **The bomb limit needs to know how far the input has been used.** It compares output with input read, and this
  decoder reads the file itself: the first try refused a good archive of programs as a bomb. Counting its reads lets it
  read ahead of what it has written, by some 10 MiB, which at 1000 to 1 is 10 GB more output before the limit trips. The
  crate does not say where in the input each piece of output came from.
- **The gate needs a floor as well:** data that does not compress was 57% slower, so under some 1.2 to 1 it should stay
  with `zlib-rs`. Not tried. The memory to set aside is `(threads + 2) × 40 MB`.
- A fallback to `zlib-rs` on any error, skipping what was already written and checking that it matches, would keep the
  errors, warnings and partial files as they are. Not built.

`gzippy` 1.1.2 does not compile on Windows and takes the whole compressed file as one slice. The C++ `rapidgzip` would
put C++ outside `crates/unrar`.

### Non-solid RAR in worker processes

UnRAR decodes one entry at a time in a process. [`rar.md`, section 5](rar.md#5-a-separate-process), estimated what
several processes would gain on the Windows PC, by running several `tka t` at once: 2.9 to 6.8 times with 8, so perhaps
3 to 5 times for a non-solid archive of many entries of similar size, at best. What the estimate left out was the pipe
the data would come back through, and that is not the limit: reading 419 MB from `tka x -O` through a pipe took 6 ms
longer than throwing it away (0.084 against 0.078 s, medians of 7).

Nothing would be gained for solid archives, for archives with one large entry, where entries are stored and the disk
decides, or for many small files on Windows, where creating 5,000 files takes 2 s whatever decodes them. How much of
a real RAR extraction is decoding cannot be measured here: the samples are too small.

**Recommendation: not for speed alone.** WinRAR makes non-solid archives unless told otherwise, so many real ones
would gain. The price is a second mode of the program, a protocol for data, passwords, volumes and cancelling, and
three systems to get it right on. What the workers are worth most for is containment: a fault in UnRAR would end one
job and not the application, and a sandbox would have somewhere to go. Decide it as that; parallel decoding then comes
almost with it. Not built.

## What this cannot show

- **RAR.** Nothing here may create a RAR archive, so only samples that other projects made and that are in this repository
  are timed. They are tiny (under 1 MB packed), compress unnaturally well, and there is no large one, solid or not. They
  show that `tka` starts quickly and unpacks the samples about as fast as 7-Zip; they say nothing about speed on real
  RAR archives. To judge that, time your own: `tka t` against `unrar t`.
- **Current 7-Zip on Windows and macOS.** The PC's 19.00 is from 2019, and the Mac has none.
- **Cold cache.** Archives are read into the file cache before timing. On a slow disk the disk decides.
- **Other archives.** The data is generated: text of made-up words, records, and random bytes. Real files compress
  differently.
- **Other file systems and scanners.** Writing many small files takes `tka` 2.4 s on the Windows PC, 0.3 s on the Mac and
  under 0.3 s on Linux. It is the system being timed as much as the tool.

## Reproducing

Build both, then give the harness a folder outside the repository. It must be new, empty, or one the harness made before.

    cargo build --release --locked -p tinker-archive-cli -p tinker-archive-bench
    ./target/release/tka-bench run ~/tka-bench --full --note "the disk, and anything else worth knowing"

Without `--full` it is the quick mode: about two minutes the first time and a minute and a half after that on the PC
above, which is good for spotting a large change and no more. The full mode took 37 minutes on the PC above. The corpus takes under 4 GB of disk and is made once; delete
the folder when done. Results go to `DIR/results/`, as a table and as JSON.

The harness uses the 7-Zip (`7zz` or `7z`), `tar`, `unzip` and `unrar` it finds, or those named with `--7z` and so on.
It never looks for `rar`. Without 7-Zip the 7z archives are written by the testkit, and the one with a 256 MB dictionary
is left out. `tka-bench --help` lists the other options:

    # Some cases only
    tka-bench run DIR --full --only large/ --only "parts/7z-lzma2 x"
    # Two builds of tka against each other, without the other tools
    tka-bench run DIR --full --no-others --tka old=/path/to/old/tka --tka new=target/release/tka
    # One build with different settings
    tka-bench run DIR --full --no-others --tka all=target/release/tka --tka one=target/release/tka,--threads,1

## Method

- **Corpus.** Made from the seed alone, so two machines get the same files. The archives are written by the testkit (tar,
  tar.gz, ZIP) and by the installed 7-Zip (7z), so the 7z archives differ a little between 7-Zip versions.
- **Turns.** Each tool runs once without being timed. Then come 5 to 15 rounds (more for short cases). Every other round
  is the one before it backwards, and each such pair starts with another tool. In the run of 29 December, cases with only
  two tools (the 7z ones) took them in the same order in every round; that has been fixed since.
- **Between runs** the output folder is removed, and the harness waits up to 5 s for other programs to stop using the
  processor.
- **Checked before counted.** After every extraction the output must hold exactly the expected files, with the right
  sizes and SHA-256. A tool that fails or writes something else gets no time, and its row says why. A test (`t`) is
  judged by the exit code.
- **Time** is the wall time of the whole process, start to exit. Where 7-Zip needs two processes joined by a pipe, for
  `.tar.gz`, their processor time and memory are added.
- **Peak memory** is the peak working set on Windows and `ru_maxrss` elsewhere. On Linux that of a child cannot be lower
  than what the harness held when it started it, which the results state.
- **Threads** is the most seen during the untimed run, by sampling, so a short-lived one can be missed.
- **Flags.** `busy`: other programs used more than one core before a third of the runs or more. `noisy`: the middle half
  of the runs is wider than 10% of the median. `starved`: a test spent much of its time not running. `unseen`: the
  system did not say what else was running before a third of the runs or more.
