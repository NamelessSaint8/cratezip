use super::super::{cli_hash, member_filter};
use super::Charset;
use super::{ArgumentParser, MessageStream, Recursion};
use anyhow::{Context, Result, bail, ensure};
use std::num::NonZeroUsize;

impl ArgumentParser<'_> {
    pub(super) fn parse_switch(&mut self, text: &str) -> Result<()> {
        let parsers = [
            Self::parse_archive_switch,
            Self::parse_selection_switch,
            Self::parse_message_switch,
            Self::parse_value_switch,
        ];
        for parse in parsers {
            if parse(self, text)? {
                return Ok(());
            }
        }
        bail!("Unsupported switch for {:?}", self.mode.name)
    }

    fn parse_selection_switch(&mut self, text: &str) -> Result<bool> {
        if self.mode.listfiles {
            match text {
                "-spd" => self.parsed.matching.literal = true,
                "-r" => self.parsed.matching.recursion = Recursion::All,
                "-r0" => self.parsed.matching.recursion = Recursion::Wildcards,
                "-r-" => self.parsed.matching.recursion = Recursion::None,
                _ if text
                    .get(..4)
                    .is_some_and(|part| part.eq_ignore_ascii_case("-scs")) =>
                {
                    self.charset = Charset::parse(&text[4..])?;
                }
                _ if self.mode.member_selection
                    && let Some(filter) = member_filter(text) =>
                {
                    self.filters.push(filter);
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn parse_message_switch(&mut self, text: &str) -> Result<bool> {
        match (text.as_bytes(), self.mode.name) {
            (b"-slt", "l") => self.parsed.technical = true,
            (b"-ba", "l") => self.parsed.quiet_banner = true,
            (b"-bd", _) => self.quiet_progress = true,
            (b"-y", _) => {}
            ([b'-', b'b', b's', ..], _) => self.set_message_stream(text)?,
            ([b'-', b'b', b'b', ..], _) if self.mode.log => {
                self.parsed.log_level = text[3..]
                    .parse()
                    .context("Expected log level 0 through 3")?;
                ensure!(self.parsed.log_level <= 3, "Choose log level 0 through 3");
            }
            (b"--password-stdin", _) if self.mode.password => {
                self.password_stdin = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn set_message_stream(&mut self, text: &str) -> Result<()> {
        let stream = match text.as_bytes().get(4..) {
            Some(b"0") => MessageStream::Off,
            Some(b"1") => MessageStream::Stdout,
            Some(b"2") => MessageStream::Stderr,
            _ => bail!("Choose message stream 0, 1 or 2"),
        };
        match text.as_bytes()[3] {
            b'o' => {
                self.output_explicit = true;
                self.messages.output = stream;
            }
            b'e' => self.messages.errors = stream,
            b'p' => self.messages.progress = stream,
            _ => bail!("Use -bso, -bse or -bsp to select a message channel"),
        }
        Ok(())
    }

    fn parse_value_switch(&mut self, text: &str) -> Result<bool> {
        // Matching the complete ASCII prefixes keeps the original UTF-8 suffix intact.
        match text.as_bytes() {
            [b'-', b'o', _, ..] if self.mode.extraction => {
                self.parsed.destination = Some((&text[2..]).into());
            }
            [b'-', b'p', _, ..] if self.mode.password => {
                let password = &text.as_bytes()[2..];
                ensure!(password.len() <= 4096, "Password exceeds 4096 bytes");
                self.parsed.password = Some(password.to_vec());
            }
            [b'-', b'm', b'i', b'm', b'=', ..] if self.mode.archive => {
                let number: u32 = text[5..].parse().context("Expected a WIM image number")?;
                self.parsed.wim.get_or_insert_with(Default::default).number =
                    NonZeroUsize::new(number as usize);
            }
            [b'-', b's', b'c', b'r', b'c', ..] if self.mode.name == "h" => {
                self.parsed.method = Some(cli_hash::Methods::parse(&text[5..])?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
