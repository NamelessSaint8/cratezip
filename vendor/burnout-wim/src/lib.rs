//! Read the WIM and ESD images of Windows.
//!
//! A Windows ISO holds its system in `sources/install.wim`, or in
//! `sources/install.esd`, which is a WIM file with LZMS compression. One file
//! holds many editions, such as Home and Pro. This crate reads the header and
//! the XML that lists the editions. The XML is not compressed, so no
//! decompressor is needed for it.
//!
//! wimlib is LGPL or GPL, so the reader here is new code, to keep Burnout
//! under the MIT licence. The one exception is the LZMS decompressor in
//! `lzms`, a port of the one of wimlib that its author allowed under the MIT
//! licence; that module says more. Microsoft documents the format in
//! "Windows Imaging File Format (WIM)".

#![forbid(unsafe_code)]

mod blobs;
mod header;
mod huffman;
mod lz77;
pub mod lzms;
mod lzx;
mod metadata;
mod resource;
pub mod sha1;
mod xml;
mod xpress;

use std::io::{Read, Seek, SeekFrom};

use burnout_core::{Error, Result};

pub use blobs::{parse_blobs, Blob};
pub use header::{Compression, Header, Resource, HEADER_BYTES};
pub use metadata::{
    parse_metadata, parse_metadata_strict, Dentry, DetailedMetadata, ExtraStream, Metadata,
    MetadataLimits, RawDentryMetadata, RawFields, ATTRIBUTE_DIRECTORY, ATTRIBUTE_REPARSE_POINT,
};
pub use resource::{read_resource, BlobReader, BlobRequest, ResourceContext, ResourceLimits};

// WIM metadata and lookup records store this identifier on the wire, independently
// of the SHA-1 engine used to verify the bytes it names.
type StreamDigest = [u8; 20];

fn image_error(name: &str, detail: String) -> Error {
    Error::Image {
        path: name.to_string(),
        detail,
    }
}

// Fixed fields are read only after their containing record's bounds are checked.
fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// The largest XML that Burnout reads. An image with many editions holds
/// some tens of KB.
const XML_LIMIT: u64 = 16 * 1024 * 1024;

/// The processor that an edition runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X86,
    Arm,
    Ia64,
    X64,
    Arm64,
    /// A number that the format does not name.
    Other(u32),
}

const ARCHITECTURES: [(u32, Arch, &str); 5] = [
    (0, Arch::X86, "x86"),
    (5, Arch::Arm, "ARM"),
    (6, Arch::Ia64, "IA-64"),
    (9, Arch::X64, "x64"),
    (12, Arch::Arm64, "ARM64"),
];

impl Arch {
    fn from_number(n: u32) -> Arch {
        ARCHITECTURES
            .iter()
            .find(|(number, _, _)| *number == n)
            .map_or(Self::Other(n), |(_, arch, _)| *arch)
    }

    pub fn name(self) -> String {
        if let Self::Other(number) = self {
            return format!("processor {number}");
        }
        ARCHITECTURES
            .iter()
            .find(|(_, arch, _)| *arch == self)
            .unwrap()
            .2
            .to_string()
    }
}

/// One edition of a WIM file, as its XML gives it. A field that the XML does
/// not give is empty, or `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Edition {
    /// The number that Setup and DISM give the edition, from 1.
    pub index: u32,
    pub name: String,
    pub description: String,
    /// The name that Setup shows, when it differs from `name`.
    pub display_name: String,
    /// Such as "Professional" or "Core".
    pub edition_id: String,
    pub arch: Option<Arch>,
    /// Such as "10.0.26100.1742".
    pub version: String,
    pub languages: Vec<String>,
    pub default_language: String,
    /// The bytes of the files of the edition, before compression.
    pub total_bytes: Option<u64>,
    pub file_count: Option<u64>,
    pub dir_count: Option<u64>,
}

impl Edition {
    /// The name to show a person: the display name, or the name.
    pub fn shown_name(&self) -> &str {
        if self.display_name.is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }
}

/// A WIM file: its header and its editions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wim {
    pub header: Header,
    pub editions: Vec<Edition>,
}

impl Wim {
    /// The edition that `text` names: its index, its name or display name,
    /// its edition ID, or the end of its name after a space, such as "Pro" for
    /// "Windows 11 Pro". Case does not matter. A text that names more than one
    /// edition names none.
    pub fn find_edition(&self, text: &str) -> Option<&Edition> {
        let text = text.trim();
        if let Ok(index) = text.parse::<u32>() {
            return self.editions.iter().find(|e| e.index == index);
        }
        let same = |a: &str| !a.is_empty() && a.eq_ignore_ascii_case(text);
        let suffix = format!(" {}", text.to_ascii_lowercase());
        let tests: [&dyn Fn(&Edition) -> bool; 3] = [
            &|e| same(&e.name) || same(&e.display_name),
            &|e| same(&e.edition_id),
            &|e| {
                [&e.name, &e.display_name]
                    .iter()
                    .any(|n| n.to_ascii_lowercase().ends_with(&suffix))
            },
        ];
        for test in tests {
            let mut found = self.editions.iter().filter(|edition| test(edition));
            if let Some(edition) = found.next() {
                return found.next().is_none().then_some(edition);
            }
        }
        None
    }
}

