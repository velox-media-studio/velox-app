//! Direct C-ABI bridge to `libmpv` from Rust.
//!
//! Replaces platform-duplicated Swift/Kotlin(JNA) `FfiMpvBridge` wrappers so
//! handle lifetime, lock ordering, `mpv_node` parsing, and the `mpv_wait_event`
//! thread live in a single tested Rust implementation.
//!
//! Locking rules (strictly enforced):
//! - `handle_lock` protects only the lifetime of the `mpv` pointer (`active_calls`
//!   and `destroying`). It is never held across an `mpv_*` C call.
//! - `event_lock` protects the event thread handle and stop flag.
//! - `join_lock` is held while the event thread is joined, so that no second
//!   caller destroys the handle while that thread is still inside mpv.
//! - **Lock order**: never acquire `handle_lock` while holding `event_lock`.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::{self, JoinHandle, ThreadId};

use crate::bridge::{EndFileReason, MpvBridge, PlayerEvent, PropertyFormat, PropertyValue};

const MPV_ERROR_NOMEM: c_int = -2;
const MPV_ERROR_UNINITIALIZED: c_int = -3;
const MPV_ERROR_INVALID_PARAMETER: c_int = -4;
const MPV_ERROR_PROPERTY_NOT_FOUND: c_int = -8;
const MPV_ERROR_PROPERTY_UNAVAILABLE: c_int = -10;

const MPV_EVENT_NONE: c_int = 0;
const MPV_EVENT_SHUTDOWN: c_int = 1;
const MPV_EVENT_LOG_MESSAGE: c_int = 2;
const MPV_EVENT_START_FILE: c_int = 6;
const MPV_EVENT_END_FILE: c_int = 7;
const MPV_EVENT_FILE_LOADED: c_int = 8;
const MPV_EVENT_SEEK: c_int = 20;
const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;

const MPV_FORMAT_NONE: c_int = 0;
const MPV_FORMAT_STRING: c_int = 1;
const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_INT64: c_int = 4;
const MPV_FORMAT_DOUBLE: c_int = 5;
const MPV_FORMAT_NODE_ARRAY: c_int = 7;
const MPV_FORMAT_NODE_MAP: c_int = 8;
const MPV_FORMAT_BYTE_ARRAY: c_int = 9;

#[repr(C)]
struct MpvEvent {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct MpvEventStartFile {
    playlist_entry_id: i64,
}

#[repr(C)]
struct MpvEventEndFile {
    reason: c_int,
    error: c_int,
    playlist_entry_id: i64,
    playlist_insert_id: i64,
    playlist_insert_num_entries: c_int,
}

#[repr(C)]
struct MpvEventLogMessage {
    prefix: *const c_char,
    level: *const c_char,
    text: *const c_char,
    log_level: c_int,
}

#[repr(C)]
struct MpvByteArray {
    data: *mut c_void,
    size: usize,
}

#[repr(C)]
struct MpvNodeList {
    num: c_int,
    values: *mut MpvNode,
    keys: *mut *mut c_char,
}

#[repr(C)]
union MpvNodeUnion {
    string: *mut c_char,
    flag: c_int,
    int64: i64,
    double_: f64,
    list: *mut MpvNodeList,
    ba: *mut MpvByteArray,
}

#[repr(C)]
struct MpvNode {
    u: MpvNodeUnion,
    format: c_int,
}

impl Default for MpvNode {
    fn default() -> Self {
        Self {
            u: MpvNodeUnion { int64: 0 },
            format: MPV_FORMAT_NONE,
        }
    }
}

/// Raw RGBA window frame returned by [`MpvCBridge::screenshot_raw_window`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawScreenshot {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub data: Vec<u8>,
}

/// Receives decoded `libmpv` events directly on the event pump thread.
pub trait MpvEventSink: Send + Sync {
    fn on_event(&self, event: PlayerEvent);
    fn on_property_changed(&self, name: &str, value: PropertyValue);
}

#[derive(Clone, Copy)]
struct MpvSymbols {
    mpv_create: unsafe extern "C" fn() -> *mut c_void,
    mpv_initialize: unsafe extern "C" fn(*mut c_void) -> c_int,
    mpv_destroy: unsafe extern "C" fn(*mut c_void),
    mpv_terminate_destroy: unsafe extern "C" fn(*mut c_void),
    mpv_wakeup: unsafe extern "C" fn(*mut c_void),
    mpv_set_option: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_option_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    mpv_set_property: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_set_property_string:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    mpv_get_property: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_command: unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int,
    mpv_command_ret: unsafe extern "C" fn(*mut c_void, *const *const c_char, *mut MpvNode) -> c_int,
    mpv_command_node: unsafe extern "C" fn(*mut c_void, *mut MpvNode, *mut MpvNode) -> c_int,
    mpv_observe_property: unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int,
    mpv_wait_event: unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent,
    mpv_free: unsafe extern "C" fn(*mut c_void),
    mpv_free_node_contents: unsafe extern "C" fn(*mut MpvNode),
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    mpv_request_log_messages: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
}

/// # Safety
/// `symbol` must point to a C function whose signature matches `F`.
unsafe fn transmute_fn<F: Copy>(symbol: *mut c_void) -> F {
    debug_assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<*mut c_void>());
    std::mem::transmute_copy(&symbol)
}

#[cfg(windows)]
mod win_dl {
    use std::ffi::{c_char, c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    }

