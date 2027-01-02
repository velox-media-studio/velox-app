//! Player configuration and deterministic `libmpv` option mapping.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Platform whose initial `libmpv` options should be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayerPlatform {
    Ios,
    Macos,
    Tvos,
    Android,
    Windows,
    Linux,
    HarmonyOs,
}

/// Hardware decoding preference.
///
/// `None` in [`PlayerConfig::hwdec`] means "use the platform default" from
/// [`platform_defaults`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HwDecodeMode {
    /// Hardware decode with automatic software fallback (`auto-safe`).
    AutoSafe,
    /// Copy-back hardware decode (`auto-copy-safe`) for filter compatibility.
    AutoCopySafe,
    /// Software decoding only (`no`).
    SoftwareOnly,
    /// Apple VideoToolbox (`videotoolbox`).
    VideoToolbox,
    /// Android MediaCodec with copy-back (`mediacodec,mediacodec-copy`).
    MediaCodecCopy,
    /// Windows Direct3D 11 VA (`d3d11va`).
    D3d11va,
}

impl HwDecodeMode {
    /// Returns the `libmpv` option value for this mode.
    pub fn as_mpv_value(self) -> &'static str {
        match self {
            Self::AutoSafe => "auto-safe",
            Self::AutoCopySafe => "auto-copy-safe",
            Self::SoftwareOnly => "no",
            Self::VideoToolbox => "videotoolbox",
            Self::MediaCodecCopy => "mediacodec,mediacodec-copy",
            Self::D3d11va => "d3d11va",
        }
    }
}

/// Speaker output mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AudioOutputMode {
    /// Preserve the system/file channel layout (`audio-channels=auto-safe`).
    Auto,
    /// Downmix to stereo (`audio-channels=stereo`).
    Stereo,
    /// Bitstream passthrough (`audio-spdif=ac3,eac3,dts,dts-hd,truehd`).
    Passthrough,
}

/// Subtitle rendering preferences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleConfig {
    /// Font family passed as `sub-font`.
    pub font_family: String,
    /// Font size passed as `sub-font-size`.
    pub font_size: u32,
    /// Whether ASS/SSA styles are overridden (`sub-ass-override=force`).
    pub ass_override: bool,
    /// Preferred subtitle languages, joined into `slang` when non-empty.
    pub preferred_languages: Vec<String>,
}

/// The default subtitle font on Apple platforms, made for Chinese, Japanese,
/// and Korean text.
const APPLE_CJK_FONT: &str = "PingFang SC";
/// The default on Apple platforms for every other language. PingFang lacks
/// some accented letters or draws them its own way, and the font the system
/// puts in their place does not match the size of the letters beside them.
const APPLE_LATIN_FONT: &str = "Helvetica Neue";
/// `sub-scale` factor that draws capitals in [`APPLE_LATIN_FONT`] as tall as in
/// [`APPLE_CJK_FONT`], measured in pictures drawn by the player.
const APPLE_LATIN_SCALE: f64 = 0.83;

/// The font of text subtitles, and what `sub-scale` is multiplied by so that
/// the text keeps its size in that font.
#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleFont {
    pub family: String,
    pub scale: f64,
}

impl SubtitleFont {
    /// A font used at its own size.
    pub fn named(family: impl Into<String>) -> Self {
        Self {
            family: family.into(),
            scale: 1.0,
        }
    }
}

