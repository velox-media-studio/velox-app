use std::sync::Mutex;
use std::time::Instant;

use velox_metadata::parse_folder;
use velox_model::library::FolderKind;

static PERF_LOCK: Mutex<()> = Mutex::new(());

#[test]
#[ignore]
fn perf_100k_files_in_20_file_folders() {
    let _guard = PERF_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut owned: Vec<Vec<String>> = Vec::with_capacity(5000);
    for _folder_idx in 0..5000 {
        let mut files = Vec::with_capacity(20);
        for ep in 1..=20 {
            files.push(format!("[NovaSub] 星海航线 - {ep:02} [1080p][FLAC].mkv"));
        }
        owned.push(files);
    }
    let folders: Vec<String> = (0..5000)
        .map(|i| format!("动漫/星海航线/第{}季", (i % 4) + 1))
        .collect();
    let start = Instant::now();
    let mut total = 0usize;
    for (folder, files) in folders.iter().zip(owned.iter()) {
        let refs: Vec<&str> = files.iter().map(|s| s.as_str()).collect();
        let parsed = parse_folder(folder, &refs, FolderKind::Auto);
        assert_eq!(parsed.len(), files.len());
        total += parsed.len();
    }
    let elapsed = start.elapsed();
    eprintln!(
        "naming_perf: {total} files in {} folders (20 files/folder): {} ms",
        folders.len(),
        elapsed.as_millis()
    );
    assert!(
        elapsed.as_millis() <= 2000,
        "100k files took {} ms (>2000 ms)",
        elapsed.as_millis()
    );
}

#[test]
#[ignore]
fn perf_5000_files_in_one_folder() {
    let _guard = PERF_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let files: Vec<String> = (1..=5000)
        .map(|ep| format!("[NovaSub] 长夜行 - {ep:04} [1080p][FLAC].mkv"))
        .collect();
    let refs: Vec<&str> = files.iter().map(|s| s.as_str()).collect();
    let start = Instant::now();
    let parsed = parse_folder("动漫/长夜行/第一季", &refs, FolderKind::Auto);
    let elapsed = start.elapsed();
    assert_eq!(parsed.len(), files.len());
    eprintln!(
        "naming_perf: 5000 files in one folder: {} ms",
        elapsed.as_millis()
    );
    assert!(
        elapsed.as_millis() <= 200,
        "5000 files took {} ms (>200 ms)",
        elapsed.as_millis()
    );
}
