//! One source under test (a local folder, WebDAV or SMB), the test videos and
//! a player backed by a real `libmpv`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::task::block_in_place;

use super::super::mpv::{require_libmpv, RealMpvBridge};
use super::super::real_playback::{Events, Mpv, Silent};
use super::super::*;
use super::servers::{Dav, Mode, Samba, USER};
use crate::library::FfiFolderKind;
use crate::{
    default_player_config, FfiPlaybackStatus, FfiPlayerPlatform, FfiPlayerSession, FfiPlayerState,
    FfiStartAt,
};

const DAV_PASSWORD: &str = "first";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Local,
    Webdav,
    Smb,
}

/// Whether a missing tool fails the test instead of skipping it.
pub fn required() -> bool {
    std::env::var_os("VELOX_PLAYBACK_REQUIRED").is_some_and(|value| !value.is_empty())
}

/// Waits on a condition for at most `seconds`.
pub async fn within(what: &str, seconds: u64, mut condition: impl FnMut() -> bool) {
    for _ in 0..seconds * 100 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened within {seconds} s: {what}");
}

/// A test video made with FFmpeg.
pub struct Clip {
    name: &'static str,
    seconds: u64,
    size: &'static str,
    filter: &'static str,
    bit_rate: &'static str,
    made: OnceLock<PathBuf>,
}

impl Clip {
    const fn new(
        name: &'static str,
        seconds: u64,
        size: &'static str,
        filter: &'static str,
        bit_rate: &'static str,
    ) -> Self {
        Self {
            name,
            seconds,
            size,
            filter,
            bit_rate,
            made: OnceLock::new(),
        }
    }

    pub const fn seconds(&self) -> u64 {
        self.seconds
    }

    pub const fn duration_ms(&self) -> u64 {
        self.seconds * 1000
    }

    /// Made once per process.
    fn file(&self) -> &Path {
        self.made.get_or_init(|| {
            let path = std::env::temp_dir().join(format!(
                "velox-journey-{}-{}.mkv",
                std::process::id(),
                self.name
            ));
            let source = format!("testsrc2={}", self.size);
            let status = Command::new("ffmpeg")
                .args(["-nostdin", "-loglevel", "error", "-y"])
                .args(["-f", "lavfi", "-i", &source])
                .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=8000"])
                .args(["-vf", self.filter, "-t", &self.seconds.to_string()])
                .args(["-c:v", "mpeg4", "-b:v", self.bit_rate, "-g", "20"])
                .args(["-c:a", "aac", "-b:a", "32k"])
                .arg(&path)
                .status()
                .expect("run ffmpeg");
            assert!(status.success(), "ffmpeg failed");
            path
        })
    }
}

/// One minute.
pub static SHORT: Clip = Clip::new("short", 60, "size=320x180:rate=10", "null", "500k");
/// Ten minutes, for seeking around in.
pub static LONG: Clip = Clip::new(
    "long",
    600,
    "size=320x180:rate=10",
    "noise=alls=40:allf=t",
    "2M",
);
/// Two minutes at about 2 MB a second, so that the caches between the server
/// and the screen only hold some ten seconds of it.
pub static FAT: Clip = Clip::new(
    "fat",
    120,
    "size=640x360:rate=25",
    "noise=alls=60:allf=t",
    "16M",
);

pub struct Rig {
    pub kind: Kind,
    pub app: App,
    /// The folder of the source that holds the test files, on disk.
    pub disk: PathBuf,
    /// The same folder as the source knows it.
    pub folder: String,
    pub library: PathBuf,
    pub dav: Option<Dav>,
    pub samba: Option<Samba>,
    pub port: u16,
}

impl Rig {
    /// `None` when the tools are not there and are not required.
    pub async fn new(kind: Kind) -> Option<Self> {
        Self::on_port(kind, "VELOX_SMB_TEST_PORT").await
    }

    /// Like `new`, with a Samba server that may be stopped or reconfigured.
    pub async fn breakable(kind: Kind) -> Option<Self> {
        Self::on_port(kind, "VELOX_SMB_TEST_CONTROL_PORT").await
    }

