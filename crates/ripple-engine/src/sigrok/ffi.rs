//! Raw bindings to libsigrokdecode (0.5 and 0.6) and the GLib calls it
//! needs, resolved with `dlopen` at run time. Layouts follow
//! `libsigrokdecode.h`; `struct srd_decoder` gained a `tags` list after
//! `outputs` in 0.6, so its fields are read by index.

use libloading::Library;
use std::ffi::{CStr, c_char, c_int, c_uint, c_void};

#[repr(C)]
pub struct GSList {
    pub data: *mut c_void,
    pub next: *mut GSList,
}

pub type GHashFunc = unsafe extern "C" fn(*const c_void) -> c_uint;
pub type GEqualFunc = unsafe extern "C" fn(*const c_void, *const c_void) -> c_int;
pub type GDestroyNotify = unsafe extern "C" fn(*mut c_void);
pub type Callback = unsafe extern "C" fn(*mut ProtoData, *mut c_void);

#[repr(C)]
pub struct Channel {
    pub id: *const c_char,
    pub name: *const c_char,
    pub desc: *const c_char,
    pub order: c_int,
}

#[repr(C)]
pub struct DecoderOption {
    pub id: *const c_char,
    pub desc: *const c_char,
    pub def: *mut c_void,
    pub values: *const GSList,
}

#[repr(C)]
pub struct AnnotationRow {
    pub id: *const c_char,
    pub desc: *const c_char,
    pub ann_classes: *const GSList,
}

#[repr(C)]
pub struct PdOutput {
    pub pdo_id: c_int,
    pub output_type: c_int,
    pub di: *mut c_void,
}

#[repr(C)]
pub struct ProtoData {
    pub start_sample: u64,
    pub end_sample: u64,
    pub pdo: *const PdOutput,
    pub data: *const c_void,
}

#[repr(C)]
pub struct ProtoAnnotation {
    pub ann_class: c_int,
    pub ann_text: *const *const c_char,
}

pub const SRD_OK: c_int = 0;
pub const SRD_OUTPUT_ANN: c_int = 0;
pub const SRD_CONF_SAMPLERATE: c_int = 10000;

/// Fields of `struct srd_decoder` by pointer-sized slot.
pub enum Field {
    Id,
    Name,
    Longname,
    Desc,
    Inputs,
    Outputs,
    Channels,
    OptChannels,
    Annotations,
    AnnotationRows,
    Options,
}

/// The library, its GLib, and every function Ripple calls.
pub struct Api {
    _srd: Library,
    _glib: Library,
    pub version: String,
    /// 0.6 layout (`tags` after `outputs`).
    pub has_tags: bool,
    pub srd_init: unsafe extern "C" fn(*const c_char) -> c_int,
    pub srd_decoder_load_all: unsafe extern "C" fn() -> c_int,
    pub srd_decoder_list: unsafe extern "C" fn() -> *const GSList,
    pub srd_session_new: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
    pub srd_session_start: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub srd_session_metadata_set: unsafe extern "C" fn(*mut c_void, c_int, *mut c_void) -> c_int,
    pub srd_session_send: unsafe extern "C" fn(*mut c_void, u64, u64, *const u8, u64, u64) -> c_int,
    pub srd_session_send_eof: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    pub srd_session_destroy: unsafe extern "C" fn(*mut c_void) -> c_int,
    pub srd_pd_output_callback_add:
        unsafe extern "C" fn(*mut c_void, c_int, Callback, *mut c_void) -> c_int,
    pub srd_inst_new: unsafe extern "C" fn(*mut c_void, *const c_char, *mut c_void) -> *mut c_void,
    pub srd_inst_channel_set_all: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
    pub srd_inst_stack: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int,
    pub srd_strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    pub g_hash_table_new_full: unsafe extern "C" fn(
        GHashFunc,
        GEqualFunc,
        Option<GDestroyNotify>,
        Option<GDestroyNotify>,
    ) -> *mut c_void,
    pub g_hash_table_insert: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> c_int,
    pub g_hash_table_destroy: unsafe extern "C" fn(*mut c_void),
    pub g_str_hash: GHashFunc,
    pub g_str_equal: GEqualFunc,
    pub g_free: GDestroyNotify,
    pub g_strdup: unsafe extern "C" fn(*const c_char) -> *mut c_char,
    pub g_variant_new_int32: unsafe extern "C" fn(i32) -> *mut c_void,
    pub g_variant_new_uint64: unsafe extern "C" fn(u64) -> *mut c_void,
    pub g_variant_new_int64: unsafe extern "C" fn(i64) -> *mut c_void,
    pub g_variant_new_double: unsafe extern "C" fn(f64) -> *mut c_void,
    pub g_variant_new_string: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    pub g_variant_ref_sink: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    pub g_variant_unref: GDestroyNotify,
    pub g_variant_get_type_string: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    pub g_variant_get_int64: unsafe extern "C" fn(*mut c_void) -> i64,
    pub g_variant_get_double: unsafe extern "C" fn(*mut c_void) -> f64,
    pub g_variant_get_string: unsafe extern "C" fn(*mut c_void, *mut usize) -> *const c_char,
}

