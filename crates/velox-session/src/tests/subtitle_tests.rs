use super::support::*;
use super::*;

fn encode_text(encoding: &'static encoding_rs::Encoding, text: &str) -> Vec<u8> {
    let (bytes, _, had_errors) = encoding.encode(text);
    assert!(!had_errors, "encoding failed");
    bytes.into_owned()
}

fn utf16_bytes(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        let pair = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

#[allow(clippy::too_many_arguments)]
fn run_auto_select_case(
    name: &str,
    preferred: Vec<&str>,
    files: &[&str],
    bridge_track_list: Option<&str>,
    cached_track_list: Option<&str>,
    user_selected: bool,
    expected_selected: Option<&str>,
    expected_adds: usize,
) {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages =
            preferred.into_iter().map(String::from).collect();
    });
    let video_name = if name.contains("电影") {
        "电影.mkv"
    } else {
        "Film.mkv"
    };
    let video = env.dir.path().join(video_name);
    fs::write(&video, b"v").unwrap();
    for file in files {
        fs::write(env.dir.path().join(file), b"sub").unwrap();
    }
    if let Some(json) = bridge_track_list {
        env.bridge.set_property_for_get("track-list", json);
    }
    let entry = open_local_path_started(&env, &video, open_request_id(90));
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    if let Some(json) = cached_track_list {
        notify_property(&env, "track-list", PropertyValue::Text(json.into())).unwrap();
    }
    if user_selected {
        env.session.select_subtitle_track(Some(9)).unwrap();
    }
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    let adds = wait_sub_adds(&env.bridge, expected_adds, Duration::from_secs(1));
    assert_eq!(adds.len(), expected_adds, "case {name}: adds {adds:?}");
    let selected: Vec<&String> = adds
        .iter()
        .filter(|args| args.get(2).map(String::as_str) == Some("select"))
        .filter_map(|args| args.get(1))
        .collect();
    match expected_selected {
        Some(expected) => {
            assert_eq!(
                selected.len(),
                1,
                "case {name}: selected {selected:?} adds {adds:?}"
            );
            assert!(
                selected[0].ends_with(expected),
                "case {name}: expected {expected}, got {}",
                selected[0]
            );
        }
        None => assert!(
            selected.is_empty(),
            "case {name}: unexpected selection {selected:?}"
        ),
    }
    let _ = env.session.stop();
}

#[cfg(unix)]
pub(super) fn fd_points_to(fd: i32, path: &Path) -> bool {
    let fd_meta = match File::open(format!("/dev/fd/{fd}")).and_then(|file| file.metadata()) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    let path_meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => return false,
    };
    use std::os::unix::fs::MetadataExt;
    fd_meta.dev() == path_meta.dev() && fd_meta.ino() == path_meta.ino()
}

