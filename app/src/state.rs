//! Application state shared by the Tauri commands.

use crate::automation::{AppEvent, Automation, Shared};
use crate::paths;
use ripple_core::calibration::Calibration;
use ripple_core::device::Device;
use ripple_engine::{Engine, Settings, Sink, Status};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use tauri::ipc::{Channel, Response};

/// What is currently feeding the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceMode {
    Hardware,
    /// No scope found: the engine idles on `NoDevice` and the hotplug
    /// watcher looks for one every two seconds.
    None,
    File(String),
}

pub struct Channels {
    pub frames: Channel<Response>,
    pub status: Channel<Status>,
    /// v3: settings changed remotely, event actions.
    pub events: Channel<AppEvent>,
}

/// Forwards engine output to the frontend's IPC channels, and keeps the
/// latest status for remote control and event actions.
struct TauriSink {
    channels: Arc<Mutex<Option<Channels>>>,
    latest: Arc<Mutex<Option<Status>>>,
    automation: Arc<OnceLock<Arc<Automation>>>,
}

impl Sink for TauriSink {
    fn frame(&mut self, bytes: &[u8]) {
        if let Ok(guard) = self.channels.lock() {
            if let Some(c) = guard.as_ref() {
                let _ = c.frames.send(Response::new(bytes.to_vec()));
            }
        }
    }
    fn status(&mut self, status: &Status) {
        if let Ok(guard) = self.channels.lock() {
            if let Some(c) = guard.as_ref() {
                let _ = c.status.send(status.clone());
            }
        }
        *lock(&self.latest) = Some(status.clone());
        if let Some(a) = self.automation.get() {
            a.status(status);
        }
    }
}

pub struct AppState {
    pub engine: Arc<Engine>,
    pub channels: Arc<Mutex<Option<Channels>>>,
    settings: Arc<Mutex<Settings>>,
    settings_dirty: Arc<AtomicBool>,
    pub source: Arc<Mutex<SourceMode>>,
    pub serial: Arc<Mutex<Option<String>>>,
    /// Why the last attempt to open the scope failed, for the "No scope"
    /// dialog. Cleared once a scope opens.
    pub last_error: Arc<Mutex<Option<String>>>,
    /// Held while opening a scope, so the hotplug watcher and a manual
    /// connect never open it at the same time.
    pub connecting: Arc<Mutex<()>>,
    pub automation: Arc<Automation>,
    /// The component tester's sound-card drive, while it plays.
    pub tone: Arc<Mutex<Option<crate::audio::SoundCardTone>>>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn open_hardware() -> Result<Box<dyn Device>, String> {
    hantek_usb::Hantek6022::<hantek_usb::NusbConnector>::open()
        .map(|d| Box::new(d) as Box<dyn Device>)
        .map_err(|e| e.to_string())
}

/// The stand-in while no scope is connected.
pub fn open_none() -> Box<dyn Device> {
    Box::new(ripple_core::NoDevice::new())
}

pub fn load_calibration(serial: &str) -> Option<Calibration> {
    let text = std::fs::read_to_string(paths::calibration_file(serial)).ok()?;
    toml::from_str(&text).ok()
}

pub fn save_calibration(serial: &str, cal: &Calibration) -> Result<(), String> {
    let path = paths::calibration_file(serial);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = toml::to_string_pretty(cal).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())
}

fn load_settings() -> Settings {
    std::fs::read_to_string(paths::settings_file())
        .ok()
        .and_then(|t| toml::from_str::<Settings>(&t).ok())
        .unwrap_or_default()
        .normalized()
}

