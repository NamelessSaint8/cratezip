use anyhow::{Result, ensure};
use std::path::PathBuf;

pub(crate) fn safe_path(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    ensure!(
        !normalized.is_empty() && !normalized.starts_with('/'),
        "Unsafe archive path: {name:?}"
    );
    let mut path = PathBuf::new();
    for component in normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        ensure!(
            component != ".." && !component.contains([':', '\0']),
            "Unsafe archive path: {name:?}"
        );
        #[cfg(windows)]
        validate_windows_component(component, name)?;
        path.push(component);
    }
    Ok(path)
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

#[cfg(test)]
mod tests {
    use super::safe_path;
    use std::path::PathBuf;

    fn assert_unsafe(names: &[&str]) {
        for name in names {
            let error = safe_path(name).unwrap_err();
            assert_eq!(error.to_string(), format!("Unsafe archive path: {name:?}"));
        }
    }

    #[test]
    fn normalizes_relative_member_paths() {
        assert_eq!(
            safe_path("folder//./nested\\file.txt").unwrap(),
            PathBuf::from("folder").join("nested").join("file.txt")
        );
        assert_eq!(safe_path(".").unwrap(), PathBuf::new());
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
