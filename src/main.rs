mod app;
mod audio;
mod autostart;
mod config;
mod install;
mod log;
mod settings;
mod tray;
mod update;
mod wheel;

/// Control IDs from `assets/resource.h`.
#[allow(dead_code)]
mod resource {
    include!(concat!(env!("OUT_DIR"), "/resource.rs"));
}

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use windows::Win32::System::Com::COINIT_MULTITHREADED;

const HELP: &str = "\
TrayTone – hält Soundbars wach und regelt die Lautstärke per Mausrad über der Taskleiste.

Aufruf:
  traytone                             im Infobereich starten
  traytone list                        Wiedergabegeräte anzeigen
  traytone pulse [--device <ID|Name>]  einen Puls abspielen
  traytone install                     für den aktuellen Benutzer installieren
  traytone uninstall [--quiet]         wieder entfernen

Optionen:
  --config <Datei>   andere Konfigurationsdatei verwenden
  -h, --help         diese Hilfe
  -V, --version      Version

Mehr Infos: https://github.com/Shrekmachine/traytone";

enum Command {
    Daemon,
    List,
    Pulse { device: Option<String> },
    Install,
    Uninstall { quiet: bool },
}

struct Args {
    command: Command,
    config: Option<PathBuf>,
}

/// `None` means that help or version was printed and there is nothing left to do.
fn parse_args() -> Result<Option<Args>, lexopt::Error> {
    use lexopt::prelude::*;
    let mut parser = lexopt::Parser::from_env();
    let mut args = Args {
        command: Command::Daemon,
        config: None,
    };
    let mut has_command = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Long("config") => {
                let path = std::path::absolute(parser.value()?).map_err(|e| e.to_string())?;
                args.config = Some(path);
            }
            Long("device") if matches!(args.command, Command::Pulse { .. }) => {
                args.command = Command::Pulse {
                    device: Some(parser.value()?.string()?),
                };
            }
            Long("quiet") if matches!(args.command, Command::Uninstall { .. }) => {
                args.command = Command::Uninstall { quiet: true };
            }
            Short('h') | Long("help") => {
                println!("{HELP}");
                return Ok(None);
            }
            Short('V') | Long("version") => {
                println!("traytone {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            Value(v) if !has_command => {
                args.command = match v.to_str() {
                    Some("list") => Command::List,
                    Some("pulse") => Command::Pulse { device: None },
                    Some("install") => Command::Install,
                    Some("uninstall") => Command::Uninstall { quiet: false },
                    _ => return Err(format!("unbekannter Befehl {v:?}").into()),
                };
                has_command = true;
            }
            _ => return Err(arg.unexpected()),
        }
    }
    Ok(Some(args))
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fehler: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    let config_path = args.config.clone().unwrap_or_else(config::default_path);
    let result = match args.command {
        Command::Daemon => app::run(args.config.as_deref()),
        Command::List => list(),
        Command::Pulse { device } => pulse(&config_path, device),
        Command::Install => install::install(args.config.as_deref()),
        Command::Uninstall { quiet } => install::uninstall(quiet),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::FAILURE
        }
    }
}

fn list() -> Result<(), String> {
    let _com = audio::Com::init(COINIT_MULTITHREADED);
    let devices =
        audio::devices::list().map_err(|e| audio::describe_error("Geräte auflisten", &e))?;
    if devices.is_empty() {
        println!("Keine aktiven Wiedergabegeräte gefunden.");
    }
    for d in devices {
        println!(
            "{}{}",
            d.name,
            if d.is_default {
                "  [Standardgerät]"
            } else {
                ""
            }
        );
        println!("  ID:     {}", d.id);
        println!("  Format: {}", d.format);
    }
    Ok(())
}

fn pulse(config_path: &Path, device: Option<String>) -> Result<(), String> {
    let loaded = config::load(config_path);
    loaded.warnings.iter().for_each(log::warn);
    let mut cfg = loaded.config.pulse;
    if let Some(device) = device {
        // Matched against the IDs first, then against the names.
        cfg.device_id = device.clone();
        cfg.device_name = device;
    }
    let _com = audio::Com::init(COINIT_MULTITHREADED);
    let report = audio::pulse(&cfg, true)?;
    println!("Puls abgespielt auf: {}", report.device);
    if report.muted {
        println!("Hinweis: Das Gerät ist in Windows stummgeschaltet.");
    }
    Ok(())
}
