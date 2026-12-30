#![allow(dead_code)]

use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use velox_library::{LibraryOptions, LibraryPipeline, RunReport};
use velox_metadata::{normalize_title, TmdbClient, TmdbConfig};
use velox_model::library::{
    FileMatchState, LibraryFile, LibraryFilter, LibraryQuery, MediaType, ReviewGroup, SourceInput,
    SourceKind,
};
use velox_scan::ScanOptions;
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeFs, Request, Response, TestServer};

#[derive(Clone)]
pub struct FixtureEpisode {
    pub id: u64,
    pub number: u32,
    pub title: String,
    pub air_date: Option<String>,
    pub runtime: Option<u32>,
}

#[derive(Clone)]
pub struct FixtureSeason {
    pub number: u32,
    pub name: Option<String>,
    pub episodes: Vec<FixtureEpisode>,
}

#[derive(Clone)]
pub struct FixtureMovie {
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<u32>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub imdb_id: Option<String>,
    pub popularity: f64,
    pub cast: Vec<String>,
}

impl FixtureMovie {
    pub fn new(id: u64, title: &str, year: u16) -> Self {
        Self {
            id,
            title: title.into(),
            original_title: None,
            year: Some(year),
            overview: Some(format!("Overview for {title}")),
            runtime_minutes: Some(100),
            rating: Some(7.5),
            genres: vec!["Drama".into()],
            imdb_id: None,
            popularity: 10.0,
            cast: vec![format!("Actor {id}")],
        }
    }
}

#[derive(Clone)]
pub struct FixtureShow {
    pub id: u64,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub last_air_year: Option<u16>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub genres: Vec<String>,
    pub imdb_id: Option<String>,
    pub popularity: f64,
    pub seasons: Vec<FixtureSeason>,
    pub cast: Vec<String>,
}

impl FixtureShow {
    pub fn new(id: u64, title: &str, year: u16) -> Self {
        Self {
            id,
            title: title.into(),
            original_title: None,
            year: Some(year),
            last_air_year: Some(year),
            overview: Some(format!("Overview for {title}")),
            rating: Some(8.0),
            genres: vec!["Drama".into()],
            imdb_id: None,
            popularity: 10.0,
            seasons: Vec::new(),
            cast: vec![format!("Actor {id}")],
        }
    }

    pub fn season(mut self, number: u32, count: u32) -> Self {
        let episodes = (1..=count)
            .map(|ep| FixtureEpisode {
                id: self.id * 1000 + number as u64 * 100 + ep as u64,
                number: ep,
                title: format!("{} S{number}E{ep}", self.title),
                air_date: None,
                runtime: Some(45),
            })
            .collect();
        self.seasons.push(FixtureSeason {
            number,
            name: Some(format!("Season {number}")),
            episodes,
        });
        self
    }

    pub fn season_with_dates(mut self, number: u32, dates: &[Option<&str>]) -> Self {
        let episodes = dates
            .iter()
            .enumerate()
            .map(|(index, date)| FixtureEpisode {
                id: self.id * 1000 + number as u64 * 100 + index as u64 + 1,
                number: index as u32 + 1,
                title: format!("{} S{number}E{}", self.title, index + 1),
                air_date: date.map(str::to_string),
                runtime: Some(45),
            })
            .collect();
        self.seasons.push(FixtureSeason {
            number,
            name: Some(format!("Season {number}")),
            episodes,
        });
        self
    }
}

#[derive(Clone, Default)]
pub struct Catalog {
    pub movies: Vec<FixtureMovie>,
    pub shows: Vec<FixtureShow>,
}

impl Catalog {
    pub fn movie(mut self, movie: FixtureMovie) -> Self {
        self.movies.push(movie);
        self
    }

    pub fn show(mut self, show: FixtureShow) -> Self {
        self.shows.push(show);
        self
    }
}

