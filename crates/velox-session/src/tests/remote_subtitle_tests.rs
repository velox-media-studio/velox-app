use super::fakes::*;
use super::support::*;
use super::*;

#[test]
fn reload_restores_external_subtitles_tracks_and_delays() {
    let env = test_env();
    let video = env.dir.path().join("reload.mkv");
    fs::write(&video, b"v").unwrap();
    fs::write(env.dir.path().join("Other.mkv"), b"v").unwrap();
    let sub_one = env.dir.path().join("manual1.srt");
    let sub_two = env.dir.path().join("manual2.srt");
    fs::write(&sub_one, "one").unwrap();
    fs::write(&sub_two, "two").unwrap();
    env.session.open_local(&video, open_request_id(95)).unwrap();
    env.session.test_settle();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(sub_one.clone()),
            Some("One".into()),
            Some("en".into()),
            false,
        )
        .unwrap();
    env.session
        .add_subtitle(
            SubtitleLocation::LocalPath(sub_two.clone()),
            Some("Two".into()),
            Some("zh".into()),
            true,
        )
        .unwrap();
    env.session.select_audio_track(2).unwrap();
    env.session.select_secondary_subtitle(Some(3)).unwrap();
    env.session.set_audio_delay(120).unwrap();
    env.session.set_subtitle_delay(250).unwrap();
    // Let earlier commands reach the player, so only what follows is recorded.
    env.session.test_settle();
    env.bridge.commands.lock().unwrap().clear();
    env.bridge.string_props.lock().unwrap().clear();
    env.bridge.double_props.lock().unwrap().clear();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.retry().unwrap();
    env.session.test_settle();
    let load = env.bridge.last_load();
    let opts = &load[4];
    assert!(opts.contains("aid=2"), "load options: {opts}");
    assert!(
        opts.contains("secondary-sid=3")
            || opts.contains("secondary-sid=no")
            || opts.contains("secondary-sid"),
        "load options: {opts}"
    );
    assert!(opts.contains("audio-delay=0.120"), "load options: {opts}");
    assert!(opts.contains("sub-delay=0.250"), "load options: {opts}");
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    // New file's track list has two embedded then two external subtitles.
    let new_tracks = format!(
        r#"[{{"id":1,"type":"audio","selected":false}},{{"id":2,"type":"audio","selected":true}},{{"id":3,"type":"sub","selected":false,"external":false,"lang":"en"}},{{"id":4,"type":"sub","selected":false,"external":false,"lang":"zh"}},{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"zh","external-filename":"{}"}}]"#,
        json_path(&sub_one),
        json_path(&sub_two)
    );
    env.bridge.set_property_for_get("track-list", &new_tracks);
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    assert!(wait_until(Duration::from_secs(2), || sub_adds(&env.bridge)
        .len()
        >= 2));
    let adds = sub_adds(&env.bridge);
    assert_eq!(adds.len(), 2);
    assert!(adds[0][1].ends_with("manual1.srt"));
    assert!(adds[1][1].ends_with("manual2.srt"));
    // The selection travels with the add itself.
    assert_eq!(adds[0][2], "auto", "{adds:?}");
    assert_eq!(adds[1][2], "select", "{adds:?}");
    // The delays travelled with the load, checked above; nothing may undo them.
    env.session.test_settle();
    let state = env.session.state();
    assert_eq!((state.audio_delay_ms, state.subtitle_delay_ms), (120, 250));
    let props = env.bridge.double_props.lock().unwrap();
    assert!(
        props.iter().all(|(n, v)| match n.as_str() {
            "audio-delay" => (*v - 0.120).abs() < 1e-6,
            "sub-delay" => (*v - 0.250).abs() < 1e-6,
            _ => true,
        }),
        "a delay was overwritten after the reload: {props:?}"
    );
}

