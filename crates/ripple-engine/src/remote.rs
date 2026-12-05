//! SCPI-style remote control over a local TCP socket (v3).
//!
//! One command per line. Headers are case-insensitive and take the SCPI
//! short form (`CHAN1:SCAL`) or the long one (`CHANNEL1:SCALE`); the
//! leading colon is optional. A query (header ending in `?`) always gets
//! exactly one reply line: the value, or `ERR <code>,"<message>"` when it
//! failed. Commands without `?` reply nothing; their errors queue for
//! `SYSTem:ERRor?`. `WAVeform:DATA?` replies with an IEEE 488.2 definite
//! block (`#<n><length><bytes>`) of little-endian float32 volts, then a
//! newline. The server listens on 127.0.0.1 only. See docs/IPC.md,
//! "Remote control", for the command list.

use crate::engine::capture_from_snapshot;
use crate::processor::{RunAction, Snapshot};
use crate::settings::{MeasureKind, Settings};
use crate::status::{RunState, Status};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the server drives: the app (which also tells the UI about
/// settings a client changed) or a headless engine.
pub trait Host: Send + Sync + 'static {
    /// Model and serial for `*IDN?`.
    fn identity(&self) -> (String, String);
    fn settings(&self) -> Settings;
    /// Apply settings a client changed; returns the normalised copy.
    fn set_settings(&self, settings: Settings) -> Result<Settings, String>;
    fn run(&self, action: RunAction) -> Result<(), String>;
    fn autoset(&self) -> Result<Settings, String>;
    fn status(&self) -> Option<Status>;
    fn snapshot(&self) -> Result<Option<Snapshot>, String>;
}

pub const DEFAULT_PORT: u16 = 5025;
const MAX_CLIENTS: usize = 8;
const MAX_LINE: usize = 1 << 20;
const MAX_ERRORS: usize = 16;
/// SCPI's "not a number".
const NAN_TEXT: &str = "9.91E37";