fn year_from_date(value: &str) -> Option<u16> {
    value.get(0..4).and_then(|part| part.parse().ok())
}

fn text_blob(value: Option<&str>) -> String {
    normalize_title(value.unwrap_or(""))
}

fn matches_query(query: &str, titles: &[Option<&str>], title: &str) -> bool {
    let q = normalize_title(query);
    if q.is_empty() {
        return false;
    }
    if normalize_title(title).contains(&q) {
        return true;
    }
    for candidate in titles.iter().flatten() {
        let c = text_blob(Some(candidate));
        if c.contains(&q) || q.contains(&c) {
            return true;
        }
    }
    false
}

fn search_movie(catalog: &Catalog, query: &str, year: Option<u16>) -> Value {
    let results: Vec<Value> = catalog
        .movies
        .iter()
        .filter(|movie| {
            matches_query(query, &[movie.original_title.as_deref()], &movie.title)
                && (year.is_none() || movie.year == year)
        })
        .map(|movie| {
            json!({
                "id": movie.id,
                "title": movie.title,
                "original_title": movie.original_title,
                "release_date": movie.year.map(|y| format!("{y}-01-01")),
                "overview": movie.overview,
                "poster_path": format!("/movie_{}.jpg", movie.id),
                "vote_average": movie.rating,
                "vote_count": 100,
                "popularity": movie.popularity,
            })
        })
        .collect();
    json!({"results": results})
}

fn search_tv(catalog: &Catalog, query: &str, year: Option<u16>) -> Value {
    let results: Vec<Value> = catalog
        .shows
        .iter()
        .filter(|show| {
            matches_query(query, &[show.original_title.as_deref()], &show.title)
                && (year.is_none() || show.year == year)
        })
        .map(|show| {
            json!({
                "id": show.id,
                "name": show.title,
                "original_name": show.original_title,
                "first_air_date": show.year.map(|y| format!("{y}-01-01")),
                "overview": show.overview,
                "poster_path": format!("/show_{}.jpg", show.id),
                "vote_average": show.rating,
                "vote_count": 100,
                "popularity": show.popularity,
            })
        })
        .collect();
    json!({"results": results})
}

fn movie_details(movie: &FixtureMovie) -> Value {
    json!({
        "id": movie.id,
        "title": movie.title,
        "original_title": movie.original_title,
        "release_date": movie.year.map(|y| format!("{y}-01-01")),
        "overview": movie.overview,
        "runtime": movie.runtime_minutes,
        "vote_average": movie.rating,
        "vote_count": 100,
        "popularity": movie.popularity,
        "poster_path": format!("/movie_{}.jpg", movie.id),
        "genres": movie.genres.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
        "external_ids": {"imdb_id": movie.imdb_id},
        "credits": {
            "cast": movie.cast.iter().enumerate().map(|(i, name)| json!({
                "id": 10000 + i as u64,
                "name": name,
                "character": format!("Role {i}"),
                "order": i,
            })).collect::<Vec<_>>(),
            "crew": []
        },
        "images": {"posters": [], "backdrops": [], "logos": []},
        "translations": {"translations": []},
        "alternative_titles": {"titles": []}
    })
}

fn tv_details(show: &FixtureShow) -> Value {
    json!({
        "id": show.id,
        "name": show.title,
        "original_name": show.original_title,
        "first_air_date": show.year.map(|y| format!("{y}-01-01")),
        "last_air_date": show.last_air_year.map(|y| format!("{y}-12-31")),
        "overview": show.overview,
        "vote_average": show.rating,
        "vote_count": 100,
        "popularity": show.popularity,
        "poster_path": format!("/show_{}.jpg", show.id),
        "genres": show.genres.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
        "seasons": show.seasons.iter().map(|season| json!({
            "id": show.id * 100 + season.number as u64,
            "season_number": season.number,
            "name": season.name,
            "overview": format!("Season {} overview", season.number),
            "episode_count": season.episodes.len(),
            "air_date": season.episodes.first().and_then(|ep| ep.air_date.clone()),
            "poster_path": format!("/season_{}_{}.jpg", show.id, season.number),
        })).collect::<Vec<_>>(),
        "created_by": [],
        "aggregate_credits": {
            "cast": show.cast.iter().enumerate().map(|(i, name)| json!({
                "id": 20000 + i as u64,
                "name": name,
                "order": i,
                "roles": [{"character": format!("Role {i}")}],
            })).collect::<Vec<_>>(),
            "crew": []
        },
        "external_ids": {"imdb_id": show.imdb_id},
        "images": {"posters": [], "backdrops": [], "logos": []},
        "translations": {"translations": []},
        "alternative_titles": {"results": []}
    })
}