/// Library names tried in order; `RIPPLE_SRD_LIB` (a path) goes first.
const NAMES: [&str; 2] = ["libsigrokdecode.so.4", "libsigrokdecode.so"];

fn sym<T: Copy>(lib: &Library, name: &str) -> Result<T, String> {
    let mut n = name.as_bytes().to_vec();
    n.push(0);
    // SAFETY: every caller names T as the C prototype in libsigrokdecode.h
    // or glib.h.
    unsafe { lib.get::<T>(n.as_slice()) }
        .map(|s| *s)
        .map_err(|e| format!("{name}: {e}"))
}

impl Api {
    pub fn load() -> Result<Api, String> {
        let mut names: Vec<String> = NAMES.iter().map(|s| (*s).to_string()).collect();
        if let Ok(p) = std::env::var("RIPPLE_SRD_LIB") {
            names.insert(0, p);
        }
        let mut last = String::new();
        let mut srd = None;
        for n in &names {
            // SAFETY: loading runs the library's initialisers; libsigrokdecode
            // has none beyond its dependencies' (GLib, Python).
            match unsafe { Library::new(n) } {
                Ok(l) => {
                    srd = Some(l);
                    break;
                }
                Err(e) => last = e.to_string(),
            }
        }
        let srd = srd.ok_or(last)?;
        // SAFETY: as above; GLib is already mapped as srd's dependency.
        let glib = unsafe { Library::new("libglib-2.0.so.0") }.map_err(|e| e.to_string())?;
        let major: unsafe extern "C" fn() -> c_int = sym(&srd, "srd_package_version_major_get")?;
        let minor: unsafe extern "C" fn() -> c_int = sym(&srd, "srd_package_version_minor_get")?;
        let vstr: unsafe extern "C" fn() -> *const c_char =
            sym(&srd, "srd_package_version_string_get")?;
        // SAFETY: plain getters without arguments.
        let (ma, mi, version) = unsafe { (major(), minor(), cstr(vstr())) };
        if ma != 0 || !(5..=6).contains(&mi) {
            return Err(format!(
                "libsigrokdecode {version} is not supported (0.5 or 0.6 needed)"
            ));
        }
        let send_eof = sym(&srd, "srd_session_send_eof").ok();
        Ok(Api {
            version,
            has_tags: mi >= 6,
            srd_init: sym(&srd, "srd_init")?,
            srd_decoder_load_all: sym(&srd, "srd_decoder_load_all")?,
            srd_decoder_list: sym(&srd, "srd_decoder_list")?,
            srd_session_new: sym(&srd, "srd_session_new")?,
            srd_session_start: sym(&srd, "srd_session_start")?,
            srd_session_metadata_set: sym(&srd, "srd_session_metadata_set")?,
            srd_session_send: sym(&srd, "srd_session_send")?,
            srd_session_send_eof: send_eof,
            srd_session_destroy: sym(&srd, "srd_session_destroy")?,
            srd_pd_output_callback_add: sym(&srd, "srd_pd_output_callback_add")?,
            srd_inst_new: sym(&srd, "srd_inst_new")?,
            srd_inst_channel_set_all: sym(&srd, "srd_inst_channel_set_all")?,
            srd_inst_stack: sym(&srd, "srd_inst_stack")?,
            srd_strerror: sym(&srd, "srd_strerror")?,
            g_hash_table_new_full: sym(&glib, "g_hash_table_new_full")?,
            g_hash_table_insert: sym(&glib, "g_hash_table_insert")?,
            g_hash_table_destroy: sym(&glib, "g_hash_table_destroy")?,
            g_str_hash: sym(&glib, "g_str_hash")?,
            g_str_equal: sym(&glib, "g_str_equal")?,
            g_free: sym(&glib, "g_free")?,
            g_strdup: sym(&glib, "g_strdup")?,
            g_variant_new_int32: sym(&glib, "g_variant_new_int32")?,
            g_variant_new_uint64: sym(&glib, "g_variant_new_uint64")?,
            g_variant_new_int64: sym(&glib, "g_variant_new_int64")?,
            g_variant_new_double: sym(&glib, "g_variant_new_double")?,
            g_variant_new_string: sym(&glib, "g_variant_new_string")?,
            g_variant_ref_sink: sym(&glib, "g_variant_ref_sink")?,
            g_variant_unref: sym(&glib, "g_variant_unref")?,
            g_variant_get_type_string: sym(&glib, "g_variant_get_type_string")?,
            g_variant_get_int64: sym(&glib, "g_variant_get_int64")?,
            g_variant_get_double: sym(&glib, "g_variant_get_double")?,
            g_variant_get_string: sym(&glib, "g_variant_get_string")?,
            _srd: srd,
            _glib: glib,
        })
    }

