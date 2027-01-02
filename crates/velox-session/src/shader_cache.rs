//! Where `libmpv` keeps compiled shaders between launches.
//!
//! The app loads no mpv configuration, so without a folder of its own every
//! launch compiles them again. The folder is named after the playback library
//! and the system it was filled under; any other is removed, so an update of
//! either starts from nothing.
//!
//! `libmpv` uses a file as it finds it, and a damaged one can spoil the
//! picture every time after. So the files are written down with their checksums
//! while playing, and one that no longer matches, or was never written down, is
//! removed before the next player starts.

use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// `libmpv` only trims at 128 MiB, and only when it closes.
const LIMIT: u64 = 50 * 1024 * 1024;

const LOCK: &str = include_str!("../../../mpv.lock");

/// The checksums, beside the files they are of.
const SUMS: &str = "checksums";

fn root(cache_dir: &Path) -> PathBuf {
    cache_dir.join("shaders")
}

/// Makes the folder for this library and system, drops the folders of others
/// and trims it. `None` when it cannot be made: playback goes on without it.
pub(crate) fn prepare(cache_dir: &Path) -> Option<PathBuf> {
    prepare_named(cache_dir, &folder_name(&system_version()), LIMIT)
}

/// Writes down the shaders compiled so far.
pub(crate) fn seal(cache_dir: &Path) {
    seal_folder(&root(cache_dir).join(folder_name(&system_version())));
}

/// Removes every compiled shader. Safe while a player is running.
pub fn clear(cache_dir: &Path) {
    let _ = fs::remove_dir_all(root(cache_dir));
}

fn folder_name(system: &str) -> String {
    let release = LOCK
        .lines()
        .find_map(|line| line.strip_prefix("release="))
        .unwrap_or("unknown");
    format!("{release}_{system}")
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '-',
        })
        .collect()
}

fn prepare_named(cache_dir: &Path, name: &str, limit: u64) -> Option<PathBuf> {
    let root = root(cache_dir);
    let dir = root.join(name);
    if let Err(error) = fs::create_dir_all(&dir) {
        tracing::warn!(%error, "no folder for compiled shaders");
        return None;
    }
    for entry in fs::read_dir(&root).into_iter().flatten().flatten() {
        if entry.file_name() != name {
            let path = entry.path();
            let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        }
    }
    drop_unsealed(&dir);
    trim(&dir, limit);
    Some(dir)
}

fn checksum(path: &Path) -> Option<String> {
    let mut hex = String::new();
    for byte in Sha256::digest(fs::read(path).ok()?) {
        let _ = write!(hex, "{byte:02x}");
    }
    Some(hex)
}

/// Every file in the folder but the list of checksums.
fn shaders(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().is_some_and(|name| name != SUMS))
}

/// The name, size and time of writing of a file, as one line of the list.
fn stamp(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    let written = meta.modified().ok()?.duration_since(SystemTime::UNIX_EPOCH);
    Some(format!(
        "{} {} {}",
        meta.len(),
        written.ok()?.as_nanos(),
        path.file_name()?.to_str()?
    ))
}

/// The list as written: each stamp with the checksum of that file.
fn read_sums(dir: &Path) -> HashMap<String, String> {
    fs::read_to_string(dir.join(SUMS))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(sum, stamp)| (stamp.to_string(), sum.to_string()))
        .collect()
}

/// Lists the files there are now. Only a file that is new, or of another size
/// or time than listed, is read, and with none the list is left alone.
fn seal_folder(dir: &Path) {
    let listed = read_sums(dir);
    let now: Vec<(PathBuf, String)> = shaders(dir)
        .filter_map(|path| stamp(&path).map(|stamp| (path, stamp)))
        .collect();
    if now.len() == listed.len() && now.iter().all(|(_, stamp)| listed.contains_key(stamp)) {
        return;
    }
    let lines: Vec<String> = now
        .into_iter()
        .filter_map(|(path, stamp)| {
            let sum = listed.get(&stamp).cloned().or_else(|| checksum(&path))?;
            Some(format!("{sum} {stamp}"))
        })
        .collect();
    // Replaced in one step, so that the list is never half written.
    let next = dir.with_extension("checksums");
    if fs::write(&next, lines.join("\n")).is_ok() {
        let _ = fs::rename(&next, dir.join(SUMS));
    }
}

