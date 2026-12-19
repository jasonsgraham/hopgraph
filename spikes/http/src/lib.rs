//! M0-24 spike: the explorer's HTTP server (specs/web-api.md) on four stacks. See README.md.

pub mod app;
pub mod client;
#[cfg(feature = "axum")]
mod srv_axum;
#[cfg(feature = "hyper")]
mod srv_hyper;
#[cfg(feature = "std")]
mod srv_std;
#[cfg(feature = "tiny")]
mod srv_tiny;
#[cfg(test)]
mod tests;

use app::App;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

/// Starts a server on `listener` in background threads; it runs until the process exits.
pub type Start = fn(TcpListener, Arc<App>);

/// The servers compiled into this build.
pub fn servers() -> Vec<(&'static str, Start)> {
    [
        #[cfg(feature = "std")]
        ("std", srv_std::start as Start),
        #[cfg(feature = "tiny")]
        ("tiny_http", srv_tiny::start as Start),
        #[cfg(feature = "hyper")]
        ("hyper", srv_hyper::start as Start),
        #[cfg(feature = "axum")]
        ("axum", srv_axum::start as Start),
    ]
    .into_iter()
    .collect()
}

/// Binds a free loopback port and starts `start` on it.
pub fn launch(start: Start) -> Arc<App> {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
    let app = Arc::new(App::new_session());
    app.port.store(
        listener.local_addr().expect("local address").port(),
        Relaxed,
    );
    start(listener, app.clone());
    app
}
