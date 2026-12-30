//! Minimal fake TMDB server for acceptance checks and manual testing.
//!
//! Usage:
//!   cargo run -p velox-test-support --example fake_tmdb -- \
//!     --catalog <catalog.json> --port <port> [--delay-ms N] [--log <file>]
//!
//! Catalog JSON format (all fields except id/title are optional):
//! {
//!   "movies": [
//!     {
//!       "id": 11,
//!       "title": "Hidden Harbor",
//!       "original_title": null,
//!       "aliases": ["Harbor"],
//!       "year": 2020,
//!       "runtime_minutes": 100,
//!       "imdb_id": "tt0000011"
//!     }
//!   ],
//!   "shows": [
//!     {
//!       "id": 21,
//!       "title": "Quiet Signal",
//!       "original_title": null,
//!       "aliases": [],
//!       "year": 2019,
//!       "imdb_id": null,
//!       "has_special": false,
//!       "seasons": [
//!         {
//!           "number": 1,
//!           "episode_count": 2,
//!           "air_dates": ["2024-01-02", "2024-01-09"],
//!           // Or explicit episodes:
//!           "episodes": [
//!             {"number": 1, "air_date": "2024-01-02", "title": "Pilot"}
//!           ]
//!         }
//!       ]
//!     }
//!   ]
//! }
//!
//! `has_special: true` (or a season with number 0 / `special_episodes`)
//! exposes season 0; otherwise season 0 returns 404. Unknown items, missing
//! seasons and empty searches return empty results or 404 like TMDB.
//! Every request appends one line to the log when `--log` is given.

use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use velox_test_support::{start_server_on, Request, Response};

struct Catalog {
    movies: Vec<MovieCfg>,
    shows: Vec<ShowCfg>,
}

struct MovieCfg {
    id: u64,
    title: String,
    original_title: Option<String>,
    aliases: Vec<String>,
    year: Option<u16>,
    runtime_minutes: Option<u32>,
    imdb_id: Option<String>,
    overview: Option<String>,
    popularity: f64,
    rating: f64,
}

struct ShowCfg {
    id: u64,
    title: String,
    original_title: Option<String>,
    aliases: Vec<String>,
    year: Option<u16>,
    imdb_id: Option<String>,
    overview: Option<String>,
    popularity: f64,
    rating: f64,
    seasons: Vec<SeasonCfg>,
    has_special: bool,
    special_episodes: Vec<EpisodeCfg>,
}

struct SeasonCfg {
    number: u32,
    name: Option<String>,
    episode_count: Option<u32>,
    air_dates: Vec<String>,
    episodes: Vec<EpisodeCfg>,
}

struct EpisodeCfg {
    number: u32,
    air_date: Option<String>,
    title: Option<String>,
    overview: Option<String>,
    runtime_minutes: Option<u32>,
}

fn default_popularity() -> f64 {
    10.0
}

fn default_rating() -> f64 {
    7.0
}

fn value_u64(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn value_str(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn value_f64(value: &Value, key: &str, default: f64) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(default)
}

fn value_bool(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn parse_episode(value: &Value) -> Result<EpisodeCfg, String> {
    Ok(EpisodeCfg {
        number: value_u64(value, "number").unwrap_or(0) as u32,
        air_date: value_str(value, "air_date"),
        title: value_str(value, "title"),
        overview: value_str(value, "overview"),
        runtime_minutes: value_u64(value, "runtime_minutes").map(|v| v as u32),
    })
}

fn parse_catalog(raw: &str) -> Result<Catalog, String> {
    let value: Value = serde_json::from_str(raw).map_err(|error| error.to_string())?;
    let mut catalog = Catalog {
        movies: Vec::new(),
        shows: Vec::new(),
    };
    for movie in value
        .get("movies")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        catalog.movies.push(MovieCfg {
            id: value_u64(movie, "id").unwrap_or(0),
            title: value_str(movie, "title").unwrap_or_default(),
            original_title: value_str(movie, "original_title"),
            aliases: movie
                .get("aliases")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            year: value_u64(movie, "year").map(|v| v as u16),
            runtime_minutes: value_u64(movie, "runtime_minutes").map(|v| v as u32),
            imdb_id: value_str(movie, "imdb_id"),
            overview: value_str(movie, "overview"),
            popularity: value_f64(movie, "popularity", default_popularity()),
            rating: value_f64(movie, "rating", default_rating()),
        });
    }
    for show in value
        .get("shows")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
    {
        let mut seasons = Vec::new();
        for season in show
            .get("seasons")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            let mut episodes = Vec::new();
            for episode in season
                .get("episodes")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[])
            {
                episodes.push(parse_episode(episode)?);
            }
            seasons.push(SeasonCfg {
                number: value_u64(season, "number").unwrap_or(0) as u32,
                name: value_str(season, "name"),
                episode_count: value_u64(season, "episode_count").map(|v| v as u32),
                air_dates: season
                    .get("air_dates")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
                episodes,
            });
        }
        let mut special_episodes = Vec::new();
        for episode in show
            .get("special_episodes")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
        {
            special_episodes.push(parse_episode(episode)?);
        }
        catalog.shows.push(ShowCfg {
            id: value_u64(show, "id").unwrap_or(0),
            title: value_str(show, "title").unwrap_or_default(),
            original_title: value_str(show, "original_title"),
            aliases: show
                .get("aliases")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            year: value_u64(show, "year").map(|v| v as u16),
            imdb_id: value_str(show, "imdb_id"),
            overview: value_str(show, "overview"),
            popularity: value_f64(show, "popularity", default_popularity()),
            rating: value_f64(show, "rating", default_rating()),
            seasons,
            has_special: value_bool(show, "has_special"),
            special_episodes,
        });
    }
    Ok(catalog)
}

