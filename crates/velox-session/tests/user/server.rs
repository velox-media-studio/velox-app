//! A range server on 127.0.0.1 that can be stopped, started, throttled,
//! stalled, and given other bytes or another password.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct Shared {
    body: Mutex<(Arc<Vec<u8>>, u64)>,
    down: AtomicBool,
    stalled: AtomicBool,
    unauthorized: AtomicBool,
    /// Bytes a second; 0 is as fast as possible.
    rate: AtomicU64,
    open: Mutex<Vec<TcpStream>>,
}

pub struct Server {
    shared: Arc<Shared>,
    addr: SocketAddr,
    accept: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn new(body: Vec<u8>) -> Self {
        let shared = Arc::new(Shared::default());
        *shared.body.lock().unwrap() = (Arc::new(body), 1);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut server = Self {
            shared,
            addr,
            accept: None,
        };
        server.listen(listener);
        server
    }

    pub fn url(&self) -> String {
        format!("http://{}/clip.wav", self.addr)
    }

    pub fn throttle(&self, bytes_per_second: u64) {
        self.shared.rate.store(bytes_per_second, Ordering::SeqCst);
    }

    /// Connections stay open and nothing more arrives.
    pub fn stall(&self, stalled: bool) {
        self.shared.stalled.store(stalled, Ordering::SeqCst);
    }

    pub fn refuse_password(&self, refuse: bool) {
        self.shared.unauthorized.store(refuse, Ordering::SeqCst);
    }

    pub fn replace(&self, body: Vec<u8>) {
        let mut current = self.shared.body.lock().unwrap();
        *current = (Arc::new(body), current.1 + 1);
    }

    /// Cuts every connection once; new ones are served.
    pub fn blip(&self) {
        for stream in self.shared.open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub fn stop(&mut self) {
        self.shared.down.store(true, Ordering::SeqCst);
        // Wake the accept loop so it drops the listener.
        let _ = TcpStream::connect(self.addr);
        if let Some(accept) = self.accept.take() {
            let _ = accept.join();
        }
        self.blip();
    }

    pub fn start(&mut self) {
        self.shared.down.store(false, Ordering::SeqCst);
        let listener = TcpListener::bind(self.addr).expect("same port again");
        self.listen(listener);
    }

    fn listen(&mut self, listener: TcpListener) {
        let shared = Arc::clone(&self.shared);
        self.accept = Some(thread::spawn(move || {
            for stream in listener.incoming() {
                if shared.down.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                if let Ok(copy) = stream.try_clone() {
                    shared.open.lock().unwrap().push(copy);
                }
                let shared = Arc::clone(&shared);
                thread::spawn(move || serve(stream, &shared));
            }
        }));
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stalled.store(false, Ordering::SeqCst);
        self.stop();
    }
}

fn serve(mut stream: TcpStream, shared: &Shared) {
    let Ok(copy) = stream.try_clone() else { return };
    let mut reader = BufReader::new(copy);
    loop {
        let mut method = String::new();
        let mut range = None;
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            if line == "\r\n" {
                break;
            }
            if method.is_empty() {
                method = line.split(' ').next().unwrap_or("").to_string();
            }
            let lower = line.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("range: bytes=") {
                let mut ends = value.trim().split('-');
                let from: usize = ends.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let to: Option<usize> = ends.next().and_then(|v| v.parse().ok());
                range = Some((from, to));
            }
        }
        while shared.stalled.load(Ordering::SeqCst) {
            if shared.down.load(Ordering::SeqCst) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if shared.unauthorized.load(Ordering::SeqCst) {
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0\r\n\r\n",
            );
            continue;
        }
        let (body, version) = shared.body.lock().unwrap().clone();
        let total = body.len();
        let (status, from, to) = match range {
            Some((from, _)) if from >= total => {
                let head = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\n\r\n"
                );
                let _ = stream.write_all(head.as_bytes());
                continue;
            }
            Some((from, to)) => (
                "206 Partial Content",
                from,
                to.map_or(total, |to| (to + 1).min(total)),
            ),
            None => ("200 OK", 0, total),
        };
        let mut head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nETag: \"v{version}\"\r\nContent-Type: audio/wav\r\n",
            to - from
        );
        if range.is_some() {
            head += &format!("Content-Range: bytes {from}-{}/{total}\r\n", to - 1);
        }
        head += "\r\n";
        if stream.write_all(head.as_bytes()).is_err() {
            return;
        }
        if method == "HEAD" {
            continue;
        }
        for chunk in body[from..to].chunks(4096) {
            while shared.stalled.load(Ordering::SeqCst) {
                if shared.down.load(Ordering::SeqCst) {
                    return;
                }
                thread::sleep(Duration::from_millis(10));
            }
            let rate = shared.rate.load(Ordering::SeqCst);
            if rate > 0 {
                thread::sleep(Duration::from_secs_f64(chunk.len() as f64 / rate as f64));
            }
            if stream.write_all(chunk).is_err() {
                return;
            }
        }
    }
}
