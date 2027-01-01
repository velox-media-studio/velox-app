use super::*;
use crate::FinishScanOptions;
use rusqlite::OptionalExtension;
use velox_model::library::{
    AttachmentKind, ConfirmedMove, FolderAttachment, FolderKind, LibraryFolderRule,
};

fn revision(db: &VeloxDatabase) -> u64 {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT revision FROM library_revision WHERE id = 0",
            [],
            |row| row.get::<_, i64>(0).map(|v| v as u64),
        )
        .expect("revision")
}

fn file_row(db: &VeloxDatabase, id: u64) -> LibraryFile {
    db.read_conn()
        .expect("read")
        .query_row(
            &format!(
                "SELECT {} FROM files WHERE id = ?1",
                crate::sources::FILE_COLUMNS
            ),
            params![id as i64],
            |row| crate::sources::file_from_row(row, 0),
        )
        .expect("file row")
}

fn file_id_by_locator(db: &VeloxDatabase, source_id: u64, locator: &str) -> Option<u64> {
    db.read_conn()
        .expect("read")
        .query_row(
            "SELECT id FROM files WHERE source_id = ?1 AND locator = ?2",
            params![source_id as i64, locator],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .expect("lookup")
        .map(|id| id as u64)
}

fn big_scanned(locator: &str, size: u64, modified: i64) -> ScannedFile {
    ScannedFile {
        locator: locator.to_string(),
        size_bytes: size,
        modified_at_epoch_sec: Some(modified),
        etag: Some(format!("etag-{locator}")),
    }
}

fn scan_tree(db: &VeloxDatabase, source_id: u64, scope: &str, files: &[ScannedFile]) -> ScanFinish {
    let session = db.begin_scan_in_scope(source_id, scope).expect("begin");
    if !files.is_empty() {
        db.write_scan_batch(session.id, files).expect("batch");
    }
    db.finish_scan_with_options(
        session.id,
        &FinishScanOptions {
            allow_empty: false,
            unreadable_folders: Vec::new(),
            moves: Vec::new(),
            scanned_folders: None,
        },
    )
    .expect("finish")
}

#[test]
fn scoped_scan_only_marks_missing_inside_boundary() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "scoped");
    scan_tree(
        db,
        source.id,
        "",
        &[
            scanned("电影/a.mkv", file_meta(100)),
            scanned("电影2/b.mkv", file_meta(101)),
            scanned("电影/子/c.mkv", file_meta(102)),
        ],
    );
    let session = db
        .begin_scan_in_scope(source.id, "电影")
        .expect("begin scoped");
    assert_eq!(session.scope, "电影");
    db.write_scan_batch(session.id, &[scanned("电影/子/c.mkv", file_meta(102))])
        .expect("batch");
    let finish = db
        .finish_scan(session.id, false, &[])
        .expect("finish scoped");
    assert_eq!(finish.files_marked_missing, 1);
    let missing = |locator: &str| -> bool {
        let id = file_id_by_locator(db, source.id, locator).unwrap();
        file_row(db, id).missing_since_epoch_sec.is_some()
    };
    assert!(missing("电影/a.mkv"));
    assert!(!missing("电影2/b.mkv"));
    assert!(!missing("电影/子/c.mkv"));

    // Starting a scoped scan still interrupts an unfinished scan of the source.
    let old = db.begin_scan(source.id).expect("old scan");
    let new = db
        .begin_scan_in_scope(source.id, "电影2")
        .expect("new scoped");
    let old_status: String = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT status FROM scans WHERE id = ?1",
            params![old.id as i64],
            |row| row.get(0),
        )
        .expect("old status");
    assert_eq!(old_status, "interrupted");
    db.abort_scan(new.id).expect("abort");
}

