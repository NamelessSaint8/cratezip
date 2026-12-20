use super::super::{cli_listfile::Charset, read_password};
use super::{
    ARCHIVE, Action, Arguments, Command, LISTFILES, MEMBER_SELECTION, MessageRoutes, MessageStream,
    Operand, PathMatching, Recursion, UpdateIntent,
};
mod archive_switches;
mod switches;
use anyhow::{Result, bail, ensure};
use cratezip::{Selection, UpdatePolicy};

use std::{ffi::OsString, path::PathBuf};

pub(super) struct ArgumentParser<'a> {
    mode: Command,
    parsed: Arguments,
    messages: &'a mut MessageRoutes,
    charset: Charset,
    operands: Vec<Operand>,
    filters: Vec<(bool, Option<Recursion>, Operand)>,
    switches: bool,
    password_stdin: bool,
    output_explicit: bool,
    quiet_progress: bool,
    update_policy: Option<UpdatePolicy>,
    update_output: Option<(UpdatePolicy, PathBuf)>,
    skip_base_update: bool,
}

impl<'a> ArgumentParser<'a> {
    pub(super) fn new(command: Command, messages: &'a mut MessageRoutes) -> Self {
        Self {
            mode: command,
            parsed: Arguments::default(),
            messages,
            charset: Charset::default(),
            operands: Vec::new(),
            filters: Vec::new(),
            switches: true,
            password_stdin: false,
            output_explicit: false,
            quiet_progress: false,
            update_policy: None,
            update_output: None,
            skip_base_update: false,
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
        let list_path = (self.switches && self.mode.supports(LISTFILES))
            .then(|| arg.to_str().and_then(|arg| arg.strip_prefix('@')))
            .flatten();
        match list_path {
            Some(path) => self.operands.push(Operand::Listfile(path.into())),
            None if self.mode.supports(ARCHIVE) && self.parsed.paths.is_empty() => {
                self.parsed.paths.push(arg.into());
            }
            None => self.operands.push(Operand::Path(arg.into())),
        }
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
        ensure!(
            !self.mode.supports(ARCHIVE) || !self.parsed.paths.is_empty(),
            "Provide an archive name"
        );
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
                PathMatching {
                    recursion: recursive.unwrap_or(self.parsed.matching.recursion),
                    ..self.parsed.matching
                }
                .add_filter(&mut self.parsed.selection, &name, exclude)?;
                includes += usize::from(!exclude);
            }
        }
        Ok(includes)
    }

    fn validate_arguments(&mut self, includes: usize) -> Result<()> {
        let count = self.parsed.paths.len();
        let additional = match self.mode.action {
            Action::Delete => usize::from(includes > 0),
            Action::Add { .. } => usize::from(self.parsed.stdin_name.is_some()),
            _ => 0,
        };
        let valid =
            (self.mode.min_operands..=self.mode.max_operands).contains(&(count + additional));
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

    fn validate_update_options(&mut self) -> Result<()> {
        let (policy, output) = match (
            self.skip_base_update,
            self.update_policy,
            self.update_output.take(),
        ) {
            (false, None, None) => return Ok(()),
            (false, Some(policy), None) => (policy, None),
            (true, None, Some((policy, output))) => {
                ensure!(
                    self.uses_default_alternate_settings(),
                    "Alternate update outputs use default ZIP or 7z settings"
                );
                (policy, Some(output))
            }
            _ => bail!("Use -u- with one -uACTION!OUTPUT switch to preserve the base archive"),
        };
        ensure!(
            self.parsed.stdin_name.is_none()
                && self.parsed.sfx.is_none()
                && self.parsed.volumes.is_none(),
            "Custom update actions require a single-file ZIP or 7z archive and disk inputs"
        );
        self.parsed.update = Some(UpdateIntent {
            policy,
            output,
            scope: Selection::default(),
        });
        Ok(())
    }

    fn uses_default_alternate_settings(&self) -> bool {
        !self.password_stdin
            && !self.parsed.hide_names
            && !self.parsed.has_write_overrides()
            && !self.parsed.has_wim_options()
    }

    fn configure_update_scope(&mut self) -> Result<()> {
        let Some(update) = &mut self.parsed.update else {
            return Ok(());
        };
        if !update.policy.needs_scope() {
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
            self.parsed
                .matching
                .add_filter(&mut update.scope, &relative, false)?;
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
        if !self.mode.supports(MEMBER_SELECTION) {
            return Ok(());
        }
        for path in &self.parsed.paths[1..] {
            self.parsed
                .matching
                .add_filter(&mut self.parsed.selection, path, false)?;
        }
        Ok(())
    }
}
