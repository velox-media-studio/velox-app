use velox_player::adjust::{
    placed_properties, PictureSettings, SubtitlePlacement, SubtitleStyle, VideoFit,
};
use velox_player::config::{
    platform_defaults, subtitle_font, AudioOutputMode, HwDecodeMode, PlayerConfig, PlayerPlatform,
    SubtitleConfig, SubtitleFont,
};
use velox_player::state::*;

const TRACK_JSON: &str = r#"[
  {"id":1,"type":"video","codec":"hevc","codec-profile":"Main 10","selected":true,
   "demux-w":3840,"demux-h":2160,"demux-fps":23.976,"demux-rotation":90,
   "dolby-vision-profile":5},
  {"id":2,"type":"audio","lang":"eng","title":"Atmos","codec":"truehd",
   "codec-profile":"Atmos","demux-channel-count":8,"demux-channels":"7.1","selected":true,"default":true},
  {"id":3,"type":"sub","lang":"zho","title":"Chinese","codec":"subrip",
   "external":true,"selected":true,"main-selection":0,"hearing-impaired":true},
  {"id":4,"type":"sub","lang":"eng","title":"English","codec":"subrip",
   "external":true,"selected":true,"main-selection":1}
]"#;

#[test]
fn platform_defaults_cover_all_platforms() {
    let ios = platform_defaults(PlayerPlatform::Ios);
    assert_eq!(ios.get("gpu-api").map(String::as_str), Some("vulkan"));
    assert_eq!(ios.get("gpu-context").map(String::as_str), Some("moltenvk"));
    assert_eq!(ios.get("hwdec").map(String::as_str), Some("videotoolbox"));
    assert_eq!(ios.get("ao").map(String::as_str), Some("audiounit"));
    assert_eq!(ios.get("audio-exclusive").map(String::as_str), Some("yes"));
    assert_eq!(ios.get("config").map(String::as_str), Some("no"));
    assert_eq!(ios.get("terminal").map(String::as_str), Some("no"));
    assert_eq!(ios.get("idle").map(String::as_str), Some("yes"));
    assert_eq!(ios.get("force-window").map(String::as_str), Some("yes"));
    assert_eq!(ios.get("sub-font").map(String::as_str), Some("PingFang SC"));

    let mac = platform_defaults(PlayerPlatform::Macos);
    assert_eq!(mac.get("ao").map(String::as_str), Some("coreaudio"));
    assert_eq!(mac.get("gpu-context").map(String::as_str), Some("moltenvk"));
    assert!(!mac.contains_key("audio-exclusive"));

    let android = platform_defaults(PlayerPlatform::Android);
    assert_eq!(
        android.get("gpu-context").map(String::as_str),
        Some("android")
    );
    assert_eq!(
        android.get("hwdec").map(String::as_str),
        Some("mediacodec,mediacodec-copy")
    );
    assert_eq!(android.get("ao").map(String::as_str), Some("audiotrack"));
    assert_eq!(
        android.get("sub-font").map(String::as_str),
        Some("Noto Sans CJK SC")
    );

    let tvos = platform_defaults(PlayerPlatform::Tvos);
    assert_eq!(tvos.get("gpu-api").map(String::as_str), Some("vulkan"));
    assert_eq!(
        tvos.get("gpu-context").map(String::as_str),
        Some("moltenvk")
    );
    assert_eq!(tvos.get("hwdec").map(String::as_str), Some("videotoolbox"));
    assert_eq!(tvos.get("ao").map(String::as_str), Some("audiounit"));

    let windows = platform_defaults(PlayerPlatform::Windows);
    assert_eq!(windows.get("gpu-api").map(String::as_str), Some("d3d11"));
    assert_eq!(
        windows.get("gpu-context").map(String::as_str),
        Some("d3d11")
    );
    assert_eq!(
        windows.get("d3d11-output-mode").map(String::as_str),
        Some("composition")
    );
    assert_eq!(
        windows.get("d3d11-output-csp").map(String::as_str),
        Some("auto")
    );
    assert_eq!(windows.get("hwdec").map(String::as_str), Some("d3d11va"));
    assert_eq!(windows.get("ao").map(String::as_str), Some("wasapi"));
    assert_eq!(
        windows.get("sub-font").map(String::as_str),
        Some("Microsoft YaHei UI")
    );

    let linux = platform_defaults(PlayerPlatform::Linux);
    assert_eq!(linux.get("hwdec").map(String::as_str), Some("auto-safe"));
    assert!(!linux.contains_key("ao"));
    assert!(!linux.contains_key("gpu-api"));

    let wayland_opts = velox_player::linux_wayland_hdr_options();
    assert!(wayland_opts.contains(&("gpu-context", "waylandvk", false)));
    assert!(wayland_opts.contains(&("target-colorspace-hint", "yes", false)));
    assert!(wayland_opts.contains(&("target-colorspace-hint-mode", "target", true)));

    let x11_opts = velox_player::linux_x11_options();
    assert!(x11_opts.contains(&("gpu-context", "x11vk", false)));

    let ohos = platform_defaults(PlayerPlatform::HarmonyOs);
    assert_eq!(ohos.get("gpu-api").map(String::as_str), Some("vulkan"));
    assert_eq!(ohos.get("gpu-context").map(String::as_str), Some("ohos"));
    assert_eq!(ohos.get("ao").map(String::as_str), Some("ohaudio"));

    for platform in [
        PlayerPlatform::Ios,
        PlayerPlatform::Macos,
        PlayerPlatform::Tvos,
        PlayerPlatform::Android,
        PlayerPlatform::Windows,
        PlayerPlatform::Linux,
        PlayerPlatform::HarmonyOs,
    ] {
        let cfg = PlayerConfig::for_platform(platform);
        let opts = cfg.to_mpv_options();
        assert_eq!(opts.get("vo").map(String::as_str), Some("gpu-next"));
        assert_eq!(
            opts.get("target-colorspace-hint").map(String::as_str),
            Some("yes")
        );
        let apple = matches!(
            platform,
            PlayerPlatform::Ios | PlayerPlatform::Macos | PlayerPlatform::Tvos
        );
        assert_eq!(
            opts.get("hdr-compute-peak").map(String::as_str),
            Some(if apple { "no" } else { "yes" })
        );
        assert_eq!(opts.get("cache").map(String::as_str), Some("auto"));
        assert_eq!(opts.get("deinterlace").map(String::as_str), Some("auto"));
        let picture = crate::PictureSettings::default().properties();
        assert!(picture.contains(&("deinterlace", "auto".to_string())));
        assert_eq!(opts.get("keep-open").map(String::as_str), Some("yes"));
        assert_eq!(opts.get("keep-open-pause").map(String::as_str), Some("no"));
        assert_eq!(
            opts.get("reset-on-next-file").map(String::as_str),
            Some("audio-delay,sub-delay,secondary-sid,aid,sid,vid")
        );
        assert_eq!(opts.get("alang").map(String::as_str), Some(""));
        assert_eq!(opts.get("slang").map(String::as_str), Some(""));
        assert_eq!(
            opts.get("audio-channels").map(String::as_str),
            Some("auto-safe")
        );
    }
}

