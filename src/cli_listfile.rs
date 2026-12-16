use anyhow::{Context, Result, bail, ensure};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone, Copy, Default)]
pub(super) enum Charset {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
}

impl Charset {
    pub(super) fn parse(value: &str) -> Result<Self> {
        Ok(match value.to_ascii_uppercase().as_str() {
            "UTF-8" => Self::Utf8,
            "UTF-16LE" => Self::Utf16Le,
            "UTF-16BE" => Self::Utf16Be,
            _ => bail!("Choose -scsUTF-8, -scsUTF-16LE, or -scsUTF-16BE"),
        })
    }

    pub(super) fn read(self, path: &Path) -> Result<Vec<String>> {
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
            Self::Utf8 => String::from_utf8(
                bytes
                    .strip_prefix(&[0xef, 0xbb, 0xbf])
                    .unwrap_or(&bytes)
                    .to_vec(),
            )
            .context("Invalid UTF-8 listfile")?,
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
                String::from_utf16(&units).context("Invalid UTF-16 listfile")?
            }
        };
        ensure!(!decoded.contains('\0'), "NUL in listfile");
        Ok(decoded
            .split(['\r', '\n'])
            .map(str::trim)
            .map(|line| {
                line.strip_prefix('"')
                    .and_then(|line| line.strip_suffix('"'))
                    .unwrap_or(line)
            })
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }
}
