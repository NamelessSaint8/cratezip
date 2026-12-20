use crate::{ArchiveReadOptions, ExtractionControl, MOBILE_EXTRACTION_LIMIT};
use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
};

#[unsafe(no_mangle)]
pub extern "C" fn seven_ios_control_new() -> *mut ExtractionControl {
    Box::into_raw(Box::new(ExtractionControl::with_output_limit(
        MOBILE_EXTRACTION_LIMIT,
    )))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_control_cancel(control: *const ExtractionControl) {
    if let Some(control) = unsafe { control.as_ref() } {
        control.cancel();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_control_free(control: *mut ExtractionControl) {
    if !control.is_null() {
        drop(unsafe { Box::from_raw(control) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_run(
    mode: i32,
    src: *const c_char,
    dst: *const c_char,
    password: *const c_char,
    control: *const ExtractionControl,
) -> *mut c_char {
    let request = CrateZipArchiveRequest {
        mode,
        source: src,
        destination: dst,
        password,
        control,
    };
    unsafe { seven_ios_run_request(&request) }
}

/// C-facing archive operation. The caller retains the strings and control
/// for the duration of the call.
#[repr(C)]
pub struct CrateZipArchiveRequest {
    pub mode: i32,
    pub source: *const c_char,
    pub destination: *const c_char,
    pub password: *const c_char,
    pub control: *const ExtractionControl,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_run_request(
    request: *const CrateZipArchiveRequest,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> anyhow::Result<String> {
        let request = unsafe { request.as_ref() }
            .ok_or_else(|| anyhow::anyhow!("Missing archive operation request"))?;
        anyhow::ensure!(
            !request.source.is_null()
                && !request.destination.is_null()
                && !request.password.is_null(),
            "Missing archive operation arguments"
        );
        let a = unsafe { CStr::from_ptr(request.source) }.to_str()?;
        let b = unsafe { CStr::from_ptr(request.destination) }.to_str()?;
        let pwd = unsafe { CStr::from_ptr(request.password) }.to_bytes();
        let pwd = (!pwd.is_empty()).then_some(pwd);
        let (a, b) = (Path::new(a), Path::new(b));
        let n = match request.mode {
            0 => {
                return Ok(format!(
                    "Extracted {}",
                    crate::extract_controlled(
                        a,
                        b,
                        ArchiveReadOptions {
                            password: pwd,
                            ..Default::default()
                        },
                        unsafe { request.control.as_ref() }
                            .ok_or_else(|| anyhow::anyhow!("Missing extraction control"))?,
                    )?
                ));
            }
            1 => {
                let mut items = std::fs::read_dir(a)?
                    .map(|item| item.map(|e| e.path()))
                    .collect::<Result<Vec<_>, _>>()?;
                items.sort();
                crate::create(&items, b)?
            }
            2 => {
                let info = crate::inspect_with_password(a, pwd)?;
                let mut lines = vec![format!("{} · {} volume(s)", info.format, info.volumes)];
                lines.extend(
                    info.entries
                        .iter()
                        .take(1024)
                        .map(|entry| entry.name.escape_debug().to_string()),
                );
                if info.entries.len() > 1024 {
                    lines.push(format!("{} more entries", info.entries.len() - 1024));
                }
                return Ok(lines.join("\n"));
            }
            _ => anyhow::bail!("Unknown operation"),
        };
        Ok(format!("Finished: {n} entries"))
    });
    let message = match result {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => format!("Error: {e:#}"),
        Err(_) => "The archive worker failed.".into(),
    };
    CString::new(message.replace('\0', "�")).unwrap().into_raw()
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[cfg(test)]
mod tests;
