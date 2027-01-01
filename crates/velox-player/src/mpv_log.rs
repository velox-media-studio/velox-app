//! Playback library warnings and errors in the device log, under the tag
//! `Velox`. Nothing is written unless the player was opened with debug logs.
//!
//! The library puts file names and addresses into many of its messages, so a
//! message keeps its text only when its module does not deal with files or the
//! network, and the text holds nothing that looks like a file name, a path,
//! an address or an account. A bare word cannot be told apart from any other,
//! so the module list is what keeps those out.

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

/// Endings of the files the app opens and of host names. A word with one of
/// these may name a film or a server.
const PRIVATE_ENDINGS: [&str; 52] = [
    "3gp", "aac", "ac3", "alac", "ape", "ass", "avi", "dts", "eac3", "flac", "flv", "idx", "iso",
    "jpeg", "jpg", "m2ts", "m3u", "m3u8", "m4a", "m4v", "mka", "mkv", "mov", "mp3", "mp4", "mpd",
    "mpeg", "mpg", "mts", "nfo", "ogg", "ogv", "opus", "png", "rmvb", "smi", "srt", "ssa", "sub",
    "sup", "ts", "vob", "vtt", "wav", "webm", "wmv", "com", "home", "lan", "local", "net", "org",
];

/// Whether `text` may name a file, a host, an address or an account.
fn looks_private(text: &str) -> bool {
    // The library writes its own messages in ASCII; other letters come from
    // names.
    if !text.is_ascii() || text.contains(['/', '\\', '@']) || text.contains("::") {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    if ["user", "login", "password"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return true;
    }
    lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .map(|word| word.trim_end_matches('.'))
        .any(|word| {
            let known_ending = word.rsplit_once('.').is_some_and(|(stem, ending)| {
                !stem.is_empty() && PRIVATE_ENDINGS.contains(&ending)
            });
            let parts: Vec<&str> = word.split('.').collect();
            let ipv4 = parts.len() == 4 && parts.iter().all(|part| part.parse::<u8>().is_ok());
            known_ending || ipv4
        })
}

pub(crate) fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

/// Writes one line of our own. The caller must leave names and addresses out.
/// The line is built only when logging is on.
pub fn info(message: impl FnOnce() -> String) {
    if ENABLED.load(Ordering::Relaxed) {
        platform::write(INFO, &message());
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
    let kept = if text_module && !looks_private(text) {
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
    use super::{info, line, set_enabled, TEXT_MODULES};

    #[test]
    fn nothing_is_built_while_logging_is_off() {
        set_enabled(false);
        info(|| panic!("the line was built with logging off"));
    }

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
    fn file_names_addresses_and_usernames_never_reach_a_line() {
        let private = [
            ("Holiday.2024.mkv", "Holiday"),
            ("cannot open My Film.MKV", "Film"),
            ("subtitle show.s01e02.srt is broken", "s01e02"),
            ("\u{5bb6}\u{5ead}\u{5f55}\u{50cf} failed", "\u{5bb6}"),
            ("/storage/emulated/0/Movies/clip", "clip"),
            ("C:\\media\\clip", "clip"),
            ("connect to 192.168.1.20 failed", "192.168"),
            ("connect to 192.168.1.20:445 failed", "192.168"),
            ("connect to fe80::1c2d failed", "fe80"),
            ("cannot resolve tower.local.", "tower"),
            ("https://media.example.com/item?key=abc", "example"),
            ("smb://alice:secret@nas/share", "alice"),
            ("alice@nas refused", "alice"),
            ("login alice rejected", "alice"),
            ("user=alice rejected", "alice"),
        ];
        let modules = TEXT_MODULES.into_iter().chain([
            "stream",
            "file",
            "ffmpeg",
            "ffmpeg/demuxer",
            "cplayer",
        ]);
        for module in modules {
            for (text, secret) in private {
                let written = line(module, text);
                assert!(!written.contains(secret), "{written}");
            }
        }
        // A bare word looks like any other, so outside decoding and output
        // modules nothing of a message is kept.
        for module in ["stream", "file", "ffmpeg", "ffmpeg/demuxer", "cplayer"] {
            assert_eq!(
                line(module, "alice"),
                format!("mpv {module}: (text withheld)")
            );
        }
    }

    #[test]
    fn codec_names_and_versions_stay_readable() {
        let text = "Could not start c2.qti.hevc.decoder (status = -12), profile 5.1.";
        assert_eq!(line("vd", text), format!("mpv vd: {text}"));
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
