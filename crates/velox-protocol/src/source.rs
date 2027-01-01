use bytes::Bytes;
use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::spawn_blocking;

pub use crate::error::ProtocolError;
use crate::link::LinkState;

/// Boxed future returned by [`MediaSource::read_at`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Unified random-access media source behind the in-process HTTP Range proxy.
/// Implement this for Local, SMB, WebDAV, NFS, and FTP without compiling complex
/// protocol stacks into FFmpeg/libmpv.
pub trait MediaSource: Send + Sync {
    /// Total size of the media in bytes.
    fn content_length(&self) -> u64;
    /// MIME type reported to the player.
    fn content_type(&self) -> &str;
    /// Reads up to `len` bytes starting at `offset`. May return fewer bytes than
    /// requested when the end of the file is reached or when a transfer is
    /// interrupted; callers resume from the returned extent.
    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>>;

    // No defaults below: a source that wraps another has to pass these on.

    /// The most reads worth having outstanding at once.
    fn max_parallel_reads(&self) -> usize;

    /// Whether the source has gone quiet and a new attempt to reach it failed.
    /// Reads may still be waiting; a slow source is not unreachable.
    fn is_unreachable(&self) -> bool;

    /// The device's network changed, so existing connections are suspect.
    fn network_changed(&self);

    /// How often the source had to reconnect, and how long that took in all.
    fn reconnects(&self) -> (u64, Duration);

    /// How long a source that ends silent reads itself may go without data.
    /// A reader waits at least this long before giving up on it. `None` leaves
    /// that to the reader.
    fn silence_limit(&self) -> Option<Duration>;

    /// For a source that can read over several connections at once: where it
    /// hears how badly data is wanted and says how its connections are doing.
    fn parallel_link(&self) -> Option<Arc<LinkState>>;
}

/// Local filesystem media source that keeps a single file handle open and
/// performs positional reads on Tokio's blocking thread pool.
pub struct LocalFileSource {
    file: Arc<std::fs::File>,
    size: u64,
    mime: String,
}

impl LocalFileSource {
    /// Opens `path` once and keeps the handle for all subsequent reads.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, ProtocolError> {
        let path = path.as_ref().to_path_buf();
        let open_path = path.clone();
        let (file, size) =
            spawn_blocking(move || -> Result<(std::fs::File, u64), ProtocolError> {
                let meta = std::fs::metadata(&open_path).map_err(ProtocolError::Io)?;
                if !meta.is_file() {
                    return Err(ProtocolError::Unsupported(
                        "local path is not a regular file".to_string(),
                    ));
                }
                let file = std::fs::File::open(&open_path).map_err(ProtocolError::Io)?;
                let size = file.metadata().map_err(ProtocolError::Io)?.len();
                Ok((file, size))
            })
            .await
            .map_err(join_error_to_protocol)??;
        let mime = guess_mime(&path).to_string();
        Ok(Self {
            file: Arc::new(file),
            size,
            mime,
        })
    }
}

impl LocalFileSource {
    /// Reads an already open file. Positional reads leave its offset alone.
    pub fn from_file(file: std::fs::File) -> Result<Self, ProtocolError> {
        let meta = file.metadata().map_err(ProtocolError::Io)?;
        if !meta.is_file() {
            return Err(ProtocolError::Unsupported("not a regular file".to_string()));
        }
        Ok(Self {
            file: Arc::new(file),
            size: meta.len(),
            mime: guess_mime(Path::new("")).to_string(),
        })
    }
}

impl MediaSource for LocalFileSource {
    fn max_parallel_reads(&self) -> usize {
        8
    }

    fn is_unreachable(&self) -> bool {
        false
    }

    fn network_changed(&self) {}

    fn reconnects(&self) -> (u64, std::time::Duration) {
        (0, std::time::Duration::ZERO)
    }

    fn silence_limit(&self) -> Option<std::time::Duration> {
        None
    }

    fn parallel_link(&self) -> Option<Arc<LinkState>> {
        None
    }

    fn content_length(&self) -> u64 {
        self.size
    }

    fn content_type(&self) -> &str {
        &self.mime
    }

    fn read_at(&self, offset: u64, len: usize) -> BoxFuture<'_, Result<Bytes, ProtocolError>> {
        let file = Arc::clone(&self.file);
        let size = self.size;
        Box::pin(async move {
            if offset >= size || len == 0 {
                return Ok(Bytes::new());
            }
            let to_read = (len as u64).min(size - offset) as usize;
            let data = spawn_blocking(move || -> io::Result<Vec<u8>> {
                let mut buf = vec![0u8; to_read];
                let filled = read_exact_at(&file, &mut buf, offset)?;
                buf.truncate(filled);
                Ok(buf)
            })
            .await
            .map_err(join_error_to_protocol)??;
            Ok(Bytes::from(data))
        })
    }
}

fn join_error_to_protocol(err: tokio::task::JoinError) -> ProtocolError {
    ProtocolError::Io(io::Error::other(format!(
        "blocking file read task failed: {err}"
    )))
}

#[cfg(unix)]
fn read_exact_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::unix::fs::FileExt;
    let mut filled = 0usize;
    while filled < buf.len() {
        let pos = offset
            .checked_add(filled as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "read offset overflow"))?;
        match file.read_at(&mut buf[filled..], pos) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

#[cfg(windows)]
fn read_exact_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::os::windows::fs::FileExt;
    let mut filled = 0usize;
    while filled < buf.len() {
        let pos = offset
            .checked_add(filled as u64)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "read offset overflow"))?;
        match file.seek_read(&mut buf[filled..], pos) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

#[cfg(not(any(unix, windows)))]
fn read_exact_at(file: &std::fs::File, buf: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut handle = file.try_clone()?;
    handle.seek(SeekFrom::Start(offset))?;
    let mut filled = 0usize;
    while filled < buf.len() {
        match handle.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}

/// Guesses a media MIME type from a path extension.
pub fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mkv") => "video/x-matroska",
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("ts") | Some("m2ts") => "video/mp2t",
        Some("webm") => "video/webm",
        Some("avi") => "video/x-msvideo",
        Some("flac") => "audio/flac",
        Some("mp3") => "audio/mpeg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("srt") => "application/x-subrip",
        Some("vtt") => "text/vtt",
        Some("ass") | Some("ssa") => "text/x-ssa",
        _ => "application/octet-stream",
    }
}
