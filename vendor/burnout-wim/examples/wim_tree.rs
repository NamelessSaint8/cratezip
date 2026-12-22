//! Read the tree of each edition of the install image of a Windows ISO.
//!
//!     cargo run --release -p burnout-wim --example wim_tree -- <iso>
//!
//! For each edition it counts the directories and the files, and compares
//! the counts with the ones that the XML gives. It checks that each file
//! with data names a stream of the offset table.

use std::collections::HashSet;
use std::fs::File;
use std::process::ExitCode;

use burnout_core::Error;
use burnout_iso::IsoSource;
use burnout_wim::sha1::Digest;
use burnout_wim::{parse_metadata, read_blobs, read_resource, read_wim, Edition, Metadata};

mod install_image;
use install_image::install_path;

fn main() -> ExitCode {
    let Some(iso) = std::env::args().nth(1) else {
        eprintln!("usage: wim_tree <iso>");
        return ExitCode::from(2);
    };
    match run(&iso) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("wim_tree: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(iso: &str) -> burnout_core::Result<bool> {
    let fault = |detail: &str| Error::Image {
        path: iso.to_string(),
        detail: detail.into(),
    };
    let source = IsoSource::new(File::open(iso)?, iso)?.ok_or_else(|| fault("not an ISO"))?;
    let path = install_path(&source, &["sources/install.wim"])?
        .ok_or_else(|| fault("no sources/install.wim"))?;
    let name = path.as_str();
    let wim = read_wim(source.open_file(&path)?, name)?;
    let mut file = source.open_file(&path)?;
    let blobs = read_blobs(&mut file, &wim.header, name)?;
    let known: HashSet<Digest> = blobs.iter().map(|blob| blob.hash).collect();
    // Metadata resources come in the order of the editions.
    let mut metas: Vec<_> = blobs.iter().filter(|blob| blob.is_metadata()).collect();
    metas.sort_by_key(|blob| blob.resource.offset);
    if metas.len() != wim.editions.len() {
        return Err(fault("edition count differs from the metadata resources"));
    }
    let mut good = true;
    for (edition, meta) in wim.editions.iter().zip(metas) {
        let bytes = read_resource(&mut file, &wim.header, &meta.resource, name)?;
        let tree = parse_metadata(&bytes).map_err(|detail| Error::Image {
            path: name.to_string(),
            detail,
        })?;
        let stats = TreeStats::collect(&tree, &known).map_err(|detail| Error::Image {
            path: name.to_string(),
            detail,
        })?;
        good &= stats.report(edition);
    }
    Ok(good)
}

#[derive(Default)]
struct TreeStats {
    dirs: u64,
    files: u64,
    missing: usize,
    reparse: usize,
    streams: usize,
    links: usize,
    security: usize,
}

impl TreeStats {
    fn collect(tree: &Metadata, known: &HashSet<Digest>) -> Result<Self, String> {
        let mut stats = Self {
            security: tree.security.len(),
            ..Self::default()
        };
        let mut seen = HashSet::new();
        for entry in &tree.entries {
            // XML counts directory reparse points, such as junctions, as files.
            let directory = entry.is_directory() && entry.reparse_tag.is_none();
            stats.dirs += u64::from(directory);
            stats.files += u64::from(!directory);
            stats.missing +=
                usize::from(entry.data_hash().is_some_and(|hash| !known.contains(hash)));
            stats.reparse += usize::from(entry.reparse_tag.is_some());
            stats.streams += entry
                .streams
                .iter()
                .filter(|stream| !stream.name.is_empty())
                .count();
            stats.links +=
                usize::from(entry.hard_link_group != 0 && !seen.insert(entry.hard_link_group));
        }
        // The root is a directory that XML does not count.
        stats.dirs = stats.dirs.checked_sub(1).ok_or("no root directory")?;
        Ok(stats)
    }

    fn report(&self, edition: &Edition) -> bool {
        println!(
            "{:>2} {}: {} directories and {} files (XML {:?} and {:?}), {} security descriptors, {} reparse points, {} named streams, {} hard links more, {} without a stream",
            edition.index, edition.shown_name(), self.dirs, self.files, edition.dir_count, edition.file_count,
            self.security, self.reparse, self.streams, self.links, self.missing
        );
        edition.dir_count == Some(self.dirs)
            && edition.file_count == Some(self.files)
            && self.missing == 0
    }
}

#[cfg(test)]
#[test]
fn counts_hard_links_and_missing_streams_in_the_upstream_fixture() {
    let name = "to-go.wim";
    let mut file = std::io::Cursor::new(include_bytes!("../tests/data/to-go.wim").as_slice());
    let wim = read_wim(&mut file, name).unwrap();
    let blobs = read_blobs(&mut file, &wim.header, name).unwrap();
    let known = blobs.iter().map(|blob| blob.hash).collect();
    let meta = blobs.iter().find(|blob| blob.is_metadata()).unwrap();
    let bytes = read_resource(&mut file, &wim.header, &meta.resource, name).unwrap();
    let mut tree = parse_metadata(&bytes).unwrap();
    let stats = TreeStats::collect(&tree, &known).unwrap();
    assert_eq!((stats.files, stats.links, stats.missing), (10, 1, 0));
    assert!(TreeStats::collect(&tree, &HashSet::new()).unwrap().missing > 0);
    tree.entries.clear();
    assert!(TreeStats::collect(&tree, &known).is_err());
}
