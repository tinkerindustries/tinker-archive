# tka-bench, full mode

- Date: 2026-12-29 19:26 UTC
- Machine: AMD Ryzen 7 5800X 8-Core Processor, 16 threads, 69 GB
- System: Microsoft Windows [Version 10.0.26300.10253]
- Commit: 914470c14e
- Seed: 1
- `main`: tka 0.1.0
- `tuned`: tka 0.1.0

## What not to rely on

73 of 78 results are marked: `busy`, other programs used more than 1 cores before a third of the runs or more; `noisy`, the middle half of the runs is wider than 10% of the median; `starved`, a test spent much of its time not running; `unseen`, the system did not say what else was running before a third of the runs or more.

- small/tar x `main`: busy noisy (1.1 cores in other hands, middle half 26% wide)
- small/tar x `tuned`: busy (1.2 cores in other hands, middle half 5% wide)
- small/tar.gz x `main`: busy (1.4 cores in other hands, middle half 4% wide)
- small/tar.gz x `tuned`: busy (1.3 cores in other hands, middle half 2% wide)
- small/zip-deflate x `main`: busy (1.4 cores in other hands, middle half 5% wide)
- small/zip-deflate x `tuned`: busy (1.7 cores in other hands, middle half 4% wide)
- small/zip-stored x `main`: busy (2.2 cores in other hands, middle half 1% wide)
- small/zip-stored x `tuned`: busy (1.9 cores in other hands, middle half 4% wide)
- small/7z-lzma2 x `main`: busy (1.3 cores in other hands, middle half 5% wide)
- small/7z-lzma2 x `tuned`: busy (1.4 cores in other hands, middle half 3% wide)
- small/7z-lzma2-blocks x `main`: busy (3.4 cores in other hands, middle half 10% wide)
- small/7z-lzma2-blocks x `tuned`: busy (2.9 cores in other hands, middle half 6% wide)
- large/tar x `main`: busy noisy (1.9 cores in other hands, middle half 13% wide)
- large/tar x `tuned`: busy (2.1 cores in other hands, middle half 5% wide)
- large/tar t `main`: busy noisy (2.4 cores in other hands, middle half 18% wide)
- large/tar t `tuned`: busy noisy (2.7 cores in other hands, middle half 26% wide)
- large/tar.gz x `main`: noisy (0.6 cores in other hands, middle half 21% wide)
- large/tar.gz x `tuned`: noisy (0.4 cores in other hands, middle half 10% wide)
- large/tar.gz t `main`: busy noisy (2.2 cores in other hands, middle half 15% wide)
- large/tar.gz t `tuned`: busy (3.2 cores in other hands, middle half 9% wide)
- large/zip-deflate x `main`: busy (6.5 cores in other hands, middle half 8% wide)
- large/zip-deflate x `tuned`: busy noisy (3.6 cores in other hands, middle half 13% wide)
- large/zip-deflate t `main`: busy noisy (6.2 cores in other hands, middle half 18% wide)
- large/zip-deflate t `tuned`: busy noisy (6.6 cores in other hands, middle half 10% wide)
- large/7z-lzma2 t `main`: busy (3.0 cores in other hands, middle half 2% wide)
- large/7z-lzma2 t `tuned`: busy (3.6 cores in other hands, middle half 6% wide)
- random/tar x `main`: busy (2.9 cores in other hands, middle half 9% wide)
- random/tar x `tuned`: busy (3.2 cores in other hands, middle half 6% wide)
- random/tar.gz x `main`: busy (1.7 cores in other hands, middle half 3% wide)
- random/tar.gz x `tuned`: busy (1.3 cores in other hands, middle half 6% wide)
- random/zip-stored x `main`: busy noisy (1.4 cores in other hands, middle half 12% wide)
- random/zip-stored x `tuned`: busy (1.7 cores in other hands, middle half 8% wide)
- random/7z-lzma2 x `main`: busy (5.9 cores in other hands, middle half 7% wide)
- random/7z-lzma2 x `tuned`: busy (6.1 cores in other hands, middle half 3% wide)
- mixed/tar x `main`: busy (5.4 cores in other hands, middle half 9% wide)
- mixed/tar x `tuned`: busy (5.4 cores in other hands, middle half 10% wide)
- mixed/tar.gz x `main`: busy noisy (1.2 cores in other hands, middle half 19% wide)
- mixed/tar.gz x `tuned`: busy noisy (0.8 cores in other hands, middle half 13% wide)
- mixed/zip-deflate x `main`: noisy (0.4 cores in other hands, middle half 45% wide)
- mixed/7z-lzma2 x `main`: busy (5.6 cores in other hands, middle half 5% wide)
- mixed/7z-lzma2 x `tuned`: busy (5.5 cores in other hands, middle half 3% wide)
- mixed/7z-lzma2-blocks x `main`: busy (1.4 cores in other hands, middle half 7% wide)
- mixed/7z-lzma2-blocks x `tuned`: busy noisy (1.4 cores in other hands, middle half 14% wide)
- parts/7z-lzma2 x `main`: busy (2.1 cores in other hands, middle half 3% wide)
- parts/7z-lzma2 x `tuned`: busy (2.1 cores in other hands, middle half 3% wide)
- parts/7z-lzma2 t `main`: busy (1.4 cores in other hands, middle half 2% wide)
- parts/7z-lzma2 t `tuned`: busy (1.3 cores in other hands, middle half 2% wide)
- parts/7z-lzma2-blocks x `main`: busy (1.6 cores in other hands, middle half 3% wide)
- parts/7z-lzma2-blocks x `tuned`: busy (1.7 cores in other hands, middle half 1% wide)
- parts/7z-lzma2-blocks t `main`: busy (1.7 cores in other hands, middle half 1% wide)
- parts/7z-lzma2-blocks t `tuned`: busy (1.6 cores in other hands, middle half 1% wide)
- parts/7z-lzma2-256m x `main`: busy (6.4 cores in other hands, middle half 2% wide)
- parts/7z-lzma2-256m x `tuned`: busy (6.3 cores in other hands, middle half 0% wide)
- parts/7z-lzma2-256m t `main`: busy (2.0 cores in other hands, middle half 9% wide)
- parts/7z-lzma2-256m t `tuned`: busy (1.7 cores in other hands, middle half 7% wide)
- ppmd/7z-ppmd t `main`: busy noisy (2.2 cores in other hands, middle half 19% wide)
- ppmd/7z-ppmd t `tuned`: busy noisy (2.5 cores in other hands, middle half 21% wide)
- rar-multi-lzss/rar x `main`: busy (2.4 cores in other hands, middle half 5% wide)
- rar-multi-lzss/rar x `tuned`: busy (2.4 cores in other hands, middle half 7% wide)
- rar-multi-lzss/rar t `main`: busy (6.2 cores in other hands, middle half 11% wide)
- rar-multi-lzss/rar t `tuned`: busy (6.3 cores in other hands, middle half 7% wide)
- rar-ppmd-solid/rar x `main`: busy (6.3 cores in other hands, middle half 6% wide)
- rar-ppmd-solid/rar x `tuned`: busy noisy (6.4 cores in other hands, middle half 13% wide)
- rar-ppmd-solid/rar t `main`: busy (6.3 cores in other hands, middle half 7% wide)
- rar-ppmd-solid/rar t `tuned`: busy (6.5 cores in other hands, middle half 10% wide)
- rar-multivolume/rar x `main`: busy noisy (6.1 cores in other hands, middle half 20% wide)
- rar-multivolume/rar x `tuned`: busy noisy (4.6 cores in other hands, middle half 20% wide)
- rar-multivolume/rar t `main`: busy (2.4 cores in other hands, middle half 4% wide)
- rar-multivolume/rar t `tuned`: busy (2.2 cores in other hands, middle half 4% wide)
- rar-filtered/rar x `main`: busy (2.7 cores in other hands, middle half 9% wide)
- rar-filtered/rar x `tuned`: busy (2.2 cores in other hands, middle half 10% wide)
- rar-filtered/rar t `main`: busy (2.4 cores in other hands, middle half 11% wide)
- rar-filtered/rar t `tuned`: busy (2.3 cores in other hands, middle half 6% wide)

