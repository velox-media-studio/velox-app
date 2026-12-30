mod support;

use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{start_server, Response};
use velox_metadata::tmdb::TmdbConfig;
use velox_metadata::{
    MatchDataSource, MatchDecision, MatchKind, MatchQuery, TmdbClient, TmdbError,
};
use velox_model::library::ImageKind;

const V3_KEY: &str = "0123456789abcdef0123456789abcdef";

fn config(base: &str) -> TmdbConfig {
    TmdbConfig {
        api_base: format!("{base}/3"),
        image_base: format!("{base}/img"),
        credential: V3_KEY.to_string(),
        language: "zh-CN".into(),
        fallback_languages: vec!["en-US".into()],
        region: None,
    }
}

fn client(base: &str) -> TmdbClient {
    TmdbClient::new(config(base))
        .unwrap()
        .with_retry_base(Duration::from_millis(2))
}

#[test]
fn missing_credential_and_redacted_debug() {
    let mut cfg = TmdbConfig::default();
    assert!(matches!(
        TmdbClient::new(cfg.clone()),
        Err(TmdbError::MissingCredential)
    ));
    cfg.credential = "Bearer ".into();
    assert!(matches!(
        TmdbClient::new(cfg.clone()),
        Err(TmdbError::MissingCredential)
    ));
    cfg.credential = "super-secret-credential-value-1234567890".into();
    let client = TmdbClient::new(cfg.clone()).unwrap();
    let cfg_debug = format!("{cfg:?}");
    let client_debug = format!("{client:?}");
    assert!(!cfg_debug.contains("super-secret"));
    assert!(!client_debug.contains("super-secret"));
    assert!(cfg_debug.contains("<redacted>"));
    assert!(client_debug.contains("<redacted>"));
    assert_eq!(cfg.language, "zh-CN");
    assert_eq!(cfg.fallback_languages, vec!["en-US"]);
    assert_eq!(
        TmdbConfig::default().api_base,
        "https://api.themoviedb.org/3"
    );
    assert_eq!(
        TmdbConfig::default().image_base,
        "https://image.tmdb.org/t/p"
    );
    assert!(velox_metadata::TMDB_ATTRIBUTION.contains("not endorsed or certified by TMDB"));
    cfg.image_base = "https://img.example/t/p".into();
    assert_eq!(
        cfg.image_url(ImageKind::Poster, "/a.jpg"),
        "https://img.example/t/p/w500/a.jpg"
    );
    assert_eq!(
        cfg.image_url(ImageKind::Backdrop, "/b.jpg"),
        "https://img.example/t/p/w1280/b.jpg"
    );
    assert_eq!(
        cfg.image_url(ImageKind::Still, "/c.jpg"),
        "https://img.example/t/p/w300/c.jpg"
    );
    assert_eq!(
        cfg.image_url(ImageKind::Logo, "/d.png"),
        "https://img.example/t/p/w500/d.png"
    );
    assert_eq!(
        cfg.image_url(ImageKind::Avatar, "/e.jpg"),
        "https://img.example/t/p/w185/e.jpg"
    );
}

#[tokio::test]
async fn api_key_request_uses_configured_bases_and_no_secret_in_errors() {
    let server = start_server(|request| {
        if request.path() == "/3/search/movie" {
            Response::json(200, json!({"results": []}))
        } else if request.path() == "/3/search/tv" {
            Response::json(401, json!({"status_message": "bad key"}))
        } else {
            Response::json(404, json!({}))
        }
    })
    .await;
    let mut cfg = config(&server.base_url);
    cfg.region = Some("HK".into());
    let client = TmdbClient::new(cfg)
        .unwrap()
        .with_retry_base(Duration::from_millis(2));
    let results = client
        .search_movie("Dream Ledger Query", Some(2010))
        .await
        .unwrap();
    assert!(results.is_empty());
    {
        let requests = server.requests.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(request.path(), "/3/search/movie");
        let query = request.query_pairs();
        assert_eq!(query.get("api_key").map(String::as_str), Some(V3_KEY));
        assert_eq!(
            query.get("query").map(String::as_str),
            Some("Dream Ledger Query")
        );
        assert_eq!(query.get("year").map(String::as_str), Some("2010"));
        assert_eq!(query.get("language").map(String::as_str), Some("zh-CN"));
        assert_eq!(query.get("region").map(String::as_str), Some("HK"));
        assert!(!request.headers.contains_key("authorization"));
        let ua = request.headers.get("user-agent").unwrap();
        assert_eq!(ua, concat!("Velox/", env!("CARGO_PKG_VERSION")));
    }
    let error = client.search_tv("Any Show", None).await.unwrap_err();
    assert_eq!(error, TmdbError::Unauthorized);
    let error_text = format!("{error:?} {error}");
    assert!(!error_text.contains(V3_KEY));
    assert!(!format!("{client:?}").contains(V3_KEY));
    assert!(!format!("{:?}", client.config()).contains(V3_KEY));
}

#[tokio::test]
async fn bearer_token_uses_authorization_header() {
    let server = start_server(|_| Response::json(200, json!({"results": []}))).await;
    let mut cfg = config(&server.base_url);
    cfg.credential = "Bearer v4-test-token".into();
    let client = TmdbClient::new(cfg).unwrap();
    assert!(!format!("{client:?}").contains("v4-test-token"));
    client.search_tv("Show", None).await.unwrap();
    {
        let requests = server.requests.lock().unwrap();
        let request = requests.last().unwrap();
        assert_eq!(
            request.headers.get("authorization").map(String::as_str),
            Some("Bearer v4-test-token")
        );
        assert!(!request.query_pairs().contains_key("api_key"));
    }

    let mut cfg = config(&server.base_url);
    cfg.credential = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.payload.signature".into();
    let client = TmdbClient::new(cfg).unwrap();
    client.search_movie("Movie", None).await.unwrap();
    {
        let requests = server.requests.lock().unwrap();
        let request = requests.last().unwrap();
        assert!(request
            .headers
            .get("authorization")
            .unwrap()
            .starts_with("Bearer eyJ"));
        assert!(!request.query_pairs().contains_key("api_key"));
    }
}

