use super::cli_hash;
use anyhow::{Context, Result, bail, ensure};
use cratezip::{
    ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, CreateEncryption, EntryKind, Format,
    Selection,
};
use std::{
    ffi::OsString,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Instant,
};

pub fn is_command(command: &str) -> bool {
    matches!(
        command,
        "a" | "b" | "d" | "e" | "h" | "i" | "l" | "rn" | "t" | "u" | "x"
    )
}

pub fn run(command: &str, args: impl Iterator<Item = OsString>) -> i32 {
    let options = match Arguments::parse(command, args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("Command line error: {error:#}");
            return 7;
        }
    };
    match options.execute(command) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("Error: {error:#}");
            2
        }
    }
}

#[derive(Default)]
struct Arguments {
    paths: Vec<PathBuf>,
    selection: Selection,
    destination: Option<PathBuf>,
    password: Option<Vec<u8>>,
    write: ArchiveWriteOptions,
    format: Option<Format>,
    sfx: Option<PathBuf>,
    volumes: Option<u64>,
    method: Option<cli_hash::Methods>,
    technical: bool,
    literal: bool,
    recursive: bool,
    hide_names: bool,
    quiet_banner: bool,
    stdout: bool,
}

impl Arguments {
    fn parse(command: &str, args: impl Iterator<Item = OsString>) -> Result<Self> {
        let mut parsed = Self::default();
        let mut switches = true;
        let reads = matches!(command, "e" | "l" | "t" | "x");
        let extraction = matches!(command, "e" | "x");
        let writes = matches!(command, "a" | "u");
        for arg in args {
            if switches && let Some(text) = arg.to_str().filter(|text| text.starts_with('-')) {
                match text {
                    "--" => switches = false,
                    "-slt" if command == "l" => parsed.technical = true,
                    "-so" if extraction => parsed.stdout = true,
                    "-spd" if reads => parsed.literal = true,
                    "-r" | "-r0" if reads || command == "d" => parsed.recursive = true,
                    "-r-" if reads || command == "d" => parsed.recursive = false,
                    "-mhe=on" if writes => parsed.hide_names = true,
                    "-mhe=off" if writes => parsed.hide_names = false,
                    "-ms=on" if writes => parsed.write.solid = Some(true),
                    "-ms=off" if writes => parsed.write.solid = Some(false),
                    "-sfx" if writes => {
                        parsed.sfx = Some(std::env::current_exe()?.with_file_name("7z.sfx"));
                    }
                    "-ba" if command == "l" => parsed.quiet_banner = true,
                    "-bd" | "-y" => {}
                    "--password-stdin" if reads || writes => {
                        parsed.password = Some(super::read_password()?);
                    }
                    _ if extraction && text.starts_with("-o") && text.len() > 2 => {
                        parsed.destination = Some(PathBuf::from(&text[2..]));
                    }
                    _ if (reads || writes) && text.starts_with("-p") && text.len() > 2 => {
                        let password = &text.as_bytes()[2..];
                        ensure!(password.len() <= 4096, "Password exceeds 4096 bytes");
                        parsed.password = Some(password.to_vec());
                    }
                    _ if writes && text.starts_with("-mx") => {
                        let level = text[3..].strip_prefix('=').unwrap_or(&text[3..]);
                        parsed.write.level =
                            Some(level.parse().context("Expected a compression level")?);
                    }
                    _ if writes && text.starts_with("-sfx") => {
                        parsed.sfx = Some(PathBuf::from(&text[4..]));
                    }
                    _ if writes && text.starts_with("-v") => {
                        parsed.volumes = Some(volume_size(&text[2..])?);
                    }
                    _ if writes && text.starts_with("-t") => {
                        parsed.format = Some(
                            Format::WRITABLE
                                .iter()
                                .copied()
                                .find(|format| format.extension().eq_ignore_ascii_case(&text[2..]))
                                .context("Unsupported output archive type")?,
                        );
                    }
                    _ if reads && text.starts_with("-i!") => {
                        parsed.selection.add("--include", &text[3..])?;
                    }
                    _ if reads && text.starts_with("-x!") => {
                        parsed.selection.add("--exclude", &text[3..])?;
                    }
                    _ if command == "h" && text.starts_with("-scrc") => {
                        parsed.method = Some(cli_hash::Methods::parse(&text[5..])?);
                    }
                    _ => bail!("Unsupported switch for {command:?}"),
                }
            } else {
                parsed.paths.push(arg.into());
            }
        }
        let count = parsed.paths.len();
        ensure!(
            match command {
                "i" => count == 0,
                "b" => count <= 1,
                "d" => count == 2,
                "rn" => count == 3,
                "a" | "u" => count >= 2,
                _ => count >= 1,
            },
            "Invalid number of arguments for {command:?}"
        );
        ensure!(
            !parsed.hide_names || parsed.password.is_some(),
            "-mhe=on requires a password"
        );
        ensure!(
            !(parsed.stdout && parsed.destination.is_some()),
            "-so and -o choose different output destinations"
        );
        ensure!(
            !(parsed.volumes.is_some() && parsed.sfx.is_some()),
            "Choose numbered volumes or a self-extractor"
        );
        if reads {
            for path in &parsed.paths[1..] {
                let mut name = super::member_name(path)?.to_owned();
                let wildcard = !parsed.literal && name.contains(['*', '?']);
                if wildcard && parsed.recursive && !name.contains(['/', '\\']) {
                    name = format!("**/{name}");
                }
                parsed
                    .selection
                    .add(if wildcard { "--include" } else { "--member" }, &name)?;
            }
        }
        Ok(parsed)
    }

