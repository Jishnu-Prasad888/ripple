//! Tauri commands: the frontend's API, specified in `docs/IPC.md`.

use crate::automation::{ActionsConfig, AppEvent, AutomationState, RemoteConfig};
use crate::setups::{self, SetupInfo};
use crate::state::{self, AppState, Channels, SourceMode, lock};
use crate::{audio, paths};
use base64::Engine as _;
use ripple_engine::{BodeParams, CalStep, CalibrationResult, RunAction, Settings, Status};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::State;
use tauri::ipc::{Channel, Response};

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[tauri::command]
pub fn subscribe(
    state: State<'_, AppState>,
    frames: Channel<Response>,
    status: Channel<Status>,
    events: Channel<AppEvent>,
) {
    *lock(&state.channels) = Some(Channels {
        frames,
        status,
        events,
    });
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state.settings()
}

#[tauri::command]
pub fn apply_settings(state: State<'_, AppState>, settings: Settings) -> CmdResult<Settings> {
    let s = state.engine.apply_settings(settings).map_err(err)?;
    state.store_settings(&s);
    Ok(s)
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Run,
    Stop,
    Single,
    TogglePause,
}

#[tauri::command]
pub fn run_control(state: State<'_, AppState>, action: Action) -> CmdResult<()> {
    let a = match action {
        Action::Run => RunAction::Run,
        Action::Stop => RunAction::Stop,
        Action::Single => RunAction::Single,
        Action::TogglePause => RunAction::TogglePause,
    };
    state.engine.run_control(a).map_err(err)
}

#[tauri::command]
pub async fn autoset(state: State<'_, AppState>) -> CmdResult<Settings> {
    let engine = state.engine.clone();
    let mut s = tauri::async_runtime::spawn_blocking(move || engine.autoset())
        .await
        .map_err(err)?
        .map_err(err)?;
    // Keep UI-only fields the engine does not own.
    let cur = state.settings();
    s.display.columns = cur.display.columns;
    s.theme = cur.theme;
    state.store_settings(&s);
    Ok(s)
}

#[tauri::command]
pub fn history_step(state: State<'_, AppState>, delta: i32) -> CmdResult<()> {
    state.engine.history_step(delta).map_err(err)
}

#[tauri::command]
pub fn set_reference(
    state: State<'_, AppState>,
    slot: usize,
    channel: Option<u8>,
) -> CmdResult<()> {
    state.engine.set_reference(slot, channel).map_err(err)
}

#[tauri::command]
pub fn save_capture(
    state: State<'_, AppState>,
    path: Option<String>,
    note: String,
    tags: Vec<String>,
) -> CmdResult<String> {
    let cap = state
        .engine
        .capture(&note, &tags)
        .map_err(err)?
        .ok_or_else(|| "nothing to save yet".to_string())?;
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let dir = paths::captures_dir();
            std::fs::create_dir_all(&dir).map_err(err)?;
            dir.join(format!("ripple_{}.ripple", paths::stamp()))
        }
    };
    ripple_file::save(&path, &cap).map_err(err)?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn open_capture(state: State<'_, AppState>, path: String) -> CmdResult<()> {
    let cap = ripple_file::load(&path).map_err(err)?;
    // Restore the view the capture was saved with, keeping this window's
    // width and theme.
    if let Some(mut s) = ripple_engine::engine::settings_from_capture(&cap) {
        let cur = state.settings();
        s.display.columns = cur.display.columns;
        s.theme = cur.theme;
        let s = state.engine.apply_settings(s).map_err(err)?;
        state.store_settings(&s);
    }
    // Run replays the file through the pipeline like a live scope.
    let replay = ripple_sim::FileReplay::open(
        &path,
        ripple_sim::ReplayOptions {
            paced: true,
            looping: true,
        },
    )
    .map_err(err)?;
    state::switch_to(
        &state.engine,
        Box::new(replay),
        &state.serial,
        &state.source,
        SourceMode::File(path.clone()),
    )?;
    state.engine.show_capture(&cap).map_err(err)
}

#[tauri::command]
pub fn close_capture(state: State<'_, AppState>) -> CmdResult<()> {
    connect_live(&state)
}