/// A running server; stops when dropped.
pub struct Server {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listen on 127.0.0.1:`port` (0 = any free port).
    pub fn start(host: Arc<dyn Host>, port: u16) -> io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(AtomicUsize::new(0));
        let (s, c) = (stop.clone(), clients.clone());
        let thread = std::thread::Builder::new()
            .name("ripple-remote".into())
            .spawn(move || accept_loop(&listener, &host, &s, &c))?;
        tracing::info!("remote control listening on {addr}");
        Ok(Server {
            addr,
            stop,
            clients,
            thread: Some(thread),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn clients(&self) -> usize {
        self.clients.load(Ordering::Relaxed)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn accept_loop(
    listener: &TcpListener,
    host: &Arc<dyn Host>,
    stop: &Arc<AtomicBool>,
    clients: &Arc<AtomicUsize>,
) {
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        threads.retain(|t| !t.is_finished());
        match listener.accept() {
            Ok((mut stream, peer)) => {
                if clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
                    let _ = stream.write_all(b"ERR -200,\"Too many clients\"\n");
                    continue;
                }
                let (h, s, c) = (host.clone(), stop.clone(), clients.clone());
                c.fetch_add(1, Ordering::Relaxed);
                let spawned = std::thread::Builder::new()
                    .name("ripple-remote-client".into())
                    .spawn(move || {
                        tracing::info!("remote client {peer} connected");
                        if let Err(e) = serve(stream, &*h, &s) {
                            tracing::debug!("remote client {peer}: {e}");
                        }
                        c.fetch_sub(1, Ordering::Relaxed);
                    });
                match spawned {
                    Ok(t) => threads.push(t),
                    Err(_) => {
                        clients.fetch_sub(1, Ordering::Relaxed);
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                tracing::warn!("remote accept: {e}");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    for t in threads {
        let _ = t.join();
    }
}

fn serve(stream: TcpStream, host: &dyn Host, stop: &AtomicBool) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_nodelay(true)?;
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut session = Session::default();
    let mut line = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return Ok(()),
            Ok(_) if line.ends_with(b"\n") => {
                let text = String::from_utf8_lossy(&line).into_owned();
                line.clear();
                if let Some(reply) = session.handle(host, &text) {
                    out.write_all(&reply)?;
                    out.flush()?;
                }
            }
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e),
        }
        if line.len() > MAX_LINE {
            line.clear();
            session.push_error(-223, "Too much data");
        }
    }
    Ok(())
}

/// SCPI error: code and message.
type Error = (i32, String);

fn header_error() -> Error {
    (-113, "Undefined header".into())
}

fn param_error(what: impl Into<String>) -> Error {
    (-224, what.into())
}

fn exec_error(what: impl Into<String>) -> Error {
    (-200, what.into())
}

/// Per-connection state: the error queue.
#[derive(Default)]
pub struct Session {
    errors: VecDeque<Error>,
}

/// Keywords in SCPI form: the upper-case part is the short form.
const KEYWORDS: &[&str] = &[
    "RUN",
    "STOP",
    "SINGle",
    "AUToscale",
    "AUTOSET",
    "CHANnel",
    "SCALe",
    "OFFSet",
    "COUPling",
    "PROBe",
    "DISPlay",
    "INVert",
    "TIMebase",
    "DELay",
    "POSition",
    "TRIGger",
    "MODE",
    "SOURce",
    "LEVel",
    "SLOPe",
    "EDGE",
    "STATus",
    "ACQuire",
    "SRATe",
    "POINts",
    "COUNt",
    "SETTings",
    "MEASure",
    "WAVeform",
    "PREamble",
    "DATA",
    "SYSTem",
    "ERRor",
];

/// The long upper-case form of `word` and its numeric suffix
/// (`chan2` → ("CHANNEL", Some(2))); unknown words come back upper-cased.
fn canon(word: &str) -> (String, Option<u32>) {
    let digits = word.len() - word.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (stem, num) = word.split_at(word.len() - digits);
    let n = num.parse().ok();
    let up = stem.to_ascii_uppercase();
    for k in KEYWORDS {
        let short: String = k.chars().take_while(char::is_ascii_uppercase).collect();
        let long = k.to_ascii_uppercase();
        if up == short || up == long {
            return (long, n);
        }
    }
    (up, n)
}

/// A setting reachable through a classic SCPI header.
#[derive(Clone, Copy)]
enum Kind {
    Num,
    Bool,
    Coupling,
    Mode,
    Source,
    Slope,
}

fn bool_arg(a: &str) -> Option<bool> {
    match a.to_ascii_uppercase().as_str() {
        "1" | "ON" | "TRUE" => Some(true),
        "0" | "OFF" | "FALSE" => Some(false),
        _ => None,
    }
}

fn channel_arg(a: &str) -> Option<usize> {
    let (stem, n) = canon(a.trim());
    let n = match stem.as_str() {
        "CHANNEL" | "CH" | "" => n?,
        _ => return None,
    };
    (1..=2).contains(&n).then(|| n as usize - 1)
}

impl Kind {
    fn to_json(self, arg: &str) -> Result<Value, Error> {
        let a = arg.trim();
        let bad = || param_error(format!("bad value {a:?}"));
        Ok(match self {
            Kind::Num => {
                let v: f64 = a.parse().map_err(|_| bad())?;
                if !v.is_finite() {
                    return Err(bad());
                }
                Value::from(v)
            }
            Kind::Bool => Value::Bool(bool_arg(a).ok_or_else(bad)?),
            Kind::Coupling => match a.to_ascii_uppercase().as_str() {
                "DC" => "dc".into(),
                "AC" => "ac".into(),
                _ => return Err(bad()),
            },
            Kind::Mode => match a.to_ascii_uppercase().as_str() {
                "AUTO" => "auto".into(),
                "NORM" | "NORMAL" => "normal".into(),
                "SING" | "SINGLE" => "single".into(),
                _ => return Err(bad()),
            },
            Kind::Source => Value::from(channel_arg(a).ok_or_else(bad)?),
            Kind::Slope => match a.to_ascii_uppercase().as_str() {
                "POS" | "POSITIVE" | "RIS" | "RISE" | "RISING" => "rising".into(),
                "NEG" | "NEGATIVE" | "FALL" | "FALLING" => "falling".into(),
                _ => return Err(bad()),
            },
        })
    }

    fn show(self, v: &Value) -> String {
        match (self, v) {
            (Kind::Num, Value::Number(n)) => number(n.as_f64().unwrap_or(f64::NAN)),
            (Kind::Bool, Value::Bool(b)) => (if *b { "1" } else { "0" }).into(),
            (Kind::Source, Value::Number(n)) => format!("CHAN{}", n.as_u64().unwrap_or(0) + 1),
            (Kind::Slope, Value::String(s)) => (if s == "falling" { "NEG" } else { "POS" }).into(),
            (_, Value::String(s)) => s.to_ascii_uppercase(),
            (_, v) => v.to_string(),
        }
    }
}

/// NR3 number, or SCPI's not-a-number.
fn number(v: f64) -> String {
    if v.is_finite() {
        format!("{v:.6E}")
    } else {
        NAN_TEXT.into()
    }
}

fn get_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.')
        .filter(|p| !p.is_empty())
        .try_fold(root, |v, k| match v {
            Value::Object(m) => m.get(k),
            Value::Array(a) => a.get(k.parse::<usize>().ok()?),
            _ => None,
        })
}

fn set_path(root: &mut Value, path: &str, value: Value) -> Result<(), Error> {
    let missing = || param_error(format!("no setting {path:?}"));
    let mut v = root;
    for k in path.split('.').filter(|p| !p.is_empty()) {
        v = match v {
            Value::Object(m) => m.get_mut(k).ok_or_else(missing)?,
            Value::Array(a) => a
                .get_mut(k.parse::<usize>().map_err(|_| missing())?)
                .ok_or_else(missing)?,
            _ => return Err(missing()),
        };
    }
    *v = value;
    Ok(())
}

/// A JSON value, or a bare word taken as a string (`trigger.mode normal`).
fn json_arg(a: &str) -> Value {
    serde_json::from_str(a).unwrap_or_else(|_| Value::String(a.to_string()))
}

impl Session {
    fn push_error(&mut self, code: i32, msg: &str) {
        if self.errors.len() >= MAX_ERRORS {
            self.errors.pop_front();
        }
        self.errors.push_back((code, msg.to_string()));
    }

    /// Handle one line; the bytes to send back, if any.
    pub fn handle(&mut self, host: &dyn Host, line: &str) -> Option<Vec<u8>> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let (header, args) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(h, a)| (h, a.trim()));
        let query = header.ends_with('?');
        match self.dispatch(host, header.trim_end_matches('?'), query, args) {
            Ok(Reply::None) => None,
            Ok(Reply::Line(s)) => Some(format!("{s}\n").into_bytes()),
            Ok(Reply::Block(data)) => {
                let len = data.len().to_string();
                let mut out = format!("#{}{}", len.len(), len).into_bytes();
                out.extend_from_slice(&data);
                out.push(b'\n');
                Some(out)
            }
            Err((code, msg)) => {
                self.push_error(code, &msg);
                query.then(|| format!("ERR {code},\"{}\"\n", msg.replace('"', "'")).into_bytes())
            }
        }
    }

