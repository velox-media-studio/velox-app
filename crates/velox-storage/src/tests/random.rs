use super::*;
use rusqlite::params;
use std::collections::BTreeMap;
use velox_model::library::*;

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(
            seed.wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407)
                | 1,
        )
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

fn apply_save(
    model: &mut BTreeMap<u64, PlayState>,
    file_id: u64,
    position_ms: u64,
    duration_ms: u64,
    now: i64,
) {
    let previous = model.get(&file_id).cloned();
    let effective_duration = if duration_ms > 0 {
        duration_ms
    } else {
        previous
            .as_ref()
            .map(|state| state.duration_ms)
            .unwrap_or(0)
    };
    let watched = previous.as_ref().is_some_and(|state| state.watched)
        || (effective_duration > 0 && position_ms * 100 >= effective_duration * WATCHED_PERCENT);
    model.insert(
        file_id,
        PlayState {
            file_id,
            position_ms,
            duration_ms: effective_duration,
            watched,
            last_played_at_epoch_sec: Some(now),
            updated_at_epoch_sec: now,
            from_device: None,
        },
    );
}

fn apply_mark(model: &mut BTreeMap<u64, PlayState>, file_ids: &[u64], watched: bool, now: i64) {
    for file_id in file_ids {
        if watched {
            if let Some(state) = model.get_mut(file_id) {
                state.position_ms = 0;
                state.watched = true;
                state.updated_at_epoch_sec = now;
            } else {
                model.insert(
                    *file_id,
                    PlayState {
                        file_id: *file_id,
                        position_ms: 0,
                        duration_ms: 0,
                        watched: true,
                        last_played_at_epoch_sec: None,
                        updated_at_epoch_sec: now,
                        from_device: None,
                    },
                );
            }
        } else {
            model.remove(file_id);
        }
    }
}

fn assert_play_states(db: &VeloxDatabase, model: &BTreeMap<u64, PlayState>) {
    let conn = db.read_conn().expect("read conn");
    let mut stmt = conn
        .prepare(
            "SELECT file_id, position_ms, duration_ms, watched,
                    last_played_at_epoch_sec, updated_at_epoch_sec
             FROM play_states ORDER BY file_id",
        )
        .expect("prepare state");
    let rows = stmt
        .query_map([], |row| {
            Ok(PlayState {
                file_id: row.get::<_, i64>(0)? as u64,
                position_ms: row.get::<_, i64>(1)?.max(0) as u64,
                duration_ms: row.get::<_, i64>(2)?.max(0) as u64,
                watched: row.get::<_, i64>(3)? != 0,
                last_played_at_epoch_sec: row.get(4)?,
                updated_at_epoch_sec: row.get(5)?,
                from_device: None,
            })
        })
        .expect("query state");
    let mut actual = BTreeMap::new();
    for row in rows {
        let state = row.expect("state row");
        actual.insert(state.file_id, state);
    }
    assert_eq!(&actual, model, "play_states diverged from model");
}