## Medians

Seconds of wall time, and in brackets how many times as long as the first column took. `!` the machine was busy, `~` the runs differed much.

| Case | Size | main | tuned |
|---|---|---|---|
| small/tar x | 19 MB | 1.78 s !~ | 1.76 s (0.99×) ! |
| small/tar.gz x | 19 MB | 1.81 s ! | 1.77 s (0.98×) ! |
| small/zip-deflate x | 19 MB | 1.81 s ! | 1.85 s (1.02×) ! |
| small/zip-stored x | 19 MB | 1.86 s ! | 1.79 s (0.96×) ! |
| small/7z-lzma2 x | 19 MB | 1.90 s ! | 1.89 s (0.99×) ! |
| small/7z-lzma2-blocks x | 19 MB | 1.93 s ! | 1.99 s (1.03×) ! |
| large/tar x | 400 MB | 141 ms !~ | 140 ms (0.99×) ! |
| large/tar t | 400 MB | 73 ms !~ | 68 ms (0.94×) !~ |
| large/tar.gz x | 400 MB | 846 ms ~ | 839 ms (0.99×) ~ |
| large/tar.gz t | 400 MB | 946 ms !~ | 880 ms (0.93×) ! |
| large/zip-deflate x | 400 MB | 1.11 s ! | 1.09 s (0.98×) !~ |
| large/zip-deflate t | 400 MB | 1.01 s !~ | 935 ms (0.93×) !~ |
| large/7z-lzma2 x | 400 MB | 894 ms | 908 ms (1.02×) |
| large/7z-lzma2 t | 400 MB | 877 ms ! | 856 ms (0.98×) ! |
| random/tar x | 256 MB | 106 ms ! | 106 ms (1.00×) ! |
| random/tar.gz x | 256 MB | 91 ms ! | 94 ms (1.04×) ! |
| random/zip-stored x | 256 MB | 149 ms !~ | 151 ms (1.01×) ! |
| random/7z-lzma2 x | 256 MB | 316 ms ! | 259 ms (0.82×) ! |
| mixed/tar x | 252 MB | 733 ms ! | 736 ms (1.00×) ! |
| mixed/tar.gz x | 252 MB | 939 ms !~ | 880 ms (0.94×) !~ |
| mixed/zip-deflate x | 252 MB | 795 ms ~ | 682 ms (0.86×) |
| mixed/zip-stored x | 252 MB | 599 ms | 609 ms (1.02×) |
| mixed/7z-lzma2 x | 252 MB | 1.56 s ! | 1.53 s (0.98×) ! |
| mixed/7z-lzma2-blocks x | 252 MB | 1.09 s ! | 1.02 s (0.93×) !~ |
| parts/7z-lzma2 x | 400 MB | 900 ms ! | 880 ms (0.98×) ! |
| parts/7z-lzma2 t | 400 MB | 861 ms ! | 831 ms (0.96×) ! |
| parts/7z-lzma2-blocks x | 400 MB | 545 ms ! | 545 ms (1.00×) ! |
| parts/7z-lzma2-blocks t | 400 MB | 523 ms ! | 522 ms (1.00×) ! |
| parts/7z-lzma2-256m x | 400 MB | 3.59 s ! | 3.47 s (0.97×) ! |
| parts/7z-lzma2-256m t | 400 MB | 3.13 s ! | 2.81 s (0.90×) ! |
| ppmd/7z-ppmd t | 32 MB | 4.07 s !~ | 4.13 s (1.01×) !~ |
| rar-multi-lzss/rar x | 19 MB | 23 ms ! | 23 ms (1.01×) ! |
| rar-multi-lzss/rar t | 19 MB | 19 ms ! | 19 ms (1.01×) ! |
| rar-ppmd-solid/rar x | 1.6 MB | 47 ms ! | 46 ms (0.98×) !~ |
| rar-ppmd-solid/rar t | 1.6 MB | 45 ms ! | 46 ms (1.02×) ! |
| rar-multivolume/rar x | 230 MB | 112 ms !~ | 103 ms (0.92×) !~ |
| rar-multivolume/rar t | 230 MB | 65 ms ! | 65 ms (1.00×) ! |
| rar-filtered/rar x | 1.1 MB | 20 ms ! | 19 ms (0.94×) ! |
| rar-filtered/rar t | 1.1 MB | 19 ms ! | 18 ms (0.96×) ! |

