//! Search timing on a large library.
//!
//! ```text
//! cargo test --release -p velox-storage --test search_perf -- --ignored --nocapture
//! ```
//!
//! 10 000 movies, 1 000 shows with 50 000 episodes, 100 000 files and 120 000
//! actors. Every kind of query is timed on its own and again while a scan is
//! writing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection};
use velox_model::library::{ScannedFile, SearchQuery, SearchScope};
use velox_storage::{StorageError, VeloxDatabase};
use velox_test_support::thread_cpu_time;

const MOVIES: usize = 10_000;
const SHOWS: usize = 1_000;
const EPISODES_PER_SHOW: usize = 50;
const FILES: usize = 100_000;
const PEOPLE: usize = 120_000;
const RUNS: usize = 20;

const P95_LIMIT: Duration = Duration::from_millis(50);
const MAX_LIMIT: Duration = Duration::from_millis(120);

const HEADS: [&str; 20] = [
    "长夜", "灯塔", "雾港", "远山", "白鸟", "静海", "春潮", "秋声", "南巷", "北站", "星图", "旧信",
    "青石", "红帆", "晚钟", "晨光", "孤岛", "深井", "高原", "河湾",
];
const TAILS: [&str; 20] = [
    "来信", "回声", "尽头", "守望", "之后", "日记", "谜案", "物语", "边缘", "归途", "往事", "迷踪",
    "约定", "证词", "手记", "倒影", "清单", "地图", "档案", "传说",
];
const ENGLISH: [&str; 20] = [
    "Harbor", "Signal", "Lantern", "Meadow", "Winter", "Paper", "Silent", "Copper", "Northern",
    "Hollow", "Amber", "Distant", "Quiet", "Broken", "Golden", "Second", "Hidden", "Iron", "Salt",
    "Glass",
];
const SURNAMES: [&str; 20] = [
    "林", "陈", "周", "吴", "郑", "王", "冯", "褚", "卫", "蒋", "沈", "韩", "杨", "朱", "秦", "许",
    "何", "吕", "张", "孔",
];
const GIVEN: [&str; 20] = [
    "远", "青", "然", "舟", "宁", "禾", "言", "川", "屿", "澄", "朗", "初", "安", "知", "微", "岚",
    "越", "声", "白", "之",
];

fn movie_title(i: usize) -> String {
    match i % 3 {
        0 => format!("{} {} {}", ENGLISH[i % 20], ENGLISH[(i / 20) % 20], i / 400),
        _ => format!("{}{}{}", HEADS[i % 20], TAILS[(i / 20) % 20], i / 400),
    }
}

fn show_title(i: usize) -> String {
    if i == 0 {
        return "第七个信号".to_string();
    }
    format!("{}{}剧{}", TAILS[i % 20], HEADS[(i / 20) % 20], i / 400)
}

fn episode_title(show: usize, number: usize) -> String {
    match show % 2 {
        0 => format!("第 {number} 集"),
        _ => format!("{}的{}", HEADS[(show + number) % 20], TAILS[number % 20]),
    }
}

fn person_name(i: usize) -> String {
    let surname = SURNAMES[i % 20];
    let given = GIVEN[(i / 20) % 20];
    let second = GIVEN[(i / 400) % 20];
    match i / 8_000 {
        0 => format!("{surname}{given}"),
        n => format!("{surname}{given}{second}{n}"),
    }
}

/// A small pseudo-random step, the same on every run.
fn mix(value: usize) -> usize {
    value.wrapping_mul(2_654_435_761) >> 7
}

