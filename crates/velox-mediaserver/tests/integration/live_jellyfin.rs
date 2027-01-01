#![allow(clippy::field_reassign_with_default)]

//! Live smoke test against the public Jellyfin demo server.
//!
//! Run explicitly:
//! `VELOX_LIVE_JELLYFIN=1 cargo test -p velox-mediaserver --test integration live_jellyfin:: -- --ignored --nocapture`
//! Set `VELOX_LIVE_JELLYFIN_WRITE_STATE=1` to also exercise progress reporting and
//! watched-state restoration; by default those content writes are skipped.
//!
//! Emby has no public demo server; Emby behavior is covered only by the local fake server
//! tests and has not been verified against a real Emby server.

use std::time::Duration;
use velox_mediaserver::{
    ClientOptions, ImageType, ItemQuery, MediaKind, MediaServerError, PlayMethod, PlaybackReport,
    PlaybackRequest, ServerKind, TranscodeOptions,
};

async fn polite() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}

fn live_enabled() -> bool {
    matches!(
        std::env::var("VELOX_LIVE_JELLYFIN").as_deref(),
        Ok("1" | "true" | "yes")
    )
}

fn state_writes_enabled() -> bool {
    matches!(
        std::env::var("VELOX_LIVE_JELLYFIN_WRITE_STATE").as_deref(),
        Ok("1" | "true" | "yes")
    )
}

