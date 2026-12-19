use crate::app::{App, piece};
use crate::client::Conn;
use flate2::read::GzDecoder;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

/// Runs `f` against every server in the build, naming the server in failures.
fn each(f: impl Fn(&str, &Arc<App>)) {
    let servers = crate::servers();
    assert!(!servers.is_empty(), "no server features enabled");
    for (name, start) in servers {
        f(name, &crate::launch(start));
    }
}

fn request(
    app: &App,
    method: &str,
    target: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut c = Conn::open(app.port.load(Relaxed)).unwrap();
    c.send(method, target, headers, body).unwrap();
    let h = c.head().unwrap();
    let b = c.body(&h).unwrap();
    (h.status, h.headers, b)
}

fn bearer(app: &App) -> String {
    format!("Bearer {}", app.token)
}

fn code(body: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap();
    v["error"]["code"].as_str().unwrap().to_string()
}

#[test]
fn the_asset_needs_no_token_and_carries_the_csp() {
    each(|name, app| {
        let (status, headers, body) = request(app, "GET", "/", &[], b"");
        assert_eq!(status, 200, "{name}");
        assert!(body.starts_with(b"<!doctype html>"), "{name}");
        let csp = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-security-policy"));
        assert!(
            csp.is_some_and(|(_, v)| v.contains("frame-ancestors")),
            "{name}"
        );
    });
}

#[test]
fn api_requests_pass_host_origin_and_token_checks_in_order() {
    each(|name, app| {
        let b = bearer(app);
        let (s, _, body) = request(app, "GET", "/api/v1/session", &[], b"");
        assert_eq!((s, code(&body).as_str()), (401, "unauthorized"), "{name}");
        let (s, _, body) = request(
            app,
            "GET",
            "/api/v1/session",
            &[("authorization", "Bearer nope")],
            b"",
        );
        assert_eq!((s, code(&body).as_str()), (401, "unauthorized"), "{name}");
        let port = app.port.load(Relaxed);
        let evil = format!("http://evil.example:{port}");
        let (s, _, body) = request(
            app,
            "GET",
            "/api/v1/session",
            &[("authorization", &b), ("origin", &evil)],
            b"",
        );
        assert_eq!(
            (s, code(&body).as_str()),
            (403, "origin_not_allowed"),
            "{name}"
        );
        // A rebound name: the Host check comes first.
        let mut c = Conn::open(port).unwrap();
        use std::io::Write;
        c.s.write_all(
            format!("GET /api/v1/session HTTP/1.1\r\nhost: evil.example:{port}\r\n\r\n").as_bytes(),
        )
        .unwrap();
        let h = c.head().unwrap();
        assert_eq!(
            (h.status, code(&c.body(&h).unwrap()).as_str()),
            (403, "host_not_allowed"),
            "{name}"
        );
        let own = format!("http://localhost:{port}");
        let (s, headers, body) = request(
            app,
            "GET",
            "/api/v1/session",
            &[("authorization", &b), ("origin", &own)],
            b"",
        );
        assert_eq!(s, 200, "{name}");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store"),
            "{name}"
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["read_only"],
            true,
            "{name}"
        );
    });
}

#[test]
fn streamed_bodies_arrive_whole_plain_and_gzipped() {
    let want: Vec<u8> = (0..5).flat_map(|i| piece(i, 10_000)).collect();
    each(|name, app| {
        let b = bearer(app);
        let (s, headers, body) = request(
            app,
            "GET",
            "/api/v1/stream?chunks=5&size=10000",
            &[("authorization", &b)],
            b"",
        );
        assert_eq!(s, 200, "{name}");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == crate::app::ARROW),
            "{name}"
        );
        assert_eq!(body, want, "{name}");
        let (s, headers, body) = request(
            app,
            "GET",
            "/api/v1/stream?chunks=5&size=10000",
            &[("authorization", &b), ("accept-encoding", "gzip, deflate")],
            b"",
        );
        assert_eq!(s, 200, "{name}");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("content-encoding") && v == "gzip"),
            "{name}"
        );
        assert!(body.len() < want.len() / 2, "{name}: gzip didn't compress");
        let mut plain = Vec::new();
        GzDecoder::new(&body[..]).read_to_end(&mut plain).unwrap();
        assert_eq!(plain, want, "{name}");
    });
}