#[test]
fn subtitle_encodings_are_converted_or_passed_through() {
    use encoding_rs::{BIG5, GBK, SHIFT_JIS, WINDOWS_1252};
    let env = test_env();
    let video = env.dir.path().join("video.mkv");
    fs::write(&video, b"video").unwrap();
    open_local_ready(
        &env,
        "video.mkv",
        OpenRequest {
            file_id: Some(50),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    let cache_subdir = env.dir.path().join("cache").join("subtitles");
    let cases: Vec<(&str, Vec<u8>, &str, bool)> = vec![
        (
            "gbk",
            encode_text(GBK, "这是中文字幕，用于测试编码转换。"),
            "这是中文字幕，用于测试编码转换。",
            false,
        ),
        (
            "big5",
            encode_text(BIG5, "這是繁體中文字幕，用來測試編碼轉換。"),
            "這是繁體中文字幕，用來測試編碼轉換。",
            false,
        ),
        (
            "sjis",
            encode_text(
                SHIFT_JIS,
                "これは日本語の字幕です。文字コードを確認します。",
            ),
            "これは日本語の字幕です。文字コードを確認します。",
            false,
        ),
        (
            "utf16le",
            utf16_bytes("UTF16 小端字幕内容", true),
            "UTF16 小端字幕内容",
            false,
        ),
        (
            "utf16be",
            utf16_bytes("UTF16 大端字幕内容", false),
            "UTF16 大端字幕内容",
            false,
        ),
        (
            "utf8plain",
            "已经是 UTF-8 的字幕".as_bytes().to_vec(),
            "已经是 UTF-8 的字幕",
            true,
        ),
        (
            "utf8bom",
            {
                let mut bytes = vec![0xEF, 0xBB, 0xBF];
                bytes.extend_from_slice("带 BOM 的 UTF-8 字幕".as_bytes());
                bytes
            },
            "带 BOM 的 UTF-8 字幕",
            true,
        ),
        (
            "cp1252",
            encode_text(WINDOWS_1252, "Café naïve façade déjà vu résumé"),
            "Café naïve façade déjà vu résumé",
            false,
        ),
    ];
    for (name, bytes, expected, expect_original) in cases {
        let original = env.dir.path().join(format!("{name}.srt"));
        fs::write(&original, &bytes).unwrap();
        env.session
            .add_subtitle(
                SubtitleLocation::LocalPath(original.clone()),
                None,
                None,
                false,
            )
            .unwrap();
        let command = last_sub_add(&env.bridge);
        assert_eq!(command[0], "sub-add", "case {name}");
        let passed = PathBuf::from(&command[1]);
        if expect_original {
            assert_eq!(
                passed, original,
                "UTF-8 should use original path for {name}"
            );
        } else {
            assert!(
                passed.starts_with(&cache_subdir),
                "case {name} should be cached at {cache_subdir:?}, got {passed:?}"
            );
            assert_eq!(passed.extension().and_then(|s| s.to_str()), Some("srt"));
            let decoded = fs::read_to_string(&passed).unwrap();
            assert_eq!(decoded, expected, "decoded text mismatch for {name}");
        }
    }

    // Bitmap subtitles are passed through untouched.
    let sup = env.dir.path().join("bitmap.sup");
    fs::write(&sup, [0x50, 0x47, 0x00, 0x01]).unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(sup.clone()), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(PathBuf::from(&command[1]), sup);

    // Descriptor and Source subtitles are written to the cache directory.
    let gbk_bytes = encode_text(GBK, "描述符里的中文字幕");
    #[cfg(unix)]
    {
        use std::os::unix::io::IntoRawFd;
        let fd_path = env.dir.path().join("fd_sub.srt");
        fs::write(&fd_path, &gbk_bytes).unwrap();
        let fd = File::open(&fd_path).unwrap().into_raw_fd();
        env.session
            .add_subtitle(
                SubtitleLocation::Fd {
                    fd,
                    filename: Some("fd_sub.srt".into()),
                },
                None,
                None,
                false,
            )
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert!(cached.starts_with(&cache_subdir));
        assert_eq!(fs::read_to_string(&cached).unwrap(), "描述符里的中文字幕");
    }

    let source = Arc::new(FakeSource::new(gbk_bytes));
    env.session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "source.srt".into(),
            },
            Some("Source Sub".into()),
            Some("zh".into()),
            true,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    assert!(cached.starts_with(&cache_subdir));
    assert_eq!(fs::read_to_string(&cached).unwrap(), "描述符里的中文字幕");
    assert_eq!(command[2], "select");
    assert_eq!(command[3], "Source Sub");
    assert_eq!(command[4], "zh");

    // Text subtitles above 20 MB are rejected.
    let too_large = env.dir.path().join("huge.srt");
    let huge = File::create(&too_large).unwrap();
    huge.set_len(MAX_TEXT_SUBTITLE_BYTES + 1).unwrap();
    let error = env
        .session
        .add_subtitle(SubtitleLocation::LocalPath(too_large), None, None, false)
        .unwrap_err();
    assert!(matches!(error, SessionError::SubtitleTooLarge { .. }));
}

#[test]
fn subtitle_cache_prunes_oldest_beyond_limit() {
    use encoding_rs::WINDOWS_1252;
    let dir = TempDir::new();
    let cache_dir = dir.path().join("cache");
    let first = dir.path().join("a.srt");
    let second = dir.path().join("b.srt");
    let third = dir.path().join("c.srt");
    // Each decoded string is 13 bytes: "café au lait" + one digit? Use exact.
    let texts = ["café au lait1", "café au lait2", "café au lait3"];
    for (path, text) in [&first, &second, &third].into_iter().zip(texts) {
        fs::write(path, encode_text(WINDOWS_1252, text)).unwrap();
    }
    let limit = 30u64; // two 13-byte files fit, three do not
    let p1 = prepare_local_subtitle(&first, &cache_dir, limit).unwrap();
    std::thread::sleep(Duration::from_millis(15));
    let p2 = prepare_local_subtitle(&second, &cache_dir, limit).unwrap();
    assert!(p1.exists() && p2.exists());
    std::thread::sleep(Duration::from_millis(15));
    let p3 = prepare_local_subtitle(&third, &cache_dir, limit).unwrap();
    assert!(p3.exists());
    assert!(!p1.exists(), "oldest cached subtitle should be pruned");
    assert!(p2.exists());
}

#[test]
fn companion_subtitle_classification_table_and_scan() {
    let cases = [
        ("zh", Some("zh"), false, false, ""),
        ("chs", Some("zh-Hans"), false, false, ""),
        ("sc", Some("zh-Hans"), false, false, ""),
        ("cht", Some("zh-Hant"), false, false, ""),
        ("tc", Some("zh-Hant"), false, false, ""),
        ("简体", Some("zh-Hans"), false, false, ""),
        ("繁体", Some("zh-Hant"), false, false, ""),
        ("en", Some("en"), false, false, ""),
        ("eng", Some("en"), false, false, ""),
        ("ja", Some("ja"), false, false, ""),
        ("jpn", Some("ja"), false, false, ""),
        ("forced", None, true, false, ""),
        ("default", None, false, true, ""),
        (
            "zh.chs.forced.导演评论",
            Some("zh-Hans"),
            true,
            false,
            "导演评论",
        ),
        (
            ".en.eng.default.Commentary",
            Some("en"),
            false,
            true,
            "Commentary",
        ),
    ];
    for (suffix, language, forced, default, description) in cases {
        let tags = classify_subtitle_suffix(suffix);
        assert_eq!(tags.language.as_deref(), language, "suffix {suffix}");
        assert_eq!(tags.forced, forced, "suffix {suffix}");
        assert_eq!(tags.default, default, "suffix {suffix}");
        assert_eq!(tags.description, description, "suffix {suffix}");
    }

    let dir = TempDir::new();
    let video = dir.path().join("Show.S01E01.mkv");
    fs::write(&video, b"v").unwrap();
    fs::write(dir.path().join("Zzz.mkv"), b"v").unwrap();
    for name in [
        "show.s01e01.zh.chs.srt",
        "SHOW.S01E01.en.forced.ass",
        "Show.S01E01.ja.srt",
        "Other.S01E01.en.srt",
        "Show.S01E02.en.srt",
    ] {
        fs::write(dir.path().join(name), b"x").unwrap();
    }
    let found = scan_companion_subtitles(&video, 20);
    let names: Vec<String> = found
        .iter()
        .map(|item| {
            item.path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names.len(), 3, "found {names:?}");
    let zh = found
        .iter()
        .find(|item| {
            item.path.file_name().and_then(|name| name.to_str()) == Some("show.s01e01.zh.chs.srt")
        })
        .unwrap();
    assert_eq!(zh.tags.language.as_deref(), Some("zh-Hans"));
    let en = found
        .iter()
        .find(|item| item.path.ends_with("SHOW.S01E01.en.forced.ass"))
        .unwrap();
    assert!(en.tags.forced);
    assert_eq!(en.tags.language.as_deref(), Some("en"));
    assert!(
        found
            .iter()
            .all(|item| !item.path.ends_with("Show.S01E02.en.srt")),
        "episode 2 subtitle must not match episode 1"
    );

    assert!(crate::subtitle_language_matches("zh", "zh-Hans"));
    assert!(crate::subtitle_language_matches("zh_CN", "zh-Hans"));
    assert!(!crate::subtitle_language_matches("zh-Hant", "zh-Hans"));
    assert!(crate::subtitle_language_matches("eng", "en"));

    let many_dir = TempDir::new();
    let many_video = many_dir.path().join("Many.mkv");
    fs::write(&many_video, b"v").unwrap();
    for index in 0..25 {
        fs::write(many_dir.path().join(format!("Many.{index:02}.srt")), b"x").unwrap();
    }
    assert_eq!(scan_companion_subtitles(&many_video, 20).len(), 20);
    let _ = prepare_subtitle_bytes(b"already utf8", "srt", &many_dir.path().join("cache"), 1024)
        .unwrap();
}

#[test]
fn connected_bilingual_subtitle_names_are_classified() {
    let cases: Vec<(&str, Option<&str>, &str)> = vec![
        ("简英", Some("zh-Hans"), "简英"),
        ("繁英", Some("zh-Hant"), "繁英"),
        ("中英", Some("zh"), "中英"),
        ("简日", Some("zh-Hans"), "简日"),
        ("繁日", Some("zh-Hant"), "繁日"),
        ("中日", Some("zh"), "中日"),
        ("简繁", Some("zh-Hans"), "简繁"),
        ("双语", None, "双语"),
        ("双字", None, "双字"),
        ("中文字幕", Some("zh"), "中文字幕"),
        ("简体中文", Some("zh-Hans"), ""),
        ("繁體中文", Some("zh-Hant"), ""),
        ("chseng", Some("zh-Hans"), "chseng"),
        ("chteng", Some("zh-Hant"), "chteng"),
        ("chsjpn", Some("zh-Hans"), "chsjpn"),
        ("chtjpn", Some("zh-Hant"), "chtjpn"),
        ("scjp", Some("zh-Hans"), "scjp"),
        ("tcjp", Some("zh-Hant"), "tcjp"),
        ("chs&eng", Some("zh-Hans"), "chs&eng"),
        ("简英双语", Some("zh-Hans"), "简英双语"),
        ("中英双字", Some("zh"), "中英双字"),
        ("繁英字幕", Some("zh-Hant"), "繁英字幕"),
        ("简日特效", Some("zh-Hans"), "简日特效"),
        ("简英特效字幕", Some("zh-Hans"), "简英特效字幕"),
        ("中英双语字幕", Some("zh"), "中英双语字幕"),
        ("简体中文字幕", Some("zh-Hans"), "简体中文字幕"),
        ("繁體中文特效", Some("zh-Hant"), "繁體中文特效"),
        ("watch", None, "watch"),
        ("dear", None, "dear"),
        ("subtitle", None, "subtitle"),
        ("directors", None, "directors"),
        ("commentary", None, "commentary"),
        ("season", None, "season"),
        ("english", Some("en"), ""),
    ];
    for (suffix, language, description) in cases {
        let tags = classify_subtitle_suffix(suffix);
        assert_eq!(tags.language.as_deref(), language, "suffix {suffix}");
        assert_eq!(tags.description, description, "suffix {suffix}");
    }
    let tags = classify_subtitle_suffix("简英.forced.default");
    assert_eq!(tags.language.as_deref(), Some("zh-Hans"));
    assert!(tags.forced);
    assert!(tags.default);
    assert_eq!(tags.description, "简英");
}

#[test]
fn companion_subtitles_add_after_file_loaded_with_preference_selection() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("Film.mkv");
    fs::write(&video, b"video").unwrap();
    for (name, content) in [
        ("Film.en.eng.srt", "hello"),
        ("Film.zh.简体.srt", "你好"),
        ("Film.zh.导演评论.forced.srt", "commentary"),
    ] {
        fs::write(env.dir.path().join(name), content).unwrap();
    }
    let entry = open_local_path_started(
        &env,
        &video,
        OpenRequest {
            file_id: Some(60),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "companion subtitles must wait for FileLoaded"
    );
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    let adds = wait_sub_adds(&env.bridge, 3, Duration::from_secs(2));
    assert_eq!(adds.len(), 3, "adds: {adds:?}");
    let en_add = adds
        .iter()
        .find(|args| args[1].ends_with("Film.en.eng.srt"))
        .expect("english add");
    assert_eq!(
        en_add[2], "select",
        "preferred language selected when none embedded"
    );
    assert_eq!(en_add[4], "en");
    let zh_add = adds
        .iter()
        .find(|args| args[1].ends_with("Film.zh.简体.srt"))
        .expect("zh add");
    assert_eq!(zh_add[2], "auto");
    assert_eq!(zh_add[4], "zh-Hans");
    let commentary = adds
        .iter()
        .find(|args| args[1].ends_with("Film.zh.导演评论.forced.srt"))
        .expect("commentary add");
    assert_eq!(commentary[3], "导演评论");
    assert_eq!(commentary[2], "auto");
}

#[test]
fn embedded_selected_subtitle_keeps_companion_adds_from_selecting() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("Embedded.mkv");
    fs::write(&video, b"video").unwrap();
    fs::write(env.dir.path().join("Embedded.en.srt"), "hello").unwrap();
    let entry = open_local_path_started(
        &env,
        &video,
        OpenRequest {
            file_id: Some(61),
            title: None,
            start_at: StartAt::Beginning,
            paused: false,
        },
    );
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    let track_list = r#"[{"id":1,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"en"}]"#;
    notify_property(&env, "track-list", PropertyValue::Text(track_list.into())).unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    env.session.test_wait_player_quiet();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1, "adds: {adds:?}");
    assert_eq!(
        adds[0][2], "select",
        "an external subtitle with equal rank replaces the embedded selection"
    );
}