fn season_details(show: &FixtureShow, season_number: u32) -> Option<Value> {
    let season = show.seasons.iter().find(|s| s.number == season_number)?;
    Some(json!({
        "id": show.id * 100 + season_number as u64,
        "season_number": season_number,
        "name": season.name,
        "overview": format!("Season {season_number} overview"),
        "poster_path": null,
        "air_date": season.episodes.first().and_then(|ep| ep.air_date.clone()),
        "episodes": season.episodes.iter().map(|ep| json!({
            "id": ep.id,
            "episode_number": ep.number,
            "season_number": season_number,
            "name": ep.title,
            "overview": format!("Episode {} overview", ep.number),
            "runtime": ep.runtime,
            "vote_average": 7.0,
            "vote_count": 10,
            "air_date": ep.air_date,
            "crew": [],
            "guest_stars": [],
        })).collect::<Vec<_>>(),
        "images": {"stills": []}
    }))
}

pub fn catalog_response(catalog: &Catalog, request: &Request) -> Response {
    let request = request.clone();
    let path = request.path();
    let query = request.query_pairs();
    if !request.headers.contains_key("authorization")
        && !query.get("api_key").is_some_and(|key| key == "test-key")
    {
        return Response::json(401, json!({"status_message": "bad key"}));
    }
    if path == "/3/search/movie" {
        let q = query.get("query").cloned().unwrap_or_default();
        let year = query.get("year").and_then(|v| v.parse().ok());
        return Response::json(200, search_movie(catalog, &q, year));
    }
    if path == "/3/search/tv" {
        let q = query.get("query").cloned().unwrap_or_default();
        let year = query
            .get("first_air_date_year")
            .and_then(|v| v.parse().ok());
        return Response::json(200, search_tv(catalog, &q, year));
    }
    if path == "/3/search/multi" {
        let q = query.get("query").cloned().unwrap_or_default();
        let mut results = search_movie(catalog, &q, None)["results"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for mut item in search_tv(catalog, &q, None)["results"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            if let Some(obj) = item.as_object_mut() {
                obj.insert("media_type".into(), json!("tv"));
            }
            results.push(item);
        }
        return Response::json(200, json!({"results": results}));
    }
    if let Some(rest) = path.strip_prefix("/3/movie/") {
        if let Ok(id) = rest.parse::<u64>() {
            if let Some(movie) = catalog.movies.iter().find(|movie| movie.id == id) {
                return Response::json(200, movie_details(movie));
            }
        }
        return Response::json(404, json!({"status_message": "not found"}));
    }
    if let Some(rest) = path.strip_prefix("/3/tv/") {
        let mut parts = rest.split('/');
        let id: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let Some(show) = catalog.shows.iter().find(|show| show.id == id) else {
            return Response::json(404, json!({"status_message": "not found"}));
        };
        if let (Some("season"), Some(number)) = (parts.next(), parts.next()) {
            if let Ok(number) = number.parse::<u32>() {
                return match season_details(show, number) {
                    Some(value) => Response::json(200, value),
                    None => Response::json(404, json!({"status_message": "not found"})),
                };
            }
        }
        return Response::json(200, tv_details(show));
    }
    if let Some(rest) = path.strip_prefix("/3/find/") {
        let found_movies: Vec<Value> = catalog
            .movies
            .iter()
            .filter(|movie| movie.imdb_id.as_deref() == Some(rest) || movie.id.to_string() == rest)
            .map(movie_details)
            .collect();
        let found_shows: Vec<Value> = catalog
            .shows
            .iter()
            .filter(|show| show.imdb_id.as_deref() == Some(rest) || show.id.to_string() == rest)
            .map(tv_details)
            .collect();
        return Response::json(
            200,
            json!({"movie_results": found_movies, "tv_results": found_shows}),
        );
    }
    Response::json(404, json!({"status_message": "unknown route"}))
}

pub struct CatalogIndex {
    movies: std::collections::HashMap<String, Vec<usize>>,
    shows: std::collections::HashMap<String, Vec<usize>>,
}

impl CatalogIndex {
    pub fn build(catalog: &Catalog) -> Self {
        let mut movies: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, movie) in catalog.movies.iter().enumerate() {
            for title in [Some(movie.title.as_str()), movie.original_title.as_deref()]
                .into_iter()
                .flatten()
            {
                let key = normalize_title(title);
                if !key.is_empty() {
                    movies.entry(key).or_default().push(index);
                }
            }
        }
        let mut shows: std::collections::HashMap<String, Vec<usize>> =
            std::collections::HashMap::new();
        for (index, show) in catalog.shows.iter().enumerate() {
            for title in [Some(show.title.as_str()), show.original_title.as_deref()]
                .into_iter()
                .flatten()
            {
                let key = normalize_title(title);
                if !key.is_empty() {
                    shows.entry(key).or_default().push(index);
                }
            }
        }
        Self { movies, shows }
    }
}

