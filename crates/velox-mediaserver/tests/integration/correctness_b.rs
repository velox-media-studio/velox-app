#![allow(clippy::field_reassign_with_default)]

use crate::common;

use common::{FakeReply, FakeResponse, Handler, TestServer};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use velox_mediaserver::{
    ClientOptions, ImageType, ItemQuery, MediaServer, MediaServerError, PlayMethod, PlaybackReport,
    PlaybackRequest, TranscodeOptions, DEFAULT_PAGE_SIZE, JELLYFIN_MIN_VERSION,
};

fn public_info(version: &str) -> Value {
    json!({
        "ProductName": "Jellyfin Server",
        "ServerName": "Correctness",
        "Version": version,
        "Id": "srv-b"
    })
}

fn auth_json(token: &str, user_id: &str) -> Value {
    json!({
        "AccessToken": token,
        "ServerId": "srv-b",
        "User": {
            "Id": user_id,
            "Name": "demo",
            "Policy": { "EnableVideoPlaybackTranscoding": true }
        }
    })
}

fn wrap_b(version: &'static str, extra: Handler) -> Handler {
    Arc::new(
        move |request| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/System/Info/Public") => {
                FakeReply::Response(FakeResponse::json(200, public_info(version)))
            }
            ("POST", "/jf/Users/AuthenticateByName") => {
                FakeReply::Response(FakeResponse::json(200, auth_json("tok-b", "user-b")))
            }
            _ => extra(request),
        },
    )
}

fn options(device_id: &str) -> ClientOptions {
    let mut options = ClientOptions::default();
    options.device_id = device_id.to_string();
    options.request_timeout = Duration::from_secs(3);
    options
}

async fn login_b(server: &TestServer) -> Arc<dyn MediaServer> {
    let address = format!("{}/jf", server.base_url());
    velox_mediaserver::login(&address, "demo", "pw", &options("device-b"))
        .await
        .expect("login")
}

fn item_json(id: &str, kind: &str) -> Value {
    json!({ "Id": id, "Name": format!("Item {id}"), "Type": kind })
}

