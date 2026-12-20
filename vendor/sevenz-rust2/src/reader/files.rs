use super::*;

impl Archive {
    pub(super) fn read_files_info<R: Read + Seek>(
        header: &mut R,
        archive: &mut Archive,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let num_files = limits.count(
            read_variable_u64(header)?,
            "num files exceeds the available input",
        )?;
        if num_files > limits.max_entries {
            return Err(Error::EntryLimitExceeded {
                max: limits.max_entries,
                actual: num_files,
            });
        }
        let mut files: Vec<ArchiveEntry> = limits.vec(num_files, Default::default())?;
        let mut empty = EmptyFiles::default();
        loop {
            let prop_type = header.read_u8()?;
            if prop_type == K_END {
                break;
            }
            let size = read_variable_u64(header)?;
            match prop_type {
                K_EMPTY_STREAM => empty.read_streams(header, num_files, limits)?,
                K_EMPTY_FILE | K_ANTI => empty.read_flags(header, prop_type, limits)?,
                K_NAME => read_names(header, size, &mut files, limits)?,
                K_C_TIME | K_A_TIME | K_M_TIME | K_WIN_ATTRIBUTES => {
                    read_file_attributes(header, prop_type, &mut files, limits)?;
                }
                K_START_POS => return Err(Error::other("kStartPos is unsupported, please report")),
                K_DUMMY | _ => {
                    // Bound skips against the buffer so the cast to i64 cannot seek backwards.
                    let skip = limits
                        .count(size, "files-info property size exceeds the available input")?;
                    header.seek(SeekFrom::Current(skip as i64))?;
                }
            }
        }
        empty.assign_streams(&mut files, archive.sub_streams_info.as_ref())?;
        archive.files = files;
        Self::calculate_stream_map(archive, limits)
    }
}

#[derive(Default)]
struct EmptyFiles {
    streams: Option<BitSet>,
    // Cache the number of set bits so repeated properties cannot repeatedly scan all files.
    stream_count: usize,
    files: Option<BitSet>,
    anti: Option<BitSet>,
}

impl EmptyFiles {
    fn read_streams(
        &mut self,
        header: &mut impl Read,
        num_files: usize,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        let bits = read_bits(header, num_files, limits)?;
        self.stream_count = bits.len();
        self.streams = Some(bits);
        Ok(())
    }

    fn read_flags(
        &mut self,
        header: &mut impl Read,
        property: u8,
        limits: &mut HeaderLimits,
    ) -> Result<(), Error> {
        if self.streams.is_none() {
            return Err(Error::other(
                "Header format error: kEmptyStream must appear before kEmptyFile",
            ));
        }
        let bits = read_bits(header, self.stream_count, limits)?;
        if property == K_EMPTY_FILE {
            self.files = Some(bits);
        } else {
            self.anti = Some(bits);
        }
        Ok(())
    }

    fn assign_streams(
        &self,
        files: &mut [ArchiveEntry],
        substreams: Option<&SubStreamsInfo>,
    ) -> Result<(), Error> {
        let mut streamed = 0;
        let mut empty = 0;
        for (index, file) in files.iter_mut().enumerate() {
            file.has_stream = self
                .streams
                .as_ref()
                .is_none_or(|bits| !bits.contains(index));
            if file.has_stream {
                assign_stream(file, substreams, streamed)?;
                streamed += 1;
            } else {
                self.assign_empty(file, empty);
                empty += 1;
            }
        }
        // A surplus sub-stream shifts the data of later files onto the wrong entry.
        if streamed != substreams.map_or(0, |info| info.unpack_sizes.len()) {
            return Err(Error::other(
                "Archive declares fewer streamed files than sub-streams",
            ));
        }
        Ok(())
    }

    fn assign_empty(&self, file: &mut ArchiveEntry, index: usize) {
        file.is_directory = self.files.as_ref().is_none_or(|bits| !bits.contains(index));
        file.is_anti_item = self.anti.as_ref().is_some_and(|bits| bits.contains(index));
        file.has_crc = false;
        file.size = 0;
    }
}

fn assign_stream(
    file: &mut ArchiveEntry,
    substreams: Option<&SubStreamsInfo>,
    index: usize,
) -> Result<(), Error> {
    let info = substreams
        .ok_or_else(|| Error::other("Archive contains file with streams but no subStreamsInfo"))?;
    // The counts of streamed files and sub-streams are independent header quantities.
    let (Some(&crc), Some(&size)) = (info.crcs.get(index), info.unpack_sizes.get(index)) else {
        return Err(Error::other(
            "Archive declares more streamed files than sub-streams",
        ));
    };
    file.is_directory = false;
    file.is_anti_item = false;
    file.has_crc = info.has_crc.contains(index);
    file.crc = crc;
    file.size = size;
    Ok(())
}

fn read_names(
    header: &mut impl Read,
    size: u64,
    files: &mut [ArchiveEntry],
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    if header.read_u8()? != 0 {
        return Err(Error::other("Not implemented:external != 0"));
    }
    if size == 0 || (size - 1) & 1 != 0 {
        return Err(Error::other("file names length invalid"));
    }
    let size = limits.count(size, "file names length exceeds the available input")?;
    let mut names = NamesReader::new(header, size - 1, limits);
    for file in files {
        file.name = names
            .next()
            .ok_or_else(|| Error::other("Error parsing file names"))??;
    }
    if names.next().is_some() {
        return Err(Error::other("Error parsing file names"));
    }
    Ok(())
}

fn read_file_attributes(
    header: &mut impl Read,
    property: u8,
    files: &mut [ArchiveEntry],
    limits: &mut HeaderLimits,
) -> Result<(), Error> {
    let defined = read_all_or_bits(header, files.len(), limits)?;
    if header.read_u8()? != 0 {
        return Err(Error::ExternalUnsupported);
    }
    for (index, file) in files.iter_mut().enumerate() {
        let present = defined.contains(index);
        if property == K_WIN_ATTRIBUTES {
            file.has_windows_attributes = present;
            if present {
                file.windows_attributes = header.read_u32()?;
            }
        } else {
            let (has_date, date) = match property {
                K_C_TIME => (&mut file.has_creation_date, &mut file.creation_date),
                K_A_TIME => (&mut file.has_access_date, &mut file.access_date),
                K_M_TIME => (
                    &mut file.has_last_modified_date,
                    &mut file.last_modified_date,
                ),
                _ => unreachable!(),
            };
            *has_date = present;
            if present {
                *date = header.read_u64()?.into();
            }
        }
    }
    Ok(())
}