fn drop_unsealed(dir: &Path) {
    // By name and contents: the time is only a hint for what to read again.
    let sealed: HashSet<(String, String)> = read_sums(dir)
        .into_iter()
        .filter_map(|(stamp, sum)| Some((stamp.splitn(3, ' ').nth(2)?.to_string(), sum)))
        .collect();
    for path in shaders(dir) {
        let found = path
            .file_name()
            .and_then(|name| name.to_str())
            .zip(checksum(&path))
            .map(|(name, sum)| (name.to_string(), sum));
        if !found.is_some_and(|found| sealed.contains(&found)) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Removes the oldest files until the rest fit in `limit` bytes.
fn trim(dir: &Path, limit: u64) {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let time = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            (meta.is_file() && entry.file_name() != SUMS).then(|| (time, meta.len(), entry.path()))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    let mut total = 0;
    for (_, bytes, path) in files {
        total += bytes;
        if total > limit {
            let _ = fs::remove_file(path);
        }
    }
}

/// The build of the running system, which changes with every update of it.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
fn system_version() -> String {
    let mut buffer = [0u8; 64];
    let mut length = buffer.len();
    // SAFETY: the name is NUL terminated and `length` is the buffer's size.
    let status = unsafe {
        libc::sysctlbyname(
            c"kern.osversion".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return "unknown".into();
    }
    String::from_utf8_lossy(&buffer[..length])
        .trim_end_matches('\0')
        .to_string()
}

#[cfg(target_os = "android")]
fn system_version() -> String {
    // PROP_VALUE_MAX is 92.
    let mut buffer = [0u8; 92];
    // SAFETY: the buffer holds the longest value a property can have.
    let length = unsafe {
        libc::__system_property_get(
            c"ro.build.version.incremental".as_ptr(),
            buffer.as_mut_ptr().cast(),
        )
    };
    let length = usize::try_from(length).unwrap_or(0).min(buffer.len());
    String::from_utf8_lossy(&buffer[..length]).into_owned()
}

#[cfg(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "android"
    ))
))]
fn system_version() -> String {
    // SAFETY: `uname` fills the zeroed struct with NUL terminated strings.
    unsafe {
        let mut names: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut names) != 0 {
            return "unknown".into();
        }
        std::ffi::CStr::from_ptr(names.release.as_ptr())
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(windows)]
fn system_version() -> String {
    #[repr(C)]
    struct Info {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        service_pack: [u16; 128],
    }
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlGetVersion(info: *mut Info) -> i32;
    }
    // SAFETY: a zeroed struct with its size set is what the call expects.
    unsafe {
        let mut info: Info = std::mem::zeroed();
        info.size = std::mem::size_of::<Info>() as u32;
        if RtlGetVersion(&mut info) != 0 {
            return "unknown".into();
        }
        format!("{}.{}.{}", info.major, info.minor, info.build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("velox-shaders-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_folder_is_named_after_the_library_and_the_system() {
        let name = folder_name(&system_version());
        assert!(name.starts_with("v0."), "{name}");
        assert!(!name.ends_with("unknown"), "{name}");
        assert_eq!(folder_name("a b/c"), folder_name("a-b-c"));
    }

    #[test]
    fn other_folders_go_and_clearing_removes_all() {
        let cache = temp("versions");
        let old = prepare_named(&cache, "old", LIMIT).unwrap();
        fs::write(old.join("shader_1"), b"x").unwrap();
        let new = prepare_named(&cache, "new", LIMIT).unwrap();
        assert!(!old.exists() && new.is_dir());
        fs::write(new.join("shader_1"), b"x").unwrap();
        seal_folder(&new);
        prepare_named(&cache, "new", LIMIT).unwrap();
        assert!(new.join("shader_1").exists());
        clear(&cache);
        assert!(!root(&cache).exists());
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn the_oldest_files_go_over_the_limit() {
        let cache = temp("limit");
        let dir = prepare_named(&cache, "v", 250).unwrap();
        for (age, name) in [(30, "oldest"), (20, "middle"), (10, "newest")] {
            let path = dir.join(name);
            fs::write(&path, [0u8; 100]).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            let time = SystemTime::now() - std::time::Duration::from_secs(age);
            file.set_modified(time).unwrap();
        }
        seal_folder(&dir);
        prepare_named(&cache, "v", 250).unwrap();
        assert!(!dir.join("oldest").exists());
        assert!(dir.join("middle").exists() && dir.join("newest").exists());
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn only_files_as_written_down_are_kept() {
        let cache = temp("sums");
        let dir = prepare_named(&cache, "v", LIMIT).unwrap();
        for name in ["kept", "changed", "cut"] {
            fs::write(dir.join(name), b"shader").unwrap();
        }
        seal_folder(&dir);
        fs::write(dir.join("changed"), b"shadex").unwrap();
        fs::write(dir.join("cut"), b"sha").unwrap();
        fs::write(dir.join("later"), b"shader").unwrap();
        prepare_named(&cache, "v", LIMIT).unwrap();
        assert!(dir.join("kept").exists());
        for name in ["changed", "cut", "later"] {
            assert!(!dir.join(name).exists(), "{name}");
        }
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn sealing_reads_and_writes_only_after_a_change() {
        let cache = temp("unchanged");
        let dir = prepare_named(&cache, "v", LIMIT).unwrap();
        let old = SystemTime::now() - std::time::Duration::from_secs(60);
        let set_time = |path: &Path| {
            let file = fs::File::options().write(true).open(path).unwrap();
            file.set_modified(old).unwrap();
        };
        let (shader, list) = (dir.join("shader_1"), dir.join(SUMS));
        fs::write(&shader, b"shader").unwrap();
        set_time(&shader);
        seal_folder(&dir);
        set_time(&list);
        let sealed = fs::read_to_string(&list).unwrap();
        let written = || fs::metadata(&list).unwrap().modified().unwrap();
        let before = written();

        // Same size and time: the other contents go unread.
        fs::write(&shader, b"shadex").unwrap();
        set_time(&shader);
        seal_folder(&dir);
        assert_eq!(written(), before);
        assert_eq!(fs::read_to_string(&list).unwrap(), sealed);

        fs::write(dir.join("shader_2"), b"more").unwrap();
        seal_folder(&dir);
        assert_eq!(fs::read_to_string(&list).unwrap().lines().count(), 2);
        // The file changed behind the list's back is still found at the start.
        prepare_named(&cache, "v", LIMIT).unwrap();
        assert!(!shader.exists() && dir.join("shader_2").exists());
        let _ = fs::remove_dir_all(&cache);
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_done_without() {
        let file = temp("blocked");
        fs::write(&file, b"x").unwrap();
        assert!(prepare_named(&file, "v", LIMIT).is_none());
        let _ = fs::remove_file(&file);
    }
}
