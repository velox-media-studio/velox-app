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

fn cpu_time() -> std::time::Duration {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        let user = std::time::Duration::new(
            usage.ru_utime.tv_sec as u64,
            (usage.ru_utime.tv_usec as u32) * 1000,
        );
        let sys = std::time::Duration::new(
            usage.ru_stime.tv_sec as u64,
            (usage.ru_stime.tv_usec as u32) * 1000,
        );
        user + sys
    }
}

fn perf_shape_files(shape: &str, n: usize) -> Vec<String> {
    (0..n)
        .map(|i| match shape {
            "mixed_movies" => {
                if i % 2 == 0 {
                    format!("片名{:04} ({}).mkv", i, 2001 + (i % 20))
                } else {
                    format!("片名{:04}.{}.1080p.mkv", i, 2001 + (i % 20))
                }
            }
            "many_shows" => format!("剧名{:03} - {:02}.mkv", i / 25, (i % 25) + 1),
            "random_names" => {
                let mut x = (i as u64)
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let chars = b"abcdefghijklmnopqrstuvwxyz0123456789";
                let mut s = String::new();
                for _ in 0..12 {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                    s.push(chars[((x >> 33) as usize) % chars.len()] as char);
                }
                format!("{s}.mkv")
            }
            _ => unreachable!(),
        })
        .collect()
}

fn measure_perf_shape(folder: &str, shape: &str, n: usize) -> std::time::Duration {
    let files = perf_shape_files(shape, n);
    let refs: Vec<&str> = files.iter().map(|s| s.as_str()).collect();
    let mut best = std::time::Duration::MAX;
    for _ in 0..2 {
        let start = cpu_time();
        let parsed = parse_folder(folder, &refs, FolderKind::Auto);
        let elapsed = cpu_time() - start;
        assert_eq!(parsed.len(), n);
        if elapsed < best {
            best = elapsed;
        }
    }
    best
}

fn check_perf_scaling(folder: &str, shape: &str) {
    let small = measure_perf_shape(folder, shape, 2500);
    let large = measure_perf_shape(folder, shape, 5000);
    let ratio = large.as_secs_f64() / small.as_secs_f64().max(0.001);
    eprintln!(
        "naming_perf: {shape} 2500={:.1}ms 5000={:.1}ms ratio={ratio:.2}",
        small.as_secs_f64() * 1000.0,
        large.as_secs_f64() * 1000.0
    );
    assert!(
        ratio <= 2.6,
        "{shape}: 2500->5000 ratio {ratio:.2} exceeds 2.6"
    );
    if !cfg!(debug_assertions) {
        assert!(
            large.as_secs_f64() * 1000.0 <= 300.0,
            "{shape}: 5000 files took {:.1} ms CPU (>300 ms)",
            large.as_secs_f64() * 1000.0
        );
    }
}

#[test]
fn perf_mixed_movie_names_scale_linearly() {
    let _guard = PERF_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    check_perf_scaling("电影", "mixed_movies");
}

#[test]
fn perf_many_shows_scale_linearly() {
    let _guard = PERF_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    check_perf_scaling("剧集", "many_shows");
}

#[test]
fn perf_random_names_scale_linearly() {
    let _guard = PERF_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    check_perf_scaling("其他", "random_names");
}
