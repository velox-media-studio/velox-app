//! The grouped results of one query, rule by rule.

use super::*;
use velox_model::library::{
    BrowsedEntry, SearchFile, SearchFileOwner, SearchQuery, SearchResults, SearchScope,
};

struct Lib {
    db: VeloxDatabase,
}

impl Lib {
    /// Two sources: 1 "客厅" online and 2 "书房" offline.
    fn new() -> Self {
        let lib = Self {
            db: VeloxDatabase::open(":memory:").expect("open"),
        };
        lib.sql(
            "INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
             VALUES (1, 'local', '客厅', '/a', 1, 0), (2, 'local', '书房', '/b', 0, 0)",
        );
        lib
    }

    fn sql(&self, statements: &str) {
        self.db
            .write_conn()
            .expect("write")
            .execute_batch(statements)
            .expect("sql");
    }

    fn insert(&self, sql: &str, values: &[&dyn rusqlite::ToSql]) -> i64 {
        let conn = self.db.write_conn().expect("write");
        conn.execute(sql, values).expect("insert");
        conn.last_insert_rowid()
    }

    fn file_on(&self, source: i64, path: &str) -> i64 {
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        self.insert(
            "INSERT INTO files (source_id, locator, folder, size_bytes,
                                first_seen_at_epoch_sec, in_library)
             VALUES (?1, ?2, ?3, 100, 0, 1)",
            &[&source, &path, &folder],
        )
    }

    fn file(&self, path: &str) -> i64 {
        self.file_on(1, path)
    }

    /// A movie with one file of its own, named after `path`.
    fn movie_at(&self, title: &str, year: i64, path: &str) -> (i64, i64) {
        let file = self.file(path);
        let movie = self.insert(
            "INSERT INTO movies (title, sort_title, sort_key, year, added_at_epoch_sec)
             VALUES (?1, ?1, ?1, ?2, 0)",
            &[&title, &year],
        );
        self.insert(
            "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec) VALUES (?1, ?2, 0)",
            &[&file, &movie],
        );
        (movie, file)
    }

    /// A movie whose file name shares nothing with its title.
    fn movie(&self, title: &str) -> i64 {
        let n: i64 = self
            .db
            .read_conn()
            .expect("read")
            .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
            .expect("count");
        self.movie_at(title, 2020, &format!("v/{n}.mkv")).0
    }

    fn show(&self, title: &str) -> i64 {
        self.insert(
            "INSERT INTO shows (title, sort_title, sort_key, year, added_at_epoch_sec)
             VALUES (?1, ?1, ?1, 2024, 0)",
            &[&title],
        )
    }

    fn episode(&self, show: i64, season: i64, number: i64, title: &str) -> (i64, i64) {
        self.sql(&format!(
            "INSERT OR IGNORE INTO seasons (show_id, season_number) VALUES ({show}, {season})"
        ));
        let episode = self.insert(
            "INSERT INTO episodes (show_id, season_id, season_number, episode_number,
                                   title, added_at_epoch_sec)
             SELECT ?1, id, ?2, ?3, ?4, 0 FROM seasons
             WHERE show_id = ?1 AND season_number = ?2",
            &[&show, &season, &number, &title],
        );
        let file = self.file(&format!("tv/{show}/{season}-{number}.mkv"));
        self.insert(
            "INSERT INTO episode_files (file_id, episode_id) VALUES (?1, ?2)",
            &[&file, &episode],
        );
        (episode, file)
    }

    fn person(&self, name: &str, credits: &[(&str, i64)]) -> i64 {
        let person = self.insert(
            "INSERT INTO people (name, name_search) VALUES (?1, ?1)",
            &[&name],
        );
        for (media_type, id) in credits {
            self.insert(
                "INSERT INTO credits (media_type, media_id, person_id) VALUES (?1, ?2, ?3)",
                &[media_type, id, &person],
            );
        }
        person
    }

    fn play(&self, file: i64, position: i64, duration: i64) {
        self.insert(
            "INSERT OR REPLACE INTO play_states (file_id, position_ms, duration_ms,
                 last_played_at_epoch_sec, updated_at_epoch_sec)
             VALUES (?1, ?2, ?3, 10, 10)",
            &[&file, &position, &duration],
        );
    }

    fn revision(&self) -> u64 {
        crate::util::current_revision(&self.db.read_conn().expect("read")).expect("revision")
    }

    fn query(&self, text: &str, scope: Option<(u64, &str)>, limit: usize) -> SearchResults {
        self.db
            .search(
                self.db.begin_search(),
                &SearchQuery {
                    text: text.to_string(),
                    scope: scope.map(|(source_id, folder)| SearchScope {
                        source_id,
                        folder: folder.to_string(),
                    }),
                    limit,
                },
            )
            .expect("search")
    }

    fn search(&self, text: &str) -> SearchResults {
        self.query(text, None, 20)
    }

    /// Titles of the best match and the other media, in order.
    fn titles(&self, text: &str) -> Vec<String> {
        let results = self.search(text);
        results
            .best
            .into_iter()
            .chain(results.media.items)
            .map(|item| item.title)
            .collect()
    }

    fn episodes(&self, text: &str) -> Vec<(u32, u32)> {
        self.search(text)
            .episodes
            .items
            .iter()
            .map(|e| (e.season_number, e.episode_number))
            .collect()
    }

    fn files(&self, text: &str) -> Vec<String> {
        paths(&self.search(text).files.items)
    }
}

