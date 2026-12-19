//! Configuration file: JSON, forgiving on load, atomic on save.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::lang::{Language, tr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Signal {
    Noise,
    Sine,
    Wav,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseColor {
    White,
    Pink,
    Brown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WheelMode {
    Keys,
    Direct,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pulse {
    pub enabled: bool,
    pub device_id: String,
    pub device_name: String,
    pub interval_minutes: u32,
    pub signal: Signal,
    pub noise_color: NoiseColor,
    pub sine_hz: u32,
    pub wav_path: String,
    pub duration_ms: u32,
    pub lead_in_ms: u32,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    /// Peak level in dBFS.
    pub level_db: i32,
    pub skip_when_playing: bool,
    pub pause_when_idle: bool,
    pub idle_minutes: u32,
}

impl Default for Pulse {
    fn default() -> Self {
        Self {
            enabled: true,
            device_id: String::new(),
            device_name: String::new(),
            interval_minutes: 8,
            signal: Signal::Noise,
            noise_color: NoiseColor::Pink,
            sine_hz: 40,
            wav_path: String::new(),
            duration_ms: 2000,
            lead_in_ms: 1500,
            fade_in_ms: 250,
            fade_out_ms: 250,
            level_db: -40,
            skip_when_playing: true,
            pause_when_idle: false,
            idle_minutes: 30,
        }
    }
}

impl Pulse {
    pub fn has_device(&self) -> bool {
        !self.device_id.is_empty() || !self.device_name.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Wheel {
    pub enabled: bool,
    pub mode: WheelMode,
    pub step_percent: u32,
}

impl Default for Wheel {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: WheelMode::Keys,
            step_percent: 2,
        }
    }
}

/// A display nobody can see, such as a soundbar on HDMI. Windows on it are brought back.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HiddenDisplay {
    pub enabled: bool,
    pub id: String,
    pub name: String,
}

impl HiddenDisplay {
    pub fn is_chosen(&self) -> bool {
        !self.id.is_empty() || !self.name.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Language of the user interface and the log.
    pub language: Language,
    /// Show the icon in the notification area. Without it, starting the EXE again opens the
    /// settings.
    pub tray_icon: bool,
    /// Look for a new release once a day.
    pub check_updates: bool,
    pub pulse: Pulse,
    pub wheel: Wheel,
    pub hidden_display: HiddenDisplay,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: Language::Auto,
            tray_icon: true,
            check_updates: true,
            pulse: Pulse::default(),
            wheel: Wheel::default(),
            hidden_display: HiddenDisplay::default(),
        }
    }
}

/// Valid range of a numeric setting, shared by the loader and the dialog.
#[derive(Clone, Copy)]
pub struct Range {
    pub min: i32,
    pub max: i32,
}

const fn range(min: i32, max: i32) -> Range {
    Range { min, max }
}

pub const INTERVAL_MINUTES: Range = range(1, 240);
pub const SINE_HZ: Range = range(10, 20_000);
pub const DURATION_MS: Range = range(100, 30_000);
pub const LEAD_IN_MS: Range = range(0, 10_000);
pub const FADE_MS: Range = range(0, 10_000);
pub const LEVEL_DB: Range = range(-90, 0);
pub const IDLE_MINUTES: Range = range(1, 1440);
pub const STEP_PERCENT: Range = range(1, 25);

impl Config {
    /// Pulls out-of-range numbers back into range and reports what was changed.
    fn sanitize(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut fix = |name: &str, value: i64, r: Range| -> i32 {
            let fixed = value.clamp(r.min.into(), r.max.into()) as i32;
            if i64::from(fixed) != value {
                warnings.push(tr!(
                    "Config: {name} = {value} liegt außerhalb von {}..{}, verwende {fixed}",
                    "Config: {name} = {value} is outside {}..{}, using {fixed}",
                    r.min,
                    r.max
                ));
            }
            fixed
        };
        let p = &mut self.pulse;
        for (name, value, r) in [
            (
                "pulse.interval_minutes",
                &mut p.interval_minutes,
                INTERVAL_MINUTES,
            ),
            ("pulse.sine_hz", &mut p.sine_hz, SINE_HZ),
            ("pulse.duration_ms", &mut p.duration_ms, DURATION_MS),
            ("pulse.lead_in_ms", &mut p.lead_in_ms, LEAD_IN_MS),
            ("pulse.fade_in_ms", &mut p.fade_in_ms, FADE_MS),
            ("pulse.fade_out_ms", &mut p.fade_out_ms, FADE_MS),
            ("pulse.idle_minutes", &mut p.idle_minutes, IDLE_MINUTES),
            (
                "wheel.step_percent",
                &mut self.wheel.step_percent,
                STEP_PERCENT,
            ),
        ] {
            *value = fix(name, i64::from(*value), r) as u32;
        }
        p.level_db = fix("pulse.level_db", i64::from(p.level_db), LEVEL_DB);
        warnings
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        let mut json = serde_json::to_string_pretty(self)?;
        json.push('\n');
        let tmp = with_suffix(path, ".tmp");
        let mut file = fs::File::create(&tmp)?;
        file.write_all(json.as_bytes())?;
        file.sync_all()?;
        drop(file);
        // Replaces an existing file atomically.
        fs::rename(&tmp, path)
    }
}

