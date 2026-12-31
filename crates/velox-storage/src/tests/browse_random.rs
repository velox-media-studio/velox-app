//! Random libraries and random conditions. Every answer is compared with the
//! plainest possible one: take all the titles and work it out in Rust.

use super::*;
use std::collections::BTreeMap;

const DAY: i64 = 86_400;
const NOW: i64 = 1_800_000_000;
const ANIMATION: [&str; 5] = ["动画", " Animation", "ANIME", "アニメ", "卡通 "];
const GENRES: [&str; 5] = ["Drama", "drama", "Comedy", "剧情", "Road"];
const WORDS: [&str; 9] = [
    "Alder", "birch", "Cedar", "雾", "潮汐", "1984", "★", "The Moss", "Zephyr",
];

struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

struct MSource {
    id: u64,
    name: String,
    online: bool,
    removed: bool,
}

struct MFile {
    id: u64,
    source: usize,
    hdr: Option<HdrFormat>,
    uhd: bool,
    /// Missing on disk, or deleted.
    gone: bool,
    opened: bool,
    watched: bool,
}

struct MTitle {
    media: MediaType,
    id: u64,
    title: String,
    year: Option<u16>,
    rating: Option<f64>,
    genres: Vec<String>,
    animation: bool,
    added: i64,
    /// One list per episode for shows; a single list for a movie.
    parts: Vec<Vec<MFile>>,
}

impl MTitle {
    fn files(&self) -> impl Iterator<Item = &MFile> {
        self.parts.iter().flatten()
    }
}

struct Model {
    sources: Vec<MSource>,
    titles: Vec<MTitle>,
}

impl Model {
    fn present(&self, file: &MFile) -> bool {
        !file.gone && !self.sources[file.source].removed
    }
    fn visible(&self, title: &MTitle) -> bool {
        title.files().any(|file| self.present(file))
    }
    fn playable(&self, title: &MTitle) -> bool {
        title
            .files()
            .any(|file| self.present(file) && self.sources[file.source].online)
    }
    fn watched(&self, title: &MTitle) -> bool {
        match title.media {
            MediaType::Movie => title.files().any(|file| file.watched),
            MediaType::Show => {
                // Every episode that still has a file has been finished.
                let mut shown = title
                    .parts
                    .iter()
                    .filter(|part| part.iter().any(|file| self.present(file)))
                    .peekable();
                shown.peek().is_some() && shown.all(|part| part.iter().any(|file| file.watched))
            }
        }
    }
    fn matches(&self, title: &MTitle, filter: &LibraryFilter) -> bool {
        let category = if title.animation {
            LibraryCategory::Animation
        } else if title.media == MediaType::Movie {
            LibraryCategory::Movie
        } else {
            LibraryCategory::Show
        };
        let wants_file = filter.source_id.is_some()
            || filter.resolution.is_some()
            || filter.hdr_format.is_some()
            || filter.any_hdr;
        self.visible(title)
            && filter.media_type.is_none_or(|m| m == title.media)
            && filter.category.is_none_or(|c| c == category)
            && filter.watched.is_none_or(|w| w == self.watched(title))
            && filter
                .genre
                .as_ref()
                .is_none_or(|wanted| title.genres.iter().any(|g| g.eq_ignore_ascii_case(wanted)))
            && filter
                .year_min
                .is_none_or(|y| title.year.is_some_and(|t| t >= y))
            && filter
                .year_max
                .is_none_or(|y| title.year.is_some_and(|t| t <= y))
            && filter.long_unwatched_days.is_none_or(|days| {
                title.added <= NOW - i64::from(days) * DAY && title.files().all(|f| !f.opened)
            })
            && (!wants_file
                || title.files().any(|file| {
                    self.present(file)
                        && filter
                            .source_id
                            .is_none_or(|s| self.sources[file.source].id == s)
                        && filter.resolution.is_none_or(|_| file.uhd)
                        && filter.hdr_format.is_none_or(|h| file.hdr == Some(h))
                        && (!filter.any_hdr || file.hdr.is_some_and(|h| h != HdrFormat::Sdr))
                }))
    }
    fn wall(&self, filter: &LibraryFilter, sort: LibrarySort, dir: SortDirection) -> Vec<&MTitle> {
        let mut wall: Vec<&MTitle> = self
            .titles
            .iter()
            .filter(|title| self.matches(title, filter))
            .collect();
        wall.sort_by(|a, b| {
            let flip = |order: std::cmp::Ordering| match dir {
                SortDirection::Asc => order,
                SortDirection::Desc => order.reverse(),
            };
            let primary = match sort {
                LibrarySort::Title => {
                    let (x, y) = (sort_key(a), sort_key(b));
                    let rest = |key: &str| !key.starts_with(|c: char| c.is_ascii_lowercase());
                    rest(&x).cmp(&rest(&y)).then_with(|| flip(x.cmp(&y)))
                }
                LibrarySort::Year => a
                    .year
                    .is_none()
                    .cmp(&b.year.is_none())
                    .then_with(|| flip(a.year.cmp(&b.year))),
                LibrarySort::Rating => {
                    a.rating.is_none().cmp(&b.rating.is_none()).then_with(|| {
                        flip(
                            a.rating
                                .partial_cmp(&b.rating)
                                .unwrap_or(std::cmp::Ordering::Equal),
                        )
                    })
                }
                _ => flip(a.added.cmp(&b.added)),
            };
            let kind = |t: &MTitle| u8::from(t.media == MediaType::Show);
            primary
                .then_with(|| kind(a).cmp(&kind(b)))
                .then_with(|| a.id.cmp(&b.id))
        });
        wall
    }
}