#[test]
fn moves_keep_old_file_id_associations_and_latest_play_state() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "moves");
    let size = 2 * 1024 * 1024;
    let initial = db.begin_scan(source.id).expect("initial");
    let batch = db
        .write_scan_batch(initial.id, &[big_scanned("旧/电影.mkv", size, 10_000)])
        .expect("initial batch");
    db.finish_scan(initial.id, false, &[])
        .expect("initial finish");
    let old_id = batch.new_file_ids[0];
    db.write_file_probe(old_id, &probe_meta(1920, 1080, HdrFormat::Sdr))
        .expect("probe");
    let movie = db
        .write_movie_match(
            &[old_id],
            &movie_scrape("Move Keep", Some(4242)),
            MatchOrigin::Auto,
        )
        .expect("auto match")
        .item
        .expect("movie");
    db.save_play_state(old_id, 120_000, 600_000, false, 500)
        .expect("old progress");
    let first_seen = file_row(db, old_id).first_seen_at_epoch_sec;

    let scan = db.begin_scan(source.id).expect("move scan");
    db.write_scan_batch(scan.id, &[big_scanned("新/电影 改名.mkv", size, 10_001)])
        .expect("new batch");
    let candidates = db.find_move_candidates(scan.id).expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].old_file_id, old_id);
    let new_id = candidates[0].new_file_id;
    // Simulate a concurrent playback record on the newly inserted row.
    db.save_play_state(new_id, 300_000, 600_000, false, 900)
        .expect("new progress");
    let finish = db
        .finish_scan_with_options(
            scan.id,
            &FinishScanOptions {
                moves: vec![ConfirmedMove {
                    old_file_id: old_id,
                    new_file_id: new_id,
                }],
                ..Default::default()
            },
        )
        .expect("finish move");
    assert_eq!(finish.files_moved, 1);
    assert_eq!(finish.files_marked_missing, 0);
    assert!(file_id_by_locator(db, source.id, "新/电影 改名.mkv") == Some(old_id));
    assert!(file_id_by_locator(db, source.id, "旧/电影.mkv").is_none());
    assert!(db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT 1 FROM files WHERE id = ?1",
            params![new_id as i64],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .expect("row")
        .is_none());
    let moved = file_row(db, old_id);
    assert_eq!(moved.locator, "新/电影 改名.mkv");
    assert_eq!(moved.folder, "新");
    assert_eq!(moved.first_seen_at_epoch_sec, first_seen);
    assert_eq!(moved.metadata.width, Some(1920));
    assert_eq!(moved.match_state, FileMatchState::Pending);
    let outcome = db
        .get_movie_progress(movie.id)
        .expect("progress")
        .expect("linked progress");
    assert_eq!(outcome.file_id, old_id);
    assert_eq!(outcome.position_ms, 300_000);
    assert!(db
        .get_file_detail(old_id)
        .expect("detail")
        .expect("file detail")
        .tracks
        .is_empty());
    let movie_versions = db
        .get_movie_detail(movie.id)
        .expect("movie detail")
        .expect("movie")
        .versions;
    assert_eq!(movie_versions.len(), 1);
    assert_eq!(movie_versions[0].file.id, old_id);
}

#[test]
fn manual_match_stays_manual_and_excluded_destination_updates_library() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "manual move");
    db.set_library_folders(
        source.id,
        &[LibraryFolderRule {
            path: "隐藏库".to_string(),
            included: false,
            kind: FolderKind::Auto,
        }],
    )
    .expect("rules");
    let size = 1024 * 1024;
    let initial = db.begin_scan(source.id).expect("initial");
    let batch = db
        .write_scan_batch(initial.id, &[big_scanned("电影.mkv", size, 20_000)])
        .expect("batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let old_id = batch.new_file_ids[0];
    let movie = db
        .write_movie_match(
            &[old_id],
            &movie_scrape("Manual Move", Some(5151)),
            MatchOrigin::Manual,
        )
        .expect("manual")
        .item
        .expect("movie");
    let scan = db.begin_scan(source.id).expect("move");
    db.write_scan_batch(scan.id, &[big_scanned("隐藏库/电影.mkv", size, 20_001)])
        .expect("batch");
    let candidates = db.find_move_candidates(scan.id).expect("candidates");
    db.finish_scan_with_options(
        scan.id,
        &FinishScanOptions {
            moves: vec![ConfirmedMove {
                old_file_id: old_id,
                new_file_id: candidates[0].new_file_id,
            }],
            ..Default::default()
        },
    )
    .expect("finish");
    let moved = file_row(db, old_id);
    assert_eq!(moved.match_state, FileMatchState::Manual);
    assert!(!moved.in_library);
    let linked: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM movie_files WHERE file_id = ?1 AND movie_id = ?2",
            params![old_id as i64, movie.id as i64],
            |row| row.get(0),
        )
        .expect("link");
    assert_eq!(linked, 1);
    db.set_folder_in_library(source.id, "隐藏库", true, FolderKind::Auto)
        .expect("reinclude");
    assert!(file_row(db, old_id).in_library);
    let detail = db
        .get_movie_detail(movie.id)
        .expect("detail")
        .expect("movie");
    assert!(detail.versions[0].manual_link);
}

