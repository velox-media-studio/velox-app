#![allow(clippy::field_reassign_with_default)]

use crate::common;

use common::{FakeReply, FakeResponse, Handler, RecordedRequest, TestServer};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use velox_mediaserver::{
    ClientOptions, ImageType, MediaServer, MediaServerError, PlaybackDelivery, PlaybackRequest,
    ServerKind, Session, TranscodeOptions,
};

fn public_info(name: &str, id: &str) -> Value {
    json!({
        "ProductName": "Jellyfin Server",
        "ServerName": name,
        "Version": "12.4.0",
        "Id": id
    })
}

fn auth_json(token: &str, user_id: &str, server_id: &str) -> Value {
    json!({
        "AccessToken": token,
        "ServerId": server_id,
        "User": {
            "Id": user_id,
            "Name": "demo",
            "Policy": { "EnableVideoPlaybackTranscoding": true }
        }
    })
}

fn wrap_jellyfin(extra: Handler) -> Handler {
    Arc::new(
        move |request| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/System/Info/Public") => {
                FakeReply::Response(FakeResponse::json(200, public_info("JF", "srv-jf")))
            }
            ("POST", "/jf/Users/AuthenticateByName") => FakeReply::Response(FakeResponse::json(
                200,
                auth_json("tok-jf", "user-jf", "srv-jf"),
            )),
            _ => extra(request),
        },
    )
}

async fn login_jf(server: &TestServer) -> Arc<dyn MediaServer> {
    let mut options = ClientOptions::default();
    options.device_id = "dev-jf".to_string();
    options.request_timeout = Duration::from_secs(3);
    let address = format!("{}/jf", server.base_url());
    velox_mediaserver::login(&address, "demo", "pw", &options)
        .await
        .expect("login")
}

async fn no_requests(server: &TestServer) -> bool {
    server.recorded().is_empty()
}

