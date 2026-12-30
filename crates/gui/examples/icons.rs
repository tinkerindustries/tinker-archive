//! Makes the `.ico`, `.icns` and PNG files of `packaging/icons` from the drawings of the design
//! (docs/design/packaging.md, section 6). Their output is committed, so a release does not depend on drawing.
//!
//!     cargo run -p tinker-archive-gui --example icons

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use resvg::{tiny_skia, usvg};

/// A picture: straight RGBA, from the top.
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// The archive types with an icon of their own.
const TYPES: [&str; 5] = ["zip", "7z", "rar", "tar", "gz"];
/// The sizes of an `.ico`.
const ICO: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
/// The app's PNG files, for the Linux icon theme.
const PNG: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

struct Drawings {
    design: PathBuf,
}

impl Drawings {
    /// Which drawing is used at which size: the table of section 6.
    fn app(&self, size: u32) -> PathBuf {
        match size {
            16 | 20 | 24 => self.design.join(format!("packaging/icons/app-{size}.svg")),
            _ => self.design.join("gui/app-icon.svg"),
        }
    }

    fn file(&self, kind: &str, size: u32) -> PathBuf {
        let name = match size {
            16 | 20 | 24 => format!("packaging/icons/file-{size}.svg"),
            _ => format!("packaging/icons/file-{kind}.svg"),
        };
        self.design.join(name)
    }

    /// macOS has a margin of its own, and a drawing of its own at 16 pixels.
    fn mac(&self, size: u32) -> PathBuf {
        let name = if size == 16 {
            "packaging/icons/app-macos-16.svg"
        } else {
            "packaging/icons/app-macos.svg"
        };
        self.design.join(name)
    }
}

/// Draws an SVG `scale` times its own size.
fn draw(path: &Path, scale: impl Fn(f32) -> f32) -> Result<Picture, Box<dyn Error>> {
    let data = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default())?;
    let size = tree.size();
    let scale = scale(size.width());
    let (width, height) = (
        (size.width() * scale).round() as u32,
        (size.height() * scale).round() as u32,
    );
    let mut pixmap = tiny_skia::Pixmap::new(width, height).ok_or("no size to draw")?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let rgba = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    Ok(Picture {
        width,
        height,
        rgba,
    })
}

fn square(path: &Path, size: u32) -> Result<Picture, Box<dyn Error>> {
    draw(path, |width| size as f32 / width)
}

fn png_of(picture: &Picture) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&picture.rgba)?;
    writer.finish()?;
    Ok(out)
}

/// A 32-bit bitmap as an `.ico` holds it: no file header, the height twice over, lines from the bottom, and a mask
/// of one bit for each pixel after it, for what cannot read the alpha.
fn bitmap_of(picture: &Picture) -> Vec<u8> {
    let (width, height) = (picture.width, picture.height);
    let mut out = Vec::new();
    out.extend(40u32.to_le_bytes());
    out.extend(width.to_le_bytes());
    out.extend((height * 2).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0; 24]);
    let line = width as usize * 4;
    for row in picture.rgba.chunks_exact(line).rev() {
        for pixel in row.as_chunks::<4>().0 {
            out.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
    }
    let mask_line = width.div_ceil(32) as usize * 4;
    for row in picture.rgba.chunks_exact(line).rev() {
        let mut bits = vec![0u8; mask_line];
        for (at, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] == 0 {
                bits[at / 8] |= 0x80 >> (at % 8);
            }
        }
        out.extend(bits);
    }
    out
}

