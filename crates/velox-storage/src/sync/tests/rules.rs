//! One test per rule.

use super::*;

const MINUTE: i64 = 60_000;

fn pair() -> (Store, Device, Device) {
    (Store::default(), device(1), device(2))
}

#[test]
fn a_source_travels_with_folders_and_pins_and_asks_for_its_password() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    a.db.set_folder_in_library(source.id, "films", true, FolderKind::Movie)
        .unwrap();
    a.db.pin_folder(source.id, "films").unwrap();
    a.sync(&mut store, START_MS);
    let outcome = b.sync(&mut store, START_MS + MINUTE);

    let copy = b.live_sources().remove(0);
    assert_eq!(outcome.sources_added, vec![copy.id]);
    assert_eq!(copy.address, source.address);
    let uuid: String = b.sql("SELECT uuid FROM sources");
    assert_eq!(uuid, a.sql::<String>("SELECT uuid FROM sources"));
    assert_eq!(copy.credential_ref, Some(format!("sync-{uuid}")));
    let rule = b.db.effective_folder_rule(copy.id, "films").unwrap();
    assert_eq!(rule.kind, FolderKind::Movie);
    assert_eq!(
        b.rows("SELECT path FROM pinned_folders"),
        vec!["films".to_string()]
    );
    for (name, record) in &store.records {
        assert!(
            !record.content.contains("local-share"),
            "{name} has a password reference"
        );
    }
}

#[test]
fn a_local_folder_stays_on_its_device() {
    let (mut store, mut a, mut b) = pair();
    let folder =
        a.db.create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "Downloads".into(),
            address: "/fictional/downloads".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap();
    let file = a.scan(folder.id, &["a.mkv"])[0];
    a.play(file, 10_000, START_MS);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    assert!(b.live_sources().is_empty());
    assert!(store.records.values().all(|record| record.kind == "device"));
}

#[test]
fn progress_of_a_title_reaches_another_file_of_it_and_names_the_device() {
    let (mut store, mut a, mut b) = pair();
    let local =
        a.db.create_source(&SourceInput {
            kind: SourceKind::Local,
            name: "Phone".into(),
            address: "/fictional/phone".into(),
            options: String::new(),
            credential_ref: None,
        })
        .unwrap();
    let file = a.scan(local.id, &["copy.mkv"])[0];
    a.movie(file, 7);
    let share = b.add_source("share");
    let other = b.scan(share.id, &["films/original.mkv"])[0];
    b.movie(other, 7);

    a.play(file, 142_000, START_MS);
    a.sync(&mut store, START_MS);
    let outcome = b.sync(&mut store, START_MS + MINUTE);

    assert_eq!(outcome.progress_applied, 1);
    assert_eq!(b.position(other), Some(142_000));
    let there = Some(PlayedOn {
        name: "Device 1".into(),
        model: "Test".into(),
    });
    assert_eq!(devices_shown(&b, share.id, other), [&there, &there, &there]);
    assert_eq!(devices_shown(&a, local.id, file), [&None, &None, &None]);
    // Playing it here makes it this device's again.
    b.play(other, 143_000, START_MS + 2 * MINUTE);
    assert_eq!(devices_shown(&b, share.id, other), [&None, &None, &None]);
}

/// The device named by the file's own progress, the folder listing and the
/// continue watching row.
fn devices_shown(device: &Device, source: u64, file: u64) -> [&'static Option<PlayedOn>; 3] {
    let own = device.db.get_play_state(file).unwrap().unwrap().from_device;
    let folder = if device.db.list_folder(source, "films").unwrap().is_empty() {
        device.db.list_folder(source, "").unwrap()
    } else {
        device.db.list_folder(source, "films").unwrap()
    };
    let listed = folder
        .into_iter()
        .find(|entry| entry.file_id == file)
        .and_then(|entry| entry.progress)
        .unwrap()
        .from_device;
    let row = device.db.get_continue_watching(10).unwrap().remove(0);
    [own, listed, row.from_device].map(|value| &*Box::leak(Box::new(value)))
}

