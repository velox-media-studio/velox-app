use crate::support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{start_server, Response};
use velox_metadata::{parse_nfo_xml, ImageError, ImageStore, TmdbClient, TmdbConfig, TmdbError};

#[test]
fn pref_uniqueid_unknown_type_is_not_tmdb() {
    let meta = parse_nfo_xml(
        r#"<movie><uniqueid type="anidb">12345</uniqueid><uniqueid type="douban">678</uniqueid><uniqueid>999</uniqueid></movie>"#,
    )
    .unwrap();
    assert_eq!(meta.tmdb_id, None);
    assert_eq!(meta.imdb_id, None);
}

#[test]
fn pref_imdb_non_title_url_is_ignored() {
    let meta = parse_nfo_xml("https://www.imdb.com/name/nm1234567/").unwrap();
    assert_eq!(meta.imdb_id, None);
}

#[test]
fn pref_nfo_only_direct_children() {
    let meta = parse_nfo_xml(
        r#"<movie><title>Title</title><set><overview>Set overview</overview><name>Set name</name><plot>Nested plot</plot></set></movie>"#,
    )
    .unwrap();
    assert_eq!(meta.title.as_deref(), Some("Title"));
    assert_eq!(meta.plot, None);
}

#[test]
fn pref_nfo_runtime_formats() {
    let meta = parse_nfo_xml("<movie><runtime>1h 30min</runtime></movie>").unwrap();
    assert_eq!(meta.runtime_minutes, Some(90));
    let meta = parse_nfo_xml("<movie><runtime>01:30:00</runtime></movie>").unwrap();
    assert_eq!(meta.runtime_minutes, Some(90));
}

#[test]
fn pref_nfo_unknown_entity_does_not_break_known_entities() {
    let meta = parse_nfo_xml("<movie><plot>A &amp; B&nbsp;C</plot></movie>").unwrap();
    assert_eq!(meta.plot.as_deref(), Some("A & B&nbsp;C"));
}

#[test]
fn pref_nfo_unclosed_inner_tag_keeps_episodes_separate() {
    let docs = velox_metadata::parse_nfo_documents(
        "<episodedetails><title>One<episode>1</episode></episodedetails><episodedetails><title>Two</title><episode>2</episode></episodedetails>",
    )
    .unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].title.as_deref(), Some("One"));
    assert_eq!(docs[1].title.as_deref(), Some("Two"));
}

#[test]
fn pref_nfo_declared_utf8_but_gb18030_decodes() {
    let gb = "<?xml version=\"1.0\" encoding=\"utf-8\"?><movie><title>中文标题</title></movie>";
    let (bytes, _, _) = encoding_rs::GB18030.encode(gb);
    let docs = velox_metadata::parse_nfo_bytes(bytes.as_ref()).unwrap();
    assert_eq!(docs[0].title.as_deref(), Some("中文标题"));
}

#[test]
fn pref_normalize_ampersand_roman_and_accents() {
    assert_eq!(
        velox_metadata::normalize_title("A & B"),
        velox_metadata::normalize_title("A and B")
    );
    assert_eq!(
        velox_metadata::normalize_title("Granite II"),
        velox_metadata::normalize_title("Granite 2")
    );
    assert_eq!(
        velox_metadata::normalize_title("Café"),
        velox_metadata::normalize_title("Cafe")
    );
}

