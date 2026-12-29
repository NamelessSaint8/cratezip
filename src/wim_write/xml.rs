use super::{ImageStats, MAX_WRITE_IMAGES, filetime};
use crate::wim_image::MAX_METADATA;
use anyhow::{Context, Result, ensure};
use quick_xml::{
    Reader, Writer,
    events::{BytesStart, BytesText, Event},
};
use std::{collections::BTreeSet, time::SystemTime};

pub(super) fn xml_metadata(
    existing: &[u8],
    packed: u64,
    images: &[(Option<usize>, ImageStats)],
) -> Result<Vec<u8>> {
    let xml = if existing.is_empty() {
        ensure!(
            images.iter().all(|(number, _)| number.is_none()),
            "WIM XML is missing image metadata"
        );
        let mut xml = format!("<WIM><TOTALBYTES>{packed}</TOTALBYTES>");
        for (index, (_, stats)) in images.iter().enumerate() {
            xml.push_str(&new_image_xml(index + 1, stats));
        }
        xml.push_str("</WIM>");
        xml
    } else {
        let source = existing.strip_prefix(&[0xff, 0xfe]).unwrap_or(existing);
        ensure!(
            source.len().is_multiple_of(2),
            "Invalid WIM XML byte length"
        );
        let units: Vec<_> = source
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&unit| u16::from_le_bytes(unit))
            .collect();
        update_xml(&String::from_utf16(&units)?, packed, images)?
    };
    let mut output = vec![0xff, 0xfe];
    output.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    ensure!(
        output.len() as u64 <= MAX_METADATA,
        "WIM XML exceeds its size limit"
    );
    Ok(output)
}

fn new_image_xml(number: usize, stats: &ImageStats) -> String {
    let now = filetime(SystemTime::now());
    let time = format!(
        "<HIGHPART>0x{:08X}</HIGHPART><LOWPART>0x{:08X}</LOWPART>",
        now >> 32,
        now as u32
    );
    format!(
        "<IMAGE INDEX=\"{number}\"><NAME>{number}</NAME><DIRCOUNT>{}</DIRCOUNT><FILECOUNT>{}</FILECOUNT><TOTALBYTES>{}</TOTALBYTES><HARDLINKBYTES>{}</HARDLINKBYTES><CREATIONTIME>{time}</CREATIONTIME><LASTMODIFICATIONTIME>{time}</LASTMODIFICATIONTIME></IMAGE>",
        stats.dirs, stats.files, stats.bytes, stats.hard_link_bytes
    )
}

fn update_xml(xml: &str, packed: u64, images: &[(Option<usize>, ImageStats)]) -> Result<String> {
    let mut update = XmlUpdate {
        reader: Reader::from_str(xml),
        writer: Writer::new(Vec::with_capacity(xml.len())),
        depth: 0,
        wim_root: false,
        replacement: None,
        current_image: None,
        seen: BTreeSet::new(),
        images,
        packed,
    };
    loop {
        match update.reader.read_event()? {
            Event::Start(start) => {
                if let Some(start) = update.start(start)? {
                    update.writer.write_event(Event::Start(start))?;
                }
            }
            Event::End(end) => {
                update.end()?;
                update.writer.write_event(Event::End(end))?;
            }
            Event::Eof => break,
            event if update.replacement.is_none() => update.writer.write_event(event)?,
            _ => {}
        }
    }
    update.finish()
}

struct XmlUpdate<'a> {
    reader: Reader<&'a [u8]>,
    writer: Writer<Vec<u8>>,
    depth: usize,
    wim_root: bool,
    replacement: Option<u64>,
    current_image: Option<&'a ImageStats>,
    seen: BTreeSet<usize>,
    images: &'a [(Option<usize>, ImageStats)],
    packed: u64,
}

impl<'a> XmlUpdate<'a> {
    fn finish(self) -> Result<String> {
        ensure!(
            self.depth == 0
                && self
                    .images
                    .iter()
                    .filter_map(|(index, _)| index.as_ref())
                    .all(|index| self.seen.contains(index)),
            "Incomplete WIM XML"
        );
        Ok(String::from_utf8(self.writer.into_inner())?)
    }

