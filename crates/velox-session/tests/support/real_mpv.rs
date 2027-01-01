//! Integration tests against a real `libmpv` loaded from `VELOX_LIBMPV`.
//! When the environment variable is unset the tests print the reason and skip.

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};
use velox_player::{EndFileReason, MpvBridge, PlayerEvent, PropertyFormat, PropertyValue};

const MPV_EVENT_SHUTDOWN: c_int = 1;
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
const MPV_FORMAT_NODE_MAP: c_int = 8;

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
    byte_array: *mut c_void,
}

#[repr(C)]
struct MpvNode {
    u: MpvNodeUnion,
    format: c_int,
}

#[derive(Clone, Copy)]
struct Fns {
    mpv_create: unsafe extern "C" fn() -> *mut c_void,
    mpv_initialize: unsafe extern "C" fn(*mut c_void) -> c_int,
    mpv_terminate_destroy: unsafe extern "C" fn(*mut c_void),
    mpv_set_option_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    mpv_set_property_string:
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    mpv_set_property: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int,
    mpv_command: unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int,
    mpv_command_ret: unsafe extern "C" fn(*mut c_void, *const *const c_char, *mut MpvNode) -> c_int,
    mpv_observe_property: unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int,
    mpv_get_property_string: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    mpv_free: unsafe extern "C" fn(*mut c_void),
    mpv_free_node_contents: unsafe extern "C" fn(*mut MpvNode),
    mpv_wait_event: unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent,
    mpv_error_string: unsafe extern "C" fn(c_int) -> *const c_char,
}

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

#[repr(C)]
struct MpvRenderParam {
    kind: c_int,
    data: *mut c_void,
}

pub struct RealMpvBridge {
    /// Set by `draw_into_windows`: render in software instead of nowhere.
    windowed: AtomicBool,
    /// A `CAMetalLayer` for the player's own video output to draw into.
    layer: AtomicUsize,
    /// The software render context, or zero.
    render: AtomicUsize,
    _library: Library,
    handle: usize,
    fns: Fns,
}

unsafe impl Send for RealMpvBridge {}
unsafe impl Sync for RealMpvBridge {}

macro_rules! load_fn {
    ($library:expr, $name:literal, $ty:ty) => {{
        let symbol = unsafe { $library.get::<$ty>($name) }
            .map_err(|e| format!("missing {}: {e}", stringify!($name)))?;
        *symbol
    }};
}

impl RealMpvBridge {
    pub fn new(path: &Path) -> Result<Self, String> {
        let library = unsafe { Library::new(path) }
            .map_err(|e| format!("failed to load {}: {e}", path.display()))?;
        let fns = Fns {
            mpv_create: load_fn!(
                library,
                b"mpv_create\0",
                unsafe extern "C" fn() -> *mut c_void
            ),
            mpv_initialize: load_fn!(
                library,
                b"mpv_initialize\0",
                unsafe extern "C" fn(*mut c_void) -> c_int
            ),
            mpv_terminate_destroy: load_fn!(
                library,
                b"mpv_terminate_destroy\0",
                unsafe extern "C" fn(*mut c_void)
            ),
            mpv_set_option_string: load_fn!(
                library,
                b"mpv_set_option_string\0",
                unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int
            ),
            mpv_set_property_string: load_fn!(
                library,
                b"mpv_set_property_string\0",
                unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int
            ),
            mpv_set_property: load_fn!(
                library,
                b"mpv_set_property\0",
                unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int
            ),
            mpv_command: load_fn!(
                library,
                b"mpv_command\0",
                unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int
            ),
            mpv_command_ret: load_fn!(
                library,
                b"mpv_command_ret\0",
                unsafe extern "C" fn(*mut c_void, *const *const c_char, *mut MpvNode) -> c_int
            ),
            mpv_observe_property: load_fn!(
                library,
                b"mpv_observe_property\0",
                unsafe extern "C" fn(*mut c_void, u64, *const c_char, c_int) -> c_int
            ),
            mpv_get_property_string: load_fn!(
                library,
                b"mpv_get_property_string\0",
                unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char
            ),
            mpv_free: load_fn!(library, b"mpv_free\0", unsafe extern "C" fn(*mut c_void)),
            mpv_free_node_contents: load_fn!(
                library,
                b"mpv_free_node_contents\0",
                unsafe extern "C" fn(*mut MpvNode)
            ),
            mpv_wait_event: load_fn!(
                library,
                b"mpv_wait_event\0",
                unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent
            ),
            mpv_error_string: load_fn!(
                library,
                b"mpv_error_string\0",
                unsafe extern "C" fn(c_int) -> *const c_char
            ),
        };
        let handle = unsafe { (fns.mpv_create)() };
        if handle.is_null() {
            return Err("mpv_create returned null".to_string());
        }
        Ok(Self {
            windowed: AtomicBool::new(false),
            layer: AtomicUsize::new(0),
            render: AtomicUsize::new(0),
            _library: library,
            handle: handle as usize,
            fns,
        })
    }