fn paths(files: &[SearchFile]) -> Vec<String> {
    files.iter().map(|file| file.path.clone()).collect()
}

fn entry(name: &str, is_dir: bool) -> BrowsedEntry {
    BrowsedEntry {
        name: name.to_string(),
        is_dir,
        size_bytes: 7,
    }
}

#[test]
fn every_word_has_to_match_the_same_item() {
    let lib = Lib::new();
    let movie = lib.movie("长夜 雾港");
    lib.person("林远", &[("movie", movie)]);

    assert_eq!(lib.titles("雾港 长夜"), ["长夜 雾港"]);
    assert!(lib.titles("雾港 林远").is_empty(), "title and actor mixed");
    assert!(lib.titles("雾港 灯塔").is_empty());
}

#[test]
fn case_accents_width_and_punctuation_are_ignored() {
    let lib = Lib::new();
    lib.movie("Éclair: Night-Signal");

    for text in [
        "eclair",
        "ＮＩＧＨＴ　ＳＩＧＮＡＬ",
        "night.signal",
        "éclair - signal",
    ] {
        assert_eq!(lib.titles(text).len(), 1, "{text}");
    }
    assert!(lib.titles("---").is_empty());
}

#[test]
fn two_chinese_characters_pinyin_from_the_start_and_years_find_a_title() {
    let lib = Lib::new();
    lib.movie_at("灯塔夜航", 2019, "v/a.mkv");

    for text in ["夜航", "dengta", "dtyh", "2019", "灯塔 2019"] {
        assert_eq!(lib.titles(text), ["灯塔夜航"], "{text}");
    }
    for text in ["yehang", "tyh", "201", "灯塔 2020", "d"] {
        assert!(lib.titles(text).is_empty(), "{text}");
    }
}

#[test]
fn file_names_read_dots_and_dashes_as_spaces_and_ignore_the_extension() {
    let lib = Lib::new();
    lib.file("misc/the.quiet_harbor-tour.webm");

    assert_eq!(
        lib.files("quiet harbor tour"),
        ["misc/the.quiet_harbor-tour.webm"]
    );
    assert!(lib.files("webm").is_empty());
}

#[test]
fn closer_matches_come_first() {
    let lib = Lib::new();
    // Exact, prefix, pinyin prefix, contains, actor only.
    lib.movie("雾港来信");
    lib.movie("大雾港");
    lib.movie("雾港");
    let acted = lib.movie("无关");
    lib.person("雾港", &[("movie", acted)]);

    assert_eq!(lib.titles("雾港"), ["雾港", "雾港来信", "大雾港", "无关"]);

    lib.movie("Zz wugang");
    lib.movie("悟刚传");
    assert_eq!(
        lib.titles("wugang"),
        // All pinyin prefixes, shortest first, then the title that only
        // contains the letters.
        ["雾港", "悟刚传", "雾港来信", "Zz wugang"]
    );
}