#[tokio::test]
#[ignore = "requires network access to https://demo.jellyfin.org/stable; set VELOX_LIVE_JELLYFIN=1"]
async fn live_jellyfin_demo() {
    if !live_enabled() {
        eprintln!("skipping: set VELOX_LIVE_JELLYFIN=1 to run live test");
        return;
    }
    let address = "https://demo.jellyfin.org/stable";
    let mut options = ClientOptions::default();
    options.device_name = "Velox Test".to_string();
    options.device_id = "velox-test-device".to_string();
    options.request_interval = Duration::from_millis(250);

    let info = velox_mediaserver::probe(address, &options)
        .await
        .expect("probe");
    println!(
        "probe: kind={:?} name={} version={} server_id={} base_url={}",
        info.kind, info.name, info.version, info.server_id, info.base_url
    );
    assert_eq!(info.kind, ServerKind::Jellyfin);
    assert_eq!(info.version, "12.4.0");

    let server = velox_mediaserver::login(address, "demo", "", &options)
        .await
        .expect("login");
    let session = server.session().expect("session");
    println!(
        "login: user_id={} username={} server_id={} token_debug={:?}",
        session.user_id,
        session.username,
        session.server_id,
        server
            .session()
            .map(|s| format!("{s:?}"))
            .unwrap_or_default()
            .contains("<redacted>")
    );
    assert_eq!(session.username, "demo");
    assert!(format!("{session:?}").contains("<redacted>"));
    assert!(!format!("{session:?}").contains(&session.token));

    let libraries = server.list_libraries().await.expect("libraries");
    println!(
        "libraries: count={} skipped={} names={:?}",
        libraries.libraries.len(),
        libraries.skipped,
        libraries
            .libraries
            .iter()
            .map(|library| library.name.as_str())
            .collect::<Vec<_>>()
    );
    assert!(!libraries.libraries.is_empty());

    let mut query = ItemQuery::default();
    query.kinds = vec![MediaKind::Movie, MediaKind::Episode];
    query.limit = Some(5);
    let page = server.list_items(&query).await.expect("items");
    println!(
        "items: count={} total={:?} skipped={} first={:?}",
        page.items.len(),
        page.total,
        page.skipped,
        page.items
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>()
    );
    assert!(!page.items.is_empty());

    let item = page
        .items
        .iter()
        .find(|item| item.kind == MediaKind::Episode || item.kind == MediaKind::Movie)
        .cloned()
        .expect("playable item");
    let detail = server.get_item(&item.id).await.expect("detail");
    println!(
        "detail: id={} kind={:?} name={} duration_ms={} versions={} tracks={}",
        detail.id,
        detail.kind,
        detail.name,
        detail.duration_ms,
        detail.versions.len(),
        detail
            .versions
            .iter()
            .map(|version| version.tracks.len())
            .sum::<usize>()
    );
    assert!(!detail.versions.is_empty());

    let image_request = server
        .item_image_request(&detail, ImageType::Primary, Some(160))
        .expect("image request");
    assert!(!image_request.url.contains("Token"));
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .expect("http client");
    polite().await;
    let mut image_call = http.get(&image_request.url);
    for (key, value) in &image_request.headers {
        image_call = image_call.header(key, value);
    }
    let image_response = image_call.send().await.expect("image fetch");
    let image_status = image_response.status();
    let image_bytes = image_response.bytes().await.expect("image bytes");
    println!(
        "image: status={} bytes={} url={}",
        image_status,
        image_bytes.len(),
        image_request.url
    );
    assert_eq!(image_status, 200);
    assert!(!image_bytes.is_empty());
    polite().await;

    let direct_plan = server
        .playback_plan(PlaybackRequest::direct(&detail.id))
        .await
        .expect("direct plan");
    println!(
        "direct plan: delivery={:?} container={:?} size={:?} session={} url={}",
        direct_plan.delivery,
        direct_plan.container,
        direct_plan.file_size_bytes,
        direct_plan.play_session_id,
        direct_plan.request.url
    );
    assert_eq!(
        direct_plan.delivery,
        velox_mediaserver::PlaybackDelivery::Direct
    );
    assert!(!direct_plan
        .request
        .url
        .to_ascii_lowercase()
        .contains("token="));
    polite().await;
    let mut stream_call = http.get(&direct_plan.request.url);
    for (key, value) in &direct_plan.request.headers {
        stream_call = stream_call.header(key, value);
    }
    let stream_response = stream_call
        .header("Range", "bytes=0-1048575")
        .send()
        .await
        .expect("stream range");
    let stream_status = stream_response.status();
    let content_range = stream_response
        .headers()
        .get("content-range")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let stream_bytes = stream_response.bytes().await.expect("stream bytes");
    println!(
        "direct range: status={} content_range={} bytes={}",
        stream_status,
        content_range,
        stream_bytes.len()
    );
    assert_eq!(stream_status, 206);
    assert!(!stream_bytes.is_empty());
    assert!(stream_bytes.len() <= 1024 * 1024);
    polite().await;

    let transcode_options = TranscodeOptions {
        max_bitrate_bps: Some(2_000_000),
        max_width: Some(1280),
        max_height: Some(720),
        audio_stream_index: None,
        subtitle_stream_index: None,
    };
    let transcode_plan = server
        .playback_plan(PlaybackRequest::transcode(&detail.id, transcode_options))
        .await
        .expect("transcode plan");
    println!(
        "transcode plan: delivery={:?} container={:?} session={} url={}",
        transcode_plan.delivery,
        transcode_plan.container,
        transcode_plan.play_session_id,
        transcode_plan.request.url
    );
    assert_eq!(
        transcode_plan.delivery,
        velox_mediaserver::PlaybackDelivery::Hls
    );
    let lower_url = transcode_plan.request.url.to_ascii_lowercase();
    assert!(!lower_url.contains("apikey="));
    assert!(!lower_url.contains("api_key="));
    assert!(!lower_url.contains("token="));
    polite().await;
    let mut playlist_call = http.get(&transcode_plan.request.url);
    for (key, value) in &transcode_plan.request.headers {
        playlist_call = playlist_call.header(key, value);
    }
    let playlist_response = playlist_call.send().await.expect("playlist fetch");
    let playlist_status = playlist_response.status();
    let playlist_text = playlist_response.text().await.expect("playlist text");
    println!(
        "transcode playlist: status={} first_line={:?}",
        playlist_status,
        playlist_text.lines().next().unwrap_or("")
    );
    assert_eq!(playlist_status, 200);
    assert!(playlist_text.starts_with("#EXTM3U"));
    polite().await;
    server
        .stop_transcode_session(&transcode_plan.play_session_id)
        .await
        .expect("stop transcode session");
    println!(
        "transcode session stopped: {}",
        transcode_plan.play_session_id
    );

    if state_writes_enabled() {
        let report = PlaybackReport {
            item_id: detail.id.clone(),
            media_source_id: Some(transcode_plan.media_source_id.clone()),
            play_session_id: Some(transcode_plan.play_session_id.clone()),
            position_ms: 10_000,
            is_paused: false,
            play_method: PlayMethod::Transcode,
            audio_stream_index: transcode_plan.audio_stream_index,
            subtitle_stream_index: transcode_plan.subtitle_stream_index,
        };
        server
            .report_playback_progress(&report)
            .await
            .expect("progress report");
        server
            .set_played(&detail.id, false, None)
            .await
            .expect("mark unplayed");
        let restored = server.get_item(&detail.id).await.expect("restored detail");
        println!(
            "progress+restore: played={} position_ms={}",
            restored.user_data.played, restored.user_data.playback_position_ms
        );
        assert!(!restored.user_data.played);
    } else {
        println!("progress+restore: skipped (read-only run)");
    }

    server.logout().await.expect("logout");
    assert!(server.session().is_none());
    let after_logout = server.list_libraries().await;
    println!("after logout: {:?}", after_logout.as_ref().err());
    assert_eq!(
        after_logout.as_ref().err(),
        Some(&MediaServerError::NotAuthenticated)
    );
    println!("live Jellyfin demo checks passed");
}
