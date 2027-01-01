use crate::support;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use support::{start_server, Response};
use velox_metadata::{
    find_episode_images, find_movie_images, find_season_images, find_show_images, ImageError,
    ImageStore, MAX_IMAGE_BYTES,
};
use velox_model::library::ImageKind;

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "velox_metadata_{label}_{}_{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(&[0, 0, 0, 13]);
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 2, 0, 0, 0]);
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    bytes
}

fn jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xD8];
    // APP0 segment with 14 bytes of payload.
    bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
    bytes.extend_from_slice(&[0u8; 14]);
    // SOF0 segment.
    bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.push(3);
    bytes.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    bytes.extend_from_slice(&[0xFF, 0xD9]);
    bytes
}

fn webp_vp8x(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(30u32 - 8).to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(b"VP8X");
    bytes.extend_from_slice(&10u32.to_le_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 0]);
    let w = width - 1;
    let h = height - 1;
    bytes.extend_from_slice(&[w as u8, (w >> 8) as u8, (w >> 16) as u8]);
    bytes.extend_from_slice(&[h as u8, (h >> 8) as u8, (h >> 16) as u8]);
    bytes
}

fn webp_vp8l(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(30u32 - 8).to_le_bytes());
    bytes.extend_from_slice(b"WEBP");
    bytes.extend_from_slice(b"VP8L");
    bytes.extend_from_slice(&[0u8; 4]);
    bytes.push(0x2F);
    let bits = ((width - 1) & 0x3FFF) | (((height - 1) & 0x3FFF) << 14);
    bytes.extend_from_slice(&bits.to_le_bytes());
    bytes.push(0);
    bytes
}

fn list_files(root: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            list_files(&path, &relative, out);
        } else {
            out.push(relative);
        }
    }
}

#[test]
fn store_bytes_accepts_supported_formats_and_reads_header_dimensions() {
    let dir = TempDir::new("bytes");
    let store = ImageStore::new(&dir.path);
    let cases = [
        (jpeg_bytes(640, 360), "jpg", 640, 360),
        (png_bytes(800, 450), "png", 800, 450),
        (webp_vp8x(1024, 768), "webp", 1024, 768),
        (webp_vp8l(320, 240), "webp", 320, 240),
    ];
    for (bytes, extension, width, height) in cases {
        let stored = store.store_bytes(&bytes).unwrap();
        assert_eq!(stored.width, width);
        assert_eq!(stored.height, height);
        assert_eq!(stored.size_bytes, bytes.len() as u64);
        assert!(stored.relative_path.ends_with(&format!(".{extension}")));
        let parts: Vec<_> = stored.relative_path.split('/').collect();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].len(), 2);
        assert!(stored.relative_path.ends_with(&format!(
            "{}.{}",
            &parts[1][..parts[1].len() - extension.len() - 1],
            extension
        )));
        let absolute = dir.path.join(&stored.relative_path);
        assert_eq!(fs::read(absolute).unwrap(), bytes);
    }
    let stored = store.store_bytes(&png_bytes(10, 20)).unwrap();
    assert_eq!((stored.width, stored.height), (10, 20));
    assert_eq!(
        store.store_bytes(b"GIF89a-not-supported").unwrap_err(),
        ImageError::UnsupportedFormat
    );
    assert_eq!(
        store.store_bytes(&png_bytes(10, 20)[..20]).unwrap_err(),
        ImageError::InvalidImage
    );
    let oversized = vec![0u8; MAX_IMAGE_BYTES as usize + 1];
    assert_eq!(
        store.store_bytes(&oversized).unwrap_err(),
        ImageError::TooLarge
    );
}