fn connect_live(state: &AppState) -> CmdResult<()> {
    match state::open_hardware() {
        Ok(dev) => state::switch_to(
            &state.engine,
            dev,
            &state.serial,
            &state.source,
            SourceMode::Hardware,
        ),
        Err(_) => state::switch_to(
            &state.engine,
            state::open_demo(),
            &state.serial,
            &state.source,
            SourceMode::DemoFallback,
        ),
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Npy,
    Wav,
    /// sigrok session (v3).
    Sr,
    /// Value Change Dump (v3).
    Vcd,
}

#[tauri::command]
pub fn export_capture(
    state: State<'_, AppState>,
    path: String,
    format: ExportFormat,
) -> CmdResult<()> {
    let cap = state
        .engine
        .capture("", &[])
        .map_err(err)?
        .ok_or_else(|| "nothing to export yet".to_string())?;
    match format {
        ExportFormat::Csv => ripple_file::export_csv(&path, &cap),
        ExportFormat::Npy => ripple_file::export_npy(&path, &cap),
        ExportFormat::Wav => ripple_file::export_wav(&path, &cap),
        ExportFormat::Sr => ripple_file::export_sr(&path, &cap),
        ExportFormat::Vcd => ripple_file::export_vcd(&path, &cap),
    }
    .map_err(err)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    path: String,
    name: String,
    timestamp: String,
    note: String,
    tags: Vec<String>,
    sample_rate: u32,
    record_length: u64,
    channels: usize,
    /// One per stored channel; empty for files without one.
    thumbnail: Vec<ripple_file::Thumbnail>,
}

#[tauri::command]
pub fn list_captures() -> CmdResult<Vec<CaptureInfo>> {
    let dir = paths::captures_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(Vec::new());
    };
    let mut out: Vec<CaptureInfo> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "ripple"))
        .filter_map(|p| {
            let meta = ripple_file::read_meta(&p).ok()?;
            let ts = chrono::DateTime::from_timestamp_millis(meta.created_unix_ms)
                .map(|t| t.with_timezone(&chrono::Local).to_rfc3339())
                .unwrap_or_default();
            Some(CaptureInfo {
                name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: p.display().to_string(),
                timestamp: ts,
                note: meta.note.clone(),
                tags: meta.tags.clone(),
                sample_rate: meta.sample_rate_hz,
                record_length: meta.samples_per_channel,
                channels: meta.channel_count(),
                thumbnail: meta.thumbnail.clone().unwrap_or_default(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(out)
}

#[tauri::command]
pub fn save_screenshot(png_base64: String, copy: bool) -> CmdResult<String> {
    let b64 = png_base64
        .split_once("base64,")
        .map_or(png_base64.as_str(), |(_, b)| b);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(err)?;
    if copy {
        let decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
        let mut reader = decoder.read_info().map_err(err)?;
        let mut buf = vec![0; reader.output_buffer_size().ok_or("image too large")?];
        let info = reader.next_frame(&mut buf).map_err(err)?;
        let rgba = to_rgba(&buf[..info.buffer_size()], info.color_type)?;
        let mut cb = arboard::Clipboard::new().map_err(err)?;
        cb.set_image(arboard::ImageData {
            width: info.width as usize,
            height: info.height as usize,
            bytes: rgba.into(),
        })
        .map_err(err)?;
        return Ok("clipboard".into());
    }
    let dir = paths::pictures_dir();
    std::fs::create_dir_all(&dir).map_err(err)?;
    let path = dir.join(format!("ripple_{}.png", paths::stamp()));
    std::fs::write(&path, bytes).map_err(err)?;
    Ok(path.display().to_string())
}

fn to_rgba(data: &[u8], color: png::ColorType) -> CmdResult<Vec<u8>> {
    Ok(match color {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => data
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => data.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err("indexed PNG not supported".into()),
    })
}

#[tauri::command]
pub async fn calibration_measure(
    state: State<'_, AppState>,
    step: CalStep,
    channel: usize,
) -> CmdResult<CalibrationResult> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.calibration_measure(step, channel))
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
pub fn calibration_commit(state: State<'_, AppState>, to_eeprom: bool) -> CmdResult<()> {
    let cal = state.engine.calibration().map_err(err)?;
    let serial = lock(&state.serial)
        .clone()
        .ok_or("this device has no serial number")?;
    state::save_calibration(&serial, &cal)?;
    if to_eeprom {
        if *lock(&state.source) != SourceMode::Hardware {
            return Err("saved to the config file; EEPROM needs the real scope".into());
        }
        state.engine.write_device_calibration(cal).map_err(err)?;
    }
    Ok(())
}

#[tauri::command]
pub fn calibration_reset(state: State<'_, AppState>) -> CmdResult<()> {
    if let Some(serial) = lock(&state.serial).clone() {
        let _ = std::fs::remove_file(paths::calibration_file(&serial));
    }
    let dev = state.engine.read_device_calibration().ok().flatten();
    let cal = dev.unwrap_or_default();
    state
        .engine
        .set_calibration(cal, cal != ripple_core::Calibration::default())
        .map_err(err)
}

#[tauri::command]
pub fn connect_demo(state: State<'_, AppState>) -> CmdResult<()> {
    state::switch_to(
        &state.engine,
        state::open_demo(),
        &state.serial,
        &state.source,
        SourceMode::Demo,
    )
}

#[tauri::command]
pub fn connect_hardware(state: State<'_, AppState>) -> CmdResult<()> {
    let dev = state::open_hardware()?;
    state::switch_to(
        &state.engine,
        dev,
        &state.serial,
        &state.source,
        SourceMode::Hardware,
    )
}

// ----- v2: SVG, setups, logger, Bode -------------------------------------------

#[tauri::command]
pub fn save_svg(svg: String, path: Option<String>) -> CmdResult<String> {
    if !svg.contains("<svg") {
        return Err("not an SVG document".into());
    }
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let dir = paths::pictures_dir();
            std::fs::create_dir_all(&dir).map_err(err)?;
            dir.join(format!("ripple_{}.svg", paths::stamp()))
        }
    };
    std::fs::write(&path, svg).map_err(err)?;
    Ok(path.display().to_string())
}

/// Write an HTML report (v3); `None` = `~/Documents/Ripple` next to the captures.
#[tauri::command]
pub fn save_report(html: String, path: Option<String>) -> CmdResult<String> {
    if !html.trim_start().starts_with("<!DOCTYPE html>") {
        return Err("not an HTML document".into());
    }
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let dir = paths::captures_dir();
            std::fs::create_dir_all(&dir).map_err(err)?;
            dir.join(format!("ripple_report_{}.html", paths::stamp()))
        }
    };
    std::fs::write(&path, html).map_err(err)?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub fn list_setups() -> Vec<SetupInfo> {
    setups::list(&paths::setups_dir())
}