fn indexed_movie_search(
    catalog: &Catalog,
    index: &CatalogIndex,
    query: &str,
    year: Option<u16>,
) -> Option<Value> {
    let key = normalize_title(query);
    let indices = index.movies.get(&key)?;
    let results: Vec<Value> = indices
        .iter()
        .map(|index| &catalog.movies[*index])
        .filter(|movie| year.is_none() || movie.year == year)
        .map(|movie| {
            json!({
                "id": movie.id,
                "title": movie.title,
                "original_title": movie.original_title,
                "release_date": movie.year.map(|y| format!("{y}-01-01")),
                "overview": movie.overview,
                "poster_path": format!("/movie_{}.jpg", movie.id),
                "vote_average": movie.rating,
                "vote_count": 100,
                "popularity": movie.popularity,
            })
        })
        .collect();
    Some(json!({"results": results}))
}

fn indexed_show_search(
    catalog: &Catalog,
    index: &CatalogIndex,
    query: &str,
    year: Option<u16>,
) -> Option<Value> {
    let key = normalize_title(query);
    let indices = index.shows.get(&key)?;
    let results: Vec<Value> = indices
        .iter()
        .map(|index| &catalog.shows[*index])
        .filter(|show| year.is_none() || show.year == year)
        .map(|show| {
            json!({
                "id": show.id,
                "name": show.title,
                "original_name": show.original_title,
                "first_air_date": show.year.map(|y| format!("{y}-01-01")),
                "overview": show.overview,
                "poster_path": format!("/show_{}.jpg", show.id),
                "vote_average": show.rating,
                "vote_count": 100,
                "popularity": show.popularity,
            })
        })
        .collect();
    Some(json!({"results": results}))
}

