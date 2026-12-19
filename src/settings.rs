//! The settings dialog: a native, modeless Win32 dialog from `assets/dialog.rc`.

use std::cell::{Cell, RefCell};
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, CheckDlgButton, EM_SETLIMITTEXT, ICC_BAR_CLASSES, ICC_LINK_CLASS,
    ICC_STANDARD_CLASSES, ICC_UPDOWN_CLASS, INITCOMMONCONTROLSEX, InitCommonControlsEx,
    IsDlgButtonChecked, NM_CLICK, NM_RETURN, NMHDR, TBM_SETPAGESIZE, TBM_SETPOS, TBM_SETRANGEMAX,
    TBM_SETRANGEMIN, TBM_SETTICFREQ, UDACCEL, UDM_SETACCEL, UDM_SETRANGE32,
};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, CBN_SELCHANGE, CreateDialogParamW,
    DestroyWindow, EN_CHANGE, GetDlgItem, GetDlgItemTextW, ICON_BIG, ICON_SMALL, IDCANCEL, IDOK,
    IsDialogMessageW, LoadIconW, MB_ICONWARNING, MSG, MessageBoxW, SW_HIDE, SW_SHOWNORMAL,
    SendDlgItemMessageW, SendMessageW, SetDlgItemTextW, SetForegroundWindow, ShowWindow, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_HSCROLL, WM_INITDIALOG, WM_NEXTDLGCTL, WM_NOTIFY, WM_SETICON,
    WM_USER,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::audio::{self, Report, devices};
use crate::config::{
    self, Config, HiddenDisplay, NoiseColor, Pulse, Range, Signal, Wheel, WheelMode,
};
use crate::lang::{Language, Pair, pick, t, tr};
use crate::resource::*;
use crate::{app, displays, install, lang, log, update};

const TBM_GETPOS: u32 = WM_USER;

const LANGUAGES: [(Pair, Language); 3] = [
    (["Automatisch", "Automatic"], Language::Auto),
    (["Deutsch", "Deutsch"], Language::De),
    (["English", "English"], Language::En),
];

const SIGNALS: [(Pair, Signal, Option<NoiseColor>); 5] = [
    (
        ["Weißes Rauschen", "White noise"],
        Signal::Noise,
        Some(NoiseColor::White),
    ),
    (
        ["Rosa Rauschen", "Pink noise"],
        Signal::Noise,
        Some(NoiseColor::Pink),
    ),
    (
        ["Braunes Rauschen", "Brown noise"],
        Signal::Noise,
        Some(NoiseColor::Brown),
    ),
    (["Sinuston", "Sine tone"], Signal::Sine, None),
    (["WAV-Datei", "WAV file"], Signal::Wav, None),
];

const WHEEL_MODES: [(Pair, WheelMode); 2] = [
    (
        [
            "Lautstärketasten (mit Anzeige)",
            "Volume keys (with display)",
        ],
        WheelMode::Keys,
    ),
    (
        ["Direkt (eigene Schrittweite)", "Direct (own step size)"],
        WheelMode::Direct,
    ),
];

/// A number field with its up-down control and its name for error messages.
struct Number {
    edit: i32,
    spin: i32,
    name: Pair,
    range: Range,
}

const fn number(edit: i32, spin: i32, name: Pair, range: Range) -> Number {
    Number {
        edit,
        spin,
        name,
        range,
    }
}