#[test]
fn progress_waits_for_its_file() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let files = a.scan(source.id, &["named.mkv", "unnamed.mkv"]);
    a.movie(files[0], 7);
    a.play(files[0], 11_000, START_MS);
    a.play(files[1], 22_000, START_MS + 1);
    a.sync(&mut store, START_MS + MINUTE);
    let outcome = b.sync(&mut store, START_MS + 2 * MINUTE);
    assert_eq!(outcome.progress_waiting, 2);

    let copy = b.live_sources().remove(0);
    let there = b.scan(copy.id, &["named.mkv", "unnamed.mkv"]);
    assert_eq!(b.position(there[0]), Some(11_000));
    assert_eq!(b.position(there[1]), Some(22_000));
}

#[test]
fn a_file_known_only_by_its_title_is_filled_when_it_is_matched() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.movie(file, 7);
    a.play(file, 11_000, START_MS);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    let other = b.add_source("elsewhere");
    let there = b.scan(other.id, &["different name.mkv"])[0];
    assert_eq!(b.position(there), None);
    b.movie(there, 7);
    assert_eq!(b.position(there), Some(11_000));
}

#[test]
fn newer_progress_here_is_not_overwritten_when_the_file_is_matched() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.movie(file, 7);
    a.play(file, 11_000, START_MS);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    let other = b.add_source("elsewhere");
    let there = b.scan(other.id, &["b.mkv"])[0];
    b.play(there, 99_000, START_MS + MINUTE);
    b.movie(there, 7);
    assert_eq!(b.position(there), Some(99_000));
    b.sync(&mut store, START_MS + 2 * MINUTE);
    a.sync(&mut store, START_MS + 3 * MINUTE);
    assert_eq!(a.position(file), Some(99_000));
}

#[test]
fn marking_a_series_watched_marks_it_everywhere_and_unmarking_too() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let files = a.scan(source.id, &["s/1.mkv", "s/2.mkv"]);
    let show = a.show(&[(files[0], 1), (files[1], 2)], 30);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    let copy = b.live_sources().remove(0);
    let there = b.scan(copy.id, &["s/1.mkv", "s/2.mkv"]);
    b.show(&[(there[0], 1), (there[1], 2)], 30);

    a.at(START_MS + MINUTE);
    a.db.mark_show_watched(show, true).unwrap();
    a.sync(&mut store, START_MS + MINUTE);
    b.sync(&mut store, START_MS + MINUTE);
    let watched = "SELECT COUNT(*) FROM play_states WHERE watched = 1";
    assert_eq!(b.sql::<i64>(watched), 2);

    a.at(START_MS + 2 * MINUTE);
    a.db.mark_show_watched(show, false).unwrap();
    a.sync(&mut store, START_MS + 2 * MINUTE);
    b.sync(&mut store, START_MS + 2 * MINUTE);
    assert_eq!(b.sql::<i64>(watched), 0);
}

#[test]
fn a_file_missing_from_a_scan_sends_nothing() {
    let (mut store, mut a, _) = pair();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.play(file, 11_000, START_MS);
    a.sync(&mut store, START_MS);
    a.sync(&mut store, START_MS);
    a.scan(source.id, &["b.mkv"]);
    assert_eq!(a.db.sync_pending_names().unwrap(), Vec::<String>::new());
}

#[test]
fn what_is_written_back_is_not_sent_again() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.movie(file, 7);
    a.play(file, 11_000, START_MS);
    a.db.sync_set_setting("speed", Some("1.5")).unwrap();
    a.db.save_track_choice(
        &TrackScope::Movie(1),
        TrackSlot::Subtitle,
        &TrackChoice::Off,
    )
    .unwrap();
    a.sync(&mut store, START_MS);
    let other = b.add_source("elsewhere");
    let there = b.scan(other.id, &["a.mkv"])[0];
    b.movie(there, 7);
    b.sync(&mut store, START_MS + MINUTE);

    assert_eq!(b.position(there), Some(11_000));
    assert_eq!(
        b.db.sync_settings().unwrap(),
        vec![("speed".into(), "1.5".into())]
    );
    assert_eq!(
        b.db.track_choices(&TrackScope::Movie(1)).unwrap().subtitle,
        Some(TrackChoice::Off)
    );
    let sent: Vec<String> = b.db.sync_pending_names().unwrap();
    assert!(
        sent.iter()
            .all(|name| name.starts_with("device.") || name.starts_with("source.")),
        "{sent:?}"
    );
}

