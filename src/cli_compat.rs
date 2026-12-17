use super::{cli_hash, cli_listfile::Charset};
use anyhow::{Context, Result, bail, ensure};
use cratezip::{
    ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, CreateEncryption, EntryKind,
    ExtractionControl, Format, OverwriteMode, Selection, UpdatePolicy, WimImageOptions,
};
use std::{
    ffi::OsString,
    io::{self, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

pub fn is_command(command: &str) -> bool {
    matches!(
        command,
        "a" | "b" | "d" | "e" | "h" | "i" | "l" | "rn" | "t" | "u" | "x"
    )
}

pub fn run(command: &str, args: impl Iterator<Item = OsString>) -> i32 {
    let mut messages = MessageRoutes::default();
    let options = match Arguments::parse(command, args, &mut messages) {
        Ok(options) => options,
        Err(error) => {
            let _ = writeln!(messages.errors, "Command line error: {error:#}");
            return 7;
        }
    };
    let control = if matches!(command, "e" | "x") && !options.stdout {
        match console_interrupt() {
            Ok(flag) => ExtractionControl::with_interrupt(flag),
            Err(error) => {
                let _ = writeln!(
                    messages.errors,
                    "Error: Set up extraction cancellation: {error}"
                );
                return 2;
            }
        }
    } else {
        ExtractionControl::default()
    };
    let result = options.execute(command, &control);
    if control.interrupted() {
        let _ = writeln!(messages.errors, "Extraction cancelled");
        return 255;
    }
    match result {
        Ok(warnings) => i32::from(warnings),
        Err(error) if error.is::<cratezip::ArchiveMemberNotFound>() => {
            match writeln!(messages.output, "Nothing to do") {
                Ok(()) => 0,
                Err(_) => 2,
            }
        }
        Err(error) => {
            let _ = writeln!(messages.errors, "Error: {error:#}");
            failure_status(&error)
        }
    }
}

fn failure_status(error: &anyhow::Error) -> i32 {
    if error.chain().any(|cause| {
        let io_error = match cause.downcast_ref::<sevenz_rust2::Error>() {
            Some(sevenz_rust2::Error::Io(error, _) | sevenz_rust2::Error::FileOpen(error, _)) => {
                Some(error)
            }
            _ => cause.downcast_ref::<io::Error>(),
        };
        io_error.is_some_and(|error| error.kind() == io::ErrorKind::OutOfMemory)
            || cause.is::<std::collections::TryReserveError>()
    }) {
        8
    } else {
        2
    }
}

#[cfg(test)]
#[test]
fn short_cli_distinguishes_recoverable_memory_errors_from_other_failures() {
    let exhausted = io::Error::from(io::ErrorKind::OutOfMemory);
    let error =
        anyhow::Error::from(sevenz_rust2::Error::from(exhausted)).context("Read 7z archive");
    assert_eq!(failure_status(&error), 8);

    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(failure_status(&denied.into()), 2);
}

#[cfg(unix)]
fn console_interrupt() -> io::Result<Arc<AtomicBool>> {
    let flag = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&flag))?;
    Ok(flag)
}

#[cfg(windows)]
fn console_interrupt() -> io::Result<Arc<AtomicBool>> {
    use std::sync::{OnceLock, atomic::Ordering};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };

    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    unsafe extern "system" fn handle(event: u32) -> i32 {
        if matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT)
            && let Some(flag) = FLAG.get()
        {
            flag.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }
    let flag = FLAG.get_or_init(|| Arc::new(AtomicBool::new(false)));
    if unsafe { SetConsoleCtrlHandler(Some(handle), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Arc::clone(flag))
}

#[derive(Clone, Copy, Default, PartialEq)]
enum MessageStream {
    #[default]
    Off,
    Stdout,
    Stderr,
}

impl Write for MessageStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Off => Ok(bytes.len()),
            Self::Stdout => io::stdout().write(bytes),
            Self::Stderr => io::stderr().write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Off => Ok(()),
            Self::Stdout => io::stdout().flush(),
            Self::Stderr => io::stderr().flush(),
        }
    }
}

#[derive(Clone, Copy)]
struct MessageRoutes {
    output: MessageStream,
    errors: MessageStream,
    progress: MessageStream,
}