const INTERVAL: Number = number(
    IDC_INTERVAL,
    IDC_INTERVAL_SPIN,
    ["Intervall", "Interval"],
    config::INTERVAL_MINUTES,
);
const FREQUENCY: Number = number(
    IDC_FREQUENCY,
    IDC_FREQUENCY_SPIN,
    ["Frequenz", "Frequency"],
    config::SINE_HZ,
);
const DURATION: Number = number(
    IDC_DURATION,
    IDC_DURATION_SPIN,
    ["Dauer", "Duration"],
    config::DURATION_MS,
);
const LEAD_IN: Number = number(
    IDC_LEAD_IN,
    IDC_LEAD_IN_SPIN,
    ["Vorlauf", "Lead-in"],
    config::LEAD_IN_MS,
);
const FADE_IN: Number = number(
    IDC_FADE_IN,
    IDC_FADE_IN_SPIN,
    ["Einblenden", "Fade-in"],
    config::FADE_MS,
);
const FADE_OUT: Number = number(
    IDC_FADE_OUT,
    IDC_FADE_OUT_SPIN,
    ["Ausblenden", "Fade-out"],
    config::FADE_MS,
);
const IDLE: Number = number(
    IDC_IDLE_MINUTES,
    IDC_IDLE_SPIN,
    ["Pausieren nach", "Pause after"],
    config::IDLE_MINUTES,
);
const STEP: Number = number(
    IDC_STEP,
    IDC_STEP_SPIN,
    ["Schritt", "Step"],
    config::STEP_PERCENT,
);

pub struct Initial {
    pub config: Config,
    pub autostart: bool,
    pub update: UpdateState,
    pub installed: bool,
}

/// What the update row shows.
pub struct UpdateState {
    pub status: String,
    pub button: String,
    /// Nothing is being searched or downloaded right now.
    pub ready: bool,
}

/// A playback device or a display.
struct Choice {
    id: String,
    name: String,
}

thread_local! {
    static DIALOG: Cell<Option<HWND>> = const { Cell::new(None) };
    /// What the device list shows, in the same order. The first entry means "none".
    static DEVICES: RefCell<Vec<Choice>> = const { RefCell::new(Vec::new()) };
    static DISPLAYS: RefCell<Vec<Choice>> = const { RefCell::new(Vec::new()) };
    /// Set while the code fills in controls, so that this does not count as a user edit.
    static FILLING: Cell<bool> = const { Cell::new(false) };
}

/// Opens the dialog, or brings it to the front if it is already open.
pub fn open(initial: Initial) {
    unsafe {
        if let Some(dialog) = DIALOG.get() {
            let _ = ShowWindow(dialog, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(dialog);
            return;
        }
        let classes = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_BAR_CLASSES | ICC_UPDOWN_CLASS | ICC_LINK_CLASS,
        };
        let _ = InitCommonControlsEx(&classes);
        let template = if lang::english() {
            IDD_SETTINGS_EN
        } else {
            IDD_SETTINGS
        };
        let created = GetModuleHandleW(None).and_then(|module| {
            CreateDialogParamW(
                Some(module.into()),
                PCWSTR(template as usize as *const u16),
                None,
                Some(dialog_proc),
                LPARAM(&raw const initial as isize),
            )
        });
        match created {
            Ok(dialog) => {
                let _ = ShowWindow(dialog, SW_SHOWNORMAL);
                let _ = SetForegroundWindow(dialog);
            }
            Err(e) => log::error(tr!(
                "Einstellungen lassen sich nicht öffnen: {}",
                "Cannot open the settings: {}",
                e.message()
            )),
        }
    }
}

/// Gives the dialog its keyboard handling. Returns true if the message is done.
pub fn is_dialog_message(msg: &MSG) -> bool {
    DIALOG
        .get()
        .is_some_and(|dialog| unsafe { IsDialogMessageW(dialog, msg).as_bool() })
}

/// Follows a change made in the tray menu while the dialog is open.
pub fn sync_switches(config: &Config) {
    if let Some(dialog) = DIALOG.get() {
        set_checked(dialog, IDC_PULSE_ENABLED, config.pulse.enabled);
        set_checked(dialog, IDC_WHEEL_ENABLED, config.wheel.enabled);
    }
}

/// Returns false if the dialog is not open.
pub fn show_update(state: &UpdateState) -> bool {
    let Some(dialog) = DIALOG.get() else {
        return false;
    };
    set_text(dialog, IDC_UPDATE_STATUS, &state.status);
    set_text(dialog, IDC_UPDATE, &state.button);
    enable(dialog, IDC_UPDATE, state.ready);
    true
}

