//! Subtitle files beside a video on a network source. Which of them are taken
//! is the session's choice; this only lists and reads.

use std::future::Future;
use std::sync::{Arc, Weak};

use velox_protocol::EntryKind;
use velox_session::{BoxFuture, CompanionEntry, CompanionProvider, ReadPace, SessionError};

use crate::error::CoreSourceError;
use crate::playback::resolve_error;
use crate::VeloxCore;

/// Read at a time, so that a read can stand aside between two pieces.
const PIECE_BYTES: u64 = 256 * 1024;

pub(crate) struct SourceCompanions {
    /// Weak: the session keeps this, and must not keep the core open.
    core: Weak<VeloxCore>,
    source_id: u64,
    /// The video's folder, from the source root; empty at the root.
    folder: String,
    filename: String,
    /// The video's last path segment.
    segment: String,
    /// Where a server's files are, by the names they were listed under.
    named: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl SourceCompanions {
    pub(crate) fn new(
        core: &Arc<VeloxCore>,
        source_id: u64,
        folder: String,
        filename: String,
        segment: String,
    ) -> Self {
        Self {
            core: Arc::downgrade(core),
            source_id,
            folder,
            filename,
            segment,
            named: Default::default(),
        }
    }

    /// `relative` to the video's folder, as a path from the source root.
    fn full_path(&self, relative: &str) -> String {
        let named = self.named.lock().unwrap_or_else(|held| held.into_inner());
        match named.get(relative) {
            Some(path) => path.clone(),
            None => join(&self.folder, relative),
        }
    }

    /// Runs on the core's threads, and stops when the caller gives up.
    async fn on_core<T: Send + 'static, F>(
        &self,
        work: impl FnOnce(Arc<VeloxCore>) -> F,
    ) -> Result<T, SessionError>
    where
        F: Future<Output = Result<T, SessionError>> + Send + 'static,
    {
        struct Abort(tokio::task::AbortHandle);
        impl Drop for Abort {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let core = self.core.upgrade().ok_or(SessionError::Closed)?;
        let shutdown = core.shutdown.clone();
        let task = core.handle.spawn(work(Arc::clone(&core)));
        let _abort = Abort(task.abort_handle());
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => Err(SessionError::Closed),
            done = task => done.map_err(|_| SessionError::Cancelled)?,
        }
    }

    async fn read(
        &self,
        path: &str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: Option<ReadPace>,
    ) -> Result<Vec<u8>, SessionError> {
        let source_id = self.source_id;
        let path = self.full_path(path);
        self.on_core(move |core| async move {
            wait(&pace).await;
            let file = core.manager.open_media(source_id, &path).await;
            let file = file.map_err(source_error)?;
            let length = file.content_length();
            if length > max_bytes {
                return Err(SessionError::SubtitleTooLarge { limit: max_bytes });
            }
            let mut bytes = Vec::new();
            while (bytes.len() as u64) < length {
                wait(&pace).await;
                let start = bytes.len() as u64;
                let wanted = PIECE_BYTES.min(length - start) as usize;
                let piece = file.read_at(start, wanted).await?;
                if piece.is_empty() {
                    return Err(SessionError::Io("the file ended early".into()));
                }
                bytes.extend_from_slice(&piece);
                progress(bytes.len() as u64);
            }
            // Nothing is taken from a source removed while it was read.
            let kept = core.manager.source_status(source_id).await;
            if kept.map_err(source_error)?.is_none() {
                return Err(source_error(velox_sources::SourceError::SourceRemoved));
            }
            Ok(bytes)
        })
        .await
    }
}

async fn wait(pace: &Option<ReadPace>) {
    if let Some(pace) = pace {
        pace.wait().await;
    }
}

fn source_error(error: velox_sources::SourceError) -> SessionError {
    resolve_error(CoreSourceError::from(error))
}

fn join(folder: &str, name: &str) -> String {
    match (folder.is_empty(), name.is_empty()) {
        (true, _) => name.to_string(),
        (_, true) => folder.to_string(),
        _ => format!("{folder}/{name}"),
    }
}

impl CompanionProvider for SourceCompanions {
    fn list_names<'a>(
        &'a self,
        dir: &'a str,
    ) -> BoxFuture<'a, Result<Vec<CompanionEntry>, SessionError>> {
        Box::pin(async move {
            let source_id = self.source_id;
            let path = self.full_path(dir);
            let video = join(&self.folder, &self.segment);
            let server = self
                .on_core(move |core| async move {
                    let found = core.manager.companion_entries(source_id, &video).await;
                    found.map_err(source_error)
                })
                .await?;
            if let Some(entries) = server {
                // A server keeps no folders of subtitles beside a video.
                if !dir.is_empty() {
                    return Ok(Vec::new());
                }
                let mut named = self.named.lock().unwrap_or_else(|held| held.into_inner());
                return Ok(entries
                    .into_iter()
                    .map(|entry| {
                        named.insert(entry.name.clone(), entry.path);
                        CompanionEntry {
                            path: entry.name,
                            is_dir: false,
                            size: entry.size,
                        }
                    })
                    .collect());
            }
            // A listing kept from before the video was there is out of date.
            let holding = dir.is_empty().then(|| self.filename.clone());
            let entries = self
                .on_core(move |core| async move {
                    let listed = core
                        .manager
                        .folder_entries(source_id, &path, holding.as_deref())
                        .await;
                    listed.map_err(source_error)
                })
                .await?;
            Ok(entries
                .into_iter()
                .filter(|entry| !entry.hidden.unwrap_or(false) && !entry.name.starts_with('.'))
                .map(|entry| CompanionEntry {
                    path: join(dir, &entry.name),
                    is_dir: entry.kind == EntryKind::Directory,
                    size: entry.size,
                })
                .collect())
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, Arc::new(|_| {}), None))
    }

    fn read_file_with_progress<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, progress, None))
    }

    fn read_file_paced<'a>(
        &'a self,
        path: &'a str,
        max_bytes: u64,
        progress: Arc<dyn Fn(u64) + Send + Sync>,
        pace: ReadPace,
    ) -> BoxFuture<'a, Result<Vec<u8>, SessionError>> {
        Box::pin(self.read(path, max_bytes, progress, Some(pace)))
    }
}