    fn handle(&self) -> *mut c_void {
        self.handle as *mut c_void
    }

    /// The picture with its subtitles as width, height, and rows of BGRX.
    #[allow(dead_code)]
    pub fn screenshot(&self) -> Result<(usize, usize, Vec<u8>), String> {
        self.screenshot_of("subtitles")
    }

    /// `screenshot-raw` with the given flags.
    #[allow(dead_code)]
    pub fn screenshot_of(&self, flags: &str) -> Result<(usize, usize, Vec<u8>), String> {
        const BYTE_ARRAY: c_int = 9;
        #[repr(C)]
        struct ByteArray {
            data: *const u8,
            size: usize,
        }
        let args = ["screenshot-raw", flags].map(String::from);
        let (_strings, pointers) = Self::to_c_args(&args)?;
        let mut result = MpvNode {
            u: MpvNodeUnion { int64: 0 },
            format: MPV_FORMAT_NONE,
        };
        let code =
            unsafe { (self.fns.mpv_command_ret)(self.handle(), pointers.as_ptr(), &mut result) };
        if code < 0 {
            return Err(format!("screenshot-raw: {}", self.error_text(code)));
        }
        let (mut width, mut height, mut stride, mut data) = (0, 0, 0, Vec::new());
        if result.format == MPV_FORMAT_NODE_MAP {
            let list = unsafe { &*result.u.list };
            for index in 0..list.num as usize {
                let key = unsafe { CStr::from_ptr(*list.keys.add(index)) };
                let value = unsafe { &*list.values.add(index) };
                match key.to_bytes() {
                    b"w" => width = unsafe { value.u.int64 } as usize,
                    b"h" => height = unsafe { value.u.int64 } as usize,
                    b"stride" => stride = unsafe { value.u.int64 } as usize,
                    b"data" if value.format == BYTE_ARRAY => {
                        let bytes = unsafe { &*(value.u.byte_array as *const ByteArray) };
                        data = unsafe { std::slice::from_raw_parts(bytes.data, bytes.size) }.into();
                    }
                    _ => {}
                }
            }
        }
        unsafe { (self.fns.mpv_free_node_contents)(&mut result) };
        if width == 0 || data.len() < stride * height {
            return Err("screenshot-raw: no picture".to_string());
        }
        let rows = data.chunks(stride).take(height);
        let packed = rows.flat_map(|row| &row[..width * 4]).copied().collect();
        Ok((width, height, packed))
    }

    /// Call before `initialize`: the player then draws into this layer with the
    /// video output its options ask for.
    #[allow(dead_code)]
    pub fn draw_into_layer(&self, layer: usize) {
        self.layer.store(layer, Ordering::SeqCst);
    }

    /// Call before `initialize`: the player then draws through the render API,
    /// so that `render_window` can show what a window of any size would.
    #[allow(dead_code)]
    pub fn draw_into_windows(&self) {
        self.windowed.store(true, Ordering::SeqCst);
    }

    fn create_render_context(&self) -> Result<(), String> {
        type Create =
            unsafe extern "C" fn(*mut *mut c_void, *mut c_void, *mut MpvRenderParam) -> c_int;
        let create = load_fn!(self._library, b"mpv_render_context_create\0", Create);
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_API_TYPE,
                data: c"sw".as_ptr().cast_mut().cast(),
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        let mut context = std::ptr::null_mut();
        let code = unsafe { create(&mut context, self.handle(), params.as_mut_ptr()) };
        self.check(code, "render_context_create")?;
        self.render.store(context as usize, Ordering::SeqCst);
        Ok(())
    }