#[test]
fn the_later_change_wins_and_a_tie_goes_to_the_larger_device() {
    for (first, second, wins) in [(MINUTE, 0, "one"), (0, 0, "two")] {
        let (mut store, mut a, mut b) = pair();
        b.db.sync_fetch_completed().unwrap();
        a.at(START_MS + first);
        a.db.sync_set_setting("s", Some("one")).unwrap();
        b.at(START_MS + second);
        b.db.sync_set_setting("s", Some("two")).unwrap();
        a.sync(&mut store, START_MS + 2 * MINUTE);
        b.sync(&mut store, START_MS + 2 * MINUTE);
        a.sync(&mut store, START_MS + 2 * MINUTE);
        for device in [&a, &b] {
            assert_eq!(device.db.sync_settings().unwrap()[0].1, wins);
        }
    }
}

#[test]
fn a_clock_far_ahead_counts_as_the_time_the_store_saw() {
    let (mut store, mut a, mut b) = pair();
    a.skew_ms = 24 * 60 * MINUTE;
    a.at(START_MS);
    a.db.sync_set_setting("s", Some("fast")).unwrap();
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS + MINUTE);
    b.at(START_MS + 10 * MINUTE);
    b.db.sync_set_setting("s", Some("later")).unwrap();
    b.sync(&mut store, START_MS + 10 * MINUTE);
    a.sync(&mut store, START_MS + 11 * MINUTE);
    for device in [&a, &b] {
        assert_eq!(device.db.sync_settings().unwrap()[0].1, "later");
    }
}

#[test]
fn a_change_made_here_follows_the_record_it_replaces_even_with_a_slow_clock() {
    let (mut store, mut a, mut b) = pair();
    b.skew_ms = -60 * MINUTE;
    a.db.sync_set_setting("s", Some("one")).unwrap();
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS + MINUTE);
    b.db.sync_set_setting("s", Some("two")).unwrap();
    b.sync(&mut store, START_MS + 2 * MINUTE);
    a.sync(&mut store, START_MS + 3 * MINUTE);
    assert_eq!(a.db.sync_settings().unwrap()[0].1, "two");
}

#[test]
fn who_joins_takes_the_settings_that_are_there() {
    let (mut store, mut a, mut b) = pair();
    a.db.sync_set_setting("s", Some("cloud")).unwrap();
    a.sync(&mut store, START_MS);
    b.at(START_MS + MINUTE);
    b.db.sync_set_setting("s", Some("mine")).unwrap();
    b.db.sync_set_setting("only here", Some("kept")).unwrap();
    b.sync(&mut store, START_MS + 2 * MINUTE);
    a.sync(&mut store, START_MS + 3 * MINUTE);
    let both = vec![
        ("only here".to_string(), "kept".to_string()),
        ("s".to_string(), "cloud".to_string()),
    ];
    assert_eq!(a.db.sync_settings().unwrap(), both);
    assert_eq!(b.db.sync_settings().unwrap(), both);
}

#[test]
fn a_source_added_twice_becomes_one_and_its_progress_follows() {
    let (mut store, mut a, mut b) = pair();
    let first = a.add_source("share");
    let file = a.scan(first.id, &["a.mkv"])[0];
    let second = b.add_source("share");
    let there = b.scan(second.id, &["a.mkv", "b.mkv"]);
    b.db.set_folder_in_library(second.id, "extras", false, FolderKind::Auto)
        .unwrap();
    a.play(file, 11_000, START_MS);
    b.play(there[1], 22_000, START_MS);
    let uuids = [
        a.sql::<String>("SELECT uuid FROM sources"),
        b.sql::<String>("SELECT uuid FROM sources"),
    ];
    let smaller = uuids.iter().min().unwrap();
    for round in 0..4 {
        a.sync(&mut store, START_MS + (2 * round + 1) * MINUTE);
        b.sync(&mut store, START_MS + (2 * round + 2) * MINUTE);
    }
    for device in [&a, &b] {
        assert_eq!(device.live_sources().len(), 1);
        assert_eq!(
            &device.sql::<String>("SELECT uuid FROM sources WHERE removed_at_epoch_sec IS NULL"),
            smaller
        );
        assert_eq!(device.sql::<i64>("SELECT COUNT(*) FROM library_folders"), 1);
    }
    assert_eq!(b.position(there[0]), Some(11_000));
    let copy = a.scan(a.live_sources()[0].id, &["a.mkv", "b.mkv"]);
    assert_eq!(a.position(copy[1]), Some(22_000));
}

