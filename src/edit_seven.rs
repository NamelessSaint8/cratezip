use super::edit_members::no_update_changes;
use super::{ArchiveEdit, ExistingMember, canonical_member, member_plan};
use crate::{EntryKind, edit_time::UpdateTime, seven};
use anyhow::{Context, Result, ensure};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufWriter, Read, Write},
};

pub(super) fn rewrite_seven<'a>(
    source: &mut File,
    target: impl FnOnce() -> Result<&'a mut File>,
    edit: ArchiveEdit<'_>,
) -> Result<()> {
    let mut archive = seven::SevenArchive::open(source, None)?;
    ensure!(
        !archive.protected,
        "Protected 7z archives are read-only for editing"
    );
    let entries = seven_entries(&archive)?;
    let plan = member_plan(&entries, edit, false)?;
    if no_update_changes(edit, &plan) {
        return Ok(());
    }
    let mut writer = ArchiveWriter::new(BufWriter::new(target()?))?;
    writer.set_content_methods(vec![seven::compression(None)]);
    copy_seven_members(&mut archive, &mut writer, entries, plan.retained)?;
    add_seven_members(&mut writer, plan.additions)?;
    writer.finish()?.flush()?;
    Ok(())
}

fn seven_entries(archive: &seven::SevenArchive<&mut File>) -> Result<Vec<ExistingMember>> {
    archive
        .entries
        .iter()
        .zip(archive.members())
        .map(|(entry, member)| {
            ensure!(
                entry.kind != EntryKind::Special,
                "Cannot edit a 7z containing links or special files"
            );
            Ok(ExistingMember {
                name: canonical_member(&entry.name)?.to_owned(),
                directory: entry.kind == EntryKind::Directory,
                size: entry.size,
                modified: member
                    .has_last_modified_date
                    .then_some(UpdateTime::FileTime(member.last_modified_date)),
            })
        })
        .collect()
}

fn copy_seven_members(
    archive: &mut seven::SevenArchive<&mut File>,
    writer: &mut ArchiveWriter<BufWriter<&mut File>>,
    entries: Vec<ExistingMember>,
    retained: Vec<Option<String>>,
) -> Result<()> {
    let mut names = entries
        .into_iter()
        .map(|entry| entry.name)
        .zip(retained)
        .collect::<BTreeMap<_, _>>();
    archive.visit_members(|member, mut data| {
        copy_seven_member(writer, &mut names, member, &mut data)
    })?;
    ensure!(names.is_empty(), "Missing 7z member during edit");
    Ok(())
}

fn copy_seven_member(
    writer: &mut ArchiveWriter<BufWriter<&mut File>>,
    names: &mut BTreeMap<String, Option<String>>,
    member: &ArchiveEntry,
    data: &mut impl io::Read,
) -> Result<()> {
    // The decoder visits the same header entries admitted by seven_entries.
    let name = names
        .remove(member.name.trim_end_matches('/'))
        .context("Unexpected 7z member during edit")?;
    match name {
        Some(name) => write_seven_member(writer, member, data, name),
        None => verify_deleted_seven_member(member, data),
    }
}

fn write_seven_member(
    writer: &mut ArchiveWriter<BufWriter<&mut File>>,
    member: &ArchiveEntry,
    data: &mut impl io::Read,
    name: String,
) -> Result<()> {
    let mut entry = member.clone();
    entry.name = name;
    let expected = entry.size;
    let reader = entry
        .has_stream
        .then(|| (&mut *data).take(expected.saturating_add(1)));
    ensure!(
        writer.push_archive_entry(entry, reader)?.size == expected,
        "7z entry length changed during editing"
    );
    Ok(())
}

fn verify_deleted_seven_member(member: &ArchiveEntry, data: &mut impl io::Read) -> Result<()> {
    ensure!(
        io::copy(data, &mut io::sink())? == member.size,
        "Truncated deleted 7z entry"
    );
    Ok(())
}

fn add_seven_members(
    writer: &mut ArchiveWriter<BufWriter<&mut File>>,
    additions: Vec<crate::InputEntry>,
) -> Result<()> {
    for item in additions {
        let entry = ArchiveEntry::from_path(&item.path, item.name);
        let input = (!item.directory && item.size > 0)
            .then(|| File::open(&item.path))
            .transpose()?;
        ensure!(
            writer.push_archive_entry(entry, input)?.size == item.size || item.directory,
            "Edit input changed size"
        );
    }
    Ok(())
}
