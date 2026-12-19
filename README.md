# TrayTone

Kleines Tray-Programm für Windows 11 mit zwei Funktionen, die sich getrennt ein- und ausschalten lassen:

- **Puls:** hält eine Soundbar wach, auch wenn ein Kopfhörer das Standardgerät ist.
- **Mausrad:** ändert die Lautstärke, wenn der Mauszeiger über einer Taskleiste steht.

Eine einzelne EXE von rund 0,5 MB, ohne Dienst und ohne Adminrechte. Eine Installation ist möglich, aber
nicht nötig.

*TrayTone is a tiny Windows 11 tray tool that keeps a soundbar awake and adds mouse wheel volume control
to the taskbar. The user interface is in German.*

## Funktionen

### Puls

Viele Soundbars gehen nach einigen Minuten ohne Signal in den Standby. TrayTone spielt deshalb
regelmäßig ein leises Signal.

- Es spielt immer direkt auf dem gewählten Gerät, nie auf dem Windows-Standardgerät.
- Als Signal gibt es weißes, rosa und braunes Rauschen, einen Sinuston oder eine WAV-Datei.
- Vor dem Signal läuft Stille, weil HDMI und eARC die Verbindung neu aushandeln und dabei den Anfang
  verschlucken.
- Der Puls setzt aus, solange auf dem Gerät schon Ton läuft. Auf Wunsch pausiert er auch, wenn länger
  niemand Maus oder Tastatur benutzt.
- Nach dem Aufwachen des PCs folgt sofort ein Puls.
- Fehlt das Gerät, versucht TrayTone es mit wachsendem Abstand erneut. Hat Windows dem Gerät nach dem
  Umstecken eine neue ID gegeben, findet TrayTone es über den Namen.

### Mausrad

Funktioniert über der Haupttaskleiste und über den Taskleisten weiterer Monitore. Die Taskleiste selbst
bekommt das Scrollen nicht mit.

Es zählt immer die volle Breite und Höhe der Leiste. Zeigt ein Programm wie Start11 sie als einzelne
Inseln an, reagiert das Mausrad also auch dazwischen. Vollbildprogramme sind ausgenommen.

| Modus | Verhalten |
|---|---|
| Lautstärketasten (`keys`) | Zeigt die Lautstärkeanzeige von Windows, Schrittweite 2 % |
| Direkt (`direct`) | Eigene Schrittweite, ohne Anzeige |

## Download und Installation

