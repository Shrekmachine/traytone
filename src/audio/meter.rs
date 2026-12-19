//! Detects whether something is already playing on a device.

use std::thread::sleep;
use std::time::Duration;

use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::IMMDevice;
use windows::Win32::System::Com::CLSCTX_ALL;
use windows::core::Result;

/// About -80 dBFS. Dither and idle streams stay below this.
const THRESHOLD: f32 = 0.0001;

pub fn is_playing(device: &IMMDevice) -> Result<bool> {
    let meter: IAudioMeterInformation = unsafe { device.Activate(CLSCTX_ALL, None)? };
    // The meter covers only ~10 ms, so look a few times to bridge short gaps.
    for attempt in 0..10 {
        if attempt > 0 {
            sleep(Duration::from_millis(30));
        }
        if unsafe { meter.GetPeakValue()? } > THRESHOLD {
            return Ok(true);
        }
    }
    Ok(false)
}