#[test]
fn removal_travels_and_the_later_of_removing_and_editing_wins() {
    let (mut store, mut a, mut b) = pair();
    let one = a.add_source("one");
    let two = a.add_source("two");
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    let on_b = b.live_sources();

    // One is edited, then removed; two is removed, then edited.
    b.at(START_MS + MINUTE);
    b.db.update_source(
        on_b[0].id,
        &SourceInput {
            name: "edited".into(),
            ..smb("one")
        },
    )
    .unwrap();
    a.at(START_MS + 2 * MINUTE);
    a.db.remove_source(one.id).unwrap();
    a.at(START_MS + MINUTE);
    a.db.remove_source(two.id).unwrap();
    b.at(START_MS + 2 * MINUTE);
    b.db.update_source(
        on_b[1].id,
        &SourceInput {
            name: "kept".into(),
            ..smb("two")
        },
    )
    .unwrap();
    a.sync(&mut store, START_MS + 3 * MINUTE);
    let outcome = b.sync(&mut store, START_MS + 4 * MINUTE);
    assert_eq!(outcome.sources_removed, vec![on_b[0].id]);
    a.sync(&mut store, START_MS + 5 * MINUTE);
    for device in [&a, &b] {
        let names: Vec<String> = device.live_sources().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["kept"]);
    }
}

#[test]
fn progress_of_a_media_server_stays_with_the_server() {
    let (mut store, mut a, mut b) = pair();
    let server =
        a.db.create_source(&SourceInput {
            kind: SourceKind::Jellyfin,
            name: "Server".into(),
            address: "https://media.example.invalid".into(),
            options: "{}".into(),
            credential_ref: None,
        })
        .unwrap();
    let file = a.scan(server.id, &["item"])[0];
    a.movie(file, 7);
    a.play(file, 11_000, START_MS);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    assert_eq!(b.live_sources()[0].kind, SourceKind::Jellyfin);
    assert!(store
        .records
        .values()
        .all(|record| record.kind != "progress"));

    // The same title elsewhere does not write to the server's file either.
    let share = b.add_source("share");
    let there = b.scan(share.id, &["a.mkv"])[0];
    b.movie(there, 7);
    b.play(there, 22_000, START_MS + MINUTE);
    b.sync(&mut store, START_MS + MINUTE);
    a.sync(&mut store, START_MS + 2 * MINUTE);
    assert_eq!(a.position(file), Some(11_000));
}

#[test]
fn what_is_switched_off_is_kept_and_used_when_switched_on() {
    let (mut store, mut a, mut b) = pair();
    let off = SyncSwitches {
        sources: false,
        progress: false,
        settings: false,
    };
    let on = SyncSwitches {
        sources: true,
        progress: true,
        settings: true,
    };
    b.db.sync_set_switches(off).unwrap();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.movie(file, 7);
    a.play(file, 11_000, START_MS);
    a.db.sync_set_setting("s", Some("v")).unwrap();
    a.sync(&mut store, START_MS);

    let local = b.add_source("mine");
    let there = b.scan(local.id, &["a.mkv"])[0];
    b.movie(there, 7);
    b.sync(&mut store, START_MS + MINUTE);
    assert_eq!(b.live_sources().len(), 1);
    assert_eq!(b.position(there), None);
    assert!(b.db.sync_settings().unwrap().is_empty());
    assert!(b.db.sync_pending_names().unwrap().is_empty());

    let outcome = b.db.sync_set_switches(on).unwrap();
    assert_eq!(outcome.sources_added.len(), 1);
    assert_eq!(outcome.settings_changed, ["s"]);
    assert_eq!(b.position(there), Some(11_000));
    assert!(!b.db.sync_pending_names().unwrap().is_empty());
}