    fn to_wide_nul(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(super) fn get_module(name: &str) -> *mut c_void {
        let wide = to_wide_nul(OsStr::new(name));
        // SAFETY: NUL-terminated UTF-16 string.
        unsafe { GetModuleHandleW(wide.as_ptr()) }
    }

    pub(super) fn load_library(path: &OsStr) -> *mut c_void {
        let wide = to_wide_nul(path);
        // SAFETY: NUL-terminated UTF-16 string; module stays loaded for process lifetime.
        unsafe { LoadLibraryW(wide.as_ptr()) }
    }

    pub(super) unsafe fn get_proc(module: *mut c_void, name: *const c_char) -> *mut c_void {
        GetProcAddress(module, name)
    }
}

impl MpvSymbols {
    fn resolve(handle: *mut c_void) -> Result<Self, String> {
        let lookup = |name: &CStr| -> *mut c_void {
            #[cfg(unix)]
            {
                // SAFETY: `handle` is RTLD_DEFAULT or came from dlopen and stays open.
                unsafe { libc::dlsym(handle, name.as_ptr()) }
            }
            #[cfg(windows)]
            {
                // SAFETY: `handle` is a loaded HMODULE kept open for process lifetime.
                unsafe { win_dl::get_proc(handle, name.as_ptr()) }
            }
        };
        let req = |name: &CStr| -> Result<*mut c_void, String> {
            let ptr = lookup(name);
            if ptr.is_null() {
                Err(format!("libmpv symbol missing: {}", name.to_string_lossy()))
            } else {
                Ok(ptr)
            }
        };
        let opt = |name: &CStr| -> Option<*mut c_void> {
            let ptr = lookup(name);
            (!ptr.is_null()).then_some(ptr)
        };
        // SAFETY: symbol names match libmpv/client.h C ABI signatures.
        unsafe {
            Ok(Self {
                mpv_create: transmute_fn(req(c"mpv_create")?),
                mpv_initialize: transmute_fn(req(c"mpv_initialize")?),
                mpv_destroy: transmute_fn(req(c"mpv_destroy")?),
                mpv_terminate_destroy: transmute_fn(req(c"mpv_terminate_destroy")?),
                mpv_wakeup: transmute_fn(req(c"mpv_wakeup")?),
                mpv_set_option: transmute_fn(req(c"mpv_set_option")?),
                mpv_set_option_string: transmute_fn(req(c"mpv_set_option_string")?),
                mpv_set_property: transmute_fn(req(c"mpv_set_property")?),
                mpv_set_property_string: transmute_fn(req(c"mpv_set_property_string")?),
                mpv_get_property: transmute_fn(req(c"mpv_get_property")?),
                mpv_command: transmute_fn(req(c"mpv_command")?),
                mpv_command_ret: transmute_fn(req(c"mpv_command_ret")?),
                mpv_command_node: transmute_fn(req(c"mpv_command_node")?),
                mpv_observe_property: transmute_fn(req(c"mpv_observe_property")?),
                mpv_wait_event: transmute_fn(req(c"mpv_wait_event")?),
                mpv_free: transmute_fn(req(c"mpv_free")?),
                mpv_free_node_contents: transmute_fn(req(c"mpv_free_node_contents")?),
                mpv_error_string: transmute_fn(req(c"mpv_error_string")?),
                mpv_request_log_messages: opt(c"mpv_request_log_messages")
                    .map(|ptr| transmute_fn(ptr)),
            })
        }
    }

    fn resolve_default() -> Result<Self, String> {
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            Self::resolve(libc::RTLD_DEFAULT)
        }
        #[cfg(all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "tvos"))
        ))]
        {
            let candidates = [c"libmpv.so", c"libmpv.so.2", c"libmpv.so.1"];
            for name in candidates {
                // SAFETY: valid NUL-terminated library name.
                let loaded =
                    unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) };
                if !loaded.is_null() {
                    if let Ok(syms) = Self::resolve(loaded) {
                        return Ok(syms);
                    }
                }
            }
            for name in candidates {
                // SAFETY: valid NUL-terminated library name; kept loaded for process lifetime.
                let loaded =
                    unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                if !loaded.is_null() {
                    if let Ok(syms) = Self::resolve(loaded) {
                        return Ok(syms);
                    }
                }
            }
            Self::resolve(libc::RTLD_DEFAULT)
        }
        #[cfg(windows)]
        {
            let candidates = ["libmpv-2.dll", "mpv-2.dll", "libmpv.dll", "mpv.dll"];
            for name in candidates {
                let loaded = win_dl::get_module(name);
                if !loaded.is_null() {
                    if let Ok(syms) = Self::resolve(loaded) {
                        return Ok(syms);
                    }
                }
            }
            for name in candidates {
                let loaded = win_dl::load_library(std::ffi::OsStr::new(name));
                if !loaded.is_null() {
                    if let Ok(syms) = Self::resolve(loaded) {
                        return Ok(syms);
                    }
                }
            }
            Err("failed to load libmpv-2.dll / mpv-2.dll".to_string())
        }
    }

    fn resolve_from_path(path: &Path) -> Result<Self, String> {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let c_path = CString::new(path.as_os_str().as_bytes())
                .map_err(|_| "library path contains interior NUL".to_string())?;
            // SAFETY: valid NUL-terminated path; kept open for process lifetime.
            let handle =
                unsafe { libc::dlopen(c_path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return Err(format!("failed to dlopen {}", path.display()));
            }
            Self::resolve(handle)
        }
        #[cfg(windows)]
        {
            let handle = win_dl::load_library(path.as_os_str());
            if handle.is_null() {
                return Err(format!("failed to LoadLibraryW {}", path.display()));
            }
            Self::resolve(handle)
        }
    }
}

struct HandleState {
    ptr: *mut c_void,
    active_calls: usize,
    destroying: bool,
}

// SAFETY: libmpv handle pointers are thread-safe by mpv's client API contract.
unsafe impl Send for HandleState {}

#[derive(Default)]
struct EventState {
    thread: Option<JoinHandle<()>>,
    thread_id: Option<ThreadId>,
    stop_requested: bool,
}

/// Thread-safe Rust bridge directly calling `libmpv`'s C API.
pub struct MpvCBridge {
    syms: MpvSymbols,
    handle_lock: Mutex<HandleState>,
    handle_cond: Condvar,
    event_lock: Mutex<EventState>,
    join_lock: Mutex<()>,
    debug_logs: bool,
}