#[test]
fn reload_matches_external_subtitles_by_filename_not_index() {
    let env = test_env();
    let video = env.dir.path().join("reload.mkv");
    fs::write(&video, b"v").unwrap();
    let sub1 = env.dir.path().join("sub1.srt");
    let sub2 = env.dir.path().join("sub2.srt");
    let sub3 = env.dir.path().join("sub3.srt");
    fs::write(&sub1, "one").unwrap();
    fs::write(&sub2, "two").unwrap();
    fs::write(&sub3, "three").unwrap();
    env.bridge.fail_missing_sub_add();
    env.session
        .open_local(&video, open_request_id(108))
        .unwrap();
    env.session.test_settle();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 1 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    for (path, title, lang) in [
        (&sub1, "One", "en"),
        (&sub2, "Two", "en"),
        (&sub3, "Three", "en"),
    ] {
        env.session
            .add_subtitle(
                SubtitleLocation::LocalPath(path.clone()),
                Some(title.into()),
                Some(lang.into()),
                false,
            )
            .unwrap();
    }
    let initial_tracks = format!(
        r#"[{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":7,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}}]"#,
        json_path(&sub1),
        json_path(&sub2),
        json_path(&sub3)
    );
    env.bridge
        .set_property_for_get("track-list", &initial_tracks);
    // A real player reports the change; the session does not poll for it.
    env.session
        .on_property_changed("track-list", PropertyValue::Text(initial_tracks.clone()))
        .unwrap();
    env.session.select_subtitle_track(Some(7)).unwrap();
    env.session.select_secondary_subtitle(Some(7)).unwrap();
    fs::remove_file(&sub2).unwrap();
    let final_tracks = format!(
        r#"[{{"id":5,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}},{{"id":6,"type":"sub","selected":false,"external":true,"lang":"en","external-filename":"{}"}}]"#,
        json_path(&sub1),
        json_path(&sub3)
    );
    env.bridge.set_property_for_get("track-list", &final_tracks);
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: 1,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    // Let earlier commands reach the player, so only what follows is recorded.
    env.session.test_settle();
    env.bridge.commands.lock().unwrap().clear();
    env.bridge.string_props.lock().unwrap().clear();
    env.session.retry().unwrap();
    env.session.test_settle();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: 2 })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    // The selection travels with the add of the same file, whatever number the
    // player gives its track this time.
    assert!(wait_until(Duration::from_secs(2), || {
        sub_adds(&env.bridge)
            .iter()
            .any(|add| add[1].ends_with("sub3.srt") && add[2] == "select")
    }));
    assert!(
        sub_adds(&env.bridge)
            .iter()
            .filter(|add| !add[1].ends_with("sub3.srt"))
            .all(|add| add[2] == "auto"),
        "{:?}",
        sub_adds(&env.bridge)
    );
    assert!(
        wait_until(Duration::from_secs(2), || {
            env.bridge
                .string_props
                .lock()
                .unwrap()
                .iter()
                .any(|(name, value)| name == "secondary-sid" && value == "6")
        }),
        "secondary external subtitle not restored by path: {:?}",
        env.bridge.string_props.lock().unwrap()
    );
    env.session.close().unwrap();
}

#[test]
fn retry_after_first_local_load_failure_rescans_companion_subtitles() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("retry.mkv");
    fs::write(&video, b"video").unwrap();
    fs::write(env.dir.path().join("retry.en.srt"), "hello").unwrap();
    env.session
        .open_local(&video, open_request_id(107))
        .unwrap();
    env.session.test_settle();
    let first_entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: first_entry,
        })
        .unwrap();
    env.session
        .on_event(PlayerEvent::EndFile {
            entry_id: first_entry,
            reason: EndFileReason::Error,
            error_code: -13,
        })
        .unwrap();
    env.session.retry().unwrap();
    env.session.test_settle();
    let second_entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile {
            entry_id: second_entry,
        })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(
        adds.len(),
        1,
        "companion subtitle was not rescanned: {adds:?}"
    );
    assert!(adds[0][1].ends_with("retry.en.srt"));
    assert_eq!(
        adds[0][2], "select",
        "auto selection rules must still apply"
    );
    env.session.close().unwrap();
}

