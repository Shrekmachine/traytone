//! Finds, downloads and installs new releases from GitHub.
//!
//! The addresses are fixed and nothing but the program version is sent. A download is only used if
//! it matches the SHA-256 file of the same release and runs with the expected version.

use crate::lang::{t, tr};
use std::ffi::c_void;
use std::fmt;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
    WinHttpSendRequest, WinHttpSetTimeouts,
};
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, DETACHED_PROCESS};
use windows::core::{Error, HSTRING, PCWSTR, w};

use crate::config;

/// Where to look. A test build can point this to a local server; there is no switch at run time.
const LATEST: &str = match option_env!("TRAYTONE_TEST_SERVER_LATEST") {
    Some(url) => url,
    None => "https://api.github.com/repos/Shrekmachine/traytone/releases/latest",
};
const DOWNLOAD: &str = match option_env!("TRAYTONE_TEST_SERVER_DOWNLOAD") {
    Some(url) => url,
    None => "https://github.com/Shrekmachine/traytone/releases/download",
};
/// Where to find the manual, the source code and help.
pub const PROJECT: &str = "https://github.com/Shrekmachine/traytone";
pub const RELEASES: &str = "https://github.com/Shrekmachine/traytone/releases";

const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_EXE: usize = 16 * 1024 * 1024;
const MAX_TEXT: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// Accepts `1.2.3` and `v1.2.3`. Pre-releases are not offered, so they are not understood.
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut next = || {
            let part = parts.next()?;
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| part.parse().ok()).flatten()
        };
        let version = Self([next()?, next()?, next()?]);
        parts.next().is_none().then_some(version)
    }

    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self([0; 3]))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// Asks for the latest release and returns its version if it is newer than this program.
pub fn check() -> Result<Option<Version>, String> {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    let body = match get(LATEST, MAX_TEXT)? {
        (200, body) => body,
        // There is no release yet.
        (404, _) => return Ok(None),
        (status, _) => {
            return Err(tr!(
                "GitHub antwortet mit Status {status}",
                "GitHub responds with status {status}"
            ));
        }
    };
    let release: Release = serde_json::from_slice(&body).map_err(|_| {
        t(
            "Unerwartete Antwort von GitHub",
            "Unexpected response from GitHub",
        )
    })?;
    let version = Version::parse(&release.tag_name).ok_or_else(|| {
        tr!(
            "Unbekannte Version {:?}",
            "Unknown version {:?}",
            release.tag_name
        )
    })?;
    Ok((version > Version::current()).then_some(version))
}

/// Downloads and verifies a release, then puts it in the place of the running EXE.
pub fn install(version: Version) -> Result<(), String> {
    let files = Files::of_this_exe()?;
    let download = |name: &str, limit| match get(&format!("{DOWNLOAD}/v{version}/{name}"), limit)? {
        (200, body) => Ok(body),
        (status, _) => Err(tr!(
            "{name}: GitHub antwortet mit Status {status}",
            "{name}: GitHub responds with status {status}"
        )),
    };
    let sums = download("traytone.exe.sha256", MAX_TEXT)?;
    let exe = download("traytone.exe", MAX_EXE)?;
    if expected_hash(&sums) != Some(sha256(&exe)?) {
        return Err(t(
            "Der Download ist beschädigt, die Prüfsumme stimmt nicht",
            "The download is damaged, the checksum does not match",
        )
        .into());
    }
    fs::write(&files.new, &exe).map_err(|e| {
        tr!(
            "{} ist nicht schreibbar: {e}",
            "Cannot write {}: {e}",
            files.new.display()
        )
    })?;
    let result = runs_as(&files.new, version).and_then(|()| files.swap());
    if result.is_err() {
        let _ = fs::remove_file(&files.new);
    }
    result
}

/// Starts the EXE that [`install`] put in place, with the arguments of this process. Goes back to
/// the old version if Windows refuses to start the new one.
pub fn restart() -> Result<(), String> {
    let files = Files::of_this_exe()?;
    let start = || {
        Command::new(&files.exe)
            .args(std::env::args_os().skip(1))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS.0)
            .spawn()
            .map(drop)
    };
    start().map_err(|e| {
        let restored = files.roll_back().and_then(|()| start());
        let outcome = restored.map_or_else(
            |e| e.to_string(),
            |()| t("alte Version läuft", "old version is running").into(),
        );
        tr!(
            "Neue Version startet nicht: {e} ({outcome})",
            "The new version does not start: {e} ({outcome})"
        )
    })
}

