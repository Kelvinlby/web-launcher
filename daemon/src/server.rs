//! The web side: the page, the stream, and the WebSocket for input. Listens on this machine only.
use crate::session::{Piece, Session, Viewer};
use axum::{Extension, Router};
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::serve::ListenerExt;
use std::collections::HashMap;
use std::future::{Future, IntoFuture};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use wl_auth::Auth;

/// The page's largest message is a paste of text; the rest is a few dozen bytes.
const MAX_MESSAGE: usize = 64 << 10;

macro_rules! files {
    ($($path:literal $file:literal $kind:literal),* $(,)?) => {
        &[$(($path, $kind, include_bytes!(concat!("../../", $file)))),*]
    };
}
type File = (&'static str, &'static str, &'static [u8]);
/// The interface, which is also the answer to every address that is nothing else, and the page that shows the game.
const INDEX: &[u8] = include_bytes!("../../ui/dist/index.html");
const FILES: &[File] = files! {
    "/app.js" "ui/dist/app.js" "text/javascript; charset=utf-8",
    "/app.css" "ui/dist/app.css" "text/css; charset=utf-8",
    "/play" "web/play.html" "text/html; charset=utf-8",
    "/play/play.css" "web/play.css" "text/css; charset=utf-8",
    "/play/main.js" "web/main.js" "text/javascript; charset=utf-8",
    "/play/input.js" "web/input.js" "text/javascript; charset=utf-8",
    "/play/renderer.js" "web/renderer.js" "text/javascript; charset=utf-8",
    "/play/rigid.js" "web/rigid.js" "text/javascript; charset=utf-8",
};

/// Only our own scripts run, and no site can show a page of ours inside its own and trick the user into using it.
const POLICY: &str = "default-src 'self'; img-src 'self' data: blob:; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

fn game(session: Arc<Session>) -> Router {
    Router::new().route("/stream", get(stream)).route("/up", get(up)).route("/stats", get(stats)).with_state(session)
}

fn with_files(mut router: Router) -> Router {
    for &(path, kind, bytes) in FILES {
        let tag = etag(bytes);
        router = router.route(path, get(move |headers: HeaderMap| async move { file(&headers, kind, bytes, &tag) }));
    }
    router
}

/// Only the game's page, for development.
pub fn bare(session: Arc<Session>) -> Router {
    with_files(game(session)).layer(middleware::from_fn_with_state(None::<Arc<str>>, only_this_machine))
}

/// Everything the daemon serves. `api` has the launcher's routes; all of it but the login and the files needs a login.
pub fn app(session: Arc<Session>, auth: &Arc<Auth>, api: Router, host: Option<String>) -> Router {
    let index_tag = etag(INDEX);
    let allowed: Option<Arc<str>> = host.map(Arc::from);
    api.merge(game(session).layer(Extension(auth.clone())))
        .layer(middleware::from_fn_with_state(auth.clone(), wl_auth::require))
        .merge(with_files(auth.router()))
        .fallback(move |request: Request| {
            let index_tag = index_tag.clone();
            async move {
                if request.uri().path().starts_with("/api/") {
                    return (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "application/json")], r#"{"error":"There is nothing at this address"}"#).into_response();
                }
                file(request.headers(), "text/html; charset=utf-8", INDEX, &index_tag)
            }
        })
        .layer(middleware::from_fn_with_state(allowed, only_this_machine))
}

fn etag(bytes: &[u8]) -> Arc<str> {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Arc::from(format!("\"{:016x}\"", hasher.finish()))
}

fn file(headers: &HeaderMap, kind: &'static str, bytes: &'static [u8], tag: &str) -> Response {
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(tag) {
        return (StatusCode::NOT_MODIFIED, [(header::CACHE_CONTROL, "no-cache"), (header::ETAG, tag)]).into_response();
    }
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache"), (header::ETAG, tag)], bytes).into_response()
}

pub async fn serve(app: Router, listener: TcpListener, stop: impl Future<Output = ()> + Send + 'static) -> io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    // Streams to pages have no end of their own, so stopping does not wait for them.
    tokio::select! {
        done = axum::serve(listener.tap_io(|tcp| drop(tcp.set_nodelay(true))), app).into_future() => done,
        () = stop => Ok(()),
    }
}

fn text(headers: &HeaderMap, name: header::HeaderName) -> &str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

fn host_name(host: &str) -> &str {
    host.rsplit_once(':').map_or(host, |(name, _)| name)
}

