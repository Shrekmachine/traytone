//! The notification area icon and its menu, directly on top of `Shell_NotifyIconW`.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFY_ICON_INFOTIP_FLAGS, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, DestroyIcon, DestroyMenu, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadImageW, MF_BYCOMMAND, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    PostMessageW, SM_CXSMICON, SetForegroundWindow, SetMenuDefaultItem, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
};
use windows::core::{HSTRING, PCWSTR};

use crate::accent::{self, Color};
use crate::audio::devices::Device;
use crate::lang::{t, tr};
use crate::resource::IDI_APP;
use crate::update::Version;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Make the playback device at this position the Windows default.
    Output(usize),
    TogglePulse,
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
    /// The program icon.
    original: HICON,
    size: i32,
    accent: Option<Color>,
    /// The program icon in the accent colour.
    tinted: Option<HICON>,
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
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) };
        let icon = unsafe {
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
        let mut tray = Self {
            hwnd,
            message,
            original: icon.map(|h| HICON(h.0)).unwrap_or_default(),
            size,
            accent: None,
            tinted: None,
            tip: String::new(),
            visible: false,
            temporary: false,
            offers_update: false,
        };
        tray.follow_accent();
        tray
    }

    /// Draws the icon in the current accent colour of Windows.
    pub fn follow_accent(&mut self) {
        let accent = accent::color();
        if accent == self.accent {
            return;
        }
        self.accent = accent;
        let tinted = accent.and_then(|color| accent::tint(self.original, self.size, color));
        let old = std::mem::replace(&mut self.tinted, tinted);
        if self.visible || self.temporary {
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) };
        }
        if let Some(old) = old {
            let _ = unsafe { DestroyIcon(old) };
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: self.message,
            hIcon: self.tinted.unwrap_or(self.original),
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
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            if let Some(icon) = self.tinted {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

/// Shows the menu and waits for a choice. Window messages are still dispatched meanwhile.
/// `update` is the version that can be installed.
pub fn show_menu(
    hwnd: HWND,
    x: i32,
    y: i32,
    outputs: &[Device],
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
    let mut items: Vec<(_, Option<Action>, String)> = Vec::new();
    for (i, device) in outputs.iter().enumerate() {
        // A single "&" would underline the next letter.
        items.push((MF_STRING, Some(Output(i)), device.name.replace('&', "&&")));
    }
    if outputs.is_empty() {
        let text = t("Kein Ausgabegerät", "No playback device");
        items.push((MF_STRING | MF_GRAYED, None, text.into()));
    }
    items.push((MF_SEPARATOR, None, String::new()));
    items.extend(
        [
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
        ]
        .map(|(flags, action, text)| (flags, action, text.to_string())),
    );
    // An entry's command ID is its position, counted from 1. 0 means that nothing was chosen.
    let id = |action| {
        items
            .iter()
            .position(|i| i.1 == Some(action))
            .map(|i| i as u32 + 1)
    };
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (i, (flags, _, text)) in items.iter().enumerate() {
            let _ = AppendMenuW(menu, *flags, i + 1, &HSTRING::from(text));
        }
        if let Some(current) = outputs.iter().position(|d| d.is_default)
            && let (Some(first), Some(current)) = (id(Output(0)), id(Output(current)))
        {
            let last = outputs.len() as u32;
            let _ = CheckMenuRadioItem(menu, first, last, current, MF_BYCOMMAND.0);
        }
        if let Some(settings) = id(Settings) {
            let _ = SetMenuDefaultItem(menu, settings, 0);
        }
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
        let chosen = usize::try_from(choice.0).ok()?.checked_sub(1)?;
        items.get(chosen)?.1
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
