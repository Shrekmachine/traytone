//! Builds the audio clip for a pulse: noise, sine or WAV, normalised to a peak level and faded.

use crate::lang::{t, tr};
use std::f32::consts::{PI, TAU};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::{NoiseColor, Pulse, Signal};

const RATE: u32 = 48_000;
const MAX_WAV_BYTES: u64 = 32 * 1024 * 1024;

/// Interleaved 32-bit float audio, mono or stereo.
#[derive(Debug)]
pub struct Clip {
    pub rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Clip {
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels)
    }
}

pub fn build(cfg: &Pulse) -> Result<Clip, String> {
    let frames = ms_to_frames(cfg.duration_ms, RATE);
    let mono = |samples| Clip {
        rate: RATE,
        channels: 1,
        samples,
    };
    let mut clip = match cfg.signal {
        Signal::Noise => mono(noise(cfg.noise_color, frames, seed())),
        Signal::Sine => mono(sine(cfg.sine_hz as f32, frames)),
        Signal::Wav => load_wav(&cfg.wav_path)?,
    };
    normalize(&mut clip.samples, db_to_gain(cfg.level_db))?;
    let fade_in = ms_to_frames(cfg.fade_in_ms, clip.rate);
    let fade_out = ms_to_frames(cfg.fade_out_ms, clip.rate);
    fade(&mut clip.samples, clip.channels.into(), fade_in, fade_out);
    Ok(clip)
}

pub fn ms_to_frames(ms: u32, rate: u32) -> usize {
    (u64::from(ms) * u64::from(rate) / 1000) as usize
}

fn db_to_gain(db: i32) -> f32 {
    10f32.powf(db as f32 / 20.0)
}

fn sine(hz: f32, frames: usize) -> Vec<f32> {
    // The phase is accumulated and wrapped, so precision does not degrade over time.
    let step = hz / RATE as f32;
    let mut phase = 0.0f32;
    (0..frames)
        .map(|_| {
            let s = (phase * TAU).sin();
            phase = (phase + step).fract();
            s
        })
        .collect()
}

fn noise(color: NoiseColor, frames: usize, seed: u64) -> Vec<f32> {
    let mut state = seed | 1;
    let mut white = move || {
        // xorshift64*
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let r = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32;
        r / (1u32 << 23) as f32 - 1.0
    };
    // Paul Kellet's "economy" filter for pink, a leaky integrator for brown.
    let (mut b0, mut b1, mut b2, mut brown) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    (0..frames)
        .map(|_| {
            let w = white();
            match color {
                NoiseColor::White => w,
                NoiseColor::Pink => {
                    b0 = 0.99765 * b0 + w * 0.099_046;
                    b1 = 0.963 * b1 + w * 0.296_516_4;
                    b2 = 0.57 * b2 + w * 1.052_691_3;
                    b0 + b1 + b2 + w * 0.1848
                }
                NoiseColor::Brown => {
                    brown = (brown + 0.02 * w) / 1.02;
                    brown
                }
            }
        })
        .collect()
}

fn seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x9E37_79B9, |d| d.as_nanos() as u64)
}

/// Scales so that the loudest sample equals `peak`.
fn normalize(samples: &mut [f32], peak: f32) -> Result<(), String> {
    let max = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if max <= 0.0 || !max.is_finite() {
        return Err(t("Signal enthält keinen Ton", "The signal contains no sound").into());
    }
    let gain = peak / max;
    samples.iter_mut().for_each(|s| *s *= gain);
    Ok(())
}

/// Raised-cosine fades. If both do not fit, they are shortened proportionally.
fn fade(samples: &mut [f32], channels: usize, mut fade_in: usize, mut fade_out: usize) {
    let frames = samples.len() / channels;
    if fade_in + fade_out > frames {
        fade_in = frames * fade_in / (fade_in + fade_out);
        fade_out = frames - fade_in;
    }
    let gain = |i: usize, n: usize| 0.5 - 0.5 * (PI * i as f32 / n as f32).cos();
    for (i, frame) in samples.chunks_exact_mut(channels).take(fade_in).enumerate() {
        frame.iter_mut().for_each(|s| *s *= gain(i, fade_in));
    }
    for (i, frame) in samples
        .rchunks_exact_mut(channels)
        .take(fade_out)
        .enumerate()
    {
        frame.iter_mut().for_each(|s| *s *= gain(i, fade_out));
    }
}