    /// What a window of this size shows now, as rows of RGBX.
    #[allow(dead_code)]
    pub fn render_window(&self, width: usize, height: usize) -> Result<Vec<u8>, String> {
        type Update = unsafe extern "C" fn(*mut c_void) -> u64;
        type Render = unsafe extern "C" fn(*mut c_void, *mut MpvRenderParam) -> c_int;
        let update = load_fn!(self._library, b"mpv_render_context_update\0", Update);
        let render = load_fn!(self._library, b"mpv_render_context_render\0", Render);
        let context = self.render.load(Ordering::SeqCst) as *mut c_void;
        if context.is_null() {
            return Err("no render context".to_string());
        }
        // libmpv prefers rows and a buffer aligned to 64 bytes.
        let mut stride = (width * 4).next_multiple_of(64);
        let mut buffer = vec![0_u8; stride * height + 64];
        let start = buffer.as_ptr().align_offset(64);
        let mut size = [width as c_int, height as c_int];
        let mut block: c_int = 0;
        let param = |kind, data| MpvRenderParam { kind, data };
        let mut params = [
            param(MPV_RENDER_PARAM_SW_SIZE, size.as_mut_ptr().cast()),
            param(
                MPV_RENDER_PARAM_SW_FORMAT,
                c"rgb0".as_ptr().cast_mut().cast(),
            ),
            param(
                MPV_RENDER_PARAM_SW_STRIDE,
                (&mut stride as *mut usize).cast(),
            ),
            param(
                MPV_RENDER_PARAM_SW_POINTER,
                buffer[start..].as_mut_ptr().cast(),
            ),
            param(
                MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
                (&mut block as *mut c_int).cast(),
            ),
            param(MPV_RENDER_PARAM_INVALID, std::ptr::null_mut()),
        ];
        let code = unsafe {
            update(context);
            render(context, params.as_mut_ptr())
        };
        self.check(code, "render_context_render")?;
        let rows = buffer[start..].chunks(stride).take(height);
        Ok(rows.flat_map(|row| &row[..width * 4]).copied().collect())
    }

    /// Starts the mpv event pump thread delivering events to `sink`.
    pub fn spawn_pump<S: EventSink + 'static>(&self, sink: Arc<S>) -> JoinHandle<()> {
        let fns = self.fns;
        let handle = self.handle;
        thread::spawn(move || pump_events(fns, handle, sink))
    }

    /// Sends `quit` to mpv so the event pump finishes.
    pub fn quit(&self) {
        let _ = self.command(&["quit".to_string()]);
    }

    fn error_text(&self, code: c_int) -> String {
        let ptr = unsafe { (self.fns.mpv_error_string)(code) };
        if ptr.is_null() {
            format!("mpv error {code}")
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    }

    fn check(&self, code: c_int, what: &str) -> Result<(), String> {
        if code < 0 {
            Err(format!("{what}: {}", self.error_text(code)))
        } else {
            Ok(())
        }
    }

    fn raw_option(&self, name: &str, value: &str) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in option name")?;
        let c_value = CString::new(value).map_err(|_| "interior NUL in option value")?;
        let code = unsafe {
            (self.fns.mpv_set_option_string)(self.handle(), c_name.as_ptr(), c_value.as_ptr())
        };
        self.check(code, "set_option")
    }

    fn to_c_args(args: &[String]) -> Result<(Vec<CString>, Vec<*const c_char>), String> {
        let mut strings = Vec::with_capacity(args.len());
        for arg in args {
            strings.push(CString::new(arg.as_str()).map_err(|_| "interior NUL in argument")?);
        }
        let mut pointers: Vec<*const c_char> = strings.iter().map(|s| s.as_ptr()).collect();
        pointers.push(std::ptr::null());
        Ok((strings, pointers))
    }
}