#[tokio::test]
async fn b1_b2_b3_transcode_source_selection_versions_and_graphical_subtitles() {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/Items/movie-1") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Id": "movie-1", "Name": "Source Rules", "Type": "Movie",
                        "RunTimeTicks": 600_000_000i64,
                        "MediaSources": [
                            {
                                "Id": "ver-1", "Container": "mkv", "Size": 1000,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "h264" },
                                    { "Type": "Audio", "Index": 1, "Codec": "aac" }
                                ]
                            },
                            {
                                "Id": "ver-2", "Container": "mp4", "Size": 2000,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "hevc" },
                                    { "Type": "Audio", "Index": 1, "Codec": "ac3" }
                                ]
                            }
                        ]
                    }),
                )),
                ("POST", "/jf/Items/movie-1/PlaybackInfo") => {
                    let body = request.body_json();
                    let source_id = body
                        .get("MediaSourceId")
                        .and_then(Value::as_str)
                        .unwrap_or("ver-1")
                        .to_string();
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({
                            "PlaySessionId": "ps-b1",
                            "MediaSources": [{
                                "Id": source_id,
                                "Container": "mkv",
                                "Size": 1000,
                                "TranscodingContainer": "ts",
                                "TranscodingUrl": "/jf/videos/movie-1/master.m3u8?PlaySessionId=ps-b1",
                                "SupportsTranscoding": true,
                                "DefaultAudioStreamIndex": 1,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "h264" },
                                    { "Type": "Audio", "Index": 1, "Codec": "aac" },
                                    { "Type": "Subtitle", "Index": 2, "Codec": "srt", "IsExternal": true, "IsTextSubtitleStream": true },
                                    { "Type": "Subtitle", "Index": 3, "Codec": "pgssub", "IsExternal": true, "IsTextSubtitleStream": false },
                                    { "Type": "Subtitle", "Index": 4, "Codec": "dvdsub", "IsExternal": true, "IsTextSubtitleStream": false },
                                    { "Type": "Subtitle", "Index": 5, "Codec": "dvbsub", "IsExternal": true, "IsTextSubtitleStream": false }
                                ]
                            }]
                        }),
                    ))
                }
                ("GET", "/jf/MediaSegments/movie-1") => {
                    FakeReply::Response(FakeResponse::json(200, json!({ "Items": [] })))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    let server = TestServer::start(handler).await;
    let client = login_b(&server).await;
    server.take_recorded();

    let audio_only = client
        .playback_plan(PlaybackRequest::transcode(
            "movie-1",
            TranscodeOptions {
                audio_stream_index: Some(1),
                ..Default::default()
            },
        ))
        .await
        .expect("audio only plan");
    assert_eq!(audio_only.media_source_id, "ver-1");
    let subtitle_only = client
        .playback_plan(PlaybackRequest::transcode(
            "movie-1",
            TranscodeOptions {
                subtitle_stream_index: Some(2),
                ..Default::default()
            },
        ))
        .await
        .expect("subtitle only plan");
    assert_eq!(subtitle_only.media_source_id, "ver-1");
    let playback_requests: Vec<Value> = server
        .take_recorded()
        .into_iter()
        .filter(|request| request.path == "/jf/Items/movie-1/PlaybackInfo")
        .map(|request| request.body_json())
        .collect();
    assert_eq!(playback_requests.len(), 2);
    for body in &playback_requests {
        assert_eq!(body["MediaSourceId"], "ver-1");
    }

    let selected = client
        .playback_plan(
            PlaybackRequest::transcode("movie-1", TranscodeOptions::default())
                .with_media_source("ver-2"),
        )
        .await
        .expect("selected version plan");
    assert_eq!(selected.media_source_id, "ver-2");
    let version_ids: Vec<&str> = selected
        .versions
        .iter()
        .map(|version| version.id.as_str())
        .collect();
    assert_eq!(version_ids, vec!["ver-1", "ver-2"]);
    assert_eq!(selected.tracks.len(), 4);
    let last_playback = server
        .take_recorded()
        .into_iter()
        .rfind(|request| request.path == "/jf/Items/movie-1/PlaybackInfo")
        .expect("playback request")
        .body_json();
    assert_eq!(last_playback["MediaSourceId"], "ver-2");

    let graphical_subtitles: Vec<(i32, &str)> = selected
        .external_subtitles
        .iter()
        .map(|subtitle| (subtitle.stream_index, subtitle.request.url.as_str()))
        .collect();
    assert!(graphical_subtitles
        .iter()
        .any(|(index, url)| *index == 2 && url.ends_with("/Stream.srt")));
    assert!(graphical_subtitles
        .iter()
        .any(|(index, url)| *index == 3 && url.ends_with("/Stream.pgssub")));
    assert!(graphical_subtitles
        .iter()
        .any(|(index, url)| *index == 4 && url.ends_with("/Stream.dvdsub")));
    assert!(!graphical_subtitles
        .iter()
        .any(|(_, url)| url.contains("Stream.srt")
            && !selected
                .external_subtitles
                .iter()
                .any(|subtitle| subtitle.stream_index == 2 && subtitle.request.url == *url)));
    assert_eq!(selected.unavailable_subtitles.len(), 1);
    assert_eq!(selected.unavailable_subtitles[0].stream_index, 5);
    assert_eq!(
        selected.unavailable_subtitles[0].format.as_deref(),
        Some("dvbsub")
    );
}

