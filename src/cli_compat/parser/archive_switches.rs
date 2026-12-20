use super::super::source;
use super::ArgumentParser;
use anyhow::{Context, Result, ensure};
use cratezip::{Format, OverwriteMode, UpdatePolicy};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
enum WimSwitch {
    HardLinks(bool),
    Links(bool),
    Streams(bool),
    Security(bool),
    ImageNumbers(bool),
}

use WimSwitch::{HardLinks, ImageNumbers, Links, Security, Streams};

// The same metadata switch spellings apply to capture and restoration.
const WIM_SWITCHES: &[(&[&str], WimSwitch)] = &[
    (&["-snh", "-snh+"], HardLinks(true)),
    (&["-snh-"], HardLinks(false)),
    (&["-snl", "-snl+"], Links(true)),
    (&["-snl-"], Links(false)),
    (&["-sns", "-sns+"], Streams(true)),
    (&["-sns-"], Streams(false)),
    (&["-sni", "-sni+"], Security(true)),
    (&["-sni-"], Security(false)),
    (&["-mis", "-mis+", "-mis=on"], ImageNumbers(true)),
    (&["-mis-", "-mis=off"], ImageNumbers(false)),
];

struct UpdateActions<'a> {
    actions: &'a str,
    output: Option<&'a Path>,
}

impl ArgumentParser<'_> {
    pub(super) fn parse_archive_switch(&mut self, text: &str) -> Result<bool> {
        if let Some((_, switch)) = WIM_SWITCHES.iter().find(|(names, _)| names.contains(&text)) {
            return Ok(self.apply_wim_switch(*switch));
        }
        if self.mode.extraction {
            return Ok(self.parse_extract_switch(text));
        }
        if self.mode.writes {
            return self.parse_write_switch(text);
        }
        Ok(false)
    }

    fn apply_wim_switch(&mut self, switch: WimSwitch) -> bool {
        let capture = &mut self.parsed.write.wim_capture;
        match (switch, self.mode.writes, self.mode.extraction) {
            (HardLinks(enabled), true, _) => capture.hard_links = enabled,
            (Links(enabled), true, _) => capture.symlinks = enabled,
            (Streams(enabled), true, _) => capture.streams = enabled,
            (Security(enabled), true, _) => capture.security = enabled,
            (Links(enabled), _, true) => self.parsed.wim_links = enabled,
            (Streams(enabled), _, true) => self.parsed.wim_streams = enabled,
            (Security(enabled), _, true) => self.parsed.wim_security = enabled,
            (ImageNumbers(visible), _, _) if self.mode.wim_options => {
                self.parsed
                    .wim
                    .get_or_insert_with(Default::default)
                    .show_number = visible;
            }
            _ => return false,
        }
        true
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
            "-u-" => self.parsed.skip_base_update = true,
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
        if let Some(output) = request.output {
            ensure!(
                output.file_name().is_some(),
                "Provide an update output file name"
            );
            ensure!(
                self.parsed.update_output.is_none(),
                "Choose one alternate update output"
            );
            let mut policy = UpdatePolicy::new(self.mode.name == "u");
            if !request.actions.is_empty() {
                policy.apply(request.actions)?;
            }
            self.parsed.update_output = Some((policy, output.to_path_buf()));
        } else {
            self.parsed
                .update_policy
                .get_or_insert_with(|| UpdatePolicy::new(self.mode.name == "u"))
                .apply(request.actions)?;
        }
        Ok(())
    }
}