#[tokio::test]
async fn cross_origin_redirects_never_reach_other_server() {
    let target = TestServer::start(Arc::new(|_| {
        FakeReply::Response(FakeResponse::json(200, json!({ "unexpected": true })))
    }))
    .await;
    let target_base = target.base_url();
    let handler: Handler = Arc::new(move |request| {
        let path = request.path.as_str();
        let prefix = path
            .split('/')
            .nth(1)
            .map(|part| format!("/{part}"))
            .unwrap_or_default();
        let status = prefix
            .strip_prefix("/s")
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(302);
        match request.method.as_str() {
            "GET" if path.ends_with("/System/Info/Public") => {
                FakeReply::Response(FakeResponse::json(200, public_info("Attack", "srv-atk")))
            }
            "POST" if path.ends_with("/Users/AuthenticateByName") => {
                let body = request.body_json();
                if body["Username"] == "redirect-login" {
                    FakeReply::Response(FakeResponse::redirect(
                        status,
                        &format!("{target_base}/evil-login"),
                    ))
                } else {
                    FakeReply::Response(FakeResponse::json(
                        200,
                        auth_json("tok-atk", "user-atk", "srv-atk"),
                    ))
                }
            }
            "POST" if path.ends_with("/QuickConnect/Initiate") => FakeReply::Response(
                FakeResponse::redirect(status, &format!("{target_base}/evil-quick-connect")),
            ),
            "GET" if path.ends_with("/UserViews") => FakeReply::Response(FakeResponse::redirect(
                status,
                &format!("{target_base}/evil-views"),
            )),
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let attacker = TestServer::start(handler).await;
    let mut options = ClientOptions::default();
    options.device_id = "dev-redirect".to_string();
    options.request_timeout = Duration::from_secs(3);

    for status in [301u16, 302, 307, 308] {
        let base = format!("{}/s{status}", attacker.base_url());
        let info = velox_mediaserver::probe(&base, &options)
            .await
            .expect("probe");
        assert_eq!(info.kind, ServerKind::Jellyfin);

        let login = velox_mediaserver::login(&base, "redirect-login", "pw-body", &options).await;
        assert_eq!(login.err(), Some(MediaServerError::CrossOriginRedirect));

        let client = velox_mediaserver::connect(&base, &options)
            .await
            .expect("connect");
        client.login("demo", "pw").await.expect("local login");
        assert_eq!(
            client.list_libraries().await.err(),
            Some(MediaServerError::CrossOriginRedirect)
        );

        let quick = velox_mediaserver::connect(&base, &options)
            .await
            .expect("connect quick");
        assert_eq!(
            quick.quick_connect_begin().await.err(),
            Some(MediaServerError::CrossOriginRedirect)
        );
    }
    assert!(
        no_requests(&target).await,
        "target received cross-origin redirect requests"
    );
}

fn assert_public_probe_only(requests: &[RecordedRequest]) {
    assert_eq!(
        requests.len(),
        1,
        "expected exactly one public probe request"
    );
    let request = &requests[0];
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/System/Info/Public");
    assert!(request.header("authorization").is_none());
    assert!(request.header("x-emby-token").is_none());
    assert!(request.body.is_empty());
}

async fn assert_changed_address_blocks_credentials(
    product: &str,
    version: &str,
    expected_kind: ServerKind,
) {
    let server_id = "shared-server-id";
    let target_product = product.to_string();
    let target_version = version.to_string();
    let target_handler: Handler =
        Arc::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/System/Info/Public") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "ProductName": target_product,
                        "ServerName": "Target",
                        "Version": target_version,
                        "Id": "shared-server-id"
                    }),
                )),
                ("POST", "/Users/AuthenticateByName") => FakeReply::Response(FakeResponse::json(
                    200,
                    auth_json("target-token", "target-user", "shared-server-id"),
                )),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let target = TestServer::start(target_handler).await;
    let target_public = format!(
        "{}/System/Info/Public?api_key=redirect-secret-token",
        target.base_url()
    );
    let redirect_handler: Handler = Arc::new(move |request| {
        if request.method == "GET" && request.path == "/System/Info/Public" {
            FakeReply::Response(FakeResponse::redirect(302, &target_public))
        } else {
            FakeReply::Response(FakeResponse::empty(404))
        }
    });
    let first = TestServer::start(redirect_handler).await;
    let address = first.base_url();
    let mut options = ClientOptions::default();
    options.device_id = "dev-address-change".to_string();
    options.request_timeout = Duration::from_secs(3);

    let info = velox_mediaserver::probe(&address, &options)
        .await
        .expect("probe follows redirect");
    assert_eq!(info.kind, expected_kind);
    assert_eq!(info.server_id, server_id);
    assert_eq!(info.base_url, target.base_url());
    assert!(info.host_changed);
    assert_public_probe_only(&target.take_recorded());

    let expected_changed = MediaServerError::AddressChanged {
        base_url: target.base_url(),
    };

    let login_error = velox_mediaserver::login(&address, "demo", "pw-secret", &options)
        .await
        .err()
        .expect("login rejected");
    assert_eq!(login_error, expected_changed);
    assert!(!login_error.to_string().contains("redirect-secret-token"));
    assert_public_probe_only(&target.take_recorded());

    let connect_error = velox_mediaserver::connect(&address, &options)
        .await
        .err()
        .expect("connect rejected");
    assert_eq!(connect_error, expected_changed);
    assert_public_probe_only(&target.take_recorded());

    let session = Session {
        server_id: server_id.to_string(),
        user_id: "target-user".to_string(),
        username: "demo".to_string(),
        token: "saved-secret-token".to_string(),
        device_id: "saved-device".to_string(),
        base_url: first.base_url(),
    };
    let resume_error = velox_mediaserver::resume(session, &options)
        .await
        .err()
        .expect("resume rejected");
    assert_eq!(resume_error, expected_changed);
    assert!(!resume_error.to_string().contains("saved-secret-token"));
    assert_public_probe_only(&target.take_recorded());

    let client = velox_mediaserver::login(&target.base_url(), "demo", "pw-secret", &options)
        .await
        .expect("relogin with new address");
    let session = client.session().expect("session after relogin");
    assert_eq!(session.server_id, server_id);
    assert_eq!(session.base_url, target.base_url());
    assert_eq!(session.token, "target-token");
}