#[test]
fn equal_matches_put_the_one_being_watched_then_the_shorter_title_first() {
    let lib = Lib::new();
    lib.movie("Harbor B");
    lib.movie("Harbor A");
    lib.movie("Harbor Longer");
    let (_, file) = lib.movie_at("Harbor Longest Of All", 2020, "v/long.mkv");
    lib.play(file, 120_000, 600_000);

    let expected = [
        "Harbor Longest Of All",
        "Harbor A",
        "Harbor B",
        "Harbor Longer",
    ];
    assert_eq!(lib.titles("harbor"), expected);
    assert_eq!(lib.titles("harbor"), expected, "stable");
}

#[test]
fn best_is_a_title_match_and_is_not_repeated() {
    let lib = Lib::new();
    let movie = lib.movie("静水");
    lib.person("雾岛遥", &[("movie", movie)]);

    let results = lib.search("雾岛");
    assert!(results.best.is_none(), "an actor alone is not a best match");
    assert_eq!(
        results.media.items[0].matched_person.as_deref(),
        Some("雾岛遥")
    );

    let results = lib.search("静水");
    assert_eq!(results.best.expect("best").title, "静水");
    assert!(results.media.items.is_empty());
}

#[test]
fn media_that_cannot_be_seen_stays_out_of_movies_and_episodes() {
    let lib = Lib::new();
    let (_, outside) = lib.movie_at("雾港旧事", 2020, "out/雾港旧事.mkv");
    let show = lib.show("雾港日记");
    let (_, episode_file) = lib.episode(show, 1, 1, "雾港清晨");
    let gone_source = lib.file_on(2, "x/雾港片段.mkv");
    lib.sql(&format!(
        "UPDATE files SET in_library = 0 WHERE id IN ({outside}, {episode_file});
         UPDATE sources SET removed_at_epoch_sec = 1 WHERE id = 2;"
    ));
    assert!(gone_source > 0);

    let results = lib.search("雾港");
    assert!(results.best.is_none() && results.media.items.is_empty());
    assert!(results.episodes.items.is_empty());
    // The folder outside the library is still there to be opened; the removed
    // source is not.
    assert_eq!(paths(&results.files.items), ["out/雾港旧事.mkv"]);
    assert_eq!(results.files.items[0].owner, None);
}

#[test]
fn episodes_are_found_by_their_title() {
    let lib = Lib::new();
    let show = lib.show("山海巡夜人");
    lib.episode(show, 1, 6, "雾中来客");
    let (_, second) = lib.episode(show, 1, 7, "雾散时分长一些");
    lib.episode(show, 1, 8, "雾起");

    // Shorter titles first.
    assert_eq!(lib.episodes("雾"), [(1, 8), (1, 6), (1, 7)]);
    lib.play(second, 120_000, 600_000);
    assert_eq!(lib.episodes("雾"), [(1, 7), (1, 8), (1, 6)]);
}

#[test]
fn episodes_are_found_by_show_name_and_number() {
    let lib = Lib::new();
    let chinese = lib.show("第七个信号");
    let english = lib.show("Quiet Signal");
    for show in [chinese, english] {
        for season in [1, 2] {
            for number in [2, 3] {
                lib.episode(show, season, number, "第 3 集");
            }
        }
    }
    lib.episode(chinese, 0, 3, "幕后");

    for (text, expected) in [
        // Specials after the numbered seasons.
        ("第七个信号 3", vec![(1, 3), (2, 3), (0, 3)]),
        ("signal s02e03", vec![(2, 3)]),
        ("第七个信号 第2季第3集", vec![(2, 3)]),
        ("第七个信号第2季第3集", vec![(2, 3)]),
        ("第七个信号 第3集", vec![(1, 3), (2, 3), (0, 3)]),
        ("第七个信号 第2季", vec![(2, 2), (2, 3)]),
        ("dqgxh 2", vec![(1, 2), (2, 2)]),
        ("signal 2024 s01e02", vec![(1, 2)]),
    ] {
        assert_eq!(lib.episodes(text), expected, "{text}");
    }
    assert!(lib.episodes("灯塔 3").is_empty());
}