// SAFETY: all state is synchronized by mutexes/condvars and libmpv calls are thread-safe.
unsafe impl Send for MpvCBridge {}
unsafe impl Sync for MpvCBridge {}

impl MpvCBridge {
    /// Creates a new `libmpv` handle using runtime symbol lookup (`RTLD_DEFAULT` on
    /// Apple platforms, `libmpv.so` on Android/Linux).
    ///
    /// When `initial_wid` is `Some(wid)` with `wid != 0`, sets the `wid` option
    /// before initialization (for example, a `CAMetalLayer` pointer on Apple).
    pub fn open_default(initial_wid: Option<i64>, debug_logs: bool) -> Result<Arc<Self>, String> {
        let syms = MpvSymbols::resolve_default()?;
        Self::create_with_symbols(syms, initial_wid, debug_logs)
    }

    /// Creates a new `libmpv` handle from an explicit shared-library path.
    pub fn open_path(
        library_path: &Path,
        initial_wid: Option<i64>,
        debug_logs: bool,
    ) -> Result<Arc<Self>, String> {
        let syms = MpvSymbols::resolve_from_path(library_path)?;
        Self::create_with_symbols(syms, initial_wid, debug_logs)
    }

    fn create_with_symbols(
        syms: MpvSymbols,
        initial_wid: Option<i64>,
        debug_logs: bool,
    ) -> Result<Arc<Self>, String> {
        // SAFETY: mpv_create takes no arguments and returns a new handle or NULL.
        let handle = unsafe { (syms.mpv_create)() };
        if handle.is_null() {
            return Err(error_text(syms, MPV_ERROR_NOMEM));
        }
        if let Some(mut wid) = initial_wid.filter(|&w| w != 0) {
            let rc = unsafe {
                (syms.mpv_set_option)(
                    handle,
                    c"wid".as_ptr(),
                    MPV_FORMAT_INT64,
                    (&mut wid as *mut i64).cast(),
                )
            };
            if rc < 0 {
                unsafe { (syms.mpv_destroy)(handle) };
                return Err(error_text(syms, rc));
            }
        }
        Ok(Arc::new(Self {
            syms,
            handle_lock: Mutex::new(HandleState {
                ptr: handle,
                active_calls: 0,
                destroying: false,
            }),
            handle_cond: Condvar::new(),
            event_lock: Mutex::new(EventState::default()),
            join_lock: Mutex::new(()),
            debug_logs,
        }))
    }

    /// Attaches a native window/surface handle (`wid`) at runtime and optionally
    /// switches `vo` and `force-window` (used on Android `Surface` attach).
    pub fn attach_window(
        &self,
        wid: i64,
        vo: Option<&str>,
        force_window: bool,
    ) -> Result<(), String> {
        self.with_handle(|handle| {
            let mut wid_val = wid;
            let rc = unsafe {
                (self.syms.mpv_set_property)(
                    handle,
                    c"wid".as_ptr(),
                    MPV_FORMAT_INT64,
                    (&mut wid_val as *mut i64).cast(),
                )
            };
            if rc < 0 {
                return Err(self.error_string(rc));
            }
            if let Some(vo_name) = vo {
                let c_vo = CString::new(vo_name).map_err(|_| "interior NUL in vo".to_string())?;
                let rc = unsafe {
                    (self.syms.mpv_set_property_string)(handle, c"vo".as_ptr(), c_vo.as_ptr())
                };
                if rc < 0 {
                    return Err(self.error_string(rc));
                }
            }
            if force_window {
                let rc = unsafe {
                    (self.syms.mpv_set_property_string)(
                        handle,
                        c"force-window".as_ptr(),
                        c"yes".as_ptr(),
                    )
                };
                if rc < 0 {
                    return Err(self.error_string(rc));
                }
            }
            Ok(())
        })
    }

    /// Detaches the native surface cleanly (`vo = null`, `wid = 0`).
    pub fn detach_window(&self) -> Result<(), String> {
        self.with_handle(|handle| {
            let rc_vo = unsafe {
                (self.syms.mpv_set_property_string)(handle, c"vo".as_ptr(), c"null".as_ptr())
            };
            let mut zero: i64 = 0;
            let rc_wid = unsafe {
                (self.syms.mpv_set_property)(
                    handle,
                    c"wid".as_ptr(),
                    MPV_FORMAT_INT64,
                    (&mut zero as *mut i64).cast(),
                )
            };
            if rc_vo < 0 {
                return Err(self.error_string(rc_vo));
            }
            if rc_wid < 0 {
                return Err(self.error_string(rc_wid));
            }
            Ok(())
        })
    }

