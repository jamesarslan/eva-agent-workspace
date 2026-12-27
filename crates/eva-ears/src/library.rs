//! The functions of transcribe.cpp 0.6.0 that Eva needs, as in its `transcribe.h`. The library is
//! asked for its version and for the size of each shape before anything else is done with it.
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr;

use eva_voice::files::LIBRARY;
use libloading::Library;

use crate::server::{Hears, Why};

/// The shapes below are those of this version.
const VERSION: &str = "0.6.0";
/// It takes nothing shorter than this.
const LEAST: usize = 320;

const OK: c_int = 0;
const LANGUAGE: c_int = 10;
const ABORTED: c_int = 13;
/// It stopped by itself because the words went on without an end. What it has is there.
const CUT: c_int = 18;
const REPEATS: c_int = 19;

#[repr(C)]
struct ModelParams {
    size: u64,
    backend: c_int,
    device: *mut c_void,
    no_mmap: bool,
    metadata_only: bool,
}

#[repr(C)]
struct SessionParams {
    size: u64,
    threads: c_int,
    kv_type: c_int,
    context: i32,
}

#[repr(C)]
struct RunParams {
    size: u64,
    task: c_int,
    timestamps: c_int,
    punctuation: c_int,
    numbers: c_int,
    speakers: c_int,
    language: *const c_char,
    target_language: *const c_char,
    keep_special_tags: bool,
    family: *const c_void,
    drafts: i32,
    vocabulary: *const *const c_char,
    vocabulary_length: i32,
    prompt: *const c_char,
    prefix: *const c_char,
    style: c_int,
}

type Gone = unsafe extern "C" fn(*mut c_void) -> bool;

struct Functions {
    session_params: unsafe extern "C" fn(*mut SessionParams),
    run_params: unsafe extern "C" fn(*mut RunParams),
    open: unsafe extern "C" fn(*const c_char, *const ModelParams, *const SessionParams, *mut *mut c_void) -> c_int,
    close: unsafe extern "C" fn(*mut c_void),
    run: unsafe extern "C" fn(*mut c_void, *const f32, c_int, *const RunParams) -> c_int,
    text: unsafe extern "C" fn(*const c_void) -> *const c_char,
    on_abort: unsafe extern "C" fn(*mut c_void, Option<Gone>, *mut c_void),
}

/// A model that is loaded. One piece of sound at a time.
pub struct Ear {
    call: Functions,
    session: *mut c_void,
}

// SAFETY: the library lets any thread use a session, as long as no two do so at once. Every use here
// takes `&mut self`.
unsafe impl Send for Ear {}

fn path(path: &Path) -> Result<CString, String> {
    path.to_str().and_then(|path| CString::new(path).ok()).ok_or_else(|| "The path is no text.".into())
}

impl Ear {
    /// Load the library in this folder, and the model.
    pub fn open(folder: &Path, model: &Path, threads: usize) -> Result<Self, String> {
        let (at, model) = (path(folder)?, path(model)?);
        // SAFETY: loading runs the code of the library. Eva hands over a folder that she unpacked from an
        // archive with a known hash. Each function has the type that `transcribe.h` of this version
        // gives it, which is checked first. The library is never unloaded, so they stay good.
        unsafe {
            let library = Library::new(folder.join(LIBRARY)).map_err(|why| why.to_string())?;
            let library: &'static Library = Box::leak(Box::new(library));
            macro_rules! function {
                ($name:literal) => {
                    *library.get($name).map_err(|why| why.to_string())?
                };
            }
            let version: unsafe extern "C" fn() -> *const c_char = function!("transcribe_version");
            let size: unsafe extern "C" fn(c_int) -> usize = function!("transcribe_abi_struct_size");
            let said = version();
            if said.is_null() || CStr::from_ptr(said).to_bytes() != VERSION.as_bytes() {
                return Err(format!("This is not version {VERSION} of the library."));
            }
            let sizes = [size_of::<ModelParams>(), size_of::<SessionParams>(), size_of::<RunParams>()];
            if (0..).zip(sizes).any(|(which, own)| size(which) != own) {
                return Err("The library has other shapes than Eva knows.".into());
            }
            // What it prints is nobody's business.
            let log: unsafe extern "C" fn(Option<unsafe extern "C" fn(c_int, *const c_char, *mut c_void)>, *mut c_void) = function!("transcribe_log_set");
            log(None, ptr::null_mut());
            let backends: unsafe extern "C" fn(*const c_char) -> c_int = function!("transcribe_init_backends");
            if backends(at.as_ptr()) != OK {
                return Err("Nothing on this computer can run the model.".into());
            }
            let call = Functions {
                session_params: function!("transcribe_session_params_init"),
                run_params: function!("transcribe_run_params_init"),
                open: function!("transcribe_open"),
                close: function!("transcribe_close"),
                run: function!("transcribe_run"),
                text: function!("transcribe_full_text"),
                on_abort: function!("transcribe_set_abort_callback"),
            };
            let mut params = SessionParams { size: 0, threads: 0, kv_type: 0, context: 0 };
            (call.session_params)(&mut params);
            params.threads = c_int::try_from(threads).unwrap_or(0);
            let mut session = ptr::null_mut();
            let status = (call.open)(model.as_ptr(), ptr::null(), &params, &mut session);
            if status != OK || session.is_null() {
                return Err(format!("The model does not load ({status})."));
            }
            Ok(Self { call, session })
        }
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        // SAFETY: the session is open and nobody has it any more.
        unsafe { (self.call.close)(self.session) }
    }
}

/// The library asks between two words whether to go on.
unsafe extern "C" fn gone(asked: *mut c_void) -> bool {
    // SAFETY: `hear` below hands over a reference that lives until the run is over.
    unsafe { (*asked.cast::<&dyn Fn() -> bool>())() }
}

impl Hears for Ear {
    fn hear(&mut self, sound: &[i16], language: &str, gone_now: &dyn Fn() -> bool) -> Result<String, Why> {
        let language = CString::new(language).map_err(|_| Why::Language)?;
        let mut samples: Vec<f32> = sound.iter().map(|one| f32::from(*one) / 32768.0).collect();
        samples.resize(samples.len().max(LEAST), 0.0);
        let length = c_int::try_from(samples.len()).map_err(|_| Why::Failed)?;
        let mut asked = gone_now;
        // SAFETY: the session is open and used by nobody else. The samples, the language and `asked` live
        // until the run is over, and the library forgets `asked` before this ends. The text belongs to
        // the session and is copied at once.
        let (status, text) = unsafe {
            let mut params = std::mem::zeroed::<RunParams>();
            (self.call.run_params)(&mut params);
            params.timestamps = 0;
            params.language = language.as_ptr();
            (self.call.on_abort)(self.session, Some(gone), ptr::from_mut(&mut asked).cast());
            let status = (self.call.run)(self.session, samples.as_ptr(), length, &params);
            (self.call.on_abort)(self.session, None, ptr::null_mut());
            let text = (self.call.text)(self.session);
            (status, if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().into_owned() })
        };
        match status {
            OK | CUT | REPEATS => Ok(text),
            ABORTED => Err(Why::Gone),
            LANGUAGE => Err(Why::Language),
            _ => Err(Why::Failed),
        }
    }
}