/// The subtitle font to use where the user chose none. `language` is that of
/// the shown subtitle; without one the first preferred language stands for it.
///
/// Only Apple platforms choose by language, and only while the configured font
/// is their default: another one is a choice and stays as it is.
pub fn subtitle_font(
    platform: PlayerPlatform,
    subtitle: &SubtitleConfig,
    language: Option<&str>,
) -> SubtitleFont {
    let configured = SubtitleFont::named(subtitle.font_family.clone());
    let apple = matches!(
        platform,
        PlayerPlatform::Ios | PlayerPlatform::Macos | PlayerPlatform::Tvos
    );
    if !apple || subtitle.font_family != APPLE_CJK_FONT {
        return configured;
    }
    let preferred = subtitle.preferred_languages.first().map(String::as_str);
    let Some(language) = language.or(preferred) else {
        return configured;
    };
    let primary = language
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or_default();
    let cjk = ["zh", "chi", "zho", "cmn", "yue", "ja", "jpn", "ko", "kor"];
    if cjk.iter().any(|code| primary.eq_ignore_ascii_case(code)) {
        return configured;
    }
    SubtitleFont {
        family: APPLE_LATIN_FONT.to_string(),
        scale: APPLE_LATIN_SCALE,
    }
}

impl Default for SubtitleConfig {
    fn default() -> Self {
        Self {
            font_family: APPLE_CJK_FONT.to_string(),
            font_size: 46,
            ass_override: false,
            preferred_languages: Vec::new(),
        }
    }
}

/// High-level player configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerConfig {
    /// Target platform. Platform-specific initial options come from
    /// [`platform_defaults`].
    pub platform: PlayerPlatform,
    /// Optional hardware decoding override; `None` uses the platform default.
    pub hwdec: Option<HwDecodeMode>,
    /// Audio output mode. Defaults to [`AudioOutputMode::Auto`].
    pub audio_mode: AudioOutputMode,
    /// Enables `target-colorspace-hint`.
    pub enable_hdr_passthrough: bool,
    /// Lets the player measure the peak of each frame (`hdr-compute-peak`).
    /// Apple platforms leave it off while HDR is passed through, whatever this
    /// says: see [`PlayerConfig::to_mpv_options`].
    pub hdr_compute_peak: bool,
    /// `cache-secs` value.
    pub cache_secs: u32,
    /// `demuxer-max-bytes` value in MiB.
    pub demuxer_max_bytes_mb: u32,
    /// `alang` preference list. Empty by default so mpv picks the file's own
    /// default audio track.
    pub preferred_audio_languages: Vec<String>,
    /// Keep the tracks and delays the user chooses and use them again. When
    /// off, nothing is kept or applied, and what was kept stays.
    pub remember_tracks: bool,
    /// Draw with Metal where `libmpv` has it, and with MoltenVK otherwise.
    /// Only iOS and macOS read it, and only when the player is created. On by
    /// default.
    #[serde(default = "metal_by_default")]
    pub prefer_metal: bool,
    /// Subtitle rendering preferences.
    pub subtitle: SubtitleConfig,
}

fn metal_by_default() -> bool {
    true
}

/// Default platform name for the current compile target.
pub fn default_platform() -> PlayerPlatform {
    #[cfg(target_os = "ios")]
    {
        PlayerPlatform::Ios
    }
    #[cfg(target_os = "macos")]
    {
        PlayerPlatform::Macos
    }
    #[cfg(target_os = "tvos")]
    {
        PlayerPlatform::Tvos
    }
    #[cfg(target_os = "android")]
    {
        PlayerPlatform::Android
    }
    #[cfg(target_os = "windows")]
    {
        PlayerPlatform::Windows
    }
    #[cfg(target_env = "ohos")]
    {
        PlayerPlatform::HarmonyOs
    }
    #[cfg(not(any(
        target_os = "ios",
        target_os = "macos",
        target_os = "tvos",
        target_os = "android",
        target_os = "windows",
        target_env = "ohos"
    )))]
    {
        PlayerPlatform::Linux
    }
}

