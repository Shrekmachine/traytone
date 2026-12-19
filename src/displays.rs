//! Brings windows back from a display nobody can see.
//!
//! A soundbar or receiver on HDMI counts as a monitor for Windows, so windows can end up there.
//! TrayTone looks for them after a window appeared, came to the front or was moved, and puts them
//! on the main display. It never changes any display setting.

use std::cell::Cell;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO,
    MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MOVESIZEEND, EnumWindows, GA_ROOT, GUI_INMOVESIZE,
    GUITHREADINFO, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW, GetGUIThreadInfo,
    GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, IsZoomed, MONITORINFOF_PRIMARY, OBJID_WINDOW, SW_SHOWMAXIMIZED,
    SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER,
    SetTimer, SetWindowPlacement, SetWindowPos, ShowWindowAsync, WINDOWPLACEMENT,
    WINEVENT_OUTOFCONTEXT, WPF_ASYNCWINDOWPLACEMENT, WS_CAPTION, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, PWSTR};

use crate::audio::devices;
use crate::config::HiddenDisplay;
use crate::lang::tr;
use crate::log;

/// Windows often still change their position right after they appeared.
const SETTLE_MS: u32 = 200;
/// Then a window is left alone, for example because it belongs to a program with admin rights.
const MAX_ATTEMPTS: u32 = 3;

pub struct Display {
    pub id: String,
    pub name: String,
    pub primary: bool,
    pub width: i32,
    pub height: i32,
    monitor: HMONITOR,
}

/// All displays that are part of the desktop.
pub fn list() -> Vec<Display> {
    let names = names();
    monitors()
        .into_iter()
        .map(|(monitor, info)| {
            let gdi_name = from_utf16(&info.szDevice);
            let info = info.monitorInfo;
            let (id, name) = names
                .iter()
                .find(|n| n.gdi_name == gdi_name)
                .map_or_else(Default::default, |n| (n.id.clone(), n.name.clone()));
            Display {
                id,
                name: if name.is_empty() { gdi_name } else { name },
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
                width: info.rcMonitor.right - info.rcMonitor.left,
                height: info.rcMonitor.bottom - info.rcMonitor.top,
                monitor,
            }
        })
        .collect()
}

fn monitors() -> Vec<(HMONITOR, MONITORINFOEXW)> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, found: LPARAM) -> BOOL {
        let found = unsafe { &mut *(found.0 as *mut Vec<(HMONITOR, MONITORINFOEXW)>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let pointer = (&raw mut info).cast::<MONITORINFO>();
        if unsafe { GetMonitorInfoW(monitor, pointer) }.as_bool() {
            found.push((monitor, info));
        }
        true.into()
    }
    let mut found = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut found as isize)) };
    found
}

struct Name {
    /// Such as `\\.\DISPLAY1`. Windows hands these out anew, so they cannot be stored.
    gdi_name: String,
    /// Contains the model and the connection and stays the same across restarts.
    id: String,
    name: String,
}

fn names() -> Vec<Name> {
    let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
    unsafe {
        let (mut path_count, mut mode_count) = (0, 0);
        let flags = QDC_ONLY_ACTIVE_PATHS;
        if GetDisplayConfigBufferSizes(flags, &mut path_count, &mut mode_count).is_ok() {
            paths.resize_with(path_count as usize, Default::default);
            let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
            modes.resize_with(mode_count as usize, Default::default);
            let result = QueryDisplayConfig(
                flags,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            );
            paths.truncate(if result.is_ok() {
                path_count as usize
            } else {
                0
            });
        }
    }
    paths
        .iter()
        .filter_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            let known = unsafe {
                DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0
                    && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0
            };
            known.then(|| Name {
                gdi_name: from_utf16(&source.viewGdiDeviceName),
                id: from_utf16(&target.monitorDevicePath),
                name: from_utf16(&target.monitorFriendlyDeviceName),
            })
        })
        .collect()
}

thread_local! {
    /// Receiver and ID of the timer that the event procedure starts; it has no context argument.
    static TIMER: Cell<(HWND, usize)> = const { Cell::new((HWND(std::ptr::null_mut()), 0)) };
    static TIMER_RUNS: Cell<bool> = const { Cell::new(false) };
}

/// Watches for windows on the hidden display. Dropping it ends that.
pub struct Guard {
    hooks: Vec<HWINEVENTHOOK>,
    hidden: Option<HMONITOR>,
    /// Windows that are still on the hidden display, with the number of attempts so far.
    stuck: Vec<(HWND, u32)>,
}

