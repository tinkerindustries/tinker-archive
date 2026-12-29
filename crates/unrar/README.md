# tinker-archive-unrar

The official UnRAR source and a small, read-only Rust interface to it. **Not MIT**: see [LICENSE.md](LICENSE.md). The
rest of tinker-archive is MIT and builds without this crate (`--no-default-features`).

## The source in `vendor/unrar`

| | |
|---|---|
| Version | UnRAR 7.30 (`version.hpp`: 2026-12-11) |
| From | https://www.rarlab.com/rar/unrarsrc-7.3.3.tar.gz |
| Archive SHA-256 | `d4221a218c58be33154e0aba4249b6f5eb022e9f72fa7ba3d61906f63be8c970` |
| Changes | **none**: every file is as in the archive, byte for byte |

Keep it that way. Everything this project needs differently is in `cpp/shim.cpp`, which includes `dll.cpp` and works on
its internals. `build.rs` compiles the files that UnRAR's own DLL and library builds do.

## Updating

1. Download the new `unrarsrc` archive from https://www.rarlab.com/rar_add.htm and read the release notes at
   https://www.rarlab.com/rarnew.htm for security fixes.
2. Replace `vendor/unrar` with its contents, and update the table above.
3. Check `SOURCES` in `build.rs` against the new `makefile` and `UnRARDll.vcxproj`.
4. `cpp/shim.cpp` uses internals (`DataSet`, `Archive`, `CmdExtract`, `ErrHandler`), so read their changes. Then run the
   tests, the address sanitiser run in [docs/rar.md](../../docs/rar.md) included.

## What the interface does

- Only reads. UnRAR runs in its test mode and writes nothing; data comes back through a closure.
- UnRAR has global state, so one gate lets one thread in at a time, in turn, and a cancelled caller stops waiting.
- No C++ exception and no Rust panic crosses the boundary.
- `src/ffi.rs` and `cpp/shim.cpp` declare the same functions by hand. **Nothing checks that they agree**: change both.
