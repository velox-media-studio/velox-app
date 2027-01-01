//! A source a video streams from gives one picture at a time.

use tokio::task::block_in_place;

use super::playback::{add_phone, Clips, Screen};
use super::*;
use crate::{FfiEndFileReason, FfiPlayerEvent};

/// Asks for five new pictures of `source` and checks how many of them the
/// server is asked for at once.
async fn assert_reads(app: &App, core: &FfiCore, clips: &Clips, source: u64, expected: usize) {
    let ids: Vec<u64> = {
        let db = rusqlite::Connection::open(app.dir.join("data/library.db")).unwrap();
        (0..5)
            .map(|_| {
                db.execute(
                    "INSERT INTO images (owner_type, owner_id, kind, last_used_at_epoch_sec,
                         created_at_epoch_sec, source_id, source_path, source_size_bytes)
                     SELECT 'movie', 1000 + count(*), 'poster', 0, 0, ?1,
                         'Clips/' || count(*) || '.png', ?2 FROM images",
                    rusqlite::params![source as i64, 100_000],
                )
                .unwrap();
                db.last_insert_rowid() as u64
            })
            .collect()
    };
    clips.hold_pictures.store(true, Ordering::SeqCst);
    let loads: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let request = core.image_request(id, 100);
            tokio::spawn(async move { request.load().await })
        })
        .collect();
    let held = || clips.pictures_held.load(Ordering::SeqCst);
    until("picture reads", || held() >= expected).await;
    // Time for one too many to arrive.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(held(), expected);
    clips.hold_pictures.store(false, Ordering::SeqCst);
    for load in loads {
        load.await.unwrap().expect("a picture");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_streaming_source_follows_what_is_playing() {
    let app = App::new();
    let (first, second) = (Clips::start().await, Clips::start().await);
    let core = app.open().await;
    let (one, two) = (first.add_to(&core).await, second.add_to(&core).await);
    let phone = add_phone(&app, &core, &["Clips/a.mkv"]).await;
    let screen = Screen::new(&app, &core);
    assert_reads(&app, &core, &first, one, 4).await;

    screen.play(one, "Clips/a.mkv").await.unwrap();
    assert_reads(&app, &core, &first, one, 1).await;
    assert_reads(&app, &core, &second, two, 4).await;
    // Another file of the same source.
    screen.play(one, "Clips/b.mkv").await.unwrap();
    assert_reads(&app, &core, &first, one, 1).await;
    // Another source.
    screen.play(two, "Clips/a.mkv").await.unwrap();
    assert_reads(&app, &core, &first, one, 4).await;
    assert_reads(&app, &core, &second, two, 1).await;
    // A file read directly takes over.
    screen.play(phone, "Clips/a.mkv").await.unwrap();
    assert_reads(&app, &core, &second, two, 4).await;

    // Switching within a source leaves nothing behind once stopped.
    screen.play(one, "Clips/a.mkv").await.unwrap();
    screen.play(one, "Clips/b.mkv").await.unwrap();
    // An open that fails leaves the playing file and its mark.
    screen.play(one, "Clips/none.mkv").await.unwrap_err();
    assert_reads(&app, &core, &first, one, 1).await;
    screen.stop();
    assert_reads(&app, &core, &first, one, 4).await;

    screen.play(one, "Clips/a.mkv").await.unwrap();
    screen.shutdown();
    assert_reads(&app, &core, &first, one, 4).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_and_abandoned_playback_leaves_no_mark() {
    let app = App::new();
    let clips = Clips::start().await;
    let core = app.open().await;
    let source = clips.add_to(&core).await;
    let screen = Screen::new(&app, &core);

    screen.play(source, "Clips/none.mkv").await.unwrap_err();
    assert_reads(&app, &core, &clips, source, 4).await;

    screen.player.refuse.store(true, Ordering::SeqCst);
    screen.play(source, "Clips/a.mkv").await.unwrap_err();
    screen.player.refuse.store(false, Ordering::SeqCst);
    assert_reads(&app, &core, &clips, source, 4).await;

    clips.hold_a.store(true, Ordering::SeqCst);
    let slow = screen.start(source, "Clips/a.mkv");
    until("the slow request", || clips.held.load(Ordering::SeqCst) > 0).await;
    screen.stop();
    assert_eq!(slow.await.unwrap(), Err(FfiSourceError::Cancelled));
    clips.hold_a.store(false, Ordering::SeqCst);
    assert_reads(&app, &core, &clips, source, 4).await;

    // Playback that fails gives the source back, and a retry takes it again.
    screen.play(source, "Clips/a.mkv").await.unwrap();
    let entry_id = 1;
    block_in_place(|| {
        for event in [
            FfiPlayerEvent::StartFile { entry_id },
            FfiPlayerEvent::FileLoaded,
            FfiPlayerEvent::EndFile {
                entry_id,
                reason: FfiEndFileReason::Error,
                error_code: -13,
            },
        ] {
            screen.session.on_event(event).unwrap();
        }
    });
    assert_reads(&app, &core, &clips, source, 4).await;
    block_in_place(|| screen.session.retry()).unwrap();
    assert_reads(&app, &core, &clips, source, 1).await;
    screen.stop();
    assert_reads(&app, &core, &clips, source, 4).await;
    screen.shutdown();
}
