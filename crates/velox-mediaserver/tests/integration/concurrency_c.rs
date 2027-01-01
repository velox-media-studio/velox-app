#![allow(clippy::field_reassign_with_default)]

use crate::common;

use common::{FakeReply, FakeResponse, Handler, TestServer};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use velox_mediaserver::{
    ClientOptions, MediaServerError, QuickConnectChallenge, QuickConnectStatus,
};

fn public_info() -> serde_json::Value {
    json!({
        "ProductName": "Jellyfin Server",
        "ServerName": "Concurrency",
        "Version": "12.4.0",
        "Id": "srv-conc"
    })
}

fn auth_for(username: &str) -> serde_json::Value {
    let token = if username == "old" {
        "tok-old"
    } else {
        "tok-new"
    };
    let user_id = if username == "old" {
        "user-old"
    } else {
        "user-new"
    };
    json!({
        "AccessToken": token,
        "ServerId": "srv-conc",
        "User": {
            "Id": user_id,
            "Name": username,
            "Policy": { "EnableVideoPlaybackTranscoding": true }
        }
    })
}

fn base_handler(extra: Handler) -> Handler {
    Arc::new(
        move |request| match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/System/Info/Public") => {
                FakeReply::Response(FakeResponse::json(200, public_info()))
            }
            ("POST", "/jf/Users/AuthenticateByName") => {
                let username = request
                    .body_json()
                    .get("Username")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .to_string();
                FakeReply::Response(FakeResponse::json(200, auth_for(&username)))
            }
            _ => extra(request),
        },
    )
}

#[tokio::test]
async fn quick_connect_poll_can_be_cancelled_while_in_flight() {
    let handler = base_handler(Arc::new(|request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/jf/QuickConnect/Initiate") => FakeReply::Response(FakeResponse::json(
                200,
                json!({ "Code": "SLOW", "Secret": "slow-secret", "Authenticated": false }),
            )),
            ("GET", "/jf/QuickConnect/Connect") => FakeReply::Delay(
                Duration::from_secs(5),
                FakeResponse::json(200, json!({ "Authenticated": false })),
            ),
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    }));
    let server = TestServer::start(handler).await;
    let address = format!("{}/jf", server.base_url());
    let options = ClientOptions::default();
    let client = velox_mediaserver::connect(&address, &options)
        .await
        .expect("connect");
    let challenge = client.quick_connect_begin().await.expect("begin");
    let poll_client = Arc::clone(&client);
    let poll_challenge = challenge.clone();
    let poll_task =
        tokio::spawn(async move { poll_client.quick_connect_poll(&poll_challenge).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!poll_task.is_finished());
    client.quick_connect_cancel(&challenge);
    let result = tokio::time::timeout(Duration::from_secs(3), poll_task)
        .await
        .expect("cancel should unblock poll")
        .expect("join");
    assert_eq!(result, Ok(QuickConnectStatus::Cancelled));
    let _ = QuickConnectChallenge::clone;
}

#[tokio::test]
async fn in_flight_request_returns_not_authenticated_after_logout() {
    let started = Arc::new(AtomicBool::new(false));
    let started_handler = Arc::clone(&started);
    let handler = base_handler(Arc::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/UserViews") => {
                started_handler.store(true, Ordering::SeqCst);
                FakeReply::Delay(
                    Duration::from_millis(200),
                    FakeResponse::json(
                        200,
                        json!({ "Items": [{ "Id": "lib-old", "Name": "Old" }] }),
                    ),
                )
            }
            ("POST", "/jf/Sessions/Logout") => FakeReply::Response(FakeResponse::empty(204)),
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    }));
    let server = TestServer::start(handler).await;
    let address = format!("{}/jf", server.base_url());
    let client = velox_mediaserver::login(&address, "old", "pw", &ClientOptions::default())
        .await
        .expect("login");
    let request_client = Arc::clone(&client);
    let request_task = tokio::spawn(async move { request_client.list_libraries().await });
    for _ in 0..100 {
        if started.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        started.load(Ordering::SeqCst),
        "request should have started"
    );
    client.logout().await.expect("logout");
    assert!(client.session().is_none());
    let result = request_task.await.expect("join");
    assert_eq!(result.err(), Some(MediaServerError::NotAuthenticated));
}

#[tokio::test]
async fn concurrent_requests_and_login_replacement_use_epochs() {
    let old_started = Arc::new(AtomicBool::new(false));
    let old_handler = Arc::clone(&old_started);
    let handler = base_handler(Arc::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/jf/UserViews") => {
                let auth = request.header("authorization").unwrap_or("");
                if auth.contains("Token=\"tok-old\"") {
                    old_handler.store(true, Ordering::SeqCst);
                    FakeReply::Delay(
                        Duration::from_millis(200),
                        FakeResponse::json(
                            200,
                            json!({ "Items": [{ "Id": "old", "Name": "Old" }] }),
                        ),
                    )
                } else {
                    FakeReply::Response(FakeResponse::json(
                        200,
                        json!({ "Items": [{ "Id": "new", "Name": "New" }] }),
                    ))
                }
            }
            _ => FakeReply::Response(FakeResponse::empty(404)),
        }
    }));
    let server = TestServer::start(handler).await;
    let address = format!("{}/jf", server.base_url());
    let client = velox_mediaserver::login(&address, "old", "pw", &ClientOptions::default())
        .await
        .expect("login old");
    assert_eq!(
        client.session().map(|session| session.token),
        Some("tok-old".to_string())
    );

    let mut old_tasks = Vec::new();
    for _ in 0..3 {
        let request_client = Arc::clone(&client);
        old_tasks.push(tokio::spawn(async move {
            request_client.list_libraries().await
        }));
    }
    for _ in 0..100 {
        if old_started.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(old_started.load(Ordering::SeqCst));
    tokio::time::sleep(Duration::from_millis(30)).await;

    let new_session = client.login("new", "pw").await.expect("login new");
    assert_eq!(new_session.token, "tok-new");
    for task in old_tasks {
        assert_eq!(
            task.await.expect("join").err(),
            Some(MediaServerError::NotAuthenticated)
        );
    }
    let libraries = client.list_libraries().await.expect("new session request");
    assert_eq!(libraries.libraries[0].name, "New");

    let mut new_tasks = Vec::new();
    for _ in 0..4 {
        let request_client = Arc::clone(&client);
        new_tasks.push(tokio::spawn(async move {
            request_client.list_libraries().await
        }));
    }
    for task in new_tasks {
        let page = task.await.expect("join").expect("new concurrent request");
        assert_eq!(page.libraries[0].name, "New");
    }
}
