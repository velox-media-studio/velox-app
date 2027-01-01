//! Reading headers in the background, over fake file systems and a paused
//! clock. `settle` sleeps on that clock, which only moves once every task and
//! database call is done, so no test depends on real time.

use crate::common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{create_source, pipeline_options, run_pipeline};
use tokio::runtime::Handle;
use tokio::time::sleep;
use velox_library::{LibraryPipeline, MediaInfoFiles, MediaInfoReader, Playing, ScanActivity};
use velox_model::library::{
    FolderKind, LibraryFile, LibraryFilter, LibraryFolderRule, LibraryQuery, ResolutionBucket,
    ScannedFile, SourceInput, SourceKind,
};
use velox_protocol::source::BoxFuture;
use velox_protocol::{DirEntries, DirEntry, FileSystem, MediaSource, ProtocolError};
use velox_storage::VeloxDatabase;
use velox_test_support::{fdir, ffile, FakeError, FakeFs};

/// How long opening a file takes unless a test says otherwise.
const OPEN_TIME: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Meter {
    open_time: Duration,
    hang: Vec<String>,
    /// Sources alive or being opened, per source.
    active: HashMap<u64, usize>,
    peak: HashMap<u64, usize>,
    total_peak: usize,
    opened: Vec<(u64, String)>,
}

/// One open file, counted until it is dropped.
struct Lease {
    meter: Arc<Mutex<Meter>>,
    source: u64,
}

impl Lease {
    fn take(meter: &Arc<Mutex<Meter>>, source: u64, path: &str) -> Self {
        let mut state = meter.lock().unwrap();
        state.opened.push((source, path.to_string()));
        let count = state.active.entry(source).or_default();
        *count += 1;
        let count = *count;
        let peak = state.peak.entry(source).or_default();
        *peak = (*peak).max(count);
        let total = state.active.values().sum();
        state.total_peak = state.total_peak.max(total);
        drop(state);
        Self {
            meter: Arc::clone(meter),
            source,
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        *self
            .meter
            .lock()
            .unwrap()
            .active
            .get_mut(&self.source)
            .unwrap() -= 1;
    }
}

struct Watched {
    source: u64,
    files: Arc<FakeFs>,
    meter: Arc<Mutex<Meter>>,
}

struct Held {
    media: Arc<dyn MediaSource>,
    _lease: Lease,
}

impl MediaSource for Held {
    fn max_parallel_reads(&self) -> usize {
        self.media.max_parallel_reads()
    }

    fn is_unreachable(&self) -> bool {
        self.media.is_unreachable()
    }

    fn network_changed(&self) {
        self.media.network_changed()
    }

    fn reconnects(&self) -> (u64, std::time::Duration) {
        self.media.reconnects()
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        self.media.silence_limit()
    }

    fn parallel_link(&self) -> Option<std::sync::Arc<velox_protocol::LinkState>> {
        self.media.parallel_link()
    }

    fn content_length(&self) -> u64 {
        self.media.content_length()
    }
    fn content_type(&self) -> &str {
        self.media.content_type()
    }
    fn read_at(
        &self,
        offset: u64,
        len: usize,
    ) -> BoxFuture<'_, Result<bytes::Bytes, ProtocolError>> {
        self.media.read_at(offset, len)
    }
}

impl FileSystem for Watched {
    fn list<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntries, ProtocolError>> {
        self.files.list(path)
    }
    fn stat<'a>(&'a self, path: &'a str) -> BoxFuture<'a, Result<DirEntry, ProtocolError>> {
        self.files.stat(path)
    }
    fn open<'a>(
        &'a self,
        path: &'a str,
    ) -> BoxFuture<'a, Result<Arc<dyn MediaSource>, ProtocolError>> {
        Box::pin(async move {
            let lease = Lease::take(&self.meter, self.source, path);
            let (wait, hang) = {
                let meter = self.meter.lock().unwrap();
                (meter.open_time, meter.hang.iter().any(|p| p == path))
            };
            // What the file holds is fixed when the read starts.
            let media = self.files.open(path).await;
            if hang {
                std::future::pending::<()>().await;
            }
            sleep(wait).await;
            Ok(Arc::new(Held {
                media: media?,
                _lease: lease,
            }) as Arc<dyn MediaSource>)
        })
    }
    fn read_small<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<bytes::Bytes, ProtocolError>> {
        self.files.read_small(path, max_bytes)
    }
    fn check(&self) -> BoxFuture<'_, Result<(), ProtocolError>> {
        self.files.check()
    }
}

