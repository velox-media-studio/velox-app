#![allow(clippy::field_reassign_with_default)]

use crate::common;

use common::{FakeReply, FakeResponse, Handler, RecordedRequest, TestServer};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use velox_mediaserver::{
    ClientOptions, ImageType, MediaServerError, QuickConnectStatus, ServerKind, Session,
};

fn public_info(product: &str, name: &str, version: &str, id: &str) -> serde_json::Value {
    json!({
        "ProductName": product,
        "ServerName": name,
        "Version": version,
        "Id": id,
        "LocalAddress": "http://10.0.0.10:8096",
        "OperatingSystem": "TestOS",
        "StartupWizardCompleted": true,
        "UnknownFutureField": { "nested": [1, 2, 3] }
    })
}

fn auth_result(token: &str, user_id: &str, username: &str, server_id: &str) -> serde_json::Value {
    json!({
        "AccessToken": token,
        "ServerId": server_id,
        "User": {
            "Id": user_id,
            "Name": username,
            "ServerId": server_id,
            "Policy": { "EnableVideoPlaybackTranscoding": true },
            "UnknownUserField": true
        },
        "SessionInfo": { "Id": "session-1" },
        "UnknownTopLevelField": "ignored"
    })
}

fn ok_json(value: serde_json::Value) -> FakeReply {
    FakeReply::Response(FakeResponse::json(200, value))
}

fn auth_header_has_token(request: &RecordedRequest, token: &str) -> bool {
    request
        .header("authorization")
        .map(|value| value.contains(&format!("Token=\"{token}\"")))
        .unwrap_or(false)
}

