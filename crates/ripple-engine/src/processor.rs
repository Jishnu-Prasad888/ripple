//! The processing thread: consumes the sample stream, cuts records according
//! to the trigger mode, renders frames for the UI, keeps the history buffer,
//! and runs the auto-set and calibration capture tasks.

use crate::acquisition::{AcqCommand, AcqEvent};
use crate::capture::{MARGIN, Record, Recorder, TriggerSpec, Window};
use crate::render::Renderer;
use crate::settings::{EdgeSel, Settings, TriggerMode};
use crate::status::{Badge, BadgeLevel, History, RunState, Source, Status};
use crossbeam_channel::{Receiver, Sender};
use ripple_core::calibration::{Calibration, VoltLut};
use ripple_core::device::DeviceInfo;
use ripple_core::frame::flags;
use ripple_core::hw::{ChannelCount, DeviceConfig, Gain, SampleRate};
use ripple_core::stream::{Poll, StreamConsumer, StreamEvent};
use ripple_core::trigger::Edge;
use ripple_dsp::autoset::{self, AutosetInput, AutosetLimits, ChannelCapture};
use ripple_dsp::measure;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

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
    frames: u32,
    fps_since: Instant,
    engine_fps: f32,
    processing_ms: f32,
    lost_since: Option<Instant>,
    last_lost_events: u64,
    error: Option<String>,
    status: Status,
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
            frames: 0,
            fps_since: now,
            engine_fps: 0.0,
            processing_ms: 0.0,
            lost_since: None,
            last_lost_events: 0,
            error: None,
            status: Status::default(),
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
        let streaming = matches!(mode, Mode::Running | Mode::SingleArmed);
        let was = matches!(self.mode, Mode::Running | Mode::SingleArmed);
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

    fn update_trigger(&mut self) {
        let Some(cfg) = self.applied else { return };
        let t = self.settings.trigger;
        // INTEGRATE: trigger types. Every `t.kind` (pulse, runt, timeout,
        // slope, decode) currently falls back to this edge trigger; build the
        // matching ripple-core trigger from `t.pulse`/`t.runt`/… here and
        // hand it to the recorder. `t.reject` (HF/LF filter on the trigger
        // path) is likewise not applied yet.
        // INTEGRATE: trigger on MATH (source 2) needs the math channel in the
        // recorder's trigger scan; until then it triggers on math input `a`.
        let source = if t.source == 2 {
            self.settings.math.a
        } else {
            t.source
        };
        let src = (source as usize).min(cfg.channels.count() - 1);
        let cs = &self.settings.channels[src];
        let lut = VoltLut::new(
            self.calibration.get(src, cfg.gain[src]),
            cfg.gain[src],
            cfg.rate.hz(),
            f32::from(cs.probe.max(1)),
        );
        let mut edge = match t.edge {
            EdgeSel::Rising => Edge::Rising,
            EdgeSel::Falling => Edge::Falling,
        };
        let mut level_v = t.level as f32;
        if cs.invert {
            level_v = -level_v;
            edge = match edge {
                Edge::Rising => Edge::Falling,
                Edge::Falling => Edge::Rising,
            };
        }
        let lsb = lut.lsb().abs().max(1e-9);
        let spec = TriggerSpec {
            source: src,
            edge,
            level: lut.raw_for(level_v),
            hysteresis: (t.hysteresis as f32 / lsb).max(0.0),
        };
        let roll = self.settings.roll();
        self.recorder.set_trigger((!roll).then_some(spec));
    }

    // ----- stream -----------------------------------------------------------

    fn on_data(&mut self, data: &[u8]) {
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
        }
    }

    fn on_event(&mut self, e: StreamEvent) {
        match e {
            StreamEvent::Segment { config } => {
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
                self.recorder.discontinuity();
                self.lost_since = Some(Instant::now());
            }
            StreamEvent::Disconnected => {
                self.connected = false;
                self.emit_status();
            }
            StreamEvent::Reconnected => {
                self.connected = true;
                self.emit_status();
            }
            StreamEvent::EndOfStream => {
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
        self.last_frame = now;
        self.dirty = false;
        self.frames += 1;
    }

    // ----- status -----------------------------------------------------------

    fn emit_status(&mut self) {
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
        s.state = if !self.connected {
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
        s.history = History {
            count: self.history.len(),
            index: self.history_index,
        };
        s.perf.buffer_fill = stats.fill_ratio();
        s.perf.lost_blocks = lost_events;
        s.perf.lost_bytes = stats.lost_bytes.load(Ordering::Relaxed);
        s.perf.processing_ms = self.processing_ms;
        s.perf.engine_fps = self.engine_fps;
        s.messages.clear();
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
        }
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