#[derive(Default)]
struct Sources {
    files: Mutex<HashMap<u64, Arc<FakeFs>>>,
    meter: Arc<Mutex<Meter>>,
}

impl MediaInfoFiles for Sources {
    fn file_system(&self, source_id: u64) -> Arc<dyn FileSystem> {
        Arc::new(Watched {
            source: source_id,
            files: Arc::clone(&self.files.lock().unwrap()[&source_id]),
            meter: Arc::clone(&self.meter),
        })
    }
}

/// A small HDR file, or the same with a 4K picture declared.
fn hdr_4k() -> Vec<u8> {
    let mut bytes = include_bytes!("../../../velox-probe/tests/fixtures/hdr10.mp4").to_vec();
    let entry = bytes
        .windows(4)
        .position(|w| w == b"hvc1" || w == b"hev1")
        .and_then(|first| {
            // The first match is the brand list; the sample entry follows it.
            bytes[first + 4..]
                .windows(4)
                .position(|w| w == b"hvc1" || w == b"hev1")
                .map(|next| first + 4 + next)
                .or(Some(first))
        })
        .unwrap();
    bytes[entry + 28..entry + 30].copy_from_slice(&3840u16.to_be_bytes());
    bytes[entry + 30..entry + 32].copy_from_slice(&2160u16.to_be_bytes());
    bytes
}

fn plain() -> Vec<u8> {
    include_bytes!("../../../velox-probe/tests/fixtures/multi.mp4").to_vec()
}

fn names(count: usize) -> Vec<String> {
    (0..count).map(|i| format!("clip{i:03}.mp4")).collect()
}

struct Rig {
    db: Arc<VeloxDatabase>,
    sources: Arc<Sources>,
    playing: Arc<Playing>,
    reader: MediaInfoReader,
}

impl Rig {
    fn new() -> Self {
        Self::on(Arc::new(VeloxDatabase::open(":memory:").unwrap()))
    }

    fn on(db: Arc<VeloxDatabase>) -> Self {
        let sources = Arc::new(Sources::default());
        sources.meter.lock().unwrap().open_time = OPEN_TIME;
        let playing = Arc::new(Playing::default());
        let reader = MediaInfoReader::new(
            Arc::clone(&db),
            sources.clone(),
            Arc::clone(&playing),
            &Handle::current(),
        );
        Self {
            db,
            sources,
            playing,
            reader,
        }
    }

    /// A source with these files already listed. It is not yet online.
    fn source(&self, kind: SourceKind, files: &[String]) -> u64 {
        let id = self
            .db
            .create_source(&SourceInput {
                kind,
                name: "test".into(),
                address: {
                    let n = self.sources.files.lock().unwrap().len();
                    match kind {
                        SourceKind::Local => format!("/fictional/{n}"),
                        SourceKind::Smb => format!("smb://host{n}.invalid/share"),
                        _ => format!("http://host{n}.invalid/"),
                    }
                },
                options: String::new(),
                credential_ref: None,
            })
            .unwrap()
            .id;
        let fs = Arc::new(FakeFs::new());
        for name in files {
            fs.set_file_bytes(name, plain());
        }
        self.sources.files.lock().unwrap().insert(id, fs);
        self.list(id, files, 1);
        id
    }

    /// Records a scan that found `files`, each of `size`.
    fn list(&self, source: u64, files: &[String], size: u64) {
        let scan = self.db.begin_scan(source).unwrap().id;
        let found: Vec<ScannedFile> = files
            .iter()
            .map(|name| ScannedFile {
                locator: name.clone(),
                size_bytes: size,
                modified_at_epoch_sec: Some(1),
                etag: None,
            })
            .collect();
        self.db.write_scan_batch(scan, &found).unwrap();
        self.db.finish_scan(scan, true, &[]).unwrap();
    }

    fn fs(&self, source: u64) -> Arc<FakeFs> {
        Arc::clone(&self.sources.files.lock().unwrap()[&source])
    }

