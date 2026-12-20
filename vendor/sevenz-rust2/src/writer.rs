mod counting_writer;
mod encoded;
#[cfg(all(feature = "util", not(target_arch = "wasm32")))]
mod lazy_file_reader;
mod pack_info;
mod raw;
mod seq_reader;
mod source_reader;
mod unpack_info;

#[cfg(not(target_arch = "wasm32"))]
use std::{fs::File, path::Path};
use std::{
    io::{Read, Seek, Write},
    sync::Arc,
};

use self::encoded::{EncodedStream, encode_header, encode_stream};
pub(crate) use counting_writer::CountingWriter;

#[cfg(all(feature = "util", not(target_arch = "wasm32")))]
pub(crate) use self::lazy_file_reader::LazyFileReader;
pub(crate) use self::seq_reader::SeqReader;
pub use self::source_reader::SourceReader;
use self::{pack_info::PackInfo, unpack_info::UnpackInfo};
use crate::{
    ArchiveEntry, AutoFinish, AutoFinisher, ByteWriter, Error,
    archive::*,
    bitset::{BitSet, write_bit_set},
};

macro_rules! write_times {
    //write_i64
    ($fn_name:tt, $nid:expr, $has_time:tt, $time:tt) => {
        write_times!($fn_name, $nid, $has_time, $time, write_u64);
    };
    ($fn_name:tt, $nid:expr, $has_time:tt, $time:tt, $write_fn:tt) => {
        fn $fn_name<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
            let mut num = 0;
            for entry in self.files.iter() {
                if entry.$has_time {
                    num += 1;
                }
            }
            if num > 0 {
                header.write_u8($nid)?;
                let mut temp: Vec<u8> = Vec::with_capacity(128);
                let mut out = &mut temp;
                if num != self.files.len() {
                    out.write_u8(0)?;
                    let mut times = BitSet::with_capacity(self.files.len());
                    for i in 0..self.files.len() {
                        if self.files[i].$has_time {
                            times.insert(i);
                        }
                    }
                    write_bit_set(&mut out, &times)?;
                } else {
                    out.write_u8(1)?;
                }
                out.write_u8(0)?;
                for file in self.files.iter() {
                    if file.$has_time {
                        out.$write_fn((file.$time).into())?;
                    }
                }
                out.flush()?;
                write_u64(header, temp.len() as u64)?;
                header.write_all(&temp)?;
            }
            Ok(())
        }
    };
}

type Result<T> = std::result::Result<T, Error>;

/// Writes a 7z archive file.
pub struct ArchiveWriter<W: Write> {
    output: W,
    files: Vec<ArchiveEntry>,
    content_methods: Arc<Vec<EncoderConfiguration>>,
    pack_info: PackInfo,
    unpack_info: UnpackInfo,
    encrypt_header: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl ArchiveWriter<File> {
    /// Creates a file to write a 7z archive to.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::create(path.as_ref())
            .map_err(|e| Error::file_open(e, path.as_ref().to_string_lossy().to_string()))?;
        Self::new(file)
    }
}

/// Names of the entries in a block, for an error message. Truncated at ~512 bytes, since a solid
/// block can hold many thousands.
fn entries_names(entries: &[ArchiveEntry]) -> String {
    let mut names = String::with_capacity(512);
    for ele in entries.iter() {
        names.push_str(&ele.name);
        names.push(';');
        if names.len() > 512 {
            break;
        }
    }
    names
}

impl<W: Write + Seek> ArchiveWriter<W> {
    /// Prepares writer to write a 7z archive to.
    pub fn new(mut writer: W) -> Result<Self> {
        writer.seek(std::io::SeekFrom::Start(SIGNATURE_HEADER_SIZE))?;

        Ok(Self {
            output: writer,
            files: Default::default(),
            content_methods: Arc::new(vec![EncoderConfiguration::new(EncoderMethod::LZMA2)]),
            pack_info: Default::default(),
            unpack_info: Default::default(),
            encrypt_header: true,
        })
    }

    /// Returns a wrapper around `self` that will finish the stream on drop.
    pub fn auto_finish(self) -> AutoFinisher<Self> {
        AutoFinisher(Some(self))
    }

    /// Sets the default compression methods to use for entry data. Default is LZMA2.
    pub fn set_content_methods(&mut self, content_methods: Vec<EncoderConfiguration>) -> &mut Self {
        if content_methods.is_empty() {
            return self;
        }
        self.content_methods = Arc::new(content_methods);
        self
    }

    /// Whether to enable the encryption of the -header. Default is `true`.
    pub fn set_encrypt_header(&mut self, enabled: bool) {
        self.encrypt_header = enabled;
    }

