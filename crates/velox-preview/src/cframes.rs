//! The frame decoder of the playback library, reached through the C functions
//! of `velox_frames.h`.
//!
//! The functions are looked up at run time, so a build whose playback library
//! lacks them, or has another version of them, only goes without pictures.

use crate::grabber::{
    FrameGrabber, GrabError, GrabOptions, GrabRequest, GrabbedFrame, GrabberFactory, GrabberInfo,
};
use crate::input::PreviewInput;
use crate::lock;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::unix::ffi::OsStrExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex};

const VERSION: u32 = 1;
const MAX_SIDE: i32 = 4096;
/// Keyframe times asked for at first, and the most ever taken.
const KEYFRAMES: usize = 4096;
const MAX_KEYFRAMES: usize = 1 << 20;

const CANCELLED: c_int = -1;
const READ_FAILED: c_int = -2;
const UNSUPPORTED: c_int = -3;
const NO_PICTURE: c_int = -4;

/// `velox_frames_source`.
#[repr(C)]
struct Source {
    opaque: *mut c_void,
    size: i64,
    read: unsafe extern "C" fn(*mut c_void, i64, *mut u8, i64) -> i64,
    expect: Option<unsafe extern "C" fn(*mut c_void, i64, i64)>,
    cancelled: unsafe extern "C" fn(*mut c_void) -> c_int,
}

/// `velox_frames_options`.
#[repr(C)]
struct Options {
    longest_side: i32,
    hardware: i32,
}

/// `velox_frames_picture`.
#[repr(C)]
struct Picture {
    time_ms: i64,
    width: i32,
    height: i32,
    stride: i32,
    bgra: *const u8,
}

#[derive(Clone, Copy)]
struct Api {
    open: unsafe extern "C" fn(*const Source, *const Options, *mut *mut c_void) -> c_int,
    duration_ms: unsafe extern "C" fn(*mut c_void) -> i64,
    keyframes: unsafe extern "C" fn(*mut c_void, *mut i64, usize) -> usize,
    grab: unsafe extern "C" fn(*mut c_void, i64, c_int, *mut Picture) -> c_int,
    close: unsafe extern "C" fn(*mut c_void),
}

impl Api {
    fn find(handle: *mut c_void) -> Result<Self, GrabError> {
        let symbol = |name: &CStr| {
            // SAFETY: `handle` is RTLD_DEFAULT or came from dlopen and is
            // never closed.
            let found = unsafe { libc::dlsym(handle, name.as_ptr()) };
            if found.is_null() {
                tracing::warn!(symbol = ?name, "no seek bar pictures: function missing");
                Err(GrabError::Unsupported)
            } else {
                Ok(found)
            }
        };
        // SAFETY: every symbol has the type velox_frames.h declares for it.
        unsafe {
            let version: unsafe extern "C" fn() -> u32 = function(symbol(c"velox_frames_version")?);
            let found = version();
            if found != VERSION {
                tracing::warn!(found, "no seek bar pictures: another version");
                return Err(GrabError::Unsupported);
            }
            Ok(Self {
                open: function(symbol(c"velox_frames_open")?),
                duration_ms: function(symbol(c"velox_frames_duration_ms")?),
                keyframes: function(symbol(c"velox_frames_keyframes")?),
                grab: function(symbol(c"velox_frames_grab")?),
                close: function(symbol(c"velox_frames_close")?),
            })
        }
    }
}

/// # Safety
/// `F` is the function pointer type of what is at `symbol`.
unsafe fn function<F: Copy>(symbol: *mut c_void) -> F {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: the sizes match, and the caller vouches for the type.
    unsafe { std::mem::transmute_copy(&symbol) }
}

fn dlopen(path: &CStr, flags: c_int) -> *mut c_void {
    // SAFETY: a valid C string; loading runs the library's initialisers, which
    // is what loading it means.
    unsafe { libc::dlopen(path.as_ptr() as *const c_char, flags) }
}

/// Where the functions are on this platform.
#[cfg(target_vendor = "apple")]
fn playback_library() -> Result<*mut c_void, GrabError> {
    Ok(libc::RTLD_DEFAULT)
}