fn assert_invariants(db: &VeloxDatabase) {
    let conn = db.read_conn().expect("read conn");
    let counts: (i64, i64, i64, i64, i64, i64, i64, i64, i64) = conn
        .query_row(
            "SELECT
                (SELECT COUNT(*) FROM movie_files mf
                 JOIN episode_files ef ON ef.file_id = mf.file_id),
                (SELECT COUNT(*) FROM movies m
                 WHERE NOT EXISTS (
                     SELECT 1 FROM movie_files mf WHERE mf.movie_id = m.id
                 )),
                (SELECT COUNT(*) FROM shows s
                 WHERE NOT EXISTS (
                     SELECT 1 FROM episodes e
                     JOIN episode_files ef ON ef.episode_id = e.id
                     WHERE e.show_id = s.id
                 )),
                (SELECT COUNT(*) FROM movie_genres g
                 WHERE NOT EXISTS (SELECT 1 FROM movies m WHERE m.id = g.movie_id)),
                (SELECT COUNT(*) FROM show_genres g
                 WHERE NOT EXISTS (SELECT 1 FROM shows s WHERE s.id = g.show_id)),
                (SELECT COUNT(*) FROM credits c
                 WHERE NOT CASE c.media_type
                     WHEN 'movie' THEN EXISTS (SELECT 1 FROM movies WHERE id = c.media_id)
                     WHEN 'show' THEN EXISTS (SELECT 1 FROM shows WHERE id = c.media_id)
                     WHEN 'season' THEN EXISTS (SELECT 1 FROM seasons WHERE id = c.media_id)
                     WHEN 'episode' THEN EXISTS (SELECT 1 FROM episodes WHERE id = c.media_id)
                     WHEN 'person' THEN EXISTS (SELECT 1 FROM people WHERE id = c.media_id)
                     ELSE 0 END),
                (SELECT COUNT(*) FROM images i
                 WHERE NOT CASE i.owner_type
                     WHEN 'movie' THEN EXISTS (SELECT 1 FROM movies WHERE id = i.owner_id)
                     WHEN 'show' THEN EXISTS (SELECT 1 FROM shows WHERE id = i.owner_id)
                     WHEN 'season' THEN EXISTS (SELECT 1 FROM seasons WHERE id = i.owner_id)
                     WHEN 'episode' THEN EXISTS (SELECT 1 FROM episodes WHERE id = i.owner_id)
                     WHEN 'person' THEN EXISTS (SELECT 1 FROM people WHERE id = i.owner_id)
                     ELSE 0 END),
                (SELECT COUNT(*) FROM seasons se
                 WHERE NOT EXISTS (SELECT 1 FROM episodes e WHERE e.season_id = se.id)),
                (SELECT COUNT(*) FROM episodes e
                 WHERE NOT EXISTS (SELECT 1 FROM episode_files ef WHERE ef.episode_id = e.id))",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .expect("invariant query");
    assert_eq!(
        counts,
        (0, 0, 0, 0, 0, 0, 0, 0, 0),
        "invariant violation counts: {counts:?}"
    );
}

fn manual_links_snapshot(db: &VeloxDatabase) -> Vec<(u64, Option<u64>, Option<u64>)> {
    let conn = db.read_conn().expect("read conn");
    let mut stmt = conn
        .prepare(
            "SELECT f.id, mf.movie_id, ef.episode_id
             FROM files f
             LEFT JOIN movie_files mf ON mf.file_id = f.id
             LEFT JOIN episode_files ef ON ef.file_id = f.id
             WHERE f.match_state = 'manual'
             ORDER BY f.id, ef.episode_id",
        )
        .expect("prepare manual snapshot");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                row.get::<_, Option<i64>>(2)?.map(|v| v as u64),
            ))
        })
        .expect("manual snapshot rows");
    rows.map(|row| row.expect("snapshot row")).collect()
}

fn ownership_snapshot(db: &VeloxDatabase) -> Vec<(u64, Option<u64>, Option<u64>)> {
    let conn = db.read_conn().expect("read conn");
    let mut stmt = conn
        .prepare(
            "SELECT f.id, mf.movie_id, ef.episode_id
             FROM files f
             LEFT JOIN movie_files mf ON mf.file_id = f.id
             LEFT JOIN episode_files ef ON ef.file_id = f.id
             ORDER BY f.id, ef.episode_id",
        )
        .expect("prepare ownership");
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get::<_, Option<i64>>(1)?.map(|v| v as u64),
                row.get::<_, Option<i64>>(2)?.map(|v| v as u64),
            ))
        })
        .expect("ownership rows");
    rows.map(|row| row.expect("ownership row")).collect()
}

fn ids_query(db: &VeloxDatabase, sql: &str, value: Option<u64>) -> Vec<u64> {
    let conn = db.read_conn().expect("read conn");
    let mut stmt = conn.prepare(sql).expect("prepare ids");
    let rows: Vec<i64> = if let Some(value) = value {
        let mapped = stmt
            .query_map(params![value as i64], |row| row.get(0))
            .expect("query ids");
        mapped.map(|row| row.expect("id row")).collect()
    } else {
        let mapped = stmt.query_map([], |row| row.get(0)).expect("query ids");
        mapped.map(|row| row.expect("id row")).collect()
    };
    rows.into_iter().map(|value| value as u64).collect()
}

fn pick_subset(rng: &mut Rng, file_ids: &[u64], max_count: usize) -> Vec<u64> {
    if file_ids.is_empty() {
        return Vec::new();
    }
    let count = 1 + rng.below(max_count.min(file_ids.len()));
    let start = rng.below(file_ids.len());
    let mut result = Vec::with_capacity(count);
    for offset in 0..count {
        let id = file_ids[(start + offset * 3) % file_ids.len()];
        if !result.contains(&id) {
            result.push(id);
        }
    }
    result
}