#[test]
fn placeholder_episode_titles_are_not_searched() {
    let lib = Lib::new();
    let show = lib.show("长夜");
    lib.episode(show, 1, 1, "第 1 集");
    lib.episode(show, 1, 2, "Episode 2");
    lib.episode(show, 1, 3, "第三个人");

    assert_eq!(lib.episodes("第"), [(1, 3)]);
    assert!(lib.episodes("episode").is_empty());
    assert!(lib.episodes("长夜").is_empty(), "the show name alone");
}

#[test]
fn files_shown_above_as_a_movie_or_episode_are_not_repeated() {
    let lib = Lib::new();
    lib.movie_at("雾港", 2025, "电影/雾港 (2025)/雾港.mkv");
    lib.file("电影/雾港 (2025)/雾港.花絮.mkv");
    lib.file("杂项/雾港 试拍.mp4");
    let show = lib.show("别的剧");
    let (_, named) = lib.episode(show, 1, 1, "雾港之夜");
    lib.sql(&format!(
        "UPDATE files SET locator = 'tv/雾港之夜.mkv', folder = 'tv' WHERE id = {named}"
    ));

    let results = lib.search("雾港");
    assert_eq!(results.episodes.items.len(), 1);
    // The folder, and not every file in it: the movie's own file and the
    // episode's are shown above.
    assert_eq!(
        paths(&results.files.items),
        [
            "电影/雾港 (2025)/雾港.花絮.mkv",
            "杂项/雾港 试拍.mp4",
            "电影/雾港 (2025)",
        ]
    );
    assert!(results.files.items[2].is_dir);
}

#[test]
fn a_show_found_by_its_title_stands_for_all_its_episode_files() {
    let lib = Lib::new();
    let show = lib.show("灯塔");
    for number in 1..=3 {
        let (_, file) = lib.episode(show, 1, number, "开端");
        lib.sql(&format!(
            "UPDATE files SET locator = 'tv/灯塔.S01E0{number}.mkv', folder = 'tv'
             WHERE id = {file}"
        ));
    }
    lib.file("tv/灯塔.花絮.mkv");

    let results = lib.search("灯塔");
    assert_eq!(results.best.map(|item| item.title).as_deref(), Some("灯塔"));
    assert!(results.episodes.items.is_empty());
    assert_eq!(paths(&results.files.items), ["tv/灯塔.花絮.mkv"]);

    // The current folder still lists everything in it that matches.
    let results = lib.query("灯塔", Some((1, "tv")), 20);
    assert_eq!(results.here.items.len(), 4);
    assert!(results.files.items.is_empty());
}

#[test]
fn a_file_stays_listed_when_its_movie_or_episode_did_not_match() {
    let lib = Lib::new();
    let (movie, file) = lib.movie_at("静水", 2020, "v/harbor cut.mkv");
    let show = lib.show("灯塔");
    lib.episode(show, 1, 1, "开端");

    let results = lib.search("harbor");
    assert_eq!(results.files.items.len(), 1);
    assert_eq!(results.files.items[0].file_id, Some(file as u64));
    assert_eq!(
        results.files.items[0].owner,
        Some(SearchFileOwner::Movie {
            movie_id: movie as u64,
            title: "静水".into()
        })
    );
    // Found through an actor, the movie above stands for its file too.
    lib.person("harbor", &[("movie", movie)]);
    let results = lib.search("harbor");
    assert_eq!(results.media.items.len(), 1);
    assert!(results.files.items.is_empty());
}

#[test]
fn matches_in_the_current_folder_come_first_and_only_once() {
    let lib = Lib::new();
    for path in [
        "a/clip 10.mkv",
        "a/clip 2.mkv",
        "a/b/clip 1.mkv",
        "a/clips/x.mkv",
        "ab/clip 3.mkv",
        "clip 4.mkv",
    ] {
        lib.file(path);
    }
    lib.file_on(2, "a/clip 5.mkv");
    lib.movie_at("clip six", 2020, "a/clip 6.mkv");

    let results = lib.query("clip", Some((1, "a")), 20);
    // Shallow first, then natural order; a movie's file is in its folder.
    assert_eq!(
        paths(&results.here.items),
        [
            "a/clip 2.mkv",
            "a/clip 6.mkv",
            "a/clip 10.mkv",
            "a/clips",
            "a/b/clip 1.mkv"
        ]
    );
    let mut elsewhere = paths(&results.files.items);
    elsewhere.sort();
    assert_eq!(elsewhere, ["a/clip 5.mkv", "ab/clip 3.mkv", "clip 4.mkv"]);

    let results = lib.query("clip", Some((1, "")), 20);
    assert_eq!(results.here.items.len(), 7);
    assert_eq!(paths(&results.files.items), ["a/clip 5.mkv"]);

    assert!(lib.search("clip").here.items.is_empty());
}