/// Whether the last start was the first one after an update.
pub fn was_updated() -> bool {
    Files::of_this_exe().is_ok_and(|files| files.old.exists())
}

/// Removes the previous version, which cannot be deleted while it is still shutting down.
pub fn clean_up() {
    if let Ok(files) = Files::of_this_exe() {
        let _ = fs::remove_file(&files.old);
        let _ = fs::remove_file(&files.new);
    }
}

/// Time until the next daily check.
pub fn due_in() -> Duration {
    let last = fs::read_to_string(state_file())
        .ok()
        .and_then(|text| text.trim().parse().ok());
    remaining(last, now())
}

pub fn mark_checked() {
    let _ = fs::write(state_file(), now().to_string());
}

fn state_file() -> PathBuf {
    config::data_dir().join("last-update-check")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn remaining(last: Option<u64>, now: u64) -> Duration {
    // A date in the future means that the clock was wrong.
    match last.and_then(|last| now.checked_sub(last)) {
        Some(passed) => INTERVAL.saturating_sub(Duration::from_secs(passed)),
        None => Duration::ZERO,
    }
}

/// The running EXE and its neighbours during an update.
struct Files {
    exe: PathBuf,
    new: PathBuf,
    old: PathBuf,
}

impl Files {
    fn of_this_exe() -> Result<Self, String> {
        // Windows keeps reporting the original path, even after the running EXE was renamed.
        std::env::current_exe()
            .map(Self::of)
            .map_err(|e| e.to_string())
    }

    fn of(exe: PathBuf) -> Self {
        Self {
            new: exe.with_extension("new.exe"),
            old: exe.with_extension("old.exe"),
            exe,
        }
    }

    /// Windows does not allow overwriting a running EXE, but renaming it.
    fn swap(&self) -> Result<(), String> {
        let fail = |e: std::io::Error| {
            tr!(
                "{} nicht ersetzbar: {e}",
                "Cannot replace {}: {e}",
                self.exe.display()
            )
        };
        fs::rename(&self.exe, &self.old).map_err(fail)?;
        fs::rename(&self.new, &self.exe).map_err(|e| {
            let _ = fs::rename(&self.old, &self.exe);
            fail(e)
        })
    }

    fn roll_back(&self) -> std::io::Result<()> {
        fs::rename(&self.exe, &self.new)?;
        fs::rename(&self.old, &self.exe)
    }
}

/// Makes sure that the file is a working TrayTone of that version before it replaces this one.
fn runs_as(exe: &Path, version: Version) -> Result<(), String> {
    let output = Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .map_err(|e| {
            tr!(
                "Der Download startet nicht: {e}",
                "The download does not start: {e}"
            )
        })?;
    if String::from_utf8_lossy(&output.stdout).trim() == format!("traytone {version}") {
        Ok(())
    } else {
        Err(t(
            "Der Download ist nicht die erwartete Version",
            "The download is not the expected version",
        )
        .into())
    }
}

/// Reads the first word of a `sha256sum` file.
fn expected_hash(file: &[u8]) -> Option<[u8; 32]> {
    let text = std::str::from_utf8(file).ok()?;
    let hex = text.split_whitespace().next()?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut hash = [0; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(hash)
}

fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut hash = [0; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) }
        .ok()
        .map_err(|e| e.message())?;
    Ok(hash)
}

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> windows::core::Result<Self> {
        if raw.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Returns the HTTP status and the body. Redirects are followed, but never from HTTPS to HTTP.
fn get(url: &str, limit: usize) -> Result<(u32, Vec<u8>), String> {
    let (secure, host, port, path) =
        split_url(url).ok_or(t("Ungültige Adresse", "Invalid address"))?;
    request(secure, host, port, path, limit)
        // WinHTTP has no texts for its own errors, e.g. 12007 for an unknown host.
        .map_err(|e| {
            tr!(
                "GitHub nicht erreichbar (Fehler {})",
                "Cannot reach GitHub (error {})",
                e.code().0 & 0xFFFF
            )
        })?
        .ok_or_else(|| {
            t(
                "Die Antwort von GitHub ist zu groß",
                "The response from GitHub is too large",
            )
            .into()
        })
}

/// `None` if the body is larger than `limit`.
fn request(
    secure: bool,
    host: &str,
    port: u16,
    path: &str,
    limit: usize,
) -> windows::core::Result<Option<(u32, Vec<u8>)>> {
    let agent = HSTRING::from(concat!("TrayTone/", env!("CARGO_PKG_VERSION")));
    let (none, access) = (PCWSTR::null(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY);
    let flags = if secure {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    unsafe {
        let session = Handle::new(WinHttpOpen(&agent, access, none, none, 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 10_000, 30_000)?;
        let host = HSTRING::from(host);
        let connection = Handle::new(WinHttpConnect(session.0, &host, port, 0))?;
        let path = HSTRING::from(path);
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            none,
            none,
            std::ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

        let mut status = 0u32;
        let mut size = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            none,
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )?;

        let mut body = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0;
            let buffer = chunk.as_mut_ptr().cast();
            WinHttpReadData(request.0, buffer, chunk.len() as u32, &mut read)?;
            if read == 0 {
                return Ok(Some((status, body)));
            }
            if body.len() + read as usize > limit {
                return Ok(None);
            }
            body.extend_from_slice(&chunk[..read as usize]);
        }
    }
}

/// Splits into HTTPS or not, host, port and path.
fn split_url(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let (authority, path) = rest.split_at(rest.find('/')?);
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    Some((secure, host, port, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_by_number() {
        let v = |text| Version::parse(text).unwrap();
        assert_eq!(v("v1.2.3"), v("1.2.3"));
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.1") > v("0.1.0"));
        assert_eq!(v("v1.20.3").to_string(), "1.20.3");
        assert_eq!(
            Version::current().to_string(),
            env!("CARGO_PKG_VERSION"),
            "the own version must be understood"
        );
        for bad in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-beta",
            "1.+2.3",
            "1..3",
            "../1.2.3",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn hash_file_is_read_and_compared() {
        // The SHA-256 of "abc", a published test vector.
        let file = b"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  a.exe\r\n";
        assert_eq!(expected_hash(file), Some(sha256(b"abc").unwrap()));
        assert_ne!(expected_hash(file), Some(sha256(b"abd").unwrap()));
        for bad in [&b""[..], b"ba78", &[b'z'; 64], "ä".repeat(32).as_bytes()] {
            assert_eq!(expected_hash(bad), None);
        }
    }

    #[test]
    fn checks_once_a_day() {
        let day = 24 * 60 * 60;
        assert_eq!(remaining(None, 5 * day), Duration::ZERO);
        assert_eq!(remaining(Some(5 * day), 5 * day), INTERVAL);
        assert_eq!(remaining(Some(5 * day - 60), 5 * day).as_secs(), day - 60);
        assert_eq!(remaining(Some(3 * day), 5 * day), Duration::ZERO);
        assert_eq!(remaining(Some(9 * day), 5 * day), Duration::ZERO);
    }

    #[test]
    fn urls_are_split() {
        assert_eq!(
            split_url("https://example.com/a/b"),
            Some((true, "example.com", 443, "/a/b"))
        );
        assert_eq!(
            split_url("http://127.0.0.1:8123/x"),
            Some((false, "127.0.0.1", 8123, "/x"))
        );
        assert_eq!(split_url("ftp://example.com/"), None);
        assert_eq!(split_url("https://example.com"), None);
    }

    #[test]
    fn swap_and_roll_back() {
        let dir = std::env::temp_dir().join(format!("traytone-swap-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let files = Files::of(dir.join("traytone.exe"));
        let read = |path: &Path| fs::read_to_string(path).unwrap();

        // Without a new file, the old one stays in place.
        fs::write(&files.exe, "1").unwrap();
        assert!(files.swap().is_err());
        assert_eq!(read(&files.exe), "1");

        fs::write(&files.new, "2").unwrap();
        files.swap().unwrap();
        assert_eq!(
            (read(&files.exe), read(&files.old)),
            ("2".into(), "1".into())
        );
        files.roll_back().unwrap();
        assert_eq!(read(&files.exe), "1");
        assert!(!files.old.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
