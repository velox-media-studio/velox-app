//! Every function that writes a synced table is listed here, with the test of
//! what it records. A new one fails this test until it is added to the list.

use super::*;
use std::path::Path;

const TABLES: [&str; 6] = [
    "play_states",
    "track_choices",
    "sources",
    "library_folders",
    "pinned_folders",
    "sync_settings",
];

/// `file: function`, and why what it writes is or is not a change of the user's.
const WRITERS: &[(&str, &str)] = &[
    (
        "choices.rs: forget_track_choices",
        "a choice dropped: a deletion",
    ),
    ("choices.rs: save_track_choice", "a choice made"),
    ("folders.rs: pin_folder", "a pin: the source changes"),
    (
        "folders.rs: replace_rules",
        "folders to scan: the source changes; muted when written back",
    ),
    (
        "folders.rs: set_folder_in_library",
        "a folder to scan: the source changes",
    ),
    (
        "folders.rs: unpin_folder",
        "a pin removed: the source changes",
    ),
    (
        "links.rs: transfer_track_choices",
        "a choice follows a new match: the removal is muted",
    ),
    (
        "media/complete.rs: touch_source_scan_time",
        "scan times are not synced",
    ),
    (
        "media/server.rs: write_played",
        "playback as a media server has it: its files are never sent",
    ),
    (
        "media/server_progress.rs: write_server_states",
        "a media server's own files, which never sync",
    ),
    ("progress.rs: mark_files", "watched marks"),
    ("progress.rs: save_play_state_sql", "playback"),
    (
        "progress.rs: undo_watched_change",
        "watched marks taken back",
    ),
    (
        "sources/crud.rs: purge_source",
        "choices of titles that leave with it: muted",
    ),
    (
        "sources/crud.rs: record_first_full_scan",
        "scan state is not synced",
    ),
    (
        "sources/crud.rs: remove_source_as",
        "a source removed; muted when another device did",
    ),
    ("sources/crud.rs: reorder_sources", "the order of sources"),
    (
        "sources/crud.rs: set_source_available",
        "availability is not synced",
    ),
    (
        "sources/crud.rs: set_source_last_connected_at",
        "connection times are not synced",
    ),
    ("sources/crud.rs: update_source", "a source edited"),
    ("sources/mod.rs: insert_source_tx", "a source added"),
    (
        "sources/moves.rs: apply_confirmed_move",
        "a state moving with its file: muted",
    ),
    ("sources/scan.rs: abort_scan", "scan state is not synced"),
    ("sources/scan.rs: cancel_scan", "scan state is not synced"),
    ("sources/scan.rs: fail_scan", "scan state is not synced"),
    (
        "sources/scan.rs: finish_scan_with_options",
        "scan state is not synced",
    ),
    ("sync/apply.rs: insert", "written back: muted"),
    ("sync/apply.rs: pins", "written back: muted"),
    ("sync/apply.rs: progress", "written back: muted"),
    ("sync/apply.rs: settings", "written back: muted"),
    ("sync/apply.rs: sources", "written back: muted"),
    ("sync/apply.rs: tracks", "written back: muted"),
    ("sync/apply.rs: update", "written back: muted"),
    ("sync/mod.rs: sync_set_setting", "a setting changed"),
];