/// The open dialog, as the owner of message boxes.
pub fn window() -> Option<HWND> {
    DIALOG.get()
}

pub fn on_test_done(result: &Result<Report, String>) {
    let Some(dialog) = DIALOG.get() else { return };
    let text = match result {
        Ok(r) if r.muted => t(
            "Abgespielt, aber das Gerät ist in Windows stummgeschaltet.",
            "Played, but the device is muted in Windows.",
        )
        .into(),
        Ok(r) => tr!("Abgespielt auf {}", "Played on {}", r.device),
        Err(e) => e.clone(),
    };
    set_text(dialog, IDC_TEST_STATUS, &text);
    enable(dialog, IDC_TEST, true);
}

unsafe extern "system" fn dialog_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            DIALOG.set(Some(dialog));
            let initial = unsafe { &*(lparam.0 as *const Initial) };
            init(dialog, initial);
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let notification = (wparam.0 >> 16) as u32 & 0xFFFF;
            on_command(dialog, id, notification);
        }
        WM_HSCROLL => {
            show_level(dialog);
            changed(dialog);
        }
        WM_NOTIFY => {
            let header = unsafe { &*(lparam.0 as *const NMHDR) };
            if header.idFrom == IDC_LINK as usize && matches!(header.code, NM_CLICK | NM_RETURN) {
                let url = HSTRING::from(update::PROJECT);
                unsafe { ShellExecuteW(Some(dialog), w!("open"), &url, None, None, SW_SHOWNORMAL) };
            }
        }
        WM_CLOSE => close(dialog),
        WM_DESTROY => {
            DIALOG.set(None);
            DEVICES.take();
            DISPLAYS.take();
        }
        _ => return 0,
    }
    1
}

fn on_command(dialog: HWND, id: i32, notification: u32) {
    match id {
        _ if id == IDOK.0 => {
            if apply(dialog) {
                close(dialog);
            }
        }
        _ if id == IDCANCEL.0 => close(dialog),
        IDC_APPLY => {
            let before = lang::english();
            // The dialog has to be created anew in the other language.
            if apply(dialog) && lang::english() != before {
                close(dialog);
                app::open_settings();
            }
        }
        IDC_RELOAD => {
            let (id, name) = selected_device(dialog);
            fill_devices(dialog, &id, &name);
        }
        IDC_WAV_BROWSE => {
            if let Some(path) = browse_wav(dialog) {
                set_text(dialog, IDC_WAV, &path);
            }
        }
        IDC_TEST => {
            if let Some(config) = read_or_complain(dialog) {
                set_text(
                    dialog,
                    IDC_TEST_STATUS,
                    t("Test-Puls läuft …", "Playing test pulse…"),
                );
                enable(dialog, IDC_TEST, false);
                app::start_test_pulse(config.pulse);
            }
        }
        IDC_UPDATE => app::update_or_check(),
        IDC_INSTALL => {
            // Unsaved changes would be lost with the restart.
            if apply(dialog)
                && let Err(e) = app::start_installer()
            {
                complain(dialog, &e);
            }
        }
        IDC_LANGUAGE | IDC_DEVICE | IDC_SIGNAL | IDC_WHEEL_MODE | IDC_DISPLAY => {
            if notification == CBN_SELCHANGE {
                update_enabled(dialog);
                changed(dialog);
            }
        }
        IDC_AUTOSTART | IDC_TRAY_ICON | IDC_CHECK_UPDATES | IDC_PULSE_ENABLED | IDC_SKIP
        | IDC_IDLE | IDC_WHEEL_ENABLED | IDC_GUARD => {
            update_enabled(dialog);
            changed(dialog);
        }
        _ if notification == EN_CHANGE => changed(dialog),
        _ => {}
    }
}