fn sort_key(title: &MTitle) -> String {
    crate::sort::natural_sort_key(&title.title)
}

/// Year and month of a moment, counted out a year and a month at a time.
fn month_of(epoch_sec: i64) -> (i32, u8) {
    let mut days = epoch_sec.div_euclid(DAY);
    let leap = |y: i32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let mut year = 1970;
    while days >= if leap(year) { 366 } else { 365 } {
        days -= if leap(year) { 366 } else { 365 };
        year += 1;
    }
    let february = if leap(year) { 29 } else { 28 };
    let mut month = 1;
    for length in [31, february, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31] {
        if days < length {
            break;
        }
        days -= length;
        month += 1;
    }
    (year, month)
}

fn label(title: &MTitle, sort: LibrarySort, offset: i32) -> SectionLabel {
    match sort {
        LibrarySort::Title => SectionLabel::Letter(crate::sort::index_letter(&sort_key(title))),
        LibrarySort::Year => SectionLabel::Year(title.year),
        LibrarySort::Rating => {
            SectionLabel::Rating(title.rating.map(|r| (r * 10.0).round() / 10.0))
        }
        _ => {
            let (year, month) = month_of(title.added + i64::from(offset) * 60);
            SectionLabel::Month { year, month }
        }
    }
}

fn execute(db: &VeloxDatabase, sql: &str, values: &[&dyn rusqlite::ToSql]) -> u64 {
    let conn = db.write_conn().expect("write conn");
    conn.execute(sql, values).expect("sql");
    conn.last_insert_rowid() as u64
}