#[tokio::test]
async fn probe_subpath_login_logout_and_redaction() {
    let server_state = Arc::new(Mutex::new(false));
    let state_for_handler = Arc::clone(&server_state);
    let handler: Handler = Arc::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jellyfin/System/Info/Public") => ok_json(public_info(
                "Jellyfin Server",
                "Test Jellyfin",
                "12.4.0",
                "srv-1",
            )),
            ("POST", "/jellyfin/Users/AuthenticateByName") => {
                let body = request.body_json();
                assert_eq!(body["Username"], "demo");
                assert_eq!(body["Pw"], "pw-123");
                let auth = request.header("authorization").expect("auth header");
                assert!(auth.starts_with("MediaBrowser "));
                assert!(!auth.contains("Token="));
                assert!(auth.contains("Client=\"Velox\""));
                assert!(auth.contains("Device=\"Velox%20Test%2C%20%22%E4%B8%AD%E6%96%87%22\""));
                assert!(auth.contains("DeviceId=\"device-1\""));
                assert!(auth.contains("Version=\"9.9.9\""));
                ok_json(auth_result("tok-123", "user-1", "demo", "srv-1"))
            }
            ("GET", "/jellyfin/UserViews") => {
                if !auth_header_has_token(request, "tok-123") {
                    FakeReply::Response(FakeResponse::empty(401))
                } else {
                    assert_eq!(request.query_param("userId"), Some("user-1"));
                    ok_json(json!({
                        "Items": [
                            { "Id": "lib-1", "Name": "Movies", "CollectionType": "movies", "ImageTags": { "Primary": "libtag" } },
                            { "Id": "lib-2", "Name": "Odd Library", "CollectionType": "FutureCollection" },
                            { "Name": "Broken" },
                            "not-an-object"
                        ],
                        "TotalRecordCount": 4,
                        "StartIndex": 0
                    }))
                }
            }
            ("GET", "/jellyfin/Users/Me") => {
                if auth_header_has_token(request, "tok-123") {
                    ok_json(json!({
                        "Id": "user-1",
                        "Name": "demo",
                        "Policy": { "EnableVideoPlaybackTranscoding": true }
                    }))
                } else {
                    FakeReply::Response(FakeResponse::empty(401))
                }
            }
            ("POST", "/jellyfin/Sessions/Logout") => {
                if auth_header_has_token(request, "tok-123") {
                    *state_for_handler.lock().expect("state") = true;
                    FakeReply::Response(FakeResponse::empty(204))
                } else {
                    FakeReply::Response(FakeResponse::empty(401))
                }
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let server = TestServer::start(handler).await;
    let address = format!("{}/jellyfin/", server.base_url());
    let mut options = ClientOptions::default();
    options.device_name = "Velox Test, \"中文\"".to_string();
    options.device_id = "device-1".to_string();
    options.client_version = "9.9.9".to_string();
    options.request_timeout = Duration::from_secs(5);

    // No scheme is supplied; the client must try HTTPS, then fall back to HTTP.
    let info = velox_mediaserver::probe(&address, &options)
        .await
        .expect("probe");
    assert_eq!(info.kind, ServerKind::Jellyfin);
    assert_eq!(info.name, "Test Jellyfin");
    assert_eq!(info.version, "12.4.0");
    assert_eq!(info.server_id, "srv-1");
    assert_eq!(info.base_url, format!("{}/jellyfin", server.base_url()));
    assert!(!info.encrypted);
    assert!(!info.host_changed);

    let server_client = velox_mediaserver::login(&address, "demo", "pw-123", &options)
        .await
        .expect("login");
    let session = server_client.session().expect("session");
    assert_eq!(session.server_id, "srv-1");
    assert_eq!(session.user_id, "user-1");
    assert_eq!(session.username, "demo");
    assert_eq!(session.token, "tok-123");
    assert_eq!(session.device_id, "device-1");
    assert_eq!(session.base_url, format!("{}/jellyfin", server.base_url()));
    let debug_session = format!("{session:?}");
    assert!(debug_session.contains("<redacted>"));
    assert!(!debug_session.contains("tok-123"));
    assert!(server_client.capabilities().quick_connect);
    assert!(server_client.capabilities().transcoding);

    // Session serialization keeps all keychain fields but Debug masks the token.
    let serialized = serde_json::to_string(&session).expect("serialize session");
    assert!(serialized.contains("tok-123"));
    let restored: Session = serde_json::from_str(&serialized).expect("deserialize session");
    assert_eq!(restored, session);
    let resumed = velox_mediaserver::resume(restored, &options)
        .await
        .expect("resume");
    assert_eq!(
        resumed.session().map(|s| s.token),
        Some("tok-123".to_string())
    );

    let libraries = server_client.list_libraries().await.expect("libraries");
    assert_eq!(libraries.libraries.len(), 2);
    assert_eq!(libraries.skipped, 2);
    assert_eq!(libraries.libraries[0].name, "Movies");
    assert_eq!(
        libraries.libraries[0].primary_image_tag.as_deref(),
        Some("libtag")
    );
    assert!(libraries.libraries[1].collection_type == velox_mediaserver::CollectionKind::Unknown);

    server_client.logout().await.expect("logout");
    assert!(server_client.session().is_none());
    assert!(storage_flag(&server_state));
    let error = server_client
        .list_libraries()
        .await
        .expect_err("session cleared");
    assert_eq!(error, MediaServerError::NotAuthenticated);
}

fn storage_flag(state: &Arc<Mutex<bool>>) -> bool {
    *state.lock().expect("state")
}

