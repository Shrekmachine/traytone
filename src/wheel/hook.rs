//! Low-level mouse hook on its own thread, so a busy main thread never makes the mouse lag.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, FindWindowExW, GA_ROOT, GetAncestor, GetClassNameW, GetMessageW, GetWindowRect,
    HC_ACTION, IsWindowVisible, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WM_MOUSEWHEEL,
    WM_QUIT, WindowFromPoint,
};

use windows::core::w;

/// Receiver of the wheel messages. The hook procedure has no context argument.
static TARGET: AtomicIsize = AtomicIsize::new(0);
static MESSAGE: AtomicU32 = AtomicU32::new(0);

/// The installed hook. Dropping it removes the hook and ends its thread.
pub struct Hook {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl Hook {
    /// Posts `message` with the wheel delta in `WPARAM` to `target` for every captured event.
    pub fn install(target: HWND, message: u32) -> Result<Self, String> {
        TARGET.store(target.0 as isize, Ordering::Relaxed);
        MESSAGE.store(message, Ordering::Relaxed);
        let (ready, installed) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("wheel hook".into())
            .spawn(move || run(&ready))
            .map_err(|e| e.to_string())?;
        match installed.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread: Some(thread),
                thread_id,
            }),
            Ok(Err(e)) => Err(e.message()),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if posted.is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

fn run(ready: &mpsc::Sender<windows::core::Result<u32>>) {
    unsafe {
        let mut msg = MSG::default();
        // Creates the message queue before anyone can post WM_QUIT to it.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let hook = GetModuleHandleW(None).and_then(|module| {
            SetWindowsHookExW(WH_MOUSE_LL, Some(hook_proc), Some(module.into()), 0)
        });
        match hook {
            Ok(hook) => {
                let _ = ready.send(Ok(GetCurrentThreadId()));
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {}
                let _ = UnhookWindowsHookEx(hook);
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        }
    }
}