fn init(dialog: HWND, initial: &Initial) {
    FILLING.set(true);
    unsafe {
        if let Ok(module) = GetModuleHandleW(None)
            && let Ok(icon) = LoadIconW(Some(module.into()), PCWSTR(IDI_APP as usize as *const u16))
        {
            for size in [ICON_SMALL, ICON_BIG] {
                let (size, icon) = (WPARAM(size as usize), LPARAM(icon.0 as isize));
                SendMessageW(dialog, WM_SETICON, Some(size), Some(icon));
            }
        }
    }
    let Pulse {
        enabled,
        device_id,
        device_name,
        interval_minutes,
        signal,
        noise_color,
        sine_hz,
        wav_path,
        duration_ms,
        lead_in_ms,
        fade_in_ms,
        fade_out_ms,
        level_db,
        skip_when_playing,
        pause_when_idle,
        idle_minutes,
    } = &initial.config.pulse;
    let wheel = &initial.config.wheel;

    set_checked(dialog, IDC_AUTOSTART, initial.autostart);
    set_checked(dialog, IDC_TRAY_ICON, initial.config.tray_icon);
    set_checked(dialog, IDC_CHECK_UPDATES, initial.config.check_updates);
    show_update(&initial.update);
    set_text(dialog, IDC_LOCATION, &install::location());
    if initial.installed
        && let Ok(button) = unsafe { GetDlgItem(Some(dialog), IDC_INSTALL) }
    {
        let _ = unsafe { ShowWindow(button, SW_HIDE) };
    }
    set_checked(dialog, IDC_PULSE_ENABLED, *enabled);
    set_checked(dialog, IDC_SKIP, *skip_when_playing);
    set_checked(dialog, IDC_IDLE, *pause_when_idle);
    set_checked(dialog, IDC_WHEEL_ENABLED, wheel.enabled);
    set_checked(dialog, IDC_GUARD, initial.config.hidden_display.enabled);
    for (field, value) in [
        (&INTERVAL, interval_minutes),
        (&FREQUENCY, sine_hz),
        (&DURATION, duration_ms),
        (&LEAD_IN, lead_in_ms),
        (&FADE_IN, fade_in_ms),
        (&FADE_OUT, fade_out_ms),
        (&IDLE, idle_minutes),
        (&STEP, &wheel.step_percent),
    ] {
        let (min, max) = (field.range.min, field.range.max);
        send(
            dialog,
            field.spin,
            UDM_SETRANGE32,
            min as usize,
            max as isize,
        );
        // The millisecond fields have large ranges, so their arrows move in larger steps.
        let accel = UDACCEL {
            nSec: 0,
            nInc: if max >= 10_000 && min < 1000 { 50 } else { 1 },
        };
        send(
            dialog,
            field.spin,
            UDM_SETACCEL,
            1,
            &raw const accel as isize,
        );
        send(dialog, field.edit, EM_SETLIMITTEXT, 6, 0);
        set_text(dialog, field.edit, &value.to_string());
    }
    send(dialog, IDC_WAV, EM_SETLIMITTEXT, 1024, 0);
    set_text(dialog, IDC_WAV, wav_path);

    let current = LANGUAGES
        .iter()
        .position(|(_, language)| *language == initial.config.language);
    fill_combo(
        dialog,
        IDC_LANGUAGE,
        LANGUAGES.iter().map(|l| pick(l.0)),
        current.unwrap_or(0),
    );
    let current = SIGNALS
        .iter()
        .position(|(_, s, color)| s == signal && color.is_none_or(|c| c == *noise_color));
    fill_combo(
        dialog,
        IDC_SIGNAL,
        SIGNALS.iter().map(|s| pick(s.0)),
        current.unwrap_or(0),
    );
    let current = WHEEL_MODES.iter().position(|(_, mode)| *mode == wheel.mode);
    fill_combo(
        dialog,
        IDC_WHEEL_MODE,
        WHEEL_MODES.iter().map(|m| pick(m.0)),
        current.unwrap_or(0),
    );

    let Range { min, max } = config::LEVEL_DB;
    send(dialog, IDC_LEVEL, TBM_SETRANGEMIN, 0, min as isize);
    send(dialog, IDC_LEVEL, TBM_SETRANGEMAX, 0, max as isize);
    send(dialog, IDC_LEVEL, TBM_SETTICFREQ, 10, 0);
    send(dialog, IDC_LEVEL, TBM_SETPAGESIZE, 0, 5);
    send(dialog, IDC_LEVEL, TBM_SETPOS, 1, *level_db as isize);
    show_level(dialog);

    fill_devices(dialog, device_id, device_name);
    fill_displays(dialog, &initial.config.hidden_display);
    update_enabled(dialog);
    enable(dialog, IDC_APPLY, false);
    FILLING.set(false);
}