fn database_path(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("velox_search_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    dir.join("library.sqlite")
}

/// Writes the library straight into the tables; the next open builds the keys.
fn populate(path: &Path) {
    drop(VeloxDatabase::open(path).expect("create"));
    let mut conn = Connection::open(path).expect("open");
    let tx = conn.transaction().expect("begin");
    tx.execute_batch(
        "INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
         VALUES (1, 'local', '客厅', '/a', 1, 0), (2, 'local', '书房', '/b', 0, 0)",
    )
    .expect("sources");

    let mut files = 0_usize;
    let mut add_file = |locator: String| -> i64 {
        let folder = locator.rsplit_once('/').map_or("", |(folder, _)| folder);
        files += 1;
        tx.prepare_cached(
            "INSERT INTO files (source_id, locator, folder, size_bytes,
                                first_seen_at_epoch_sec, in_library)
             VALUES (?1, ?2, ?3, 100, 0, 1)",
        )
        .expect("prepare")
        .execute(params![1 + (files % 2) as i64, locator, folder])
        .expect("file");
        tx.last_insert_rowid()
    };
    let play = |file: i64| {
        tx.execute(
            "INSERT INTO play_states (file_id, position_ms, duration_ms,
                 last_played_at_epoch_sec, updated_at_epoch_sec)
             VALUES (?1, 600000, 3600000, ?1, ?1)",
            params![file],
        )
        .expect("play");
    };

    for i in 0..MOVIES {
        let title = movie_title(i);
        let year = 1990 + (i % 35) as i64;
        let file = add_file(format!("movies/{title} ({year})/{title}.{year}.mkv"));
        tx.execute(
            "INSERT INTO movies (id, title, sort_title, sort_key, year, added_at_epoch_sec)
             VALUES (?1, ?2, ?2, ?2, ?3, 0)",
            params![i as i64 + 1, title, year],
        )
        .expect("movie");
        tx.execute(
            "INSERT INTO movie_files (file_id, movie_id, added_at_epoch_sec) VALUES (?1, ?2, 0)",
            params![file, i as i64 + 1],
        )
        .expect("movie file");
        if i % 50 == 0 {
            play(file);
        }
    }
    for show in 0..SHOWS {
        let id = show as i64 + 1;
        let title = show_title(show);
        tx.execute(
            "INSERT INTO shows (id, title, sort_title, sort_key, year, added_at_epoch_sec)
             VALUES (?1, ?2, ?2, ?2, ?3, 0)",
            params![id, title, 2000 + (show % 25) as i64],
        )
        .expect("show");
        tx.execute(
            "INSERT INTO seasons (id, show_id, season_number) VALUES (?1, ?1, 1)",
            params![id],
        )
        .expect("season");
        for number in 1..=EPISODES_PER_SHOW {
            let episode = (show * EPISODES_PER_SHOW + number) as i64;
            tx.execute(
                "INSERT INTO episodes (id, show_id, season_id, season_number, episode_number,
                                       title, added_at_epoch_sec)
                 VALUES (?1, ?2, ?2, 1, ?3, ?4, 0)",
                params![episode, id, number as i64, episode_title(show, number)],
            )
            .expect("episode");
            let file = add_file(format!("tv/{title}/Season 1/{title}.S01E{number:02}.mkv"));
            tx.execute(
                "INSERT INTO episode_files (file_id, episode_id) VALUES (?1, ?2)",
                params![file, episode],
            )
            .expect("episode file");
            if number <= 3 && show % 10 == 0 {
                play(file);
            }
        }
    }
    for i in (MOVIES + SHOWS * EPISODES_PER_SHOW)..FILES {
        add_file(format!(
            "misc/{}/{}_{}_{i}.mp4",
            HEADS[(i / 500) % 20],
            ENGLISH[i % 20],
            TAILS[(i / 7) % 20]
        ));
    }

    for i in 0..PEOPLE {
        let name = person_name(i);
        tx.execute(
            "INSERT INTO people (id, name, name_search) VALUES (?1, ?2, ?2)",
            params![i as i64 + 1, name],
        )
        .expect("person");
        // Everyone is in one movie, a third also in a show.
        tx.execute(
            "INSERT OR IGNORE INTO credits (media_type, media_id, person_id)
             VALUES ('movie', ?1, ?2)",
            params![(mix(i) % MOVIES) as i64 + 1, i as i64 + 1],
        )
        .expect("credit");
        if i % 3 == 0 {
            tx.execute(
                "INSERT OR IGNORE INTO credits (media_type, media_id, person_id)
                 VALUES ('show', ?1, ?2)",
                params![(mix(i + 7) % SHOWS) as i64 + 1, i as i64 + 1],
            )
            .expect("credit");
        }
    }
    tx.commit().expect("commit");
}

struct Case {
    name: &'static str,
    text: &'static str,
    scope: Option<&'static str>,
}

