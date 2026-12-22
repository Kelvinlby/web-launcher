//! Drives the router as a browser would.

mod attacks;
mod authenticator;
mod login;
mod passkeys;

use crate::{Auth, require, totp};
use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::routing::any;
use data_encoding::BASE32_NOPAD;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use tower::ServiceExt;

const PASSWORD: &str = "correct horse";

/// A server with a folder of its own, removed at the end.
struct Server {
    auth: Arc<Auth>,
    dir: PathBuf,
}

impl Server {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("wl-auth-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(name).join("config");
        Self { auth: Auth::open(&dir).unwrap(), dir }
    }

    fn restart(&mut self) {
        let skew = self.auth.skew.load(Ordering::Relaxed);
        self.auth = Auth::open(&self.dir).unwrap();
        self.auth.skew.store(skew, Ordering::Relaxed);
    }

    fn pass_time(&self, ms: u64) {
        self.auth.skew.fetch_add(ms, Ordering::Relaxed);
    }

    fn app(&self) -> Router {
        let guarded = Router::new()
            .route("/guarded", any(|| async { "in" }))
            .route_layer(from_fn_with_state(self.auth.clone(), require));
        self.auth.router().merge(guarded)
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap()
    }

    /// The code for now. Each works once, `next_code` gives another.
    fn code(&self, secret: &str) -> String {
        totp::code(&BASE32_NOPAD.decode(secret.as_bytes()).unwrap(), totp::step(self.auth.now()))
    }

    fn next_code(&self, secret: &str) -> String {
        self.pass_time(30_000);
        self.code(secret)
    }

    /// Sets the owner up and gives the signed-in browser, the TOTP secret and the recovery codes.
    async fn set_up(&self) -> (Browser, String, Vec<String>) {
        let mut browser = Browser::new(self);
        let code = self.auth.setup_code().unwrap();
        let answer = browser.post("setup/begin", json!({ "code": code, "password": PASSWORD })).await.ok();
        let secret = answer["totpSecret"].as_str().unwrap().to_owned();
        let body = json!({ "code": code, "totp": self.code(&secret) });
        let answer = browser.post("setup/finish", body).await.ok();
        let codes = serde_json::from_value(answer["recoveryCodes"].clone()).unwrap();
        (browser, secret, codes)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.dir.parent().unwrap());
    }
}

struct Browser {
    app: Router,
    cookies: HashMap<String, String>,
    host: String,
    origin: String,
    headers: Vec<(&'static str, String)>,
}

#[derive(Debug)]
struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
}

impl Answer {
    #[track_caller]
    fn ok(self) -> Value {
        assert_eq!(self.status, StatusCode::OK, "{}", self.body);
        self.body
    }

    /// Checks the reason too: a forgery refused for another reason than expected proves nothing.
    #[track_caller]
    fn refused(self, status: u16, reason: &str) {
        let error = self.body["error"].as_str().unwrap_or_default();
        assert!(self.status == status && error.contains(reason), "expected {status} {reason:?}, got {self:?}");
    }
}

impl Browser {
    fn new(server: &Server) -> Self {
        Self::at(server, "http://localhost:8770")
    }

    fn at(server: &Server, origin: &str) -> Self {
        Self {
            app: server.app(),
            cookies: HashMap::new(),
            host: origin.split_once("//").unwrap().1.into(),
            origin: origin.into(),
            headers: Vec::new(),
        }
    }

    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let mut request = Request::builder().method(method).uri(path).header("host", &self.host);
        if !self.origin.is_empty() {
            request = request.header("origin", &self.origin);
        }
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        for (name, value) in &self.cookies {
            request = request.header("cookie", format!("{name}={value}"));
        }
        let request = match body {
            Some(body) => request.header("content-type", "application/json").body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        self.request(request.unwrap()).await
    }

    async fn request(&mut self, request: Request<Body>) -> Answer {
        let response = self.app.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        for cookie in headers.get_all("set-cookie") {
            let cookie = cookie.to_str().unwrap();
            assert!(cookie.contains("; Path=/; ") && cookie.contains("; HttpOnly; SameSite=Strict"), "{cookie}");
            assert_eq!(cookie.contains("; Secure"), self.origin.starts_with("https:"), "{cookie}");
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            if cookie.contains("Max-Age=0;") {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.into(), value.into());
            }
        }
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or_else(|_| String::from_utf8_lossy(&bytes).deref().into());
        Answer { status, headers, body }
    }

    async fn get(&mut self, path: &str) -> Answer {
        self.send("GET", &format!("/api/auth/{path}"), None).await
    }

    async fn post(&mut self, path: &str, body: Value) -> Answer {
        self.send("POST", &format!("/api/auth/{path}"), Some(body)).await
    }

    async fn delete(&mut self, path: &str) -> Answer {
        self.send("DELETE", &format!("/api/auth/{path}"), None).await
    }

    async fn step(&mut self) -> String {
        self.get("state").await.ok()["step"].as_str().unwrap().into()
    }

    async fn guarded(&mut self) -> StatusCode {
        self.send("GET", "/guarded", None).await.status
    }

    async fn password(&mut self, password: &str) -> Answer {
        self.post("password", json!({ "password": password })).await
    }

    async fn totp(&mut self, code: &str) -> Answer {
        self.post("totp", json!({ "code": code })).await
    }
}
