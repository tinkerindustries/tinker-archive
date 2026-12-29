//! AppleDouble files: where macOS puts what an archive has no room for, such as
//! extended attributes, as `._name` beside `name`. Only one that starts as they
//! do and has its companion is taken for one.

/// How one starts: its magic number and version 2.
pub(crate) const START: [u8; 8] = [0x00, 0x05, 0x16, 0x07, 0x00, 0x02, 0x00, 0x00];
/// The shortest one can be: its header.
pub(crate) const HEADER: u64 = 26;

/// The components of a path, without those that change nothing.
fn parts(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    path.split(|&b| b == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
}

/// A path as two entries for one file both have it.
pub(crate) fn name_of(path: &[u8]) -> Vec<u8> {
    parts(path).collect::<Vec<_>>().join(&b'/')
}

/// The name of the file or folder that `path`, a `._name`, would be the
/// companion of.
pub(crate) fn companion_of(path: &[u8]) -> Option<Vec<u8>> {
    let mut parts: Vec<&[u8]> = parts(path).collect();
    let name = parts
        .pop()?
        .strip_prefix(b"._")
        .filter(|name| !name.is_empty())?;
    // `._.` is the companion of the folder it is in.
    if name != b"." {
        parts.push(name);
    }
    Some(parts.join(&b'/'))
}