    /// Non-solid compression - Adds an archive `entry` with data from `reader`.
    ///
    /// # Example
    /// ```no_run
    /// use std::{fs::File, path::Path};
    ///
    /// use sevenz_rust2::*;
    /// let mut sz = ArchiveWriter::create("path/to/dest.7z").expect("create writer ok");
    /// let src = Path::new("path/to/source.txt");
    /// let name = "source.txt".to_string();
    /// let entry = sz
    ///     .push_archive_entry(
    ///         ArchiveEntry::from_path(&src, name),
    ///         Some(File::open(src).unwrap()),
    ///     )
    ///     .expect("ok");
    /// let compressed_size = entry.compressed_size;
    /// sz.finish().expect("done");
    /// ```
    pub fn push_archive_entry<R: Read>(
        &mut self,
        entry: ArchiveEntry,
        reader: Option<R>,
    ) -> Result<&ArchiveEntry> {
        self.with_output_rollback(|writer| writer.encode_entry(entry, reader))?;
        Ok(self.files.last().unwrap())
    }

    fn encode_entry<R: Read>(&mut self, mut entry: ArchiveEntry, reader: Option<R>) -> Result<()> {
        if !entry.is_directory
            && let Some(mut reader) = reader
        {
            let encoded =
                encode_stream(&mut self.output, &self.content_methods, &mut reader, |_| {
                    format!("Encode entry:{}", entry.name())
                })?;
            let size = *encoded.sizes.last().unwrap();
            entry.has_stream = true;
            entry.size = size;
            entry.crc = encoded.crc as u64;
            entry.has_crc = true;
            entry.compressed_crc = encoded.packed_crc as u64;
            entry.compressed_size = encoded.packed_size;
            self.pack_info
                .add_stream(encoded.packed_size, Some(encoded.packed_crc));
            self.unpack_info
                .add(self.content_methods.clone(), encoded.sizes, encoded.crc);
        } else {
            entry.has_stream = false;
            entry.size = 0;
            entry.compressed_size = 0;
            entry.has_crc = false;
        }
        self.files.push(entry);
        Ok(())
    }

    /// Append a block compressed elsewhere by [`prepare_block`].
    ///
    /// Only the parts that must happen in output order: write the bytes, record the pack and block
    /// metadata, take the entries. Everything expensive already happened on whatever thread built
    /// the [`PreparedBlock`].
    ///
    /// A block holding no entries is dropped rather than written, so an empty batch does not put a
    /// junk pack stream and a zero-substream block into the archive.
    pub fn push_prepared_block(&mut self, block: PreparedBlock) -> Result<&mut Self> {
        if block.is_empty() {
            return Ok(self);
        }

        let PreparedBlock {
            compressed,
            encoded,
            entries,
            methods,
            substreams,
        } = block;
        self.with_output_rollback(|writer| {
            writer
                .output
                .write_all(&compressed)
                .map_err(|e| Error::io_msg(e, "push_prepared_block: write".to_string()))
        })?;
        self.pack_info
            .add_stream(encoded.packed_size, Some(encoded.packed_crc));
        self.unpack_info.add_multiple(methods, encoded, substreams);
        self.files.extend(entries);
        Ok(self)
    }

    /// Copy a block of an existing archive into this one as it is encoded, without decoding it.
    ///
    /// The block's packed streams are copied from `source` byte for byte, and its coders, sizes
    /// and CRCs are carried over as they were, so this costs a read and a write of the compressed
    /// bytes and nothing else. Each of its entries is written under the name `rename` returns for
    /// it, keeping the rest of its metadata. That is what makes renaming an entry, dropping one,
    /// or adding to an archive cheap: write the new archive from the old one's blocks, raw.
    ///
    /// A block's entries go together, since leaving one out of a solid block means re-encoding
    /// the others: to drop an entry, decode its block with [`BlockDecoder`](crate::BlockDecoder) and push the rest
    /// again. Entries without data belong to no block, and are pushed with
    /// [`push_archive_entry`](Self::push_archive_entry) and no reader.
    ///
    /// `archive` must be the one `source` holds, as [`Archive::read`] parsed it.
    ///
    /// # Errors
    /// If `block_index` is out of range, the archive has no stream map for the block (it has no
    /// `FilesInfo`), the block's offset in `source` overflows, or the block is missing a CRC
    /// this writer would have to invent: it writes every sub-stream's CRC as defined.
    pub fn push_raw_block<R: Read + Seek>(
        &mut self,
        archive: &Archive,
        block_index: usize,
        source: &mut R,
        mut rename: impl FnMut(&ArchiveEntry) -> String,
    ) -> Result<&mut Self> {
        let block = raw::RawBlock::new(archive, block_index, &mut rename)?;
        self.with_output_rollback(|writer| block.copy_streams(source, &mut writer.output))?;
        for stream in block.streams {
            self.pack_info.add_stream(stream.size, stream.crc);
        }
        self.unpack_info.add_raw(block.block, block.substreams);
        self.files.extend(block.entries);
        Ok(self)
    }

