//! Remote control and event actions (v3).
//!
//! Both are configured from the UI only, through their own commands and
//! file (`automation.toml` next to the settings), never through
//! `Settings`: a remote client can change the scope but cannot turn on
//! running a command.

use crate::paths;
use crate::state::{Channels, lock};
use ripple_engine::remote::{DEFAULT_PORT, Host, Server};
use ripple_engine::status::RunState;
use ripple_engine::{Engine, RunAction, Settings, Snapshot, Status};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RemoteConfig {
    pub enabled: bool,
    pub port: u16,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        RemoteConfig {
            enabled: false,
            port: DEFAULT_PORT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActionEvent {
    #[default]
    Trigger,
    MaskFail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ActionsConfig {
    pub enabled: bool,
    pub on: ActionEvent,
    /// Save the record to the captures directory.
    pub save: bool,
    /// Ask the UI to beep.
    pub beep: bool,
    /// Run `command` through `sh -c`. Off until the user turns it on.
    pub run_command: bool,
    pub command: String,
    /// Seconds; events closer together than this are skipped.
    pub min_interval: f64,
}

pub const MIN_INTERVAL_FLOOR: f64 = 0.5;

impl Default for ActionsConfig {
    fn default() -> Self {
        ActionsConfig {
            enabled: false,
            on: ActionEvent::Trigger,
            save: true,
            beep: false,
            run_command: false,
            command: String::new(),
            min_interval: 2.0,
        }
    }
}

impl ActionsConfig {
    pub fn normalized(mut self) -> Self {
        if !self.min_interval.is_finite() {
            self.min_interval = 2.0;
        }
        self.min_interval = self.min_interval.clamp(MIN_INTERVAL_FLOOR, 86_400.0);
        self.command = self.command.trim().to_string();
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutomationConfig {
    pub remote: RemoteConfig,
    pub actions: ActionsConfig,
}

/// What `get_automation` reports.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationState {
    pub remote: RemoteConfig,
    pub actions: ActionsConfig,
    /// `127.0.0.1:5025` while listening.
    pub listening: Option<String>,
    pub clients: usize,
    pub remote_error: Option<String>,
    /// Actions run since the app started.
    pub fired: u64,
    pub last_error: Option<String>,
}

/// Pushed to the UI on the events channel.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AppEvent {
    /// A remote client changed the settings; the UI shows these.
    #[serde(rename_all = "camelCase")]
    Settings { settings: Box<Settings> },
    /// An event action ran.
    #[serde(rename_all = "camelCase")]
    Action {
        event: ActionEvent,
        beep: bool,
        saved: Option<String>,
        command: bool,
        error: Option<String>,
    },
}

fn config_file() -> PathBuf {
    paths::config_dir().join("automation.toml")
}

fn load_config() -> AutomationConfig {
    let mut c: AutomationConfig = std::fs::read_to_string(config_file())
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();
    c.actions = c.actions.normalized();
    c
}

fn save_config(c: &AutomationConfig) -> Result<(), String> {
    let path = config_file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let text = toml::to_string_pretty(c).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| e.to_string())
}

/// The pieces of the app state the server and the actions need.
#[derive(Clone)]
pub struct Shared {
    pub engine: Arc<Engine>,
    pub settings: Arc<Mutex<Settings>>,
    pub settings_dirty: Arc<AtomicBool>,
    pub channels: Arc<Mutex<Option<Channels>>>,
    pub status: Arc<Mutex<Option<Status>>>,
}

impl Shared {
    pub fn emit(&self, event: AppEvent) {
        if let Some(c) = lock(&self.channels).as_ref() {
            let _ = c.events.send(event);
        }
    }

    fn store(&self, s: &Settings) {
        *lock(&self.settings) = s.clone();
        self.settings_dirty.store(true, Ordering::Relaxed);
        self.emit(AppEvent::Settings {
            settings: Box::new(s.clone()),
        });
    }
}

struct AppHost(Shared);

impl Host for AppHost {
    fn identity(&self) -> (String, String) {
        lock(&self.0.status).as_ref().map_or_else(
            || ("Ripple".into(), String::new()),
            |s| {
                (
                    s.source.name.clone(),
                    s.source.serial.clone().unwrap_or_default(),
                )
            },
        )
    }
    fn settings(&self) -> Settings {
        lock(&self.0.settings).clone()
    }
    fn set_settings(&self, settings: Settings) -> Result<Settings, String> {
        let s = self
            .0
            .engine
            .apply_settings(settings)
            .map_err(|e| e.to_string())?;
        self.0.store(&s);
        Ok(s)
    }
    fn run(&self, action: RunAction) -> Result<(), String> {
        self.0
            .engine
            .run_control(action)
            .map_err(|e| e.to_string())?;
        if action == RunAction::Single {
            // The engine switched itself to single-shot; show it.
            let mut s = self.settings();
            s.trigger.mode = ripple_engine::settings::TriggerMode::Single;
            self.0.store(&s);
        }
        Ok(())
    }
    fn autoset(&self) -> Result<Settings, String> {
        let s = self.0.engine.autoset().map_err(|e| e.to_string())?;
        self.0.store(&s);
        Ok(s)
    }
    fn status(&self) -> Option<Status> {
        lock(&self.0.status).clone()
    }
    fn snapshot(&self) -> Result<Option<Snapshot>, String> {
        self.0.engine.snapshot().map_err(|e| e.to_string())
    }
}

/// Finds trigger and mask-failure events in the stream of statuses.
#[derive(Default)]
pub struct Detector {
    seq: Option<u64>,
    state: RunState,
    failed: Option<u64>,
}

impl Detector {
    /// The events in this status, compared with the previous one.
    pub fn feed(&mut self, st: &Status) -> Vec<ActionEvent> {
        let mut out = Vec::new();
        let new_record = self.seq.is_some_and(|s| s != st.record_seq) && st.record_seq != 0;
        // A new record that a trigger made: while triggering, or the
        // single shot that has just been taken (the engine then pauses).
        // Browsing history also changes the record; it is not an event.
        let triggered = st.state == RunState::Triggered
            || (st.state == RunState::Paused
                && matches!(
                    self.state,
                    RunState::SingleArmed | RunState::Triggered | RunState::Waiting
                ));
        if new_record && triggered && st.history.index.is_none() {
            out.push(ActionEvent::Trigger);
        }
        let failed = st.mask.as_ref().map(|m| m.failed);
        if let (Some(before), Some(now)) = (self.failed, failed) {
            if now > before {
                out.push(ActionEvent::MaskFail);
            }
        }
        self.seq = Some(st.record_seq);
        self.state = st.state;
        self.failed = failed;
        out
    }
}

struct ActionsRun {
    fired: u64,
    last_error: Option<String>,
    last_at: Option<Instant>,
    command_running: Arc<AtomicBool>,
}

pub struct Automation {
    shared: Shared,
    config: Mutex<AutomationConfig>,
    server: Mutex<Option<Server>>,
    remote_error: Mutex<Option<String>>,
    run: Mutex<ActionsRun>,
    tx: SyncSender<Status>,
}

impl Automation {
    /// Load the configuration, start the server if it is on, and the
    /// actions thread. Feed statuses with [`Automation::status`].
    pub fn start(shared: Shared) -> Arc<Automation> {
        let config = load_config();
        let (tx, rx) = sync_channel(32);
        let a = Arc::new(Automation {
            shared,
            config: Mutex::new(config.clone()),
            server: Mutex::new(None),
            remote_error: Mutex::new(None),
            run: Mutex::new(ActionsRun {
                fired: 0,
                last_error: None,
                last_at: None,
                command_running: Arc::new(AtomicBool::new(false)),
            }),
            tx,
        });
        a.apply_remote(&config.remote);
        let weak = Arc::downgrade(&a);
        let _ = std::thread::Builder::new()
            .name("ripple-actions".into())
            .spawn(move || actions_loop(&rx, &weak));
        a
    }

    /// From the engine's sink; never blocks.
    pub fn status(&self, st: &Status) {
        let _ = self.tx.try_send(st.clone());
    }

    pub fn state(&self) -> AutomationState {
        let c = lock(&self.config).clone();
        let server = lock(&self.server);
        let run = lock(&self.run);
        AutomationState {
            remote: c.remote,
            actions: c.actions,
            listening: server.as_ref().map(|s| s.addr().to_string()),
            clients: server.as_ref().map_or(0, Server::clients),
            remote_error: lock(&self.remote_error).clone(),
            fired: run.fired,
            last_error: run.last_error.clone(),
        }
    }

    pub fn set_remote(&self, remote: RemoteConfig) -> Result<AutomationState, String> {
        self.apply_remote(&remote);
        let c = {
            let mut c = lock(&self.config);
            c.remote = remote;
            c.clone()
        };
        save_config(&c)?;
        Ok(self.state())
    }

    pub fn set_actions(&self, actions: ActionsConfig) -> Result<AutomationState, String> {
        let c = {
            let mut c = lock(&self.config);
            c.actions = actions.normalized();
            c.clone()
        };
        lock(&self.run).last_error = None;
        save_config(&c)?;
        Ok(self.state())
    }

    fn apply_remote(&self, remote: &RemoteConfig) {
        let mut server = lock(&self.server);
        let same = server
            .as_ref()
            .is_some_and(|s| s.addr().port() == remote.port);
        if remote.enabled && same {
            return;
        }
        // Stop first, so a port change can rebind.
        *server = None;
        *lock(&self.remote_error) = None;
        if remote.enabled {
            match Server::start(Arc::new(AppHost(self.shared.clone())), remote.port) {
                Ok(s) => *server = Some(s),
                Err(e) => *lock(&self.remote_error) = Some(format!("port {}: {e}", remote.port)),
            }
        }
    }

    fn fire(&self, event: ActionEvent) {
        let cfg = lock(&self.config).actions.clone();
        if !cfg.enabled || cfg.on != event {
            return;
        }
        let command_running = {
            let mut run = lock(&self.run);
            let now = Instant::now();
            if run
                .last_at
                .is_some_and(|t| now.duration_since(t) < Duration::from_secs_f64(cfg.min_interval))
            {
                return;
            }
            run.last_at = Some(now);
            run.fired += 1;
            run.command_running.clone()
        };
        let mut errors = Vec::new();
        let saved = if cfg.save {
            match self.save(event) {
                Ok(p) => Some(p),
                Err(e) => {
                    errors.push(format!("save: {e}"));
                    None
                }
            }
        } else {
            None
        };
        let mut ran = false;
        if cfg.run_command && !cfg.command.is_empty() {
            if command_running.swap(true, Ordering::AcqRel) {
                errors.push("command: the previous run has not finished; skipped".into());
            } else {
                match spawn_command(
                    &cfg.command,
                    event,
                    saved.as_deref(),
                    command_running.clone(),
                ) {
                    Ok(()) => ran = true,
                    Err(e) => {
                        command_running.store(false, Ordering::Release);
                        errors.push(format!("command: {e}"));
                    }
                }
            }
        }
        let error = (!errors.is_empty()).then(|| errors.join("; "));
        if let Some(e) = &error {
            tracing::warn!("event action: {e}");
        }
        lock(&self.run).last_error.clone_from(&error);
        self.shared.emit(AppEvent::Action {
            event,
            beep: cfg.beep,
            saved,
            command: ran,
            error,
        });
    }

    fn save(&self, event: ActionEvent) -> Result<String, String> {
        let tag = match event {
            ActionEvent::Trigger => "trigger",
            ActionEvent::MaskFail => "mask-fail",
        };
        let cap = self
            .shared
            .engine
            .capture(
                &format!("Saved by the {tag} action"),
                &["action".into(), tag.into()],
            )
            .map_err(|e| e.to_string())?
            .ok_or("no record")?;
        let dir = paths::captures_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Several per second are possible with a short interval.
        let ms = chrono::Local::now().format("%3f");
        let path = dir.join(format!("ripple_{tag}_{}-{ms}.ripple", paths::stamp()));
        ripple_file::save(&path, &cap).map_err(|e| e.to_string())?;
        Ok(path.display().to_string())
    }
}

fn spawn_command(
    command: &str,
    event: ActionEvent,
    saved: Option<&str>,
    running: Arc<AtomicBool>,
) -> Result<(), String> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).env(
        "RIPPLE_EVENT",
        match event {
            ActionEvent::Trigger => "trigger",
            ActionEvent::MaskFail => "mask-fail",
        },
    );
    cmd.env("RIPPLE_FILE", saved.unwrap_or(""));
    cmd.stdin(std::process::Stdio::null());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let _ = std::thread::Builder::new()
        .name("ripple-action-cmd".into())
        .spawn(move || {
            match child.wait() {
                Ok(s) if !s.success() => tracing::warn!("event action command exited with {s}"),
                Err(e) => tracing::warn!("event action command: {e}"),
                Ok(_) => {}
            }
            running.store(false, Ordering::Release);
        });
    Ok(())
}