    fn start(&mut self, start: BytesStart<'a>) -> Result<Option<BytesStart<'a>>> {
        ensure!(
            self.replacement.is_none() && self.depth < 128,
            "Invalid WIM XML structure"
        );
        if self.depth == 0 {
            self.wim_root = start.name().as_ref() == b"WIM";
        }
        if matches!(
            (self.depth, self.wim_root, start.name().as_ref()),
            (1, true, b"IMAGE")
        ) {
            let start = self.start_image(start)?;
            self.depth += usize::from(start.is_some());
            return Ok(start);
        }
        self.replacement = self.replacement_value(start.name().as_ref());
        self.depth += 1;
        Ok(Some(start))
    }

    fn replacement_value(&self, name: &[u8]) -> Option<u64> {
        match (self.depth, self.wim_root, self.current_image, name) {
            (1, true, _, b"TOTALBYTES") => Some(self.packed),
            (2, _, Some(stats), b"TOTALBYTES") => Some(stats.bytes),
            (2, _, Some(stats), b"DIRCOUNT") => Some(stats.dirs as u64),
            (2, _, Some(stats), b"FILECOUNT") => Some(stats.files as u64),
            (2, _, Some(stats), b"HARDLINKBYTES") => Some(stats.hard_link_bytes),
            _ => None,
        }
    }

    fn start_image(&mut self, start: BytesStart<'a>) -> Result<Option<BytesStart<'a>>> {
        let index = start
            .try_get_attribute("INDEX")?
            .context("Missing WIM XML image index")?;
        let index = std::str::from_utf8(&index.value)?.parse::<usize>()?;
        ensure!(
            (1..=MAX_WRITE_IMAGES).contains(&index),
            "Invalid WIM XML image index"
        );
        ensure!(self.seen.insert(index), "Duplicate WIM XML image index");
        // Retained original image numbers stay ordered; new images are appended.
        let Ok(target) = self
            .images
            .binary_search_by_key(&index, |(original, _)| original.unwrap_or(usize::MAX))
        else {
            self.reader.read_to_end(start.name())?;
            return Ok(None);
        };
        self.current_image = Some(&self.images[target].1);
        if target + 1 == index {
            return Ok(Some(start));
        }
        let mut renamed = start.to_owned();
        renamed.clear_attributes();
        let number = (target + 1).to_string();
        renamed.push_attribute(("INDEX", number.as_str()));
        for attribute in start.attributes() {
            let attribute = attribute?;
            if attribute.key.as_ref() != b"INDEX" {
                renamed.push_attribute(attribute);
            }
        }
        Ok(Some(renamed))
    }

    fn end(&mut self) -> Result<()> {
        if let Some(value) = self.replacement.take() {
            self.writer
                .write_event(Event::Text(BytesText::new(&value.to_string())))?;
        }
        if self.depth == 2 {
            self.current_image = None;
        }
        if self.depth == 1 && self.wim_root {
            for (index, (number, stats)) in self.images.iter().enumerate() {
                if number.is_none() {
                    self.writer
                        .get_mut()
                        .extend_from_slice(new_image_xml(index + 1, stats).as_bytes());
                }
            }
        }
        self.depth = self.depth.saturating_sub(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_and_renamed_images_preserve_only_their_intended_events() {
        let existing = r#"<WIM><TOTALBYTES>0</TOTALBYTES><IMAGE INDEX="1"><NAME>removed</NAME><METADATA><VALUE>obsolete</VALUE></METADATA></IMAGE><IMAGE INDEX="2" CUSTOM="preserved"><NAME>retained</NAME><FILECOUNT>99</FILECOUNT><METADATA><VALUE>kept</VALUE></METADATA></IMAGE></WIM>"#;
        let stats = ImageStats {
            files: 3,
            dirs: 2,
            bytes: 7,
            hard_link_bytes: 0,
        };
        let updated = update_xml(existing, 100, &[(Some(2), stats)]).unwrap();
        assert_eq!(
            updated,
            r#"<WIM><TOTALBYTES>100</TOTALBYTES><IMAGE INDEX="1" CUSTOM="preserved"><NAME>retained</NAME><FILECOUNT>3</FILECOUNT><METADATA><VALUE>kept</VALUE></METADATA></IMAGE></WIM>"#
        );
        assert!(update_xml("<WIM><IMAGE INDEX=\"1\"/><IMAGE INDEX=\"1\"></IMAGE><IMAGE INDEX=\"1\"></IMAGE></WIM>", 0, &[]).is_err());
    }
}

#[cfg(test)]
mod selection_tests;