impl Default for MessageRoutes {
    fn default() -> Self {
        Self {
            output: MessageStream::Stdout,
            errors: MessageStream::Stderr,
            progress: MessageStream::Off,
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
    recursion: Recursion,
    hide_names: bool,
    quiet_banner: bool,
    stdout: bool,
    stdin_name: Option<String>,
    overwrite: Option<OverwriteMode>,
    wim: Option<WimImageOptions>,
    wim_streams: bool,
    wim_links: bool,
    wim_security: bool,
    wim_full_security: bool,
    messages: MessageRoutes,
    log_level: u8,
    update_policy: Option<UpdatePolicy>,
    update_output: Option<(UpdatePolicy, PathBuf)>,
    skip_base_update: bool,
    update_scope: Selection,
}

#[derive(Clone, Copy, Default)]
enum Recursion {
    #[default]
    None,
    All,
    Wildcards,
}

impl Recursion {
    fn applies(self, wildcard: bool) -> bool {
        matches!(self, Self::All) || (wildcard && matches!(self, Self::Wildcards))
    }
}

enum Operand {
    Path(PathBuf),
    Listfile(PathBuf),
}

impl Operand {
    fn paths(self, charset: Charset) -> Result<Vec<PathBuf>> {
        match self {
            Self::Path(path) => Ok(vec![path]),
            Self::Listfile(path) => Ok(charset
                .read(&path)?
                .into_iter()
                .map(PathBuf::from)
                .collect()),
        }
    }
}

fn member_filter(text: &str) -> Option<(bool, Option<Recursion>, Operand)> {
    let (exclude, tail) = if let Some(include) = text.strip_prefix("-i") {
        (false, include)
    } else {
        (true, text.strip_prefix("-x")?)
    };
    let at = tail.find(['!', '@'])?;
    let recursive = match &tail[..at] {
        "" => None,
        "r" => Some(Recursion::All),
        "r0" => Some(Recursion::Wildcards),
        "r-" => Some(Recursion::None),
        _ => return None,
    };
    let path = PathBuf::from(&tail[at + 1..]);
    let operand = if tail.as_bytes()[at] == b'@' {
        Operand::Listfile(path)
    } else {
        Operand::Path(path)
    };
    Some((exclude, recursive, operand))
}

fn add_member_filter(
    selection: &mut Selection,
    name: &Path,
    literal: bool,
    recursion: Recursion,
    exclude: bool,
) -> Result<()> {
    let name = super::member_name(name)?;
    let metacharacters = name.contains(['*', '?']);
    let wildcard = !literal && metacharacters;
    let recursive = recursion.applies(wildcard) && (!literal || !metacharacters);
    let kind = match (wildcard || recursive, exclude) {
        (true, true) => "--exclude",
        (true, false) => "--include",
        (false, true) => "--exclude-member",
        (false, false) => "--member",
    };
    if recursive {
        let normalized = name.replace('\\', "/");
        let (base, leaf) = normalized.rsplit_once('/').unwrap_or(("", &normalized));
        if base.is_empty() {
            selection.add(kind, &format!("**/{leaf}"))
        } else {
            selection.add(kind, &format!("{base}/**/{leaf}"))
        }
    } else {
        selection.add(kind, name)
    }
}

impl Arguments {
    fn parse(
        command: &str,
        args: impl Iterator<Item = OsString>,
        messages: &mut MessageRoutes,
    ) -> Result<Self> {
        let mut parsed = Self::default();
        let mut switches = true;
        let reads = matches!(command, "e" | "l" | "t" | "x");
        let extraction = matches!(command, "e" | "x");
        let writes = matches!(command, "a" | "u");
        let wim_options = reads || writes || matches!(command, "d" | "rn");
        let member_selection = reads || command == "d";
        let listfiles = member_selection || writes || command == "h";
        let mut charset = Charset::default();
        let mut operands = Vec::new();
        let mut filters = Vec::new();
        let mut password_stdin = false;
        let mut output_explicit = false;
        let mut quiet_progress = false;
        for arg in args {
            if switches && let Some(text) = arg.to_str().filter(|text| text.starts_with('-')) {
                match text {
                    "--" => switches = false,
                    "-slt" if command == "l" => parsed.technical = true,
                    "-so" if extraction => parsed.stdout = true,
                    "-sns" | "-sns+" if extraction => parsed.wim_streams = true,
                    "-sns-" if extraction => parsed.wim_streams = false,
                    "-snl" | "-snl+" if extraction => parsed.wim_links = true,
                    "-snl-" if extraction => parsed.wim_links = false,
                    "-sni" | "-sni+" if extraction => parsed.wim_security = true,
                    "-sni-" if extraction => parsed.wim_security = false,
                    "--wim-full-security" if extraction => parsed.wim_full_security = true,
                    "-snh" | "-snh+" if writes => parsed.write.wim_capture.hard_links = true,
                    "-snh-" if writes => parsed.write.wim_capture.hard_links = false,
                    "-snl" | "-snl+" if writes => parsed.write.wim_capture.symlinks = true,
                    "-snl-" if writes => parsed.write.wim_capture.symlinks = false,
                    "-sns" | "-sns+" if writes => parsed.write.wim_capture.streams = true,
                    "-sns-" if writes => parsed.write.wim_capture.streams = false,
                    "-sni" | "-sni+" if writes => parsed.write.wim_capture.security = true,
                    "-sni-" if writes => parsed.write.wim_capture.security = false,
                    "--wim-unix-data" if writes => parsed.write.wim_capture.unix_data = true,
                    "-aoa" if extraction => parsed.overwrite = Some(OverwriteMode::Replace),
                    "-aos" if extraction => parsed.overwrite = Some(OverwriteMode::Skip),
                    "-aou" if extraction => parsed.overwrite = Some(OverwriteMode::RenameIncoming),
                    "-aot" if extraction => parsed.overwrite = Some(OverwriteMode::RenameExisting),
                    "-spd" if listfiles => parsed.literal = true,
                    "-r" if listfiles => parsed.recursion = Recursion::All,
                    "-r0" if listfiles => parsed.recursion = Recursion::Wildcards,
                    "-r-" if listfiles => parsed.recursion = Recursion::None,
                    "-mhe=on" if writes => parsed.hide_names = true,
                    "-mhe=off" if writes => parsed.hide_names = false,
                    "-u-" if writes => parsed.skip_base_update = true,
                    _ if writes && text.starts_with("-u") => {
                        if let Some((actions, output)) = text[2..].split_once('!') {
                            let output = PathBuf::from(output);
                            ensure!(
                                output.file_name().is_some(),
                                "Provide an update output file name"
                            );
                            ensure!(
                                parsed.update_output.is_none(),
                                "Choose one alternate update output"
                            );
                            let mut policy = UpdatePolicy::new(command == "u");
                            if !actions.is_empty() {
                                policy.apply(actions)?;
                            }
                            parsed.update_output = Some((policy, output));
                        } else {
                            parsed
                                .update_policy
                                .get_or_insert_with(|| UpdatePolicy::new(command == "u"))
                                .apply(&text[2..])?;
                        }
                    }
                    "-ms=on" if writes => parsed.write.solid = Some(true),
                    "-ms=off" if writes => parsed.write.solid = Some(false),
                    "-mis" | "-mis+" | "-mis=on" if wim_options => {
                        parsed.wim.get_or_insert_with(Default::default).show_number = true;
                    }
                    "-mis-" | "-mis=off" if wim_options => {
                        parsed.wim.get_or_insert_with(Default::default).show_number = false;
                    }
                    "-sfx" if writes => {
                        parsed.sfx = Some(std::env::current_exe()?.with_file_name("7z.sfx"));
                    }
                    "-ba" if command == "l" => parsed.quiet_banner = true,
                    "-bd" => quiet_progress = true,
                    "-y" => {}
                    _ if text.starts_with("-bs") => {
                        let stream = match text.as_bytes().get(4..) {
                            Some(b"0") => MessageStream::Off,
                            Some(b"1") => MessageStream::Stdout,
                            Some(b"2") => MessageStream::Stderr,
                            _ => bail!("Choose message stream 0, 1 or 2"),
                        };
                        match text.as_bytes()[3] {
                            b'o' => {
                                output_explicit = true;
                                messages.output = stream;
                            }
                            b'e' => messages.errors = stream,
                            b'p' => messages.progress = stream,
                            _ => bail!("Use -bso, -bse or -bsp to select a message channel"),
                        }
                    }
                    _ if text.starts_with("-bb") && (extraction || command == "t") => {
                        parsed.log_level = text[3..]
                            .parse()
                            .context("Expected log level 0 through 3")?;
                        ensure!(parsed.log_level <= 3, "Choose log level 0 through 3");
                    }
                    "--password-stdin" if reads || writes => {
                        password_stdin = true;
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
                    _ if wim_options && text.starts_with("-mim=") => {
                        let number: u32 =
                            text[5..].parse().context("Expected a WIM image number")?;
                        parsed.wim.get_or_insert_with(Default::default).number =
                            NonZeroUsize::new(number as usize);
                    }
                    _ if writes && text.starts_with("-sfx") => {
                        parsed.sfx = Some(PathBuf::from(&text[4..]));
                    }
                    _ if writes && text.starts_with("-si") => {
                        parsed.stdin_name = Some(text[3..].to_owned());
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
                    _ if listfiles
                        && text
                            .get(..4)
                            .is_some_and(|part| part.eq_ignore_ascii_case("-scs")) =>
                    {
                        charset = Charset::parse(&text[4..])?;
                    }
                    _ if member_selection && let Some(filter) = member_filter(text) => {
                        filters.push(filter);
                    }
                    _ if command == "h" && text.starts_with("-scrc") => {
                        parsed.method = Some(cli_hash::Methods::parse(&text[5..])?);
                    }
                    _ => bail!("Unsupported switch for {command:?}"),
                }
            } else {
                let list_path = (switches && listfiles)
                    .then(|| arg.to_str().and_then(|arg| arg.strip_prefix('@')))
                    .flatten();
                operands.push(match list_path {
                    Some(path) => Operand::Listfile(path.into()),
                    None => Operand::Path(arg.into()),
                });
            }
        }
        if !matches!(command, "b" | "h" | "i") {
            let index = operands
                .iter()
                .position(|arg| matches!(arg, Operand::Path(_)))
                .context("Provide an archive name")?;
            let Operand::Path(archive) = operands.remove(index) else {
                unreachable!("the index refers to a path")
            };
            parsed.paths.push(archive);
        }
        for operand in operands {
            let paths = operand.paths(charset)?;
            ensure!(
                !paths.is_empty(),
                "A positional listfile must contain a path"
            );
            parsed.paths.extend(paths);
            ensure!(parsed.paths.len() <= 32_768, "Too many command operands");
        }

        let mut includes = 0;
        for (exclude, recursive, operand) in filters {
            let paths = operand.paths(charset)?;
            ensure!(
                exclude || !paths.is_empty(),
                "An include listfile must contain a path"
            );
            for name in paths {
                add_member_filter(
                    &mut parsed.selection,
                    &name,
                    parsed.literal,
                    recursive.unwrap_or(parsed.recursion),
                    exclude,
                )?;
                includes += usize::from(!exclude);
            }
        }
        let count = parsed.paths.len();
        ensure!(
            match command {
                "i" => count == 0,
                "b" => count <= 1,
                "d" => count >= 2 || includes > 0,
                "rn" => count == 3,
                "a" | "u" => count >= 2 || parsed.stdin_name.is_some(),
                _ => count >= 1,
            },
            "Invalid number of arguments for {command:?}"
        );
        if parsed.stdin_name.is_some() {
            ensure!(
                count == 1 && !password_stdin && parsed.volumes.is_none() && parsed.sfx.is_none(),
                "-si accepts one archive destination and reads stdin as the only file"
            );
        }
        if parsed.skip_base_update || parsed.update_output.is_some() {
            ensure!(
                parsed.skip_base_update
                    && parsed.update_output.is_some()
                    && parsed.update_policy.is_none(),
                "Use -u- with one -uACTION!OUTPUT switch to preserve the base archive"
            );
            ensure!(
                !password_stdin
                    && parsed.password.is_none()
                    && !parsed.hide_names
                    && parsed.write.level.is_none()
                    && parsed.write.solid.is_none()
                    && parsed.wim.is_none()
                    && !parsed.write.wim_capture.enabled(),
                "Alternate update outputs use default ZIP or 7z settings"
            );
        }
        if let Some(policy) = parsed
            .update_policy
            .or(parsed.update_output.as_ref().map(|(policy, _)| *policy))
        {
            ensure!(
                parsed.stdin_name.is_none() && parsed.sfx.is_none() && parsed.volumes.is_none(),
                "Custom update actions require a single-file ZIP or 7z archive and disk inputs"
            );
            if policy.needs_scope() {
                for source in &parsed.paths[1..] {
                    let relative: PathBuf = source
                        .components()
                        .filter(|part| !matches!(part, std::path::Component::CurDir))
                        .collect();
                    ensure!(
                        !relative.as_os_str().is_empty()
                            && relative
                                .components()
                                .all(|part| matches!(part, std::path::Component::Normal(_))),
                        "Use relative source names when applying different actions to excluded and missing members"
                    );
                    add_member_filter(
                        &mut parsed.update_scope,
                        &relative,
                        parsed.literal,
                        parsed.recursion,
                        false,
                    )?;
                }
            }
        }
        if password_stdin {
            ensure!(parsed.password.is_none(), "Choose one password source");
            parsed.password = Some(super::read_password()?);
        }
        ensure!(
            !parsed.hide_names || parsed.password.is_some(),
            "-mhe=on requires a password"
        );
        ensure!(
            !(parsed.stdout && parsed.destination.is_some()),
            "-so and -o choose different output destinations"
        );
        if parsed.stdout {
            if !output_explicit {
                messages.output = MessageStream::Off;
            }
            if messages.errors == MessageStream::Stdout {
                messages.errors = MessageStream::Stderr;
                bail!("-so cannot share stdout with error messages");
            }
            ensure!(
                messages.output != MessageStream::Stdout
                    && messages.progress != MessageStream::Stdout,
                "-so cannot share stdout with status or progress messages"
            );
        }
        if quiet_progress {
            messages.progress = MessageStream::Off;
        }
        parsed.messages = *messages;
        ensure!(
            !(parsed.volumes.is_some() && parsed.sfx.is_some()),
            "Choose numbered volumes or a self-extractor"
        );
        if member_selection {
            for path in &parsed.paths[1..] {
                add_member_filter(
                    &mut parsed.selection,
                    path,
                    parsed.literal,
                    parsed.recursion,
                    false,
                )?;
            }
        }
        Ok(parsed)
    }

    fn execute(&self, command: &str, control: &ExtractionControl) -> Result<bool> {
        let mut out = self.messages.output;
        let mut progress = self.messages.progress;
        if command == "i" {
            print_formats(&mut out)?;
            return Ok(false);
        }
        if command == "b" {
            benchmark(self.paths.first().map(PathBuf::as_path), &mut out)?;
            return Ok(false);
        }
        if command == "h" {
            let paths = self.expand_sources(&self.paths)?;
            cli_hash::files(&paths, self.method.unwrap_or_default(), &mut out)?;
            return Ok(false);
        }
        let [path, rest @ ..] = self.paths.as_slice() else {
            unreachable!("the parser checked the operand count");
        };
        let read = ArchiveReadOptions {
            password: self.password.as_deref(),
            wim: self.wim,
            wim_xml: true,
            wim_streams: self.wim_streams,
            wim_links: self.wim_links,
            wim_security: self.wim_security,
            wim_full_security: self.wim_full_security,
            ..Default::default()
        };
        match command {
            "l" => self.list(path, read)?,
            "t" => {
                writeln!(progress, "Testing {}", path.display())?;
                self.log_members(path, read, 'T')?;
                let count = if self.selection.is_empty() {
                    cratezip::test_with_options(path, read)?
                } else {
                    cratezip::manifest(path, read, &self.selection)?.len()
                };
                writeln!(out, "Everything is Ok\nEntries: {count}")?;
            }
            "e" | "x" => {
                writeln!(progress, "Extracting {}", path.display())?;
                self.log_members(path, read, '-')?;
                if self.stdout {
                    ensure!(
                        !read.wim_streams
                            && !read.wim_links
                            && !read.wim_security
                            && !read.wim_full_security,
                        "WIM metadata restoration requires an extraction directory"
                    );
                    cratezip::extract_selected_to_writer(
                        path,
                        read,
                        &self.selection,
                        &mut io::stdout().lock(),
                    )?;
                    writeln!(out, "Everything is Ok")?;
                    return Ok(false);
                }
                let output = self
                    .destination
                    .clone()
                    .map_or_else(std::env::current_dir, Ok)?;
                let flat = command == "e";
                let output_exists = output.try_exists()?;
                if self.wim.is_some()
                    && !output_exists
                    && cratezip::inspect_selected(path, read, &self.selection)?
                        .entries
                        .is_empty()
                {
                    writeln!(out, "Everything is Ok\nNothing to do")?;
                    return Ok(false);
                }
                let count = if output_exists {
                    if let Some(mode) = self.overwrite {
                        cratezip::extract_overwriting_controlled(
                            path,
                            &output,
                            read,
                            &self.selection,
                            flat,
                            mode,
                            control,
                        )?
                    } else {
                        cratezip::extract_into_directory_controlled(
                            path,
                            &output,
                            read,
                            &self.selection,
                            flat,
                            None,
                            control,
                        )?
                    }
                } else {
                    #[cfg(windows)]
                    let _privileges = if read.wim_full_security {
                        use windows_sys::Win32::Security::{SE_RESTORE_NAME, SE_SECURITY_NAME};
                        Some([
                            RestorePrivilege::enable(SE_RESTORE_NAME)?,
                            RestorePrivilege::enable(SE_SECURITY_NAME)?,
                        ])
                    } else {
                        None
                    };
                    cratezip::extract_selected_controlled(
                        path,
                        Some(&output),
                        read,
                        &self.selection,
                        flat,
                        control,
                    )?
                    .1
                };
                writeln!(
                    out,
                    "Everything is Ok\nExtracted {count} to {}",
                    output.display()
                )?;
            }
            "d" => {
                let path = self.archive_destination(path)?;
                if path.try_exists()? {
                    self.edit_if_matched(&path, ArchiveEdit::DeleteSelected(&self.selection))?;
                } else {
                    cratezip::create_empty_archive(
                        &path,
                        CreateEncryption::None,
                        ArchiveWriteOptions {
                            wim: self.wim,
                            ..self.write
                        },
                    )?;
                }
            }
            "rn" => self.edit_if_matched(
                path,
                ArchiveEdit::Rename {
                    from: super::member_name(&rest[0])?,
                    to: super::member_name(&rest[1])?,
                },
            )?,
            "a" | "u" => return self.add_sources(path, rest, command == "u"),
            _ => unreachable!("only short commands are dispatched here"),
        }
        Ok(false)
    }

    fn log_members(&self, path: &Path, read: ArchiveReadOptions<'_>, action: char) -> Result<()> {
        let mut output = self.messages.output;
        if self.log_level != 0 && output != MessageStream::Off {
            for entry in cratezip::inspect_selected(path, read, &self.selection)?.entries {
                writeln!(output, "{action} {}", entry.name.escape_debug())?;
            }
        }
        Ok(())
    }

    fn edit(&self, path: &Path, edit: ArchiveEdit<'_>) -> Result<()> {
        if self.wim.is_some() || self.write.wim_capture.enabled() {
            cratezip::edit_wim_with_capture(
                path,
                edit,
                self.wim.unwrap_or_default(),
                self.write.wim_capture,
            )
        } else {
            cratezip::edit_archive(path, edit)
        }
    }

    fn edit_if_matched(&self, path: &Path, edit: ArchiveEdit<'_>) -> Result<()> {
        match self.edit(path, edit) {
            Err(error) if error.is::<cratezip::ArchiveMemberNotFound>() => Ok(()),
            result => result,
        }
    }

    fn archive_destination(&self, path: &Path) -> Result<PathBuf> {
        if Format::from_output_path(path).is_some() || path.try_exists()? {
            return Ok(path.to_owned());
        }
        let extension = self.format.unwrap_or(Format::SevenZip).extension();
        Ok(path.with_added_extension(extension))
    }

    fn expand_sources(&self, sources: &[PathBuf]) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        for source in sources {
            let wildcard = !self.literal
                && source
                    .to_str()
                    .is_some_and(|name| name.contains(['*', '?']));
            let recursive = self.recursion.applies(wildcard);
            if wildcard || (recursive && !self.literal) {
                append_matches(
                    source,
                    recursive,
                    self.write.wim_capture.symlinks,
                    &mut paths,
                )?;
            } else {
                paths.push(source.clone());
            }
            ensure!(paths.len() <= 32_768, "Too many matching source paths");
        }
        Ok(paths)
    }

    fn list(&self, path: &Path, read: ArchiveReadOptions<'_>) -> Result<()> {
        let mut out = self.messages.output;
        let info = cratezip::inspect_selected(path, read, &self.selection)?;
        if !self.quiet_banner {
            writeln!(
                out,
                "Path = {}\nType = {}\nPhysical Size = {}\nVolumes = {}",
                path.display(),
                info.format.extension(),
                info.packed_size,
                info.volumes
            )?;
        }
        if self.technical && !self.quiet_banner {
            writeln!(out, "----------")?;
        }
        for entry in info.entries {
            if self.technical {
                let folder = if entry.kind == EntryKind::Directory {
                    "+"
                } else {
                    "-"
                };
                writeln!(
                    out,
                    "Path = {}\nFolder = {folder}\nSize = {}\n",
                    entry.name.escape_debug(),
                    entry.size
                )?;
            } else {
                writeln!(out, "{:>12}  {}", entry.size, entry.name.escape_debug())?;
            }
        }
        Ok(())
    }

    fn add_sources(&self, path: &Path, sources: &[PathBuf], only_newer: bool) -> Result<bool> {
        let mut present = Vec::new();
        let mut diagnostics = self.messages.errors;
        let mut missing = 0;
        for path in self.expand_sources(sources)? {
            match path.symlink_metadata() {
                Ok(_) => present.push(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    writeln!(
                        diagnostics,
                        "Warning: {}: {error}",
                        path.display().to_string().escape_debug()
                    )?;
                    missing += 1;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("Read {}", path.display()));
                }
            }
        }
        self.add(path, &present, only_newer, missing != 0)?;
        if missing != 0 {
            let mut output = self.messages.output;
            writeln!(output, "Scan warnings: {missing}")?;
        }
        Ok(missing != 0)
    }

    fn add(
        &self,
        path: &Path,
        sources: &[PathBuf],
        only_newer: bool,
        warnings: bool,
    ) -> Result<()> {
        let mut out = self.messages.output;
        ensure!(
            (self.wim.is_none() && !self.write.wim_capture.enabled())
                || (self.sfx.is_none() && self.volumes.is_none()),
            "WIM metadata and image options require a single-file WIM archive"
        );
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
            write_save_status(&mut out, warnings, destination.display())?;
            return Ok(());
        }
        let path = self.archive_destination(path)?;
        if let Some(format) = self.format {
            ensure!(
                Format::from_output_path(&path) == Some(format),
                "Archive name does not match -t{}",
                format.extension()
            );
        }
        if let Some((policy, output)) = &self.update_output {
            let output = cratezip::write_update_archive(
                &path,
                output,
                sources,
                &self.update_scope,
                *policy,
            )?;
            write_save_status(&mut out, warnings, output.display())?;
            return Ok(());
        }
        let exists = path.try_exists()?;
        if self.update_policy.is_some() {
            ensure!(
                matches!(
                    Format::from_output_path(&path),
                    Some(Format::Zip | Format::SevenZip)
                ),
                "Custom update actions require a ZIP or 7z archive"
            );
        }
        if self.wim.is_some() {
            ensure!(
                Format::from_output_path(&path) == Some(Format::Wim),
                "Image selection requires a WIM archive"
            );
        }
        let write = ArchiveWriteOptions {
            wim: self.wim,
            ..self.write
        };
        if let Some(name) = &self.stdin_name {
            let name = if name.is_empty() {
                path.file_stem()
                    .and_then(|name| name.to_str())
                    .context("Choose a Unicode name for the archived data")?
            } else {
                name
            };
            cratezip::create_from_reader(name, io::stdin().lock(), &path, encryption, write)?;
            write_save_status(&mut out, warnings, path.display())?;
            return Ok(());
        }
        if let Some(bytes) = self.volumes {
            let (items, volumes) =
                cratezip::create_numbered_beside(sources, &path, bytes, encryption, self.write)?;
            write_save_status(
                &mut out,
                warnings,
                format_args!("{items} entries in {volumes} volumes"),
            )?;
            return Ok(());
        }
        if exists {
            ensure!(
                self.password.is_none() && self.write.level.is_none() && self.write.solid.is_none(),
                "Editing with a password or compression override is unsupported"
            );
            let edit = if let Some(policy) = self.update_policy {
                ArchiveEdit::ApplyUpdate {
                    sources,
                    scope: &self.update_scope,
                    policy,
                }
            } else if only_newer {
                ArchiveEdit::AddNewer(sources)
            } else {
                ArchiveEdit::AddOrReplace(sources)
            };
            if !sources.is_empty() || self.update_policy.is_some() {
                self.edit(&path, edit)?;
            }
        } else if sources.is_empty()
            || self
                .update_policy
                .is_some_and(|policy| !policy.adds_new_files())
        {
            cratezip::create_empty_archive(&path, encryption, write)?;
        } else {
            cratezip::create_with_relative_paths(sources, &path, encryption, write)?;
        }
        write_save_status(&mut out, warnings, path.display())?;
        Ok(())
    }
}

fn write_save_status(
    out: &mut impl Write,
    warnings: bool,
    detail: impl std::fmt::Display,
) -> io::Result<()> {
    if warnings {
        writeln!(out, "{detail}")
    } else {
        writeln!(out, "Everything is Ok\n{detail}")
    }
}

#[cfg(windows)]
struct RestorePrivilege {
    token: std::os::windows::io::OwnedHandle,
    previous: windows_sys::Win32::Security::TOKEN_PRIVILEGES,
}

#[cfg(windows)]
impl RestorePrivilege {
    fn enable(name: windows_sys::core::PCWSTR) -> Result<Self> {
        use std::{
            io,
            os::windows::io::{AsRawHandle, FromRawHandle},
        };
        use windows_sys::Win32::{
            Security::{
                AdjustTokenPrivileges, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
                TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
            },
            System::Threading::{GetCurrentProcess, OpenProcessToken},
        };
        let mut handle = std::ptr::null_mut();
        // Open the current CLI process token without changing its assigned privileges.
        if unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut handle,
            )
        } == 0
        {
            return Err(io::Error::last_os_error().into());
        }
        let token = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) };
        let mut request = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            ..Default::default()
        };
        request.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let mut previous = TOKEN_PRIVILEGES::default();
        let mut returned = 0;
        // If the privilege is unassigned, Windows leaves the token unchanged.
        // The filesystem checks access for each requested metadata operation.
        if unsafe {
            LookupPrivilegeValueW(std::ptr::null(), name, &mut request.Privileges[0].Luid) == 0
                || AdjustTokenPrivileges(
                    token.as_raw_handle(),
                    0,
                    &request,
                    std::mem::size_of_val(&previous) as u32,
                    &mut previous,
                    &mut returned,
                ) == 0
        } {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self { token, previous })
    }
}

