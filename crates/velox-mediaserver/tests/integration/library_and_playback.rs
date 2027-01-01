#![allow(clippy::field_reassign_with_default)]

use crate::common;

use common::{FakeReply, FakeResponse, Handler, RecordedRequest, TestServer};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use url::Url;
use velox_mediaserver::{
    ClientOptions, ImageType, ItemQuery, MediaKind, MediaServer, MediaServerError, PlayMethod,
    PlaybackDelivery, PlaybackReport, PlaybackRequest, SortOrder, TimeRange, TrackKind,
    TranscodeOptions,
};

const TOKEN: &str = "tok-lib";
const USER_ID: &str = "user-lib";

fn public_info() -> Value {
    json!({
        "ProductName": "Jellyfin Server",
        "ServerName": "Library Test",
        "Version": "12.4.0",
        "Id": "srv-lib"
    })
}

fn auth_result() -> Value {
    json!({
        "AccessToken": TOKEN,
        "ServerId": "srv-lib",
        "User": {
            "Id": USER_ID,
            "Name": "demo",
            "Policy": { "EnableVideoPlaybackTranscoding": true }
        }
    })
}

fn auth_matches(request: &RecordedRequest) -> bool {
    request
        .header("authorization")
        .map(|value| value.contains(&format!("Token=\"{TOKEN}\"")))
        .unwrap_or(false)
}

fn wrap_handler(extra: Handler) -> Handler {
    Arc::new(
        move |request| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/System/Info/Public") => {
                FakeReply::Response(FakeResponse::json(200, public_info()))
            }
            ("POST", "/jf/Users/AuthenticateByName") => {
                FakeReply::Response(FakeResponse::json(200, auth_result()))
            }
            _ => extra(request),
        },
    )
}

fn options() -> ClientOptions {
    let mut options = ClientOptions::default();
    options.device_id = "test-device".to_string();
    options.request_timeout = Duration::from_secs(5);
    options.connect_timeout = Duration::from_secs(2);
    options
}

async fn login_client(server: &TestServer) -> Arc<dyn MediaServer> {
    let address = format!("{}/jf", server.base_url());
    velox_mediaserver::login(&address, "demo", "pw", &options())
        .await
        .expect("login")
}

fn item_value(id: &str, name: &str, kind: &str) -> Value {
    json!({
        "Id": id,
        "Name": name,
        "Type": kind,
        "Container": "mkv",
        "ProductionYear": 2021,
        "RunTimeTicks": 1_200_000_000i64,
        "Overview": format!("Fictional overview for {name}"),
        "Genres": ["Drama", "Mystery"],
        "ImageTags": { "Primary": format!("{id}-primary") },
        "BackdropImageTags": [format!("{id}-backdrop")],
        "UserData": {
            "Played": false,
            "PlaybackPositionTicks": 250_000_000i64,
            "PlayCount": 1,
            "IsFavorite": true
        }
    })
}

