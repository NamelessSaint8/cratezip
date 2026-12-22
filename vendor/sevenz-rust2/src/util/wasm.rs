use std::io::{Read, Seek, SeekFrom, Write};

use js_sys::*;
use wasm_bindgen::prelude::*;

use crate::*;

/// Decompresses a 7z archive in WebAssembly environment.
///
/// This function is specifically designed for WASM targets and uses JavaScript interop
/// to handle the decompression process with a callback function.
///
/// # Arguments
/// * `src` - Uint8Array containing the compressed archive data
/// * `pwd` - Password string for encrypted archives (use empty string for unencrypted)
/// * `f` - JavaScript callback function to handle extracted entries
#[wasm_bindgen]
pub fn decompress(src: Uint8Array, pwd: &str, f: &Function) -> Result<(), String> {
    decompress_impl(src, pwd, ExtractLimits::new(), f)
}

/// Decompresses a 7z archive in WebAssembly environment, enforcing the given limits.
///
/// The archive is rejected before `f` is called if it exceeds a limit. A limit that is
/// `undefined` is not set.
///
/// # Arguments
/// * `src` - Uint8Array containing the compressed archive data
/// * `pwd` - Password string for encrypted archives (use empty string for unencrypted)
/// * `max_total_size` - Maximum total size in bytes of all entries, see
///   [`ExtractLimits::max_total_size`]
/// * `max_entries` - Maximum number of entries, see [`ExtractLimits::max_entries`]
/// * `max_memory_kb` - Maximum memory in KiB, see [`ExtractLimits::max_memory_kb`]
/// * `f` - JavaScript callback function to handle extracted entries
#[wasm_bindgen]
pub fn decompress_with_limits(
    src: Uint8Array,
    pwd: &str,
    max_total_size: Option<f64>,
    max_entries: Option<usize>,
    max_memory_kb: Option<usize>,
    f: &Function,
) -> Result<(), String> {
    let mut limits = ExtractLimits::new();
    if let Some(bytes) = max_total_size {
        limits = limits.max_total_size(bytes as u64);
    }
    if let Some(count) = max_entries {
        limits = limits.max_entries(count);
    }
    if let Some(kb) = max_memory_kb {
        limits = limits.max_memory_kb(kb);
    }
    decompress_impl(src, pwd, limits, f)
}

fn decompress_impl(
    src: Uint8Array,
    pwd: &str,
    limits: ExtractLimits,
    f: &Function,
) -> Result<(), String> {
    let mut src_reader = Uint8ArrayStream::new(src);
    let pos = src_reader.stream_position().map_err(|e| e.to_string())?;
    src_reader
        .seek(SeekFrom::Start(pos))
        .map_err(|e| e.to_string())?;
    let mut seven = limits
        .open(src_reader, Password::from(pwd))
        .map_err(|e| e.to_string())?;
    seven
        .for_each_entries(|entry, reader| {
            if !entry.is_directory() {
                let path =
                    sanitize_entry_name(entry.name()).map_err(|e| std::io::Error::other(e))?;

                if entry.size() > 0 {
                    let mut writer = Vec::new();
                    std::io::copy(reader, &mut writer)?;
                    let _ = f.call2(
                        &JsValue::NULL,
                        &JsValue::from(path),
                        &Uint8Array::from(&writer[..]),
                    );
                }
            }
            Ok(true)
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Validates an untrusted archive entry name and returns a safe *relative* path.
///
/// The host behind the callback may run on Windows, so the Windows rules apply.
fn sanitize_entry_name(entry_name: &str) -> Result<String, String> {
    let path = super::entry_path::entry_relative_path(entry_name, true)?;
    Ok(path.to_string_lossy().into_owned())
}

/// Compresses multiple entries into a 7z archive in WebAssembly environment.
///
/// This function creates a compressed archive from multiple file entries,
/// designed specifically for WASM targets.
///
/// # Arguments
/// * `entries` - Vector of JavaScript strings representing file names/paths
/// * `datas` - Vector of Uint8Arrays containing the file data corresponding to entries
#[wasm_bindgen]
pub fn compress(entries: Vec<JsString>, datas: Vec<Uint8Array>) -> Result<Uint8Array, String> {
    let output = Uint8Array::new_with_length(32);
    let writer = Uint8ArrayStream::new(output);

    let mut sz = ArchiveWriter::new(writer).map_err(|e| e.to_string())?;
    let reader: Vec<SourceReader<_>> = datas
        .into_iter()
        .map(|d| Uint8ArrayStream::new(d))
        .map(SourceReader::new)
        .collect();
    let entries = entries
        .into_iter()
        .map(|name| ArchiveEntry {
            name: name.into(),
            has_stream: true,
            ..Default::default()
        })
        .collect();

    sz.push_archive_entries(entries, reader)
        .map_err(|e| e.to_string())?;
    let out = sz.finish().map_err(|e| e.to_string())?;

    Ok(out.data)
}

struct Uint8ArrayStream {
    data: Uint8Array,
    pos: usize,
}

impl Seek for Uint8ArrayStream {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let len = i128::from(self.data.length());
        let pos = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::End(i) => len + i128::from(i),
            SeekFrom::Current(0) => return Ok(self.pos as u64),
            SeekFrom::Current(i) => self.pos as i128 + i128::from(i),
        };
        self.pos = pos.clamp(0, len) as usize;
        Ok(self.pos as u64)
    }
}

impl Uint8ArrayStream {
    fn new(data: Uint8Array) -> Self {
        Self { data, pos: 0 }
    }

    fn with_chunk(&mut self, requested: usize, copy: impl FnOnce(Uint8Array, usize)) -> usize {
        let len = requested.min(self.data.length() as usize - self.pos);
        if len != 0 {
            let end = self.pos + len;
            copy(self.data.slice(self.pos as u32, end as u32), len);
            self.pos = end;
        }
        len
    }
}

impl Read for Uint8ArrayStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Ok(self.with_chunk(buf.len(), |slice, len| slice.copy_to(&mut buf[..len])))
    }
}

impl Write for Uint8ArrayStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(self.with_chunk(buf.len(), |slice, len| slice.copy_from(&buf[..len])))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
