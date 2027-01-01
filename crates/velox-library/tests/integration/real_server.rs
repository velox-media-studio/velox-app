//! The core against a real Jellyfin or Emby server holding the test media.
//!
//! Each test runs only with `VELOX_<KIND>_URL`, `_USER`, `_PASSWORD` and
//! `_MEDIA` (the server's media folder on this disk) set. The server also needs
//! the users `empty` (no password) and `disabled` (password `velox-test-off`,
//! disabled). It signs in with one wrong password per run and changes nothing
//! that anyone watched.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use velox_mediaserver::{ClientOptions, Session};
use velox_model::library::{FolderKind, SourceKind};
use velox_protocol::{DirEntry, EntryKind, FileSystem};
use velox_sources::{
    Draft, FolderSelection, MemorySecretStore, PathLocalRoots, SecretStore, ServerProblem,
    SourceError, SourceManager, SourceManagerConfig,
};
use velox_test_support::FakeFs;

use crate::common::{
    add_movie_folder, create_source, memory_db, pipeline_options, root_folders, run_pipeline,
};

const SAME_FILE: &str = "Car Nine (2017).mkv";

#[tokio::test(flavor = "multi_thread")]
async fn a_real_jellyfin_server_is_read_as_expected() {
    check("VELOX_JELLYFIN", SourceKind::Jellyfin, SourceKind::Emby).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_emby_server_is_read_as_expected() {
    check("VELOX_EMBY", SourceKind::Emby, SourceKind::Jellyfin).await;
}

fn files_under(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => files_under(&path, found),
            false => found.push(path),
        }
    }
}

async fn list(fs: &Arc<dyn FileSystem>, path: &str) -> Vec<DirEntry> {
    let mut listing = fs.list(path).await.unwrap();
    let mut entries = Vec::new();
    while let Some(batch) = listing.next_batch().await {
        entries.extend(batch.unwrap());
    }
    entries
}

