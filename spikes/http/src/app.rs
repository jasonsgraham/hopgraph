//! What every server serves, independent of the HTTP stack: the request checks of
//! specs/web-api.md, the routes, and the bodies (an asset, JSON, a streamed binary body standing
//! in for Arrow IPC, and a server-sent event stream standing in for job progress).
//!
//! The streamed bodies are pulled: a server asks for the next piece only after the previous one
//! is written, so a slow reader slows the producer down. Each stream holds a [`StreamGuard`],
//! which records when the server dropped it: the moment the server noticed the client was gone.

use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Request bodies over this are refused with 413 before being read.
pub const BODY_LIMIT: u64 = 1 << 20;
pub const ASSET: &[u8] = b"<!doctype html><html><head><meta charset=utf-8><title>HopGraph</title></head><body><div id=app></div></body></html>\n";
pub const CSP: &str = "default-src 'self'; connect-src 'self'; img-src 'self' data: blob:; style-src 'self'; frame-ancestors 'self' http://localhost:* http://127.0.0.1:*";
pub const ARROW: &str = "application/vnd.apache.arrow.stream";

pub struct App {
    pub token: String,
    pub port: AtomicU16,
    /// Pieces of streamed bodies produced, across all streams.
    pub produced: AtomicU64,
    pub open_streams: AtomicU64,
    /// When each stream was dropped.
    pub closed: Mutex<Vec<Instant>>,
}

impl App {
    /// A new session with a fresh token: 32 bytes from the OS random source, base64url.
    pub fn new_session() -> Self {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).expect("OS random source");
        App {
            token: base64url(&raw),
            port: AtomicU16::new(0),
            produced: AtomicU64::new(0),
            open_streams: AtomicU64::new(0),
            closed: Mutex::new(Vec::new()),
        }
    }
}

fn base64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::new();
    for c in b.chunks(3) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &x)| n | u32::from(x) << (16 - 8 * i));
        for i in 0..=c.len() {
            s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    s
}

/// An error response: status, and the JSON body of specs/web-api.md.
#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub status: u16,
    pub code: &'static str,
}

impl Error {
    pub fn body(&self) -> String {
        serde_json::json!({ "error": { "code": self.code, "message": self.code.replace('_', " ") } })
            .to_string()
    }
}

/// The checks every `/api/` request passes, in order: Host, Origin, then the bearer token in
/// constant time.
pub fn check(
    app: &App,
    host: Option<&str>,
    origin: Option<&str>,
    auth: Option<&str>,
) -> Result<(), Error> {
    let port = app.port.load(Relaxed);
    let allowed = |h: &str| {
        [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ]
        .iter()
        .any(|a| a == h)
    };
    if !host.is_some_and(allowed) {
        return Err(Error {
            status: 403,
            code: "host_not_allowed",
        });
    }
    if let Some(o) = origin
        && !o.strip_prefix("http://").is_some_and(allowed)
    {
        return Err(Error {
            status: 403,
            code: "origin_not_allowed",
        });
    }
    let given = auth.and_then(|a| a.strip_prefix("Bearer ")).unwrap_or("");
    let want = app.token.as_bytes();
    let diff = given.len() ^ want.len()
        | given
            .bytes()
            .zip(want.iter().cycle())
            .fold(0, |d, (a, b)| d | usize::from(a ^ b));
    if diff != 0 {
        return Err(Error {
            status: 401,
            code: "unauthorized",
        });
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    Asset,
    Session,
    /// `chunks` pieces of `size` bytes.
    Stream {
        chunks: u64,
        size: usize,
    },
    /// Events `after + 1..=count` of a job, one every `interval`, with a ping comment after
    /// `ping` of silence.
    Events {
        after: u64,
        count: u64,
        interval: Duration,
        ping: Duration,
    },
    Echo,
    NotFound,
}

impl Route {
    pub fn parse(method: &str, target: &str) -> Route {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let q = |k: &str, d: u64| {
            query
                .split('&')
                .filter_map(|kv| kv.split_once('='))
                .find(|(key, _)| *key == k)
                .and_then(|(_, v)| v.parse().ok())
                .unwrap_or(d)
        };
        match (method, path) {
            ("GET", "/" | "/index.html") => Route::Asset,
            ("GET", "/api/v1/session") => Route::Session,
            ("GET", "/api/v1/stream") => Route::Stream {
                chunks: q("chunks", 16),
                size: q("size", 65_536) as usize,
            },
            ("GET", p) if p.starts_with("/api/v1/jobs/") && p.ends_with("/events") => {
                Route::Events {
                    after: q("after", 0),
                    count: q("count", 5),
                    interval: Duration::from_millis(q("interval_ms", 100)),
                    ping: Duration::from_millis(q("ping_ms", 15_000)),
                }
            }
            ("POST", "/api/v1/echo") => Route::Echo,
            _ => Route::NotFound,
        }
    }

    pub fn is_api(&self) -> bool {
        !matches!(self, Route::Asset | Route::NotFound)
    }
}

pub fn session_json() -> String {
    serde_json::json!({ "api_version": 1, "read_only": true }).to_string()
}

pub fn echo_json(len: usize) -> String {
    serde_json::json!({ "received_bytes": len }).to_string()
}

pub fn wants_gzip(accept_encoding: Option<&str>) -> bool {
    accept_encoding.is_some_and(|a| a.split(',').any(|e| e.trim().starts_with("gzip")))
}

/// Counts an open stream; records the moment it is dropped.
pub struct StreamGuard(Arc<App>);

impl StreamGuard {
    pub fn new(app: &Arc<App>) -> Self {
        app.open_streams.fetch_add(1, Relaxed);
        StreamGuard(app.clone())
    }
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        self.0.closed.lock().unwrap().push(Instant::now());
        self.0.open_streams.fetch_sub(1, Relaxed);
    }
}