fn detailed_movie_value() -> Value {
    json!({
        "Id": "movie-1",
        "Name": "Fictional Harbor",
        "OriginalTitle": "Harbor Original",
        "Type": "Movie",
        "Container": "mkv",
        "RunTimeTicks": 600_000_000i64,
        "ProductionYear": 2022,
        "Overview": "A completely invented film.",
        "Genres": ["Drama"],
        "ImageTags": { "Primary": "primary-tag", "Thumb": "thumb-tag" },
        "BackdropImageTags": ["backdrop-tag"],
        "SeriesPrimaryImageTag": "series-tag",
        "UserData": {
            "Played": false,
            "PlaybackPositionTicks": 120_000_000i64,
            "PlayCount": 2,
            "IsFavorite": false
        },
        "Chapters": [
            { "StartPositionTicks": 10_000_000i64, "Name": "Opening", "ImageTag": "chap-tag" }
        ],
        "MediaSources": [
            {
                "Id": "ver-1",
                "Name": "Main Version",
                "Container": "mkv",
                "Size": 1_234_567u64,
                "RunTimeTicks": 600_000_000i64,
                "Bitrate": 8_000_000,
                "MediaStreams": [
                    { "Type": "Video", "Index": 0, "Codec": "h264", "Width": 1920, "Height": 1080, "IsDefault": true },
                    { "Type": "Audio", "Index": 1, "Codec": "aac", "Language": "eng", "Channels": 2, "IsDefault": true },
                    { "Type": "Subtitle", "Index": 2, "Codec": "srt", "Language": "eng", "Title": "English", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": "/jf/Videos/movie-1/ver-1/Subtitles/2/Stream.srt?api_key=fake-key" },
                    { "Type": "Subtitle", "Index": 3, "Codec": "pgs", "Language": "fra", "IsExternal": false, "IsTextSubtitleStream": false }
                ]
            },
            {
                "Id": "ver-2",
                "Name": "Compact Version",
                "Container": "mp4",
                "Size": 999u64,
                "RunTimeTicks": 600_000_000i64,
                "MediaStreams": [
                    { "Type": "Video", "Index": 0, "Codec": "hevc", "Width": 1280, "Height": 720 },
                    { "Type": "Audio", "Index": 1, "Codec": "opus", "Language": "jpn", "Channels": 2 }
                ]
            }
        ]
    })
}

fn query_map(url: &str) -> Vec<(String, String)> {
    let parsed = Url::parse(url).expect("parse url");
    parsed
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

fn query_value(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

#[tokio::test]
async fn browse_pagination_filters_and_malformed_items() {
    let extra: Handler = Arc::new(|request| {
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/jf/Items");
        assert!(auth_matches(request));
        assert_eq!(request.query_param("userId"), Some(USER_ID));
        assert_eq!(
            request.query_param("fields"),
            Some("Overview,MediaSources,MediaStreams,Chapters")
        );
        assert_eq!(request.query_param("enableUserData"), Some("true"));
        let start = request.query_param("startIndex").unwrap_or("0");
        match start {
            "5" => {
                assert_eq!(request.query_param("limit"), Some("2"));
                assert_eq!(request.query_param("recursive"), Some("true"));
                assert_eq!(request.query_param("parentId"), Some("lib-1"));
                assert_eq!(
                    request.query_param("includeItemTypes"),
                    Some("Movie,Episode")
                );
                assert_eq!(request.query_param("filters"), Some("IsUnplayed"));
                assert_eq!(request.query_param("genres"), Some("Sci-Fi Drama"));
                assert_eq!(request.query_param("years"), Some("2020"));
                assert_eq!(request.query_param("searchTerm"), Some("garden"));
                assert_eq!(request.query_param("sortBy"), Some("ProductionYear"));
                assert_eq!(request.query_param("sortOrder"), Some("Descending"));
                let mut items = vec![
                    item_value("movie-1", "Orbit Garden", "Movie"),
                    json!({ "Name": "Missing Id" }),
                    json!("not an object"),
                    json!({ "Id": "future-1", "Name": "Future Entry", "Type": "FutureKind" }),
                ];
                items.push(json!({ "Id": "extra-ignored", "Name": "Extra", "Type": "Movie", "UnknownExtra": [1, 2] }));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": items,
                        "TotalRecordCount": 40,
                        "StartIndex": 5,
                        "ExtraEnvelopeField": true
                    }),
                ))
            }
            "2" => {
                assert_eq!(request.query_param("limit"), Some("2"));
                assert_eq!(request.query_param("filters"), Some("IsPlayed"));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [
                            { "Id": "movie-3", "Name": "Second Page", "Type": "Movie" }
                        ],
                        "TotalRecordCount": 3,
                        "StartIndex": 2
                    }),
                ))
            }
            _ => FakeReply::Response(FakeResponse::empty(500)),
        }
    });
    let server = TestServer::start(wrap_handler(extra)).await;
    let client = login_client(&server).await;

    let mut query = ItemQuery::default();
    query.parent_id = Some("lib-1".to_string());
    query.start_index = 5;
    query.limit = Some(2);
    query.kinds = vec![MediaKind::Movie, MediaKind::Episode, MediaKind::Unknown];
    query.watched = Some(false);
    query.genre = Some("Sci-Fi Drama".to_string());
    query.year = Some(2020);
    query.search_term = Some("garden".to_string());
    query.sort_by = Some(velox_mediaserver::MediaSort::ProductionYear);
    query.sort_order = Some(SortOrder::Descending);
    let page = client.list_items(&query).await.expect("page 1");
    assert_eq!(page.total, Some(40));
    assert_eq!(page.start_index, 5);
    assert_eq!(page.skipped, 2);
    assert_eq!(page.items.len(), 3);
    let first = &page.items[0];
    assert_eq!(first.id, "movie-1");
    assert_eq!(first.name, "Orbit Garden");
    assert_eq!(first.kind, MediaKind::Movie);
    assert_eq!(first.production_year, Some(2021));
    assert_eq!(first.duration_ms, 120_000);
    assert_eq!(first.container.as_deref(), Some("mkv"));
    assert_eq!(first.genres, vec!["Drama", "Mystery"]);
    assert_eq!(first.primary_image_tag.as_deref(), Some("movie-1-primary"));
    assert_eq!(first.backdrop_image_tags, vec!["movie-1-backdrop"]);
    assert_eq!(first.user_data.playback_position_ms, 25_000);
    assert!(first.user_data.is_favorite);
    assert_eq!(first.user_data.play_count, Some(1));
    let future = &page.items[1];
    assert_eq!(future.id, "future-1");
    assert_eq!(future.kind, MediaKind::Unknown);
    assert_eq!(future.genres.len(), 0);
    assert_eq!(future.versions.len(), 0);

    query.start_index = 2;
    query.watched = Some(true);
    let page2 = client.list_items(&query).await.expect("page 2");
    assert_eq!(page2.start_index, 2);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].name, "Second Page");
}