/// Read the header and the editions of the WIM file that `reader` gives.
/// `name` names the file in an error.
pub fn read_wim<R: Read + Seek>(mut reader: R, name: &str) -> Result<Wim> {
    let fault = |detail| image_error(name, detail);
    let mut head = [0u8; HEADER_BYTES];
    reader.seek(SeekFrom::Start(0))?;
    reader
        .read_exact(&mut head)
        .map_err(|_| fault("it is shorter than a WIM header".to_string()))?;
    let header = Header::parse(&head, name)?;

    let xml = header.xml;
    if xml.stored_bytes == 0 {
        return Err(fault("its WIM header gives no XML".to_string()));
    }
    if xml.is_compressed() {
        return Err(fault(
            "its XML is compressed, and Burnout reads XML that is not compressed only".to_string(),
        ));
    }
    if xml.stored_bytes > XML_LIMIT {
        return Err(fault(format!(
            "its XML holds {} bytes, more than the {XML_LIMIT} that Burnout reads",
            xml.stored_bytes
        )));
    }
    let end = xml
        .offset
        .checked_add(xml.stored_bytes)
        .ok_or_else(|| fault("its XML range overflows".to_string()))?;
    let short_xml = || fault(format!("it ends before the end of its XML at byte {end}"));
    let mut bytes = vec![0u8; xml.stored_bytes as usize];
    reader.seek(SeekFrom::Start(xml.offset))?;
    reader.read_exact(&mut bytes).map_err(|_| short_xml())?;
    let text = utf16_text(&bytes).ok_or_else(|| fault("its XML is not UTF-16".to_string()))?;
    let top = xml::parse(&text).map_err(|e| fault(format!("its XML is damaged: {e}")))?;
    let editions = editions(&top).map_err(fault)?;
    if editions.len() != header.image_count as usize {
        return Err(fault(format!(
            "its WIM header counts {} images, and its XML lists {}",
            header.image_count,
            editions.len()
        )));
    }
    Ok(Wim { header, editions })
}

/// Read the offset table of the WIM file that `reader` gives, with the
/// header that `read_wim` read.
pub fn read_blobs<R: Read + Seek>(mut reader: R, header: &Header, name: &str) -> Result<Vec<Blob>> {
    let bytes = read_resource(&mut reader, header, &header.offset_table, name)?;
    parse_blobs(&bytes, name)
}

/// Decode UTF-16LE directly, distinguishing an odd byte count from invalid code units.
fn utf16le(bytes: &[u8]) -> Option<std::result::Result<String, std::char::DecodeUtf16Error>> {
    (bytes.len() % 2 == 0).then(|| {
        let mut text = String::with_capacity(bytes.len() / 2);
        char::decode_utf16(bytes.chunks_exact(2).map(|pair| u16_at(pair, 0)))
            .try_for_each(|unit| unit.map(|character| text.push(character)))
            .map(|()| text)
    })
}

/// The text of UTF-16LE bytes, with or without a byte order mark.
fn utf16_text(bytes: &[u8]) -> Option<String> {
    utf16le(bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(bytes))?.ok()
}

