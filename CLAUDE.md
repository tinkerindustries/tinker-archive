# tinker-archive

Extract-only archive tool: Rust engine, CLI (`tka`) and Slint GUI. MIT licensed.
Read `docs/PLAN.md` before changing anything: it holds the architecture, the safety rules and the phases.

## Rules
- Extract only. Never add archive creation to shipped code. Tests may create archives, except RAR ones: no part of this
  project, tests and tools included, may ever create a RAR archive.
- Every byte written to disk goes through the core extraction sink. A backend never opens an output file itself.
- Archive contents are untrusted: no panics, no unbounded allocation from a header field, no trusted lengths.
- `unsafe` needs a `// SAFETY:` comment and a reason it is worth having. C++ is in `crates/unrar` only.
- Shipped dependencies must be MIT-compatible (MIT, Apache-2.0, BSD, Zlib, and similar). No GPL code in shipped crates.
  There are three exceptions, each under its own licence: Slint (its royalty-free licence), the official UnRAR source
  (`crates/unrar`, behind the `rar` feature, without which everything else still builds), and KDE's `blur.xml`
  (LGPL-2.1-or-later). winit generates bindings from that file into every program that can run on Wayland, through
  `wayland-protocols-plasma`, a crate that calls itself MIT. It is not GPL, and our complete source is available, which is
  what the LGPL asks for so that people can relink. Its text stays in the licence notices.
- UnRAR has two conditions. Never use it to build a RAR compressor or to re-create the compression algorithm. Keep its
  licence paragraph in `crates/unrar/LICENSE.md` and in the comments of the code around it, and ship that file with any
  binary that has RAR support. Do not change the files in `crates/unrar/vendor` unless there is no other way, and then say
  that they are changed.
- Never log a password or put one in an error message.
- Speed claims need a measurement from the bench harness, with the machine and command recorded.

## Checks (all must pass before a PR)
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked

And the same without RAR support:

    cargo clippy --workspace --all-targets --locked --no-default-features -- -D warnings
    cargo test --workspace --locked --no-default-features

`--workspace` compiles `crates/unrar` even then. On a machine without a C++ compiler, put these in its place:
`-p tinker-archive-core -p tinker-archive-cli -p tinker-archive-testkit`. ZIP and zstd still need a C compiler.

`crates/gui` needs Rust 1.95 and, on Linux, `pkg-config` and `libfontconfig-dev`. It is not a default member, so a plain
`cargo build` leaves it out.

There is no CI, by choice. Do not add GitHub Actions. See "Validation" in `docs/PLAN.md`.

## Workflow
One branch and one PR into `main` per phase, squash merged. Update the phase's status in `docs/PLAN.md` in the same PR.
