//! Installs TrayTone for the current user, without admin rights: a copy of the EXE, a start menu
//! entry and an entry under "Installed apps". Removes exactly these things again.

use crate::lang::{t, tr};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, LPARAM, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, IPersistFile,
};
use windows::Win32::System::Console::GetConsoleProcessList;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_SZ, RegDeleteTreeW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, DETACHED_PROCESS, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, IDCANCEL, IDYES, MB_ICONINFORMATION, MB_ICONQUESTION,
    MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNOCANCEL, MESSAGEBOX_STYLE, MessageBoxW, PostMessageW,
    WM_CLOSE,
};
use windows::core::{HSTRING, Interface, PCWSTR, w};

use crate::audio::Com;
use crate::{app, autostart, config, update};

const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\TrayTone");

/// Where the installed EXE belongs: `%LOCALAPPDATA%\Programs\TrayTone\traytone.exe`
fn target() -> Result<PathBuf, String> {
    let base = std::env::var_os("LOCALAPPDATA")
        .ok_or(t("%LOCALAPPDATA% fehlt", "%LOCALAPPDATA% is missing"))?;
    Ok(Path::new(&base).join("Programs\\TrayTone\\traytone.exe"))
}

fn shortcut() -> Result<PathBuf, String> {
    let base = std::env::var_os("APPDATA").ok_or(t("%APPDATA% fehlt", "%APPDATA% is missing"))?;
    Ok(Path::new(&base).join("Microsoft\\Windows\\Start Menu\\Programs\\TrayTone.lnk"))
}

/// Whether this process runs from the installed EXE.
pub fn is_installed() -> bool {
    match (std::env::current_exe(), target()) {
        (Ok(exe), Ok(target)) => same_path(&exe, &target),
        _ => false,
    }
}

/// Tells the user where this process runs from.
pub fn location() -> String {
    let exe = std::env::current_exe().map_or_else(|e| e.to_string(), |p| p.display().to_string());
    if is_installed() {
        tr!(
            "Installiert, läuft aus: {exe}",
            "Installed, running from: {exe}"
        )
    } else {
        tr!(
            "Nicht installiert, läuft aus: {exe}",
            "Not installed, running from: {exe}"
        )
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// Lets a second process do the installation, because it has to end this one.
pub fn start_installer(config: Option<&Path>) -> Result<(), String> {
    let mut command = std::env::current_exe()
        .map(Command::new)
        .map_err(|e| e.to_string())?;
    if let Some(path) = config {
        command.arg("--config").arg(path);
    }
    detached(command.arg("install")).map_err(|e| {
        tr!(
            "Installation startet nicht: {e}",
            "The installation does not start: {e}"
        )
    })
}

fn detached(command: &mut Command) -> std::io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS.0)
        .spawn()
        .map(drop)
}

/// `traytone install`: also replaces an older installed version.
pub fn install(config: Option<&Path>) -> Result<(), String> {
    let result = try_install(config);
    match &result {
        Ok(()) => report(
            t(
                "TrayTone ist installiert und läuft.\n\nDu findest es im Startmenü und entfernst es unter „Installierte Apps“.",
                "TrayTone is installed and running.\n\nYou find it in the start menu and remove it under “Installed apps”.",
            ),
            MB_ICONINFORMATION,
        ),
        Err(e) if !has_console() => report(
            &tr!(
                "Die Installation ist fehlgeschlagen.\n\n{e}",
                "The installation failed.\n\n{e}"
            ),
            MB_ICONWARNING,
        ),
        // main() prints the error.
        Err(_) => {}
    }
    result
}

fn try_install(config: Option<&Path>) -> Result<(), String> {
    let source = std::env::current_exe().map_err(|e| e.to_string())?;
    let target = target()?;
    stop_running()?;
    if !same_path(&source, &target) {
        copy(&source, &target)?;
    }
    create_shortcut(&shortcut()?, &target, config)?;
    register(&target)?;
    // An existing entry would still start the EXE from its old place.
    autostart::move_to(&target, config)?;

    let mut command = Command::new(&target);
    if let Some(path) = config {
        command.arg("--config").arg(path);
    }
    detached(&mut command).map_err(|e| {
        tr!(
            "{} startet nicht: {e}",
            "{} does not start: {e}",
            target.display()
        )
    })
}

