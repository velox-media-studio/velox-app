//! The servers behind the journey tests: a WebDAV server over a real folder,
//! reached through a relay that can stop or freeze it, and the Samba servers
//! started by `crates/velox-smb/tests/samba/setup.sh`.

use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{block_in_place, JoinSet};

use super::super::webdav;

pub const USER: &str = "viewer";

fn percent_decode(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    out
}

fn percent_encode(path: &[u8]) -> String {
    let mut out = String::new();
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn failure(error: &std::io::Error) -> webdav::TestResponse {
    webdav::TestResponse::empty(match error.kind() {
        ErrorKind::NotFound => 404,
        ErrorKind::PermissionDenied => 403,
        _ => 500,
    })
}

fn item(href: &str, meta: &std::fs::Metadata) -> String {
    let kind = if meta.is_dir() {
        "<d:resourcetype><d:collection/></d:resourcetype>".to_string()
    } else {
        format!(
            "<d:resourcetype/><d:getcontentlength>{}</d:getcontentlength>",
            meta.len()
        )
    };
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{kind}</d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn propfind(root: &Path, relative: &[u8], deep: bool) -> webdav::TestResponse {
    let path = root.join(std::ffi::OsString::from_vec(relative.to_vec()));
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(error) => return failure(&error),
    };
    let mut href = format!("/dav/{}", percent_encode(relative));
    if meta.is_dir() && !href.ends_with('/') {
        href.push('/');
    }
    let mut body = item(&href, &meta);
    if meta.is_dir() && deep {
        let children = match std::fs::read_dir(&path) {
            Ok(children) => children,
            Err(error) => return failure(&error),
        };
        for child in children.flatten() {
            let Ok(meta) = child.metadata() else { continue };
            let mut child_href = format!("{href}{}", percent_encode(&child.file_name().into_vec()));
            if meta.is_dir() {
                child_href.push('/');
            }
            body.push_str(&item(&child_href, &meta));
        }
    }
    webdav::TestResponse::Response {
        status: 207,
        headers: vec![("Content-Type".into(), "application/xml".into())],
        body: format!(
            "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\">{body}</d:multistatus>"
        )
        .into_bytes(),
    }
}

fn get(root: &Path, relative: &[u8], range: Option<&str>, head: bool) -> webdav::TestResponse {
    let path = root.join(std::ffi::OsString::from_vec(relative.to_vec()));
    let opened = std::fs::File::open(&path).and_then(|file| {
        let meta = file.metadata()?;
        Ok((file, meta))
    });
    let (mut file, meta) = match opened {
        Ok(opened) => opened,
        Err(error) => return failure(&error),
    };
    if meta.is_dir() {
        return webdav::TestResponse::empty(405);
    }
    let size = meta.len();
    if head {
        return webdav::TestResponse::Raw {
            bytes: format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nAccept-Ranges: bytes\r\n\
                 Connection: close\r\n\r\n"
            )
            .into_bytes(),
        };
    }
    let range = range
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| value.split_once('-'));
    let (from, to) = match range {
        Some((from, to)) => (
            from.parse().unwrap_or(0),
            to.parse::<u64>()
                .map_or(size.saturating_sub(1), |to| to.min(size.saturating_sub(1))),
        ),
        None => (0, size.saturating_sub(1)),
    };
    if range.is_some() && (from >= size || from > to) {
        return webdav::TestResponse::empty(416);
    }
    let mut body = vec![
        0;
        if size == 0 {
            0
        } else {
            (to - from + 1) as usize
        }
    ];
    if let Err(error) = file
        .seek(SeekFrom::Start(from))
        .and_then(|_| file.read_exact(&mut body))
    {
        return failure(&error);
    }
    webdav::TestResponse::Response {
        status: if range.is_some() { 206 } else { 200 },
        headers: if range.is_some() {
            vec![("Content-Range".into(), format!("bytes {from}-{to}/{size}"))]
        } else {
            vec![("Accept-Ranges".into(), "bytes".into())]
        },
        body,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Up,
    /// Connections are accepted and nothing moves, like a stopped process.
    Frozen,
    /// Nothing listens and open connections are dropped.
    Down,
}