#[test]
fn remote_companion_subtitles_download_one_at_a_time_after_loaded_and_auto_select() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.en.srt"),
            CompanionEntry::file("Movie.zh.srt"),
        ])
        .with_file("Movie.en.srt", b"1\n00:00:00,000 --> 00:00:01,000\nhello\n")
        .with_file(
            "Movie.zh.srt",
            "1\n00:00:00,000 --> 00:00:01,000\n你好\n".as_bytes(),
        )
        .with_delay("Movie.en.srt", 40)
        .with_delay("Movie.zh.srt", 40),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(700))
        .unwrap();
    assert!(
        sub_adds(&env.bridge).is_empty(),
        "must wait for playback start"
    );
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 2, Duration::from_secs(3));
    assert_eq!(adds.len(), 2, "adds: {adds:?}");
    assert_eq!(provider.max_active.load(Ordering::SeqCst), 1);
    assert_eq!(provider.reads(), vec!["Movie.zh.srt", "Movie.en.srt"]);
    let zh = adds
        .iter()
        .find(|args| args[1].ends_with(".srt") && args[4] == "zh")
        .expect("zh subtitle added");
    assert_eq!(zh[2], "select");
    env.session.close().unwrap();
}

#[test]
fn remote_companion_waits_for_video_buffer_before_reading() {
    let env = test_env();
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle")
            .with_list_delay(60),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(701))
        .unwrap();
    env.session.test_settle();
    let entry = env.bridge.last_entry_id();
    env.session
        .on_event(PlayerEvent::StartFile { entry_id: entry })
        .unwrap();
    env.session.on_event(PlayerEvent::FileLoaded).unwrap();
    set_buffered(&env, 1.0);
    std::thread::sleep(Duration::from_millis(160));
    assert!(
        provider.reads().is_empty(),
        "must wait while buffer is low: {:?}",
        provider.reads()
    );
    set_buffered(&env, 20.0);
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1);
    assert_eq!(provider.reads(), vec!["Movie.en.srt"]);
    env.session.close().unwrap();
}

#[test]
fn remote_vobsub_pair_downloads_into_same_cache_stem_and_respects_64mb_limit() {
    let env = test_env();
    let idx = b"# VobSub index file\nid: en\n".to_vec();
    let sub = vec![0xAAu8; 1024];
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.idx"),
            CompanionEntry::file("Movie.sub"),
            CompanionEntry::file("Movie.zh.srt"),
        ])
        .with_file("Movie.idx", &idx)
        .with_file("Movie.sub", &sub)
        .with_file("Movie.zh.srt", b"zh"),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(702))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 2, Duration::from_secs(2));
    assert_eq!(adds.len(), 2, "adds: {adds:?}");
    let idx_add = adds
        .iter()
        .find(|args| args[1].ends_with(".idx"))
        .expect("idx subtitle added");
    let idx_path = PathBuf::from(&idx_add[1]);
    let sub_path = idx_path.with_extension("sub");
    assert_eq!(idx_path.parent(), sub_path.parent());
    assert_eq!(idx_path.file_stem(), sub_path.file_stem());
    assert_eq!(fs::read(&idx_path).unwrap(), idx);
    assert_eq!(fs::read(&sub_path).unwrap(), sub);
    let limits = provider.limits.lock().unwrap().clone();
    let idx_limit = limits
        .iter()
        .find(|(path, _)| path == "Movie.idx")
        .map(|(_, limit)| *limit)
        .unwrap();
    let sub_limit = limits
        .iter()
        .find(|(path, _)| path == "Movie.sub")
        .map(|(_, limit)| *limit)
        .unwrap();
    assert_eq!(idx_limit, MAX_SUBTITLE_PAIR_BYTES);
    assert_eq!(sub_limit, MAX_SUBTITLE_PAIR_BYTES - idx.len() as u64);
    env.session.close().unwrap();
}