#[test]
fn subtitle_race_switch_before_file_loaded_does_not_attach_to_new_file() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    let manual = env.dir.path().join("manual.srt");
    fs::write(&manual, "manual subtitle").unwrap();
    env.session
        .open_local(
            &video_a,
            OpenRequest {
                file_id: Some(70),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(manual.clone()),
            None,
            None,
            true,
        )
        .unwrap();
    assert!(sub_adds(&env.bridge).is_empty(), "queued until FileLoaded");
    env.session
        .open_local(
            &video_b,
            OpenRequest {
                file_id: Some(71),
                title: None,
                start_at: StartAt::Beginning,
                paused: false,
            },
        )
        .unwrap();
    // Stale FileLoaded for A arrives after switching; the session ignores it.
    env.session.on_event(PlayerEvent::FileLoaded).ok();
    let entry_b = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "stale queued subtitle must not be added to the new file"
    );
}

#[test]
fn subtitle_limits_match_specification() {
    assert_eq!(MAX_TEXT_SUBTITLE_BYTES, 20 * 1024 * 1024);
    assert_eq!(MAX_SUBTITLE_CACHE_BYTES, 256 * 1024 * 1024);
    assert_eq!(MAX_AUTO_BITMAP_SUBTITLE_BYTES, 150 * 1024 * 1024);
    assert_eq!(MAX_COMPANION_SUBTITLES, 32);
}

