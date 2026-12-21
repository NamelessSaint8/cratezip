use anyhow::{Context, Result, ensure};
use std::{
    borrow::Cow,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default)]
pub(super) enum Charset {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    #[cfg(windows)]
    Windows(u32),
}

impl Charset {
    pub(super) fn parse(value: &str) -> Result<Self> {
        Ok(match value.to_ascii_uppercase().as_str() {
            "UTF-8" => Self::Utf8,
            "UTF-16LE" => Self::Utf16Le,
            "UTF-16BE" => Self::Utf16Be,
            #[cfg(windows)]
            "WIN" => Self::Windows(windows_sys::Win32::Globalization::CP_ACP),
            #[cfg(windows)]
            "DOS" => Self::Windows(windows_sys::Win32::Globalization::CP_OEMCP),
            #[cfg(windows)]
            other => {
                let code_page = other.parse::<u32>().context(
                    "Choose a Unicode encoding, WIN, DOS, or a Windows code page number",
                )?;
                ensure!(
                    unsafe { windows_sys::Win32::Globalization::IsValidCodePage(code_page) } != 0,
                    "Unsupported Windows code page {code_page}"
                );
                Self::Windows(code_page)
            }
            #[cfg(not(windows))]
            _ => anyhow::bail!("Choose -scsUTF-8, -scsUTF-16LE, or -scsUTF-16BE"),
        })
    }

    pub(super) fn visit(
        self,
        path: &Path,
        mut visit: impl FnMut(PathBuf) -> Result<()>,
    ) -> Result<bool> {
        const MAX_BYTES: u64 = 4 * 1024 * 1024;
        ensure!(
            path.metadata()
                .with_context(|| format!("Open listfile {}", path.display()))?
                .is_file(),
            "Choose a regular listfile"
        );
        let file = File::open(path).with_context(|| format!("Open listfile {}", path.display()))?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() as u64 <= MAX_BYTES, "Listfile exceeds 4 MiB");
        let decoded = match self {
            Self::Utf8 => Cow::Borrowed(
                std::str::from_utf8(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))
                    .context("Invalid UTF-8 listfile")?,
            ),
            Self::Utf16Le | Self::Utf16Be => {
                let little = matches!(self, Self::Utf16Le);
                let bom = if little { [0xff, 0xfe] } else { [0xfe, 0xff] };
                let wrong = [bom[1], bom[0]];
                ensure!(
                    !bytes.starts_with(&wrong),
                    "Listfile byte order differs from -scs"
                );
                let bytes = bytes.strip_prefix(&bom).unwrap_or(&bytes);
                ensure!(bytes.len().is_multiple_of(2), "Incomplete UTF-16 listfile");
                let units: Vec<_> = bytes
                    .chunks_exact(2)
                    .map(|pair| {
                        let bytes = [pair[0], pair[1]];
                        if little {
                            u16::from_le_bytes(bytes)
                        } else {
                            u16::from_be_bytes(bytes)
                        }
                    })
                    .collect();
                Cow::Owned(String::from_utf16(&units).context("Invalid UTF-16 listfile")?)
            }
            #[cfg(windows)]
            Self::Windows(code_page) => Cow::Owned(decode_windows(&bytes, code_page)?),
        };
        ensure!(!decoded.contains('\0'), "NUL in listfile");
        decoded
            .split(['\r', '\n'])
            .map(str::trim)
            .map(|line| {
                line.strip_prefix('"')
                    .and_then(|line| line.strip_suffix('"'))
                    .unwrap_or(line)
            })
            .filter(|line| !line.is_empty())
            .try_fold(false, |_, line| visit(PathBuf::from(line)).map(|()| true))
    }
}

#[cfg(windows)]
fn decode_windows(bytes: &[u8], code_page: u32) -> Result<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    if bytes.is_empty() {
        return Ok(String::new());
    }
    let bytes_len = i32::try_from(bytes.len())?;
    // Query the required UTF-16 capacity before passing a writable buffer.
    let count = unsafe {
        MultiByteToWideChar(
            code_page,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            bytes_len,
            std::ptr::null_mut(),
            0,
        )
    };
    if count == 0 {
        return Err(std::io::Error::last_os_error()).context("Decode Windows listfile");
    }
    let mut units = vec![0; usize::try_from(count)?];
    // Both buffers span the lengths given to Windows.
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            bytes_len,
            units.as_mut_ptr(),
            count,
        )
    };
    if written != count {
        return Err(std::io::Error::last_os_error()).context("Decode Windows listfile");
    }
    String::from_utf16(&units).context("Invalid listfile text")
}