/// Parses config text. The error is a warning for the log.
fn parse(text: &str) -> Result<(Config, Vec<String>), String> {
    // Windows editors like to add a byte order mark.
    match serde_json::from_str::<Config>(text.trim_start_matches('\u{feff}')) {
        Ok(mut config) => {
            let warnings = config.sanitize();
            Ok((config, warnings))
        }
        Err(e) => Err(tr!(
            "Config ungültig, verwende Standardwerte: {e}",
            "Invalid config, using defaults: {e}"
        )),
    }
}

/// Reads only the language, without any messages, because they depend on it.
pub fn language(path: &Path) -> Language {
    fs::read(path)
        .ok()
        .and_then(|bytes| parse(&String::from_utf8_lossy(&bytes)).ok())
        .map_or(Language::Auto, |(config, _)| config.language)
}

pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
    /// There was no config file.
    pub missing: bool,
}

pub fn load(path: &Path) -> Loaded {
    let (mut missing, mut invalid) = (false, false);
    let (config, warnings) = match fs::read(path) {
        Ok(bytes) => match parse(&String::from_utf8_lossy(&bytes)) {
            Ok(parsed) => parsed,
            Err(warning) => {
                invalid = true;
                (Config::default(), vec![warning])
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => {
            missing = true;
            (Config::default(), Vec::new())
        }
        Err(e) => (
            Config::default(),
            vec![tr!(
                "Config nicht lesbar, verwende Standardwerte: {e}",
                "Cannot read config, using defaults: {e}"
            )],
        ),
    };
    if invalid {
        // The next save would overwrite what may only be a typo.
        let _ = fs::copy(path, with_suffix(path, ".invalid"));
    }
    Loaded {
        config,
        warnings,
        missing,
    }
}

/// `%APPDATA%\TrayTone`
pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map_or_else(std::env::temp_dir, PathBuf::from)
        .join("TrayTone")
}

pub fn default_path() -> PathBuf {
    data_dir().join("config.json")
}

/// Deletes what TrayTone itself has written, and the folder if nothing else is in it.
pub fn remove_data() {
    let dir = data_dir();
    for name in [
        "config.json",
        "config.json.tmp",
        "config.json.invalid",
        "traytone.log",
        "traytone.log.1",
        "last-update-check",
    ] {
        let _ = fs::remove_file(dir.join(name));
    }
    let _ = fs::remove_dir(dir);
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_object_gives_defaults() {
        let (config, warnings) = parse("{}").unwrap();
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty());
        assert_eq!(config.pulse.interval_minutes, 8);
    }

    #[test]
    fn partial_config_keeps_other_defaults() {
        let (config, warnings) =
            parse("\u{feff}{\"pulse\":{\"signal\":\"sine\",\"sine_hz\":55},\"unknown\":1}")
                .unwrap();
        assert!(warnings.is_empty());
        assert_eq!(config.pulse.signal, Signal::Sine);
        assert_eq!(config.pulse.sine_hz, 55);
        assert_eq!(config.pulse.duration_ms, Pulse::default().duration_ms);
        assert_eq!(config.wheel, Wheel::default());
    }

    #[test]
    fn broken_input_is_rejected() {
        for text in [
            "",
            "{",
            "[1]",
            "null",
            r#"{"pulse":{"interval_minutes":"eight"}}"#,
            r#"{"pulse":{"interval_minutes":-1}}"#,
            r#"{"pulse":{"signal":"square"}}"#,
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let (config, warnings) = parse(
            r#"{"pulse":{"interval_minutes":0,"level_db":12,"duration_ms":4000000000},
                "wheel":{"step_percent":100}}"#,
        )
        .unwrap();
        assert_eq!(config.pulse.interval_minutes, 1);
        assert_eq!(config.pulse.level_db, 0);
        assert_eq!(config.pulse.duration_ms, 30_000);
        assert_eq!(config.wheel.step_percent, 25);
        assert_eq!(warnings.len(), 4);
    }

    #[test]
    fn example_file_matches_the_defaults() {
        let (config, warnings) = parse(include_str!("../config.example.json")).unwrap();
        assert_eq!(config, Config::default());
        assert!(warnings.is_empty());
    }

    #[test]
    fn broken_file_falls_back_and_is_kept_aside() {
        let dir = std::env::temp_dir().join(format!("traytone-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        fs::write(&path, "{ broken").unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.config, Config::default());
        assert_eq!(loaded.warnings.len(), 1);
        assert!(!loaded.missing);
        let copy = fs::read_to_string(with_suffix(&path, ".invalid")).unwrap();
        assert_eq!(copy, "{ broken");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("traytone-cfg-{}", std::process::id()));
        let path = dir.join("sub").join("config.json");
        assert!(load(&path).missing);
        let mut config = Config::default();
        config.pulse.device_name = "Soundbar (Generic HDMI)".into();
        config.save(&path).unwrap();
        config.wheel.mode = WheelMode::Direct;
        config.save(&path).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.config, config);
        assert!(!loaded.missing && loaded.warnings.is_empty());
        assert!(!with_suffix(&path, ".tmp").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