#[test]
fn companion_scan_runs_after_load_returns() {
    let env = test_env();
    let video = env.dir.path().join("slow.mkv");
    fs::write(&video, b"v").unwrap();
    fs::write(env.dir.path().join("slow.en.srt"), "sub").unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session.set_test_scan_hook(Some(Arc::new(move || {
        let _ = entered_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
    })));
    let session = env.session.clone();
    let path = video.clone();
    let (done_tx, done_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = session.open_local(&path, open_request_id(70));
        let _ = done_tx.send(result);
    });
    let started = Instant::now();
    let done = done_rx.recv_timeout(Duration::from_millis(300));
    if done.is_err() {
        let _ = release_tx.send(());
    }
    let _ = worker.join();
    assert!(
        done.is_ok() && started.elapsed() < Duration::from_millis(300),
        "open_local blocked on subtitle scan for {started:?}"
    );
    let _ = entered_rx.recv_timeout(Duration::from_millis(300));
    let _ = release_tx.send(());
    let _ = env.session.on_event(PlayerEvent::StartFile { entry_id: 1 });
    let _ = env.session.on_event(PlayerEvent::FileLoaded);
}

#[test]
fn switching_media_mid_add_does_not_attach_old_subtitles() {
    let env = test_env();
    let video_a = env.dir.path().join("A.mkv");
    let video_b = env.dir.path().join("B.mkv");
    fs::write(&video_a, b"a").unwrap();
    fs::write(&video_b, b"b").unwrap();
    for index in 0..3 {
        fs::write(
            env.dir.path().join(format!("A.en.{index}.srt")),
            format!("sub {index}"),
        )
        .unwrap();
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_hook = calls.clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session.set_test_add_sub_hook(Some(Arc::new(move || {
        if calls_hook.fetch_add(1, Ordering::SeqCst) == 1 {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
        }
    })));
    let entry_a = open_local_path_started(&env, &video_a, open_request_id(71));
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_a })
        .unwrap();
    let session_loaded = env.session.clone();
    let (loaded_tx, loaded_rx) = mpsc::channel();
    let loader = std::thread::spawn(move || {
        let _ = session_loaded.on_event(PlayerEvent::FileLoaded);
        let _ = loaded_tx.send(());
    });
    let loaded_fast = loaded_rx.recv_timeout(Duration::from_millis(300));
    let reached_second = entered_rx.recv_timeout(Duration::from_secs(2)).is_ok();
    assert!(reached_second, "subtitle add hook was not reached");
    let before = env.bridge.load_count();
    let started = Instant::now();
    env.session
        .open_local(&video_b, open_request_id(72))
        .unwrap();
    assert!(started.elapsed() < Duration::from_millis(300));
    // Player commands run one at a time, so the load follows the blocked add.
    let _ = release_tx.send(());
    let _ = loader.join();
    assert!(loaded_fast.is_ok(), "FileLoaded blocked on sub-add");
    let entry_b = wait_for_load(&env.bridge, before, "B.mkv");
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry_b })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.test_settle();
    let log = env.bridge.log_entries();
    let load_b = log
        .iter()
        .position(|entry| entry.starts_with("loadfile:") && entry.contains("B.mkv"))
        .expect("B was loaded");
    assert!(
        log[load_b..].iter().all(|entry| !entry.contains("sub-add")),
        "old subtitles were added to the new file: {log:?}"
    );
}