    /// Best-effort `mpv_set_option_string` for version-gated options (such as
    /// `target-colorspace-hint-mode=target` on mpv 0.40+). Returns `true` if
    /// accepted by the loaded `libmpv`.
    pub fn try_set_option(&self, name: &str, value: &str) -> bool {
        let Ok(c_name) = CString::new(name) else {
            return false;
        };
        let Ok(c_value) = CString::new(value) else {
            return false;
        };
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_option_string)(handle, c_name.as_ptr(), c_value.as_ptr())
            };
            if rc >= 0 {
                Ok(())
            } else {
                Err(self.error_string(rc))
            }
        })
        .is_ok()
    }

    /// Reads mpv's `display-swapchain` (`IDXGISwapChain*` on Windows
    /// `--d3d11-output-mode=composition`, mpv 0.41+) as an opaque pointer int64.
    pub fn display_swapchain(&self) -> Result<i64, String> {
        self.get_int64_property(c"display-swapchain")
    }

    /// Updates `d3d11-composition-size` in physical pixels for Windows
    /// DirectComposition (`SwapChainPanel`) HDR output.
    pub fn set_d3d11_composition_size(&self, width_px: u32, height_px: u32) -> Result<(), String> {
        let w = width_px.max(1);
        let h = height_px.max(1);
        let value = format!("{w}x{h}");
        let c_value = CString::new(value).map_err(|_| "invalid size string".to_string())?;
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_property_string)(
                    handle,
                    c"d3d11-composition-size".as_ptr(),
                    c_value.as_ptr(),
                )
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    /// Reads `(wl_display, wl_surface)` pointers exposed by a Wayland
    /// subsurface-patched `libmpv` (`wayland-display`, `wayland-surface`).
    pub fn wayland_handles(&self) -> Result<(i64, i64), String> {
        let display = self.get_int64_property(c"wayland-display")?;
        let surface = self.get_int64_property(c"wayland-surface")?;
        Ok((display, surface))
    }

    fn get_int64_property(&self, name: &CStr) -> Result<i64, String> {
        self.with_handle(|handle| {
            let mut value: i64 = 0;
            let rc = unsafe {
                (self.syms.mpv_get_property)(
                    handle,
                    name.as_ptr(),
                    MPV_FORMAT_INT64,
                    (&mut value as *mut i64).cast(),
                )
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(value)
            }
        })
    }

    /// Captures the last presented window frame via `screenshot-raw window rgba`.
    pub fn screenshot_raw_window(&self) -> Result<RawScreenshot, String> {
        self.with_handle(|handle| {
            let args = [c"screenshot-raw", c"window", c"rgba"];
            let mut nodes = [
                MpvNode {
                    u: MpvNodeUnion {
                        string: args[0].as_ptr().cast_mut(),
                    },
                    format: MPV_FORMAT_STRING,
                },
                MpvNode {
                    u: MpvNodeUnion {
                        string: args[1].as_ptr().cast_mut(),
                    },
                    format: MPV_FORMAT_STRING,
                },
                MpvNode {
                    u: MpvNodeUnion {
                        string: args[2].as_ptr().cast_mut(),
                    },
                    format: MPV_FORMAT_STRING,
                },
            ];
            let mut list = MpvNodeList {
                num: nodes.len() as c_int,
                values: nodes.as_mut_ptr(),
                keys: std::ptr::null_mut(),
            };
            let mut command = MpvNode {
                u: MpvNodeUnion {
                    list: &mut list as *mut MpvNodeList,
                },
                format: MPV_FORMAT_NODE_ARRAY,
            };
            let mut reply = MpvNode::default();
            let rc = unsafe { (self.syms.mpv_command_node)(handle, &mut command, &mut reply) };
            if rc < 0 {
                unsafe { (self.syms.mpv_free_node_contents)(&mut reply) };
                return Err(self.error_string(rc));
            }
            let parsed = parse_screenshot_node(&reply);
            unsafe { (self.syms.mpv_free_node_contents)(&mut reply) };
            parsed.ok_or_else(|| self.error_string(MPV_ERROR_INVALID_PARAMETER))
        })
    }

    /// Starts the dedicated `mpv_wait_event` thread forwarding events directly to `sink`.
    pub fn start_event_loop<S: MpvEventSink + 'static>(self: &Arc<Self>, sink: Weak<S>) {
        let mut ev = self
            .event_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if ev.thread.is_some() {
            return;
        }
        ev.stop_requested = false;
        let bridge = Arc::clone(self);
        let builder = thread::Builder::new().name("velox-mpv-events".into());
        match builder.spawn(move || {
            raise_thread_priority();
            let my_id = thread::current().id();
            {
                let mut ev = bridge
                    .event_lock
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                ev.thread_id = Some(my_id);
            }
            bridge.run_event_loop(sink);
        }) {
            Ok(join) => {
                ev.thread = Some(join);
            }
            Err(err) => {
                tracing::error!(%err, "failed to spawn velox-mpv-events thread");
            }
        }
    }

    /// Signals the event loop to exit via `mpv_wakeup` and joins it unless
    /// called from the event thread itself. Every other caller returns only
    /// once the thread has been joined.
    pub fn stop_event_loop(&self) {
        let is_self = {
            let mut ev = self
                .event_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            ev.stop_requested = true;
            ev.thread_id == Some(thread::current().id())
        };
        // Lock order: event_lock is released before taking handle_lock. The
        // call is counted, so the handle stays alive during the wakeup. It
        // fails only when the handle is already gone.
        let _ = self.with_handle(|handle| {
            unsafe { (self.syms.mpv_wakeup)(handle) };
            Ok(())
        });
        if is_self {
            return;
        }
        let _joining = self
            .join_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let join_handle = self
            .event_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .thread
            .take();
        if let Some(handle) = join_handle {
            let _ = handle.join();
        }
    }

    /// Stops the event thread, waits for in-flight calls, and destroys the mpv handle.
    /// Idempotent and safe to call from any non-main thread.
    pub fn terminate(&self) {
        self.stop_event_loop();
        self.destroy_handle();
    }

    fn destroy_handle(&self) {
        let ptr = {
            let mut state = self
                .handle_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.destroying {
                return;
            }
            state.destroying = true;
            while state.active_calls > 0 {
                state = self
                    .handle_cond
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            let ptr = state.ptr;
            state.ptr = std::ptr::null_mut();
            self.handle_cond.notify_all();
            ptr
        };
        if !ptr.is_null() {
            unsafe { (self.syms.mpv_terminate_destroy)(ptr) };
        }
    }

    fn current_handle_ptr(&self) -> Option<*mut c_void> {
        let state = self
            .handle_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (!state.ptr.is_null()).then_some(state.ptr)
    }

    fn with_handle<T>(
        &self,
        body: impl FnOnce(*mut c_void) -> Result<T, String>,
    ) -> Result<T, String> {
        let ptr = {
            let mut state = self
                .handle_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            while state.destroying && !state.ptr.is_null() {
                state = self
                    .handle_cond
                    .wait(state)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            if state.destroying || state.ptr.is_null() {
                return Err(self.error_string(MPV_ERROR_UNINITIALIZED));
            }
            state.active_calls += 1;
            state.ptr
        };
        struct ActiveGuard<'a>(&'a MpvCBridge);
        impl Drop for ActiveGuard<'_> {
            fn drop(&mut self) {
                let mut state = self
                    .0
                    .handle_lock
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.active_calls = state.active_calls.saturating_sub(1);
                if state.active_calls == 0 {
                    self.0.handle_cond.notify_all();
                }
            }
        }
        let _guard = ActiveGuard(self);
        body(ptr)
    }

    fn should_stop(&self) -> bool {
        self.event_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop_requested
    }

    fn run_event_loop<S: MpvEventSink>(&self, sink: Weak<S>) {
        let Some(handle) = self.current_handle_ptr() else {
            return;
        };
        loop {
            if self.should_stop() {
                break;
            }
            // SAFETY: event thread is joined before `mpv_terminate_destroy` runs.
            let event_ptr = unsafe { (self.syms.mpv_wait_event)(handle, -1.0) };
            if event_ptr.is_null() {
                continue;
            }
            if self.should_stop() {
                break;
            }
            let event = unsafe { &*event_ptr };
            let Some(target) = sink.upgrade() else {
                break;
            };
            match event.event_id {
                MPV_EVENT_NONE => continue,
                MPV_EVENT_SHUTDOWN => {
                    target.on_event(PlayerEvent::Shutdown);
                    break;
                }
                MPV_EVENT_LOG_MESSAGE => {
                    if !event.data.is_null() {
                        let msg = unsafe { &*(event.data as *const MpvEventLogMessage) };
                        let prefix = cstr_lossy(msg.prefix);
                        let level = cstr_lossy(msg.level);
                        let text = cstr_lossy(msg.text);
                        tracing::debug!(prefix, level, message = text.trim(), "libmpv");
                        crate::mpv_log::forward(&level, &prefix, &text);
                    }
                }
                MPV_EVENT_START_FILE => {
                    let entry_id = if event.data.is_null() {
                        0
                    } else {
                        unsafe { (*(event.data as *const MpvEventStartFile)).playlist_entry_id }
                    };
                    target.on_event(PlayerEvent::StartFile { entry_id });
                }
                MPV_EVENT_FILE_LOADED => {
                    target.on_event(PlayerEvent::FileLoaded);
                }
                MPV_EVENT_SEEK => {
                    target.on_event(PlayerEvent::Seek);
                }
                MPV_EVENT_PLAYBACK_RESTART => {
                    target.on_event(PlayerEvent::PlaybackRestart);
                }
                MPV_EVENT_END_FILE => {
                    if !event.data.is_null() {
                        let end = unsafe { &*(event.data as *const MpvEventEndFile) };
                        let reason = match end.reason {
                            0 => EndFileReason::Eof,
                            2 => EndFileReason::Stop,
                            3 => EndFileReason::Quit,
                            4 => EndFileReason::Error,
                            5 => EndFileReason::Redirect,
                            _ => EndFileReason::Unknown,
                        };
                        target.on_event(PlayerEvent::EndFile {
                            entry_id: end.playlist_entry_id,
                            reason,
                            error_code: i64::from(end.error),
                        });
                    }
                }
                MPV_EVENT_PROPERTY_CHANGE => {
                    if event.data.is_null() {
                        continue;
                    }
                    let prop = unsafe { &*(event.data as *const MpvEventProperty) };
                    if prop.name.is_null() {
                        continue;
                    }
                    let name = unsafe { CStr::from_ptr(prop.name) }
                        .to_string_lossy()
                        .into_owned();
                    let value = decode_property_value(prop.format, prop.data);
                    target.on_property_changed(&name, value);
                }
                _ => {}
            }
        }
    }

    fn error_string(&self, code: c_int) -> String {
        error_text(self.syms, code)
    }
}

