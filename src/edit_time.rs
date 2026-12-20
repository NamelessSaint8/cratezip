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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Cursor, time::Duration};

    const TIME: u64 = 1_700_000_000;

    fn file_time() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(TIME)
    }

    fn read_written_time(options: FullFileOptions<'_, '_>) -> Option<UpdateTime> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("file", options).unwrap();
        let bytes = writer.finish().unwrap();
        let mut archive = zip::ZipArchive::new(bytes).unwrap();
        let member = archive.by_index(0).unwrap();
        zip_update_time(member.last_modified(), member.extra_data_fields())
    }

    fn extended_time(seconds: u32) -> [u8; 5] {
        let mut field = [1; 5];
        field[1..].copy_from_slice(&seconds.to_le_bytes());
        field
    }

    #[test]
    fn timestamp_precedence_prefers_ntfs_over_unix_and_dos() {
        let modified = file_time() + Duration::from_nanos(500);
        let mut options = zip_write_options(SimpleFileOptions::default(), Some(modified)).unwrap();
        options
            .add_extra_field(0x5455, extended_time(TIME as u32 - 90), false)
            .unwrap();
        let time = read_written_time(options).unwrap();
        assert!(matches!(time, UpdateTime::FileTime(_)));
        assert_eq!(time.compare(modified), Some(Ordering::Equal));
        assert_eq!(
            time.compare(modified + Duration::from_nanos(100)),
            Some(Ordering::Greater)
        );
        assert_eq!(
            time.compare(modified - Duration::from_nanos(100)),
            Some(Ordering::Less)
        );
    }

    #[test]
    fn unix_extra_fields_compare_seconds_and_pre_epoch_values() {
        let mut options = zip_write_options(SimpleFileOptions::default(), None).unwrap();
        options
            .add_extra_field(0x5455, extended_time(TIME as u32), false)
            .unwrap();
        let time = read_written_time(options).unwrap();
        assert!(matches!(time, UpdateTime::Unix(_)));
        assert_eq!(
            time.compare(file_time() + Duration::from_millis(999)),
            Some(Ordering::Equal)
        );
        assert_eq!(
            time.compare(UNIX_EPOCH - Duration::from_secs(1)),
            Some(Ordering::Less)
        );
        assert_eq!(
            time.compare(UNIX_EPOCH - Duration::from_millis(500)),
            Some(Ordering::Less)
        );
        assert_eq!(
            unix_seconds(UNIX_EPOCH - Duration::from_millis(500)),
            Some((-1, 500_000_000))
        );
    }

    #[test]
    fn dos_only_timestamps_round_up_to_two_seconds() {
        let odd = file_time() + Duration::from_secs(1);
        let rounded = file_time() + Duration::from_secs(2);
        assert_eq!(local_dos_time(odd), local_dos_time(rounded));
        assert_eq!(
            local_dos_time(odd + Duration::from_millis(500)),
            local_dos_time(rounded)
        );
        let dos = zip_date(local_dos_time(rounded).unwrap()).unwrap();
        let options =
            zip_write_options(SimpleFileOptions::default().last_modified_time(dos), None).unwrap();
        let time = read_written_time(options).unwrap();
        assert!(matches!(time, UpdateTime::Dos(_)));
        assert_eq!(time.compare(odd), Some(Ordering::Equal));
        assert_eq!(time.compare(file_time()), Some(Ordering::Less));
        assert_eq!(
            time.compare(rounded + Duration::from_secs(1)),
            Some(Ordering::Greater)
        );
    }

    #[test]
    fn out_of_dos_range_keeps_precise_ntfs_time_and_missing_time_is_absent() {
        assert!(zip_update_time(None, std::iter::empty()).is_none());
        let modified = UNIX_EPOCH - Duration::from_secs(1);
        assert!(zip_date(local_dos_time(modified).unwrap()).is_none());
        let time = read_written_time(
            zip_write_options(SimpleFileOptions::default(), Some(modified)).unwrap(),
        )
        .unwrap();
        assert!(matches!(time, UpdateTime::FileTime(_)));
        assert_eq!(time.compare(modified), Some(Ordering::Equal));
    }
}