/// Central table of initial platform-specific `libmpv` options.
///
/// Window/surface integration options are expected to change here when the
/// native render surface is wired up.
pub fn platform_defaults(platform: PlayerPlatform) -> BTreeMap<String, String> {
    let mut opts = BTreeMap::new();
    opts.insert("vo".into(), "gpu-next".into());

    match platform {
        PlayerPlatform::Ios => {
            embedded_player_defaults(&mut opts);
            opts.insert("gpu-api".into(), "vulkan".into());
            opts.insert("gpu-context".into(), "moltenvk".into());
            opts.insert("hwdec".into(), "videotoolbox".into());
            opts.insert("ao".into(), "audiounit".into());
            // audiounit sets up its own AVAudioSession. Exclusive mode makes
            // the session non-mixable, which future lock-screen controls and
            // interruption handling rely on.
            opts.insert("audio-exclusive".into(), "yes".into());
            opts.insert("sub-font".into(), "PingFang SC".into());
        }
        PlayerPlatform::Macos => {
            embedded_player_defaults(&mut opts);
            opts.insert("gpu-api".into(), "vulkan".into());
            opts.insert("gpu-context".into(), "moltenvk".into());
            opts.insert("hwdec".into(), "videotoolbox".into());
            opts.insert("ao".into(), "coreaudio".into());
            // Never enable audio-exclusive on macOS: it would take exclusive
            // ownership of the sound card instead of mixing with other apps.
            opts.insert("sub-font".into(), "PingFang SC".into());
        }
        PlayerPlatform::Tvos => {
            embedded_player_defaults(&mut opts);
            opts.insert("gpu-api".into(), "vulkan".into());
            opts.insert("gpu-context".into(), "moltenvk".into());
            opts.insert("hwdec".into(), "videotoolbox".into());
            opts.insert("ao".into(), "audiounit".into());
            opts.insert("audio-exclusive".into(), "yes".into());
            opts.insert("sub-font".into(), "PingFang SC".into());
        }
        PlayerPlatform::Android => {
            opts.insert("gpu-context".into(), "android".into());
            opts.insert("hwdec".into(), "mediacodec,mediacodec-copy".into());
            opts.insert("ao".into(), "audiotrack".into());
            opts.insert("sub-font".into(), "Noto Sans CJK SC".into());
        }
        PlayerPlatform::Windows => {
            embedded_player_defaults(&mut opts);
            opts.insert("gpu-api".into(), "d3d11".into());
            opts.insert("gpu-context".into(), "d3d11".into());
            // DirectComposition DXGI swapchain (mpv 0.41+) bound to WinUI 3
            // SwapChainPanel for true 10-bit PQ HDR + Dolby Vision RPU under
            // translucent XAML controls.
            opts.insert("d3d11-output-mode".into(), "composition".into());
            opts.insert("d3d11-output-csp".into(), "auto".into());
            opts.insert("hwdec".into(), "d3d11va".into());
            opts.insert("ao".into(), "wasapi".into());
            opts.insert("sub-font".into(), "Microsoft YaHei UI".into());
        }
        PlayerPlatform::Linux => {
            opts.insert("hwdec".into(), "auto-safe".into());
            opts.insert("sub-font".into(), "Noto Sans CJK SC".into());
        }
        PlayerPlatform::HarmonyOs => {
            embedded_player_defaults(&mut opts);
            opts.insert("gpu-api".into(), "vulkan".into());
            opts.insert("gpu-context".into(), "ohos".into());
            opts.insert("hwdec".into(), "auto-safe".into());
            opts.insert("ao".into(), "ohaudio".into());
            opts.insert("sub-font".into(), "HarmonyOS Sans SC".into());
        }
    }

    opts
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self::for_platform(default_platform())
    }
}

impl PlayerConfig {
    /// Builds the initial configuration for a platform.
    ///
    /// Platform-specific option values are centralized in [`platform_defaults`].
    pub fn for_platform(platform: PlayerPlatform) -> Self {
        let defaults = platform_defaults(platform);
        let font_family = defaults
            .get("sub-font")
            .cloned()
            .unwrap_or_else(|| SubtitleConfig::default().font_family);
        Self {
            platform,
            hwdec: None,
            audio_mode: AudioOutputMode::Auto,
            enable_hdr_passthrough: true,
            hdr_compute_peak: true,
            // Quiet stretches build up what carries a slow link through busy
            // ones; the bytes bound the memory.
            cache_secs: 180,
            demuxer_max_bytes_mb: match platform {
                PlayerPlatform::Macos => 256,
                // An iPad can take 256 too, and the app says so: the core
                // cannot tell it from an iPhone.
                _ => 128,
            },
            preferred_audio_languages: Vec::new(),
            remember_tracks: true,
            prefer_metal: metal_by_default(),
            subtitle: SubtitleConfig {
                font_family,
                ..SubtitleConfig::default()
            },
        }
    }

