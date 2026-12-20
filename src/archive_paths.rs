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