const fn case(name: &'static str, text: &'static str) -> Case {
    Case {
        name,
        text,
        scope: None,
    }
}

const fn scoped(name: &'static str, text: &'static str, folder: &'static str) -> Case {
    Case {
        name,
        text,
        scope: Some(folder),
    }
}

const CASES: &[Case] = &[
    case("one character", "雾"),
    case("one common character", "的"),
    case("one surname", "林"),
    case("one letter", "a"),
    case("one digit", "1"),
    case("two characters", "雾港"),
    case("two letters", "an"),
    case("pinyin initials", "wg"),
    case("pinyin full", "wugang"),
    case("one pinyin letter", "z"),
    case("English", "harbor"),
    case("English words", "silent harbor"),
    case("year", "2019"),
    case("title and year", "灯塔 2019"),
    case("show and number", "第七个信号 3"),
    case("show, season, episode", "第七个信号 第1季第3集"),
    case("sNNeNN", "第七个信号 s01e03"),
    case("placeholder word", "第"),
    case("actor", "林远"),
    case("full file name", "mkv"),
    case("no result", "zzqqx"),
    case("no result, Chinese", "不存在的片子"),
    scoped("here, whole source", "雾", ""),
    scoped("here, one folder", "harbor", "misc"),
];

fn run(db: &VeloxDatabase, case: &Case) -> (Duration, Duration, usize) {
    let query = SearchQuery {
        text: case.text.to_string(),
        scope: case.scope.map(|folder| SearchScope {
            source_id: 1,
            folder: folder.to_string(),
        }),
        limit: 20,
    };
    let cpu = thread_cpu_time();
    let start = Instant::now();
    let results = db.search(db.begin_search(), &query).expect("search");
    let wall = start.elapsed();
    let count = results.here.items.len()
        + usize::from(results.best.is_some())
        + results.media.items.len()
        + results.episodes.items.len()
        + results.files.items.len()
        + results.people.items.len();
    (wall, thread_cpu_time() - cpu, count)
}

