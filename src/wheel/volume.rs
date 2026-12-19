//! Changes the volume, either through the volume keys or directly on the default device.

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VK_VOLUME_DOWN, VK_VOLUME_UP,
};
use windows::core::Result;

use crate::audio::devices;
use crate::config::{Wheel, WheelMode};

/// Remembers the default device's volume control between wheel events.
#[derive(Default)]
pub struct Volume {
    endpoint: Option<IAudioEndpointVolume>,
}

impl Volume {
    /// Must be called when the default device may have changed.
    pub fn forget_device(&mut self) {
        self.endpoint = None;
    }

    pub fn change(&mut self, notches: i32, cfg: &Wheel) -> Result<()> {
        match cfg.mode {
            WheelMode::Keys => {
                press_volume_key(notches);
                Ok(())
            }
            WheelMode::Direct => {
                let step = notches as f32 * cfg.step_percent as f32 / 100.0;
                self.change_direct(step).or_else(|_| {
                    // The remembered device is gone: look up the current one once.
                    self.endpoint = None;
                    self.change_direct(step)
                })
            }
        }
    }

    fn change_direct(&mut self, step: f32) -> Result<()> {
        if self.endpoint.is_none() {
            self.endpoint = Some(unsafe { devices::default_device()?.Activate(CLSCTX_ALL, None)? });
        }
        let Some(endpoint) = &self.endpoint else {
            return Ok(());
        };
        unsafe {
            let level = endpoint.GetMasterVolumeLevelScalar()?;
            endpoint
                .SetMasterVolumeLevelScalar((level + step).clamp(0.0, 1.0), std::ptr::null())?;
            // Like the volume keys: turning up ends muting.
            if step > 0.0 && endpoint.GetMute()?.as_bool() {
                endpoint.SetMute(false, std::ptr::null())?;
            }
        }
        Ok(())
    }
}

fn press_volume_key(notches: i32) {
    let key = if notches > 0 {
        VK_VOLUME_UP
    } else {
        VK_VOLUME_DOWN
    };
    let event = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: KEYEVENTF_EXTENDEDKEY | flags,
                ..Default::default()
            },
        },
    };
    let press = [event(KEYBD_EVENT_FLAGS(0)), event(KEYEVENTF_KEYUP)];
    for _ in 0..notches.unsigned_abs() {
        unsafe { SendInput(&press, size_of::<INPUT>() as i32) };
    }
}
