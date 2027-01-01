//! The graphics API preference against a real `libmpv`, drawing into a
//! `CAMetalLayer` that is on no screen. With a library that has no Metal
//! context the preference falls back to MoltenVK.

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
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

#[link(name = "QuartzCore", kind = "framework")]
extern "C" {}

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

    for (number, prefer_metal) in [false, true].into_iter().enumerate() {
        let bridge = Arc::new(RealMpvBridge::new(&lib).expect("bridge"));
        bridge.draw_into_layer(metal_layer());
        let mut config = PlayerConfig::for_platform(PlayerPlatform::Macos);
        config.prefer_metal = prefer_metal;
        let harness = RealSession::with_config(
            bridge.clone(),
            &dir.path().join(number.to_string()),
            Arc::new(InMemoryProgressStore::default()),
            config,
        )
        .expect("session");
        harness
            .session()
            .open_local(&video, request(1, StartAt::Beginning, true))
            .expect("open");
        let expected = if prefer_metal && has_metal {
            "metal"
        } else {
            "moltenvk"
        };
        let state = wait_for_session(
            harness.session(),
            "a video output",
            Duration::from_secs(20),
            |session: &PlayerSession| {
                let state = session.state();
                state.gpu_context.is_some() && state.video.width == 640
            },
        );
        assert_eq!(
            state.gpu_context.as_deref(),
            Some(expected),
            "library has Metal: {has_metal}"
        );
        std::thread::sleep(Duration::from_millis(500));
        let (width, height, pixels) = bridge.screenshot_of("window").expect("window");
        assert_eq!((width, height), (640, 360));
        let lit = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[..3].iter().any(|value| *value > 128))
            .count();
        assert!(lit > width * height / 10, "only {lit} pixels are lit");
        println!("prefer_metal={prefer_metal} has_metal={has_metal} drawn_by={expected} lit={lit}");
    }
}