fn editions(top: &xml::Element) -> std::result::Result<Vec<Edition>, String> {
    if !top.name.eq_ignore_ascii_case("WIM") {
        return Err(format!("its XML starts with <{}>, and not <WIM>", top.name));
    }
    let mut editions = Vec::new();
    for image in top.children_named("IMAGE") {
        let index = image
            .attribute("INDEX")
            .and_then(|i| i.parse().ok())
            .ok_or("an <IMAGE> in its XML has no INDEX")?;
        let text = |path: &[&str]| image.text_at(path).unwrap_or("").to_string();
        let number = |path: &[&str]| image.text_at(path).and_then(|t| t.parse::<u64>().ok());
        let windows = image.child("WINDOWS");
        let version = windows
            .and_then(|w| {
                let part = |n: &str| w.text_at(&["VERSION", n]);
                Some(format!(
                    "{}.{}.{}.{}",
                    part("MAJOR")?,
                    part("MINOR")?,
                    part("BUILD")?,
                    part("SPBUILD").unwrap_or("0")
                ))
            })
            .unwrap_or_default();
        let languages = windows
            .and_then(|w| w.child("LANGUAGES"))
            .map(|l| {
                l.children_named("LANGUAGE")
                    .map(|e| e.text.clone())
                    .collect()
            })
            .unwrap_or_default();
        editions.push(Edition {
            index,
            name: text(&["NAME"]),
            description: text(&["DESCRIPTION"]),
            display_name: text(&["DISPLAYNAME"]),
            edition_id: text(&["WINDOWS", "EDITIONID"]),
            arch: number(&["WINDOWS", "ARCH"]).map(|n| Arch::from_number(n as u32)),
            version,
            languages,
            default_language: text(&["WINDOWS", "LANGUAGES", "DEFAULT"]),
            total_bytes: number(&["TOTALBYTES"]),
            file_count: number(&["FILECOUNT"]),
            dir_count: number(&["DIRCOUNT"]),
        });
    }
    editions.sort_by_key(|e| e.index);
    for (i, e) in editions.iter().enumerate() {
        if e.index as usize != i + 1 {
            return Err(format!(
                "the images in its XML are not numbered 1 to {}",
                editions.len()
            ));
        }
    }
    Ok(editions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const XML: &str = r#"<WIM><TOTALBYTES>5000</TOTALBYTES>
<IMAGE INDEX="2"><DIRCOUNT>20</DIRCOUNT><FILECOUNT>100</FILECOUNT><TOTALBYTES>2000</TOTALBYTES>
<WINDOWS><ARCH>9</ARCH><EDITIONID>Professional</EDITIONID>
<LANGUAGES><LANGUAGE>en-US</LANGUAGE><LANGUAGE>de-DE</LANGUAGE><DEFAULT>en-US</DEFAULT></LANGUAGES>
<VERSION><MAJOR>10</MAJOR><MINOR>0</MINOR><BUILD>19041</BUILD><SPBUILD>2006</SPBUILD></VERSION></WINDOWS>
<NAME>Windows 10 Pro</NAME><DESCRIPTION>Windows 10 Pro</DESCRIPTION><DISPLAYNAME>Windows 10 Pro</DISPLAYNAME></IMAGE>
<IMAGE INDEX="1"><TOTALBYTES>1000</TOTALBYTES><WINDOWS><ARCH>12</ARCH><EDITIONID>Core</EDITIONID></WINDOWS>
<NAME>Windows 10 Home</NAME></IMAGE></WIM>"#;

    /// A WIM file with a header, some bytes of resources, and `xml` as
    /// UTF-16LE with a byte order mark.
    fn wim(image_count: u32, xml: &str) -> Vec<u8> {
        let mut text = vec![0xFF, 0xFE];
        for u in xml.encode_utf16() {
            text.extend_from_slice(&u.to_le_bytes());
        }
        let offset = (HEADER_BYTES + 1000) as u64;
        let mut file = header::tests::header(0x0004_0002, image_count, (offset, text.len() as u64));
        file.resize(offset as usize, 0xAB);
        file.extend_from_slice(&text);
        file
    }

    #[test]
    fn known_architecture_numbers_and_names_are_stable() {
        for (number, architecture, name) in [
            (0, Arch::X86, "x86"),
            (5, Arch::Arm, "ARM"),
            (6, Arch::Ia64, "IA-64"),
            (9, Arch::X64, "x64"),
            (12, Arch::Arm64, "ARM64"),
            (13, Arch::Other(13), "processor 13"),
        ] {
            assert_eq!(Arch::from_number(number), architecture);
            assert_eq!(architecture.name(), name);
        }
        assert_eq!(Arch::Other(9).name(), "processor 9");
    }

    #[test]
    fn the_editions_come_from_the_xml_in_the_order_of_their_index() {
        let w = read_wim(Cursor::new(wim(2, XML)), "install.wim").unwrap();
        assert_eq!(w.header.compression(), Compression::Lzx);
        assert_eq!(
            w.editions,
            [
                Edition {
                    index: 1,
                    name: "Windows 10 Home".into(),
                    edition_id: "Core".into(),
                    arch: Some(Arch::Arm64),
                    total_bytes: Some(1000),
                    ..Edition::default()
                },
                Edition {
                    index: 2,
                    name: "Windows 10 Pro".into(),
                    description: "Windows 10 Pro".into(),
                    display_name: "Windows 10 Pro".into(),
                    edition_id: "Professional".into(),
                    arch: Some(Arch::X64),
                    version: "10.0.19041.2006".into(),
                    languages: vec!["en-US".into(), "de-DE".into()],
                    default_language: "en-US".into(),
                    total_bytes: Some(2000),
                    file_count: Some(100),
                    dir_count: Some(20),
                },
            ]
        );
        let home = &w.editions[0];
        assert_eq!(home.shown_name(), "Windows 10 Home");
        assert_eq!(w.editions[1].arch.unwrap().name(), "x64");
    }

    #[test]
    fn an_edition_is_found_by_its_index_its_name_or_the_end_of_its_name() {
        let edition = |index, name: &str, id: &str| Edition {
            index,
            name: name.to_string(),
            edition_id: id.to_string(),
            ..Edition::default()
        };
        let w = Wim {
            header: Header::parse(&header::tests::header(0, 4, (0, 0)), "a").unwrap(),
            editions: vec![
                edition(1, "Windows 11 Home", "Core"),
                edition(2, "Windows 11 Home N", "CoreN"),
                edition(3, "Windows 11 Pro", "Professional"),
                edition(4, "Windows 11 Pro N", "ProfessionalN"),
            ],
        };
        let index = |text: &str| w.find_edition(text).map(|e| e.index);
        for (text, expected) in [
            ("3", Some(3)),
            (" 4 ", Some(4)),
            ("5", None),
            ("windows 11 pro", Some(3)),
            ("Professional", Some(3)),
            ("coren", Some(2)),
            ("Pro", Some(3)),
            ("pro n", Some(4)),
            ("N", None),
            ("Education", None),
            ("", None),
        ] {
            assert_eq!(index(text), expected, "edition {text:?}");
        }
    }

    #[test]
    fn a_name_is_shown_when_there_is_no_display_name() {
        let mut e = Edition {
            name: "A".to_string(),
            ..Edition::default()
        };
        assert_eq!(e.shown_name(), "A");
        e.display_name = "B".to_string();
        assert_eq!(e.shown_name(), "B");
    }

    #[test]
    fn a_count_that_does_not_match_the_header_is_refused() {
        let e = read_wim(Cursor::new(wim(3, XML)), "install.wim").unwrap_err();
        assert!(
            e.to_string()
                .contains("counts 3 images, and its XML lists 2"),
            "{e}"
        );
    }

    #[test]
    fn a_damaged_wim_says_what_is_wrong() {
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (vec![1, 2, 3], "shorter than a WIM header"),
            (
                header::tests::header(0, 1, (u64::MAX, 2)),
                "XML range overflows",
            ),
            (
                wim(1, "<WIM><IMAGE INDEX=\"1\"></WIM>"),
                "its XML is damaged",
            ),
            (
                wim(
                    1,
                    &format!(
                        "<WIM>{}{}</WIM>",
                        "<n>".repeat(80_000),
                        "</n>".repeat(80_000)
                    ),
                ),
                "its XML is damaged: XML nesting exceeds",
            ),
            (wim(1, "<X/>"), "starts with <X>"),
            (wim(1, "<WIM><IMAGE/></WIM>"), "has no INDEX"),
            (
                wim(1, "<WIM><IMAGE INDEX=\"2\"/></WIM>"),
                "not numbered 1 to 1",
            ),
            (
                wim(1, XML)[..HEADER_BYTES + 1100].to_vec(),
                "ends before the end of its XML",
            ),
        ];
        for (bytes, says) in cases {
            let e = read_wim(Cursor::new(bytes), "install.wim").unwrap_err();
            assert!(e.to_string().contains(says), "{says}: {e}");
            assert_eq!(e.kind(), "image");
        }
    }

    #[test]
    fn a_compressed_or_missing_xml_is_refused() {
        let mut b = wim(2, XML);
        b[0x4F] |= Resource::COMPRESSED;
        let e = read_wim(Cursor::new(b), "a.esd").unwrap_err();
        assert!(e.to_string().contains("its XML is compressed"), "{e}");

        let b = header::tests::header(0, 1, (0, 0));
        let e = read_wim(Cursor::new(b), "a.wim").unwrap_err();
        assert!(e.to_string().contains("gives no XML"), "{e}");
    }

    #[test]
    fn utf16_with_and_without_a_mark_is_read() {
        let cases: [(&[u8], Option<&str>); 10] = [
            (&[0xFF, 0xFE, b'a', 0], Some("a")),
            (&[b'a', 0, b'b', 0], Some("ab")),
            (&[0xff, 0xfe], Some("")),
            (&[0xff, 0xfe, 0xff, 0xfe], Some("\u{feff}")),
            (&[0xfe, 0xff], Some("\u{fffe}")),
            (&[0x3d, 0xd8, 0x00, 0xde], Some("😀")),
            (b"a", None),
            (&[0xff, 0xfe, b'a'], None),
            (&[0x00, 0xD8], None),
            (&[0x00, 0xdc], None),
        ];
        for (bytes, expected) in cases {
            assert_eq!(utf16_text(bytes).as_deref(), expected, "{bytes:?}");
        }
    }
}