    /// Solid compression - packs `entries` into one pack.
    ///
    /// # Panics
    /// * If `entries`'s length not equals to `reader.reader_len()`
    pub fn push_archive_entries<R: Read>(
        &mut self,
        entries: Vec<ArchiveEntry>,
        reader: Vec<SourceReader<R>>,
    ) -> Result<&mut Self> {
        assert_eq!(reader.len(), entries.len());
        self.with_output_rollback(|writer| writer.encode_entries(entries, reader))?;
        Ok(self)
    }

    fn with_output_rollback<T>(
        &mut self,
        encode: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let position = self.output.stream_position()?;
        match encode(self) {
            Ok(value) => Ok(value),
            Err(error) => {
                self.output.seek(std::io::SeekFrom::Start(position))?;
                Err(error)
            }
        }
    }

    fn encode_entries<R: Read>(
        &mut self,
        mut entries: Vec<ArchiveEntry>,
        reader: Vec<SourceReader<R>>,
    ) -> Result<()> {
        let mut reader = SeqReader::new(reader);
        let encoded = encode_stream(
            &mut self.output,
            &self.content_methods,
            &mut reader,
            |phase| {
                let subject = if matches!(phase, "read source" | "encode") {
                    "entries"
                } else {
                    "entry"
                };
                format!("Encode {subject}:{}", entries_names(&entries))
            },
        )?;
        let substreams = sub_streams(&mut entries, &reader)?;
        self.pack_info
            .add_stream(encoded.packed_size, Some(encoded.packed_crc));
        self.unpack_info
            .add_multiple(self.content_methods.clone(), encoded, substreams);
        self.files.extend(entries);
        Ok(())
    }

    /// Finishes the compression.
    pub fn finish(mut self) -> std::io::Result<W> {
        let mut header: Vec<u8> = Vec::with_capacity(64 * 1024);
        self.write_encoded_header(&mut header)?;
        let header_pos = self.output.stream_position()?;
        self.output.write_all(&header)?;
        let crc32 = crc32fast::hash(&header);
        let mut hh = [0u8; SIGNATURE_HEADER_SIZE as usize];
        {
            let mut hhw = hh.as_mut_slice();
            //sig
            hhw.write_all(SEVEN_Z_SIGNATURE)?;
            //version
            hhw.write_u8(0)?;
            hhw.write_u8(4)?;
            //placeholder for crc: index = 8
            hhw.write_u32(0)?;

            // start header
            hhw.write_u64(header_pos - SIGNATURE_HEADER_SIZE)?;
            hhw.write_u64(0xFFFFFFFF & header.len() as u64)?;
            hhw.write_u32(crc32)?;
        }
        let crc32 = crc32fast::hash(&hh[12..]);
        hh[8..12].copy_from_slice(&crc32.to_le_bytes());

        self.output.seek(std::io::SeekFrom::Start(0))?;
        self.output.write_all(&hh)?;
        self.output.flush()?;
        Ok(self.output)
    }

    fn write_header<H: Write>(&mut self, header: &mut H) -> std::io::Result<()> {
        header.write_u8(K_HEADER)?;
        header.write_u8(K_MAIN_STREAMS_INFO)?;
        self.write_streams_info(header)?;
        self.write_files_info(header)?;
        header.write_u8(K_END)?;
        Ok(())
    }

    fn header_methods(&self) -> (Arc<Vec<EncoderConfiguration>>, bool) {
        let mut methods = Vec::new();
        if self.encrypt_header
            && let Some(config) = self
                .content_methods
                .iter()
                .find(|conf| conf.method.id() == EncoderMethod::AES256_SHA256.id())
        {
            methods.push(config.clone());
        }
        let encrypted = !methods.is_empty();
        methods.push(EncoderConfiguration::new(EncoderMethod::LZMA));
        (Arc::new(methods), encrypted)
    }