fn copy(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut attempts = 0;
    // Virus scanners may hold the old file for a moment after its process has ended.
    while let Err(e) = fs::copy(source, target) {
        attempts += 1;
        if attempts == 20 {
            return Err(tr!(
                "{} ist nicht schreibbar: {e}",
                "Cannot write {}: {e}",
                target.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// Asks the running TrayTone to quit and waits for it.
fn stop_running() -> Result<(), String> {
    unsafe {
        let Ok(window) = FindWindowW(app::CLASS_NAME, None) else {
            return Ok(());
        };
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) else {
            return Ok(());
        };
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        let ended = WaitForSingleObject(process, 10_000) == WAIT_OBJECT_0;
        let _ = CloseHandle(process);
        ended.then_some(()).ok_or_else(|| {
            t(
                "Das laufende TrayTone lässt sich nicht beenden",
                "Cannot stop the running TrayTone",
            )
            .into()
        })
    }
}

fn create_shortcut(file: &Path, target: &Path, config: Option<&Path>) -> Result<(), String> {
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _com = Com::init(COINIT_APARTMENTTHREADED);
    let create = || unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(target))?;
        if let Some(path) = config {
            let arguments = format!("--config \"{}\"", path.display());
            link.SetArguments(&HSTRING::from(arguments))?;
        }
        link.SetDescription(&HSTRING::from(t(
            "Soundbar wach halten, Lautstärke per Mausrad",
            "Keep the soundbar awake, change the volume with the mouse wheel",
        )))?;
        link.cast::<IPersistFile>()?
            .Save(&HSTRING::from(file), true)
    };
    create().map_err(|e: windows::core::Error| {
        tr!("Startmenü-Eintrag: {}", "Start menu entry: {}", e.message())
    })
}

/// Creates the entry under "Installed apps".
fn register(target: &Path) -> Result<(), String> {
    let exe = target.display();
    let dir = target.parent().unwrap_or(target).display();
    for (name, value) in [
        (w!("DisplayName"), "TrayTone".to_string()),
        (w!("DisplayVersion"), env!("CARGO_PKG_VERSION").to_string()),
        (w!("Publisher"), "Shrekmachine".to_string()),
        (w!("DisplayIcon"), format!("{exe},0")),
        (w!("InstallLocation"), dir.to_string()),
        (w!("UninstallString"), format!("\"{exe}\" uninstall")),
        (
            w!("QuietUninstallString"),
            format!("\"{exe}\" uninstall --quiet"),
        ),
        (w!("URLInfoAbout"), update::PROJECT.to_string()),
    ] {
        set_text(name, &value)?;
    }
    let kilobytes = fs::metadata(target).map_or(0, |m| m.len().div_ceil(1024) as u32);
    for (name, value) in [
        (w!("EstimatedSize"), kilobytes),
        (w!("NoModify"), 1),
        (w!("NoRepair"), 1),
    ] {
        let status = unsafe {
            let data = Some((&raw const value).cast());
            RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_DWORD.0, data, 4)
        };
        status.ok().map_err(registry_error)?;
    }
    Ok(())
}

fn set_text(name: PCWSTR, value: &str) -> Result<(), String> {
    let text = HSTRING::from(value);
    // The size includes the terminating zero.
    let bytes = (text.len() as u32 + 1) * 2;
    let data = Some(text.as_ptr().cast());
    let status = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, REG_SZ.0, data, bytes) };
    status.ok().map_err(registry_error)
}

fn registry_error(e: windows::core::Error) -> String {
    tr!(
        "Eintrag unter „Installierte Apps“ nicht änderbar: {}",
        "Cannot change the entry under “Installed apps”: {}",
        e.message()
    )
}

/// After an update, "Installed apps" should show the new version.
pub fn refresh_version() {
    if is_installed() && is_registered() {
        let _ = set_text(w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    }
}

fn is_registered() -> bool {
    let name = w!("DisplayName");
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            name,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    };
    status == ERROR_SUCCESS
}

/// `traytone uninstall`, started by "Installed apps". `quiet` asks nothing and keeps the settings.
pub fn uninstall(quiet: bool) -> Result<(), String> {
    let target = target()?;
    if !target.exists() && !is_registered() {
        return Err(t(
            "TrayTone ist nicht installiert",
            "TrayTone is not installed",
        )
        .into());
    }
    let mut remove_settings = false;
    if !quiet {
        let text = HSTRING::from(t(
            "TrayTone wird deinstalliert.\n\nSollen auch die Einstellungen und das Log gelöscht werden?",
            "TrayTone will be uninstalled.\n\nDo you also want to delete the settings and the log?",
        ));
        let flags = MB_YESNOCANCEL | MB_ICONQUESTION | MB_SETFOREGROUND;
        let answer = unsafe { MessageBoxW(None, &text, w!("TrayTone"), flags) };
        if answer == IDCANCEL {
            return Ok(());
        }
        remove_settings = answer == IDYES;
    }
    let result = remove(&target, remove_settings);
    if !quiet {
        match &result {
            Ok(()) => report(
                t("TrayTone wurde entfernt.", "TrayTone has been removed."),
                MB_ICONINFORMATION,
            ),
            Err(e) if !has_console() => report(e, MB_ICONWARNING),
            Err(_) => {}
        }
    }
    result
}

