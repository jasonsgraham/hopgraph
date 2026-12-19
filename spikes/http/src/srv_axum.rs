//! axum 0.8 on a single-threaded tokio runtime in one thread of its own. The request checks are
//! a middleware on the API routes, the body limit is axum's `DefaultBodyLimit`, and the event
//! stream uses axum's `Sse` response with its `KeepAlive` pings.

use crate::app::{self, App, Error, Events, Item, Next, Route};
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next as MwNext};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use futures_util::stream;
use std::convert::Infallible;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Instant;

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
            let listener = tokio::net::TcpListener::from_std(listener)
                .expect("tokio listener")
                .tap_io(|s| {
                    let _ = s.set_nodelay(true);
                });
            let api = Router::new()
                .route("/api/v1/session", get(session))
                .route("/api/v1/stream", get(stream_body))
                .route("/api/v1/jobs/{id}/events", get(events))
                .route("/api/v1/echo", post(echo))
                .layer(DefaultBodyLimit::max(app::BODY_LIMIT as usize))
                .route_layer(middleware::from_fn_with_state(app.clone(), checks));
            let router = Router::new()
                .route("/", get(asset))
                .merge(api)
                .fallback(|| async {
                    error(&Error {
                        status: 404,
                        code: "not_found",
                    })
                })
                .with_state(app);
            axum::serve(listener, router).await.expect("axum serve");
        });
    });
}

fn error(e: &Error) -> Response {
    let status = StatusCode::from_u16(e.status).expect("valid status");
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        e.body(),
    )
        .into_response()
}

fn json(body: String) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn checks(State(app): State<Arc<App>>, req: Request, next: MwNext) -> Response {
    let checked = {
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok());
        app::check(&app, h("host"), h("origin"), h("authorization"))
    };
    match checked {
        Err(e) => error(&e),
        Ok(()) => next.run(req).await,
    }
}

async fn asset() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::CONTENT_SECURITY_POLICY, app::CSP),
        ],
        app::ASSET,
    )
        .into_response()
}

async fn session() -> Response {
    json(app::session_json())
}

async fn stream_body(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
    let Route::Stream { chunks, size } = Route::parse("GET", &uri.to_string()) else {
        unreachable!("routed")
    };
    let gzip = app::wants_gzip(
        headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok()),
    );
    let body = Body::from_stream(stream::iter(
        app::Body::new(&app, chunks, size, gzip).map(Ok::<_, Infallible>),
    ));
    let mut r = (
        [
            (header::CONTENT_TYPE, app::ARROW),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response();
    if gzip {
        r.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    r
}

async fn events(State(app): State<Arc<App>>, uri: Uri) -> Response {
    let Route::Events {
        after,
        count,
        interval,
        ping,
    } = Route::parse("GET", &uri.to_string())
    else {
        unreachable!("routed")
    };
    let ev = Events::new(&app, after, count, interval, ping);
    let s = stream::unfold(ev, |mut ev| async move {
        loop {
            match ev.next(Instant::now()) {
                // KeepAlive sends the pings.
                Next::Write(Item::Ping) => {}
                Next::Write(Item::Event { id, name, data }) => {
                    let mut e = Event::default().event(name).data(data);
                    if let Some(id) = id {
                        e = e.id(id.to_string());
                    }
                    return Some((Ok::<_, Infallible>(e), ev));
                }
                Next::Wait(t) => tokio::time::sleep_until(t.into()).await,
                Next::Done => return None,
            }
        }
    });
    let mut r = Sse::new(s)
        .keep_alive(KeepAlive::new().interval(ping).text("ping"))
        .into_response();
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

async fn echo(
    headers: HeaderMap,
    body: Result<Bytes, axum::extract::rejection::BytesRejection>,
) -> Response {
    if !headers.contains_key(header::CONTENT_LENGTH) {
        return error(&Error {
            status: 411,
            code: "length_required",
        });
    }
    match body {
        Ok(b) => json(app::echo_json(b.len())),
        Err(_) => error(&Error {
            status: 413,
            code: "request_too_large",
        }),
    }
}