#[test]
fn folders_and_files_seen_while_browsing_are_found() {
    let lib = Lib::new();
    let revision = lib.revision();
    lib.db
        .record_browsed_folder(
            1,
            "share/灯塔",
            &[entry("灯塔花絮", true), entry("灯塔手记.mkv", false)],
            true,
        )
        .expect("record");

    let results = lib.search("灯塔");
    assert_eq!(
        paths(&results.files.items),
        [
            "share/灯塔",
            "share/灯塔/灯塔花絮",
            "share/灯塔/灯塔手记.mkv"
        ]
    );
    let file = &results.files.items[2];
    assert_eq!(
        (file.file_id, file.size_bytes, file.is_dir),
        (None, 7, false)
    );
    assert_eq!(lib.revision(), revision);

    // The next listing no longer has the file or the folder.
    lib.db
        .record_browsed_folder(1, "share/灯塔", &[], false)
        .expect("partial");
    assert_eq!(
        lib.files("灯塔").len(),
        3,
        "a partial listing removes nothing"
    );
    lib.db
        .record_browsed_folder(1, "share/灯塔", &[], true)
        .expect("record");
    assert_eq!(lib.files("灯塔"), ["share/灯塔"]);

    lib.db.forget_browsed(1, "").expect("forget");
    assert!(lib.files("灯塔").is_empty());
}

#[test]
fn moved_missing_and_deleted_files_follow() {
    let lib = Lib::new();
    let first = lib.file("旧夹/灯塔.mkv");
    let second = lib.file("灯塔外传.mkv");
    lib.sql(&format!(
        "UPDATE files SET locator = '新夹/潮汐.mkv', folder = '新夹' WHERE id = {first};
         UPDATE files SET missing_since_epoch_sec = 5 WHERE id = {second};"
    ));

    assert!(lib.files("灯塔").is_empty());
    assert_eq!(lib.files("潮汐"), ["新夹/潮汐.mkv"]);
    assert!(lib.files("旧夹").is_empty(), "nothing is left in it");
    assert_eq!(lib.files("新夹"), ["新夹"]);

    lib.sql(&format!("DELETE FROM files WHERE id = {first}"));
    assert!(lib.files("潮汐").is_empty());
    assert!(lib.files("新夹").is_empty());
}

#[test]
fn people_count_only_visible_works_and_list_them_newest_first() {
    let lib = Lib::new();
    let (old, _) = lib.movie_at("旧片", 2001, "v/1.mkv");
    let (new, _) = lib.movie_at("新片", 2025, "v/2.mkv");
    let (hidden, hidden_file) = lib.movie_at("看不到", 2026, "v/3.mkv");
    let show = lib.show("某剧");
    let (episode, _) = lib.episode(show, 1, 1, "开端");
    lib.sql(&format!(
        "UPDATE files SET in_library = 0 WHERE id = {hidden_file}"
    ));
    let person = lib.person(
        "雾岛 遥",
        &[
            ("movie", old),
            ("movie", new),
            ("movie", hidden),
            ("show", show),
            ("episode", episode),
        ],
    );
    lib.person("雾岛 空", &[("movie", hidden)]);

    let results = lib.search("雾岛");
    let found: Vec<_> = results
        .people
        .items
        .iter()
        .map(|p| (p.name.as_str(), p.work_count))
        .collect();
    assert_eq!(found, [("雾岛 遥", 3)]);

    let works: Vec<String> = lib
        .db
        .person_works(person as u64)
        .expect("works")
        .into_iter()
        .map(|item| item.title)
        .collect();
    assert_eq!(works, ["新片", "某剧", "旧片"]);
}