## Every figure

| Case | Tool | Median | Least | Most | Middle half | CPU | Peak memory | Threads | Runs | Flags |
|---|---|---|---|---|---|---|---|---|---|---|
| small/tar x | main | 1.78 s | 1.75 s | 2.80 s | 26% | 2.34 s | 73 MB | 21 | 5 | busy noisy |
| small/tar x | tuned | 1.76 s | 1.74 s | 1.87 s | 5% | 2.06 s | 41 MB | 21 | 5 | busy |
| small/tar.gz x | main | 1.81 s | 1.76 s | 2.36 s | 4% | 2.23 s | 74 MB | 21 | 7 | busy |
| small/tar.gz x | tuned | 1.77 s | 1.73 s | 1.81 s | 2% | 2.38 s | 42 MB | 21 | 7 | busy |
| small/zip-deflate x | main | 1.81 s | 1.74 s | 2.20 s | 5% | 2.16 s | 11 MB | 21 | 7 | busy |
| small/zip-deflate x | tuned | 1.85 s | 1.78 s | 2.56 s | 4% | 2.38 s | 11 MB | 21 | 7 | busy |
| small/zip-stored x | main | 1.86 s | 1.82 s | 1.91 s | 1% | 2.22 s | 10 MB | 21 | 5 | busy |
| small/zip-stored x | tuned | 1.79 s | 1.75 s | 1.89 s | 4% | 2.36 s | 10 MB | 21 | 5 | busy |
| small/7z-lzma2 x | main | 1.90 s | 1.81 s | 3.39 s | 5% | 2.48 s | 100 MB | 21 | 7 | busy |
| small/7z-lzma2 x | tuned | 1.89 s | 1.84 s | 2.51 s | 3% | 2.42 s | 66 MB | 21 | 7 | busy |
| small/7z-lzma2-blocks x | main | 1.93 s | 1.86 s | 2.30 s | 10% | 2.56 s | 100 MB | 21 | 7 | busy |
| small/7z-lzma2-blocks x | tuned | 1.99 s | 1.88 s | 2.70 s | 6% | 2.47 s | 66 MB | 21 | 7 | busy |
| large/tar x | main | 141 ms | 136 ms | 193 ms | 13% | 250 ms | 24 MB | 21 | 7 | busy noisy |
| large/tar x | tuned | 140 ms | 125 ms | 147 ms | 5% | 234 ms | 24 MB | 6 | 7 | busy |
| large/tar t | main | 73 ms | 59 ms | 95 ms | 18% | 62 ms | 7.6 MB | 5 | 15 | busy noisy |
| large/tar t | tuned | 68 ms | 59 ms | 94 ms | 26% | 78 ms | 7.6 MB | 5 | 15 | busy noisy |
| large/tar.gz x | main | 846 ms | 783 ms | 1.01 s | 21% | 1.05 s | 9.2 MB | 21 | 7 | noisy |
| large/tar.gz x | tuned | 839 ms | 782 ms | 956 ms | 10% | 938 ms | 8.5 MB | 6 | 7 | noisy |
| large/tar.gz t | main | 946 ms | 806 ms | 1.03 s | 15% | 922 ms | 7.7 MB | 5 | 7 | busy noisy |
| large/tar.gz t | tuned | 880 ms | 804 ms | 967 ms | 9% | 875 ms | 7.7 MB | 5 | 7 | busy |
| large/zip-deflate x | main | 1.11 s | 1.01 s | 1.26 s | 8% | 1.11 s | 8.6 MB | 5 | 7 | busy |
| large/zip-deflate x | tuned | 1.09 s | 842 ms | 1.12 s | 13% | 1.09 s | 8.6 MB | 5 | 7 | busy noisy |
| large/zip-deflate t | main | 1.01 s | 764 ms | 1.07 s | 18% | 1.00 s | 8.4 MB | 5 | 7 | busy noisy |
| large/zip-deflate t | tuned | 935 ms | 786 ms | 1.02 s | 10% | 938 ms | 8.4 MB | 5 | 7 | busy noisy |
| large/7z-lzma2 x | main | 894 ms | 880 ms | 954 ms | 2% | 4.89 s | 640 MB | 28 | 7 |  |
| large/7z-lzma2 x | tuned | 908 ms | 874 ms | 1.22 s | 6% | 4.84 s | 563 MB | 12 | 7 |  |
| large/7z-lzma2 t | main | 877 ms | 815 ms | 910 ms | 2% | 5.02 s | 640 MB | 12 | 7 | busy |
| large/7z-lzma2 t | tuned | 856 ms | 802 ms | 886 ms | 6% | 4.92 s | 564 MB | 11 | 7 | busy |
| random/tar x | main | 106 ms | 88 ms | 123 ms | 9% | 156 ms | 24 MB | 21 | 15 | busy |
| random/tar x | tuned | 106 ms | 96 ms | 120 ms | 6% | 156 ms | 24 MB | 6 | 15 | busy |
| random/tar.gz x | main | 91 ms | 87 ms | 106 ms | 3% | 172 ms | 24 MB | 21 | 15 | busy |
| random/tar.gz x | tuned | 94 ms | 88 ms | 99 ms | 6% | 156 ms | 24 MB | 6 | 15 | busy |
| random/zip-stored x | main | 149 ms | 133 ms | 172 ms | 12% | 141 ms | 8.4 MB | 5 | 15 | busy noisy |
| random/zip-stored x | tuned | 151 ms | 126 ms | 165 ms | 8% | 141 ms | 8.4 MB | 5 | 15 | busy |
| random/7z-lzma2 x | main | 316 ms | 300 ms | 342 ms | 7% | 531 ms | 362 MB | 25 | 7 | busy |
| random/7z-lzma2 x | tuned | 259 ms | 249 ms | 268 ms | 3% | 438 ms | 341 MB | 9 | 7 | busy |
| mixed/tar x | main | 733 ms | 697 ms | 802 ms | 9% | 1.16 s | 73 MB | 21 | 7 | busy |
| mixed/tar x | tuned | 736 ms | 676 ms | 968 ms | 10% | 1.11 s | 41 MB | 21 | 7 | busy |
| mixed/tar.gz x | main | 939 ms | 897 ms | 1.46 s | 19% | 1.45 s | 73 MB | 21 | 7 | busy noisy |
| mixed/tar.gz x | tuned | 880 ms | 858 ms | 1.02 s | 13% | 1.38 s | 41 MB | 21 | 7 | busy noisy |
| mixed/zip-deflate x | main | 795 ms | 690 ms | 1.73 s | 45% | 1.62 s | 377 MB | 21 | 7 | noisy |
| mixed/zip-deflate x | tuned | 682 ms | 666 ms | 1.13 s | 10% | 1.64 s | 35 MB | 21 | 7 |  |
| mixed/zip-stored x | main | 599 ms | 590 ms | 1.02 s | 6% | 1.20 s | 26 MB | 21 | 7 |  |
| mixed/zip-stored x | tuned | 609 ms | 595 ms | 1.73 s | 10% | 1.23 s | 26 MB | 21 | 7 |  |
| mixed/7z-lzma2 x | main | 1.56 s | 1.51 s | 1.90 s | 5% | 3.58 s | 461 MB | 25 | 7 | busy |
| mixed/7z-lzma2 x | tuned | 1.53 s | 1.49 s | 1.62 s | 3% | 3.48 s | 419 MB | 25 | 7 | busy |
| mixed/7z-lzma2-blocks x | main | 1.09 s | 1.00 s | 1.18 s | 7% | 3.83 s | 261 MB | 29 | 7 | busy |
| mixed/7z-lzma2-blocks x | tuned | 1.02 s | 993 ms | 1.31 s | 14% | 3.72 s | 206 MB | 29 | 7 | busy noisy |
| parts/7z-lzma2 x | main | 900 ms | 884 ms | 963 ms | 3% | 5.22 s | 642 MB | 28 | 7 | busy |
| parts/7z-lzma2 x | tuned | 880 ms | 868 ms | 1.05 s | 3% | 5.08 s | 566 MB | 15 | 7 | busy |
| parts/7z-lzma2 t | main | 861 ms | 841 ms | 884 ms | 2% | 4.86 s | 641 MB | 12 | 7 | busy |
| parts/7z-lzma2 t | tuned | 831 ms | 821 ms | 859 ms | 2% | 4.77 s | 566 MB | 11 | 7 | busy |
| parts/7z-lzma2-blocks x | main | 545 ms | 537 ms | 560 ms | 3% | 5.34 s | 241 MB | 31 | 7 | busy |
| parts/7z-lzma2-blocks x | tuned | 545 ms | 536 ms | 554 ms | 1% | 5.41 s | 227 MB | 22 | 7 | busy |
| parts/7z-lzma2-blocks t | main | 523 ms | 520 ms | 548 ms | 1% | 5.02 s | 224 MB | 15 | 7 | busy |
| parts/7z-lzma2-blocks t | tuned | 522 ms | 519 ms | 550 ms | 1% | 5.00 s | 227 MB | 15 | 7 | busy |
| parts/7z-lzma2-256m x | main | 3.59 s | 3.28 s | 3.73 s | 2% | 5.81 s | 1036 MB | 23 | 5 | busy |
| parts/7z-lzma2-256m x | tuned | 3.47 s | 3.46 s | 3.50 s | 0% | 5.61 s | 707 MB | 9 | 5 | busy |
| parts/7z-lzma2-256m t | main | 3.13 s | 2.87 s | 3.28 s | 9% | 4.94 s | 1035 MB | 7 | 5 | busy |
| parts/7z-lzma2-256m t | tuned | 2.81 s | 2.76 s | 3.15 s | 7% | 4.47 s | 707 MB | 6 | 5 | busy |
| ppmd/7z-ppmd t | main | 4.07 s | 3.35 s | 4.32 s | 19% | 4.03 s | 200 MB | 5 | 5 | busy noisy |
| ppmd/7z-ppmd t | tuned | 4.13 s | 3.26 s | 4.29 s | 21% | 4.11 s | 200 MB | 5 | 5 | busy noisy |
| rar-multi-lzss/rar x | main | 23 ms | 20 ms | 25 ms | 5% | 31 ms | 22 MB | 29 | 15 | busy |
| rar-multi-lzss/rar x | tuned | 23 ms | 20 ms | 25 ms | 7% | 16 ms | 21 MB | 5 | 15 | busy |
| rar-multi-lzss/rar t | main | 19 ms | 17 ms | 21 ms | 11% | 16 ms | 12 MB | 5 | 15 | busy |
| rar-multi-lzss/rar t | tuned | 19 ms | 17 ms | 21 ms | 7% | 16 ms | 12 MB | 5 | 15 | busy |
| rar-ppmd-solid/rar x | main | 47 ms | 44 ms | 51 ms | 6% | 47 ms | 16 MB | 29 | 15 | busy |
| rar-ppmd-solid/rar x | tuned | 46 ms | 41 ms | 51 ms | 13% | 47 ms | 15 MB | 15 | 15 | busy noisy |
| rar-ppmd-solid/rar t | main | 45 ms | 40 ms | 47 ms | 7% | 31 ms | 14 MB | 13 | 15 | busy |
| rar-ppmd-solid/rar t | tuned | 46 ms | 38 ms | 48 ms | 10% | 47 ms | 14 MB | 13 | 15 | busy |
| rar-multivolume/rar x | main | 112 ms | 88 ms | 122 ms | 20% | 234 ms | 31 MB | 37 | 15 | busy noisy |
| rar-multivolume/rar x | tuned | 103 ms | 88 ms | 115 ms | 20% | 172 ms | 30 MB | 24 | 15 | busy noisy |
| rar-multivolume/rar t | main | 65 ms | 57 ms | 69 ms | 4% | 172 ms | 13 MB | 21 | 15 | busy |
| rar-multivolume/rar t | tuned | 65 ms | 61 ms | 67 ms | 4% | 172 ms | 13 MB | 21 | 15 | busy |
| rar-filtered/rar x | main | 20 ms | 18 ms | 22 ms | 9% | 16 ms | 16 MB | 5 | 15 | busy |
| rar-filtered/rar x | tuned | 19 ms | 16 ms | 21 ms | 10% | 16 ms | 15 MB | 5 | 15 | busy |
| rar-filtered/rar t | main | 19 ms | 15 ms | 20 ms | 11% | 16 ms | 14 MB | 4 | 15 | busy |
| rar-filtered/rar t | tuned | 18 ms | 15 ms | 20 ms | 6% | 16 ms | 14 MB | 4 | 15 | busy |