/// Only the 256 pixel picture is a PNG: every tool reads bitmaps.
fn ico(pictures: &[Picture]) -> Result<Vec<u8>, Box<dyn Error>> {
    let images = pictures
        .iter()
        .map(|p| {
            if p.width >= 256 {
                png_of(p)
            } else {
                Ok(bitmap_of(p))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    out.extend([0, 0, 1, 0]);
    out.extend(u16::try_from(images.len())?.to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (picture, image) in pictures.iter().zip(&images) {
        // 0 stands for 256.
        let side = |n: u32| u8::try_from(n).unwrap_or(0);
        out.extend([side(picture.width), side(picture.height), 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend(u32::try_from(image.len())?.to_le_bytes());
        out.extend(u32::try_from(offset)?.to_le_bytes());
        offset += image.len();
    }
    out.extend(images.concat());
    Ok(out)
}

/// The small pictures of an `.icns`: `ARGB`, then each channel packed. A byte below 128 says that that many and one
/// more follow as they are, which is all that is used here.
fn argb_of(picture: &Picture) -> Vec<u8> {
    let mut out = b"ARGB".to_vec();
    for channel in [3, 0, 1, 2] {
        let values: Vec<u8> = picture
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[channel])
            .collect();
        for run in values.chunks(128) {
            out.push((run.len() - 1) as u8);
            out.extend(run);
        }
    }
    out
}

/// An `.icns` with the sizes 16 to 512, each at 1x and 2x, from the drawing `source` gives for each.
fn icns(source: impl Fn(u32) -> PathBuf) -> Result<Vec<u8>, Box<dyn Error>> {
    // The type's code, the pixels, and whether it is the 16 pixel icon or a larger one at twice the size.
    let entries: [(&[u8; 4], u32, u32); 10] = [
        (b"ic04", 16, 16),
        (b"ic11", 32, 32),
        (b"ic05", 32, 32),
        (b"ic12", 64, 64),
        (b"ic07", 128, 128),
        (b"ic13", 256, 256),
        (b"ic08", 256, 256),
        (b"ic14", 512, 512),
        (b"ic09", 512, 512),
        (b"ic10", 1024, 1024),
    ];
    let mut body = Vec::new();
    for (code, pixels, drawing) in entries {
        let picture = square(&source(drawing), pixels)?;
        let data = if matches!(code, b"ic04" | b"ic05") {
            argb_of(&picture)
        } else {
            png_of(&picture)?
        };
        body.extend(code);
        body.extend(u32::try_from(data.len() + 8)?.to_be_bytes());
        body.extend(data);
    }
    let mut out = b"icns".to_vec();
    out.extend(u32::try_from(body.len() + 8)?.to_be_bytes());
    out.extend(body);
    Ok(out)
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let drawings = Drawings {
        design: root.join("docs/design"),
    };
    let out = root.join("packaging/icons");
    fs::create_dir_all(&out)?;
    let write = |name: String, data: Vec<u8>| -> Result<(), Box<dyn Error>> {
        fs::write(out.join(&name), data)?;
        println!("packaging/icons/{name}");
        Ok(())
    };

    let app = ICO
        .iter()
        .map(|&size| square(&drawings.app(size), size))
        .collect::<Result<Vec<_>, _>>()?;
    write("tinker-archive.ico".to_owned(), ico(&app)?)?;
    write("tinker-archive.icns".to_owned(), icns(|s| drawings.mac(s))?)?;
    for size in PNG {
        write(
            format!("app-{size}.png"),
            png_of(&square(&drawings.app(size), size)?)?,
        )?;
    }
    for kind in TYPES {
        let pictures = ICO
            .iter()
            .map(|&size| square(&drawings.file(kind, size), size))
            .collect::<Result<Vec<_>, _>>()?;
        write(format!("file-{kind}.ico"), ico(&pictures)?)?;
        let mac = icns(|size| drawings.file(kind, size))?;
        write(format!("file-{kind}.icns"), mac)?;
    }
    // Inno Setup's picture, at 100, 150 and 200%.
    for percent in [100u16, 150, 200] {
        let side = drawings.design.join("packaging/icons/installer-side.svg");
        let picture = draw(&side, |_| f32::from(percent) / 100.0)?;
        write(format!("installer-side-{percent}.png"), png_of(&picture)?)?;
    }
    Ok(())
}