impl MpvBridge for RealMpvBridge {
    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        self.raw_option(name, value)
    }

    fn set_property_string(&self, name: &str, value: &str) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name")?;
        let c_value = CString::new(value).map_err(|_| "interior NUL in property value")?;
        let code = unsafe {
            (self.fns.mpv_set_property_string)(self.handle(), c_name.as_ptr(), c_value.as_ptr())
        };
        self.check(code, "set_property_string")
    }

    fn set_property_bool(&self, name: &str, value: bool) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name")?;
        let mut flag: c_int = if value { 1 } else { 0 };
        let code = unsafe {
            (self.fns.mpv_set_property)(
                self.handle(),
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                (&mut flag as *mut c_int).cast(),
            )
        };
        self.check(code, "set_property_bool")
    }

    fn set_property_double(&self, name: &str, value: f64) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name")?;
        let mut number = value;
        let code = unsafe {
            (self.fns.mpv_set_property)(
                self.handle(),
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                (&mut number as *mut f64).cast(),
            )
        };
        self.check(code, "set_property_double")
    }

    fn command(&self, args: &[String]) -> Result<(), String> {
        let (_strings, pointers) = Self::to_c_args(args)?;
        let code = unsafe { (self.fns.mpv_command)(self.handle(), pointers.as_ptr()) };
        self.check(code, "command")
    }

    fn initialize(&self) -> Result<(), String> {
        let windowed = self.windowed.load(Ordering::SeqCst);
        match self.layer.load(Ordering::SeqCst) {
            // The video output the options asked for, drawing into the layer.
            layer if layer != 0 => self.raw_option("wid", &layer.to_string())?,
            _ => self.raw_option("vo", if windowed { "libmpv" } else { "null" })?,
        }
        self.raw_option("ao", "null")?;
        let code = unsafe { (self.fns.mpv_initialize)(self.handle()) };
        self.check(code, "initialize")?;
        if windowed {
            self.create_render_context()?;
        }
        Ok(())
    }

    fn observe_property(&self, name: &str, format: PropertyFormat) -> Result<(), String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name")?;
        let format = match format {
            PropertyFormat::Flag => MPV_FORMAT_FLAG,
            PropertyFormat::Int64 => MPV_FORMAT_INT64,
            PropertyFormat::Double => MPV_FORMAT_DOUBLE,
            PropertyFormat::String => MPV_FORMAT_STRING,
        };
        let code =
            unsafe { (self.fns.mpv_observe_property)(self.handle(), 0, c_name.as_ptr(), format) };
        self.check(code, "observe_property")
    }

    fn load_file(&self, args: &[String]) -> Result<i64, String> {
        let (_strings, pointers) = Self::to_c_args(args)?;
        let mut result = MpvNode {
            u: MpvNodeUnion { int64: 0 },
            format: MPV_FORMAT_NONE,
        };
        let code =
            unsafe { (self.fns.mpv_command_ret)(self.handle(), pointers.as_ptr(), &mut result) };
        if code < 0 {
            unsafe { (self.fns.mpv_free_node_contents)(&mut result) };
            return Err(format!("load_file: {}", self.error_text(code)));
        }
        let mut entry_id = None;
        if result.format == MPV_FORMAT_NODE_MAP {
            let list = unsafe { result.u.list };
            if !list.is_null() {
                let list = unsafe { &*list };
                if list.num > 0 && !list.values.is_null() && !list.keys.is_null() {
                    for index in 0..list.num as usize {
                        let key_ptr = unsafe { *list.keys.add(index) };
                        if key_ptr.is_null() {
                            continue;
                        }
                        let key = unsafe { CStr::from_ptr(key_ptr) }.to_string_lossy();
                        if key == "playlist_entry_id" {
                            let value = unsafe { &*list.values.add(index) };
                            if value.format == MPV_FORMAT_INT64 {
                                entry_id = Some(unsafe { value.u.int64 });
                            }
                        }
                    }
                }
            }
        }
        unsafe { (self.fns.mpv_free_node_contents)(&mut result) };
        entry_id.ok_or_else(|| "load_file result missing playlist_entry_id".to_string())
    }

    fn get_property_string(&self, name: &str) -> Result<Option<String>, String> {
        let c_name = CString::new(name).map_err(|_| "interior NUL in property name")?;
        let ptr = unsafe { (self.fns.mpv_get_property_string)(self.handle(), c_name.as_ptr()) };
        if ptr.is_null() {
            return Ok(None);
        }
        let value = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { (self.fns.mpv_free)(ptr.cast()) };
        Ok(Some(value))
    }
}

impl Drop for RealMpvBridge {
    fn drop(&mut self) {
        let handle = self.handle();
        // The render context has to go before the player.
        let context = self.render.swap(0, Ordering::SeqCst) as *mut c_void;
        if !context.is_null() {
            type Free = unsafe extern "C" fn(*mut c_void);
            if let Ok(free) = unsafe { self._library.get::<Free>(b"mpv_render_context_free\0") } {
                unsafe { free(context) };
            }
        }
        if !handle.is_null() {
            unsafe { (self.fns.mpv_terminate_destroy)(handle) };
        }
    }
}

/// Receives decoded mpv events from the shared event pump.
pub trait EventSink: Send + Sync {
    fn on_event(&self, event: PlayerEvent);
    fn on_property_changed(&self, name: &str, value: PropertyValue);
}