fn remove(target: &Path, remove_settings: bool) -> Result<(), String> {
    stop_running()?;
    autostart::remove_for(target)?;
    if let Err(e) = fs::remove_file(shortcut()?)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(tr!("Startmenü-Eintrag: {e}", "Start menu entry: {e}"));
    }
    if remove_settings {
        config::remove_data();
    }
    delete_program(target)?;
    // Last, so that a failed attempt can be repeated from "Installed apps".
    match unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, KEY) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        status => status.ok().map_err(registry_error),
    }
}

/// A running EXE cannot delete itself, so a hidden command prompt does it a moment later.
fn delete_program(target: &Path) -> Result<(), String> {
    // .../Programs. Relative names avoid any trouble with special characters in the path.
    let Some(programs) = target.parent().and_then(Path::parent) else {
        return Ok(());
    };
    if !target.exists() {
        return Ok(());
    }
    let system = std::env::var_os("SystemRoot").map_or("C:\\Windows".into(), PathBuf::from);
    Command::new(system.join("System32\\cmd.exe"))
        .raw_arg(DELETE_SCRIPT)
        .current_dir(programs)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map(drop)
        .map_err(|e| {
            tr!(
                "Programmdatei nicht löschbar: {e}",
                "Cannot delete the program file: {e}"
            )
        })
}

/// Tries for up to a minute. `rmdir` without `/s` only removes the folder if it is empty.
const DELETE_SCRIPT: &str = "/d /c \"(for /l %i in (1,1,60) do \
    @if exist TrayTone\\traytone.exe (%SystemRoot%\\System32\\ping.exe -n 2 127.0.0.1 \
    & del /f /q TrayTone\\traytone.exe)) \
    & del /f /q TrayTone\\traytone.old.exe TrayTone\\traytone.new.exe & rmdir TrayTone\"";

fn has_console() -> bool {
    unsafe { GetConsoleProcessList(&mut [0; 1]) > 0 }
}

fn report(text: &str, icon: MESSAGEBOX_STYLE) {
    if has_console() {
        println!("{text}");
    } else {
        let text = HSTRING::from(text);
        unsafe { MessageBoxW(None, &text, w!("TrayTone"), icon | MB_SETFOREGROUND) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_compared_like_windows_does() {
        let a = Path::new("C:\\Users\\x\\AppData\\Local\\Programs\\TrayTone\\traytone.exe");
        let b = Path::new("c:\\users\\X\\appdata\\local\\programs\\traytone\\TrayTone.exe");
        assert!(same_path(a, b));
        assert!(!same_path(a, Path::new("C:\\traytone.exe")));
    }

    #[test]
    fn program_is_deleted_but_other_files_stay() {
        // A path with characters that are special to the command prompt.
        let base = std::env::temp_dir().join(format!("tray&tone %TEMP% {}", std::process::id()));
        let dir = base.join("TrayTone");
        fs::create_dir_all(&dir).unwrap();
        let wait = |done: &dyn Fn() -> bool| {
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(100));
                done()
            })
        };
        let exe = dir.join("traytone.exe");
        fs::write(&exe, "x").unwrap();
        fs::write(dir.join("traytone.old.exe"), "x").unwrap();
        fs::write(dir.join("notes.txt"), "x").unwrap();
        delete_program(&exe).unwrap();
        assert!(wait(
            &|| !exe.exists() && !dir.join("traytone.old.exe").exists()
        ));
        std::thread::sleep(Duration::from_millis(500));
        assert!(dir.join("notes.txt").exists());

        fs::remove_file(dir.join("notes.txt")).unwrap();
        fs::write(&exe, "x").unwrap();
        delete_program(&exe).unwrap();
        assert!(wait(&|| !dir.exists()));
        // The command prompt may still have this as its working directory.
        assert!(wait(&|| fs::remove_dir(&base).is_ok()));
    }
}
