//! The standard age file envelope; only its hybrid recipient can encrypt here.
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
    save_new(output, |file| {
        writeln!(file, "{}", key.expose_secret())?;
        Ok(())
    })?;
    Ok(recipient)
}

pub fn seal(input: &Path, output: &Path, recipient: &str) -> Result<()> {
    let recipient: Recipient = recipient
        .trim()
        .parse()
        .map_err(|_| anyhow!("Expected a hybrid post-quantum age recipient (age1pq1…)"))?;
    let mut input = open_file(input)?;
    save_new(output, |out| {
        let enc =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))?;
        let mut writer = enc.wrap_output(out)?;
        io::copy(&mut input, &mut writer)?;
        writer.finish()?;
        Ok(())
    })
}

pub fn open(input: &Path, output: &Path, identity: &Path) -> Result<()> {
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
    save_new(output, |out| {
        io::copy(&mut reader, out).context("Decrypt and authenticate the complete file")?;
        Ok(())
    })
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

fn save_new(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    crate::require_new_path(path)?;
    let parent = crate::split::parent_dir(path);
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("Create temporary file in {}", parent.display()))?;
    write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .map_err(|e| e.error)
        .with_context(|| format!("Save new file {}", path.display()))?;
    Ok(())
}
