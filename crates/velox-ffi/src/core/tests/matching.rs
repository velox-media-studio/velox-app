//! Fixing a match from the app's side: scan, list, search, check, apply,
//! see it in the library and take it back.

use super::*;
use crate::library::FfiFolderKind;

const PICTURE: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0,
    0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0,
    5, 0, 1, 255, 86, 199, 47, 13, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn metadata(request: velox_test_support::Request) -> velox_test_support::Response {
    use velox_test_support::Response;
    let path = request.path().to_string();
    let query = request.query_pairs();
    let json =
        |status, body: &str| Response::bytes(status, "application/json", body.as_bytes().to_vec());
    if path.starts_with("/img/") {
        return Response::bytes(200, "image/png", PICTURE.to_vec());
    }
    if !query.get("api_key").is_some_and(|key| key == "test-key") {
        return json(401, "{}");
    }
    match path.as_str() {
        "/3/search/movie" if query.get("query").is_some_and(|q| q.starts_with("copper")) => json(
            200,
            r#"{"results":[{"id":2,"title":"Copper Meadow","release_date":"2005-01-01",
                "poster_path":"/copper.png"}]}"#,
        ),
        "/3/search/movie" | "/3/search/tv" => json(200, r#"{"results":[]}"#),
        "/3/movie/2" => json(
            200,
            r#"{"id":2,"title":"Copper Meadow","release_date":"2005-01-01"}"#,
        ),
        "/3/tv/7" => json(
            200,
            r#"{"id":7,"name":"Paper Harbor","seasons":[{"season_number":1,"episode_count":2}]}"#,
        ),
        _ => json(404, "{}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unrecognized_file_is_fixed_and_the_fix_taken_back() {
    let server = velox_test_support::start_server(metadata).await;
    let app = App::new();
    app.local_folder("bookmark:1", "Films", &["beach day.mkv"]);
    let core = app.open().await;
    let matching = core.matching();
    {
        let mut defaults = core.inner.tmdb_defaults();
        defaults.api_base = format!("{}/3", server.base_url);
        defaults.image_base = format!("{}/img", server.base_url);
        core.inner.set_tmdb_defaults(defaults);
    }
    assert_eq!(
        matching.check_metadata_key("test-key".into()).await,
        Ok(FfiKeyCheck::Valid)
    );
    assert_eq!(
        matching.check_metadata_key("other".into()).await,
        Ok(FfiKeyCheck::Invalid)
    );

    core.set_metadata_key(Some("test-key".into())).unwrap();
    let connection = core
        .sources()
        .start_connect(draft(FfiSourceKind::Local, "bookmark:1"))
        .result()
        .await
        .unwrap();
    connection
        .save(
            "Films".into(),
            false,
            vec![FfiFolderSelection {
                path: String::new(),
                kind: FfiFolderKind::Movie,
            }],
        )
        .await
        .unwrap();
    until("scan", || app.events.finished_scans() == 1).await;

    let list = matching.review_list().await.unwrap();
    assert_eq!((list.items.len(), list.file_count), (1, 1));
    let item = &list.items[0];
    assert_eq!(item.reason, FfiReviewReason::NotFound);
    assert_eq!(item.files[0].name, "beach day.mkv");
    let file = item.files[0].file_id;

    // Another try; the file is still not recognized.
    matching.retry_unrecognized().await.unwrap();
    until("retry", || app.events.finished_scans() == 2).await;

    let found = matching.search("copper".into(), None, false).await.unwrap();
    let FfiSearchOutcome::Results { candidates } = found else {
        panic!("{found:?}");
    };
    let poster = candidates[0].poster_path.clone().unwrap();
    let loaded = matching
        .poster_request(poster, 100)
        .unwrap()
        .load()
        .await
        .unwrap();
    assert!(Path::new(&loaded.path).exists());
    assert_eq!(
        matching
            .poster_request("https://elsewhere/x".into(), 1)
            .err(),
        Some(FfiMatchError::InvalidInput)
    );

    let table = matching.episode_table(vec![file], 7).await.unwrap();
    assert_eq!((table.ready, table.unresolved), (0, 1));
    let table = matching
        .edit_episodes(
            table,
            FfiEpisodeEdit::Set {
                file_id: file,
                season: 1,
                episode: Some(1),
            },
        )
        .unwrap();
    assert_eq!(table.ready, 1);
    assert_eq!(
        matching.edit_episodes(table, FfiEpisodeEdit::Shift { by: -1 }),
        Err(FfiMatchError::BeforeFirstEpisode)
    );

    assert_eq!(
        matching.apply_movie(vec![file], 99).await,
        Err(FfiMatchError::NotFound)
    );
    let token = matching.apply_movie(vec![file], 2).await.unwrap();
    assert_eq!(library_total(&core).await, 1);
    assert!(matching.review_list().await.unwrap().items.is_empty());

    assert_eq!(matching.undo(token + 1).await, Ok(false));
    assert_eq!(matching.undo(token).await, Ok(true));
    assert_eq!(matching.undo(token).await, Ok(false));
    assert_eq!(matching.review_list().await.unwrap().file_count, 1);

    // The user's own details, with a cover.
    let film = |cover: &[u8]| FfiCustomFilm {
        title: "Beach Day".into(),
        year: None,
        genre: None,
        overview: None,
        cover: Some(cover.to_vec()),
    };
    assert_eq!(
        matching.apply_custom(vec![file], film(b"nothing")).await,
        Err(FfiMatchError::InvalidInput)
    );
    let custom = matching
        .apply_custom(vec![file], film(PICTURE))
        .await
        .unwrap();
    assert_eq!(library_total(&core).await, 1);
    let restore = matching.restore_auto(vec![file]).await.unwrap();
    assert_ne!(restore, custom);
    assert_eq!(matching.undo(custom).await, Ok(false));
    assert_eq!(
        matching.current_match(false, 9999).await,
        Err(FfiMatchError::NotFound)
    );
    assert_eq!(
        matching.split(9999, vec![file]).await,
        Err(FfiMatchError::InvalidInput)
    );
    assert_eq!(
        matching.set_muted(9999, true).await,
        Err(FfiMatchError::NotFound)
    );

    core.shutdown();
    assert_eq!(
        matching.review_list().await.err(),
        Some(FfiMatchError::Closed)
    );
}