async fn check(prefix: &str, kind: SourceKind, other: SourceKind) {
    let read = |name: &str| std::env::var(format!("{prefix}_{name}"));
    let (Ok(address), Ok(user), Ok(password), Ok(media)) =
        (read("URL"), read("USER"), read("PASSWORD"), read("MEDIA"))
    else {
        return;
    };
    let media = PathBuf::from(media);
    let db = memory_db();
    let secrets = MemorySecretStore::new();
    let manager = SourceManager::new_with_real_clock(
        Arc::clone(&db),
        secrets.clone(),
        Arc::new(PathLocalRoots),
        SourceManagerConfig::default(),
    );
    let draft = |kind, user: &str, password: &str| {
        Draft::new(kind, address.clone())
            .with_username(user)
            .with_password(password)
    };

    // Signing in.
    let refused = manager.connect(draft(kind, &user, "velox-wrong")).await;
    assert!(
        matches!(refused, Err(SourceError::WrongPassword)),
        "wrong password: {:?}",
        refused.err()
    );
    let refused = manager
        .connect(draft(kind, "disabled", "velox-test-off"))
        .await;
    assert!(
        matches!(
            refused,
            Err(SourceError::Server(ServerProblem::AccountDisabled))
        ),
        "disabled: {:?}",
        refused.err()
    );
    manager
        .connect(draft(kind, "empty", ""))
        .await
        .expect("empty password");
    // Asked for as the other kind, the server is still recognised.
    let connection = manager
        .connect(draft(other, &user, &password))
        .await
        .unwrap();
    assert_eq!(connection.kind(), kind);
    let all = [FolderSelection {
        path: String::new(),
        kind: FolderKind::Auto,
    }];
    let suggested = connection.suggest_folders().await;
    println!("suggested: {suggested:#?}");
    let source = connection.save("Server", false, &all).await.unwrap().id;

    // Libraries.
    let server = manager.media_server(source).await.unwrap().unwrap();
    let libraries = server.libraries().await.unwrap();
    let library = |name: &str| libraries.iter().find(|one| one.name == name).unwrap();
    let movie_folders = std::fs::read_dir(media.join("Movies")).unwrap().count() as u64;
    assert_eq!(library("Movies").movies, Some(movie_folders));
    assert_eq!(library("TV Shows").shows, Some(4));
    assert!(library("Music").is_locked());
    assert!(!library("Home Videos").is_locked());

    // Browsing every folder, and reading the files behind it.
    let mut on_disk = Vec::new();
    files_under(&media, &mut on_disk);
    let mut by_size: HashMap<u64, Vec<PathBuf>> = HashMap::new();
    for path in on_disk {
        let size = std::fs::metadata(&path).unwrap().len();
        by_size.entry(size).or_default().push(path);
    }
    let fs = manager.file_system(source);
    let mut folders = vec![(String::new(), String::new())];
    let mut videos = Vec::new();
    let mut subtitles = Vec::new();
    while let Some((path, shown)) = folders.pop() {
        for entry in list(&fs, &path).await {
            let name = format!("{shown}/{}", entry.name);
            match entry.kind {
                EntryKind::Directory => folders.push((entry.path, name)),
                _ if entry.name.ends_with(".srt") || entry.name.ends_with(".ass") => {
                    subtitles.push((entry, name));
                }
                _ => videos.push((entry, name)),
            }
        }
    }
    videos.sort_by(|a, b| a.1.cmp(&b.1));
    let (mut read, mut discs) = (0, 0);
    for (entry, name) in &videos {
        println!("video {name}");
        if velox_sources::media_server::is_disc_path(&entry.path) {
            discs += 1;
            assert!(fs.open(&entry.path).await.is_err(), "{name}");
            continue;
        }
        let file = fs.open(&entry.path).await.expect(name);
        let length = file.content_length();
        let same = by_size.get(&length).expect(name);
        for offset in [0, length / 2, length.saturating_sub(1024)] {
            let size = 1024.min(length - offset) as usize;
            let got = file.read_at(offset, size).await.expect(name);
            let range = offset as usize..offset as usize + size;
            assert!(
                same.iter()
                    .any(|path| std::fs::read(path).unwrap()[range.clone()] == got[..]),
                "{name} at {offset}"
            );
        }
        read += 1;
    }
    println!("read {read} videos, {discs} discs");
    assert!(read > 60, "{read}");
    assert_eq!(subtitles.len(), 2, "{subtitles:?}");
    for (entry, name) in &subtitles {
        println!("subtitle {name}");
        let bytes = fs.read_small(&entry.path, 1 << 20).await.expect(name);
        let text = String::from_utf8_lossy(&bytes);
        let wanted = match entry.name.ends_with(".ass") {
            true => "外挂 ASS 字幕",
            false => "External SRT line",
        };
        assert!(text.contains(wanted), "{name}: {text}");
    }

    // Import, next to a folder holding one of the same films.
    let local = create_source(&db);
    let local_fs = FakeFs::new();
    let size = std::fs::metadata(media.join("Movies").join("Car Nine (2017)").join(SAME_FILE))
        .unwrap()
        .len();
    add_movie_folder(&local_fs, "Films", &[(SAME_FILE, size)]);
    root_folders(&local_fs, &["Films"]);
    let mut options = pipeline_options();
    options.library_from_names = true;
    let pipeline = velox_library::LibraryPipeline::new(Arc::clone(&db), options);
    run_pipeline(&db, &pipeline, &Arc::new(local_fs), local).await;
    pipeline
        .run_server(
            source,
            server.clone(),
            "",
            true,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();

    let files = db.list_library_files_for_source(source).unwrap();
    let links = db
        .list_file_links(&files.iter().map(|file| file.id).collect::<Vec<_>>())
        .unwrap();
    println!("imported {} files", files.len());
    let mut movies: Vec<u64> = links.iter().filter_map(|link| link.movie_id).collect();
    movies.sort_unstable();
    movies.dedup();
    assert_eq!(movies.len() as u64, movie_folders - discs, "movies");
    let of = |title: &str| {
        movies
            .iter()
            .map(|id| db.get_movie_detail(*id).unwrap().unwrap())
            .find(|detail| detail.movie.title == title)
            .unwrap_or_else(|| panic!("{title}"))
    };
    assert_eq!(of("Two Tides").versions.len(), 2);
    for title in ["纸灯笼 与 猫", "Rain & Shine's Café #1, 50% [draft]"] {
        of(title);
    }
    let merged = of("Car Nine");
    assert_eq!(merged.versions.len(), 2, "one entry from both sources");
    println!("{:#?}", merged.movie);
    println!("people {:?}", merged.people);
    assert_eq!(merged.movie.year, Some(2017));
    assert!(merged.movie.overview.is_some(), "overview");
    assert!(merged.poster.is_some(), "poster");
    assert!(merged.backdrop.is_some(), "backdrop");
    for (detail, image) in [(&merged, "primary"), (&merged, "backdrop")] {
        let records = db
            .list_images(velox_model::library::MediaRef::Movie(detail.movie.id))
            .unwrap();
        let path = records
            .iter()
            .filter_map(|record| record.sidecar.as_ref())
            .map(|sidecar| sidecar.path.clone())
            .find(|path| path.ends_with(&format!(".{image}.jpg")))
            .unwrap_or_else(|| panic!("{image}: {records:?}"));
        let bytes = fs.read_small(&path, 10 << 20).await.unwrap();
        assert!(bytes.starts_with(&[0xff, 0xd8]), "{image}");
    }

    // Two episodes in one file are two episodes.
    let show = links
        .iter()
        .flat_map(|link| link.show_ids.clone())
        .map(|id| db.get_show_detail(id).unwrap().unwrap())
        .find(|detail| detail.show.title == "Harbor Clock")
        .unwrap();
    let file_of = |number| {
        show.seasons
            .iter()
            .flat_map(|season| &season.episodes)
            .find(|one| one.episode.season_number == 1 && one.episode.episode_number == number)
            .and_then(|one| one.file_id)
            .unwrap_or_else(|| panic!("episode {number}"))
    };
    assert_eq!(file_of(2), file_of(3));

    // Asking only for what changed loses nothing.
    pipeline
        .run_server(
            source,
            server.clone(),
            "",
            false,
            CancellationToken::new(),
            |_| {},
        )
        .await
        .unwrap();
    let again = db.list_library_files_for_source(source).unwrap();
    assert_eq!(again.len(), files.len());
    assert!(again
        .iter()
        .all(|file| file.missing_since_epoch_sec.is_none()));

    // A token the server no longer knows is replaced, once.
    let reference = format!("velox.session.{source}");
    let stored = || -> Session {
        serde_json::from_str(secrets.load(&reference).unwrap().unwrap().expose()).unwrap()
    };
    let first = stored();
    let options = ClientOptions {
        device_id: first.device_id.clone(),
        ..ClientOptions::default()
    };
    velox_mediaserver::resume(first.clone(), &options)
        .await
        .unwrap()
        .logout()
        .await
        .unwrap();
    assert!(
        velox_mediaserver::resume(first.clone(), &options)
            .await
            .is_err(),
        "the server ended the session"
    );
    assert!(!list(&fs, "").await.is_empty(), "signed in again");
    let second = stored();
    assert_ne!(first.token, second.token);

    // Removing the source signs out, without waiting for the server.
    manager.remove_source(source).await.unwrap();
    let mut signed_in = true;
    for _ in 0..50 {
        signed_in = velox_mediaserver::resume(second.clone(), &options)
            .await
            .is_ok();
        if !signed_in {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(!signed_in, "signed out");
}
