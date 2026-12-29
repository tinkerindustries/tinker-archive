# tinker-archive

Extract-only archive tool: Rust engine, CLI (`tka`) and Slint GUI. MIT licensed.
Read `docs/PLAN.md` before changing anything: it holds the architecture, the safety rules and the phases.

## Rules
- Extract only. Never add archive creation to shipped code. Tests may create archives.
- Every byte written to disk goes through the core extraction sink. A backend never opens an output file itself.
- Archive contents are untrusted: no panics, no unbounded allocation from a header field, no trusted lengths.
- `unsafe` needs a `// SAFETY:` comment and a reason it is worth having.
- Shipped dependencies must be MIT-compatible (MIT, Apache-2.0, BSD, Zlib, and similar). No GPL or UnRAR-licensed code in
  shipped crates. Slint, used under its royalty-free licence, is the one exception. UnRAR may be a dev-dependency only.
- Never log a password or put one in an error message.
- Speed claims need a measurement from the bench harness, with the machine and command recorded.

## Checks (all must pass before a PR)
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked

There is no CI, by choice. Do not add GitHub Actions. See "Validation" in `docs/PLAN.md`.

## Workflow
One branch and one PR into `main` per phase, squash merged. Update the phase's status in `docs/PLAN.md` in the same PR.