#[test]
fn companion_subtitle_prefix_boundary_and_longest_video_rule() {
    let cases: Vec<(&str, Vec<&str>, &str, bool)> = vec![
        ("1.mkv", vec![], "10.zh.srt", false),
        ("S01E1.mkv", vec![], "S01E10.zh.srt", false),
        ("潮汐与灯塔.mkv", vec![], "潮汐与灯塔2.chs.srt", false),
        ("Movie.mkv", vec![], "Movie.zh.srt", true),
        ("Movie.mkv", vec![], "Movie.en.srt", true),
        ("Movie.mkv", vec![], "Movie.chs.srt", true),
        ("Movie.mkv", vec![], "Movie-zh.srt", true),
        ("Movie.mkv", vec![], "Movie_zh.srt", true),
        ("Movie.mkv", vec![], "Movie [zh].srt", true),
        ("Movie.mkv", vec![], "Movie(zh).srt", true),
        ("电影.mkv", vec![], "电影.简体.srt", true),
        ("电影.mkv", vec![], "电影【简体】.srt", true),
        ("电影.mkv", vec![], "电影（简体）.srt", true),
        ("电影.mkv", vec![], "电影2.简体.srt", false),
        ("Movie.mkv", vec![], "Movie Directors.zh.srt", true),
        ("Show.S01E01.mkv", vec![], "Show.S01E02.en.srt", false),
        (
            "Movie.mkv",
            vec!["Movie.Directors.Cut.mkv"],
            "Movie.Directors.Cut.zh.srt",
            false,
        ),
        (
            "Movie.Directors.Cut.mkv",
            vec!["Movie.mkv"],
            "Movie.Directors.Cut.zh.srt",
            true,
        ),
    ];
    for (video, others, subtitle, expected) in cases {
        let dir = TempDir::new();
        let video_path = dir.path().join(video);
        fs::write(&video_path, b"v").unwrap();
        // Keep multiple videos in the directory so prefix/longest-video rules
        // are still tested now that a single-video folder takes every subtitle
        // filename.
        fs::write(dir.path().join("Other.mkv"), b"v").unwrap();
        for other in others {
            fs::write(dir.path().join(other), b"v").unwrap();
        }
        fs::write(dir.path().join(subtitle), b"s").unwrap();
        let found = scan_companion_subtitles(&video_path, 20);
        let matched = found
            .iter()
            .any(|item| item.path.file_name().and_then(|n| n.to_str()) == Some(subtitle));
        assert_eq!(matched, expected, "video={video} subtitle={subtitle}");
    }
}

#[test]
fn auto_subtitle_selection_ranking_table() {
    let embedded_en = r#"[{"id":1,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"en"}]"#;
    let embedded_zh = r#"[{"id":2,"type":"sub","selected":true,"external":false,"main-selection":0,"lang":"zh"}]"#;
    run_auto_select_case(
        "preference order",
        vec!["zh", "en"],
        &["Film.zh.srt", "Film.eng.srt"],
        None,
        None,
        false,
        Some("Film.zh.srt"),
        2,
    );
    run_auto_select_case(
        "specific before generic",
        vec!["zh"],
        &["Film.zh.srt", "Film.zh-Hans.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hans.srt"),
        2,
    );
    run_auto_select_case(
        "zh-Hans does not match zh-Hant",
        vec!["zh-Hans"],
        &["Film.zh-Hant.srt", "Film.zh-Hans.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hans.srt"),
        2,
    );
    run_auto_select_case(
        "zh-Hant does not match zh-Hans",
        vec!["zh-Hant"],
        &["Film.zh-Hans.srt", "Film.zh-Hant.srt"],
        None,
        None,
        false,
        Some("Film.zh-Hant.srt"),
        2,
    );
    run_auto_select_case(
        "same name without language",
        vec!["en"],
        &["Film.srt"],
        None,
        None,
        false,
        Some("Film.srt"),
        1,
    );
    run_auto_select_case(
        "explicit language before same name",
        vec!["en"],
        &["Film.srt", "Film.en.srt"],
        None,
        None,
        false,
        Some("Film.en.srt"),
        2,
    );
    run_auto_select_case(
        "forced only added",
        vec!["en"],
        &["Film.en.forced.srt"],
        None,
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "default tie break",
        vec!["en"],
        &["Film.a.en.srt", "Film.b.en.default.srt"],
        None,
        None,
        false,
        Some("Film.b.en.default.srt"),
        2,
    );
    run_auto_select_case(
        "embedded better than external",
        vec!["en", "zh"],
        &["Film.zh.srt"],
        Some(embedded_en),
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "external equal to embedded selected",
        vec!["en"],
        &["Film.en.srt"],
        Some(embedded_en),
        None,
        false,
        Some("Film.en.srt"),
        1,
    );
    run_auto_select_case(
        "external better than embedded",
        vec!["zh", "en"],
        &["Film.zh.srt"],
        Some(embedded_en),
        None,
        false,
        Some("Film.zh.srt"),
        1,
    );
    run_auto_select_case(
        "fresh track list beats cached",
        vec!["zh", "en"],
        &["Film.zh.srt"],
        Some(embedded_zh),
        Some(embedded_en),
        false,
        Some("Film.zh.srt"),
        1,
    );
    run_auto_select_case(
        "empty preferences keep mpv choice",
        vec![],
        &["Film.en.srt"],
        None,
        None,
        false,
        None,
        1,
    );
    run_auto_select_case(
        "empty preferences same name selected",
        vec![],
        &["Film.srt"],
        None,
        None,
        false,
        Some("Film.srt"),
        1,
    );
    run_auto_select_case(
        "user choice prevents auto selection",
        vec!["en"],
        &["Film.en.srt"],
        None,
        None,
        true,
        None,
        1,
    );
}