#[tokio::test]
async fn b4_episode_without_own_poster_uses_series_id() {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/Items/ep-1") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Id": "ep-1", "Name": "Episode Without Poster", "Type": "Episode",
                        "SeriesId": "series-9", "SeriesPrimaryImageTag": "series-tag",
                        "MediaSources": [{
                            "Id": "ep-1", "MediaStreams": [
                                { "Type": "Video", "Index": 0, "Codec": "h264" }
                            ]
                        }]
                    }),
                )),
                ("GET", "/jf/Items/ep-2") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Id": "ep-2", "Name": "Episode With Poster", "Type": "Episode",
                        "SeriesId": "series-9", "SeriesPrimaryImageTag": "series-tag",
                        "ImageTags": { "Primary": "episode-tag" },
                        "MediaSources": [{ "Id": "ep-2" }]
                    }),
                )),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    let server = TestServer::start(handler).await;
    let client = login_b(&server).await;
    let episode = client.get_item("ep-1").await.expect("episode");
    let image = client
        .item_image_request(&episode, ImageType::Primary, Some(120))
        .expect("image");
    assert_eq!(
        image.url,
        format!(
            "{}/jf/Items/series-9/Images/Primary?maxWidth=120&tag=series-tag",
            server.base_url()
        )
    );
    let own = client.get_item("ep-2").await.expect("episode own");
    let own_image = client
        .item_image_request(&own, ImageType::Primary, None)
        .expect("own image");
    assert_eq!(
        own_image.url,
        format!(
            "{}/jf/Items/ep-2/Images/Primary?tag=episode-tag",
            server.base_url()
        )
    );
}

#[tokio::test]
async fn b5_request_interval_does_not_hold_lock_across_slow_request() {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/UserViews") => FakeReply::Delay(
                    Duration::from_secs(3),
                    FakeResponse::json(200, json!({ "Items": [] })),
                ),
                ("POST", "/jf/Sessions/Playing/Progress") => {
                    FakeReply::Response(FakeResponse::empty(204))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    let server = TestServer::start(handler).await;
    let mut opts = options("device-b5");
    opts.request_interval = Duration::from_millis(60);
    // Longer than the slow reply below.
    opts.request_timeout = Duration::from_secs(30);
    let address = format!("{}/jf", server.base_url());
    let client = velox_mediaserver::login(&address, "demo", "pw", &opts)
        .await
        .expect("login");
    server.take_recorded();

    let slow_client = Arc::clone(&client);
    let slow_task = tokio::spawn(async move { slow_client.list_libraries().await });
    let mut started = false;
    for _ in 0..100 {
        if server
            .recorded()
            .iter()
            .any(|request| request.path == "/jf/UserViews")
        {
            started = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(started);
    let report = PlaybackReport {
        item_id: "movie-1".to_string(),
        media_source_id: None,
        play_session_id: None,
        position_ms: 5_000,
        is_paused: false,
        play_method: PlayMethod::DirectPlay,
        audio_stream_index: None,
        subtitle_stream_index: None,
    };
    let before = Instant::now();
    client
        .report_playback_progress(&report)
        .await
        .expect("progress");
    let elapsed = before.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "progress report was blocked for {elapsed:?}"
    );
    let recorded = server.take_recorded();
    let views_time = recorded
        .iter()
        .find(|request| request.path == "/jf/UserViews")
        .expect("views")
        .received_at;
    let progress_time = recorded
        .iter()
        .find(|request| request.path == "/jf/Sessions/Playing/Progress")
        .expect("progress")
        .received_at;
    assert!(progress_time >= views_time);
    assert!(progress_time.duration_since(views_time) < Duration::from_secs(2));
    slow_task.await.expect("join").expect("slow request");
}

#[derive(Clone, Copy)]
enum TotalMode {
    Exact,
    TooLarge,
    TooSmall,
    Changing,
    Dedupe,
}

async fn start_items_server(actual: usize, mode: TotalMode) -> TestServer {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/Items") => {
                    let start = request
                        .query_param("startIndex")
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    let limit = request
                        .query_param("limit")
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(0);
                    let (items, total) = match mode {
                        TotalMode::Dedupe => {
                            let batches = [
                                vec![item_json("dup-a", "Movie"), item_json("dup-b", "Movie")],
                                vec![item_json("dup-b", "Movie"), item_json("dup-c", "Movie")],
                            ];
                            let items = match start {
                                0 => batches[0].clone(),
                                _ if start < 4 => batches[1].clone(),
                                _ => Vec::new(),
                            };
                            (items, Some(3u32))
                        }
                        TotalMode::Exact => {
                            let end = (start + limit).min(actual);
                            let items: Vec<Value> = (start..end)
                                .map(|index| item_json(&format!("item-{index:05}"), "Movie"))
                                .collect();
                            (items, Some(actual as u32))
                        }
                        TotalMode::TooLarge => {
                            let end = (start + limit).min(actual);
                            let items: Vec<Value> = (start..end)
                                .map(|index| item_json(&format!("large-{index:05}"), "Movie"))
                                .collect();
                            (items, Some((actual + 5000) as u32))
                        }
                        TotalMode::TooSmall => {
                            let end = (start + limit).min(actual);
                            let items: Vec<Value> = (start..end)
                                .map(|index| item_json(&format!("small-{index:05}"), "Movie"))
                                .collect();
                            (items, Some(500u32))
                        }
                        TotalMode::Changing => {
                            let end = (start + limit).min(actual);
                            let items: Vec<Value> = (start..end)
                                .map(|index| item_json(&format!("change-{index:05}"), "Movie"))
                                .collect();
                            let total = if start < 500 {
                                20_000u32
                            } else if start < 1000 {
                                1500u32
                            } else {
                                1200u32
                            };
                            (items, Some(total))
                        }
                    };
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({
                            "Items": items,
                            "TotalRecordCount": total,
                            "StartIndex": start
                        }),
                    ))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    TestServer::start(handler).await
}