#[test]
fn move_matching_rules_handle_tolerance_names_and_ambiguity() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let size = 2 * 1024 * 1024;
    let source = create_source(db, "move rules");
    let initial = db.begin_scan(source.id).expect("initial");
    db.write_scan_batch(
        initial.id,
        &[
            big_scanned("a/one.mkv", size, 1000),
            big_scanned("a/two.mkv", size, 1000),
            big_scanned("b/small.mkv", 1024 * 1024 - 1, 1000),
            big_scanned("b/no-time.mkv", size, 1000),
        ],
    )
    .expect("initial batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");

    // Same size and close time: exact names disambiguate two old/two new.
    let scan = db.begin_scan(source.id).expect("swap");
    db.write_scan_batch(
        scan.id,
        &[
            big_scanned("c/one.mkv", size, 1002),
            big_scanned("c/two.mkv", size, 999),
            big_scanned("c/new.mkv", 1024 * 1024 - 1, 1000),
        ],
    )
    .expect("batch");
    let candidates = db.find_move_candidates(scan.id).expect("candidates");
    assert_eq!(candidates.len(), 2);
    let one_old = file_id_by_locator(db, source.id, "a/one.mkv").unwrap();
    let two_old = file_id_by_locator(db, source.id, "a/two.mkv").unwrap();
    let mapped: Vec<(u64, String)> = candidates
        .iter()
        .map(|c| (c.old_file_id, c.new_locator.clone()))
        .collect();
    assert!(mapped.contains(&(one_old, "c/one.mkv".to_string())));
    assert!(mapped.contains(&(two_old, "c/two.mkv".to_string())));
    db.finish_scan(scan.id, false, &[]).expect("finish swap");

    // Time difference over two seconds and missing modification time are ignored.
    let tolerance_source = create_source(db, "move tolerance");
    let initial = db.begin_scan(tolerance_source.id).expect("initial");
    db.write_scan_batch(
        initial.id,
        &[
            big_scanned("a/one.mkv", size, 1000),
            big_scanned("a/two.mkv", size, 1000),
            big_scanned("b/no-time.mkv", size, 1000),
        ],
    )
    .expect("initial batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let scan = db.begin_scan(tolerance_source.id).expect("tolerance");
    db.write_scan_batch(
        scan.id,
        &[
            big_scanned("d/one.mkv", size, 1003),
            ScannedFile {
                locator: "d/two.mkv".to_string(),
                size_bytes: size,
                modified_at_epoch_sec: None,
                etag: None,
            },
            ScannedFile {
                locator: "d/no-time.mkv".to_string(),
                size_bytes: size,
                modified_at_epoch_sec: None,
                etag: None,
            },
        ],
    )
    .expect("batch");
    assert!(db
        .find_move_candidates(scan.id)
        .expect("candidates")
        .is_empty());
    db.abort_scan(scan.id).expect("abort");

    // Two indistinguishable renamed files are not paired.
    let ambiguous_source = create_source(db, "move ambiguous");
    let initial = db.begin_scan(ambiguous_source.id).expect("initial");
    db.write_scan_batch(
        initial.id,
        &[
            big_scanned("a/one.mkv", size, 1000),
            big_scanned("a/two.mkv", size, 1000),
        ],
    )
    .expect("initial batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let scan = db.begin_scan(ambiguous_source.id).expect("ambiguous");
    db.write_scan_batch(
        scan.id,
        &[
            big_scanned("e/alpha.mkv", size, 1000),
            big_scanned("e/beta.mkv", size, 1000),
        ],
    )
    .expect("batch");
    assert!(db
        .find_move_candidates(scan.id)
        .expect("candidates")
        .is_empty());
    db.abort_scan(scan.id).expect("abort");

    // Same name on both sides still pairs when unique.
    let unique_source = create_source(db, "move unique");
    let initial = db.begin_scan(unique_source.id).expect("initial");
    let batch = db
        .write_scan_batch(
            initial.id,
            &[
                big_scanned("a/one.mkv", size, 1000),
                big_scanned("a/two.mkv", size, 1000),
            ],
        )
        .expect("initial batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let unique_one_old = batch.new_file_ids[0];
    let scan = db.begin_scan(unique_source.id).expect("unique name");
    db.write_scan_batch(
        scan.id,
        &[
            big_scanned("f/one.mkv", size, 1000),
            big_scanned("f/other.mkv", size, 1000),
        ],
    )
    .expect("batch");
    let candidates = db.find_move_candidates(scan.id).expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].old_file_id, unique_one_old);
    assert_eq!(candidates[0].new_locator, "f/one.mkv");
    db.abort_scan(scan.id).expect("abort");
}

