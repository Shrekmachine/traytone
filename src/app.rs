//! The resident part: hidden window, message loop, timers, power events, single instance.
//!
//! All state lives on the main thread. The window procedure only reacts to posted messages:
//! anything Windows sends synchronously is posted back to the own queue first, so a handler can
//! never be interrupted by another one while it holds the state.

use std::cell::{Cell, RefCell};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::Console::GetConsoleProcessList;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{CreateMutexW, DETACHED_PROCESS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::Shell::{
    NIN_BALLOONTIMEOUT, NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW,
    DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW, GetWindowThreadProcessId, IDYES,
    KillTimer, MB_ICONQUESTION, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MSG, MessageBoxW,
    PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PostMessageW, PostQuitMessage, RegisterClassExW,
    RegisterWindowMessageW, SW_SHOWNORMAL, SetTimer, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_CONTEXTMENU, WM_DESTROY, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_LBUTTONDBLCLK,
    WM_POWERBROADCAST, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::audio::devices::{self, Device, Notifications};
use crate::audio::{self, Com};
use crate::config::{self, Config, Pulse};
use crate::displays::Guard;
use crate::lang::{t, tr};
use crate::tray::{self, Action, Tray};
use crate::update::{self, Version};
use crate::wheel::{Hook, Notches, Volume};
use crate::{autostart, install, lang, log, settings};

pub const CLASS_NAME: PCWSTR = w!("TrayToneWindow");

const MSG_TRAY: u32 = WM_APP + 1;
const MSG_WHEEL: u32 = WM_APP + 2;
const MSG_DEVICES: u32 = WM_APP + 3;
const MSG_PULSE_DONE: u32 = WM_APP + 4;
const MSG_SHOW_SETTINGS: u32 = WM_APP + 5;
const MSG_RESUMED: u32 = WM_APP + 6;
const MSG_TASKBAR_CREATED: u32 = WM_APP + 7;
const MSG_UPDATE: u32 = WM_APP + 8;
const MSG_DISPLAYS: u32 = WM_APP + 9;
const MSG_COLORS: u32 = WM_APP + 10;

const TIMER_PULSE: usize = 1;
const TIMER_DEVICES: usize = 2;
const TIMER_TRAY: usize = 3;
const TIMER_UPDATE: usize = 4;
/// Started by the window events.
const TIMER_WINDOWS: usize = 5;
const TIMER_WINDOWS_LATE: usize = 6;
const TIMER_DISPLAYS: usize = 7;
const TIMER_COLORS: usize = 8;

const FIRST_PULSE: Duration = Duration::from_secs(2);
const SOON: Duration = Duration::from_millis(500);
/// HDMI devices need a moment to come back after the PC wakes up.
const AFTER_RESUME: Duration = Duration::from_secs(3);
/// How often to look for user input while paused.
const IDLE_POLL: Duration = Duration::from_secs(10);
/// Plugging in one device causes a burst of notifications.
const DEVICES_SETTLE: Duration = Duration::from_millis(1500);
/// Windows itself moves windows back first after a display returned.
const DISPLAYS_SETTLE: Duration = Duration::from_secs(2);
/// Some programs restore their old position only after a while.
const SECOND_LOOK: Duration = Duration::from_millis(1500);
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// Leaves sign-in alone and gives the network time to come up.
const FIRST_UPDATE_CHECK: Duration = Duration::from_secs(60);
/// Timers stand still during sleep, so the daily check looks at the clock every hour. That is
/// also the pause after a failed check.
const UPDATE_POLL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Timer,
    Menu,
    /// From the settings dialog, with its unsaved values.
    Test,
}

struct Finished {
    trigger: Trigger,
    result: Result<audio::Report, String>,
}

/// Results of pulse threads, announced by `MSG_PULSE_DONE`.
static FINISHED: Mutex<Vec<Finished>> = Mutex::new(Vec::new());

enum UpdateEvent {
    Checked {
        manual: bool,
        result: Result<Option<Version>, String>,
    },
    Installed {
        version: Version,
        result: Result<(), String>,
    },
}

/// Results of the update thread, announced by `MSG_UPDATE`.
static UPDATE_EVENTS: Mutex<Vec<UpdateEvent>> = Mutex::new(Vec::new());

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// Set after an update: start the new EXE at the end.
    static RESTART: Cell<bool> = const { Cell::new(false) };
    /// The question whether to update is on the screen.
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the application state. Must not be nested.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

struct App {
    hwnd: HWND,
    config: Config,
    config_path: PathBuf,
    tray: Tray,
    hook: Option<Hook>,
    notches: Notches,
    volume: Volume,
    guard: Option<Guard>,
    _notifications: Option<Notifications>,
    /// A timer or menu pulse is playing right now.
    pulsing: bool,
    /// The timer fired meanwhile, e.g. after a new device was chosen.
    due_again: bool,
    /// Failed attempts in a row.
    failures: u32,
    last_error: String,
    idle: bool,
    /// Whether the configured device was there the last time we looked.
    device_present: Option<bool>,
    found_by_name: bool,
    muted: bool,
    /// A newer release.
    update: Option<Version>,
    /// What the update thread is doing.
    updating: Option<&'static str>,
    /// Outcome of the last check or installation for the dialog.
    update_status: String,
    update_error: String,
}

/// Starts the resident program. `config` is set if it is not the default file.
pub fn run(config: Option<&Path>) -> Result<(), String> {
    // Started from a terminal: continue without it, so the prompt returns at once and closing
    // the terminal does not end TrayTone.
    if unsafe { GetConsoleProcessList(&mut [0; 1]) } > 0 {
        return detach();
    }
    log::init(config::data_dir().join("traytone.log"));
    std::panic::set_hook(Box::new(|info| {
        log::error(tr!("Interner Fehler: {info}", "Internal error: {info}"))
    }));
    let result = run_resident(config);
    if let Err(e) = &result {
        log::error(e);
    }
    result
}

fn detach() -> Result<(), String> {
    std::env::current_exe()
        .and_then(|exe| {
            std::process::Command::new(exe)
                .args(std::env::args_os().skip(1))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(DETACHED_PROCESS.0)
                .spawn()
        })
        .map(drop)
        .map_err(|e| {
            tr!(
                "Start im Hintergrund fehlgeschlagen: {e}",
                "Could not start in the background: {e}"
            )
        })
}

fn run_resident(config: Option<&Path>) -> Result<(), String> {
    let Some(instance_lock) = lock_single_instance()? else {
        show_running_instance();
        return Ok(());
    };
    let config_path = config.map_or_else(config::default_path, Path::to_path_buf);
    log::info(tr!(
        "TrayTone {} gestartet",
        "TrayTone {} started",
        env!("CARGO_PKG_VERSION")
    ));
    log::info(install::location());
    let loaded = config::load(&config_path);
    loaded.warnings.iter().for_each(log::warn);
    if loaded.missing {
        match loaded.config.save(&config_path) {
            Ok(()) => log::info(t(
                "Config mit Standardwerten angelegt",
                "Created config with default values",
            )),
            Err(e) => log::error(tr!(
                "Config nicht schreibbar: {e}",
                "Cannot write config: {e}"
            )),
        }
    }

    let _com = Com::init(COINIT_APARTMENTTHREADED);
    let instance = unsafe { GetModuleHandleW(None) }
        .map_err(|e| e.message())?
        .into();
    let hwnd =
        create_window(instance).map_err(|e| tr!("Fenster: {}", "Window: {}", e.message()))?;
    // Needed on PCs with modern standby, where the plain broadcast does not arrive.
    let _ =
        unsafe { RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE) };
    let notifications = Notifications::register(hwnd, MSG_DEVICES)
        .map_err(|e| {
            log::error(audio::describe_error(
                t("Geräteänderungen", "Device changes"),
                &e,
            ))
        })
        .ok();

    let mut app = App {
        hwnd,
        config: loaded.config,
        config_path,
        tray: Tray::new(hwnd, instance, MSG_TRAY),
        hook: None,
        notches: Notches::default(),
        volume: Volume::default(),
        guard: None,
        _notifications: notifications,
        pulsing: false,
        due_again: false,
        failures: 0,
        last_error: String::new(),
        idle: false,
        device_present: None,
        found_by_name: false,
        muted: false,
        update: None,
        updating: None,
        update_status: format!("Version {}", Version::current()),
        update_error: String::new(),
    };
    app.update_hook();
    app.update_guard();
    app.update_tip();
    app.update_tray_icon();
    if update::was_updated() {
        install::refresh_version();
        let text = tr!(
            "TrayTone ist jetzt auf Version {}.",
            "TrayTone has been updated to version {}.",
            Version::current()
        );
        app.tray.inform(&text, false);
    }
    app.set_timer(TIMER_UPDATE, FIRST_UPDATE_CHECK);
    if app.config.pulse.enabled {
        app.schedule(FIRST_PULSE);
        if !app.config.pulse.has_device() {
            log::warn(t(
                "Kein Gerät gewählt, der Puls ruht bis zur Auswahl in den Einstellungen",
                "No device chosen, the pulse waits until you choose one in the settings",
            ));
        }
    }
    APP.set(Some(app));

    if loaded.missing {
        open_settings();
    }
    message_loop();
    // Removes the tray icon and the hook.
    drop(APP.take());
    log::info(t("TrayTone beendet", "TrayTone stopped"));
    if RESTART.get() {
        // Otherwise the new version would take this one for a running instance.
        let _ = unsafe { CloseHandle(instance_lock) };
        return update::restart();
    }
    Ok(())
}