#[test]
fn audio_modes_and_preferences_become_options() {
    let mut cfg = PlayerConfig::for_platform(PlayerPlatform::Android);
    cfg.audio_mode = AudioOutputMode::Stereo;
    cfg.hwdec = Some(HwDecodeMode::SoftwareOnly);
    let opts = cfg.to_mpv_options();
    assert_eq!(
        opts.get("audio-channels").map(String::as_str),
        Some("stereo")
    );
    assert_eq!(
        opts.get("audio-normalize-downmix").map(String::as_str),
        Some("yes")
    );
    assert_eq!(opts.get("hwdec").map(String::as_str), Some("no"));

    cfg.audio_mode = AudioOutputMode::Passthrough;
    cfg.preferred_audio_languages = vec!["jpn".into()];
    cfg.subtitle.font_family = "Custom Font".into();
    let opts = cfg.to_mpv_options();
    assert_eq!(
        opts.get("audio-spdif").map(String::as_str),
        Some("ac3,eac3,dts,dts-hd,truehd")
    );
    assert_eq!(opts.get("alang").map(String::as_str), Some("jpn"));
    assert_eq!(
        opts.get("sub-font").map(String::as_str),
        Some("Custom Font")
    );
}

#[test]
fn subtitle_languages_default_empty() {
    let cfg = PlayerConfig::for_platform(PlayerPlatform::Linux);
    assert!(cfg.subtitle.preferred_languages.is_empty());
    let opts = cfg.to_mpv_options();
    assert_eq!(opts.get("slang").map(String::as_str), Some(""));
}