impl Drop for MpvCBridge {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl MpvBridge for MpvCBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in option name".to_string())?;
        let c_value =
            CString::new(value).map_err(|_| "interior NUL in option value".to_string())?;
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_option_string)(handle, c_name.as_ptr(), c_value.as_ptr())
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name".to_string())?;
        let c_value =
            CString::new(value).map_err(|_| "interior NUL in property value".to_string())?;
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_property_string)(handle, c_name.as_ptr(), c_value.as_ptr())
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name".to_string())?;
        let mut flag: c_int = if value { 1 } else { 0 };
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_property)(
                    handle,
                    c_name.as_ptr(),
                    MPV_FORMAT_FLAG,
                    (&mut flag as *mut c_int).cast(),
                )
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name".to_string())?;
        let mut number = value;
        self.with_handle(|handle| {
            let rc = unsafe {
                (self.syms.mpv_set_property)(
                    handle,
                    c_name.as_ptr(),
                    MPV_FORMAT_DOUBLE,
                    (&mut number as *mut f64).cast(),
                )
            };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn command(&self, args: &[String]) -> Result<(), String> {
        let (_strings, pointers) = to_c_args(args)?;
        self.with_handle(|handle| {
            let rc = unsafe { (self.syms.mpv_command)(handle, pointers.as_ptr()) };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn initialize(&self) -> Result<(), String> {
        self.with_handle(|handle| {
            let rc = unsafe { (self.syms.mpv_initialize)(handle) };
            if rc < 0 {
                return Err(self.error_string(rc));
            }
            crate::mpv_log::set_enabled(self.debug_logs);
            if self.debug_logs {
                if let Some(req_logs) = self.syms.mpv_request_log_messages {
                    let _ = unsafe { req_logs(handle, c"warn".as_ptr()) };
                }
            }
            Ok(())
        })
    }

    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name".to_string())?;
        let mpv_fmt = match format {
            PropertyFormat::Flag => MPV_FORMAT_FLAG,
            PropertyFormat::Int64 => MPV_FORMAT_INT64,
            PropertyFormat::Double => MPV_FORMAT_DOUBLE,
            PropertyFormat::String => MPV_FORMAT_STRING,
        };
        self.with_handle(|handle| {
            let rc =
                unsafe { (self.syms.mpv_observe_property)(handle, 0, c_name.as_ptr(), mpv_fmt) };
            if rc < 0 {
                Err(self.error_string(rc))
            } else {
                Ok(())
            }
        })
    }

    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        let (_strings, pointers) = to_c_args(args)?;
        self.with_handle(|handle| {
            let mut reply = MpvNode::default();
            let rc = unsafe { (self.syms.mpv_command_ret)(handle, pointers.as_ptr(), &mut reply) };
            if rc < 0 {
                unsafe { (self.syms.mpv_free_node_contents)(&mut reply) };
                return Err(self.error_string(rc));
            }
            let entry_id = extract_map_int64(&reply, "playlist_entry_id");
            unsafe { (self.syms.mpv_free_node_contents)(&mut reply) };
            entry_id.ok_or_else(|| self.error_string(MPV_ERROR_INVALID_PARAMETER))
        })
    }

    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name".to_string())?;
        self.with_handle(|handle| {
            let mut ptr: *mut c_char = std::ptr::null_mut();
            let rc = unsafe {
                (self.syms.mpv_get_property)(
                    handle,
                    c_name.as_ptr(),
                    MPV_FORMAT_STRING,
                    (&mut ptr as *mut *mut c_char).cast(),
                )
            };
            if rc < 0 {
                if rc == MPV_ERROR_PROPERTY_UNAVAILABLE || rc == MPV_ERROR_PROPERTY_NOT_FOUND {
                    return Ok(None);
                }
                return Err(self.error_string(rc));
            }
            if ptr.is_null() {
                return Ok(None);
            }
            let value = unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned();
            unsafe { (self.syms.mpv_free)(ptr.cast()) };
            Ok(Some(value))
        })
    }
}

/// The events drive what is on screen, so on Apple platforms their thread runs
/// at the priority of work the user is waiting for.
fn raise_thread_priority() {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    // SAFETY: changes only the calling thread; a refusal leaves it as it was.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0);
    }
}

