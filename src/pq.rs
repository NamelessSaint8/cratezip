//! The standard age file envelope; only its hybrid recipient can encrypt here.
use crate::ExtractionControl;
use age::pq::{Identity, Recipient};
use age::secrecy::{ExposeSecret, SecretString};
use anyhow::{Context, Result, anyhow, ensure};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::Path;

pub fn keygen(output: &Path) -> Result<String> {
    let identity = Identity::generate();
    let recipient = identity.to_public().to_string();
    let key = identity.to_string();
    save_new(output, &ExtractionControl::default(), |file| {
        writeln!(file, "{}", key.expose_secret())?;
        Ok(())
    })?;
    Ok(recipient)
}

pub fn seal(input: &Path, output: &Path, recipient: &str) -> Result<()> {
    seal_controlled(input, output, recipient, &ExtractionControl::default())
}

pub(crate) fn seal_controlled(
    input: &Path,
    output: &Path,
    recipient: &str,
    control: &ExtractionControl,
) -> Result<()> {
    let recipient: Recipient = recipient
        .trim()
        .parse()
        .map_err(|_| anyhow!("Expected a hybrid post-quantum age recipient (age1pq1…)"))?;
    let mut input = open_file(input)?;
    save_new(output, control, |out| {
        let enc =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))?;
        let mut writer = enc.wrap_output(out)?;
        copy_controlled(&mut input, &mut writer, control)?;
        writer.finish()?;
        Ok(())
    })
}

pub fn open(input: &Path, output: &Path, identity: &Path) -> Result<()> {
    open_controlled(input, output, identity, &ExtractionControl::default())
}

pub(crate) fn open_controlled(
    input: &Path,
    output: &Path,
    identity: &Path,
    control: &ExtractionControl,
) -> Result<()> {
    let mut key = String::new();
    open_file(identity)?
        .take(8193)
        .read_to_string(&mut key)
        .with_context(|| format!("Read private identity {}", identity.display()))?;
    let key = SecretString::from(key);
    ensure!(
        key.expose_secret().len() <= 8192,
        "Age identity file is too large"
    );
    let mut lines = key
        .expose_secret()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let line = lines.next().context("The identity file has no key")?;
    ensure!(lines.next().is_none(), "Expected one hybrid age identity");
    let identity: Identity = line
        .parse()
        .map_err(|_| anyhow!("Expected a hybrid post-quantum age identity"))?;
    let dec = age::Decryptor::new_buffered(BufReader::new(open_file(input)?))
        .context("Read sealed archive header")?;
    let mut reader = dec
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .context("Unlock sealed archive with the selected identity")?;
    save_new(output, control, |out| {
        copy_controlled(&mut reader, out, control)
            .context("Decrypt and authenticate the complete file")
    })
}

fn copy_controlled(
    input: &mut impl Read,
    output: &mut impl Write,
    control: &ExtractionControl,
) -> Result<()> {
    let mut buffer = [0; 64 * 1024];
    loop {
        control
            .check_cancelled()
            .map_err(|_| anyhow!("Cancelled before publication"))?;
        match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                output.write_all(&buffer[..count])?;
                control.advance(count);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

fn open_file(path: &Path) -> Result<File> {
    let context = || format!("Open {}", path.display());
    ensure!(
        fs::metadata(path).with_context(context)?.is_file(),
        "Expected a regular file: {}",
        path.display()
    );
    File::open(path).with_context(context)
}

fn save_new(
    path: &Path,
    control: &ExtractionControl,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    crate::require_new_path(path)?;
    let parent = crate::split::parent_dir(path);
    let mut tmp = tempfile::Builder::new()
        .prefix(".cratezip-age-")
        .tempfile_in(parent)
        .with_context(|| format!("Create temporary file in {}", parent.display()))?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    control.begin_publication()?;
    tmp.persist_noclobber(path)
        .map_err(|e| e.error)
        .with_context(|| format!("Save new file {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct ErrorThenData {
        error: Option<io::ErrorKind>,
        bytes: io::Cursor<&'static [u8]>,
    }

    impl Read for ErrorThenData {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            match self.error.take() {
                Some(error) => Err(error.into()),
                None => self.bytes.read(output),
            }
        }
    }

    #[test]
    fn retries_interrupted_reads_and_propagates_other_errors() {
        let mut output = Vec::new();
        let mut reader = ErrorThenData {
            error: Some(io::ErrorKind::Interrupted),
            bytes: io::Cursor::new(b"data"),
        };
        copy_controlled(&mut reader, &mut output, &ExtractionControl::default()).unwrap();
        assert_eq!(output, b"data");
        output.clear();
        let mut reader = ErrorThenData {
            error: Some(io::ErrorKind::InvalidData),
            bytes: io::Cursor::new(b"data"),
        };
        let failure =
            copy_controlled(&mut reader, &mut output, &ExtractionControl::default()).unwrap_err();
        assert_eq!(
            failure.downcast_ref::<io::Error>().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(output.is_empty());
    }

    #[test]
    fn cancelling_restore_removes_staged_plaintext() {
        let fixture = tempfile::tempdir().unwrap();
        let input = fixture.path().join("input.zip");
        let sealed = fixture.path().join("input.zip.age");
        let key = fixture.path().join("identity.txt");
        fs::write(&input, vec![0x53; 256 * 1024]).unwrap();
        seal(&input, &sealed, &keygen(&key).unwrap()).unwrap();

        let destination = fixture.path().join("destination");
        fs::create_dir(&destination).unwrap();
        let restored = destination.join("restored.zip");
        let pending = Arc::new(Mutex::new(None::<ExtractionControl>));
        let cancel = pending.clone();
        let staging = destination.clone();
        let control = ExtractionControl::with_progress(move |bytes| {
            let entry = fs::read_dir(&staging).unwrap().next().unwrap().unwrap();
            assert!(
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".cratezip-age-")
            );
            // Directory enumeration can report a stale size for an open file on Windows.
            assert_eq!(
                File::open(entry.path()).unwrap().metadata().unwrap().len(),
                bytes
            );
            assert!(cancel.lock().unwrap().take().unwrap().cancel());
        });
        *pending.lock().unwrap() = Some(control.clone());

        let failure = open_controlled(&sealed, &restored, &key, &control).unwrap_err();
        assert!(format!("{failure:#}").contains("Cancelled before publication"));
        assert!(pending.lock().unwrap().is_none());
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
        open(&sealed, &restored, &key).unwrap();
        assert_eq!(fs::read(restored).unwrap(), fs::read(input).unwrap());
    }
}
