//! tiny_http 0.12: its accept loop hands out requests, and each request is answered on its own
//! thread so streams don't block each other. Streamed bodies are `Read` implementations that
//! tiny_http copies to the socket with chunked encoding; event streams bypass that (see
//! `handle`).

use crate::app::{self, App, Body, Error, Events, Next, Route};
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Instant;
use tiny_http::{Header, Request, Response, StatusCode};

pub fn start(listener: TcpListener, app: Arc<App>) {
    let server = tiny_http::Server::from_listener(listener, None).expect("tiny_http server");
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            let app = app.clone();
            std::thread::spawn(move || {
                let _ = handle(req, &app);
            });
        }
    });
}

fn h(k: &str, v: &str) -> Header {
    Header::from_bytes(k.as_bytes(), v.as_bytes()).expect("valid header")
}

/// Hands out the pieces an iterator produces, one `read` at a time.
struct Pieces<I> {
    it: I,
    buf: Vec<u8>,
    at: usize,
}

impl<I: Iterator<Item = Vec<u8>>> Read for Pieces<I> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.at == self.buf.len() {
            match self.it.next() {
                Some(p) => (self.buf, self.at) = (p, 0),
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.at);
        out[..n].copy_from_slice(&self.buf[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// The event stream as pieces: sleeps until each item is due.
struct EventPieces(Events);

impl Iterator for EventPieces {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.0.next(Instant::now()) {
                Next::Write(item) => return Some(item.sse().into_bytes()),
                Next::Wait(t) => std::thread::sleep(t.saturating_duration_since(Instant::now())),
                Next::Done => return None,
            }
        }
    }
}

fn stream<I: Iterator<Item = Vec<u8>> + Send + 'static>(
    req: Request,
    ctype: &str,
    extra: Vec<Header>,
    it: I,
) -> io::Result<()> {
    let mut headers = vec![h("Content-Type", ctype), h("Cache-Control", "no-store")];
    headers.extend(extra);
    let body = Pieces {
        it,
        buf: Vec::new(),
        at: 0,
    };
    req.respond(Response::new(StatusCode(200), headers, body, None, None))
}

fn fixed(
    req: Request,
    status: u16,
    ctype: &str,
    extra: Vec<Header>,
    body: Vec<u8>,
) -> io::Result<()> {
    let mut headers = vec![h("Content-Type", ctype), h("Cache-Control", "no-store")];
    headers.extend(extra);
    let len = body.len();
    req.respond(Response::new(
        StatusCode(status),
        headers,
        io::Cursor::new(body),
        Some(len),
        None,
    ))
}

fn error(req: Request, e: &Error) -> io::Result<()> {
    fixed(
        req,
        e.status,
        "application/json",
        vec![],
        e.body().into_bytes(),
    )
}

fn handle(mut req: Request, app: &Arc<App>) -> io::Result<()> {
    let header = |name: &str| {
        req.headers()
            .iter()
            .find(|x| x.field.as_str().as_str().eq_ignore_ascii_case(name))
            .map(|x| x.value.as_str().to_string())
    };
    let (host, origin, auth, accept) = (
        header("Host"),
        header("Origin"),
        header("Authorization"),
        header("Accept-Encoding"),
    );
    let route = Route::parse(req.method().as_str(), req.url());
    if route.is_api()
        && let Err(e) = app::check(app, host.as_deref(), origin.as_deref(), auth.as_deref())
    {
        return error(req, &e);
    }
    match route {
        Route::Asset => fixed(
            req,
            200,
            "text/html; charset=utf-8",
            vec![h("Content-Security-Policy", app::CSP)],
            app::ASSET.to_vec(),
        ),
        Route::Session => fixed(
            req,
            200,
            "application/json",
            vec![],
            app::session_json().into_bytes(),
        ),
        Route::Stream { chunks, size } => {
            let gzip = app::wants_gzip(accept.as_deref());
            let extra = if gzip {
                vec![h("Content-Encoding", "gzip")]
            } else {
                vec![]
            };
            stream(req, app::ARROW, extra, Body::new(app, chunks, size, gzip))
        }
        Route::Events {
            after,
            count,
            interval,
            ping,
        } => {
            // A `Response` body goes through a buffer that is flushed only when full, so events
            // would arrive kilobytes late. The raw writer can be flushed per event, with the
            // response head and chunk framing written by hand.
            let pieces = EventPieces(Events::new(app, after, count, interval, ping));
            let mut w = req.into_writer();
            w.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-store\r\ntransfer-encoding: chunked\r\n\r\n")?;
            w.flush()?;
            for p in pieces {
                write!(w, "{:x}\r\n", p.len())?;
                w.write_all(&p)?;
                w.write_all(b"\r\n")?;
                w.flush()?;
            }
            w.write_all(b"0\r\n\r\n")?;
            w.flush()
        }
        Route::Echo => match req.body_length() {
            None => error(
                req,
                &Error {
                    status: 411,
                    code: "length_required",
                },
            ),
            Some(n) if n as u64 > app::BODY_LIMIT => error(
                req,
                &Error {
                    status: 413,
                    code: "request_too_large",
                },
            ),
            Some(_) => {
                let mut body = Vec::new();
                req.as_reader().read_to_end(&mut body)?;
                fixed(
                    req,
                    200,
                    "application/json",
                    vec![],
                    app::echo_json(body.len()).into_bytes(),
                )
            }
        },
        Route::NotFound => error(
            req,
            &Error {
                status: 404,
                code: "not_found",
            },
        ),
    }
}