#[test]
fn pref_clean_orphans_does_not_delete_foreign_files() {
    let dir = std::env::temp_dir().join(format!("velox_review_orphan_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(dir.join("notes/user.txt"), b"keep").unwrap();
    let store = ImageStore::new(&dir);
    let removed = store.clean_orphans::<String>(&[]).unwrap();
    assert!(removed.is_empty());
    assert!(dir.join("notes/user.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pref_remove_rejects_foreign_paths() {
    let dir = std::env::temp_dir().join(format!("velox_review_remove_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("ab")).unwrap();
    std::fs::write(dir.join("ab/user.jpg"), b"keep").unwrap();
    let store = ImageStore::new(&dir);
    assert!(store.remove(&["ab/user.jpg"]).is_err());
    assert!(dir.join("ab/user.jpg").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pref_huge_retry_after_returns_rate_limited() {
    let server =
        start_server(|_| Response::json(429, serde_json::json!({})).header("Retry-After", "1e300"))
            .await;
    let client = TmdbClient::new(TmdbConfig {
        api_base: format!("{}/3", server.base_url),
        image_base: format!("{}/img", server.base_url),
        credential: "0123456789abcdef0123456789abcdef".into(),
        language: "zh-CN".into(),
        fallback_languages: vec!["en-US".into()],
        region: None,
    })
    .unwrap();
    let result = client.search_movie("x", None).await;
    assert_eq!(result.unwrap_err(), TmdbError::RateLimited);
}

#[test]
fn nfo_uniqueid_valid_types_and_imdb() {
    let meta = parse_nfo_xml(
        r#"<movie>
        <uniqueid type="tmdb">123</uniqueid>
        <uniqueid type="tvdb">456</uniqueid>
        <uniqueid>tt12345</uniqueid>
        <uniqueid type="imdb">tt54321</uniqueid>
        <uniqueid type="douban">999</uniqueid>
        <uniqueid>777</uniqueid>
        <uniqueid type="imdb">bad</uniqueid>
        </movie>"#,
    )
    .unwrap();
    assert_eq!(meta.tmdb_id, Some(123));
    assert_eq!(meta.tvdb_id, Some(456));
    assert_eq!(meta.imdb_id.as_deref(), Some("tt12345"));
}

#[test]
fn nfo_imdb_urls_require_title_tt_five_digits() {
    assert_eq!(
        parse_nfo_xml("https://www.imdb.com/title/tt12345/")
            .unwrap()
            .imdb_id
            .as_deref(),
        Some("tt12345")
    );
    assert_eq!(
        parse_nfo_xml("https://www.imdb.com/name/nm1234567/")
            .unwrap()
            .imdb_id,
        None
    );
    assert_eq!(
        parse_nfo_xml("https://www.imdb.com/title/tt1234/")
            .unwrap()
            .imdb_id,
        None
    );
    assert_eq!(
        parse_nfo_xml("https://www.imdb.com/title/tt12345abc")
            .unwrap()
            .imdb_id,
        None
    );
    assert_eq!(
        parse_nfo_xml("https://example.com/tt1234567")
            .unwrap()
            .imdb_id,
        None
    );
}

#[test]
fn nfo_episode_url_sets_show_tmdb_id_not_episode_tmdb_id() {
    let meta = parse_nfo_xml("https://www.themoviedb.org/tv/9999999/season/2/episode/5").unwrap();
    assert_eq!(meta.tmdb_id, None);
    assert_eq!(meta.show_tmdb_id, Some(9999999));
    assert_eq!(meta.season, Some(2));
    assert_eq!(meta.episode, Some(5));

    let combined = parse_nfo_xml(
        "<episodedetails><title>Ep</title><tmdbid>501</tmdbid></episodedetails>\nhttps://www.themoviedb.org/tv/9999999/season/2/episode/5",
    )
    .unwrap();
    assert_eq!(combined.tmdb_id, Some(501));
    assert_eq!(combined.show_tmdb_id, Some(9999999));
    assert_eq!(combined.season, Some(2));
    assert_eq!(combined.episode, Some(5));
}

#[test]
fn nfo_nested_fields_ignored_but_actor_and_ratings_work() {
    let meta = parse_nfo_xml(
        r#"<movie>
        <set><title>Wrong Title</title><overview>Wrong plot</overview><name>Wrong name</name></set>
        <title>Right Title</title>
        <plot>Right plot</plot>
        <ratings><rating name="imdb" max="10"><value>8.4</value></rating></ratings>
        <actor><name>Actor Name</name><role>Actor Role</role><order>2</order></actor>
        </movie>"#,
    )
    .unwrap();
    assert_eq!(meta.title.as_deref(), Some("Right Title"));
    assert_eq!(meta.plot.as_deref(), Some("Right plot"));
    assert_eq!(meta.rating, Some(8.4));
    assert_eq!(meta.actors.len(), 1);
    assert_eq!(meta.actors[0].name, "Actor Name");
    assert_eq!(meta.actors[0].role.as_deref(), Some("Actor Role"));
}

#[test]
fn nfo_conversion_uses_caller_supplied_numbers() {
    let meta = parse_nfo_xml("<season><title>Season Name</title></season>").unwrap();
    assert_eq!(meta.to_season_scrape(7).season_number, 7);
    let episode = parse_nfo_xml("<episodedetails><title>Ep</title></episodedetails>").unwrap();
    assert_eq!(episode.to_episode_scrape(9).episode_number, 9);
    let zero =
        parse_nfo_xml("<episodedetails><title>Ep</title><episode>0</episode></episodedetails>")
            .unwrap();
    assert_eq!(zero.to_episode_scrape(4).episode_number, 4);
}

#[test]
fn nfo_rating_priority_max_scale_and_zero() {
    let meta = parse_nfo_xml(
        r#"<movie><title>Default</title><ratings>
        <rating name="imdb" max="10"><value>7.0</value></rating>
        <rating name="tmdb" max="10"><value>8.0</value></rating>
        <rating name="other" max="5" default="true"><value>4.5</value></rating>
        </ratings></movie>"#,
    )
    .unwrap();
    assert!((meta.rating.unwrap() - 9.0).abs() < 1e-9);

    let meta = parse_nfo_xml(
        r#"<movie><title>Priority</title><ratings>
        <rating name="imdb" max="10"><value>8.8</value></rating>
        <rating name="tmdb" max="10"><value>7.2</value></rating>
        </ratings></movie>"#,
    )
    .unwrap();
    assert!((meta.rating.unwrap() - 7.2).abs() < 1e-9);

    let meta = parse_nfo_xml(
        r#"<movie><title>Imdb</title><ratings>
        <rating name="imdb" max="5"><value>4</value></rating>
        </ratings></movie>"#,
    )
    .unwrap();
    assert!((meta.rating.unwrap() - 8.0).abs() < 1e-9);

    let meta = parse_nfo_xml("<movie><title>Zero</title><rating>0</rating></movie>").unwrap();
    assert_eq!(meta.rating, None);
}

#[test]
fn nfo_declared_utf8_invalid_gb_falls_back_to_lossy_utf8() {
    let mut bytes = b"<?xml version=\"1.0\" encoding=\"utf-8\"?><movie><title>".to_vec();
    bytes.extend_from_slice(&[0xFF, 0xFF]);
    bytes.extend_from_slice(b"</title></movie>");
    let docs = velox_metadata::parse_nfo_bytes(&bytes).unwrap();
    assert_eq!(docs.len(), 1);
    assert!(docs[0].title.is_some());
}

#[tokio::test]
async fn retry_after_over_30_seconds_returns_immediately() {
    let server = start_server(|request| {
        let query = request.query_pairs();
        let wait = match query.get("query").map(String::as_str) {
            Some("date") => "Wed, 21 Oct 2099 07:28:00 GMT",
            _ => "31",
        };
        Response::json(429, serde_json::json!({})).header("Retry-After", wait)
    })
    .await;
    let client = TmdbClient::new(TmdbConfig {
        api_base: format!("{}/3", server.base_url),
        image_base: format!("{}/img", server.base_url),
        credential: "0123456789abcdef0123456789abcdef".into(),
        language: "zh-CN".into(),
        fallback_languages: vec!["en-US".into()],
        region: None,
    })
    .unwrap();
    let started = Instant::now();
    assert_eq!(
        client.search_movie("seconds", None).await.unwrap_err(),
        TmdbError::RateLimited
    );
    assert_eq!(
        client.search_movie("date", None).await.unwrap_err(),
        TmdbError::RateLimited
    );
    // Waiting as told would take at least 31 s.
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(server.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn offline_failure_is_cached_between_calls() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let accepted = count.clone();
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            accepted.fetch_add(1, Ordering::SeqCst);
            drop(stream);
        }
    });
    let dir = std::env::temp_dir().join(format!("velox_review_offline_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = ImageStore::new(&dir);
    let url = format!("http://{addr}/offline.png");
    assert!(matches!(
        store.store_from_url(&url).await.unwrap_err(),
        ImageError::Offline
    ));
    let after_first = count.load(Ordering::SeqCst);
    assert!(after_first >= 1);
    assert!(matches!(
        store.store_from_url(&url).await.unwrap_err(),
        ImageError::Offline
    ));
    assert_eq!(count.load(Ordering::SeqCst), after_first);
    task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