pub fn catalog_handler(catalog: Catalog) -> impl Fn(Request) -> Response + Send + Sync + 'static {
    let index = CatalogIndex::build(&catalog);
    move |request: Request| {
        let path = request.path();
        let query = request.query_pairs();
        if path == "/3/search/movie" {
            if !request.headers.contains_key("authorization")
                && !query.get("api_key").is_some_and(|key| key == "test-key")
            {
                return Response::json(401, json!({"status_message": "bad key"}));
            }
            let q = query.get("query").cloned().unwrap_or_default();
            let year = query.get("year").and_then(|v| v.parse().ok());
            if let Some(response) = indexed_movie_search(&catalog, &index, &q, year) {
                return Response::json(200, response);
            }
        }
        if path == "/3/search/tv" {
            if !request.headers.contains_key("authorization")
                && !query.get("api_key").is_some_and(|key| key == "test-key")
            {
                return Response::json(401, json!({"status_message": "bad key"}));
            }
            let q = query.get("query").cloned().unwrap_or_default();
            let year = query
                .get("first_air_date_year")
                .and_then(|v| v.parse().ok());
            if let Some(response) = indexed_show_search(&catalog, &index, &q, year) {
                return Response::json(200, response);
            }
        }
        catalog_response(&catalog, &request)
    }
}

pub async fn start_tmdb(catalog: Catalog) -> TestServer {
    velox_test_support::start_server(catalog_handler(catalog)).await
}

pub fn tmdb_client(server: &TestServer) -> TmdbClient {
    TmdbClient::new(TmdbConfig {
        api_base: format!("{}/3", server.base_url),
        image_base: format!("{}/img", server.base_url),
        credential: "test-key".into(),
        language: "en-US".into(),
        fallback_languages: Vec::new(),
        region: None,
    })
    .expect("tmdb client")
    .with_retry_base(Duration::from_millis(1))
}

pub fn memory_db() -> Arc<VeloxDatabase> {
    Arc::new(VeloxDatabase::open(":memory:").expect("open memory db"))
}

pub fn create_source(db: &VeloxDatabase) -> u64 {
    db.create_source(&SourceInput {
        kind: SourceKind::Local,
        name: "test".into(),
        address: "/fictional/library".into(),
        options: String::new(),
        credential_ref: None,
    })
    .expect("create source")
    .id
}