#[tokio::test]
async fn downloads_from_url_and_detects_content_type() {
    let dir = TempDir::new("url");
    let store = Arc::new(ImageStore::new(&dir.path));
    let server = start_server(|request| match request.path() {
        "/ok.png" => Response::bytes(200, "image/png", png_bytes(300, 200)),
        "/wrong-ext.jpg" => Response::bytes(200, "image/jpeg", png_bytes(320, 180)),
        "/missing.jpg" => Response::json(404, serde_json::json!({})),
        "/broken.jpg" => Response::text(200, "not an image"),
        "/big.jpg" => Response::new(200).declared_length((MAX_IMAGE_BYTES + 1) as usize),
        _ => Response::json(404, serde_json::json!({})),
    })
    .await;
    let stored = store
        .store_from_url(&format!("{}/ok.png", server.base_url))
        .await
        .unwrap();
    assert_eq!((stored.width, stored.height), (300, 200));
    assert!(stored.relative_path.ends_with(".png"));
    assert_eq!(stored.size_bytes, png_bytes(300, 200).len() as u64);

    let wrong = store
        .store_from_url(&format!("{}/wrong-ext.jpg", server.base_url))
        .await
        .unwrap();
    assert!(wrong.relative_path.ends_with(".png"));

    assert_eq!(
        store
            .store_from_url(&format!("{}/missing.jpg", server.base_url))
            .await
            .unwrap_err(),
        ImageError::NotFound
    );
    assert!(matches!(
        store
            .store_from_url(&format!("{}/broken.jpg", server.base_url))
            .await
            .unwrap_err(),
        ImageError::UnsupportedFormat | ImageError::InvalidImage
    ));
    assert_eq!(
        store
            .store_from_url(&format!("{}/big.jpg", server.base_url))
            .await
            .unwrap_err(),
        ImageError::TooLarge
    );
    assert_eq!(
        store
            .store_from_url("ftp://example.invalid/x.jpg")
            .await
            .unwrap_err(),
        ImageError::InvalidUrl
    );
}

#[tokio::test]
async fn concurrent_same_url_downloads_once_and_limits_parallelism() {
    let dir = TempDir::new("dedup");
    let store = Arc::new(ImageStore::new(&dir.path));
    let server = start_server(|_request| {
        Response::bytes(200, "image/png", png_bytes(100, 100)).delay(Duration::from_millis(100))
    })
    .await;
    let url = format!("{}/same.png", server.base_url);
    let mut handles = Vec::new();
    for _ in 0..5 {
        let store = store.clone();
        let url = url.clone();
        handles.push(tokio::spawn(
            async move { store.store_from_url(&url).await },
        ));
    }
    let mut paths = Vec::new();
    for handle in handles {
        paths.push(handle.await.unwrap().unwrap().relative_path);
    }
    assert!(paths.windows(2).all(|pair| pair[0] == pair[1]));
    {
        let requests = server.requests.lock().unwrap();
        let same_count = requests
            .iter()
            .filter(|request| request.path() == "/same.png")
            .count();
        assert_eq!(same_count, 1);
    }

    let parallel_server = start_server(|_request| {
        Response::bytes(200, "image/png", png_bytes(50, 50)).delay(Duration::from_millis(80))
    })
    .await;
    let mut handles = Vec::new();
    for index in 0..8 {
        let store = store.clone();
        let url = format!("{}/image{index}.png", parallel_server.base_url);
        handles.push(tokio::spawn(
            async move { store.store_from_url(&url).await },
        ));
    }
    for handle in handles {
        handle.await.unwrap().unwrap();
    }
    let max_active = parallel_server.active_max.load(Ordering::SeqCst);
    assert!(max_active <= 4, "max active downloads was {max_active}");
    assert!(max_active >= 2, "downloads did not run in parallel");
}

#[tokio::test]
async fn failed_urls_are_not_retried_immediately() {
    let dir = TempDir::new("failures");
    let store = Arc::new(ImageStore::new(&dir.path));
    let server = start_server(|request| match request.path() {
        "/missing.png" => Response::json(404, serde_json::json!({})),
        "/error.png" => Response::json(500, serde_json::json!({})),
        _ => Response::json(404, serde_json::json!({})),
    })
    .await;
    let missing = format!("{}/missing.png", server.base_url);
    assert_eq!(
        store.store_from_url(&missing).await.unwrap_err(),
        ImageError::NotFound
    );
    assert_eq!(
        store.store_from_url(&missing).await.unwrap_err(),
        ImageError::NotFound
    );
    let error = format!("{}/error.png", server.base_url);
    assert_eq!(
        store.store_from_url(&error).await.unwrap_err(),
        ImageError::HttpStatus(500)
    );
    assert_eq!(
        store.store_from_url(&error).await.unwrap_err(),
        ImageError::HttpStatus(500)
    );
    let requests = server.requests.lock().unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path() == "/missing.png")
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.path() == "/error.png")
            .count(),
        1
    );
}