#[tokio::test]
async fn seasons_episodes_resume_next_up_and_latest() {
    let extra: Handler = Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/Shows/series-1/Seasons") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                assert_eq!(request.query_param("enableUserData"), Some("true"));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [
                            { "Id": "season-1", "Name": "Season 1", "Type": "Season", "IndexNumber": 1 },
                            { "Id": "season-2", "Name": "Season 2", "Type": "Season", "IndexNumber": 2 }
                        ],
                        "TotalRecordCount": 2,
                        "StartIndex": 0
                    }),
                ))
            }
            ("GET", "/jf/Shows/series-1/Episodes") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                if let Some(season) = request.query_param("seasonId") {
                    assert_eq!(season, "season-1");
                }
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [
                            {
                                "Id": "ep-1", "Name": "First Light", "Type": "Episode",
                                "SeriesId": "series-1", "SeasonId": "season-1",
                                "ParentIndexNumber": 1, "IndexNumber": 1,
                                "UserData": { "Played": false }
                            },
                            {
                                "Id": "ep-2", "Name": "Second Light", "Type": "Episode",
                                "SeriesId": "series-1", "SeasonId": "season-1",
                                "ParentIndexNumber": 1, "IndexNumber": 2,
                                "UserData": { "Played": true }
                            },
                            {
                                "Id": "ep-3", "Name": "Third Light", "Type": "Episode",
                                "SeriesId": "series-1", "SeasonId": "season-1",
                                "ParentIndexNumber": 1, "IndexNumber": 3,
                                "UserData": { "Played": false }
                            }
                        ],
                        "TotalRecordCount": 3,
                        "StartIndex": 0
                    }),
                ))
            }
            ("GET", "/jf/UserItems/Resume") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                assert_eq!(request.query_param("startIndex"), Some("1"));
                assert_eq!(request.query_param("limit"), Some("10"));
                assert_eq!(request.query_param("enableUserData"), Some("true"));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [{
                            "Id": "resume-1", "Name": "Continue Me", "Type": "Movie",
                            "UserData": {
                                "Played": false,
                                "PlaybackPositionTicks": 300_000_000i64
                            }
                        }],
                        "TotalRecordCount": 1,
                        "StartIndex": 1
                    }),
                ))
            }
            ("GET", "/jf/Shows/NextUp") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                assert_eq!(request.query_param("limit"), Some("5"));
                assert_eq!(request.query_param("seriesId"), Some("series-1"));
                assert!(request.query_param("startIndex").is_none());
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [{ "Id": "next-1", "Name": "Next Up Entry", "Type": "Episode" }],
                        "TotalRecordCount": 1,
                        "StartIndex": 0
                    }),
                ))
            }
            ("GET", "/jf/Items/Latest") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                assert_eq!(request.query_param("parentId"), Some("lib-1"));
                assert_eq!(request.query_param("limit"), Some("7"));
                FakeResponse::json(
                    200,
                    json!([
                        { "Id": "latest-1", "Name": "Brand New", "Type": "Movie" },
                        { "Name": "Missing Id" },
                        42
                    ]),
                )
                .into()
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let server = TestServer::start(wrap_handler(extra)).await;
    let client = login_client(&server).await;

    let seasons = client.list_seasons("series-1").await.expect("seasons");
    assert_eq!(seasons.items.len(), 2);
    assert_eq!(seasons.items[0].kind, MediaKind::Season);

    let episodes = client
        .list_episodes("series-1", Some("season-1"))
        .await
        .expect("episodes");
    assert_eq!(episodes.items.len(), 3);
    assert_eq!(episodes.items[1].kind, MediaKind::Episode);
    assert_eq!(episodes.items[1].season_id.as_deref(), Some("season-1"));
    assert_eq!(episodes.items[1].parent_index_number, Some(1));
    assert_eq!(episodes.items[1].index_number, Some(2));
    assert!(episodes.items[1].user_data.played);

    let next_after = client
        .next_episode("series-1", Some("ep-1"))
        .await
        .expect("next after")
        .expect("episode exists");
    assert_eq!(next_after.id, "ep-2");
    let first_unwatched = client
        .next_episode("series-1", None)
        .await
        .expect("first unwatched")
        .expect("episode exists");
    assert_eq!(first_unwatched.id, "ep-1");
    assert!(client
        .next_episode("series-1", Some("ep-3"))
        .await
        .expect("after last")
        .is_none());

    let resume = client.list_resume(1, 10).await.expect("resume");
    assert_eq!(resume.items.len(), 1);
    assert_eq!(resume.items[0].user_data.playback_position_ms, 30_000);

    let next_up = client
        .list_next_up(Some("series-1"), 0, 5)
        .await
        .expect("next up");
    assert_eq!(next_up.items[0].id, "next-1");

    let latest = client.list_latest(Some("lib-1"), 7).await.expect("latest");
    assert_eq!(latest.items.len(), 1);
    assert_eq!(latest.items[0].name, "Brand New");
    assert_eq!(latest.skipped, 2);
    assert_eq!(latest.total, None);
}