pub fn pipeline_options() -> LibraryOptions {
    LibraryOptions {
        scan: ScanOptions {
            min_video_bytes: 1,
            retry_base_delay: Duration::ZERO,
            retry_max_delay: Duration::ZERO,
            max_concurrent_folders: 4,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub async fn run_pipeline(
    _db: &Arc<VeloxDatabase>,
    pipeline: &Arc<LibraryPipeline>,
    fs: &Arc<FakeFs>,
    source_id: u64,
) -> RunReport {
    pipeline
        .run(source_id, fs.clone(), "", CancellationToken::new(), |_| {})
        .await
        .expect("pipeline run")
}

pub fn nfo_bytes(xml: &str) -> Vec<u8> {
    xml.as_bytes().to_vec()
}

pub fn add_movie_folder(fs: &FakeFs, folder: &str, files: &[(&str, u64)]) {
    let mut entries = Vec::new();
    for (name, size) in files {
        entries.push(ffile(folder, name, *size, 100));
    }
    fs.set_folder(folder, entries);
}

pub fn add_show_folders(fs: &FakeFs, root: &str, seasons: &[(&str, &[(&str, u64)])]) {
    let mut root_entries = vec![fdir("", root)];
    for (season_folder, files) in seasons {
        let path = format!("{root}/{season_folder}");
        add_movie_folder(fs, &path, files);
        root_entries.push(fdir(root, season_folder));
    }
    fs.set_folder("", root_entries);
}

pub fn folder_with(fs: &FakeFs, folder: &str, videos: &[(&str, u64)], extras: &[(&str, &str)]) {
    let mut entries = Vec::new();
    for (name, size) in videos {
        entries.push(ffile(folder, name, *size, 100));
    }
    for (name, content) in extras {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(content, &mut hasher);
        let etag = format!("etag-{:x}", std::hash::Hasher::finish(&hasher));
        entries.push(velox_test_support::ffile_etag(
            folder,
            name,
            content.len() as u64,
            100,
            Some(&etag),
        ));
        let path = if folder.is_empty() {
            (*name).to_string()
        } else {
            format!("{folder}/{name}")
        };
        fs.set_file_bytes(&path, content.as_bytes().to_vec());
    }
    fs.set_folder(folder, entries);
}

pub fn root_folders(fs: &FakeFs, folders: &[&str]) {
    let mut entries = Vec::new();
    for folder in folders {
        let name = folder.rsplit('/').next().unwrap_or(folder);
        let parent = folder
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        entries.push(fdir(parent, name));
    }
    fs.set_folder("", entries);
}

pub fn state_summary(db: &VeloxDatabase, source_id: u64) -> String {
    let mut files = all_files(db, source_id);
    files.sort_by(|a, b| a.locator.cmp(&b.locator));
    let mut lines = Vec::new();
    for file in files {
        let links = db.list_file_links(&[file.id]).unwrap();
        let link = links.first().cloned().unwrap_or_default();
        let movie = link
            .movie_id
            .and_then(|id| db.get_movie(id).ok().flatten())
            .map(|movie| format!("{}:{}", movie.tmdb_id.unwrap_or(0), movie.title));
        let mut episodes: Vec<String> = link
            .episodes
            .iter()
            .map(|ep| {
                let show_tmdb = db
                    .get_show(ep.show_id)
                    .ok()
                    .flatten()
                    .and_then(|show| show.tmdb_id)
                    .unwrap_or(0);
                format!("{}:{}:{}", show_tmdb, ep.season_number, ep.episode_number)
            })
            .collect();
        episodes.sort();
        lines.push(format!(
            "{}|{:?}|{}|{}",
            file.locator,
            file.match_state,
            movie.unwrap_or_default(),
            episodes.join(",")
        ));
    }
    for media_type in [MediaType::Movie, MediaType::Show] {
        if let Ok(page) = db.get_library_page(&LibraryQuery {
            filter: LibraryFilter {
                media_type: Some(media_type),
                source_id: Some(source_id),
                ..Default::default()
            },
            limit: 1000,
            ..Default::default()
        }) {
            let mut items: Vec<String> = page.items.into_iter().map(|item| item.title).collect();
            items.sort();
            lines.push(format!("library|{:?}|{}", media_type, items.join(",")));
        }
    }
    let mut groups = groups(db, source_id);
    groups.sort_by_key(|group| group.id);
    for group in groups {
        let mut candidate_ids: Vec<u64> =
            group.candidates.iter().map(|item| item.tmdb_id).collect();
        candidate_ids.sort_unstable();
        lines.push(format!(
            "review|{:?}|{}|{}|{}|{:?}",
            group.reason,
            group.title,
            group.muted,
            group.file_ids.len(),
            candidate_ids
        ));
    }
    lines.join("\n")
}

pub fn file_by_locator(db: &VeloxDatabase, source_id: u64, locator: &str) -> LibraryFile {
    db.list_library_files_for_source(source_id)
        .expect("list files")
        .into_iter()
        .find(|file| file.locator == locator)
        .unwrap_or_else(|| panic!("file {locator} missing"))
}

pub fn all_files(db: &VeloxDatabase, source_id: u64) -> Vec<LibraryFile> {
    db.list_library_files_for_source(source_id).expect("files")
}

pub fn groups(db: &VeloxDatabase, source_id: u64) -> Vec<ReviewGroup> {
    db.list_review_groups(Some(source_id), true)
        .expect("groups")
}

pub fn assert_state(db: &VeloxDatabase, source_id: u64, locator: &str, state: FileMatchState) {
    let file = file_by_locator(db, source_id, locator);
    assert_eq!(file.match_state, state, "state for {locator}");
}

pub fn request_targets(server: &TestServer) -> Vec<String> {
    server
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.target.clone())
        .collect()
}

pub fn scan_default(options: &LibraryOptions) -> ScanOptions {
    options.scan.clone()
}