fn add_file(db: &VeloxDatabase, rng: &mut Rng, sources: &[MSource], name: &str) -> MFile {
    let source = rng.below(sources.len());
    let hdr = rng.pick(&[
        None,
        Some(HdrFormat::Sdr),
        Some(HdrFormat::Hdr10),
        Some(HdrFormat::DolbyVision),
        Some(HdrFormat::Hlg),
        Some(HdrFormat::Hdr10Plus),
    ]);
    let uhd = rng.one_in(3);
    let (width, height) = if uhd { (3840, 2160) } else { (1920, 1080) };
    let id = execute(
        db,
        "INSERT INTO files (
            source_id, locator, folder, size_bytes, width, height, hdr_format,
            first_seen_at_epoch_sec, seen_in_scan, in_library
         ) VALUES (?1, ?2, '', 1000, ?3, ?4, ?5, 0, 1, 1)",
        &[
            &(sources[source].id as i64),
            &name,
            &width,
            &height,
            &hdr.map(crate::util::hdr_str),
        ],
    );
    let opened = rng.one_in(5);
    let watched = opened && rng.one_in(2);
    if opened {
        execute(
            db,
            "INSERT INTO play_states (
                file_id, position_ms, duration_ms, watched,
                last_played_at_epoch_sec, updated_at_epoch_sec
             ) VALUES (?1, 1000, 600000, ?2, ?3, ?3)",
            &[&(id as i64), &watched, &(NOW - DAY)],
        );
    }
    MFile {
        id,
        source,
        hdr,
        uhd,
        gone: false,
        opened,
        watched,
    }
}

fn build(db: &VeloxDatabase, rng: &mut Rng) -> Model {
    let sources: Vec<MSource> = ["Den", "Loft", "Shed"]
        .iter()
        .map(|name| MSource {
            id: create_source(db, name).id,
            name: (*name).to_string(),
            online: true,
            removed: false,
        })
        .collect();
    let mut titles = Vec::new();
    for index in 0..48 {
        let media = if index % 3 == 2 {
            MediaType::Show
        } else {
            MediaType::Movie
        };
        let title = format!("{} {index}", rng.pick(&WORDS));
        let mut genres: Vec<String> = Vec::new();
        for _ in 0..rng.below(3) {
            genres.push(rng.pick(&GENRES).to_string());
        }
        let animation = rng.one_in(4);
        if animation {
            genres.push(rng.pick(&ANIMATION).to_string());
        }
        let year = (!rng.one_in(6)).then(|| 2018 + rng.below(5) as u16);
        let rating = (!rng.one_in(6)).then(|| 7.0 + rng.below(40) as f64 / 40.0);
        // Some land exactly on a month boundary or on a long-unwatched one.
        let added = match rng.below(4) {
            0 => 1_798_761_600 - rng.pick(&[0, 1, 3_600]),
            1 => NOW - rng.pick(&[29, 30, 31]) * DAY,
            _ => NOW - rng.below(500) as i64 * DAY - rng.below(DAY as usize) as i64,
        };
        let (id, parts) = if media == MediaType::Movie {
            let files: Vec<MFile> = (0..1 + usize::from(rng.one_in(4)))
                .map(|v| add_file(db, rng, &sources, &format!("m{index}-{v}.mkv")))
                .collect();
            let mut scrape = movie_scrape(&title, Some(5_000 + index));
            scrape.year = year;
            scrape.rating = rating;
            scrape.genres = genres.clone();
            let ids: Vec<u64> = files.iter().map(|f| f.id).collect();
            let movie = db.test_write_movie_scrape(&ids, &scrape).expect("movie");
            (movie.id, vec![files])
        } else {
            let mut scrape = show_scrape(&title, Some(9_000 + index));
            scrape.year = year;
            scrape.rating = rating;
            scrape.genres = genres.clone();
            let show = db.test_write_show_scrape(&scrape).expect("show");
            let parts = (1..=1 + rng.below(3) as u32)
                .map(|number| {
                    let file = add_file(db, rng, &sources, &format!("s{index}-{number}.mkv"));
                    add_episode(db, show.id, 1, number, "Episode", &[file.id]);
                    vec![file]
                })
                .collect();
            (show.id, parts)
        };
        let table = if media == MediaType::Movie {
            "movies"
        } else {
            "shows"
        };
        set_added_at(db, table, id, added);
        titles.push(MTitle {
            media,
            id,
            title,
            year,
            rating,
            genres: genres.iter().map(|g| g.trim().to_string()).collect(),
            animation,
            added,
            parts,
        });
    }
    Model { sources, titles }
}