    fn files(&self, source: u64) -> Vec<LibraryFile> {
        self.db.list_library_files_for_source(source).unwrap()
    }

    fn file(&self, source: u64, name: &str) -> LibraryFile {
        self.files(source)
            .into_iter()
            .find(|file| file.locator == name)
            .unwrap()
    }

    fn id(&self, source: u64, name: &str) -> u64 {
        self.file(source, name).id
    }

    fn read_count(&self, source: u64) -> usize {
        self.files(source)
            .iter()
            .filter(|file| file.metadata.width.is_some())
            .count()
    }

    fn opened(&self) -> Vec<String> {
        let meter = self.sources.meter.lock().unwrap();
        meter.opened.iter().map(|(_, path)| path.clone()).collect()
    }

    fn opens_of(&self, name: &str) -> usize {
        self.opened().iter().filter(|path| *path == name).count()
    }

    fn active(&self, source: u64) -> usize {
        let meter = self.sources.meter.lock().unwrap();
        meter.active.get(&source).copied().unwrap_or(0)
    }

    fn peak(&self, source: u64) -> usize {
        let meter = self.sources.meter.lock().unwrap();
        meter.peak.get(&source).copied().unwrap_or(0)
    }

    fn reset_peaks(&self) {
        let mut meter = self.sources.meter.lock().unwrap();
        meter.peak = meter.active.clone();
        meter.total_peak = meter.active.values().sum();
    }
}

/// Long enough for any batch to be written, short of the error pause.
async fn settle() {
    sleep(Duration::from_secs(60)).await;
}

fn four_k_and_hdr_total(db: &VeloxDatabase) -> (u64, u64) {
    let total = |filter: LibraryFilter| {
        db.get_library_page(&LibraryQuery {
            filter,
            limit: 100,
            ..LibraryQuery::default()
        })
        .unwrap()
        .total
    };
    (
        total(LibraryFilter {
            resolution: Some(ResolutionBucket::Uhd4k),
            ..LibraryFilter::default()
        }),
        total(LibraryFilter {
            any_hdr: true,
            ..LibraryFilter::default()
        }),
    )
}

#[tokio::test(start_paused = true)]
async fn every_library_file_gets_its_information() {
    let rig = Rig::new();
    let source = create_source(&rig.db);
    let fs = Arc::new(FakeFs::new());
    let size = 4096;
    fs.set_folder(
        "",
        vec![
            fdir("", "Alpha (2019)"),
            fdir("", "Test Show"),
            fdir("", "zz"),
        ],
    );
    fs.set_folder(
        "Alpha (2019)",
        vec![
            ffile("Alpha (2019)", "Alpha (2019).mp4", size, 1),
            ffile("Alpha (2019)", "Alpha (2019).nfo", size, 1),
        ],
    );
    fs.set_folder(
        "Test Show",
        vec![
            ffile("Test Show", "tvshow.nfo", size, 1),
            ffile("Test Show", "Test Show S01E01.mp4", size, 1),
            ffile("Test Show", "Test Show S01E02.mp4", size, 1),
        ],
    );
    fs.set_folder("zz", vec![ffile("zz", "qqqq.mp4", size, 1)]);
    fs.set_file_bytes("Alpha (2019)/Alpha (2019).mp4", hdr_4k());
    fs.set_file_bytes(
        "Alpha (2019)/Alpha (2019).nfo",
        b"<movie><title>Alpha</title><year>2019</year></movie>".to_vec(),
    );
    fs.set_file_bytes(
        "Test Show/tvshow.nfo",
        b"<tvshow><title>Test Show</title></tvshow>".to_vec(),
    );
    for name in [
        "Test Show/Test Show S01E01.mp4",
        "Test Show/Test Show S01E02.mp4",
        "zz/qqqq.mp4",
    ] {
        fs.set_file_bytes(name, plain());
    }
    let pipeline = LibraryPipeline::new(Arc::clone(&rig.db), pipeline_options());
    run_pipeline(&rig.db, &pipeline, &fs, source).await;
    rig.sources.files.lock().unwrap().insert(source, fs);
    assert_eq!(rig.read_count(source), 0, "the scan read no header");
    assert_eq!(four_k_and_hdr_total(&rig.db), (0, 0));
    let linked = rig
        .db
        .list_file_links(&rig.files(source).iter().map(|f| f.id).collect::<Vec<_>>())
        .unwrap();
    let linked = linked
        .iter()
        .filter(|link| link.movie_id.is_some() || !link.episodes.is_empty())
        .count();
    assert_eq!(linked, 3, "one movie and two episodes");

    // One at a time, so that the order shows.
    rig.reader.set_scan(source, ScanActivity::Identifying);
    rig.reader.set_online(source, true);
    settle().await;

    for file in rig.files(source) {
        assert!(file.metadata.width.is_some(), "{}", file.locator);
        assert!(file.metadata.duration_ms.is_some(), "{}", file.locator);
    }
    assert_eq!(four_k_and_hdr_total(&rig.db), (1, 1));
    assert_eq!(rig.opened().last().unwrap(), "zz/qqqq.mp4");
}