/// Deterministic content for piece `i`: what the client checks.
pub fn piece(i: u64, size: usize) -> Vec<u8> {
    let mut x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..size)
        .map(|k| {
            // Compressible like real columns: runs of small values.
            if k % 64 == 0 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
            }
            (x >> (k % 8 * 8)) as u8 & 0x0F
        })
        .collect()
}

/// A streamed body: `chunks` pieces, optionally gzip-compressed with a sync flush per piece.
pub struct Body {
    app: Arc<App>,
    next: u64,
    chunks: u64,
    size: usize,
    gz: Option<GzEncoder<Vec<u8>>>,
    _guard: StreamGuard,
}

impl Body {
    pub fn new(app: &Arc<App>, chunks: u64, size: usize, gzip: bool) -> Self {
        Body {
            app: app.clone(),
            next: 0,
            chunks,
            size,
            gz: gzip.then(|| GzEncoder::new(Vec::new(), Compression::fast())),
            _guard: StreamGuard::new(app),
        }
    }
}

impl Iterator for Body {
    type Item = Vec<u8>;

    fn next(&mut self) -> Option<Vec<u8>> {
        if self.next == self.chunks {
            let gz = self.gz.take()?;
            return Some(gz.finish().expect("in-memory gzip"));
        }
        let p = piece(self.next, self.size);
        self.next += 1;
        self.app.produced.fetch_add(1, Relaxed);
        Some(match &mut self.gz {
            None => p,
            Some(gz) => {
                gz.write_all(&p).expect("in-memory gzip");
                gz.flush().expect("in-memory gzip");
                std::mem::take(gz.get_mut())
            }
        })
    }
}

/// A job's progress events: one per interval, then `end`, with a ping after `ping` of silence.
pub struct Events {
    next: u64,
    count: u64,
    interval: Duration,
    ping: Duration,
    due: Instant,
    last_write: Instant,
    ended: bool,
    _guard: StreamGuard,
}

pub enum Item {
    Event {
        id: Option<u64>,
        name: &'static str,
        data: String,
    },
    Ping,
}

impl Item {
    /// The item in the server-sent events format.
    pub fn sse(&self) -> String {
        match self {
            Item::Event {
                id: Some(id),
                name,
                data,
            } => format!("id: {id}\nevent: {name}\ndata: {data}\n\n"),
            Item::Event {
                id: None,
                name,
                data,
            } => format!("event: {name}\ndata: {data}\n\n"),
            Item::Ping => ": ping\n\n".into(),
        }
    }
}

pub enum Next {
    /// Write this now.
    Write(Item),
    /// Nothing to write before this instant.
    Wait(Instant),
    Done,
}

impl Events {
    pub fn new(app: &Arc<App>, after: u64, count: u64, interval: Duration, ping: Duration) -> Self {
        let now = Instant::now();
        Events {
            next: after + 1,
            count,
            interval,
            ping,
            due: now,
            last_write: now,
            ended: false,
            _guard: StreamGuard::new(app),
        }
    }

    pub fn next(&mut self, now: Instant) -> Next {
        if self.ended {
            return Next::Done;
        }
        if self.next > self.count {
            self.ended = true;
            return Next::Write(Item::Event {
                id: None,
                name: "end",
                data: "{}".into(),
            });
        }
        if now >= self.due {
            let id = self.next;
            self.next += 1;
            self.due = now + self.interval;
            self.last_write = now;
            let state = if id == self.count {
                "succeeded"
            } else {
                "running"
            };
            return Next::Write(Item::Event {
                id: Some(id),
                name: "progress",
                data: format!(
                    "{{\"job\":\"j_1\",\"state\":\"{state}\",\"done\":{id},\"total\":{}}}",
                    self.count
                ),
            });
        }
        let ping_at = self.last_write + self.ping;
        if now >= ping_at {
            self.last_write = now;
            return Next::Write(Item::Ping);
        }
        Next::Wait(self.due.min(ping_at))
    }
}