/// A WebDAV server over `root`, at `/dav/`, with one account.
pub struct Dav {
    pub address: String,
    pub password: Arc<Mutex<String>>,
    /// Requests that carried a login the server refused.
    pub refused_logins: Arc<AtomicUsize>,
    /// Connections open through the relay.
    pub open: Arc<AtomicUsize>,
    mode: watch::Sender<Mode>,
    down: watch::Receiver<()>,
    relay: tokio::task::JoinHandle<()>,
    _server: webdav::TestServer,
}

impl Dav {
    pub async fn start(root: PathBuf, password: &str) -> Self {
        let password = Arc::new(Mutex::new(password.to_string()));
        let refused_logins = Arc::new(AtomicUsize::new(0));
        let (expected, refused) = (Arc::clone(&password), Arc::clone(&refused_logins));
        let server = webdav::start_plain(Arc::new(move |request: webdav::RawRequest| {
            let login = base64::engine::general_purpose::STANDARD
                .encode(format!("{USER}:{}", expected.lock().unwrap()));
            let sent = request.header("authorization");
            if sent != Some(format!("Basic {login}").as_str()) {
                if sent.is_some() {
                    refused.fetch_add(1, Ordering::SeqCst);
                }
                return webdav::TestResponse::Response {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), "Basic realm=\"t\"".into())],
                    body: Vec::new(),
                };
            }
            let Some(relative) = request.path().strip_prefix("/dav") else {
                return webdav::TestResponse::empty(404);
            };
            let relative = percent_decode(relative.trim_start_matches('/'));
            block_in_place(|| match request.method.as_str() {
                "PROPFIND" => propfind(&root, &relative, request.header("depth") != Some("0")),
                "GET" | "HEAD" => get(
                    &root,
                    &relative,
                    request.header("range"),
                    request.method == "HEAD",
                ),
                _ => webdav::TestResponse::empty(405),
            })
        }))
        .await;

        let upstream = server.addr;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (mode, watching) = watch::channel(Mode::Up);
        let open = Arc::new(AtomicUsize::new(0));
        let (closed, down) = watch::channel(());
        let relay = tokio::spawn(relay(
            listener,
            address,
            upstream,
            watching,
            closed,
            Arc::clone(&open),
        ));
        Self {
            address: format!("http://{address}/dav/"),
            password,
            refused_logins,
            open,
            mode,
            down,
            relay,
            _server: server,
        }
    }

    pub async fn set(&self, mode: Mode) {
        let mut down = self.down.clone();
        down.mark_unchanged();
        self.mode.send_replace(mode);
        if mode == Mode::Down {
            // Until the port and every connection are closed.
            down.changed().await.expect("relay");
        }
        if mode == Mode::Up {
            // Until the port listens again.
            let address = self
                .address
                .trim_start_matches("http://")
                .trim_end_matches("/dav/")
                .to_string();
            super::rig::within("the WebDAV port listening", 30, || {
                std::net::TcpStream::connect(&address).is_ok()
            })
            .await;
        }
    }
}