    fn execute(&self, command: &str) -> Result<()> {
        if command == "i" {
            print_formats();
            return Ok(());
        }
        if command == "b" {
            return benchmark(self.paths.first().map(PathBuf::as_path));
        }
        if command == "h" {
            return cli_hash::files(&self.paths, self.method.unwrap_or_default());
        }
        let [path, rest @ ..] = self.paths.as_slice() else {
            unreachable!("the parser checked the operand count");
        };
        let read = ArchiveReadOptions {
            password: self.password.as_deref(),
            ..Default::default()
        };
        match command {
            "l" => self.list(path, read)?,
            "t" => {
                let count = if self.selection.is_empty() {
                    cratezip::test_with_options(path, read)?
                } else {
                    cratezip::manifest(path, read, &self.selection)?.len()
                };
                println!("Everything is Ok\nEntries: {count}");
            }
            "e" | "x" => {
                if self.stdout {
                    return cratezip::extract_selected_to_writer(
                        path,
                        read,
                        &self.selection,
                        &mut io::stdout().lock(),
                    );
                }
                let output = self
                    .destination
                    .clone()
                    .map_or_else(std::env::current_dir, Ok)?;
                let flat = command == "e";
                let count = if output.try_exists()? {
                    cratezip::extract_into_directory(
                        path,
                        &output,
                        read,
                        &self.selection,
                        flat,
                        None,
                    )?
                } else {
                    cratezip::extract_selected(path, Some(&output), read, &self.selection, flat)?.1
                };
                println!(
                    "Everything is Ok\nExtracted {count} to {}",
                    output.display()
                );
            }
            "d" => cratezip::edit_archive(
                path,
                ArchiveEdit::Delete {
                    member: super::member_name(&rest[0])?,
                    recursive: self.recursive,
                },
            )?,
            "rn" => cratezip::edit_archive(
                path,
                ArchiveEdit::Rename {
                    from: super::member_name(&rest[0])?,
                    to: super::member_name(&rest[1])?,
                },
            )?,
            "a" | "u" => self.add(path, rest)?,
            _ => unreachable!("only short commands are dispatched here"),
        }
        Ok(())
    }

    fn list(&self, path: &Path, read: ArchiveReadOptions<'_>) -> Result<()> {
        let info = cratezip::inspect_selected(path, read, &self.selection)?;
        if !self.quiet_banner {
            println!(
                "Path = {}\nType = {}\nPhysical Size = {}\nVolumes = {}",
                path.display(),
                info.format.extension(),
                info.packed_size,
                info.volumes
            );
        }
        if self.technical && !self.quiet_banner {
            println!("----------");
        }
        for entry in info.entries {
            if self.technical {
                let folder = if entry.kind == EntryKind::Directory {
                    "+"
                } else {
                    "-"
                };
                println!(
                    "Path = {}\nFolder = {folder}\nSize = {}\n",
                    entry.name.escape_debug(),
                    entry.size
                );
            } else {
                println!("{:>12}  {}", entry.size, entry.name.escape_debug());
            }
        }
        Ok(())
    }