    fn write_encoded_header<H: Write>(&mut self, header: &mut H) -> std::io::Result<()> {
        let mut raw_header = Vec::with_capacity(64 * 1024);
        self.write_header(&mut raw_header)?;
        let (methods, encrypted) = self.header_methods();
        let (encoded_data, encoded) = encode_header(&raw_header, &methods)?;
        if !encrypted && encoded.packed_size + 20 >= raw_header.len() as u64 {
            // Store the raw header when compression increases its size.
            return header.write_all(&raw_header);
        }
        let position = self.output.stream_position()?;
        let mut pack_info = PackInfo::default();
        pack_info.pos = position - SIGNATURE_HEADER_SIZE;
        self.output
            .write_all(&encoded_data[..encoded.packed_size as usize])?;
        pack_info.add_stream(encoded.packed_size, Some(encoded.packed_crc));

        let mut unpack_info = UnpackInfo::default();
        unpack_info.add(methods, encoded.sizes, encoded.crc);
        header.write_u8(K_ENCODED_HEADER)?;
        pack_info.write_to(header)?;
        unpack_info.write_to(header, true)?;
        header.write_u8(K_END)
    }

    fn write_streams_info<H: Write>(&mut self, header: &mut H) -> std::io::Result<()> {
        if self.pack_info.len() > 0 {
            self.pack_info.write_to(header)?;
            self.unpack_info.write_to(header, false)?;
        }
        self.unpack_info.write_substreams(header)?;

        header.write_u8(K_END)?;
        Ok(())
    }

    fn write_files_info<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        header.write_u8(K_FILES_INFO)?;
        write_u64(header, self.files.len() as u64)?;
        self.write_file_empty_streams(header)?;
        self.write_file_empty_files(header)?;
        self.write_file_anti_items(header)?;
        self.write_file_names(header)?;
        self.write_file_ctimes(header)?;
        self.write_file_atimes(header)?;
        self.write_file_mtimes(header)?;
        self.write_file_windows_attrs(header)?;
        header.write_u8(K_END)?;
        Ok(())
    }

    fn write_file_empty_streams<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        write_file_bits(
            header,
            K_EMPTY_STREAM,
            self.files.iter(),
            self.files.len(),
            |entry| !entry.has_stream,
        )
    }

    fn empty_stream_count(&self) -> usize {
        self.files.iter().filter(|entry| !entry.has_stream).count()
    }

    fn empty_streams(&self) -> impl Iterator<Item = &ArchiveEntry> {
        self.files.iter().filter(|entry| !entry.has_stream)
    }

    fn write_file_empty_files<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        write_file_bits(
            header,
            K_EMPTY_FILE,
            self.empty_streams(),
            self.empty_stream_count(),
            |entry| !entry.is_directory(),
        )
    }

    fn write_file_anti_items<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        write_file_bits(
            header,
            K_ANTI,
            self.empty_streams(),
            self.empty_stream_count(),
            ArchiveEntry::is_anti_item,
        )
    }

    fn write_file_names<H: Write>(&self, header: &mut H) -> std::io::Result<()> {
        header.write_u8(K_NAME)?;
        let mut temp: Vec<u8> = Vec::with_capacity(128);
        let out = &mut temp;
        out.write_u8(0)?;
        for file in self.files.iter() {
            for c in file.name().encode_utf16() {
                let buf = c.to_le_bytes();
                out.write_all(&buf)?;
            }
            out.write_all(&[0u8; 2])?;
        }
        write_u64(header, temp.len() as u64)?;
        header.write_all(temp.as_slice())?;
        Ok(())
    }

    write_times!(
        write_file_ctimes,
        K_C_TIME,
        has_creation_date,
        creation_date
    );
    write_times!(write_file_atimes, K_A_TIME, has_access_date, access_date);
    write_times!(
        write_file_mtimes,
        K_M_TIME,
        has_last_modified_date,
        last_modified_date
    );
    write_times!(
        write_file_windows_attrs,
        K_WIN_ATTRIBUTES,
        has_windows_attributes,
        windows_attributes,
        write_u32
    );
}

impl<W: Write + Seek> AutoFinish for ArchiveWriter<W> {
    fn finish_ignore_error(self) {
        let _ = self.finish();
    }
}

// A property is omitted when every bit is false. The bit set retains the full
// population length even when the final files do not set a bit.
fn write_file_bits<'a, W: Write>(
    header: &mut W,
    property: u8,
    entries: impl Iterator<Item = &'a ArchiveEntry>,
    count: usize,
    is_set: impl Fn(&ArchiveEntry) -> bool,
) -> std::io::Result<()> {
    let mut marked = entries
        .enumerate()
        .filter_map(|(index, entry)| is_set(entry).then_some(index));
    let Some(first) = marked.next() else {
        return Ok(());
    };
    let mut bits = BitSet::with_capacity(count);
    bits.insert(first);
    for index in marked {
        bits.insert(index);
    }
    header.write_u8(property)?;
    let mut temp = Vec::with_capacity(count.div_ceil(8));
    write_bit_set(&mut temp, &bits)?;
    write_u64(header, temp.len() as u64)?;
    header.write_all(&temp)
}

