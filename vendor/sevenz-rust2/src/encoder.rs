#[cfg(target_has_atomic = "64")]
use std::sync::atomic::AtomicU64;
use std::{
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use lzma_rust2::{
    EncoderCancelled, Lzma2Writer, Lzma2WriterMt, LzmaWriter,
    filter::{bcj::BcjWriter, delta::DeltaWriter},
};

#[cfg(feature = "brotli")]
use crate::codec::brotli::BrotliEncoder;
#[cfg(feature = "lz4")]
use crate::codec::lz4::Lz4Encoder;
#[cfg(feature = "brotli")]
use crate::encoder_options::BrotliOptions;
#[cfg(feature = "bzip2")]
use crate::encoder_options::Bzip2Options;
#[cfg(feature = "deflate")]
use crate::encoder_options::DeflateOptions;
#[cfg(feature = "lz4")]
use crate::encoder_options::Lz4Options;
#[cfg(feature = "ppmd")]
use crate::encoder_options::PpmdOptions;
#[cfg(feature = "zstd")]
use crate::encoder_options::ZstandardOptions;
#[cfg(feature = "aes256")]
use crate::encryption::Aes256Sha256Encoder;
use crate::{
    Error,
    archive::{EncoderConfiguration, EncoderMethod},
    encoder_options::{DeltaOptions, EncoderOptions, Lzma2Options, LzmaOptions},
    writer::CountingWriter,
};

pub(crate) enum Encoder<W: Write> {
    Copy(CountingWriter<W>),
    Bcj(Option<BcjWriter<CountingWriter<W>>>),
    Delta(DeltaWriter<CountingWriter<W>>),
    Lzma(Option<LzmaWriter<CountingWriter<W>>>),
    Lzma2 {
        writer: Option<Lzma2Writer<CountingWriter<W>>>,
        #[cfg(target_has_atomic = "64")]
        progress: Option<Arc<AtomicU64>>,
        cancellation: Option<Arc<AtomicBool>>,
    },
    Lzma2Mt(Option<Lzma2WriterMt<CountingWriter<W>>>),
    #[cfg(feature = "ppmd")]
    Ppmd(Option<Box<ppmd_rust::Ppmd7Encoder<CountingWriter<W>>>>),
    #[cfg(feature = "brotli")]
    Brotli(BrotliEncoder<CountingWriter<W>>),
    #[cfg(feature = "bzip2")]
    Bzip2(Option<bzip2::write::BzEncoder<CountingWriter<W>>>),
    #[cfg(feature = "deflate")]
    Deflate(Option<flate2::write::DeflateEncoder<CountingWriter<W>>>),
    #[cfg(feature = "lz4")]
    Lz4(Option<Lz4Encoder<CountingWriter<W>>>),
    #[cfg(feature = "zstd")]
    Zstd(Option<zstd::Encoder<'static, CountingWriter<W>>>),
    #[cfg(feature = "aes256")]
    Aes(Aes256Sha256Encoder<CountingWriter<W>>),
}

impl<W: Write> Write for Encoder<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // Some encoder need to finish the encoding process. Because of lifetime limitations on
        // dynamic dispatch, we need to implement an implicit contract, where empty writes with
        // "&[]" trigger the call to "finish()". We need to also make sure to propagate the empty
        // write into the inner writer, so that the whole chain of encoders can properly finish
        // their data stream. Not a great way to do it, but I couldn't get a proper dynamic
        // dispatch based approach to work.
        match self {
            Encoder::Copy(w) => w.write(buf),
            Encoder::Delta(w) => w.write(buf),
            Encoder::Bcj(w) => write_or_finish(w, buf, |writer| {
                writer.finish()?.write(&[])?;
                Ok(0)
            }),
            Encoder::Lzma(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            Encoder::Lzma2 {
                writer,
                #[cfg(target_has_atomic = "64")]
                progress,
                cancellation,
            } => write_lzma2(
                writer,
                buf,
                #[cfg(target_has_atomic = "64")]
                progress,
                cancellation,
            ),
            Encoder::Lzma2Mt(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            #[cfg(feature = "ppmd")]
            Encoder::Ppmd(w) => write_or_finish(w, buf, |writer| writer.finish(false)?.write(&[])),
            #[cfg(feature = "brotli")]
            Encoder::Brotli(w) => w.write(buf),
            #[cfg(feature = "bzip2")]
            Encoder::Bzip2(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            #[cfg(feature = "deflate")]
            Encoder::Deflate(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            #[cfg(feature = "lz4")]
            Encoder::Lz4(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            #[cfg(feature = "zstd")]
            Encoder::Zstd(w) => write_or_finish(w, buf, |writer| finish_inner(writer.finish()?)),
            #[cfg(feature = "aes256")]
            Encoder::Aes(w) => w.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Encoder::Copy(w) => w.flush(),
            Encoder::Bcj(w) => w.as_mut().unwrap().flush(),
            Encoder::Delta(w) => w.flush(),
            Encoder::Lzma(w) => w.as_mut().unwrap().flush(),
            Encoder::Lzma2 { writer: w, .. } => w.as_mut().unwrap().flush(),
            Encoder::Lzma2Mt(w) => w.as_mut().unwrap().flush(),
            #[cfg(feature = "brotli")]
            Encoder::Brotli(w) => w.flush(),
            #[cfg(feature = "ppmd")]
            Encoder::Ppmd(w) => w.as_mut().unwrap().get_mut().flush(),
            #[cfg(feature = "bzip2")]
            Encoder::Bzip2(w) => w.as_mut().unwrap().flush(),
            #[cfg(feature = "deflate")]
            Encoder::Deflate(w) => w.as_mut().unwrap().flush(),
            #[cfg(feature = "lz4")]
            Encoder::Lz4(w) => w.as_mut().unwrap().flush(),
            #[cfg(feature = "zstd")]
            Encoder::Zstd(w) => w.as_mut().unwrap().flush(),
            #[cfg(feature = "aes256")]
            Encoder::Aes(w) => w.flush(),
        }
    }
}

fn write_or_finish<T: Write>(
    writer: &mut Option<T>,
    buf: &[u8],
    finish: impl FnOnce(T) -> std::io::Result<usize>,
) -> std::io::Result<usize> {
    if buf.is_empty() {
        finish(writer.take().unwrap())
    } else {
        writer.as_mut().unwrap().write(buf)
    }
}

// Preserve the empty-write termination contract of these encoders, including
// the ignored result of propagating the empty write to the inner stream.
fn finish_inner(mut inner: impl Write) -> std::io::Result<usize> {
    let _ = inner.write(&[]);
    Ok(0)
}

fn write_lzma2<W: Write>(
    writer: &mut Option<Lzma2Writer<CountingWriter<W>>>,
    buf: &[u8],
    #[cfg(target_has_atomic = "64")] progress: &Option<Arc<AtomicU64>>,
    cancellation: &Option<Arc<AtomicBool>>,
) -> std::io::Result<usize> {
    if cancellation
        .as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
    {
        return Err(std::io::Error::other(EncoderCancelled));
    }
    let written = write_or_finish(writer, buf, |writer| finish_inner(writer.finish()?))?;
    #[cfg(target_has_atomic = "64")]
    if !buf.is_empty()
        && let Some(progress) = progress
    {
        progress.fetch_add(written as u64, Ordering::Relaxed);
    }
    Ok(written)
}

fn validate_lzma_dictionary_size(dict_size: u32) -> Result<(), Error> {
    // Keep the binary tree's two indices per dictionary position within i32,
    // and its Vec<i32> allocation within the platform's isize::MAX bytes.
    // This also leaves room for the encoder's lookahead and reserve buffers.
    let max_dict_size = ((1u64 << 30) - 1).min(isize::MAX as u64 / 8 - 1);
    if !(u64::from(lzma_rust2::DICT_SIZE_MIN)..=max_dict_size).contains(&u64::from(dict_size)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsupported LZMA dictionary size: {dict_size} (maximum {max_dict_size})"),
        )
        .into());
    }
    Ok(())
}

pub(crate) fn add_encoder<W: Write>(
    input: CountingWriter<W>,
    method_config: &EncoderConfiguration,
) -> Result<Encoder<W>, Error> {
    let options = method_config.options.as_ref();
    match method_config.method.id() {
        EncoderMethod::ID_LZMA => encode_lzma(input, options),
        EncoderMethod::ID_LZMA2 => encode_lzma2(input, options),
        #[cfg(feature = "ppmd")]
        EncoderMethod::ID_PPMD => encode_ppmd(input, options),
        #[cfg(feature = "aes256")]
        EncoderMethod::ID_AES256_SHA256 => {
            let options = match options {
                Some(EncoderOptions::Aes(p)) => p,
                _ => return Err(Error::PasswordRequired),
            };
            Ok(Encoder::Aes(Aes256Sha256Encoder::new(input, options)?))
        }
        _ => encode_external(input, method_config.method, options),
    }
}

fn lzma_options(options: Option<&EncoderOptions>) -> LzmaOptions {
    match options {
        Some(EncoderOptions::Lzma(options)) => options.clone(),
        _ => LzmaOptions::default(),
    }
}

fn lzma2_options(options: Option<&EncoderOptions>) -> Lzma2Options {
    match options {
        Some(EncoderOptions::Lzma2(options)) => options.clone(),
        _ => Lzma2Options::default(),
    }
}

#[cfg(feature = "ppmd")]
fn ppmd_options(options: Option<&EncoderOptions>) -> PpmdOptions {
    match options {
        Some(EncoderOptions::Ppmd(options)) => *options,
        _ => PpmdOptions::default(),
    }
}

#[cfg(feature = "brotli")]
fn brotli_options(options: Option<&EncoderOptions>) -> BrotliOptions {
    match options {
        Some(EncoderOptions::Brotli(options)) => *options,
        _ => BrotliOptions::default(),
    }
}

#[cfg(feature = "bzip2")]
fn bzip2_options(options: Option<&EncoderOptions>) -> Bzip2Options {
    match options {
        Some(EncoderOptions::Bzip2(options)) => *options,
        _ => Bzip2Options::default(),
    }
}

#[cfg(feature = "deflate")]
fn deflate_options(options: Option<&EncoderOptions>) -> DeflateOptions {
    match options {
        Some(EncoderOptions::Deflate(options)) => *options,
        _ => DeflateOptions::default(),
    }
}

#[cfg(feature = "lz4")]
fn lz4_options(options: Option<&EncoderOptions>) -> Lz4Options {
    match options {
        Some(EncoderOptions::Lz4(options)) => *options,
        _ => Lz4Options::default(),
    }
}

#[cfg(feature = "zstd")]
fn zstd_options(options: Option<&EncoderOptions>) -> ZstandardOptions {
    match options {
        Some(EncoderOptions::Zstd(options)) => *options,
        _ => ZstandardOptions::default(),
    }
}

fn delta_options(options: Option<&EncoderOptions>) -> DeltaOptions {
    match options {
        Some(EncoderOptions::Delta(options)) => *options,
        _ => DeltaOptions::default(),
    }
}

fn encode_lzma<W: Write>(
    input: CountingWriter<W>,
    options: Option<&EncoderOptions>,
) -> Result<Encoder<W>, Error> {
    let options = lzma_options(options);
    validate_lzma_dictionary_size(options.0.dict_size)?;
    let lz = LzmaWriter::new_no_header(input, &options.0, false)?;
    Ok(Encoder::Lzma(Some(lz)))
}

fn encode_lzma2<W: Write>(
    input: CountingWriter<W>,
    options: Option<&EncoderOptions>,
) -> Result<Encoder<W>, Error> {
    let lzma2_options = lzma2_options(options);

    validate_lzma_dictionary_size(lzma2_options.options.lzma_options.dict_size)?;
    let encoder = match lzma2_options.threads {
        0 | 1 => Encoder::Lzma2 {
            writer: Some(Lzma2Writer::new(input, lzma2_options.options)),
            #[cfg(target_has_atomic = "64")]
            progress: lzma2_options.progress,
            cancellation: lzma2_options.cancellation,
        },
        _ => {
            let threads = lzma2_options.threads;
            let mut writer = Lzma2WriterMt::new(input, lzma2_options.options, threads)?;
            #[cfg(target_has_atomic = "64")]
            if let Some(progress) = lzma2_options.progress {
                writer.set_progress(progress)?;
            }
            if let Some(cancellation) = lzma2_options.cancellation {
                writer.set_cancellation(cancellation)?;
            }
            Encoder::Lzma2Mt(Some(writer))
        }
    };

    Ok(encoder)
}

#[cfg(feature = "ppmd")]
fn encode_ppmd<W: Write>(
    input: CountingWriter<W>,
    options: Option<&EncoderOptions>,
) -> Result<Encoder<W>, Error> {
    let options = ppmd_options(options);

    let ppmd_encoder = ppmd_rust::Ppmd7Encoder::new(input, options.order, options.memory_size)
        .map_err(|err| Error::other(err.to_string()))?;

    Ok(Encoder::Ppmd(Some(Box::new(ppmd_encoder))))
}

fn encode_external<W: Write>(
    input: CountingWriter<W>,
    method: EncoderMethod,
    options: Option<&EncoderOptions>,
) -> Result<Encoder<W>, Error> {
    match method.id() {
        #[cfg(feature = "brotli")]
        EncoderMethod::ID_BROTLI => {
            let options = brotli_options(options);

            let brotli_encoder = BrotliEncoder::new(
                input,
                options.quality,
                options.window,
                options.skippable_frame_size as usize,
            )?;

            Ok(Encoder::Brotli(brotli_encoder))
        }
        #[cfg(feature = "bzip2")]
        EncoderMethod::ID_BZIP2 => {
            let options = bzip2_options(options);

            let bzip2_encoder =
                bzip2::write::BzEncoder::new(input, bzip2::Compression::new(options.0));

            Ok(Encoder::Bzip2(Some(bzip2_encoder)))
        }
        #[cfg(feature = "deflate")]
        EncoderMethod::ID_DEFLATE => {
            let options = deflate_options(options);

            let deflate_encoder =
                flate2::write::DeflateEncoder::new(input, flate2::Compression::new(options.0));
            Ok(Encoder::Deflate(Some(deflate_encoder)))
        }
        #[cfg(feature = "lz4")]
        EncoderMethod::ID_LZ4 => {
            let options = lz4_options(options);

            let lz4_encoder = Lz4Encoder::new(input, options.skippable_frame_size as usize)?;

            Ok(Encoder::Lz4(Some(lz4_encoder)))
        }
        #[cfg(feature = "zstd")]
        EncoderMethod::ID_ZSTD => {
            let options = zstd_options(options);

            let zstd_encoder = zstd::Encoder::new(input, options.0 as i32)?;

            Ok(Encoder::Zstd(Some(zstd_encoder)))
        }
        _ => encode_filter(input, method, options),
    }
}

fn encode_filter<W: Write>(
    input: CountingWriter<W>,
    method: EncoderMethod,
    options: Option<&EncoderOptions>,
) -> Result<Encoder<W>, Error> {
    match method.id() {
        EncoderMethod::ID_COPY => Ok(Encoder::Copy(input)),
        EncoderMethod::ID_DELTA => {
            let options = delta_options(options);
            let dw = DeltaWriter::new(input, options.0 as usize);
            Ok(Encoder::Delta(dw))
        }
        EncoderMethod::ID_BCJ_X86 => Ok(Encoder::Bcj(Some(BcjWriter::new_x86(input, 0)))),
        EncoderMethod::ID_BCJ_ARM => Ok(Encoder::Bcj(Some(BcjWriter::new_arm(input, 0)))),
        EncoderMethod::ID_BCJ_ARM_THUMB => {
            Ok(Encoder::Bcj(Some(BcjWriter::new_arm_thumb(input, 0))))
        }
        EncoderMethod::ID_BCJ_ARM64 => Ok(Encoder::Bcj(Some(BcjWriter::new_arm64(input, 0)))),
        EncoderMethod::ID_BCJ_IA64 => Ok(Encoder::Bcj(Some(BcjWriter::new_ia64(input, 0)))),
        EncoderMethod::ID_BCJ_SPARC => Ok(Encoder::Bcj(Some(BcjWriter::new_sparc(input, 0)))),
        EncoderMethod::ID_BCJ_PPC => Ok(Encoder::Bcj(Some(BcjWriter::new_ppc(input, 0)))),
        EncoderMethod::ID_BCJ_RISCV => Ok(Encoder::Bcj(Some(BcjWriter::new_riscv(input, 0)))),
        _ => Err(Error::UnsupportedCompressionMethod(
            method.name().to_string(),
        )),
    }
}

pub(crate) fn get_options_as_properties<'a>(
    method: EncoderMethod,
    options: Option<&EncoderOptions>,
    out: &'a mut [u8],
) -> &'a [u8] {
    match method.id() {
        EncoderMethod::ID_DELTA => {
            let options = delta_options(options);

            out[0] = options.0.saturating_sub(1) as u8;
            &out[0..1]
        }
        EncoderMethod::ID_LZMA2 => {
            let options = lzma2_options(options);
            let dict_size = options.options.lzma_options.dict_size;
            let lead = dict_size.leading_zeros();
            let second_bit = (dict_size >> (30u32.wrapping_sub(lead))).wrapping_sub(2);
            let prop = (19u32.wrapping_sub(lead) * 2 + second_bit) as u8;
            out[0] = prop;
            &out[0..1]
        }
        EncoderMethod::ID_LZMA => {
            let options = lzma_options(options);
            let dict_size = options.0.dict_size;
            out[0] = options.0.get_props();
            out[1..5].copy_from_slice(dict_size.to_le_bytes().as_ref());
            &out[0..5]
        }
        #[cfg(feature = "ppmd")]
        EncoderMethod::ID_PPMD => {
            let options = ppmd_options(options);

            out[0] = options.order as u8;
            out[1..5].copy_from_slice(&options.memory_size.to_le_bytes());
            &out[0..5]
        }
        _ => external_properties(method, options, out),
    }
}

fn external_properties<'a>(
    method: EncoderMethod,
    options: Option<&EncoderOptions>,
    out: &'a mut [u8],
) -> &'a [u8] {
    match method.id() {
        #[cfg(feature = "brotli")]
        EncoderMethod::ID_BROTLI => {
            let version_major = brotli::VERSION;
            let version_minor = 0;
            let options = brotli_options(options);

            out[0] = version_major;
            out[1] = version_minor;
            out[2] = options.quality as u8;
            &out[0..3]
        }
        #[cfg(feature = "lz4")]
        EncoderMethod::ID_LZ4 => {
            // Since we use lz4_flex, we only support one compression level
            // and set the version to 1.0 for best compatibility.
            out[0] = 1; // Major version
            out[1] = 0; // Minor version
            out[2] = 3; // Fast compression
            &out[0..3]
        }
        #[cfg(feature = "zstd")]
        EncoderMethod::ID_ZSTD => {
            let version_major = zstd::zstd_safe::VERSION_MAJOR;
            let version_minor = zstd::zstd_safe::VERSION_MINOR;
            let options = zstd_options(options);

            out[0] = version_major as u8;
            out[1] = version_minor as u8;
            out[2] = options.0 as u8;
            &out[0..3]
        }
        #[cfg(feature = "aes256")]
        EncoderMethod::ID_AES256_SHA256 => {
            let options = match options.as_ref() {
                Some(EncoderOptions::Aes(p)) => p,
                _ => return &[],
            };
            options.write_properties(out);
            &out[..34]
        }
        _ => &[],
    }
}

#[cfg(all(test, any(feature = "brotli", feature = "lz4")))]
mod tests {
    use super::*;
    use crate::{ArchiveEntry, ArchiveReader, ArchiveWriter, Password};
    use std::io::Cursor;

    #[test]
    fn optional_codecs_round_trip_native_and_multiple_framed_blocks() {
        let payload = (0..180_000).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        for frame_size in [0, 65536] {
            let methods: Vec<EncoderConfiguration> = vec![
                #[cfg(feature = "brotli")]
                BrotliOptions::from_quality_window(5, 20)
                    .with_skippable_frame_size(frame_size)
                    .into(),
                #[cfg(feature = "lz4")]
                Lz4Options::default()
                    .with_skippable_frame_size(frame_size)
                    .into(),
            ];
            for method in methods {
                let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
                writer.set_content_methods(vec![method]);
                writer
                    .push_archive_entry(ArchiveEntry::new_file("payload"), Some(payload.as_slice()))
                    .unwrap();
                let archive = writer.finish().unwrap();
                let mut reader = ArchiveReader::new(archive, Password::empty()).unwrap();
                assert_eq!(reader.read_file("payload").unwrap(), payload);
            }
        }
    }
}