    /// Slot `f` of a `struct srd_decoder`.
    ///
    /// # Safety
    /// `dec` must point to a live `struct srd_decoder` of this library.
    pub unsafe fn field(&self, dec: *const c_void, f: Field) -> *mut c_void {
        let tags = usize::from(self.has_tags);
        let i = match f {
            Field::Id => 0,
            Field::Name => 1,
            Field::Longname => 2,
            Field::Desc => 3,
            Field::Inputs => 5,
            Field::Outputs => 6,
            Field::Channels => 7 + tags,
            Field::OptChannels => 8 + tags,
            Field::Annotations => 9 + tags,
            Field::AnnotationRows => 10 + tags,
            Field::Options => 12 + tags,
        };
        // SAFETY: the struct starts with 5 `char *` and then `GSList *`
        // fields, all pointer-sized (caller guarantees `dec`).
        unsafe { *(dec as *const *mut c_void).add(i) }
    }

    pub fn error(&self, code: c_int) -> String {
        // SAFETY: srd_strerror returns a static string for any code.
        let s = unsafe { cstr((self.srd_strerror)(code)) };
        format!("{s} ({code})")
    }

    /// A new string-keyed hash table owning its keys and GVariant values.
    pub fn table(&self) -> *mut c_void {
        // SAFETY: GLib's own hash/equal/free functions for C strings and
        // variants.
        unsafe {
            (self.g_hash_table_new_full)(
                self.g_str_hash,
                self.g_str_equal,
                Some(self.g_free),
                Some(self.g_variant_unref),
            )
        }
    }

    /// Insert `key` → `value` (a new floating variant, sunk here).
    ///
    /// # Safety
    /// `table` comes from [`Api::table`]; `value` is a new GVariant.
    pub unsafe fn insert(&self, table: *mut c_void, key: &CStr, value: *mut c_void) {
        // SAFETY: per the contract; the table frees key and value.
        unsafe {
            let k = (self.g_strdup)(key.as_ptr());
            let v = (self.g_variant_ref_sink)(value);
            (self.g_hash_table_insert)(table, k.cast(), v);
        }
    }
}

/// A C string as an owned `String` ("" for NULL).
///
/// # Safety
/// `p` is NULL or a NUL-terminated string.
pub unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: per the contract.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// The elements of a GSList.
///
/// # Safety
/// `p` is NULL or a valid list.
pub unsafe fn list(mut p: *const GSList) -> Vec<*mut c_void> {
    let mut out = Vec::new();
    while !p.is_null() {
        // SAFETY: per the contract.
        unsafe {
            out.push((*p).data);
            p = (*p).next;
        }
    }
    out
}

/// A NULL-terminated `char **` as strings.
///
/// # Safety
/// `p` is NULL or a NULL-terminated array of C strings.
pub unsafe fn strv(p: *const *const c_char) -> Vec<String> {
    let mut out = Vec::new();
    if p.is_null() {
        return out;
    }
    let mut i = 0;
    loop {
        // SAFETY: per the contract.
        let s = unsafe { *p.add(i) };
        if s.is_null() || i > 64 {
            break;
        }
        // SAFETY: s is a C string.
        out.push(unsafe { cstr(s) });
        i += 1;
    }
    out
}