#[test]
fn attachments_replace_reset_auto_matches_and_clear_when_removed() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "attachments");
    let scan = db.begin_scan(source.id).expect("scan");
    let batch = db
        .write_scan_batch(
            scan.id,
            &[
                scanned("show/a.mkv", file_meta(100)),
                scanned("show/sub/b.mkv", file_meta(101)),
                scanned("show/manual.mkv", file_meta(102)),
            ],
        )
        .expect("batch");
    db.finish_scan(scan.id, false, &[]).expect("finish");
    let auto_a = batch.new_file_ids[0];
    let auto_b = batch.new_file_ids[1];
    let manual = batch.new_file_ids[2];
    for id in [auto_a, auto_b] {
        db.mark_match_attempted(&[id]).expect("mark auto");
    }
    let movie = db
        .write_movie_match(
            &[manual],
            &movie_scrape("Manual Attachment", Some(6161)),
            MatchOrigin::Manual,
        )
        .expect("manual match")
        .item
        .expect("movie");

    let subtitle = FolderAttachment {
        name: "a.srt".to_string(),
        kind: AttachmentKind::Subtitle,
        size_bytes: 20,
        modified_at_epoch_sec: Some(10),
        etag: Some("s1".to_string()),
    };
    let before = revision(db);
    assert!(db
        .replace_folder_attachments(source.id, "show", std::slice::from_ref(&subtitle))
        .expect("first attachment"));
    assert!(revision(db) > before);
    let before = revision(db);
    assert!(!db
        .replace_folder_attachments(source.id, "show", std::slice::from_ref(&subtitle))
        .expect("same attachment"));
    assert_eq!(revision(db), before);
    assert_eq!(
        db.get_folder_attachments(source.id, "show").expect("read"),
        vec![subtitle]
    );

    let nfo = FolderAttachment {
        name: "episode.nfo".to_string(),
        kind: AttachmentKind::Nfo,
        size_bytes: 30,
        modified_at_epoch_sec: Some(11),
        etag: Some("n1".to_string()),
    };
    db.replace_folder_attachments(source.id, "show", std::slice::from_ref(&nfo))
        .expect("nfo change");
    assert_eq!(file_row(db, auto_a).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, auto_b).match_state, FileMatchState::Auto);
    assert_eq!(file_row(db, manual).match_state, FileMatchState::Manual);
    assert!(
        db.get_movie_detail(movie.id)
            .expect("detail")
            .expect("movie")
            .versions[0]
            .manual_link
    );

    for id in [auto_a, auto_b] {
        db.mark_match_attempted(&[id]).expect("mark auto again");
    }
    let tvshow = FolderAttachment {
        name: "tvshow.nfo".to_string(),
        kind: AttachmentKind::Nfo,
        size_bytes: 40,
        modified_at_epoch_sec: Some(12),
        etag: Some("t1".to_string()),
    };
    db.replace_folder_attachments(source.id, "show", std::slice::from_ref(&tvshow))
        .expect("tvshow change");
    assert_eq!(file_row(db, auto_a).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, auto_b).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, manual).match_state, FileMatchState::Manual);

    // Folder gone: finish with it absent from scanned folders clears attachments.
    let scan = db.begin_scan(source.id).expect("rescan");
    db.finish_scan_with_options(
        scan.id,
        &FinishScanOptions {
            allow_empty: true,
            scanned_folders: Some(Vec::new()),
            ..Default::default()
        },
    )
    .expect("finish prune");
    assert!(db
        .get_folder_attachments(source.id, "show")
        .expect("read")
        .is_empty());

    // Source removal clears attachments in the same transaction.
    db.replace_folder_attachments(source.id, "show", &[tvshow])
        .expect("restore attachment");
    db.remove_source(source.id).expect("remove");
    let count: i64 = db
        .read_conn()
        .expect("read")
        .query_row(
            "SELECT COUNT(*) FROM folder_attachments WHERE source_id = ?1",
            params![source.id as i64],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(count, 0);
}

