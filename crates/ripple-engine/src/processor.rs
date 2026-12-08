//! The processing thread: consumes the sample stream, cuts records according
//! to the trigger mode, renders frames for the UI, keeps the history buffer,
//! and runs the auto-set and calibration capture tasks.

use crate::acquisition::{AcqCommand, AcqEvent};
use crate::bode::{self, BodeParams, ToneOutput};
use crate::capture::{MARGIN, Record, Recorder, Window};
use crate::logger::{Logger, LoggerSummary, StopReason};
use crate::render::Renderer;
use crate::settings::{Settings, TriggerMode};
use crate::status::{
    Badge, BadgeLevel, BodePoint, BodeStatus, CurveStatus, EyeStatus, History, LoggerStatus,
    MaskStatus, RunState, Source, Status, codes,
};
use crossbeam_channel::{Receiver, Sender};
use ripple_core::calibration::{Calibration, VoltLut};
use ripple_core::device::DeviceInfo;
use ripple_core::frame::flags;
use ripple_core::hw::{ChannelCount, DeviceConfig, Gain, SampleRate};
use ripple_core::stream::{Poll, StreamConsumer, StreamEvent};
use ripple_dsp::autoset::{self, AutosetInput, AutosetLimits, ChannelCapture};
use ripple_dsp::measure;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// Samples used to place automatic decoder thresholds for the trigger.
const RECENT_SAMPLES: u64 = 65_536;