/// Without this, any website could point its own name at 127.0.0.1 and be let in as if it were our page.
async fn only_this_machine(State(allowed_host): State<Option<Arc<str>>>, mut request: Request, next: Next) -> Response {
    let host = text(request.headers(), header::HOST);
    let name = host_name(host);
    let is_local = matches!(name, "localhost" | "127.0.0.1");
    let is_allowed = allowed_host.as_deref().is_some_and(|h| name.eq_ignore_ascii_case(h));
    if !is_local && !is_allowed {
        return (StatusCode::FORBIDDEN, "Open this page as localhost").into_response();
    }
    // If a reverse proxy on localhost (such as Tailscale Serve) rewrote Host to 127.0.0.1/localhost
    // and forwarded the configured host in X-Forwarded-Host, restore Host for Origin and passkey checks.
    if is_local
        && let Some(expected) = allowed_host.as_deref()
        && let Some(forwarded) = request.headers().get("x-forwarded-host").and_then(|v| v.to_str().ok())
        && host_name(forwarded).eq_ignore_ascii_case(expected)
        && let Ok(value) = HeaderValue::from_str(forwarded)
    {
        request.headers_mut().insert(header::HOST, value);
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(POLICY));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    response
}

fn viewer(query: &HashMap<String, String>) -> Option<Viewer> {
    query.get("viewer")?.parse().ok()
}

/// One endless zstd response, which browsers decompress on their own.
async fn stream(State(session): State<Arc<Session>>, auth: Option<Extension<Arc<Auth>>>, Query(query): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
    // Opening the stream takes the game, so no other site may do it, not even by a link. Tools do not send this header.
    if !matches!(text(&headers, "sec-fetch-site".parse().unwrap()), "same-origin" | "") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(viewer) = viewer(&query) else { return StatusCode::BAD_REQUEST.into_response() };
    let after = query.get("after").and_then(|n| n.parse().ok());
    let (to, from) = mpsc::unbounded_channel::<Piece>();
    let waiting = Arc::new(AtomicUsize::new(0));
    if let Err(e) = session.clone().watch(viewer, after, to, waiting.clone()) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    if let Some(Extension(auth)) = auth {
        // A login that ends, here or in another browser, ends the picture and the input with it.
        tokio::spawn(async move {
            while session.is_current(viewer) {
                if !auth.signed_in(&headers) {
                    session.dismiss(viewer);
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
    }
    let pieces = futures_util::stream::unfold((from, waiting), |(mut from, waiting)| async {
        let (due, data) = from.recv().await?;
        waiting.fetch_sub(data.len().min(waiting.load(Relaxed)), Relaxed);
        if due > Instant::now() {
            tokio::time::sleep_until(due.into()).await; // even a time in the past would cost a millisecond
        }
        Some((Ok::<_, io::Error>(data), (from, waiting)))
    });
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CONTENT_ENCODING, "zstd"),
        (header::CACHE_CONTROL, "no-store"),
        (header::HeaderName::from_static("x-accel-buffering"), "no"),
    ];
    (headers, Body::from_stream(pieces)).into_response()
}

async fn up(State(session): State<Arc<Session>>, Query(query): Query<HashMap<String, String>>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    // Another site open in the same browser must not be able to steer the game.
    let origin = text(&headers, header::ORIGIN).split_once("://").map(|(_, host)| host);
    if !origin.is_some_and(|o| o.eq_ignore_ascii_case(text(&headers, header::HOST))) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(viewer) = viewer(&query) else { return StatusCode::BAD_REQUEST.into_response() };
    upgrade.max_message_size(MAX_MESSAGE).on_upgrade(move |socket| receive(session, viewer, socket))
}

async fn receive(session: Arc<Session>, viewer: Viewer, mut socket: WebSocket) {
    while let Some(Ok(message)) = socket.recv().await {
        if let Message::Binary(data) = message
            && !session.receive(viewer, data.into())
        {
            break;
        }
    }
}

async fn stats(State(session): State<Arc<Session>>) -> String {
    let s = &session.stats;
    let ms = |us: u64| us as f64 / 1000.0;
    let (encode, compress) = (ms(s.encode_us.load(Relaxed)), ms(s.compress_us.load(Relaxed)));
    serde_json::json!({"frames": s.frames.load(Relaxed), "bytes": s.bytes.load(Relaxed), "encodeMs": encode, "compressMs": compress}).to_string()
}
