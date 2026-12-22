//! Decompress the streams of an install image, and check each one against
//! its SHA-1. The image is a WIM or ESD file, or the install image of a
//! Windows ISO.
//!
//!     cargo run --release -p burnout-wim --example wim_check -- <iso, wim or esd> [count]
//!
//! It checks the metadata of each edition, and then the first `count` other
//! streams in the order of the file, 200 by default. A count of `all` checks
//! each stream.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::process::ExitCode;
use std::time::Instant;

use burnout_core::{Error, TreePath};
use burnout_iso::IsoSource;
use burnout_wim::sha1::{hex, Sha1};
use burnout_wim::{read_blobs, read_wim, BlobReader, BlobRequest};

mod install_image;
use install_image::install_path;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(iso) = args.first() else {
        eprintln!("usage: wim_check <iso, wim or esd> [count|all]");
        return ExitCode::from(2);
    };
    let count = match args.get(1).map(String::as_str) {
        None => 200,
        Some("all") => usize::MAX,
        Some(n) => match n.parse() {
            Ok(count) => count,
            Err(error) => {
                eprintln!("wim_check: invalid count: {error}");
                return ExitCode::from(2);
            }
        },
    };
    match run(iso, count) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("wim_check: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(image: &str, count: usize) -> burnout_core::Result<bool> {
    let mut input = File::open(image)?;
    let mut magic = [0u8; 8];
    let is_wim = input.read_exact(&mut magic).is_ok() && &magic == b"MSWIM\0\0\0";
    input.seek(SeekFrom::Start(0))?;
    if is_wim {
        return check(input, image, count);
    }
    let source = IsoSource::new(input, image)?.ok_or_else(|| Error::Image {
        path: image.to_string(),
        detail: "not an ISO or WIM".into(),
    })?;
    let path = install_path(&source, &["sources/install.wim", "sources/install.esd"])?
        .unwrap_or_else(|| TreePath::new("sources/install.wim").unwrap());
    check(source.open_file(&path)?, path.as_str(), count)
}

fn check(mut file: impl Read + Seek, name: &str, count: usize) -> burnout_core::Result<bool> {
    let wim = read_wim(&mut file, name)?;
    let mut blobs = read_blobs(&mut file, &wim.header, name)?;
    // In the order of the file, so each chunk of a solid resource is
    // decompressed once.
    blobs.sort_by_key(|b| {
        let solid = b.solid.as_ref().and_then(|r| r.first()).map(|r| r.offset);
        (
            !b.is_metadata(),
            solid.unwrap_or(b.resource.offset),
            b.resource.offset,
        )
    });
    println!(
        "{}: {} editions, {} streams, {}, chunks of {}",
        name,
        wim.editions.len(),
        blobs.len(),
        wim.header.compression().name(),
        wim.header.chunk_bytes
    );
    let metadata = blobs.iter().filter(|b| b.is_metadata()).count();
    let solid = blobs.iter().filter(|b| b.solid.is_some()).count();
    println!("{solid} streams are in solid resources");
    let mut streams = BlobReader::new();
    let (mut checked, mut bad, mut bytes) = (0usize, 0usize, 0u64);
    let start = Instant::now();
    for blob in blobs.iter().take(metadata.saturating_add(count)) {
        let mut digest = Sha1::new();
        streams.copy_blob(
            &mut file,
            BlobRequest {
                header: &wim.header,
                blob,
                name,
            },
            &mut digest,
        )?;
        bytes += digest.bytes_hashed();
        checked += 1;
        let digest = digest.finish();
        if digest != blob.hash {
            bad += 1;
            println!(
                "BAD  stream at byte {}: SHA-1 {} and not {}",
                blob.resource.offset,
                hex(&digest),
                hex(&blob.hash)
            );
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    println!(
        "checked {checked} streams ({metadata} of metadata), {bytes} bytes, in {seconds:.1} s; {bad} bad"
    );
    Ok(bad == 0)
}

#[cfg(test)]
#[test]
fn digest_is_independent_of_write_boundaries() {
    let mut digest = Sha1::new();
    use std::io::Write;
    digest.write_all(b"part ").unwrap();
    digest.write_all(b"two").unwrap();
    digest.flush().unwrap();
    assert_eq!(digest.bytes_hashed(), 8);
    assert_eq!(digest.finish(), burnout_wim::sha1::sha1(b"part two"));
}