fn actions_loop(rx: &Receiver<Status>, automation: &std::sync::Weak<Automation>) {
    let mut detector = Detector::default();
    while let Ok(st) = rx.recv() {
        let Some(a) = automation.upgrade() else {
            return;
        };
        for e in detector.feed(&st) {
            a.fire(e);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ripple_engine::status::MaskStatus;

    fn st(state: RunState, seq: u64) -> Status {
        Status {
            state,
            record_seq: seq,
            ..Status::default()
        }
    }

    #[test]
    fn triggers_are_new_records_while_triggering() {
        let mut d = Detector::default();
        assert!(
            d.feed(&st(RunState::Triggered, 1)).is_empty(),
            "first status only primes"
        );
        assert_eq!(d.feed(&st(RunState::Triggered, 2)), [ActionEvent::Trigger]);
        assert!(
            d.feed(&st(RunState::Triggered, 2)).is_empty(),
            "same record"
        );
        assert!(
            d.feed(&st(RunState::Auto, 3)).is_empty(),
            "auto (untriggered) record"
        );
        // A single shot: armed, then paused on the new record.
        assert!(d.feed(&st(RunState::SingleArmed, 3)).is_empty());
        assert_eq!(d.feed(&st(RunState::Paused, 4)), [ActionEvent::Trigger]);
        // Browsing history while paused is not a trigger.
        let mut h = st(RunState::Paused, 5);
        h.history.index = Some(3);
        assert!(d.feed(&h).is_empty());
        assert!(d.feed(&st(RunState::Paused, 6)).is_empty());
    }

    #[test]
    fn mask_failures_count_up() {
        let mut d = Detector::default();
        let mut s = st(RunState::Auto, 1);
        s.mask = Some(MaskStatus {
            tested: 10,
            failed: 0,
        });
        assert!(d.feed(&s).is_empty());
        s.mask = Some(MaskStatus {
            tested: 20,
            failed: 2,
        });
        assert_eq!(d.feed(&s), [ActionEvent::MaskFail]);
        assert!(d.feed(&s).is_empty());
    }

    #[test]
    fn config_defaults_are_safe() {
        let c = AutomationConfig::default();
        assert!(!c.remote.enabled);
        assert!(!c.actions.enabled);
        assert!(!c.actions.run_command);
        let a = ActionsConfig {
            min_interval: 0.0,
            ..ActionsConfig::default()
        }
        .normalized();
        assert_eq!(a.min_interval, MIN_INTERVAL_FLOOR);
        // Old or partial files load with defaults.
        let c: AutomationConfig = toml::from_str("[remote]\nenabled = true\n").unwrap();
        assert!(c.remote.enabled);
        assert_eq!(c.remote.port, DEFAULT_PORT);
        assert!(!c.actions.run_command);
    }
}