## Archives

| Archive | Files | Unpacked | Packed | Written by |
|---|---|---|---|---|
| small/tar | 5000 | 19 MB | 23 MB | the testkit |
| small/tar.gz | 5000 | 19 MB | 9.3 MB | the testkit |
| small/zip-deflate | 5000 | 19 MB | 11 MB | the testkit |
| small/zip-stored | 5000 | 19 MB | 20 MB | the testkit |
| small/7z-lzma2 | 5000 | 19 MB | 6.0 MB | 7-Zip |
| small/7z-lzma2-blocks | 5000 | 19 MB | 6.0 MB | 7-Zip |
| large/tar | 1 | 400 MB | 400 MB | the testkit |
| large/tar.gz | 1 | 400 MB | 180 MB | the testkit |
| large/zip-deflate | 1 | 400 MB | 180 MB | the testkit |
| large/7z-lzma2 | 1 | 400 MB | 118 MB | 7-Zip |
| random/tar | 1 | 256 MB | 256 MB | the testkit |
| random/tar.gz | 1 | 256 MB | 256 MB | the testkit |
| random/zip-stored | 1 | 256 MB | 256 MB | the testkit |
| random/7z-lzma2 | 1 | 256 MB | 256 MB | 7-Zip |
| mixed/tar | 2088 | 252 MB | 253 MB | the testkit |
| mixed/tar.gz | 2088 | 252 MB | 159 MB | the testkit |
| mixed/zip-deflate | 2088 | 252 MB | 160 MB | the testkit |
| mixed/zip-stored | 2088 | 252 MB | 252 MB | the testkit |
| mixed/7z-lzma2 | 2088 | 252 MB | 133 MB | 7-Zip |
| mixed/7z-lzma2-blocks | 2088 | 252 MB | 133 MB | 7-Zip |
| parts/7z-lzma2 | 40 | 400 MB | 120 MB | 7-Zip |
| parts/7z-lzma2-blocks | 40 | 400 MB | 120 MB | 7-Zip |
| parts/7z-lzma2-256m | 40 | 400 MB | 115 MB | 7-Zip |
| ppmd/7z-ppmd | 8 | 32 MB | 7.3 MB | 7-Zip |
| rar-multi-lzss/rar | 1 | 19 MB | 0.0 MB | RAR (a sample of another project) |
| rar-ppmd-solid/rar | 7 | 1.6 MB | 0.2 MB | RAR (a sample of another project) |
| rar-multivolume/rar | 4 | 230 MB | 0.2 MB | RAR (a sample of another project); its symbolic link is left out |
| rar-filtered/rar | 1 | 1.1 MB | 0.1 MB | RAR (a sample of another project) |