    /// Converts high-level player config into deterministic `libmpv`
    /// key/value options.
    ///
    /// Callers must apply the returned options with `set_option` before
    /// `mpv_initialize`, or with `set_property_string` after initialization.
    pub fn to_mpv_options(&self) -> BTreeMap<String, String> {
        let mut opts = platform_defaults(self.platform);

        if self.prefer_metal && matches!(self.platform, PlayerPlatform::Ios | PlayerPlatform::Macos)
        {
            // `gpu-api=vulkan` would filter `metal` out. MoltenVK stays as the
            // second choice for when Metal does not start.
            opts.insert("gpu-api".into(), "auto".into());
            opts.insert("gpu-context".into(), "metal,moltenvk".into());
        }

        if let Some(hwdec) = self.hwdec {
            opts.insert("hwdec".into(), hwdec.as_mpv_value().into());
        }

        opts.insert(
            "target-colorspace-hint".into(),
            yes_no(self.enable_hdr_passthrough),
        );
        opts.insert("tone-mapping".into(), "auto".into());
        // Passed through, the picture must carry the file's own values and the
        // system fits them to the screen. Measuring the peak darkens them first
        // (a 1000 nit white left as 850), so it is only for converting to SDR.
        // Only the Apple platforms have been measured.
        let passed_through = self.enable_hdr_passthrough
            && matches!(
                self.platform,
                PlayerPlatform::Ios | PlayerPlatform::Macos | PlayerPlatform::Tvos
            );
        opts.insert(
            "hdr-compute-peak".into(),
            yes_no(self.hdr_compute_peak && !passed_through),
        );
        opts.insert("video-sync".into(), "audio".into());

        match self.audio_mode {
            AudioOutputMode::Auto => {
                opts.insert("audio-channels".into(), "auto-safe".into());
                opts.insert("audio-normalize-downmix".into(), "no".into());
                opts.insert("audio-spdif".into(), String::new());
            }
            AudioOutputMode::Stereo => {
                opts.insert("audio-channels".into(), "stereo".into());
                opts.insert("audio-normalize-downmix".into(), "yes".into());
                opts.insert("audio-spdif".into(), String::new());
            }
            AudioOutputMode::Passthrough => {
                opts.insert("audio-channels".into(), "auto-safe".into());
                opts.insert("audio-normalize-downmix".into(), "no".into());
                opts.insert("audio-spdif".into(), "ac3,eac3,dts,dts-hd,truehd".into());
            }
        }

        opts.insert("sub-ass".into(), "yes".into());
        opts.insert(
            "sub-ass-override".into(),
            // `scale` keeps the colours and fonts of styled subtitles but lets
            // size and position apply; `no` would ignore those too.
            if self.subtitle.ass_override {
                "force".into()
            } else {
                "scale".into()
            },
        );
        // mpv strips a second styled subtitle to plain text by default. With
        // `scale` its styles and effects are drawn, ordinary dialogue still
        // goes to the top, and lines the file positions stay where it put them.
        opts.insert(
            "secondary-sub-ass-override".into(),
            if self.subtitle.ass_override {
                "strip".into()
            } else {
                "scale".into()
            },
        );
        // libass keeps drawn bitmaps for later frames, by default up to about
        // 200 MB per subtitle. Phones and tablets are short of memory. With
        // 48 MiB, heavily animated samples drew as fast as with the default,
        // and the process peaked 150 to 240 MB lower (measured on a Mac).
        if matches!(
            self.platform,
            PlayerPlatform::Ios | PlayerPlatform::Android | PlayerPlatform::HarmonyOs
        ) {
            opts.insert("sub-bitmap-max-size".into(), "48".into());
        }
        opts.insert("sub-font".into(), self.subtitle.font_family.clone());
        opts.insert("sub-font-size".into(), self.subtitle.font_size.to_string());
        // Apps draw controls over the black bars around the video, or crop
        // them, so text subtitles stay inside the picture and are sized by its
        // height instead of the window's.
        opts.insert("sub-use-margins".into(), "no".into());
        opts.insert("sub-scale-with-window".into(), "no".into());
        opts.insert("embeddedfonts".into(), "yes".into());
        // The player starts with it off; the picture settings start at auto,
        // which filters only frames marked interlaced.
        opts.insert("deinterlace".into(), "auto".into());
        // The session looks for the files that go with a video. A player that
        // looks too lists the whole folder on every load, and while it does,
        // the commands behind that load wait.
        opts.insert("sub-auto".into(), "no".into());
        opts.insert("audio-file-auto".into(), "no".into());
        opts.insert("cover-art-auto".into(), "no".into());

        opts.insert("alang".into(), self.preferred_audio_languages.join(","));
        opts.insert("slang".into(), self.subtitle.preferred_languages.join(","));

        opts.insert("cache".into(), "auto".into());
        opts.insert("cache-secs".into(), self.cache_secs.to_string());
        opts.insert(
            "demuxer-max-bytes".into(),
            format!("{}MiB", self.demuxer_max_bytes_mb),
        );
        // Data already played would otherwise take over the unused part of the
        // forward buffer, so memory keeps growing for as long as a file plays.
        opts.insert("demuxer-donate-buffer".into(), "no".into());
        // Enough that jumping back a few seconds rarely reads the network again.
        opts.insert("demuxer-max-back-bytes".into(), "32MiB".into());
        opts.insert("keep-open".into(), "yes".into());
        opts.insert("keep-open-pause".into(), "no".into());
        opts.insert(
            "reset-on-next-file".into(),
            "audio-delay,sub-delay,secondary-sid,aid,sid,vid".into(),
        );

        opts
    }
}