fn load_wav(path: &str) -> Result<Clip, String> {
    if path.is_empty() {
        return Err(t("Keine WAV-Datei gewählt", "No WAV file chosen").into());
    }
    let fail = |e: std::io::Error| tr!("WAV-Datei nicht lesbar: {e}", "Cannot read WAV file: {e}");
    if std::fs::metadata(path).map_err(fail)?.len() > MAX_WAV_BYTES {
        return Err(t(
            "WAV-Datei ist zu groß (maximal 32 MB)",
            "The WAV file is too large (at most 32 MB)",
        )
        .into());
    }
    parse_wav(&std::fs::read(path).map_err(fail)?)
        .map_err(|e| tr!("WAV-Datei: {e}", "WAV file: {e}"))
}

fn parse_wav(data: &[u8]) -> Result<Clip, &'static str> {
    const PCM: u16 = 1;
    const FLOAT: u16 = 3;
    const EXTENSIBLE: u16 = 0xFFFE;

    let u16_at = |d: &[u8], i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
    let u32_at = |d: &[u8], i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);

    if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Err(t("kein RIFF/WAVE-Format", "not in RIFF/WAVE format"));
    }
    let mut rest = &data[12..];
    let mut format = None;
    let pcm = loop {
        if rest.len() < 8 {
            return Err(t("keine Audiodaten gefunden", "no audio data found"));
        }
        let size = u32_at(rest, 4) as usize;
        let body = &rest[8..];
        // Streaming writers leave a bogus size, so never read past the end.
        let chunk = &body[..size.min(body.len())];
        match &rest[..4] {
            b"fmt " if chunk.len() >= 16 => {
                let mut tag = u16_at(chunk, 0);
                if tag == EXTENSIBLE && chunk.len() >= 26 {
                    tag = u16_at(chunk, 24);
                }
                format = Some((tag, u16_at(chunk, 2), u32_at(chunk, 4), u16_at(chunk, 14)));
            }
            b"data" => break chunk,
            _ => {}
        }
        // Chunks are padded to an even length.
        rest = &body[(chunk.len() + (chunk.len() & 1)).min(body.len())..];
    };
    let (tag, channels, rate, bits) =
        format.ok_or(t("Formatangabe fehlt", "the format is missing"))?;
    if channels == 0 || !(8_000..=384_000).contains(&rate) {
        return Err(t(
            "ungültige Kanalzahl oder Abtastrate",
            "invalid number of channels or sample rate",
        ));
    }
    let decode: fn(&[u8]) -> f32 = match (tag, bits) {
        (PCM, 8) => |b| (f32::from(b[0]) - 128.0) / 128.0,
        (PCM, 16) => |b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0,
        (PCM, 24) => |b| (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0,
        (PCM, 32) => |b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        (FLOAT, 32) => |b| {
            let s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            if s.is_finite() { s } else { 0.0 }
        },
        _ => {
            return Err(t(
                "nur PCM mit 8/16/24/32 Bit oder Float mit 32 Bit",
                "only PCM with 8/16/24/32 bit or float with 32 bit",
            ));
        }
    };
    // Surround files are reduced to their front left/right channels.
    let keep = usize::from(channels.min(2));
    let bytes = usize::from(bits / 8);
    let samples: Vec<f32> = pcm
        .chunks_exact(bytes * usize::from(channels))
        .flat_map(|frame| frame.chunks_exact(bytes).take(keep).map(decode))
        .collect();
    Ok(Clip {
        rate,
        channels: keep as u16,
        samples,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(signal: Signal, color: NoiseColor) -> Pulse {
        Pulse {
            signal,
            noise_color: color,
            ..Pulse::default()
        }
    }

    fn all_generated() -> Vec<Pulse> {
        vec![
            cfg(Signal::Noise, NoiseColor::White),
            cfg(Signal::Noise, NoiseColor::Pink),
            cfg(Signal::Noise, NoiseColor::Brown),
            cfg(Signal::Sine, NoiseColor::White),
        ]
    }

    #[test]
    fn db_conversion() {
        assert!((db_to_gain(0) - 1.0).abs() < 1e-6);
        assert!((db_to_gain(-20) - 0.1).abs() < 1e-6);
        assert!((db_to_gain(-40) - 0.01).abs() < 1e-7);
    }

    #[test]
    fn peak_matches_the_level() {
        for mut c in all_generated() {
            (c.fade_in_ms, c.fade_out_ms) = (0, 0);
            for db in [-60, -40, -6, 0] {
                c.level_db = db;
                let clip = build(&c).unwrap();
                let peak = clip.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                assert!((peak / db_to_gain(db) - 1.0).abs() < 1e-3, "{c:?}: {peak}");
            }
        }
    }

    #[test]
    fn length_matches_the_duration() {
        for mut c in all_generated() {
            for ms in [100, 1234, 2000] {
                c.duration_ms = ms;
                assert_eq!(build(&c).unwrap().frames(), ms as usize * 48);
            }
        }
    }

    #[test]
    fn fades_start_and_end_silent_without_jumps() {
        let n = 1000;
        let mut s = vec![1.0f32; n];
        fade(&mut s, 1, 200, 300);
        assert_eq!((s[0], s[n - 1]), (0.0, 0.0));
        // The steepest slope of a raised cosine over 200 samples is pi/2/200.
        let step = s
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < PI / 2.0 / 200.0 + 1e-4, "{step}");
        assert!(s[..201].windows(2).all(|w| w[1] >= w[0]));
        assert!(s[200..700].iter().all(|&v| (v - 1.0).abs() < 1e-4));
        assert!(s[700..].windows(2).all(|w| w[1] <= w[0]));
    }

    #[test]
    fn fades_longer_than_the_clip_still_fit() {
        let mut s = vec![1.0f32; 200];
        fade(&mut s, 2, 5000, 5000);
        assert_eq!((s[0], s[1], s[198], s[199]), (0.0, 0.0, 0.0, 0.0));
        let step = s
            .windows(3)
            .map(|w| (w[2] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < 0.05, "{step}");
    }

    #[test]
    fn noise_colors_differ_in_brightness() {
        // Squared slope relative to power: white > pink > brown.
        let brightness = |color| {
            let s = noise(color, 48_000, 42);
            let slope: f32 = s.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum();
            slope / s.iter().map(|v| v * v).sum::<f32>()
        };
        let (w, p, b) = (
            brightness(NoiseColor::White),
            brightness(NoiseColor::Pink),
            brightness(NoiseColor::Brown),
        );
        assert!(w > p * 2.0 && p > b * 2.0, "{w} {p} {b}");
    }

    #[test]
    fn sine_has_the_requested_frequency() {
        let s = sine(100.0, 48_000);
        let crossings = s.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!((99..=101).contains(&crossings), "{crossings}");
    }

    fn wav(tag: u16, channels: u16, bits: u16, pcm: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF\0\0\0\0WAVELIST\x03\0\0\0abc\0fmt \x10\0\0\0".to_vec();
        v.extend(tag.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(44_100u32.to_le_bytes());
        v.extend([0; 6]);
        v.extend(bits.to_le_bytes());
        v.extend(b"data");
        v.extend((pcm.len() as u32).to_le_bytes());
        v.extend(pcm);
        v
    }

    #[test]
    fn wav_formats_decode() {
        let check = |data: Vec<u8>, channels: u16, expected: &[f32]| {
            let c = parse_wav(&data).unwrap();
            assert_eq!((c.rate, c.channels), (44_100, channels));
            assert_eq!(c.samples.len(), expected.len());
            assert!(
                c.samples
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-4)
            );
        };
        check(wav(1, 2, 16, &[0, 0x40, 0, 0xC0]), 2, &[0.5, -0.5]);
        check(wav(1, 1, 24, &[0, 0, 0x40, 0, 0, 0xC0]), 1, &[0.5, -0.5]);
        check(wav(1, 1, 8, &[192, 64]), 1, &[0.5, -0.5]);
        check(wav(3, 1, 32, &0.25f32.to_le_bytes()), 1, &[0.25]);
        // Six channels are reduced to two.
        check(wav(1, 6, 8, &[192, 64, 1, 2, 3, 4]), 2, &[0.5, -0.5]);
    }

    #[test]
    fn damaged_wav_never_panics() {
        let good = wav(1, 2, 16, &[1; 64]);
        for len in 0..good.len() {
            let _ = parse_wav(&good[..len]);
        }
        for i in 0..good.len() {
            for value in [0, 0xFF] {
                let mut bad = good.clone();
                bad[i] = value;
                let _ = parse_wav(&bad);
            }
        }
    }

    #[test]
    fn silent_input_is_an_error() {
        assert!(normalize(&mut [0.0; 8], 0.5).is_err());
        assert!(normalize(&mut [], 0.5).is_err());
        assert!(build(&cfg(Signal::Wav, NoiseColor::White)).is_err());
    }
}
