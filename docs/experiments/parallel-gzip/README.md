# Parallel gzip: the comparison

A throwaway program, kept so that the measurement in [../../benchmarks.md](../../benchmarks.md#parallel-decoding-of-one-large-gzip-stream)
can be picked up again. It is its own workspace: nothing in `tka` depends on it, and nothing here is shipped. The scripts
create gzip and tar.gz files only.

`gz-eval DECODER THREADS FILE` decodes with `zlib-rs` or `rapidgzip-core` and prints the time, the bytes and CRC-32 that
came out, and the peak memory (Windows and Linux). `NOCRC=1` leaves the program's own checksum out, for timing.

    cargo build --release
    # 27 good and damaged files, from the large sample of a full benchmark corpus
    python cases.py BENCH_DIR/corpus/full CASES
    # then, for each line of CASES/cases.tsv: gz-eval DECODER 8 CASES/name
    # The other inputs of the table
    python inputs.py INPUTS SOURCE_FOLDER PROGRAM_FOLDER
    python speed.py target/release/gz-eval BENCH_DIR/corpus/full/large/tar-gz.tar.gz INPUTS/src.tar.gz

A case passes if a `decode` row gives the stated bytes and CRC-32 and says `ok`, and a `refuse` row says `error`. Both
decoders refuse the two files with something after the last member, which `tka` accepts (`zero-padding.gz`) or warns
about (`garbage-after.gz`) by its own handling in `crates/core/src/formats/gzip.rs`.