#[test]
fn every_group_says_when_there_is_more() {
    let lib = Lib::new();
    let show = lib.show("潮声剧");
    for n in 1..=3 {
        let movie = lib.movie(&format!("潮声 {n}"));
        lib.episode(show, 1, n, &format!("潮声回 {n}"));
        lib.file(&format!("cur/潮声 {n}.mkv"));
        lib.file(&format!("other/潮声 {n}.mkv"));
        lib.person(&format!("潮声 {n}"), &[("movie", movie)]);
    }

    let full = lib.query("潮声", Some((1, "cur")), 20);
    assert!(!full.here.has_more && !full.media.has_more && !full.episodes.has_more);
    assert!(!full.files.has_more && !full.people.has_more);

    let two = lib.query("潮声", Some((1, "cur")), 2);
    // The best match does not take a place among the others.
    assert!(two.best.is_some());
    assert_eq!(two.media.items.len(), 2);
    for (len, more) in [
        (two.here.items.len(), two.here.has_more),
        (two.media.items.len(), two.media.has_more),
        (two.episodes.items.len(), two.episodes.has_more),
        (two.files.items.len(), two.files.has_more),
        (two.people.items.len(), two.people.has_more),
    ] {
        assert_eq!((len, more), (2, true));
    }
    let three = lib.query("潮声", Some((1, "cur")), 3);
    assert!(!three.media.has_more, "three others besides the best");

    assert_eq!(lib.query("潮声", None, 0), SearchResults::default());
    assert_eq!(lib.search("   "), SearchResults::default());
}

#[test]
fn results_carry_what_the_screens_show() {
    let lib = Lib::new();
    let (movie, file) = lib.movie_at("雾港", 2025, "v/1.mkv");
    lib.play(file, 120_000, 600_000);
    lib.sql(&format!(
        "INSERT INTO movie_genres VALUES ({movie}, '悬疑'), ({movie}, '剧情'), ({movie}, '爱情');
         INSERT INTO images (owner_type, owner_id, kind, local_path, last_used_at_epoch_sec,
                             created_at_epoch_sec)
         VALUES ('movie', {movie}, 'poster', 'p.jpg', 0, 0);"
    ));
    let show = lib.show("雾港剧");
    let (_, first) = lib.episode(show, 1, 1, "雾港开端");
    lib.play(first, 599_000, 600_000);
    let (second, second_file) = lib.episode(show, 1, 2, "雾港续");
    lib.sql(&format!(
        "INSERT INTO images (owner_type, owner_id, kind, local_path, last_used_at_epoch_sec,
                             created_at_epoch_sec)
         VALUES ('episode', {second}, 'still', 's.jpg', 0, 0)"
    ));
    let offline = lib.file_on(2, "z/雾港记录.mkv");

    let results = lib.search("雾港");
    let best = results.best.expect("best");
    assert_eq!(
        (best.id, best.year, best.available),
        (movie as u64, Some(2025), true)
    );
    assert_eq!(best.genres.len(), 2);
    assert_eq!(
        best.poster.expect("poster").local_path.as_deref(),
        Some("p.jpg")
    );
    let progress = best.progress.expect("progress");
    assert_eq!(
        (progress.position_ms, progress.duration_ms),
        (120_000, 600_000)
    );
    assert!(!best.watched);

    let series = &results.media.items[0];
    let next = series.next_up.as_ref().expect("next");
    assert_eq!((next.season_number, next.episode_number), (1, 2));
    assert!(!series.watched && series.progress.is_none() && series.available);

    let episodes = &results.episodes.items;
    let finished = episodes.iter().find(|e| e.episode_number == 1).expect("1");
    assert!(finished.watched && finished.still.is_none());
    let unplayed = episodes.iter().find(|e| e.episode_number == 2).expect("2");
    assert_eq!(
        (
            unplayed.episode_id,
            unplayed.file_id,
            unplayed.show_title.as_str()
        ),
        (second as u64, second_file as u64, "雾港剧")
    );
    assert!(!unplayed.watched && unplayed.progress.is_none() && unplayed.available);
    assert_eq!(
        unplayed
            .still
            .as_ref()
            .and_then(|s| s.local_path.as_deref()),
        Some("s.jpg")
    );

    let record = &results.files.items[0];
    assert_eq!(
        (
            record.file_id,
            record.source_id,
            record.source_name.as_str()
        ),
        (Some(offline as u64), 2, "书房")
    );
    assert_eq!((record.size_bytes, record.available), (100, false));
}

