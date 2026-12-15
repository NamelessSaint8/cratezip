use super::*;
use crate::InputEntry;
use lzma_rust2::{Lzma2Options, Lzma2Writer};
use std::fs::File;
use std::io::BufWriter;

struct WrittenBlock {
    packed_size: u64,
    size: u64,
    crc: u32,
    dictionary: u8,
}

pub(crate) fn create(items: &[InputEntry], file: &mut File) -> Result<()> {
    ensure!(
        items.len() <= MAX_ENTRIES,
        "Too many files for a 7z archive"
    );
    let mut file = BufWriter::new(file);
    file.write_all(&[0; START as usize])?;
    let mut blocks = Vec::new();
    let mut empty = Vec::with_capacity(items.len());
    let mut empty_files = Vec::new();

    let mut options = Lzma2Options::with_preset(3);
    let maximum_dictionary = options.lzma_options.dict_size;
    for item in items {
        let has_data = !item.directory && item.size != 0;
        empty.push(!has_data);
        if !has_data {
            empty_files.push(!item.directory);
            continue;
        }

        // Small independent blocks do not need the preset's full dictionary.
        let property = (0u8..=40)
            .find(|property| dictionary(*property) >= u64::from(maximum_dictionary).min(item.size))
            .context("Unsupported LZMA2 dictionary size")?;
        options.lzma_options.dict_size = dictionary(property) as u32;
        let offset = file.stream_position()?;
        let mut source =
            File::open(&item.path).with_context(|| format!("Open {}", item.path.display()))?;
        let mut encoder = Lzma2Writer::new(&mut file, options.clone());
        let mut checksum = crc32fast::Hasher::new();
        let mut size = 0;
        let mut buffer = [0; 64 * 1024];
        loop {
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            ensure!(
                size <= item.size,
                "Source file grew during compression: {}",
                item.path.display()
            );
            checksum.update(&buffer[..count]);
            encoder.write_all(&buffer[..count])?;
        }
        encoder.finish()?;
        ensure!(
            size == item.size,
            "Source file shrank during compression: {}",
            item.path.display()
        );
        blocks.push(WrittenBlock {
            packed_size: file.stream_position()? - offset,
            size,
            crc: checksum.finalize(),
            dictionary: property,
        });
    }

    let offset = file.stream_position()? - START;
    let mut header = vec![HEADER];
    if !blocks.is_empty() {
        header.extend_from_slice(&[MAIN_STREAMS, PACK, 0]);
        number(&mut header, blocks.len() as u64);
        header.push(SIZE);
        for block in &blocks {
            number(&mut header, block.packed_size);
        }
        header.extend_from_slice(&[END, UNPACK, FOLDER]);
        number(&mut header, blocks.len() as u64);
        header.push(0); // Inline coder definitions.
        for block in &blocks {
            header.extend_from_slice(&[1, 0x21, 0x21, 1, block.dictionary]);
        }
        header.push(UNPACK_SIZE);
        for block in &blocks {
            number(&mut header, block.size);
        }
        header.extend_from_slice(&[CRC, 1]);
        for block in &blocks {
            header.extend_from_slice(&block.crc.to_le_bytes());
        }
        header.extend_from_slice(&[END, END]);
    }
    header.push(FILES);
    number(&mut header, items.len() as u64);
    if !empty_files.is_empty() {
        property(&mut header, EMPTY_STREAM, &bitset(&empty));
        if empty_files.iter().any(|bit| *bit) {
            property(&mut header, EMPTY_FILE, &bitset(&empty_files));
        }
    }

    let mut names = vec![0]; // Inline UTF-16LE names.
    for item in items {
        for character in item.name.encode_utf16().chain(std::iter::once(0)) {
            names.extend_from_slice(&character.to_le_bytes());
        }
        ensure!(
            names.len() as u64 <= MAX_HEADER,
            "7z filenames exceed the header size limit"
        );
    }
    property(&mut header, NAME, &names);
    header.extend_from_slice(&[END, END]);
    ensure!(
        header.len() as u64 <= MAX_HEADER,
        "7z header exceeds 32 MiB"
    );
    file.write_all(&header)?;

    let mut start = Vec::with_capacity(20);
    start.extend_from_slice(&offset.to_le_bytes());
    start.extend_from_slice(&(header.len() as u64).to_le_bytes());
    start.extend_from_slice(&crc32fast::hash(&header).to_le_bytes());
    file.seek(SeekFrom::Start(0))?;
    file.write_all(MAGIC)?;
    file.write_all(&[0, 4])?;
    file.write_all(&crc32fast::hash(&start).to_le_bytes())?;
    file.write_all(&start)?;
    file.flush()?;
    Ok(())
}

fn dictionary(property: u8) -> u64 {
    (2 + u64::from(property & 1)) << (u64::from(property) / 2 + 11)
}

fn property(header: &mut Vec<u8>, id: u8, bytes: &[u8]) {
    header.push(id);
    number(header, bytes.len() as u64);
    header.extend_from_slice(bytes);
}

fn bitset(values: &[bool]) -> Vec<u8> {
    values
        .chunks(8)
        .map(|chunk| {
            chunk
                .iter()
                .enumerate()
                .fold(0, |bits, (i, &set)| bits | (u8::from(set) << (7 - i)))
        })
        .collect()
}

fn number(header: &mut Vec<u8>, value: u64) {
    for extra in 0..8 {
        if value < (1u64 << (7 * (extra + 1))) {
            let prefix = !(0xffu8 >> extra);
            header.push(prefix | ((value >> (extra * 8)) as u8));
            header.extend_from_slice(&value.to_le_bytes()[..extra]);
            return;
        }
    }
    header.push(0xff);
    header.extend_from_slice(&value.to_le_bytes());
}