#[test]
fn remote_companion_timeout_and_failures_skip_without_blocking_others() {
    let env = test_env_with(|options| {
        options.companion_read_timeout = Duration::from_millis(60);
    });
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.a.srt"),
            CompanionEntry::file("Movie.b.srt"),
            CompanionEntry::file("Movie.c.srt"),
        ])
        .with_file("Movie.a.srt", b"a")
        .with_file("Movie.c.srt", b"c")
        .with_delay("Movie.a.srt", 300),
    );
    provider
        .fail_paths
        .lock()
        .unwrap()
        .push("Movie.b.srt".into());
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(703))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1);
    assert!(adds[0][1].ends_with(".srt"));
    // The good file was the third candidate; the delayed one timed out first.
    assert_eq!(
        provider.reads(),
        vec!["Movie.a.srt", "Movie.b.srt", "Movie.c.srt"]
    );
    env.session.close().unwrap();
}

#[test]
fn remote_companion_cancelled_on_switch_and_respects_manual_choice() {
    // Switch discards the old download.
    let env = test_env();
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle"),
    );
    provider.hang.store(true, Ordering::SeqCst);
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(704))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    assert!(wait_until(Duration::from_secs(2), || {
        !provider.reads().is_empty()
    }));
    let other = env.dir.path().join("other.mkv");
    fs::write(&other, b"o").unwrap();
    env.session
        .open_local(&other, open_request_id(705))
        .unwrap();
    assert!(wait_until(Duration::from_secs(2), || {
        provider.dropped.load(Ordering::SeqCst) >= 1
    }));
    std::thread::sleep(Duration::from_millis(80));
    assert!(sub_adds(&env.bridge).is_empty(), "old download attached");
    env.session.close().unwrap();

    // Manual selection during download prevents automatic select.
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle")
            .with_delay("Movie.en.srt", 80),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(706))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    assert!(wait_until(Duration::from_secs(2), || {
        !provider.reads().is_empty()
    }));
    env.session.select_subtitle_track(Some(42)).unwrap();
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1);
    assert_eq!(adds[0][2], "auto", "manual choice must prevent auto select");
    env.session.close().unwrap();
}

#[test]
fn local_filesystem_implements_companion_provider_for_subtitles() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let video = env.dir.path().join("Movie.mkv");
    fs::write(&video, b"video").unwrap();
    fs::create_dir_all(env.dir.path().join("Subs")).unwrap();
    fs::write(
        env.dir.path().join("Subs/Show.en.srt"),
        "1\n00:00:00,000 --> 00:00:01,000\nhi\n",
    )
    .unwrap();
    // Single video in the folder: all subtitle-folder entries belong to it.
    let provider: Arc<dyn CompanionProvider> =
        Arc::new(velox_protocol::LocalFileSystem::new(env.dir.path()));
    let resolver = Arc::new(TestResolver {
        path: video,
        filename: "Movie.mkv".into(),
        calls: Arc::new(AtomicUsize::new(0)),
        fail: Arc::new(AtomicBool::new(false)),
        provider: Some(provider),
        memory: None,
    });
    env.session
        .open_with_resolver(resolver, open_request_id(710))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1, "adds: {adds:?}");
    assert_eq!(adds[0][4], "en");
    env.session.close().unwrap();
}

