//! Plays a clip on one specific device through WASAPI shared mode.

use crate::lang::t;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient, IMMDevice,
    WAVEFORMATEX,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use super::describe_error;
use super::signal::{Clip, ms_to_frames};

const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const OUT_CHANNELS: usize = 2;
/// 200 ms in units of 100 ns.
const BUFFER_DURATION: i64 = 200 * 10_000;
const POLL: Duration = Duration::from_millis(50);
/// Silence after the clip, so closing the stream never cuts off its end.
const TAIL_MS: u32 = 200;
/// A stream that stops consuming data is given up after this much extra time.
const STALL_LIMIT: Duration = Duration::from_secs(5);

pub fn play(device: &IMMDevice, clip: &Clip, lead_in_ms: u32) -> Result<(), String> {
    let block = (OUT_CHANNELS * size_of::<f32>()) as u16;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: OUT_CHANNELS as u16,
        nSamplesPerSec: clip.rate,
        nAvgBytesPerSec: clip.rate * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let lead = ms_to_frames(lead_in_ms, clip.rate);
    let total = lead + clip.frames() + ms_to_frames(TAIL_MS, clip.rate);
    let stream = |e| describe_error(t("Audiostream", "Audio stream"), &e);

    unsafe {
        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| describe_error(t("Gerät öffnen", "Open device"), &e))?;
        // Windows converts from stereo float to whatever the device is set to.
        client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                BUFFER_DURATION,
                0,
                &format,
                None,
            )
            .map_err(|e| describe_error(t("Audiostream starten", "Start audio stream"), &e))?;
        let buffer = client.GetBufferSize().map_err(stream)? as usize;
        let render: IAudioRenderClient = client.GetService().map_err(stream)?;

        let expected = Duration::from_millis(total as u64 * 1000 / u64::from(clip.rate));
        let deadline = Instant::now() + expected + STALL_LIMIT;
        let mut position = 0;
        let mut started = false;
        loop {
            let padding = client.GetCurrentPadding().map_err(stream)? as usize;
            if position == total && padding == 0 {
                break;
            }
            if Instant::now() > deadline {
                let _ = client.Stop();
                return Err(t(
                    "Audiostream: Gerät nimmt keine Daten mehr an",
                    "Audio stream: The device no longer accepts data",
                )
                .into());
            }
            let frames = buffer.saturating_sub(padding).min(total - position);
            if frames > 0 {
                let data = render.GetBuffer(frames as u32).map_err(stream)?;
                let out = std::slice::from_raw_parts_mut(data.cast::<f32>(), frames * OUT_CHANNELS);
                let audible = fill(out, clip, position as isize - lead as isize);
                let flags = if audible {
                    0
                } else {
                    AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
                };
                render.ReleaseBuffer(frames as u32, flags).map_err(stream)?;
                position += frames;
            }
            if !started {
                client.Start().map_err(stream)?;
                started = true;
            }
            sleep(POLL);
        }
        client.Stop().map_err(stream)
    }
}

/// Writes stereo frames starting at clip frame `start`; everything outside the clip is silence.
/// Returns whether any frame came from the clip.
fn fill(out: &mut [f32], clip: &Clip, start: isize) -> bool {
    let channels = usize::from(clip.channels);
    let mut audible = false;
    for (i, frame) in out.as_chunks_mut::<OUT_CHANNELS>().0.iter_mut().enumerate() {
        let source = usize::try_from(start + i as isize)
            .ok()
            .and_then(|f| clip.samples.get(f * channels..(f + 1) * channels));
        match source {
            Some(s) => {
                frame[0] = s[0];
                frame[1] = s[channels - 1];
                audible = true;
            }
            None => frame.fill(0.0),
        }
    }
    audible
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_places_the_clip_after_the_lead_in() {
        let clip = Clip {
            rate: 48_000,
            channels: 1,
            samples: vec![0.1, 0.2],
        };
        let mut out = [9.0; 8];
        assert!(fill(&mut out, &clip, -1));
        assert_eq!(out, [0.0, 0.0, 0.1, 0.1, 0.2, 0.2, 0.0, 0.0]);
        assert!(!fill(&mut out, &clip, -4));
        assert!(!fill(&mut out, &clip, 2));
        assert_eq!(out, [0.0; 8]);
    }

    #[test]
    fn fill_keeps_stereo_apart() {
        let clip = Clip {
            rate: 48_000,
            channels: 2,
            samples: vec![0.1, 0.2, 0.3, 0.4],
        };
        let mut out = [9.0; 4];
        assert!(fill(&mut out, &clip, 1));
        assert_eq!(out, [0.3, 0.4, 0.0, 0.0]);
    }
}
