use anyhow::{Result, bail};
use seven_rust::{ArchiveReadOptions, EntryKind};
use std::io::{self, BufRead, IsTerminal, Read};
use std::path::PathBuf;

#[cfg(feature = "desktop")]
use seven_rust::desktop::{self, ShellAction};

const HELP: &str = "Seven
  seven-rust                             Open the desktop app
  seven-rust open <archive>              Browse an archive in the desktop app
  seven-rust extract-here <archive>      Extract to a new sibling folder
  seven-rust list <archive>
  seven-rust test <archive>
  seven-rust extract <archive> [new-folder]
  seven-rust create [--password-stdin [--encrypt-names]] <new-archive> <file-or-folder>...
  seven-rust create-split [--password-stdin [--encrypt-names]] <new-volume-folder> <name.7z|name.zip> <bytes-per-volume> <file-or-folder>...
  Output: .7z, .zip, .tar, .gz, .tar.gz, .bz2, .tar.bz2, .xz, .tar.xz, .lz, .tar.lz, .zst, .tar.zst.
  Standalone .gz, .bz2, .xz, .lz and .zst accept one file.
  seven-rust pq-keygen <new-identity-file>
  seven-rust pq-seal <archive> <age-pq-recipient> <new-output.age>
  seven-rust pq-open <input.age> <identity-file> <new-output-archive>
  For protected ZIP, 7z, RAR or DMG: add --password-stdin before the archive path on
  list, test, extract or extract-here; provide the password on one line through a pipe.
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
    if matches!(command, "help" | "--help" | "-h") {
        println!("{HELP}");
        return Ok(());
    }
    if command == "--version" {
        println!("Seven {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let mut next = args.next();
    let password = if matches!(
        command,
        "list" | "test" | "extract" | "extract-here" | "create" | "create-split"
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
    let apple_volume = if matches!(command, "list" | "test" | "extract" | "extract-here")
        && next.as_deref() == Some(std::ffi::OsStr::new("--volume"))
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
    };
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
        ("pq-keygen", []) => println!("{}", seven_rust::pq::keygen(&path)?),
        ("pq-seal", [recipient, output]) => {
            let recipient = recipient
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Expected a text age recipient"))?;
            seven_rust::pq::seal(&path, output, recipient)?;
        }
        ("pq-open", [identity, output]) => seven_rust::pq::open(&path, output, identity)?,

        ("list", []) => {
            let info = seven_rust::inspect_with_options(&path, read_options)?;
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
        ("test", []) => println!(
            "Verified {} entries",
            seven_rust::test_with_options(&path, read_options)?
        ),
        ("extract" | "extract-here", []) => {
            let (destination, count) = seven_rust::extract_here_with_options(&path, read_options)?;
            println!("Extracted {count} to {}", destination.display());
        }
        ("extract", [destination]) => {
            let count = seven_rust::extract_with_options(&path, destination, read_options)?;
            println!("Extracted {count} to {}", destination.display());
        }
        ("create-split", [name, bytes, sources @ ..]) if !sources.is_empty() => {
            let encryption = password.map_or(seven_rust::CreateEncryption::None, |password| {
                seven_rust::CreateEncryption::Password {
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
            let (items, count) =
                seven_rust::create_numbered(sources, &path, name, bytes, encryption)?;
            println!(
                "Archived {items} entries in {count} numbered volumes: {}",
                path.display()
            );
        }
        ("create", [_, ..]) => {
            let encryption = password.map_or(seven_rust::CreateEncryption::None, |password| {
                seven_rust::CreateEncryption::Password {
                    password,
                    hide_names: encrypt_names,
                }
            });
            let count = seven_rust::create_with_encryption(&remaining, &path, encryption)?;
            println!("Archived {count} entries in {}", path.display());
        }
        _ => bail!("{HELP}"),
    }
    Ok(())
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