/// Options shared by embedded native-UI targets where `libmpv` renders into a
/// host-owned surface (`CAMetalLayer`, WinUI 3 `SwapChainPanel`, `OHNativeWindow`)
/// rather than opening its own interactive window.
fn embedded_player_defaults(opts: &mut BTreeMap<String, String>) {
    opts.insert("config".into(), "no".into());
    opts.insert("terminal".into(), "no".into());
    opts.insert("idle".into(), "yes".into());
    // Keep the video output surface alive across file changes so opening the
    // next file does not tear down and rebuild the swapchain.
    opts.insert("force-window".into(), "yes".into());
    opts.insert("input-default-bindings".into(), "no".into());
    opts.insert("input-vo-keyboard".into(), "no".into());
    opts.insert("background-color".into(), "#000000".into());
    opts.insert("keepaspect".into(), "yes".into());
}

/// Extra `libmpv` options for native Linux Wayland HDR (`wp_color_management_v1`,
/// BT.2020 PQ/HLG + Dolby Vision RPU via `vo=gpu-next` and `waylandvk`).
///
/// The second element of each tuple indicates whether the option is optional
/// (best-effort for mpv 0.40+ builds, e.g. `target-colorspace-hint-mode`).
pub fn linux_wayland_hdr_options() -> Vec<(&'static str, &'static str, bool)> {
    vec![
        ("config", "no", false),
        ("terminal", "no", false),
        ("idle", "yes", false),
        ("force-window", "yes", false),
        ("input-default-bindings", "no", false),
        ("input-vo-keyboard", "no", false),
        ("background-color", "#000000", false),
        ("keepaspect", "yes", false),
        ("gpu-api", "vulkan", false),
        ("gpu-context", "waylandvk", false),
        ("target-colorspace-hint", "yes", false),
        ("target-colorspace-hint-mode", "target", true),
    ]
}

