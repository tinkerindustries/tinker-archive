//! Built without the `rar` feature, which leaves UnRAR and its licence out. Run
//! with `cargo test -p tinker-archive-core --no-default-features`.

#![cfg(not(feature = "rar"))]

use std::path::Path;

use tinker_archive_core::{ErrorKind, JobContext, open};

#[test]
fn a_rar_is_recognised_and_said_to_be_unsupported() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/rar");
    for name in [
        "rarfile/rar3-subdirs.rar",
        "rarfile/rar5-subdirs.rar",
        "rarfile/rar3-old.r00",
    ] {
        let error = open(&samples.join(name), &JobContext::new())
            .err()
            .expect(name);
        assert_eq!(error.kind(), ErrorKind::UnsupportedFormat, "{name}");
    }
}