#[tokio::test]
async fn changed_address_blocks_credentials_for_jellyfin_and_emby() {
    assert_changed_address_blocks_credentials("Jellyfin Server", "12.4.0", ServerKind::Jellyfin)
        .await;
    assert_changed_address_blocks_credentials("Emby Server", "4.9.0", ServerKind::Emby).await;
}

#[tokio::test]
async fn probe_rejects_https_to_http_redirect() {
    let target = TestServer::start(Arc::new(|_| {
        FakeReply::Response(FakeResponse::json(200, public_info("Target", "srv-target")))
    }))
    .await;
    let target_url = format!("{}/System/Info/Public", target.base_url());
    let handler: Handler = Arc::new(move |request| {
        if request.path == "/System/Info/Public" {
            FakeReply::Response(FakeResponse::redirect(302, &target_url))
        } else {
            FakeReply::Response(FakeResponse::empty(404))
        }
    });
    let secure = TestServer::start_tls(handler).await;
    let mut options = ClientOptions::default();
    options.device_id = "dev-downgrade".to_string();
    options.allow_invalid_certs = true;
    options.request_timeout = Duration::from_secs(3);
    assert_eq!(
        velox_mediaserver::probe(&secure.secure_url(), &options)
            .await
            .err(),
        Some(MediaServerError::InsecureRedirect)
    );
    assert!(no_requests(&target).await);
}

#[tokio::test]
async fn probe_reports_final_url_and_blocks_changed_address() {
    let target_handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/System/Info/Public") => {
                    assert!(request.header("referer").is_none());
                    FakeReply::Response(FakeResponse::json(
                        200,
                        public_info("Final Server", "srv-final"),
                    ))
                }
                ("POST", "/Users/AuthenticateByName") => {
                    assert!(request.header("referer").is_none());
                    FakeReply::Response(FakeResponse::json(
                        200,
                        auth_json("tok-final", "user-final", "srv-final"),
                    ))
                }
                ("GET", "/UserViews") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({ "Items": [{ "Id": "lib-final", "Name": "Final Library" }] }),
                )),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let target = TestServer::start(target_handler).await;
    let target_public = format!("{}/System/Info/Public", target.base_url());
    let redirect_handler: Handler = Arc::new(move |request| {
        if request.path == "/entry/System/Info/Public" {
            FakeReply::Response(FakeResponse::redirect(302, &target_public))
        } else {
            FakeReply::Response(FakeResponse::empty(404))
        }
    });
    let entry = TestServer::start(redirect_handler).await;
    let address = format!("{}/entry", entry.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "dev-a2".to_string();
    options.request_timeout = Duration::from_secs(3);

    let info = velox_mediaserver::probe(&address, &options)
        .await
        .expect("probe");
    assert_eq!(info.name, "Final Server");
    assert_eq!(info.base_url, target.base_url());
    assert!(info.host_changed);
    assert!(!info.encrypted);

    let direct = velox_mediaserver::probe(&target.base_url(), &options)
        .await
        .expect("direct probe");
    assert!(!direct.host_changed);

    let expected_changed = MediaServerError::AddressChanged {
        base_url: target.base_url(),
    };
    let denied_login = velox_mediaserver::login(&address, "demo", "pw-secret", &options).await;
    assert_eq!(denied_login.err(), Some(expected_changed.clone()));
    let denied_connect = velox_mediaserver::connect(&address, &options).await;
    assert_eq!(denied_connect.err(), Some(expected_changed));

    let client = velox_mediaserver::connect(&target.base_url(), &options)
        .await
        .expect("connect final");
    let session = client
        .login("demo", "pw")
        .await
        .expect("login on final host");
    assert_eq!(session.base_url, target.base_url());
    let libraries = client.list_libraries().await.expect("libraries");
    assert_eq!(libraries.libraries[0].name, "Final Library");

    let entry_requests = entry.recorded();
    assert_eq!(entry_requests.len(), 3);
    assert!(entry_requests
        .iter()
        .all(|request| request.path == "/entry/System/Info/Public"));
    let target_paths: Vec<String> = target
        .recorded()
        .into_iter()
        .map(|request| request.path)
        .collect();
    assert!(target_paths
        .iter()
        .any(|path| path == "/System/Info/Public"));
    assert!(target_paths
        .iter()
        .any(|path| path == "/Users/AuthenticateByName"));
    assert!(target_paths.iter().any(|path| path == "/UserViews"));
}