#[test]
fn moves_pair_swapped_directories_by_name_and_reject_changed_content() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let size = 2 * 1024 * 1024;
    let source = create_source(db, "swap moves");
    let initial = db.begin_scan(source.id).expect("initial");
    let batch = db
        .write_scan_batch(
            initial.id,
            &[
                big_scanned("A/one.mkv", size, 1000),
                big_scanned("B/two.mkv", size, 1000),
            ],
        )
        .expect("initial batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let one_id = batch.new_file_ids[0];
    let two_id = batch.new_file_ids[1];
    let scan = db.begin_scan(source.id).expect("swap");
    db.write_scan_batch(
        scan.id,
        &[
            big_scanned("A/two.mkv", size, 1000),
            big_scanned("B/one.mkv", size, 1000),
        ],
    )
    .expect("swap batch");
    let candidates = db.find_move_candidates(scan.id).expect("candidates");
    assert_eq!(candidates.len(), 2);
    let moves: Vec<ConfirmedMove> = candidates
        .iter()
        .map(|candidate| ConfirmedMove {
            old_file_id: candidate.old_file_id,
            new_file_id: candidate.new_file_id,
        })
        .collect();
    let finish = db
        .finish_scan_with_options(
            scan.id,
            &FinishScanOptions {
                moves,
                ..Default::default()
            },
        )
        .expect("swap finish");
    assert_eq!(finish.files_moved, 2);
    assert_eq!(file_id_by_locator(db, source.id, "B/one.mkv"), Some(one_id));
    assert_eq!(file_id_by_locator(db, source.id, "A/two.mkv"), Some(two_id));

    // Rename plus content change (size differs) is not a move.
    let changed_source = create_source(db, "changed move");
    let initial = db.begin_scan(changed_source.id).expect("initial");
    let old_id = db
        .write_scan_batch(initial.id, &[big_scanned("old/file.mkv", size, 1000)])
        .expect("initial batch")
        .new_file_ids[0];
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let scan = db.begin_scan(changed_source.id).expect("changed");
    db.write_scan_batch(scan.id, &[big_scanned("renamed/file.mkv", size + 1, 1000)])
        .expect("changed batch");
    assert!(db
        .find_move_candidates(scan.id)
        .expect("candidates")
        .is_empty());
    let finish = db.finish_scan(scan.id, false, &[]).expect("changed finish");
    assert_eq!(finish.files_moved, 0);
    assert_eq!(finish.files_marked_missing, 1);
    assert!(file_row(db, old_id).missing_since_epoch_sec.is_some());
    assert!(file_id_by_locator(db, changed_source.id, "renamed/file.mkv").is_some());
}

#[test]
fn scoped_empty_folder_marks_files_missing_without_global_empty_guard() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "scoped-empty");
    scan_tree(db, source.id, "", &[scanned("电影/a.mkv", file_meta(100))]);
    let id = file_id_by_locator(db, source.id, "电影/a.mkv").unwrap();
    let scan = db
        .begin_scan_in_scope(source.id, "电影")
        .expect("begin scoped");
    let finish = db.finish_scan(scan.id, false, &[]).expect("finish scoped");
    assert!(!finish.empty_scan_skipped);
    assert_eq!(finish.files_marked_missing, 1);
    assert!(file_row(db, id).missing_since_epoch_sec.is_some());
}

#[test]
fn move_candidates_include_missing_old_and_prefer_present_duplicates() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "missing move");
    let size = 2 * 1024 * 1024;
    let initial = db.begin_scan(source.id).expect("initial");
    let old_id = db
        .write_scan_batch(initial.id, &[big_scanned("old/a.mkv", size, 1000)])
        .expect("initial batch")
        .new_file_ids[0];
    db.finish_scan(initial.id, false, &[])
        .expect("finish initial");
    let missing_scan = db.begin_scan(source.id).expect("missing scan");
    db.finish_scan(missing_scan.id, true, &[])
        .expect("mark missing");
    assert!(file_row(db, old_id).missing_since_epoch_sec.is_some());
    let move_scan = db.begin_scan(source.id).expect("move scan");
    db.write_scan_batch(move_scan.id, &[big_scanned("new/a.mkv", size, 1001)])
        .expect("move batch");
    let candidates = db.find_move_candidates(move_scan.id).expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].old_file_id, old_id);
    let finish = db
        .finish_scan_with_options(
            move_scan.id,
            &FinishScanOptions {
                moves: vec![ConfirmedMove {
                    old_file_id: old_id,
                    new_file_id: candidates[0].new_file_id,
                }],
                ..Default::default()
            },
        )
        .expect("finish move");
    assert_eq!(finish.files_moved, 1);
    let moved = file_row(db, old_id);
    assert_eq!(moved.locator, "new/a.mkv");
    assert!(moved.missing_since_epoch_sec.is_none());
    assert_eq!(file_id_by_locator(db, source.id, "new/a.mkv"), Some(old_id));

    // Present old files win over missing old files with the same name.
    let pref_source = create_source(db, "prefer present");
    let initial = db.begin_scan(pref_source.id).expect("initial");
    let present_id = db
        .write_scan_batch(
            initial.id,
            &[
                big_scanned("present/a.mkv", size, 1000),
                big_scanned("missing/a.mkv", size, 1000),
            ],
        )
        .expect("batch")
        .new_file_ids[0];
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let hide = db.begin_scan(pref_source.id).expect("hide");
    db.write_scan_batch(hide.id, &[big_scanned("present/a.mkv", size, 1000)])
        .expect("hide batch");
    db.finish_scan(hide.id, false, &[]).expect("hide finish");
    let missing_id = file_id_by_locator(db, pref_source.id, "missing/a.mkv").unwrap();
    assert!(file_row(db, missing_id).missing_since_epoch_sec.is_some());
    let move_scan = db.begin_scan(pref_source.id).expect("pref move");
    db.write_scan_batch(move_scan.id, &[big_scanned("new/a.mkv", size, 1000)])
        .expect("pref batch");
    let candidates = db.find_move_candidates(move_scan.id).expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].old_file_id, present_id);
}