#[tauri::command]
pub fn save_setup(state: State<'_, AppState>, name: String) -> CmdResult<()> {
    setups::save(&paths::setups_dir(), &name, &state.settings())
}

#[tauri::command]
pub fn load_setup(state: State<'_, AppState>, name: String) -> CmdResult<Settings> {
    let s = setups::load(&paths::setups_dir(), &name, &state.settings())?;
    let s = state.engine.apply_settings(s).map_err(err)?;
    state.store_settings(&s);
    Ok(s)
}

#[tauri::command]
pub fn delete_setup(name: String) -> CmdResult<()> {
    setups::delete(&paths::setups_dir(), &name)
}

#[tauri::command]
pub fn logger_start(
    state: State<'_, AppState>,
    path: Option<String>,
    max_bytes: Option<u64>,
) -> CmdResult<String> {
    let path = match path {
        Some(p) => PathBuf::from(p),
        None => {
            let dir = paths::captures_dir();
            std::fs::create_dir_all(&dir).map_err(err)?;
            dir.join(format!("ripple_log_{}.ripple", paths::stamp()))
        }
    };
    state
        .engine
        .logger_start(path.clone(), max_bytes)
        .map_err(err)?;
    Ok(path.display().to_string())
}

#[tauri::command]
pub async fn logger_stop(state: State<'_, AppState>) -> CmdResult<()> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || engine.logger_stop())
        .await
        .map_err(err)?
        .map_err(err)?;
    Ok(())
}

#[tauri::command]
pub fn list_audio_outputs() -> CmdResult<Vec<String>> {
    audio::list_outputs()
}

#[tauri::command]
pub async fn bode_start(
    state: State<'_, AppState>,
    start_hz: f64,
    stop_hz: f64,
    points: usize,
    amplitude: f32,
    device: Option<String>,
) -> CmdResult<()> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let out = audio::SoundCardTone::open(device.as_deref())?;
        // The useful range ends at about 0.4 × the sound card's rate.
        let limit = 0.4 * out.sample_rate();
        let params = BodeParams {
            start_hz: start_hz.min(limit),
            stop_hz: stop_hz.min(limit),
            points,
            amplitude,
            ..BodeParams::default()
        };
        engine.bode_start(params, Box::new(out)).map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn bode_stop(state: State<'_, AppState>) -> CmdResult<()> {
    state.engine.bode_stop().map_err(err)
}