#[tokio::test(start_paused = true)]
async fn files_outside_the_library_are_left_alone() {
    let rig = Rig::new();
    let files = vec!["in/a.mp4".to_string(), "out/b.mp4".to_string()];
    let source = rig.source(SourceKind::Webdav, &files);
    rig.db
        .set_library_folders(
            source,
            &[LibraryFolderRule {
                path: "out".into(),
                included: false,
                kind: FolderKind::Auto,
            }],
        )
        .unwrap();
    rig.reader.set_online(source, true);
    rig.reader.request(vec![rig
        .db
        .find_file(source, "out/b.mp4")
        .unwrap()
        .unwrap()]);
    settle().await;
    assert_eq!(rig.opened(), ["in/a.mp4"]);
}

#[tokio::test(start_paused = true)]
async fn two_per_source_and_four_in_all() {
    let rig = Rig::new();
    let sources: Vec<u64> = (0..3)
        .map(|_| rig.source(SourceKind::Webdav, &names(8)))
        .collect();
    for &source in &sources {
        rig.reader.set_online(source, true);
    }
    settle().await;
    for &source in &sources {
        assert_eq!(rig.read_count(source), 8);
        assert_eq!(rig.peak(source), 2);
    }
    assert_eq!(rig.sources.meter.lock().unwrap().total_peak, 4);
}

#[tokio::test(start_paused = true)]
async fn a_scan_holds_reading_back() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(20));
    rig.reader.set_scan(source, ScanActivity::Listing);
    rig.reader.set_online(source, true);
    rig.reader.request(vec![rig.id(source, "clip000.mp4")]);
    settle().await;
    assert!(rig.opened().is_empty());

    rig.reader.set_scan(source, ScanActivity::Identifying);
    sleep(Duration::from_millis(3500)).await;
    assert_eq!((rig.peak(source), rig.active(source)), (1, 1));

    rig.reader.set_scan(source, ScanActivity::Idle);
    sleep(Duration::from_millis(1500)).await;
    assert_eq!(rig.active(source), 2);

    // A new scan stops what is being read.
    rig.reader.set_scan(source, ScanActivity::Listing);
    sleep(Duration::from_millis(1)).await;
    assert_eq!(rig.active(source), 0);
    rig.reader.set_scan(source, ScanActivity::Idle);
    settle().await;
    assert_eq!(rig.read_count(source), 20);
}

#[tokio::test(start_paused = true)]
async fn playback_stops_reading_except_what_a_page_asks_for() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(30));
    let other = rig.source(SourceKind::Webdav, &names(30));
    rig.reader.set_online(source, true);
    rig.reader.set_online(other, true);
    sleep(Duration::from_millis(500)).await;
    assert_eq!(rig.active(source), 2);

    let mark = rig.playing.mark(source);
    sleep(Duration::from_millis(1)).await;
    assert_eq!(rig.active(source), 0);
    assert_eq!(rig.active(other), 2, "the other source goes on");
    rig.reset_peaks();
    settle().await;
    assert_eq!(rig.peak(source), 0);
    assert_eq!(rig.read_count(source), 0);
    assert_eq!(rig.read_count(other), 30);

    let asked: Vec<u64> = ["clip000.mp4", "clip001.mp4", "clip002.mp4"]
        .iter()
        .map(|name| rig.id(source, name))
        .collect();
    rig.reader.request(asked);
    settle().await;
    assert_eq!(rig.peak(source), 1);
    assert_eq!(rig.read_count(source), 3);

    drop(mark);
    settle().await;
    assert_eq!(rig.read_count(source), 30);
}

