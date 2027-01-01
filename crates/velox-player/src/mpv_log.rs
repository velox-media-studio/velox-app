//! Playback library warnings and errors in the device log, under the tag
//! `Velox`. Nothing is written unless the player was opened with debug logs.
//!
//! The library puts file names and addresses into many of its messages, so a
//! message keeps its text only when its module does not deal with files or the
//! network, and the text holds nothing that looks like a path or an address.

use std::sync::atomic::{AtomicBool, Ordering};

static ENABLED: AtomicBool = AtomicBool::new(false);

const ERROR: i32 = 6;
const WARN: i32 = 5;
const INFO: i32 = 4;

/// Modules whose messages are about decoding and output.
const TEXT_MODULES: [&str; 7] = [
    "vd",
    "ad",
    "vo",
    "ao",
    "hwdec",
    "ffmpeg/video",
    "ffmpeg/audio",
];

/// Fixed openings of messages from other modules. Only the opening is kept.
const FIXED_OPENINGS: [&str; 4] = [
    "Error opening/initializing",
    "Could not initialize video chain",
    "Video: no video",
    "Audio: no audio",
];

pub(crate) fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Writes one line of our own. The caller must leave names and addresses out.
pub fn info(message: &str) {
    if ENABLED.load(Ordering::Relaxed) {
        platform::write(INFO, message);
    }
}

/// Writes one message of the playback library.
pub(crate) fn forward(level: &str, module: &str, text: &str) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let priority = match level {
        "fatal" | "error" => ERROR,
        "warn" => WARN,
        _ => INFO,
    };
    platform::write(priority, &line(module, text));
}

fn line(module: &str, text: &str) -> String {
    let text = text.trim();
    let text_module = TEXT_MODULES.iter().any(|known| {
        module
            .strip_prefix(known)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    });
    let kept = if text_module && !text.contains(['/', '\\', '@']) {
        text
    } else {
        FIXED_OPENINGS
            .iter()
            .copied()
            .find(|opening| text.starts_with(opening))
            .unwrap_or("(text withheld)")
    };
    format!("mpv {module}: {kept}")
}

#[cfg(target_os = "android")]
mod platform {
    use std::ffi::{c_char, CString};

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(priority: i32, tag: *const c_char, text: *const c_char) -> i32;
    }

    pub(super) fn write(priority: i32, message: &str) {
        let Ok(message) = CString::new(message) else {
            return;
        };
        // SAFETY: both pointers are NUL-terminated strings that outlive the call.
        unsafe { __android_log_write(priority, c"Velox".as_ptr(), message.as_ptr()) };
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    pub(super) fn write(_priority: i32, _message: &str) {}
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn decoder_and_output_messages_keep_their_text() {
        assert_eq!(
            line("vo/gpu-next/android", "Failed to create EGL surface\n"),
            "mpv vo/gpu-next/android: Failed to create EGL surface"
        );
    }

    #[test]
    fn paths_and_addresses_are_never_written() {
        for (module, text) in [
            ("vd", "cannot read /storage/emulated/0/film.mkv"),
            ("ao", "user@host refused"),
            ("stream", "Failed to open film.mkv."),
            ("ffmpeg", "http: HTTP error 404"),
            ("ffmpeg/demuxer", "film.mkv: invalid data"),
            ("vdpau_other", "film.mkv"),
        ] {
            assert_eq!(line(module, text), format!("mpv {module}: (text withheld)"));
        }
    }

    #[test]
    fn a_known_opening_is_kept_without_the_rest() {
        assert_eq!(
            line(
                "cplayer",
                "Error opening/initializing the selected video_out device."
            ),
            "mpv cplayer: Error opening/initializing"
        );
    }
}