    fn dispatch(
        &mut self,
        host: &dyn Host,
        header: &str,
        query: bool,
        args: &str,
    ) -> Result<Reply, Error> {
        if let Some(common) = header.strip_prefix('*') {
            return match (common.to_ascii_uppercase().as_str(), query) {
                ("IDN", true) => {
                    let (model, serial) = host.identity();
                    Ok(Reply::Line(format!(
                        "Ripple,{},{},{}",
                        model.replace(',', " "),
                        if serial.is_empty() { "0" } else { &serial },
                        env!("CARGO_PKG_VERSION")
                    )))
                }
                ("OPC", true) => Ok(Reply::Line("1".into())),
                ("CLS", false) => {
                    self.errors.clear();
                    Ok(Reply::None)
                }
                ("RST", false) => host
                    .set_settings(Settings::default())
                    .map(|_| Reply::None)
                    .map_err(exec_error),
                _ => Err(header_error()),
            };
        }
        let parts: Vec<(String, Option<u32>)> = header
            .trim_start_matches(':')
            .split(':')
            .map(canon)
            .collect();
        let names: Vec<&str> = parts.iter().map(|(p, _)| p.as_str()).collect();
        let n = parts.first().and_then(|p| p.1).unwrap_or(1);
        let run = |a| host.run(a).map(|()| Reply::None).map_err(exec_error);
        match (names.as_slice(), query) {
            (["RUN"], false) => run(RunAction::Run),
            (["STOP"], false) => run(RunAction::Stop),
            (["SINGLE"], false) => run(RunAction::Single),
            (["AUTOSCALE" | "AUTOSET"], false) => {
                host.autoset().map(|_| Reply::None).map_err(exec_error)
            }
            (["TRIGGER", "STATUS"], true) => {
                let st = host.status().map_or(RunState::Stopped, |s| s.state);
                let v = serde_json::to_value(st).unwrap_or(Value::Null);
                Ok(Reply::Line(v.as_str().unwrap_or("").to_ascii_uppercase()))
            }
            (["ACQUIRE", "SRATE"], true) => Ok(Reply::Line(number(
                host.status().map_or(0.0, |s| s.sample_rate),
            ))),
            (["ACQUIRE", "COUNT"], true) => Ok(Reply::Line(
                host.status().map_or(0, |s| s.record_seq).to_string(),
            )),
            (["ACQUIRE", "POINTS"], true) => Ok(Reply::Line(
                host.status().map_or(0, |s| s.record_length).to_string(),
            )),
            (["SETTINGS"], true) => {
                let all =
                    serde_json::to_value(host.settings()).map_err(|e| exec_error(e.to_string()))?;
                let v = if args.is_empty() {
                    &all
                } else {
                    get_path(&all, args)
                        .ok_or_else(|| param_error(format!("no setting {args:?}")))?
                };
                Ok(Reply::Line(v.to_string()))
            }
            (["SETTINGS"], false) => {
                let mut all =
                    serde_json::to_value(host.settings()).map_err(|e| exec_error(e.to_string()))?;
                if args.starts_with('{') {
                    all = serde_json::from_str(args).map_err(|e| param_error(e.to_string()))?;
                } else {
                    let (path, value) = args
                        .split_once(char::is_whitespace)
                        .ok_or_else(|| param_error("expected a path and a value"))?;
                    set_path(&mut all, path, json_arg(value.trim()))?;
                }
                self.apply(host, all)
            }
            (["MEASURE"], true) => self.measure(host, args).map(Reply::Line),
            (["WAVEFORM", "PREAMBLE"], true) => preamble(host).map(Reply::Line),
            (["WAVEFORM", "DATA"], true) => waveform(host, args).map(Reply::Block),
            (["SYSTEM", "ERROR"], true) => Ok(Reply::Line(match self.errors.pop_front() {
                Some((code, msg)) => format!("{code},\"{}\"", msg.replace('"', "'")),
                None => "0,\"No error\"".into(),
            })),
            (path, q) => {
                let (field, kind) = field(path, n).ok_or_else(header_error)?;
                let mut all =
                    serde_json::to_value(host.settings()).map_err(|e| exec_error(e.to_string()))?;
                if q {
                    let v = get_path(&all, &field).ok_or_else(header_error)?;
                    Ok(Reply::Line(kind.show(v)))
                } else {
                    set_path(&mut all, &field, kind.to_json(args)?)?;
                    self.apply(host, all)
                }
            }
        }
    }