#[tokio::test(start_paused = true)]
async fn background_close_and_removal_stop_every_read() {
    let rig = Rig::new();
    let first = rig.source(SourceKind::Webdav, &names(20));
    let second = rig.source(SourceKind::Webdav, &names(20));
    rig.reader.set_online(first, true);
    rig.reader.set_online(second, true);
    sleep(Duration::from_millis(1500)).await;

    rig.reader.set_foreground(false);
    sleep(Duration::from_secs(1)).await;
    assert_eq!((rig.active(first), rig.active(second)), (0, 0));
    assert_eq!(rig.read_count(first), 2, "what was read is kept");
    let opened = rig.opened().len();
    settle().await;
    assert_eq!(rig.opened().len(), opened);

    rig.reader.set_foreground(true);
    sleep(Duration::from_millis(500)).await;
    assert_eq!((rig.active(first), rig.active(second)), (2, 2));

    rig.reader.forget(first);
    sleep(Duration::from_millis(1)).await;
    assert_eq!((rig.active(first), rig.active(second)), (0, 2));
    // A late status of a removed source changes nothing.
    rig.reader.set_online(first, true);

    rig.reader.close();
    sleep(Duration::from_millis(1)).await;
    assert_eq!((rig.active(first), rig.active(second)), (0, 0));
    let opened = rig.opened().len();
    settle().await;
    assert_eq!(rig.opened().len(), opened);
}

#[tokio::test(start_paused = true)]
async fn network_errors_pause_the_source_and_blame_no_file() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(10));
    let fs = rig.fs(source);
    for name in names(10) {
        for _ in 0..2 {
            fs.push_read_error(&name, Some(FakeError::Interrupted));
        }
    }
    // One at a time, so that the count is exact.
    rig.reader.set_scan(source, ScanActivity::Identifying);
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.opened().len(), 3);
    assert_eq!(rig.db.media_info_candidates(source, 100).unwrap().len(), 10);

    // Five minutes later it is tried again, and pauses again.
    sleep(Duration::from_secs(5 * 60)).await;
    assert_eq!(rig.opened().len(), 6);

    // Coming back online does not wait for that.
    rig.reader.set_online(source, false);
    rig.reader.set_online(source, true);
    settle().await;
    let opened = rig.opened().len();
    assert!(opened > 6 && opened < 16, "{opened}");

    sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(rig.read_count(source), 10);
}

#[tokio::test(start_paused = true)]
async fn an_offline_source_is_not_contacted_until_it_is_back() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(10));
    settle().await;
    assert!(rig.opened().is_empty());
    rig.reader.set_online(source, true);
    sleep(Duration::from_millis(1500)).await;
    rig.reader.set_online(source, false);
    sleep(Duration::from_millis(1)).await;
    assert_eq!(rig.active(source), 0);
    let opened = rig.opened().len();
    sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(rig.opened().len(), opened);
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 10);
}