/// libsigrokdecode's state and decoder list; loads it on first call.
#[tauri::command]
pub async fn sigrok_status() -> CmdResult<ripple_engine::sigrok::SigrokStatus> {
    tauri::async_runtime::spawn_blocking(ripple_engine::sigrok::status)
        .await
        .map_err(err)
}

/// Run lane `lane`'s sigrok decoder over the record on screen.
#[tauri::command]
pub async fn sigrok_decode(
    state: State<'_, AppState>,
    lane: usize,
) -> CmdResult<ripple_engine::sigrok::LaneDecoded> {
    let engine = state.engine.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let snap = engine
            .snapshot()
            .map_err(err)?
            .ok_or_else(|| "nothing to decode yet".to_string())?;
        ripple_engine::sigrok::decode_lane(&snap, lane)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
pub fn get_automation(state: State<'_, AppState>) -> AutomationState {
    state.automation.state()
}

/// Turn the remote-control server on or off (v3).
#[tauri::command]
pub fn set_remote(state: State<'_, AppState>, remote: RemoteConfig) -> CmdResult<AutomationState> {
    state.automation.set_remote(remote)
}

/// Event actions (v3). Only the UI can change these.
#[tauri::command]
pub fn set_actions(
    state: State<'_, AppState>,
    actions: ActionsConfig,
) -> CmdResult<AutomationState> {
    state.automation.set_actions(actions)
}

/// Start, retune or stop the component tester's sound-card sine (v3).
#[tauri::command]
pub async fn curve_tone(
    state: State<'_, AppState>,
    on: bool,
    freq: f64,
    level: f32,
    device: Option<String>,
) -> CmdResult<()> {
    use ripple_engine::ToneOutput as _;
    let slot = state.tone.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut tone = lock(&slot);
        if !on {
            // Dropping the output closes its stream.
            *tone = None;
            return Ok(());
        }
        if tone.is_none() {
            *tone = Some(audio::SoundCardTone::open(device.as_deref())?);
        }
        let t = tone.as_mut().ok_or("no sound card")?;
        t.play(freq, level.clamp(0.0, 1.0))
    })
    .await
    .map_err(err)?
}

/// Put a part on the simulator's component tester (v3): "resistor",
/// "diode", "capacitor", "open" or "short", driven like the tester's
/// settings say; null puts the demo signals back. Demo source only.
#[tauri::command]
pub fn curve_demo(state: State<'_, AppState>, part: Option<String>) -> CmdResult<String> {
    use ripple_engine::settings::CurveDrive;
    use ripple_sim::curve::{Component, Drive, curve_tracer};
    if !matches!(
        *lock(&state.source),
        SourceMode::Demo | SourceMode::DemoFallback
    ) {
        return Err("demo parts need the demo source".into());
    }
    let Some(part) = part else {
        return state::switch_to(
            &state.engine,
            state::open_demo(),
            &state.serial,
            &state.source,
            SourceMode::Demo,
        )
        .map(|()| "demo signals".to_string());
    };
    let handle = state::demo_handle().ok_or("no simulator")?;
    let s = state.settings();
    let c = s.analysis.curve;
    let drive = match c.drive {
        CurveDrive::Calibration => Drive::Calibration {
            hz: s.cal_output_hz,
        },
        CurveDrive::Sound | CurveDrive::External => Drive::Sine {
            hz: c.tone_hz,
            peak: 2.0,
        },
    };
    let square = matches!(drive, Drive::Calibration { .. });
    let (component, name) = match part.as_str() {
        "resistor" => (Component::Resistor { ohms: 2200.0 }, "2.2 kΩ resistor"),
        "diode" => (Component::SILICON_DIODE, "silicon diode"),
        "capacitor" if square => (Component::Capacitor { farads: 100e-9 }, "100 nF capacitor"),
        "capacitor" => (Component::Capacitor { farads: 1e-6 }, "1 µF capacitor"),
        "open" => (Component::Open, "nothing (open)"),
        "short" => (Component::Short, "a short"),
        other => return Err(format!("unknown part {other:?}")),
    };
    if !handle.set_signals(curve_tracer(drive, c.ohms, component)) {
        return Err("the simulator has stopped".into());
    }
    Ok(name.to_string())
}