/// Must return quickly: every mouse event in the system waits for it.
unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 && wparam.0 as u32 == WM_MOUSEWHEEL {
            let event = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if over_taskbar(event.pt) {
                let delta = (event.mouseData >> 16) as i16;
                let target = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
                let message = MESSAGE.load(Ordering::Relaxed);
                let wparam = WPARAM(delta as isize as usize);
                if PostMessageW(Some(target), message, wparam, LPARAM(0)).is_ok() {
                    // Swallow the event so the taskbar does not see it.
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

fn over_taskbar(point: POINT) -> bool {
    unsafe {
        let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
        let class = class_name(root);
        is_taskbar_class(&class)
            || is_bar_gap(
                point,
                &taskbar_rects(),
                is_desktop_class(&class),
                covers_monitor(root),
            )
    }
}

/// Tools like Start11 cut the taskbar into islands. Its window keeps the full size, but between
/// the islands the desktop or another window shows through. The wheel works there as well, except
/// in full-screen programs, which cover the taskbar.
fn is_bar_gap(point: POINT, bars: &[RECT], desktop: bool, full_screen: bool) -> bool {
    let inside =
        |r: &RECT| (r.left..r.right).contains(&point.x) && (r.top..r.bottom).contains(&point.y);
    (desktop || !full_screen) && bars.iter().any(inside)
}

/// Whether a top-level window class belongs to the main or a secondary taskbar.
fn is_taskbar_class(class: &[u16]) -> bool {
    equals_any(class, &["Shell_TrayWnd", "Shell_SecondaryTrayWnd"])
}

/// The desktop covers the whole monitor, but is not a full-screen program.
fn is_desktop_class(class: &[u16]) -> bool {
    equals_any(class, &["Progman", "WorkerW"])
}

fn equals_any(class: &[u16], names: &[&str]) -> bool {
    names
        .iter()
        .any(|name| name.encode_utf16().eq(class.iter().copied()))
}

fn class_name(window: HWND) -> Vec<u16> {
    let mut class = [0u16; 32];
    let len = unsafe { GetClassNameW(window, &mut class) };
    class[..len.max(0) as usize].to_vec()
}

/// The full rectangles of all visible taskbars, regardless of their visible shape.
fn taskbar_rects() -> Vec<RECT> {
    let mut rects = Vec::new();
    for class in [w!("Shell_TrayWnd"), w!("Shell_SecondaryTrayWnd")] {
        let mut previous = None;
        while let Ok(bar) = unsafe { FindWindowExW(None, previous, class, None) } {
            let mut rect = RECT::default();
            unsafe {
                if IsWindowVisible(bar).as_bool() && GetWindowRect(bar, &mut rect).is_ok() {
                    rects.push(rect);
                }
            }
            previous = Some(bar);
        }
    }
    rects
}

fn covers_monitor(window: HWND) -> bool {
    let mut rect = RECT::default();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetWindowRect(window, &mut rect).is_err()
            || !GetMonitorInfoW(
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
                &mut info,
            )
            .as_bool()
        {
            return false;
        }
    }
    let monitor = info.rcMonitor;
    rect.left <= monitor.left
        && rect.top <= monitor.top
        && rect.right >= monitor.right
        && rect.bottom >= monitor.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taskbar_classes() {
        let hit = |name: &str| is_taskbar_class(&name.encode_utf16().collect::<Vec<_>>());
        assert!(hit("Shell_TrayWnd"));
        assert!(hit("Shell_SecondaryTrayWnd"));
        for other in [
            "",
            "Shell_TrayWn",
            "Shell_TrayWnd2",
            "shell_traywnd",
            "Progman",
            "CabinetWClass",
            "TopLevelWindowForOverflowXamlIsland",
        ] {
            assert!(!hit(other), "{other}");
        }
    }

    #[test]
    fn gaps_between_islands_count_as_taskbar() {
        let bar = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        // The second bar belongs to a monitor above the main one.
        let bars = [bar(0, 1032, 1920, 1080), bar(0, -48, 800, 0)];
        let hit = |x, y, desktop, full| is_bar_gap(POINT { x, y }, &bars, desktop, full);
        for (x, y) in [(0, 1032), (1919, 1079), (960, 1050), (0, -48), (799, -1)] {
            assert!(hit(x, y, true, true), "desktop at {x},{y}");
            assert!(hit(x, y, false, false), "window at {x},{y}");
            assert!(!hit(x, y, false, true), "full screen at {x},{y}");
        }
        for (x, y) in [(960, 1031), (960, 1080), (1920, 1050), (800, -1), (0, 0)] {
            assert!(!hit(x, y, true, true), "outside at {x},{y}");
        }
        assert!(!is_bar_gap(POINT { x: 5, y: 5 }, &[], true, false));
    }

    /// Needs a desktop session. Does not move the mouse.
    #[test]
    #[ignore = "needs a visible taskbar"]
    fn whole_height_of_the_real_taskbars_is_hit() {
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let bars = taskbar_rects();
        assert!(!bars.is_empty());
        for r in bars {
            let (mut islands, mut gaps, mut missed) = (0, 0, Vec::new());
            for y in [r.top, r.top + 3, (r.top + r.bottom) / 2, r.bottom - 1] {
                for x in (r.left..r.right).step_by(20) {
                    let point = POINT { x, y };
                    let root = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
                    if !over_taskbar(point) {
                        missed.push((x, y, String::from_utf16_lossy(&class_name(root))));
                    } else if is_taskbar_class(&class_name(root)) {
                        islands += 1;
                    } else {
                        gaps += 1;
                    }
                }
            }
            println!("{r:?}: {islands} on islands, {gaps} in gaps, missed {missed:?}");
            assert!(missed.is_empty());
            let middle = (r.left + r.right) / 2;
            for y in [r.top - 1, r.top - 20] {
                assert!(!over_taskbar(POINT { x: middle, y }), "above the bar");
            }
        }
    }
}
