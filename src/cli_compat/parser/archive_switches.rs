use super::super::source;
use super::ArgumentParser;
use anyhow::{Context, Result, ensure};
use cratezip::{Format, OverwriteMode, UpdatePolicy};
use std::path::PathBuf;

impl ArgumentParser<'_> {
    pub(super) fn parse_extract_switch(&mut self, text: &str) -> bool {
        if !self.mode.extraction {
            return false;
        }
        match text {
            "-so" => self.parsed.stdout = true,
            "-sns" | "-sns+" => self.parsed.wim_streams = true,
            "-sns-" => self.parsed.wim_streams = false,
            "-snl" | "-snl+" => self.parsed.wim_links = true,
            "-snl-" => self.parsed.wim_links = false,
            "-sni" | "-sni+" => self.parsed.wim_security = true,
            "-sni-" => self.parsed.wim_security = false,
            "--wim-full-security" => self.parsed.wim_full_security = true,
            "-aoa" => self.parsed.overwrite = Some(OverwriteMode::Replace),
            "-aos" => self.parsed.overwrite = Some(OverwriteMode::Skip),
            "-aou" => self.parsed.overwrite = Some(OverwriteMode::RenameIncoming),
            "-aot" => self.parsed.overwrite = Some(OverwriteMode::RenameExisting),
            _ => return false,
        }
        true
    }

    pub(super) fn parse_wim_switch(&mut self, text: &str) -> bool {
        if self.mode.writes {
            match text {
                "-snh" | "-snh+" => self.parsed.write.wim_capture.hard_links = true,
                "-snh-" => self.parsed.write.wim_capture.hard_links = false,
                "-snl" | "-snl+" => self.parsed.write.wim_capture.symlinks = true,
                "-snl-" => self.parsed.write.wim_capture.symlinks = false,
                "-sns" | "-sns+" => self.parsed.write.wim_capture.streams = true,
                "-sns-" => self.parsed.write.wim_capture.streams = false,
                "-sni" | "-sni+" => self.parsed.write.wim_capture.security = true,
                "-sni-" => self.parsed.write.wim_capture.security = false,
                "--wim-unix-data" => self.parsed.write.wim_capture.unix_data = true,
                _ => return self.parse_wim_image_switch(text),
            }
            return true;
        }
        self.parse_wim_image_switch(text)
    }

    fn parse_wim_image_switch(&mut self, text: &str) -> bool {
        if !self.mode.wim_options {
            return false;
        }
        let visible = match text {
            "-mis" | "-mis+" | "-mis=on" => Some(true),
            "-mis-" | "-mis=off" => Some(false),
            _ => None,
        };
        if let Some(visible) = visible {
            self.parsed
                .wim
                .get_or_insert_with(Default::default)
                .show_number = visible;
            return true;
        }
        false
    }

    pub(super) fn parse_update_switch(&mut self, text: &str) -> Result<bool> {
        if !self.mode.writes {
            return Ok(false);
        }
        match text {
            "-mhe=on" => self.parsed.hide_names = true,
            "-mhe=off" => self.parsed.hide_names = false,
            "-u-" => self.parsed.skip_base_update = true,
            _ if text.starts_with("-u") => self.parse_update_policy(text)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn parse_update_policy(&mut self, text: &str) -> Result<()> {
        if let Some((actions, output)) = text[2..].split_once('!') {
            let output = PathBuf::from(output);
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
            self.parsed.update_output = Some((policy, output));
        } else {
            self.parsed
                .update_policy
                .get_or_insert_with(|| UpdatePolicy::new(self.mode.name == "u"))
                .apply(&text[2..])?;
        }
        Ok(())
    }

    pub(super) fn parse_write_switch(&mut self, text: &str) -> Result<bool> {
        if !self.mode.writes {
            return Ok(false);
        }
        match text {
            "-ms=on" => self.parsed.write.solid = Some(true),
            "-ms=off" => self.parsed.write.solid = Some(false),
            "-sfx" => self.parsed.sfx = Some(std::env::current_exe()?.with_file_name("7z.sfx")),
            _ => return self.parse_write_value(text),
        }
        Ok(true)
    }
    fn parse_write_value(&mut self, text: &str) -> Result<bool> {
        match text {
            _ if text.starts_with("-mx") => {
                let level = text[3..].strip_prefix('=').unwrap_or(&text[3..]);
                self.parsed.write.level =
                    Some(level.parse().context("Expected a compression level")?);
            }
            _ if text.starts_with("-sfx") => self.parsed.sfx = Some(PathBuf::from(&text[4..])),
            _ if text.starts_with("-si") => self.parsed.stdin_name = Some(text[3..].to_owned()),
            _ if text.starts_with("-v") => {
                self.parsed.volumes = Some(source::volume_size(&text[2..])?)
            }
            _ if text.starts_with("-t") => {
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
}