#[tokio::test]
async fn wrong_credentials_expired_token_and_error_classification() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jellyfin/System/Info/Public") => {
                    ok_json(public_info("Jellyfin Server", "Errors", "12.4.0", "srv-e"))
                }
                ("POST", "/jellyfin/Users/AuthenticateByName") => {
                    let body = request.body_json();
                    if body["Pw"] == "correct" {
                        ok_json(auth_result("expired-token", "user-e", "demo", "srv-e"))
                    } else {
                        FakeReply::Response(FakeResponse::text(401, "unauthorized"))
                    }
                }
                ("GET", "/jellyfin/UserViews") => FakeReply::Response(FakeResponse::empty(401)),
                ("GET", "/jellyfin/Items") => {
                    if !auth_header_has_token(request, "expired-token") {
                        FakeReply::Response(FakeResponse::empty(401))
                    } else {
                        match request.query_param("parentId") {
                            Some("forbidden") => FakeReply::Response(FakeResponse::empty(403)),
                            Some("missing") => FakeReply::Response(FakeResponse::empty(404)),
                            Some("server-error") => FakeReply::Response(FakeResponse::empty(500)),
                            Some("invalid-json") => {
                                FakeReply::Response(FakeResponse::text(200, "not json"))
                            }
                            _ => ok_json(
                                json!({ "Items": [], "TotalRecordCount": 0, "StartIndex": 0 }),
                            ),
                        }
                    }
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("{}/jellyfin", server.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "device-err".to_string();
    options.request_timeout = Duration::from_secs(5);

    let wrong = velox_mediaserver::login(&address, "demo", "wrong-secret-value", &options).await;
    let wrong_error = wrong.err().expect("wrong credentials error");
    assert_eq!(wrong_error, MediaServerError::InvalidCredentials);
    assert!(!wrong_error.to_string().contains("wrong-secret-value"));
    assert!(!format!("{wrong_error:?}").contains("wrong-secret-value"));

    let client = velox_mediaserver::login(&address, "demo", "correct", &options)
        .await
        .expect("login");
    let error = client.list_libraries().await.expect_err("expired token");
    assert_eq!(error, MediaServerError::NotAuthenticated);
    assert!(!error.to_string().contains("expired-token"));

    let mut query = velox_mediaserver::ItemQuery::default();
    query.parent_id = Some("forbidden".to_string());
    assert_eq!(
        client.list_items(&query).await.expect_err("forbidden"),
        MediaServerError::Forbidden
    );
    query.parent_id = Some("missing".to_string());
    assert_eq!(
        client.list_items(&query).await.expect_err("missing"),
        MediaServerError::NotFound
    );
    query.parent_id = Some("server-error".to_string());
    assert_eq!(
        client.list_items(&query).await.expect_err("server error"),
        MediaServerError::Server { status: 500 }
    );
    query.parent_id = Some("invalid-json".to_string());
    assert_eq!(
        client.list_items(&query).await.expect_err("invalid json"),
        MediaServerError::InvalidResponse
    );
}

#[tokio::test]
async fn emby_auth_header_paths_and_capabilities() {
    let handler: Handler = Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/emby/System/Info/Public") => {
                ok_json(public_info("Emby Server", "Test Emby", "4.9.0", "emby-srv"))
            }
            ("POST", "/emby/Users/AuthenticateByName") => {
                let auth = request.header("authorization").expect("auth");
                assert!(auth.starts_with("Emby "));
                assert!(auth.contains("Client=\"Velox\""));
                assert!(!auth.contains("Token="));
                assert!(request.header("x-emby-token").is_none());
                ok_json(auth_result("emby-token", "emby-user", "demo", "emby-srv"))
            }
            ("GET", "/emby/Users/emby-user/Views") => {
                let auth = request.header("authorization").expect("auth");
                assert!(auth.starts_with("Emby "));
                assert!(auth.contains("UserId=\"emby-user\""));
                assert_eq!(request.header("x-emby-token"), Some("emby-token"));
                assert_eq!(request.query_param("IncludeExternalContent"), Some("true"));
                ok_json(
                    json!({ "Items": [{ "Id": "lib-e", "Name": "Shows", "CollectionType": "tvshows" }] }),
                )
            }
            ("GET", "/emby/Users/emby-user/Items/Resume") => {
                assert_eq!(request.query_param("StartIndex"), Some("2"));
                assert_eq!(request.query_param("Limit"), Some("10"));
                ok_json(json!({ "Items": [], "TotalRecordCount": 0, "StartIndex": 2 }))
            }
            ("GET", "/emby/Users/emby-user/Items/Latest") => {
                assert_eq!(request.query_param("ParentId"), Some("lib-e"));
                assert_eq!(request.query_param("Limit"), Some("4"));
                ok_json(json!([{ "Id": "latest-e", "Name": "Newest", "Type": "Movie" }]))
            }
            ("POST", "/emby/Users/emby-user/PlayedItems/item-e") => {
                assert_eq!(request.header("x-emby-token"), Some("emby-token"));
                FakeReply::Response(FakeResponse::json(200, json!({ "Played": true })))
            }
            ("DELETE", "/emby/Users/emby-user/PlayedItems/item-e") => {
                assert_eq!(request.header("x-emby-token"), Some("emby-token"));
                FakeReply::Response(FakeResponse::json(200, json!({ "Played": false })))
            }
            ("DELETE", "/emby/Videos/ActiveEncodings") => {
                assert_eq!(request.query_param("DeviceId"), Some("emby-device"));
                assert_eq!(request.query_param("PlaySessionId"), Some("ps-e"));
                FakeReply::Response(FakeResponse::empty(204))
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    });
    let server = TestServer::start(handler).await;
    let address = format!("{}/emby", server.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "emby-device".to_string();
    options.request_timeout = Duration::from_secs(5);

    let info = velox_mediaserver::probe(&address, &options)
        .await
        .expect("probe emby");
    assert_eq!(info.kind, ServerKind::Emby);
    let client = velox_mediaserver::login(&address, "demo", "pw", &options)
        .await
        .expect("login emby");
    assert!(!client.capabilities().quick_connect);
    assert!(client.capabilities().transcoding);
    assert_eq!(
        client.quick_connect_begin().await.err(),
        Some(MediaServerError::Unsupported)
    );

    let libraries = client.list_libraries().await.expect("emby libraries");
    assert_eq!(libraries.libraries[0].name, "Shows");
    let resume = client.list_resume(2, 10).await.expect("resume");
    assert_eq!(resume.start_index, 2);
    let latest = client.list_latest(Some("lib-e"), 4).await.expect("latest");
    assert_eq!(latest.items[0].id, "latest-e");
    client
        .set_played("item-e", true, None)
        .await
        .expect("played");
    client
        .set_played("item-e", false, None)
        .await
        .expect("unplayed");
    client
        .stop_transcode_session("ps-e")
        .await
        .expect("stop transcode");
}

