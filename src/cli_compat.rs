use super::{cli_hash, cli_listfile::Charset};
use anyhow::{Context, Result, ensure};
use cratezip::{
    ArchiveEdit, ArchiveReadOptions, ArchiveWriteOptions, CreateEncryption, EntryKind,
    ExtractionControl, Format, OverwriteMode, Selection, UpdatePolicy, WimImageOptions,
};

mod parser;
mod source;
use std::{
    ffi::OsString,
    io::{self, Write},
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
    let control = match extraction_control(command, options.stdout) {
        Ok(control) => control,
        Err(error) => {
            let _ = writeln!(
                messages.errors,
                "Error: Set up extraction cancellation: {error}"
            );
            return 2;
        }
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

fn extraction_control(command: &str, stdout: bool) -> io::Result<ExtractionControl> {
    if matches!(command, "e" | "x") && !stdout {
        console_interrupt().map(ExtractionControl::with_interrupt)
    } else {
        Ok(ExtractionControl::default())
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
    matching: PathMatching,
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

#[derive(Clone, Copy, Default)]
struct PathMatching {
    literal: bool,
    recursion: Recursion,
}

impl PathMatching {
    fn add_filter(self, selection: &mut Selection, name: &Path, exclude: bool) -> Result<()> {
        let name = super::member_name(name)?;
        let metacharacters = name.contains(['*', '?']);
        let wildcard = !self.literal && metacharacters;
        let recursive = self.recursion.applies(wildcard) && (!self.literal || !metacharacters);
        let kind = match (wildcard || recursive, exclude) {
            (true, true) => "--exclude",
            (true, false) => "--include",
            (false, true) => "--exclude-member",
            (false, false) => "--member",
        };
        if !recursive {
            return selection.add(kind, name);
        }
        let normalized = name.replace('\\', "/");
        let (base, leaf) = normalized.rsplit_once('/').unwrap_or(("", &normalized));
        let pattern = if base.is_empty() {
            format!("**/{leaf}")
        } else {
            format!("{base}/**/{leaf}")
        };
        selection.add(kind, &pattern)
    }
}

struct ExtractionTarget<'a> {
    archive: &'a Path,
    output: &'a Path,
    flat: bool,
}

#[derive(Default)]
struct SourceScan {
    present: Vec<PathBuf>,
    missing: usize,
}

impl Arguments {
    fn parse(
        command: &str,
        args: impl Iterator<Item = OsString>,
        messages: &mut MessageRoutes,
    ) -> Result<Self> {
        let mut parser = parser::ArgumentParser::new(command, messages);
        for arg in args {
            parser.push(arg)?;
        }
        parser.finish()
    }

    fn execute(&self, command: &str, control: &ExtractionControl) -> Result<bool> {
        if let Some(result) = self.execute_utility(command) {
            return result;
        }
        let [path, ..] = self.paths.as_slice() else {
            unreachable!("the parser checked the operand count");
        };
        self.execute_archive(command, path, control)
    }

    fn execute_utility(&self, command: &str) -> Option<Result<bool>> {
        let mut out = self.messages.output;
        match command {
            "i" => Some(print_formats(&mut out).map(|()| false)),
            "b" => {
                Some(benchmark(self.paths.first().map(PathBuf::as_path), &mut out).map(|()| false))
            }
            "h" => Some(
                self.expand_sources(&self.paths)
                    .and_then(|paths| {
                        cli_hash::files(&paths, self.method.unwrap_or_default(), &mut out)
                    })
                    .map(|()| false),
            ),
            _ => None,
        }
    }

    fn read_options(&self) -> ArchiveReadOptions<'_> {
        ArchiveReadOptions {
            password: self.password.as_deref(),
            wim: self.wim,
            wim_xml: true,
            wim_streams: self.wim_streams,
            wim_links: self.wim_links,
            wim_security: self.wim_security,
            wim_full_security: self.wim_full_security,
            ..Default::default()
        }
    }

    fn execute_archive(
        &self,
        command: &str,
        path: &Path,
        control: &ExtractionControl,
    ) -> Result<bool> {
        let rest = &self.paths[1..];
        let read = self.read_options();
        match command {
            "l" => self.list(path, read)?,
            "t" => self.test_archive(path, read)?,
            "e" | "x" => return self.extract(path, command == "e", control),
            "d" => self.delete(path)?,
            "rn" => self.rename(path, rest)?,
            "a" | "u" => return self.add_sources(path, rest, command == "u"),
            _ => unreachable!("only short commands are dispatched here"),
        }
        Ok(false)
    }

    fn test_archive(&self, path: &Path, read: ArchiveReadOptions<'_>) -> Result<()> {
        let mut out = self.messages.output;
        let mut progress = self.messages.progress;
        writeln!(progress, "Testing {}", path.display())?;
        self.log_members(path, read, 'T')?;
        let count = if self.selection.is_empty() {
            cratezip::test_with_options(path, read)?
        } else {
            cratezip::manifest(path, read, &self.selection)?.len()
        };
        writeln!(out, "Everything is Ok\nEntries: {count}")?;
        Ok(())
    }

    fn extract(&self, path: &Path, flat: bool, control: &ExtractionControl) -> Result<bool> {
        let read = self.read_options();
        let mut out = self.messages.output;
        let mut progress = self.messages.progress;
        writeln!(progress, "Extracting {}", path.display())?;
        self.log_members(path, read, '-')?;
        if self.stdout {
            self.extract_to_stdout(path, read, &mut out)?;
            return Ok(false);
        }
        let output = self
            .destination
            .clone()
            .map_or_else(std::env::current_dir, Ok)?;
        if self.empty_wim_output(path, read, &output)? {
            writeln!(out, "Everything is Ok\nNothing to do")?;
            return Ok(false);
        }
        let count = self.extract_to_directory(
            ExtractionTarget {
                archive: path,
                output: &output,
                flat,
            },
            control,
        )?;
        writeln!(
            out,
            "Everything is Ok\nExtracted {count} to {}",
            output.display()
        )?;
        Ok(false)
    }

    fn extract_to_stdout(
        &self,
        path: &Path,
        read: ArchiveReadOptions<'_>,
        out: &mut impl Write,
    ) -> Result<()> {
        ensure!(
            !read.wim_streams && !read.wim_links && !read.wim_security && !read.wim_full_security,
            "WIM metadata restoration requires an extraction directory"
        );
        cratezip::extract_selected_to_writer(
            path,
            read,
            &self.selection,
            &mut io::stdout().lock(),
        )?;
        writeln!(out, "Everything is Ok")?;
        Ok(())
    }

    fn empty_wim_output(
        &self,
        path: &Path,
        read: ArchiveReadOptions<'_>,
        output: &Path,
    ) -> Result<bool> {
        if self.wim.is_none() || output.try_exists()? {
            return Ok(false);
        }
        Ok(cratezip::inspect_selected(path, read, &self.selection)?
            .entries
            .is_empty())
    }

    fn extract_to_directory(
        &self,
        target: ExtractionTarget<'_>,
        control: &ExtractionControl,
    ) -> Result<cratezip::ExtractionReport> {
        if target.output.try_exists()? {
            return self.extract_to_existing_directory(target, control);
        }
        let ExtractionTarget {
            archive: path,
            output,
            flat,
        } = target;
        let read = self.read_options();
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
        Ok(cratezip::extract_selected_controlled(
            path,
            Some(output),
            read,
            &self.selection,
            flat,
            control,
        )?
        .1)
    }

    fn extract_to_existing_directory(
        &self,
        target: ExtractionTarget<'_>,
        control: &ExtractionControl,
    ) -> Result<cratezip::ExtractionReport> {
        let ExtractionTarget {
            archive: path,
            output,
            flat,
        } = target;
        let read = self.read_options();
        match self.overwrite {
            Some(mode) => cratezip::extract_overwriting_controlled(
                path,
                output,
                read,
                &self.selection,
                flat,
                mode,
                control,
            ),
            None => cratezip::extract_into_directory_controlled(
                path,
                output,
                read,
                &self.selection,
                flat,
                None,
                control,
            ),
        }
    }

    fn delete(&self, path: &Path) -> Result<()> {
        let path = self.archive_destination(path)?;
        if path.try_exists()? {
            return self.edit_if_matched(&path, ArchiveEdit::DeleteSelected(&self.selection));
        }
        cratezip::create_empty_archive(
            &path,
            CreateEncryption::None,
            ArchiveWriteOptions {
                wim: self.wim,
                ..self.write
            },
        )
    }

    fn rename(&self, path: &Path, rest: &[PathBuf]) -> Result<()> {
        self.edit_if_matched(
            path,
            ArchiveEdit::Rename {
                from: super::member_name(&rest[0])?,
                to: super::member_name(&rest[1])?,
            },
        )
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
        if self.matching.literal {
            ensure!(sources.len() <= 32_768, "Too many matching source paths");
            return Ok(sources.to_vec());
        }
        let mut paths = Vec::new();
        for source in sources {
            let wildcard = source
                .to_str()
                .is_some_and(|name| name.contains(['*', '?']));
            let recursive = self.matching.recursion.applies(wildcard);
            if wildcard || recursive {
                source::append_matches(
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
        let mut scan = SourceScan::default();
        let mut diagnostics = self.messages.errors;
        for path in self.expand_sources(sources)? {
            match path.symlink_metadata() {
                Ok(_) => scan.present.push(path),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    writeln!(
                        diagnostics,
                        "Warning: {}: {error}",
                        path.display().to_string().escape_debug()
                    )?;
                    scan.missing += 1;
                }
                Err(error) => {
                    return Err(error).with_context(|| format!("Read {}", path.display()));
                }
            }
        }
        self.add(path, &scan, only_newer)?;
        if scan.missing != 0 {
            let mut output = self.messages.output;
            writeln!(output, "Scan warnings: {}", scan.missing)?;
        }
        Ok(scan.missing != 0)
    }

    fn add(&self, path: &Path, scan: &SourceScan, only_newer: bool) -> Result<()> {
        let sources = scan.present.as_slice();
        let warnings = scan.missing != 0;
        let mut out = self.messages.output;
        self.validate_add_options()?;
        let encryption = self.encryption();
        if let Some(destination) = self.create_self_extractor(path, sources, encryption)? {
            write_save_status(&mut out, warnings, destination.display())?;
            return Ok(());
        }
        let path = self.archive_destination(path)?;
        self.validate_archive_destination(&path)?;
        if let Some(output) = self.write_update_output(&path, sources)? {
            write_save_status(&mut out, warnings, output.display())?;
            return Ok(());
        }
        self.create_or_edit(&path, scan, only_newer)
    }

    fn validate_add_options(&self) -> Result<()> {
        ensure!(
            (self.wim.is_none() && !self.write.wim_capture.enabled())
                || (self.sfx.is_none() && self.volumes.is_none()),
            "WIM metadata and image options require a single-file WIM archive"
        );
        Ok(())
    }

    fn encryption(&self) -> CreateEncryption<'_> {
        self.password
            .as_deref()
            .map_or(CreateEncryption::None, |password| {
                CreateEncryption::Password {
                    password,
                    hide_names: self.hide_names,
                }
            })
    }

    fn create_self_extractor(
        &self,
        path: &Path,
        sources: &[PathBuf],
        encryption: CreateEncryption<'_>,
    ) -> Result<Option<PathBuf>> {
        let Some(stub) = self.sfx.as_deref() else {
            return Ok(None);
        };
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
        Ok(Some(destination))
    }

    fn validate_archive_destination(&self, path: &Path) -> Result<()> {
        if let Some(format) = self.format {
            ensure!(
                Format::from_output_path(path) == Some(format),
                "Archive name does not match -t{}",
                format.extension()
            );
        }
        Ok(())
    }

    fn write_update_output(&self, path: &Path, sources: &[PathBuf]) -> Result<Option<PathBuf>> {
        let Some((policy, output)) = &self.update_output else {
            return Ok(None);
        };
        Ok(Some(cratezip::write_update_archive(
            path,
            output,
            sources,
            &self.update_scope,
            *policy,
        )?))
    }

    fn create_or_edit(&self, path: &Path, scan: &SourceScan, only_newer: bool) -> Result<()> {
        let sources = scan.present.as_slice();
        let warnings = scan.missing != 0;
        let mut out = self.messages.output;
        let encryption = self.encryption();
        let exists = path.try_exists()?;
        self.validate_creation_format(path)?;
        let write = ArchiveWriteOptions {
            wim: self.wim,
            ..self.write
        };
        if let Some(name) = &self.stdin_name {
            self.create_stdin(path, name, write)?;
        } else if let Some(bytes) = self.volumes {
            let (items, volumes) =
                cratezip::create_numbered_beside(sources, &path, bytes, encryption, self.write)?;
            write_save_status(
                &mut out,
                warnings,
                format_args!("{items} entries in {volumes} volumes"),
            )?;
            return Ok(());
        } else if exists {
            self.edit_sources(path, sources, only_newer)?;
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
    fn create_stdin(&self, path: &Path, name: &str, write: ArchiveWriteOptions) -> Result<()> {
        let name = if name.is_empty() {
            path.file_stem()
                .and_then(|name| name.to_str())
                .context("Choose a Unicode name for the archived data")?
        } else {
            name
        };
        cratezip::create_from_reader(name, io::stdin().lock(), path, self.encryption(), write)?;
        Ok(())
    }

    fn validate_creation_format(&self, path: &Path) -> Result<()> {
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
        Ok(())
    }

    fn edit_sources(&self, path: &Path, sources: &[PathBuf], only_newer: bool) -> Result<()> {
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
            self.edit(path, edit)?;
        }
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