#[tokio::test]
async fn search_multi_and_find_parse_results() {
    let server = start_server(|request| match request.path() {
        "/3/search/movie" => Response::json(
            200,
            json!({"results": [{
                "id": 10, "title": "Movie One", "original_title": "Original One",
                "release_date": "2010-07-16", "overview": "Short overview.",
                "poster_path": "/p.jpg", "backdrop_path": "/b.jpg",
                "vote_average": 7.8, "popularity": 12.5
            }]}),
        ),
        "/3/search/tv" => Response::json(
            200,
            json!({"results": [{
                "id": 20, "name": "Show One", "original_name": "Original Show",
                "first_air_date": "2015-01-02", "overview": "Show overview.",
                "poster_path": "/sp.jpg", "vote_average": 8.1, "popularity": 20.0
            }]}),
        ),
        "/3/search/multi" => Response::json(
            200,
            json!({"results": [
                {"id": 10, "media_type": "movie", "title": "Movie One", "release_date": "2010-01-01"},
                {"id": 20, "media_type": "tv", "name": "Show One", "first_air_date": "2015-01-02"},
                {"id": 30, "media_type": "person", "name": "Person One"}
            ]}),
        ),
        "/3/find/tt1234567" => Response::json(
            200,
            json!({
                "movie_results": [{"id": 11, "title": "Found Movie", "release_date": "2001-01-01"}],
                "tv_results": [{"id": 21, "name": "Found Show", "first_air_date": "2002-02-02"}]
            }),
        ),
        "/3/find/9000" => Response::json(
            200,
            json!({"movie_results": [], "tv_results": [{"id": 22, "name": "TVDB Show"}]}),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);

    let movies = client.search_movie("Movie One", Some(2010)).await.unwrap();
    assert_eq!(movies.len(), 1);
    assert_eq!(movies[0].kind, MatchKind::Movie);
    assert_eq!(movies[0].title, "Movie One");
    assert_eq!(movies[0].original_title.as_deref(), Some("Original One"));
    assert_eq!(movies[0].year, Some(2010));
    assert_eq!(movies[0].popularity, Some(12.5));

    let shows = client.search_tv("Show One", None).await.unwrap();
    assert_eq!(shows[0].kind, MatchKind::Show);
    assert_eq!(shows[0].title, "Show One");
    assert_eq!(shows[0].original_title.as_deref(), Some("Original Show"));
    assert_eq!(shows[0].year, Some(2015));

    let multi = client.search_multi("Query").await.unwrap();
    assert_eq!(multi.len(), 2);
    assert_eq!(multi[0].kind, MatchKind::Movie);
    assert_eq!(multi[1].kind, MatchKind::Show);

    let found = client.find_by_imdb("tt1234567").await.unwrap();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].kind, MatchKind::Movie);
    assert_eq!(found[1].kind, MatchKind::Show);
    let found_tvdb = client.find_by_tvdb(9000).await.unwrap();
    assert_eq!(found_tvdb[0].id, 22);
    {
        let requests = server.requests.lock().unwrap();
        let find = requests
            .iter()
            .find(|request| request.path() == "/3/find/tt1234567")
            .unwrap();
        assert_eq!(
            find.query_pairs()
                .get("external_source")
                .map(String::as_str),
            Some("imdb_id")
        );
        let tvdb = requests
            .iter()
            .find(|request| request.path() == "/3/find/9000")
            .unwrap();
        assert_eq!(
            tvdb.query_pairs()
                .get("external_source")
                .map(String::as_str),
            Some("tvdb_id")
        );
    }
}

fn movie_fixture() -> serde_json::Value {
    let mut cast = Vec::new();
    for index in (0..22).rev() {
        cast.push(json!({
            "id": 100 + index,
            "name": format!("Actor {index}"),
            "character": format!("Role {index}"),
            "order": index
        }));
    }
    json!({
        "id": 9999998,
        "title": "Foreign Original",
        "original_title": "Foreign Original",
        "overview": "",
        "release_date": "2020-05-01",
        "runtime": 121,
        "vote_average": 8.2,
        "poster_path": "/fallback.jpg",
        "backdrop_path": "/fallback-bg.jpg",
        "imdb_id": "tt0000000",
        "genres": [{"id": 1, "name": "Sci-Fi"}, {"id": 2, "name": "Drama"}, {"id": 3, "name": "Sci-Fi"}],
        "translations": {"translations": [
            {"iso_639_1": "zh", "iso_3166_1": "CN", "data": {"title": "中文片名", "overview": ""}},
            {"iso_639_1": "en", "iso_3166_1": "US", "data": {"title": "English Title", "overview": "English overview"}}
        ]},
        "alternative_titles": {"titles": [{"iso_3166_1": "TW", "title": "中文片名"}]},
        "external_ids": {"imdb_id": "tt0000000"},
        "credits": {
            "cast": cast,
            "crew": [
                {"id": 1001, "name": "Director One", "department": "Directing", "job": "Director"},
                {"id": 1001, "name": "Director One", "department": "Writing", "job": "Writer"},
                {"id": 1002, "name": "Writer Two", "department": "Writing", "job": "Screenplay"},
                {"id": 1003, "name": "Producer Three", "department": "Production", "job": "Producer"},
                {"id": 1001, "name": "Director One", "department": "Directing", "job": "Director"}
            ]
        },
        "images": {
            "posters": [
                {"file_path": "/zh1.jpg", "iso_639_1": "zh", "vote_average": 5.0, "vote_count": 5},
                {"file_path": "/zh2.jpg", "iso_639_1": "zh", "vote_average": 7.0, "vote_count": 3},
                {"file_path": "/zh3.jpg", "iso_639_1": "zh", "vote_average": 6.0, "vote_count": 2},
                {"file_path": "/zh4.jpg", "iso_639_1": "zh", "vote_average": 1.0, "vote_count": 1},
                {"file_path": "/none.jpg", "iso_639_1": null, "vote_average": 9.0, "vote_count": 9},
                {"file_path": "/en1.jpg", "iso_639_1": "en", "vote_average": 9.0, "vote_count": 9}
            ],
            "backdrops": [
                {"file_path": "/enbg.jpg", "iso_639_1": "en", "vote_average": 9.0},
                {"file_path": "/nonebg1.jpg", "iso_639_1": null, "vote_average": 5.0},
                {"file_path": "/zhbg.jpg", "iso_639_1": "zh", "vote_average": 9.0},
                {"file_path": "/nonebg2.jpg", "iso_639_1": null, "vote_average": 8.0}
            ],
            "logos": [
                {"file_path": "/enlogo.png", "iso_639_1": "en", "vote_average": 9.0},
                {"file_path": "/zhlogo.svg", "iso_639_1": "zh", "vote_average": 10.0},
                {"file_path": "/zhlogo.png", "iso_639_1": "zh", "vote_average": 5.0},
                {"file_path": "/none.svg", "iso_639_1": null, "vote_average": 9.0},
                {"file_path": "/zhtwo.png", "iso_639_1": "zh", "vote_average": 6.0}
            ]
        }
    })
}