#[test]
fn add_subtitle_preparation_cancels_on_stop_close_and_switch() {
    for action in ["stop", "close", "switch"] {
        let env = test_env();
        fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
        let video = env.dir.path().join("video.mkv");
        let manual = env.dir.path().join("manual.srt");
        fs::write(&manual, "subtitle").unwrap();
        let _entry = open_local_path_ready(&env, &video, open_request_id(105));
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        env.session
            .set_test_add_subtitle_check_hook(Some(Arc::new(move || {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
            })));
        let adder_session = env.session.clone();
        let path = manual.clone();
        let adder = std::thread::spawn(move || {
            adder_session.add_subtitle(SubtitleLocation::LocalPath(path), None, None, true)
        });
        assert!(entered_rx.recv_timeout(Duration::from_secs(1)).is_ok());
        let action_session = env.session.clone();
        let other = env.dir.path().join("other.mkv");
        let (action_tx, action_rx) = mpsc::channel();
        let action_thread = std::thread::spawn(move || {
            let result = match action {
                "stop" => action_session.stop(),
                "close" => action_session.close(),
                "switch" => action_session
                    .open_local(&other, open_request_id(106))
                    .map(|_| ()),
                _ => unreachable!(),
            };
            let _ = action_tx.send(result);
        });
        let action_done = action_rx.recv_timeout(Duration::from_millis(400));
        let _ = release_tx.send(());
        let add_result = adder.join().unwrap();
        let _ = action_thread.join();
        assert!(
            action_done.is_ok(),
            "{action} blocked on subtitle preparation"
        );
        assert!(
            matches!(add_result, Err(SessionError::Cancelled)),
            "{action}: expected Cancelled, got {add_result:?}"
        );
    }
}

#[test]
fn manual_subtitle_infers_language_and_title_from_filename() {
    let env = test_env();
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    let video = env.dir.path().join("video.mkv");
    let _entry = open_local_path_ready(&env, &video, open_request_id(109));
    let local = env.dir.path().join("Film.zh.导演评论.srt");
    fs::write(&local, "hello").unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(local), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(command[3], "Film 导演评论");
    assert_eq!(command[4], "zh");

    let source = Arc::new(FakeSource::new(b"hello".to_vec()));
    env.session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "Clip.chseng.srt".into(),
            },
            None,
            None,
            false,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    assert_eq!(command[3], "Clip chseng");
    assert_eq!(command[4], "zh-Hans");
}

#[cfg(unix)]
#[test]
fn add_subtitle_fd_filename_drives_format_language_title_and_encoding_hint() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    let video = env.dir.path().join("video.mkv");
    let _entry = open_local_path_ready(&env, &video, open_request_id(110));
    let (bytes, _, failed) = encoding_rs::GBK.encode("这是中文字幕");
    assert!(!failed);
    let file = env.dir.path().join("source.bin");
    fs::write(&file, &bytes).unwrap();
    let fd = File::open(&file).unwrap().into_raw_fd();
    env.session
        .add_subtitle(
            SubtitleLocation::Fd {
                fd,
                filename: Some("Movie.cn.简英.ass".into()),
            },
            None,
            None,
            true,
        )
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    assert_eq!(cached.extension().and_then(|s| s.to_str()), Some("ass"));
    assert_eq!(fs::read_to_string(&cached).unwrap(), "这是中文字幕");
    assert_eq!(command[2], "select");
    assert_eq!(command[3], "Movie 简英");
    assert_eq!(command[4], "zh-Hans");
}

#[test]
fn add_subtitle_propagates_sub_add_failure() {
    let env = test_env();
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    let video = env.dir.path().join("fail.mkv");
    let sub = env.dir.path().join("sub.srt");
    fs::write(&sub, "sub").unwrap();
    let _entry = open_local_path_ready(&env, &video, open_request_id(100));
    env.bridge.fail_next_command("sub-add");
    let error = env
        .session
        .add_subtitle(SubtitleLocation::LocalPath(sub), None, None, true)
        .unwrap_err();
    assert!(matches!(error, SessionError::Player(_)), "error: {error:?}");
}