#[cfg(windows)]
impl Drop for RestorePrivilege {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Security::AdjustTokenPrivileges;
        // Restore only the state changed by this command on this process token.
        if self.previous.PrivilegeCount != 0 {
            unsafe {
                AdjustTokenPrivileges(
                    self.token.as_raw_handle(),
                    0,
                    &self.previous,
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
        }
    }
}

fn append_matches(
    source: &Path,
    recursive: bool,
    symlinks: bool,
    paths: &mut Vec<PathBuf>,
) -> Result<()> {
    let relative = source.parent().context("Missing source directory")?;
    let parent = if relative.as_os_str().is_empty() {
        Path::new(".")
    } else {
        relative
    };
    ensure!(
        !parent.to_str().is_some_and(|s| s.contains(['*', '?'])),
        "Use wildcards in the last source path component"
    );
    let pattern = source
        .file_name()
        .and_then(|leaf| leaf.to_str())
        .context("Invalid source pattern")?;
    let mut selection = Selection::default();
    selection.add("--include", pattern)?;
    let mut directories = vec![(relative.to_owned(), 0)];
    let mut examined = 0;
    while let Some((directory, depth)) = directories.pop() {
        let directory_path = if directory.as_os_str().is_empty() {
            parent
        } else {
            &directory
        };
        let mut children = Vec::new();
        for child in std::fs::read_dir(directory_path)
            .with_context(|| format!("Read {}", directory_path.display()))?
        {
            examined += 1;
            ensure!(examined <= 262_144, "Source search limit exceeded");
            children.push(child?);
        }
        children.sort_unstable_by_key(|entry| entry.file_name());
        for child in children {
            let name = child.file_name();
            let kind = child.file_type()?;
            let path = directory.join(&name);
            if selection.matches(Path::new(&name))
                && (kind.is_file() || kind.is_dir() || (symlinks && kind.is_symlink()))
            {
                paths.push(path);
                ensure!(paths.len() <= 32_768, "Too many matching source paths");
            } else if recursive && kind.is_dir() {
                ensure!(depth < 128, "Source directory depth limit exceeded");
                directories.push((path, depth + 1));
            }
        }
    }
    Ok(())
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

fn print_formats(out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "CrateZip {}\n\nFormats with write support:",
        env!("CARGO_PKG_VERSION")
    )?;
    for format in Format::WRITABLE {
        writeln!(out, "{:8} {format}", format.extension())?;
    }
    writeln!(
        out,
        "\nOther readable formats:\nAR, CAB, CPIO, DEB, DMG, ISO9660, LZMA, NSIS, RAR, RPM,\nAndroid sparse, Apple sparse images, ESD, SWM, SquashFS, AppImage"
    )?;
    writeln!(out, "\nHashers:\n{}", cli_hash::NAMES.join(", "))?;
    Ok(())
}

fn benchmark(iterations: Option<&Path>, out: &mut impl Write) -> Result<()> {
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
    writeln!(
        out,
        "LZMA2 benchmark\nRun       Compress MiB/s      Decompress MiB/s"
    )?;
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
        writeln!(
            out,
            "{iteration:<8}  {:>14.2}  {:>19.2}",
            2.0 / encode.as_secs_f64(),
            2.0 / start.elapsed().as_secs_f64()
        )?;
    }
    Ok(())
}
