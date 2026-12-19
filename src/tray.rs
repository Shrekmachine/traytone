//! The notification area icon and its menu, directly on top of `Shell_NotifyIconW`.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFY_ICON_INFOTIP_FLAGS, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow,
    SetMenuDefaultItem, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR};

use crate::lang::{t, tr};
use crate::resource::IDI_APP;
use crate::update::Version;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    TogglePulse = 1,
    ToggleWheel,
    PulseNow,
    Settings,
    OpenLog,
    Update,
    Quit,
}

pub struct Tray {
    hwnd: HWND,
    message: u32,
    icon: HICON,
    tip: String,
    /// Whether the icon is meant to be shown, even if adding it has not worked yet.
    visible: bool,
    /// The hidden icon is there just for a message, which Windows only shows next to an icon.
    temporary: bool,
    /// The last message was about an update, so a click on it starts the update.
    offers_update: bool,
}

impl Tray {
    pub fn new(hwnd: HWND, instance: HINSTANCE, message: u32) -> Self {
        let icon = unsafe {
            let size = GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem());
            let name = PCWSTR(IDI_APP as usize as *const u16);
            LoadImageW(
                Some(instance),
                name,
                IMAGE_ICON,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
        };
        Self {
            hwnd,
            message,
            icon: icon.map(|h| HICON(h.0)).unwrap_or_default(),
            tip: String::new(),
            visible: false,
            temporary: false,
            offers_update: false,
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: self.message,
            hIcon: self.icon,
            ..Default::default()
        };
        copy_text(&mut data.szTip, &self.tip);
        data
    }

    /// Shows the icon. Fails while the taskbar does not exist yet, e.g. right after sign-in.
    pub fn show(&mut self) -> bool {
        self.visible = true;
        self.temporary = false;
        self.add()
    }

    fn add(&self) -> bool {
        let mut data = self.data();
        unsafe {
            // A leftover registration would make NIM_ADD fail.
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                return false;
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &data).as_bool()
        }
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.temporary = false;
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }

    pub fn set_tip(&mut self, tip: String) {
        if tip != self.tip {
            self.tip = tip;
            if self.visible {
                let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) };
            }
        }
    }

    /// Reports a problem that the user just caused in the menu.
    pub fn warn(&mut self, text: &str) {
        self.offers_update = false;
        self.notify(text, NIIF_WARNING);
    }

    /// Shows a message about updates, even if the icon is hidden.
    pub fn inform(&mut self, text: &str, offers_update: bool) {
        if !self.visible && !self.temporary {
            self.temporary = self.add();
        }
        self.offers_update = offers_update;
        self.notify(text, NIIF_INFO);
    }

    /// The message was clicked or has disappeared. Returns whether it was about an update.
    pub fn message_closed(&mut self) -> bool {
        if self.temporary {
            self.hide();
        }
        std::mem::take(&mut self.offers_update)
    }

    fn notify(&self, text: &str, kind: NOTIFY_ICON_INFOTIP_FLAGS) {
        let mut data = self.data();
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = kind;
        copy_text(&mut data.szInfoTitle, "TrayTone");
        copy_text(&mut data.szInfo, text);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
    }
}

/// Shows the menu and waits for a choice. Window messages are still dispatched meanwhile.
/// `update` is the version that can be installed.
pub fn show_menu(
    hwnd: HWND,
    x: i32,
    y: i32,
    pulse: bool,
    wheel: bool,
    update: Option<Version>,
) -> Option<Action> {
    use Action::*;
    let check = |on| {
        if on {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        }
    };
    let update = update.map_or_else(
        || t("Nach Updates suchen", "Check for updates").into(),
        |version| {
            tr!(
                "Update auf {version} installieren…",
                "Install update to {version}…"
            )
        },
    );
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (flags, action, text) in [
            (check(pulse), Some(TogglePulse), t("Puls aktiv", "Pulse on")),
            (
                check(wheel),
                Some(ToggleWheel),
                t("Mausrad aktiv", "Mouse wheel on"),
            ),
            (MF_SEPARATOR, None, ""),
            (MF_STRING, Some(PulseNow), t("Puls jetzt", "Pulse now")),
            (MF_STRING, Some(Settings), t("Einstellungen…", "Settings…")),
            (MF_STRING, Some(OpenLog), t("Log öffnen", "Open log")),
            (MF_STRING, Some(Update), &update),
            (MF_SEPARATOR, None, ""),
            (MF_STRING, Some(Quit), t("Beenden", "Quit")),
        ] {
            let _ = AppendMenuW(
                menu,
                flags,
                action.map_or(0, |a| a as usize),
                &HSTRING::from(text),
            );
        }
        let _ = SetMenuDefaultItem(menu, Settings as u32, 0);
        // Without these two calls, the menu would not close on a click elsewhere.
        let _ = SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            x,
            y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        [
            TogglePulse,
            ToggleWheel,
            PulseNow,
            Settings,
            OpenLog,
            Update,
            Quit,
        ]
        .into_iter()
        .find(|&a| a as i32 == choice.0)
    }
}

/// Copies text into a zero-terminated buffer, cutting it off between characters.
fn copy_text(buffer: &mut [u16], text: &str) {
    let mut len = 0;
    for c in text.chars() {
        if len + c.len_utf16() >= buffer.len() {
            break;
        }
        len += c.encode_utf16(&mut buffer[len..]).len();
    }
    buffer[len] = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_at_the_buffer_end() {
        let mut buffer = [9u16; 4];
        copy_text(&mut buffer, "abcdef");
        assert_eq!(buffer, [97, 98, 99, 0]);
        // A surrogate pair is never split.
        copy_text(&mut buffer, "ab\u{1F50A}");
        assert_eq!(buffer[..3], [97, 98, 0]);
    }
}