/// `(id, event)` pairs of an event stream body, pings left out.
fn parse_events(body: &[u8]) -> Vec<(Option<u64>, String)> {
    String::from_utf8_lossy(body)
        .split("\n\n")
        .filter(|e| e.contains("event:"))
        .map(|e| {
            let field = |f: &str| {
                e.lines()
                    .find_map(|l| l.strip_prefix(f))
                    .map(|v| v.trim().to_string())
            };
            (
                field("id:").and_then(|v| v.parse().ok()),
                field("event:").unwrap(),
            )
        })
        .collect()
}

#[test]
fn event_streams_number_events_end_once_and_resume_after_an_id() {
    each(|name, app| {
        let b = bearer(app);
        let (s, headers, body) = request(
            app,
            "GET",
            "/api/v1/jobs/j_1/events?count=3&interval_ms=5",
            &[("authorization", &b)],
            b"",
        );
        assert_eq!(s, 200, "{name}");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("content-type")
                    && v.starts_with("text/event-stream")),
            "{name}"
        );
        let progress = |id| (Some(id), "progress".to_string());
        assert_eq!(
            parse_events(&body),
            vec![progress(1), progress(2), progress(3), (None, "end".into())],
            "{name}"
        );
        let (_, _, body) = request(
            app,
            "GET",
            "/api/v1/jobs/j_1/events?count=3&interval_ms=5&after=2",
            &[("authorization", &b)],
            b"",
        );
        assert_eq!(
            parse_events(&body),
            vec![progress(3), (None, "end".into())],
            "{name}"
        );
    });
}

#[test]
fn idle_event_streams_send_pings() {
    each(|name, app| {
        let b = bearer(app);
        let mut c = Conn::open(app.port.load(Relaxed)).unwrap();
        c.send(
            "GET",
            "/api/v1/jobs/j_1/events?count=2&interval_ms=60000&ping_ms=100",
            &[("authorization", &b)],
            b"",
        )
        .unwrap();
        c.head().unwrap();
        c.s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut seen = String::new();
        while !seen.contains(": ping") {
            match c.chunk() {
                Ok(Some(b)) => seen += &String::from_utf8_lossy(&b),
                other => panic!("{name}: no ping within 3 s, got {seen:?} then {other:?}"),
            }
        }
    });
}

#[test]
fn bodies_over_the_limit_are_refused_and_small_ones_echoed() {
    each(|name, app| {
        let b = bearer(app);
        let (s, _, body) = request(
            app,
            "POST",
            "/api/v1/echo",
            &[("authorization", &b), ("content-type", "application/json")],
            b"{\"a\":1}",
        );
        assert_eq!(s, 200, "{name}");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["received_bytes"],
            7,
            "{name}"
        );
        // The server may answer and stop reading before the body is sent, so the write can
        // fail; the 413 must still arrive.
        let big = vec![b' '; (crate::app::BODY_LIMIT + 1) as usize];
        let mut c = Conn::open(app.port.load(Relaxed)).unwrap();
        let _ = c.send("POST", "/api/v1/echo", &[("authorization", &b)], &big);
        let h = c.head().unwrap_or_else(|e| panic!("{name}: no 413, {e}"));
        assert_eq!(
            (h.status, code(&c.body(&h).unwrap()).as_str()),
            (413, "request_too_large"),
            "{name}"
        );
    });
}

#[test]
fn keep_alive_serves_several_requests_on_one_connection() {
    each(|name, app| {
        let b = bearer(app);
        let mut c = Conn::open(app.port.load(Relaxed)).unwrap();
        for target in [
            "/api/v1/session",
            "/api/v1/stream?chunks=2&size=100",
            "/api/v1/session",
        ] {
            c.send("GET", target, &[("authorization", &b)], b"")
                .unwrap();
            let h = c.head().unwrap();
            assert_eq!(h.status, 200, "{name}: {target}");
            c.body(&h).unwrap();
        }
    });
}

#[test]
fn a_closed_client_ends_its_event_stream() {
    each(|name, app| {
        let b = bearer(app);
        let mut c = Conn::open(app.port.load(Relaxed)).unwrap();
        c.send(
            "GET",
            "/api/v1/jobs/j_1/events?count=100000&interval_ms=50",
            &[("authorization", &b)],
            b"",
        )
        .unwrap();
        c.head().unwrap();
        c.chunk().unwrap();
        assert_eq!(app.open_streams.load(Relaxed), 1, "{name}");
        drop(c);
        let t = Instant::now();
        while app.open_streams.load(Relaxed) > 0 {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "{name}: stream still open"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}