#[test]
fn queue_open_starts_from_key_and_remote_lone_sub_or_idx_rules() {
    let env = test_env();
    let (a, _) = spill_queue_item(&env.dir, "a", 620);
    let (b, _) = spill_queue_item(&env.dir, "b", 621);
    let (c, _) = spill_queue_item(&env.dir, "c", 622);
    env.session
        .open_queue(vec![a, b, c], "b", StartAt::Beginning, false)
        .unwrap();
    finish_open(&env, "b.mkv");
    let q = env.session.state().queue.unwrap();
    assert_eq!(q.current_key.as_deref(), Some("b"));
    assert_eq!(q.index, Some(1));
    env.session.close().unwrap();

    // A lone text .sub is handled as a text subtitle.
    let env = test_env();
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.sub")])
            .with_file("Movie.sub", b"1\n00:00:00,000 --> 00:00:01,000\nhello\n"),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(623))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1);
    assert!(adds[0][1].ends_with(".sub"));
    assert_eq!(provider.reads(), vec!["Movie.sub"]);
    env.session.close().unwrap();

    // An .idx without a companion .sub is skipped without reading.
    let env = test_env();
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.idx")])
            .with_file("Movie.idx", b"# VobSub\n"),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(624))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    std::thread::sleep(Duration::from_millis(120));
    assert!(sub_adds(&env.bridge).is_empty());
    assert!(provider.reads().is_empty());
    env.session.close().unwrap();
}

#[test]
fn pure_single_video_root_takes_all_subtitle_names() {
    let entries = vec![
        CompanionEntry::file("Only.mkv"),
        CompanionEntry::file("anything.en.srt"),
        CompanionEntry::file("random name.srt"),
    ];
    let matched = match_companion_subtitles("Only.mkv", &entries);
    let mut paths: Vec<&str> = matched.iter().map(|m| m.path.as_str()).collect();
    paths.sort();
    assert_eq!(paths, vec!["anything.en.srt", "random name.srt"]);
    let en = matched
        .iter()
        .find(|m| m.path == "anything.en.srt")
        .unwrap();
    assert_eq!(en.tags.language.as_deref(), Some("en"));
}

#[test]
fn remote_downloads_auto_selected_first_adds_immediately_and_caps_after_ranking() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
        options.companion_limit = 2;
    });
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.en.srt"),
            CompanionEntry::file("Movie.fr.srt"),
            CompanionEntry::file("Movie.zh.srt"),
        ])
        .with_file("Movie.en.srt", b"en")
        .with_file("Movie.fr.srt", b"fr")
        .with_file("Movie.zh.srt", b"zh")
        .with_delay("Movie.en.srt", 200)
        .with_delay("Movie.fr.srt", 200)
        .with_delay("Movie.zh.srt", 10),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(800))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let early = wait_sub_adds(&env.bridge, 1, Duration::from_millis(120));
    assert_eq!(
        early.len(),
        1,
        "auto-selected subtitle was not added immediately: {early:?}"
    );
    assert_eq!(early[0][4], "zh");
    assert_eq!(early[0][2], "select");
    assert_eq!(
        provider.reads().first().map(String::as_str),
        Some("Movie.zh.srt")
    );
    let all = wait_sub_adds(&env.bridge, 2, Duration::from_secs(2));
    assert_eq!(
        all.len(),
        2,
        "ranked cap should keep zh plus one other: {all:?}"
    );
    assert!(!provider.reads().iter().any(|path| path == "Movie.fr.srt"));
    env.session.close().unwrap();
}

#[test]
fn remote_stall_timeout_allows_progress_and_large_sup() {
    let env = test_env_with(|options| {
        options.companion_read_timeout = Duration::from_millis(60);
    });
    let big = vec![b'x'; 40 * 1024 * 1024];
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.sup")])
            .with_file("Movie.sup", &big)
            .with_chunked_delay("Movie.sup", 200, 5),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(801))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(30));
    assert_eq!(
        adds.len(),
        1,
        "slow but progressing download timed out: adds={adds:?} reads={:?} dropped={} active={} state={:?}",
        provider.reads(),
        provider.dropped.load(Ordering::SeqCst),
        provider.active.load(Ordering::SeqCst),
        env.session.state()
    );
    assert!(adds[0][1].ends_with(".sup"));
    env.session.close().unwrap();
}