    fn add(&self, path: &Path, sources: &[PathBuf]) -> Result<()> {
        let encryption = self
            .password
            .as_deref()
            .map_or(CreateEncryption::None, |password| {
                CreateEncryption::Password {
                    password,
                    hide_names: self.hide_names,
                }
            });
        if let Some(stub) = self.sfx.as_deref() {
            ensure!(
                self.format.is_none_or(|format| format == Format::SevenZip),
                "Self-extractors require a 7z payload"
            );
            let destination = if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                path.to_owned()
            } else {
                let mut name = path.as_os_str().to_owned();
                name.push(".exe");
                name.into()
            };
            cratezip::create_self_extractor(sources, &destination, stub, encryption, self.write)?;
            println!("Everything is Ok\n{}", destination.display());
            return Ok(());
        }
        let mut path = path.to_owned();
        if Format::from_output_path(&path).is_none() && !path.try_exists()? {
            let extension = self.format.unwrap_or(Format::SevenZip).extension();
            let mut name = path.into_os_string();
            name.push(".");
            name.push(extension);
            path = name.into();
        }
        if let Some(format) = self.format {
            ensure!(
                Format::from_output_path(&path) == Some(format),
                "Archive name does not match -t{}",
                format.extension()
            );
        }
        if let Some(bytes) = self.volumes {
            let (items, volumes) =
                cratezip::create_numbered_beside(sources, &path, bytes, encryption, self.write)?;
            println!("Everything is Ok\n{items} entries in {volumes} volumes");
            return Ok(());
        }
        if path.try_exists()? {
            ensure!(
                self.password.is_none() && self.write.level.is_none() && self.write.solid.is_none(),
                "Editing with a password or compression override is unsupported"
            );
            cratezip::edit_archive(&path, ArchiveEdit::AddOrReplace(sources))?;
        } else {
            cratezip::create_with_options(sources, &path, encryption, self.write)?;
        }
        println!("Everything is Ok\n{}", path.display());
        Ok(())
    }
}

fn volume_size(input: &str) -> Result<u64> {
    let input = input.to_ascii_lowercase();
    let digits = input.trim_end_matches(['b', 'k', 'm', 'g']);
    let multiple = match &input[digits.len()..] {
        "b" | "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        _ => bail!("Choose a volume size with a b, k, m or g suffix"),
    };
    digits
        .parse::<u64>()?
        .checked_mul(multiple)
        .context("Volume size is too large")
}

fn print_formats() {
    println!(
        "CrateZip {}\n\nFormats with write support:",
        env!("CARGO_PKG_VERSION")
    );
    for format in Format::WRITABLE {
        println!("{:8} {format}", format.extension());
    }
    println!(
        "\nOther readable formats:\nAR, CAB, CPIO, DEB, DMG, ISO9660, LZMA, NSIS, RAR, RPM,\nAndroid sparse, Apple sparse images, ESD, SWM, SquashFS, AppImage"
    );
    println!("\nHashers:\n{}", cli_hash::NAMES.join(", "));
}

fn benchmark(iterations: Option<&Path>) -> Result<()> {
    let iterations: u32 = iterations.map_or(Ok(1), |value| {
        super::member_name(value)?
            .parse()
            .context("Expected a benchmark iteration count")
    })?;
    ensure!(
        (1..=100).contains(&iterations),
        "Choose between 1 and 100 iterations"
    );
    let options = lzma_rust2::Lzma2Options::with_preset(3);
    let sample: Vec<_> = (0..2 * 1024 * 1024_u32)
        .map(|index| ((index / 8191) ^ (index % 7919)) as u8)
        .collect();
    println!("LZMA2 benchmark\nRun       Compress MiB/s      Decompress MiB/s");
    for iteration in 1..=iterations {
        let start = Instant::now();
        let mut writer = lzma_rust2::Lzma2Writer::new(Vec::new(), options.clone());
        writer.write_all(&sample)?;
        let compressed = writer.finish()?;
        let encode = start.elapsed();
        let start = Instant::now();
        let mut reader = lzma_rust2::Lzma2Reader::new(
            compressed.as_slice(),
            options.lzma_options.dict_size,
            None,
        );
        let mut decoded = Vec::with_capacity(sample.len());
        io::copy(&mut reader, &mut decoded)?;
        ensure!(sample == decoded, "Benchmark round trip failed");
        println!(
            "{iteration:<8}  {:>14.2}  {:>19.2}",
            2.0 / encode.as_secs_f64(),
            2.0 / start.elapsed().as_secs_f64()
        );
    }
    Ok(())
}
