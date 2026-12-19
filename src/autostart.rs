//! Start at sign-in through the per-user Run key. Touches only its own value.

use crate::lang::tr;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, w};

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: PCWSTR = w!("TrayTone");

/// The command line that starts an EXE, with its config file if that is not the default one.
fn command(exe: &Path, config: Option<&Path>) -> String {
    match config {
        Some(path) => format!("\"{}\" --config \"{}\"", exe.display(), path.display()),
        None => format!("\"{}\"", exe.display()),
    }
}

/// True if the entry exists and starts exactly this EXE.
pub fn is_enabled(config: Option<&Path>) -> bool {
    let (Some(current), Ok(exe)) = (read(), std::env::current_exe()) else {
        return false;
    };
    current.eq_ignore_ascii_case(&command(&exe, config))
}

/// Lets an existing entry start `exe` from now on. Does not create one.
pub fn move_to(exe: &Path, config: Option<&Path>) -> Result<(), String> {
    read().map_or(Ok(()), |_| write(Some(&command(exe, config))))
}

/// Removes the entry if it starts `exe`.
pub fn remove_for(exe: &Path) -> Result<(), String> {
    let prefix = command(exe, None).to_lowercase();
    match read() {
        Some(current) if current.to_lowercase().starts_with(&prefix) => write(None),
        _ => Ok(()),
    }
}

fn read() -> Option<String> {
    let mut buffer = [0u16; 2048];
    let mut bytes = size_of_val(&buffer) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

pub fn set(enabled: bool, config: Option<&Path>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| {
        tr!(
            "Autostart nicht änderbar: {e}",
            "Cannot change the start with Windows: {e}"
        )
    })?;
    write(enabled.then(|| command(&exe, config)).as_deref())
}

/// `None` deletes the entry.
fn write(command: Option<&str>) -> Result<(), String> {
    let status: WIN32_ERROR = if let Some(command) = command {
        let text = HSTRING::from(command);
        // The size includes the terminating zero.
        let bytes = (text.len() as u32 + 1) * 2;
        let data = Some(text.as_ptr().cast());
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, VALUE, REG_SZ.0, data, bytes) }
    } else {
        match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, VALUE) } {
            ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
            other => other,
        }
    };
    status.ok().map_err(|e| {
        tr!(
            "Autostart nicht änderbar: {}",
            "Cannot change the start with Windows: {}",
            e.message()
        )
    })
}