1. Lade die aktuelle `traytone.exe` unter [Releases](https://github.com/Shrekmachine/traytone/releases)
   herunter und starte sie. Beim ersten Start öffnen sich die Einstellungen.
2. Wähle das Gerät und prüfe es mit **Test-Puls**.
3. Klicke unten links auf **TrayTone installieren…**. Danach kannst du den Download löschen.

Die Installation kopiert die EXE nach `%LOCALAPPDATA%\Programs\TrayTone` und legt Einträge im Startmenü und
unter **Einstellungen → Apps → Installierte Apps** an. Dort entfernst du TrayTone auch wieder. Beim
Deinstallieren entscheidest du, ob Einstellungen und Log gelöscht werden.

Ohne Installation läuft TrayTone aus jedem Ordner. Von wo es gerade läuft, steht unten in den
Einstellungen. Schalte den Autostart neu ein, wenn du die EXE
verschiebst, denn er merkt sich den Ort.

**SmartScreen:** Die EXE ist nicht signiert. Windows zeigt deshalb beim ersten Start eventuell „Der
Computer wurde durch Windows geschützt“. Mit **Weitere Informationen → Trotzdem ausführen** startet das
Programm. Ob der Download unverändert ist, zeigt der Vergleich mit der Datei `traytone.exe.sha256` aus
dem Release:

```powershell
Get-FileHash .\traytone.exe
```

## Updates

TrayTone fragt einmal am Tag bei GitHub nach, ob es eine neue Version gibt, und meldet sie. Geladen und
installiert wird erst, wenn du zustimmst. Danach startet TrayTone neu, die Einstellungen bleiben erhalten.

- Von Hand suchst du im Tray-Menü oder in den Einstellungen. Dort schaltest du die tägliche Suche auch ab.
- Übertragen wird dabei nur die Versionsnummer von TrayTone. Wie bei jedem Abruf sieht GitHub die
  IP-Adresse.
- Ein Download wird nur verwendet, wenn seine Prüfsumme zur Datei `traytone.exe.sha256` aus dem Release
  passt und er sich mit der erwarteten Version meldet.

## Bedienung

Ein Rechtsklick auf das Tray-Symbol öffnet das Menü, ein Doppelklick die Einstellungen. Läuft TrayTone
schon, öffnet auch ein weiterer Start der EXE die Einstellungen.

Das Symbol lässt sich in den Einstellungen ausblenden. An die Einstellungen kommst du dann, indem du die
EXE noch einmal startest.

Ohne Installation entfernst du TrayTone so: Autostart in den Einstellungen abschalten, TrayTone beenden und
die EXE sowie den Ordner `%APPDATA%\TrayTone` löschen.

### Kommandozeile

```text
traytone                             im Infobereich starten
traytone list                        Wiedergabegeräte mit ID, Name und Format anzeigen
traytone pulse [--device <ID|Name>]  einen Puls abspielen
traytone install                     für den aktuellen Benutzer installieren
traytone uninstall [--quiet]         wieder entfernen, mit --quiet ohne Rückfrage
```

Ohne `--device` nutzt `pulse` das Gerät aus der Config. Der Exitcode ist 0 bei Erfolg, 1 bei einem Fehler
und 2 bei einem falschen Aufruf. Mit `--config <Datei>` verwendet TrayTone eine andere Config.

## Config

Die Einstellungen liegen in `%APPDATA%\TrayTone\config.json`. Normalerweise änderst du sie im Dialog. Wer
die Datei von Hand bearbeitet, beendet TrayTone vorher, denn sie wird nur beim Start gelesen. Eine Vorlage
ist [config.example.json](config.example.json).

Fehlende Einträge bekommen den Standardwert, Zahlen außerhalb des Bereichs den nächsten erlaubten Wert.
Ist die Datei kein gültiges JSON, gelten die Standardwerte. Die fehlerhafte Datei bleibt als
`config.json.invalid` erhalten.

### Allgemein

| Eintrag | Standard | Bedeutung |
|---|---|---|
| `tray_icon` | `true` | Symbol im Infobereich anzeigen |
| `check_updates` | `true` | Einmal am Tag nach Updates suchen |

### `pulse`

| Eintrag | Standard | Bedeutung |
|---|---|---|
| `enabled` | `true` | Puls an oder aus |
| `device_id` | `""` | Geräte-ID aus `traytone list` |
| `device_name` | `""` | Gerätename, falls die ID nicht mehr passt |
| `interval_minutes` | `8` | Abstand der Pulse in Minuten, 1 bis 240 |
| `signal` | `"noise"` | `noise`, `sine` oder `wav` |
| `noise_color` | `"pink"` | `white`, `pink` oder `brown` |
| `sine_hz` | `40` | Frequenz des Sinustons in Hz, 10 bis 20000 |
| `wav_path` | `""` | WAV-Datei (PCM oder 32-Bit-Float, bis 32 MB), wird ganz abgespielt |
| `duration_ms` | `2000` | Dauer von Rauschen oder Sinuston, 100 bis 30000 |
| `lead_in_ms` | `1500` | Stille vor dem Signal, 0 bis 10000 |
| `fade_in_ms` | `250` | Einblenden, 0 bis 10000 |
| `fade_out_ms` | `250` | Ausblenden, 0 bis 10000 |
| `level_db` | `-40` | Spitzenpegel in dBFS, -90 bis 0 |
| `skip_when_playing` | `true` | Aussetzen, wenn auf dem Gerät schon Ton läuft |
| `pause_when_idle` | `false` | Pausieren, wenn niemand Maus oder Tastatur benutzt |
| `idle_minutes` | `30` | Minuten ohne Eingabe bis zur Pause, 1 bis 1440 |

### `wheel`

| Eintrag | Standard | Bedeutung |
|---|---|---|
| `enabled` | `true` | Mausrad an oder aus |
| `mode` | `"keys"` | `keys` oder `direct` |
| `step_percent` | `2` | Schrittweite in Prozent für `direct`, 1 bis 25 |

## Fehlersuche

- **Was ist passiert?** Das Log `%APPDATA%\TrayTone\traytone.log` nennt jeden Puls und jeden Fehler. Es
  wird auf zwei Dateien mit je 512 KB begrenzt.
- **Die Soundbar geht trotzdem aus:** Pegel oder Dauer erhöhen und das Intervall verkürzen. Der Pegel
  wirkt zusätzlich zur Windows-Lautstärke des Geräts. Ist das Gerät stummgeschaltet, kommt kein Signal an.
- **Das Mausrad reagiert nicht:** Solange ein Programm mit Adminrechten im Vordergrund ist, gibt Windows
  Eingaben nicht an TrayTone weiter.
- **Beim Start blitzt ein Konsolenfenster auf:** Das passiert nur vor Windows 11 24H2.

## Build

Nötig sind [Rust](https://rustup.rs) (ab 1.88) sowie die Visual Studio Build Tools mit C++-Compiler und
Windows-SDK.

```powershell
cargo build --release
```

```powershell
cargo test
```

Zwei weitere Tests brauchen einen echten Desktop. Einer prüft die sichtbaren Taskleisten, der andere spielt
einen Puls und prüft, dass er nur auf dem angegebenen Gerät ankommt:

```powershell
$env:TRAYTONE_TEST_DEVICE = "<ID oder Name>"; cargo test -- --ignored --nocapture
```

Ein Release entsteht durch einen Tag `v<Version>`, der zur Version in `Cargo.toml` passt.

## Lizenz

[MIT](LICENSE)