/// Receives frames and status. Implemented by the Tauri app and by tests.
pub trait Sink: Send + 'static {
    fn frame(&mut self, bytes: &[u8]);
    fn status(&mut self, status: &Status);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAction {
    Run,
    Stop,
    Single,
    TogglePause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalStep {
    Zero,
    Gain,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalGainResult {
    pub gain: u8,
    pub offset: f64,
    pub gain_factor: f64,
    pub ok: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalibrationResult {
    pub channel: usize,
    pub step: CalStep,
    pub per_gain: Vec<CalGainResult>,
    pub message: String,
}

/// Everything needed to save the record on screen.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub record: Record,
    pub settings: Settings,
    pub calibration: Calibration,
    pub device: Option<DeviceInfo>,
}

pub enum ProcCommand {
    Settings(Box<Settings>),
    Run(RunAction),
    HistoryStep(i32),
    SetReference {
        slot: usize,
        channel: Option<u8>,
    },
    SetCalibration {
        calibration: Calibration,
        calibrated: bool,
    },
    GetCalibration(Sender<Calibration>),
    Snapshot(Sender<Option<Snapshot>>),
    /// Show a loaded record, paused (opening a capture file).
    ShowRecord(Box<Record>),
    /// A new device was installed in the acquisition thread. `forced` pins
    /// the hardware configuration (file replay cannot change it).
    DeviceReplaced {
        forced: Option<DeviceConfig>,
        file: Option<String>,
    },
    Autoset(Sender<Result<Settings, String>>),
    CalMeasure {
        step: CalStep,
        channel: usize,
        reply: Sender<Result<CalibrationResult, String>>,
    },
    LoggerStart {
        path: PathBuf,
        max_bytes: Option<u64>,
        reply: Sender<Result<(), String>>,
    },
    LoggerStop(Sender<Result<LoggerSummary, String>>),
    BodeStart {
        params: BodeParams,
        output: Box<dyn ToneOutput>,
        reply: Sender<Result<(), String>>,
    },
    BodeStop,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Stopped,
    Running,
    SingleArmed,
    Paused,
}

/// A capture task takes over the stream: configure, wait for the segment,
/// collect samples, compute, then continue or finish.
enum Task {
    Autoset {
        reply: Sender<Result<Settings, String>>,
        stage: u8,
        restore: Mode,
    },
    Cal {
        reply: Sender<Result<CalibrationResult, String>>,
        step: CalStep,
        channel: usize,
        gain_idx: usize,
        results: Vec<CalGainResult>,
        restore: Mode,
    },
    Bode(Box<BodeTask>),
}

/// A Bode sweep in progress.
struct BodeTask {
    output: Box<dyn ToneOutput>,
    params: BodeParams,
    freqs: Vec<f64>,
    idx: usize,
    /// Hardware gains, adapted as the sweep goes.
    gains: [Gain; 2],
    /// Re-measurements of the current frequency so far.
    retries: u8,
    restore: Mode,
}

struct Collect {
    config: DeviceConfig,
    skip: usize,
    need: usize,
    data: [Vec<u8>; 2],
    started: bool,
    carry: Option<u8>,
    deadline: Instant,
}

const FRAME_INTERVAL: Duration = Duration::from_micros(16_000);
const STATUS_INTERVAL: Duration = Duration::from_millis(100);
const MEASURE_INTERVAL: Duration = Duration::from_millis(100);
/// Nominal calibration-output amplitude, volts peak-to-peak.
pub const CAL_OUTPUT_VPP: f64 = 2.0;

pub struct Processor {
    consumer: StreamConsumer,
    acq: Sender<AcqCommand>,
    acq_events: Receiver<AcqEvent>,
    commands: Receiver<ProcCommand>,
    sink: Box<dyn Sink>,

    settings: Settings,
    calibration: Calibration,
    calibrated: bool,
    device: Option<DeviceInfo>,
    connected: bool,
    file: Option<String>,
    forced: Option<DeviceConfig>,
    applied: Option<DeviceConfig>,
    last_sent: Option<DeviceConfig>,

    recorder: Recorder,
    work: Record,
    view: Record,
    have_view: bool,
    history: VecDeque<Record>,
    history_bytes: usize,
    history_index: Option<usize>,
    mode: Mode,
    single_done: bool,
    renderer: Renderer,

    task: Option<Task>,
    collect: Option<Collect>,

    buf: Vec<u8>,
    last_frame: Instant,
    last_status: Instant,
    last_measure: Instant,
    last_trigger: Instant,
    /// When the last triggered record was produced (None: not yet).
    last_triggered: Option<Instant>,
    dirty: bool,
    clipping: [bool; 2],
    /// Analysis results of the last frame (decoders, mask, eye, ETS).
    frame_info: crate::render::FrameInfo,
    /// The trigger's automatic thresholds were set without enough data.
    trigger_needs_data: bool,
    frames: u32,
    fps_since: Instant,
    engine_fps: f32,
    processing_ms: f32,
    lost_since: Option<Instant>,
    last_lost_events: u64,
    error: Option<String>,
    status: Status,

    logger: Option<Logger>,
    /// Bytes received since the current stream segment began (channel
    /// alignment for the logger).
    seg_bytes: u64,
    /// The last recording's outcome, shown as a badge for a while.
    logger_note: Option<(BadgeLevel, String, Instant)>,
    /// The last Bode sweep, null until one is started.
    bode: Option<BodeStatus>,
}

impl Processor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        consumer: StreamConsumer,
        acq: Sender<AcqCommand>,
        acq_events: Receiver<AcqEvent>,
        commands: Receiver<ProcCommand>,
        sink: Box<dyn Sink>,
        settings: Settings,
        calibration: Calibration,
        calibrated: bool,
    ) -> Processor {
        let now = Instant::now();
        Processor {
            consumer,
            acq,
            acq_events,
            commands,
            sink,
            settings: settings.normalized(),
            calibration,
            calibrated,
            device: None,
            connected: true,
            file: None,
            forced: None,
            applied: None,
            last_sent: None,
            recorder: Recorder::new(),
            work: Record::default(),
            view: Record::default(),
            have_view: false,
            history: VecDeque::new(),
            history_bytes: 0,
            history_index: None,
            mode: Mode::Stopped,
            single_done: false,
            renderer: Renderer::new(),
            task: None,
            collect: None,
            buf: vec![0; 256 * 1024],
            last_frame: now,
            last_status: now,
            last_measure: now,
            last_trigger: now,
            last_triggered: None,
            dirty: true,
            clipping: [false; 2],
            frame_info: Default::default(),
            trigger_needs_data: false,
            frames: 0,
            fps_since: now,
            engine_fps: 0.0,
            processing_ms: 0.0,
            lost_since: None,
            last_lost_events: 0,
            error: None,
            status: Status::default(),
            logger: None,
            seg_bytes: 0,
            logger_note: None,
            bode: None,
        }
    }

    pub fn run(mut self) {
        self.reconfigure();
        self.set_mode(if self.settings.trigger.mode == TriggerMode::Single {
            Mode::SingleArmed
        } else {
            Mode::Running
        });
        loop {
            while let Ok(cmd) = self.commands.try_recv() {
                if !self.command(cmd) {
                    self.shutdown_logger();
                    let _ = self.acq.send(AcqCommand::Shutdown);
                    return;
                }
            }
            while let Ok(ev) = self.acq_events.try_recv() {
                self.acq_event(ev);
            }
            let t0 = Instant::now();
            let mut got = 0usize;
            loop {
                let mut buf = std::mem::take(&mut self.buf);
                let p = self.consumer.poll(&mut buf);
                let n = if let Poll::Data(n) = p { n } else { 0 };
                if n > 0 {
                    self.on_data(&buf[..n]);
                }
                self.buf = buf;
                match p {
                    Poll::Data(n) => {
                        got += n;
                        if got > 8 << 20 {
                            break;
                        }
                    }
                    Poll::Event(e) => self.on_event(e),
                    Poll::Empty => break,
                }
            }
            let produced = self.tick();
            if produced {
                self.processing_ms = t0.elapsed().as_secs_f32() * 1000.0;
            }
            self.check_task_timeout();
            if self.last_status.elapsed() >= STATUS_INTERVAL {
                self.emit_status();
            }
            if self.consumer.is_abandoned() {
                self.shutdown_logger();
                return;
            }
            if got == 0 && !produced {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    // ----- commands ---------------------------------------------------------

    fn command(&mut self, cmd: ProcCommand) -> bool {
        match cmd {
            ProcCommand::Settings(s) => {
                let s = s.normalized();
                let old = std::mem::replace(&mut self.settings, s);
                if old.acquisition != self.settings.acquisition
                    || old.math != self.settings.math
                    || old.measurements != self.settings.measurements
                    || old.channels != self.settings.channels
                {
                    self.renderer.reset_accumulators();
                }
                if old.trigger.mode != self.settings.trigger.mode {
                    if self.settings.trigger.mode == TriggerMode::Single {
                        self.set_mode(Mode::SingleArmed);
                    } else if self.mode == Mode::SingleArmed {
                        self.set_mode(Mode::Running);
                    }
                }
                self.reconfigure();
                self.update_trigger();
                self.dirty = true;
            }
            ProcCommand::Run(a) => self.run_action(a),
            ProcCommand::HistoryStep(d) => self.history_step(d),
            ProcCommand::SetReference { slot, channel } => {
                let rec = channel
                    .filter(|_| self.have_view)
                    .map(|c| (&self.view, &self.calibration, &self.settings, c as usize));
                self.renderer.set_reference(slot, rec);
                self.dirty = true;
            }
            ProcCommand::SetCalibration {
                calibration,
                calibrated,
            } => {
                self.calibration = calibration;
                self.calibrated = calibrated;
                self.update_trigger();
                self.dirty = true;
            }
            ProcCommand::GetCalibration(reply) => {
                let _ = reply.send(self.calibration);
            }
            ProcCommand::Snapshot(reply) => {
                let snap = self.have_view.then(|| Snapshot {
                    record: self.view.clone(),
                    settings: self.settings.clone(),
                    calibration: self.calibration,
                    device: self.device.clone(),
                });
                let _ = reply.send(snap);
            }
            ProcCommand::ShowRecord(rec) => {
                self.view = *rec;
                self.have_view = true;
                self.history.clear();
                self.history_bytes = 0;
                self.history_index = None;
                self.set_mode(Mode::Paused);
                self.renderer.reset_accumulators();
                self.dirty = true;
            }
            ProcCommand::DeviceReplaced { forced, file } => {
                self.stop_logger(StopReason::SourceEnded, Some("source changed".into()), None);
                self.forced = forced;
                self.file = file;
                self.applied = None;
                self.last_sent = None;
                self.connected = true;
                self.error = None;
                self.reconfigure();
                if self.file.is_none() {
                    self.set_mode(Mode::Running);
                }
            }
            ProcCommand::Autoset(reply) => self.start_autoset(reply),
            ProcCommand::CalMeasure {
                step,
                channel,
                reply,
            } => self.start_cal(step, channel, reply),
            ProcCommand::LoggerStart {
                path,
                max_bytes,
                reply,
            } => {
                let r = self.start_logger(path, max_bytes);
                let _ = reply.send(r);
                self.emit_status();
            }
            ProcCommand::LoggerStop(reply) => {
                self.poll_logger();
                if self.logger.as_ref().is_some_and(|l| !l.stopping) {
                    self.stop_logger(StopReason::Requested, None, Some(reply));
                } else {
                    let _ = reply.send(Err("the logger is not recording".into()));
                }
            }
            ProcCommand::BodeStart {
                params,
                output,
                reply,
            } => {
                let r = self.start_bode(params, output);
                let _ = reply.send(r);
                self.emit_status();
            }
            ProcCommand::BodeStop => {
                if matches!(self.task, Some(Task::Bode(_))) {
                    self.collect = None;
                    self.finish_task(Ok(()));
                    self.emit_status();
                }
            }
            ProcCommand::Shutdown => return false,
        }
        true
    }

    fn run_action(&mut self, a: RunAction) {
        match a {
            RunAction::Run => {
                if self.settings.trigger.mode == TriggerMode::Single {
                    self.settings.trigger.mode = TriggerMode::Auto;
                }
                self.set_mode(Mode::Running);
            }
            RunAction::Stop => self.set_mode(Mode::Stopped),
            RunAction::Single => {
                self.settings.trigger.mode = TriggerMode::Single;
                self.set_mode(Mode::SingleArmed);
            }
            RunAction::TogglePause => match self.mode {
                Mode::Paused | Mode::Stopped => {
                    if self.settings.trigger.mode == TriggerMode::Single {
                        self.set_mode(Mode::SingleArmed);
                    } else {
                        self.set_mode(Mode::Running);
                    }
                }
                Mode::Running | Mode::SingleArmed => self.set_mode(Mode::Paused),
            },
        }
    }

    fn set_mode(&mut self, mode: Mode) {
        // The logger keeps the device streaming whatever the display does.
        let logging = self.logging();
        let streaming = logging || matches!(mode, Mode::Running | Mode::SingleArmed);
        let was = logging || matches!(self.mode, Mode::Running | Mode::SingleArmed);
        self.mode = mode;
        if mode == Mode::SingleArmed {
            self.single_done = false;
        }
        if streaming {
            self.history_index = None;
            self.last_trigger = Instant::now();
            self.last_triggered = None;
        }
        if streaming && !was {
            self.reconfigure();
            let _ = self.acq.send(AcqCommand::Start);
        } else if !streaming && was && self.task.is_none() {
            let _ = self.acq.send(AcqCommand::Stop);
        }
        self.dirty = true;
        self.emit_status();
    }

    fn history_step(&mut self, delta: i32) {
        if !matches!(self.mode, Mode::Paused | Mode::Stopped) || self.history.is_empty() {
            return;
        }
        let n = self.history.len() as i64;
        let cur = self.history_index.map_or(n - 1, |i| i as i64);
        let next = (cur + i64::from(delta)).clamp(0, n - 1) as usize;
        self.history_index = Some(next);
        if let Some(r) = self.history.get(next) {
            self.view.clone_from(r);
            self.have_view = true;
        }
        self.dirty = true;
        self.emit_status();
    }

    fn acq_event(&mut self, ev: AcqEvent) {
        match ev {
            AcqEvent::DeviceChanged(info) => {
                self.device = Some(info);
                self.connected = true;
            }
            AcqEvent::Error(e) => {
                self.stop_logger(StopReason::Error, Some(format!("logger: {e}")), None);
                self.error = Some(e);
                if matches!(self.mode, Mode::Running | Mode::SingleArmed) {
                    self.mode = Mode::Stopped;
                }
            }
        }
        self.emit_status();
    }

    // ----- configuration ----------------------------------------------------

    fn desired_config(&self) -> DeviceConfig {
        // A recording pins the hardware configuration: any restart would
        // leave a gap in the file. Changes apply when logging stops.
        if let Some(l) = self.logger.as_ref().filter(|l| !l.stopping) {
            return l.config;
        }
        let mut cfg = self.settings.device_config();
        if let Some(f) = self.forced {
            let (coupling, cal_output) = (cfg.coupling, cfg.cal_output);
            cfg = f;
            cfg.coupling = coupling;
            cfg.cal_output = cal_output;
        }
        cfg
    }

    fn reconfigure(&mut self) {
        if self.collect.is_some() {
            return;
        }
        let cfg = self.desired_config();
        if self.last_sent != Some(cfg) {
            self.last_sent = Some(cfg);
            let _ = self.acq.send(AcqCommand::Configure(cfg));
        }
    }

    fn window(&self, cfg: &DeviceConfig) -> Window {
        let rate = f64::from(cfg.rate.hz());
        if self.settings.roll() {
            Window::new(self.settings.window_secs(), 1.0, 0.0, rate)
        } else {
            Window::new(
                self.settings.window_secs(),
                self.settings.trigger.position,
                self.settings.timebase.delay,
                rate,
            )
        }
    }

    /// Samples wanted for automatic decoder thresholds (bounded by the ring).
    fn recent_target(&self) -> u64 {
        RECENT_SAMPLES.min(self.recorder.ring(0).capacity() as u64)
    }

    fn update_trigger(&mut self) {
        let Some(cfg) = self.applied else { return };
        // Recent raw samples, for automatic decoder thresholds.
        let recent = [0, 1].map(|ch| {
            let r = self.recorder.ring(ch);
            let n = (r.end() - r.start()).min(RECENT_SAMPLES);
            let mut v = vec![0u8; n as usize];
            if !r.copy_to(r.end() - n, &mut v) {
                v.clear();
            }
            v
        });
        let t = &self.settings.trigger;
        let lane = &self.settings.decoders[usize::from(t.decode.lane.min(1))];
        self.trigger_needs_data = t.kind == crate::settings::TriggerType::Decode
            && (0..2).any(|ch| {
                lane.uses_channel(ch as u8)
                    && lane.threshold[ch].is_none()
                    && (recent[ch].len() as u64) < self.recent_target()
            });
        let spec = crate::triggering::spec(
            &self.settings,
            &cfg,
            &self.calibration,
            [&recent[0], &recent[1]],
        );
        let roll = self.settings.roll();
        self.recorder.set_trigger((!roll).then_some(spec));
    }

    // ----- stream -----------------------------------------------------------

    fn on_data(&mut self, data: &[u8]) {
        self.seg_bytes += data.len() as u64;
        if let Some(Err(e)) = self.logger.as_mut().map(|l| l.push(data)) {
            self.stop_logger(StopReason::Error, Some(e.to_string()), None);
        }
        if let Some(c) = &mut self.collect {
            if c.started {
                let ch = c.config.channels.count();
                let mut bytes = data;
                if ch == 2 {
                    if let Some(first) = c.carry.take() {
                        if let Some((&b, rest)) = bytes.split_first() {
                            push_pair(c, first, b);
                            bytes = rest;
                        }
                    }
                    let pairs = bytes.chunks_exact(2);
                    if let [x] = pairs.remainder() {
                        c.carry = Some(*x);
                    }
                    for p in pairs {
                        push_pair(c, p[0], p[1]);
                    }
                } else {
                    for &b in bytes {
                        if c.skip > 0 {
                            c.skip -= 1;
                        } else if c.data[0].len() < c.need {
                            c.data[0].push(b);
                        }
                    }
                }
                if c.data[0].len() >= c.need {
                    self.collect_done();
                }
            }
            return;
        }
        if matches!(self.mode, Mode::Running | Mode::SingleArmed) {
            self.recorder.push(data);
            // A decode trigger with an automatic threshold waits for enough
            // signal to place it.
            if self.trigger_needs_data
                && self.recorder.ring(0).end() - self.recorder.ring(0).start()
                    >= self.recent_target()
            {
                self.update_trigger();
            }
        }
    }

    fn on_event(&mut self, e: StreamEvent) {
        match e {
            StreamEvent::Segment { config } => {
                self.seg_bytes = 0;
                let problem = match self.logger.as_mut().filter(|l| !l.stopping) {
                    Some(l) if !l.armed => {
                        Some("acquisition restarted: logging stopped to avoid a gap")
                    }
                    Some(l) if l.config == config => {
                        l.armed = false;
                        l.skip = 0;
                        None
                    }
                    Some(_) => Some("the hardware configuration changed: logging stopped"),
                    None => None,
                };
                if let Some(p) = problem {
                    self.stop_logger(StopReason::Error, Some(p.into()), None);
                }
                self.applied = Some(config);
                if let Some(c) = &mut self.collect {
                    if config == c.config {
                        c.started = true;
                    }
                    return;
                }
                let w = self.window(&config);
                let rate = f64::from(config.rate.hz());
                let ring = (2 * w.len + 4 * MARGIN)
                    .max((rate * 0.3) as usize)
                    .min(64 << 20);
                self.recorder.begin_segment(config, ring);
                self.update_trigger();
                self.renderer.reset_accumulators();
            }
            StreamEvent::Lost { .. } => {
                self.stop_logger(
                    StopReason::Error,
                    Some("samples lost: logging stopped".into()),
                    None,
                );
                self.recorder.discontinuity();
                self.lost_since = Some(Instant::now());
            }
            StreamEvent::Disconnected => {
                self.stop_logger(
                    StopReason::SourceEnded,
                    Some("scope disconnected".into()),
                    None,
                );
                self.connected = false;
                self.emit_status();
            }
            StreamEvent::Reconnected => {
                self.connected = true;
                self.emit_status();
            }
            StreamEvent::EndOfStream => {
                self.stop_logger(
                    StopReason::SourceEnded,
                    Some("end of the replayed file".into()),
                    None,
                );
                if matches!(self.mode, Mode::Running | Mode::SingleArmed) {
                    if let Some(cfg) = self.applied {
                        let w = self.window(&cfg);
                        let mut rec = std::mem::take(&mut self.work);
                        if self.recorder.cut_latest(&w, false, &mut rec) {
                            self.publish(&mut rec, false);
                        }
                        self.work = rec;
                    }
                    self.set_mode(Mode::Paused);
                }
            }
        }
    }

    // ----- frames -----------------------------------------------------------

    /// Produce a frame if one is due. Returns true if a frame was sent.
    fn tick(&mut self) -> bool {
        if self.collect.is_some() {
            return false;
        }
        let now = Instant::now();
        if now.duration_since(self.last_frame) < FRAME_INTERVAL {
            return false;
        }
        match self.mode {
            Mode::Running | Mode::SingleArmed => {}
            Mode::Paused | Mode::Stopped => {
                if self.dirty && self.have_view {
                    self.render_view();
                    return true;
                }
                return false;
            }
        }
        let Some(cfg) = self.recorder.config() else {
            return false;
        };
        let w = self.window(&cfg);
        let mut rec = std::mem::take(&mut self.work);
        let mut produced = false;
        if self.settings.roll() {
            if self.recorder.cut_latest(&w, true, &mut rec) {
                self.publish(&mut rec, false);
                produced = true;
            }
        } else if let Some(t) = self.recorder.take_trigger(&w) {
            if self.recorder.cut_triggered(t, &w, &mut rec) {
                self.last_trigger = now;
                self.last_triggered = Some(now);
                let single = self.mode == Mode::SingleArmed;
                self.publish(&mut rec, single);
                produced = true;
                if single {
                    self.single_done = true;
                    self.set_mode(Mode::Paused);
                }
            }
        } else if self.settings.trigger.mode == TriggerMode::Auto && self.mode == Mode::Running {
            let timeout = (2.0 * self.settings.window_secs()).max(0.1);
            if now.duration_since(self.last_trigger).as_secs_f64() > timeout
                && self.recorder.samples_since_record() >= w.len as u64
                && self.recorder.cut_latest(&w, false, &mut rec)
            {
                self.publish(&mut rec, false);
                produced = true;
            }
        }
        self.work = rec;
        if !produced && self.dirty && self.have_view {
            // Settings changed but no new data yet: redraw what we have.
            self.render_view();
            produced = true;
        }
        produced
    }

    /// Make `rec` the displayed record, store it in history, and render.
    fn publish(&mut self, rec: &mut Record, single: bool) {
        rec.seq = rec.seq.wrapping_add(1);
        rec.unix_ms = unix_ms();
        self.push_history(rec);
        std::mem::swap(&mut self.view, rec);
        self.have_view = true;
        self.render_flags(if single { flags::SINGLE } else { 0 });
    }

    fn push_history(&mut self, rec: &Record) {
        if rec.roll {
            return;
        }
        let budget = self.settings.acquisition.history_budget_mb as usize * (1 << 20);
        let need = rec.data[0].len() + rec.data[1].len();
        let mut slot = None;
        while !self.history.is_empty()
            && (self.history_bytes + need > budget || self.history.len() >= 2000)
        {
            if let Some(old) = self.history.pop_front() {
                self.history_bytes -= old.bytes();
                slot = Some(old);
            }
        }
        if need > budget {
            return;
        }
        let mut slot = slot.unwrap_or_default();
        slot.clone_from(rec);
        self.history_bytes += slot.bytes();
        self.history.push_back(slot);
    }

    fn render_view(&mut self) {
        self.render_flags(if self.single_done { flags::SINGLE } else { 0 });
    }

    fn render_flags(&mut self, extra: u16) {
        let mut f = extra;
        if matches!(self.mode, Mode::Paused | Mode::Stopped) {
            f |= flags::PAUSED;
        }
        if self.view.triggered {
            f |= flags::TRIGGERED;
        }
        if self.view.roll {
            f |= flags::ROLL;
        }
        if self.file.is_some()
            || self
                .device
                .as_ref()
                .is_some_and(|d| d.kind == ripple_core::DeviceKind::File)
        {
            f |= flags::FILE;
        }
        let now = Instant::now();
        let measure_now = now.duration_since(self.last_measure) >= MEASURE_INTERVAL || self.dirty;
        if measure_now {
            self.last_measure = now;
        }
        let (bytes, info) = self.renderer.render(
            &self.view,
            &self.calibration,
            &self.settings,
            f,
            measure_now,
        );
        self.sink.frame(bytes);
        self.clipping = info.clipping;
        self.frame_info = info;
        if info.mask_failed
            && self.settings.analysis.mask.stop_on_fail
            && matches!(self.mode, Mode::Running | Mode::SingleArmed)
        {
            // Keep the failing record on screen.
            self.set_mode(Mode::Paused);
        }
        self.last_frame = now;
        self.dirty = false;
        self.frames += 1;
    }

    // ----- status -----------------------------------------------------------

    fn emit_status(&mut self) {
        self.poll_logger();
        let now = Instant::now();
        let el = now.duration_since(self.fps_since).as_secs_f32();
        if el >= 1.0 {
            self.engine_fps = self.frames as f32 / el;
            self.frames = 0;
            self.fps_since = now;
        }
        let stats = self.consumer.stats();
        let lost_events = stats.lost_events.load(Ordering::Relaxed);
        if lost_events != self.last_lost_events {
            self.last_lost_events = lost_events;
            self.lost_since = Some(now);
        }
        let cfg = self.applied.unwrap_or_else(|| self.desired_config());
        let s = &mut self.status;
        let no_scope = self
            .device
            .as_ref()
            .is_some_and(|d| d.kind == ripple_core::DeviceKind::None);
        s.state = if !self.connected || no_scope {
            RunState::Disconnected
        } else {
            match self.mode {
                Mode::Stopped => RunState::Stopped,
                Mode::Paused => RunState::Paused,
                Mode::SingleArmed => RunState::SingleArmed,
                Mode::Running if self.settings.roll() => RunState::Roll,
                Mode::Running => {
                    let timeout = (2.0 * self.settings.window_secs()).max(0.25);
                    let recent = self
                        .last_triggered
                        .is_some_and(|t| now.duration_since(t).as_secs_f64() <= timeout);
                    if recent {
                        RunState::Triggered
                    } else if self.settings.trigger.mode == TriggerMode::Auto {
                        RunState::Auto
                    } else {
                        RunState::Waiting
                    }
                }
            }
        };
        s.source = match &self.device {
            Some(info) => Source::from_info(info, self.connected, self.file.clone()),
            None => Source::default(),
        };
        s.sample_rate = f64::from(cfg.rate.hz());
        s.record_length = if self.have_view {
            (self.view.len() - self.view.valid_from) as u64
        } else {
            (self.settings.window_secs() * s.sample_rate) as u64
        };
        s.record_seq = if self.have_view { self.view.seq } else { 0 };
        s.active_channels = cfg.channels.count() as u8;
        s.hardware_gain = [cfg.gain[0].factor(), cfg.gain[1].factor()];
        for ch in 0..2 {
            let c = &self.settings.channels[ch];
            let v_in = (c.volts_per_div / f64::from(c.probe.max(1))) as f32;
            s.digital_zoom[ch] = !cfg.gain[ch].is_native_volts_per_div(v_in);
        }
        s.clipping = self.clipping;
        s.calibrated = self.calibrated;
        s.measurements.clone_from(&self.renderer.measurements);
        s.measure_table.clone_from(&self.renderer.table);
        s.history = History {
            count: self.history.len(),
            index: self.history_index,
        };
        s.perf.buffer_fill = stats.fill_ratio();
        s.perf.lost_blocks = lost_events;
        s.perf.lost_bytes = stats.lost_bytes.load(Ordering::Relaxed);
        s.perf.processing_ms = self.processing_ms;
        s.perf.engine_fps = self.engine_fps;
        let fi = self.frame_info;
        s.mask = fi
            .mask
            .map(|(tested, failed)| MaskStatus { tested, failed });
        s.eye = fi
            .eye_bit_rate
            .filter(|_| self.settings.analysis.eye.enabled)
            .map(|b| EyeStatus {
                bit_rate: b,
                ui: 1.0 / b,
            });
        s.curve = fi
            .curve
            .filter(|_| self.settings.analysis.curve.enabled)
            .map(|c| CurveStatus {
                part: c.part,
                value: c.value,
                at: c.at,
                v_pp: c.v_pp,
                i_pp: c.i_pp,
            });
        s.messages.clear();
        if fi.decode_error {
            s.messages.push(Badge {
                level: BadgeLevel::Warn,
                code: codes::DECODE_ERROR,
                text: "Decoder errors in this record (framing, parity, NACK, CRC, stuffing or incomplete word)".into(),
            });
        }
        if let Some((tested, failed)) = fi.mask.filter(|m| m.1 > 0) {
            s.messages.push(Badge {
                level: BadgeLevel::Warn,
                code: codes::MASK_FAIL,
                text: format!("Mask: {failed} of {tested} records failed"),
            });
        }
        if let Some(c) = fi.ets_coverage {
            s.messages.push(Badge {
                level: BadgeLevel::Info,
                code: codes::ETS,
                text: match fi.ets_factor {
                    Some(f) => format!("ETS ×{f}: {:.0} % of phases filled", c * 100.0),
                    None => format!("ETS filling: {:.0} % of phases", c * 100.0),
                },
            });
        }
        let ch_on = |i: usize| self.settings.channels[i].enabled && i < cfg.channels.count();
        for (i, name) in [(0usize, "CH1"), (1, "CH2")] {
            if self.clipping[i] && ch_on(i) {
                s.messages.push(Badge {
                    level: BadgeLevel::Warn,
                    code: if i == 0 { "clip-ch1" } else { "clip-ch2" },
                    text: format!(
                        "{name} clipping: signal exceeds the ±{:.2} V range",
                        cfg.gain[i].full_scale()
                    ),
                });
            }
            if s.digital_zoom[i] && ch_on(i) {
                s.messages.push(Badge {
                    level: BadgeLevel::Info,
                    code: if i == 0 { "zoom-ch1" } else { "zoom-ch2" },
                    text: format!("{name} digital zoom (hardware ×{})", cfg.gain[i].factor()),
                });
            }
        }
        if self
            .lost_since
            .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5))
        {
            s.messages.push(Badge {
                level: BadgeLevel::Error,
                code: "lost-samples",
                text: format!("Samples lost ({} blocks)", lost_events),
            });
        }
        if !self.connected {
            s.messages.push(Badge {
                level: BadgeLevel::Error,
                code: "disconnected",
                text: "Scope disconnected, waiting for it to return".into(),
            });
        }
        if let Some(e) = &self.error {
            s.messages.push(Badge {
                level: BadgeLevel::Error,
                code: "no-device",
                text: e.clone(),
            });
        }
        if !self.calibrated && s.source.kind == crate::status::SourceKind::Hantek {
            s.messages.push(Badge {
                level: BadgeLevel::Info,
                code: "uncalibrated",
                text: "Not calibrated: run the calibration wizard for accurate readings".into(),
            });
        }
        if self.file.is_some() {
            s.messages.push(Badge {
                level: BadgeLevel::Info,
                code: "file-replay",
                text: "Replaying a saved capture".into(),
            });
        }
        if self.forced.is_none()
            && self.settings.needs_ch2()
            && self.settings.device_config().rate.hz() == ripple_core::hw::MAX_TWO_CHANNEL_HZ
            && self
                .settings
                .acquisition
                .sample_rate
                .is_some_and(|r| r > ripple_core::hw::MAX_TWO_CHANNEL_HZ)
        {
            s.messages.push(Badge {
                level: BadgeLevel::Info,
                code: "rate-limited",
                text: "Two channels: rate limited to 15 MS/s (turn CH2 off for 30 MS/s)".into(),
            });
        }
        s.bode.clone_from(&self.bode);
        s.logger = self.logger.as_ref().filter(|l| !l.stopping).map(|l| {
            let samples = l.shared.samples.load(Ordering::Relaxed);
            LoggerStatus {
                path: l.path.clone(),
                bytes: l.shared.bytes.load(Ordering::Relaxed),
                samples,
                seconds: samples as f64 / f64::from(l.config.rate.hz().max(1)),
            }
        });
        if let Some(l) = &s.logger {
            s.messages.push(Badge {
                level: BadgeLevel::Info,
                code: codes::LOGGER,
                text: format!("Recording: {:.1} s", l.seconds),
            });
        } else if let Some((level, text, at)) = &self.logger_note {
            let keep = if *level == BadgeLevel::Error { 30 } else { 10 };
            if now.duration_since(*at) < Duration::from_secs(keep) {
                s.messages.push(Badge {
                    level: *level,
                    code: codes::LOGGER,
                    text: text.clone(),
                });
            }
        }
        self.sink.status(&self.status);
        self.last_status = now;
    }

    // ----- capture tasks ----------------------------------------------------

    fn begin_collect(&mut self, config: DeviceConfig, need: usize) {
        // Skip the first ~5 ms after a restart so the input has settled.
        let skip = (f64::from(config.rate.hz()) * 0.005) as usize;
        self.collect = Some(Collect {
            config,
            skip,
            need,
            data: [Vec::with_capacity(need), Vec::with_capacity(need)],
            started: false,
            carry: None,
            deadline: Instant::now() + Duration::from_secs(5),
        });
        let _ = self.acq.send(AcqCommand::Configure(config));
        let _ = self.acq.send(AcqCommand::Start);
        self.last_sent = None;
    }

    fn check_task_timeout(&mut self) {
        if self
            .collect
            .as_ref()
            .is_some_and(|c| Instant::now() > c.deadline)
        {
            self.collect = None;
            self.finish_task(Err("timed out waiting for samples".into()));
        }
    }

    fn start_autoset(&mut self, reply: Sender<Result<Settings, String>>) {
        if self.logging() {
            let _ = reply.send(Err("not while the data logger is recording".into()));
            return;
        }
        if self.task.is_some() {
            let _ = reply.send(Err("busy".into()));
            return;
        }
        if self.forced.is_some() {
            let _ = reply.send(Err("auto-set is not available for a replayed file".into()));
            return;
        }
        let restore = if self.mode == Mode::SingleArmed {
            Mode::Running
        } else {
            self.mode
        };
        self.task = Some(Task::Autoset {
            reply,
            stage: 0,
            restore,
        });
        let channels = ChannelCount::Two;
        let rate = SampleRate::at_most(15e6, channels);
        let cfg = DeviceConfig {
            rate,
            channels,
            gain: [Gain::X1; 2],
            ..self.desired_config()
        };
        self.begin_collect(cfg, 65_536);
    }

    fn start_cal(
        &mut self,
        step: CalStep,
        channel: usize,
        reply: Sender<Result<CalibrationResult, String>>,
    ) {
        if self.logging() {
            let _ = reply.send(Err("not while the data logger is recording".into()));
            return;
        }
        if self.task.is_some() {
            let _ = reply.send(Err("busy".into()));
            return;
        }
        if self.forced.is_some() {
            let _ = reply.send(Err("calibration needs a live scope".into()));
            return;
        }
        let restore = if self.mode == Mode::SingleArmed {
            Mode::Running
        } else {
            self.mode
        };
        self.task = Some(Task::Cal {
            reply,
            step,
            channel: channel.min(1),
            gain_idx: 0,
            results: Vec::new(),
            restore,
        });
        self.next_cal_capture();
    }

    fn next_cal_capture(&mut self) {
        let Some(Task::Cal {
            channel,
            gain_idx,
            step,
            ..
        }) = &self.task
        else {
            return;
        };
        let (channel, gain_idx, step) = (*channel, *gain_idx, *step);
        let gain = Gain::ALL[gain_idx];
        let mut cfg = DeviceConfig {
            rate: SampleRate::at_most(1e6, ChannelCount::Two),
            channels: ChannelCount::Two,
            ..self.desired_config()
        };
        cfg.gain[channel] = gain;
        if step == CalStep::Gain {
            cfg.cal_output = ripple_core::hw::CalOutput::DEFAULT;
        }
        self.begin_collect(cfg, 100_000);
    }

    fn collect_done(&mut self) {
        let Some(c) = self.collect.take() else { return };
        let task = self.task.take();
        match task {
            Some(Task::Autoset {
                reply,
                stage,
                restore,
            }) => {
                let rate = f64::from(c.config.rate.hz());
                let luts: Vec<VoltLut> = (0..2)
                    .map(|ch| {
                        let cs = &self.settings.channels[ch];
                        VoltLut::new(
                            self.calibration.get(ch, c.config.gain[ch]),
                            c.config.gain[ch],
                            c.config.rate.hz(),
                            f32::from(cs.probe.max(1)),
                        )
                    })
                    .collect();
                let input = AutosetInput {
                    channels: [
                        Some(ChannelCapture {
                            raw: &c.data[0],
                            lut: &luts[0],
                        }),
                        Some(ChannelCapture {
                            raw: &c.data[1],
                            lut: &luts[1],
                        }),
                    ],
                    sample_rate: rate,
                    limits: AutosetLimits::default(),
                };
                let result = autoset::autoset(&input);
                match result {
                    Some(a) if a.retry_rate.is_some() && stage == 0 => {
                        let r =
                            SampleRate::at_most(a.retry_rate.unwrap_or(rate), ChannelCount::Two);
                        self.task = Some(Task::Autoset {
                            reply,
                            stage: 1,
                            restore,
                        });
                        let cfg = DeviceConfig {
                            rate: r,
                            ..c.config
                        };
                        let need = 65_536.max((f64::from(r.hz()) * 0.05) as usize).min(1 << 20);
                        self.begin_collect(cfg, need);
                    }
                    Some(a) => {
                        let mut s = self.settings.clone();
                        for (ch, est) in a.channels.iter().enumerate() {
                            if let Some(e) = est {
                                if e.span_codes > 3.0 {
                                    s.channels[ch].volts_per_div = e.volts_per_div;
                                    s.channels[ch].offset = e.offset;
                                }
                            }
                        }
                        s.timebase.sec_per_div = a.sec_per_div;
                        s.timebase.delay = 0.0;
                        s.trigger.source = a.trigger_source as u8;
                        s.trigger.level = a.trigger_level;
                        s.trigger.position = 0.5;
                        if s.trigger.mode == TriggerMode::Single {
                            s.trigger.mode = TriggerMode::Auto;
                        }
                        self.settings = s.normalized();
                        self.task = Some(Task::Autoset {
                            reply,
                            stage: 2,
                            restore,
                        });
                        self.finish_task(Ok(()));
                    }
                    None => {
                        self.task = Some(Task::Autoset {
                            reply,
                            stage: 2,
                            restore,
                        });
                        self.finish_task(Err("no signal found".into()));
                    }
                }
            }
            Some(Task::Cal {
                reply,
                step,
                channel,
                gain_idx,
                mut results,
                restore,
            }) => {
                let gain = Gain::ALL[gain_idx];
                let raw = &c.data[channel];
                let r = match step {
                    CalStep::Zero => {
                        let mean = raw.iter().map(|&x| f64::from(x)).sum::<f64>()
                            / raw.len().max(1) as f64;
                        let ok = (mean - 128.0).abs() < 24.0;
                        if ok {
                            let g = self.calibration.get_mut(channel, gain);
                            g.offset = mean as f32;
                            g.offset_fast = mean as f32;
                        }
                        CalGainResult {
                            gain: gain.factor(),
                            offset: mean,
                            gain_factor: f64::from(self.calibration.get(channel, gain).gain),
                            ok,
                        }
                    }
                    CalStep::Gain => {
                        let cal = *self.calibration.get(channel, gain);
                        let lut = VoltLut::new(
                            &ripple_core::GainCalibration { gain: 1.0, ..cal },
                            gain,
                            c.config.rate.hz(),
                            1.0,
                        );
                        let v: Vec<f32> = raw.iter().map(|&x| lut.volts(x)).collect();
                        let fits = f64::from(gain.full_scale()) > CAL_OUTPUT_VPP * 1.05;
                        let lv = measure::levels(&v);
                        let factor = lv.map(|l| CAL_OUTPUT_VPP / (l.top - l.base)).unwrap_or(1.0);
                        let ok = fits && factor.is_finite() && (0.8..1.25).contains(&factor);
                        if ok {
                            self.calibration.get_mut(channel, gain).gain = factor as f32;
                        }
                        CalGainResult {
                            gain: gain.factor(),
                            offset: f64::from(cal.offset),
                            gain_factor: if ok { factor } else { f64::from(cal.gain) },
                            ok,
                        }
                    }
                };
                results.push(r);
                if gain_idx + 1 < Gain::ALL.len() {
                    self.task = Some(Task::Cal {
                        reply,
                        step,
                        channel,
                        gain_idx: gain_idx + 1,
                        results,
                        restore,
                    });
                    self.next_cal_capture();
                } else {
                    let bad = results.iter().filter(|r| !r.ok).count();
                    let message = match (step, bad) {
                        (_, 0) => "All gains calibrated.".to_string(),
                        (CalStep::Zero, _) => {
                            format!("{bad} gain(s) read far from zero: are the inputs grounded?")
                        }
                        (CalStep::Gain, _) => format!(
                            "{bad} gain(s) kept their previous factor: ×5 and ×10 cannot fit the {CAL_OUTPUT_VPP} V calibration signal, or the probe is not on the calibration output."
                        ),
                    };
                    let res = CalibrationResult {
                        channel,
                        step,
                        per_gain: results,
                        message,
                    };
                    self.task = Some(Task::Cal {
                        reply: reply.clone(),
                        step,
                        channel,
                        gain_idx,
                        results: Vec::new(),
                        restore,
                    });
                    self.calibrated = true;
                    self.finish_task(Ok(()));
                    let _ = reply.send(Ok(res));
                }
            }
            Some(Task::Bode(b)) => self.bode_point(&c, b),
            None => {}
        }
    }

    /// End the current task, restore streaming, and reply.
    fn finish_task(&mut self, result: Result<(), String>) {
        let Some(task) = self.task.take() else { return };
        self.collect = None;
        self.last_sent = None;
        self.applied = None;
        let restore = match &task {
            Task::Autoset { restore, .. } | Task::Cal { restore, .. } => *restore,
            Task::Bode(b) => b.restore,
        };
        self.reconfigure();
        self.update_trigger();
        self.renderer.reset_accumulators();
        let streaming = matches!(restore, Mode::Running | Mode::SingleArmed);
        self.mode = restore;
        let _ = self.acq.send(if streaming {
            AcqCommand::Start
        } else {
            AcqCommand::Stop
        });
        self.dirty = true;
        match task {
            Task::Autoset { reply, .. } => {
                let _ = reply.send(result.map(|()| self.settings.clone()));
            }
            Task::Cal { reply, .. } => {
                if let Err(e) = result {
                    let _ = reply.send(Err(e));
                }
            }
            Task::Bode(mut b) => {
                b.output.stop();
                if let Some(st) = &mut self.bode {
                    st.running = false;
                    st.error = result.err();
                }
            }
        }
    }
}

// ----- data logger -------------------------------------------------------------

impl Processor {
    /// A recording is running (not just finishing).
    fn logging(&self) -> bool {
        self.logger.as_ref().is_some_and(|l| !l.stopping)
    }

    fn start_logger(&mut self, path: PathBuf, max_bytes: Option<u64>) -> Result<(), String> {
        self.poll_logger();
        if self.logger.is_some() {
            return Err("the logger is already recording".into());
        }
        if self.task.is_some() {
            return Err("busy".into());
        }
        if !self.connected {
            return Err("the scope is disconnected".into());
        }
        let streaming = matches!(self.mode, Mode::Running | Mode::SingleArmed);
        let cfg = match self.applied {
            Some(a) if streaming => a,
            _ => self.desired_config(),
        };
        let device = self.device.clone().unwrap_or(DeviceInfo {
            kind: ripple_core::DeviceKind::Simulator,
            name: "unknown".into(),
            serial: None,
            firmware: None,
        });
        let mut meta = ripple_file::CaptureMeta::new(device, cfg, self.calibration);
        for ch in 0..2 {
            meta.channels[ch] = ripple_file::ChannelMeta {
                enabled: self.settings.channels[ch].enabled && ch < cfg.channels.count(),
                probe: f32::from(self.settings.channels[ch].probe.max(1)),
            };
        }
        meta.display = serde_json::to_value(&self.settings).unwrap_or(serde_json::Value::Null);
        meta.tags = vec!["logger".into()];
        let mut l = Logger::start(path, &meta, max_bytes)?;
        if streaming && self.applied == Some(cfg) {
            // Join the running segment on a whole sample.
            l.armed = false;
            l.skip = (self.seg_bytes % cfg.channels.count() as u64) as usize;
        }
        self.logger = Some(l);
        self.logger_note = None;
        if !streaming {
            // Display stopped or paused: stream for the logger only; the
            // recording starts with the new segment.
            self.reconfigure();
            let _ = self.acq.send(AcqCommand::Start);
        }
        Ok(())
    }

    /// Ask the writer to finish the file. Nothing happens if no recording
    /// is running.
    fn stop_logger(
        &mut self,
        reason: StopReason,
        message: Option<String>,
        reply: Option<Sender<Result<LoggerSummary, String>>>,
    ) {
        let Some(l) = self.logger.as_mut().filter(|l| !l.stopping) else {
            if let Some(r) = reply {
                let _ = r.send(Err("the logger is not recording".into()));
            }
            return;
        };
        l.stop(reason, message, reply);
        self.after_logging();
    }

    /// The device no longer has to stream for the logger: follow the
    /// display mode and the current settings again.
    fn after_logging(&mut self) {
        self.reconfigure();
        if !matches!(self.mode, Mode::Running | Mode::SingleArmed) && self.task.is_none() {
            let _ = self.acq.send(AcqCommand::Stop);
        }
    }

    /// Collect the writer's result once it has finished.
    fn poll_logger(&mut self) {
        let Some(l) = &mut self.logger else { return };
        let was_logging = !l.stopping;
        let result = match l.done.try_recv() {
            Ok(r) => r,
            Err(crossbeam_channel::TryRecvError::Empty) => return,
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                Err("the logger thread ended unexpectedly".into())
            }
        };
        l.join();
        self.logger = None;
        let now = Instant::now();
        self.logger_note = Some(match result {
            Ok(sum) => {
                let file = std::path::Path::new(&sum.path)
                    .file_name()
                    .map_or_else(|| sum.path.clone(), |n| n.to_string_lossy().into_owned());
                match sum.reason {
                    StopReason::Error => (
                        BadgeLevel::Error,
                        format!(
                            "{} ({:.1} s kept in {file})",
                            sum.message.as_deref().unwrap_or("logger error"),
                            sum.seconds
                        ),
                        now,
                    ),
                    StopReason::SourceEnded => (
                        BadgeLevel::Warn,
                        format!(
                            "Logger stopped: {} ({:.1} s saved to {file})",
                            sum.message.as_deref().unwrap_or("source ended"),
                            sum.seconds
                        ),
                        now,
                    ),
                    StopReason::SizeLimit | StopReason::Requested => (
                        BadgeLevel::Info,
                        format!("Logger saved {:.1} s to {file}", sum.seconds),
                        now,
                    ),
                }
            }
            Err(e) => (BadgeLevel::Error, e, now),
        });
        if was_logging {
            // It stopped on its own (size limit or a write error).
            self.after_logging();
        }
    }

    /// Finish the file before the engine exits.
    fn shutdown_logger(&mut self) {
        if let Some(l) = &mut self.logger {
            if !l.stopping {
                l.stop(StopReason::Requested, None, None);
            }
            l.join();
        }
        self.logger = None;
    }
}