#[tokio::test]
async fn direct_playback_plan_chapters_subtitles_and_images() {
    let extra: Handler = Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/Items/movie-1") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                assert!(request
                    .query_param("fields")
                    .unwrap_or("")
                    .contains("Chapters"));
                FakeReply::Response(FakeResponse::json(200, detailed_movie_value()))
            }
            ("POST", "/jf/Items/movie-1/PlaybackInfo") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("userId"), Some(USER_ID));
                let body = request.body_json();
                assert_eq!(body["EnableDirectPlay"], true);
                assert_eq!(body["EnableDirectStream"], true);
                assert_eq!(body["EnableTranscoding"], false);
                assert_eq!(body["UserId"], USER_ID);
                assert_eq!(body["MaxStreamingBitrate"], 120_000_000);
                let profile = &body["DeviceProfile"];
                let containers = profile["DirectPlayProfiles"][0]["Container"]
                    .as_str()
                    .expect("container list");
                assert!(containers.contains("mkv"));
                assert!(containers.contains("mp4"));
                assert_ne!(containers, "*");
                let video_codecs = profile["DirectPlayProfiles"][0]["VideoCodec"]
                    .as_str()
                    .expect("video codecs");
                assert!(video_codecs.contains("h264"));
                assert!(video_codecs.contains("hevc"));
                let audio_codecs = profile["DirectPlayProfiles"][0]["AudioCodec"]
                    .as_str()
                    .expect("audio codecs");
                assert!(audio_codecs.contains("aac"));
                assert!(audio_codecs.contains("truehd"));
                assert!(body["MediaSourceId"].is_string());
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "PlaySessionId": "ps-direct",
                        "MediaSources": [
                            {
                                "Id": "ver-1",
                                "Name": "Main Version",
                                "Container": "mkv",
                                "Size": 1_234_567u64,
                                "SupportsDirectPlay": true,
                                "SupportsDirectStream": true,
                                "SupportsTranscoding": true,
                                "DefaultAudioStreamIndex": 1,
                                "DefaultSubtitleStreamIndex": 2,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "h264" },
                                    { "Type": "Audio", "Index": 1, "Codec": "aac", "Language": "eng" },
                                    { "Type": "Subtitle", "Index": 2, "Codec": "srt", "Language": "eng", "Title": "English", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": "/jf/Videos/movie-1/ver-1/Subtitles/2/Stream.srt?api_key=fake-key" },
                                    { "Type": "Subtitle", "Index": 3, "Codec": "pgs", "Language": "fra", "IsExternal": false, "IsTextSubtitleStream": false }
                                ]
                            },
                            {
                                "Id": "ver-2",
                                "Name": "Compact Version",
                                "Container": "mp4",
                                "Size": 999u64,
                                "SupportsDirectPlay": true,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "hevc" },
                                    { "Type": "Audio", "Index": 1, "Codec": "opus", "Language": "jpn" }
                                ]
                            }
                        ]
                    }),
                ))
            }
            ("GET", "/jf/MediaSegments/movie-1") => {
                assert!(auth_matches(request));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Items": [
                            { "Type": "Intro", "StartTicks": 0, "EndTicks": 45_000_000i64 },
                            { "Type": "Outro", "StartTicks": 500_000_000i64, "EndTicks": 550_000_000i64 },
                            { "Type": "Commercial", "StartTicks": 100_000_000i64, "EndTicks": 110_000_000i64 }
                        ],
                        "TotalRecordCount": 3
                    }),
                ))
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let server = TestServer::start(wrap_handler(extra)).await;
    let client = login_client(&server).await;
    let base = format!("{}/jf", server.base_url());

    let detail = client.get_item("movie-1").await.expect("detail");
    assert_eq!(detail.id, "movie-1");
    assert_eq!(detail.name, "Fictional Harbor");
    assert_eq!(detail.duration_ms, 60_000);
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(detail.versions[0].id, "ver-1");
    assert_eq!(detail.versions[0].tracks.len(), 4);
    assert_eq!(detail.versions[0].tracks[0].kind, TrackKind::Video);
    assert_eq!(detail.versions[0].tracks[2].kind, TrackKind::Subtitle);
    assert_eq!(detail.chapters.len(), 1);
    assert_eq!(detail.chapters[0].start_ms, 1_000);
    assert_eq!(detail.chapters[0].name.as_deref(), Some("Opening"));

    let primary_image = client
        .item_image_request(&detail, ImageType::Primary, Some(320))
        .expect("primary image");
    assert_eq!(
        primary_image.url,
        format!("{base}/Items/movie-1/Images/Primary?maxWidth=320&tag=primary-tag")
    );
    assert!(primary_image
        .header("authorization")
        .expect("auth")
        .contains(&format!("Token=\"{TOKEN}\"")));
    let debug_image = format!("{primary_image:?}");
    assert!(debug_image.contains("<redacted>"));
    assert!(!debug_image.contains(TOKEN));

    let backdrop_image = client
        .item_image_request(&detail, ImageType::Backdrop, None)
        .expect("backdrop image");
    assert_eq!(
        backdrop_image.url,
        format!("{base}/Items/movie-1/Images/Backdrop?tag=backdrop-tag")
    );
    let indexed_image = client
        .image_request(
            "movie-1",
            ImageType::Thumb,
            Some(2),
            Some(640),
            Some("thumb-tag"),
        )
        .expect("indexed image");
    assert_eq!(
        indexed_image.url,
        format!("{base}/Items/movie-1/Images/Thumb/2?maxWidth=640&tag=thumb-tag")
    );

    let plan = client
        .playback_plan(PlaybackRequest::direct("movie-1").with_media_source("ver-1"))
        .await
        .expect("direct plan");
    assert_eq!(plan.delivery, PlaybackDelivery::Direct);
    assert_eq!(plan.container.as_deref(), Some("mkv"));
    assert_eq!(plan.file_size_bytes, Some(1_234_567));
    assert_eq!(plan.play_session_id, "ps-direct");
    assert_eq!(plan.media_source_id, "ver-1");
    assert_eq!(plan.versions.len(), 2);
    assert_eq!(plan.tracks.len(), 6);
    assert!(plan
        .tracks
        .iter()
        .all(|track| track.media_source_id.is_some()));
    assert_eq!(plan.audio_stream_index, Some(1));
    assert_eq!(plan.subtitle_stream_index, Some(2));
    assert_eq!(plan.chapters.len(), 1);
    assert_eq!(plan.chapters[0].start_ms, 1_000);
    assert_eq!(
        plan.intro,
        Some(TimeRange {
            start_ms: 0,
            end_ms: 4_500
        })
    );
    assert_eq!(
        plan.outro,
        Some(TimeRange {
            start_ms: 50_000,
            end_ms: 55_000
        })
    );
    assert_eq!(plan.external_subtitles.len(), 1);
    let subtitle = &plan.external_subtitles[0];
    assert_eq!(subtitle.media_source_id, "ver-1");
    assert_eq!(subtitle.stream_index, 2);
    assert_eq!(subtitle.format.as_deref(), Some("srt"));
    assert_eq!(subtitle.language.as_deref(), Some("eng"));
    assert_eq!(subtitle.title.as_deref(), Some("English"));
    assert_eq!(
        subtitle.request.url,
        format!("{base}/Videos/movie-1/ver-1/Subtitles/2/Stream.srt")
    );
    assert!(subtitle
        .request
        .header("authorization")
        .expect("subtitle auth")
        .contains(&format!("Token=\"{TOKEN}\"")));

    assert!(plan
        .request
        .url
        .starts_with(&format!("{base}/Videos/movie-1/stream?")));
    let query = query_map(&plan.request.url);
    assert_eq!(query_value(&query, "static").as_deref(), Some("true"));
    assert_eq!(
        query_value(&query, "mediaSourceId").as_deref(),
        Some("ver-1")
    );
    assert_eq!(
        query_value(&query, "playSessionId").as_deref(),
        Some("ps-direct")
    );
    assert_eq!(
        query_value(&query, "deviceId").as_deref(),
        Some("test-device")
    );
    assert!(query
        .iter()
        .all(|(key, _)| !key.to_ascii_lowercase().contains("token")
            && !key.eq_ignore_ascii_case("api_key")
            && !key.eq_ignore_ascii_case("apikey")));
    assert!(plan
        .request
        .header("authorization")
        .expect("plan auth")
        .contains(&format!("Token=\"{TOKEN}\"")));
    let debug_plan = format!("{:?}", plan.request);
    assert!(debug_plan.contains("<redacted>"));
    assert!(!debug_plan.contains(TOKEN));

    let compact = client
        .playback_plan(PlaybackRequest::direct("movie-1").with_media_source("ver-2"))
        .await
        .expect("compact direct plan");
    assert_eq!(compact.media_source_id, "ver-2");
    assert_eq!(compact.file_size_bytes, Some(999));
    assert_eq!(compact.container.as_deref(), Some("mp4"));
    assert_eq!(
        query_value(&query_map(&compact.request.url), "mediaSourceId").as_deref(),
        Some("ver-2")
    );
    assert_eq!(compact.audio_stream_index, None);
    let missing_version = client
        .playback_plan(PlaybackRequest::direct("movie-1").with_media_source("missing-version"))
        .await;
    assert_eq!(missing_version.err(), Some(MediaServerError::NotFound));
}