#[tokio::test]
async fn quick_connect_full_flow_cancel_and_expiry() {
    #[derive(Default)]
    struct QuickState {
        initiated: u32,
        polls: u32,
    }
    let state = Arc::new(Mutex::new(QuickState::default()));
    let state_handler = Arc::clone(&state);
    let handler: Handler =
        Arc::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jellyfin/System/Info/Public") => {
                    ok_json(public_info("Jellyfin Server", "Quick", "12.4.0", "srv-q"))
                }
                ("POST", "/jellyfin/QuickConnect/Initiate") => {
                    let mut guard = state_handler.lock().expect("state");
                    guard.initiated += 1;
                    let (code, secret) = match guard.initiated {
                        1 => ("ABC123", "sec-1"),
                        2 => ("CAN123", "sec-cancel"),
                        _ => ("EXP123", "sec-expired"),
                    };
                    ok_json(json!({
                        "Code": code,
                        "Secret": secret,
                        "Authenticated": false,
                        "DeviceId": "device-q",
                        "Extra": 1
                    }))
                }
                ("GET", "/jellyfin/QuickConnect/Connect") => {
                    let secret = request.query_param("secret").unwrap_or("");
                    match secret {
                        "sec-1" => {
                            let mut guard = state_handler.lock().expect("state");
                            guard.polls += 1;
                            let authenticated = guard.polls >= 2;
                            ok_json(json!({ "Authenticated": authenticated, "Secret": secret }))
                        }
                        "sec-expired" => FakeReply::Response(FakeResponse::empty(404)),
                        "sec-cancel" => panic!("cancelled challenge must not be polled"),
                        _ => FakeReply::Response(FakeResponse::empty(404)),
                    }
                }
                ("POST", "/jellyfin/Users/AuthenticateWithQuickConnect") => {
                    assert_eq!(request.body_json()["Secret"], "sec-1");
                    let auth = request.header("authorization").expect("auth");
                    assert!(auth.starts_with("MediaBrowser "));
                    assert!(!auth.contains("Token="));
                    ok_json(auth_result("qc-token", "qc-user", "demo", "srv-q"))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("{}/jellyfin", server.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "device-q".to_string();
    options.request_timeout = Duration::from_secs(5);
    options.quick_connect_timeout = Duration::from_secs(30);

    let client = velox_mediaserver::connect(&address, &options)
        .await
        .expect("connect");
    let challenge = client.quick_connect_begin().await.expect("begin");
    assert_eq!(challenge.code, "ABC123");
    let debug = format!("{challenge:?}");
    assert!(debug.contains("<redacted>"));
    assert!(!debug.contains("sec-1"));
    assert_eq!(
        client.quick_connect_poll(&challenge).await.expect("poll 1"),
        QuickConnectStatus::Pending
    );
    let authorized = client.quick_connect_poll(&challenge).await.expect("poll 2");
    match authorized {
        QuickConnectStatus::Authorized(session) => {
            assert_eq!(session.token, "qc-token");
            assert_eq!(session.user_id, "qc-user");
        }
        other => panic!("expected authorized, got {other:?}"),
    }
    assert_eq!(
        client.session().map(|s| s.token),
        Some("qc-token".to_string())
    );

    let cancel_challenge = client.quick_connect_begin().await.expect("begin cancel");
    assert_eq!(cancel_challenge.code, "CAN123");
    client.quick_connect_cancel(&cancel_challenge);
    assert_eq!(
        client
            .quick_connect_poll(&cancel_challenge)
            .await
            .expect("poll cancelled"),
        QuickConnectStatus::Cancelled
    );

    let expired_challenge = client.quick_connect_begin().await.expect("begin expired");
    assert_eq!(expired_challenge.code, "EXP123");
    assert_eq!(
        client
            .quick_connect_poll(&expired_challenge)
            .await
            .expect("poll expired"),
        QuickConnectStatus::Expired
    );

    // Local expiry deadline also expires without polling the server.
    options.quick_connect_timeout = Duration::from_millis(10);
    let short_client = velox_mediaserver::connect(&address, &options)
        .await
        .expect("connect short");
    let local_expired = short_client
        .quick_connect_begin()
        .await
        .expect("begin local");
    tokio::time::sleep(Duration::from_millis(25)).await;
    let before_polls = state.lock().expect("state").polls;
    assert_eq!(
        short_client
            .quick_connect_poll(&local_expired)
            .await
            .expect("poll local expired"),
        QuickConnectStatus::Expired
    );
    assert_eq!(state.lock().expect("state").polls, before_polls);
}

#[tokio::test]
async fn timeout_disconnect_redirect_and_invalid_inputs() {
    let handler: Handler = Arc::new(|request| match request.path.as_str() {
        "/slow/System/Info/Public" => FakeReply::Delay(
            Duration::from_millis(300),
            FakeResponse::json(
                200,
                public_info("Jellyfin Server", "Slow", "12.4.0", "srv-s"),
            ),
        ),
        "/drop/System/Info/Public" => FakeReply::Disconnect,
        "/partial/System/Info/Public" => FakeReply::Partial {
            status: 200,
            body_prefix: br#"{"ProductName":"Jelly"#.to_vec(),
        },
        "/redirect/System/Info/Public" => {
            FakeReply::Response(FakeResponse::redirect(302, "/final/System/Info/Public"))
        }
        "/final/System/Info/Public" => ok_json(public_info(
            "Jellyfin Server",
            "Redirected",
            "12.4.0",
            "srv-r",
        )),
        "/bad-product/System/Info/Public" => {
            ok_json(public_info("Unknown Server", "Mystery", "1.0", "srv-u"))
        }
        "/missing-fields/System/Info/Public" => {
            ok_json(json!({ "ProductName": "Jellyfin Server" }))
        }
        _ => FakeReply::Response(FakeResponse::empty(404)),
    });
    let server = TestServer::start(handler).await;
    let mut options = ClientOptions::default();
    options.device_id = "device-net".to_string();
    options.connect_timeout = Duration::from_millis(300);
    options.request_timeout = Duration::from_millis(120);

    assert_eq!(
        velox_mediaserver::probe("   ", &options).await.err(),
        Some(MediaServerError::InvalidAddress)
    );
    assert_eq!(
        velox_mediaserver::probe("ftp://example.invalid", &options)
            .await
            .err(),
        Some(MediaServerError::InvalidAddress)
    );
    assert_eq!(
        velox_mediaserver::probe("http://user:secret@example.invalid", &options)
            .await
            .err(),
        Some(MediaServerError::InvalidAddress)
    );
    assert_eq!(
        velox_mediaserver::probe(&format!("{}/slow", server.base_url()), &options)
            .await
            .err(),
        Some(MediaServerError::Timeout)
    );
    assert_eq!(
        velox_mediaserver::probe(&format!("{}/drop", server.base_url()), &options)
            .await
            .err(),
        Some(MediaServerError::Connection)
    );
    assert_eq!(
        velox_mediaserver::probe(&format!("{}/partial", server.base_url()), &options)
            .await
            .err(),
        Some(MediaServerError::Connection)
    );
    let redirected = velox_mediaserver::probe(&format!("{}/redirect", server.base_url()), &options)
        .await
        .expect("redirect");
    assert_eq!(redirected.name, "Redirected");
    assert_eq!(redirected.base_url, format!("{}/final", server.base_url()));
    assert_eq!(
        velox_mediaserver::probe(&format!("{}/bad-product", server.base_url()), &options)
            .await
            .err(),
        Some(MediaServerError::Unsupported)
    );
    assert_eq!(
        velox_mediaserver::probe(&format!("{}/missing-fields", server.base_url()), &options)
            .await
            .err(),
        Some(MediaServerError::InvalidResponse)
    );

    // Connection refused on a closed loopback port.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind temp");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let refused = velox_mediaserver::probe(&format!("http://127.0.0.1:{port}"), &options)
        .await
        .err();
    // Windows may retry refused loopback connects until the request timeout expires.
    assert!(matches!(
        refused,
        Some(MediaServerError::Connection | MediaServerError::Timeout)
    ));
}

#[tokio::test]
async fn tls_untrusted_default_reject_and_per_server_opt_in() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/System/Info/Public") => ok_json(public_info(
                    "Jellyfin Server",
                    "TLS Server",
                    "12.4.0",
                    "srv-tls",
                )),
                ("POST", "/Users/AuthenticateByName") => {
                    ok_json(auth_result("tls-token", "tls-user", "demo", "srv-tls"))
                }
                ("GET", "/UserViews") => ok_json(json!({ "Items": [] })),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start_tls(handler).await;
    let address = server.secure_url();
    let mut strict = ClientOptions::default();
    strict.device_id = "tls-device".to_string();
    strict.request_timeout = Duration::from_secs(5);
    let mut relaxed = strict.clone();
    relaxed.allow_invalid_certs = true;

    assert_eq!(
        velox_mediaserver::probe(&address, &strict).await.err(),
        Some(MediaServerError::UntrustedCertificate)
    );
    let info = velox_mediaserver::probe(&address, &relaxed)
        .await
        .expect("probe relaxed tls");
    assert_eq!(info.server_id, "srv-tls");
    assert!(info.encrypted);
    let client = velox_mediaserver::login(&address, "demo", "pw", &relaxed)
        .await
        .expect("login relaxed tls");
    client.list_libraries().await.expect("libraries over tls");
    // Untrusted certificate error must not leak credential data.
    let error = velox_mediaserver::login(&address, "demo", "pw", &strict)
        .await
        .err()
        .expect("strict reject");
    assert_eq!(error, MediaServerError::UntrustedCertificate);
    assert!(!error.to_string().contains("pw"));
}