fn writes_synced_table(line: &str) -> bool {
    [
        "INSERT INTO ",
        "INSERT OR REPLACE INTO ",
        "INSERT OR IGNORE INTO ",
        "UPDATE ",
        "DELETE FROM ",
    ]
    .iter()
    .any(|verb| {
        line.match_indices(verb).any(|(at, _)| {
            let rest = &line[at + verb.len()..];
            TABLES.iter().any(|table| {
                rest.strip_prefix(table).is_some_and(|after| {
                    !after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
            })
        })
    })
}

fn function_name(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let line = line
        .strip_prefix("pub(crate) ")
        .or_else(|| line.strip_prefix("pub(super) "))
        .or_else(|| line.strip_prefix("pub "))
        .unwrap_or(line);
    let rest = line.strip_prefix("fn ")?;
    rest.split(['(', '<']).next()
}

fn collect_writers(root: &Path, dir: &Path, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("dir") {
        let path = entry.expect("entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() {
            if name != "tests" {
                collect_writers(root, &path, found);
            }
            continue;
        }
        if !name.ends_with(".rs") || name == "schema.rs" || name == "tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("source");
        let relative = path
            .strip_prefix(root)
            .expect("inside")
            .display()
            .to_string();
        let mut function = "";
        for line in text.lines() {
            // Test modules at the end of a file.
            if line == "#[cfg(test)]" && text.contains("\nmod tests {") {
                break;
            }
            if let Some(name) = function_name(line) {
                function = name;
            }
            if writes_synced_table(line) {
                found.insert(format!("{relative}: {function}"));
            }
        }
    }
}

#[test]
fn every_writer_of_a_synced_table_is_known() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeSet::new();
    collect_writers(&root, &root, &mut found);
    let known: BTreeSet<String> = WRITERS.iter().map(|(name, _)| name.to_string()).collect();
    assert_eq!(
        found, known,
        "a function writes a synced table: decide whether it records a change, \
         test it, then list it here"
    );
}

#[test]
fn every_change_of_the_users_is_recorded_and_nothing_else() {
    let device = device(1);
    let db = &device.db;
    let queued = |what: &str| {
        let conn = db.write_conn().expect("conn");
        let mut statement = conn
            .prepare("SELECT DISTINCT kind FROM sync_dirty ORDER BY kind")
            .expect("prepare");
        let kinds: Vec<i64> = statement
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("kinds");
        conn.execute("DELETE FROM sync_dirty", [])
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        kinds
    };
    const SOURCE: i64 = 1;
    const PROGRESS: i64 = 2;
    const TRACKS: i64 = 3;
    const SETTING: i64 = 4;

    let source = device.add_source("share");
    assert_eq!(queued("insert"), [SOURCE]);
    let files = device.scan(source.id, &["films/a.mkv", "s/1.mkv", "s/2.mkv"]);
    assert_eq!(queued("scan"), [0i64; 0], "a scan is not the user's change");
    db.set_source_available(source.id, false).unwrap();
    db.set_source_last_connected_at(source.id, 1).unwrap();
    assert_eq!(queued("status"), [0i64; 0]);
    db.update_source(
        source.id,
        &SourceInput {
            name: "n".into(),
            ..smb("share")
        },
    )
    .unwrap();
    assert_eq!(queued("update"), [SOURCE]);
    let other = device.add_source("second");
    queued("second");
    db.reorder_sources(&[other.id, source.id]).unwrap();
    assert_eq!(queued("reorder"), [SOURCE]);
    db.set_folder_in_library(source.id, "films", true, FolderKind::Movie)
        .unwrap();
    assert_eq!(queued("folder"), [SOURCE]);
    db.set_library_folders(source.id, &[]).unwrap();
    assert_eq!(queued("folders"), [SOURCE]);
    db.pin_folder(source.id, "films").unwrap();
    assert_eq!(queued("pin"), [SOURCE]);
    db.unpin_folder(source.id, "films").unwrap();
    assert_eq!(queued("unpin"), [SOURCE]);

    let movie = device.movie(files[0], 7);
    let show = device.show(&[(files[1], 1), (files[2], 2)], 30);
    queued("matches");
    db.save_play_state(files[0], 1_000, 600_000, false, 1)
        .unwrap();
    assert_eq!(queued("playback"), [PROGRESS]);
    db.mark_file_watched(files[0], true).unwrap();
    assert_eq!(queued("file"), [PROGRESS]);
    db.mark_movie_watched(movie, false).unwrap();
    assert_eq!(queued("movie"), [PROGRESS]);
    let change = db.mark_show_watched(show, true).unwrap();
    assert_eq!(queued("show"), [PROGRESS]);
    db.undo_watched_change(&change).unwrap();
    assert_eq!(queued("undo"), [PROGRESS]);
    db.mark_season_watched(show, 1, true).unwrap();
    assert_eq!(queued("season"), [PROGRESS]);
    db.mark_show_watched(show, false).unwrap();
    queued("reset");
    db.mark_episodes_before_watched(show, 1, 2).unwrap();
    assert_eq!(queued("before"), [PROGRESS]);
    db.mark_paths_watched(source.id, &["films/a.mkv".into()], true)
        .unwrap();
    assert_eq!(queued("paths"), [PROGRESS]);

    db.save_track_choice(
        &TrackScope::Movie(movie),
        TrackSlot::Audio,
        &TrackChoice::Off,
    )
    .unwrap();
    assert_eq!(queued("choice"), [TRACKS]);
    db.forget_track_choices(&TrackScope::Movie(movie)).unwrap();
    assert_eq!(queued("forget"), [TRACKS]);
    db.sync_set_setting("s", Some("1")).unwrap();
    assert_eq!(queued("setting"), [SETTING]);
    db.sync_set_setting("s", Some("1")).unwrap();
    assert_eq!(queued("same setting"), [0i64; 0]);
    db.sync_set_setting("s", None).unwrap();
    assert_eq!(queued("no setting"), [SETTING]);

    db.save_track_choice(
        &TrackScope::Movie(movie),
        TrackSlot::Audio,
        &TrackChoice::Off,
    )
    .unwrap();
    queued("choice again");
    db.remove_source(source.id).unwrap();
    assert_eq!(queued("remove"), [SOURCE]);
    db.purge_source(source.id).unwrap();
    assert_eq!(
        queued("purge"),
        [0i64; 0],
        "what leaves with a source is not sent"
    );
    db.remove_synced_source(other.id).unwrap();
    assert_eq!(queued("removed elsewhere"), [0i64; 0]);
}

#[test]
fn what_belongs_to_a_media_server_never_leaves_the_device() {
    let mut device = device(1);
    let share = device.add_source("share");
    let server = device
        .db
        .create_source(&SourceInput {
            kind: SourceKind::Jellyfin,
            name: "server".into(),
            address: "http://server.invalid:8096".into(),
            options: String::new(),
            credential_ref: None,
        })
        .expect("server");
    let local = device.scan(share.id, &["films/a.mkv"])[0];
    // The server's paths are ids; `qz` marks everything that must stay here.
    let remote = device.scan(server.id, &["qzfolder/qzitem/qzversion"])[0];
    let movie = device.movie(local, 7);
    assert_eq!(device.movie(remote, 7), movie);
    for (key, value) in [
        ("media_server.install_id", "qz-install"),
        ("velox.session.2", "qz-session"),
        ("server_import.2.qzfolder", "qz-time"),
    ] {
        device.db.set_setting(key, value).expect("setting");
    }

    let mut store = Store::default();
    let sent = |store: &Store| -> String {
        store
            .since(0)
            .into_iter()
            .map(|record| format!("{} {}\n", record.name, record.content))
            .collect()
    };
    let clean = |text: &str| {
        for word in ["qz", "media_server", "velox.session", "server_import"] {
            assert!(!text.contains(word), "{word}: {text}");
        }
    };

    device
        .db
        .save_play_state(remote, 1_000, 600_000, false, 1)
        .expect("progress");
    device.send(&mut store, START_MS, &mut || false);
    let text = sent(&store);
    clean(&text);
    assert!(!text.contains("position_ms"), "{text}");

    // What the progress sync writes of the server's state stays here as well.
    device
        .db
        .write_server_states(
            &[crate::ServerStateWrite {
                files: vec![(remote, u64::MAX)],
                server: crate::ServerPlayed {
                    position_ms: 2_000,
                    watched: false,
                    last_played_at_epoch_sec: Some(2),
                },
                apply_to: Some(remote),
            }],
            2,
        )
        .expect("followed");
    device.db.mark_file_watched(remote, true).expect("by file");
    device.send(&mut store, START_MS + 500, &mut || false);
    let text = sent(&store);
    clean(&text);
    assert!(!text.contains("position_ms"), "{text}");

    // Marking the whole film reaches the server's file too.
    device.db.mark_movie_watched(movie, true).expect("watched");
    device.send(&mut store, START_MS + 1_000, &mut || false);
    let text = sent(&store);
    clean(&text);
    assert!(text.contains("position_ms"), "{text}");
}