fn random_filter(rng: &mut Rng, model: &Model) -> LibraryFilter {
    let mut filter = LibraryFilter::default();
    for _ in 0..rng.below(3) {
        match rng.below(9) {
            0 => {
                filter.category = Some(rng.pick(&[
                    LibraryCategory::Movie,
                    LibraryCategory::Show,
                    LibraryCategory::Animation,
                ]))
            }
            1 => filter.media_type = Some(rng.pick(&[MediaType::Movie, MediaType::Show])),
            2 => filter.watched = Some(rng.one_in(2)),
            3 => filter.long_unwatched_days = Some(rng.pick(&[0, 30, 200])),
            4 => filter.any_hdr = true,
            5 => filter.resolution = Some(ResolutionBucket::Uhd4k),
            6 => filter.genre = Some(rng.pick(&GENRES).to_string()),
            7 => {
                let year = 2018 + rng.below(5) as u16;
                filter.year_min = Some(year);
                filter.year_max = Some(year);
            }
            _ => filter.source_id = Some(rng.pick(&[0, 1, 2].map(|i| model.sources[i].id))),
        }
    }
    filter
}

fn compare(db: &VeloxDatabase, model: &Model, rng: &mut Rng, step: &str) {
    for round in 0..20 {
        let filter = if round == 0 {
            LibraryFilter::default()
        } else {
            random_filter(rng, model)
        };
        let sort = rng.pick(&[
            LibrarySort::AddedAt,
            LibrarySort::Title,
            LibrarySort::Year,
            LibrarySort::Rating,
        ]);
        let direction = rng.pick(&[SortDirection::Asc, SortDirection::Desc]);
        let offset = rng.pick(&[-720, -60, 0, 1, 330, 840]);
        let context = format!("{step} {filter:?} {sort:?} {direction:?} {offset}");
        let wall = model.wall(&filter, sort, direction);

        let start = rng.below(wall.len() + 2);
        let limit = 1 + rng.below(60);
        let page = db
            .get_library_page_at(
                &LibraryQuery {
                    filter: filter.clone(),
                    sort,
                    direction,
                    limit,
                    offset: start,
                    poster_badges: false,
                },
                NOW,
            )
            .expect("page");
        assert_eq!(page.total as usize, wall.len(), "total {context}");
        let got: Vec<(MediaType, u64, bool)> = page
            .items
            .iter()
            .map(|item| (item.media_type, item.id, item.available))
            .collect();
        let want: Vec<(MediaType, u64, bool)> = wall
            .iter()
            .skip(start)
            .take(limit)
            .map(|t| (t.media, t.id, model.playable(t)))
            .collect();
        assert_eq!(got, want, "page {context}");

        let sections = db
            .get_library_sections_at(&filter, sort, direction, offset, NOW)
            .expect("sections");
        let mut runs: Vec<LibrarySection> = Vec::new();
        for (index, title) in wall.iter().enumerate() {
            let label = label(title, sort, offset);
            if runs.last().is_none_or(|run| run.label != label) {
                runs.push(LibrarySection {
                    label,
                    start_index: index as u64,
                });
            }
        }
        assert_eq!(sections.sections, runs, "sections {context}");
        assert_eq!(sections.total as usize, wall.len(), "{context}");
        assert_eq!(sections.revision, page.revision, "{context}");
    }
    compare_overview(db, model, step);
}

