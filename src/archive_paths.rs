use anyhow::{Result, ensure};
#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::{
    collections::BTreeMap,
    fs::Metadata,
    io,
    path::{Path, PathBuf},
};

pub(crate) fn existing_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn safe_path(name: &str) -> Result<PathBuf> {
    let mut path = PathBuf::new();
    visit_path(name, |component| path.push(component))?;
    Ok(path)
}

pub(crate) fn validate_path(name: &str) -> Result<()> {
    visit_path(name, |_| {})
}

fn visit_path(name: &str, mut visit: impl FnMut(&str)) -> Result<()> {
    ensure!(
        !name.is_empty() && !name.starts_with(['/', '\\']),
        "Unsafe archive path: {name:?}"
    );
    for component in name
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
    {
        ensure!(
            component != ".." && !component.contains([':', '\0']),
            "Unsafe archive path: {name:?}"
        );
        #[cfg(windows)]
        validate_windows_component(component, name)?;
        visit(component);
    }
    Ok(())
}
#[cfg(windows)]
fn validate_windows_component(component: &str, name: &str) -> Result<()> {
    let device = component
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    ensure!(
        !component.ends_with(['.', ' '])
            && !component.contains(['<', '>', '"', '|', '?', '*'])
            && !component.chars().any(|character| character.is_control())
            && !matches!(
                device.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            && !["COM", "LPT"].iter().any(|prefix| {
                device.strip_prefix(prefix).is_some_and(|suffix| {
                    matches!(
                        suffix,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
            }),
        "Unsafe archive path: {name:?}"
    );
    Ok(())
}

pub(crate) fn validate_layout<'a>(entries: impl Iterator<Item = (&'a str, bool)>) -> Result<()> {
    let mut names = BTreeMap::new();
    for (name, directory) in entries {
        ensure!(
            names.insert(name.to_ascii_lowercase(), directory).is_none(),
            "Archive member collision: {name}"
        );
    }
    for name in names.keys() {
        for (position, _) in name.match_indices('/') {
            ensure!(
                names.get(&name[..position]) != Some(&false),
                "File blocks a member path: {name}"
            );
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
pub(crate) fn validate_stream_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.encode_utf16().count() <= 255
            && !name.ends_with(['.', ' '])
            && !name
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)),
        "Invalid NTFS stream name"
    );
    Ok(())
}

#[cfg(any(windows, test))]
pub(crate) fn stream_path(path: &Path, name: &str) -> Result<OsString> {
    validate_stream_name(name)?;
    let mut output = path.as_os_str().to_owned();
    output.push(":");
    output.push(name);
    output.push(":$DATA");
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_unsafe(names: &[&str]) {
        for name in names {
            let error = safe_path(name).unwrap_err();
            assert_eq!(error.to_string(), format!("Unsafe archive path: {name:?}"));
            assert_eq!(
                validate_path(name).unwrap_err().to_string(),
                error.to_string()
            );
        }
    }

    #[test]
    fn normalizes_relative_member_paths() {
        assert_eq!(
            safe_path("folder//./nested\\file.txt").unwrap(),
            PathBuf::from("folder").join("nested").join("file.txt")
        );
        assert_eq!(safe_path(".").unwrap(), PathBuf::new());
        validate_path("folder//./nested\\file.txt").unwrap();
        validate_path(".").unwrap();
    }

    #[test]
    fn rejects_absolute_traversing_and_ambiguous_members() {
        assert_unsafe(&[
            "",
            "/absolute",
            "\\absolute",
            "\\\\server\\share\\file",
            "..",
            "folder/../outside",
            "folder\\..\\outside",
            "C:\\absolute\\file",
            "folder/file:stream",
            "folder/file\0name",
        ]);
    }

    #[test]
    fn stream_names_reject_path_and_device_syntax() {
        for name in [
            "",
            "stream.",
            "stream ",
            "stream:$DATA",
            "../stream",
            "sub\\stream",
            "bad\nname",
            &"x".repeat(256),
        ] {
            assert!(validate_stream_name(name).is_err(), "{name:?}");
            assert!(
                stream_path(Path::new("file.txt"), name).is_err(),
                "{name:?}"
            );
        }
        assert!(validate_stream_name(&"x".repeat(255)).is_ok());
        assert_eq!(
            stream_path(Path::new("file.txt"), "détails").unwrap(),
            OsString::from("file.txt:détails:$DATA"),
        );
    }

    #[test]
    fn layout_rejects_case_collisions_and_files_blocking_descendants() {
        assert!(validate_layout([("Folder", true), ("folder/child", false)].into_iter()).is_ok());
        for (entries, reason) in [
            ([("A", false), ("a", false)], "Archive member collision"),
            (
                [("folder", false), ("FOLDER/child", false)],
                "File blocks a member path",
            ),
        ] {
            assert!(
                validate_layout(entries.into_iter())
                    .unwrap_err()
                    .to_string()
                    .contains(reason)
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_device_names_including_extensions() {
        assert_unsafe(&[
            "CON",
            "folder/con.txt",
            "PRN",
            "aux.log",
            "NUL",
            "CONIN$",
            "CONOUT$.txt",
            "COM1",
            "com9.txt",
            "LPT3.log",
            "LPT¹.txt",
            "COM²",
            "lpt³",
        ]);
        for name in ["COM0.log", "COM10", "LPT4-data", "CONSOLE", "résumé.txt"] {
            assert_eq!(safe_path(name).unwrap(), PathBuf::from(name));
            validate_path(name).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn rejects_windows_invalid_component_syntax() {
        assert_unsafe(&[
            "folder/name.",
            "folder/name ",
            "folder/a<b",
            "folder/a>b",
            "folder/a\"b",
            "folder/a|b",
            "folder/a?b",
            "folder/a*b",
            "folder/a\u{001f}b",
        ]);
    }
}
