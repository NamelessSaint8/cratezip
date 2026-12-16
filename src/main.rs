use anyhow::{Result, bail};
use cratezip::{ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, EntryKind, Selection};
use std::io::{self, BufRead, IsTerminal, Read};
use std::path::PathBuf;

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
        #[cfg(feature = "desktop")]
        desktop::launch(None);
        #[cfg(not(feature = "desktop"))]
        println!("{HELP}");
        return Ok(());
    };
    let command = command.to_str().unwrap_or_default();
    if cli_compat::is_command(command) {
        let status = cli_compat::run(command, args);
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
    let mut next = args.next();
    let recursive = command == "delete" && next.as_deref() == Some("--recursive".as_ref());
    if recursive {
        next = args.next();
    }
    let password = if matches!(
        command,
        "list" | "manifest" | "test" | "extract" | "extract-here" | "create" | "create-split"
    ) && next.as_deref() == Some(std::ffi::OsStr::new("--password-stdin"))
    {
        next = args.next();
        Some(read_password()?)
    } else {
        None
    };
    let password = password.as_deref();
    let encrypt_names = matches!(command, "create" | "create-split")
        && next.as_deref() == Some(std::ffi::OsStr::new("--encrypt-names"));
    if encrypt_names {
        if password.is_none() {
            bail!("--encrypt-names requires --password-stdin first");
        }
        next = args.next();
    }
    let apple_volume = if matches!(
        command,
        "list" | "manifest" | "test" | "extract" | "extract-here"
    ) && next.as_deref() == Some(std::ffi::OsStr::new("--volume"))
    {
        let value = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("Provide a one-based Apple volume number"))?;
        let value = value
            .to_str()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n != 0)
            .ok_or_else(|| anyhow::anyhow!("Provide a one-based Apple volume number"))?;
        next = args.next();
        Some(value)
    } else {
        None
    };
    let read_options = ArchiveReadOptions {
        password,
        apple_volume,
        ..Default::default()
    };
    let mut selection = Selection::default();
    let mut flat = false;
    if matches!(command, "list" | "manifest" | "extract" | "extract-here") {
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
                    next = args.next();
                    break;
                }
                _ => break,
            }
            next = args.next();
        }
    }
    let mut write_options = ArchiveWriteOptions::default();
    if matches!(command, "create" | "create-split") {
        while let Some(flag) = next.as_ref().and_then(|flag| flag.to_str()) {
            match flag {
                "--level" => {
                    write_options.level = Some(
                        args.next()
                            .and_then(|value| value.to_str()?.parse().ok())
                            .ok_or_else(|| {
                                anyhow::anyhow!("Provide a numeric compression level")
                            })?,
                    );
                }
                "--solid" => {
                    write_options.solid = Some(
                        match args.next().as_ref().and_then(|value| value.to_str()) {
                            Some("on") => true,
                            Some("off") => false,
                            _ => bail!("Use --solid on or --solid off"),
                        },
                    );
                }
                "--" => {
                    next = args.next();
                    break;
                }
                _ => break,
            }
            next = args.next();
        }
    }
    let Some(path) = next.map(PathBuf::from) else {
        bail!("{HELP}");
    };
    let remaining: Vec<_> = args.map(PathBuf::from).collect();
    #[cfg(feature = "desktop")]
    if command == "open" && remaining.is_empty() {
        desktop::launch(Some(ShellAction::Open(path)));
        return Ok(());
    }
    match (command, remaining.as_slice()) {
        ("pq-keygen", []) => println!("{}", cratezip::pq::keygen(&path)?),
        ("pq-seal", [recipient, output]) => {
            let recipient = recipient
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Expected a text age recipient"))?;
            cratezip::pq::seal(&path, output, recipient)?;
        }
        ("pq-open", [identity, output]) => cratezip::pq::open(&path, output, identity)?,

        ("list", []) => {
            let info = cratezip::inspect_selected(&path, read_options, &selection)?;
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
            if info.password_protected && password.is_none() && info.entries.is_empty() {
                print!(" · Password required to list encrypted contents");
            }
            println!();
            for (index, name) in info.apple_volumes.iter().enumerate() {
                if apple_volume.is_none_or(|n| n == index + 1) {
                    println!("Volume {}: {}", index + 1, name.escape_debug());
                }
            }
            for entry in info.entries {
                let kind = match entry.kind {
                    EntryKind::File => "file",
                    EntryKind::Directory => "folder",
                    EntryKind::Special => "special",
                };
                println!("{kind:7} {:>12}  {}", entry.size, entry.name.escape_debug());
            }
        }
        ("manifest", []) => {
            for row in cratezip::manifest(&path, read_options, &selection)? {
                let kind = match row.kind {
                    EntryKind::File => "file",
                    EntryKind::Directory => "directory",
                    EntryKind::Special => "special",
                };
                let mtime = row
                    .metadata
                    .mtime
                    .map_or_else(|| "-".into(), |value| value.to_string());
                let mode = row
                    .metadata
                    .mode
                    .map_or_else(|| "-".into(), |value| format!("{value:03o}"));
                println!(
                    "{kind}\t{}\t{}\t{mtime}\t{mode}\t{}",
                    row.size,
                    row.sha256.as_deref().unwrap_or("-"),
                    row.name.escape_debug()
                );
            }
        }
        ("test", []) => println!(
            "Verified {} entries",
            cratezip::test_with_options(&path, read_options)?
        ),
        #[cfg(target_os = "android")]
        ("mobile-extract", [destination]) => {
            let report = cratezip::extract_with_output_limit(
                &path,
                destination,
                read_options,
                cratezip::MOBILE_EXTRACTION_LIMIT,
            )?;
            println!("Extracted {report} to {}", destination.display());
        }
        ("extract" | "extract-here", []) => {
            let (destination, count) =
                cratezip::extract_selected(&path, None, read_options, &selection, flat)?;
            println!("Extracted {count} to {}", destination.display());
        }
        ("extract", [destination]) => {
            let (_, count) = cratezip::extract_selected(
                &path,
                Some(destination),
                read_options,
                &selection,
                flat,
            )?;
            println!("Extracted {count} to {}", destination.display());
        }
        ("add", [_, ..]) => {
            cratezip::edit_archive(&path, ArchiveEdit::Add(&remaining))?;
            println!("Edited {}", path.display());
        }
        ("update", [member, input]) => {
            cratezip::edit_archive(
                &path,
                ArchiveEdit::Update {
                    member: member_name(member)?,
                    input,
                },
            )?;
            println!("Edited {}", path.display());
        }
        ("delete", [member]) => {
            cratezip::edit_archive(
                &path,
                ArchiveEdit::Delete {
                    member: member_name(member)?,
                    recursive,
                },
            )?;
            println!("Edited {}", path.display());
        }
        ("wim-delete-image", [number]) => {
            let number = member_name(number)?.parse::<std::num::NonZeroUsize>()?;
            cratezip::edit_archive(&path, ArchiveEdit::DeleteWimImage(number))?;
            println!("Edited {}", path.display());
        }
        ("rename", [from, to]) => {
            cratezip::edit_archive(
                &path,
                ArchiveEdit::Rename {
                    from: member_name(from)?,
                    to: member_name(to)?,
                },
            )?;
            println!("Edited {}", path.display());
        }
        ("create-split", [name, bytes, sources @ ..]) if !sources.is_empty() => {
            let encryption = password.map_or(cratezip::CreateEncryption::None, |password| {
                cratezip::CreateEncryption::Password {
                    password,
                    hide_names: encrypt_names,
                }
            });
            let name = name
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Use a Unicode archive name"))?;
            let bytes = bytes
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Use a numeric volume size in bytes"))?
                .parse()?;
            let (items, count) = cratezip::create_numbered_with_options(
                sources,
                &path,
                name,
                bytes,
                encryption,
                write_options,
            )?;
            println!(
                "Archived {items} entries in {count} numbered volumes: {}",
                path.display()
            );
        }
        ("create", [_, ..]) => {
            let encryption = password.map_or(cratezip::CreateEncryption::None, |password| {
                cratezip::CreateEncryption::Password {
                    password,
                    hide_names: encrypt_names,
                }
            });
            let count =
                cratezip::create_with_options(&remaining, &path, encryption, write_options)?;
            println!("Archived {count} entries in {}", path.display());
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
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
