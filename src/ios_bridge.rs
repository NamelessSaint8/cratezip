use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
};
#[unsafe(no_mangle)]
pub unsafe extern "C" fn seven_ios_run(
    mode: i32,
    src: *const c_char,
    dst: *const c_char,
    password: *const c_char,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> anyhow::Result<String> {
        anyhow::ensure!(
            !src.is_null() && !dst.is_null() && !password.is_null(),
            "Missing archive operation arguments"
        );
        let a = unsafe { CStr::from_ptr(src) }.to_str()?;
        let b = unsafe { CStr::from_ptr(dst) }.to_str()?;
        let pwd = unsafe { CStr::from_ptr(password) }.to_bytes();
        let pwd = (!pwd.is_empty()).then_some(pwd);
        let (a, b) = (Path::new(a), Path::new(b));
        let n = match mode {
            0 => {
                return Ok(format!(
                    "Extracted {}",
                    crate::extract_with_report(a, b, pwd)?
                ));
            }
            1 => {
                let mut items = std::fs::read_dir(a)?
                    .map(|item| item.map(|e| e.path()))
                    .collect::<Result<Vec<_>, _>>()?;
                items.sort();
                crate::create(&items, b)?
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