#[test]
fn after_a_reset_everything_local_is_sent_again() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let file = a.scan(source.id, &["a.mkv"])[0];
    a.play(file, 11_000, START_MS);
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    b.db.sync_set_setting("s", Some("v")).unwrap();
    b.sync(&mut store, START_MS);
    a.sync(&mut store, START_MS);

    // The data is taken out of the store.
    let mut store = Store::default();
    a.position = 0;
    a.db.sync_reset().unwrap();
    assert_eq!(a.position(file), Some(11_000));
    assert_eq!(a.db.sync_settings().unwrap().len(), 1);
    a.sync(&mut store, START_MS + MINUTE);
    let kinds: BTreeSet<&str> = store.records.values().map(|r| r.kind.as_str()).collect();
    assert_eq!(
        kinds,
        BTreeSet::from(["device", "progress", "setting", "source"])
    );
    assert_eq!(a.db.sync_summary().unwrap().devices.len(), 1);
}

#[test]
fn unknown_kinds_and_fields_are_kept() {
    let (mut store, mut a, mut b) = pair();
    a.add_source("share");
    a.db.sync_set_setting("s", Some("v")).unwrap();
    a.sync(&mut store, START_MS);
    for record in store.records.values_mut() {
        let mut content: serde_json::Value = serde_json::from_str(&record.content).unwrap();
        content["added_later"] = json!({ "by": "a newer version" });
        content["v"] = json!(9);
        record.content = content.to_string();
        record.server_modified_ms += 1;
    }
    let newer = StoredRecord {
        name: "match.0123".into(),
        kind: "match".into(),
        content: r#"{"v":1,"x":true}"#.into(),
        modified_ms: START_MS,
        device_id: "device-9".into(),
        deleted: false,
        server_tag: vec![9],
        server_modified_ms: START_MS,
    };
    b.take(
        store
            .records
            .values()
            .cloned()
            .chain([newer.clone()])
            .collect(),
    );
    assert_eq!(
        b.db.sync_record(&newer.name).unwrap().unwrap().content,
        newer.content
    );

    b.at(START_MS + MINUTE);
    let copy = b.live_sources().remove(0);
    b.db.update_source(
        copy.id,
        &SourceInput {
            name: "renamed".into(),
            ..smb("share")
        },
    )
    .unwrap();
    b.db.sync_set_setting("s", Some("w")).unwrap();
    b.position = store.log.len();
    b.send(&mut store, START_MS + MINUTE, &mut || false);
    for kind in ["source", "setting"] {
        let record = store.records.values().find(|r| r.kind == kind).unwrap();
        assert!(
            record.content.contains("newer version"),
            "{}",
            record.content
        );
        assert!(record.content.contains(r#""v":9"#), "{}", record.content);
    }
    a.sync(&mut store, START_MS + 2 * MINUTE);
    assert_eq!(a.live_sources()[0].name, "renamed");
}

#[test]
fn a_track_choice_of_a_folder_follows_its_source() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let scope = |source_id| TrackScope::Folder {
        source_id,
        folder: "clips".into(),
    };
    a.db.save_track_choice(&scope(source.id), TrackSlot::Subtitle, &TrackChoice::Off)
        .unwrap();
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS);
    let copy = b.live_sources().remove(0);
    assert_eq!(
        b.db.track_choices(&scope(copy.id)).unwrap().subtitle,
        Some(TrackChoice::Off)
    );
    b.at(START_MS + MINUTE);
    b.db.forget_track_choices(&scope(copy.id)).unwrap();
    b.sync(&mut store, START_MS + MINUTE);
    a.sync(&mut store, START_MS + MINUTE);
    assert!(a.db.track_choices(&scope(source.id)).unwrap().is_empty());
}

#[test]
fn an_older_copy_from_the_store_changes_nothing() {
    let (mut store, mut a, mut b) = pair();
    a.db.sync_set_setting("s", Some("one")).unwrap();
    a.sync(&mut store, START_MS);
    let old: Vec<StoredRecord> = store.records.values().cloned().collect();
    b.sync(&mut store, START_MS);
    a.at(START_MS + MINUTE);
    a.db.sync_set_setting("s", Some("two")).unwrap();
    a.sync(&mut store, START_MS + MINUTE);
    b.sync(&mut store, START_MS + MINUTE);
    b.take(old);
    assert_eq!(b.db.sync_settings().unwrap()[0].1, "two");
    assert!(b
        .db
        .sync_pending_names()
        .unwrap()
        .iter()
        .all(|name| name.starts_with("device.")));
}

