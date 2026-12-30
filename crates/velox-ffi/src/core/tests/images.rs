//! Artwork through the whole core: scan a server, read the pages, ask for the
//! pictures by id.

use std::collections::BTreeMap;

use velox_model::library::{ImageInput, ImageKind, MediaRef};
use velox_test_support::{Response, TestServer};

use super::*;
use crate::library::{FfiLibraryItem, FfiLibraryQuery};
use crate::native_core::images::FfiImageError;

const FILM: &str = "Quiet%20Harbor";

/// An image header of the given width, padded to `length` bytes.
fn png(width: u32, length: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&(width * 3 / 2).to_be_bytes());
    bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
    bytes.resize(length, 0);
    bytes
}

/// A WebDAV server with one film and whatever picture lies beside it.
struct Films {
    server: webdav::TestServer,
    poster: Arc<Mutex<Option<Vec<u8>>>>,
    /// GET requests for the picture.
    reads: Arc<AtomicUsize>,
}

impl Films {
    async fn start() -> Self {
        let poster = Arc::new(Mutex::new(Some(png(600, 700))));
        let reads = Arc::new(AtomicUsize::new(0));
        let (current, counted) = (Arc::clone(&poster), Arc::clone(&reads));
        let handler: webdav::Handler = Arc::new(move |request: webdav::RawRequest| {
            let poster = current.lock().unwrap().clone();
            if request.method == "PROPFIND" {
                return film_listing(&request, poster.map(|bytes| bytes.len()));
            }
            let body = if request.path().ends_with(".nfo") {
                nfo("Quiet Harbor").into_bytes()
            } else if !request.path().ends_with("/poster.png") {
                return webdav::TestResponse::empty(404);
            } else {
                if request.method == "GET" {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                match poster {
                    Some(bytes) => bytes,
                    None => return webdav::TestResponse::empty(404),
                }
            };
            ranged(&request, body)
        });
        Self {
            server: webdav::start_plain(handler).await,
            poster,
            reads,
        }
    }

    fn address(&self) -> String {
        format!("http://{}/dav/", self.server.addr)
    }
}

fn ranged(request: &webdav::RawRequest, body: Vec<u8>) -> webdav::TestResponse {
    let range = request
        .header("range")
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|range| range.split_once('-'));
    let Some((from, to)) = range else {
        return webdav::TestResponse::Response {
            status: 200,
            headers: Vec::new(),
            body,
        };
    };
    let from: usize = from.parse().unwrap_or(0);
    let to = to
        .parse::<usize>()
        .map_or(body.len() - 1, |to| to.min(body.len() - 1));
    if from > to {
        return webdav::TestResponse::empty(416);
    }
    webdav::TestResponse::Response {
        status: 206,
        headers: vec![(
            "Content-Range".into(),
            format!("bytes {from}-{to}/{}", body.len()),
        )],
        body: body[from..=to].to_vec(),
    }
}

