use super::super::{cli_listfile::Charset, read_password};
use super::{Arguments, MessageRoutes, MessageStream, Operand, Recursion, add_member_filter};
mod archive_switches;
mod switches;
use anyhow::{Context, Result, bail, ensure};

use std::{ffi::OsString, path::PathBuf};

#[derive(Clone, Copy)]
struct CommandMode<'a> {
    name: &'a str,
    extraction: bool,
    writes: bool,
    wim_options: bool,
    member_selection: bool,
    listfiles: bool,
    password: bool,
    log: bool,
}

impl<'a> CommandMode<'a> {
    fn new(name: &'a str) -> Self {
        let reads = matches!(name, "e" | "l" | "t" | "x");
        let extraction = matches!(name, "e" | "x");
        let writes = matches!(name, "a" | "u");
        let member_selection = reads || name == "d";
        Self {
            name,
            extraction,
            writes,
            wim_options: reads || writes || matches!(name, "d" | "rn"),
            listfiles: member_selection || writes || name == "h",
            password: reads || writes,
            log: extraction || name == "t",
            member_selection,
        }
    }

    fn needs_archive(self) -> bool {
        !matches!(self.name, "b" | "h" | "i")
    }
}

pub(super) struct ArgumentParser<'a> {
    mode: CommandMode<'a>,
    parsed: Arguments,
    messages: &'a mut MessageRoutes,
    charset: Charset,
    operands: Vec<Operand>,
    filters: Vec<(bool, Option<Recursion>, Operand)>,
    switches: bool,
    password_stdin: bool,
    output_explicit: bool,
    quiet_progress: bool,
}

impl<'a> ArgumentParser<'a> {
    pub(super) fn new(command: &'a str, messages: &'a mut MessageRoutes) -> Self {
        Self {
            mode: CommandMode::new(command),
            parsed: Arguments::default(),
            messages,
            charset: Charset::default(),
            operands: Vec::new(),
            filters: Vec::new(),
            switches: true,
            password_stdin: false,
            output_explicit: false,
            quiet_progress: false,
        }
    }

    pub(super) fn push(&mut self, arg: OsString) -> Result<()> {
        if self.switches
            && let Some(text) = arg.to_str().filter(|text| text.starts_with('-'))
        {
            if text == "--" {
                self.switches = false;
            } else {
                self.parse_switch(text)?;
            }
        } else {
            self.push_operand(arg);
        }
        Ok(())
    }

    fn push_operand(&mut self, arg: OsString) {
        let list_path = (self.switches && self.mode.listfiles)
            .then(|| arg.to_str().and_then(|arg| arg.strip_prefix('@')))
            .flatten();
        self.operands.push(match list_path {
            Some(path) => Operand::Listfile(path.into()),
            None => Operand::Path(arg.into()),
        });
    }

    pub(super) fn finish(mut self) -> Result<Arguments> {
        self.assign_operands()?;
        let includes = self.add_filters()?;
        self.validate_arguments(includes)?;
        self.configure_update_scope()?;
        self.read_password()?;
        self.configure_output()?;
        self.add_positional_selection()?;
        Ok(self.parsed)
    }

    fn assign_operands(&mut self) -> Result<()> {
        if self.mode.needs_archive() {
            let index = self
                .operands
                .iter()
                .position(|arg| matches!(arg, Operand::Path(_)))
                .context("Provide an archive name")?;
            let Operand::Path(archive) = self.operands.remove(index) else {
                unreachable!("the index refers to a path")
            };
            self.parsed.paths.push(archive);
        }
        for operand in self.operands.drain(..) {
            let paths = operand.paths(self.charset)?;
            ensure!(
                !paths.is_empty(),
                "A positional listfile must contain a path"
            );
            self.parsed.paths.extend(paths);
            ensure!(
                self.parsed.paths.len() <= 32_768,
                "Too many command operands"
            );
        }
        Ok(())
    }

    fn add_filters(&mut self) -> Result<usize> {
        let mut includes = 0;
        for (exclude, recursive, operand) in self.filters.drain(..) {
            let paths = operand.paths(self.charset)?;
            ensure!(
                exclude || !paths.is_empty(),
                "An include listfile must contain a path"
            );
            for name in paths {
                add_member_filter(
                    &mut self.parsed.selection,
                    &name,
                    self.parsed.literal,
                    recursive.unwrap_or(self.parsed.recursion),
                    exclude,
                )?;
                includes += usize::from(!exclude);
            }
        }
        Ok(includes)
    }

