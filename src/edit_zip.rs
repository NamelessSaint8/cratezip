use super::edit_members::no_update_changes;
use super::{ArchiveEdit, ExistingMember, canonical_member, member_plan};
use crate::{
    EntryKind,
    edit_time::{zip_update_time, zip_write_options},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, BufWriter, Read, Write},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(super) fn rewrite_zip<'a>(
    source: &mut File,
    target: impl FnOnce() -> Result<&'a mut File>,
    edit: ArchiveEdit<'_>,
) -> Result<bool> {
    let mut archive = ZipArchive::new(source)?;
    ensure!(
        archive.offset() == 0,
        "Cannot edit a ZIP with a leading stub"
    );
    let entries = zip_entries(&mut archive)?;
    let plan = member_plan(&entries, edit, false)?;
    if no_update_changes(edit, &plan) {
        return Ok(false);
    }
    let mut writer = ZipWriter::new(BufWriter::new(target()?));
    writer.set_raw_comment(archive.comment().into())?;
    copy_zip_members(&mut archive, &mut writer, &plan.retained)?;
    add_zip_members(&mut writer, plan.additions)?;
    writer.finish()?.flush()?;
    Ok(true)
}

fn zip_entries(archive: &mut ZipArchive<&mut File>) -> Result<Vec<ExistingMember>> {
    (0..archive.len())
        .map(|index| zip_entry(archive, index))
        .collect()
}

fn zip_entry(archive: &mut ZipArchive<&mut File>, index: usize) -> Result<ExistingMember> {
    let member = archive.by_index_raw(index)?;
    ensure!(
        !member.encrypted(),
        "Protected ZIP archives are read-only for editing"
    );
    let directory = member.is_dir();
    ensure!(
        crate::archive_member_kind(member.unix_mode().unwrap_or(0), directory, member.size())
            != EntryKind::Special,
        "Cannot edit a ZIP containing links or special files"
    );
    let name = member.name().context("Read ZIP member name")?;
    zip_metadata_fields(&member.extra_data().unwrap_or_default())
        .with_context(|| format!("Preserve ZIP metadata for {name}"))?;
    Ok(ExistingMember {
        name: canonical_member(&name)?,
        directory,
        size: member.size(),
        modified: zip_update_time(member.last_modified(), member.extra_data_fields()),
    })
}

fn copy_zip_members(
    archive: &mut ZipArchive<&mut File>,
    writer: &mut ZipWriter<BufWriter<&mut File>>,
    retained: &[Option<String>],
) -> Result<()> {
    for (index, name) in retained.iter().enumerate() {
        verify_zip_member(archive, index)?;
        if let Some(name) = name {
            copy_zip_member(archive, writer, index, name)?;
        }
    }
    Ok(())
}

fn verify_zip_member(archive: &mut ZipArchive<&mut File>, index: usize) -> Result<()> {
    let mut input = archive.by_index(index)?;
    let expected = input.size();
    let count = io::copy(
        &mut (&mut input).take(expected.saturating_add(1)),
        &mut io::sink(),
    )?;
    ensure!(count == expected, "ZIP entry length changed during editing");
    Ok(())
}

fn copy_zip_member(
    archive: &mut ZipArchive<&mut File>,
    writer: &mut ZipWriter<BufWriter<&mut File>>,
    index: usize,
    name: &str,
) -> Result<()> {
    let member = archive.by_index_raw(index)?;
    let extra = member.extra_data().unwrap_or_default();
    let fields = zip_metadata_fields(&extra)?;
    if !member.is_dir() && fields.is_empty() {
        writer.raw_copy_file_rename(member, name)?;
        return Ok(());
    }
    let expected = member.size();
    let mode = if member.is_dir() { 0o755 } else { 0o644 };
    let mut options = member
        .options()
        .unix_permissions(member.unix_mode().unwrap_or(mode))
        .into_full_options()
        .with_file_comment(member.comment());
    for (id, data) in fields {
        options.add_extra_field(id, data, false)?;
    }
    if member.is_dir() {
        writer.add_directory(name, options)?;
    } else {
        drop(member);
        writer.start_file(name, options)?;
        let mut decoded = archive.by_index(index)?;
        ensure!(
            io::copy(&mut decoded, writer)? == expected,
            "ZIP entry length changed during editing"
        );
    }
    Ok(())
}

fn add_zip_members(
    writer: &mut ZipWriter<BufWriter<&mut File>>,
    additions: Vec<crate::InputEntry>,
) -> Result<()> {
    for item in additions {
        let options = zip_write_options(SimpleFileOptions::default(), item.modified)?;
        if item.directory {
            writer.add_directory(item.name, options)?;
        } else {
            writer.start_file(
                item.name,
                options
                    .compression_method(CompressionMethod::Deflated)
                    .large_file(true),
            )?;
            ensure!(
                io::copy(&mut File::open(item.path)?, writer)? == item.size,
                "Edit input changed size"
            );
        }
    }
    Ok(())
}

fn zip_metadata_fields(mut extra: &[u8]) -> Result<Vec<(u16, &[u8])>> {
    let mut fields = Vec::new();
    while let [id1, id2, len1, len2, ..] = extra {
        let id = u16::from_le_bytes([*id1, *id2]);
        let end = 4 + usize::from(u16::from_le_bytes([*len1, *len2]));
        let data = extra.get(4..end).context("Truncated ZIP extra field")?;
        match id {
            0x0001 => {}
            0x000a | 0x5455 | 0x5855 | 0x7855 | 0x7875 => fields.push((id, data)),
            _ => anyhow::bail!("Cannot preserve ZIP extra field {id:#06x}"),
        }
        extra = &extra[end..];
    }
    ensure!(extra.is_empty(), "Truncated ZIP extra field header");
    Ok(fields)
}
