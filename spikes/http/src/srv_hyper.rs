//! hyper 1 with hyper-util, no framework: an HTTP/1.1 connection task per client on a
//! single-threaded tokio runtime, in one thread of its own. Streamed bodies implement
//! `hyper::body::Body`; hyper asks for the next frame only when it can write it.

use crate::app::{self, App, Error, Events, Next, Route};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{HeaderName, HeaderValue};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::TcpListener;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

type Out = Response<BoxBody<Bytes, Infallible>>;

pub fn start(listener: TcpListener, app: Arc<App>) {
    listener
        .set_nonblocking(true)
        .expect("non-blocking listener");
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("tokio listener");
            loop {
                let Ok((s, _)) = listener.accept().await else {
                    continue;
                };
                let _ = s.set_nodelay(true);
                let app = app.clone();
                tokio::spawn(async move {
                    let svc = hyper::service::service_fn(move |req| {
                        let app = app.clone();
                        async move { Ok::<_, Infallible>(handle(req, &app).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });
    });
}

/// A streamed body's pieces as hyper frames.
struct Pieces(app::Body);

impl hyper::body::Body for Pieces {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        Poll::Ready(self.0.next().map(|p| Ok(Frame::data(Bytes::from(p)))))
    }
}

/// The event stream as hyper frames, with a tokio timer between items.
struct EventFrames {
    ev: Events,
    sleep: Pin<Box<tokio::time::Sleep>>,
}

impl hyper::body::Body for EventFrames {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        loop {
            match self.ev.next(Instant::now()) {
                Next::Write(item) => {
                    return Poll::Ready(Some(Ok(Frame::data(Bytes::from(item.sse())))));
                }
                Next::Done => return Poll::Ready(None),
                Next::Wait(t) => {
                    self.sleep.as_mut().reset(t.into());
                    if self.sleep.as_mut().poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                }
            }
        }
    }
}

fn respond(
    status: u16,
    ctype: &str,
    extra: &[(&'static str, &str)],
    body: BoxBody<Bytes, Infallible>,
) -> Out {
    let mut r = Response::new(body);
    *r.status_mut() = StatusCode::from_u16(status).expect("valid status");
    let h = r.headers_mut();
    h.insert(
        "content-type",
        HeaderValue::from_str(ctype).expect("valid header"),
    );
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    for (k, v) in extra {
        h.insert(
            HeaderName::from_static(k),
            HeaderValue::from_str(v).expect("valid header"),
        );
    }
    r
}

fn full(status: u16, ctype: &str, extra: &[(&'static str, &str)], body: Vec<u8>) -> Out {
    respond(status, ctype, extra, Full::new(Bytes::from(body)).boxed())
}

fn error(e: &Error) -> Out {
    full(e.status, "application/json", &[], e.body().into_bytes())
}

async fn handle(req: Request<Incoming>, app: &Arc<App>) -> Out {
    let header = |name: &str| req.headers().get(name).and_then(|v| v.to_str().ok());
    let route = Route::parse(
        req.method().as_str(),
        req.uri().path_and_query().map_or("/", |p| p.as_str()),
    );
    if route.is_api()
        && let Err(e) = app::check(
            app,
            header("host"),
            header("origin"),
            header("authorization"),
        )
    {
        return error(&e);
    }
    match route {
        Route::Asset => full(
            200,
            "text/html; charset=utf-8",
            &[("content-security-policy", app::CSP)],
            app::ASSET.to_vec(),
        ),
        Route::Session => full(
            200,
            "application/json",
            &[],
            app::session_json().into_bytes(),
        ),
        Route::Stream { chunks, size } => {
            let gzip = app::wants_gzip(header("accept-encoding"));
            let extra: &[(&'static str, &str)] = if gzip {
                &[("content-encoding", "gzip")]
            } else {
                &[]
            };
            respond(
                200,
                app::ARROW,
                extra,
                Pieces(app::Body::new(app, chunks, size, gzip)).boxed(),
            )
        }
        Route::Events {
            after,
            count,
            interval,
            ping,
        } => {
            let body = EventFrames {
                ev: Events::new(app, after, count, interval, ping),
                sleep: Box::pin(tokio::time::sleep(std::time::Duration::ZERO)),
            };
            respond(200, "text/event-stream", &[], body.boxed())
        }
        Route::Echo => {
            match header("content-length").and_then(|v| v.parse::<u64>().ok()) {
                None => {
                    return error(&Error {
                        status: 411,
                        code: "length_required",
                    });
                }
                Some(n) if n > app::BODY_LIMIT => {
                    return error(&Error {
                        status: 413,
                        code: "request_too_large",
                    });
                }
                Some(_) => {}
            }
            match Limited::new(req.into_body(), app::BODY_LIMIT as usize)
                .collect()
                .await
            {
                Ok(b) => full(
                    200,
                    "application/json",
                    &[],
                    app::echo_json(b.to_bytes().len()).into_bytes(),
                ),
                Err(_) => error(&Error {
                    status: 413,
                    code: "request_too_large",
                }),
            }
        }
        Route::NotFound => error(&Error {
            status: 404,
            code: "not_found",
        }),
    }
}