#[tokio::test]
async fn transcode_playback_plan_and_stop_session() {
    let extra: Handler = Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/Items/movie-1") => {
                FakeReply::Response(FakeResponse::json(200, detailed_movie_value()))
            }
            ("POST", "/jf/Items/movie-1/PlaybackInfo") => {
                assert!(auth_matches(request));
                let body = request.body_json();
                assert_eq!(body["EnableDirectPlay"], false);
                assert_eq!(body["EnableDirectStream"], false);
                assert_eq!(body["EnableTranscoding"], true);
                assert_eq!(body["AllowVideoStreamCopy"], false);
                assert_eq!(body["AllowAudioStreamCopy"], false);
                assert_eq!(body["MaxStreamingBitrate"], 2_000_000);
                assert_eq!(body["AudioStreamIndex"], 7);
                assert_eq!(body["SubtitleStreamIndex"], 3);
                let profile = &body["DeviceProfile"];
                assert_eq!(profile["MaxStreamingBitrate"], 2_000_000);
                let transcoding_profiles =
                    profile["TranscodingProfiles"].as_array().expect("profiles");
                let video_profile = transcoding_profiles
                    .iter()
                    .find(|entry| entry["Type"] == "Video")
                    .expect("video transcode profile");
                assert_eq!(video_profile["Protocol"], "hls");
                assert_eq!(video_profile["Container"], "ts");
                let video_codecs = video_profile["VideoCodec"].as_str().expect("video codec");
                assert!(video_codecs.contains("h264"));
                assert!(video_codecs.contains("hevc"));
                let audio_codecs = video_profile["AudioCodec"].as_str().expect("audio codec");
                assert!(audio_codecs.contains("aac"));
                assert!(audio_codecs.contains("ac3"));
                assert!(audio_codecs.contains("eac3"));
                let subtitle_profiles = profile["SubtitleProfiles"]
                    .as_array()
                    .expect("subtitle profiles");
                let subtitle_method = |format: &str| {
                    subtitle_profiles
                        .iter()
                        .find(|entry| entry["Format"] == format)
                        .and_then(|entry| entry["Method"].as_str())
                        .map(str::to_owned)
                };
                assert_eq!(subtitle_method("pgs").as_deref(), Some("Encode"));
                assert_eq!(subtitle_method("dvdsub").as_deref(), Some("Encode"));
                assert_eq!(subtitle_method("srt").as_deref(), Some("External"));
                assert_eq!(subtitle_method("ass").as_deref(), Some("External"));
                let conditions = profile["CodecProfiles"][0]["Conditions"]
                    .as_array()
                    .expect("conditions");
                assert!(conditions.iter().any(|condition| {
                    condition["Property"] == "Width" && condition["Value"] == "1280"
                }));
                assert!(conditions.iter().any(|condition| {
                    condition["Property"] == "Height" && condition["Value"] == "720"
                }));
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "PlaySessionId": "ps-hls",
                        "MediaSources": [
                            {
                                "Id": "ver-1",
                                "Name": "Transcoded Version",
                                "Container": "mkv",
                                "Size": 500_000u64,
                                "TranscodingContainer": "ts",
                                "TranscodingSubProtocol": "hls",
                                "SupportsTranscoding": true,
                                "TranscodingUrl": "/videos/movie-1/master.m3u8?PlaySessionId=ps-hls&VideoCodec=h264%2Chevc&ApiKey=fake-key&Tag=tag-1",
                                "DefaultAudioStreamIndex": 1,
                                "MediaStreams": [
                                    { "Type": "Video", "Index": 0, "Codec": "h264" },
                                    { "Type": "Audio", "Index": 1, "Codec": "aac" },
                                    { "Type": "Subtitle", "Index": 2, "Codec": "srt", "Language": "eng", "Title": "English", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": "/videos/movie-1/ver-1/Subtitles/2/subtitles.m3u8?api_key=fake-key&token=fake-token" }
                                ]
                            }
                        ]
                    }),
                ))
            }
            ("GET", "/jf/MediaSegments/movie-1") => {
                FakeReply::Response(FakeResponse::json(200, json!({ "Items": [] })))
            }
            ("DELETE", "/jf/Videos/ActiveEncodings") => {
                assert!(auth_matches(request));
                assert_eq!(request.query_param("deviceId"), Some("test-device"));
                assert_eq!(request.query_param("playSessionId"), Some("ps-hls"));
                FakeReply::Response(FakeResponse::empty(204))
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let server = TestServer::start(wrap_handler(extra)).await;
    let client = login_client(&server).await;
    let base = format!("{}/jf", server.base_url());

    let options = TranscodeOptions {
        max_bitrate_bps: Some(2_000_000),
        max_width: Some(1280),
        max_height: Some(720),
        audio_stream_index: Some(7),
        subtitle_stream_index: Some(3),
    };
    let plan = client
        .playback_plan(PlaybackRequest::transcode("movie-1", options))
        .await
        .expect("transcode plan");
    assert_eq!(plan.delivery, PlaybackDelivery::Hls);
    assert_eq!(plan.container.as_deref(), Some("ts"));
    assert_eq!(plan.file_size_bytes, Some(500_000));
    assert_eq!(plan.play_session_id, "ps-hls");
    assert_eq!(plan.media_source_id, "ver-1");
    assert_eq!(plan.audio_stream_index, Some(7));
    assert_eq!(plan.subtitle_stream_index, Some(3));
    assert_eq!(plan.intro, None);
    assert_eq!(plan.outro, None);
    assert!(plan
        .request
        .url
        .starts_with(&format!("{base}/videos/movie-1/master.m3u8?")));
    let query = query_map(&plan.request.url);
    assert_eq!(
        query_value(&query, "PlaySessionId").as_deref(),
        Some("ps-hls")
    );
    assert_eq!(
        query_value(&query, "VideoCodec").as_deref(),
        Some("h264,hevc")
    );
    assert_eq!(query_value(&query, "Tag").as_deref(), Some("tag-1"));
    for (key, _) in &query {
        let lower = key.to_ascii_lowercase();
        assert_ne!(lower, "apikey");
        assert_ne!(lower, "api_key");
        assert_ne!(lower, "token");
    }
    let subtitle = &plan.external_subtitles[0];
    assert_eq!(
        subtitle.request.url,
        format!("{base}/videos/movie-1/ver-1/Subtitles/2/subtitles.m3u8")
    );
    assert!(subtitle
        .request
        .header("authorization")
        .expect("subtitle auth")
        .contains(&format!("Token=\"{TOKEN}\"")));
    assert_eq!(plan.tracks.len(), 6);
    assert_eq!(plan.versions.len(), 2);

    client
        .stop_transcode_session(&plan.play_session_id)
        .await
        .expect("stop transcode");
}