fn random_movie_scrape(rng: &mut Rng) -> MovieScrape {
    let titles = ["Alpha Film", "Beta Film", "Gamma Film", "Delta Film"];
    let title = titles[rng.below(titles.len())].to_string();
    let tmdb_id = if rng.below(5) == 0 {
        None
    } else {
        Some(1000 + rng.below(3) as u64)
    };
    MovieScrape {
        title,
        original_title: if rng.below(3) == 0 {
            Some("Original Title".to_string())
        } else {
            None
        },
        sort_title: None,
        year: Some(2000 + rng.below(3) as u16),
        overview: if rng.below(3) == 0 {
            Some("Movie overview".to_string())
        } else {
            None
        },
        runtime_ms: if rng.below(2) == 0 {
            Some(600_000)
        } else {
            None
        },
        rating: if rng.below(2) == 0 { Some(7.5) } else { None },
        genres: if rng.below(2) == 0 {
            vec!["Drama".to_string()]
        } else {
            Vec::new()
        },
        tmdb_id,
        imdb_id: if rng.below(4) == 0 {
            Some(format!("tt{}", 1000 + rng.below(3)))
        } else {
            None
        },
        people: if rng.below(3) == 0 {
            vec![CreditInput {
                name: format!("Person {}", rng.below(4)),
                tmdb_id: Some(500 + rng.below(4) as u64),
                role: "cast".to_string(),
                department: None,
                character: None,
                order: 1,
            }]
        } else {
            Vec::new()
        },
        images: if rng.below(3) == 0 {
            vec![ImageInput {
                kind: if rng.below(2) == 0 {
                    ImageKind::Poster
                } else {
                    ImageKind::Backdrop
                },
                remote_url: Some(format!("https://example.invalid/{}.jpg", rng.below(3))),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 10,
                last_used_at_epoch_sec: None,
            }]
        } else {
            Vec::new()
        },
    }
}

fn random_show_scrape(rng: &mut Rng) -> ShowScrape {
    let titles = ["Show Alpha", "Show Beta", "Show Gamma"];
    let title = titles[rng.below(titles.len())].to_string();
    ShowScrape {
        title,
        original_title: if rng.below(3) == 0 {
            Some("Original Show".to_string())
        } else {
            None
        },
        sort_title: None,
        year: Some(2010 + rng.below(3) as u16),
        overview: if rng.below(3) == 0 {
            Some("Show overview".to_string())
        } else {
            None
        },
        rating: if rng.below(2) == 0 { Some(8.0) } else { None },
        genres: if rng.below(2) == 0 {
            vec!["Comedy".to_string()]
        } else {
            Vec::new()
        },
        tmdb_id: if rng.below(5) == 0 {
            None
        } else {
            Some(2000 + rng.below(3) as u64)
        },
        imdb_id: if rng.below(4) == 0 {
            Some(format!("tts{}", 2000 + rng.below(3)))
        } else {
            None
        },
        people: if rng.below(3) == 0 {
            vec![CreditInput {
                name: format!("Show Person {}", rng.below(4)),
                tmdb_id: Some(600 + rng.below(4) as u64),
                role: "cast".to_string(),
                department: None,
                character: None,
                order: 1,
            }]
        } else {
            Vec::new()
        },
        images: if rng.below(3) == 0 {
            vec![ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some(format!("https://example.invalid/show-{}.jpg", rng.below(3))),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 10,
                last_used_at_epoch_sec: None,
            }]
        } else {
            Vec::new()
        },
    }
}