pub(crate) fn write_u64<W: Write>(header: &mut W, mut value: u64) -> std::io::Result<()> {
    let mut first = 0;
    let mut mask = 0x80;
    let mut i = 0;
    while i < 8 {
        if value < (1u64 << (7 * (i + 1))) {
            first |= value >> (8 * i);
            break;
        }
        first |= mask;
        mask >>= 1;
        i += 1;
    }
    header.write_u8((first & 0xFF) as u8)?;
    while i > 0 {
        header.write_u8((value & 0xFF) as u8)?;
        value >>= 8;
        i -= 1;
    }
    Ok(())
}

/// A solid block compressed away from any writer, ready to be appended by
/// [`ArchiveWriter::push_prepared_block`].
///
/// **This holds the entire compressed block in memory** until it is pushed, where
/// [`ArchiveWriter::push_archive_entries`] streams into the output as it encodes. That is inherent
/// to preparing a block off-thread, and it is what a caller sizing its batches is signing up for:
/// peak memory is roughly the compressed size of every block in flight at once.
#[derive(Debug)]
pub struct PreparedBlock {
    compressed: Vec<u8>,
    encoded: EncodedStream,
    entries: Vec<ArchiveEntry>,
    methods: Arc<Vec<EncoderConfiguration>>,
    substreams: SubStreams,
}

impl PreparedBlock {
    /// Compressed size in bytes, before it is appended.
    pub fn compressed_len(&self) -> usize {
        self.compressed.len()
    }

    /// Number of entries in the block.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the block holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Sizes and CRCs of the sub-streams of a solid block, one for each entry with a stream, in
/// order. Sets the size and CRC of every entry from the data its reader returned. An entry
/// without a stream has no sub-stream, and its reader must return no data.
#[derive(Debug)]
pub(super) struct SubStreams {
    sizes: Vec<u64>,
    crcs: Vec<u32>,
}

fn sub_streams<R>(entries: &mut [ArchiveEntry], readers: &[SourceReader<R>]) -> Result<SubStreams> {
    let mut sizes = Vec::with_capacity(entries.len());
    let mut crcs = Vec::with_capacity(entries.len());
    for (entry, reader) in entries.iter_mut().zip(readers) {
        if !entry.has_stream {
            if reader.read_count() != 0 {
                return Err(Error::other(format!(
                    "entry '{}' has no stream, but its reader returned {} bytes",
                    entry.name,
                    reader.read_count()
                )));
            }
            entry.crc = 0;
            entry.size = 0;
            entry.has_crc = false;
            continue;
        }
        entry.crc = reader.crc_value() as u64;
        entry.size = reader.read_count() as u64;
        entry.has_crc = true;
        sizes.push(entry.size);
        crcs.push(entry.crc as u32);
    }
    Ok(SubStreams { sizes, crcs })
}

/// Compress `entries` into one solid block using `methods`, without a writer.
///
/// Mirrors the encoding half of [`ArchiveWriter::push_archive_entries`], writing into memory instead
/// of the archive. Safe to call on a worker thread; the result is appended later with
/// [`ArchiveWriter::push_prepared_block`], which is what fixes the order.
///
/// Returns an error if `methods` is empty, or if `entries` and `reader` differ in length.
pub fn prepare_block<R: Read>(
    methods: Arc<Vec<EncoderConfiguration>>,
    entries: Vec<ArchiveEntry>,
    reader: Vec<SourceReader<R>>,
) -> Result<PreparedBlock> {
    if methods.is_empty() {
        return Err(Error::other("prepare_block: `methods` must not be empty"));
    }

    let mut entries = entries;
    let mut r = SeqReader::new(reader);
    if r.reader_len() != entries.len() {
        return Err(Error::other(format!(
            "prepare_block: {} entries against {} readers",
            entries.len(),
            r.reader_len()
        )));
    }

    let mut compressed = Vec::new();
    let encoded = encode_stream(&mut compressed, &methods, &mut r, |phase| {
        format!("prepare_block: {phase}:{}", entries_names(&entries))
    })?;
    let substreams = sub_streams(&mut entries, &r)?;
    Ok(PreparedBlock {
        compressed,
        encoded,
        entries,
        methods,
        substreams,
    })
}