#[tokio::test]
async fn playback_reporting_and_played_state_requests() {
    let extra: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/jf/Sessions/Playing")
                | ("POST", "/jf/Sessions/Playing/Progress")
                | ("POST", "/jf/Sessions/Playing/Stopped") => {
                    assert!(auth_matches(request));
                    FakeReply::Response(FakeResponse::empty(204))
                }
                ("POST", "/jf/UserPlayedItems/movie-1")
                | ("DELETE", "/jf/UserPlayedItems/movie-1") => {
                    assert!(auth_matches(request));
                    assert_eq!(request.query_param("userId"), Some(USER_ID));
                    FakeReply::Response(FakeResponse::json(200, json!({ "Played": true })))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(wrap_handler(extra)).await;
    let client = login_client(&server).await;

    let start_report = PlaybackReport {
        item_id: "movie-1".to_string(),
        media_source_id: Some("ver-1".to_string()),
        play_session_id: Some("ps-1".to_string()),
        position_ms: 12_345,
        is_paused: false,
        play_method: PlayMethod::DirectPlay,
        audio_stream_index: Some(1),
        subtitle_stream_index: Some(2),
    };
    client
        .report_playback_start(&start_report)
        .await
        .expect("start report");
    let progress_report = PlaybackReport {
        item_id: "movie-1".to_string(),
        media_source_id: Some("ver-1".to_string()),
        play_session_id: Some("ps-1".to_string()),
        position_ms: 60_000,
        is_paused: true,
        play_method: PlayMethod::Transcode,
        audio_stream_index: None,
        subtitle_stream_index: Some(2),
    };
    client
        .report_playback_progress(&progress_report)
        .await
        .expect("progress report");
    let stop_report = PlaybackReport {
        item_id: "movie-1".to_string(),
        media_source_id: Some("ver-1".to_string()),
        play_session_id: Some("ps-1".to_string()),
        position_ms: 90_000,
        is_paused: false,
        play_method: PlayMethod::DirectStream,
        audio_stream_index: None,
        subtitle_stream_index: None,
    };
    client
        .report_playback_stopped(&stop_report)
        .await
        .expect("stop report");
    client
        .set_played("movie-1", true, None)
        .await
        .expect("mark played");
    client
        .set_played("movie-1", false, None)
        .await
        .expect("mark unplayed");

    let recorded = server.take_recorded();
    let start = recorded
        .iter()
        .find(|request| request.path == "/jf/Sessions/Playing")
        .expect("start request");
    let start_body = start.body_json();
    assert_eq!(start_body["ItemId"], "movie-1");
    assert_eq!(start_body["MediaSourceId"], "ver-1");
    assert_eq!(start_body["PlaySessionId"], "ps-1");
    assert_eq!(start_body["PositionTicks"], 123_450_000i64);
    assert_eq!(start_body["IsPaused"], false);
    assert_eq!(start_body["PlayMethod"], "DirectPlay");
    assert_eq!(start_body["CanSeek"], true);
    assert_eq!(start_body["AudioStreamIndex"], 1);
    assert_eq!(start_body["SubtitleStreamIndex"], 2);
    assert!(!start
        .body
        .windows(TOKEN.len())
        .any(|window| window == TOKEN.as_bytes()));

    let progress = recorded
        .iter()
        .find(|request| request.path == "/jf/Sessions/Playing/Progress")
        .expect("progress request");
    let progress_body = progress.body_json();
    assert_eq!(progress_body["PositionTicks"], 600_000_000i64);
    assert_eq!(progress_body["IsPaused"], true);
    assert_eq!(progress_body["PlayMethod"], "Transcode");
    assert!(progress_body.get("AudioStreamIndex").is_none());
    assert_eq!(progress_body["SubtitleStreamIndex"], 2);

    let stopped = recorded
        .iter()
        .find(|request| request.path == "/jf/Sessions/Playing/Stopped")
        .expect("stopped request");
    let stopped_body = stopped.body_json();
    assert_eq!(stopped_body["PositionTicks"], 900_000_000i64);
    assert_eq!(stopped_body["Failed"], false);
    assert!(stopped_body.get("IsPaused").is_none());
    assert!(stopped_body.get("PlayMethod").is_none());

    let played = recorded
        .iter()
        .find(|request| request.method == "POST" && request.path == "/jf/UserPlayedItems/movie-1")
        .expect("played request");
    assert_eq!(played.query_param("userId"), Some(USER_ID));
    let unplayed = recorded
        .iter()
        .find(|request| request.method == "DELETE" && request.path == "/jf/UserPlayedItems/movie-1")
        .expect("unplayed request");
    assert_eq!(unplayed.query_param("userId"), Some(USER_ID));
    assert!(recorded
        .iter()
        .filter(|request| {
            request.path != "/jf/System/Info/Public"
                && request.path != "/jf/Users/AuthenticateByName"
        })
        .all(auth_matches));
    assert!(matches!(
        start.body_json().get("ItemId").and_then(Value::as_str),
        Some("movie-1")
    ));
}

impl From<FakeResponse> for FakeReply {
    fn from(response: FakeResponse) -> Self {
        Self::Response(response)
    }
}