#[tokio::test]
async fn cancellation_leaves_no_temporary_files() {
    let dir = TempDir::new("cancel");
    let store = Arc::new(ImageStore::new(&dir.path));
    let server = start_server(|_| {
        Response::bytes(200, "image/png", png_bytes(100, 100))
            .delay_before_body(Duration::from_secs(3))
    })
    .await;
    let url = format!("{}/slow.png", server.base_url);
    let task_store = store.clone();
    let handle = tokio::spawn(async move { task_store.store_from_url(&url).await });
    tokio::time::sleep(Duration::from_millis(120)).await;
    handle.abort();
    let _ = handle.await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let mut files = Vec::new();
    list_files(&dir.path, "", &mut files);
    assert!(
        files.is_empty(),
        "unexpected files after cancellation: {files:?}"
    );
    assert!(!files.iter().any(|path| path.contains(".tmp-")));
}

#[test]
fn remove_and_clean_orphans_stay_inside_root() {
    let dir = TempDir::new("remove");
    let store = ImageStore::new(&dir.path);
    let kept = store.store_bytes(&png_bytes(10, 10)).unwrap();
    let removed = store.store_bytes(&png_bytes(20, 20)).unwrap();
    let old_orphan = store.store_bytes(&png_bytes(25, 25)).unwrap();
    let known = vec![kept.relative_path.clone()];

    // Fresh own orphan files are kept until they are at least one hour old.
    assert!(store.clean_orphans(&known).unwrap().is_empty());
    assert!(dir.path.join(&old_orphan.relative_path).exists());

    let future = SystemTime::now() + Duration::from_secs(2 * 60 * 60);
    let cleaned = store.clean_orphans_at(&known, future).unwrap();
    assert!(cleaned.contains(&removed.relative_path));
    assert!(cleaned.contains(&old_orphan.relative_path));
    assert!(dir.path.join(&kept.relative_path).exists());
    assert!(!dir.path.join(&removed.relative_path).exists());

    // Foreign files and invalid paths are never deleted.
    fs::create_dir_all(dir.path.join("notes")).unwrap();
    fs::write(dir.path.join("notes/user.txt"), b"keep").unwrap();
    fs::create_dir_all(dir.path.join("ab")).unwrap();
    fs::write(dir.path.join("ab/foreign.jpg"), b"keep").unwrap();
    let temp_hash = format!("ab{}", "0".repeat(30));
    let temp_path = format!("ab/.tmp-1-2-{temp_hash}");
    fs::write(dir.path.join(&temp_path), b"temp").unwrap();
    let cleaned = store
        .clean_orphans_at(std::slice::from_ref(&kept.relative_path), future)
        .unwrap();
    assert_eq!(cleaned, vec![temp_path.clone()]);
    assert!(dir.path.join("notes/user.txt").exists());
    assert!(dir.path.join("ab/foreign.jpg").exists());
    assert!(!dir.path.join(&temp_path).exists());
    assert!(store.clean_orphans(&["../outside".to_string()]).is_err());
    assert!(store.clean_orphans(&["/abs/path".to_string()]).is_err());
    assert!(store.clean_orphans(&["a/../b".to_string()]).is_err());

    let stored = store.store_bytes(&png_bytes(30, 30)).unwrap();
    let listed = store
        .remove(std::slice::from_ref(&stored.relative_path))
        .unwrap();
    assert_eq!(listed, vec![stored.relative_path.clone()]);
    assert!(!dir.path.join(&stored.relative_path).exists());
    assert!(store.remove(&["ab/foreign.jpg".to_string()]).is_err());
    assert!(dir.path.join("ab/foreign.jpg").exists());
    assert!(store.remove(&["../escape.png".to_string()]).is_err());
    assert!(store.remove(&["/absolute.png".to_string()]).is_err());
    assert!(store.remove(&["a\\b.png".to_string()]).is_err());
    let missing_valid = format!("ab/{temp_hash}.jpg");
    assert!(store.remove(&[missing_valid]).unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn symlinks_are_never_followed_or_deleted() {
    use std::os::unix::fs::symlink;
    let outside_dir = TempDir::new("outside");
    let outside_file = outside_dir.path.join("target.png");
    fs::write(&outside_file, b"outside").unwrap();

    let dir = TempDir::new("symlink");
    let store = ImageStore::new(&dir.path);
    fs::create_dir_all(dir.path.join("ab")).unwrap();
    let hash = format!("ab{}", "1".repeat(30));
    let relative = format!("ab/{hash}.jpg");
    symlink(&outside_file, dir.path.join(&relative)).unwrap();
    symlink(&outside_dir.path, dir.path.join("linked-dir")).unwrap();

    assert!(store.remove(std::slice::from_ref(&relative)).is_err());
    assert!(outside_file.exists());
    let future = SystemTime::now() + Duration::from_secs(2 * 60 * 60);
    let cleaned = store.clean_orphans_at::<String>(&[], future).unwrap();
    assert!(cleaned.is_empty());
    assert!(outside_file.exists());
    assert!(dir
        .path
        .join(&relative)
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
}

fn pairs(items: &[(ImageKind, String)]) -> Vec<(ImageKind, &str)> {
    items
        .iter()
        .map(|(kind, path)| (*kind, path.as_str()))
        .collect()
}

#[test]
fn local_movie_images_and_shared_folder_rules() {
    let folder = vec![
        "Movie.2020.mkv".to_string(),
        "Poster.JPG".to_string(),
        "fanart.png".to_string(),
        "logo.WEBP".to_string(),
        "Movie.2020.jpg".to_string(),
        "season01-poster.jpg".to_string(),
        "movie.nfo".to_string(),
    ];
    let found = find_movie_images("Movie.2020.mkv", &folder, false);
    let found_pairs = pairs(&found);
    assert!(found_pairs.contains(&(ImageKind::Poster, "Poster.JPG")));
    assert!(found_pairs.contains(&(ImageKind::Backdrop, "fanart.png")));
    assert!(found_pairs.contains(&(ImageKind::Logo, "logo.WEBP")));
    assert!(found_pairs.contains(&(ImageKind::Poster, "Movie.2020.jpg")));
    assert!(!found_pairs
        .iter()
        .any(|(_, path)| path.contains("season01-poster")));
    assert!(!found_pairs.iter().any(|(_, path)| path.ends_with(".nfo")));
    // Poster-like generic name outranks exact video name.
    assert!(
        found_pairs
            .iter()
            .position(|(kind, path)| *kind == ImageKind::Poster && *path == "Poster.JPG")
            .unwrap()
            < found_pairs
                .iter()
                .position(|(kind, path)| *kind == ImageKind::Poster && *path == "Movie.2020.jpg")
                .unwrap()
    );

    let multi = vec![
        "A.mkv".to_string(),
        "B.mkv".to_string(),
        "poster.jpg".to_string(),
        "fanart.png".to_string(),
        "A-poster.jpg".to_string(),
        "A-fanart.jpg".to_string(),
        "A-clearlogo.png".to_string(),
        "A.jpg".to_string(),
    ];
    let shared = find_movie_images("A.mkv", &multi, true);
    let shared_pairs = pairs(&shared);
    assert!(!shared_pairs.iter().any(|(_, path)| *path == "poster.jpg"));
    assert!(!shared_pairs.iter().any(|(_, path)| *path == "fanart.png"));
    assert!(shared_pairs.contains(&(ImageKind::Poster, "A-poster.jpg")));
    assert!(shared_pairs.contains(&(ImageKind::Backdrop, "A-fanart.jpg")));
    assert!(shared_pairs.contains(&(ImageKind::Logo, "A-clearlogo.png")));
    assert!(shared_pairs.contains(&(ImageKind::Poster, "A.jpg")));

    // Multi-version / multi-part movies pass shared_folder=false.
    let versions = vec![
        "A.mkv".to_string(),
        "A.part2.mkv".to_string(),
        "poster.jpg".to_string(),
    ];
    let single = find_movie_images("A.mkv", &versions, false);
    assert!(pairs(&single).contains(&(ImageKind::Poster, "poster.jpg")));
}

#[test]
fn local_show_season_and_episode_images_are_separated() {
    let show = vec![
        "poster.jpg".to_string(),
        "fanart.jpg".to_string(),
        "clearlogo.png".to_string(),
        "season01-poster.png".to_string(),
        "season1-poster.jpg".to_string(),
        "season-specials-poster.webp".to_string(),
        "folder.jpg".to_string(),
        "Show.S01E02.mkv".to_string(),
        "Show.S01E02-thumb.jpg".to_string(),
        "Show.S01E02.jpg".to_string(),
    ];
    let show_matches = find_show_images(&show);
    let show_pairs = pairs(&show_matches);
    assert!(show_pairs.contains(&(ImageKind::Poster, "poster.jpg")));
    assert!(show_pairs.contains(&(ImageKind::Backdrop, "fanart.jpg")));
    assert!(show_pairs.contains(&(ImageKind::Logo, "clearlogo.png")));
    assert!(!show_pairs.iter().any(|(_, path)| path.contains("season")));

    let season = find_season_images(
        1,
        &show,
        &["poster.jpg".to_string(), "cover.png".to_string()],
    );
    let season_pairs = pairs(&season);
    assert!(season_pairs.contains(&(ImageKind::Poster, "../season01-poster.png")));
    assert!(season_pairs.contains(&(ImageKind::Poster, "../season1-poster.jpg")));
    assert!(season_pairs.contains(&(ImageKind::Poster, "poster.jpg")));
    assert!(season_pairs.contains(&(ImageKind::Poster, "cover.png")));
    // Show-folder generic poster/folder are not season posters.
    assert!(!season_pairs.contains(&(ImageKind::Poster, "../poster.jpg")));
    assert!(!season_pairs.contains(&(ImageKind::Poster, "../folder.jpg")));

    let specials = find_season_images(0, &show, &[]);
    assert_eq!(
        pairs(&specials),
        vec![(ImageKind::Poster, "../season-specials-poster.webp")]
    );
    assert!(find_season_images(2, &show, &[]).is_empty());

    let episodes = find_episode_images("Show.S01E02.mkv", &show);
    assert_eq!(
        pairs(&episodes),
        vec![
            (ImageKind::Still, "Show.S01E02-thumb.jpg"),
            (ImageKind::Still, "Show.S01E02.jpg"),
        ]
    );
    assert!(find_episode_images(
        "Lonely.mkv",
        &[
            "Lonely-poster.jpg".to_string(),
            "season01-poster.jpg".to_string()
        ]
    )
    .is_empty());
}

#[test]
fn pixel_limit_rejects_more_than_one_hundred_million_pixels() {
    let dir = TempDir::new("pixels");
    let store = ImageStore::new(&dir.path);
    let too_many = png_bytes(10_001, 10_000);
    assert_eq!(
        store.store_bytes(&too_many).unwrap_err(),
        ImageError::TooManyPixels
    );
    let ok = png_bytes(10_000, 10_000);
    assert!(store.store_bytes(&ok).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn write_failure_is_not_cached() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("writefail");
    let server = start_server(|_| Response::bytes(200, "image/png", png_bytes(10, 10))).await;
    fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o555)).unwrap();
    let store = ImageStore::new(&dir.path);
    let url = format!("{}/x.png", server.base_url);
    assert!(matches!(
        store.store_from_url(&url).await.unwrap_err(),
        ImageError::Io(_)
    ));
    assert!(matches!(
        store.store_from_url(&url).await.unwrap_err(),
        ImageError::Io(_)
    ));
    fs::set_permissions(&dir.path, fs::Permissions::from_mode(0o755)).unwrap();
    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
}
