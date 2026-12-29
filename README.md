# tinker-archive

A very fast archive extractor for Windows, macOS and Linux, with a command line and a desktop app.

It opens **ZIP, tar, gzip, 7z and RAR**. It only extracts: it does not create archives.

> Early development. See [docs/PLAN.md](docs/PLAN.md) for what is built and what is next.

## Licence

tinker-archive's own code is MIT: see [LICENSE](LICENSE).

**Reading RAR uses the official UnRAR source, which is not MIT.** It is in [`crates/unrar`](crates/unrar) under
[its own licence](crates/unrar/LICENSE.md), which among other things forbids using it to build a RAR compressor. A binary
built with RAR support, which is the default, is distributed under both, and that file goes with it.

To build without it, so that everything is MIT-compatible and RAR files are reported as unsupported:

    cargo build --release -p tinker-archive-cli --no-default-features

Building with RAR needs a C++ compiler: Visual Studio's build tools, Xcode's command line tools, or g++.
