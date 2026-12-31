//! The C decoder functions, loaded from a stand-in library built with `cc`.
#![cfg(unix)]

mod common;

use common::{byte_at, FakeSource};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use velox_preview::{
    CFrameGrabberFactory, GrabError, GrabOptions, GrabRequest, GrabberFactory, PreviewInput,
};

fn build(name: &str, flags: &[&str]) -> PathBuf {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("lib{name}.so"));
    let status = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
        .args(["-shared", "-fPIC", "-Wall", "-o"])
        .arg(&out)
        .args(flags)
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fake_frames.c"))
        .status()
        .expect("a C compiler");
    assert!(status.success());
    out
}

#[test]
fn opens_reads_and_grabs_through_the_library() {
    let library = build("frames", &[]);
    let runtime = Runtime::new().unwrap();
    let source = FakeSource::new(4_000_000);
    let cancel = CancellationToken::new();
    let input = Arc::new(PreviewInput::new(
        source.clone(),
        runtime.handle().clone(),
        cancel.clone(),
    ));
    let grabber = CFrameGrabberFactory::from_library(&library)
        .create()
        .unwrap();

    let info = grabber.open(input, GrabOptions::default()).unwrap();
    assert_eq!(info.duration_ms, Some(4_000_000));
    // More than the first ask holds.
    assert_eq!(info.keyframes_ms.len(), 5000);
    assert_eq!(info.keyframes_ms[4999], 4_999_000);

    let frame = grabber
        .grab(GrabRequest::Keyframe { ms: 1_000_500 })
        .unwrap();
    assert_eq!(
        (frame.time_ms, frame.width, frame.height),
        (1_000_000, 16, 16)
    );
    assert_eq!(frame.bgra.len(), 16 * 16 * 4);
    // The padding of the rows is gone.
    assert!(frame.bgra[..64].iter().all(|&b| b == byte_at(1_000_500)));
    assert!(frame.bgra[64..128].iter().all(|&b| b == byte_at(1_000_501)));
    // Announced 100000 bytes: one request, that plus a little.
    let last = *source.sizes().last().unwrap();
    assert!((100_000..120_000).contains(&last), "{last}");

    assert_eq!(
        grabber
            .grab(GrabRequest::Exact { ms: 2_000_001 })
            .unwrap()
            .time_ms,
        2_000_001
    );
    assert!(matches!(
        grabber.grab(GrabRequest::Keyframe { ms: 999_999 }),
        Err(GrabError::Failed(_))
    ));
    // Past the end of the file.
    assert_eq!(
        grabber.grab(GrabRequest::Keyframe { ms: 3_999_000 }),
        Err(GrabError::Read)
    );

    let stop = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        stop.cancel();
    })
    .join()
    .unwrap();
    assert_eq!(
        grabber.grab(GrabRequest::Keyframe { ms: 3_000_000 }),
        Err(GrabError::Cancelled)
    );
    grabber.close();
    assert!(grabber.grab(GrabRequest::Keyframe { ms: 0 }).is_err());
}

#[test]
fn a_library_that_does_not_fit_gives_no_decoder() {
    let other_version = build("frames_v2", &["-DFAKE_VERSION=2"]);
    let no_grab = build("frames_nograb", &["-DFAKE_NO_GRAB"]);
    let absent = Path::new(env!("CARGO_TARGET_TMPDIR")).join("libnot_there.so");
    for factory in [
        CFrameGrabberFactory::from_library(&other_version),
        CFrameGrabberFactory::from_library(&no_grab),
        CFrameGrabberFactory::from_library(&absent),
        // This test process has no playback library.
        CFrameGrabberFactory::new(),
    ] {
        assert_eq!(factory.create().err(), Some(GrabError::Unsupported));
    }
}