/// The libmpv that is already loaded; this never loads one.
#[cfg(not(target_vendor = "apple"))]
fn playback_library() -> Result<*mut c_void, GrabError> {
    const RTLD_NOLOAD: c_int = 0x4;
    [c"libmpv.so", c"libmpv.so.2"]
        .into_iter()
        .map(|name| dlopen(name, libc::RTLD_NOW | RTLD_NOLOAD))
        .find(|handle| !handle.is_null())
        .ok_or(GrabError::Unsupported)
}

/// Makes [`CFrameGrabber`]s.
#[derive(Default)]
pub struct CFrameGrabberFactory {
    /// A library to load instead of the playback library.
    library: Option<PathBuf>,
}

impl CFrameGrabberFactory {
    /// Uses the functions of the playback library in this process.
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads the functions from the library file at `path`.
    pub fn from_library(path: &Path) -> Self {
        Self {
            library: Some(path.to_path_buf()),
        }
    }

    fn api(&self) -> Result<Api, GrabError> {
        let handle = match &self.library {
            None => playback_library()?,
            Some(path) => {
                let path = CString::new(path.as_os_str().as_bytes())
                    .map_err(|_| GrabError::Unsupported)?;
                let handle = dlopen(&path, libc::RTLD_NOW | libc::RTLD_LOCAL);
                if handle.is_null() {
                    return Err(GrabError::Unsupported);
                }
                handle
            }
        };
        Api::find(handle)
    }
}

impl GrabberFactory for CFrameGrabberFactory {
    fn create(&self) -> Result<Arc<dyn FrameGrabber>, GrabError> {
        Ok(Arc::new(CFrameGrabber {
            api: self.api()?,
            open: Mutex::new(None),
        }))
    }
}

/// A decoder of the playback library.
pub struct CFrameGrabber {
    api: Api,
    open: Mutex<Option<Open>>,
}

struct Open {
    frames: *mut c_void,
    input: Arc<PreviewInput>,
    /// What the library calls back into; it stays put until `close`.
    _source: Box<Source>,
}

// SAFETY: the library is called from one thread at a time, under the lock. The
// pointers are not tied to the thread that made them.
unsafe impl Send for Open {}

impl Open {
    fn error(&self, code: c_int) -> GrabError {
        if self.input.is_cancelled() {
            return GrabError::Cancelled;
        }
        match code {
            CANCELLED => GrabError::Cancelled,
            READ_FAILED => GrabError::Read,
            UNSUPPORTED => GrabError::Unsupported,
            NO_PICTURE => GrabError::Failed("no picture".into()),
            other => GrabError::Failed(format!("decoder error {other}")),
        }
    }
}

impl CFrameGrabber {
    fn keyframes(&self, frames: *mut c_void) -> Vec<u64> {
        let mut times = vec![0i64; KEYFRAMES];
        // SAFETY: `frames` is open and `times` has the capacity given.
        let mut total = unsafe { (self.api.keyframes)(frames, times.as_mut_ptr(), times.len()) };
        if total > times.len() {
            times.resize(total.min(MAX_KEYFRAMES), 0);
            // SAFETY: as above.
            total = unsafe { (self.api.keyframes)(frames, times.as_mut_ptr(), times.len()) };
        }
        times.truncate(total);
        times
            .into_iter()
            .filter_map(|time| u64::try_from(time).ok())
            .collect()
    }
}

impl FrameGrabber for CFrameGrabber {
    fn open(
        &self,
        input: Arc<PreviewInput>,
        options: GrabOptions,
    ) -> Result<GrabberInfo, GrabError> {
        self.close();
        let source = Box::new(Source {
            // Kept alive by `Open::input`.
            opaque: Arc::as_ptr(&input).cast_mut().cast(),
            size: i64::try_from(input.len()).unwrap_or(-1),
            read,
            expect: Some(expect),
            cancelled,
        });
        let options = Options {
            longest_side: i32::try_from(options.longest_side).unwrap_or(i32::MAX),
            hardware: i32::from(options.hardware),
        };
        let mut open = Open {
            frames: ptr::null_mut(),
            input,
            _source: source,
        };
        // SAFETY: the source and what it points to live in `open` until after
        // `close`; `out` is a valid place for the handle.
        let code = unsafe { (self.api.open)(&*open._source, &options, &mut open.frames) };
        if code != 0 {
            // Without pictures there is nothing to retry at open.
            return Err(match open.error(code) {
                GrabError::Failed(_) if code == NO_PICTURE => GrabError::Unsupported,
                error => error,
            });
        }
        if open.frames.is_null() {
            return Err(GrabError::Failed("decoder gave no handle".into()));
        }
        // SAFETY: opened just above.
        let duration = unsafe { (self.api.duration_ms)(open.frames) };
        let info = GrabberInfo {
            duration_ms: u64::try_from(duration).ok(),
            keyframes_ms: self.keyframes(open.frames),
        };
        *lock(&self.open) = Some(open);
        Ok(info)
    }