    /// `port` names the variable holding the port of the Samba server to use.
    pub async fn on_port(kind: Kind, port: &str) -> Option<Self> {
        let Some(library) = require_libmpv() else {
            assert!(!required(), "VELOX_LIBMPV is not set");
            return None;
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "journey-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );
        let app = App::new();
        let samba = if kind == Kind::Smb {
            let Some(samba) = Samba::from_env() else {
                assert!(!required(), "the Samba test variables are not set");
                eprintln!("skipping the SMB journey: no Samba server");
                return None;
            };
            Some(samba)
        } else {
            None
        };
        let port = if kind == Kind::Smb {
            Samba::port(port)
        } else {
            0
        };
        let (disk, folder) = match &samba {
            Some(samba) => (
                samba.dir.join("data/media").join(&name),
                format!("media/{name}"),
            ),
            None => (app.dir.join("files/Films"), "Films".to_string()),
        };
        std::fs::create_dir_all(&disk).unwrap();
        let dav = if kind == Kind::Webdav {
            Some(Dav::start(app.dir.join("files"), DAV_PASSWORD).await)
        } else {
            None
        };
        if kind == Kind::Local {
            app.roots
                .folders
                .lock()
                .unwrap()
                .insert("journey-root".into(), app.dir.join("files"));
        }
        Some(Self {
            kind,
            app,
            disk,
            folder,
            library,
            dav,
            samba,
            port,
        })
    }

    /// Puts a test video in the folder and returns its path in the source.
    pub fn add_clip(&self, clip: &Clip, name: &str) -> String {
        block_in_place(|| std::fs::copy(clip.file(), self.disk.join(name))).unwrap();
        self.path(name)
    }

    pub fn path(&self, name: &str) -> String {
        format!("{}/{name}", self.folder)
    }

    fn draft(&self) -> FfiSourceDraft {
        match self.kind {
            Kind::Local => draft(FfiSourceKind::Local, "journey-root"),
            Kind::Webdav => FfiSourceDraft {
                username: Some(USER.into()),
                password: Some(DAV_PASSWORD.into()),
                ..draft(FfiSourceKind::Webdav, &self.dav.as_ref().unwrap().address)
            },
            Kind::Smb => {
                let samba = self.samba.as_ref().unwrap();
                FfiSourceDraft {
                    username: Some(samba.user.clone()),
                    password: Some(samba.password.clone()),
                    ..draft(
                        FfiSourceKind::Smb,
                        &format!("smb://{}:{}/", samba.host, self.port),
                    )
                }
            }
        }
    }

    /// Connects, walks down to the folder, saves it and waits for its scan.
    pub async fn add(&self, core: &FfiCore) -> u64 {
        let connection = core
            .sources()
            .start_connect(self.draft())
            .result()
            .await
            .expect("connect");
        let mut at = String::new();
        for segment in self.folder.split('/') {
            let listing =
                last_snapshot(&connection.open_folder(at.clone(), by_name(), false)).await;
            let entry = listing
                .entries
                .iter()
                .find(|entry| entry.name == segment)
                .unwrap_or_else(|| panic!("{segment} is not listed in {:?}", names(&listing)));
            at = entry.path.clone();
        }
        assert_eq!(at, self.folder);
        let scans = self.app.events.finished_scans();
        let source = connection
            .save(
                "Journey".into(),
                false,
                vec![FfiFolderSelection {
                    path: at,
                    kind: FfiFolderKind::Movie,
                }],
            )
            .await
            .expect("save the source");
        within("the first scan", 120, || {
            self.app.events.finished_scans() > scans
        })
        .await;
        source.id
    }

    /// Stops the server: nothing listens and open connections die.
    pub async fn stop_server(&self) {
        match &self.dav {
            Some(dav) => dav.set(Mode::Down).await,
            None => {
                self.samba.as_ref().unwrap().ctl("stop", self.port);
            }
        }
    }

    pub async fn start_server(&self) {
        match &self.dav {
            Some(dav) => dav.set(Mode::Up).await,
            None => {
                self.samba.as_ref().unwrap().ctl("start", self.port);
            }
        }
    }

    pub async fn freeze_server(&self) {
        match &self.dav {
            Some(dav) => dav.set(Mode::Frozen).await,
            None => {
                self.samba.as_ref().unwrap().ctl("freeze", self.port);
            }
        }
    }

    pub async fn thaw_server(&self) {
        match &self.dav {
            Some(dav) => dav.set(Mode::Up).await,
            None => {
                self.samba.as_ref().unwrap().ctl("thaw", self.port);
            }
        }
    }

    /// Files or connections the source still holds open.
    pub fn held(&self) -> usize {
        match self.kind {
            Kind::Local => {
                // The system reports resolved paths.
                let disk = self.disk.canonicalize().unwrap_or(self.disk.clone());
                let files = open_files().into_iter();
                files.filter(|file| file.starts_with(&disk)).count()
            }
            Kind::Webdav => self.dav.as_ref().unwrap().open.load(Ordering::SeqCst),
            Kind::Smb => self.samba.as_ref().unwrap().count("handles", self.port),
        }
    }
}

/// What every open descriptor of this process points at.
#[cfg(not(target_os = "macos"))]
pub fn open_files() -> Vec<PathBuf> {
    std::fs::read_dir("/proc/self/fd")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .collect()
}

/// macOS has no `/proc`, so each descriptor is asked for its path.
#[cfg(target_os = "macos")]
pub fn open_files() -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    (0..4096)
        .filter_map(|fd| {
            let mut path = vec![0u8; libc::PATH_MAX as usize];
            // SAFETY: the buffer holds `PATH_MAX` bytes, as F_GETPATH needs.
            if unsafe { libc::fcntl(fd, libc::F_GETPATH, path.as_mut_ptr()) } == -1 {
                return None;
            }
            path.truncate(path.iter().position(|byte| *byte == 0)?);
            Some(PathBuf::from(std::ffi::OsString::from_vec(path)))
        })
        .collect()
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(samba) = &self.samba {
            // A failed test must not leave the server stopped for the next.
            samba.ctl("thaw", self.port);
            if std::net::TcpStream::connect((samba.host.as_str(), self.port)).is_err() {
                samba.ctl("start", self.port);
            }
            let _ = std::fs::remove_dir_all(&self.disk);
        }
    }
}