fn film_listing(request: &webdav::RawRequest, poster: Option<usize>) -> webdav::TestResponse {
    let mut path = request.path().to_string();
    if !path.ends_with('/') {
        path.push('/');
    }
    let film = format!("{FILM}/");
    let mut tree = BTreeMap::from([
        ("/dav/".to_string(), vec![("Movies/".to_string(), 0)]),
        ("/dav/Movies/".to_string(), vec![(film, 0)]),
    ]);
    let mut files = vec![
        (format!("{FILM}.mkv"), 5_000_000),
        (format!("{FILM}.nfo"), nfo("Quiet Harbor").len()),
    ];
    files.extend(poster.map(|size| ("poster.png".to_string(), size)));
    tree.insert(format!("/dav/Movies/{FILM}/"), files);
    let Some(children) = tree.get(&path) else {
        return webdav::TestResponse::empty(404);
    };
    let item = |href: String, size: Option<usize>| {
        let kind = match size {
            Some(size) => {
                format!("<d:resourcetype/><d:getcontentlength>{size}</d:getcontentlength>")
            }
            None => "<d:resourcetype><d:collection/></d:resourcetype>".to_string(),
        };
        format!(
            "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{kind}</d:prop>\
             <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        )
    };
    let mut body = item(path.clone(), None);
    if request.header("depth") != Some("0") {
        for (name, size) in children {
            let size = (!name.ends_with('/')).then_some(*size);
            body.push_str(&item(format!("{path}{name}"), size));
        }
    }
    webdav::TestResponse::Response {
        status: 207,
        headers: vec![("Content-Type".into(), "application/xml".into())],
        body: format!(
            "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">{body}</d:multistatus>"
        )
        .into_bytes(),
    }
}

/// Connects the films, scans them and returns the core and the source id.
async fn scanned(app: &App, films: &Films) -> (Arc<FfiCore>, u64) {
    let core = app.open().await;
    let source = core
        .sources()
        .start_connect(draft(FfiSourceKind::Webdav, &films.address()))
        .result()
        .await
        .unwrap()
        .save(
            "Films".into(),
            false,
            vec![FfiFolderSelection {
                path: "Movies".into(),
                kind: crate::library::FfiFolderKind::Movie,
            }],
        )
        .await
        .unwrap();
    until("first scan", || app.events.finished_scans() >= 1).await;
    (core, source.id)
}

async fn rescan(app: &App, core: &FfiCore, source: u64) {
    let before = app.events.finished_scans();
    core.start_scan(source, None).unwrap();
    until("rescan", || app.events.finished_scans() > before).await;
}

fn revision(app: &App) -> i64 {
    rusqlite::Connection::open(app.dir.join("data/library.db"))
        .unwrap()
        .query_row("SELECT revision FROM library_revision", [], |row| {
            row.get(0)
        })
        .unwrap()
}

async fn film(core: &FfiCore) -> FfiLibraryItem {
    let page = core
        .library()
        .get_library_page(FfiLibraryQuery::default())
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    page.items.into_iter().next().unwrap()
}

async fn poster_id(core: &FfiCore) -> u64 {
    film(core).await.poster.expect("a poster").image_id
}

async fn shown(core: &FfiCore, id: u64) -> (PathBuf, Vec<u8>) {
    let image = core.image_request(id, 300).load().await.unwrap();
    let path = PathBuf::from(image.path);
    let bytes = std::fs::read(&path).unwrap();
    (path, bytes)
}

/// Gives the film a picture at an image server, as identification would.
async fn online_poster(core: &FfiCore, server: &TestServer) -> u64 {
    let movie = film(core).await.id;
    core.shared
        .db
        .save_image(
            MediaRef::Movie(movie),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some(format!("{}/art.png", server.base_url)),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 0,
                last_used_at_epoch_sec: None,
            },
        )
        .unwrap()
        .id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pictures_from_scan_to_file() {
    let app = App::new();
    let films = Films::start().await;
    let online =
        velox_test_support::start_server(|_| Response::bytes(200, "image/png", png(500, 900)))
            .await;
    let (core, source) = scanned(&app, &films).await;
    assert_eq!(
        films.reads.load(Ordering::SeqCst),
        0,
        "scans read no pictures"
    );

    let local = poster_id(&core).await;
    let (path, bytes) = shown(&core, local).await;
    assert_eq!(bytes, png(600, 700));
    assert!(path.starts_with(app.dir.join("cache/images")), "{path:?}");
    assert_eq!(shown(&core, local).await.0, path);
    assert_eq!(films.reads.load(Ordering::SeqCst), 1);
    assert_eq!(core.image_cache_size().await.unwrap(), 700);

    // A scan that finds nothing new announces nothing.
    let before = revision(&app);
    rescan(&app, &core, source).await;
    assert_eq!(poster_id(&core).await, local);
    assert_eq!(
        revision(&app),
        before,
        "downloads and idle scans write nothing"
    );

    // A picture from the image server waits behind the local one.
    online_poster(&core, &online).await;
    assert_eq!(poster_id(&core).await, local);
    assert!(online.requests.lock().unwrap().is_empty());

    // Replaced: the old file goes and the new one is read.
    *films.poster.lock().unwrap() = Some(png(800, 1200));
    rescan(&app, &core, source).await;
    let replaced = poster_id(&core).await;
    assert_ne!(replaced, local);
    assert!(!path.exists(), "the old copy is deleted");
    let (path, bytes) = shown(&core, replaced).await;
    assert_eq!(bytes, png(800, 1200));

    // Removed: back to the image server.
    *films.poster.lock().unwrap() = None;
    rescan(&app, &core, source).await;
    assert!(!path.exists());
    let remote = poster_id(&core).await;
    assert_ne!(remote, replaced);
    assert_eq!(shown(&core, remote).await.1, png(500, 900));

    // Back again, but the source cannot be reached when it is wanted.
    *films.poster.lock().unwrap() = Some(png(600, 700));
    rescan(&app, &core, source).await;
    let local = poster_id(&core).await;
    core.clear_image_cache().await.unwrap();
    assert_eq!(core.image_cache_size().await.unwrap(), 0);
    drop(films);
    assert_eq!(shown(&core, local).await.1, png(500, 900));

    core.sources().remove(source).await.unwrap();
    assert_eq!(
        core.image_request(local, 300).load().await,
        Err(FfiImageError::NotAvailable)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_picture_in_a_local_folder_is_copied_into_the_cache() {
    let app = App::new();
    app.local_folder("documents:", "Films", &["Quiet Harbor.mkv"]);
    let original = app.dir.join("Films/poster.png");
    std::fs::write(&original, png(600, 700)).unwrap();
    let core = app.open().await;
    let source = core
        .sources()
        .start_connect(draft(FfiSourceKind::Local, "documents:"))
        .result()
        .await
        .unwrap()
        .save("Films".into(), false, Vec::new())
        .await
        .unwrap();
    core.library()
        .set_folder_in_library(
            source.id,
            String::new(),
            true,
            crate::library::FfiFolderKind::Movie,
        )
        .await
        .unwrap();
    rescan(&app, &core, source.id).await;

    let (path, bytes) = shown(&core, poster_id(&core).await).await;
    assert_eq!(bytes, png(600, 700));
    assert!(path.starts_with(app.dir.join("cache/images")), "{path:?}");
    assert!(original.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_source_deletes_its_pictures() {
    let app = App::new();
    let films = Films::start().await;
    let (core, source) = scanned(&app, &films).await;
    let (path, _) = shown(&core, poster_id(&core).await).await;
    core.sources().remove(source).await.unwrap();
    assert!(!path.exists());
    assert_eq!(core.image_cache_size().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn image_requests_can_be_cancelled_and_end_with_the_core() {
    let app = App::new();
    let films = Films::start().await;
    let online = velox_test_support::start_server(|_| {
        Response::bytes(200, "image/png", png(500, 900)).delay(Duration::from_secs(60))
    })
    .await;
    let (core, _) = scanned(&app, &films).await;
    *films.poster.lock().unwrap() = None;
    rescan(&app, &core, 1).await;
    let id = online_poster(&core, &online).await;

    let request = core.image_request(id, 300);
    let (outcome, ()) = tokio::join!(request.load(), async {
        until("download", || !online.requests.lock().unwrap().is_empty()).await;
        request.cancel();
    });
    assert_eq!(outcome, Err(FfiImageError::Cancelled));
    assert_eq!(request.load().await, Err(FfiImageError::Cancelled));

    let requests: Vec<_> = (0..10).map(|_| core.image_request(id, 300)).collect();
    let loads: Vec<_> = requests
        .into_iter()
        .map(|request| tokio::spawn(async move { request.load().await }))
        .collect();
    until("download", || online.requests.lock().unwrap().len() == 2).await;
    core.shutdown();
    for load in loads {
        let outcome = tokio::time::timeout(Duration::from_secs(5), load)
            .await
            .expect("still waiting")
            .unwrap();
        assert_eq!(outcome, Err(FfiImageError::Closed));
    }
    assert_eq!(
        core.image_request(id, 300).load().await,
        Err(FfiImageError::Closed)
    );
    assert_eq!(core.image_cache_size().await, Err(FfiImageError::Closed));
    assert_eq!(core.clear_image_cache().await, Err(FfiImageError::Closed));
    core.set_playing_source(Some(1));
    drop(core);
}

/// Runs in a process of its own, where no other test adds threads.
#[cfg(unix)]
#[test]
fn closing_with_image_requests_leaves_no_threads() {
    const CHILD: &str = "VELOX_IMAGE_THREAD_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = "native_core::tests::images::closing_with_image_requests_leaves_no_threads";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert!(text.contains("threads after"), "child ran nothing: {text}");
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let app = App::new();
        let films = Films::start().await;
        *films.poster.lock().unwrap() = None;
        let online = velox_test_support::start_server(|_| {
            Response::bytes(200, "image/png", png(500, 900)).delay(Duration::from_secs(60))
        })
        .await;
        let (core, _) = scanned(&app, &films).await;
        let id = online_poster(&core, &online).await;
        drop(core);
        let round = || async {
            let core = app.open().await;
            let asked = online.requests.lock().unwrap().len();
            let request = core.image_request(id, 300);
            let load = tokio::spawn(async move { request.load().await });
            until("download", || online.requests.lock().unwrap().len() > asked).await;
            drop(core);
            assert_eq!(load.await.unwrap(), Err(FfiImageError::Closed));
        };
        round().await;
        // The baseline is taken once the count has stopped moving.
        let (mut baseline, mut unchanged) = (0, 0);
        until("settled", || {
            let count = super::behaviour::thread_count();
            unchanged = if count == baseline { unchanged + 1 } else { 0 };
            baseline = count;
            unchanged >= 40
        })
        .await;
        for _ in 0..20 {
            round().await;
        }
        until("threads gone", || {
            super::behaviour::thread_count() <= baseline
        })
        .await;
        println!("threads after 20 rounds: at most {baseline}");
    });
}