impl AppState {
    pub fn start() -> Result<AppState, String> {
        let mut last_error = None;
        let (device, mode) = match open_hardware() {
            Ok(d) => (d, SourceMode::Hardware),
            Err(e) => {
                tracing::info!("no scope ({e}); waiting for one");
                last_error = Some(e);
                (open_none(), SourceMode::None)
            }
        };
        let serial = device.info().serial.clone();
        let file_cal = match (&mode, &serial) {
            (SourceMode::Hardware, Some(s)) => load_calibration(s),
            _ => None,
        };
        let settings = load_settings();
        let channels = Arc::new(Mutex::new(None));
        let latest = Arc::new(Mutex::new(None));
        let slot = Arc::new(OnceLock::new());
        let sink = TauriSink {
            channels: channels.clone(),
            latest: latest.clone(),
            automation: slot.clone(),
        };
        let engine = Arc::new(
            Engine::start(device, settings.clone(), file_cal, Box::new(sink))
                .map_err(|e| e.to_string())?,
        );
        let settings = Arc::new(Mutex::new(settings));
        let settings_dirty = Arc::new(AtomicBool::new(false));
        let automation = Automation::start(Shared {
            engine: engine.clone(),
            settings: settings.clone(),
            settings_dirty: settings_dirty.clone(),
            channels: channels.clone(),
            status: latest,
        });
        let _ = slot.set(automation.clone());
        let state = AppState {
            engine,
            channels,
            settings,
            settings_dirty,
            source: Arc::new(Mutex::new(mode)),
            serial: Arc::new(Mutex::new(serial)),
            last_error: Arc::new(Mutex::new(last_error)),
            connecting: Arc::new(Mutex::new(())),
            automation,
            tone: Arc::new(Mutex::new(None)),
        };
        state.spawn_settings_saver();
        state.spawn_hotplug_watcher();
        Ok(state)
    }

    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn store_settings(&self, s: &Settings) {
        *lock(&self.settings) = s.clone();
        self.settings_dirty.store(true, Ordering::Relaxed);
    }

    pub fn save_settings_now(&self) {
        let s = self.settings();
        if let Err(e) = write_settings(&s) {
            tracing::warn!("could not save settings: {e}");
        }
        self.settings_dirty.store(false, Ordering::Relaxed);
    }

    /// Write settings at most once a second, off the command path.
    fn spawn_settings_saver(&self) {
        let settings = self.settings.clone();
        let dirty = self.settings_dirty.clone();
        let _ = std::thread::Builder::new()
            .name("ripple-settings".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    if dirty.swap(false, Ordering::Relaxed) {
                        let s = lock(&settings).clone();
                        if let Err(e) = write_settings(&s) {
                            tracing::warn!("could not save settings: {e}");
                        }
                    }
                }
            });
    }

    /// While no scope is connected, look for one every two seconds and
    /// switch to it as soon as it appears.
    fn spawn_hotplug_watcher(&self) {
        let engine = self.engine.clone();
        let source = self.source.clone();
        let serial = self.serial.clone();
        let last_error = self.last_error.clone();
        let connecting = self.connecting.clone();
        let _ = std::thread::Builder::new()
            .name("ripple-hotplug".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(2));
                    if *lock(&source) != SourceMode::None {
                        continue;
                    }
                    // A manual connect is under way.
                    let Ok(_guard) = connecting.try_lock() else {
                        continue;
                    };
                    match open_hardware() {
                        Ok(dev) => {
                            tracing::info!("scope found");
                            *lock(&last_error) = None;
                            let _ = switch_to(&engine, dev, &serial, &source, SourceMode::Hardware);
                        }
                        Err(e) => *lock(&last_error) = Some(e),
                    }
                }
            });
    }
}

/// Install `device` in the engine and load its calibration.
pub fn switch_to(
    engine: &Engine,
    device: Box<dyn Device>,
    serial_slot: &Mutex<Option<String>>,
    source: &Mutex<SourceMode>,
    mode: SourceMode,
) -> Result<(), String> {
    let serial = device.info().serial.clone();
    let file = match &mode {
        SourceMode::File(p) => Some(p.clone()),
        _ => None,
    };
    let is_hw = mode == SourceMode::Hardware;
    engine
        .replace_device(device, file)
        .map_err(|e| e.to_string())?;
    if is_hw {
        let cal = serial.as_deref().and_then(load_calibration);
        match cal {
            Some(c) => engine.set_calibration(c, true).map_err(|e| e.to_string())?,
            None => {
                let dev_cal = engine.read_device_calibration().ok().flatten();
                let c = dev_cal.unwrap_or_default();
                engine
                    .set_calibration(c, c != Calibration::default())
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    *lock(serial_slot) = serial;
    *lock(source) = mode;
    Ok(())
}

fn write_settings(s: &Settings) -> Result<(), String> {
    let path = paths::settings_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = toml::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// settings.toml round-trips every v2 field, including the decoder
    /// thresholds' "auto" (TOML has no null).
    #[test]
    fn settings_roundtrip_through_toml() {
        let mut s = Settings::default();
        s.decoders[0].threshold = [Some(1.25), None];
        s.analysis.eye.bit_rate = Some(9600.0);
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        let d = Settings::default();
        let back: Settings = toml::from_str(&toml::to_string_pretty(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }
}