/// A core's player session driving a real `libmpv`.
pub struct Deck {
    pub core: Arc<FfiCore>,
    pub session: Arc<FfiPlayerSession>,
    mpv: Arc<RealMpvBridge>,
    pump: Option<JoinHandle<()>>,
}

impl Deck {
    pub fn new(app: &App, library: &Path, core: &Arc<FfiCore>) -> Self {
        Self::with_languages(app, library, core, Vec::new())
    }

    /// Like `new`, for a viewer who reads `language`.
    pub fn preferring(app: &App, library: &Path, core: &Arc<FfiCore>, language: &str) -> Self {
        Self::with_languages(app, library, core, vec![language.into()])
    }

    fn with_languages(
        app: &App,
        library: &Path,
        core: &Arc<FfiCore>,
        languages: Vec<String>,
    ) -> Self {
        let mpv = Arc::new(RealMpvBridge::new(library).expect("load libmpv"));
        let mut config = default_player_config(FfiPlayerPlatform::Linux);
        // Small, so that playing needs the source all the way through.
        config.cache_secs = 5;
        config.demuxer_max_bytes_mb = 4;
        config.subtitle.preferred_languages = languages;
        let session = block_in_place(|| {
            FfiPlayerSession::with_library(
                config,
                Box::new(Mpv(Arc::clone(&mpv))),
                Box::new(Silent),
                app.dir.join("subtitles").to_string_lossy().into(),
                core.library(),
            )
        })
        .expect("session");
        let pump = mpv.spawn_pump(Arc::new(Events(Arc::clone(&session))));
        Self {
            core: Arc::clone(core),
            session,
            mpv,
            pump: Some(pump),
        }
    }

    pub async fn play(
        &self,
        source_id: u64,
        path: &str,
        start_at: FfiStartAt,
    ) -> Result<u64, FfiSourceError> {
        tokio::time::timeout(
            Duration::from_secs(90),
            self.session.open_source_file(
                Arc::clone(&self.core),
                source_id,
                path.into(),
                None,
                None,
                start_at,
                false,
            ),
        )
        .await
        .expect("opening a file never answered")
    }

    pub fn state(&self) -> FfiPlayerState {
        self.session.state()
    }

    pub async fn wait(
        &self,
        what: &str,
        seconds: u64,
        mut condition: impl FnMut(&FfiPlayerState) -> bool,
    ) -> FfiPlayerState {
        for _ in 0..seconds * 100 {
            let state = self.state();
            if condition(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let state = self.state();
        panic!(
            "never happened within {seconds} s: {what}; status {:?}, position {}, seeking {}, \
             connection {:?}, error {:?}",
            state.status, state.position_ms, state.seeking, state.connection, state.error
        );
    }

    /// Waits until the file is playing at or after `position_ms`, and then for
    /// the position to move on.
    pub async fn playing(&self, position_ms: u64) -> FfiPlayerState {
        let first = self
            .wait("playing", 60, |state| {
                state.status == FfiPlaybackStatus::Playing
                    && !state.seeking
                    && state.position_ms >= position_ms
            })
            .await;
        let moved = self
            .wait("the position moving", 60, |state| {
                state.position_ms >= first.position_ms + 500
            })
            .await;
        assert_eq!(moved.error, None);
        moved
    }

    pub fn close(mut self) {
        self.release();
    }

    fn release(&mut self) {
        let Some(pump) = self.pump.take() else {
            return;
        };
        block_in_place(|| {
            let _ = self.session.shutdown();
            self.mpv.quit();
            let _ = pump.join();
        });
    }
}

impl Drop for Deck {
    fn drop(&mut self) {
        self.release();
    }
}

pub fn assert_playable(state: &FfiPlayerState) {
    assert!(
        !matches!(
            state.status,
            FfiPlaybackStatus::Error | FfiPlaybackStatus::Ended
        ),
        "status {:?}, error {:?}",
        state.status,
        state.error
    );
    assert_eq!(state.error, None);
}