impl Guard {
    /// Starts the timer `timer` of `target` whenever it is time for [`Guard::sweep`].
    pub fn new(target: HWND, timer: usize, cfg: &HiddenDisplay) -> Self {
        TIMER.set((target, timer));
        TIMER_RUNS.set(false);
        let hooks = [
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_MOVESIZEEND,
            EVENT_SYSTEM_MINIMIZEEND,
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_UNCLOAKED,
        ]
        .into_iter()
        .map(|event| unsafe {
            let flags = WINEVENT_OUTOFCONTEXT;
            SetWinEventHook(event, event, None, Some(on_event), 0, 0, flags)
        })
        .filter(|hook| !hook.is_invalid())
        .collect();
        let mut guard = Self {
            hooks,
            hidden: None,
            stuck: Vec::new(),
        };
        guard.find_display(cfg);
        guard
    }

    /// Displays are being added or removed. Until they have settled, no window is moved.
    pub fn pause(&mut self) {
        self.hidden = None;
        self.stuck.clear();
    }

    pub fn find_display(&mut self, cfg: &HiddenDisplay) {
        let displays = list();
        let pairs = displays.iter().map(|d| (d.id.as_str(), d.name.as_str()));
        self.hidden = devices::find(pairs, &cfg.id, &cfg.name).map(|(i, _)| displays[i].monitor);
    }

    /// Moves every window from the hidden to the main display.
    pub fn sweep(&mut self) {
        TIMER_RUNS.set(false);
        let Some(hidden) = self.hidden else { return };
        let found = windows_on(hidden);
        self.stuck.retain(|(window, _)| found.contains(window));
        if found.is_empty() {
            return;
        }
        // While the main display is off, the hidden one can be the only one left.
        let Some(work) = monitors()
            .into_iter()
            .find(|(_, info)| info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0)
            .filter(|(monitor, _)| *monitor != hidden)
            .map(|(_, info)| info.monitorInfo.rcWork)
        else {
            return;
        };
        for window in found {
            let attempts = match self.stuck.iter_mut().find(|(w, _)| *w == window) {
                Some((_, attempts)) => {
                    *attempts += 1;
                    *attempts
                }
                None => {
                    self.stuck.push((window, 1));
                    1
                }
            };
            if attempts > MAX_ATTEMPTS {
                continue;
            }
            let result = move_to(window, &work);
            if attempts == 1 {
                log::info(tr!(
                    "Fenster vom unsichtbaren Bildschirm zurückgeholt: {}",
                    "Brought back a window from the hidden display: {}",
                    program(window)
                ));
            }
            if let Err(e) = result
                && attempts == MAX_ATTEMPTS
            {
                log::warn(tr!(
                    "Fenster lässt sich nicht verschieben: {}: {}",
                    "Cannot move the window: {}: {}",
                    program(window),
                    e.message()
                ));
            }
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        for hook in &self.hooks {
            let _ = unsafe { UnhookWinEvent(*hook) };
        }
    }
}

/// Called in the message loop of the main thread, also for every control inside a window.
unsafe extern "system" fn on_event(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 || TIMER_RUNS.get() {
        return;
    }
    unsafe {
        if GetAncestor(window, GA_ROOT) == window {
            let (target, timer) = TIMER.get();
            TIMER_RUNS.set(SetTimer(Some(target), timer, SETTLE_MS, None) != 0);
        }
    }
}

fn windows_on(monitor: HMONITOR) -> Vec<HWND> {
    struct Search {
        monitor: HMONITOR,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn check(window: HWND, search: LPARAM) -> BOOL {
        let search = unsafe { &mut *(search.0 as *mut Search) };
        let there = unsafe {
            IsWindowVisible(window).as_bool()
                && !IsIconic(window).as_bool()
                && MonitorFromWindow(window, MONITOR_DEFAULTTONULL) == search.monitor
        };
        if there && is_movable(window) {
            search.found.push(window);
        }
        true.into()
    }
    let mut search = Search {
        monitor,
        found: Vec::new(),
    };
    let _ = unsafe { EnumWindows(Some(check), LPARAM(&raw mut search as isize)) };
    search.found
}

fn is_movable(window: HWND) -> bool {
    let mut class = [0u16; 64];
    let mut cloaked = 0u32;
    let mut thread = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let owned = GetWindow(window, GW_OWNER).is_ok_and(|owner| !owner.is_invalid());
        GetClassNameW(window, &mut class);
        // Windows on other virtual desktops and suspended apps are cloaked.
        let _ = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        let in_hand = GetGUIThreadInfo(GetWindowThreadProcessId(window, None), &mut thread).is_ok()
            && thread.flags.contains(GUI_INMOVESIZE);
        is_program_window(style, ex_style, owned)
            && !is_shell_class(&from_utf16(&class))
            && cloaked == 0
            && !in_hand
    }
}

/// Programs and their dialogs, but not menus, tooltips or overlays.
fn is_program_window(style: u32, ex_style: u32, owned: bool) -> bool {
    let overlay = WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0;
    style & WS_CAPTION.0 == WS_CAPTION.0 || (!owned && ex_style & overlay == 0)
}

/// Desktop, taskbars, start menu and the like belong to their display.
fn is_shell_class(class: &str) -> bool {
    [
        "Progman",
        "WorkerW",
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "Windows.UI.Core.CoreWindow",
        "XamlExplorerHostIslandWindow",
    ]
    .contains(&class)
}

/// The window may belong to a program that hangs, so nothing here waits for it.
fn move_to(window: HWND, work: &RECT) -> windows::core::Result<()> {
    unsafe {
        if IsZoomed(window).as_bool() {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(window, &mut placement)?;
            // Windows maximizes on the display where the window is, so restore it there first.
            placement.rcNormalPosition = centered(&placement.rcNormalPosition, work);
            placement.flags = WPF_ASYNCWINDOWPLACEMENT;
            placement.showCmd = SW_SHOWNOACTIVATE.0 as u32;
            SetWindowPlacement(window, &placement)?;
            let _ = ShowWindowAsync(window, SW_SHOWMAXIMIZED);
            return Ok(());
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect)?;
        let to = centered(&rect, work);
        let flags = SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
        let (width, height) = (to.right - to.left, to.bottom - to.top);
        SetWindowPos(window, None, to.left, to.top, width, height, flags)
    }
}

/// Keeps the size as long as it fits.
fn centered(window: &RECT, work: &RECT) -> RECT {
    let fit = |from: i32, to: i32, start: i32, end: i32| {
        let size = (to - from).min(end - start);
        let start = start + (end - start - size) / 2;
        (start, start + size)
    };
    let (left, right) = fit(window.left, window.right, work.left, work.right);
    let (top, bottom) = fit(window.top, window.bottom, work.top, work.bottom);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// File name of the program. Window titles can be private and do not belong in the log.
fn program(window: HWND) -> String {
    let mut process = 0;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let result = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process));
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).and_then(|handle| {
            let path = PWSTR(path.as_mut_ptr());
            let result = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, path, &mut len);
            let _ = CloseHandle(handle);
            result
        })
    };
    let path = from_utf16(&path);
    match path.rsplit('\\').next() {
        Some(name) if result.is_ok() && !name.is_empty() => name.into(),
        _ => format!("PID {process}"),
    }
}