// ----- Bode plot -------------------------------------------------------------

impl Processor {
    fn start_bode(
        &mut self,
        params: BodeParams,
        output: Box<dyn ToneOutput>,
    ) -> Result<(), String> {
        if self.logging() {
            return Err("not while the data logger is recording".into());
        }
        if self.task.is_some() {
            return Err("busy".into());
        }
        if self.forced.is_some() {
            return Err("the Bode plot needs a live scope".into());
        }
        let params = params.normalized()?;
        let restore = if self.mode == Mode::SingleArmed {
            Mode::Running
        } else {
            self.mode
        };
        let cfg = self.desired_config();
        self.bode = Some(BodeStatus {
            running: true,
            progress: 0.0,
            points: Vec::with_capacity(params.points),
            error: None,
        });
        self.task = Some(Task::Bode(Box::new(BodeTask {
            output,
            freqs: params.frequencies(),
            params,
            idx: 0,
            gains: cfg.gain,
            retries: 0,
            restore,
        })));
        self.next_bode_capture();
        Ok(())
    }

    /// Play the current frequency and collect both channels once settled.
    fn next_bode_capture(&mut self) {
        let Some(Task::Bode(b)) = &mut self.task else {
            return;
        };
        let f = b.freqs[b.idx];
        if let Err(e) = b.output.play(f, b.params.amplitude) {
            self.finish_task(Err(format!("sound output: {e}")));
            return;
        }
        let (rate, need) = bode::capture_plan(f);
        let settle = b.params.settle_secs;
        let cfg = DeviceConfig {
            rate,
            channels: ChannelCount::Two,
            gain: b.gains,
            ..self.desired_config()
        };
        self.begin_collect(cfg, need);
        if let Some(c) = &mut self.collect {
            let hz = f64::from(rate.hz());
            c.skip = c.skip.max((settle * hz) as usize);
            c.deadline = Instant::now() + Duration::from_secs_f64(settle + need as f64 / hz + 5.0);
        }
    }