impl Drop for Dav {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

async fn relay(
    listener: TcpListener,
    address: SocketAddr,
    upstream: SocketAddr,
    mut mode: watch::Receiver<Mode>,
    closed: watch::Sender<()>,
    open: Arc<AtomicUsize>,
) {
    let mut listener = Some(listener);
    let mut connections = JoinSet::new();
    loop {
        if *mode.borrow_and_update() == Mode::Down {
            listener = None;
            connections.shutdown().await;
            open.store(0, Ordering::SeqCst);
            closed.send_replace(());
        } else if listener.is_none() {
            listener = TcpListener::bind(address).await.ok();
        }
        tokio::select! {
            changed = mode.changed() => if changed.is_err() { break },
            accepted = async { listener.as_ref().unwrap().accept().await }, if listener.is_some() => {
                let Ok((client, _)) = accepted else { continue };
                let (mode, open) = (mode.clone(), Arc::clone(&open));
                open.fetch_add(1, Ordering::SeqCst);
                connections.spawn(async move {
                    forward(client, upstream, mode).await;
                    open.fetch_sub(1, Ordering::SeqCst);
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
}

async fn forward(client: TcpStream, upstream: SocketAddr, mode: watch::Receiver<Mode>) {
    let Ok(server) = TcpStream::connect(upstream).await else {
        return;
    };
    let (client_read, client_write) = client.into_split();
    let (server_read, server_write) = server.into_split();
    // Either direction ending ends the connection.
    tokio::select! {
        _ = pump(client_read, server_write, mode.clone()) => {}
        _ = pump(server_read, client_write, mode) => {}
    }
}

async fn pump(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    mut mode: watch::Receiver<Mode>,
) {
    let mut buffer = vec![0; 16 * 1024];
    loop {
        let read = match from.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        if mode.wait_for(|mode| *mode != Mode::Frozen).await.is_err() {
            break;
        }
        if to.write_all(&buffer[..read]).await.is_err() {
            break;
        }
    }
    let _ = to.shutdown().await;
}

/// The Samba servers of `setup.sh`.
#[derive(Clone)]
pub struct Samba {
    pub host: String,
    pub user: String,
    pub password: String,
    pub dir: PathBuf,
    ctl: PathBuf,
}

impl Samba {
    pub fn from_env() -> Option<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        Some(Self {
            host: var("VELOX_SMB_TEST_HOST")?,
            user: var("VELOX_SMB_TEST_USER")?,
            password: var("VELOX_SMB_TEST_PASSWORD")?,
            dir: var("VELOX_SMB_TEST_SAMBA_DIR")?.into(),
            ctl: var("VELOX_SMB_TEST_SAMBA_CTL")?.into(),
        })
    }

    pub fn port(name: &str) -> u16 {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("{name} is not set"))
    }

    pub fn ctl(&self, command: &str, port: u16) -> String {
        let output = Command::new("bash")
            .arg(&self.ctl)
            .args([command, &port.to_string()])
            .env("VELOX_SMB_TEST_SAMBA_DIR", &self.dir)
            .stderr(Stdio::inherit())
            // `start` leaves a server running that must not hold a pipe.
            .stdout(if command == "start" {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .output()
            .expect("run smb_ctl.sh");
        assert!(
            output.status.success(),
            "smb_ctl.sh {command} {port} failed"
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    pub fn count(&self, what: &str, port: u16) -> usize {
        self.ctl(what, port).parse().expect("a count")
    }

    fn config(&self, port: u16) -> PathBuf {
        self.dir.join(format!("samba/smb-{port}.conf"))
    }

    /// Changes a password in one server's own user database.
    pub fn set_password(&self, port: u16, password: &str) {
        let mut child = Command::new("sudo")
            .args(["-n", "smbpasswd", "-c"])
            .arg(self.config(port))
            .args(["-s", &self.user])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("run smbpasswd");
        write!(child.stdin.take().unwrap(), "{password}\n{password}\n").unwrap();
        assert!(child.wait().unwrap().success(), "smbpasswd failed");
    }

    /// Logins the server has refused because of the password.
    pub fn refused_logins(&self, port: u16) -> usize {
        let output = Command::new("sudo")
            .args(["-n", "cat"])
            .arg(self.dir.join(format!("samba/{port}/log/smbd.log")))
            .output()
            .expect("read the Samba log");
        assert!(output.status.success(), "cannot read the Samba log");
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| {
                line.contains("Auth: [")
                    && (line.contains("NT_STATUS_LOGON_FAILURE")
                        || line.contains("NT_STATUS_WRONG_PASSWORD"))
            })
            .count()
    }
}
