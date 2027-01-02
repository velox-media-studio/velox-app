//! The artwork cache against a fake image server and fake sources.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio_util::sync::CancellationToken;
use velox_library::{
    ImageLoadError, ImageLoader, ImageLoaderConfig, ImageSources, LoadedImage, SourceReadError,
};
use velox_model::library::{ImageInput, ImageKind, MediaRef, SourceInput, SourceKind};
use velox_protocol::source::BoxFuture;
use velox_storage::VeloxDatabase;

/// An image header of the given size, made unique by `tag` and padded to
/// `length` bytes.
fn png(width: u32, height: u32, tag: &str, length: usize) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 2, 0, 0, 0, 0, 0, 0, 0]);
    bytes.extend_from_slice(tag.as_bytes());
    bytes.resize(bytes.len().max(length), 0);
    bytes
}

#[derive(Clone, Default)]
struct Reply {
    status: u16,
    body: Vec<u8>,
    delay: Duration,
    declared_length: Option<usize>,
    location: Option<String>,
    hang: bool,
}

impl Reply {
    fn ok(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            body,
            ..Self::default()
        }
    }
    fn status(status: u16) -> Self {
        Self {
            status,
            ..Self::default()
        }
    }
    fn hang() -> Self {
        Self {
            hang: true,
            ..Self::default()
        }
    }
}

#[derive(Default)]
struct Served {
    /// Replies by file name, instead of an image of the asked-for size.
    replies: Mutex<HashMap<String, Reply>>,
    delay: Mutex<Duration>,
    length: AtomicUsize,
    log: Mutex<Vec<String>>,
    active: AtomicUsize,
    max_active: AtomicUsize,
    /// Connections the client closed before it was answered.
    abandoned: AtomicUsize,
}

impl Served {
    fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn count(&self) -> usize {
        self.log.lock().unwrap().len()
    }
    fn set(&self, name: &str, reply: Reply) {
        self.replies.lock().unwrap().insert(name.into(), reply);
    }
    fn reset(&self, name: &str) {
        self.replies.lock().unwrap().remove(name);
    }

    fn reply(&self, path: &str) -> Reply {
        let mut parts = path.trim_start_matches("/t/p/").splitn(2, '/');
        let size = parts.next().unwrap_or_default();
        let name = parts.next().unwrap_or_default();
        if let Some(reply) = self.replies.lock().unwrap().get(name) {
            return reply.clone();
        }
        let width = size
            .strip_prefix('w')
            .and_then(|width| width.parse().ok())
            .unwrap_or(2000);
        let mut reply = Reply::ok(png(
            width,
            width * 3 / 2,
            name,
            self.length.load(Ordering::SeqCst),
        ));
        reply.delay = *self.delay.lock().unwrap();
        reply
    }
}