#[test]
fn add_subtitle_loaded_check_and_queue_are_atomic() {
    let env = test_env();
    let video = env.dir.path().join("race.mkv");
    let sub = env.dir.path().join("manual.srt");
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    fs::write(&sub, "sub").unwrap();
    let entry = open_local_path_started(&env, &video, open_request_id(101));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    env.session
        .set_test_add_subtitle_check_hook(Some(Arc::new(move || {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
        })));
    let adder_session = env.session.clone();
    let adder = std::thread::spawn(move || {
        adder_session.add_subtitle(SubtitleLocation::LocalPath(sub), None, None, true)
    });
    assert!(entered_rx.recv_timeout(Duration::from_secs(1)).is_ok());
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session.on_event(PlayerEvent::PlaybackRestart).unwrap();
    let _ = release_tx.send(());
    let result = adder.join().unwrap();
    assert!(result.is_ok(), "add failed: {result:?}");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(1));
    assert_eq!(adds.len(), 1, "queued subtitle was never added: {adds:?}");
}

#[cfg(unix)]
#[test]
fn add_subtitle_fd_is_closed_on_early_return() {
    use std::os::unix::io::IntoRawFd;
    let env = test_env();
    let sub = env.dir.path().join("early.srt");
    fs::write(&sub, "early").unwrap();
    env.session.close().unwrap();
    let fd = File::open(&sub).unwrap().into_raw_fd();
    assert!(fd_points_to(fd, &sub));
    let error = env
        .session
        .add_subtitle(
            SubtitleLocation::Fd {
                fd,
                filename: Some("early.srt".into()),
            },
            None,
            None,
            false,
        )
        .unwrap_err();
    assert!(matches!(error, SessionError::Closed));
    assert!(!fd_points_to(fd, &sub), "descriptor leaked on early return");
}

#[test]
fn subtitle_mostly_utf8_with_one_bad_byte_and_no_bom_utf16() {
    let env = test_env();
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    let video = env.dir.path().join("enc.mkv");
    let _entry = open_local_path_ready(&env, &video, open_request_id(102));
    let mut text = String::new();
    for index in 0..1000 {
        text.push_str(&format!(
            "{index} 00:00:01,000 --> 00:00:02,000\n这是中文字幕第{index}行。\n\n"
        ));
    }
    let mut bytes = text.into_bytes();
    let mid = bytes.len() / 2;
    while bytes[mid] < 0x80 {
        // find inside a multi-byte char
        bytes.remove(mid);
    }
    bytes[mid] = 0xFF;
    let bad = env.dir.path().join("mostly_utf8.srt");
    fs::write(&bad, &bytes).unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(bad), None, None, false)
        .unwrap();
    let command = last_sub_add(&env.bridge);
    let cached = PathBuf::from(&command[1]);
    let decoded = fs::read_to_string(&cached).unwrap();
    assert!(
        decoded.contains("这是中文字幕第999行"),
        "misdecoded: {}",
        &decoded[..decoded.len().min(120)]
    );
    assert!(decoded.contains('\u{FFFD}'), "bad byte should be replaced");

    for little in [true, false] {
        let text = "UTF16 without BOM subtitle text";
        let mut raw = Vec::new();
        for unit in text.encode_utf16() {
            if little {
                raw.extend_from_slice(&unit.to_le_bytes());
            } else {
                raw.extend_from_slice(&unit.to_be_bytes());
            }
        }
        let path = env.dir.path().join(format!("nobom_{little}.srt"));
        fs::write(&path, &raw).unwrap();
        env.session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, false)
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert_eq!(
            fs::read_to_string(&cached).unwrap(),
            text,
            "little={little}"
        );
    }
}

#[test]
fn subtitle_encoding_uses_filename_language_hint() {
    use encoding_rs::{BIG5, EUC_KR, GBK, SHIFT_JIS};
    let env = test_env();
    fs::write(env.dir.path().join("other-video.mkv"), b"v").unwrap();
    let video = env.dir.path().join("hint.mkv");
    let _entry = open_local_path_ready(&env, &video, open_request_id(104));
    let cases = [
        ("movie.cn.srt", &GBK, "这是简体中文字幕"),
        ("movie.tw.srt", &BIG5, "這是繁體中文字幕"),
        ("movie.jp.srt", &SHIFT_JIS, "これは日本語の字幕です"),
        ("movie.kr.srt", &EUC_KR, "한국어 자막입니다"),
    ];
    for (name, encoding, expected) in cases {
        let (bytes, _, failed) = encoding.encode(expected);
        assert!(!failed);
        let path = env.dir.path().join(name);
        fs::write(&path, &bytes).unwrap();
        env.session
            .add_subtitle(SubtitleLocation::LocalPath(path), None, None, false)
            .unwrap();
        let command = last_sub_add(&env.bridge);
        let cached = PathBuf::from(&command[1]);
        assert_eq!(
            fs::read_to_string(&cached).unwrap(),
            expected,
            "hint case {name}"
        );
    }
}