#[tokio::test]
async fn b6_default_limit_sort_and_fetch_all_scenarios() {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(|request| {
            if request.method == "GET" && request.path == "/jf/Items" {
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({ "Items": [], "TotalRecordCount": 0, "StartIndex": 0 }),
                ))
            } else {
                FakeReply::Response(FakeResponse::empty(404))
            }
        }),
    );
    let server = TestServer::start(handler).await;
    let client = login_b(&server).await;
    server.take_recorded();
    client
        .list_items(&ItemQuery::default())
        .await
        .expect("default list");
    let recorded = server.take_recorded();
    let request = recorded
        .iter()
        .find(|request| request.path == "/jf/Items")
        .expect("items request");
    assert_eq!(
        request.query_param("limit"),
        Some(DEFAULT_PAGE_SIZE.to_string().as_str())
    );
    let sort_by = request.query_param("sortBy").expect("sortBy");
    assert!(sort_by.starts_with("SortName,"));
    assert!(request.query_param("sortOrder").is_some());

    let exact = start_items_server(20_000, TotalMode::Exact).await;
    let exact_client = login_b(&exact).await;
    exact.take_recorded();
    let all = exact_client
        .list_all_items(&ItemQuery::default())
        .await
        .expect("all exact");
    assert_eq!(all.items.len(), 20_000);
    assert!(all.complete);
    assert_eq!(all.total, Some(20_000));
    let requests = exact.take_recorded();
    assert_eq!(requests.len(), 41);
    assert!(requests
        .iter()
        .all(|request| request.query_param("limit") == Some("500")));

    let large = start_items_server(1_200, TotalMode::TooLarge).await;
    let large_client = login_b(&large).await;
    let all_large = large_client
        .list_all_items(&ItemQuery::default())
        .await
        .expect("all too large");
    assert_eq!(all_large.items.len(), 1_200);
    assert!(!all_large.complete);

    let small = start_items_server(1_200, TotalMode::TooSmall).await;
    let small_client = login_b(&small).await;
    let all_small = small_client
        .list_all_items(&ItemQuery::default())
        .await
        .expect("all too small");
    assert_eq!(all_small.items.len(), 1_200);
    assert!(!all_small.complete);

    let changing = start_items_server(1_200, TotalMode::Changing).await;
    let changing_client = login_b(&changing).await;
    let all_changing = changing_client
        .list_all_items(&ItemQuery::default())
        .await
        .expect("all changing total");
    assert_eq!(all_changing.items.len(), 1_200);
    assert!(!all_changing.complete);

    let dedupe = start_items_server(0, TotalMode::Dedupe).await;
    let dedupe_client = login_b(&dedupe).await;
    let all_dedupe = dedupe_client
        .list_all_items(&ItemQuery::default())
        .await
        .expect("all dedupe");
    let ids: Vec<&str> = all_dedupe
        .items
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    assert_eq!(ids, vec!["dup-a", "dup-b", "dup-c"]);
}