/// Lists the active devices and selects the given one, even if it is not connected.
fn fill_devices(dialog: HWND, id: &str, name: &str) {
    let found = devices::list().unwrap_or_else(|e| {
        set_text(
            dialog,
            IDC_TEST_STATUS,
            &audio::describe_error(t("Geräte auflisten", "List devices"), &e),
        );
        Vec::new()
    });
    let found = found.into_iter().map(|d| {
        let label = d.name.clone();
        (
            label,
            Choice {
                id: d.id,
                name: d.name,
            },
        )
    });
    let none = t("(kein Gerät gewählt)", "(no device chosen)");
    DEVICES.set(fill_choices(dialog, IDC_DEVICE, none, found, id, name));
}

/// Lists all displays but the main one, because that is where the windows are moved to.
fn fill_displays(dialog: HWND, cfg: &HiddenDisplay) {
    let found = displays::list()
        .into_iter()
        .filter(|d| !d.primary)
        .map(|d| {
            let label = format!("{} ({} × {})", d.name, d.width, d.height);
            (
                label,
                Choice {
                    id: d.id,
                    name: d.name,
                },
            )
        });
    let none = t("(keiner gewählt)", "(none chosen)");
    let choices = fill_choices(dialog, IDC_DISPLAY, none, found, &cfg.id, &cfg.name);
    DISPLAYS.set(choices);
}

/// Fills a list with `none` and the given labels and returns the entries in the same order.
fn fill_choices(
    dialog: HWND,
    list: i32,
    none: &str,
    found: impl Iterator<Item = (String, Choice)>,
    id: &str,
    name: &str,
) -> Vec<Choice> {
    let mut labels = vec![none.to_string()];
    let mut choices = vec![Choice {
        id: String::new(),
        name: String::new(),
    }];
    for (label, choice) in found {
        labels.push(label);
        choices.push(choice);
    }
    let mut selected = 0;
    if !id.is_empty() || !name.is_empty() {
        let pairs = choices
            .iter()
            .skip(1)
            .map(|c| (c.id.as_str(), c.name.as_str()));
        selected = match devices::find(pairs, id, name) {
            Some((i, _)) => i + 1,
            None => {
                let label = if name.is_empty() { id } else { name };
                labels.push(tr!("{label} (nicht verbunden)", "{label} (not connected)"));
                choices.push(Choice {
                    id: id.into(),
                    name: name.into(),
                });
                choices.len() - 1
            }
        };
    }
    fill_combo(dialog, list, labels.iter().map(String::as_str), selected);
    choices
}

fn selected_device(dialog: HWND) -> (String, String) {
    DEVICES.with_borrow(|all| chosen(dialog, IDC_DEVICE, all))
}

fn chosen(dialog: HWND, list: i32, choices: &[Choice]) -> (String, String) {
    choices
        .get(selection(dialog, list))
        .map(|c| (c.id.clone(), c.name.clone()))
        .unwrap_or_default()
}