#[cfg(test)]
#[path = "../../velox-mediaserver/tests/common/mod.rs"]
pub(crate) mod fake_server;

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use velox_model::library::SourceKind;
    use velox_session::{match_companion_subtitles, CompanionProvider};
    use velox_sources::{Draft, MemorySecretStore, PathLocalRoots, SourceStatusInfo};

    use super::fake_server::{FakeReply, FakeResponse, TestServer};
    use super::SourceCompanions;
    use crate::events::CoreListener;
    use crate::playback::{prepare, Media};
    use crate::scan::ScanState;
    use crate::{CoreConfig, VeloxCore};

    const SUBTITLE: &str = "1\n00:00:01,000 --> 00:00:02,000\nhello\n";

    struct Quiet;

    impl CoreListener for Quiet {
        fn on_library_changed(&self, _: u64) {}
        fn on_source_changed(&self, _: SourceStatusInfo) {}
        fn on_scan_changed(&self, _: ScanState) {}
    }

    async fn server() -> TestServer {
        TestServer::start(Arc::new(|request| {
            let path = request.path.trim_start_matches("/emby");
            let ok = |value| FakeResponse::json(200, value);
            let movie = json!({"Id": "mv1", "Name": "Film", "Type": "Movie",
                "ProductionYear": 2001, "MediaSources": [{"Id": "v1", "Container": "mkv",
                "Size": 4, "MediaStreams": [{"Type": "Video", "Index": 0},
                {"Type": "Subtitle", "Index": 1, "IsExternal": true, "Codec": "subrip",
                 "Language": "eng"}]}]});
            let user = json!({"Id": "u1", "Name": "viewer"});
            FakeReply::Response(match path {
                "/System/Info/Public" => ok(json!({"ProductName": "Jellyfin Server",
                    "Version": "10.10.0", "Id": "server-1", "ServerName": "Home"})),
                "/Users/AuthenticateByName" => ok(json!({"AccessToken": "token",
                    "ServerId": "server-1", "User": user})),
                "/Users/Me" => ok(user),
                "/Items/mv1" => ok(movie),
                "/Videos/mv1/stream" => {
                    let range = request.header("range").unwrap_or("bytes=0-");
                    let (from, to) = range.trim_start_matches("bytes=").split_once('-').unwrap();
                    let from: usize = from.parse().unwrap();
                    let to: usize = to.parse().unwrap_or(3).min(3);
                    FakeResponse {
                        status: 206,
                        headers: vec![
                            ("Accept-Ranges".into(), "bytes".into()),
                            ("Content-Range".into(), format!("bytes {from}-{to}/4")),
                        ],
                        body: b"abcd"[from..=to].to_vec(),
                    }
                }
                _ if path.contains("/Subtitles/1/") => FakeResponse::text(200, SUBTITLE),
                _ => FakeResponse::empty(404),
            })
        }))
        .await
    }

    #[tokio::test]
    async fn server_subtitles_are_matched_by_name_and_read_by_path() {
        let server = server().await;
        let folder = std::env::temp_dir().join(format!("velox-core-ms-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let config = CoreConfig {
            database_path: folder.join("library.db").to_string_lossy().into_owned(),
            cache_dir: folder.join("cache").to_string_lossy().into_owned(),
            language: "en".into(),
            library_from_names: false,
        };
        let core = VeloxCore::open(
            config,
            MemorySecretStore::new(),
            Arc::new(PathLocalRoots),
            Box::new(Quiet),
        )
        .await
        .unwrap();
        let draft = Draft::new(SourceKind::Jellyfin, server.base_url())
            .with_username("viewer")
            .with_password("pw");
        let connection = core.manager.connect(draft).await.unwrap();
        let id = connection.save("Home", false, &[]).await.unwrap().id;

        let path = "films/mv1.v1.mkv";
        let (media, _) = prepare(&core, id, path, None).await.unwrap();
        let Media::Stream {
            folder: parent,
            filename,
            segment,
            ..
        } = media
        else {
            panic!("a server file is streamed");
        };
        assert_eq!(filename, "Film (2001).mkv");
        assert_eq!(segment, "mv1.v1.mkv");
        assert_eq!(crate::names::file_name(&core, id, path), filename);

        let companions = SourceCompanions::new(&core, id, parent, filename.clone(), segment);
        let entries = companions.list_names("").await.unwrap();
        let found = match_companion_subtitles(&filename, &entries);
        assert_eq!(found.len(), 1);
        let read = companions.read_file(&found[0].path, 4096).await.unwrap();
        assert_eq!(read, SUBTITLE.as_bytes());

        // The core owns a runtime, which must not be dropped inside this one.
        std::mem::forget(core);
        let _ = std::fs::remove_dir_all(folder);
    }
}
