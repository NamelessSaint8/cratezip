use anyhow::{Result, ensure};
use std::path::Path;

#[derive(Default)]
pub struct Selection {
    members: Vec<String>,
    include: Vec<Vec<String>>,
    exclude: Vec<Vec<String>>,
    exclude_members: Vec<String>,
}

impl Selection {
    pub fn add(&mut self, kind: &str, value: &str) -> Result<()> {
        ensure!(
            !value.is_empty() && value.len() <= 4096,
            "Invalid archive member selector"
        );
        ensure!(
            self.members.len()
                + self.include.len()
                + self.exclude.len()
                + self.exclude_members.len()
                < 128,
            "Choose at most 128 member selectors"
        );
        match kind {
            "--member" => self.members.push(slash_path(&super::safe_path(value)?)),
            "--exclude-member" => self
                .exclude_members
                .push(slash_path(&super::safe_path(value)?)),
            "--include" | "--exclude" => {
                let normalized = value.replace('\\', "/");
                let parts: Vec<_> = normalized.split('/').map(str::to_owned).collect();
                ensure!(
                    parts.iter().all(|p| !p.is_empty() && p != "." && p != ".."),
                    "Use a relative archive path pattern with slash-separated segments"
                );
                if kind == "--include" {
                    self.include.push(parts);
                } else {
                    self.exclude.push(parts);
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
            && self.include.is_empty()
            && self.exclude.is_empty()
            && self.exclude_members.is_empty()
    }

    /// Check a normalized relative path against this selection.
    pub fn matches(&self, path: &Path) -> bool {
        if self.is_empty() {
            return true;
        }
        let name = slash_path(path);
        let parts: Vec<_> = name.split('/').collect();
        let included = (self.members.is_empty() && self.include.is_empty())
            || self
                .members
                .iter()
                .any(|member| member_matches(member, &name))
            || self
                .include
                .iter()
                .any(|pattern| glob_matches(pattern, &parts));
        included
            && !self
                .exclude_members
                .iter()
                .any(|member| member_matches(member, &name))
            && !self
                .exclude
                .iter()
                .any(|pattern| glob_matches(pattern, &parts))
    }
}

fn member_matches(member: &str, path: &str) -> bool {
    path == member
        || path
            .strip_prefix(member)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub(crate) fn slash_path(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn glob_matches(pattern: &[String], parts: &[&str]) -> bool {
    let mut row = vec![false; parts.len() + 1];
    row[0] = true;
    for segment in pattern {
        if segment == "**" {
            for i in 1..row.len() {
                row[i] |= row[i - 1];
            }
        } else {
            for i in (1..row.len()).rev() {
                row[i] = row[i - 1] && segment_matches(segment, parts[i - 1]);
            }
            row[0] = false;
        }
    }
    row[parts.len()]
}

fn segment_matches(pattern: &str, part: &str) -> bool {
    let characters: Vec<_> = part.chars().collect();
    let mut possible = vec![false; characters.len() + 1];
    possible[0] = true;
    for ch in pattern.chars() {
        if ch == '*' {
            for i in 1..possible.len() {
                possible[i] |= possible[i - 1];
            }
        } else {
            for i in (1..possible.len()).rev() {
                possible[i] = possible[i - 1] && (ch == '?' || ch == characters[i - 1]);
            }
            possible[0] = false;
        }
    }
    possible[characters.len()]
}