fn pick_mark_target(rng: &mut Rng, db: &VeloxDatabase) -> Option<(u8, u64, Option<u32>, Vec<u64>)> {
    let kind = rng.below(5) as u8;
    match kind {
        0 => {
            let movies = ids_query(db, "SELECT id FROM movies ORDER BY id", None);
            if movies.is_empty() {
                return None;
            }
            let movie_id = movies[rng.below(movies.len())];
            let files = ids_query(
                db,
                "SELECT file_id FROM movie_files WHERE movie_id = ?1 ORDER BY file_id",
                Some(movie_id),
            );
            Some((0, movie_id, None, files))
        }
        1 => {
            let episodes = ids_query(db, "SELECT id FROM episodes ORDER BY id", None);
            if episodes.is_empty() {
                return None;
            }
            let episode_id = episodes[rng.below(episodes.len())];
            let files = ids_query(
                db,
                "SELECT file_id FROM episode_files WHERE episode_id = ?1 ORDER BY file_id",
                Some(episode_id),
            );
            Some((1, episode_id, None, files))
        }
        2 => {
            let shows = ids_query(
                db,
                "SELECT DISTINCT show_id FROM seasons ORDER BY show_id",
                None,
            );
            if shows.is_empty() {
                return None;
            }
            let show_id = shows[rng.below(shows.len())];
            let seasons: Vec<u32> = {
                let conn = db.read_conn().expect("read");
                let mut stmt = conn
                    .prepare("SELECT season_number FROM seasons WHERE show_id = ?1 ORDER BY season_number")
                    .expect("prepare seasons");
                let rows = stmt
                    .query_map(params![show_id as i64], |row| {
                        row.get::<_, i64>(0).map(|v| v as u32)
                    })
                    .expect("seasons");
                let mut list = Vec::new();
                for row in rows {
                    list.push(row.expect("season row"));
                }
                list
            };
            if seasons.is_empty() {
                return None;
            }
            let season = seasons[rng.below(seasons.len())];
            let conn = db.read_conn().expect("read");
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT ef.file_id FROM episodes e
                     JOIN episode_files ef ON ef.episode_id = e.id
                     WHERE e.show_id = ?1 AND e.season_number = ?2
                     ORDER BY ef.file_id",
                )
                .expect("prepare season files");
            let rows = stmt
                .query_map(params![show_id as i64, season as i64], |row| {
                    row.get::<_, i64>(0)
                })
                .expect("season files");
            let mut files = Vec::new();
            for row in rows {
                files.push(row.expect("season file row") as u64);
            }
            Some((2, show_id, Some(season), files))
        }
        3 => {
            let shows = ids_query(db, "SELECT id FROM shows ORDER BY id", None);
            if shows.is_empty() {
                return None;
            }
            let show_id = shows[rng.below(shows.len())];
            let conn = db.read_conn().expect("read");
            let mut stmt = conn
                .prepare(
                    "SELECT DISTINCT ef.file_id FROM episodes e
                     JOIN episode_files ef ON ef.episode_id = e.id
                     WHERE e.show_id = ?1 ORDER BY ef.file_id",
                )
                .expect("prepare show files");
            let rows = stmt
                .query_map(params![show_id as i64], |row| row.get::<_, i64>(0))
                .expect("show files");
            let mut files = Vec::new();
            for row in rows {
                files.push(row.expect("show file row") as u64);
            }
            Some((3, show_id, None, files))
        }
        _ => {
            let file_ids = ids_query(db, "SELECT id FROM files ORDER BY id", None);
            if file_ids.is_empty() {
                return None;
            }
            let file_id = file_ids[rng.below(file_ids.len())];
            Some((4, file_id, None, vec![file_id]))
        }
    }
}

