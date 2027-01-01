use super::*;
use crate::FileBars;

/// Two files of a movie, one episode, and a loose file, all in one source.
struct Library {
    db: TestDb,
    source_id: u64,
    files: Vec<u64>,
    movie_id: u64,
    show_id: u64,
}

fn library() -> Library {
    let t = TestDb::new();
    let db = t.inner();
    let source = create_source(db, "choices");
    let batch = scan_files(
        db,
        source.id,
        &[
            scanned("film/part1.mkv", file_meta(100)),
            scanned("film/part2.mkv", file_meta(200)),
            scanned("series/e1.mkv", file_meta(300)),
            scanned("film/extra/clip.mkv", file_meta(400)),
        ],
    );
    let files = batch.new_file_ids.clone();
    let movie_id = db
        .write_movie_match(
            &files[0..2],
            &movie_scrape("Lantern Field", Some(9_101)),
            MatchOrigin::Auto,
        )
        .expect("movie")
        .item
        .expect("movie item")
        .id;
    let show_id = db
        .write_show_match(
            &[ShowFile {
                file_id: files[2],
                season_number: 1,
                episode_numbers: vec![1],
            }],
            &show_scrape("Paper Harbor", Some(9_102)),
            MatchOrigin::Auto,
        )
        .expect("show")
        .item
        .expect("show item")
        .id;
    Library {
        source_id: source.id,
        db: t,
        files,
        movie_id,
        show_id,
    }
}

fn scope(db: &VeloxDatabase, file_id: u64) -> TrackScope {
    db.track_scope(file_id).expect("scope").expect("some scope")
}

#[test]
fn the_scope_is_the_show_the_movie_or_the_folder() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let movie = TrackScope::Movie(library.movie_id);
    assert_eq!(scope(db, library.files[0]), movie);
    assert_eq!(scope(db, library.files[1]), movie);
    assert_eq!(
        scope(db, library.files[2]),
        TrackScope::Show(library.show_id)
    );
    assert_eq!(
        scope(db, library.files[3]),
        TrackScope::Folder {
            source_id: library.source_id,
            folder: "film/extra".into(),
        }
    );
    assert_eq!(db.track_scope(u64::MAX / 2).expect("scope"), None);
}

#[test]
fn each_selection_is_kept_and_replaced_on_its_own() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let movie = TrackScope::Movie(library.movie_id);
    db.save_track_choice(&movie, TrackSlot::Audio, &choice("main"))
        .expect("audio");
    db.save_track_choice(&movie, TrackSlot::Subtitle, &choice("full"))
        .expect("subtitle");
    db.save_track_choice(&movie, TrackSlot::SecondarySubtitle, &choice("second"))
        .expect("second");
    db.save_track_choice(&movie, TrackSlot::Subtitle, &TrackChoice::Off)
        .expect("off");

    let kept = db.track_choices(&movie).expect("choices");
    assert_eq!(kept.audio, Some(choice("main")));
    assert_eq!(kept.subtitle, Some(TrackChoice::Off));
    assert_eq!(kept.secondary, Some(choice("second")));

    db.forget_track_choices(&movie).expect("forget");
    assert!(db.track_choices(&movie).expect("choices").is_empty());
}

#[test]
fn delays_belong_to_one_file_and_zero_keeps_no_row() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let (first, second) = (library.files[0], library.files[1]);
    let rows = || -> i64 {
        db.read_conn()
            .expect("read")
            .query_row("SELECT COUNT(*) FROM file_delays", [], |row| row.get(0))
            .expect("count")
    };

    db.set_file_audio_delay(first, -250).expect("audio");
    db.set_file_subtitle_delay(first, 1_000).expect("subtitle");
    assert_eq!(db.file_delays(first).expect("first"), (-250, 1_000));
    assert_eq!(db.file_delays(second).expect("second"), (0, 0));

    db.set_file_audio_delay(first, 0).expect("audio back");
    assert_eq!(db.file_delays(first).expect("first"), (0, 1_000));
    assert_eq!(rows(), 1);
    db.set_file_subtitle_delay(first, 0).expect("subtitle back");
    assert_eq!(rows(), 0);

    // A file that is gone is not an error and leaves nothing behind.
    db.set_file_audio_delay(u64::MAX / 2, 5).expect("missing");
    assert_eq!(rows(), 0);
}

#[test]
fn a_split_movie_leaves_the_choices_with_the_original() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let original = TrackScope::Movie(library.movie_id);
    db.save_track_choice(&original, TrackSlot::Audio, &choice("main"))
        .expect("audio");

    let split = db
        .split_movie(library.movie_id, &library.files[1..2], "Lantern Cut", None)
        .expect("split");

    assert_eq!(chosen_audio(db, original), Some(choice("main")));
    assert_eq!(scope(db, library.files[1]), TrackScope::Movie(split.id));
    assert_eq!(chosen_audio(db, TrackScope::Movie(split.id)), None);
}

#[test]
fn removing_a_source_keeps_choices_until_it_is_purged() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let movie = TrackScope::Movie(library.movie_id);
    let show = TrackScope::Show(library.show_id);
    let folder = scope(db, library.files[3]);
    for scope in [&movie, &show, &folder] {
        db.save_track_choice(scope, TrackSlot::Audio, &choice("main"))
            .expect("audio");
    }
    db.set_file_audio_delay(library.files[3], 40)
        .expect("delay");

    db.remove_source(library.source_id).expect("remove");
    assert_eq!(chosen_audio(db, folder.clone()), Some(choice("main")));

    db.purge_source(library.source_id).expect("purge");
    for scope in [movie, show, folder] {
        assert_eq!(chosen_audio(db, scope), None);
    }
    assert_eq!(db.file_delays(library.files[3]).expect("delays"), (0, 0));
}

#[test]
fn black_bars_are_kept_with_the_file_and_go_when_it_changes() {
    let _serial = serial_test_guard();
    let library = library();
    let db = library.db.inner();
    let file = library.files[0];
    assert_eq!(db.file_bars(file).expect("none"), None);
    let bars = FileBars {
        top: 0.13,
        bottom: 0.13,
        left: 0.0,
        right: 0.0,
        crop: [0, 142, 1920, 796],
    };
    db.set_file_bars(file, &bars).expect("kept");
    assert_eq!(db.file_bars(file).expect("bars"), Some(bars));
    // Nothing is kept for a file that does not exist.
    db.set_file_bars(file + 1_000, &bars).expect("ignored");
    assert_eq!(db.file_bars(file + 1_000).expect("none"), None);
    let scan = |size| {
        scan_files(
            db,
            library.source_id,
            &[scanned("film/part1.mkv", file_meta(size))],
        )
    };
    scan(100);
    assert_eq!(db.file_bars(file).expect("unchanged"), Some(bars));
    scan(101);
    assert_eq!(db.file_bars(file).expect("changed"), None);
}