    fn apply(&mut self, host: &dyn Host, all: Value) -> Result<Reply, Error> {
        let s: Settings = serde_json::from_value(all).map_err(|e| param_error(e.to_string()))?;
        host.set_settings(s).map_err(exec_error)?;
        Ok(Reply::None)
    }

    fn measure(&mut self, host: &dyn Host, args: &str) -> Result<String, Error> {
        let mut it = args.split(',').map(str::trim);
        let kind_text = it
            .next()
            .filter(|k| !k.is_empty())
            .ok_or_else(|| param_error("expected a measurement"))?;
        let kind: MeasureKind =
            serde_json::from_value(Value::String(kind_text.to_ascii_lowercase()))
                .map_err(|_| param_error(format!("unknown measurement {kind_text:?}")))?;
        let ch = match it.next() {
            Some(c) => channel_arg(c).ok_or_else(|| param_error(format!("bad source {c:?}")))?,
            None => 0,
        };
        let (volts, rate) = record_volts(host)?;
        let a = volts
            .get(ch)
            .ok_or_else(|| exec_error(format!("CHAN{} is not in the record", ch + 1)))?;
        let b = volts.get(1 - ch).unwrap_or(a);
        Ok(number(
            ripple_dsp::measure::measure_pair(kind, a, b, 1.0 / rate).unwrap_or(f64::NAN),
        ))
    }
}