fn compare_overview(db: &VeloxDatabase, model: &Model, step: &str) {
    let overview = db.get_library_overview().expect("overview");
    let shown: Vec<&MTitle> = model.titles.iter().filter(|t| model.visible(t)).collect();
    let count = |wanted: fn(&MTitle) -> bool| shown.iter().filter(|t| wanted(t)).count() as u64;
    assert_eq!(overview.all_count, shown.len() as u64, "{step}");
    assert_eq!(
        (
            overview.movie_count,
            overview.show_count,
            overview.animation_count
        ),
        (
            count(|t| !t.animation && t.media == MediaType::Movie),
            count(|t| !t.animation && t.media == MediaType::Show),
            count(|t| t.animation),
        ),
        "{step}"
    );
    let mut years = BTreeMap::new();
    let mut genres = BTreeMap::new();
    for title in &shown {
        if let Some(year) = title.year {
            *years.entry(year).or_insert(0_u64) += 1;
        }
        let mut names: Vec<String> = title
            .genres
            .iter()
            .map(|g| g.to_ascii_lowercase())
            .collect();
        names.sort();
        names.dedup();
        for name in names {
            *genres.entry(name).or_insert(0_u64) += 1;
        }
    }
    let got: Vec<(u16, u64)> = overview.years.iter().map(|y| (y.year, y.count)).collect();
    let want: Vec<(u16, u64)> = years.into_iter().rev().collect();
    assert_eq!(got, want, "years {step}");
    let got: Vec<(String, u64)> = overview
        .genres
        .iter()
        .map(|g| (g.genre.to_ascii_lowercase(), g.count))
        .collect();
    let mut want: Vec<(String, u64)> = genres.into_iter().collect();
    want.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    assert_eq!(got, want, "genres {step}");

    let offline: Vec<OfflineSource> = model
        .sources
        .iter()
        .filter(|source| !source.removed && !source.online)
        .map(|source| OfflineSource {
            source_id: source.id,
            name: source.name.clone(),
            affected_count: shown
                .iter()
                .filter(|title| {
                    !model.playable(title)
                        && title.files().any(|file| {
                            model.present(file) && model.sources[file.source].id == source.id
                        })
                })
                .count() as u64,
        })
        .collect();
    assert_eq!(overview.offline_sources, offline, "offline {step}");
    assert_eq!(
        overview.has_sources,
        model.sources.iter().any(|s| !s.removed),
        "{step}"
    );
}

/// Marks a random part of the files missing, or deletes their rows.
fn lose_files(db: &VeloxDatabase, model: &mut Model, rng: &mut Rng) {
    for title in &mut model.titles {
        for file in title.parts.iter_mut().flatten() {
            if file.gone || !rng.one_in(5) {
                continue;
            }
            file.gone = true;
            if rng.one_in(2) {
                let sql = "UPDATE files SET missing_since_epoch_sec = 1 WHERE id = ?1";
                execute(db, sql, &[&(file.id as i64)]);
            } else {
                execute(db, "DELETE FROM files WHERE id = ?1", &[&(file.id as i64)]);
                // Deleting a file takes its play state with it.
                file.opened = false;
                file.watched = false;
            }
        }
    }
}

fn run(seed: u64) {
    let t = TestDb::new();
    let db = t.inner();
    let mut rng = Rng::new(seed);
    let mut model = build(db, &mut rng);
    compare(db, &model, &mut rng, &format!("seed {seed} built"));

    let first = rng.below(3);
    let second = (first + 1) % 3;
    for index in [first, second] {
        db.set_source_available(model.sources[index].id, false)
            .expect("offline");
        model.sources[index].online = false;
        compare(
            db,
            &model,
            &mut rng,
            &format!("seed {seed} offline {index}"),
        );
    }
    db.set_source_available(model.sources[first].id, true)
        .expect("online");
    model.sources[first].online = true;

    lose_files(db, &mut model, &mut rng);
    compare(db, &model, &mut rng, &format!("seed {seed} files gone"));

    db.remove_source(model.sources[second].id).expect("remove");
    model.sources[second].removed = true;
    compare(db, &model, &mut rng, &format!("seed {seed} source removed"));

    db.remove_source(model.sources[first].id).expect("remove");
    model.sources[first].removed = true;
    db.purge_source(model.sources[first].id).expect("purge");
    // Purging deletes the files and their play states.
    for title in &mut model.titles {
        for file in title.parts.iter_mut().flatten() {
            if file.source == first {
                file.gone = true;
                file.opened = false;
                file.watched = false;
            }
        }
    }
    compare(db, &model, &mut rng, &format!("seed {seed} source purged"));
}

#[test]
fn random_libraries_seed_1() {
    run(1);
}

#[test]
fn random_libraries_seed_2() {
    run(2);
}

#[test]
fn random_libraries_seed_3() {
    run(3);
}
