# Benchmarks

`tka` measured against the other extractors on the same machine. This is the baseline of phase 6, taken before any
tuning. **It is from one Windows PC that was busy with other work**, with an old 7-Zip. Linux and macOS are not measured
yet.

## The short of it

On the Windows run below, in the full mode:

- **Ahead:** many small files (1.15 to 1.6 times as fast as 7-Zip, level with `tar` on a `.tar.gz`), `.tar.gz` and ZIP of
  one large file (2.4 to 2.7 times as fast as 7-Zip), ZIP of a mixed tree (2.4 to 3.4 times as fast as 7-Zip), 7z with
  many LZMA2 blocks (1.5 to 5.9 times, growing with the data), and the largest RAR sample.
- **Behind:** 7z whose 400 MB of text is one solid LZMA2 block, and 7z of 256 MB of random bytes. 7-Zip 19.00 is 1.1 to
  1.3 times as fast, with two thirds to three quarters of the processor time, and with a 256 MB dictionary it also needs
  half the memory.
- **Memory:** `tka` nearly always has the higher peak, because it works on several things at once.

A difference under about 1.2 times is not settled by this run: see [how busy the PC was](#how-busy-the-pc-was).

## Where `tka` loses

Medians of wall time. CPU is user plus system time; peak is the most memory the process held.

| Case | Data | `tka` | 7-Zip 19.00 | 7-Zip is | CPU, `tka` / 7-Zip | Peak, `tka` / 7-Zip |
|---|---|---|---|---|---|---|
| 7z LZMA2, one block: extract | 400 MB, one file | 1.05 s | 873 ms | 1.20× as fast | 5.8 / 3.9 s | 640 / 527 MB |
| the same: test | | 876 ms | 721 ms | 1.21× | 5.0 / 3.7 s | 639 / 527 MB |
| 7z LZMA2, one block: extract | 400 MB, 40 files | 898 ms | 829 ms | 1.08× | 5.2 / 3.7 s | 641 / 529 MB |
| the same: test | | 958 ms | 741 ms | 1.29× | 5.4 / 3.8 s | 641 / 529 MB |
| 7z LZMA2, 256 MB dictionary: extract | 400 MB, 40 files | 3.02 s | 2.31 s | 1.31× | 5.1 / 3.5 s | 1037 / 523 MB |
| the same: test | | 3.64 s | 2.86 s | 1.27× | 5.6 / 4.3 s | 1035 / 523 MB |
| 7z LZMA2 of data that does not compress | 256 MB | 277 ms | 219 ms | 1.26× | 0.47 / 0.34 s | 362 / 521 MB |

The processor time points at the LZMA2 decoder itself: `lzma-rust2` does about two thirds as much per thread as 7-Zip,
and more threads hide only part of that.

Smaller losses, on RAR samples so small that they are mostly the time a process takes to start: a solid PPMd archive
(test: 47 ms against 41; extract: 52 against 50) and a RAR5 archive with a filter (21 against 18, and 18 against 17).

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

## What this cannot show

- **RAR.** Nothing here may create a RAR archive, so only samples that other projects made and that are in this repository
  are timed. They are tiny (under 1 MB packed), compress unnaturally well, and there is no large one, solid or not. They
  show that `tka` starts quickly and unpacks the samples about as fast as 7-Zip; they say nothing about speed on real
  RAR archives. To judge that, time your own: `tka t` against `unrar t`.
- **Current 7-Zip.** 19.00 is from 2019. Newer releases have faster decoders for several methods.
- **Cold cache.** Archives are read into the file cache before timing. On a slow disk the disk decides.
- **Other archives.** The data is generated: text of made-up words, records, and random bytes. Real files compress
  differently.
- **Linux and macOS**, not yet measured. The file systems differ enough that the small-file results will not carry over.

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