#[tokio::test]
async fn movie_details_conversion_and_image_priorities() {
    let server = start_server(|request| {
        if request.path() == "/3/movie/9999998" {
            Response::json(200, movie_fixture())
        } else if request.path() == "/3/movie/551" {
            Response::json(
                200,
                json!({
                    "id": 551,
                    "title": "Fallback Only",
                    "original_title": "Fallback Only",
                    "overview": "Overview.",
                    "poster_path": "/p.jpg",
                    "backdrop_path": "/b.jpg"
                }),
            )
        } else {
            Response::json(404, json!({}))
        }
    })
    .await;
    let client = client(&server.base_url);
    let scrape = client.scrape_movie(9999998).await.unwrap();
    assert_eq!(scrape.title, "中文片名");
    assert_eq!(scrape.original_title.as_deref(), Some("Foreign Original"));
    assert_eq!(scrape.overview.as_deref(), Some("English overview"));
    assert_eq!(scrape.year, Some(2020));
    assert_eq!(scrape.runtime_ms, Some(121 * 60_000));
    assert_eq!(scrape.rating, Some(8.2));
    assert_eq!(scrape.genres, vec!["Sci-Fi", "Drama"]);
    assert_eq!(scrape.tmdb_id, Some(9999998));
    assert_eq!(scrape.imdb_id.as_deref(), Some("tt0000000"));
    let cast: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.role == "cast")
        .collect();
    assert_eq!(cast.len(), 20);
    assert_eq!(cast[0].name, "Actor 0");
    assert_eq!(cast[19].name, "Actor 19");
    assert_eq!(cast[0].character.as_deref(), Some("Role 0"));
    assert_eq!(cast[0].order, 0);
    let crew: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.role == "crew")
        .collect();
    assert_eq!(crew.len(), 2);
    assert!(crew.iter().all(|person| person.name != "Producer Three"));
    let directors: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.tmdb_id == Some(1001))
        .collect();
    assert_eq!(directors.len(), 1);
    assert_eq!(directors[0].department.as_deref(), Some("Directing"));
    assert!(scrape.people.iter().any(
        |person| person.name == "Writer Two" && person.department.as_deref() == Some("Writing")
    ));

    let posters: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Poster)
        .collect();
    assert_eq!(posters.len(), 3);
    assert!(posters[0]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/zh2.jpg"));
    assert!(posters[1]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/zh3.jpg"));
    assert!(posters[2]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/zh1.jpg"));
    let backdrops: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Backdrop)
        .collect();
    assert_eq!(backdrops.len(), 3);
    assert!(backdrops[0]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w1280/nonebg2.jpg"));
    let logos: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Logo)
        .collect();
    assert_eq!(logos.len(), 3);
    assert!(logos[0]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/zhlogo.png"));
    assert!(
        logos[1]
            .remote_url
            .as_deref()
            .unwrap()
            .ends_with("/img/w500/zhlogo.png")
            || logos[1]
                .remote_url
                .as_deref()
                .unwrap()
                .ends_with("/img/w500/zhtwo.png")
    );
    assert!(logos.iter().any(|logo| logo
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/zhtwo.png")));
    assert!(logos.iter().any(|logo| logo
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/enlogo.png")));
    assert!(!scrape.images.iter().any(|image| image
        .remote_url
        .as_deref()
        .unwrap_or("")
        .ends_with(".svg")));

    {
        let requests = server.requests.lock().unwrap();
        let request = requests
            .iter()
            .find(|request| request.path() == "/3/movie/9999998")
            .unwrap();
        let query = request.query_pairs();
        let append = query.get("append_to_response").unwrap();
        for part in ["credits", "images", "external_ids", "translations"] {
            assert!(append.contains(part), "append missing {part}: {append}");
        }
        assert_eq!(
            query.get("include_image_language").map(String::as_str),
            Some("zh,en,null")
        );
        assert_eq!(query.get("language").map(String::as_str), Some("zh-CN"));
    }

    let fallback = client.scrape_movie(551).await.unwrap();
    assert!(fallback
        .images
        .iter()
        .any(|image| image.kind == ImageKind::Poster
            && image
                .remote_url
                .as_deref()
                .unwrap()
                .ends_with("/img/w500/p.jpg")));
    assert!(fallback
        .images
        .iter()
        .any(|image| image.kind == ImageKind::Backdrop
            && image
                .remote_url
                .as_deref()
                .unwrap()
                .ends_with("/img/w1280/b.jpg")));
    assert!(fallback.tmdb_id.is_some());
}

#[tokio::test]
async fn tv_details_uses_aggregate_credits_and_does_not_fetch_seasons() {
    let cast: Vec<_> = (0..24)
        .map(|index| {
            json!({
                "id": 2000 + index,
                "name": format!("Show Actor {index}"),
                "order": index,
                "roles": [{"character": format!("Show Role {index}")}]
            })
        })
        .collect();
    let server = start_server(move |request| match request.path() {
        "/3/tv/9999999" => Response::json(
            200,
            json!({
                "id": 9999999,
                "name": "Foreign Show",
                "original_name": "Foreign Show",
                "overview": "",
                "first_air_date": "2011-04-17",
                "vote_average": 9.1,
                "poster_path": "/show.jpg",
                "genres": [{"name": "Fantasy"}],
                "translations": {"translations": [
                    {"iso_639_1": "zh", "iso_3166_1": "CN", "data": {"name": "中文剧名", "title": "中文剧名", "overview": ""}},
                    {"iso_639_1": "en", "iso_3166_1": "US", "data": {"name": "English Show", "title": "English Show", "overview": "English synopsis"}}
                ]},
                "alternative_titles": {"results": []},
                "external_ids": {"imdb_id": "tt0000001"},
                "aggregate_credits": {
                    "cast": cast,
                    "crew": [
                        {"id": 3001, "name": "Show Director", "department": "Directing", "jobs": [{"job": "Director"}]},
                        {"id": 3002, "name": "Show Writer", "department": "Writing", "jobs": [{"job": "Writer"}]},
                        {"id": 3003, "name": "Show Producer", "department": "Production", "jobs": [{"job": "Producer"}]}
                    ]
                },
                "seasons": [
                    {"id": 1, "season_number": 1, "name": "Season 1", "episode_count": 10, "poster_path": "/s1.jpg"},
                    {"id": 2, "season_number": 2, "name": "Season 2", "episode_count": 10, "poster_path": "/s2.jpg"}
                ],
                "images": {"posters": [{"file_path": "/showzh.jpg", "iso_639_1": "zh", "vote_average": 8.0}]}
            }),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    let scrape = client.scrape_show(9999999).await.unwrap();
    assert_eq!(scrape.title, "中文剧名");
    assert_eq!(scrape.original_title.as_deref(), Some("Foreign Show"));
    assert_eq!(scrape.overview.as_deref(), Some("English synopsis"));
    assert_eq!(scrape.year, Some(2011));
    assert_eq!(scrape.rating, Some(9.1));
    assert_eq!(scrape.genres, vec!["Fantasy"]);
    assert_eq!(scrape.tmdb_id, Some(9999999));
    assert_eq!(scrape.imdb_id.as_deref(), Some("tt0000001"));
    let cast: Vec<_> = scrape
        .people
        .iter()
        .filter(|person| person.role == "cast")
        .collect();
    assert_eq!(cast.len(), 20);
    assert_eq!(cast[0].name, "Show Actor 0");
    assert_eq!(cast[0].character.as_deref(), Some("Show Role 0"));
    assert!(scrape
        .people
        .iter()
        .any(|person| person.name == "Show Director"
            && person.department.as_deref() == Some("Directing")));
    assert!(scrape
        .people
        .iter()
        .any(|person| person.name == "Show Writer"
            && person.department.as_deref() == Some("Writing")));
    assert!(!scrape
        .people
        .iter()
        .any(|person| person.name == "Show Producer"));
    assert!(scrape.images.iter().any(|image| image
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/showzh.jpg")));

    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let query = requests[0].query_pairs();
    let append = query.get("append_to_response").unwrap();
    assert!(append.contains("aggregate_credits"));
    assert_eq!(
        query.get("include_image_language").map(String::as_str),
        Some("zh,en,null")
    );
}

#[tokio::test]
async fn season_and_episode_scrape() {
    let server = start_server(|request| {
        if request.path() == "/3/tv/9999999/season/2" {
            Response::json(
                200,
                json!({
                    "id": 222,
                    "season_number": 2,
                    "name": "Season Two",
                    "overview": "Season overview.",
                    "poster_path": "/season.jpg",
                    "images": {"posters": [
                        {"file_path": "/s2zh.jpg", "iso_639_1": "zh", "vote_average": 9.0},
                        {"file_path": "/s2en.jpg", "iso_639_1": "en", "vote_average": 5.0}
                    ]},
                    "episodes": [
                        {
                            "id": 9001, "episode_number": 1, "season_number": 2,
                            "name": "Episode One", "overview": "First episode.",
                            "runtime": 55, "vote_average": 8.5, "still_path": "/still1.jpg",
                            "guest_stars": [{"id": 4001, "name": "Guest Star", "character": "Guest Role"}],
                            "crew": [
                                {"id": 4002, "name": "Episode Director", "department": "Directing", "job": "Director"},
                                {"id": 4003, "name": "Episode Writer", "department": "Writing", "job": "Writer"}
                            ]
                        },
                        {
                            "id": 9002, "episode_number": 2, "season_number": 2,
                            "name": "Episode Two", "overview": "", "runtime": 60,
                            "vote_average": 8.0, "still_path": null
                        }
                    ]
                }),
            )
        } else {
            Response::json(404, json!({}))
        }
    })
    .await;
    let client = client(&server.base_url);
    let bundle = client.scrape_season(9999999, 2).await.unwrap();
    assert_eq!(bundle.season.season_number, 2);
    assert_eq!(bundle.season.title.as_deref(), Some("Season Two"));
    assert_eq!(bundle.season.overview.as_deref(), Some("Season overview."));
    assert_eq!(bundle.season.images.len(), 2);
    assert!(bundle.season.images[0]
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/img/w500/s2zh.jpg"));
    assert_eq!(bundle.episodes.len(), 2);
    assert_eq!(bundle.episodes[0].episode_number, 1);
    assert_eq!(bundle.episodes[0].title, "Episode One");
    assert_eq!(bundle.episodes[0].runtime_ms, Some(55 * 60_000));
    assert_eq!(bundle.episodes[0].rating, Some(8.5));
    assert_eq!(bundle.episodes[0].tmdb_id, Some(9001));
    assert_eq!(bundle.episodes[0].people.len(), 3);
    assert_eq!(
        bundle.episodes[0].images[0].remote_url.as_deref(),
        Some(format!("{}/img/w300/still1.jpg", server.base_url).as_str())
    );
    assert!(bundle.episodes[1].images.is_empty());
    let episode = client.scrape_episode(9999999, 2, 2).await.unwrap();
    assert_eq!(episode.episode_number, 2);
    assert_eq!(episode.title, "Episode Two");
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    let season_request = requests
        .iter()
        .find(|request| request.path() == "/3/tv/9999999/season/2")
        .unwrap();
    let query = season_request.query_pairs();
    assert_eq!(
        query.get("append_to_response").map(String::as_str),
        Some("images")
    );
}

#[tokio::test]
async fn error_mapping_retries_rate_limits_and_offline() {
    let always_500 = Arc::new(AtomicUsize::new(0));
    let counter = always_500.clone();
    let server = start_server(move |request| match request.path() {
        "/3/search/movie" => {
            let query = request.query_pairs();
            let q = query.get("query").map(String::as_str).unwrap_or("");
            match q {
                "always500" => {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Response::json(500, json!({}))
                }
                "once500" => {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        Response::json(500, json!({}))
                    } else {
                        Response::json(200, json!({"results": []}))
                    }
                }
                "once429" => {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        Response::json(429, json!({})).header("Retry-After", "0")
                    } else {
                        Response::json(200, json!({"results": []}))
                    }
                }
                "once429date" => {
                    if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                        Response::json(429, json!({}))
                            .header("Retry-After", "Wed, 21 Oct 2015 07:28:00 GMT")
                    } else {
                        Response::json(200, json!({"results": []}))
                    }
                }
                "always429" => {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Response::json(429, json!({})).header("Retry-After", "0")
                }
                "badjson" => Response::text(200, "not json"),
                "bad400" => Response::json(400, json!({})),
                "notfound" => Response::json(404, json!({})),
                _ => Response::json(200, json!({"results": []})),
            }
        }
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);

    assert_eq!(
        client.search_movie("always500", None).await.unwrap_err(),
        TmdbError::Server
    );
    assert_eq!(always_500.load(Ordering::SeqCst), 4);
    always_500.store(0, Ordering::SeqCst);
    client.search_movie("once500", None).await.unwrap();
    assert_eq!(always_500.load(Ordering::SeqCst), 2);
    always_500.store(0, Ordering::SeqCst);
    client.search_movie("once429", None).await.unwrap();
    assert_eq!(always_500.load(Ordering::SeqCst), 2);
    always_500.store(0, Ordering::SeqCst);
    let started = Instant::now();
    client.search_movie("once429date", None).await.unwrap();
    assert!(started.elapsed() < Duration::from_millis(500));
    assert_eq!(always_500.load(Ordering::SeqCst), 2);
    always_500.store(0, Ordering::SeqCst);
    assert_eq!(
        client.search_movie("always429", None).await.unwrap_err(),
        TmdbError::RateLimited
    );
    assert_eq!(always_500.load(Ordering::SeqCst), 4);
    assert_eq!(
        client.search_movie("badjson", None).await.unwrap_err(),
        TmdbError::Decode
    );
    assert_eq!(
        client.search_movie("bad400", None).await.unwrap_err(),
        TmdbError::UnexpectedStatus(400)
    );
    assert_eq!(
        client.search_movie("notfound", None).await.unwrap_err(),
        TmdbError::NotFound
    );

    // A closed local port maps to Offline rather than NotFound.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let offline_cfg = TmdbConfig {
        api_base: format!("http://{addr}/3"),
        image_base: format!("http://{addr}/img"),
        credential: V3_KEY.into(),
        language: "zh-CN".into(),
        fallback_languages: vec!["en-US".into()],
        region: None,
    };
    let offline_client = TmdbClient::new(offline_cfg)
        .unwrap()
        .with_retry_base(Duration::from_millis(1));
    assert_eq!(
        offline_client
            .search_movie("anything", None)
            .await
            .unwrap_err(),
        TmdbError::Offline
    );
}

#[tokio::test]
async fn concurrent_requests_are_capped_at_six_and_cancellation_works() {
    let server = start_server(|request| {
        if request.path() == "/3/search/movie" {
            Response::json(200, json!({"results": []})).delay(Duration::from_millis(40))
        } else {
            Response::json(404, json!({}))
        }
    })
    .await;
    let main_client = client(&server.base_url);
    let mut handles = Vec::new();
    for index in 0..12 {
        let client = main_client.clone();
        handles.push(tokio::spawn(async move {
            client
                .search_movie(&format!("query {index}"), None)
                .await
                .unwrap()
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
    let max_active = server.active_max.load(Ordering::SeqCst);
    assert!(max_active <= 6, "max active was {max_active}");
    assert!(max_active >= 2, "requests did not run concurrently");

    let slow = start_server(|_| {
        Response::json(200, json!({"results": []})).delay(Duration::from_millis(500))
    })
    .await;
    let slow_client = client(&slow.base_url);
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_millis(60),
        slow_client.search_movie("slow", None),
    )
    .await;
    assert!(result.is_err());
    assert!(started.elapsed() < Duration::from_millis(400));
}

#[tokio::test]
async fn tmdb_client_matches_using_fake_server() {
    let server = start_server(|request| match request.path() {
        "/3/search/movie" => Response::json(
            200,
            json!({"results": [{
                "id": 777,
                "title": "Match Me",
                "original_title": "Match Me",
                "release_date": "2019-03-01",
                "overview": "Overview",
                "popularity": 10.0
            }]}),
        ),
        "/3/movie/777" => Response::json(
            200,
            json!({
                "id": 777,
                "title": "Match Me",
                "original_title": "Match Me",
                "release_date": "2019-03-01",
                "runtime": 100,
                "translations": {"translations": []},
                "alternative_titles": {"titles": []}
            }),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    let decision = client
        .match_media(&MatchQuery {
            kind: MatchKind::Movie,
            titles: vec!["Match Me".into()],
            year: Some(2019),
            ids: Default::default(),
            seasons: vec![],
            season_max_episodes: Vec::new(),
            max_running_number: None,
            runtime_ms: Some(100 * 60_000),
        })
        .await
        .unwrap();
    match decision {
        MatchDecision::Accept(candidate) => assert_eq!(candidate.tmdb_id, 777),
        other => panic!("expected accept, got {other:?}"),
    }
}

#[tokio::test]
async fn director_who_acts_is_kept_and_dedupe_uses_id_within_category() {
    let fixture = json!({
        "id": 600,
        "title": "People Movie",
        "original_title": "People Movie",
        "overview": "Overview",
        "release_date": "2010-01-01",
        "credits": {
            "cast": [
                {"id": 5001, "name": "Shared Person", "character": "Lead", "order": 0},
                {"id": 5001, "name": "Shared Person", "character": "Lead", "order": 1},
                {"id": 5002, "name": "Same Name", "character": "One", "order": 2},
                {"id": 5003, "name": "Same Name", "character": "Two", "order": 3}
            ],
            "crew": [
                {"id": 5001, "name": "Shared Person", "department": "Directing", "job": "Director"},
                {"id": 5001, "name": "Shared Person", "department": "Directing", "job": "Director"},
                {"id": 5004, "name": "Shared Person", "department": "Writing", "job": "Writer"}
            ]
        }
    });
    let server = start_server(move |_| Response::json(200, fixture.clone())).await;
    let client = client(&server.base_url);
    let scrape = client.scrape_movie(600).await.unwrap();
    let cast: Vec<_> = scrape.people.iter().filter(|p| p.role == "cast").collect();
    let crew: Vec<_> = scrape.people.iter().filter(|p| p.role == "crew").collect();
    assert_eq!(cast.len(), 3);
    assert_eq!(crew.len(), 2);
    assert_eq!(
        scrape
            .people
            .iter()
            .filter(|p| p.tmdb_id == Some(5001))
            .count(),
        2
    );
    assert!(scrape
        .people
        .iter()
        .any(|p| p.tmdb_id == Some(5001) && p.role == "cast"));
    assert!(scrape.people.iter().any(|p| p.tmdb_id == Some(5001)
        && p.role == "crew"
        && p.department.as_deref() == Some("Directing")));
    assert_eq!(
        scrape
            .people
            .iter()
            .filter(|p| p.name == "Same Name")
            .count(),
        2
    );
}

#[tokio::test]
async fn show_staff_jobs_created_by_limits_and_sorting() {
    let mut directors = Vec::new();
    for i in 0..12 {
        directors.push(json!({
            "id": 7200 + i,
            "name": format!("Director {i}"),
            "department": "Directing",
            "jobs": [{"job": "Director", "episode_count": i + 1}]
        }));
    }
    let mut writers = Vec::new();
    for i in 0..11 {
        writers.push(json!({
            "id": 7300 + i,
            "name": format!("Writer {i}"),
            "department": "Writing",
            "jobs": [{"job": "Writer", "episode_count": i + 1}]
        }));
    }
    let mut crew = vec![
        json!({"id": 7100, "name": "Dept Only Producer", "department": "Directing", "jobs": [{"job": "Producer", "episode_count": 100}]}),
        json!({"id": 7101, "name": "Novel Writer", "department": "Writing", "jobs": [{"job": "Novel", "episode_count": 99}]}),
        json!({"id": 7400, "name": "Dept Misdirect", "department": "Directing", "jobs": [{"job": "Writer", "episode_count": 20}]}),
    ];
    directors.shuffle_order_for_test();
    crew.extend(directors);
    crew.extend(writers);
    let fixture = json!({
        "id": 700,
        "name": "Staff Show",
        "original_name": "Staff Show",
        "overview": "Overview",
        "first_air_date": "2010-01-01",
        "created_by": [
            {"id": 7001, "name": "Creator One"},
            {"id": 7002, "name": "Creator Two"}
        ],
        "aggregate_credits": {
            "cast": [{"id": 8001, "name": "Actor", "order": 0, "roles": [{"character": "Role"}]}],
            "crew": crew
        }
    });
    let server = start_server(move |_| Response::json(200, fixture.clone())).await;
    let client = client(&server.base_url);
    let scrape = client.scrape_show(700).await.unwrap();
    assert_eq!(scrape.people[0].name, "Creator One");
    assert_eq!(scrape.people[0].department.as_deref(), Some("Creator"));
    assert_eq!(scrape.people[1].name, "Creator Two");
    assert_eq!(scrape.people[1].department.as_deref(), Some("Creator"));
    assert!(!scrape
        .people
        .iter()
        .any(|p| p.name == "Dept Only Producer" || p.name == "Novel Writer"));
    let directing: Vec<_> = scrape
        .people
        .iter()
        .filter(|p| p.department.as_deref() == Some("Directing"))
        .collect();
    let writing: Vec<_> = scrape
        .people
        .iter()
        .filter(|p| p.department.as_deref() == Some("Writing"))
        .collect();
    assert_eq!(directing.len(), 10);
    assert_eq!(directing[0].name, "Director 11");
    assert_eq!(directing[9].name, "Director 2");
    assert_eq!(writing.len(), 10);
    assert_eq!(writing[0].name, "Dept Misdirect");
    assert_eq!(writing[1].name, "Writer 10");
    assert!(!scrape
        .people
        .iter()
        .any(|p| p.name == "Writer 0" || p.name == "Writer 1"));
}

trait ShuffleOrderForTest {
    fn shuffle_order_for_test(&mut self);
}

impl ShuffleOrderForTest for Vec<serde_json::Value> {
    fn shuffle_order_for_test(&mut self) {
        self.swap(0, 5);
        self.swap(2, 9);
    }
}

#[tokio::test]
async fn ratings_zero_and_no_votes_become_empty() {
    let server = start_server(|request| match request.path() {
        "/3/movie/810" => Response::json(
            200,
            json!({"id": 810, "title": "Zero", "original_title": "Zero", "overview": "O",
                   "release_date": "2020-01-01", "vote_average": 0.0, "vote_count": 100}),
        ),
        "/3/movie/811" => Response::json(
            200,
            json!({"id": 811, "title": "No Votes", "original_title": "No Votes", "overview": "O",
                   "release_date": "2020-01-01", "vote_average": 8.0, "vote_count": 0}),
        ),
        "/3/movie/812" => Response::json(
            200,
            json!({"id": 812, "title": "Rated", "original_title": "Rated", "overview": "O",
                   "release_date": "2020-01-01", "vote_average": 8.0}),
        ),
        "/3/tv/813/season/1" => Response::json(
            200,
            json!({"id": 1, "season_number": 1, "name": "S1", "overview": "O",
            "episodes": [
              {"id": 1, "episode_number": 1, "name": "Ep1", "vote_average": 0.0, "vote_count": 5},
              {"id": 2, "episode_number": 2, "name": "Ep2", "vote_average": 7.0}
            ]}),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    assert_eq!(client.scrape_movie(810).await.unwrap().rating, None);
    assert_eq!(client.scrape_movie(811).await.unwrap().rating, None);
    assert_eq!(client.scrape_movie(812).await.unwrap().rating, Some(8.0));
    let season = client.scrape_season(813, 1).await.unwrap();
    assert_eq!(season.episodes[0].rating, None);
    assert_eq!(season.episodes[1].rating, Some(7.0));
}

#[tokio::test]
async fn chinese_original_is_not_replaced_by_region_translation() {
    let server = start_server(|request| match request.path() {
        "/3/movie/800" => Response::json(
            200,
            json!({
                "id": 800, "title": "原始中文片名", "original_title": "原始中文片名",
                "original_language": "zh", "overview": "简介", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "zh", "iso_3166_1": "TW", "data": {"title": "台灣譯名", "overview": ""}},
                    {"iso_639_1": "zh", "iso_3166_1": "HK", "data": {"title": "香港譯名", "overview": ""}}
                ]}
            }),
        ),
        "/3/movie/801" => Response::json(
            200,
            json!({
                "id": 801, "title": "中国原名", "original_title": "中国原名",
                "original_language": "cn", "overview": "简介", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "zh", "iso_3166_1": "TW", "data": {"title": "台灣改名", "overview": ""}}
                ]}
            }),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    assert_eq!(
        client.scrape_movie(800).await.unwrap().title,
        "原始中文片名"
    );
    assert_eq!(client.scrape_movie(801).await.unwrap().title, "中国原名");
}

#[tokio::test]
async fn overview_fallback_order_region_fallback_original_empty() {
    let server = start_server(|request| match request.path() {
        "/3/movie/820" => Response::json(
            200,
            json!({
                "id": 820, "title": "A", "original_title": "A", "overview": "",
                "original_language": "fr", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "zh", "iso_3166_1": "TW", "data": {"overview": "同語繁中"}},
                    {"iso_639_1": "en", "iso_3166_1": "US", "data": {"overview": "English"}},
                    {"iso_639_1": "fr", "iso_3166_1": "FR", "data": {"overview": "Français"}}
                ]}
            }),
        ),
        "/3/movie/821" => Response::json(
            200,
            json!({
                "id": 821, "title": "B", "original_title": "B", "overview": "",
                "original_language": "fr", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "en", "iso_3166_1": "US", "data": {"overview": "English"}},
                    {"iso_639_1": "fr", "iso_3166_1": "FR", "data": {"overview": "Français"}}
                ]}
            }),
        ),
        "/3/movie/822" => Response::json(
            200,
            json!({
                "id": 822, "title": "C", "original_title": "C", "overview": "",
                "original_language": "fr", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "de", "iso_3166_1": "DE", "data": {"overview": "Deutsch"}},
                    {"iso_639_1": "fr", "iso_3166_1": "FR", "data": {"overview": "Français"}}
                ]}
            }),
        ),
        "/3/movie/823" => Response::json(
            200,
            json!({
                "id": 823, "title": "D", "original_title": "D", "overview": "",
                "original_language": "fr", "release_date": "2020-01-01",
                "translations": {"translations": [
                    {"iso_639_1": "de", "iso_3166_1": "DE", "data": {"overview": "Deutsch"}}
                ]}
            }),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    assert_eq!(
        client.scrape_movie(820).await.unwrap().overview.as_deref(),
        Some("同語繁中")
    );
    assert_eq!(
        client.scrape_movie(821).await.unwrap().overview.as_deref(),
        Some("English")
    );
    assert_eq!(
        client.scrape_movie(822).await.unwrap().overview.as_deref(),
        Some("Français")
    );
    assert_eq!(client.scrape_movie(823).await.unwrap().overview, None);
}

#[tokio::test]
async fn image_ranking_uses_configured_language_and_region() {
    let fixture = json!({
        "id": 830, "title": "Images", "original_title": "Images", "overview": "O",
        "release_date": "2020-01-01",
        "images": {
            "posters": [
                {"file_path": "/zh.jpg", "iso_639_1": "zh", "iso_3166_1": "CN", "vote_average": 10.0},
                {"file_path": "/en-us.jpg", "iso_639_1": "en", "iso_3166_1": "US", "vote_average": 1.0},
                {"file_path": "/en-gb.jpg", "iso_639_1": "en", "iso_3166_1": "GB", "vote_average": 9.0},
                {"file_path": "/none.jpg", "iso_639_1": null, "vote_average": 2.0}
            ],
            "backdrops": [
                {"file_path": "/bg-en.jpg", "iso_639_1": "en", "iso_3166_1": "US", "vote_average": 10.0},
                {"file_path": "/bg-none.jpg", "iso_639_1": null, "vote_average": 1.0}
            ],
            "logos": [
                {"file_path": "/logo-en.png", "iso_639_1": "en", "iso_3166_1": "US", "vote_average": 1.0},
                {"file_path": "/logo-zh.png", "iso_639_1": "zh", "iso_3166_1": "CN", "vote_average": 10.0}
            ]
        }
    });
    let server = start_server(move |_| Response::json(200, fixture.clone())).await;
    let mut cfg = config(&server.base_url);
    cfg.language = "en-US".into();
    cfg.fallback_languages = vec!["zh-CN".into()];
    let client = TmdbClient::new(cfg).unwrap();
    let scrape = client.scrape_movie(830).await.unwrap();
    let poster_urls: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Poster)
        .map(|image| image.remote_url.clone().unwrap())
        .collect();
    assert_eq!(poster_urls.len(), 3);
    assert!(poster_urls[0].ends_with("/w500/en-us.jpg"));
    assert!(poster_urls[1].ends_with("/w500/en-gb.jpg"));
    assert!(poster_urls[2].ends_with("/w500/none.jpg"));
    let backdrop_urls: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Backdrop)
        .map(|image| image.remote_url.clone().unwrap())
        .collect();
    assert!(backdrop_urls[0].ends_with("/w1280/bg-none.jpg"));
    let logo_urls: Vec<_> = scrape
        .images
        .iter()
        .filter(|image| image.kind == ImageKind::Logo)
        .map(|image| image.remote_url.clone().unwrap())
        .collect();
    assert!(logo_urls[0].ends_with("/w500/logo-en.png"));
    assert!(logo_urls[1].ends_with("/w500/logo-zh.png"));
}

#[tokio::test]
async fn episode_placeholder_titles_become_empty() {
    let server = start_server(|_| {
        Response::json(
            200,
            json!({
                "id": 1, "season_number": 1, "name": "S1", "overview": "O",
                "episodes": [
                    {"id": 1, "episode_number": 1, "name": "第 1 集"},
                    {"id": 2, "episode_number": 2, "name": "Episode 2"},
                    {"id": 3, "episode_number": 3, "name": "Real Episode"}
                ]
            }),
        )
    })
    .await;
    let client = client(&server.base_url);
    let bundle = client.scrape_season(840, 1).await.unwrap();
    assert_eq!(bundle.episodes[0].title, "");
    assert_eq!(bundle.episodes[1].title, "");
    assert_eq!(bundle.episodes[2].title, "Real Episode");
}

#[tokio::test]
async fn svg_logo_is_requested_as_png() {
    let fixture = json!({
        "id": 850, "title": "Svg Logo", "original_title": "Svg Logo", "overview": "O",
        "release_date": "2020-01-01",
        "images": {"logos": [
            {"file_path": "/logo.svg", "iso_639_1": "zh", "vote_average": 5.0}
        ]}
    });
    let server = start_server(move |_| Response::json(200, fixture.clone())).await;
    let client = client(&server.base_url);
    let scrape = client.scrape_movie(850).await.unwrap();
    let logo = scrape
        .images
        .iter()
        .find(|image| image.kind == ImageKind::Logo)
        .unwrap();
    assert!(logo
        .remote_url
        .as_deref()
        .unwrap()
        .ends_with("/w500/logo.png"));
}

#[tokio::test]
async fn lightweight_direct_lookup_and_details_requests() {
    let server = start_server(|request| match request.path() {
        "/3/movie/900" => Response::json(
            200,
            json!({"id": 900, "title": "Light Movie", "original_title": "Light Movie",
                   "release_date": "2000-01-01", "overview": "O"}),
        ),
        "/3/tv/901" => Response::json(
            200,
            json!({"id": 901, "name": "Light Show", "original_name": "Light Show",
                   "first_air_date": "2001-01-01", "overview": "O"}),
        ),
        "/3/tv/910" => Response::json(
            200,
            json!({
                "id": 910, "name": "Match Show", "original_name": "Match Show",
                "first_air_date": "2005-01-01", "last_air_date": "2010-05-01",
                "seasons": [
                    {"season_number": 0, "episode_count": 2},
                    {"season_number": 1, "episode_count": 10},
                    {"season_number": 2, "episode_count": 8}
                ],
                "translations": {"translations": []},
                "alternative_titles": {"results": []}
            }),
        ),
        _ => Response::json(404, json!({})),
    })
    .await;
    let client = client(&server.base_url);
    let movie = <TmdbClient as MatchDataSource>::get_movie(&client, 900)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(movie.title, "Light Movie");
    let show = <TmdbClient as MatchDataSource>::get_show(&client, 901)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(show.title, "Light Show");
    let details = <TmdbClient as MatchDataSource>::details(&client, MatchKind::Show, 910)
        .await
        .unwrap();
    assert_eq!(details.last_air_year, Some(2010));
    assert_eq!(details.seasons, vec![(0, 2), (1, 10), (2, 8)]);
    let decision = client
        .match_media(&MatchQuery {
            kind: MatchKind::Movie,
            titles: vec!["Different Title".into()],
            year: Some(2020),
            ids: velox_metadata::ExternalIds {
                tmdb: Some(900),
                ..Default::default()
            },
            seasons: vec![],
            season_max_episodes: Vec::new(),
            max_running_number: None,
            runtime_ms: None,
        })
        .await
        .unwrap();
    assert!(matches!(decision, MatchDecision::Accept(candidate) if candidate.tmdb_id == 900));
    let requests = server.requests.lock().unwrap();
    for path in ["/3/movie/900", "/3/tv/901"] {
        let request = requests
            .iter()
            .find(|request| request.path() == path)
            .unwrap();
        let query = request.query_pairs();
        assert!(!query.contains_key("append_to_response"));
        assert!(!request.target.contains("credits"));
        assert!(!request.target.contains("images"));
    }
    let details_request = requests
        .iter()
        .find(|request| request.path() == "/3/tv/910")
        .unwrap();
    let query = details_request.query_pairs();
    assert_eq!(
        query.get("append_to_response").map(String::as_str),
        Some("translations,alternative_titles")
    );
}

#[tokio::test]
async fn v3_api_key_prefix_preserves_case() {
    let server = start_server(|_| Response::json(200, json!({"results": []}))).await;
    let key = "AbCdEfGhIj";
    let mut cfg = config(&server.base_url);
    cfg.credential = format!("v3:{key}");
    let client = TmdbClient::new(cfg).unwrap();
    client.search_movie("Case Test", None).await.unwrap();
    let requests = server.requests.lock().unwrap();
    let request = requests.last().unwrap();
    assert_eq!(
        request.query_pairs().get("api_key").map(String::as_str),
        Some(key)
    );
}