/// Greys out everything that has no effect with the current choices.
fn update_enabled(dialog: HWND) {
    let signal = SIGNALS[selection(dialog, IDC_SIGNAL).min(SIGNALS.len() - 1)].1;
    let on = |ids: &[i32], enabled| ids.iter().for_each(|&id| enable(dialog, id, enabled));
    on(
        &[IDC_FREQUENCY_LABEL, IDC_FREQUENCY, IDC_FREQUENCY_SPIN],
        signal == Signal::Sine,
    );
    on(
        &[IDC_WAV_LABEL, IDC_WAV, IDC_WAV_BROWSE],
        signal == Signal::Wav,
    );
    on(
        &[IDC_DURATION_LABEL, IDC_DURATION, IDC_DURATION_SPIN],
        signal != Signal::Wav,
    );
    on(
        &[IDC_IDLE_MINUTES, IDC_IDLE_SPIN],
        checked(dialog, IDC_IDLE),
    );
    on(&[IDC_DISPLAY], checked(dialog, IDC_GUARD));
    let direct = selection(dialog, IDC_WHEEL_MODE) == 1;
    on(&[IDC_STEP_LABEL, IDC_STEP, IDC_STEP_SPIN], direct);
}

fn changed(dialog: HWND) {
    if !FILLING.get() {
        enable(dialog, IDC_APPLY, true);
    }
}

fn show_level(dialog: HWND) {
    let level = send(dialog, IDC_LEVEL, TBM_GETPOS, 0, 0);
    set_text(dialog, IDC_LEVEL_TEXT, &format!("{level} dBFS"));
}

/// Reads all fields. The error names the field to correct.
fn read(dialog: HWND) -> Result<Config, (i32, String)> {
    let number = |field: &Number| {
        let Range { min, max } = field.range;
        match text(dialog, field.edit).trim().parse::<i32>() {
            Ok(value) if (min..=max).contains(&value) => Ok(value as u32),
            _ => Err((
                field.edit,
                tr!(
                    "{}: Bitte eine Zahl von {min} bis {max} eingeben.",
                    "{}: Please enter a number from {min} to {max}.",
                    pick(field.name)
                ),
            )),
        }
    };
    let (_, signal, color) = SIGNALS[selection(dialog, IDC_SIGNAL).min(SIGNALS.len() - 1)];
    let (device_id, device_name) = selected_device(dialog);
    let (id, name) = DISPLAYS.with_borrow(|all| chosen(dialog, IDC_DISPLAY, all));
    let config = Config {
        language: LANGUAGES[selection(dialog, IDC_LANGUAGE).min(LANGUAGES.len() - 1)].1,
        tray_icon: checked(dialog, IDC_TRAY_ICON),
        check_updates: checked(dialog, IDC_CHECK_UPDATES),
        pulse: Pulse {
            enabled: checked(dialog, IDC_PULSE_ENABLED),
            device_id,
            device_name,
            interval_minutes: number(&INTERVAL)?,
            signal,
            noise_color: color.unwrap_or(Pulse::default().noise_color),
            sine_hz: number(&FREQUENCY)?,
            wav_path: text(dialog, IDC_WAV).trim().trim_matches('"').into(),
            duration_ms: number(&DURATION)?,
            lead_in_ms: number(&LEAD_IN)?,
            fade_in_ms: number(&FADE_IN)?,
            fade_out_ms: number(&FADE_OUT)?,
            level_db: send(dialog, IDC_LEVEL, TBM_GETPOS, 0, 0) as i32,
            skip_when_playing: checked(dialog, IDC_SKIP),
            pause_when_idle: checked(dialog, IDC_IDLE),
            idle_minutes: number(&IDLE)?,
        },
        wheel: Wheel {
            enabled: checked(dialog, IDC_WHEEL_ENABLED),
            mode: WHEEL_MODES[selection(dialog, IDC_WHEEL_MODE).min(WHEEL_MODES.len() - 1)].1,
            step_percent: number(&STEP)?,
        },
        hidden_display: HiddenDisplay {
            enabled: checked(dialog, IDC_GUARD),
            id,
            name,
        },
    };
    if config.hidden_display.enabled && !config.hidden_display.is_chosen() {
        return Err((
            IDC_DISPLAY,
            t(
                "Fenster zurückholen: Bitte einen Bildschirm wählen.",
                "Bring windows back: Please choose a display.",
            )
            .into(),
        ));
    }
    if signal == Signal::Wav && !Path::new(&config.pulse.wav_path).is_file() {
        return Err((
            IDC_WAV,
            t(
                "WAV-Datei: Bitte eine vorhandene Datei wählen.",
                "WAV file: Please choose an existing file.",
            )
            .into(),
        ));
    }
    Ok(config)
}

