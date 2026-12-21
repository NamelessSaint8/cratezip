use anyhow::{Result, bail, ensure};
use cratezip::{ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, EntryKind, Selection};
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::iter::Peekable;
use std::path::PathBuf;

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
        let _ = writeln!(io::stderr(), "Error: {error:#}");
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
    {
        desktop::launch(None);
        Ok(())
    }
    #[cfg(not(feature = "desktop"))]
    write_line(format_args!("{HELP}"))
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
        return write_line(format_args!("{HELP}"));
    }
    if command == "--version" {
        return write_line(format_args!("CrateZip {}", env!("CARGO_PKG_VERSION")));
    }
    ModernCommand::parse(command, args)?.execute()
}

const READ: u8 = 1 << 0;
const SELECT: u8 = 1 << 1;
const FLAT: u8 = 1 << 2;
const CREATE: u8 = 1 << 3;
const RECURSIVE_DELETE: u8 = 1 << 4;

type ModernHandler = fn(&ModernCommand) -> Result<()>;

#[derive(Clone, Copy)]
struct ModernMode {
    capabilities: u8,
    min_remaining: usize,
    max_remaining: usize,
    handler: ModernHandler,
}

impl ModernMode {
    fn parse(name: &str) -> Option<Self> {
        use ModernCommand as Command;
        const MANY: usize = usize::MAX;
        const LIST: u8 = READ | SELECT;
        const EXTRACT: u8 = READ | SELECT | FLAT;
        let (_, capabilities, min_remaining, max_remaining, handler) = [
            ("list", LIST, 0, 0, Command::list as ModernHandler),
            ("manifest", LIST, 0, 0, Command::manifest),
            ("test", READ, 0, 0, Command::test),
            ("extract", EXTRACT, 0, 1, Command::extract),
            ("extract-here", EXTRACT, 0, 0, Command::extract),
            ("create", CREATE, 1, MANY, Command::create),
            ("create-split", CREATE, 3, MANY, Command::create_split),
            ("add", 0, 1, MANY, |command| {
                command.edit(ArchiveEdit::Add(&command.remaining))
            }),
            ("update", 0, 2, 2, |command| {
                command.edit(ArchiveEdit::Update {
                    member: member_name(&command.remaining[0])?,
                    input: &command.remaining[1],
                })
            }),
            ("delete", RECURSIVE_DELETE, 1, 1, |command| {
                command.edit(ArchiveEdit::Delete {
                    member: member_name(&command.remaining[0])?,
                    recursive: command.recursive,
                })
            }),
            ("rename", 0, 2, 2, |command| {
                command.edit(ArchiveEdit::Rename {
                    from: member_name(&command.remaining[0])?,
                    to: member_name(&command.remaining[1])?,
                })
            }),
            ("wim-delete-image", 0, 1, 1, |command| {
                command.edit(ArchiveEdit::DeleteWimImage(
                    member_name(&command.remaining[0])?.parse()?,
                ))
            }),
            ("pq-keygen", 0, 0, 0, |command| {
                cratezip::pq::keygen(&command.path)
                    .and_then(|path| write_line(format_args!("{path}")))
            }),
            ("pq-seal", 0, 2, 2, Command::pq_seal),
            ("pq-open", 0, 2, 2, |command| {
                cratezip::pq::open(&command.path, &command.remaining[1], &command.remaining[0])
            }),
            #[cfg(feature = "desktop")]
            ("open", 0, 0, 0, |command| {
                desktop::launch(Some(ShellAction::Open(command.path.clone())));
                Ok(())
            }),
            #[cfg(target_os = "android")]
            ("mobile-extract", 0, 1, 1, Command::mobile_extract),
        ]
        .into_iter()
        .find(|(text, ..)| *text == name)?;
        Some(Self {
            capabilities,
            min_remaining,
            max_remaining,
            handler,
        })
    }

    fn supports(self, capability: u8) -> bool {
        self.capabilities & capability != 0
    }
}