enum Reply {
    None,
    Line(String),
    Block(Vec<u8>),
}

/// The settings path behind a classic header, and how its value is written.
fn field(path: &[&str], n: u32) -> Option<(String, Kind)> {
    let ch = || (1..=2).contains(&n).then(|| n - 1);
    Some(match path {
        ["CHANNEL", leaf] => {
            let c = ch()?;
            let (key, kind) = match *leaf {
                "SCALE" => ("voltsPerDiv", Kind::Num),
                "OFFSET" => ("offset", Kind::Num),
                "COUPLING" => ("coupling", Kind::Coupling),
                "PROBE" => ("probe", Kind::Num),
                "DISPLAY" => ("enabled", Kind::Bool),
                "INVERT" => ("invert", Kind::Bool),
                _ => return None,
            };
            (format!("channels.{c}.{key}"), kind)
        }
        ["TIMEBASE", "SCALE"] => ("timebase.secPerDiv".into(), Kind::Num),
        ["TIMEBASE", "DELAY" | "POSITION"] => ("timebase.delay".into(), Kind::Num),
        ["TRIGGER", "MODE"] => ("trigger.mode".into(), Kind::Mode),
        ["TRIGGER", "SOURCE"] | ["TRIGGER", "EDGE", "SOURCE"] => {
            ("trigger.source".into(), Kind::Source)
        }
        ["TRIGGER", "LEVEL"] | ["TRIGGER", "EDGE", "LEVEL"] => ("trigger.level".into(), Kind::Num),
        ["TRIGGER", "SLOPE"] | ["TRIGGER", "EDGE", "SLOPE"] => ("trigger.edge".into(), Kind::Slope),
        ["TRIGGER", "POSITION"] => ("trigger.position".into(), Kind::Num),
        _ => return None,
    })
}

/// Volts per channel of the record on screen, and its sample rate.
fn record_volts(host: &dyn Host) -> Result<(Vec<Vec<f32>>, f64), Error> {
    let snap = host
        .snapshot()
        .map_err(exec_error)?
        .ok_or_else(|| exec_error("no record yet"))?;
    let cap = capture_from_snapshot(&snap, "", &[]).map_err(|e| exec_error(e.to_string()))?;
    let rate = f64::from(cap.meta.sample_rate_hz.max(1));
    Ok((
        (0..cap.channels.len()).map(|k| cap.volts(k)).collect(),
        rate,
    ))
}

fn preamble(host: &dyn Host) -> Result<String, Error> {
    let snap = host
        .snapshot()
        .map_err(exec_error)?
        .ok_or_else(|| exec_error("no record yet"))?;
    let cap = capture_from_snapshot(&snap, "", &[]).map_err(|e| exec_error(e.to_string()))?;
    let rate = f64::from(cap.meta.sample_rate_hz.max(1));
    let trig = cap.meta.trigger_position.unwrap_or(0.0);
    Ok(serde_json::json!({
        "channels": cap.channels.len(),
        "points": cap.samples_per_channel(),
        "rate": rate,
        "dt": 1.0 / rate,
        "triggerIndex": trig,
        "t0": -trig / rate,
        "format": "float32le",
        "units": "V",
    })
    .to_string())
}

fn waveform(host: &dyn Host, args: &str) -> Result<Vec<u8>, Error> {
    let ch = if args.is_empty() {
        0
    } else {
        channel_arg(args).ok_or_else(|| param_error(format!("bad source {args:?}")))?
    };
    let (volts, _) = record_volts(host)?;
    let v = volts
        .get(ch)
        .ok_or_else(|| exec_error(format!("CHAN{} is not in the record", ch + 1)))?;
    Ok(v.iter().flat_map(|x| x.to_le_bytes()).collect())
}