#[test]
fn sub_auto_is_disabled_in_config_options() {
    let options = PlayerConfig::default().to_mpv_options();
    for name in ["sub-auto", "audio-file-auto", "cover-art-auto"] {
        assert_eq!(options.get(name).map(String::as_str), Some("no"), "{name}");
    }
}

#[test]
fn what_was_played_does_not_fill_the_forward_buffer() {
    let opts = PlayerConfig::for_platform(PlayerPlatform::Linux).to_mpv_options();
    for (name, value) in [
        ("demuxer-max-bytes", "128MiB"),
        ("demuxer-max-back-bytes", "32MiB"),
        ("demuxer-donate-buffer", "no"),
    ] {
        assert_eq!(opts.get(name).map(String::as_str), Some(value), "{name}");
    }
}

#[test]
fn subtitle_placement_is_merged_with_the_picture_and_the_style() {
    let value = |fit, below_picture, scale_percent, graphic, name: &str| {
        let picture = PictureSettings {
            fit,
            ..Default::default()
        };
        let style = SubtitleStyle {
            size_percent: 150,
            ..Default::default()
        };
        let placement = SubtitlePlacement {
            below_picture,
            scale_percent,
            ..Default::default()
        };
        let properties = placed_properties(
            &picture,
            &style,
            placement,
            &SubtitleFont::named("font"),
            graphic,
        );
        let mut found = properties.iter().filter(|(n, _)| *n == name);
        let value = found.next().map(|(_, v)| v.clone()).unwrap();
        assert!(found.next().is_none(), "{name} is set twice");
        value
    };
    use VideoFit::{Fill, Fit};
    for (name, off, below, fill) in [
        ("video-align-y", "0", "-1", "0"),
        ("sub-use-margins", "no", "yes", "yes"),
        ("sub-ass-force-margins", "no", "yes", "no"),
        ("sub-scale-with-window", "no", "no", "yes"),
    ] {
        assert_eq!(value(Fit, false, 100, false, name), off, "{name}");
        assert_eq!(value(Fit, true, 100, false, name), below, "{name}");
        assert_eq!(value(Fill, true, 100, false, name), fill, "{name}");
    }
    assert_eq!(value(Fit, true, 200, false, "sub-scale"), "3.00");
    assert_eq!(value(Fill, false, 50, false, "sub-scale"), "0.75");
    assert_eq!(value(Fit, true, 200, true, "sub-scale"), "1.50");

    for (scale_percent, valid) in [(49, false), (50, true), (400, true), (401, false)] {
        let placement = SubtitlePlacement {
            scale_percent,
            ..Default::default()
        };
        assert_eq!(
            placement.invalid_field().is_none(),
            valid,
            "{scale_percent}"
        );
    }
}

#[test]
fn the_picture_can_stay_on_top_with_the_subtitles_on_it() {
    let properties = |fit, below_picture| {
        let picture = PictureSettings {
            fit,
            ..Default::default()
        };
        let placement = SubtitlePlacement {
            below_picture,
            picture_on_top: true,
            ..Default::default()
        };
        let style = SubtitleStyle::default();
        let properties = placed_properties(
            &picture,
            &style,
            placement,
            &SubtitleFont::named("font"),
            false,
        );
        ["video-align-y", "sub-use-margins", "sub-ass-force-margins"].map(|name| {
            let mut found = properties.iter().filter(|(n, _)| *n == name);
            let value = found.next().map(|(_, v)| v.clone()).unwrap();
            assert!(found.next().is_none(), "{name} is set twice");
            value
        })
    };
    assert_eq!(properties(VideoFit::Fit, false), ["-1", "no", "no"]);
    assert_eq!(properties(VideoFit::Fit, true), ["-1", "yes", "yes"]);
    // Filling places the text by the window, whatever the layout asks.
    assert_eq!(properties(VideoFit::Fill, false), ["0", "yes", "no"]);
}

