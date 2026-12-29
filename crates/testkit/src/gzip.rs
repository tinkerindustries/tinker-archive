//! Writes gzip streams.

use std::io::Write;

use flate2::{Compression, GzBuilder};

/// One member holding `data`.
pub fn compress(data: &[u8]) -> Vec<u8> {
    member(GzBuilder::new(), data)
}

/// One member whose header gives `name` as the file name.
pub fn compress_named(name: &str, data: &[u8]) -> Vec<u8> {
    member(GzBuilder::new().filename(name), data)
}

/// `length` zeros, compressed about a thousand to one: a bomb.
pub fn zeros(length: u64) -> Vec<u8> {
    let mut encoder = GzBuilder::new().write(Vec::new(), Compression::best());
    let block = vec![0; 1024 * 1024];
    let mut left = length;
    while left > 0 {
        let taken = left.min(block.len() as u64) as usize;
        encoder
            .write_all(&block[..taken])
            .expect("writing to a Vec");
        left -= taken as u64;
    }
    encoder.finish().expect("writing to a Vec")
}

fn member(builder: GzBuilder, data: &[u8]) -> Vec<u8> {
    let mut encoder = builder.write(Vec::new(), Compression::default());
    encoder.write_all(data).expect("writing to a Vec");
    encoder.finish().expect("writing to a Vec")
}