    fn grab(&self, request: GrabRequest) -> Result<GrabbedFrame, GrabError> {
        let guard = lock(&self.open);
        let open = guard
            .as_ref()
            .ok_or_else(|| GrabError::Failed("decoder is not open".into()))?;
        let mut picture = Picture {
            time_ms: 0,
            width: 0,
            height: 0,
            stride: 0,
            bgra: ptr::null(),
        };
        let ms = i64::try_from(request.ms()).unwrap_or(i64::MAX);
        let exact = c_int::from(matches!(request, GrabRequest::Exact { .. }));
        // SAFETY: the handle is open and `picture` is a valid place to write.
        let code = unsafe { (self.api.grab)(open.frames, ms, exact, &mut picture) };
        if code != 0 {
            return Err(open.error(code));
        }
        let Picture {
            time_ms,
            width,
            height,
            stride,
            bgra,
        } = picture;
        if bgra.is_null()
            || !(1..=MAX_SIDE).contains(&width)
            || !(1..=MAX_SIDE).contains(&height)
            || !(width * 4..=MAX_SIDE * 8).contains(&stride)
        {
            return Err(GrabError::Failed("decoder gave a broken picture".into()));
        }
        let (row, stride, rows) = (width as usize * 4, stride as usize, height as usize);
        let mut pixels = Vec::with_capacity(row * rows);
        for y in 0..rows {
            // SAFETY: the library keeps `height` rows of `stride` bytes until
            // the next call; only the pixels of each row are read.
            let line = unsafe { std::slice::from_raw_parts(bgra.add(y * stride), row) };
            pixels.extend_from_slice(line);
        }
        Ok(GrabbedFrame {
            time_ms: u64::try_from(time_ms).unwrap_or(0),
            width: width as u32,
            height: height as u32,
            bgra: pixels,
        })
    }

    fn close(&self) {
        if let Some(open) = lock(&self.open).take() {
            // SAFETY: opened by `open`, closed once.
            unsafe { (self.api.close)(open.frames) };
        }
    }
}

impl Drop for CFrameGrabber {
    fn drop(&mut self) {
        self.close();
    }
}

/// # Safety
/// `opaque` is the input of an [`Open`] that is alive.
unsafe fn input<'a>(opaque: *mut c_void) -> Option<&'a PreviewInput> {
    // SAFETY: see above.
    unsafe { opaque.cast::<PreviewInput>().as_ref() }
}

// A panic must not unwind into C.

unsafe extern "C" fn read(opaque: *mut c_void, offset: i64, buffer: *mut u8, length: i64) -> i64 {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the library hands back the `opaque` it was given.
        let input = unsafe { input(opaque) }?;
        let offset = u64::try_from(offset).ok()?;
        let length = usize::try_from(length).ok()?;
        if buffer.is_null() {
            return None;
        }
        let data = input.read(offset, length).ok()?;
        // SAFETY: `buffer` holds `length` bytes and no more are returned.
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len()) };
        i64::try_from(data.len()).ok()
    }))
    .ok()
    .flatten()
    .unwrap_or(-1)
}

unsafe extern "C" fn expect(opaque: *mut c_void, offset: i64, length: i64) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the library hands back the `opaque` it was given.
        let input = unsafe { input(opaque) };
        if let (Some(input), Ok(offset), Ok(length)) =
            (input, u64::try_from(offset), u64::try_from(length))
        {
            input.expect(offset, length);
        }
    }));
}

unsafe extern "C" fn cancelled(opaque: *mut c_void) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the library hands back the `opaque` it was given.
        c_int::from(unsafe { input(opaque) }.is_none_or(PreviewInput::is_cancelled))
    }))
    .unwrap_or(1)
}
