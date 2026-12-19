//! M0-24 spike: the explorer's HTTP server on four stacks. See README.md.
//!
//!     http-spike serve --server std|tiny_http|hyper|axum
//!     http-spike bench --server S [--connections 200]
//!     http-spike remote URL        # with --features object-store: one GET through object_store
//!
//! `bench` prints one JSON object. A build without server features is the size baseline; it
//! still links the app, client, and benchmark code, so a server's size is net of them.

use http_spike::app::{App, piece};
use http_spike::client::Conn;
use serde_json::{Value, json};
use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

fn auth(app: &App) -> String {
    format!("Bearer {}", app.token)
}

fn get(app: &App, target: &str) -> io::Result<Conn> {
    let mut c = Conn::open(app.port.load(Relaxed))?;
    c.send("GET", target, &[("authorization", &auth(app))], b"")?;
    Ok(c)
}

/// Waits until no stream is open; the time from `since` to the last close.
fn closed_after(app: &App, since: Instant, timeout: Duration) -> Option<f64> {
    let t = Instant::now();
    while app.open_streams.load(Relaxed) > 0 {
        if t.elapsed() > timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let last = *app.closed.lock().unwrap().last()?;
    Some(last.saturating_duration_since(since).as_secs_f64() * 1e3)
}

fn throughput(app: &App) -> Result<Value> {
    const CHUNKS: u64 = 16_384;
    const SIZE: usize = 65_536;
    let mut runs = Vec::new();
    for _ in 0..3 {
        let t = Instant::now();
        let mut c = get(app, &format!("/api/v1/stream?chunks={CHUNKS}&size={SIZE}"))?;
        c.head()?;
        let n = c.drain()?;
        assert_eq!(n, CHUNKS * SIZE as u64);
        runs.push(n as f64 / t.elapsed().as_secs_f64() / 1e6);
    }
    runs.sort_by(f64::total_cmp);
    Ok(json!({ "bytes": CHUNKS * SIZE as u64, "mb_per_s_median": runs[1] }))
}

/// Ten events 100 ms apart: how late each arrives against its schedule.
fn incremental(app: &App) -> Result<Value> {
    let mut c = get(app, "/api/v1/jobs/j_1/events?count=10&interval_ms=100")?;
    let h = c.head()?;
    let t0 = Instant::now();
    let mut arrivals = Vec::new();
    while let Some(chunk) = c.chunk()? {
        let s = String::from_utf8_lossy(&chunk);
        for _ in s.matches("event: progress") {
            arrivals.push(t0.elapsed().as_secs_f64() * 1e3);
        }
    }
    let late = arrivals
        .iter()
        .enumerate()
        .map(|(i, &t)| t - 100.0 * i as f64)
        .fold(0.0, f64::max);
    Ok(json!({
        "content_type": h.get("content-type"),
        "events": arrivals.len(),
        "arrival_ms": arrivals,
        "max_late_ms": late,
    }))
}

/// The client reads the first piece of an event stream or body and closes: how long until the
/// server drops the stream.
fn disconnect(app: &App, target: &str, timeout: Duration) -> Result<Value> {
    app.closed.lock().unwrap().clear();
    let mut c = get(app, target)?;
    c.head()?;
    c.chunk()?;
    let t = Instant::now();
    drop(c);
    Ok(match closed_after(app, t, timeout) {
        Some(ms) => json!({ "detected_ms": ms }),
        None => json!({ "detected_ms": null, "still_open_after_s": timeout.as_secs() }),
    })
}

/// The client stops reading a large body for two seconds: how much the server produced ahead.
fn backpressure(app: &App) -> Result<Value> {
    let mut c = get(app, "/api/v1/stream?chunks=100000&size=65536")?;
    c.head()?;
    c.chunk()?;
    let before = app.produced.load(Relaxed);
    std::thread::sleep(Duration::from_secs(2));
    let ahead = app.produced.load(Relaxed) - before;
    drop(c);
    closed_after(app, Instant::now(), Duration::from_secs(30));
    Ok(json!({ "pieces_ahead": ahead, "bytes_ahead": ahead * 65_536 }))
}

fn process_stats() -> Value {
    let pid = std::process::id().to_string();
    let ps = |args: &[&str]| {
        std::process::Command::new("ps")
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    let rss_kib: u64 = ps(&["-o", "rss=", "-p", &pid]).trim().parse().unwrap_or(0);
    let threads = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/self/status")
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("Threads:"))
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(0)
    } else {
        ps(&["-M", "-p", &pid]).lines().count().saturating_sub(1) as u64
    };
    json!({ "rss_kib": rss_kib, "threads": threads })
}

/// `n` event streams open at once, each past its first event.
fn concurrency(app: &App, n: usize) -> Result<Value> {
    let idle = process_stats();
    let t = Instant::now();
    let mut conns = Vec::with_capacity(n);
    for _ in 0..n {
        let mut c = get(app, "/api/v1/jobs/j_1/events?count=1000&interval_ms=200")?;
        c.head()?;
        c.chunk()?;
        conns.push(c);
    }
    let open_ms = t.elapsed().as_secs_f64() * 1e3;
    std::thread::sleep(Duration::from_secs(1));
    let loaded = process_stats();
    // Every stream still delivers.
    let t = Instant::now();
    for c in &mut conns {
        c.chunk()?;
    }
    let all_next_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    drop(conns);
    let closed_ms = closed_after(app, t, Duration::from_secs(60));
    Ok(json!({
        "connections": n, "open_all_ms": open_ms, "next_event_all_ms": all_next_ms,
        "idle": idle, "loaded": loaded, "all_closed_ms": closed_ms,
    }))
}

