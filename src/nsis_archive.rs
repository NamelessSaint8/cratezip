use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};

use anyhow::{Context, Result, ensure};
use nsis::decompress::CompressionMethod;
use nsis::header::{FirstHeader, scan_for_first_header};
use nsis::installer::SolidStatus;
use nsis::{NsisInstaller, NsisVersion};

use crate::{ArchiveSource, Entry, EntryKind, safe_path};

const OVERLAY_SCAN_BYTES: u64 = 1 << 20;
const MAX_PACKED_BYTES: u64 = 128 << 20;
const MAX_HEADER_BYTES: usize = 8 << 20;

pub(super) struct NsisArchive {
    payload: Vec<u8>,
    crc_matches: bool,
}

impl NsisArchive {
    pub(super) fn probe(source: &mut ArchiveSource, overlay: u64) -> Result<Option<Self>> {
        source.seek(SeekFrom::Start(overlay))?;
        let mut probe = Vec::new();
        source.take(OVERLAY_SCAN_BYTES).read_to_end(&mut probe)?;
        let Ok((prefix, header)) = scan_for_first_header(&probe) else {
            return Ok(None);
        };
        let payload_start = overlay + prefix as u64;
        let packed_size = u64::try_from(header.length_of_all_following_data())?;
        ensure!(
            packed_size <= source.length() - payload_start
                && payload_start + packed_size <= MAX_PACKED_BYTES,
            "NSIS payload exceeds the supported input size or is truncated"
        );
        ensure!(
            usize::try_from(header.length_of_header())? <= MAX_HEADER_BYTES,
            "NSIS header exceeds the metadata limit"
        );
        source.seek(SeekFrom::Start(payload_start))?;
        let mut payload = vec![0; packed_size as usize];
        source
            .read_exact(&mut payload)
            .context("Read NSIS payload")?;
        let crc_matches = crc_matches(source, payload_start, &payload)?;
        Ok(Some(Self {
            payload,
            crc_matches,
        }))
    }

    pub(super) fn inspect(&self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        self.visit_files(|entry, _| {
            entries.push(entry);
            Ok(())
        })?;
        Ok(entries)
    }

    pub(super) fn process(
        &self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        self.visit_files(|entry, mut bytes| visit(&entry, &mut bytes))
    }

    fn visit_files(&self, mut visit: impl FnMut(Entry, &[u8]) -> Result<()>) -> Result<usize> {
        let installer = NsisInstaller::builder(&self.payload)
            .with_overlay_offset(0)
            .with_first_header_overlay_offset(0)
            .parse()
            .context("Read static NSIS archive metadata")?;
        let header = FirstHeader::parse(&self.payload)?;
        let has_crc = if installer.version() == NsisVersion::V1 {
            header.flags() & nsis::header::firstheader::FH_V1_FLAGS_CRC != 0
        } else {
            !header.has_no_crc() || header.has_force_crc()
        };
        ensure!(
            !has_crc || self.crc_matches,
            "NSIS installer checksum mismatch"
        );
        ensure!(
            matches!(
                installer.solid_status(),
                SolidStatus::NotSolid | SolidStatus::Complete
            ),
            "NSIS solid data exceeds the decoder limit or is corrupt"
        );
        let mut names = HashSet::new();
        for file in installer.files() {
            let file = file.context("Read NSIS embedded file")?;
            let name = file.dest_path()?.to_install_path().replace('\\', "/");
            let path = safe_path(&name)?;
            ensure!(
                !name.chars().any(char::is_control),
                "Invalid NSIS member name: {name:?}"
            );
            ensure!(names.insert(path), "Duplicate NSIS member: {name:?}");
            let (compressed, stored_size) =
                file.length_prefix().context("Read NSIS member length")?;
            let stored = file.data();
            ensure!(
                stored.len() == stored_size as usize,
                "Truncated NSIS member: {name:?}"
            );
            let decoded;
            let bytes = if compressed {
                ensure!(
                    installer.compression() != CompressionMethod::None,
                    "NSIS compressed member has no detected compression method: {name:?}"
                );
                decoded = file.decompress().context("Decode NSIS embedded file")?;
                &decoded
            } else {
                stored
            };
            visit(
                Entry {
                    name,
                    kind: EntryKind::File,
                    size: bytes.len() as u64,
                    has_stream: true,
                    metadata: Default::default(),
                },
                bytes,
            )?;
        }
        Ok(names.len())
    }
}

// Makensis normally excludes the first 512 bytes of the PE stub. Its
// CRC_ANAL build option includes them. Both place the CRC after the payload.
fn crc_matches(source: &mut ArchiveSource, start: u64, payload: &[u8]) -> Result<bool> {
    let Some((data, expected)) = payload.split_last_chunk::<4>() else {
        return Ok(false);
    };
    let expected = u32::from_le_bytes(*expected);
    let mut first = [0; 512];
    source.seek(SeekFrom::Start(0))?;
    source.read_exact(&mut first)?;
    let mut checksum = crc32fast::Hasher::new();
    let mut remaining = start.checked_sub(512).context("Invalid NSIS stub length")?;
    let mut buffer = [0; 16 * 1024];
    while remaining != 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        source.read_exact(&mut buffer[..count])?;
        checksum.update(&buffer[..count]);
        remaining -= count as u64;
    }
    checksum.update(data);
    if checksum.clone().finalize() == expected {
        return Ok(true);
    }
    let mut full = crc32fast::Hasher::new();
    full.update(&first);
    full.combine(&checksum);
    Ok(full.finalize() == expected)
}
