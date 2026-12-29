# 7z fixtures

Small archives, one or more per method. `crates/core/tests/sevenz_7zip.rs`
extracts each and compares the result.

## Contents

| Name | What it is |
|---|---|
| `a.txt` | `line {i} of the first file` for i in 0..200, one per line |
| `sub/b.bin` | 4096 bytes: `0xE8` where i % 16 is 0, else (i × 7) % 251 |
| `empty.txt` | empty |
| `emptydir/` | empty folder |

## Made by 7-Zip 19.00 on Windows

In a folder holding the above, with `7z a NAME a.txt sub empty.txt emptydir`
followed by:

| File | Switches |
|---|---|
| `copy.7z` | `-m0=Copy` |
| `lzma.7z` | `-m0=LZMA` |
| `lzma2.7z` | `-m0=LZMA2` |
| `ppmd.7z` | `-m0=PPMd` |
| `bzip2.7z` | `-m0=BZip2` |
| `deflate.7z` | `-m0=Deflate` |
| `deflate64.7z` | `-m0=Deflate64` |
| `bcj.7z` | `-m0=BCJ -m1=LZMA2` |
| `bcj2.7z` | `-m0=BCJ2 -m1=LZMA -m2=LZMA -m3=LZMA -mb0:1 -mb0s1:2 -mb0s2:3` |
| `delta.7z` | `-m0=Delta:4 -m1=LZMA2` |
| `arm.7z` | `-m0=ARM -m1=LZMA2` |
| `armt.7z` | `-m0=ARMT -m1=LZMA2` |
| `ppc.7z` | `-m0=PPC -m1=LZMA2` |
| `ia64.7z` | `-m0=IA64 -m1=LZMA2` |
| `sparc.7z` | `-m0=SPARC -m1=LZMA2` |
| `swap4.7z` | `-m0=Swap4 -m1=LZMA2` (not supported: the error names it) |
| `aes.7z` | `-psecret` |
| `aes-headers.7z` | `-psecret -mhe=on` |
| `nonsolid.7z` | `-ms=off` |
| `split.7z.001` to `.005` | `-m0=Copy -v2k` |

`anti.7z` is an update that records a deletion, from a folder holding `kept.txt`
(`kept` and a newline) and `sub/gone.txt`:

    7z a ../before.7z kept.txt sub
    rm sub/gone.txt
    7z u ../before.7z . -u- "-up0q3r2x2y2z1w2!anti.7z"

## Made by the testkit's writer

7-Zip 19 cannot write these methods, so `tinker-archive-testkit` does, around
streams from the methods' own libraries. Their layout as 7z, the frame headers
included, has not been checked against another program's output.

`zstd.7z`, `zstd-frames.7z`, `lz4.7z`, `lz4-frames.7z`, `brotli.7z`,
`brotli-frames.7z`, `arm64.7z`, `riscv.7z`, made by:

    cargo test -p tinker-archive-core --test sevenz_7zip -- --ignored write_fixtures
