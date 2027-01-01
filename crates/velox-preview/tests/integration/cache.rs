//! Pictures on disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use velox_preview::{PreviewCache, PreviewIdentity};

/// A directory of its own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "velox-preview-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn film(source: &str, path: &str) -> PreviewIdentity {
    PreviewIdentity {
        source: source.into(),
        path: path.into(),
        size: 1_000,
        modified: Some(5),
    }
}

/// The smallest thing that passes for a whole JPEG, padded to `len` bytes.
fn jpeg(len: usize) -> Vec<u8> {
    let mut data = vec![
        0xFF, 0xD8, 0xFF, 0xC0, 0, 11, 8, 0, 36, 0, 64, 1, 1, 0x11, 0,
    ];
    data.resize(len.max(data.len() + 2) - 2, 0);
    data.extend([0xFF, 0xD9]);
    data
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "used")
        .collect();
    names.sort();
    names
}

#[test]
fn pictures_come_back_and_the_tree_does_not_name_the_file() {
    let scratch = Scratch::new();
    let cache = PreviewCache::new(&scratch.0);
    let identity = film("s3", "shows/secret title.mkv");
    let mut writer = cache.film(&identity);
    writer.store(10_000, 12_000, &jpeg(100));
    writer.store(20_000, 20_000, &jpeg(200));
    let dir = writer.dir().to_path_buf();
    assert!(dir.starts_with(scratch.0.join("previews/s3")));
    assert!(!dir.to_string_lossy().contains("secret"));
    assert_eq!(files(&dir), ["10000_12000.jpg", "20000_20000.jpg"]);

    let mut read = cache.film(&identity).load();
    read.sort_by_key(|p| p.time_ms);
    assert_eq!((read[0].time_ms, read[0].until_ms), (10_000, 12_000));
    assert_eq!((read[0].width, read[0].height), (64, 36));
    assert_eq!(read[1].jpeg, jpeg(200));
    assert_eq!(cache.size(), 300);

    for other in [
        PreviewIdentity {
            size: 1_001,
            ..identity.clone()
        },
        PreviewIdentity {
            modified: Some(6),
            ..identity.clone()
        },
        film("s3", "shows/another.mkv"),
    ] {
        assert!(cache.film(&other).load().is_empty());
    }
}

#[test]
fn a_picture_answering_more_replaces_its_file() {
    let scratch = Scratch::new();
    let cache = PreviewCache::new(&scratch.0);
    let mut writer = cache.film(&film("s1", "a"));
    writer.store(1, 2, &jpeg(100));
    writer.store(1, 9, &jpeg(100));
    assert_eq!(files(writer.dir()), ["1_9.jpg"]);
}

#[test]
fn damaged_empty_and_half_written_files_are_dropped() {
    let scratch = Scratch::new();
    let cache = PreviewCache::new(&scratch.0);
    let mut writer = cache.film(&film("s1", "a"));
    writer.store(1, 1, &jpeg(100));
    let dir = writer.dir().to_path_buf();
    fs::write(dir.join("2_2.jpg"), b"").unwrap();
    fs::write(dir.join("3_3.jpg"), b"not a picture").unwrap();
    fs::write(dir.join("4_4.jpg"), &jpeg(100)[..50]).unwrap();
    fs::write(dir.join("5_5.tmp"), jpeg(100)).unwrap();
    fs::write(dir.join("six.jpg"), jpeg(100)).unwrap();
    let read = cache.film(&film("s1", "a")).load();
    assert_eq!(read.len(), 1);
    assert_eq!(files(&dir), ["1_1.jpg"]);
}

#[test]
fn over_the_limit_the_film_used_longest_ago_goes_whole() {
    let scratch = Scratch::new();
    let cache = PreviewCache::with_limit(&scratch.0, 1_000);
    let pause = || std::thread::sleep(Duration::from_millis(20));
    for name in ["a", "b"] {
        let mut writer = cache.film(&film("s1", name));
        writer.store(1, 1, &jpeg(200));
        writer.store(2, 2, &jpeg(200));
        pause();
    }
    // Opening the older film makes it the newer one.
    assert_eq!(cache.film(&film("s1", "a")).load().len(), 2);
    pause();
    cache.film(&film("s2", "c")).store(1, 1, &jpeg(300));
    assert_eq!(cache.film(&film("s1", "a")).load().len(), 2);
    assert_eq!(cache.film(&film("s1", "b")).load().len(), 0);
    assert_eq!(cache.size(), 700);
}

#[test]
fn a_film_over_the_limit_on_its_own_stays_in_memory() {
    let scratch = Scratch::new();
    let cache = PreviewCache::with_limit(&scratch.0, 300);
    let mut writer = cache.film(&film("s1", "a"));
    for i in 0..5 {
        writer.store(i, i, &jpeg(200));
    }
    assert!(cache.size() <= 400, "{}", cache.size());
}

#[test]
fn one_source_or_everything_can_be_removed() {
    let scratch = Scratch::new();
    let cache = PreviewCache::new(&scratch.0);
    cache.film(&film("s1", "a")).store(1, 1, &jpeg(100));
    cache.film(&film("s2", "a")).store(1, 1, &jpeg(150));
    cache.remove_source("s1");
    assert_eq!(cache.size(), 150);
    // A name that is not a plain one stays inside the cache.
    cache.film(&film("../../up", "a")).store(1, 1, &jpeg(100));
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);
    cache.clear();
    assert_eq!(cache.size(), 0);
    assert!(!scratch.0.join("previews").exists());
}

#[test]
fn a_disk_that_refuses_is_left_alone() {
    let scratch = Scratch::new();
    // A file where the cache directory should be: nothing can be created.
    fs::write(scratch.0.join("previews"), b"in the way").unwrap();
    let cache = PreviewCache::new(&scratch.0);
    let mut writer = cache.film(&film("s1", "a"));
    writer.store(1, 1, &jpeg(100));
    fs::remove_file(scratch.0.join("previews")).unwrap();
    writer.store(2, 2, &jpeg(100));
    assert_eq!(cache.size(), 0, "no more writes for this film");
}
