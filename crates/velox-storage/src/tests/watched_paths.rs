use super::*;

fn source(db: &TestDb) -> u64 {
    db.inner()
        .create_source(&source_input("clips", SourceKind::Local))
        .expect("source")
        .id
}

fn marks(db: &TestDb, source: u64) -> Vec<(String, bool, bool)> {
    let mut files: Vec<_> = db
        .inner()
        .list_folder(source, "a")
        .expect("listing")
        .into_iter()
        .map(|file| (file.locator, file.watched, file.progress.is_some()))
        .collect();
    files.sort();
    files
}

#[test]
fn unknown_files_are_marked_outside_the_library_and_undone() {
    let db = TestDb::new();
    let source = source(&db);
    let paths = vec!["a/one.mkv".to_string(), "a/two.mkv".to_string()];
    let change = db
        .inner()
        .mark_paths_watched(source, &paths, true)
        .expect("mark");
    assert_eq!(change.previous.len(), 2);
    assert_eq!(
        marks(&db, source),
        [
            ("a/one.mkv".to_string(), true, true),
            ("a/two.mkv".to_string(), true, true)
        ]
    );
    let page = db.inner().get_library_page(&LibraryQuery::default());
    assert_eq!(page.expect("page").total, 0);
    db.inner().undo_watched_change(&change).expect("undo");
    assert!(marks(&db, source).iter().all(|file| !file.1 && !file.2));
}

#[test]
fn one_bad_path_or_an_unknown_source_changes_nothing() {
    let db = TestDb::new();
    let source = source(&db);
    let paths = vec!["a/one.mkv".to_string(), "../out.mkv".to_string()];
    assert!(db.inner().mark_paths_watched(source, &paths, true).is_err());
    assert!(marks(&db, source).is_empty());
    assert!(db
        .inner()
        .mark_paths_watched(source + 1, &paths[..1], true)
        .is_err());
}