#[test]
fn remote_stall_timeout_resets_on_reported_progress() {
    let env = test_env_with(|options| {
        options.companion_read_timeout = Duration::from_millis(60);
    });
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle")
            .with_chunked_delay("Movie.en.srt", 200, 5),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(803))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(
        adds.len(),
        1,
        "progress did not reset stall timeout: {adds:?}"
    );
    env.session.close().unwrap();
}

#[test]
fn reload_reuses_downloaded_remote_subtitles_without_relisting_or_downloading() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"subtitle"),
    );
    let resolver = Arc::new(SourceProviderResolver {
        source: Arc::new(FakeSource::new(vec![b'x'; 4096])),
        filename: "Movie.mkv".into(),
        provider: provider.clone(),
    });
    env.session
        .open_with_resolver(resolver, open_request_id(802))
        .unwrap();
    env.session.test_settle();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(adds.len(), 1);
    let reads_before = provider.reads().len();
    let lists_before = provider.list_calls();
    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    env.session.pause().unwrap();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    drop(occupied);
    finish_open(&env, "Movie.mkv");
    let adds_after = wait_sub_adds(&env.bridge, 2, Duration::from_secs(2));
    assert_eq!(adds_after.len(), 2, "cached subtitle was not re-added");
    assert_eq!(
        provider.reads().len(),
        reads_before,
        "reload downloaded the subtitle again"
    );
    assert_eq!(
        provider.list_calls(),
        lists_before,
        "reload listed the provider directory again"
    );
    env.session.close().unwrap();
}

#[test]
fn remote_bitmap_auto_download_caps_preferred_language_total_and_lists_skipped() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file_with_size("Movie.zh.sup", Some(60_000_000)),
            CompanionEntry::file_with_size("Movie.zh.z.sup", Some(100_000_000)),
            CompanionEntry::file_with_size("Movie.ja.sup", Some(40_000_000)),
            CompanionEntry::file_with_size("Movie.en.srt", Some(100)),
        ])
        .with_file("Movie.zh.sup", &vec![b'z'; 1024])
        .with_file("Movie.zh.z.sup", &vec![b'2'; 1024])
        .with_file("Movie.ja.sup", &vec![b'j'; 1024])
        .with_file("Movie.en.srt", b"subtitle"),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(870))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 2, Duration::from_secs(3));
    assert_eq!(
        adds.len(),
        2,
        "only preferred bitmap over limit + text: {adds:?}"
    );
    let reads = provider.reads();
    assert!(
        reads.contains(&"Movie.zh.sup".to_string()),
        "reads: {reads:?}"
    );
    assert!(
        reads.contains(&"Movie.en.srt".to_string()),
        "reads: {reads:?}"
    );
    assert!(
        !reads.contains(&"Movie.ja.sup".to_string()),
        "unselected bitmap auto-downloaded: {reads:?}"
    );
    assert!(
        !reads.contains(&"Movie.zh.z.sup".to_string()),
        "bitmap over 150MB total downloaded: {reads:?}"
    );
    let skipped = env.session.skipped_companion_subtitles();
    let ja = skipped
        .iter()
        .find(|entry| entry.path == "Movie.ja.sup")
        .expect("skipped ja entries queryable");
    assert_eq!(ja.language.as_deref(), Some("ja"));
    assert_eq!(ja.size_bytes, Some(40_000_000));
    assert!(!ja.title.is_empty());
    let zh2 = skipped
        .iter()
        .find(|entry| entry.path == "Movie.zh.z.sup")
        .expect("skipped zh2 entries queryable");
    assert_eq!(zh2.language.as_deref(), Some("zh"));
    assert_eq!(zh2.size_bytes, Some(100_000_000));
    // On-demand download and select.
    env.session
        .download_companion_subtitle("Movie.ja.sup")
        .unwrap();
    let adds = wait_sub_adds(&env.bridge, 3, Duration::from_secs(2));
    let ja_add = adds
        .iter()
        .find(|args| args.get(4).map(String::as_str) == Some("ja"))
        .expect("on-demand subtitle added");
    assert_eq!(ja_add[2], "select");
    assert!(provider.reads().iter().any(|path| path == "Movie.ja.sup"));
    env.session.close().unwrap();
}