#[test]
fn empty_scan_protection_leaves_attachments_and_cleanup_resets_deleted_nfos() {
    let _serial = serial_test_guard();
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "attachment cleanup");
    let initial = db.begin_scan(source.id).expect("initial");
    let batch = db
        .write_scan_batch(
            initial.id,
            &[
                scanned("show/a.mkv", file_meta(100)),
                scanned("show/sub/b.mkv", file_meta(101)),
                scanned("other/c.mkv", file_meta(102)),
                scanned("other/sub/d.mkv", file_meta(103)),
            ],
        )
        .expect("batch");
    db.finish_scan(initial.id, false, &[]).expect("finish");
    let show_a = batch.new_file_ids[0];
    let show_b = batch.new_file_ids[1];
    let other_c = batch.new_file_ids[2];
    let other_d = batch.new_file_ids[3];
    let show_nfo = FolderAttachment {
        name: "tvshow.nfo".to_string(),
        kind: AttachmentKind::Nfo,
        size_bytes: 10,
        modified_at_epoch_sec: Some(1),
        etag: None,
    };
    let other_nfo = FolderAttachment {
        name: "info.nfo".to_string(),
        kind: AttachmentKind::Nfo,
        size_bytes: 10,
        modified_at_epoch_sec: Some(1),
        etag: None,
    };
    db.replace_folder_attachments(source.id, "show", std::slice::from_ref(&show_nfo))
        .expect("show nfo");
    db.replace_folder_attachments(source.id, "other", std::slice::from_ref(&other_nfo))
        .expect("other nfo");
    db.mark_match_attempted(&[show_a, show_b, other_c, other_d])
        .unwrap();

    // Blocked empty scan must not remove attachments or reset matches.
    let empty = db.begin_scan(source.id).expect("empty scan");
    let blocked = db
        .finish_scan_with_options(
            empty.id,
            &FinishScanOptions {
                scanned_folders: Some(Vec::new()),
                ..Default::default()
            },
        )
        .expect("blocked finish");
    assert!(blocked.empty_scan_skipped);
    assert_eq!(
        db.get_folder_attachments(source.id, "show")
            .expect("show attachments")
            .len(),
        1
    );
    assert_eq!(file_row(db, show_a).match_state, FileMatchState::Auto);

    // Pruning deleted attachment rows with NFOs resets automatic matches.
    let prune = db.begin_scan(source.id).expect("prune scan");
    db.write_scan_batch(
        prune.id,
        &[
            scanned("show/a.mkv", file_meta(100)),
            scanned("show/sub/b.mkv", file_meta(101)),
            scanned("other/c.mkv", file_meta(102)),
            scanned("other/sub/d.mkv", file_meta(103)),
        ],
    )
    .expect("prune batch");
    db.finish_scan_with_options(
        prune.id,
        &FinishScanOptions {
            scanned_folders: Some(Vec::new()),
            ..Default::default()
        },
    )
    .expect("prune finish");
    assert_eq!(file_row(db, show_a).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, show_b).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, other_c).match_state, FileMatchState::Pending);
    assert_eq!(file_row(db, other_d).match_state, FileMatchState::Auto);
    assert!(db
        .get_folder_attachments(source.id, "show")
        .expect("show")
        .is_empty());
}
