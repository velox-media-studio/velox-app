//! Callbacks, cancelling, closing and cost.

use super::super::cursor::FfiCancel;
use super::*;
use crate::library::FfiFolderKind;

const FILES: [&str; 2] = ["Test Clip Alpha (2019).mkv", "Test Clip Beta (2021).mkv"];

async fn save_local(core: &FfiCore) -> FfiSourceInfo {
    core.sources()
        .start_connect(draft(FfiSourceKind::Local, "documents:"))
        .result()
        .await
        .unwrap()
        .save("Films".into(), false, Vec::new())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn callbacks_may_call_back_be_slow_or_panic() {
    let app = App::new();
    app.local_folder("documents:", "Films", &FILES);
    let core = app.open().await;
    let source = save_local(&core).await;
    core.library()
        .set_folder_in_library(source.id, String::new(), true, FfiFolderKind::Movie)
        .await
        .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let weak = Arc::downgrade(&core);
    *app.events.hook.lock().unwrap() = Some(Box::new(move |_| {
        let Some(core) = weak.upgrade() else { return };
        // Synchronous and awaited calls from inside the callback.
        core.scan_states();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        runtime.block_on(core.sources().list()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        if counted.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
            panic!("listener failure");
        }
    }));
    core.start_scan(source.id, None).unwrap();
    until("final state despite a bad listener", || {
        app.events.finished_scans() == 1
    })
    .await;
    assert!(matches!(
        app.events.scans().last(),
        Some(FfiScanPhase::Completed { added: 2, .. })
    ));
    // Callbacks keep coming after one has panicked.
    until("later callbacks", || calls.load(Ordering::SeqCst) > 1).await;

    // Closing from inside a callback does not deadlock.
    let weak = Arc::downgrade(&core);
    *app.events.hook.lock().unwrap() = Some(Box::new(move |_| {
        if let Some(core) = weak.upgrade() {
            core.shutdown();
        }
    }));
    core.start_scan(source.id, None).unwrap();
    until("closed from the callback", || core.inner.is_closed()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failing_app_services_become_errors() {
    let app = App::new();
    app.local_folder("documents:", "Films", &FILES);
    let server = Server::start().await;
    let core = app.open().await;

    app.secrets.broken.store(true, Ordering::SeqCst);
    let connection = core
        .sources()
        .start_connect(server.draft("first"))
        .result()
        .await
        .unwrap();
    let saved = connection.save("S".into(), false, Vec::new()).await;
    assert!(matches!(saved, Err(FfiSourceError::KeychainUnavailable)));
    assert!(core.sources().list().await.unwrap().is_empty());

    app.roots.broken.store(true, Ordering::SeqCst);
    let refused = core
        .sources()
        .start_connect(draft(FfiSourceKind::Local, "documents:"))
        .result()
        .await;
    assert!(matches!(refused, Err(FfiSourceError::Other)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everything_slow_can_be_cancelled() {
    let app = App::new();
    let server = Server::start().await;
    let core = app.open().await;
    let sources = core.sources();
    let source = sources
        .start_connect(server.draft("first"))
        .result()
        .await
        .unwrap()
        .save("S".into(), false, Vec::new())
        .await
        .unwrap();
    core.library()
        .set_folder_in_library(source.id, String::new(), true, FfiFolderKind::Movie)
        .await
        .unwrap();
    server.hang.store(true, Ordering::SeqCst);
    let asked = || server.server.requests.load(Ordering::SeqCst);

    let before = asked();
    let attempt = sources.start_connect(FfiSourceDraft {
        address: format!("{}other/", server.address()),
        ..server.draft("first")
    });
    until("connect request", || asked() > before).await;
    attempt.cancel();
    assert!(matches!(
        attempt.result().await,
        Err(FfiSourceError::Cancelled)
    ));

    let cursor = sources.open_folder(source.id, "Movies".into(), by_name(), false);
    let before = asked();
    let (next, ()) = tokio::join!(cursor.next(), async {
        until("listing request", || asked() > before).await;
        cursor.cancel();
    });
    assert!(next.unwrap().is_none());
    assert!(cursor.next().await.unwrap().is_none());

    let counts = sources.summarize(source.id, vec!["Movies".into()]);
    let before = asked();
    let (next, ()) = tokio::join!(counts.next(), async {
        until("summary request", || asked() > before).await;
        counts.cancel();
    });
    assert!(next.unwrap().is_none());

    for operation in 0..3 {
        let cancel = FfiCancel::new();
        let id = source.id;
        let update = FfiConnectionUpdate {
            address: Some(format!("{}elsewhere/", server.address())),
            username: None,
            password: None,
            clear_password: false,
            domain: None,
            trusted_certificate: None,
        };
        let before = asked();
        let work = async {
            match operation {
                0 => sources
                    .suggest_folders(id, Some(Arc::clone(&cancel)))
                    .await
                    .map(drop),
                1 => sources.check(id, Some(Arc::clone(&cancel))).await.map(drop),
                _ => {
                    sources
                        .update_connection(id, update, Some(Arc::clone(&cancel)))
                        .await
                }
            }
        };
        let (result, ()) = tokio::join!(work, async {
            // A check may join one already waiting on the server.
            if operation != 1 {
                until("request", || asked() > before).await;
            }
            cancel.cancel();
        });
        assert_eq!(result, Err(FfiSourceError::Cancelled), "{operation}");
    }
    assert_eq!(
        sources.list().await.unwrap()[0].display_address,
        server.address()
    );

    core.start_scan(source.id, None).unwrap();
    core.start_scan(source.id, None).unwrap();
    until("listing", || {
        app.events.scans().contains(&FfiScanPhase::Listing)
    })
    .await;
    core.cancel_scan(source.id);
    until("cancelled", || app.events.finished_scans() == 1).await;
    assert_eq!(app.events.scans().last(), Some(&FfiScanPhase::Cancelled));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closing_with_work_in_flight() {
    let app = App::new();
    let server = Server::start().await;
    let core = app.open().await;
    let sources = core.sources();
    let source = sources
        .start_connect(server.draft("first"))
        .result()
        .await
        .unwrap()
        .save("S".into(), false, Vec::new())
        .await
        .unwrap();
    core.library()
        .set_folder_in_library(source.id, String::new(), true, FfiFolderKind::Movie)
        .await
        .unwrap();
    server.hang.store(true, Ordering::SeqCst);
    core.start_scan(source.id, None).unwrap();
    until("listing", || {
        app.events.scans().contains(&FfiScanPhase::Listing)
    })
    .await;
    let cursor = sources.open_folder(source.id, "Movies".into(), by_name(), false);
    let before = server.server.requests.load(Ordering::SeqCst);
    let (next, ()) = tokio::join!(cursor.next(), async {
        until("listing request", || {
            server.server.requests.load(Ordering::SeqCst) > before
        })
        .await;
        core.shutdown();
        core.shutdown();
    });
    assert!(matches!(next, Err(FfiSourceError::Closed)), "{next:?}");
    assert!(matches!(sources.list().await, Err(FfiSourceError::Closed)));
    assert_eq!(
        core.start_scan(source.id, None),
        Err(FfiSourceError::Closed)
    );
    // The library handle may or may not still answer; it must not panic.
    let _ = core.library().list_sources().await;
    core.set_foreground(true);
    core.on_network_changed();
    // Released on a thread that belongs to a runtime.
    drop(core);
}

// Counting threads and reading a thread's CPU time are only written for Unix.
#[cfg(unix)]
pub(super) fn thread_count() -> usize {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_dir("/proc/self/task").map_or(0, |tasks| tasks.count())
    }
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: the kernel fills at most `size` bytes of a zeroed struct.
        unsafe {
            let mut info: libc::proc_taskinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDTASKINFO,
                0,
                std::ptr::from_mut(&mut info).cast(),
                size,
            );
            info.pti_threadnum as usize
        }
    }
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    {
        0
    }
}

/// Runs in a process of its own, where no other test adds threads.
#[cfg(unix)]
#[test]
fn opening_and_closing_leaks_no_threads() {
    const CHILD: &str = "VELOX_CORE_THREAD_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let name = "native_core::tests::behaviour::opening_and_closing_leaks_no_threads";
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
        assert!(text.contains("threads after"), "child ran nothing: {text}");
        print!("{text}");
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let app = App::new();
        app.local_folder("documents:", "Films", &FILES);
        let round = || async {
            let core = app.open().await;
            core.sources().list().await.unwrap();
            drop(core);
        };
        let core = app.open().await;
        save_local(&core).await;
        drop(core);
        round().await;
        // The baseline is taken once the count has stopped moving.
        let (mut baseline, mut unchanged) = (0, 0);
        until("settled", || {
            let count = thread_count();
            unchanged = if count == baseline { unchanged + 1 } else { 0 };
            baseline = count;
            unchanged >= 40
        })
        .await;
        for _ in 0..50 {
            round().await;
        }
        until("threads gone", || thread_count() <= baseline).await;
        println!(
            "threads after 50 rounds: {} (baseline {baseline})",
            thread_count()
        );
    });
}

#[cfg(unix)]
fn thread_cpu() -> Duration {
    // SAFETY: `clock_gettime` only writes the timespec passed to it.
    let time = unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time);
        time
    };
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn converting_ten_thousand_entries() {
    let app = App::new();
    let folder = app.dir.join("Big");
    std::fs::create_dir_all(&folder).unwrap();
    for index in 0..10_000 {
        std::fs::File::create(folder.join(format!("Test Clip {index:05}.mkv"))).unwrap();
    }
    app.roots
        .folders
        .lock()
        .unwrap()
        .insert("documents:".into(), folder);
    let core = app.open().await;
    let connection = core
        .sources()
        .start_connect(draft(FfiSourceKind::Local, "documents:"))
        .result()
        .await
        .unwrap();
    let source = connection
        .save("Big".into(), false, Vec::new())
        .await
        .unwrap();
    let shared = Arc::clone(&core.inner);
    let snapshot = core
        .inner
        .runtime_handle()
        .spawn(async move {
            let query = folder_query(by_name(), false);
            let mut cursor = shared
                .manager()
                .open_folder(source.id, "", query)
                .await
                .unwrap();
            let mut last = None;
            while let Some(snapshot) = cursor.next().await {
                last = Some(snapshot.unwrap());
            }
            last.unwrap()
        })
        .await
        .unwrap();
    assert_eq!(snapshot.entries.len(), 10_000);

    let started = thread_cpu();
    let converted = FfiFolderSnapshot::from(snapshot);
    let converted_in = thread_cpu() - started;
    let buffer = <FfiFolderSnapshot as uniffi::Lower<crate::UniFfiTag>>::lower(converted);
    let lowered_in = thread_cpu() - started - converted_in;
    println!("10000 entries: convert {converted_in:?}, serialize {lowered_in:?}");
    buffer.destroy();
    assert!(converted_in + lowered_in < Duration::from_secs(1));
}