#[tokio::test(start_paused = true)]
async fn a_bad_file_is_tried_once_until_it_changes() {
    let rig = Rig::new();
    let files = names(6);
    let source = rig.source(SourceKind::Webdav, &files);
    let fs = rig.fs(source);
    fs.set_file_bytes("clip000.mp4", b"no video here".repeat(64));
    fs.set_panic_read("clip001.mp4");
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 4);
    assert_eq!(rig.opens_of("clip000.mp4"), 1);
    assert_eq!(rig.opens_of("clip001.mp4"), 1);

    // Nothing brings them back: not the app, the source or a page.
    rig.reader.set_foreground(false);
    rig.reader.set_foreground(true);
    rig.reader.set_online(source, false);
    rig.reader.set_online(source, true);
    rig.reader.request(vec![rig.id(source, "clip000.mp4")]);
    settle().await;
    assert_eq!(rig.opens_of("clip000.mp4"), 1);

    fs.set_file_bytes("clip000.mp4", plain());
    rig.reader.set_scan(source, ScanActivity::Listing);
    rig.list(source, &files[..1], 2);
    rig.reader.set_scan(source, ScanActivity::Idle);
    settle().await;
    assert_eq!(rig.opens_of("clip000.mp4"), 2);
    assert!(rig.file(source, "clip000.mp4").metadata.width.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_read_gets_twenty_seconds_and_a_missing_file_waits_for_a_scan() {
    let rig = Rig::new();
    let files = names(3);
    let source = rig.source(SourceKind::Webdav, &files);
    rig.sources.meter.lock().unwrap().hang = vec!["clip002.mp4".into()];
    rig.fs(source)
        .push_read_error("clip001.mp4", Some(FakeError::NotFound));
    // The newest is read first, and here that is the last one listed.
    rig.reader.set_scan(source, ScanActivity::Identifying);
    rig.reader.set_online(source, true);
    sleep(Duration::from_secs(19)).await;
    assert_eq!(rig.opened(), ["clip002.mp4"]);
    sleep(Duration::from_millis(1100)).await;
    assert_eq!(rig.opened()[1], "clip001.mp4");
    settle().await;
    assert_eq!(rig.opens_of("clip001.mp4"), 1);
    assert_eq!(rig.read_count(source), 1);
    // Neither is recorded as unreadable.
    assert_eq!(rig.db.media_info_candidates(source, 10).unwrap().len(), 2);

    rig.reader.set_scan(source, ScanActivity::Listing);
    rig.reader.set_scan(source, ScanActivity::Idle);
    settle().await;
    assert!(rig.file(source, "clip001.mp4").metadata.width.is_some());
}

#[tokio::test(start_paused = true)]
async fn a_result_for_a_replaced_file_is_dropped() {
    let rig = Rig::new();
    let files = names(1);
    let source = rig.source(SourceKind::Webdav, &files);
    rig.fs(source).set_file_bytes("clip000.mp4", hdr_4k());
    rig.reader.set_online(source, true);
    sleep(Duration::from_millis(500)).await;
    assert_eq!(rig.active(source), 1);
    // A scan sees the new file while the old one is being read.
    rig.fs(source).set_file_bytes("clip000.mp4", plain());
    rig.list(source, &files, 2);
    settle().await;
    assert_eq!(rig.opens_of("clip000.mp4"), 2);
    assert_ne!(rig.file(source, "clip000.mp4").metadata.width, Some(3840));
}

#[tokio::test(start_paused = true)]
async fn results_are_written_in_batches() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(200));
    rig.sources.meter.lock().unwrap().open_time = Duration::ZERO;
    let revisions = Arc::new(Mutex::new(0));
    let seen = Arc::clone(&revisions);
    rig.db.set_revision_listener(Some(Arc::new(move |_| {
        // Slow writes must not change how the files are split into batches.
        std::thread::sleep(Duration::from_millis(30));
        *seen.lock().unwrap() += 1;
    })));
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 200);
    let revisions = *revisions.lock().unwrap();
    assert!((4..=6).contains(&revisions), "{revisions}");
}

#[tokio::test(start_paused = true)]
async fn asked_for_files_come_first_and_show_at_once() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(40));
    let ids = |from: [&str; 2]| from.map(|name| rig.id(source, name)).to_vec();
    rig.reader.set_scan(source, ScanActivity::Identifying);
    rig.reader.request(ids(["clip000.mp4", "clip001.mp4"]));
    rig.reader.request(ids(["clip002.mp4", "clip003.mp4"]));
    rig.reader.set_online(source, true);

    // Well inside the five seconds a batch may wait.
    sleep(Duration::from_millis(1100)).await;
    assert!(rig.file(source, "clip002.mp4").metadata.width.is_some());

    sleep(Duration::from_secs(4)).await;
    assert_eq!(
        rig.opened()[..4],
        ["clip002.mp4", "clip003.mp4", "clip000.mp4", "clip001.mp4"]
    );
    assert_eq!(rig.read_count(source), 4);
    settle().await;
    assert_eq!(rig.read_count(source), 40);
}

