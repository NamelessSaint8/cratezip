use anyhow::Result;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, Timelike};
use sevenz_rust2::NtTime;
use std::{
    cmp::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};
use zip::{
    ExtraField,
    write::{FullFileOptions, SimpleFileOptions},
};

#[derive(Clone, Copy)]
pub(super) enum UpdateTime {
    FileTime(NtTime),
    Unix(u32),
    Dos(zip::DateTime),
}

impl UpdateTime {
    pub(super) fn compare(self, source: SystemTime) -> Option<Ordering> {
        Some(match self {
            Self::FileTime(existing) => NtTime::try_from(source).ok()?.cmp(&existing),
            Self::Unix(existing) => unix_seconds(source)?.0.cmp(&i64::from(existing)),
            Self::Dos(existing) => {
                let local = local_dos_time(source)?;
                let stored = NaiveDate::from_ymd_opt(
                    i32::from(existing.year()),
                    u32::from(existing.month()),
                    u32::from(existing.day()),
                )?
                .and_hms_opt(
                    u32::from(existing.hour()),
                    u32::from(existing.minute()),
                    u32::from(existing.second()),
                )?;
                local.cmp(&stored)
            }
        })
    }
}

pub(super) fn zip_update_time<'a>(
    dos: Option<zip::DateTime>,
    fields: impl Iterator<Item = &'a ExtraField>,
) -> Option<UpdateTime> {
    let mut unix = None;
    for field in fields {
        match field {
            ExtraField::Ntfs(times) if times.mtime() != 0 => {
                return Some(UpdateTime::FileTime(times.mtime().into()));
            }
            ExtraField::ExtendedTimestamp(times) => unix = unix.or(times.mod_time()),
            _ => {}
        }
    }
    unix.map(UpdateTime::Unix)
        .or_else(|| dos.map(UpdateTime::Dos))
}

pub(super) fn zip_write_options(
    options: SimpleFileOptions,
    modified: Option<SystemTime>,
) -> Result<FullFileOptions<'static, 'static>> {
    let mut options = options.into_full_options();
    if let Some(modified) = modified {
        if let Some(date) = local_dos_time(modified).and_then(zip_date) {
            options = options.last_modified_time(date);
        }
        if let Ok(file_time) = NtTime::try_from(modified) {
            // The NTFS extra field carries a precise UTC time alongside the DOS header.
            let mut field = [0; 32];
            field[4..8].copy_from_slice(&[1, 0, 24, 0]);
            field[8..16].copy_from_slice(&u64::from(file_time).to_le_bytes());
            options.add_extra_field(0x000a, field, false)?;
        }
    }
    Ok(options)
}

fn local_dos_time(time: SystemTime) -> Option<NaiveDateTime> {
    let (seconds, nanos) = unix_seconds(time)?;
    let rounded = if nanos != 0 {
        seconds.checked_add(1)?
    } else {
        seconds
    };
    // DOS records use two-second precision. Match 7-Zip's upward rounding.
    let rounded = rounded.checked_add(rounded.rem_euclid(2))?;
    Some(
        DateTime::from_timestamp(rounded, 0)?
            .with_timezone(&Local)
            .naive_local(),
    )
}

fn zip_date(time: NaiveDateTime) -> Option<zip::DateTime> {
    zip::DateTime::from_date_and_time(
        time.year().try_into().ok()?,
        time.month() as u8,
        time.day() as u8,
        time.hour() as u8,
        time.minute() as u8,
        time.second() as u8,
    )
    .ok()
}

fn unix_seconds(time: SystemTime) -> Option<(i64, u32)> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => Some((duration.as_secs().try_into().ok()?, duration.subsec_nanos())),
        Err(error) => {
            let duration = error.duration();
            let seconds = i64::try_from(duration.as_secs()).ok()?.checked_neg()?;
            if duration.subsec_nanos() == 0 {
                Some((seconds, 0))
            } else {
                Some((
                    seconds.checked_sub(1)?,
                    1_000_000_000 - duration.subsec_nanos(),
                ))
            }
        }
    }
}