#[tokio::test]
async fn local_implicit_scheme_falls_back_and_resume_uses_stored_base_url() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/System/Info/Public") => {
                    FakeReply::Response(FakeResponse::json(200, public_info("Local", "srv-local")))
                }
                ("POST", "/jf/Users/AuthenticateByName") => FakeReply::Response(
                    FakeResponse::json(200, auth_json("tok-local", "user-local", "srv-local")),
                ),
                ("GET", "/jf/Users/Me") => FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "Id": "user-local",
                        "Name": "demo",
                        "Policy": { "EnableVideoPlaybackTranscoding": true }
                    }),
                )),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("127.0.0.1:{}/jf", server.port());
    let mut options = ClientOptions::default();
    options.device_id = "dev-local".to_string();
    options.request_timeout = Duration::from_secs(3);

    let info = velox_mediaserver::probe(&address, &options)
        .await
        .expect("probe local");
    assert_eq!(info.base_url, format!("{}/jf", server.base_url()));
    assert!(!info.encrypted);
    assert!(!info.host_changed);

    let client = velox_mediaserver::login(&address, "demo", "pw", &options)
        .await
        .expect("login local");
    let session = client.session().expect("session");
    let expected_base = format!("{}/jf", server.base_url());
    assert_eq!(session.base_url, expected_base);

    server.take_recorded();
    let resumed = velox_mediaserver::resume(session, &options)
        .await
        .expect("resume stored base");
    let resumed_requests = server.take_recorded();
    assert_eq!(resumed_requests.len(), 2);
    assert_eq!(resumed_requests[0].path, "/jf/System/Info/Public");
    assert_eq!(resumed_requests[1].path, "/jf/Users/Me");
    assert!(resumed.session().is_some());
}