#[derive(Debug, Clone)]
struct Episode {
    number: u32,
    air_date: Option<String>,
    title: Option<String>,
    overview: Option<String>,
    runtime: Option<u32>,
}

#[derive(Debug, Clone)]
struct Season {
    number: u32,
    name: Option<String>,
    episodes: Vec<Episode>,
}

fn expand_episodes(config: &SeasonCfg) -> Vec<Episode> {
    if !config.episodes.is_empty() {
        return config
            .episodes
            .iter()
            .map(|episode| Episode {
                number: episode.number,
                air_date: episode.air_date.clone(),
                title: episode.title.clone(),
                overview: episode.overview.clone(),
                runtime: episode.runtime_minutes,
            })
            .collect();
    }
    let count = config
        .episode_count
        .unwrap_or(config.air_dates.len() as u32);
    (1..=count)
        .map(|number| Episode {
            number,
            air_date: config.air_dates.get((number - 1) as usize).cloned(),
            title: None,
            overview: Some(format!("Episode {number}")),
            runtime: Some(45),
        })
        .collect()
}

fn show_seasons(show: &ShowCfg) -> Vec<Season> {
    let mut seasons: Vec<Season> = show
        .seasons
        .iter()
        .map(|season| Season {
            number: season.number,
            name: season
                .name
                .clone()
                .or_else(|| Some(format!("Season {}", season.number))),
            episodes: expand_episodes(season),
        })
        .collect();
    if !seasons.iter().any(|season| season.number == 0)
        && (show.has_special || !show.special_episodes.is_empty())
    {
        let episodes = if show.special_episodes.is_empty() {
            vec![Episode {
                number: 1,
                air_date: None,
                title: Some("Special 1".into()),
                overview: Some("Special episode".into()),
                runtime: Some(45),
            }]
        } else {
            show.special_episodes
                .iter()
                .map(|episode| Episode {
                    number: episode.number,
                    air_date: episode.air_date.clone(),
                    title: episode.title.clone(),
                    overview: episode.overview.clone(),
                    runtime: episode.runtime_minutes,
                })
                .collect()
        };
        seasons.push(Season {
            number: 0,
            name: Some("Specials".into()),
            episodes,
        });
    }
    seasons.sort_by_key(|season| season.number);
    seasons
}

