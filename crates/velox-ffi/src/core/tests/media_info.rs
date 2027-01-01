//! The background reader as the core runs it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::library::FfiFolderKind;

const FIXTURE: &[u8] = include_bytes!("../../../../velox-probe/tests/fixtures/multi.mkv");
/// What the listing says each video weighs.
const VIDEO_BYTES: usize = 5_000_000;

/// Widths of the files of a source, by name.
fn widths(core: &FfiCore, source: u64) -> Vec<(String, Option<u32>)> {
    let mut files: Vec<_> = core
        .inner
        .db()
        .list_library_files_for_source(source)
        .unwrap()
        .into_iter()
        .map(|file| (file.locator, file.metadata.width))
        .collect();
    files.sort();
    files
}

fn read_count(core: &FfiCore, source: u64) -> usize {
    widths(core, source)
        .iter()
        .filter(|(_, width)| width.is_some())
        .count()
}

/// The server of the other tests, which also hands out the videos. The names of
/// those asked for are recorded.
pub(super) async fn server() -> (webdav::TestServer, Arc<Mutex<Vec<String>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    let handler: webdav::Handler = Arc::new(move |request: webdav::RawRequest| {
        if request.method == "PROPFIND" {
            return listing(&request);
        }
        if request.path().ends_with(".nfo") {
            return content(&request);
        }
        log.lock().unwrap().push(request.path().to_string());
        let mut body = FIXTURE.to_vec();
        body.resize(VIDEO_BYTES, 0);
        let range = request
            .header("range")
            .and_then(|value| value.strip_prefix("bytes="))
            .and_then(|range| range.split_once('-'));
        let Some((from, to)) = range else {
            return webdav::TestResponse::Response {
                status: 200,
                headers: vec![("Accept-Ranges".into(), "bytes".into())],
                body,
            };
        };
        let from: usize = from.parse().unwrap_or(0);
        let to = to
            .parse::<usize>()
            .map_or(body.len() - 1, |to| to.min(body.len() - 1));
        webdav::TestResponse::Response {
            status: 206,
            headers: vec![(
                "Content-Range".into(),
                format!("bytes {from}-{to}/{}", body.len()),
            )],
            body: body[from..=to].to_vec(),
        }
    });
    (webdav::start_plain(handler).await, asked)
}

pub(super) fn login(server: &webdav::TestServer) -> FfiSourceDraft {
    FfiSourceDraft {
        username: Some("viewer".into()),
        password: Some("first".into()),
        ..draft(
            FfiSourceKind::Webdav,
            &format!("http://{}/dav/", server.addr),
        )
    }
}

pub(super) async fn connect(core: &FfiCore, draft: FfiSourceDraft, check_on_open: bool) -> u64 {
    let connection = core.sources().start_connect(draft).result().await.unwrap();
    let movies = vec![FfiFolderSelection {
        path: "Movies".into(),
        kind: FfiFolderKind::Movie,
    }];
    connection
        .save("Server".into(), check_on_open, movies)
        .await
        .unwrap()
        .id
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scanned_folder_gets_its_information() {
    let app = App::new();
    app.local_folder("videos", "videos", &["Movies/One.mkv", "Movies/Two.mkv"]);
    for name in ["Movies/One.mkv", "Movies/Two.mkv"] {
        let path = app.dir.join("videos").join(name);
        let mut bytes = FIXTURE.to_vec();
        bytes.resize(4 * 1024 * 1024, 0);
        std::fs::write(path, bytes).unwrap();
    }
    let core = app.open().await;
    let source = connect(&core, draft(FfiSourceKind::Local, "videos"), false).await;
    core.start_scan(source, None).unwrap();
    until("both read", || read_count(&core, source) == 2).await;
    core.shutdown();
    // Asking a closed core is harmless.
    core.read_media_info(vec![1]);
    core.set_network_metered(true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_metered_network_and_playback_leave_only_what_is_asked_for() {
    let (server, asked) = server().await;
    let app = App::new();
    let core = app.open().await;
    core.set_network_metered(true);
    let source = connect(&core, login(&server), true).await;
    core.start_scan(source, None).unwrap();
    until("scanned", || app.events.finished_scans() == 1).await;
    let files = widths(&core, source);
    assert_eq!(files.len(), 2);
    let id = |name: &str| core.inner.db().find_file(source, name).unwrap().unwrap();
    let (first, second) = (id(&files[0].0), id(&files[1].0));
    // Long enough for a read to show up, if one were coming.
    let wait = || tokio::time::sleep(Duration::from_millis(500));
    wait().await;
    assert!(asked.lock().unwrap().is_empty());

    // The same mark a playing video puts on its source.
    let playing = core.inner.images().playing_source(source);
    core.set_network_metered(false);
    wait().await;
    assert!(asked.lock().unwrap().is_empty());

    core.read_media_info(vec![second]);
    until("the asked-for file", || read_count(&core, source) == 1).await;
    wait().await;
    assert_eq!(read_count(&core, source), 1);
    assert!(widths(&core, source)[1].1.is_some());

    core.set_foreground(false);
    drop(playing);
    wait().await;
    assert_eq!(read_count(&core, source), 1);
    core.set_foreground(true);
    // Saved with the next batch, which may take five seconds.
    until("the other one", || read_count(&core, source) == 2).await;
    core.read_media_info(vec![first, second]);
    core.shutdown();
}