async fn serve(listener: TcpListener, served: Arc<Served>) {
    while let Ok((mut stream, _)) = listener.accept().await {
        let served = Arc::clone(&served);
        tokio::spawn(async move {
            let mut head = Vec::new();
            let mut chunk = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(read) => head.extend_from_slice(&chunk[..read]),
                }
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
            served.log.lock().unwrap().push(path.clone());
            let now = served.active.fetch_add(1, Ordering::SeqCst) + 1;
            served.max_active.fetch_max(now, Ordering::SeqCst);
            let reply = served.reply(&path);
            let wait = async {
                if reply.hang {
                    std::future::pending::<()>().await;
                }
                tokio::time::sleep(reply.delay).await;
            };
            tokio::select! {
                _ = wait => {
                    let length = reply.declared_length.unwrap_or(reply.body.len());
                    let location = reply
                        .location
                        .as_ref()
                        .map(|to| format!("Location: {to}\r\n"))
                        .unwrap_or_default();
                    let head = format!(
                        "HTTP/1.1 {} Status\r\n{location}Content-Length: {length}\r\n\
                         Connection: close\r\n\r\n",
                        reply.status
                    );
                    served.active.fetch_sub(1, Ordering::SeqCst);
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&reply.body).await;
                    let _ = stream.shutdown().await;
                }
                _ = stream.read(&mut chunk) => {
                    served.active.fetch_sub(1, Ordering::SeqCst);
                    served.abandoned.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
    }
}

type FileRead = Result<Vec<u8>, SourceReadError>;

#[derive(Default)]
struct Sources {
    files: Mutex<HashMap<(u64, String), FileRead>>,
    delay: Mutex<Duration>,
    hang: AtomicBool,
    log: Mutex<Vec<(u64, String)>>,
    /// Reads running now, by source.
    active: Arc<Mutex<HashMap<u64, usize>>>,
    max_total: AtomicUsize,
    max_by_source: Mutex<HashMap<u64, usize>>,
}

struct Running {
    active: Arc<Mutex<HashMap<u64, usize>>>,
    source: u64,
}

impl Drop for Running {
    fn drop(&mut self) {
        *self.active.lock().unwrap().get_mut(&self.source).unwrap() -= 1;
    }
}

impl Sources {
    fn reads(&self) -> usize {
        self.log.lock().unwrap().len()
    }
    fn running(&self) -> usize {
        self.active.lock().unwrap().values().sum()
    }
    fn put(&self, source: u64, path: &str, file: FileRead) {
        self.files
            .lock()
            .unwrap()
            .insert((source, path.into()), file);
    }
    fn reset_maxima(&self) {
        self.max_total.store(0, Ordering::SeqCst);
        self.max_by_source.lock().unwrap().clear();
    }
    fn max_of(&self, source: u64) -> usize {
        *self
            .max_by_source
            .lock()
            .unwrap()
            .get(&source)
            .unwrap_or(&0)
    }
}

impl ImageSources for Sources {
    fn read<'a>(
        &'a self,
        source_id: u64,
        path: &'a str,
        _max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SourceReadError>> {
        Box::pin(async move {
            self.log.lock().unwrap().push((source_id, path.into()));
            let running = {
                let mut active = self.active.lock().unwrap();
                let of_source = active.entry(source_id).or_default();
                *of_source += 1;
                let of_source = *of_source;
                let total: usize = active.values().sum();
                self.max_total.fetch_max(total, Ordering::SeqCst);
                let mut maxima = self.max_by_source.lock().unwrap();
                let max = maxima.entry(source_id).or_default();
                *max = (*max).max(of_source);
                Running {
                    active: Arc::clone(&self.active),
                    source: source_id,
                }
            };
            if self.hang.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            let delay = *self.delay.lock().unwrap();
            tokio::time::sleep(delay).await;
            drop(running);
            self.files
                .lock()
                .unwrap()
                .get(&(source_id, path.to_string()))
                .cloned()
                .unwrap_or(Err(SourceReadError::NotFound))
        })
    }
}

struct Fixture {
    dir: PathBuf,
    db: Arc<VeloxDatabase>,
    loader: ImageLoader,
    served: Arc<Served>,
    server: tokio::task::JoinHandle<()>,
    base: String,
    sources: Arc<Sources>,
    source: u64,
    other_source: u64,
    /// How often the library announced a change.
    changes: Arc<AtomicUsize>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.loader.close();
        self.server.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn source(db: &VeloxDatabase, name: &str) -> u64 {
    db.create_source(&SourceInput {
        kind: SourceKind::Local,
        name: name.into(),
        address: format!("/fictional/{name}"),
        options: String::new(),
        credential_ref: None,
    })
    .unwrap()
    .id
}

impl Fixture {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(adjust: impl FnOnce(&mut ImageLoaderConfig)) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "velox-images-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(VeloxDatabase::open(dir.join("library.db")).unwrap());
        let (source, other_source) = (source(&db, "first"), source(&db, "second"));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let served = Arc::new(Served::default());
        let server = tokio::spawn(serve(listener, Arc::clone(&served)));
        let sources = Arc::new(Sources::default());
        let mut config = ImageLoaderConfig::new(dir.join("images"));
        config.tmdb_image_base = format!("{base}/t/p");
        config.cleanup_delay = Duration::from_secs(3600);
        adjust(&mut config);
        let loader = ImageLoader::new(
            Arc::clone(&db),
            sources.clone() as Arc<dyn ImageSources>,
            config,
            Handle::current(),
        );
        let changes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changes);
        db.set_revision_listener(Some(Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        })));
        Self {
            dir,
            db,
            loader,
            served,
            server,
            base,
            sources,
            source,
            other_source,
            changes,
        }
    }

    /// A poster of `movie` known by its address at the image server.
    fn remote(&self, movie: u64, name: &str) -> u64 {
        self.db
            .save_image(
                MediaRef::Movie(movie),
                &ImageInput {
                    kind: ImageKind::Poster,
                    remote_url: Some(format!("{}/t/p/original/{name}", self.base)),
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

    fn sql(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.dir.join("library.db")).unwrap()
    }

    /// A poster of `movie` lying in `source`, as a scan records it.
    fn local(&self, movie: u64, source: u64, path: &str, size: usize) -> u64 {
        let conn = self.sql();
        conn.execute(
            "INSERT INTO images (owner_type, owner_id, kind, last_used_at_epoch_sec,
                 created_at_epoch_sec, source_id, source_path, source_size_bytes)
             VALUES ('movie', ?1, 'poster', 0, 0, ?2, ?3, ?4)",
            rusqlite::params![movie as i64, source as i64, path, size as i64],
        )
        .unwrap();
        conn.last_insert_rowid() as u64
    }

    /// A local poster together with the file it names.
    fn local_file(&self, movie: u64, source: u64, path: &str, bytes: Vec<u8>) -> u64 {
        let id = self.local(movie, source, path, bytes.len());
        self.sources.put(source, path, Ok(bytes));
        id
    }

    fn pause_frame(&self) -> PathBuf {
        let path = self.dir.join("images/pause/frame.png");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, png(64, 36, "frame", 5000)).unwrap();
        self.sql()
            .execute(
                "INSERT INTO images (owner_type, owner_id, kind, local_path, size_bytes,
                     last_used_at_epoch_sec, user_generated, created_at_epoch_sec)
                 VALUES ('file', 999, 'pause_frame', 'pause/frame.png', 5000, 0, 1, 0)",
                [],
            )
            .unwrap();
        path
    }

    async fn load(&self, id: u64, width: u32) -> Result<LoadedImage, ImageLoadError> {
        let token = CancellationToken::new();
        tokio::time::timeout(Duration::from_secs(30), self.loader.load(id, width, &token))
            .await
            .expect("load hung")
    }

    /// Starts a load that runs on its own.
    fn start(
        &self,
        id: u64,
        width: u32,
    ) -> (
        CancellationToken,
        tokio::task::JoinHandle<Result<LoadedImage, ImageLoadError>>,
    ) {
        let token = CancellationToken::new();
        let (loader, cancel) = (self.loader.clone(), token.clone());
        let task = tokio::spawn(async move { loader.load(id, width, &cancel).await });
        (token, task)
    }

    /// Every file in the cache directory.
    fn files(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    walk(&entry.path(), found);
                } else {
                    found.push(entry.path());
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.dir.join("images"), &mut found);
        found
    }
}