#[tokio::test]
async fn redirect_preserves_auth_and_subpath() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/proxy/System/Info/Public") => {
                    ok_json(public_info("Jellyfin Server", "Proxy", "12.4.0", "srv-p"))
                }
                ("POST", "/proxy/Users/AuthenticateByName") => {
                    ok_json(auth_result("proxy-token", "proxy-user", "demo", "srv-p"))
                }
                ("GET", "/proxy/UserViews") => {
                    FakeReply::Response(FakeResponse::redirect(302, "/proxy/Views/Final"))
                }
                ("GET", "/proxy/Views/Final") => {
                    assert!(auth_header_has_token(request, "proxy-token"));
                    ok_json(json!({
                        "Items": [
                            { "Id": "lib-p", "Name": "Proxy Movies", "CollectionType": "movies" }
                        ]
                    }))
                }
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("{}/proxy", server.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "proxy-device".to_string();
    options.request_timeout = Duration::from_secs(5);
    let client = velox_mediaserver::login(&address, "demo", "pw", &options)
        .await
        .expect("login");
    let libraries = client.list_libraries().await.expect("redirected libraries");
    assert_eq!(libraries.libraries[0].name, "Proxy Movies");
}

#[tokio::test]
async fn unauthorized_requests_without_session_do_not_hit_network() {
    let handler: Handler = Arc::new(|request| match request.path.as_str() {
        "/System/Info/Public" => ok_json(public_info(
            "Jellyfin Server",
            "No Session",
            "12.4.0",
            "srv-n",
        )),
        _ => FakeReply::Response(FakeResponse::empty(500)),
    });
    let server = TestServer::start(handler).await;
    let address = server.base_url();
    let mut options = ClientOptions::default();
    options.device_id = "no-session".to_string();
    let client = velox_mediaserver::connect(&address, &options)
        .await
        .expect("connect");
    assert_eq!(
        client.list_libraries().await.err(),
        Some(MediaServerError::NotAuthenticated)
    );
    let query = velox_mediaserver::ItemQuery::default();
    assert_eq!(
        client.list_items(&query).await.err(),
        Some(MediaServerError::NotAuthenticated)
    );
    assert_eq!(
        client
            .image_request("item", ImageType::Primary, None, None, None)
            .err(),
        Some(MediaServerError::NotAuthenticated)
    );
    assert_eq!(
        client
            .playback_plan(velox_mediaserver::PlaybackRequest::direct("item"))
            .await
            .err(),
        Some(MediaServerError::NotAuthenticated)
    );
    // Only the probe request was recorded.
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/System/Info/Public");
}