fn normalize(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

fn matches_query(query: &str, title: &str, original: Option<&str>, aliases: &[String]) -> bool {
    let q = normalize(query);
    if q.is_empty() {
        return false;
    }
    let mut haystacks = vec![normalize(title)];
    if let Some(original) = original {
        haystacks.push(normalize(original));
    }
    for alias in aliases {
        haystacks.push(normalize(alias));
    }
    haystacks
        .iter()
        .any(|candidate| !candidate.is_empty() && (candidate.contains(&q) || q.contains(candidate)))
}

fn date_for_year(year: Option<u16>) -> Option<String> {
    year.map(|year| format!("{year}-01-01"))
}

fn movie_search_item(movie: &MovieCfg) -> Value {
    json!({
        "id": movie.id,
        "title": movie.title,
        "original_title": movie.original_title,
        "release_date": date_for_year(movie.year),
        "overview": movie.overview,
        "poster_path": format!("/movie_{}.jpg", movie.id),
        "vote_average": movie.rating,
        "vote_count": 100,
        "popularity": movie.popularity,
    })
}

fn show_search_item(show: &ShowCfg) -> Value {
    json!({
        "id": show.id,
        "name": show.title,
        "original_name": show.original_title,
        "first_air_date": date_for_year(show.year),
        "overview": show.overview,
        "poster_path": format!("/show_{}.jpg", show.id),
        "vote_average": show.rating,
        "vote_count": 100,
        "popularity": show.popularity,
    })
}

fn aliases_json(aliases: &[String]) -> Value {
    json!({
        "titles": aliases.iter().map(|title| json!({"iso_3166_1": "US", "title": title})).collect::<Vec<_>>(),
        "results": aliases.iter().map(|title| json!({"iso_3166_1": "US", "title": title})).collect::<Vec<_>>(),
    })
}

fn movie_details(movie: &MovieCfg) -> Value {
    json!({
        "id": movie.id,
        "title": movie.title,
        "original_title": movie.original_title,
        "release_date": date_for_year(movie.year),
        "overview": movie.overview,
        "runtime": movie.runtime_minutes,
        "vote_average": movie.rating,
        "vote_count": 100,
        "popularity": movie.popularity,
        "poster_path": format!("/movie_{}.jpg", movie.id),
        "genres": [{"name": "Drama"}],
        "external_ids": {"imdb_id": movie.imdb_id},
        "credits": {"cast": [], "crew": []},
        "images": {"posters": [], "backdrops": [], "logos": []},
        "translations": {"translations": []},
        "alternative_titles": aliases_json(&movie.aliases)
    })
}

fn show_details(show: &ShowCfg) -> Value {
    let seasons = show_seasons(show);
    let first_air = date_for_year(show.year);
    let last_air = show.year.map(|year| format!("{}-12-31", year + 1));
    json!({
        "id": show.id,
        "name": show.title,
        "original_name": show.original_title,
        "first_air_date": first_air,
        "last_air_date": last_air,
        "overview": show.overview,
        "vote_average": show.rating,
        "vote_count": 100,
        "popularity": show.popularity,
        "poster_path": format!("/show_{}.jpg", show.id),
        "genres": [{"name": "Drama"}],
        "seasons": seasons.iter().map(|season| json!({
            "id": show.id * 100 + season.number as u64,
            "season_number": season.number,
            "name": season.name,
            "overview": format!("Season {} overview", season.number),
            "episode_count": season.episodes.len(),
            "air_date": season.episodes.first().and_then(|ep| ep.air_date.clone()),
            "poster_path": format!("/season_{}_{}.jpg", show.id, season.number),
        })).collect::<Vec<_>>(),
        "created_by": [],
        "aggregate_credits": {"cast": [], "crew": []},
        "external_ids": {"imdb_id": show.imdb_id},
        "images": {"posters": [], "backdrops": [], "logos": []},
        "translations": {"translations": []},
        "alternative_titles": aliases_json(&show.aliases)
    })
}

fn season_details(show: &ShowCfg, season_number: u32) -> Option<Value> {
    let seasons = show_seasons(show);
    let season = seasons
        .iter()
        .find(|season| season.number == season_number)?;
    Some(json!({
        "id": show.id * 100 + season_number as u64,
        "season_number": season_number,
        "name": season.name,
        "overview": format!("Season {season_number} overview"),
        "poster_path": null,
        "air_date": season.episodes.first().and_then(|ep| ep.air_date.clone()),
        "episodes": season.episodes.iter().map(|episode| json!({
            "id": show.id * 1000 + season_number as u64 * 100 + episode.number as u64,
            "episode_number": episode.number,
            "season_number": season_number,
            "name": episode.title.clone().unwrap_or_else(|| format!("Episode {}", episode.number)),
            "overview": episode.overview,
            "runtime": episode.runtime,
            "vote_average": 7.0,
            "vote_count": 10,
            "air_date": episode.air_date,
            "crew": [],
            "guest_stars": [],
        })).collect::<Vec<_>>(),
        "images": {"stills": []}
    }))
}

fn handle(catalog: &Catalog, request: &Request) -> Response {
    let path = request.path();
    let query = request.query_pairs();
    if path == "/3/search/movie" {
        let q = query.get("query").cloned().unwrap_or_default();
        let year = query
            .get("year")
            .and_then(|value| value.parse::<u16>().ok());
        let results: Vec<Value> = catalog
            .movies
            .iter()
            .filter(|movie| {
                matches_query(
                    &q,
                    &movie.title,
                    movie.original_title.as_deref(),
                    &movie.aliases,
                ) && (year.is_none() || movie.year == year)
            })
            .map(movie_search_item)
            .collect();
        return Response::json(200, json!({"results": results}));
    }
    if path == "/3/search/tv" {
        let q = query.get("query").cloned().unwrap_or_default();
        let year = query
            .get("first_air_date_year")
            .and_then(|value| value.parse::<u16>().ok());
        let results: Vec<Value> = catalog
            .shows
            .iter()
            .filter(|show| {
                matches_query(
                    &q,
                    &show.title,
                    show.original_title.as_deref(),
                    &show.aliases,
                ) && (year.is_none() || show.year == year)
            })
            .map(show_search_item)
            .collect();
        return Response::json(200, json!({"results": results}));
    }
    if path == "/3/search/multi" {
        let q = query.get("query").cloned().unwrap_or_default();
        let mut results: Vec<Value> = catalog
            .movies
            .iter()
            .filter(|movie| {
                matches_query(
                    &q,
                    &movie.title,
                    movie.original_title.as_deref(),
                    &movie.aliases,
                )
            })
            .map(movie_search_item)
            .collect();
        for show in &catalog.shows {
            if matches_query(
                &q,
                &show.title,
                show.original_title.as_deref(),
                &show.aliases,
            ) {
                let mut item = show_search_item(show);
                if let Some(object) = item.as_object_mut() {
                    object.insert("media_type".into(), json!("tv"));
                }
                results.push(item);
            }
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
        let id: u64 = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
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
        return Response::json(200, show_details(show));
    }
    if let Some(rest) = path.strip_prefix("/3/find/") {
        let source = query.get("external_source").cloned().unwrap_or_default();
        let movie_results: Vec<Value> = if source == "imdb_id" {
            catalog
                .movies
                .iter()
                .filter(|movie| movie.imdb_id.as_deref() == Some(rest))
                .map(movie_details)
                .collect()
        } else {
            Vec::new()
        };
        let tv_results: Vec<Value> = if source == "imdb_id" {
            catalog
                .shows
                .iter()
                .filter(|show| show.imdb_id.as_deref() == Some(rest))
                .map(show_details)
                .collect()
        } else {
            Vec::new()
        };
        return Response::json(
            200,
            json!({"movie_results": movie_results, "tv_results": tv_results}),
        );
    }
    Response::json(404, json!({"status_message": "unknown route"}))
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut catalog_path: Option<String> = None;
    let mut port: Option<u16> = None;
    let mut delay_ms: u64 = 0;
    let mut log_path: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--catalog" => catalog_path = args.next(),
            "--port" => port = args.next().and_then(|value| value.parse().ok()),
            "--delay-ms" => {
                delay_ms = args
                    .next()
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0)
            }
            "--log" => log_path = args.next(),
            other => {
                eprintln!("unexpected argument: {other}");
                std::process::exit(2);
            }
        }
    }
    let Some(catalog_path) = catalog_path else {
        eprintln!("usage: fake_tmdb --catalog <json> --port <port> [--delay-ms N] [--log <file>]");
        std::process::exit(2);
    };
    let Some(port) = port else {
        eprintln!("--port is required");
        std::process::exit(2);
    };
    let raw = match std::fs::read_to_string(&catalog_path) {
        Ok(raw) => raw,
        Err(error) => {
            eprintln!("failed to read catalog: {error}");
            std::process::exit(1);
        }
    };
    let catalog = match parse_catalog(&raw) {
        Ok(catalog) => catalog,
        Err(error) => {
            eprintln!("invalid catalog JSON: {error}");
            std::process::exit(1);
        }
    };
    let log_file = match log_path {
        Some(path) => match OpenOptions::new().create(true).append(true).open(&path) {
            Ok(file) => Some(Arc::new(Mutex::new(file))),
            Err(error) => {
                eprintln!("failed to open log: {error}");
                std::process::exit(1);
            }
        },
        None => None,
    };
    let delay = Duration::from_millis(delay_ms);
    let server = start_server_on(port, move |request: Request| {
        let response = handle(&catalog, &request);
        if let Some(file) = &log_file {
            if let Ok(mut file) = file.lock() {
                let _ = writeln!(
                    file,
                    "{} {} -> {}",
                    request.method, request.target, response.status
                );
            }
        }
        if delay.is_zero() {
            response
        } else {
            response.delay(delay)
        }
    })
    .await;
    println!("fake TMDB listening on {}", server.base_url);
    std::future::pending::<()>().await;
}
