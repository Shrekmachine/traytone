//! Minimal rotating log file. Until [`init`] is called, messages go to stderr (CLI mode).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::SystemInformation::GetLocalTime;

/// The current file plus one rotated file, so at most 2 x 512 KB on disk.
const MAX_BYTES: u64 = 512 * 1024;

static FILE: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn init(path: PathBuf) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = FILE.set(Mutex::new(path));
}

pub fn info(message: impl AsRef<str>) {
    write("INFO ", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write("WARN ", message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write("ERROR", message.as_ref());
}

fn write(level: &str, message: &str) {
    let Some(file) = FILE.get() else {
        eprintln!("{message}");
        return;
    };
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {level} {message}\r\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    // Logging must never take the program down, so I/O errors are ignored.
    let path = file.lock().unwrap_or_else(|e| e.into_inner());
    let _ = append(&path, &line, MAX_BYTES);
}

fn append(path: &Path, line: &str, max_bytes: u64) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|m| m.len() + line.len() as u64 > max_bytes) {
        fs::rename(path, rotated(path))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

fn rotated(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_keeps_two_bounded_files() {
        let dir = std::env::temp_dir().join(format!("traytone-log-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.log");
        for i in 0..100 {
            append(&path, &format!("line {i:03}\n"), 100).unwrap();
        }
        assert!(fs::metadata(&path).unwrap().len() <= 100);
        assert!(fs::metadata(rotated(&path)).unwrap().len() <= 100);
        assert!(fs::read_to_string(&path).unwrap().ends_with("line 099\n"));
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