#[test]
fn a_newer_query_supersedes_the_one_before() {
    let lib = Lib::new();
    lib.movie("雾港");
    let query = SearchQuery {
        text: "雾港".into(),
        scope: None,
        limit: 5,
    };
    let old = lib.db.begin_search();
    let new = lib.db.begin_search();
    assert!(matches!(
        lib.db.search(old, &query),
        Err(StorageError::Superseded)
    ));
    assert!(lib.db.search(new, &query).expect("new").best.is_some());
}

#[test]
fn simplified_and_traditional_characters_find_each_other() {
    let lib = Lib::new();
    lib.movie("燈塔來信");
    lib.movie_at("长夜", 2020, "v/霧港.mkv");
    lib.file("extra/雾港花絮.mkv");
    let show = lib.show("臺灣麵館");
    lib.episode(show, 1, 3, "舊帳");
    lib.person("陳遠", &[("show", show)]);

    assert_eq!(lib.titles("灯塔来信"), ["燈塔來信"]);
    assert_eq!(lib.files("雾港"), ["v/霧港.mkv", "extra/雾港花絮.mkv"]);
    assert_eq!(lib.files("霧港"), ["v/霧港.mkv", "extra/雾港花絮.mkv"]);
    assert_eq!(lib.titles("台湾面馆"), ["臺灣麵館"]);
    assert_eq!(lib.episodes("旧帐"), [(1, 3)]);
    assert_eq!(lib.episodes("台湾面馆 第3集"), [(1, 3)]);
    assert_eq!(lib.search("陈远").people.items.len(), 1);
}

#[test]
fn a_show_named_beside_a_number_stands_for_all_its_episode_files() {
    let lib = Lib::new();
    let show = lib.show("第七个信号");
    for number in [3, 13, 23] {
        let (_, file) = lib.episode(show, 1, number, "开端");
        lib.sql(&format!(
            "UPDATE files SET locator = 'tv/第七个信号.{number}.mkv', folder = 'tv'
             WHERE id = {file}"
        ));
    }
    lib.file("杂项/第七个信号 3 花絮.mp4");

    let results = lib.search("第七个信号 3");
    assert_eq!(lib.episodes("第七个信号 3"), [(1, 3)]);
    // Episodes 13 and 23 have a "3" in their names, and are not listed.
    assert_eq!(paths(&results.files.items), ["杂项/第七个信号 3 花絮.mp4"]);

    // A number no episode has still means this show.
    assert_eq!(
        lib.files("第七个信号 2"),
        Vec::<String>::new(),
        "episode 23 has a 2"
    );

    // The current folder still lists everything in it that matches.
    let results = lib.query("第七个信号 3", Some((1, "tv")), 20);
    assert_eq!(results.here.items.len(), 3);
}

#[test]
fn either_reading_of_a_character_finds_a_title() {
    let lib = Lib::new();
    lib.movie("长夜行");
    lib.file("杂项/银行.mp4");
    for query in ["changye", "zhangye", "cyx", "zyh", "changyexing"] {
        assert_eq!(lib.titles(query), ["长夜行"], "{query}");
    }
    for query in ["yinhang", "yinxing", "yx"] {
        assert_eq!(lib.files(query), ["杂项/银行.mp4"], "{query}");
    }
}

#[test]
fn u_with_dots_is_typed_as_v() {
    let lib = Lib::new();
    lib.movie("旅人");
    lib.movie("女儿");
    lib.movie("路口");
    for query in ["lvren", "lv", "lüren", "LÜ", "lu\u{308}ren", "lr"] {
        assert_eq!(lib.titles(query), ["旅人"], "{query}");
    }
    for query in ["nver", "nü"] {
        assert_eq!(lib.titles(query), ["女儿"], "{query}");
    }
    assert_eq!(lib.titles("lu"), ["路口"]);
}
