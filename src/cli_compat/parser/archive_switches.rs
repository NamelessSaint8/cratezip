use super::super::source;
use super::ArgumentParser;
use anyhow::{Context, Result, ensure};
use cratezip::{Format, OverwriteMode, UpdatePolicy};
use std::path::Path;

#[derive(Clone, Copy)]
enum ExtractSwitch {
    Stdout,
    FullSecurity,
    Overwrite(OverwriteMode),
}

#[derive(Clone, Copy)]
enum WimSwitch {
    HardLinks(bool),
    Links(bool),
    Streams(bool),
    Security(bool),
    UnixData,
    ImageNumbers(bool),
}

#[derive(Clone, Copy)]
enum UpdateSwitch<'a> {
    SkipBase,
    Actions {
        actions: &'a str,
        output: Option<&'a Path>,
    },
}

#[derive(Clone, Copy)]
enum WriteSwitch<'a> {
    HideNames(bool),
    Solid(bool),
    DefaultSfx,
    Sfx(&'a Path),
    Level(&'a str),
    Stdin(&'a str),
    Volume(&'a str),
    Format(&'a str),
}

#[derive(Clone, Copy)]
enum ArchiveSwitch<'a> {
    Extract(ExtractSwitch),
    Wim(WimSwitch),
    Update(UpdateSwitch<'a>),
    Write(WriteSwitch<'a>),
}

use ArchiveSwitch::{Extract, Update, Wim, Write};
use ExtractSwitch::{FullSecurity, Overwrite, Stdout};
use UpdateSwitch::SkipBase;
use WimSwitch::{HardLinks, ImageNumbers, Links, Security, Streams, UnixData};
use WriteSwitch::{DefaultSfx, HideNames, Solid};

// Exact spellings must take precedence over switches with a value suffix.
const FIXED_SWITCHES: &[(&[&str], ArchiveSwitch<'static>)] = &[
    (&["-so"], Extract(Stdout)),
    (&["--wim-full-security"], Extract(FullSecurity)),
    (&["-aoa"], Extract(Overwrite(OverwriteMode::Replace))),
    (&["-aos"], Extract(Overwrite(OverwriteMode::Skip))),
    (&["-aou"], Extract(Overwrite(OverwriteMode::RenameIncoming))),
    (&["-aot"], Extract(Overwrite(OverwriteMode::RenameExisting))),
    (&["-snh", "-snh+"], Wim(HardLinks(true))),
    (&["-snh-"], Wim(HardLinks(false))),
    (&["-snl", "-snl+"], Wim(Links(true))),
    (&["-snl-"], Wim(Links(false))),
    (&["-sns", "-sns+"], Wim(Streams(true))),
    (&["-sns-"], Wim(Streams(false))),
    (&["-sni", "-sni+"], Wim(Security(true))),
    (&["-sni-"], Wim(Security(false))),
    (&["--wim-unix-data"], Wim(UnixData)),
    (&["-mis", "-mis+", "-mis=on"], Wim(ImageNumbers(true))),
    (&["-mis-", "-mis=off"], Wim(ImageNumbers(false))),
    (&["-mhe=on"], Write(HideNames(true))),
    (&["-mhe=off"], Write(HideNames(false))),
    (&["-u-"], Update(SkipBase)),
    (&["-ms=on"], Write(Solid(true))),
    (&["-ms=off"], Write(Solid(false))),
    (&["-sfx"], Write(DefaultSfx)),
];

impl<'a> ArchiveSwitch<'a> {
    fn parse(text: &'a str) -> Option<Self> {
        if let Some((_, switch)) = FIXED_SWITCHES
            .iter()
            .find(|(names, _)| names.contains(&text))
        {
            return Some(*switch);
        }
        // Each matched prefix consists entirely of ASCII and ends at a UTF-8 boundary.
        Some(match text.as_bytes() {
            [b'-', b'u', ..] => {
                let value = &text[2..];
                let (actions, output) = value
                    .split_once('!')
                    .map_or((value, None), |(actions, output)| {
                        (actions, Some(Path::new(output)))
                    });
                Update(UpdateSwitch::Actions { actions, output })
            }
            [b'-', b'm', b'x', ..] => Write(WriteSwitch::Level(&text[3..])),
            [b'-', b's', b'f', b'x', ..] => Write(WriteSwitch::Sfx(Path::new(&text[4..]))),
            [b'-', b's', b'i', ..] => Write(WriteSwitch::Stdin(&text[3..])),
            [b'-', b'v', ..] => Write(WriteSwitch::Volume(&text[2..])),
            [b'-', b't', ..] => Write(WriteSwitch::Format(&text[2..])),
            _ => return None,
        })
    }
}

impl ArgumentParser<'_> {
    pub(super) fn parse_archive_switch(&mut self, text: &str) -> Result<bool> {
        match ArchiveSwitch::parse(text) {
            Some(Extract(switch)) if self.mode.extraction => match switch {
                ExtractSwitch::Stdout => self.parsed.stdout = true,
                ExtractSwitch::FullSecurity => self.parsed.wim_full_security = true,
                ExtractSwitch::Overwrite(mode) => self.parsed.overwrite = Some(mode),
            },
            Some(Wim(switch)) => return Ok(self.apply_wim_switch(switch)),
            Some(Update(switch)) if self.mode.writes => self.apply_update_switch(switch)?,
            Some(Write(switch)) if self.mode.writes => self.apply_write_switch(switch)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn apply_wim_switch(&mut self, switch: WimSwitch) -> bool {
        let capture = &mut self.parsed.write.wim_capture;
        match (switch, self.mode.writes, self.mode.extraction) {
            (WimSwitch::HardLinks(enabled), true, _) => capture.hard_links = enabled,
            (WimSwitch::Links(enabled), true, _) => capture.symlinks = enabled,
            (WimSwitch::Streams(enabled), true, _) => capture.streams = enabled,
            (WimSwitch::Security(enabled), true, _) => capture.security = enabled,
            (WimSwitch::UnixData, true, _) => capture.unix_data = true,
            (WimSwitch::Links(enabled), _, true) => self.parsed.wim_links = enabled,
            (WimSwitch::Streams(enabled), _, true) => self.parsed.wim_streams = enabled,
            (WimSwitch::Security(enabled), _, true) => self.parsed.wim_security = enabled,
            (WimSwitch::ImageNumbers(visible), _, _) if self.mode.wim_options => {
                self.parsed
                    .wim
                    .get_or_insert_with(Default::default)
                    .show_number = visible;
            }
            _ => return false,
        }
        true
    }

    fn apply_update_switch(&mut self, switch: UpdateSwitch<'_>) -> Result<()> {
        match switch {
            UpdateSwitch::SkipBase => self.parsed.skip_base_update = true,
            UpdateSwitch::Actions {
                actions,
                output: Some(output),
            } => {
                ensure!(
                    output.file_name().is_some(),
                    "Provide an update output file name"
                );
                ensure!(
                    self.parsed.update_output.is_none(),
                    "Choose one alternate update output"
                );
                let mut policy = UpdatePolicy::new(self.mode.name == "u");
                if !actions.is_empty() {
                    policy.apply(actions)?;
                }
                self.parsed.update_output = Some((policy, output.to_path_buf()));
            }
            UpdateSwitch::Actions {
                actions,
                output: None,
            } => self
                .parsed
                .update_policy
                .get_or_insert_with(|| UpdatePolicy::new(self.mode.name == "u"))
                .apply(actions)?,
        }
        Ok(())
    }

    fn apply_write_switch(&mut self, switch: WriteSwitch<'_>) -> Result<()> {
        match switch {
            WriteSwitch::HideNames(enabled) => self.parsed.hide_names = enabled,
            WriteSwitch::Solid(enabled) => self.parsed.write.solid = Some(enabled),
            WriteSwitch::DefaultSfx => {
                self.parsed.sfx = Some(std::env::current_exe()?.with_file_name("7z.sfx"))
            }
            WriteSwitch::Sfx(path) => self.parsed.sfx = Some(path.to_path_buf()),
            WriteSwitch::Level(level) => {
                let level = level.strip_prefix('=').unwrap_or(level);
                self.parsed.write.level =
                    Some(level.parse().context("Expected a compression level")?);
            }
            WriteSwitch::Stdin(name) => self.parsed.stdin_name = Some(name.to_owned()),
            WriteSwitch::Volume(size) => self.parsed.volumes = Some(source::volume_size(size)?),
            WriteSwitch::Format(extension) => {
                self.parsed.format = Some(
                    Format::WRITABLE
                        .iter()
                        .copied()
                        .find(|format| format.extension().eq_ignore_ascii_case(extension))
                        .context("Unsupported output archive type")?,
                );
            }
        }
        Ok(())
    }
}
