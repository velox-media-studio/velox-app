//! The graphics API preference against a real `libmpv`, drawing into a
//! `CAMetalLayer` that is on no screen. With a library that has no Metal
//! context the preference falls back to MoltenVK, and so it does when Metal
//! does not start. Damaged compiled shaders do not stop playback.

use super::support::{require_libmpv, RealMpvBridge, TestDir};
use super::{request, wait_for_session, RealSession};
use std::ffi::{c_char, c_void};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use velox_player::{MpvBridge, PlayerConfig, PlayerPlatform};
use velox_session::{InMemoryProgressStore, PlayerSession, StartAt};

#[repr(C)]
struct Size {
    width: f64,
    height: f64,
}

#[repr(C)]
struct Rect {
    x: f64,
    y: f64,
    size: Size,
}

#[link(name = "objc")]
extern "C" {
    fn object_getClass(object: *mut c_void) -> *mut c_void;
    fn class_getInstanceMethod(class: *mut c_void, name: *mut c_void) -> *mut c_void;
    fn method_setImplementation(method: *mut c_void, imp: *const c_void) -> *const c_void;
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

#[link(name = "QuartzCore", kind = "framework")]
extern "C" {}

#[link(name = "Metal", kind = "framework")]
extern "C" {
    fn MTLCreateSystemDefaultDevice() -> *mut c_void;
}

extern "C" fn no_queue(_device: *mut c_void, _name: *mut c_void) -> *mut c_void {
    std::ptr::null_mut()
}

/// Makes the Metal context fail to start until it is dropped: libplacebo asks
/// the device for a plain command queue, MoltenVK for one of a given size.
struct NoMetal {
    method: *mut c_void,
    real: *const c_void,
}

impl NoMetal {
    fn new() -> Self {
        unsafe {
            let device = MTLCreateSystemDefaultDevice();
            assert!(!device.is_null(), "no Metal device");
            let method = class_getInstanceMethod(
                object_getClass(device),
                sel_registerName(c"newCommandQueue".as_ptr()),
            );
            assert!(!method.is_null(), "no newCommandQueue");
            let real = method_setImplementation(method, no_queue as *const c_void);
            Self { method, real }
        }
    }
}

impl Drop for NoMetal {
    fn drop(&mut self) {
        unsafe { method_setImplementation(self.method, self.real) };
    }
}

/// A 640x360 layer, kept for the rest of the process.
fn metal_layer() -> usize {
    type Get = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
    type SetBounds = unsafe extern "C" fn(*mut c_void, *mut c_void, Rect);
    type SetSize = unsafe extern "C" fn(*mut c_void, *mut c_void, Size);
    let size = || Size {
        width: 640.0,
        height: 360.0,
    };
    unsafe {
        let send = objc_msgSend as unsafe extern "C" fn();
        let get: Get = std::mem::transmute(send);
        let set_bounds: SetBounds = std::mem::transmute(send);
        let set_size: SetSize = std::mem::transmute(send);
        let class = objc_getClass(c"CAMetalLayer".as_ptr());
        assert!(!class.is_null(), "no CAMetalLayer");
        let layer = get(class, sel_registerName(c"new".as_ptr()));
        let bounds = Rect {
            x: 0.0,
            y: 0.0,
            size: size(),
        };
        set_bounds(layer, sel_registerName(c"setBounds:".as_ptr()), bounds);
        set_size(
            layer,
            sel_registerName(c"setDrawableSize:".as_ptr()),
            size(),
        );
        layer as usize
    }
}

#[test]
fn real_preferred_graphics_api_draws_or_falls_back() {
    let Some(lib) = require_libmpv() else {
        return;
    };
    let dir = TestDir::new("graphics");
    let video = dir.path().join("video.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc=size=640x360:rate=30:duration=4")
        .args(["-pix_fmt", "yuv420p"])
        .arg(&video)
        .status()
        .expect("ffmpeg is needed to make test media");
    assert!(status.success());

    let probe = RealMpvBridge::new(&lib).expect("bridge");
    let has_metal = probe.set_option("gpu-context", "metal,moltenvk").is_ok();
    drop(probe);
    let preferred = if has_metal { "metal" } else { "moltenvk" };

    let play = |name: &str, prefer_metal: bool, expected: &str| {
        let bridge = Arc::new(RealMpvBridge::new(&lib).expect("bridge"));
        bridge.draw_into_layer(metal_layer());
        let mut config = PlayerConfig::for_platform(PlayerPlatform::Macos);
        config.prefer_metal = prefer_metal;
        let harness = RealSession::with_config(
            bridge.clone(),
            &dir.path().join(name),
            Arc::new(InMemoryProgressStore::default()),
            config,
        )
        .expect("session");
        harness
            .session()
            .open_local(&video, request(1, StartAt::Beginning, true))
            .expect("open");
        let state = wait_for_session(
            harness.session(),
            "a video output",
            Duration::from_secs(20),
            |session: &PlayerSession| {
                let state = session.state();
                state.gpu_context.is_some() && state.video.width == 640
            },
        );
        assert_eq!(state.gpu_context.as_deref(), Some(expected), "{name}");
        std::thread::sleep(Duration::from_millis(500));
        let (width, height, pixels) = bridge.screenshot_of("window").expect("window");
        assert_eq!((width, height), (640, 360));
        let lit = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[..3].iter().any(|value| *value > 128))
            .count();
        assert!(
            lit > width * height / 10,
            "{name}: only {lit} pixels are lit"
        );
        println!("{name}: drawn_by={expected} lit={lit}");
        lit
    };

    play("moltenvk", false, "moltenvk");
    play("metal", true, preferred);
    if has_metal {
        let _none = NoMetal::new();
        play("no-metal", true, "moltenvk");
    }

    // The same folder again, with every compiled shader in it damaged.
    for (name, prefer_metal, expected) in
        [("moltenvk", false, "moltenvk"), ("metal", true, preferred)]
    {
        let folder = dir.path().join(name).join("cache").join("shaders");
        let intact = play(name, prefer_metal, expected);
        for damage in [truncate as fn(Vec<u8>) -> Vec<u8>, scribble, header_kept] {
            let files = files_under(&folder);
            assert!(!files.is_empty(), "nothing was kept in {folder:?}");
            for file in &files {
                let bytes = std::fs::read(file).expect("read");
                std::fs::write(file, damage(bytes)).expect("write");
            }
            println!("{name}: {} files damaged", files.len());
            let lit = play(name, prefer_metal, expected);
            assert!(
                lit.abs_diff(intact) < intact / 20,
                "{lit} lit, not {intact}"
            );
        }
    }
}

fn truncate(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.truncate(bytes.len() / 2);
    bytes
}

fn scribble(bytes: Vec<u8>) -> Vec<u8> {
    (0..bytes.len()).map(|i| (i * 7 + 13) as u8).collect()
}

/// The length and the first bytes are right and the rest is not.
fn header_kept(mut bytes: Vec<u8>) -> Vec<u8> {
    for (i, byte) in bytes.iter_mut().enumerate().skip(64) {
        *byte = (i * 7 + 13) as u8;
    }
    bytes
}

fn files_under(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                files_under(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}