#[test]
fn controls_lift_subtitles_without_lowering_the_users_position() {
    let position = |lift, min_lift| {
        let style = SubtitleStyle {
            lift,
            ..Default::default()
        };
        let placement = SubtitlePlacement {
            min_lift,
            ..Default::default()
        };
        let picture = PictureSettings::default();
        let properties = placed_properties(
            &picture,
            &style,
            placement,
            &SubtitleFont::named("font"),
            false,
        );
        let mut found = properties.iter().filter(|(n, _)| *n == "sub-pos");
        let value = found.next().map(|(_, v)| v.clone()).unwrap();
        assert!(found.next().is_none(), "sub-pos is set twice");
        value
    };
    assert_eq!(position(0, 0.0), "100");
    assert_eq!(position(0, 30.5), "69.5");
    assert_eq!(position(40, 30.0), "60");
    assert_eq!(position(10, 30.0), "70");
    for (min_lift, valid) in [
        (100.0, true),
        (100.5, false),
        (-1.0, false),
        (f64::NAN, false),
    ] {
        let placement = SubtitlePlacement {
            min_lift,
            ..Default::default()
        };
        assert_eq!(placement.invalid_field().is_none(), valid, "{min_lift}");
    }
}

#[test]
fn reset_on_next_file_resets_aid_and_sid() {
    let opts = PlayerConfig::for_platform(PlayerPlatform::Linux).to_mpv_options();
    assert_eq!(
        opts.get("reset-on-next-file").map(String::as_str),
        Some("audio-delay,sub-delay,secondary-sid,aid,sid,vid")
    );
}

#[test]
fn error_codes_map_to_categories_and_keep_text() {
    for (code, kind) in [
        (-13, PlayerErrorKind::SourceUnavailable),
        (-17, PlayerErrorKind::UnsupportedFormat),
        (-16, PlayerErrorKind::UnsupportedFormat),
        (-14, PlayerErrorKind::AudioOutput),
        (-15, PlayerErrorKind::VideoOutput),
        (-2, PlayerErrorKind::Other),
        (-1, PlayerErrorKind::Other),
    ] {
        let error = error_from_mpv(code);
        assert_eq!((error.kind, error.code), (kind, code));
        assert!(!error.message.is_empty());
    }
}