/// Small JSON requests: on one keep-alive connection, and a new connection each.
fn requests(app: &App) -> Result<Value> {
    const N: u32 = 2_000;
    let a = auth(app);
    let mut c = Conn::open(app.port.load(Relaxed))?;
    let t = Instant::now();
    for _ in 0..N {
        c.send("GET", "/api/v1/session", &[("authorization", &a)], b"")?;
        let h = c.head()?;
        c.body(&h)?;
    }
    let keep_alive = t.elapsed().as_secs_f64() * 1e6 / f64::from(N);
    let t = Instant::now();
    for _ in 0..N {
        let mut c = get(app, "/api/v1/session")?;
        let h = c.head()?;
        c.body(&h)?;
    }
    let fresh = t.elapsed().as_secs_f64() * 1e6 / f64::from(N);
    Ok(json!({ "keep_alive_us": keep_alive, "new_connection_us": fresh }))
}

/// A POST that declares 100 MiB and sends 64 KiB of it: does the 413 come back without the rest?
fn body_limit(app: &App) -> Result<Value> {
    let mut c = Conn::open(app.port.load(Relaxed))?;
    let port = app.port.load(Relaxed);
    let head = format!(
        "POST /api/v1/echo HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nauthorization: {}\r\ncontent-length: {}\r\n\r\n",
        auth(app),
        100 << 20
    );
    use std::io::Write;
    c.s.write_all(head.as_bytes())?;
    c.s.write_all(&vec![b'x'; 65_536])?;
    c.s.set_read_timeout(Some(Duration::from_secs(10)))?;
    let t = Instant::now();
    Ok(match c.head() {
        Ok(h) => json!({ "status": h.status, "ms": t.elapsed().as_secs_f64() * 1e3 }),
        Err(e) => json!({ "status": null, "error": e.to_string() }),
    })
}

fn bench(name: &str, connections: usize) -> Result<Value> {
    let (_, start) = http_spike::servers()
        .into_iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("--server {name}: not in this build"))?;
    let app: Arc<App> = http_spike::launch(start);
    let active = "/api/v1/jobs/j_1/events?count=100000&interval_ms=500";
    let idle = "/api/v1/jobs/j_1/events?count=100000&interval_ms=600000&ping_ms=15000";
    let mut out = json!({ "server": name, "os": std::env::consts::OS });
    let mut step = |k: &str, f: &mut dyn FnMut() -> Result<Value>| -> Result<()> {
        eprintln!("{name}: {k}");
        out[k] = f()?;
        Ok(())
    };
    // First, so the process memory it reports isn't inflated by the other runs.
    step("concurrency", &mut || concurrency(&app, connections))?;
    step("requests", &mut || requests(&app))?;
    step("throughput", &mut || throughput(&app))?;
    step("incremental", &mut || incremental(&app))?;
    step("disconnect_events_500ms", &mut || {
        disconnect(&app, active, Duration::from_secs(30))
    })?;
    step("disconnect_events_idle_ping_15s", &mut || {
        disconnect(&app, idle, Duration::from_secs(40))
    })?;
    step("disconnect_body", &mut || {
        disconnect(
            &app,
            "/api/v1/stream?chunks=1000000&size=65536",
            Duration::from_secs(30),
        )
    })?;
    step("backpressure", &mut || backpressure(&app))?;
    step("body_limit", &mut || body_limit(&app))?;
    Ok(out)
}

#[cfg(feature = "object-store")]
fn remote(url: &str) -> Result<()> {
    use object_store::ObjectStoreExt;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (store, path) = object_store::parse_url(&url.parse()?)?;
    let n = rt.block_on(async {
        store.get(&path).await?.bytes().await.map(|b| b.len()) as object_store::Result<usize>
    })?;
    println!("{n} bytes");
    Ok(())
}

#[cfg(not(feature = "object-store"))]
fn remote(_: &str) -> Result<()> {
    Err("built without --features object-store".into())
}

fn arg<'a>(args: &'a [String], k: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == k)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("serve") => (|| -> Result<()> {
            let name = arg(&args, "--server").ok_or("--server is required")?;
            let (_, start) = http_spike::servers()
                .into_iter()
                .find(|(n, _)| *n == name)
                .ok_or_else(|| format!("--server {name}: not in this build"))?;
            let app = http_spike::launch(start);
            println!(
                "http://127.0.0.1:{}/#token={}",
                app.port.load(Relaxed),
                app.token
            );
            loop {
                std::thread::park();
            }
        })(),
        Some("bench") => (|| -> Result<()> {
            let name = arg(&args, "--server").ok_or("--server is required")?;
            let n = arg(&args, "--connections").map_or(Ok(200), str::parse)?;
            println!("{}", bench(name, n)?);
            Ok(())
        })(),
        Some("remote") => args
            .get(1)
            .ok_or_else(|| "remote URL".into())
            .and_then(|u| remote(u)),
        // Keeps the shared code in the baseline build.
        Some("piece") => {
            println!("{}", piece(1, 16).len());
            Ok(())
        }
        _ => Err("usage: http-spike serve|bench --server S, or remote URL; see src/main.rs".into()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
