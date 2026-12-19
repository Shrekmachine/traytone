# Changelog

## 2026-12-19

### Added

- Version 0.1.2: Link to information, help and source code on GitHub in the settings.
- Version 0.1.1: The settings and the log show which folder TrayTone is running from.
- First version 0.1.0.
- Pulse: keeps a chosen playback device awake, independent of the Windows default device. The signal is
  noise (white, pink, brown), a sine tone or a WAV file, with lead-in, fades and level.
- The pulse is skipped while the device is playing sound and, if you like, after a longer time without
  input.
- The device is found again by name after it was plugged in again. Errors lead to new attempts at growing
  intervals.
- Volume by mouse wheel over every taskbar, through the volume keys or directly with your own step size.
  This also works between the islands into which Start11, for example, splits the taskbar.
- The icon in the notification area can be hidden.
- Daily check for updates on GitHub, with a message and installation by click. It can be switched off.
- Installation for the current user with a start menu entry, and removal through "Installed apps", without
  admin rights.
- Tray menu, settings dialog, start with Windows, log and the commands `list`, `pulse`, `install` and
  `uninstall`.

### Changed

- The documentation on GitHub is in English.