#[tokio::test]
async fn b7_next_episode_skips_specials_unless_current_is_special() {
    let episodes = json!([
        { "Id": "ep-1", "Name": "Episode 1", "Type": "Episode", "ParentIndexNumber": 1, "IndexNumber": 1, "UserData": { "Played": false } },
        { "Id": "special-1", "Name": "Special 1", "Type": "Episode", "ParentIndexNumber": 0, "IndexNumber": 1, "UserData": { "Played": false } },
        { "Id": "special-2", "Name": "Special 2", "Type": "Episode", "ParentIndexNumber": 0, "IndexNumber": 2, "UserData": { "Played": false } },
        { "Id": "ep-2", "Name": "Episode 2", "Type": "Episode", "ParentIndexNumber": 1, "IndexNumber": 2, "UserData": { "Played": false } }
    ]);
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/Shows/series-1/Episodes") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({ "Items": episodes, "TotalRecordCount": 4, "StartIndex": 0 }),
                )),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    let server = TestServer::start(handler).await;
    let client = login_b(&server).await;
    let next = client
        .next_episode("series-1", Some("ep-1"))
        .await
        .expect("next")
        .expect("episode");
    assert_eq!(next.id, "ep-2");
    let next_special = client
        .next_episode("series-1", Some("special-1"))
        .await
        .expect("next special")
        .expect("episode");
    assert_eq!(next_special.id, "special-2");
    let first = client
        .next_episode("series-1", None)
        .await
        .expect("first")
        .expect("episode");
    assert_eq!(first.id, "ep-1");
    assert!(client
        .next_episode("series-1", Some("ep-2"))
        .await
        .expect("after last")
        .is_none());
}

