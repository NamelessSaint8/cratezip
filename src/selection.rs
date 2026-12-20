use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Selection {
    include: Rules,
    exclude: Rules,
}

#[derive(Default)]
struct Rules {
    members: Vec<PathBuf>,
    patterns: Vec<Vec<String>>,
}

impl Rules {
    fn len(&self) -> usize {
        self.members.len() + self.patterns.len()
    }

    fn matches(&self, name: &Path, parts: &[&str]) -> bool {
        self.members
            .iter()
            .any(|member| member_matches(member, name))
            || self
                .patterns
                .iter()
                .any(|pattern| glob_matches(pattern, parts))
    }
}

impl Selection {
    pub fn add(&mut self, kind: &str, value: &str) -> Result<()> {
        ensure!(
            !value.is_empty() && value.len() <= 4096,
            "Invalid archive member selector"
        );
        ensure!(
            self.include.len() + self.exclude.len() < 128,
            "Choose at most 128 member selectors"
        );
        match kind {
            "--member" => self.include.members.push(super::safe_path(value)?),
            "--exclude-member" => self.exclude.members.push(super::safe_path(value)?),
            "--include" => self.include.patterns.push(parse_pattern(value)?),
            "--exclude" => self.exclude.patterns.push(parse_pattern(value)?),
            _ => unreachable!(),
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.include.len() + self.exclude.len() == 0
    }

    /// Check a normalized relative path against this selection.
    pub fn matches(&self, path: &Path) -> bool {
        if self.is_empty() {
            return true;
        }
        let name = slash_path(path);
        let parts: Vec<_> = name.split('/').collect();
        (self.include.len() == 0 || self.include.matches(Path::new(&name), &parts))
            && !self.exclude.matches(Path::new(&name), &parts)
    }
}

fn parse_pattern(value: &str) -> Result<Vec<String>> {
    let normalized = value.replace('\\', "/");
    let parts: Vec<_> = normalized.split('/').map(str::to_owned).collect();
    ensure!(
        parts.iter().all(|p| !["", ".", ".."].contains(&p.as_str())),
        "Use a relative archive path pattern with slash-separated segments"
    );
    Ok(parts)
}

fn member_matches(member: &Path, path: &Path) -> bool {
    path == member || (!member.as_os_str().is_empty() && path.starts_with(member))
}

pub(crate) fn slash_path(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn glob_matches(pattern: &[String], parts: &[&str]) -> bool {
    wildcard_matches(
        pattern.iter(),
        parts,
        |segment| *segment == "**",
        |segment, part| segment_matches(segment, part),
    )
}

fn segment_matches(pattern: &str, part: &str) -> bool {
    let characters: Vec<_> = part.chars().collect();
    wildcard_matches(
        pattern.chars(),
        &characters,
        |ch| *ch == '*',
        |ch, actual| *ch == '?' || ch == actual,
    )
}

// Both archive paths and individual path segments use the same wildcard recurrence.
fn wildcard_matches<P, T>(
    pattern: impl IntoIterator<Item = P>,
    items: &[T],
    many: impl Fn(&P) -> bool,
    single: impl Fn(&P, &T) -> bool,
) -> bool {
    let mut row = vec![false; items.len() + 1];
    row[0] = true;
    for token in pattern {
        if many(&token) {
            for i in 1..row.len() {
                row[i] |= row[i - 1];
            }
        } else {
            for i in (1..row.len()).rev() {
                row[i] = row[i - 1] && single(&token, &items[i - 1]);
            }
            row[0] = false;
        }
    }
    row[items.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_members_match_whole_path_components() {
        let mut selection = Selection::default();
        selection.add("--member", "one/./résumé").unwrap();
        assert!(selection.matches(Path::new("one/résumé")));
        assert!(selection.matches(Path::new("one/résumé/file.txt")));
        assert!(!selection.matches(Path::new("one/résumé.txt")));
        assert!(!selection.matches(Path::new("one/Résumé/file.txt")));

        let mut selection = Selection::default();
        selection.add("--member", ".").unwrap();
        assert!(selection.matches(Path::new("")));
        assert!(!selection.matches(Path::new("file.txt")));
    }

    #[test]
    fn wildcards_retain_segment_and_unicode_semantics() {
        let mut selection = Selection::default();
        selection.add("--include", "**/r?s*m?.txt").unwrap();
        selection.add("--exclude", "private/**").unwrap();
        assert!(selection.matches(Path::new("résumé.txt")));
        assert!(selection.matches(Path::new("one/two/résumé.txt")));
        assert!(!selection.matches(Path::new("private/résumé.txt")));
        assert!(!selection.matches(Path::new("résumé.csv")));
    }
}