#[tokio::test(start_paused = true)]
async fn only_the_latest_two_hundred_asked_for_are_remembered() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(230));
    rig.sources.meter.lock().unwrap().open_time = Duration::ZERO;
    rig.reader.set_metered(true);
    let all: Vec<u64> = rig.files(source).iter().map(|file| file.id).collect();
    rig.reader.request(all[..30].to_vec());
    rig.reader.request(all[30..].to_vec());
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 200);
}

#[tokio::test(start_paused = true)]
async fn a_metered_network_reads_only_what_is_asked_for_and_local_folders() {
    let rig = Rig::new();
    let server = rig.source(SourceKind::Webdav, &names(10));
    let share = rig.source(SourceKind::Smb, &names(10));
    let folder = rig.source(SourceKind::Local, &names(10));
    rig.reader.set_metered(true);
    for source in [server, share, folder] {
        rig.reader.set_online(source, true);
    }
    settle().await;
    assert_eq!(rig.read_count(folder), 10);
    assert_eq!(rig.peak(folder), 2);
    assert_eq!((rig.peak(server), rig.peak(share)), (0, 0));

    rig.reset_peaks();
    rig.reader.request(vec![
        rig.id(server, "clip000.mp4"),
        rig.id(server, "clip001.mp4"),
        rig.id(share, "clip000.mp4"),
    ]);
    settle().await;
    assert_eq!(rig.sources.meter.lock().unwrap().total_peak, 1);
    assert_eq!((rig.read_count(server), rig.read_count(share)), (2, 1));

    rig.reader.set_metered(false);
    settle().await;
    assert_eq!((rig.read_count(server), rig.read_count(share)), (10, 10));
}

#[tokio::test(start_paused = true)]
async fn a_restart_goes_on_where_it_stopped_and_then_asks_nothing() {
    let dir = std::env::temp_dir().join(format!("velox-media-info-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("library.db");
    let open = || Arc::new(VeloxDatabase::open(&path).unwrap());
    let files = names(12);

    let rig = Rig::on(open());
    let source = rig.source(SourceKind::Webdav, &files);
    let fs = rig.fs(source);
    rig.reader.set_online(source, true);
    sleep(Duration::from_millis(2500)).await;
    rig.reader.close();
    rig.reader.flush();
    let done = rig.read_count(source);
    assert_eq!(done, 4);
    drop(rig);

    let rig = Rig::on(open());
    rig.sources.files.lock().unwrap().insert(source, fs.clone());
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 12);
    assert_eq!(rig.opened().len(), 12 - done);
    drop(rig);

    let rig = Rig::on(open());
    rig.sources.files.lock().unwrap().insert(source, fs);
    rig.reader.set_online(source, true);
    settle().await;
    assert!(rig.opened().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_file_that_always_times_out_is_set_aside() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(10));
    rig.sources.meter.lock().unwrap().hang = vec!["clip002.mp4".into()];
    rig.reader.set_online(source, true);
    let tries = || {
        let opened = rig.opened();
        opened.iter().filter(|name| *name == "clip002.mp4").count()
    };

    sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(rig.read_count(source), 9);
    assert_eq!(tries(), 3);

    // A page asking for it gives it the same three chances, and no more.
    let left = rig.db.media_info_candidates(source, 100).unwrap();
    rig.reader.request(left.iter().map(|t| t.file_id).collect());
    sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(tries(), 6);
}

#[tokio::test(start_paused = true)]
async fn files_set_aside_while_a_source_was_down_are_read_when_it_is_back() {
    let rig = Rig::new();
    let source = rig.source(SourceKind::Webdav, &names(4));
    let fs = rig.fs(source);
    for name in names(4) {
        for _ in 0..3 {
            fs.push_read_error(&name, Some(FakeError::Interrupted));
        }
    }
    // One at a time, so that the count is exact.
    rig.reader.set_scan(source, ScanActivity::Identifying);
    rig.reader.set_online(source, true);
    sleep(Duration::from_secs(60 * 60)).await;
    assert_eq!(rig.opened().len(), 12, "every file is set aside");
    assert_eq!(rig.read_count(source), 0);

    rig.reader.set_online(source, false);
    rig.reader.set_online(source, true);
    settle().await;
    assert_eq!(rig.read_count(source), 4);
}
