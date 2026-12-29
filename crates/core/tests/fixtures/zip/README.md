# ZIP fixtures made by other tools

The writer in `crates/testkit` and the reader in `crates/core` were written
together, so these check the reader against archives neither had a hand in.

All hold the same files (`tests/zip_tools.rs` generates the expected bytes):
`lines.txt`, `bytes.bin`, `empty` and `sub/café π.txt`. Encrypted ones use the
password `fixture`.

| File | Made by |
|---|---|
| `7z-*.zip` | 7-Zip 19.00 on Windows 11, `7z a -tzip`, with `-mm=`, `-mem=` and `-p` as the name says |
| `python-*.zip` | Python 3.14 `zipfile`; `descriptors` and `zip64` were written to a pipe |
| `*.xz` | XZ Utils 5.6.1: plain, `--block-size=1000`, `--check=none` and `--check=sha256`; the tests wrap them as method 95 |