fn from_utf16(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_OVERLAPPEDWINDOW, WS_POPUP};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn windows_are_centered_and_fit() {
        let work = rect(0, 0, 1920, 1040);
        let small = rect(-600, -800, -200, -500);
        assert_eq!(centered(&small, &work), rect(760, 370, 1160, 670));
        let large = rect(-3000, -800, 0, 800);
        assert_eq!(centered(&large, &work), work);
        let tall = rect(0, 0, 100, 5000);
        assert_eq!(centered(&tall, &work), rect(910, 0, 1010, 1040));
        // The main display always starts at 0, but the taskbar can be on the left.
        let work = rect(100, 0, 1100, 1000);
        assert_eq!(centered(&small, &work), rect(400, 350, 800, 650));
    }

    #[test]
    fn only_programs_and_dialogs_are_moved() {
        let (normal, popup) = (WS_OVERLAPPEDWINDOW.0, WS_POPUP.0);
        assert!(is_program_window(normal, 0, false));
        assert!(is_program_window(normal, 0, true), "dialog");
        assert!(is_program_window(normal, WS_EX_TOOLWINDOW.0, true), "tool");
        assert!(is_program_window(popup, 0, false), "frameless program");
        assert!(!is_program_window(popup, 0, true), "menu");
        for overlay in [WS_EX_TOOLWINDOW, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT] {
            assert!(!is_program_window(popup, overlay.0, false));
        }
        assert!(is_shell_class("Shell_SecondaryTrayWnd"));
        assert!(!is_shell_class("CabinetWClass"));
    }
}
