# TrayTone

A small tray program for Windows 11 with three features that can be switched on and off separately:

- **Pulse:** keeps a soundbar awake, even if headphones are the default device.
- **Mouse wheel:** changes the volume while the pointer is over a taskbar.
- **Hidden display:** brings windows back from the display that a soundbar on HDMI adds to Windows.

A single EXE of about 0.5 MB, without a service and without admin rights. You can install it, but you do
not have to.

The user interface is available in English and German.

**Why it exists:** The author's JBL soundbar switches itself off when it hears nothing for a while, and this
behaviour cannot be changed in its settings. TrayTone was written to keep it awake.

## Features

### Pulse

Many soundbars go to standby after a few minutes without a signal. TrayTone prevents this by playing a
quiet signal at regular intervals.

- It always plays directly on the device you chose, never on the Windows default device.
- The signal can be white, pink or brown noise, a sine tone or a WAV file.
- Silence plays before the signal, because HDMI and eARC renegotiate the connection and swallow the
  beginning.
- The pulse is skipped while the device is already playing sound. If you like, it also pauses when nobody
  has used the mouse or keyboard for a while.
- A pulse follows right after the PC wakes up.
- If the device is missing, TrayTone keeps trying at growing intervals. If Windows gave the device a new ID
  after you plugged it in again, TrayTone finds it by name.

### Mouse wheel

Works over the main taskbar and over the taskbars of other monitors. The taskbar itself does not notice the
scrolling.

The full width and height of the bar always count. If a program such as Start11 shows the taskbar as
separate islands, the wheel also works between them. Full-screen programs are excluded.

| Mode | Behaviour |
|---|---|
| Volume keys (`keys`) | Shows the Windows volume display, changes by 2 % per step |
| Direct (`direct`) | Step size of your choice, no display |

### Hidden display

Windows treats a soundbar or receiver on HDMI as a monitor. Windows that open there cannot be seen. If you
choose this display in the settings under **Bring windows back from display**, TrayTone moves every window
that ends up on it to the middle of the main display. This is off by default.

- TrayTone looks when a window appears, comes to the front or was moved, and after a display was connected or
  disconnected. Minimized windows follow as soon as you restore them.
- Menus, overlays and the taskbar of the hidden display stay where they are.
- TrayTone does not change any display settings. The sound is not affected.

It also helps to place the hidden display diagonally in the Windows display settings, so that it only touches
a corner of the main display. The mouse pointer then hardly ever gets there.

## Download and installation