fn message_loop() {
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if !settings::is_dialog_message(&msg) {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// `None` if another instance is already running. The handle lives as long as the process.
fn lock_single_instance() -> Result<Option<HANDLE>, String> {
    unsafe {
        let handle = CreateMutexW(None, false, w!("Local\\TrayTone")).map_err(|e| e.message())?;
        Ok((GetLastError() != ERROR_ALREADY_EXISTS).then_some(handle))
    }
}

fn show_running_instance() {
    // The other instance may itself have just been started.
    for _ in 0..20 {
        unsafe {
            if let Ok(hwnd) = FindWindowW(CLASS_NAME, None) {
                let mut process = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(hwnd), MSG_SHOW_SETTINGS, WPARAM(0), LPARAM(0));
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn create_window(instance: HINSTANCE) -> windows::core::Result<HWND> {
    unsafe {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        RegisterClassExW(&class);
        // A hidden top-level window: message-only windows do not receive broadcasts.
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("TrayTone"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let post = |message| {
        let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) };
    };
    match message {
        MSG_TRAY => on_tray(hwnd, wparam, lparam),
        MSG_WHEEL => {
            with(|app| app.on_wheel(wparam.0 as isize as i32));
        }
        MSG_DEVICES => {
            with(App::on_devices_changed);
        }
        MSG_PULSE_DONE => on_pulse_done(),
        MSG_SHOW_SETTINGS => open_settings(),
        MSG_UPDATE => on_update_events(hwnd),
        MSG_RESUMED => {
            with(App::on_resumed);
        }
        MSG_COLORS => {
            // One change causes several messages.
            with(|app| app.set_timer(TIMER_COLORS, SOON));
        }
        MSG_DISPLAYS => {
            with(App::on_displays_changed);
        }
        MSG_TASKBAR_CREATED => {
            with(App::update_tray_icon);
        }
        WM_TIMER => {
            // All timers are one-shot.
            let _ = unsafe { KillTimer(Some(hwnd), wparam.0) };
            with(|app| match wparam.0 {
                TIMER_PULSE => app.on_pulse_timer(),
                TIMER_DEVICES => app.check_device(),
                TIMER_TRAY => app.update_tray_icon(),
                TIMER_UPDATE => app.on_update_timer(),
                TIMER_WINDOWS => app.on_windows_changed(),
                TIMER_WINDOWS_LATE => app.sweep(),
                TIMER_DISPLAYS => app.on_displays_settled(),
                TIMER_COLORS => app.tray.follow_accent(),
                _ => {}
            });
        }
        WM_POWERBROADCAST => {
            if matches!(
                wparam.0 as u32,
                PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
            ) {
                post(MSG_RESUMED);
            }
            return LRESULT(1);
        }
        WM_DISPLAYCHANGE => post(MSG_DISPLAYS),
        WM_DWMCOLORIZATIONCOLORCHANGED | WM_SETTINGCHANGE => post(MSG_COLORS),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ if message == taskbar_created_message() => post(MSG_TASKBAR_CREATED),
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Broadcast by Explorer after it (re)started; the icon has to be added again.
fn taskbar_created_message() -> u32 {
    thread_local! {
        static ID: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    }
    ID.with(|id| *id)
}

fn on_tray(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
    match lparam.0 as u32 & 0xFFFF {
        WM_LBUTTONDBLCLK | KEY_SELECT => open_settings(),
        NIN_BALLOONUSERCLICK => {
            if with(|app| app.tray.message_closed()) == Some(true) {
                update_or_check();
            }
        }
        NIN_BALLOONTIMEOUT => {
            with(|app| app.tray.message_closed());
        }
        WM_CONTEXTMENU => {
            // Screen coordinates, negative on monitors left of or above the main one.
            let x = i32::from(wparam.0 as u16 as i16);
            let y = i32::from((wparam.0 >> 16) as u16 as i16);
            let Some((pulse, wheel, update)) = with(|app| {
                let config = &app.config;
                (config.pulse.enabled, config.wheel.enabled, app.update)
            }) else {
                return;
            };
            let outputs = devices::list().unwrap_or_else(|e| {
                log::warn(audio::describe_error(
                    t("Geräte auflisten", "List devices"),
                    &e,
                ));
                Vec::new()
            });
            if let Some(action) = tray::show_menu(hwnd, x, y, &outputs, pulse, wheel, update) {
                on_menu(hwnd, action, &outputs);
            }
        }
        _ => {}
    }
}

fn on_menu(hwnd: HWND, action: Action, outputs: &[Device]) {
    match action {
        Action::Output(i) => {
            if let Some(device) = outputs.get(i).filter(|d| !d.is_default) {
                choose_output(device);
            }
        }
        Action::TogglePulse => toggle(|c| c.pulse.enabled = !c.pulse.enabled),
        Action::ToggleWheel => toggle(|c| c.wheel.enabled = !c.wheel.enabled),
        Action::PulseNow => {
            with(|app| {
                if !app.pulsing {
                    let cfg = app.config.pulse.clone();
                    app.start_pulse(cfg, Trigger::Menu);
                }
            });
        }
        Action::Settings => open_settings(),
        Action::OpenLog => {
            let path = HSTRING::from(config::data_dir().join("traytone.log").as_path());
            unsafe { ShellExecuteW(Some(hwnd), w!("open"), &path, None, None, SW_SHOWNORMAL) };
        }
        Action::Update => update_or_check(),
        Action::Quit => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn choose_output(device: &Device) {
    match devices::set_default(&device.id) {
        Ok(()) => log::info(tr!("Ausgabegerät: {}", "Playback device: {}", device.name)),
        Err(e) => {
            let text =
                audio::describe_error(t("Ausgabegerät wechseln", "Change the playback device"), &e);
            log::warn(&text);
            with(|app| app.tray.warn(&text));
        }
    }
}

fn toggle(change: impl FnOnce(&mut Config)) {
    let result = with(|app| {
        let mut config = app.config.clone();
        change(&mut config);
        app.apply(config.clone()).map(|()| config)
    });
    match result {
        Some(Ok(config)) => settings::sync_switches(&config),
        Some(Err(e)) => {
            with(|app| app.tray.warn(&e));
        }
        None => {}
    }
}

pub fn open_settings() {
    if let Some(state) = with(|app| settings::Initial {
        config: app.config.clone(),
        autostart: autostart::is_enabled(app.custom_config()),
        update: app.update_state(),
        installed: install::is_installed(),
    }) {
        settings::open(state);
    }
}

/// Called by the dialog for OK and Apply.
pub fn apply_settings(config: Config, autostart: bool) -> Result<(), String> {
    with(|app| {
        app.apply(config)?;
        if autostart != autostart::is_enabled(app.custom_config()) {
            autostart::set(autostart, app.custom_config())?;
            log::info(tr!(
                "Autostart {}",
                "Start with Windows {}",
                on_off(autostart)
            ));
        }
        Ok(())
    })
    .unwrap_or(Ok(()))
}

/// Called by the dialog. The installer ends this process and starts the installed EXE.
pub fn start_installer() -> Result<(), String> {
    with(|app| install::start_installer(app.custom_config())).unwrap_or(Ok(()))
}

/// Called by the dialog; the result arrives through [`settings::on_test_done`].
pub fn start_test_pulse(cfg: Pulse) {
    with(|app| app.start_pulse(cfg, Trigger::Test));
}

/// From the menu, the dialog or a click on the message: installs a known update after asking,
/// otherwise looks for one.
pub fn update_or_check() {
    let Some((update, busy)) = with(|app| (app.update, app.updating.is_some())) else {
        return;
    };
    if busy || ASKING.get() {
        return;
    }
    let Some(version) = update else {
        with(|app| app.start_update_check(true));
        show_update_state();
        return;
    };
    let text = tr!(
        "TrayTone {version} ist verfügbar, installiert ist {}.\n\nJetzt herunterladen und installieren? TrayTone startet dabei neu.\n\nWas sich geändert hat: {}",
        "TrayTone {version} is available, you have {}.\n\nDownload and install it now? TrayTone will restart.\n\nWhat has changed: {}",
        Version::current(),
        update::RELEASES
    );
    ASKING.set(true);
    let flags = MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND;
    let owner = settings::window();
    let answer = unsafe { MessageBoxW(owner, &HSTRING::from(text), w!("TrayTone"), flags) };
    ASKING.set(false);
    if answer == IDYES {
        with(|app| app.start_install(version));
        show_update_state();
    }
}

/// Returns false if the dialog is not open.
fn show_update_state() -> bool {
    with(|app| app.update_state()).is_some_and(|state| settings::show_update(&state))
}

fn on_update_events(hwnd: HWND) {
    let events = std::mem::take(&mut *UPDATE_EVENTS.lock().unwrap_or_else(|e| e.into_inner()));
    for event in events {
        match event {
            UpdateEvent::Checked { manual, result } => {
                let message = with(|app| app.on_update_checked(manual, result)).flatten();
                let in_dialog = show_update_state();
                // Whoever pressed the button in the dialog already sees the result there.
                if let Some((text, offer)) = message.filter(|_| !(manual && in_dialog)) {
                    with(|app| app.tray.inform(&text, offer));
                }
            }
            UpdateEvent::Installed { version, result } => match result {
                Ok(()) => {
                    log::info(tr!(
                        "Update auf {version} installiert, Neustart",
                        "Update to {version} installed, restarting"
                    ));
                    RESTART.set(true);
                    let _ = unsafe { DestroyWindow(hwnd) };
                }
                Err(e) => {
                    log::error(tr!(
                        "Update auf {version} fehlgeschlagen: {e}",
                        "Update to {version} failed: {e}"
                    ));
                    with(|app| {
                        app.updating = None;
                        app.update_status = t("Update fehlgeschlagen", "Update failed").into();
                    });
                    show_update_state();
                    let text = HSTRING::from(tr!(
                        "Das Update ist fehlgeschlagen.\n\n{e}",
                        "The update failed.\n\n{e}"
                    ));
                    let flags = MB_ICONWARNING | MB_SETFOREGROUND;
                    unsafe { MessageBoxW(settings::window(), &text, w!("TrayTone"), flags) };
                }
            },
        }
    }
}

fn on_pulse_done() {
    let finished = std::mem::take(&mut *FINISHED.lock().unwrap_or_else(|e| e.into_inner()));
    for f in finished {
        if f.trigger == Trigger::Test {
            settings::on_test_done(&f.result);
        } else {
            with(|app| app.on_pulse_done(f));
        }
    }
}

impl App {
    /// The config path if it was given on the command line.
    fn custom_config(&self) -> Option<&Path> {
        (self.config_path != config::default_path()).then_some(&self.config_path)
    }

    /// Saves a new configuration and puts it into effect at once.
    fn apply(&mut self, new: Config) -> Result<(), String> {
        new.save(&self.config_path)
            .map_err(|e| tr!("Config nicht schreibbar: {e}", "Cannot write config: {e}"))?;
        let old = std::mem::replace(&mut self.config, new);
        if old.language != self.config.language {
            lang::set(self.config.language);
            self.update_status = self.update.map_or_else(
                || format!("Version {}", Version::current()),
                |version| {
                    tr!(
                        "Version {version} ist verfügbar",
                        "Version {version} is available"
                    )
                },
            );
        }
        let (before, now) = (&old.pulse, &self.config.pulse);
        if before != now {
            let same_device =
                before.device_id == now.device_id && before.device_name == now.device_name;
            let delay = if before.enabled && same_device && self.failures == 0 {
                self.interval()
            } else {
                SOON
            };
            if before.enabled != now.enabled {
                log::info(tr!("Puls {}", "Pulse {}", on_off(now.enabled)));
            }
            if !same_device {
                log::info(tr!("Gerät: {}", "Device: {}", now.device_name));
                self.device_present = None;
                self.found_by_name = false;
            }
            self.failures = 0;
            self.last_error.clear();
            self.idle = false;
            if self.config.pulse.enabled {
                self.schedule(delay);
            } else {
                let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_PULSE) };
            }
        }
        if old.tray_icon != self.config.tray_icon {
            self.update_tray_icon();
            log::info(tr!(
                "Symbol im Infobereich {}",
                "Notification area icon {}",
                on_off(self.config.tray_icon)
            ));
        }
        if old.check_updates != self.config.check_updates {
            log::info(tr!(
                "Tägliche Update-Suche {}",
                "Daily update check {}",
                on_off(self.config.check_updates)
            ));
            if self.config.check_updates {
                self.set_timer(TIMER_UPDATE, SOON);
            }
        }
        if old.wheel.enabled != self.config.wheel.enabled {
            self.update_hook();
            log::info(tr!(
                "Mausrad {}",
                "Mouse wheel {}",
                on_off(self.config.wheel.enabled)
            ));
        }
        if old.hidden_display != self.config.hidden_display {
            self.update_guard();
            log::info(tr!(
                "Fenster zurückholen {}",
                "Bring windows back {}",
                on_off(self.config.hidden_display.enabled)
            ));
        }
        self.update_tip();
        Ok(())
    }

    fn interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.config.pulse.interval_minutes) * 60)
    }

    fn set_timer(&self, id: usize, delay: Duration) {
        unsafe { SetTimer(Some(self.hwnd), id, delay.as_millis() as u32, None) };
    }

    /// Plans the next pulse and replaces an earlier plan.
    fn schedule(&self, delay: Duration) {
        self.set_timer(TIMER_PULSE, delay);
    }

    fn update_tray_icon(&mut self) {
        if !self.config.tray_icon {
            self.tray.hide();
        } else if !self.tray.show() {
            self.set_timer(TIMER_TRAY, Duration::from_secs(2));
        }
    }

    fn update_hook(&mut self) {
        // Remove the old hook first; only one can be active.
        self.hook = None;
        if self.config.wheel.enabled {
            match Hook::install(self.hwnd, MSG_WHEEL) {
                Ok(hook) => self.hook = Some(hook),
                Err(e) => log::error(tr!(
                    "Mausrad-Hook nicht installierbar: {e}",
                    "Cannot install the mouse wheel hook: {e}"
                )),
            }
        }
    }

    fn update_guard(&mut self) {
        // Remove the old hooks first.
        self.guard = None;
        let cfg = &self.config.hidden_display;
        if cfg.enabled && cfg.is_chosen() {
            self.guard = Some(Guard::new(self.hwnd, TIMER_WINDOWS, cfg));
            self.set_timer(TIMER_WINDOWS, SOON);
        }
    }

    fn sweep(&mut self) {
        if let Some(guard) = &mut self.guard {
            guard.sweep();
        }
    }

    fn on_windows_changed(&mut self) {
        self.sweep();
        if self.guard.is_some() {
            self.set_timer(TIMER_WINDOWS_LATE, SECOND_LOOK);
        }
    }

    fn on_displays_changed(&mut self) {
        if let Some(guard) = &mut self.guard {
            guard.pause();
            self.set_timer(TIMER_DISPLAYS, DISPLAYS_SETTLE);
        }
    }

    fn on_displays_settled(&mut self) {
        if let Some(guard) = &mut self.guard {
            guard.find_display(&self.config.hidden_display);
        }
        self.on_windows_changed();
    }

    fn update_tip(&mut self) {
        let cfg = &self.config;
        let pulse = if !cfg.pulse.enabled {
            t("aus", "off")
        } else if !cfg.pulse.has_device() {
            t("kein Gerät gewählt", "no device chosen")
        } else if self.failures > 0 {
            t("Gerät nicht erreichbar", "device not available")
        } else if self.idle {
            t("pausiert", "paused")
        } else {
            t("an", "on")
        };
        let wheel = on_off(cfg.wheel.enabled);
        self.tray.set_tip(tr!(
            "TrayTone\nPuls: {pulse}\nMausrad: {wheel}",
            "TrayTone\nPulse: {pulse}\nMouse wheel: {wheel}"
        ));
    }

    fn on_wheel(&mut self, delta: i32) {
        let notches = self.notches.add(delta);
        if notches != 0
            && let Err(e) = self.volume.change(notches, &self.config.wheel)
        {
            log::warn(audio::describe_error(t("Lautstärke", "Volume"), &e));
        }
    }

    fn on_devices_changed(&mut self) {
        self.volume.forget_device();
        self.set_timer(TIMER_DEVICES, DEVICES_SETTLE);
    }

    /// Notices when the configured device disappears or returns.
    fn check_device(&mut self) {
        let cfg = &self.config.pulse;
        if !cfg.enabled || !cfg.has_device() {
            return;
        }
        let Ok(found) = audio::find_configured(cfg) else {
            return;
        };
        let present = found.is_some();
        // A failed pulse already showed that the device was gone.
        let before = self.device_present.unwrap_or(self.failures == 0);
        self.device_present = Some(present);
        if present != before {
            if present {
                log::info(tr!(
                    "Gerät wieder da: {}",
                    "Device is back: {}",
                    cfg.device_name
                ));
                self.schedule(SOON);
            } else {
                log::warn(tr!(
                    "Gerät getrennt: {}",
                    "Device disconnected: {}",
                    cfg.device_name
                ));
            }
        }
    }

    fn on_resumed(&mut self) {
        log::info(t("PC ist aufgewacht", "PC woke up"));
        self.volume.forget_device();
        // Windows may have dropped a hook that could not answer in time.
        self.update_hook();
        self.failures = 0;
        if self.config.pulse.enabled {
            self.schedule(AFTER_RESUME);
        }
    }

    fn on_pulse_timer(&mut self) {
        let cfg = &self.config.pulse;
        // Without a device there is nothing to do until the settings change.
        if !cfg.enabled || !cfg.has_device() {
            return;
        }
        if self.pulsing {
            self.due_again = true;
            return;
        }
        let idle = cfg.pause_when_idle
            && idle_time() >= Duration::from_secs(u64::from(cfg.idle_minutes) * 60);
        if idle != self.idle {
            self.idle = idle;
            log::info(if idle {
                t("Keine Eingabe, Puls pausiert", "No input, pulse paused")
            } else {
                t(
                    "Wieder Eingabe, Puls läuft weiter",
                    "Input again, pulse continues",
                )
            });
            self.update_tip();
        }
        if idle {
            self.schedule(IDLE_POLL);
        } else {
            let cfg = self.config.pulse.clone();
            self.start_pulse(cfg, Trigger::Timer);
        }
    }

    fn on_update_timer(&mut self) {
        update::clean_up();
        if !self.config.check_updates {
            return;
        }
        let wait = update::due_in();
        if wait.is_zero() && self.updating.is_none() {
            self.start_update_check(false);
        }
        let next = if wait.is_zero() { UPDATE_POLL } else { wait };
        self.set_timer(TIMER_UPDATE, next.min(UPDATE_POLL));
    }

    fn start_update_check(&mut self, manual: bool) {
        self.start_update_thread(t("Suche läuft …", "Checking…"), move || {
            UpdateEvent::Checked {
                manual,
                result: update::check(),
            }
        });
    }

    fn start_install(&mut self, version: Version) {
        log::info(tr!(
            "Update auf {version} wird geladen",
            "Downloading update to {version}"
        ));
        self.start_update_thread(
            t("Update wird geladen …", "Downloading update…"),
            move || UpdateEvent::Installed {
                version,
                result: update::install(version),
            },
        );
    }

    fn start_update_thread(
        &mut self,
        status: &'static str,
        work: impl FnOnce() -> UpdateEvent + Send + 'static,
    ) {
        let hwnd = self.hwnd.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                let event = work();
                UPDATE_EVENTS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(event);
                let hwnd = HWND(hwnd as *mut _);
                let _ = unsafe { PostMessageW(Some(hwnd), MSG_UPDATE, WPARAM(0), LPARAM(0)) };
            });
        match spawned {
            Ok(_) => self.updating = Some(status),
            Err(e) => log::error(format!("Update: {e}")),
        }
    }

    /// Returns the message for the user and whether a click on it should install the update.
    fn on_update_checked(
        &mut self,
        manual: bool,
        result: Result<Option<Version>, String>,
    ) -> Option<(String, bool)> {
        self.updating = None;
        match result {
            Ok(update) => {
                update::mark_checked();
                self.update = update;
                self.update_error.clear();
                let current = Version::current();
                if let Some(version) = update {
                    log::info(tr!(
                        "Update verfügbar: {version}",
                        "Update available: {version}"
                    ));
                    self.update_status = tr!(
                        "Version {version} ist verfügbar",
                        "Version {version} is available"
                    );
                    let text = tr!(
                        "Version {version} ist verfügbar. Zum Installieren klicken.",
                        "Version {version} is available. Click to install it."
                    );
                    Some((text, true))
                } else {
                    self.update_status = tr!(
                        "Version {current} ist aktuell",
                        "Version {current} is up to date"
                    );
                    manual.then(|| {
                        (
                            tr!(
                                "Version {current} ist aktuell.",
                                "Version {current} is up to date."
                            ),
                            false,
                        )
                    })
                }
            }
            Err(e) => {
                // Being offline for a while is normal and should not fill the log.
                if e != self.update_error {
                    log::warn(tr!(
                        "Update-Suche fehlgeschlagen: {e}",
                        "Update check failed: {e}"
                    ));
                }
                self.update_status = e.clone();
                self.update_error = e.clone();
                manual.then_some((e, false))
            }
        }
    }

    fn update_state(&self) -> settings::UpdateState {
        settings::UpdateState {
            status: self.updating.unwrap_or(&self.update_status).into(),
            button: if self.update.is_some() {
                t("Installieren…", "Install…").into()
            } else {
                t("&Jetzt suchen", "Check &now").into()
            },
            ready: self.updating.is_none(),
        }
    }

    /// Plays on a short-lived thread, so neither the menu nor the dialog ever blocks.
    fn start_pulse(&mut self, cfg: Pulse, trigger: Trigger) {
        let hwnd = self.hwnd.0 as isize;
        let spawned = std::thread::Builder::new()
            .name("pulse".into())
            .spawn(move || {
                let result = {
                    let _com = Com::init(COINIT_MULTITHREADED);
                    audio::pulse(&cfg, trigger != Trigger::Timer)
                };
                finish(HWND(hwnd as *mut _), trigger, result);
            });
        match spawned {
            Ok(_) => self.pulsing |= trigger != Trigger::Test,
            Err(e) => finish(self.hwnd, trigger, Err(e.to_string())),
        }
    }

    fn on_pulse_done(&mut self, finished: Finished) {
        self.pulsing = false;
        let delay = match finished.result {
            Ok(report) => {
                if self.failures > 0 {
                    log::info(t(
                        "Gerät ist wieder erreichbar",
                        "Device is available again",
                    ));
                }
                log::info(if report.skipped {
                    tr!(
                        "Puls ausgelassen, es läuft Ton auf {}",
                        "Pulse skipped, sound is playing on {}",
                        report.device
                    )
                } else {
                    tr!("Puls auf {}", "Pulse on {}", report.device)
                });
                if report.found_by_name && !self.found_by_name {
                    log::info(tr!(
                        "Gerät über den Namen wiedergefunden: {}",
                        "Device found again by name: {}",
                        report.device
                    ));
                }
                if report.muted && !self.muted {
                    log::warn(t(
                        "Das Gerät ist in Windows stummgeschaltet, der Puls bleibt stumm",
                        "The device is muted in Windows, the pulse stays silent",
                    ));
                }
                self.found_by_name = report.found_by_name;
                self.muted = report.muted;
                self.failures = 0;
                self.last_error.clear();
                self.device_present = Some(true);
                self.interval()
            }
            Err(e) => {
                self.failures += 1;
                // Repeating the same line every few minutes would only fill the log.
                if e != self.last_error {
                    log::warn(tr!(
                        "Puls fehlgeschlagen, neuer Versuch folgt: {e}",
                        "Pulse failed, will try again: {e}"
                    ));
                }
                if finished.trigger == Trigger::Menu {
                    self.tray.warn(&e);
                }
                self.last_error = e;
                retry_delay(self.failures, self.interval())
            }
        };
        if self.config.pulse.enabled {
            let again = std::mem::take(&mut self.due_again);
            self.schedule(if again { SOON } else { delay });
        }
        self.update_tip();
    }
}

fn finish(hwnd: HWND, trigger: Trigger, result: Result<audio::Report, String>) {
    FINISHED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(Finished { trigger, result });
    let _ = unsafe { PostMessageW(Some(hwnd), MSG_PULSE_DONE, WPARAM(0), LPARAM(0)) };
}

/// Doubles from 5 s up to 5 min, but never waits longer than the normal interval.
fn retry_delay(failures: u32, interval: Duration) -> Duration {
    let factor = 1 << failures.saturating_sub(1).min(10);
    (RETRY_FIRST * factor).min(RETRY_MAX).min(interval)
}

/// Time since the last keyboard or mouse input.
fn idle_time() -> Duration {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return Duration::ZERO;
        }
        // Both values wrap around after 49 days.
        Duration::from_millis(GetTickCount().wrapping_sub(info.dwTime).into())
    }
}

fn on_off(on: bool) -> &'static str {
    if on { t("an", "on") } else { t("aus", "off") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_back_off() {
        let interval = Duration::from_secs(8 * 60);
        let seconds: Vec<u64> = (1..=8)
            .map(|n| retry_delay(n, interval).as_secs())
            .collect();
        assert_eq!(seconds, [5, 10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(retry_delay(u32::MAX, interval), RETRY_MAX);
        assert_eq!(retry_delay(9, Duration::from_secs(60)).as_secs(), 60);
    }
}