/// A host without a UI, for `ripple-cli serve`: the engine plus the
/// latest settings and status.
pub struct HeadlessHost {
    engine: crate::Engine,
    settings: Mutex<Settings>,
    status: Arc<Mutex<Option<Status>>>,
    identity: (String, String),
}

struct StatusSink(Arc<Mutex<Option<Status>>>);

impl crate::Sink for StatusSink {
    fn frame(&mut self, _bytes: &[u8]) {}
    fn status(&mut self, status: &Status) {
        *lock(&self.0) = Some(status.clone());
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl HeadlessHost {
    pub fn start(
        device: Box<dyn ripple_core::Device>,
        settings: Settings,
    ) -> crate::engine::Result<Arc<Self>> {
        let info = device.info();
        let identity = (info.name.clone(), info.serial.clone().unwrap_or_default());
        let status = Arc::new(Mutex::new(None));
        let settings = settings.normalized();
        let engine = crate::Engine::start(
            device,
            settings.clone(),
            None,
            Box::new(StatusSink(status.clone())),
        )?;
        Ok(Arc::new(HeadlessHost {
            engine,
            settings: Mutex::new(settings),
            status,
            identity,
        }))
    }
}

impl Host for HeadlessHost {
    fn identity(&self) -> (String, String) {
        self.identity.clone()
    }
    fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    fn set_settings(&self, settings: Settings) -> Result<Settings, String> {
        let s = self
            .engine
            .apply_settings(settings)
            .map_err(|e| e.to_string())?;
        *lock(&self.settings) = s.clone();
        Ok(s)
    }
    fn run(&self, action: RunAction) -> Result<(), String> {
        self.engine.run_control(action).map_err(|e| e.to_string())?;
        // The engine switches to single-shot itself; keep our copy in step
        // so the next settings change does not undo it.
        if action == RunAction::Single {
            lock(&self.settings).trigger.mode = crate::settings::TriggerMode::Single;
        }
        Ok(())
    }
    fn autoset(&self) -> Result<Settings, String> {
        let s = self.engine.autoset().map_err(|e| e.to_string())?;
        *lock(&self.settings) = s.clone();
        Ok(s)
    }
    fn status(&self) -> Option<Status> {
        lock(&self.status).clone()
    }
    fn snapshot(&self) -> Result<Option<Snapshot>, String> {
        self.engine.snapshot().map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        settings: Mutex<Settings>,
        runs: Mutex<Vec<RunAction>>,
    }

    impl Host for Fake {
        fn identity(&self) -> (String, String) {
            ("Hantek 6022BE".into(), "ABC123".into())
        }
        fn settings(&self) -> Settings {
            self.settings.lock().unwrap().clone()
        }
        fn set_settings(&self, s: Settings) -> Result<Settings, String> {
            let s = s.normalized();
            *self.settings.lock().unwrap() = s.clone();
            Ok(s)
        }
        fn run(&self, a: RunAction) -> Result<(), String> {
            self.runs.lock().unwrap().push(a);
            Ok(())
        }
        fn autoset(&self) -> Result<Settings, String> {
            Ok(self.settings())
        }
        fn status(&self) -> Option<Status> {
            None
        }
        fn snapshot(&self) -> Result<Option<Snapshot>, String> {
            Ok(None)
        }
    }

    fn ask(s: &mut Session, h: &Fake, line: &str) -> String {
        String::from_utf8(s.handle(h, line).unwrap_or_default()).unwrap()
    }

    #[test]
    fn keywords_take_short_and_long_forms() {
        assert_eq!(canon("chan2"), ("CHANNEL".into(), Some(2)));
        assert_eq!(canon("CHANNEL1"), ("CHANNEL".into(), Some(1)));
        assert_eq!(canon("Scal"), ("SCALE".into(), None));
        assert_eq!(canon("sca"), ("SCA".into(), None));
    }

    #[test]
    fn identity_and_run_control() {
        let (h, mut s) = (Fake::default(), Session::default());
        assert!(ask(&mut s, &h, "*IDN?").starts_with("Ripple,Hantek 6022BE,ABC123,"));
        assert_eq!(ask(&mut s, &h, ":RUN"), "");
        assert_eq!(ask(&mut s, &h, "sing"), "");
        assert_eq!(ask(&mut s, &h, ":STOP\r\n"), "");
        assert_eq!(
            *h.runs.lock().unwrap(),
            [RunAction::Run, RunAction::Single, RunAction::Stop]
        );
        assert_eq!(ask(&mut s, &h, "*OPC?"), "1\n");
    }

    #[test]
    fn classic_headers_set_and_query_settings() {
        let (h, mut s) = (Fake::default(), Session::default());
        ask(&mut s, &h, ":CHAN2:SCAL 0.5");
        ask(&mut s, &h, ":chan2:coup ac");
        ask(&mut s, &h, ":TIM:SCAL 1e-3");
        ask(&mut s, &h, ":TRIG:SOUR CHAN2");
        ask(&mut s, &h, ":TRIG:EDGE:SLOP NEG");
        ask(&mut s, &h, ":TRIG:MODE NORM");
        let st = h.settings();
        assert_eq!(st.channels[1].volts_per_div, 0.5);
        assert_eq!(st.timebase.sec_per_div, 1e-3);
        assert_eq!(st.trigger.source, 1);
        assert_eq!(ask(&mut s, &h, ":CHAN2:SCAL?"), "5.000000E-1\n");
        assert_eq!(ask(&mut s, &h, ":CHAN2:COUP?"), "AC\n");
        assert_eq!(ask(&mut s, &h, ":TRIG:SOUR?"), "CHAN2\n");
        assert_eq!(ask(&mut s, &h, ":TRIG:SLOP?"), "NEG\n");
        assert_eq!(ask(&mut s, &h, ":TRIG:MODE?"), "NORMAL\n");
        assert_eq!(ask(&mut s, &h, "SYST:ERR?"), "0,\"No error\"\n");
    }

    #[test]
    fn settings_by_path_and_whole() {
        let (h, mut s) = (Fake::default(), Session::default());
        ask(&mut s, &h, ":SETT channels.0.offset 1.5");
        ask(&mut s, &h, ":SETTINGS acquisition.mode average");
        assert_eq!(ask(&mut s, &h, ":SETT? channels.0.offset"), "1.5\n");
        assert_eq!(ask(&mut s, &h, ":SETT? acquisition.mode"), "\"average\"\n");
        let all = ask(&mut s, &h, ":SETT?");
        let mut v: Value = serde_json::from_str(&all).unwrap();
        v["timebase"]["secPerDiv"] = Value::from(0.002);
        ask(&mut s, &h, &format!(":SETT {v}"));
        assert_eq!(h.settings().timebase.sec_per_div, 0.002);
        assert_eq!(h.settings().channels[0].offset, 1.5);
    }

    #[test]
    fn errors_answer_queries_and_queue_for_commands() {
        let (h, mut s) = (Fake::default(), Session::default());
        assert_eq!(
            ask(&mut s, &h, ":BOGUS?"),
            "ERR -113,\"Undefined header\"\n"
        );
        assert_eq!(ask(&mut s, &h, ":CHAN1:SCAL abc"), "");
        assert_eq!(ask(&mut s, &h, ":CHAN3:SCAL 1"), "");
        assert_eq!(ask(&mut s, &h, ":SETT nothing.here 1"), "");
        assert!(ask(&mut s, &h, ":MEAS? FREQ").starts_with("ERR -200,\"no record yet\""));
        assert!(ask(&mut s, &h, ":MEAS? BOGUS").starts_with("ERR -224"));
        assert_eq!(ask(&mut s, &h, "SYST:ERR?"), "-113,\"Undefined header\"\n");
        assert!(ask(&mut s, &h, "SYST:ERR?").starts_with("-224,\"bad value"));
        assert_eq!(ask(&mut s, &h, "SYST:ERR?"), "-113,\"Undefined header\"\n");
        assert!(ask(&mut s, &h, "SYST:ERR?").starts_with("-224,\"no setting"));
        ask(&mut s, &h, "*CLS");
        assert_eq!(ask(&mut s, &h, "SYST:ERR?"), "0,\"No error\"\n");
    }

    #[test]
    fn numbers_are_nr3() {
        assert_eq!(number(1000.0), "1.000000E3");
        assert_eq!(number(f64::NAN), NAN_TEXT);
    }
}
