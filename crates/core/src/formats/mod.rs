//! One module per format. Adding a format means filling in its module: it is
//! already registered here and probed by detection.

pub(crate) mod gzip;
pub(crate) mod rar;
pub(crate) mod sevenz;
pub(crate) mod tar;
pub(crate) mod zip;

use crate::archive::Backend;
use crate::detect::Format;

pub(crate) fn backend(format: Format) -> &'static dyn Backend {
    match format {
        Format::Zip => &zip::ZipBackend,
        Format::SevenZ => &sevenz::SevenZBackend,
        Format::Rar => &rar::RarBackend,
        Format::Tar | Format::TarGz => &tar::TarBackend,
        Format::Gzip => &gzip::GzipBackend,
    }
}