1. Download the latest `traytone.exe` from [Releases](https://github.com/Shrekmachine/traytone/releases)
   and start it. The settings open on the first start.
2. Choose the device under **Device** and check it with **Test pulse**.
3. Click **Install TrayTone…** at the bottom left. You can then delete the download.

The installation copies the EXE to `%LOCALAPPDATA%\Programs\TrayTone` and adds entries to the start menu
and to **Settings → Apps → Installed apps**. That is also where you remove TrayTone. When uninstalling, you
decide whether to delete the settings and the log as well.

Without installation, TrayTone runs from any folder. The bottom of the settings shows where it is currently
running from. If you move the EXE, switch on **Start TrayTone with Windows** again, because the entry
remembers the location.

**SmartScreen:** The EXE is not signed, so Windows may show "Windows protected your PC" on the first start.
Choose **More info → Run anyway** to start the program. To check that the download is unchanged, compare it
with the file `traytone.exe.sha256` from the release:

```powershell
Get-FileHash .\traytone.exe
```

## Updates

TrayTone asks GitHub once a day whether there is a new version and tells you about it. Nothing is downloaded
or installed until you agree. TrayTone then restarts and keeps your settings.

- To check manually, use the tray menu or the settings. The settings also let you switch off the daily
  check (**Check for updates daily**).
- Only the version number of TrayTone is sent. As with any request, GitHub sees the IP address.
- A download is only used if its checksum matches the file `traytone.exe.sha256` from the release and it
  reports the expected version.

## Usage

Right-click the tray icon to open the menu, double-click it to open the settings. The icon has the accent
colour of Windows and follows when you change it. If TrayTone is already
running, starting the EXE again also opens the settings.

The menu lists all playback devices. Choose one to make it the Windows default device. The device of the pulse
and the Windows default for calls stay as they are. Windows has no official interface for this, so a future
Windows version could break it.

You can hide the icon in the settings. To get back to the settings, start the EXE again.

TrayTone uses German if Windows is in German, otherwise English. You can choose a fixed language at the top
of the settings.

To remove TrayTone if you did not install it, switch off the start with Windows in the settings, quit
TrayTone and delete the EXE and the folder `%APPDATA%\TrayTone`.

### Command line

```text
traytone                             start in the notification area
traytone list                        show playback devices with ID, name and format
traytone pulse [--device <ID|name>]  play one pulse
traytone install                     install for the current user
traytone uninstall [--quiet]         remove again, with --quiet without asking
```

Without `--device`, `pulse` uses the device from the config. The exit code is 0 on success, 1 on an error
and 2 on wrong usage. With `--config <file>`, TrayTone uses another config.

## Config

The settings are stored in `%APPDATA%\TrayTone\config.json`. You normally change them in the dialog. If you
edit the file by hand, quit TrayTone first, because the file is only read at startup. Use
[config.example.json](config.example.json) as a template.

Missing entries get the default value, numbers outside the range get the nearest allowed value. If the file
is not valid JSON, the defaults apply. The broken file is kept as `config.json.invalid`.

### General

| Entry | Default | Meaning |
|---|---|---|
| `language` | `"auto"` | `auto` (follows Windows), `de` or `en` |
| `tray_icon` | `true` | Show the icon in the notification area |
| `check_updates` | `true` | Check for updates once a day |

### `pulse`

| Entry | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Pulse on or off |
| `device_id` | `""` | Device ID from `traytone list` |
| `device_name` | `""` | Device name, used if the ID no longer matches |
| `interval_minutes` | `8` | Minutes between pulses, 1 to 240 |
| `signal` | `"noise"` | `noise`, `sine` or `wav` |
| `noise_color` | `"pink"` | `white`, `pink` or `brown` |
| `sine_hz` | `40` | Frequency of the sine tone in Hz, 10 to 20000 |
| `wav_path` | `""` | WAV file (PCM or 32-bit float, up to 32 MB), always played in full |
| `duration_ms` | `2000` | Duration of the noise or sine tone, 100 to 30000 |
| `lead_in_ms` | `1500` | Silence before the signal, 0 to 10000 |
| `fade_in_ms` | `250` | Fade-in, 0 to 10000 |
| `fade_out_ms` | `250` | Fade-out, 0 to 10000 |
| `level_db` | `-40` | Peak level in dBFS, -90 to 0 |
| `skip_when_playing` | `true` | Skip the pulse if the device is already playing sound |
| `pause_when_idle` | `false` | Pause when nobody uses the mouse or keyboard |
| `idle_minutes` | `30` | Minutes without input before pausing, 1 to 1440 |

### `wheel`

| Entry | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Mouse wheel on or off |
| `mode` | `"keys"` | `keys` or `direct` |
| `step_percent` | `2` | Step size in percent for `direct`, 1 to 25 |

### `hidden_display`

| Entry | Default | Meaning |
|---|---|---|
| `enabled` | `false` | Bring windows back from the hidden display |
| `id` | `""` | ID of the display, set by the settings dialog |
| `name` | `""` | Name of the display, used if the ID no longer matches |

## Troubleshooting

- **What happened?** The log `%APPDATA%\TrayTone\traytone.log` lists every pulse and every error. It is
  limited to two files of 512 KB each.
- **The soundbar still turns off:** Increase the level or duration and shorten the interval. The level
  applies on top of the Windows volume of the device. If the device is muted, no signal arrives.
- **A window stays on the hidden display:** TrayTone cannot move windows of programs with admin rights. Click
  the program in the taskbar and press Win + Shift + Left arrow.
- **The mouse wheel does not respond:** While a program with admin rights is in the foreground, Windows does
  not pass input on to TrayTone.
- **A console window flashes at startup:** This only happens before Windows 11 24H2.

## Build

You need [Rust](https://rustup.rs) (1.88 or later) and the Visual Studio Build Tools with the C++ compiler
and the Windows SDK.

```powershell
cargo build --release
```

```powershell
cargo test
```

Three more tests need a real desktop. One checks the visible taskbars, one plays a pulse and checks that it
only arrives at the given device, and one switches the Windows default device for a moment and back:

```powershell
$env:TRAYTONE_TEST_DEVICE = "<ID or name>"; cargo test -- --ignored --nocapture
```

To create a release, push a tag `v<version>` that matches the version in `Cargo.toml`.

## License

[MIT with the Commons Clause](LICENSE): You may use, change and share TrayTone free of charge, also in a
changed version. You may not charge money for it, or for a product or service that is essentially based on
it, unless you have agreed this with the author. To ask, open an
[issue](https://github.com/Shrekmachine/traytone/issues).