#[test]
fn parses_tracks_chapters_video_and_secondary_subtitle() {
    let chapters =
        parse_chapter_list(r#"[{"title":"Intro","time":0.0},{"title":"Part 1","time":90.5}]"#)
            .unwrap();
    assert_eq!(
        chapters,
        vec![
            Chapter {
                title: Some("Intro".into()),
                start_ms: 0
            },
            Chapter {
                title: Some("Part 1".into()),
                start_ms: 90_500
            }
        ]
    );

    let params =
        parse_video_params(r#"{"w":3840,"h":2160,"rotate":90,"gamma":"pq","primaries":"bt.2020"}"#)
            .unwrap();
    let tracks = parse_track_list(TRACK_JSON).unwrap();
    let video = derive_video_info(&tracks, &params, Some(23.976));
    assert_eq!(
        (video.width, video.height, video.rotation),
        (3840, 2160, 90)
    );
    assert_eq!(video.fps, Some(23.976));
    assert_eq!(video.hdr, HdrType::DolbyVision);
    assert_eq!(selected_audio(&tracks), Some(2));
    assert_eq!(selected_subtitle(&tracks), Some(3));
    assert_eq!(selected_secondary_subtitle(&tracks), Some(4));

    let video = &tracks[0];
    assert_eq!(video.codec_profile.as_deref(), Some("Main 10"));
    assert_eq!(video.width, Some(3840));
    assert_eq!(video.height, Some(2160));
    assert_eq!(video.fps, Some(23.976));
    assert_eq!(video.dolby_vision_profile, Some(5));

    let audio = &tracks[1];
    assert_eq!(audio.channels, Some(8));
    assert_eq!(audio.channel_layout.as_deref(), Some("7.1"));

    let sub = &tracks[2];
    assert!(sub.is_external);
    assert!(sub.hearing_impaired);
    assert_eq!(sub.subtitle_role, Some(SubtitleRole::Primary));
    assert_eq!(tracks[3].subtitle_role, Some(SubtitleRole::Secondary));

    // HDR7 falls back to HDR10, HLG maps to HLG, invalid JSON is ignored.
    let seven =
        parse_track_list(r#"[{"id":1,"type":"video","selected":true,"dolby-vision-profile":7}]"#)
            .unwrap();
    assert_eq!(derive_video_info(&seven, &params, None).hdr, HdrType::Hdr10);
    let hlg =
        parse_video_params(r#"{"w":1920,"h":1080,"gamma":"hlg","primaries":"bt.2020"}"#).unwrap();
    assert_eq!(derive_video_info(&seven, &hlg, None).hdr, HdrType::Hlg);
    assert!(parse_track_list("not json").is_none());
}

#[test]
fn preferring_metal_changes_only_the_apple_graphics_options() {
    for platform in [PlayerPlatform::Ios, PlayerPlatform::Macos] {
        let mut cfg = PlayerConfig::for_platform(platform);
        assert!(cfg.prefer_metal);
        cfg.prefer_metal = false;
        let plain = cfg.to_mpv_options();
        assert_eq!(plain["gpu-api"], "vulkan");
        assert_eq!(plain["gpu-context"], "moltenvk");
        cfg.prefer_metal = true;
        let mut expected = plain.clone();
        expected.insert("gpu-api".into(), "auto".into());
        expected.insert("gpu-context".into(), "metal,moltenvk".into());
        assert_eq!(cfg.to_mpv_options(), expected);
    }
    for platform in [
        PlayerPlatform::Android,
        PlayerPlatform::Windows,
        PlayerPlatform::Linux,
    ] {
        let mut cfg = PlayerConfig::for_platform(platform);
        let plain = cfg.to_mpv_options();
        cfg.prefer_metal = true;
        assert_eq!(cfg.to_mpv_options(), plain);
    }
}

#[test]
fn the_apple_subtitle_font_follows_the_language() {
    let config = SubtitleConfig::default();
    let font = |platform, language| subtitle_font(platform, &config, language);
    for platform in [
        PlayerPlatform::Ios,
        PlayerPlatform::Macos,
        PlayerPlatform::Tvos,
    ] {
        for language in [
            "zh",
            "zh-hans",
            "zh-Hant-TW",
            "chi",
            "yue",
            "ja",
            "jpn",
            "ko",
        ] {
            assert_eq!(
                font(platform, Some(language)),
                SubtitleFont::named("PingFang SC"),
                "{language}"
            );
        }
        for language in ["es", "fr", "ru", "el", "en", "vi"] {
            let chosen = font(platform, Some(language));
            assert_eq!(chosen.family, "Helvetica Neue", "{language}");
        }
        assert_eq!(font(platform, None), SubtitleFont::named("PingFang SC"));
    }
    for platform in [
        PlayerPlatform::Android,
        PlayerPlatform::Windows,
        PlayerPlatform::Linux,
        PlayerPlatform::HarmonyOs,
    ] {
        assert_eq!(
            font(platform, Some("es")),
            SubtitleFont::named("PingFang SC")
        );
    }
}

#[test]
fn an_unknown_language_follows_the_first_preference_and_a_chosen_font_stays() {
    let mut config = SubtitleConfig {
        preferred_languages: vec!["pl-PL".into(), "ja".into()],
        ..Default::default()
    };
    let font = |config: &SubtitleConfig, language| {
        subtitle_font(PlayerPlatform::Ios, config, language).family
    };
    assert_eq!(font(&config, None), "Helvetica Neue");
    assert_eq!(font(&config, Some("ja")), "PingFang SC");
    config.preferred_languages = vec!["zh-Hans-CN".into(), "fr".into()];
    assert_eq!(font(&config, None), "PingFang SC");
    assert_eq!(font(&config, Some("fr")), "Helvetica Neue");
    config.font_family = "Courier New".into();
    assert_eq!(font(&config, Some("fr")), "Courier New");
}

#[test]
fn the_font_factor_leaves_a_chosen_font_and_pictures_alone() {
    let default = SubtitleFont {
        family: "Default".into(),
        scale: 1.2,
    };
    let sent = |style: &SubtitleStyle, graphic| {
        placed_properties(
            &PictureSettings::default(),
            style,
            SubtitlePlacement::default(),
            &default,
            graphic,
        )
        .into_iter()
        .filter(|(name, _)| matches!(*name, "sub-font" | "sub-scale"))
        .map(|(_, value)| value)
        .collect::<Vec<_>>()
    };
    let mut style = SubtitleStyle::default();
    assert_eq!(sent(&style, false), ["Default", "1.20"]);
    assert_eq!(sent(&style, true), ["Default", "1.00"]);
    style.font = Some("Chosen".into());
    assert_eq!(sent(&style, false), ["Chosen", "1.00"]);
}
