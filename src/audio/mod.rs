//! The pulse: find the device, check whether it is busy, play the clip.

pub mod devices;
mod meter;
mod render;
mod signal;

use crate::lang::{t, tr};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT, CoInitializeEx, CoUninitialize};

use crate::config::Pulse;
use devices::Device;

/// Keeps COM initialised on the current thread.
pub struct Com;

impl Com {
    pub fn init(model: COINIT) -> Self {
        // Fails only if the thread already uses another model, which never happens here.
        let _ = unsafe { CoInitializeEx(None, model) };
        Self
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub struct Report {
    pub device: String,
    /// The stored ID is gone and the device was recognised by its name.
    pub found_by_name: bool,
    /// Skipped because the device was already playing something.
    pub skipped: bool,
    /// The device is muted in Windows, so the pulse has no effect.
    pub muted: bool,
}

/// Plays one pulse on the configured device and blocks until it is done.
/// `force` plays even if the device is already in use.
pub fn pulse(cfg: &Pulse, force: bool) -> Result<Report, String> {
    if !cfg.has_device() {
        return Err(t("Kein Gerät gewählt", "No device chosen").into());
    }
    let (device, found_by_name) = find_configured(cfg)?.ok_or_else(|| {
        let name = if cfg.device_name.is_empty() {
            &cfg.device_id
        } else {
            &cfg.device_name
        };
        tr!("Gerät nicht gefunden: {name}", "Device not found: {name}")
    })?;
    let mut report = Report {
        device: device.name,
        found_by_name,
        skipped: false,
        muted: false,
    };
    if !force
        && cfg.skip_when_playing
        && meter::is_playing(&device.handle)
            .map_err(|e| describe_error(t("Pegel lesen", "Read level"), &e))?
    {
        report.skipped = true;
        return Ok(report);
    }
    let clip = signal::build(cfg)?;
    report.muted = unsafe {
        device
            .handle
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .and_then(|v| v.GetMute())
            .is_ok_and(|m| m.as_bool())
    };
    render::play(&device.handle, &clip, cfg.lead_in_ms)?;
    Ok(report)
}

/// The configured device if it is currently active, and whether it was found by name only.
pub fn find_configured(cfg: &Pulse) -> Result<Option<(Device, bool)>, String> {
    let mut all =
        devices::list().map_err(|e| describe_error(t("Geräte auflisten", "List devices"), &e))?;
    let pairs = all.iter().map(|d| (d.id.as_str(), d.name.as_str()));
    Ok(devices::find(pairs, &cfg.device_id, &cfg.device_name)
        .map(|(i, by_name)| (all.swap_remove(i), by_name)))
}

pub fn describe_error(context: &str, e: &windows::core::Error) -> String {
    let code = e.code().0 as u32;
    let text = match code {
        0x8889_0004 => t(
            "Gerät wurde getrennt oder umkonfiguriert",
            "The device was disconnected or reconfigured",
        )
        .into(),
        0x8889_000A => t(
            "Gerät ist von einem anderen Programm exklusiv belegt",
            "Another program has exclusive use of the device",
        )
        .into(),
        0x8889_0010 => t(
            "Windows-Audiodienst läuft nicht",
            "The Windows audio service is not running",
        )
        .into(),
        _ => e.message(),
    };
    format!("{context}: {} (0x{code:08X})", text.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{IAudioSessionControl2, IAudioSessionManager2, IMMDevice};
    use windows::Win32::System::Com::COINIT_MULTITHREADED;
    use windows::core::Interface;

    /// Loudest audio session of this process on a device, ignoring all other programs.
    fn own_peak(device: &IMMDevice) -> windows::core::Result<f32> {
        unsafe {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            let mut peak = 0.0f32;
            for i in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
                if session
                    .GetProcessId()
                    .is_ok_and(|pid| pid == std::process::id())
                {
                    peak = peak.max(session.cast::<IAudioMeterInformation>()?.GetPeakValue()?);
                }
            }
            Ok(peak)
        }
    }

    /// Needs real hardware: plays a pulse and checks on which devices it arrives.
    /// `set TRAYTONE_TEST_DEVICE=<ID or name>`, then `cargo test -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a playback device"]
    fn pulse_reaches_only_the_chosen_device() {
        let _com = Com::init(COINIT_MULTITHREADED);
        let wanted = std::env::var("TRAYTONE_TEST_DEVICE").expect("TRAYTONE_TEST_DEVICE");
        let cfg = Pulse {
            device_id: wanted.clone(),
            device_name: wanted,
            ..Pulse::default()
        };
        let target = find_configured(&cfg).unwrap().expect("device is active").0;
        println!(
            "already playing: {}",
            meter::is_playing(&target.handle).unwrap()
        );
        let devices = devices::list().unwrap();
        let mut peaks = vec![0.0f32; devices.len()];
        let player = std::thread::spawn(move || {
            let _com = Com::init(COINIT_MULTITHREADED);
            pulse(&cfg, true).map(|r| r.device)
        });
        while !player.is_finished() {
            for (peak, device) in peaks.iter_mut().zip(&devices) {
                *peak = peak.max(own_peak(&device.handle).unwrap());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(player.join().unwrap().unwrap(), target.name);
        for (device, peak) in devices.iter().zip(&peaks) {
            println!("{}: {:.1} dBFS", device.name, 20.0 * peak.log10());
        }
        for (device, peak) in devices.iter().zip(&peaks) {
            assert_eq!(*peak > 0.001, device.id == target.id, "{}", device.name);
        }
    }
}