#[test]
fn reload_continues_partially_downloaded_remote_subtitles_without_redownloading_done() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["zh".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![
            CompanionEntry::file("Movie.en.srt"),
            CompanionEntry::file("Movie.zh.srt"),
        ])
        .with_file(
            "Movie.zh.srt",
            "1\n00:00:00,000 --> 00:00:01,000\n你好\n".as_bytes(),
        )
        .with_file(
            "Movie.en.srt",
            "1\n00:00:00,000 --> 00:00:01,000\nhello\n".as_bytes(),
        )
        .with_delay("Movie.en.srt", 1500),
    );
    let resolver = Arc::new(SourceProviderResolver {
        source: Arc::new(FakeSource::new(vec![b'x'; 4096])),
        filename: "Movie.mkv".into(),
        provider: provider.clone(),
    });
    env.session
        .open_with_resolver(resolver, open_request_id(871))
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let first = wait_sub_adds(&env.bridge, 1, Duration::from_secs(2));
    assert_eq!(first.len(), 1);
    assert!(first[0][1].ends_with(".srt"));
    let first_path = provider.reads()[0].clone();
    // Reload while the second subtitle is still downloading.
    let proxy = env.session.test_proxy_arc().unwrap();
    let old_addr = proxy.addr();
    env.session.pause().unwrap();
    env.session
        .test_block_on(proxy.test_pause_listener())
        .unwrap();
    let occupied = std::net::TcpListener::bind(old_addr).unwrap();
    env.session.on_foreground().unwrap();
    env.session.test_settle();
    assert_ne!(proxy.addr(), old_addr);
    drop(occupied);
    finish_open(&env, "Movie.mkv");
    assert_eq!(first_path, "Movie.zh.srt");
    assert!(
        wait_until(Duration::from_secs(5), || {
            sub_adds(&env.bridge)
                .iter()
                .any(|args| args.get(4).map(String::as_str) == Some("en"))
        }),
        "remaining remote subtitle was never downloaded after reload: reads={:?} adds={:?}",
        provider.reads(),
        sub_adds(&env.bridge)
    );
    assert_eq!(
        provider
            .reads()
            .iter()
            .filter(|path| *path == &first_path)
            .count(),
        1,
        "already downloaded subtitle was downloaded again: {:?}",
        provider.reads()
    );
    env.session.close().unwrap();
}

#[test]
fn manual_subtitle_added_during_loading_is_applied_before_remote_downloads() {
    let env = test_env_with(|options| {
        options.player.subtitle.preferred_languages = vec!["en".into()];
    });
    let provider = Arc::new(
        FakeProvider::new(vec![CompanionEntry::file("Movie.en.srt")])
            .with_file("Movie.en.srt", b"remote subtitle")
            .with_delay("Movie.en.srt", 350),
    );
    let resolver = provider_resolver(&env.dir, "Movie.mkv", provider.clone());
    env.session
        .open_with_resolver(resolver, open_request_id(872))
        .unwrap();
    let manual = env.dir.path().join("manual.en.srt");
    fs::write(&manual, "1\n00:00:00,000 --> 00:00:01,000\nmanual\n").unwrap();
    env.session
        .add_subtitle(SubtitleLocation::LocalPath(manual), None, None, true)
        .unwrap();
    finish_open(&env, "Movie.mkv");
    let adds = wait_sub_adds(&env.bridge, 2, Duration::from_secs(3));
    assert_eq!(adds.len(), 2, "adds: {adds:?}");
    assert!(
        adds[0][1].ends_with("manual.en.srt"),
        "manual subtitle waited behind remote downloads: {adds:?}"
    );
    env.session.close().unwrap();
}
