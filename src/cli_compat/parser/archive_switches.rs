use super::super::source;
use super::super::{ARCHIVE, EXTRACTION, WRITES};
use super::{Action, ArgumentParser, Arguments};
use anyhow::{Context, Result, ensure};
use cratezip::{Format, OverwriteMode, UpdatePolicy};
use std::path::{Path, PathBuf};

type WimSwitch = (&'static str, u8, fn(&mut Arguments, bool));

// Each metadata field has one setter, with a shared on/off suffix grammar.
const WIM_SWITCHES: &[WimSwitch] = &[
    ("-snh", WRITES, |args, enabled| {
        args.write.wim_capture.hard_links = enabled
    }),
    ("-snl", WRITES | EXTRACTION, |args, enabled| {
        args.write.wim_capture.symlinks = enabled
    }),
    ("-sns", WRITES | EXTRACTION, |args, enabled| {
        args.write.wim_capture.streams = enabled
    }),
    ("-sni", WRITES | EXTRACTION, |args, enabled| {
        args.write.wim_capture.security = enabled
    }),
    ("-mis", ARCHIVE, |args, visible| {
        args.write
            .wim
            .get_or_insert_with(Default::default)
            .show_number = visible
    }),
];

struct UpdateActions<'a> {
    actions: &'a str,
    output: Option<&'a Path>,
}

impl ArgumentParser<'_> {
    pub(super) fn parse_archive_switch(&mut self, text: &str) -> Result<bool> {
        if self.parse_wim_switch(text).is_some() {
            return Ok(true);
        }
        if self.mode.supports(EXTRACTION) {
            return Ok(self.parse_extract_switch(text));
        }
        if self.mode.supports(WRITES) {
            return self.parse_write_switch(text);
        }
        Ok(false)
    }

    fn parse_wim_switch(&mut self, text: &str) -> Option<()> {
        let prefix = text.get(..4)?;
        let (_, _, set) = WIM_SWITCHES
            .iter()
            .find(|(name, capability, _)| *name == prefix && self.mode.supports(*capability))?;
        let enabled = match (prefix, &text[4..]) {
            (_, "" | "+") | ("-mis", "=on") => true,
            (_, "-") | ("-mis", "=off") => false,
            _ => return None,
        };
        set(&mut self.parsed, enabled);
        Some(())
    }

    fn parse_extract_switch(&mut self, text: &str) -> bool {
        match text {
            "-so" => self.parsed.stdout = true,
            "--wim-full-security" => self.parsed.wim_full_security = true,
            "-aoa" => self.parsed.overwrite = Some(OverwriteMode::Replace),
            "-aos" => self.parsed.overwrite = Some(OverwriteMode::Skip),
            "-aou" => self.parsed.overwrite = Some(OverwriteMode::RenameIncoming),
            "-aot" => self.parsed.overwrite = Some(OverwriteMode::RenameExisting),
            _ => return false,
        }
        true
    }

    fn parse_write_switch(&mut self, text: &str) -> Result<bool> {
        match text {
            "-mhe=on" => self.parsed.hide_names = true,
            "-mhe=off" => self.parsed.hide_names = false,
            "-u-" => self.skip_base_update = true,
            "-ms=on" => self.parsed.write.solid = Some(true),
            "-ms=off" => self.parsed.write.solid = Some(false),
            "-sfx" => self.parsed.sfx = Some(std::env::current_exe()?.with_file_name("7z.sfx")),
            "--wim-unix-data" => self.parsed.write.wim_capture.unix_data = true,
            _ => return self.parse_write_value(text),
        }
        Ok(true)
    }

    fn parse_write_value(&mut self, text: &str) -> Result<bool> {
        // The matched prefixes are ASCII, so slicing preserves the original UTF-8 value.
        match text.as_bytes() {
            [b'-', b'u', ..] => {
                let value = &text[2..];
                let (actions, output) = value
                    .split_once('!')
                    .map_or((value, None), |(actions, output)| {
                        (actions, Some(Path::new(output)))
                    });
                self.apply_update_actions(UpdateActions { actions, output })?;
            }
            [b'-', b'm', b'x', ..] => {
                let level = &text[3..];
                let level = level.strip_prefix('=').unwrap_or(level);
                self.parsed.write.level =
                    Some(level.parse().context("Expected a compression level")?);
            }
            [b'-', b's', b'f', b'x', ..] => self.parsed.sfx = Some(PathBuf::from(&text[4..])),
            [b'-', b's', b'i', ..] => self.parsed.stdin_name = Some(text[3..].to_owned()),
            [b'-', b'v', ..] => self.parsed.volumes = Some(source::volume_size(&text[2..])?),
            [b'-', b't', ..] => {
                self.parsed.format = Some(
                    Format::WRITABLE
                        .iter()
                        .copied()
                        .find(|format| format.extension().eq_ignore_ascii_case(&text[2..]))
                        .context("Unsupported output archive type")?,
                );
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn apply_update_actions(&mut self, request: UpdateActions<'_>) -> Result<()> {
        let default =
            UpdatePolicy::new(matches!(self.mode.action, Action::Add { only_newer: true }));
        if let Some(output) = request.output {
            ensure!(
                output.file_name().is_some(),
                "Provide an update output file name"
            );
            ensure!(
                self.update_output.is_none(),
                "Choose one alternate update output"
            );
            let mut policy = default;
            if !request.actions.is_empty() {
                policy.apply(request.actions)?;
            }
            self.update_output = Some((policy, output.to_path_buf()));
        } else {
            self.update_policy
                .get_or_insert(default)
                .apply(request.actions)?;
        }
        Ok(())
    }
}