    fn validate_arguments(&self, includes: usize) -> Result<()> {
        let count = self.parsed.paths.len();
        let valid = match self.mode.name {
            "i" => count == 0,
            "b" => count <= 1,
            "d" => count >= 2 || includes > 0,
            "rn" => count == 3,
            "a" | "u" => count >= 2 || self.parsed.stdin_name.is_some(),
            _ => count >= 1,
        };
        ensure!(
            valid,
            "Invalid number of arguments for {:?}",
            self.mode.name
        );
        self.validate_stdin(count)?;
        self.validate_update_options()?;
        ensure!(
            !(self.parsed.volumes.is_some() && self.parsed.sfx.is_some()),
            "Choose numbered volumes or a self-extractor"
        );
        Ok(())
    }

    fn validate_stdin(&self, count: usize) -> Result<()> {
        if self.parsed.stdin_name.is_some() {
            ensure!(
                count == 1
                    && !self.password_stdin
                    && self.parsed.volumes.is_none()
                    && self.parsed.sfx.is_none(),
                "-si accepts one archive destination and reads stdin as the only file"
            );
        }
        Ok(())
    }

    fn validate_update_options(&self) -> Result<()> {
        if self.uses_alternate_update() {
            self.validate_alternate_update()?;
        }
        if self.has_update_actions() {
            self.validate_update_inputs()?;
        }
        Ok(())
    }

    fn uses_alternate_update(&self) -> bool {
        self.parsed.skip_base_update || self.parsed.update_output.is_some()
    }

    fn has_update_actions(&self) -> bool {
        self.parsed.update_policy.is_some() || self.parsed.update_output.is_some()
    }

    fn validate_alternate_update(&self) -> Result<()> {
        ensure!(
            self.has_complete_alternate_update(),
            "Use -u- with one -uACTION!OUTPUT switch to preserve the base archive"
        );
        ensure!(
            self.uses_default_alternate_settings(),
            "Alternate update outputs use default ZIP or 7z settings"
        );
        Ok(())
    }

    fn has_complete_alternate_update(&self) -> bool {
        self.parsed.skip_base_update
            && self.parsed.update_output.is_some()
            && self.parsed.update_policy.is_none()
    }

    fn uses_default_alternate_settings(&self) -> bool {
        !self.password_stdin
            && self.parsed.password.is_none()
            && !self.parsed.hide_names
            && self.parsed.write.level.is_none()
            && self.parsed.write.solid.is_none()
            && self.parsed.wim.is_none()
            && !self.parsed.write.wim_capture.enabled()
    }

    fn validate_update_inputs(&self) -> Result<()> {
        ensure!(
            self.parsed.stdin_name.is_none()
                && self.parsed.sfx.is_none()
                && self.parsed.volumes.is_none(),
            "Custom update actions require a single-file ZIP or 7z archive and disk inputs"
        );
        Ok(())
    }

    fn configure_update_scope(&mut self) -> Result<()> {
        let Some(policy) = self.parsed.update_policy.or(self
            .parsed
            .update_output
            .as_ref()
            .map(|(policy, _)| *policy))
        else {
            return Ok(());
        };
        if !policy.needs_scope() {
            return Ok(());
        }
        for source in &self.parsed.paths[1..] {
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
                &mut self.parsed.update_scope,
                &relative,
                self.parsed.literal,
                self.parsed.recursion,
                false,
            )?;
        }
        Ok(())
    }

    fn read_password(&mut self) -> Result<()> {
        if self.password_stdin {
            ensure!(self.parsed.password.is_none(), "Choose one password source");
            self.parsed.password = Some(read_password()?);
        }
        ensure!(
            !self.parsed.hide_names || self.parsed.password.is_some(),
            "-mhe=on requires a password"
        );
        Ok(())
    }

    fn configure_output(&mut self) -> Result<()> {
        ensure!(
            !(self.parsed.stdout && self.parsed.destination.is_some()),
            "-so and -o choose different output destinations"
        );
        if self.parsed.stdout {
            if !self.output_explicit {
                self.messages.output = MessageStream::Off;
            }
            if self.messages.errors == MessageStream::Stdout {
                self.messages.errors = MessageStream::Stderr;
                bail!("-so cannot share stdout with error messages");
            }
            ensure!(
                self.messages.output != MessageStream::Stdout
                    && self.messages.progress != MessageStream::Stdout,
                "-so cannot share stdout with status or progress messages"
            );
        }
        if self.quiet_progress {
            self.messages.progress = MessageStream::Off;
        }
        self.parsed.messages = *self.messages;
        Ok(())
    }

    fn add_positional_selection(&mut self) -> Result<()> {
        if !self.mode.member_selection {
            return Ok(());
        }
        for path in &self.parsed.paths[1..] {
            add_member_filter(
                &mut self.parsed.selection,
                path,
                self.parsed.literal,
                self.parsed.recursion,
                false,
            )?;
        }
        Ok(())
    }
}
