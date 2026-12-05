//! sigrok protocol decoders through libsigrokdecode, loaded at run time.
//!
//! The library (and the Python interpreter it embeds) lives on one worker
//! thread, started on first use; [`status`] and [`decode`] talk to it over
//! a channel. Without the library both report why, and nothing else in
//! Ripple changes. A decode runs on a whole record converted to logic
//! levels (bit 0 = CH1, bit 1 = CH2) with the lane's thresholds.

mod ffi;

use crate::processor::Snapshot;
use crate::render::Renderer;
use crate::settings::{DecoderKind, SigrokValue};
use crossbeam_channel::{Sender, bounded};
use ffi::{Api, Field};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ffi::{CString, c_int, c_void};
use std::sync::{Mutex, OnceLock};

/// Most annotations one decode returns.
pub const MAX_ITEMS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelInfo {
    pub id: String,
    pub name: String,
    pub desc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptionInfo {
    pub id: String,
    pub desc: String,
    pub default: SigrokValue,
    /// Allowed values; empty = any value of the default's type.
    pub values: Vec<SigrokValue>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RowInfo {
    pub id: String,
    pub desc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderInfo {
    pub id: String,
    pub name: String,
    pub longname: String,
    pub desc: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub channels: Vec<ChannelInfo>,
    pub optional_channels: Vec<ChannelInfo>,
    pub options: Vec<OptionInfo>,
    /// Annotation rows; a decoder without any gets one, named after it.
    pub rows: Vec<RowInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigrokStatus {
    pub available: bool,
    pub version: Option<String>,
    /// Why the library could not be used.
    pub error: Option<String>,
    pub decoders: Vec<DecoderInfo>,
}

/// One decode request.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub decoder: String,
    pub options: BTreeMap<String, SigrokValue>,
    /// Decoder channel id → logic bit (scope channel).
    pub channels: BTreeMap<String, u8>,
    /// A decoder stacked on the first, with its options.
    pub stack: Option<(String, BTreeMap<String, SigrokValue>)>,
    pub samplerate: u64,
    /// One byte per sample, bit 0 = CH1, bit 1 = CH2.
    pub logic: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    /// 0 = the lane's decoder, 1 = the stacked one.
    pub decoder: u8,
    pub id: String,
    pub desc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub start: u64,
    pub end: u64,
    /// Index into [`Decoded::rows`].
    pub row: u32,
    /// Longest text first.
    pub texts: Vec<String>,
    /// The class looks like an error or warning.
    pub error: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decoded {
    pub rows: Vec<Row>,
    pub items: Vec<Item>,
    /// More items than [`MAX_ITEMS`] were produced.
    pub truncated: bool,
}

// ----- worker ----------------------------------------------------------------

enum Request {
    Status(Sender<SigrokStatus>),
    Decode(Box<Job>, Sender<Result<Decoded, String>>),
}

static WORKER: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();

fn worker() -> Option<Sender<Request>> {
    let w = WORKER.get_or_init(|| {
        let (tx, rx) = crossbeam_channel::unbounded::<Request>();
        let spawned = std::thread::Builder::new()
            .name("sigrok".into())
            .spawn(move || {
                let lib = Library::open();
                for req in rx {
                    match req {
                        Request::Status(reply) => {
                            let _ = reply.send(match &lib {
                                Ok(l) => l.status(),
                                Err(e) => unavailable(e),
                            });
                        }
                        Request::Decode(job, reply) => {
                            let _ = reply.send(match &lib {
                                Ok(l) => l.decode(&job),
                                Err(e) => Err(e.clone()),
                            });
                        }
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("sigrok worker: {e}");
        }
        Mutex::new(tx)
    });
    w.lock().ok().map(|s| s.clone())
}

fn unavailable(e: &str) -> SigrokStatus {
    SigrokStatus {
        available: false,
        version: None,
        error: Some(e.to_string()),
        decoders: Vec::new(),
    }
}

/// The library's state and decoder list (loads it on first call).
pub fn status() -> SigrokStatus {
    let (tx, rx) = bounded(1);
    match worker() {
        Some(w) if w.send(Request::Status(tx)).is_ok() => rx
            .recv()
            .unwrap_or_else(|_| unavailable("sigrok worker stopped")),
        _ => unavailable("sigrok worker could not start"),
    }
}

/// Run one decode on the worker.
pub fn decode(job: Job) -> Result<Decoded, String> {
    let (tx, rx) = bounded(1);
    let w = worker().ok_or("sigrok worker could not start")?;
    w.send(Request::Decode(Box::new(job), tx))
        .map_err(|_| "sigrok worker stopped".to_string())?;
    rx.recv().map_err(|_| "sigrok worker stopped".to_string())?
}

// ----- library ---------------------------------------------------------------

/// Where the library failed to load, with what to do about it.
fn install_hint(e: &str) -> String {
    format!(
        "libsigrokdecode is not installed ({e}). Install it with \
         `sudo apt install libsigrokdecode4` (Debian, Ubuntu) or \
         `sudo dnf install libsigrokdecode` (Fedora), then restart Ripple."
    )
}

struct Library {
    api: Api,
    /// Decoder id → `struct srd_decoder *`.
    by_id: BTreeMap<String, usize>,
    infos: Vec<DecoderInfo>,
}

impl Library {
    fn open() -> Result<Library, String> {
        let api = Api::load().map_err(|e| install_hint(&e))?;
        // SAFETY: called once, on this thread, before any other srd call;
        // NULL = default search paths (and SIGROKDECODE_DIR).
        let rc = unsafe { (api.srd_init)(std::ptr::null()) };
        if rc != ffi::SRD_OK {
            return Err(format!("srd_init: {}", api.error(rc)));
        }
        // SAFETY: after srd_init. A decoder that fails to load is skipped.
        unsafe { (api.srd_decoder_load_all)() };
        let mut lib = Library {
            api,
            by_id: BTreeMap::new(),
            infos: Vec::new(),
        };
        // SAFETY: the list and decoders stay alive until srd_exit, which is
        // never called.
        for d in unsafe { ffi::list((lib.api.srd_decoder_list)()) } {
            let info = unsafe { lib.info(d) };
            lib.by_id.insert(info.id.clone(), d as usize);
            lib.infos.push(info);
        }
        lib.infos.sort_by(|a, b| a.id.cmp(&b.id));
        if lib.infos.is_empty() {
            return Err(
                "libsigrokdecode loaded but found no decoders: install the decoder \
                 package (it ships with libsigrokdecode4 on Debian and Ubuntu) or set \
                 SIGROKDECODE_DIR"
                    .into(),
            );
        }
        Ok(lib)
    }

    fn status(&self) -> SigrokStatus {
        SigrokStatus {
            available: true,
            version: Some(self.api.version.clone()),
            error: None,
            decoders: self.infos.clone(),
        }
    }

    /// # Safety
    /// `v` is a live GVariant.
    unsafe fn value(&self, v: *mut c_void) -> SigrokValue {
        if v.is_null() {
            return SigrokValue::Str(String::new());
        }
        let a = &self.api;
        // SAFETY: per the contract; the getters match the type string.
        unsafe {
            match ffi::cstr((a.g_variant_get_type_string)(v)).as_str() {
                "x" => SigrokValue::Int((a.g_variant_get_int64)(v)),
                "d" => SigrokValue::Float((a.g_variant_get_double)(v)),
                "s" => {
                    SigrokValue::Str(ffi::cstr((a.g_variant_get_string)(v, std::ptr::null_mut())))
                }
                t => SigrokValue::Str(format!("<{t}>")),
            }
        }
    }

    /// # Safety
    /// `d` is a decoder from `srd_decoder_list`.
    unsafe fn info(&self, d: *mut c_void) -> DecoderInfo {
        let a = &self.api;
        // SAFETY: per the contract, with the slot types from the header.
        unsafe {
            let s = |f| ffi::cstr(a.field(d, f) as *const _);
            let strs = |f| {
                ffi::list(a.field(d, f) as *const _)
                    .into_iter()
                    .map(|p| ffi::cstr(p as *const _))
                    .collect()
            };
            let chans = |f| {
                ffi::list(a.field(d, f) as *const _)
                    .into_iter()
                    .map(|p| {
                        let c = &*(p as *const ffi::Channel);
                        ChannelInfo {
                            id: ffi::cstr(c.id),
                            name: ffi::cstr(c.name),
                            desc: ffi::cstr(c.desc),
                        }
                    })
                    .collect()
            };
            let options = ffi::list(a.field(d, Field::Options) as *const _)
                .into_iter()
                .map(|p| {
                    let o = &*(p as *const ffi::DecoderOption);
                    OptionInfo {
                        id: ffi::cstr(o.id),
                        desc: ffi::cstr(o.desc),
                        default: self.value(o.def),
                        values: ffi::list(o.values)
                            .into_iter()
                            .map(|v| self.value(v))
                            .collect(),
                    }
                })
                .collect();
            let longname = s(Field::Longname);
            let mut rows: Vec<RowInfo> = ffi::list(a.field(d, Field::AnnotationRows) as *const _)
                .into_iter()
                .map(|p| {
                    let r = &*(p as *const ffi::AnnotationRow);
                    RowInfo {
                        id: ffi::cstr(r.id),
                        desc: ffi::cstr(r.desc),
                    }
                })
                .collect();
            if rows.is_empty() {
                rows.push(RowInfo {
                    id: String::new(),
                    desc: longname.clone(),
                });
            }
            DecoderInfo {
                id: s(Field::Id),
                name: s(Field::Name),
                longname,
                desc: s(Field::Desc),
                inputs: strs(Field::Inputs),
                outputs: strs(Field::Outputs),
                channels: chans(Field::Channels),
                optional_channels: chans(Field::OptChannels),
                options,
                rows,
            }
        }
    }

    /// Class index → row index (within this decoder), and which classes
    /// look like errors.
    ///
    /// # Safety
    /// `d` is a decoder from `srd_decoder_list`.
    unsafe fn classes(&self, d: *mut c_void) -> (Vec<u32>, Vec<bool>) {
        let a = &self.api;
        // SAFETY: per the contract.
        unsafe {
            let anns = ffi::list(a.field(d, Field::Annotations) as *const _);
            let errors = anns
                .iter()
                .map(|&p| {
                    let v = ffi::strv(p as *const _);
                    let id = v
                        .first()
                        .map(|s| s.to_ascii_lowercase())
                        .unwrap_or_default();
                    id.contains("err") || id.contains("warn")
                })
                .collect();
            let mut row_of = vec![0u32; anns.len()];
            for (r, p) in ffi::list(a.field(d, Field::AnnotationRows) as *const _)
                .into_iter()
                .enumerate()
            {
                let row = &*(p as *const ffi::AnnotationRow);
                for c in ffi::list(row.ann_classes) {
                    // GINT_TO_POINTER(class index)
                    if let Some(x) = row_of.get_mut(c as usize) {
                        *x = r as u32;
                    }
                }
            }
            (row_of, errors)
        }
    }

    /// An options table for decoder `d`: each value converted to the type
    /// of the option's default; unknown ids are skipped.
    ///
    /// # Safety
    /// `d` is a decoder from `srd_decoder_list`.
    unsafe fn options(
        &self,
        d: *mut c_void,
        opts: &BTreeMap<String, SigrokValue>,
    ) -> Result<*mut c_void, String> {
        let a = &self.api;
        let table = a.table();
        // SAFETY: per the contract; variants are created fresh for the table.
        unsafe {
            for p in ffi::list(a.field(d, Field::Options) as *const _) {
                let o = &*(p as *const ffi::DecoderOption);
                let id = ffi::cstr(o.id);
                let Some(v) = opts.get(&id) else { continue };
                let ty = ffi::cstr((a.g_variant_get_type_string)(o.def));
                let var = match (ty.as_str(), v) {
                    ("x", v) => (a.g_variant_new_int64)(v.as_i64().ok_or_else(|| bad(&id, v))?),
                    ("d", v) => (a.g_variant_new_double)(v.as_f64().ok_or_else(|| bad(&id, v))?),
                    (_, v) => {
                        let c = CString::new(v.to_string()).map_err(|_| bad(&id, v))?;
                        (a.g_variant_new_string)(c.as_ptr())
                    }
                };
                let k = CString::new(id.clone()).map_err(|_| bad(&id, v))?;
                a.insert(table, &k, var);
            }
        }
        Ok(table)
    }

    fn decode(&self, job: &Job) -> Result<Decoded, String> {
        let a = &self.api;
        let find = |id: &str| {
            self.by_id
                .get(id)
                .map(|&p| p as *mut c_void)
                .ok_or_else(|| format!("no sigrok decoder \"{id}\""))
        };
        let base = find(&job.decoder)?;
        let stacked = match &job.stack {
            Some((id, _)) => Some(find(id)?),
            None => None,
        };
        let info = |id: &str| self.infos.iter().find(|i| i.id == id);
        if let Some(i) = info(&job.decoder) {
            if let Some(c) = i
                .channels
                .iter()
                .find(|c| !job.channels.contains_key(&c.id))
            {
                return Err(format!("Choose a scope channel for {}", c.name));
            }
        }
        let mut decs = vec![(base, job.decoder.clone())];
        if let (Some(d), Some((id, _))) = (stacked, &job.stack) {
            decs.push((d, id.clone()));
        }
        let mut rows = Vec::new();
        let mut maps = Vec::new();
        let mut row_base = Vec::new();
        for (k, (d, id)) in decs.iter().enumerate() {
            row_base.push(rows.len() as u32);
            for r in info(id).map(|i| i.rows.clone()).unwrap_or_default() {
                rows.push(Row {
                    decoder: k as u8,
                    id: r.id,
                    desc: r.desc,
                });
            }
            // SAFETY: d comes from the decoder list.
            maps.push(unsafe { self.classes(*d) });
        }
        let collect = Collect {
            dis: Mutex::new([0, 0]),
            maps,
            row_base,
            out: Mutex::new(Decoded {
                rows,
                ..Decoded::default()
            }),
        };
        // SAFETY: one session at a time on this thread; every pointer
        // passed is live for the call, and the session is destroyed before
        // `collect` goes out of scope (decoder threads stop with it).
        unsafe {
            let mut sess: *mut c_void = std::ptr::null_mut();
            let rc = (a.srd_session_new)(&mut sess);
            if rc != ffi::SRD_OK {
                return Err(format!("srd_session_new: {}", a.error(rc)));
            }
            let result = self.run(sess, base, stacked, job, &collect);
            (a.srd_session_destroy)(sess);
            result?;
        }
        let mut out = collect.out.into_inner().map_err(|_| "sigrok output lost")?;
        out.items.sort_by_key(|i| (i.start, i.row));
        Ok(out)
    }

    /// # Safety
    /// `sess` is a new session; `base`/`stacked` are listed decoders.
    unsafe fn run(
        &self,
        sess: *mut c_void,
        base: *mut c_void,
        stacked: Option<*mut c_void>,
        job: &Job,
        collect: &Collect,
    ) -> Result<(), String> {
        let a = &self.api;
        // SAFETY: per the contract.
        unsafe {
            let new_inst = |d: *mut c_void, id: &str, opts| -> Result<*mut c_void, String> {
                let t = self.options(d, opts)?;
                let cid = CString::new(id).map_err(|_| "bad decoder id")?;
                let di = (a.srd_inst_new)(sess, cid.as_ptr(), t);
                (a.g_hash_table_destroy)(t);
                if di.is_null() {
                    Err(format!(
                        "{id}: the decoder would not start with these options"
                    ))
                } else {
                    Ok(di)
                }
            };
            let di = new_inst(base, &job.decoder, &job.options)?;
            let ch = a.table();
            for (id, &bit) in &job.channels {
                let k = CString::new(id.as_str()).map_err(|_| "bad channel id")?;
                a.insert(ch, &k, (a.g_variant_new_int32)(i32::from(bit.min(1))));
            }
            let rc = (a.srd_inst_channel_set_all)(di, ch);
            (a.g_hash_table_destroy)(ch);
            if rc != ffi::SRD_OK {
                return Err(format!("channels: {}", a.error(rc)));
            }
            let mut dis = [di as usize, 0];
            if let (Some(s), Some((id, opts))) = (stacked, &job.stack) {
                let di2 = new_inst(s, id, opts)?;
                let rc = (a.srd_inst_stack)(sess, di, di2);
                if rc != ffi::SRD_OK {
                    return Err(format!(
                        "{id} cannot stack on {}: {}",
                        job.decoder,
                        a.error(rc)
                    ));
                }
                dis[1] = di2 as usize;
            }
            if let Ok(mut d) = collect.dis.lock() {
                *d = dis;
            }
            let rc = (a.srd_session_metadata_set)(
                sess,
                ffi::SRD_CONF_SAMPLERATE,
                (a.g_variant_new_uint64)(job.samplerate.max(1)),
            );
            if rc != ffi::SRD_OK {
                return Err(format!("sample rate: {}", a.error(rc)));
            }
            let rc = (a.srd_pd_output_callback_add)(
                sess,
                ffi::SRD_OUTPUT_ANN,
                on_annotation,
                collect as *const Collect as *mut c_void,
            );
            if rc != ffi::SRD_OK {
                return Err(format!("callback: {}", a.error(rc)));
            }
            let rc = (a.srd_session_start)(sess);
            if rc != ffi::SRD_OK {
                return Err(format!("start: {}", a.error(rc)));
            }
            let n = job.logic.len() as u64;
            let rc = (a.srd_session_send)(sess, 0, n, job.logic.as_ptr(), n, 1);
            if rc != ffi::SRD_OK {
                return Err(format!("decode: {}", a.error(rc)));
            }
            if let Some(eof) = a.srd_session_send_eof {
                eof(sess);
            }
        }
        Ok(())
    }
}

fn bad(id: &str, v: &SigrokValue) -> String {
    format!("option {id}: {v} is not a valid value")
}

/// What the annotation callback fills in; decoder threads call it.
struct Collect {
    /// `srd_decoder_inst *` of the base and stacked decoder.
    dis: Mutex<[usize; 2]>,
    /// Per decoder: class → row (within it), class → error.
    maps: Vec<(Vec<u32>, Vec<bool>)>,
    row_base: Vec<u32>,
    out: Mutex<Decoded>,
}

unsafe extern "C" fn on_annotation(pdata: *mut ffi::ProtoData, cb: *mut c_void) {
    // SAFETY: libsigrokdecode passes a live annotation and our `Collect`.
    unsafe {
        let Some(p) = pdata.as_ref() else { return };
        let Some(c) = (cb as *const Collect).as_ref() else {
            return;
        };
        let Some(pdo) = p.pdo.as_ref() else { return };
        let Some(ann) = (p.data as *const ffi::ProtoAnnotation).as_ref() else {
            return;
        };
        let dis = c.dis.lock().map(|d| *d).unwrap_or([0, 0]);
        let Some(k) = dis.iter().position(|&d| d != 0 && d == pdo.di as usize) else {
            return;
        };
        let Some((row_of, err)) = c.maps.get(k) else {
            return;
        };
        let class = usize::try_from(ann.ann_class as c_int).unwrap_or(usize::MAX);
        let row = c.row_base.get(k).copied().unwrap_or(0) + row_of.get(class).copied().unwrap_or(0);
        let item = Item {
            start: p.start_sample,
            end: p.end_sample,
            row,
            texts: ffi::strv(ann.ann_text),
            error: err.get(class).copied().unwrap_or(false),
        };
        if let Ok(mut out) = c.out.lock() {
            if out.items.len() < MAX_ITEMS {
                out.items.push(item);
            } else {
                out.truncated = true;
            }
        }
    }
}

// ----- records ---------------------------------------------------------------

/// Logic levels of one channel with 2 codes of hysteresis around `thr`.
fn logic_bits(raw: &[u8], thr: f32, bit: u8, out: &mut [u8]) {
    let mut high = raw.first().is_some_and(|&s| f32::from(s) >= thr);
    for (o, &s) in out.iter_mut().zip(raw) {
        let v = f32::from(s);
        if high && v < thr - 2.0 {
            high = false;
        } else if !high && v > thr + 2.0 {
            high = true;
        }
        if high {
            *o |= 1 << bit;
        }
    }
}

/// A decode job for lane `lane` of the record on screen, and the
/// conversion from sample index to seconds from the trigger:
/// `t = (index − offset) · dt`.
pub fn job_for(snap: &Snapshot, lane: usize) -> Result<(Job, f64, f64), String> {
    let d = snap
        .settings
        .decoders
        .get(lane)
        .ok_or("no such decoder lane")?;
    if d.kind != DecoderKind::Sigrok || d.sigrok.decoder.is_empty() {
        return Err("This lane is not set to a sigrok decoder".into());
    }
    let rec = &snap.record;
    let vf = rec.valid_from;
    let n = rec.len().saturating_sub(vf);
    let mut logic = vec![0u8; n];
    for ch in 0..rec.channels.min(2) {
        let cs = &snap.settings.channels[ch];
        let lut = Renderer::lut(rec, &snap.calibration, ch, cs);
        let raw = &rec.data[ch][vf..];
        let thr = crate::decoding::threshold(d.threshold[ch], raw, |v| lut.raw_for(v));
        logic_bits(raw, thr, ch as u8, &mut logic);
    }
    let s = &d.sigrok;
    let channels = s
        .channels
        .iter()
        .filter(|(_, c)| usize::from(**c) < rec.channels)
        .map(|(k, &c)| (k.clone(), c))
        .collect();
    let job = Job {
        decoder: s.decoder.clone(),
        options: s.options.clone(),
        channels,
        stack: (!s.stack.is_empty()).then(|| (s.stack.clone(), s.stack_options.clone())),
        samplerate: rec.rate_hz().round().max(1.0) as u64,
        logic,
    };
    let dt = 1.0 / rec.rate_hz();
    Ok((job, rec.trigger_index - vf as f64, dt))
}

/// One annotation of a lane, in seconds from the trigger.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneItem {
    pub t0: f64,
    pub t1: f64,
    pub row: u32,
    pub texts: Vec<String>,
    pub error: bool,
}

/// A sigrok lane decoded for the frontend (docs/IPC.md, `sigrok_decode`).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaneDecoded {
    /// The record's sequence number, to tell a stale result from a fresh one.
    pub seq: u64,
    pub rows: Vec<Row>,
    pub items: Vec<LaneItem>,
    pub truncated: bool,
}

/// Decode lane `lane` of the record on screen.
pub fn decode_lane(snap: &Snapshot, lane: usize) -> Result<LaneDecoded, String> {
    let (job, offset, dt) = job_for(snap, lane)?;
    let d = decode(job)?;
    let t = |i: u64| (i as f64 - offset) * dt;
    Ok(LaneDecoded {
        seq: snap.record.seq,
        rows: d.rows,
        items: d
            .items
            .into_iter()
            .map(|i| LaneItem {
                t0: t(i.start),
                t1: t(i.end),
                row: i.row,
                texts: i.texts,
                error: i.error,
            })
            .collect(),
        truncated: d.truncated,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn logic_has_hysteresis() {
        let raw = [40u8, 130, 121, 119, 125, 117, 200, 118, 40];
        let mut out = [0u8; 9];
        logic_bits(&raw, 120.0, 1, &mut out);
        // 118 is inside the band (120 ± 2): the line stays high.
        assert_eq!(out, [0, 2, 2, 2, 2, 0, 2, 2, 0]);
    }

    /// Runs only where libsigrokdecode is installed (or `RIPPLE_SRD_LIB`
    /// points at it): `cargo test -p ripple-engine sigrok -- --ignored`.
    #[test]
    #[ignore = "needs libsigrokdecode"]
    fn uart_through_libsigrokdecode() {
        let st = status();
        assert!(st.available, "{:?}", st.error);
        let uart = st.decoders.iter().find(|d| d.id == "uart").unwrap();
        assert!(
            uart.channels.iter().any(|c| c.id == "rx")
                || uart.optional_channels.iter().any(|c| c.id == "rx")
        );
        // 'H' 'i' at 100 samples per bit, 8N1, idle high, on bit 0.
        let mut logic = vec![1u8; 500];
        for b in *b"Hi" {
            let mut bits = vec![0u8];
            bits.extend((0..8).map(|i| (b >> i) & 1));
            bits.push(1);
            for x in bits {
                logic.extend(std::iter::repeat_n(x, 100));
            }
            logic.extend(std::iter::repeat_n(1u8, 300));
        }
        let mut options = BTreeMap::new();
        options.insert("baudrate".into(), SigrokValue::Int(10_000));
        let mut channels = BTreeMap::new();
        channels.insert("rx".into(), 0u8);
        let out = decode(Job {
            decoder: "uart".into(),
            options,
            channels,
            stack: None,
            samplerate: 1_000_000,
            logic,
        })
        .unwrap();
        let texts: Vec<&str> = out
            .items
            .iter()
            .filter(|i| out.rows[i.row as usize].id.contains("data"))
            .filter_map(|i| i.texts.first().map(String::as_str))
            .collect();
        assert!(texts.contains(&"48") || texts.contains(&"H"), "{texts:?}");

        // MIDI stacked on UART: note on, channel 1, middle C, at 31250 Bd.
        let spb = 32;
        let mut logic = vec![1u8; 400];
        for b in [0x90u8, 0x3C, 0x64] {
            let mut bits = vec![0u8];
            bits.extend((0..8).map(|i| (b >> i) & 1));
            bits.push(1);
            for x in bits {
                logic.extend(std::iter::repeat_n(x, spb));
            }
        }
        logic.extend(std::iter::repeat_n(1u8, 400));
        let mut options = BTreeMap::new();
        options.insert("baudrate".into(), SigrokValue::Int(31_250));
        let mut channels = BTreeMap::new();
        channels.insert("rx".into(), 0u8);
        let out = decode(Job {
            decoder: "uart".into(),
            options,
            channels,
            stack: Some(("midi".into(), BTreeMap::new())),
            samplerate: 1_000_000,
            logic,
        })
        .unwrap();
        let midi: Vec<&String> = out
            .items
            .iter()
            .filter(|i| out.rows[i.row as usize].decoder == 1)
            .flat_map(|i| &i.texts)
            .collect();
        assert!(
            midi.iter().any(|t| t.to_lowercase().contains("note on")),
            "{midi:?}"
        );
        // A missing required channel is reported, not crashed on.
        let err = decode(Job {
            decoder: "i2c".into(),
            options: BTreeMap::new(),
            channels: BTreeMap::new(),
            stack: None,
            samplerate: 1_000_000,
            logic: vec![0; 10],
        })
        .unwrap_err();
        assert!(err.contains("SCL") || err.contains("scl"), "{err}");
    }
}