fn pump_events<S: EventSink + ?Sized>(fns: Fns, handle: usize, sink: Arc<S>) {
    let handle = handle as *mut c_void;
    loop {
        let event_ptr = unsafe { (fns.mpv_wait_event)(handle, 0.05) };
        if event_ptr.is_null() {
            continue;
        }
        let event_id = unsafe { (*event_ptr).event_id };
        let data = unsafe { (*event_ptr).data };
        match event_id {
            MPV_EVENT_SHUTDOWN => {
                sink.on_event(PlayerEvent::Shutdown);
                break;
            }
            MPV_EVENT_START_FILE => {
                if !data.is_null() {
                    let start = unsafe { &*(data as *const MpvEventStartFile) };
                    sink.on_event(PlayerEvent::StartFile {
                        entry_id: start.playlist_entry_id,
                    });
                }
            }
            MPV_EVENT_END_FILE => {
                if !data.is_null() {
                    let end = unsafe { &*(data as *const MpvEventEndFile) };
                    let reason = match end.reason {
                        0 => EndFileReason::Eof,
                        2 => EndFileReason::Stop,
                        3 => EndFileReason::Quit,
                        4 => EndFileReason::Error,
                        5 => EndFileReason::Redirect,
                        _ => EndFileReason::Unknown,
                    };
                    sink.on_event(PlayerEvent::EndFile {
                        entry_id: end.playlist_entry_id,
                        reason,
                        error_code: end.error as i64,
                    });
                }
            }
            MPV_EVENT_FILE_LOADED => {
                sink.on_event(PlayerEvent::FileLoaded);
            }
            MPV_EVENT_SEEK => {
                sink.on_event(PlayerEvent::Seek);
            }
            MPV_EVENT_PLAYBACK_RESTART => {
                sink.on_event(PlayerEvent::PlaybackRestart);
            }
            MPV_EVENT_PROPERTY_CHANGE => {
                if data.is_null() {
                    continue;
                }
                let prop = unsafe { &*(data as *const MpvEventProperty) };
                if prop.name.is_null() {
                    continue;
                }
                let name = unsafe { CStr::from_ptr(prop.name) }
                    .to_string_lossy()
                    .into_owned();
                let value = match prop.format {
                    MPV_FORMAT_NONE => PropertyValue::Unavailable,
                    MPV_FORMAT_STRING => {
                        if prop.data.is_null() {
                            PropertyValue::Unavailable
                        } else {
                            let text_ptr = unsafe { *(prop.data as *const *const c_char) };
                            if text_ptr.is_null() {
                                PropertyValue::Unavailable
                            } else {
                                PropertyValue::Text(
                                    unsafe { CStr::from_ptr(text_ptr) }
                                        .to_string_lossy()
                                        .into_owned(),
                                )
                            }
                        }
                    }
                    MPV_FORMAT_FLAG => {
                        if prop.data.is_null() {
                            PropertyValue::Unavailable
                        } else {
                            let flag = unsafe { *(prop.data as *const c_int) };
                            PropertyValue::Flag(flag != 0)
                        }
                    }
                    MPV_FORMAT_INT64 => {
                        if prop.data.is_null() {
                            PropertyValue::Unavailable
                        } else {
                            let value = unsafe { *(prop.data as *const i64) };
                            PropertyValue::Int64(value)
                        }
                    }
                    MPV_FORMAT_DOUBLE => {
                        if prop.data.is_null() {
                            PropertyValue::Unavailable
                        } else {
                            let value = unsafe { *(prop.data as *const f64) };
                            PropertyValue::Double(value)
                        }
                    }
                    _ => PropertyValue::Unavailable,
                };
                sink.on_property_changed(&name, value);
            }
            _ => {}
        }
    }
}

pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "velox-real-mpv-{}-{}-{}",
            std::process::id(),
            label,
            nanos
        ));
        std::fs::create_dir_all(&path).expect("create temp test directory");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub fn write_wav(path: &Path, duration_ms: u32) {
    let sample_rate: u32 = 8_000;
    let channels: u16 = 1;
    let bits: u16 = 16;
    let samples = sample_rate * duration_ms / 1000;
    let data_len = samples * channels as u32 * (bits as u32 / 8);
    let byte_rate = sample_rate * channels as u32 * (bits as u32 / 8);
    let block_align = channels * (bits / 8);
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for index in 0..samples {
        let sample = ((index % 40) as i16 - 20) * 100;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).expect("write wav");
}

pub fn require_libmpv() -> Option<PathBuf> {
    match std::env::var_os("VELOX_LIBMPV") {
        Some(value) if !value.is_empty() => Some(PathBuf::from(value)),
        _ => {
            // Where the tests must run, a missing library is a failure.
            assert!(
                std::env::var_os("VELOX_PLAYBACK_REQUIRED").is_none_or(|value| value.is_empty()),
                "VELOX_PLAYBACK_REQUIRED is set but VELOX_LIBMPV is not"
            );
            eprintln!("skipping real libmpv test: VELOX_LIBMPV is not set");
            None
        }
    }
}