#[test]
fn old_deletions_can_be_cleared() {
    let (mut store, mut a, _) = pair();
    let source = a.add_source("share");
    a.sync(&mut store, START_MS);
    a.db.remove_source(source.id).unwrap();
    a.sync(&mut store, START_MS + MINUTE);
    let day = 24 * 60 * MINUTE;
    a.at(START_MS + 179 * day);
    assert!(a.db.sync_expired_deletions().unwrap().is_empty());
    a.at(START_MS + 181 * day);
    let names = a.db.sync_expired_deletions().unwrap();
    assert_eq!(names.len(), 1);
    a.db.sync_forget(&names).unwrap();
    assert!(a.db.sync_record(&names[0]).unwrap().is_none());
}

#[test]
fn the_summary_counts_sources_titles_and_devices() {
    let (mut store, mut a, mut b) = pair();
    let source = a.add_source("share");
    let files = a.scan(source.id, &["1.mkv", "2.mkv", "plain.mkv"]);
    a.show(&[(files[0], 1), (files[1], 2)], 30);
    for (index, file) in files.iter().enumerate() {
        a.play(*file, 11_000, START_MS + index as i64);
    }
    a.sync(&mut store, START_MS + MINUTE);
    b.sync(&mut store, START_MS + 2 * MINUTE);
    let summary = b.db.sync_summary().unwrap();
    assert_eq!((summary.sources, summary.titles_with_progress), (1, 2));
    assert_eq!(summary.devices.len(), 2);
    assert_eq!(summary.devices.iter().filter(|d| d.this_device).count(), 1);
}

#[test]
fn looking_for_missed_removals_keeps_an_edit_not_yet_sent() {
    let (mut store, mut a, mut b) = pair();
    a.add_source("share");
    a.sync(&mut store, START_MS);
    b.sync(&mut store, START_MS + MINUTE);
    let copy = b.live_sources().remove(0);
    b.at(START_MS + 2 * MINUTE);
    b.db.update_source(
        copy.id,
        &SourceInput {
            name: "Renamed here".into(),
            ..smb("share")
        },
    )
    .unwrap();

    assert!(b.db.sync_pending_removals().unwrap().is_empty());

    assert_eq!(b.live_sources()[0].name, "Renamed here");
}

#[test]
fn a_match_taken_back_is_not_a_change_of_the_users() {
    let mut store = Store::default();
    let mut a = device(1);
    a.at(START_MS);
    let source = a.add_source("films");
    let files = a.scan(source.id, &["a.mkv", "b.mkv"]);
    let first = a.movie(files[0], 7);
    a.movie(files[1], 8);
    a.play(files[0], 11_000, START_MS);
    a.db.save_track_choice(
        &TrackScope::Movie(first),
        TrackSlot::Subtitle,
        &TrackChoice::Off,
    )
    .unwrap();
    a.sync(&mut store, START_MS);
    let choices = "SELECT scope_id || slot || choice || changed_ms FROM track_choices ORDER BY 1";
    let records = "SELECT name || deleted || queued || modified_ms || content
                   FROM sync_records WHERE kind IN ('progress', 'tracks') ORDER BY 1";
    let before = (a.rows(choices), a.rows(records));

    // Onto a film that has no choice of its own, and back before a send.
    a.at(START_MS + 1_000);
    let undo =
        a.db.rematch(&crate::Rematch::Movie {
            files: vec![(files[0], None)],
            scrape: Box::new(movie_scrape(8)),
        })
        .unwrap();
    assert!(a.db.undo_rematch(&undo).unwrap());

    let fresh: i64 = a.sql("SELECT COUNT(*) FROM sync_dirty WHERE fresh = 1");
    assert_eq!(fresh, 0);
    a.sync(&mut store, START_MS + 2_000);
    // The same records under the same keys, and none says "removed".
    assert_eq!((a.rows(choices), a.rows(records)), before);
}