fn run_seed(seed: u64) {
    let db = VeloxDatabase::open(":memory:").expect("open memory db");
    let source = db
        .create_source(&SourceInput {
            kind: SourceKind::Local,
            name: format!("random-{seed}"),
            address: format!("/random/{seed}"),
            options: String::new(),
            credential_ref: Some("keychain:random".to_string()),
        })
        .expect("create source");
    let source_id = source.id;
    let source_address = source.address.clone();
    let scanned_files: Vec<ScannedFile> = (0..12)
        .map(|index| ScannedFile {
            locator: format!("file-{index}.mkv"),
            size_bytes: 100 + index as u64,
            modified_at_epoch_sec: Some(1_700_000_000),
            etag: Some(format!("etag-{index}")),
        })
        .collect();
    let session = db.begin_scan(source_id).expect("begin initial scan");
    db.write_scan_batch(session.id, &scanned_files)
        .expect("initial batch");
    db.finish_scan(session.id, false, &[])
        .expect("initial finish");
    let file_ids = ids_query(&db, "SELECT id FROM files ORDER BY id", None);
    assert_eq!(file_ids.len(), 12);
    let mut rng = Rng::new(seed.wrapping_add(0x9E37_79B9_7F4A_7C15));
    let mut model: BTreeMap<u64, PlayState> = BTreeMap::new();
    let mut now = 1_000_000_i64 + (seed as i64) * 100_000;
    let mut source_removed = false;

    for step in 0..500 {
        now += 1;
        let op = rng.below(100);
        match op {
            0..=14 => {
                let file_id = file_ids[rng.below(file_ids.len())];
                let duration = match rng.below(4) {
                    0 => 0,
                    1 => 600_000,
                    _ => 2_400_000,
                };
                let position = match rng.below(4) {
                    0 => rng.below(120_000) as u64,
                    _ => rng.below(duration.max(1) as usize + 200_000) as u64,
                };
                db.save_play_state(file_id, position, duration, false, now)
                    .expect("save state");
                apply_save(&mut model, file_id, position, duration, now);
            }
            15..=19 => {
                let file_id = file_ids[rng.below(file_ids.len())];
                let watched = rng.below(2) == 0;
                db.mark_file_watched_at(file_id, watched, now)
                    .expect("mark file");
                apply_mark(&mut model, &[file_id], watched, now);
            }
            20..=30 => {
                if let Some((kind, target_id, season, files)) = pick_mark_target(&mut rng, &db) {
                    if !files.is_empty() {
                        let watched = rng.below(2) == 0;
                        match kind {
                            0 => {
                                db.mark_movie_watched_at(target_id, watched, now)
                                    .expect("mark movie");
                            }
                            1 => {
                                db.mark_episode_watched_at(target_id, watched, now)
                                    .expect("mark episode");
                            }
                            2 => {
                                db.mark_season_watched_at(
                                    target_id,
                                    season.expect("season"),
                                    watched,
                                    now,
                                )
                                .expect("mark season");
                            }
                            3 => {
                                db.mark_show_watched_at(target_id, watched, now)
                                    .expect("mark show");
                            }
                            _ => {
                                db.mark_file_watched_at(target_id, watched, now)
                                    .expect("mark file target");
                            }
                        }
                        apply_mark(&mut model, &files, watched, now);
                    }
                }
            }
            31..=53 => {
                let origin = if op <= 43 {
                    MatchOrigin::Auto
                } else {
                    MatchOrigin::Manual
                };
                let subset = pick_subset(&mut rng, &file_ids, 4);
                let scrape = random_movie_scrape(&mut rng);
                let manual_before = if origin == MatchOrigin::Auto {
                    Some(manual_links_snapshot(&db))
                } else {
                    None
                };
                db.write_movie_match(&subset, &scrape, origin)
                    .expect("movie match");
                if let Some(before) = manual_before {
                    assert_eq!(manual_links_snapshot(&db), before);
                }
            }
            54..=73 => {
                let origin = if op <= 64 {
                    MatchOrigin::Auto
                } else {
                    MatchOrigin::Manual
                };
                let subset = pick_subset(&mut rng, &file_ids, 4);
                let show_files: Vec<ShowFile> = subset
                    .iter()
                    .map(|file_id| ShowFile {
                        file_id: *file_id,
                        season_number: rng.below(3) as u32,
                        episode_numbers: if rng.below(6) == 0 {
                            Vec::new()
                        } else {
                            let number = 1 + rng.below(4) as u32;
                            if rng.below(5) == 0 {
                                vec![number, number + 1]
                            } else {
                                vec![number]
                            }
                        },
                    })
                    .collect();
                let scrape = random_show_scrape(&mut rng);
                let manual_before = if origin == MatchOrigin::Auto {
                    Some(manual_links_snapshot(&db))
                } else {
                    None
                };
                db.write_show_match(&show_files, &scrape, origin)
                    .unwrap_or_else(|error| {
                        panic!(
                            "show match seed={seed} step={step} origin={origin:?} files={show_files:?} scrape={scrape:?}: {error}"
                        )
                    });
                if let Some(before) = manual_before {
                    assert_eq!(manual_links_snapshot(&db), before);
                }
            }
            74..=87 => {
                let origin = if op <= 81 {
                    MatchOrigin::Auto
                } else {
                    MatchOrigin::Manual
                };
                let subset = pick_subset(&mut rng, &file_ids, 3);
                let target = match rng.below(3) {
                    0 => FileTarget::None,
                    1 => {
                        let movies = ids_query(&db, "SELECT id FROM movies ORDER BY id", None);
                        if movies.is_empty() {
                            FileTarget::None
                        } else {
                            FileTarget::Movie(movies[rng.below(movies.len())])
                        }
                    }
                    _ => {
                        let episodes = ids_query(&db, "SELECT id FROM episodes ORDER BY id", None);
                        if episodes.is_empty() {
                            FileTarget::None
                        } else {
                            let count = 1 + rng.below(episodes.len().min(2));
                            let start = rng.below(episodes.len());
                            let mut ids = Vec::new();
                            for offset in 0..count {
                                let id = episodes[(start + offset) % episodes.len()];
                                if !ids.contains(&id) {
                                    ids.push(id);
                                }
                            }
                            FileTarget::Episodes(ids)
                        }
                    }
                };
                let manual_before = if origin == MatchOrigin::Auto {
                    Some(manual_links_snapshot(&db))
                } else {
                    None
                };
                db.link_files(&subset, &target, origin).expect("link files");
                if let Some(before) = manual_before {
                    assert_eq!(manual_links_snapshot(&db), before);
                }
            }
            88..=90 => {
                let movies: Vec<u64> = {
                    let conn = db.read_conn().expect("read");
                    let mut stmt = conn
                        .prepare(
                            "SELECT movie_id FROM movie_files
                             GROUP BY movie_id HAVING COUNT(*) >= 2 ORDER BY movie_id",
                        )
                        .expect("prepare splittable");
                    let rows = stmt
                        .query_map([], |row| row.get::<_, i64>(0))
                        .expect("rows");
                    let mut list = Vec::new();
                    for row in rows {
                        list.push(row.expect("row") as u64);
                    }
                    list
                };
                if !movies.is_empty() {
                    let movie_id = movies[rng.below(movies.len())];
                    let files = ids_query(
                        &db,
                        "SELECT file_id FROM movie_files WHERE movie_id = ?1 ORDER BY file_id",
                        Some(movie_id),
                    );
                    if files.len() >= 2 {
                        let count = 1 + rng.below(files.len() - 1);
                        let start = rng.below(files.len());
                        let mut subset = Vec::new();
                        for offset in 0..count {
                            let id = files[(start + offset) % files.len()];
                            if !subset.contains(&id) {
                                subset.push(id);
                            }
                        }
                        let title = format!("Split {seed}-{step}");
                        db.split_movie(movie_id, &subset, &title, Some(2000))
                            .expect("split movie");
                    }
                }
            }
            91..=92 => {
                let subset = pick_subset(&mut rng, &file_ids, 3);
                let before = ownership_snapshot(&db);
                db.restore_auto_match(&subset).expect("restore auto");
                assert_eq!(ownership_snapshot(&db), before);
            }
            93..=94 => {
                if !source_removed {
                    let credential = db.remove_source(source_id).expect("remove source");
                    assert!(credential.is_some());
                    source_removed = true;
                } else {
                    let restored = db
                        .create_source(&SourceInput {
                            kind: SourceKind::Local,
                            name: format!("random-{seed}-{step}"),
                            address: source_address.clone(),
                            options: format!("step={step}"),
                            credential_ref: Some("keychain:random-restored".to_string()),
                        })
                        .expect("restore source");
                    assert_eq!(restored.id, source_id);
                    source_removed = false;
                }
            }
            95..=98 => {
                if !source_removed {
                    let count = rng.below(scanned_files.len() + 1);
                    let subset: Vec<ScannedFile> =
                        scanned_files.iter().take(count).cloned().collect();
                    let session = db.begin_scan(source_id).expect("begin scan");
                    db.write_scan_batch(session.id, &subset)
                        .expect("write scan batch");
                    db.finish_scan(session.id, count == 0, &[])
                        .expect("finish scan");
                }
            }
            _ => {
                let file_id = file_ids[rng.below(file_ids.len())];
                let watched = rng.below(2) == 0;
                db.mark_file_watched_at(file_id, watched, now)
                    .expect("mark file fallback");
                apply_mark(&mut model, &[file_id], watched, now);
            }
        }
        assert_play_states(&db, &model);
        assert_invariants(&db);
    }
}

#[test]
fn randomized_link_and_progress_invariants() {
    let _serial = serial_test_guard();
    for seed in 0..20_u64 {
        run_seed(seed);
    }
}
