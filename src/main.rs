use anyhow::{Result, bail, ensure};
use cratezip::{ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, EntryKind, Selection};
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Read};
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "android", all(test, unix)))]
mod android_worker;
mod cli_compat;
mod cli_hash;
mod cli_listfile;

#[cfg(feature = "desktop")]
use cratezip::desktop::{self, ShellAction};

const HELP: &str = "CrateZip
  cratezip                             Open the desktop app
  cratezip open <archive>              Browse an archive in the desktop app
  cratezip extract-here <archive>      Extract to a new sibling folder
  cratezip list <archive>
  cratezip manifest <archive>          List member hashes and available metadata
  cratezip test <archive>
  cratezip extract <archive> [new-folder]
  cratezip add <archive> <file-or-folder>...
  cratezip update <archive> <member> <file>
  cratezip delete [--recursive] <archive> <member>
  cratezip rename <archive> <member> <new-member>
  cratezip wim-delete-image <archive.wim> <image-number>
  Editing supports ordinary single-file, unencrypted ZIP, 7z and WIM archives.
  list, manifest and extraction accept --member PATH, --include 'GLOB' and --exclude 'GLOB'
  before the archive path. Use ** for recursive matches. Extraction also accepts --flat.
  Extract here uses a numbered sibling when the usual destination exists.
  cratezip create [--password-stdin [--encrypt-names]] <new-archive> <file-or-folder>...
  cratezip create-split [--password-stdin [--encrypt-names]] <new-volume-folder> <name.7z|name.zip> <bytes-per-volume> <file-or-folder>...
  Creation accepts --level N and --solid on|off before the destination.
  Output: .7z, .zip, .wim, .tar, .gz, .tar.gz, .bz2, .tar.bz2, .xz, .tar.xz, .lz, .tar.lz, .zst, .tar.zst.
  Standalone .gz, .bz2, .xz, .lz and .zst accept one file.
  cratezip pq-keygen <new-identity-file>
  cratezip pq-seal <archive> <age-pq-recipient> <new-output.age>
  cratezip pq-open <input.age> <identity-file> <new-output-archive>
  Short commands: a, b, d, e, h, i, l, rn, t, u, x. See cratezip i for formats.
  For protected ZIP, 7z, RAR or DMG: add --password-stdin before the archive path on
  list, manifest, test, extract or extract-here; provide the password on one line through a pipe.
  For Apple disk images: add --volume N (one-based) after any --password-stdin.
  create supports WinZip AES-256 and 7z AES-256. Only 7z can encrypt names.";

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let Some(command) = args.next() else {
        return launch_default();
    };
    dispatch(command, args)
}

fn launch_default() -> Result<()> {
    #[cfg(feature = "desktop")]
    desktop::launch(None);
    #[cfg(not(feature = "desktop"))]
    println!("{HELP}");
    Ok(())
}