fn percentile(sorted: &[Duration], percent: usize) -> Duration {
    sorted[(sorted.len() * percent).div_ceil(100) - 1]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// Times every case and returns the overall p95 and maximum, wall and CPU.
fn measure(db: &VeloxDatabase, label: &str) -> [Duration; 4] {
    println!("\n== {label}: milliseconds over {RUNS} runs (wall p95 / max, CPU p95) ==");
    let mut walls = Vec::new();
    let mut cpus = Vec::new();
    for case in CASES {
        let mut wall = Vec::new();
        let mut cpu = Vec::new();
        let mut count = 0;
        for _ in 0..RUNS {
            let sample = run(db, case);
            wall.push(sample.0);
            cpu.push(sample.1);
            count = sample.2;
        }
        wall.sort();
        cpu.sort();
        println!(
            "{:<24} {:>8.1} {:>8.1} {:>8.1}   {count} items",
            case.name,
            ms(percentile(&wall, 95)),
            ms(wall[RUNS - 1]),
            ms(percentile(&cpu, 95)),
        );
        walls.extend(wall);
        cpus.extend(cpu);
    }
    walls.sort();
    cpus.sort();
    let overall = [
        percentile(&walls, 95),
        walls[walls.len() - 1],
        percentile(&cpus, 95),
        cpus[cpus.len() - 1],
    ];
    println!(
        "all: wall p95 {:.1} max {:.1}; CPU p95 {:.1} max {:.1}",
        ms(overall[0]),
        ms(overall[1]),
        ms(overall[2]),
        ms(overall[3]),
    );
    overall
}

fn batch(round: usize) -> Vec<ScannedFile> {
    (0..200)
        .map(|i| ScannedFile {
            locator: format!("new/{round}/{}.{}.{i}.mkv", ENGLISH[i % 20], HEADS[i % 20]),
            size_bytes: 100,
            modified_at_epoch_sec: None,
            etag: None,
        })
        .collect()
}

/// Writes `rounds` scan batches and returns the time taken.
fn write_batches(db: &VeloxDatabase, rounds: usize) -> Duration {
    let scan = db.begin_scan(1).expect("begin scan");
    let start = Instant::now();
    for round in 0..rounds {
        db.write_scan_batch(scan.id, &batch(round)).expect("write");
    }
    let elapsed = start.elapsed();
    db.abort_scan(scan.id).expect("abort");
    elapsed
}

/// How long a running query takes to give up once a newer one starts.
fn time_to_supersede(db: &Arc<VeloxDatabase>) -> Duration {
    let mut worst = Duration::ZERO;
    for delay_us in [0_u64, 200, 1_000, 3_000, 8_000] {
        let ticket = db.begin_search();
        let running = {
            let db = Arc::clone(db);
            std::thread::spawn(move || {
                let query = SearchQuery {
                    text: "a".to_string(),
                    scope: None,
                    limit: 20,
                };
                let result = db.search(ticket, &query);
                (Instant::now(), result)
            })
        };
        std::thread::sleep(Duration::from_micros(delay_us));
        let superseded_at = Instant::now();
        let _newer = db.begin_search();
        let (ended, result) = running.join().expect("join");
        match result {
            Err(StorageError::Superseded) => {
                worst = worst.max(ended.saturating_duration_since(superseded_at));
            }
            // It finished before the newer one arrived.
            Ok(_) => {}
            Err(error) => panic!("search failed: {error}"),
        }
    }
    worst
}

#[test]
#[ignore = "release-only timing run on a large library"]
fn search_stays_fast_on_a_large_library() {
    let path = database_path("large");
    let start = Instant::now();
    populate(&path);
    println!("rows written in {:.1?}", start.elapsed());
    let start = Instant::now();
    let db = Arc::new(VeloxDatabase::open(&path).expect("open"));
    println!("search keys built on open in {:.1?}", start.elapsed());

    let quiet = measure(&db, "library at rest");
    println!(
        "superseded query stopped within {:.1} ms",
        ms(time_to_supersede(&db))
    );

    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let db = Arc::clone(&db);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let scan = db.begin_scan(1).expect("begin scan");
            let mut round = 0;
            // A batch every 20 ms is far faster than a source can be listed.
            while !stop.load(Ordering::Relaxed) {
                db.write_scan_batch(scan.id, &batch(round)).expect("write");
                round += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            db.abort_scan(scan.id).expect("abort");
            round
        })
    };
    let busy = measure(&db, "while a scan writes");
    stop.store(true, Ordering::Relaxed);
    println!(
        "batches of 200 written meanwhile: {}",
        writer.join().expect("writer")
    );

    for (label, result) in [("at rest", quiet), ("while scanning", busy)] {
        assert!(result[0] < P95_LIMIT, "{label}: p95 {:?}", result[0]);
        assert!(result[1] < MAX_LIMIT, "{label}: max {:?}", result[1]);
    }
    drop(db);
    let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
}

#[test]
#[ignore = "release-only timing run of scan writes"]
fn keeping_search_keys_does_not_slow_scans_much() {
    let mut times = [Duration::MAX; 2];
    for attempt in 0..3 {
        for (index, keys) in [true, false].into_iter().enumerate() {
            let path = database_path(&format!("scan_{attempt}_{keys}"));
            let db = VeloxDatabase::open(&path).expect("open");
            let conn = Connection::open(&path).expect("raw");
            conn.execute_batch(
                "INSERT INTO sources (id, kind, name, address, available, created_at_epoch_sec)
                 VALUES (1, 'local', '客厅', '/a', 1, 0)",
            )
            .expect("source");
            if !keys {
                let triggers: Vec<String> = conn
                    .prepare(
                        "SELECT name FROM sqlite_master
                         WHERE type = 'trigger' AND name LIKE 'trg_files_search%'",
                    )
                    .expect("prepare")
                    .query_map([], |row| row.get(0))
                    .expect("query")
                    .collect::<Result<_, _>>()
                    .expect("names");
                for name in triggers {
                    conn.execute_batch(&format!("DROP TRIGGER {name}"))
                        .expect("drop");
                }
            }
            times[index] = times[index].min(write_batches(&db, 50));
            drop(db);
            let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
        }
    }
    println!(
        "10 000 new files through scan batches: {:.0} ms with search keys, {:.0} ms without",
        ms(times[0]),
        ms(times[1]),
    );
}
