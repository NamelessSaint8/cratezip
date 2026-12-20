use super::{directory::directory_metadata, entry};
use crate::{
    edit::validate_layout,
    wim_image::{EditDentry, EditImage, MAX_METADATA},
};
use anyhow::{Context, Result, ensure};
use burnout_wim::{ExtraStream, Resource, sha1::Digest};
use std::collections::{BTreeMap, BTreeSet};

struct CapturedLink {
    group: u64,
    hash: Digest,
    streams: Vec<ExtraStream>,
}

pub(super) struct ImageWriter {
    pub(super) original_number: Option<usize>,
    pub(super) root: EditDentry,
    security: Vec<u8>,
    items: BTreeMap<String, EditDentry>,
    captured_links: BTreeMap<(u64, u64), CapturedLink>,
    moved_links: BTreeMap<(usize, u64), u64>,
    moved_security: BTreeMap<(usize, u32), u32>,
    last_link_group: u64,
}

pub(super) struct ImageStats {
    pub(super) files: usize,
    pub(super) dirs: usize,
    pub(super) bytes: u64,
    pub(super) hard_link_bytes: u64,
}

impl ImageWriter {
    pub(super) fn new(image: EditImage) -> Self {
        Self {
            original_number: image.original_number,
            root: image.root,
            security: image.security,
            items: BTreeMap::new(),
            captured_links: BTreeMap::new(),
            moved_links: BTreeMap::new(),
            moved_security: BTreeMap::new(),
            last_link_group: 0,
        }
    }

    fn next_link_group(&mut self) -> Result<u64> {
        self.last_link_group = self
            .last_link_group
            .checked_add(1)
            .context("WIM hard-link group limit exceeded")?;
        Ok(self.last_link_group)
    }

    pub(super) fn moved_link(&mut self, source: usize, group: u64) -> Result<u64> {
        // The hard-link ID is local to the source image. Allocate moved
        // groups after inserting the destination's retained members.
        if group == 0 {
            return Ok(0);
        }
        let key = (source, group);
        if let Some(&group) = self.moved_links.get(&key) {
            return Ok(group);
        }
        let group = self.next_link_group()?;
        self.moved_links.insert(key, group);
        Ok(group)
    }

    pub(super) fn translated_security(&self, key: (usize, u32)) -> Option<u32> {
        self.moved_security.get(&key).copied()
    }

    pub(super) fn translate_security(
        &mut self,
        key: (usize, u32),
        descriptor: &[u8],
    ) -> Result<u32> {
        let translated = self.intern_security(descriptor)?;
        self.moved_security.insert(key, translated);
        Ok(translated)
    }

    pub(super) fn insert_member(&mut self, mut record: EditDentry, name: &str) -> Result<()> {
        ensure!(
            !name.contains('\\')
                && !name.chars().any(char::is_control)
                && name.split('/').count() <= 128
                && name.len() <= 8192,
            "Unsupported WIM member path {name:?}"
        );
        let entry = &mut record.entry;
        if entry.path.rsplit('/').next() != name.rsplit('/').next() {
            entry.short_name.clear();
        }
        entry.path = name.to_owned();
        self.last_link_group = self.last_link_group.max(entry.hard_link_group);
        ensure!(
            self.items.insert(name.to_owned(), record).is_none(),
            "Duplicate WIM member {name:?}"
        );
        Ok(())
    }

    pub(super) fn capture_link(
        &mut self,
        identity: (u64, u64),
        hash: Digest,
        streams: &[ExtraStream],
    ) -> Result<u64> {
        if let Some(existing) = self.captured_links.get(&identity) {
            ensure!(
                existing.hash == hash && existing.streams == streams,
                "WIM hard-link source changed during capture"
            );
            return Ok(existing.group);
        }
        let group = self.next_link_group()?;
        self.captured_links.insert(
            identity,
            CapturedLink {
                group,
                hash,
                streams: streams.to_vec(),
            },
        );
        Ok(group)
    }