/// Extra `libmpv` options for Linux X11 embedded fallback (`--wid` + `x11vk`,
/// retaining `libplacebo` HDR and Dolby Vision RPU tone mapping to SDR).
pub fn linux_x11_options() -> Vec<(&'static str, &'static str, bool)> {
    vec![
        ("config", "no", false),
        ("terminal", "no", false),
        ("idle", "yes", false),
        ("force-window", "yes", false),
        ("input-default-bindings", "no", false),
        ("input-vo-keyboard", "no", false),
        ("background-color", "#000000", false),
        ("keepaspect", "yes", false),
        ("gpu-api", "vulkan", false),
        ("gpu-context", "x11vk", false),
    ]
}

fn yes_no(v: bool) -> String {
    if v {
        "yes".into()
    } else {
        "no".into()
    }
}

#[cfg(test)]
mod peak_tests {
    use super::*;

    fn peak(platform: PlayerPlatform, passthrough: bool, wanted: bool) -> String {
        let mut config = PlayerConfig::for_platform(platform);
        config.enable_hdr_passthrough = passthrough;
        config.hdr_compute_peak = wanted;
        config.to_mpv_options()["hdr-compute-peak"].clone()
    }

    #[test]
    fn apple_platforms_measure_the_peak_only_when_converting() {
        use PlayerPlatform::{Ios, Macos, Tvos};
        for platform in [Ios, Macos, Tvos] {
            assert_eq!(peak(platform, true, true), "no");
            assert_eq!(peak(platform, false, true), "yes");
            assert_eq!(peak(platform, false, false), "no");
        }
    }

    #[test]
    fn other_platforms_follow_the_config() {
        use PlayerPlatform::{Android, HarmonyOs, Linux, Windows};
        for platform in [Android, Windows, Linux, HarmonyOs] {
            for passthrough in [true, false] {
                assert_eq!(peak(platform, passthrough, true), "yes");
                assert_eq!(peak(platform, passthrough, false), "no");
            }
        }
    }
}

#[cfg(test)]
mod read_ahead_tests {
    use super::*;

    #[test]
    fn reads_three_minutes_ahead_on_network_media() {
        assert_eq!(PlayerConfig::default().cache_secs, 180);
        let bytes = |platform| PlayerConfig::for_platform(platform).demuxer_max_bytes_mb;
        assert_eq!(bytes(PlayerPlatform::Ios), 128);
        assert_eq!(bytes(PlayerPlatform::Macos), 256);
    }
}

#[cfg(test)]
mod second_subtitle_tests {
    use super::*;

    #[test]
    fn the_second_subtitle_keeps_its_styles_unless_styles_are_overridden() {
        let mut config = PlayerConfig::default();
        let value =
            |config: &PlayerConfig| config.to_mpv_options()["secondary-sub-ass-override"].clone();
        assert_eq!(value(&config), "scale");
        config.subtitle.ass_override = true;
        assert_eq!(value(&config), "strip");
    }
}

#[cfg(test)]
mod subtitle_cache_tests {
    use super::*;

    #[test]
    fn only_phones_and_tablets_limit_the_subtitle_cache() {
        use PlayerPlatform::{Android, HarmonyOs, Ios, Linux, Macos, Tvos, Windows};
        let limit = |platform| {
            let options = PlayerConfig::for_platform(platform).to_mpv_options();
            options.get("sub-bitmap-max-size").cloned()
        };
        for platform in [Ios, Android, HarmonyOs] {
            assert_eq!(limit(platform).as_deref(), Some("48"));
        }
        for platform in [Macos, Tvos, Windows, Linux] {
            assert_eq!(limit(platform), None);
        }
    }
}