fn error_text(syms: MpvSymbols, code: c_int) -> String {
    let ptr = unsafe { (syms.mpv_error_string)(code) };
    if ptr.is_null() {
        format!("mpv error {code}")
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn cstr_lossy(ptr: *const c_char) -> String {
    if ptr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }
}

fn to_c_args(args: &[String]) -> Result<(Vec<CString>, Vec<*const c_char>), String> {
    let mut strings = Vec::with_capacity(args.len());
    for arg in args {
        strings.push(
            CString::new(arg.as_str())
                .map_err(|_| "interior NUL in command argument".to_string())?,
        );
    }
    let mut pointers: Vec<*const c_char> = strings.iter().map(|s| s.as_ptr()).collect();
    pointers.push(std::ptr::null());
    Ok((strings, pointers))
}

fn decode_property_value(format: c_int, data: *mut c_void) -> PropertyValue {
    if data.is_null() {
        return PropertyValue::Unavailable;
    }
    match format {
        MPV_FORMAT_NONE => PropertyValue::Unavailable,
        MPV_FORMAT_FLAG => {
            let flag = unsafe { *(data as *const c_int) };
            PropertyValue::Flag(flag != 0)
        }
        MPV_FORMAT_INT64 => {
            let value = unsafe { *(data as *const i64) };
            PropertyValue::Int64(value)
        }
        MPV_FORMAT_DOUBLE => {
            let value = unsafe { *(data as *const f64) };
            PropertyValue::Double(value)
        }
        MPV_FORMAT_STRING => {
            let ptr = unsafe { *(data as *const *const c_char) };
            if ptr.is_null() {
                PropertyValue::Unavailable
            } else {
                PropertyValue::Text(
                    unsafe { CStr::from_ptr(ptr) }
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        }
        _ => PropertyValue::Unavailable,
    }
}

fn extract_map_int64(node: &MpvNode, wanted_key: &str) -> Option<i64> {
    if node.format != MPV_FORMAT_NODE_MAP {
        return None;
    }
    let list_ptr = unsafe { node.u.list };
    if list_ptr.is_null() {
        return None;
    }
    let list = unsafe { &*list_ptr };
    if list.num <= 0 || list.keys.is_null() || list.values.is_null() {
        return None;
    }
    for index in 0..list.num as usize {
        let key_ptr = unsafe { *list.keys.add(index) };
        if key_ptr.is_null() {
            continue;
        }
        let key = unsafe { CStr::from_ptr(key_ptr) }.to_string_lossy();
        if key == wanted_key {
            let value = unsafe { &*list.values.add(index) };
            if value.format == MPV_FORMAT_INT64 {
                return Some(unsafe { value.u.int64 });
            }
            if value.format == MPV_FORMAT_DOUBLE {
                return Some(unsafe { value.u.double_ } as i64);
            }
        }
    }
    None
}

fn parse_screenshot_node(node: &MpvNode) -> Option<RawScreenshot> {
    if node.format != MPV_FORMAT_NODE_MAP {
        return None;
    }
    let list_ptr = unsafe { node.u.list };
    if list_ptr.is_null() {
        return None;
    }
    let list = unsafe { &*list_ptr };
    if list.num <= 0 || list.keys.is_null() || list.values.is_null() {
        return None;
    }
    let mut width: i64 = 0;
    let mut height: i64 = 0;
    let mut stride: i64 = 0;
    let mut data: Option<Vec<u8>> = None;
    for index in 0..list.num as usize {
        let key_ptr = unsafe { *list.keys.add(index) };
        if key_ptr.is_null() {
            continue;
        }
        let key = unsafe { CStr::from_ptr(key_ptr) }.to_bytes();
        let value = unsafe { &*list.values.add(index) };
        match key {
            b"w" if value.format == MPV_FORMAT_INT64 => width = unsafe { value.u.int64 },
            b"h" if value.format == MPV_FORMAT_INT64 => height = unsafe { value.u.int64 },
            b"stride" if value.format == MPV_FORMAT_INT64 => stride = unsafe { value.u.int64 },
            b"data" if value.format == MPV_FORMAT_BYTE_ARRAY => {
                let ba_ptr = unsafe { value.u.ba };
                if !ba_ptr.is_null() {
                    let ba = unsafe { &*ba_ptr };
                    if !ba.data.is_null() && ba.size > 0 {
                        let bytes = unsafe { std::slice::from_raw_parts(ba.data.cast(), ba.size) };
                        data = Some(bytes.to_vec());
                    }
                }
            }
            _ => {}
        }
    }
    if width <= 0 || height <= 0 || stride <= 0 {
        return None;
    }
    Some(RawScreenshot {
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        stride: u32::try_from(stride).ok()?,
        data: data?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_property_values_handles_all_formats_and_null() {
        assert_eq!(
            decode_property_value(MPV_FORMAT_FLAG, std::ptr::null_mut()),
            PropertyValue::Unavailable
        );
        let mut flag: c_int = 1;
        assert_eq!(
            decode_property_value(MPV_FORMAT_FLAG, (&mut flag as *mut c_int).cast()),
            PropertyValue::Flag(true)
        );
        let mut num: i64 = 42;
        assert_eq!(
            decode_property_value(MPV_FORMAT_INT64, (&mut num as *mut i64).cast()),
            PropertyValue::Int64(42)
        );
        let mut dbl: f64 = 1.5;
        assert_eq!(
            decode_property_value(MPV_FORMAT_DOUBLE, (&mut dbl as *mut f64).cast()),
            PropertyValue::Double(1.5)
        );
        let text = CString::new("hdr10").unwrap();
        let mut ptr: *const c_char = text.as_ptr();
        assert_eq!(
            decode_property_value(MPV_FORMAT_STRING, (&mut ptr as *mut *const c_char).cast()),
            PropertyValue::Text("hdr10".into())
        );
    }

    #[test]
    fn extract_map_int64_reads_playlist_entry_id() {
        let key = CString::new("playlist_entry_id").unwrap();
        let mut keys = [key.as_ptr().cast_mut()];
        let mut values = [MpvNode {
            u: MpvNodeUnion { int64: 99 },
            format: MPV_FORMAT_INT64,
        }];
        let mut list = MpvNodeList {
            num: 1,
            values: values.as_mut_ptr(),
            keys: keys.as_mut_ptr(),
        };
        let node = MpvNode {
            u: MpvNodeUnion {
                list: &mut list as *mut MpvNodeList,
            },
            format: MPV_FORMAT_NODE_MAP,
        };
        assert_eq!(extract_map_int64(&node, "playlist_entry_id"), Some(99));
        assert_eq!(extract_map_int64(&node, "missing"), None);
    }

    #[test]
    fn parse_screenshot_node_extracts_rgba_frame() {
        let k_w = CString::new("w").unwrap();
        let k_h = CString::new("h").unwrap();
        let k_s = CString::new("stride").unwrap();
        let k_d = CString::new("data").unwrap();
        let mut pixels = vec![10u8, 20, 30, 255, 40, 50, 60, 255];
        let mut ba = MpvByteArray {
            data: pixels.as_mut_ptr().cast(),
            size: pixels.len(),
        };
        let mut keys = [
            k_w.as_ptr().cast_mut(),
            k_h.as_ptr().cast_mut(),
            k_s.as_ptr().cast_mut(),
            k_d.as_ptr().cast_mut(),
        ];
        let mut values = [
            MpvNode {
                u: MpvNodeUnion { int64: 2 },
                format: MPV_FORMAT_INT64,
            },
            MpvNode {
                u: MpvNodeUnion { int64: 1 },
                format: MPV_FORMAT_INT64,
            },
            MpvNode {
                u: MpvNodeUnion { int64: 8 },
                format: MPV_FORMAT_INT64,
            },
            MpvNode {
                u: MpvNodeUnion {
                    ba: &mut ba as *mut MpvByteArray,
                },
                format: MPV_FORMAT_BYTE_ARRAY,
            },
        ];
        let mut list = MpvNodeList {
            num: 4,
            values: values.as_mut_ptr(),
            keys: keys.as_mut_ptr(),
        };
        let node = MpvNode {
            u: MpvNodeUnion {
                list: &mut list as *mut MpvNodeList,
            },
            format: MPV_FORMAT_NODE_MAP,
        };
        let shot = parse_screenshot_node(&node).expect("screenshot");
        assert_eq!(shot.width, 2);
        assert_eq!(shot.height, 1);
        assert_eq!(shot.stride, 8);
        assert_eq!(shot.data, pixels);
    }

    /// A libmpv that does nothing and succeeds.
    fn stub_symbols() -> MpvSymbols {
        static FAKE_HANDLE: u8 = 0;
        unsafe extern "C" fn stub_create() -> *mut c_void {
            (&raw const FAKE_HANDLE) as *mut c_void
        }
        unsafe extern "C" fn stub_init(_: *mut c_void) -> c_int {
            0
        }
        unsafe extern "C" fn stub_destroy(_: *mut c_void) {}
        unsafe extern "C" fn stub_terminate_destroy(_: *mut c_void) {}
        unsafe extern "C" fn stub_wakeup(_: *mut c_void) {}
        unsafe extern "C" fn stub_set_opt(
            _: *mut c_void,
            _: *const c_char,
            _: c_int,
            _: *mut c_void,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn stub_set_opt_str(
            _: *mut c_void,
            _: *const c_char,
            _: *const c_char,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn stub_get_prop(
            _: *mut c_void,
            _: *const c_char,
            _: c_int,
            _: *mut c_void,
        ) -> c_int {
            MPV_ERROR_PROPERTY_UNAVAILABLE
        }
        unsafe extern "C" fn stub_cmd(_: *mut c_void, _: *const *const c_char) -> c_int {
            0
        }
        unsafe extern "C" fn stub_cmd_ret(
            _: *mut c_void,
            _: *const *const c_char,
            _: *mut MpvNode,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn stub_cmd_node(
            _: *mut c_void,
            _: *mut MpvNode,
            _: *mut MpvNode,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn stub_observe(
            _: *mut c_void,
            _: u64,
            _: *const c_char,
            _: c_int,
        ) -> c_int {
            0
        }
        unsafe extern "C" fn stub_wait(_: *mut c_void, _: f64) -> *mut MpvEvent {
            std::ptr::null_mut()
        }
        unsafe extern "C" fn stub_free(_: *mut c_void) {}
        unsafe extern "C" fn stub_free_node(_: *mut MpvNode) {}
        unsafe extern "C" fn stub_err(_: c_int) -> *const c_char {
            c"stub error".as_ptr()
        }

        MpvSymbols {
            mpv_create: stub_create,
            mpv_initialize: stub_init,
            mpv_destroy: stub_destroy,
            mpv_terminate_destroy: stub_terminate_destroy,
            mpv_wakeup: stub_wakeup,
            mpv_set_option: stub_set_opt,
            mpv_set_option_string: stub_set_opt_str,
            mpv_set_property: stub_set_opt,
            mpv_set_property_string: stub_set_opt_str,
            mpv_get_property: stub_get_prop,
            mpv_command: stub_cmd,
            mpv_command_ret: stub_cmd_ret,
            mpv_command_node: stub_cmd_node,
            mpv_observe_property: stub_observe,
            mpv_wait_event: stub_wait,
            mpv_free: stub_free,
            mpv_free_node_contents: stub_free_node,
            mpv_error_string: stub_err,
            mpv_request_log_messages: None,
        }
    }

    #[test]
    fn slow_call_blocks_only_teardown() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        static DESTROYED: AtomicBool = AtomicBool::new(false);

        let syms = MpvSymbols {
            mpv_terminate_destroy: stub_terminate_destroy,
            ..stub_symbols()
        };
        unsafe extern "C" fn stub_terminate_destroy(_: *mut c_void) {
            DESTROYED.store(true, Ordering::SeqCst);
        }
        DESTROYED.store(false, Ordering::SeqCst);
        let bridge = MpvCBridge::create_with_symbols(syms, None, false).expect("bridge");

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let b1 = Arc::clone(&bridge);
        let t_slow = thread::spawn(move || {
            let _ = b1.with_handle(|_| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                Ok(())
            });
        });
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("slow call entered");

        // Another call succeeds concurrently without waiting on the slow call.
        bridge
            .set_option("volume", "10")
            .expect("concurrent option call");

        // Teardown blocks until the slow call completes.
        let (done_tx, done_rx) = mpsc::channel();
        let b2 = Arc::clone(&bridge);
        let t_term = thread::spawn(move || {
            b2.terminate();
            let _ = done_tx.send(());
        });
        assert!(done_rx.recv_timeout(Duration::from_millis(120)).is_err());
        assert!(!DESTROYED.load(Ordering::SeqCst));

        // Releasing the slow call allows teardown to finish and rejects subsequent calls.
        let _ = release_tx.send(());
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("teardown completed");
        assert!(DESTROYED.load(Ordering::SeqCst));
        assert!(bridge.set_option("volume", "20").is_err());

        t_slow.join().unwrap();
        t_term.join().unwrap();
    }

    #[test]
    fn two_threads_terminating_destroy_once_after_the_event_thread_left() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::Duration;

        static WOKEN: AtomicBool = AtomicBool::new(false);
        static IN_MPV: AtomicBool = AtomicBool::new(false);
        static DESTROYED: AtomicUsize = AtomicUsize::new(0);
        static TOO_EARLY: AtomicBool = AtomicBool::new(false);

        unsafe extern "C" fn wakeup(_: *mut c_void) {
            WOKEN.store(true, Ordering::SeqCst);
        }
        unsafe extern "C" fn wait(_: *mut c_void, _: f64) -> *mut MpvEvent {
            IN_MPV.store(true, Ordering::SeqCst);
            while !WOKEN.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
            // Slow to leave, so that a caller that does not wait gets ahead.
            thread::sleep(Duration::from_millis(100));
            IN_MPV.store(false, Ordering::SeqCst);
            std::ptr::null_mut()
        }
        unsafe extern "C" fn terminate_destroy(_: *mut c_void) {
            if IN_MPV.load(Ordering::SeqCst) {
                TOO_EARLY.store(true, Ordering::SeqCst);
            }
            DESTROYED.fetch_add(1, Ordering::SeqCst);
        }
        struct Sink;
        impl MpvEventSink for Sink {
            fn on_event(&self, _: PlayerEvent) {}
            fn on_property_changed(&self, _: &str, _: PropertyValue) {}
        }

        let syms = MpvSymbols {
            mpv_wakeup: wakeup,
            mpv_wait_event: wait,
            mpv_terminate_destroy: terminate_destroy,
            ..stub_symbols()
        };
        let bridge = MpvCBridge::create_with_symbols(syms, None, false).expect("bridge");
        let sink = Arc::new(Sink);
        bridge.start_event_loop(Arc::downgrade(&sink));
        while !IN_MPV.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
        let together = Arc::new(std::sync::Barrier::new(2));
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let bridge = Arc::clone(&bridge);
                let together = Arc::clone(&together);
                thread::spawn(move || {
                    together.wait();
                    bridge.terminate();
                })
            })
            .collect();
        for caller in callers {
            caller.join().expect("terminate");
        }
        assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
        assert!(!TOO_EARLY.load(Ordering::SeqCst));
    }
}
