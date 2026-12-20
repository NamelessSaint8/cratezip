use super::{
    ArchiveSource, Entry, EntryKind, Format,
    ar_cpio::{AR_SIGNATURE, ArHeader},
    safe_path, streams,
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{self, Read, Seek, SeekFrom};

const MAX_OUTER_MEMBERS: usize = 256;
const MAX_ENTRIES: usize = 200_000;
const MAX_NAME_BYTES: usize = 64 << 20;
const CONTROL_LIMIT: u64 = 128 << 20;
const DATA_LIMIT: u64 = 64 << 30;

// Debian packages have a version member first, inside a common-format AR
// envelope. Don't treat arbitrary AR payloads with a .deb name as packages.
pub(crate) fn is_debian(source: &mut ArchiveSource) -> Result<bool> {
    let pos = source.stream_position()?;
    let result = (|| -> Result<bool> {
        if source.length() < 72 {
            return Ok(false);
        }
        source.seek(SeekFrom::Start(0))?;
        let mut header = [0u8; 68];
        source.read_exact(&mut header)?;
        if &header[..8] != AR_SIGNATURE || &header[66..] != b"`\n" {
            return Ok(false);
        }
        let name = header[8..24].trim_ascii_end();
        Ok(name.strip_suffix(b"/").unwrap_or(name) == b"debian-binary")
    })();
    source.seek(SeekFrom::Start(pos))?;
    result
}

pub(crate) struct DebianArchive {
    source: ArchiveSource,
}

impl DebianArchive {
    pub(crate) fn open(source: ArchiveSource) -> Self {
        Self { source }
    }

    pub(crate) fn process(
        &mut self,
        mut visit: impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
    ) -> Result<usize> {
        let input = &mut self.source;
        input.seek(SeekFrom::Start(0))?;
        let mut signature = [0; 8];
        input.read_exact(&mut signature)?;
        ensure!(
            &signature == AR_SIGNATURE,
            "Invalid Debian package signature"
        );

        let mut package = Package {
            count: 0,
            names: 0,
            control_found: false,
            stage: Stage::Version,
            visit: &mut visit,
        };
        let mut members = 0;
        while input.stream_position()? < input.length() {
            members += 1;
            ensure!(
                members <= MAX_OUTER_MEMBERS,
                "Debian package member limit exceeded"
            );
            let mut bytes = [0; 60];
            let header = ArHeader::read(input, &mut bytes)?;
            let name = header.tag.trim_ascii_end();
            let name = name.strip_suffix('/').unwrap_or(name);
            package.member(name, header.size, &mut (&mut *input).take(header.size))?;
            header.finish(input)?;
        }
        ensure!(
            package.stage == Stage::Complete && package.control_found,
            "Debian package needs control metadata and data archives"
        );
        Ok(package.count)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Version,
    Control,
    Data,
    Complete,
}

struct Package<'a, V> {
    count: usize,
    names: usize,
    control_found: bool,
    stage: Stage,
    visit: &'a mut V,
}

impl<V: FnMut(&Entry, &mut dyn Read) -> Result<()>> Package<'_, V> {
    fn member(&mut self, name: &str, len: u64, input: &mut dyn Read) -> Result<()> {
        if self.stage == Stage::Version {
            read_version(name, len, input, self.visit)?;
            self.count += 1;
            self.stage = Stage::Control;
            return Ok(());
        }
        if name.starts_with('_') || self.stage == Stage::Complete {
            ensure!(
                !["control.tar", "data.tar"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
                    && name != "debian-binary",
                "Duplicate Debian package member: {name}"
            );
            io::copy(input, &mut io::sink())?;
            return Ok(());
        }
        self.read_tar(name, input)
    }

    fn read_tar(&mut self, name: &str, input: &mut dyn Read) -> Result<()> {
        let (prefix, limit, next) = if self.stage == Stage::Control {
            ("control", CONTROL_LIMIT, Stage::Data)
        } else {
            ("data", DATA_LIMIT, Stage::Complete)
        };
        let expected = format!("{prefix}.tar");
        let suffix = name
            .strip_prefix(&expected)
            .with_context(|| format!("Expected {expected}, found {name}"))?;
        let format = match (suffix, self.stage) {
            ("", _) => Format::Tar,
            (".gz", _) => Format::TarGzip,
            (".xz", _) => Format::TarXz,
            (".zst", _) => Format::TarZstd,
            (".bz2", Stage::Data) => Format::TarBzip2,
            (".lzma", Stage::Data) => Format::Lzma,
            _ => bail!("Unsupported Debian package member compression: {name}"),
        };
        let mut decoded = streams::reader(format, input)?.take(limit + 1);
        streams::process_tar(&mut decoded, |entry, data| {
            self.visit_tar_entry(prefix, entry, data)
        })?;
        ensure!(
            decoded.limit() > 0,
            "Debian package member exceeds decoded size limit"
        );
        self.stage = next;
        Ok(())
    }

    fn visit_tar_entry(&mut self, prefix: &str, entry: &Entry, data: &mut dyn Read) -> Result<()> {
        let path = safe_path(&entry.name)?;
        if path.as_os_str().is_empty() {
            ensure!(
                entry.kind == EntryKind::Directory,
                "Empty Debian package path"
            );
            return Ok(());
        }
        if (self.stage, entry.kind, path.as_path())
            == (
                Stage::Control,
                EntryKind::File,
                std::path::Path::new("control"),
            )
        {
            ensure!(!self.control_found, "Duplicate Debian control file");
            self.control_found = true;
        }
        let relative = entry.name.replace('\\', "/");
        let name = format!("{prefix}/{relative}");
        self.count += 1;
        self.names += name.len();
        ensure!(
            self.count <= MAX_ENTRIES && self.names <= MAX_NAME_BYTES,
            "Debian package metadata limit exceeded"
        );
        (self.visit)(
            &Entry {
                name,
                kind: entry.kind,
                size: entry.size,
                has_stream: entry.has_stream,
                metadata: Default::default(),
            },
            data,
        )
    }
}

fn read_version(
    name: &str,
    len: u64,
    input: &mut dyn Read,
    visit: &mut impl FnMut(&Entry, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    ensure!(
        (name, len) == ("debian-binary", 4),
        "Missing Debian format version"
    );
    let mut version = [0; 4];
    input.read_exact(&mut version)?;
    ensure!(
        &version == b"2.0\n",
        "Unsupported Debian package format version"
    );
    visit(
        &Entry {
            name: name.into(),
            kind: EntryKind::File,
            size: len,
            has_stream: true,
            metadata: Default::default(),
        },
        &mut version.as_slice(),
    )
}