#[tokio::test]
async fn b8_b9_resume_fetches_current_user_policy_and_uses_session_device_id() {
    let handler = wrap_b(
        "12.4.0",
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/Users/Me") => {
                    let auth = request.header("authorization").unwrap_or("");
                    if !auth.contains("Token=\"tok-b\"") {
                        return FakeReply::Response(FakeResponse::empty(401));
                    }
                    assert!(auth.contains("DeviceId=\"login-device\""));
                    assert!(!auth.contains("DeviceId=\"other-options-device\""));
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({
                            "Id": "user-b",
                            "Name": "demo",
                            "Policy": { "EnableVideoPlaybackTranscoding": false }
                        }),
                    ))
                }
                ("GET", "/jf/UserViews") => {
                    let auth = request.header("authorization").unwrap_or("");
                    assert!(auth.contains("DeviceId=\"login-device\""));
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({ "Items": [{ "Id": "lib", "Name": "Library" }] }),
                    ))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        ),
    );
    let server = TestServer::start(handler).await;
    let address = format!("{}/jf", server.base_url());
    let login_options = options("login-device");
    let login = velox_mediaserver::login(&address, "demo", "pw", &login_options)
        .await
        .expect("login");
    let session = login.session().expect("session");
    assert_eq!(session.device_id, "login-device");
    server.take_recorded();

    let resume_options = options("other-options-device");
    let resumed = velox_mediaserver::resume(session.clone(), &resume_options)
        .await
        .expect("resume");
    assert!(!resumed.capabilities().transcoding);
    assert!(!resumed.capabilities().hls_transcoding);
    let recorded = server.take_recorded();
    assert!(recorded
        .iter()
        .any(|request| request.path == "/jf/Users/Me"));
    assert!(recorded
        .iter()
        .filter(|request| request.path != "/jf/System/Info/Public")
        .all(|request| {
            request
                .header("authorization")
                .is_some_and(|auth| auth.contains("DeviceId=\"login-device\""))
        }));
    resumed
        .list_libraries()
        .await
        .expect("libraries with restored session");
    let after = server.take_recorded();
    assert!(after.iter().any(|request| {
        request.path == "/jf/UserViews"
            && request
                .header("authorization")
                .is_some_and(|auth| auth.contains("DeviceId=\"login-device\""))
    }));

    let mut bad_session = session;
    bad_session.token = "bad-token".to_string();
    assert_eq!(
        velox_mediaserver::resume(bad_session, &resume_options)
            .await
            .err(),
        Some(MediaServerError::NotAuthenticated)
    );
}

#[tokio::test]
async fn b8_b9_emby_resume_uses_documented_user_path() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/emby/System/Info/Public") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "ProductName": "Emby Server",
                        "ServerName": "Emby Correctness",
                        "Version": "4.9.0",
                        "Id": "emby-srv"
                    }),
                )),
                ("POST", "/emby/Users/AuthenticateByName") => {
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({
                            "AccessToken": "emby-tok",
                            "ServerId": "emby-srv",
                            "User": { "Id": "emby-user", "Name": "demo" }
                        }),
                    ))
                }
                ("GET", "/emby/Users/emby-user") => {
                    assert_eq!(request.header("x-emby-token"), Some("emby-tok"));
                    assert!(request
                        .header("authorization")
                        .is_some_and(|auth| auth.contains("DeviceId=\"emby-login-device\"")));
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({
                            "Id": "emby-user",
                            "Name": "demo",
                            "Policy": { "EnableVideoPlaybackTranscoding": true }
                        }),
                    ))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("{}/emby", server.base_url());
    let login = velox_mediaserver::login(&address, "demo", "pw", &options("emby-login-device"))
        .await
        .expect("login emby");
    let session = login.session().expect("session");
    let resumed = velox_mediaserver::resume(session, &options("other-device"))
        .await
        .expect("resume emby");
    assert!(resumed.capabilities().transcoding);
}

#[tokio::test]
async fn b12_rejects_old_jellyfin_versions_with_minimum_version() {
    let old_handler = wrap_b(
        "10.8.13",
        Arc::new(|_| FakeReply::Response(FakeResponse::empty(404))),
    );
    let old = TestServer::start(old_handler).await;
    let address = format!("{}/jf", old.base_url());
    let error = velox_mediaserver::probe(&address, &options("device-old"))
        .await
        .expect_err("old version error");
    assert_eq!(
        error,
        MediaServerError::UnsupportedServerVersion {
            current: "10.8.13".to_string(),
            minimum: JELLYFIN_MIN_VERSION.to_string()
        }
    );
    let message = error.to_string();
    assert!(message.contains("10.8.13"));
    assert!(message.contains("10.9.0"));

    let current_handler = wrap_b(
        "10.9.0",
        Arc::new(|_| FakeReply::Response(FakeResponse::empty(404))),
    );
    let current = TestServer::start(current_handler).await;
    let info = velox_mediaserver::probe(
        &format!("{}/jf", current.base_url()),
        &options("device-current"),
    )
    .await
    .expect("10.9.0 accepted");
    assert_eq!(info.version, "10.9.0");
}
