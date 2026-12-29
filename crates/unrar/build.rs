//! Compiles the vendored UnRAR source and the shim over it into a static library.

use std::env;

/// Compiled on every platform. `dll.cpp` is not listed: the shim includes it.
const SOURCES: &[&str] = &[
    "archive",
    "arcread",
    "blake2s",
    "cmddata",
    "consio",
    "crc",
    "crypt",
    "encname",
    "errhnd",
    "extinfo",
    "extract",
    "filcreat",
    "file",
    "filefn",
    "filestr",
    "find",
    "getbits",
    "global",
    "hash",
    "headers",
    "largepage",
    "match",
    "options",
    "pathfn",
    "qopen",
    "rar",
    "rarvm",
    "rawread",
    "rdwrfn",
    "rijndael",
    "rs16",
    "scantree",
    "secpassword",
    "sha1",
    "sha256",
    "smallfn",
    "strfn",
    "strlist",
    "system",
    "threadpool",
    "timefn",
    "ui",
    "unicode",
    "unpack",
    "volume",
];

/// What UnRARDll.vcxproj adds, and what the makefile's library adds.
const WINDOWS_SOURCES: &[&str] = &["isnt", "motw", "rs"];
const UNIX_SOURCES: &[&str] = &["list", "resource"];

fn main() {
    println!("cargo:rerun-if-changed=vendor/unrar");
    println!("cargo:rerun-if-changed=cpp/shim.cpp");

    let windows = env::var_os("CARGO_CFG_WINDOWS").is_some();
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .include("vendor/unrar")
        // The warnings are upstream's, and the source is not to be changed.
        .warnings(false)
        .define("RARDLL", None)
        .file("cpp/shim.cpp");
    let platform = if windows {
        WINDOWS_SOURCES
    } else {
        UNIX_SOURCES
    };
    for name in SOURCES.iter().chain(platform) {
        build.file(format!("vendor/unrar/{name}.cpp"));
    }

    if build.get_compiler().is_like_msvc() {
        build
            .define("UNRAR", None)
            .define("SILENT", None)
            // Exceptions are how UnRAR reports errors.
            .flag("/EHsc")
            // Stack buffer overrun checks, and the stricter checks of `/sdl`:
            // more buffers guarded, members zeroed, freed pointers spoilt.
            .flag("/GS")
            .flag("/sdl")
            // Which would also make errors of the advice against `getenv` and
            // other calls in the source, which is not to be changed.
            .flag("/wd4996");
    } else {
        build
            .std("c++11")
            .define("_FILE_OFFSET_BITS", "64")
            .define("_LARGEFILE_SOURCE", None)
            .define("RAR_SMP", None)
            .flag("-pthread")
            .flag("-fexceptions")
            // UnRAR reads and writes its byte buffers through wider types,
            // which gcc and clang may otherwise take for unrelated memory.
            // MSVC never does. It costs no speed: see docs/benchmarks.md.
            .flag("-fno-strict-aliasing")
            .flag_if_supported("-fstack-protector-strong")
            .flag_if_supported("-fstack-clash-protection");
        // Needs optimisation to do anything, and warns without it.
        if env::var("OPT_LEVEL").is_ok_and(|level| level != "0") {
            build
                .flag("-U_FORTIFY_SOURCE")
                .define("_FORTIFY_SOURCE", "2");
        }
    }

    // For testing: `TKA_UNRAR_SANITIZE=address` (or `address,undefined` with
    // gcc and clang). Linking then needs the sanitiser's runtime: see
    // docs/rar.md.
    println!("cargo:rerun-if-env-changed=TKA_UNRAR_SANITIZE");
    if let Ok(sanitize) = env::var("TKA_UNRAR_SANITIZE") {
        let flag = if build.get_compiler().is_like_msvc() {
            format!("/fsanitize={sanitize}")
        } else {
            format!("-fsanitize={sanitize}")
        };
        build.flag(&flag).debug(true);
    }
    build.compile("tka_unrar");

    if windows {
        // Registry, token, crypto and shell calls. The shim reaches none of
        // the shell ones, but the objects that hold them are linked whole.
        println!("cargo:rustc-link-lib=advapi32");
        println!("cargo:rustc-link-lib=shell32");
    }
}