#[test]
fn subtitle_idx_from_bytes_without_companion_is_unsupported() {
    let env = test_env();
    let video = env.dir.path().join("vob.mkv");
    let _entry = open_local_path_ready(&env, &video, open_request_id(103));
    let source = Arc::new(FakeSource::new(b"VobSub index bytes".to_vec()));
    let error = env
        .session
        .add_subtitle(
            SubtitleLocation::Source {
                source,
                filename: "movie.idx".into(),
            },
            None,
            None,
            false,
        )
        .unwrap_err();
    assert!(
        matches!(error, SessionError::Unsupported { .. }),
        "error: {error:?}"
    );
}

#[test]
fn pure_companion_subtitle_rules_include_one_level_subtitle_folders() {
    let entries = vec![
        CompanionEntry::file("Movie.mkv"),
        CompanionEntry::file("Movie.en.srt"),
        CompanionEntry::file("Other.mkv"),
        CompanionEntry::dir("Subs"),
        CompanionEntry::file("Subs/Movie.zh.srt"),
        CompanionEntry::file("Subs/random.srt"),
        CompanionEntry::dir("Subs/Movie"),
        CompanionEntry::file("Subs/Movie/01.srt"),
        CompanionEntry::file("Subs/Movie/deep/ignored.srt"),
        CompanionEntry::dir("sub"),
        CompanionEntry::file("sub/Movie.forced.ass"),
        CompanionEntry::file("Movie.idx"),
        CompanionEntry::file("Movie.sub"),
    ];
    let matched = match_companion_subtitles("Movie.mkv", &entries);
    let paths: Vec<&str> = matched.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "Movie.en.srt",
            "Movie.idx",
            "sub/Movie.forced.ass",
            "Subs/Movie.zh.srt",
            "Subs/Movie/01.srt"
        ],
        "matched: {matched:?}"
    );
    assert!(
        matched.iter().all(|m| m.path != "Subs/random.srt"),
        "multiple videos means unrelated folder subtitles are excluded"
    );
    assert!(matched
        .iter()
        .all(|m| m.path != "Subs/Movie/deep/ignored.srt"));
    assert!(matched.iter().all(|m| m.path != "Movie.sub"));
    let forced = matched
        .iter()
        .find(|m| m.path == "sub/Movie.forced.ass")
        .unwrap();
    assert!(forced.tags.forced);
}

#[test]
fn pure_companion_subtitle_single_video_folder_takes_all_and_caps_at_32() {
    let mut entries = vec![
        CompanionEntry::file("Only.mkv"),
        CompanionEntry::dir("Subtitles"),
        CompanionEntry::file("Subtitles/random.srt"),
        CompanionEntry::file("Subtitles/another.ass"),
        CompanionEntry::dir("字幕"),
        CompanionEntry::file("字幕/Only.zh.srt"),
    ];
    let matched = match_companion_subtitles("Only.mkv", &entries);
    let paths: Vec<&str> = matched.iter().map(|m| m.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "Subtitles/another.ass",
            "Subtitles/random.srt",
            "字幕/Only.zh.srt"
        ]
    );
    entries.push(CompanionEntry::dir("Sub"));
    for index in 0..40 {
        entries.push(CompanionEntry::file(format!("Sub/get.{index:02}.srt")));
    }
    let capped = match_companion_subtitles("Only.mkv", &entries);
    assert_eq!(capped.len(), 32);
}

#[test]
fn local_scan_matches_pure_subtitle_folder_rules() {
    let dir = TempDir::new();
    let video = dir.path().join("Show.mkv");
    fs::write(&video, b"v").unwrap();
    fs::create_dir_all(dir.path().join("Subs/Show")).unwrap();
    fs::write(dir.path().join("Show.en.srt"), "a").unwrap();
    fs::write(dir.path().join("Subs/Show.zh.srt"), "b").unwrap();
    fs::write(dir.path().join("Subs/Show/01.srt"), "c").unwrap();
    let found = scan_companion_subtitles(&video, 32);
    let mut names: Vec<String> = found
        .iter()
        .map(|item| {
            item.path
                .strip_prefix(dir.path())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec!["Show.en.srt", "Subs/Show.zh.srt", "Subs/Show/01.srt"]
    );
}

#[test]
fn subtitle_cache_limit_is_256mb_and_keeps_active_files() {
    assert_eq!(MAX_SUBTITLE_CACHE_BYTES, 256 * 1024 * 1024);
    use encoding_rs::WINDOWS_1252;
    let env = test_env_with(|options| options.cache_limit_bytes = 20);
    let media = env.dir.path().join("Movie.mkv");
    fs::write(&media, b"video").unwrap();
    open_local_path_ready(&env, &media, open_request_id(860));
    let first = env.dir.path().join("a.srt");
    let second = env.dir.path().join("b.srt");
    fs::write(&first, encode_text(WINDOWS_1252, "café au lait1")).unwrap();
    fs::write(&second, encode_text(WINDOWS_1252, "café au lait2")).unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(first), None, None, false)
        .unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    let first_cached = PathBuf::from(&adds[0][1]);
    assert!(first_cached.exists());
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(second), None, None, false)
        .unwrap();
    assert!(
        first_cached.exists(),
        "cache pruning deleted a subtitle used by the current video"
    );
    let adds = wait_sub_adds(&env.bridge, 2, Duration::from_secs(2));
    assert!(PathBuf::from(&adds[1][1]).exists());
    env.session.close().unwrap();
}