async fn until(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..6_000 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn twenty_requests_for_one_image_download_it_once() {
    let fx = Fixture::new().await;
    *fx.served.delay.lock().unwrap() = Duration::from_millis(100);
    let id = fx.remote(1, "a.png");
    let loads: Vec<_> = (0..20).map(|_| fx.start(id, 300).1).collect();
    let mut paths = HashSet::new();
    for load in loads {
        let image = load.await.unwrap().unwrap();
        assert_eq!((image.width, image.height), (342, 513));
        paths.insert(image.path);
    }
    assert_eq!(paths.len(), 1);
    assert!(paths.iter().next().unwrap().is_absolute());
    assert_eq!(fx.served.requests(), ["/t/p/w342/a.png"]);
    assert_eq!(fx.changes.load(Ordering::SeqCst), 1, "only the seeding");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_more_than_four_downloads_run_at_once() {
    let fx = Fixture::new().await;
    *fx.served.delay.lock().unwrap() = Duration::from_millis(40);
    let ids: Vec<u64> = (0..20).map(|i| fx.remote(i, &format!("{i}.png"))).collect();
    let loads: Vec<_> = ids.iter().map(|id| fx.start(*id, 100).1).collect();
    for load in loads {
        load.await.unwrap().unwrap();
    }
    assert_eq!(fx.served.count(), 20);
    assert_eq!(fx.served.max_active.load(Ordering::SeqCst), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_waiter_leaves_the_others_and_the_last_one_disconnects() {
    let fx = Fixture::new().await;
    fx.served.set("slow.png", Reply::hang());
    let id = fx.remote(1, "slow.png");
    let (first, first_load) = fx.start(id, 100);
    let (second, second_load) = fx.start(id, 100);
    until("the download starts", || fx.served.count() == 1).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    first.cancel();
    assert_eq!(first_load.await.unwrap(), Err(ImageLoadError::Cancelled));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(fx.served.abandoned.load(Ordering::SeqCst), 0);
    assert!(!second_load.is_finished());

    second.cancel();
    assert_eq!(second_load.await.unwrap(), Err(ImageLoadError::Cancelled));
    until("the connection closes", || {
        fx.served.abandoned.load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(fx.served.count(), 1);

    // Dropping the future does what cancelling does.
    let (_token, load) = fx.start(id, 100);
    until("the download starts again", || fx.served.count() == 2).await;
    load.abort();
    until("the connection closes", || {
        fx.served.abandoned.load(Ordering::SeqCst) == 2
    })
    .await;

    // A token cancelled beforehand starts nothing.
    let token = CancellationToken::new();
    token.cancel();
    let outcome = fx.loader.load(id, 100, &token).await;
    assert_eq!(outcome, Err(ImageLoadError::Cancelled));
    assert_eq!(fx.served.count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_requests_start_newest_first_and_cancelled_ones_never_do() {
    let fx = Fixture::new().await;
    fx.sources.hang.store(true, Ordering::SeqCst);
    let ids: Vec<u64> = (0..7)
        .map(|i| fx.local_file(i, fx.source, &format!("{i}.png"), png(10, 10, "x", 0)))
        .collect();
    let mut loads = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        loads.push(fx.start(*id, 10));
        // One at a time, so the queue order is known.
        if index < 4 {
            until("a slot is taken", || fx.sources.reads() == index + 1).await;
        } else {
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }
    assert_eq!(fx.sources.reads(), 4);
    // The newest one in line gives up, then a running one.
    loads[6].0.cancel();
    assert_eq!(
        (&mut loads[6].1).await.unwrap(),
        Err(ImageLoadError::Cancelled)
    );
    loads[0].0.cancel();
    until("the next one starts", || fx.sources.reads() == 5).await;
    assert_eq!(fx.sources.log.lock().unwrap()[4].1, "5.png");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fx.sources.reads(), 5);
    assert_eq!(fx.sources.running(), 4);
    fx.loader.close();
    until("reads are dropped", || fx.sources.running() == 0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_playing_source_gets_one_read_at_a_time() {
    let fx = Fixture::new().await;
    *fx.sources.delay.lock().unwrap() = Duration::from_millis(40);
    // A mark that is released late leaves the newer one in place.
    let older = fx.loader.playing_source(fx.source);
    let playing = fx.loader.playing_source(fx.source);
    drop(older);
    // All rows first: the loader is the only writer while it works.
    let mut ids = Vec::new();
    for i in 0..6 {
        for (movie, source) in [(i, fx.source), (100 + i, fx.other_source)] {
            let path = format!("{movie}.png");
            ids.push(fx.local_file(movie, source, &path, png(10, 10, &path, 0)));
        }
    }
    let loads: Vec<_> = ids.iter().map(|id| fx.start(*id, 10).1).collect();
    for load in loads {
        load.await.unwrap().unwrap();
    }
    assert_eq!(fx.sources.max_of(fx.source), 1);
    assert!(fx.sources.max_of(fx.other_source) > 1);
    assert!(fx.sources.max_total.load(Ordering::SeqCst) <= 4);

    drop(playing);
    fx.loader.clear().await.unwrap();
    fx.sources.reset_maxima();
    let ids: Vec<u64> = (0..6)
        .map(|i| {
            let path = format!("n{i}.png");
            fx.local_file(200 + i, fx.source, &path, png(10, 10, &path, 0))
        })
        .collect();
    let loads: Vec<_> = ids.iter().map(|id| fx.start(*id, 10).1).collect();
    for load in loads {
        load.await.unwrap().unwrap();
    }
    assert_eq!(fx.sources.max_of(fx.source), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn storms_of_cancelled_requests_leave_nothing_behind() {
    let fx = Fixture::new().await;
    *fx.served.delay.lock().unwrap() = Duration::from_millis(1);
    *fx.sources.delay.lock().unwrap() = Duration::from_millis(1);
    let mut payloads = HashSet::new();
    let mut ids = Vec::new();
    for i in 0..40u64 {
        let path = format!("s{i}.png");
        let bytes = png(20, 30, &path, 0);
        payloads.insert(bytes.clone());
        let source = if i % 2 == 0 {
            fx.source
        } else {
            fx.other_source
        };
        ids.push(fx.local_file(i, source, &path, bytes));
    }
    for i in 0..20u64 {
        let name = format!("r{i}.png");
        payloads.insert(png(154, 231, &name, 0));
        ids.push(fx.remote(100 + i, &name));
    }

    let mut random = Random(0x5eed);
    for round in 0..25 {
        let playing = (round % 3 == 0).then(|| fx.loader.playing_source(fx.source));
        let mut waiting = Vec::new();
        for _ in 0..500 {
            let id = ids[random.below(ids.len() as u64) as usize];
            let cancelled = random.below(10) < 8;
            let (token, load) = fx.start(id, 100);
            if cancelled {
                let after = Duration::from_micros(random.below(8_000));
                let drop_it = random.below(2) == 0;
                let abort = load.abort_handle();
                tokio::spawn(async move {
                    tokio::time::sleep(after).await;
                    if drop_it {
                        abort.abort();
                    } else {
                        token.cancel();
                    }
                });
            }
            waiting.push((cancelled, load));
        }
        for (cancelled, load) in waiting {
            let outcome = tokio::time::timeout(Duration::from_secs(60), load)
                .await
                .expect("a request hung");
            match outcome {
                Ok(Ok(_)) => {}
                Ok(Err(ImageLoadError::Cancelled)) => assert!(cancelled),
                Ok(Err(error)) => panic!("round {round}: {error:?}"),
                Err(join) => assert!(cancelled && join.is_cancelled()),
            }
        }
        until("reads end", || fx.sources.running() == 0).await;
        assert!(fx.sources.max_total.load(Ordering::SeqCst) <= 4);
        drop(playing);
        // Lets files still being written land, then drops everything.
        tokio::time::sleep(Duration::from_millis(20)).await;
        for path in fx.files() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(payloads.contains(&bytes), "leftover {path:?}");
        }
        fx.loader.clear().await.unwrap();
    }

    // Every slot came back: four reads run side by side again.
    fx.sources.hang.store(true, Ordering::SeqCst);
    fx.sources.reset_maxima();
    let loads: Vec<_> = ids[..4].iter().map(|id| fx.start(*id, 10)).collect();
    until("four reads at once", || fx.sources.running() == 4).await;
    for (token, _) in &loads {
        token.cancel();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wider_request_upgrades_the_cached_copy() {
    let fx = Fixture::new().await;
    let id = fx.remote(1, "a.png");
    let small = fx.load(id, 300).await.unwrap();
    assert_eq!(small.width, 342);
    assert_eq!(fx.load(id, 342).await.unwrap(), small);
    let large = fx.load(id, 1200).await.unwrap();
    assert_eq!(large.width, 2000);
    assert_eq!(
        fx.served.requests(),
        ["/t/p/w342/a.png", "/t/p/original/a.png"]
    );
    assert!(!small.path.exists(), "the narrow copy is replaced");
    assert_eq!(fx.load(id, 100).await.unwrap(), large);
    assert_eq!(fx.load(id, 5000).await.unwrap(), large);
    assert_eq!(fx.served.count(), 2);

    // A failed upgrade keeps serving what there is.
    let id = fx.remote(2, "b.png");
    let small = fx.load(id, 150).await.unwrap();
    fx.served.set("b.png", Reply::status(500));
    assert_eq!(fx.load(id, 700).await.unwrap(), small);
    assert!(small.path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_from_elsewhere_is_fetched_as_it_is() {
    let fx = Fixture::new().await;
    let id = fx
        .db
        .save_image(
            MediaRef::Movie(1),
            &ImageInput {
                kind: ImageKind::Poster,
                remote_url: Some(format!("{}/elsewhere/a.png", fx.base)),
                local_path: None,
                width: None,
                height: None,
                size_bytes: 0,
                last_used_at_epoch_sec: None,
            },
        )
        .unwrap()
        .id;
    fx.load(id, 100).await.unwrap();
    fx.load(id, 4000).await.unwrap();
    assert_eq!(fx.served.requests(), ["/elsewhere/a.png"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_the_system_deleted_is_fetched_again() {
    let fx = Fixture::new().await;
    let id = fx.remote(1, "a.png");
    let image = fx.load(id, 100).await.unwrap();
    std::fs::remove_dir_all(fx.dir.join("images")).unwrap();
    assert_eq!(fx.load(id, 100).await.unwrap(), image);
    assert!(image.path.exists());
    assert_eq!(fx.served.count(), 2);
    assert_eq!(fx.load(12345, 100).await, Err(ImageLoadError::NotAvailable));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_failure_has_its_error_and_its_memory() {
    let fx = Fixture::with(|config| config.fetch_timeout = Duration::from_millis(400)).await;
    let body = png(10, 10, "x", 0);
    // (name, reply, error, asked again once the network changes)
    let cases = [
        (
            "bad",
            Reply::ok(b"not an image".to_vec()),
            ImageLoadError::Broken,
            false,
        ),
        (
            "pixels",
            Reply::ok(png(20_000, 20_000, "x", 0)),
            ImageLoadError::Broken,
            false,
        ),
        (
            "long",
            Reply {
                declared_length: Some(30 * 1024 * 1024),
                ..Reply::ok(body.clone())
            },
            ImageLoadError::Broken,
            false,
        ),
        (
            "gone",
            Reply::status(404),
            ImageLoadError::NotAvailable,
            false,
        ),
        (
            "server",
            Reply::status(500),
            ImageLoadError::Unreachable,
            true,
        ),
        (
            "busy",
            Reply::status(429),
            ImageLoadError::Unreachable,
            true,
        ),
        (
            "cut",
            Reply {
                declared_length: Some(body.len() + 100),
                ..Reply::ok(body.clone())
            },
            ImageLoadError::Unreachable,
            true,
        ),
        ("stuck", Reply::hang(), ImageLoadError::Unreachable, true),
    ];
    for (index, (name, reply, error, short)) in cases.into_iter().enumerate() {
        let file = format!("{name}.png");
        fx.served.set(&file, reply);
        let id = fx.remote(index as u64, &file);
        let before = fx.served.count();
        assert_eq!(fx.load(id, 100).await, Err(error), "{name}");
        assert_eq!(fx.load(id, 100).await, Err(error), "{name}, remembered");
        assert_eq!(fx.served.count(), before + 1, "{name}");

        fx.served.reset(&file);
        fx.loader.network_changed();
        let again = fx.load(id, 100).await;
        if short {
            assert!(again.is_ok(), "{name}: {again:?}");
        } else {
            assert_eq!(again, Err(error), "{name}");
            assert_eq!(fx.served.count(), before + 1, "{name}");
        }
    }

    // A redirect is followed.
    fx.served.set(
        "moved.png",
        Reply {
            status: 302,
            location: Some("/t/p/w154/there.png".into()),
            ..Reply::default()
        },
    );
    let id = fx.remote(50, "moved.png");
    assert_eq!(fx.load(id, 100).await.unwrap().width, 154);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_is_back_is_asked_once_the_network_changes() {
    let fx = Fixture::new().await;
    // An address nothing listens on yet.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let conn = fx.sql();
    let id = fx.remote(1, "a.png");
    conn.execute(
        "UPDATE images SET remote_url = ?1",
        [format!("http://127.0.0.1:{port}/t/p/original/a.png")],
    )
    .unwrap();
    assert_eq!(fx.load(id, 100).await, Err(ImageLoadError::Unreachable));
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let served = Arc::new(Served::default());
    let server = tokio::spawn(serve(listener, Arc::clone(&served)));
    assert_eq!(fx.load(id, 100).await, Err(ImageLoadError::Unreachable));
    assert_eq!(served.count(), 0);
    fx.loader.network_changed();
    fx.load(id, 100).await.unwrap();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn local_pictures_come_first_and_others_stand_in() {
    let fx = Fixture::new().await;
    let remote = fx.remote(1, "tmdb.png");
    let local = fx.local_file(1, fx.source, "poster.png", png(600, 900, "local", 0));
    // Asking for either gives the same best file when it is the local one.
    assert_eq!(fx.load(local, 300).await.unwrap().width, 600);
    assert_eq!(fx.served.count(), 0);

    // The source is away: the server's picture stands in.
    fx.loader.clear().await.unwrap();
    fx.sources
        .put(fx.source, "poster.png", Err(SourceReadError::Offline));
    assert_eq!(fx.load(local, 300).await.unwrap().width, 342);
    assert_eq!(fx.served.count(), 1);
    // Its other pictures are not tried while it is known to be away.
    let second = fx.local_file(2, fx.source, "other.png", png(5, 5, "o", 0));
    let reads = fx.sources.reads();
    assert_eq!(fx.load(second, 5).await, Err(ImageLoadError::Unreachable));
    assert_eq!(fx.load(local, 300).await.unwrap().width, 342);
    assert_eq!(fx.sources.reads(), reads);
    fx.sources
        .put(fx.source, "poster.png", Ok(png(600, 900, "local", 0)));
    fx.loader.network_changed();
    assert_eq!(fx.load(local, 300).await.unwrap().width, 600);
    assert_eq!(fx.load(second, 5).await.unwrap().width, 5);

    // A file that is gone is looked for again next time.
    fx.loader.clear().await.unwrap();
    fx.sources
        .put(fx.source, "poster.png", Err(SourceReadError::NotFound));
    assert_eq!(fx.load(local, 300).await.unwrap().width, 342);
    fx.sources
        .put(fx.source, "poster.png", Ok(png(600, 900, "local", 0)));
    assert_eq!(fx.load(local, 300).await.unwrap().width, 600);

    // With every candidate failing, the request fails.
    fx.loader.clear().await.unwrap();
    fx.sources
        .put(fx.source, "poster.png", Ok(b"nonsense".to_vec()));
    fx.served.set("tmdb.png", Reply::status(404));
    assert_eq!(fx.load(remote, 300).await, Err(ImageLoadError::Broken));

    // A file too large to read is not read at all.
    let huge = fx.local(3, fx.source, "huge.png", 30 * 1024 * 1024);
    let reads = fx.sources.reads();
    assert_eq!(fx.load(huge, 100).await, Err(ImageLoadError::Broken));
    assert_eq!(fx.sources.reads(), reads);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cache_stays_under_its_limit() {
    let fx = Fixture::with(|config| {
        config.max_bytes = 100_000;
        config.keep_recent = Duration::from_millis(300);
    })
    .await;
    fx.served.length.store(10_000, Ordering::SeqCst);
    let frame = fx.pause_frame();
    let ids: Vec<u64> = (0..40).map(|i| fx.remote(i, &format!("{i}.png"))).collect();
    let mut early = Vec::new();
    for id in &ids[..8] {
        early.push(fx.load(*id, 100).await.unwrap().path);
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Shown again just before the cache overflows.
    fx.load(ids[0], 100).await.unwrap();
    for id in &ids[8..11] {
        fx.load(*id, 100).await.unwrap();
    }
    assert!(early[0].exists(), "just used");
    assert!(early[1..].iter().any(|path| !path.exists()));
    assert!(fx.loader.cache_size().await.unwrap() <= 100_000);

    for id in &ids[11..] {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let image = fx.load(*id, 100).await.unwrap();
        assert!(image.path.exists());
        assert!(fx.loader.cache_size().await.unwrap() <= 100_000);
    }
    assert!(frame.exists());
    // An evicted image comes back when asked for.
    assert!(fx.load(ids[1], 100).await.unwrap().path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clearing_empties_the_cache_and_cancels_downloads() {
    let fx = Fixture::new().await;
    let frame = fx.pause_frame();
    assert_eq!(fx.loader.cache_size().await.unwrap(), 0);
    let remote = fx.remote(1, "a.png");
    let bytes = png(600, 900, "local", 7000);
    let local = fx.local_file(2, fx.source, "poster.png", bytes.clone());
    let first = fx.load(remote, 100).await.unwrap();
    let second = fx.load(local, 100).await.unwrap();
    let size = std::fs::metadata(&first.path).unwrap().len() + bytes.len() as u64;
    assert_eq!(fx.loader.cache_size().await.unwrap(), size);

    fx.served.set("slow.png", Reply::hang());
    let slow = fx.remote(3, "slow.png");
    let (_token, waiting) = fx.start(slow, 100);
    until("the download starts", || fx.served.count() == 2).await;
    fx.loader.clear().await.unwrap();
    assert_eq!(waiting.await.unwrap(), Err(ImageLoadError::Cancelled));
    assert_eq!(fx.loader.cache_size().await.unwrap(), 0);
    assert!(!first.path.exists() && !second.path.exists());
    assert!(frame.exists());

    fx.served.reset("slow.png");
    fx.load(slow, 100).await.unwrap();
    fx.load(remote, 100).await.unwrap();
    assert!(fx.load(local, 100).await.unwrap().path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn use_times_are_written_rarely_and_in_batches() {
    let fx = Fixture::new().await;
    let id = fx.remote(1, "a.png");
    fx.load(id, 100).await.unwrap();
    let used = || -> i64 {
        fx.sql()
            .query_row(
                "SELECT last_used_at_epoch_sec FROM images WHERE id = ?1",
                [id as i64],
                |row| row.get(0),
            )
            .unwrap()
    };
    let set = |value: i64| {
        fx.sql()
            .execute("UPDATE images SET last_used_at_epoch_sec = ?1", [value])
            .unwrap();
    };
    let recent = used() - 60;
    set(recent);
    fx.load(id, 100).await.unwrap();
    fx.loader.flush();
    assert_eq!(used(), recent, "written within the hour");
    set(1);
    fx.load(id, 100).await.unwrap();
    assert_eq!(used(), 1, "gathered, not written at once");
    fx.loader.flush();
    assert!(used() > recent);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cached_image_is_quick_even_while_the_database_is_being_written() {
    let fx = Fixture::new().await;
    let ids: Vec<u64> = (0..30).map(|i| fx.remote(i, &format!("{i}.png"))).collect();
    for id in &ids {
        fx.load(*id, 100).await.unwrap();
    }
    let writer = fx.sql();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut times = Vec::new();
    for id in &ids {
        let start = Instant::now();
        fx.load(*id, 100).await.unwrap();
        times.push(start.elapsed());
    }
    writer.execute_batch("ROLLBACK").unwrap();
    times.sort();
    println!(
        "cached load: fastest {:?}, median {:?}, slowest {:?}",
        times[0], times[15], times[29]
    );
    // Loose enough for a busy test machine; waiting on the writer would take
    // seconds.
    assert!(times[15] < Duration::from_millis(100), "{times:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_ends_every_request() {
    let fx = Fixture::new().await;
    fx.sources.hang.store(true, Ordering::SeqCst);
    fx.served.set("slow.png", Reply::hang());
    let slow = fx.remote(100, "slow.png");
    let mut loads = vec![fx.start(slow, 100).1];
    for i in 0..10 {
        let id = fx.local_file(i, fx.source, &format!("{i}.png"), png(5, 5, "x", 0));
        loads.push(fx.start(id, 5).1);
    }
    until("fetches start", || {
        fx.sources.running() + fx.served.count() == 4
    })
    .await;
    fx.loader.close();
    for load in loads {
        let outcome = tokio::time::timeout(Duration::from_secs(5), load)
            .await
            .expect("still waiting")
            .unwrap();
        assert_eq!(outcome, Err(ImageLoadError::Closed));
    }
    until("fetches are dropped", || {
        fx.sources.running() == 0 && fx.served.active.load(Ordering::SeqCst) == 0
    })
    .await;
    assert_eq!(fx.load(slow, 100).await, Err(ImageLoadError::Closed));
    assert_eq!(fx.loader.clear().await, Err(ImageLoadError::Closed));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_no_image_uses_are_deleted() {
    let stray = format!("ab/ab{}.png", "0".repeat(30));
    let fx = Fixture::with(|config| {
        config.cleanup_delay = Duration::from_millis(100);
        // Left behind by an earlier run, a day ago.
        let path = config
            .directory
            .join(format!("ab/ab{}.png", "0".repeat(30)));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, png(1, 1, "stray", 0)).unwrap();
        let day_ago = std::time::SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(day_ago)
            .unwrap();
    })
    .await;
    let frame = fx.pause_frame();
    let stray = fx.dir.join("images").join(stray);
    until("the start-up cleanup", || !stray.exists()).await;

    // After rows go, their files can be deleted at once.
    let id = fx.remote(1, "a.png");
    let kept = fx.load(id, 100).await.unwrap().path;
    fx.loader.remove_unused().await.unwrap();
    assert!(kept.exists());
    fx.sql()
        .execute("DELETE FROM images WHERE id = ?1", [id as i64])
        .unwrap();
    fx.loader.remove_unused().await.unwrap();
    assert!(!kept.exists());
    assert!(frame.exists());
}

/// What the loader should be holding, worked out on the side.
#[derive(Default)]
struct Model {
    /// Width of the cached server picture, by movie.
    remote: HashMap<u64, u32>,
    local: HashSet<u64>,
    away: bool,
    /// Whether the loader has found that out.
    noticed: bool,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn random_use_matches_a_simple_model() {
    const WIDTHS: [(u32, u32); 4] = [(100, 154), (300, 342), (700, 780), (900, 2000)];
    for seed in 1..=8u64 {
        let fx = Fixture::new().await;
        let remote: Vec<u64> = (0..6).map(|i| fx.remote(i, &format!("{i}.png"))).collect();
        // The first three movies also have a picture next to them.
        let local: Vec<u64> = (0..3)
            .map(|i| {
                let path = format!("{i}.jpg");
                fx.local_file(i, fx.source, &path, png(500, 750, &path, 0))
            })
            .collect();
        let mut model = Model::default();
        let mut random = Random(seed * 0x9e37_79b9);
        for step in 0..150 {
            let context = format!("seed {seed}, step {step}");
            match random.below(12) {
                0 => {
                    fx.loader.clear().await.unwrap();
                    model.remote.clear();
                    model.local.clear();
                    model.noticed = false;
                }
                1 => {
                    let _ = std::fs::remove_dir_all(fx.dir.join("images"));
                    model.remote.clear();
                    model.local.clear();
                }
                2 => {
                    model.away = !model.away;
                    for i in 0..3 {
                        let path = format!("{i}.jpg");
                        let file = if model.away {
                            Err(SourceReadError::Offline)
                        } else {
                            Ok(png(500, 750, &path, 0))
                        };
                        fx.sources.put(fx.source, &path, file);
                    }
                }
                3 => {
                    fx.loader.network_changed();
                    model.noticed = false;
                }
                _ => {
                    let movie = random.below(6);
                    let (width, tier) = WIDTHS[random.below(4) as usize];
                    let (requests, reads) = (fx.served.count(), fx.sources.reads());
                    let has_local = movie < 3;
                    // Either row of a movie with two leads to the local one.
                    let id = if has_local {
                        local[movie as usize]
                    } else {
                        remote[movie as usize]
                    };
                    let got = fx.load(id, width).await.unwrap();
                    let mut expected_reads = 0;
                    let mut expected_requests = 0;
                    let shown = if has_local && model.local.contains(&movie) {
                        500
                    } else if has_local && !model.away && !model.noticed {
                        expected_reads = 1;
                        model.local.insert(movie);
                        500
                    } else {
                        if has_local && !model.noticed {
                            expected_reads = 1;
                            model.noticed = true;
                        }
                        let cached = model.remote.get(&movie).copied().unwrap_or(0);
                        if cached < tier {
                            expected_requests = 1;
                            model.remote.insert(movie, tier);
                        }
                        cached.max(tier)
                    };
                    assert_eq!(got.width, shown, "{context}");
                    assert!(got.path.is_file(), "{context}");
                    assert_eq!(fx.sources.reads(), reads + expected_reads, "{context}");
                    assert_eq!(fx.served.count(), requests + expected_requests, "{context}");
                }
            }
        }
    }
}