#[tokio::test]
async fn foreign_absolute_urls_keep_query_and_drop_headers() {
    let foreign = TestServer::start(Arc::new(|_| {
        FakeReply::Response(FakeResponse::json(200, json!({ "unexpected": true })))
    }))
    .await;
    let foreign_base = foreign.base_url();
    let handler_base = foreign_base.clone();
    let handler = wrap_jellyfin(Arc::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/Items/movie_1") => FakeReply::Response(FakeResponse::json(
                200,
                json!({
                    "Id": "movie_1", "Name": "Foreign Links", "Type": "Movie",
                    "RunTimeTicks": 600_000_000i64,
                    "MediaSources": [{
                        "Id": "ver_1", "Container": "mkv", "Size": 1000,
                        "MediaStreams": [
                            { "Type": "Video", "Index": 0, "Codec": "h264" },
                            { "Type": "Audio", "Index": 1, "Codec": "aac" }
                        ]
                    }]
                }),
            )),
            ("POST", "/jf/Items/movie_1/PlaybackInfo") => {
                let transcoding = format!(
                "{handler_base}/signed/master.m3u8?api_key=fake-key&token=fake-token&Tag=signed"
            );
                let delivery = format!("{handler_base}/signed/sub.srt?api_key=fake-key&sig=keep");
                FakeReply::Response(FakeResponse::json(
                    200,
                    json!({
                        "PlaySessionId": "ps-foreign",
                        "MediaSources": [{
                            "Id": "ver_1", "Container": "mkv", "Size": 1000,
                            "TranscodingContainer": "ts",
                            "TranscodingUrl": transcoding,
                            "SupportsTranscoding": true,
                            "MediaStreams": [
                                { "Type": "Video", "Index": 0, "Codec": "h264" },
                                { "Type": "Audio", "Index": 1, "Codec": "aac" },
                                { "Type": "Subtitle", "Index": 2, "Codec": "srt", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": delivery }
                            ]
                        }]
                    }),
                ))
            }
            ("GET", "/jf/MediaSegments/movie_1") => {
                FakeReply::Response(FakeResponse::json(200, json!({ "Items": [] })))
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    }));
    let server = TestServer::start(handler).await;
    let client = login_jf(&server).await;
    let plan = client
        .playback_plan(PlaybackRequest::transcode(
            "movie_1",
            TranscodeOptions::default(),
        ))
        .await
        .expect("plan");
    assert_eq!(plan.delivery, PlaybackDelivery::Hls);
    let expected_transcode =
        format!("{foreign_base}/signed/master.m3u8?api_key=fake-key&token=fake-token&Tag=signed");
    assert_eq!(plan.request.url, expected_transcode);
    assert!(plan.request.headers.is_empty());
    let expected_subtitle = format!("{foreign_base}/signed/sub.srt?api_key=fake-key&sig=keep");
    assert_eq!(plan.external_subtitles.len(), 1);
    assert_eq!(plan.external_subtitles[0].request.url, expected_subtitle);
    assert!(plan.external_subtitles[0].request.headers.is_empty());
    assert!(no_requests(&foreign).await);
    let debug = format!("{plan:?}");
    assert!(!debug.contains("fake-key"));
    assert!(!debug.contains("fake-token"));
    let json = serde_json::to_string(&plan).expect("serialize plan");
    assert!(!json.contains("fake-key"));
    assert!(!json.contains("fake-token"));
}

#[tokio::test]
async fn track_delivery_url_is_redacted_in_debug_and_json() {
    let handler = wrap_jellyfin(Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/Items/movie_1") => FakeReply::Response(FakeResponse::json(
                200,
                json!({
                    "Id": "movie_1", "Name": "Redaction", "Type": "Movie",
                    "RunTimeTicks": 600_000_000i64,
                    "MediaSources": [{
                        "Id": "ver_1", "Container": "mkv", "Size": 1000,
                        "MediaStreams": [
                            { "Type": "Video", "Index": 0, "Codec": "h264" },
                            { "Type": "Audio", "Index": 1, "Codec": "aac" },
                            { "Type": "Subtitle", "Index": 2, "Codec": "srt", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": "/jf/Videos/movie_1/ver_1/Subtitles/2/Stream.srt?api_key=fake-key" }
                        ]
                    }]
                }),
            )),
            ("POST", "/jf/Items/movie_1/PlaybackInfo") => FakeReply::Response(FakeResponse::json(
                200,
                json!({
                    "PlaySessionId": "ps-redact",
                    "MediaSources": [{
                        "Id": "ver_1", "Container": "mkv", "Size": 1000,
                        "TranscodingContainer": "ts",
                        "TranscodingUrl": "/jf/videos/movie_1/master.m3u8?ApiKey=fake-key",
                        "SupportsTranscoding": true,
                        "MediaStreams": [
                            { "Type": "Video", "Index": 0, "Codec": "h264" },
                            { "Type": "Audio", "Index": 1, "Codec": "aac" },
                            { "Type": "Subtitle", "Index": 2, "Codec": "srt", "IsExternal": true, "IsTextSubtitleStream": true, "DeliveryUrl": "/jf/Videos/movie_1/ver_1/Subtitles/2/Stream.srt?api_key=fake-key" }
                        ]
                    }]
                }),
            )),
            ("GET", "/jf/MediaSegments/movie_1") => {
                FakeReply::Response(FakeResponse::json(200, json!({ "Items": [] })))
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    }));
    let server = TestServer::start(handler).await;
    let client = login_jf(&server).await;
    let item = client.get_item("movie_1").await.expect("item");
    let version = item.versions[0].clone();
    let track = version
        .tracks
        .iter()
        .find(|track| track.kind == velox_mediaserver::TrackKind::Subtitle)
        .expect("subtitle track")
        .clone();
    for (label, debug, serialized) in [
        (
            "item",
            format!("{item:?}"),
            serde_json::to_string(&item).expect("item json"),
        ),
        (
            "version",
            format!("{version:?}"),
            serde_json::to_string(&version).expect("version json"),
        ),
        (
            "track",
            format!("{track:?}"),
            serde_json::to_string(&track).expect("track json"),
        ),
    ] {
        assert!(!debug.contains("fake-key"), "{label} debug leaked");
        assert!(!serialized.contains("fake-key"), "{label} json leaked");
        assert!(
            !debug.contains("delivery_url"),
            "{label} debug exposed field"
        );
        assert!(
            !serialized.contains("delivery_url"),
            "{label} json exposed field"
        );
    }

    let plan = client
        .playback_plan(PlaybackRequest::transcode(
            "movie_1",
            TranscodeOptions::default(),
        ))
        .await
        .expect("plan");
    let debug = format!("{plan:?}");
    let serialized = serde_json::to_string(&plan).expect("plan json");
    for text in [debug, serialized] {
        assert!(!text.contains("fake-key"));
        assert!(!text.contains("fake-token"));
        assert!(!text.contains("delivery_url"));
    }
    assert!(!plan.request.url.contains("fake-key"));
    assert!(!plan.external_subtitles[0].request.url.contains("fake-key"));
}