    pub(super) fn security_descriptor(&self, id: u32) -> Result<&[u8]> {
        let count = u32::from_le_bytes(self.security[4..8].try_into().unwrap());
        ensure!(id < count, "Invalid WIM security descriptor index");
        let table_end = 8 + count as usize * 8;
        let mut offset = table_end;
        for (index, size) in self.security[8..table_end].chunks_exact(8).enumerate() {
            let size = usize::try_from(u64::from_le_bytes(size.try_into().unwrap()))?;
            let end = offset
                .checked_add(size)
                .context("Invalid WIM security descriptor range")?;
            if index == id as usize {
                return self
                    .security
                    .get(offset..end)
                    .context("Invalid WIM security descriptor range");
            }
            offset = end;
        }
        anyhow::bail!("Invalid WIM security descriptor index")
    }

    pub(super) fn intern_security(&mut self, descriptor: &[u8]) -> Result<u32> {
        let security = &mut self.security;
        let count = u32::from_le_bytes(security[4..8].try_into().unwrap());
        let table_end = 8 + count as usize * 8;
        let mut descriptor_offset = table_end;
        for (index, size) in security[8..table_end].chunks_exact(8).enumerate() {
            let size = usize::try_from(u64::from_le_bytes(size.try_into().unwrap()))?;
            let end = descriptor_offset
                .checked_add(size)
                .context("Invalid WIM security descriptor range")?;
            if security
                .get(descriptor_offset..end)
                .context("Invalid WIM security descriptor range")?
                == descriptor
            {
                return Ok(u32::try_from(index)?);
            }
            descriptor_offset = end;
        }
        let size = (descriptor_offset + 8 + descriptor.len()).next_multiple_of(8);
        ensure!(
            size <= MAX_METADATA as usize,
            "WIM security table exceeds its size limit"
        );
        security.truncate(descriptor_offset);
        security.splice(
            table_end..table_end,
            (descriptor.len() as u64).to_le_bytes(),
        );
        security.extend_from_slice(descriptor);
        security.resize(size, 0);
        security[..4].copy_from_slice(&(size as u32).to_le_bytes());
        security[4..8].copy_from_slice(&(count + 1).to_le_bytes());
        Ok(count)
    }

    pub(super) fn finish(
        &mut self,
        blobs: &BTreeMap<Digest, (Resource, u32)>,
    ) -> Result<(Vec<u8>, ImageStats)> {
        self.validate_layout()?;
        let stats = self.stats(blobs)?;
        Ok((
            directory_metadata(&self.security, &self.root, &self.items)?,
            stats,
        ))
    }

    fn validate_layout(&mut self) -> Result<()> {
        let names: Vec<_> = self.items.keys().cloned().collect();
        for name in &names {
            let mut path = name.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                self.items
                    .entry(parent.to_owned())
                    .or_insert_with(|| entry(parent.to_owned(), true, 0));
                path = parent;
            }
        }
        validate_layout(
            self.items
                .values()
                .map(|record| (record.entry.path.as_str(), record.entry.is_directory())),
        )
    }

    fn stats(&self, blobs: &BTreeMap<Digest, (Resource, u32)>) -> Result<ImageStats> {
        let dirs = self
            .items
            .values()
            .filter(|item| item.entry.is_directory())
            .count();
        let mut stats = ImageStats {
            files: self.items.len() - dirs,
            dirs,
            bytes: 0,
            hard_link_bytes: 0,
        };
        let mut link_groups = BTreeSet::new();
        for record in std::iter::once(&self.root).chain(self.items.values()) {
            let entry = &record.entry;
            let hashes =
                std::iter::once(&entry.hash).chain(entry.streams.iter().map(|stream| &stream.hash));
            let size = hashes
                .filter(|&&hash| hash != [0; 20])
                .try_fold(0u64, |size, hash| {
                    let (resource, _) = blobs.get(hash).context("Missing WIM resource in image")?;
                    size.checked_add(resource.original_bytes)
                        .context("WIM file size total overflow")
                })?;
            stats.bytes = stats
                .bytes
                .checked_add(size)
                .context("WIM file size total overflow")?;
            if entry.hard_link_group != 0 && !link_groups.insert(entry.hard_link_group) {
                stats.hard_link_bytes = stats
                    .hard_link_bytes
                    .checked_add(size)
                    .context("WIM hard-link size total overflow")?;
            }
        }
        Ok(stats)
    }
}