fn dispatch(command: OsString, args: impl Iterator<Item = OsString>) -> Result<()> {
    let command = command.to_str().unwrap_or_default();
    #[cfg(target_os = "android")]
    if command == "mobile-worker" {
        return android_worker::run(args);
    }
    if let Some(command) = cli_compat::Command::parse(command) {
        let status = command.run(args);
        if status != 0 {
            std::process::exit(status);
        }
        return Ok(());
    }
    if matches!(command, "help" | "--help" | "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if command == "--version" {
        println!("CrateZip {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    ModernCommand::parse(command, args)?.execute()
}

impl<'a> ModernCommand<'a> {
    fn parse(name: &'a str, mut args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut next = args.next();
        let (recursive, password, encrypt_names) =
            take_security_options(name, &mut args, &mut next)?;
        let apple_volume = take_apple_volume(name, &mut args, &mut next)?;
        let (selection, flat) = parse_selection(name, &mut args, &mut next)?;
        let write_options = parse_write_options(name, &mut args, &mut next)?;
        let Some(path) = next.map(PathBuf::from) else {
            bail!("{HELP}");
        };
        let remaining: Vec<_> = args.map(PathBuf::from).collect();
        Ok(ModernCommand {
            name,
            path,
            remaining,
            recursive,
            password,
            encrypt_names,
            apple_volume,
            selection,
            flat,
            write_options,
        })
    }
}

fn take_security_options(
    command: &str,
    args: &mut impl Iterator<Item = OsString>,
    next: &mut Option<OsString>,
) -> Result<(bool, Option<Vec<u8>>, bool)> {
    let recursive = command == "delete" && next.as_deref() == Some("--recursive".as_ref());
    if recursive {
        *next = args.next();
    }
    let password = if password_supported(command)
        && next.as_deref() == Some(std::ffi::OsStr::new("--password-stdin"))
    {
        *next = args.next();
        Some(read_password()?)
    } else {
        None
    };
    let encrypt_names =
        create_command(command) && next.as_deref() == Some(std::ffi::OsStr::new("--encrypt-names"));
    if encrypt_names {
        ensure!(
            password.is_some(),
            "--encrypt-names requires --password-stdin first"
        );
        *next = args.next();
    }
    Ok((recursive, password, encrypt_names))
}

fn password_supported(command: &str) -> bool {
    matches!(
        command,
        "list" | "manifest" | "test" | "extract" | "extract-here" | "create" | "create-split"
    )
}

fn create_command(command: &str) -> bool {
    matches!(command, "create" | "create-split")
}

fn take_apple_volume(
    command: &str,
    args: &mut impl Iterator<Item = OsString>,
    next: &mut Option<OsString>,
) -> Result<Option<usize>> {
    if !matches!(
        command,
        "list" | "manifest" | "test" | "extract" | "extract-here"
    ) || next.as_deref() != Some(std::ffi::OsStr::new("--volume"))
    {
        return Ok(None);
    }
    let value = args
        .next()
        .and_then(|value| value.to_str()?.parse::<usize>().ok())
        .filter(|&number| number != 0)
        .ok_or_else(|| anyhow::anyhow!("Provide a one-based Apple volume number"))?;
    *next = args.next();
    Ok(Some(value))
}

fn parse_selection(
    command: &str,
    args: &mut impl Iterator<Item = OsString>,
    next: &mut Option<OsString>,
) -> Result<(Selection, bool)> {
    let mut selection = Selection::default();
    let mut flat = false;
    if !matches!(command, "list" | "manifest" | "extract" | "extract-here") {
        return Ok((selection, flat));
    }
    while let Some(flag) = next.as_ref().and_then(|flag| flag.to_str()) {
        match flag {
            "--flat" if matches!(command, "extract" | "extract-here") => flat = true,
            "--member" | "--include" | "--exclude" => {
                let value = args
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .ok_or_else(|| anyhow::anyhow!("Provide a UTF-8 value for {flag}"))?;
                selection.add(flag, &value)?;
            }
            "--" => {
                *next = args.next();
                break;
            }
            _ => break,
        }
        *next = args.next();
    }
    Ok((selection, flat))
}

fn parse_write_options(
    command: &str,
    args: &mut impl Iterator<Item = OsString>,
    next: &mut Option<OsString>,
) -> Result<ArchiveWriteOptions> {
    let mut options = ArchiveWriteOptions::default();
    if !matches!(command, "create" | "create-split") {
        return Ok(options);
    }
    while let Some(flag) = next.as_ref().and_then(|flag| flag.to_str()) {
        match flag {
            "--level" => {
                options.level = Some(
                    args.next()
                        .and_then(|value| value.to_str()?.parse().ok())
                        .ok_or_else(|| anyhow::anyhow!("Provide a numeric compression level"))?,
                );
            }
            "--solid" => {
                options.solid = Some(
                    match args.next().as_ref().and_then(|value| value.to_str()) {
                        Some("on") => true,
                        Some("off") => false,
                        _ => bail!("Use --solid on or --solid off"),
                    },
                );
            }
            "--" => {
                *next = args.next();
                break;
            }
            _ => break,
        }
        *next = args.next();
    }
    Ok(options)
}

struct ModernCommand<'a> {
    name: &'a str,
    path: PathBuf,
    remaining: Vec<PathBuf>,
    recursive: bool,
    password: Option<Vec<u8>>,
    encrypt_names: bool,
    apple_volume: Option<usize>,
    selection: Selection,
    flat: bool,
    write_options: ArchiveWriteOptions,
}

impl ModernCommand<'_> {
    fn execute(&self) -> Result<()> {
        #[cfg(feature = "desktop")]
        if self.name == "open" && self.remaining.is_empty() {
            desktop::launch(Some(ShellAction::Open(self.path.clone())));
            return Ok(());
        }
        if let Some(result) = self.execute_pq() {
            return result;
        }
        if let Some(result) = self.execute_read() {
            return result;
        }
        if let Some(result) = self.execute_edit() {
            return result;
        }
        if let Some(result) = self.execute_create() {
            return result;
        }
        bail!("{HELP}")
    }

    fn read_options(&self) -> ArchiveReadOptions<'_> {
        ArchiveReadOptions {
            password: self.password.as_deref(),
            apple_volume: self.apple_volume,
            ..Default::default()
        }
    }

    fn execute_pq(&self) -> Option<Result<()>> {
        match (self.name, self.remaining.as_slice()) {
            ("pq-keygen", []) => {
                Some(cratezip::pq::keygen(&self.path).map(|path| println!("{path}")))
            }
            ("pq-seal", [recipient, output]) => Some(self.pq_seal(recipient, output)),
            ("pq-open", [identity, output]) => {
                Some(cratezip::pq::open(&self.path, output, identity))
            }
            _ => None,
        }
    }

    fn pq_seal(&self, recipient: &Path, output: &Path) -> Result<()> {
        let recipient = recipient
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Expected a text age recipient"))?;
        cratezip::pq::seal(&self.path, output, recipient)
    }

    fn execute_read(&self) -> Option<Result<()>> {
        let read = self.read_options();
        match (self.name, self.remaining.as_slice()) {
            ("list", []) => Some(self.list(read)),
            ("manifest", []) => Some(self.manifest(read)),
            ("test", []) => Some(cratezip::test_with_options(&self.path, read).map(|count| {
                println!("Verified {count} entries");
            })),
            #[cfg(target_os = "android")]
            ("mobile-extract", [destination]) => Some(self.mobile_extract(destination, read)),
            ("extract" | "extract-here", []) => Some(self.extract(None, read)),
            ("extract", [destination]) => Some(self.extract(Some(destination), read)),
            _ => None,
        }
    }

    fn list(&self, read: ArchiveReadOptions<'_>) -> Result<()> {
        let info = cratezip::inspect_selected(&self.path, read, &self.selection)?;
        print_archive_summary(&info, self.password.is_none());
        for (index, name) in info.apple_volumes.iter().enumerate() {
            if self.apple_volume.is_none_or(|number| number == index + 1) {
                println!("Volume {}: {}", index + 1, name.escape_debug());
            }
        }
        for entry in info.entries {
            println!(
                "{:7} {:>12}  {}",
                entry_kind_label(entry.kind, "folder"),
                entry.size,
                entry.name.escape_debug()
            );
        }
        Ok(())
    }

    fn manifest(&self, read: ArchiveReadOptions<'_>) -> Result<()> {
        for row in cratezip::manifest(&self.path, read, &self.selection)? {
            let mtime = row
                .metadata
                .mtime
                .map_or_else(|| "-".into(), |value| value.to_string());
            let mode = row
                .metadata
                .mode
                .map_or_else(|| "-".into(), |value| format!("{value:03o}"));
            println!(
                "{}\t{}\t{}\t{mtime}\t{mode}\t{}",
                entry_kind_label(row.kind, "directory"),
                row.size,
                row.sha256.as_deref().unwrap_or("-"),
                row.name.escape_debug()
            );
        }
        Ok(())
    }

    #[cfg(target_os = "android")]
    fn mobile_extract(&self, destination: &Path, read: ArchiveReadOptions<'_>) -> Result<()> {
        let report = cratezip::extract_with_output_limit(
            &self.path,
            destination,
            read,
            cratezip::MOBILE_EXTRACTION_LIMIT,
        )?;
        println!("Extracted {report} to {}", destination.display());
        Ok(())
    }

    fn extract(&self, destination: Option<&Path>, read: ArchiveReadOptions<'_>) -> Result<()> {
        let (destination, count) = cratezip::ExtractionRequest::new(
            read,
            &self.selection,
            self.flat,
            &cratezip::ExtractionControl::default(),
        )
        .extract(&self.path, destination)?;
        println!("Extracted {count} to {}", destination.display());
        Ok(())
    }

    fn execute_edit(&self) -> Option<Result<()>> {
        match (self.name, self.remaining.as_slice()) {
            ("add", [_, ..]) => Some(self.edit(ArchiveEdit::Add(&self.remaining))),
            ("update", [member, input]) => Some(
                member_name(member)
                    .and_then(|member| self.edit(ArchiveEdit::Update { member, input })),
            ),
            ("delete", [member]) => Some(member_name(member).and_then(|member| {
                self.edit(ArchiveEdit::Delete {
                    member,
                    recursive: self.recursive,
                })
            })),
            ("wim-delete-image", [number]) => Some(
                member_name(number)
                    .and_then(|number| number.parse::<std::num::NonZeroUsize>().map_err(Into::into))
                    .and_then(|number| self.edit(ArchiveEdit::DeleteWimImage(number))),
            ),
            ("rename", [from, to]) => Some(member_name(from).and_then(|from| {
                member_name(to).and_then(|to| self.edit(ArchiveEdit::Rename { from, to }))
            })),
            _ => None,
        }
    }

    fn edit(&self, edit: ArchiveEdit<'_>) -> Result<()> {
        cratezip::edit_archive(&self.path, edit)?;
        println!("Edited {}", self.path.display());
        Ok(())
    }

    fn execute_create(&self) -> Option<Result<()>> {
        match (self.name, self.remaining.as_slice()) {
            ("create-split", [name, bytes, sources @ ..]) if !sources.is_empty() => {
                Some(self.create_split(name, bytes, sources))
            }
            ("create", [_, ..]) => Some(self.create()),
            _ => None,
        }
    }

    fn encryption(&self) -> cratezip::CreateEncryption<'_> {
        self.password
            .as_deref()
            .map_or(cratezip::CreateEncryption::None, |password| {
                cratezip::CreateEncryption::Password {
                    password,
                    hide_names: self.encrypt_names,
                }
            })
    }

    fn create_split(&self, name: &Path, bytes: &Path, sources: &[PathBuf]) -> Result<()> {
        let name = name
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Use a Unicode archive name"))?;
        let bytes = bytes
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Use a numeric volume size in bytes"))?
            .parse()?;
        let (items, count) = cratezip::NumberedDestination {
            volume_folder: &self.path,
            archive_name: name,
            bytes_per_volume: bytes,
        }
        .create(
            sources,
            cratezip::CreationOptions::new(self.encryption(), self.write_options),
        )?;
        println!(
            "Archived {items} entries in {count} numbered volumes: {}",
            self.path.display()
        );
        Ok(())
    }

    fn create(&self) -> Result<()> {
        let count = cratezip::create_with_options(
            &self.remaining,
            &self.path,
            self.encryption(),
            self.write_options,
        )?;
        println!("Archived {count} entries in {}", self.path.display());
        Ok(())
    }
}

