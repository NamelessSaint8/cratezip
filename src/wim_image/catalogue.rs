use super::{
    EditDentry, EditImage, EditMetadata, ExtraDentryMetadata, MAX_ENTRIES, MAX_METADATA,
    MemberStream, REPARSE_FIXUP,
    part::{Part, Resources},
};
use crate::{
    ArchiveReadOptions, Entry, EntryBudget, EntryKind, MemberMetadata, MemberTime, safe_path,
    wim_restore::{RestoreEntry, RestoreLocation},
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{
    Dentry, DetailedMetadata, Metadata, MetadataLimits, RawFields, parse_metadata_strict,
    sha1::sha1,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

const METADATA_LIMITS: MetadataLimits = MetadataLimits {
    max_entries: MAX_ENTRIES,
    max_depth: 128,
    max_path_bytes: 32_768,
    max_total_path_bytes: 128 * 1024 * 1024,
};

pub(super) struct Catalogue {
    pub(super) entries: Vec<Entry>,
    pub(super) members: Vec<Option<MemberStream>>,
    pub(super) restore: Vec<RestoreEntry>,
    pub(super) edit: Option<EditMetadata>,
    budget: EntryBudget<MAX_ENTRIES, { 128 * 1024 * 1024 }>,
    retained_metadata_bytes: usize,
    restore_metadata_bytes: usize,
    numbered: bool,
    extraction: bool,
    restore_security: bool,
    restore_links: bool,
}

struct Image {
    number: usize,
    seen: HashSet<PathBuf>,
    extra: HashMap<String, ExtraDentryMetadata>,
    security: Vec<Arc<[u8]>>,
    fix_links: bool,
}

impl Catalogue {
    pub(super) fn new(
        numbered: bool,
        options: ArchiveReadOptions<'_>,
        extraction: bool,
        edit: Option<EditMetadata>,
    ) -> Self {
        Self {
            entries: Vec::new(),
            members: Vec::new(),
            restore: Vec::new(),
            edit,
            budget: EntryBudget::default(),
            retained_metadata_bytes: 0,
            restore_metadata_bytes: 0,
            numbered,
            extraction,
            restore_security: extraction && options.wim_security_enabled(),
            restore_links: extraction && options.wim_links,
        }
    }

    pub(super) fn read_image(
        &mut self,
        parts: &mut [Part],
        resources: &Resources,
        image_number: usize,
    ) -> Result<()> {
        let blob = &resources.blobs[resources.images[image_number - 1]];
        ensure!(
            blob.solid.is_none(),
            "Unsupported solid WIM directory metadata"
        );
        let part = &mut parts[usize::from(blob.part) - 1];
        let bytes = part.read_metadata(blob.resource)?;
        ensure!(sha1(&bytes) == blob.hash, "WIM directory checksum mismatch");
        let fix_links = self.restore_links && part.header.flags & REPARSE_FIXUP != 0;
        let fields = if self.edit.is_some() {
            RawFields::All
        } else if fix_links {
            RawFields::Reparse
        } else {
            RawFields::None
        };
        let DetailedMetadata {
            metadata: Metadata { security, entries },
            extra,
        } = parse_metadata_strict(&bytes, METADATA_LIMITS, fields).map_err(anyhow::Error::msg)?;
        let security = self.read_security(security)?;
        let mut image = Image {
            number: image_number,
            seen: HashSet::new(),
            extra,
            security,
            fix_links,
        };
        for item in &entries {
            if self.numbered || !item.path.is_empty() {
                self.add_entry(resources, item, &mut image)?;
            }
        }
        if let Some(edit) = &mut self.edit {
            let retained = retain_image(
                &bytes,
                entries,
                &mut image,
                &mut self.retained_metadata_bytes,
            )?;
            edit.images.push(retained);
        }
        Ok(())
    }

    fn read_security(&mut self, descriptors: Vec<Vec<u8>>) -> Result<Vec<Arc<[u8]>>> {
        if !self.restore_security {
            return Ok(Vec::new());
        }
        self.restore_metadata_bytes += descriptors.iter().map(Vec::len).sum::<usize>();
        ensure!(
            self.restore_metadata_bytes <= MAX_METADATA as usize,
            "WIM extraction security metadata exceeds its size limit"
        );
        Ok(descriptors.into_iter().map(Arc::from).collect())
    }

    fn add_entry(&mut self, resources: &Resources, item: &Dentry, image: &mut Image) -> Result<()> {
        ensure!(
            self.budget.record(item.path.len()),
            "WIM directory metadata exceeds the entry or path limit"
        );
        let name = image.member_name(item, self.numbered)?;
        let kind = member_kind(item);
        let member = if kind == EntryKind::File {
            item.data_hash()
                .map(|hash| {
                    resources
                        .by_hash
                        .get(hash)
                        .copied()
                        .context("Missing WIM file resource")
                })
                .transpose()?
        } else {
            None
        };
        if self.extraction {
            self.add_restore(item, image, kind)?;
        }
        let mtime = (item.last_write_time != 0)
            .then(|| MemberTime::Unix((item.last_write_time / 10_000_000) as i64 - 11_644_473_600));
        self.entries.push(Entry {
            name,
            kind,
            size: member.map_or(0, |member| resources.blobs[member].bytes()),
            has_stream: kind == EntryKind::File,
            metadata: MemberMetadata { mtime, mode: None },
        });
        self.members.push(member.map(MemberStream::Blob));
        Ok(())
    }

    fn add_restore(&mut self, item: &Dentry, image: &Image, kind: EntryKind) -> Result<()> {
        self.restore_metadata_bytes += item
            .streams
            .iter()
            .map(|stream| stream.name.len() + std::mem::size_of_val(stream))
            .sum::<usize>();
        ensure!(
            self.restore_metadata_bytes <= MAX_METADATA as usize,
            "WIM extraction stream metadata exceeds its size limit"
        );
        let descriptor = if self.restore_security {
            item.security_id
                .map(|id| {
                    image
                        .security
                        .get(id as usize)
                        .cloned()
                        .context("Invalid WIM security descriptor index")
                })
                .transpose()?
        } else {
            None
        };
        let fix_links = image.fix_links
            && image
                .extra
                .get(&item.path)
                .is_none_or(|fields| fields.reparse_tail[2..] == [0, 0]);
        self.restore.push(RestoreEntry::new(
            RestoreLocation {
                kind,
                image: image.number,
                numbered: self.numbered,
            },
            item,
            descriptor,
            fix_links,
        ));
        Ok(())
    }

    pub(super) fn add_xml(&mut self, parts: &[Part]) -> Result<()> {
        for (index, part) in parts.iter().enumerate() {
            let size = part.header.xml.original_bytes;
            if size == 0 {
                continue;
            }
            ensure!(size <= MAX_METADATA, "WIM XML exceeds its size limit");
            self.entries.push(Entry::new(
                format!("[{}].xml", part.header.part),
                EntryKind::File,
                size,
            ));
            self.members.push(Some(MemberStream::Xml(index)));
        }
        Ok(())
    }
}

impl Image {
    fn member_name(&mut self, item: &Dentry, numbered: bool) -> Result<String> {
        let name = match (numbered, item.path.is_empty()) {
            (true, true) => self.number.to_string(),
            (true, false) => format!("{}/{}", self.number, item.path),
            (false, _) => item.path.clone(),
        };
        let normalized = safe_path(&name)?;
        ensure!(
            !normalized.as_os_str().is_empty()
                && !name.contains('\\')
                && !name.split('/').any(|part| part == ".")
                && self.seen.insert(normalized),
            "Invalid or duplicate WIM member {name:?}"
        );
        Ok(name)
    }
}

fn member_kind(item: &Dentry) -> EntryKind {
    if item.reparse_tag.is_some() {
        EntryKind::Special
    } else if item.is_directory() {
        EntryKind::Directory
    } else {
        EntryKind::File
    }
}

fn retain_image(
    bytes: &[u8],
    entries: Vec<Dentry>,
    image: &mut Image,
    retained: &mut usize,
) -> Result<EditImage> {
    let security_size = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
    *retained += security_size
        + image
            .extra
            .values()
            .map(|extra| extra.tagged.len())
            .sum::<usize>();
    ensure!(
        *retained <= MAX_METADATA as usize,
        "WIM retained metadata exceeds its size limit"
    );
    let mut items = entries.into_iter();
    let root = items
        .next()
        .filter(|item| item.path.is_empty() && item.is_directory())
        .context("Invalid WIM root directory")?;
    let mut preserve = |entry: Dentry| EditDentry {
        extra: image.extra.remove(&entry.path).unwrap_or_default(),
        entry,
    };
    Ok(EditImage {
        original_number: Some(image.number),
        security: bytes[..security_size].to_vec(),
        root: preserve(root),
        items: items.map(preserve).collect(),
    })
}
