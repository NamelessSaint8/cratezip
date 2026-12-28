use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Selection {
    include: Rules,
    exclude: Rules,
    count: usize,
}

#[derive(Default)]
struct Rules {
    members: BTreeMap<PathBuf, MemberScope>,
    patterns: Vec<Vec<String>>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MemberScope {
    #[cfg(feature = "desktop")]
    Exact,
    Recursive,
}

impl Rules {
    fn is_empty(&self) -> bool {
        self.members.is_empty() && self.patterns.is_empty()
    }

    fn matches<'a>(&self, name: &'a str, parts: &mut Option<Vec<&'a str>>) -> bool {
        self.contains_member(Path::new(name))
            || self.patterns.iter().any(|pattern| {
                let parts = parts.get_or_insert_with(|| name.split('/').collect());
                glob_matches(pattern, parts)
            })
    }

    fn contains_member(&self, path: &Path) -> bool {
        !self.members.is_empty()
            && (self.members.contains_key(path)
                || path
                    .ancestors()
                    .skip(1)
                    .take_while(|parent| !parent.as_os_str().is_empty())
                    .any(|parent| self.members.get(parent) == Some(&MemberScope::Recursive)))
    }
}

impl Selection {
    #[cfg(feature = "desktop")]
    pub(crate) fn from_members<'a>(
        selections: impl IntoIterator<Item = (&'a str, MemberScope)>,
    ) -> Result<Self> {
        let mut members = BTreeMap::new();
        for (name, scope) in selections {
            validate_selector(name)?;
            members
                .entry(super::safe_path(name)?)
                .and_modify(|existing| *existing = scope.max(*existing))
                .or_insert(scope);
        }
        Ok(Self {
            count: members.len(),
            include: Rules {
                members,
                ..Default::default()
            },
            ..Default::default()
        })
    }

    pub fn add(&mut self, kind: &str, value: &str) -> Result<()> {
        validate_selector(value)?;
        ensure!(self.count < 128, "Choose at most 128 member selectors");
        match kind {
            "--member" => {
                self.include
                    .members
                    .insert(super::safe_path(value)?, MemberScope::Recursive);
            }
            "--exclude-member" => {
                self.exclude
                    .members
                    .insert(super::safe_path(value)?, MemberScope::Recursive);
            }
            "--include" => self.include.patterns.push(parse_pattern(value)?),
            "--exclude" => self.exclude.patterns.push(parse_pattern(value)?),
            _ => unreachable!(),
        }
        self.count += 1;
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Check a normalized relative path against this selection.
    pub fn matches(&self, path: &Path) -> bool {
        if self.is_empty() {
            return true;
        }
        let name = slash_path(path);
        let mut parts = None;
        (self.include.is_empty() || self.include.matches(&name, &mut parts))
            && !self.exclude.matches(&name, &mut parts)
    }
}

fn validate_selector(value: &str) -> Result<()> {
    ensure!(
        !value.is_empty() && value.len() <= 4096,
        "Invalid archive member selector"
    );
    Ok(())
}

fn parse_pattern(value: &str) -> Result<Vec<String>> {
    let parts: Vec<_> = value.split(['/', '\\']).map(str::to_owned).collect();
    ensure!(
        parts.iter().all(|p| !["", ".", ".."].contains(&p.as_str())),
        "Use a relative archive path pattern with slash-separated segments"
    );
    Ok(parts)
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

    #[cfg(feature = "desktop")]
    #[test]
    fn individually_selected_folders_include_descendants() {
        let selection = Selection::from_members([
            ("exact/", MemberScope::Exact),
            ("exact/keep.txt", MemberScope::Exact),
            ("recursive", MemberScope::Recursive),
            ("recursive/", MemberScope::Exact),
        ])
        .unwrap();
        assert!(selection.matches(Path::new("exact")));
        assert!(selection.matches(Path::new("exact/keep.txt")));
        assert!(!selection.matches(Path::new("exact/skip.txt")));
        assert!(selection.matches(Path::new("recursive/child.txt")));
    }

    #[test]
    fn duplicate_cli_selectors_count_toward_the_limit() {
        let mut selection = Selection::default();
        for _ in 0..128 {
            selection.add("--member", "file.txt").unwrap();
        }
        assert_eq!(
            selection
                .add("--member", "another.txt")
                .unwrap_err()
                .to_string(),
            "Choose at most 128 member selectors"
        );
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

    #[test]
    fn literal_and_pattern_rules_share_normalized_selections() {
        let mut selection = Selection::default();
        selection.add("--member", "folder\\exact").unwrap();
        selection.add("--include", "**\\*.txt").unwrap();
        selection.add("--exclude-member", "folder/blocked").unwrap();
        selection.add("--exclude", "**\\secret*.txt").unwrap();
        for (name, expected) in [
            ("folder/exact", true),
            ("folder/exact/child.bin", true),
            ("folder/exact/secret.txt", false),
            ("another/résumé.txt", true),
            ("folder/blocked/résumé.txt", false),
            ("another/résumé.bin", false),
        ] {
            assert_eq!(selection.matches(Path::new(name)), expected, "{name}");
        }
        assert!(selection.add("--include", "one\\\\two").is_err());
        assert!(selection.add("--exclude", "one\\..\\two").is_err());
    }
}