impl ModernCommand {
    fn parse(name: &str, args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mode = ModernMode::parse(name).ok_or_else(|| anyhow::anyhow!("{HELP}"))?;
        let mut args = args.peekable();
        let (recursive, password, encrypt_names) = take_security_options(mode, &mut args)?;
        let apple_volume = take_apple_volume(mode, &mut args)?;
        let (selection, flat) = parse_selection(mode, &mut args)?;
        let write_options = parse_write_options(mode, &mut args)?;
        let Some(path) = args.next().map(PathBuf::from) else {
            bail!("{HELP}");
        };
        let remaining: Vec<_> = args.map(PathBuf::from).collect();
        ensure!(
            (mode.min_remaining..=mode.max_remaining).contains(&remaining.len()),
            "{HELP}"
        );
        Ok(ModernCommand {
            handler: mode.handler,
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

fn take_flag(
    mode: ModernMode,
    capability: u8,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
    flag: &str,
) -> bool {
    mode.supports(capability) && args.next_if(|arg| arg == flag).is_some()
}

fn take_security_options(
    mode: ModernMode,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<(bool, Option<Vec<u8>>, bool)> {
    let recursive = take_flag(mode, RECURSIVE_DELETE, args, "--recursive");
    let password = take_flag(mode, READ | CREATE, args, "--password-stdin")
        .then(read_password)
        .transpose()?;
    let encrypt_names = take_flag(mode, CREATE, args, "--encrypt-names");
    ensure!(
        !encrypt_names || password.is_some(),
        "--encrypt-names requires --password-stdin first"
    );
    Ok((recursive, password, encrypt_names))
}

fn take_apple_volume(
    mode: ModernMode,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<Option<usize>> {
    if !take_flag(mode, READ, args, "--volume") {
        return Ok(None);
    }
    let value = args
        .next()
        .and_then(|value| value.to_str()?.parse::<usize>().ok())
        .filter(|&number| number != 0)
        .ok_or_else(|| anyhow::anyhow!("Provide a one-based Apple volume number"))?;
    Ok(Some(value))
}

fn parse_selection(
    mode: ModernMode,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<(Selection, bool)> {
    let mut selection = Selection::default();
    let mut flat = false;
    if !mode.supports(SELECT) {
        return Ok((selection, flat));
    }
    while let Some(flag) = args.peek().and_then(|flag| flag.to_str()) {
        match flag {
            "--flat" if mode.supports(FLAT) => {
                args.next();
                flat = true;
            }
            "--member" | "--include" | "--exclude" => {
                let flag = args.next().expect("the flag was just peeked");
                let flag = flag.to_str().expect("the flag was valid UTF-8");
                let value = args
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .ok_or_else(|| anyhow::anyhow!("Provide a UTF-8 value for {flag}"))?;
                selection.add(flag, &value)?;
            }
            "--" => {
                args.next();
                break;
            }
            _ => break,
        }
    }
    Ok((selection, flat))
}

fn parse_write_options(
    mode: ModernMode,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Result<ArchiveWriteOptions> {
    let mut options = ArchiveWriteOptions::default();
    if !mode.supports(CREATE) {
        return Ok(options);
    }
    while let Some(flag) = args.peek().and_then(|flag| flag.to_str()) {
        match flag {
            "--level" => {
                args.next();
                options.level = Some(
                    args.next()
                        .and_then(|value| value.to_str()?.parse().ok())
                        .ok_or_else(|| anyhow::anyhow!("Provide a numeric compression level"))?,
                );
            }
            "--solid" => {
                args.next();
                options.solid = Some(
                    match args.next().as_ref().and_then(|value| value.to_str()) {
                        Some("on") => true,
                        Some("off") => false,
                        _ => bail!("Use --solid on or --solid off"),
                    },
                );
            }
            "--" => {
                args.next();
                break;
            }
            _ => break,
        }
    }
    Ok(options)
}

struct ModernCommand {
    handler: ModernHandler,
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

impl ModernCommand {
    fn execute(&self) -> Result<()> {
        (self.handler)(self)
    }

    fn read_options(&self) -> ArchiveReadOptions<'_> {
        ArchiveReadOptions {
            password: self.password.as_deref(),
            apple_volume: self.apple_volume,
            ..Default::default()
        }
    }

    fn pq_seal(&self) -> Result<()> {
        let recipient = self.remaining[0]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Expected a text age recipient"))?;
        cratezip::pq::seal(&self.path, &self.remaining[1], recipient)
    }

    fn test(&self) -> Result<()> {
        cratezip::test_with_options(&self.path, self.read_options())
            .and_then(|count| write_line(format_args!("Verified {count} entries")))
    }

    fn list(&self) -> Result<()> {
        let info = cratezip::inspect_selected(&self.path, self.read_options(), &self.selection)?;
        let mut out = io::stdout().lock();
        write_archive_summary(&mut out, &info, self.password.is_none())?;
        info.apple_volumes
            .iter()
            .enumerate()
            .filter(|(index, _)| self.apple_volume.is_none_or(|number| number == index + 1))
            .try_for_each(|(index, name)| {
                writeln!(out, "Volume {}: {}", index + 1, name.escape_debug())
            })?;
        info.entries
            .into_iter()
            .try_for_each(|entry| {
                writeln!(
                    out,
                    "{:7} {:>12}  {}",
                    entry_kind_label(entry.kind, "folder"),
                    entry.size,
                    entry.name.escape_debug()
                )
            })
            .and_then(|_| out.flush())
            .map_err(Into::into)
    }

    fn manifest(&self) -> Result<()> {
        let rows = cratezip::manifest(&self.path, self.read_options(), &self.selection)?;
        let mut out = io::stdout().lock();
        rows.into_iter()
            .try_for_each(|row| {
                let mtime = row
                    .metadata
                    .mtime
                    .map_or_else(|| "-".into(), |value| value.to_string());
                let mode = row
                    .metadata
                    .mode
                    .map_or_else(|| "-".into(), |value| format!("{value:03o}"));
                writeln!(
                    out,
                    "{}\t{}\t{}\t{mtime}\t{mode}\t{}",
                    entry_kind_label(row.kind, "directory"),
                    row.size,
                    row.sha256.as_deref().unwrap_or("-"),
                    row.name.escape_debug()
                )
            })
            .and_then(|_| out.flush())
            .map_err(Into::into)
    }

    #[cfg(target_os = "android")]
    fn mobile_extract(&self) -> Result<()> {
        let destination = &self.remaining[0];
        let read = self.read_options();
        let report = cratezip::extract_with_output_limit(
            &self.path,
            destination,
            read,
            cratezip::MOBILE_EXTRACTION_LIMIT,
        )?;
        write_line(format_args!(
            "Extracted {report} to {}",
            destination.display()
        ))
    }

    fn extract(&self) -> Result<()> {
        let (destination, count) = cratezip::ExtractionRequest::new(
            self.read_options(),
            &self.selection,
            self.flat,
            &cratezip::ExtractionControl::default(),
        )
        .extract(&self.path, self.remaining.first().map(PathBuf::as_path))?;
        write_line(format_args!(
            "Extracted {count} to {}",
            destination.display()
        ))
    }

    fn edit(&self, edit: ArchiveEdit<'_>) -> Result<()> {
        cratezip::edit_archive(&self.path, edit)?;
        write_line(format_args!("Edited {}", self.path.display()))
    }

    fn encryption(&self) -> cratezip::CreateEncryption<'_> {
        cratezip::CreateEncryption::from_password(self.password.as_deref(), self.encrypt_names)
    }

    fn create_split(&self) -> Result<()> {
        let name = self.remaining[0]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Use a Unicode archive name"))?;
        let bytes = self.remaining[1]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Use a numeric volume size in bytes"))?
            .parse()?;
        let (items, count) = cratezip::NumberedDestination {
            volume_folder: &self.path,
            archive_name: name,
            bytes_per_volume: bytes,
        }
        .create(
            &self.remaining[2..],
            cratezip::CreationOptions::new(self.encryption(), self.write_options),
        )?;
        write_line(format_args!(
            "Archived {items} entries in {count} numbered volumes: {}",
            self.path.display()
        ))
    }

    fn create(&self) -> Result<()> {
        let count = cratezip::create_with_options(
            &self.remaining,
            &self.path,
            self.encryption(),
            self.write_options,
        )?;
        write_line(format_args!(
            "Archived {count} entries in {}",
            self.path.display()
        ))
    }
}

fn write_line(arguments: std::fmt::Arguments<'_>) -> Result<()> {
    writeln!(io::stdout(), "{arguments}").map_err(Into::into)
}

fn write_archive_summary(
    out: &mut impl Write,
    info: &cratezip::ArchiveInfo,
    password_missing: bool,
) -> io::Result<()> {
    let volumes = if info.apple_volumes.is_empty() {
        format!("{} volume(s)", info.volumes)
    } else {
        format!(
            "{} APFS volumes · {} archive part(s)",
            info.apple_volumes.len(),
            info.volumes
        )
    };
    let packed = (info.packed_size != 0).then(|| format!(" · {} packed bytes", info.packed_size));
    let protection = if matches!(
        (
            info.password_protected,
            password_missing,
            info.entries.is_empty()
        ),
        (true, true, true)
    ) {
        " · Password required to list encrypted contents"
    } else {
        ""
    };
    writeln!(
        out,
        "{} · {volumes}{}{protection}",
        info.format,
        packed.as_deref().unwrap_or_default()
    )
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

#[cfg(all(test, unix))]
#[test]
fn modern_parser_preserves_raw_archive_operands() {
    use std::os::unix::ffi::OsStringExt;

    let name = OsString::from_vec(b"archive\xff.zip".to_vec());
    for args in [vec![name.clone()], vec!["--".into(), name.clone()]] {
        let command = ModernCommand::parse("list", args.into_iter()).unwrap();
        assert_eq!(command.path.as_os_str(), name.as_os_str());
        assert!(command.remaining.is_empty());
    }
}