    /// Fit the tone on both channels, record the point, and go on.
    fn bode_point(&mut self, c: &Collect, mut b: Box<BodeTask>) {
        // Adapt the gains first: a clipped or tiny signal is re-measured.
        let mut changed = false;
        for ch in 0..2 {
            let (lo, hi) = ripple_dsp::decimate::raw_minmax(&c.data[ch]);
            if let Some(g) = bode::better_gain(b.gains[ch], lo, hi) {
                b.gains[ch] = g;
                changed = true;
            }
        }
        if changed && b.retries < bode::MAX_RETRIES {
            b.retries += 1;
            self.task = Some(Task::Bode(b));
            self.next_bode_capture();
            return;
        }
        let f = b.freqs[b.idx];
        let rate = f64::from(c.config.rate.hz());
        let volts: Vec<Vec<f32>> = (0..2)
            .map(|ch| {
                let cs = &self.settings.channels[ch];
                let lut = VoltLut::new(
                    self.calibration.get(ch, c.config.gain[ch]),
                    c.config.gain[ch],
                    c.config.rate.hz(),
                    f32::from(cs.probe.max(1)),
                );
                c.data[ch].iter().map(|&x| lut.volts(x)).collect()
            })
            .collect();
        let point = ripple_dsp::tone::transfer(&volts[0], &volts[1], f, rate);
        b.idx += 1;
        b.retries = 0;
        let n = b.freqs.len();
        if let Some(st) = &mut self.bode {
            st.progress = b.idx as f64 / n as f64;
            if let Some((gain_db, phase_deg)) = point {
                st.points.push(BodePoint {
                    freq: f,
                    gain_db,
                    phase_deg,
                });
            }
        }
        self.task = Some(Task::Bode(b));
        if self.bode.as_ref().is_some_and(|s| s.progress >= 1.0) {
            let none = self.bode.as_ref().is_some_and(|s| s.points.is_empty());
            self.finish_task(if none {
                Err("no tone found on CH1 and CH2".into())
            } else {
                Ok(())
            });
        } else {
            self.next_bode_capture();
        }
        self.emit_status();
    }
}

fn push_pair(c: &mut Collect, a: u8, b: u8) {
    if c.skip > 0 {
        c.skip -= 1;
    } else if c.data[0].len() < c.need {
        c.data[0].push(a);
        c.data[1].push(b);
    }
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