#[tokio::test]
async fn limits_in_flight_requests_to_six() {
    let handler: Handler =
        Arc::new(
            |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/jf/System/Info/Public") => ok_json(public_info(
                    "Jellyfin Server",
                    "Concurrency",
                    "12.4.0",
                    "srv-c",
                )),
                ("POST", "/jf/Users/AuthenticateByName") => {
                    ok_json(auth_result("concurrent-token", "user-c", "demo", "srv-c"))
                }
                ("GET", "/jf/UserViews") => FakeReply::Delay(
                    Duration::from_millis(120),
                    FakeResponse::json(200, json!({ "Items": [] })),
                ),
                _ => FakeReply::Response(FakeResponse::empty(404)),
            },
        );
    let server = TestServer::start(handler).await;
    let address = format!("{}/jf", server.base_url());
    let mut options = ClientOptions::default();
    options.device_id = "concurrent-device".to_string();
    options.request_timeout = Duration::from_secs(5);
    let client = Arc::new(
        velox_mediaserver::login(&address, "demo", "pw", &options)
            .await
            .expect("login"),
    );
    server.take_recorded();

    let mut tasks = Vec::new();
    for _ in 0..12 {
        let client = Arc::clone(&client);
        tasks.push(tokio::spawn(async move { client.list_libraries().await }));
    }
    tokio::time::sleep(Duration::from_millis(40)).await;
    let in_flight = server.recorded().len();
    assert!(in_flight <= 6, "too many in-flight requests: {in_flight}");
    assert!(in_flight >= 1);
    for task in tasks {
        let result = task.await.expect("join");
        assert!(result.is_ok());
    }
    assert_eq!(server.recorded().len(), 12);
}

/// What Emby 4.10 answers: no product name.
#[tokio::test]
async fn a_server_that_names_no_product_is_emby() {
    let server = TestServer::start(Arc::new(|_: &RecordedRequest| {
        ok_json(json!({
            "LocalAddresses": [],
            "RemoteAddresses": [],
            "ServerName": "Home",
            "Version": "4.10.3.0",
            "Id": "0123456789abcdef0123456789abcdef"
        }))
    }))
    .await;
    let info = velox_mediaserver::probe(&server.base_url(), &ClientOptions::default())
        .await
        .unwrap();
    assert_eq!(info.kind, ServerKind::Emby);
    assert_eq!(
        (info.name.as_str(), info.version.as_str()),
        ("Home", "4.10.3.0")
    );
}

#[tokio::test]
async fn an_answer_with_neither_product_nor_server_name_is_not_a_server() {
    let server = TestServer::start(Arc::new(|_: &RecordedRequest| {
        ok_json(json!({"Version": "1.0", "Id": "abc"}))
    }))
    .await;
    let error = velox_mediaserver::probe(&server.base_url(), &ClientOptions::default())
        .await
        .unwrap_err();
    assert_eq!(error, MediaServerError::InvalidResponse);
}
