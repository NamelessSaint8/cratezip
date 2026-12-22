//! Apply one edition of the install image of a Windows ISO to a new NTFS
//! volume in a disk image, as Windows To Go will.
//!
//!     cargo run --release -p burnout-wim --example wim_ntfs -- <iso> <edition> <image> <GiB>
//!
//! The image gets an MBR with one NTFS partition from sector 2048. Each
//! file, directory, hard link, reparse point, named stream and security
//! descriptor of the edition goes onto the volume, and each stream is
//! decompressed into its clusters. The image is then for Windows to check.
//!
//! With WIM_NTFS_TO_GO set, the image is a drive of Windows To Go for UEFI:
//! a GPT with an EFI system partition from 1 MiB to 301 MiB, formatted
//! FAT32, with the boot files of the edition and a BCD store, and the NTFS
//! partition from 512 MiB.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::process::ExitCode;
use std::time::Instant;

use burnout_iso::IsoSource;
use burnout_wim::sha1::Digest;
use burnout_wim::{
    parse_metadata, read_blobs, read_resource, read_wim, Blob, Header, ResourceContext,
    ResourceLimits,
};

#[path = "wim_ntfs/image.rs"]
mod image;
#[path = "wim_ntfs/layout.rs"]
mod layout;
use image::DiskImage;
use layout::TreeLayout;

mod install_image;
use install_image::install_path;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [iso, edition, image, gib] = args.as_slice() else {
        eprintln!("usage: wim_ntfs <iso> <edition> <image> <GiB>");
        return ExitCode::from(2);
    };
    match run(iso, edition, image, gib) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wim_ntfs: {e}");
            ExitCode::FAILURE
        }
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct WimSource<R> {
    file: R,
    header: Header,
    name: String,
    blobs: HashMap<Digest, Blob>,
}

impl<R: Read + Seek> WimSource<R> {
    fn blob(&self, hash: &Digest) -> Option<&Blob> {
        self.blobs.get(hash)
    }

    fn bytes(
        &mut self,
        hash: Option<&Digest>,
        missing: &str,
        limit: u64,
    ) -> Result<Vec<u8>, String> {
        let Some(hash) = hash else {
            return Ok(Vec::new());
        };
        let blob = self.blobs.get(hash).ok_or(missing)?;
        if blob.resource.original_bytes > limit {
            return Err(format!("stream exceeds its {limit}-byte limit"));
        }
        read_resource(&mut self.file, &self.header, &blob.resource, &self.name).map_err(err)
    }

    fn copy(&mut self, hash: &Digest, out: &mut impl Write) -> Result<u64, String> {
        let blob = &self.blobs[hash];
        ResourceContext::new(&blob.resource, &self.name, ResourceLimits::default())
            .copy_resource(&mut self.file, &self.header, out)
            .map_err(err)?;
        Ok(blob.resource.original_bytes)
    }
}

fn run(iso: &str, edition: &str, output: &str, gib: &str) -> Result<(), String> {
    let start = Instant::now();
    let edition = edition.parse::<usize>().map_err(err)?;
    let image = DiskImage::new(output, gib.parse().map_err(err)?, edition)?;
    let index = edition.checked_sub(1).ok_or("no such edition")?;
    let source = IsoSource::new(File::open(iso).map_err(err)?, iso)
        .map_err(err)?
        .ok_or("not an ISO")?;
    let path = install_path(&source, &["sources/install.wim"])
        .map_err(err)?
        .ok_or("no sources/install.wim")?;
    let name = path.as_str();
    let wim = read_wim(source.open_file(&path).map_err(err)?, name).map_err(err)?;
    let info = wim.editions.get(index).ok_or("no such edition")?;
    let mut file = source.open_file(&path).map_err(err)?;
    let blobs = read_blobs(&mut file, &wim.header, name).map_err(err)?;
    let mut metas: Vec<&Blob> = blobs.iter().filter(|b| b.is_metadata()).collect();
    metas.sort_by_key(|b| b.resource.offset);
    let meta = metas.get(index).ok_or("no such edition")?;
    let bytes = read_resource(&mut file, &wim.header, &meta.resource, name).map_err(err)?;
    let tree = parse_metadata(&bytes)?;
    println!(
        "edition {edition}, {}: {} entries, {} descriptors",
        info.shown_name(),
        tree.entries.len(),
        tree.security.len()
    );
    let mut input = WimSource {
        file,
        header: wim.header,
        name: name.to_string(),
        blobs: blobs.into_iter().map(|b| (b.hash, b)).collect(),
    };
    let layout = TreeLayout::prepare(&tree, &mut input)?;
    println!(
        "{} files and directories, {} more names, {} streams to fill",
        layout.files.len(),
        layout.links(),
        layout.fills.len()
    );
    let written = image.write_ntfs(&layout, &mut input, start)?;
    image.write_efi(info, &tree, &mut input)?;
    println!(
        "wrote {written} bytes of {} streams in {:.1} s",
        layout.fills.len(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