#[tokio::test]
async fn network_error_url_containing_certificate_is_not_cert_error() {
    let handler: Handler = Arc::new(|request| {
        if request.path.contains("certificate") {
            FakeReply::Disconnect
        } else {
            FakeReply::Response(FakeResponse::empty(404))
        }
    });
    let server = TestServer::start(handler).await;
    let mut options = ClientOptions::default();
    options.device_id = "dev-cert-word".to_string();
    options.connect_timeout = Duration::from_millis(500);
    options.request_timeout = Duration::from_millis(500);
    let error = velox_mediaserver::probe(&format!("{}/certificate", server.base_url()), &options)
        .await
        .err();
    assert_eq!(error, Some(MediaServerError::Connection));
}

#[tokio::test]
async fn ids_are_path_segment_encoded_and_dots_rejected() {
    let handler = wrap_jellyfin(Arc::new(|request| {
        if request.method == "GET" && request.path.starts_with("/jf/Items/") {
            assert_eq!(request.path, "/jf/Items/ver_2%2Fbeta");
            FakeReply::Response(FakeResponse::json(
                200,
                json!({ "Id": "ver_2/beta", "Name": "Encoded", "Type": "Movie" }),
            ))
        } else {
            FakeReply::Response(FakeResponse::empty(404))
        }
    }));
    let server = TestServer::start(handler).await;
    let client = login_jf(&server).await;
    let before = server.take_recorded().len();

    let item = client.get_item("ver_2/beta").await.expect("encoded id");
    assert_eq!(item.id, "ver_2/beta");
    let image = client
        .image_request("a b/c", ImageType::Primary, None, None, None)
        .expect("encoded image");
    assert_eq!(
        image.url,
        format!("{}/jf/Items/a%20b%2Fc/Images/Primary", server.base_url())
    );
    let underscore = client
        .image_request("ver_2", ImageType::Primary, None, None, None)
        .expect("underscore id");
    assert_eq!(
        underscore.url,
        format!("{}/jf/Items/ver_2/Images/Primary", server.base_url())
    );

    let before_invalid = server.recorded().len();
    for bad in ["", ".", ".."] {
        assert_eq!(
            client.get_item(bad).await.err(),
            Some(MediaServerError::InvalidIdentifier)
        );
        assert_eq!(
            client
                .image_request(bad, ImageType::Primary, None, None, None)
                .err(),
            Some(MediaServerError::InvalidIdentifier)
        );
    }
    assert_eq!(server.recorded().len(), before_invalid);
    let _ = before;
}