fn print_archive_summary(info: &cratezip::ArchiveInfo, password_missing: bool) {
    if info.apple_volumes.is_empty() {
        print!("{} · {} volume(s)", info.format, info.volumes);
    } else {
        print!(
            "{} · {} APFS volumes · {} archive part(s)",
            info.format,
            info.apple_volumes.len(),
            info.volumes
        );
    }
    if info.packed_size != 0 {
        print!(" · {} packed bytes", info.packed_size);
    }
    if matches!(
        (
            info.password_protected,
            password_missing,
            info.entries.is_empty()
        ),
        (true, true, true)
    ) {
        print!(" · Password required to list encrypted contents");
    }
    println!();
}

fn entry_kind_label(kind: EntryKind, directory: &'static str) -> &'static str {
    match kind {
        EntryKind::File => "file",
        EntryKind::Directory => directory,
        EntryKind::Special => "special",
    }
}

fn member_name(path: &std::path::Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| anyhow::anyhow!("Use a UTF-8 archive member name"))
}

fn read_password() -> Result<Vec<u8>> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        bail!("Pipe the password to --password-stdin; entering it here would be visible");
    }
    let mut password = Vec::new();
    stdin.lock().take(4099).read_until(b'\n', &mut password)?;
    if password.last() == Some(&b'\n') {
        password.pop();
        if password.last() == Some(&b'\r') {
            password.pop();
        }
    }
    if password.is_empty() || password.len() > 4096 {
        bail!("Provide a nonempty archive password of at most 4096 bytes via stdin");
    }
    Ok(password)
}