fn read_or_complain(dialog: HWND) -> Option<Config> {
    match read(dialog) {
        Ok(config) => Some(config),
        Err((field, message)) => {
            complain(dialog, &message);
            if let Ok(control) = unsafe { GetDlgItem(Some(dialog), field) } {
                let control = WPARAM(control.0 as usize);
                unsafe { SendMessageW(dialog, WM_NEXTDLGCTL, Some(control), Some(LPARAM(1))) };
            }
            None
        }
    }
}

/// Returns false if the settings could not be applied; the user has then been told why.
fn apply(dialog: HWND) -> bool {
    let Some(config) = read_or_complain(dialog) else {
        return false;
    };
    match app::apply_settings(config, checked(dialog, IDC_AUTOSTART)) {
        Ok(()) => {
            enable(dialog, IDC_APPLY, false);
            true
        }
        Err(e) => {
            complain(dialog, &e);
            false
        }
    }
}

fn complain(dialog: HWND, message: &str) {
    let message = HSTRING::from(message);
    unsafe { MessageBoxW(Some(dialog), &message, w!("TrayTone"), MB_ICONWARNING) };
}

fn close(dialog: HWND) {
    let _ = unsafe { DestroyWindow(dialog) };
}

fn browse_wav(dialog: HWND) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let filter = HSTRING::from(t(
        "WAV-Dateien (*.wav)\0*.wav\0Alle Dateien\0*.*\0",
        "WAV files (*.wav)\0*.wav\0All files\0*.*\0",
    ));
    let mut request = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: dialog,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let chosen = unsafe { GetOpenFileNameW(&mut request) }.as_bool();
    chosen.then(|| from_utf16(&buffer))
}

fn fill_combo<'a>(dialog: HWND, id: i32, items: impl Iterator<Item = &'a str>, selected: usize) {
    send(dialog, id, CB_RESETCONTENT, 0, 0);
    for item in items {
        let item = HSTRING::from(item);
        send(dialog, id, CB_ADDSTRING, 0, item.as_ptr() as isize);
    }
    send(dialog, id, CB_SETCURSEL, selected, 0);
}

fn selection(dialog: HWND, id: i32) -> usize {
    usize::try_from(send(dialog, id, CB_GETCURSEL, 0, 0)).unwrap_or(0)
}

fn send(dialog: HWND, id: i32, message: u32, wparam: usize, lparam: isize) -> isize {
    let LRESULT(result) =
        unsafe { SendDlgItemMessageW(dialog, id, message, WPARAM(wparam), LPARAM(lparam)) };
    result
}

fn set_text(dialog: HWND, id: i32, text: &str) {
    let _ = unsafe { SetDlgItemTextW(dialog, id, &HSTRING::from(text)) };
}

fn text(dialog: HWND, id: i32) -> String {
    let mut buffer = [0u16; 1025];
    unsafe { GetDlgItemTextW(dialog, id, &mut buffer) };
    from_utf16(&buffer)
}

fn from_utf16(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn checked(dialog: HWND, id: i32) -> bool {
    unsafe { IsDlgButtonChecked(dialog, id) == BST_CHECKED.0 }
}

fn set_checked(dialog: HWND, id: i32, on: bool) {
    let state = if on { BST_CHECKED } else { BST_UNCHECKED };
    let _ = unsafe { CheckDlgButton(dialog, id, state) };
}

fn enable(dialog: HWND, id: i32, on: bool) {
    if let Ok(control) = unsafe { GetDlgItem(Some(dialog), id) } {
        let _ = unsafe { EnableWindow(control, on) };
    }
}
