//! Hand-written HTTP/1.1 on `std::net` and `httparse`: a thread per connection, keep-alive,
//! fixed-length and chunked responses. While an event stream waits for its next event, it reads
//! the socket with a timeout, so a client that closes is noticed at once rather than at the next
//! write.

use crate::app::{self, App, Body, Error, Events, Next, Route};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Instant;

const HEAD_LIMIT: usize = 16 << 10;

pub fn start(listener: TcpListener, app: Arc<App>) {
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let app = app.clone();
            std::thread::spawn(move || {
                let _ = connection(s, &app);
            });
        }
    });
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Reads one request head from `s`, keeping bytes past it in `buf`. `None` at a clean close.
fn read_head(s: &mut TcpStream, buf: &mut Vec<u8>) -> io::Result<Option<Request>> {
    loop {
        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(buf) {
            Ok(httparse::Status::Complete(n)) => {
                let r = Request {
                    method: req.method.unwrap_or("").into(),
                    target: req.path.unwrap_or("").into(),
                    headers: req
                        .headers
                        .iter()
                        .map(|h| (h.name.into(), String::from_utf8_lossy(h.value).into()))
                        .collect(),
                };
                buf.drain(..n);
                return Ok(Some(r));
            }
            Ok(httparse::Status::Partial) if buf.len() < HEAD_LIMIT => {}
            _ => return Err(ErrorKind::InvalidData.into()),
        }
        let mut chunk = [0u8; 4096];
        match s.read(&mut chunk)? {
            0 if buf.is_empty() => return Ok(None),
            0 => return Err(ErrorKind::UnexpectedEof.into()),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        411 => "Length Required",
        413 => "Content Too Large",
        _ => "",
    }
}

fn head(
    s: &mut TcpStream,
    status: u16,
    ctype: &str,
    extra: &[(&str, &str)],
    len: Option<usize>,
) -> io::Result<()> {
    let mut h = format!(
        "HTTP/1.1 {status} {}\r\ncontent-type: {ctype}\r\ncache-control: no-store\r\n",
        reason(status)
    );
    for (k, v) in extra {
        h += &format!("{k}: {v}\r\n");
    }
    match len {
        Some(n) => h += &format!("content-length: {n}\r\n\r\n"),
        None => h += "transfer-encoding: chunked\r\n\r\n",
    }
    s.write_all(h.as_bytes())
}

fn fixed(
    s: &mut TcpStream,
    status: u16,
    ctype: &str,
    extra: &[(&str, &str)],
    body: &[u8],
) -> io::Result<()> {
    head(s, status, ctype, extra, Some(body.len()))?;
    s.write_all(body)
}

fn chunk(s: &mut TcpStream, data: &[u8]) -> io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    s.write_all(format!("{:x}\r\n", data.len()).as_bytes())?;
    s.write_all(data)?;
    s.write_all(b"\r\n")
}

fn error(s: &mut TcpStream, e: &Error) -> io::Result<()> {
    fixed(s, e.status, "application/json", &[], e.body().as_bytes())
}

/// Waits until `t` or until the client sends something or closes; `Err` if it closed.
fn wait(s: &mut TcpStream, t: Instant) -> io::Result<()> {
    let left = t.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Ok(());
    }
    s.set_read_timeout(Some(left))?;
    let mut b = [0u8; 1];
    let r = s.read(&mut b);
    s.set_read_timeout(None)?;
    match r {
        Ok(0) => Err(ErrorKind::ConnectionAborted.into()),
        Ok(_) => Ok(()),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => Ok(()),
        Err(e) => Err(e),
    }
}

fn connection(mut s: TcpStream, app: &Arc<App>) -> io::Result<()> {
    s.set_nodelay(true)?;
    let mut buf = Vec::new();
    while let Some(req) = read_head(&mut s, &mut buf)? {
        let route = Route::parse(&req.method, &req.target);
        if route.is_api()
            && let Err(e) = app::check(
                app,
                req.header("host"),
                req.header("origin"),
                req.header("authorization"),
            )
        {
            error(&mut s, &e)?;
            continue;
        }
        match route {
            Route::Asset => fixed(
                &mut s,
                200,
                "text/html; charset=utf-8",
                &[("content-security-policy", app::CSP)],
                app::ASSET,
            )?,
            Route::Session => fixed(
                &mut s,
                200,
                "application/json",
                &[],
                app::session_json().as_bytes(),
            )?,
            Route::Stream { chunks, size } => {
                let gzip = app::wants_gzip(req.header("accept-encoding"));
                let extra: &[(&str, &str)] = if gzip {
                    &[("content-encoding", "gzip")]
                } else {
                    &[]
                };
                head(&mut s, 200, app::ARROW, extra, None)?;
                for piece in Body::new(app, chunks, size, gzip) {
                    chunk(&mut s, &piece)?;
                }
                s.write_all(b"0\r\n\r\n")?;
            }
            Route::Events {
                after,
                count,
                interval,
                ping,
            } => {
                head(&mut s, 200, "text/event-stream", &[], None)?;
                let mut ev = Events::new(app, after, count, interval, ping);
                loop {
                    match ev.next(Instant::now()) {
                        Next::Write(item) => chunk(&mut s, item.sse().as_bytes())?,
                        Next::Wait(t) => wait(&mut s, t)?,
                        Next::Done => break,
                    }
                }
                s.write_all(b"0\r\n\r\n")?;
            }
            Route::Echo => {
                let Some(len) = req
                    .header("content-length")
                    .and_then(|v| v.parse::<u64>().ok())
                else {
                    error(
                        &mut s,
                        &Error {
                            status: 411,
                            code: "length_required",
                        },
                    )?;
                    return Ok(());
                };
                if len > app::BODY_LIMIT {
                    // The body is never read, so the connection can't be reused. Closing with
                    // unread data makes the OS send a reset, which can destroy the 413 before
                    // the client reads it: shut down the write side, then read and discard for
                    // a moment so the client sees the response.
                    error(
                        &mut s,
                        &Error {
                            status: 413,
                            code: "request_too_large",
                        },
                    )?;
                    s.shutdown(std::net::Shutdown::Write)?;
                    s.set_read_timeout(Some(std::time::Duration::from_secs(1)))?;
                    let mut sink = [0u8; 65_536];
                    let mut left = 4 * app::BODY_LIMIT;
                    while left > 0 {
                        match s.read(&mut sink) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => left = left.saturating_sub(n as u64),
                        }
                    }
                    return Ok(());
                }
                while (buf.len() as u64) < len {
                    let mut c = [0u8; 8192];
                    match s.read(&mut c)? {
                        0 => return Ok(()),
                        n => buf.extend_from_slice(&c[..n]),
                    }
                }
                buf.drain(..len as usize);
                fixed(
                    &mut s,
                    200,
                    "application/json",
                    &[],
                    app::echo_json(len as usize).as_bytes(),
                )?;
            }
            Route::NotFound => error(
                &mut s,
                &Error {
                    status: 404,
                    code: "not_found",
                },
            )?,
        }
        if req
            .header("connection")
            .is_some_and(|c| c.eq_ignore_ascii_case("close"))
        {
            break;
        }
    }
    Ok(())
}
