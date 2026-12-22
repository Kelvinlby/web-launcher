//! Login for the one owner of a Web Launcher: a password, then a code from an app or a passkey.
//! The interface is described in `docs/API.md`.

mod api;
mod http;
mod limit;
mod store;
#[cfg(test)]
mod tests;
mod totp;
mod webauthn;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, SET_COOKIE, UPGRADE};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use http::{Error, Site, cookie, set_cookie};
use limit::{Limiter, Source};
use ring::digest::{SHA256, digest};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use store::{Owner, Session, Store};
use tokio::sync::Semaphore;

const SESSION_COOKIE: &str = "wl_session";
const DEVICE_COOKIE: &str = "wl_device";

const MINUTE: u64 = 60_000;
const DAY: u64 = 24 * 60 * MINUTE;
const SESSION_LIFE: u64 = 30 * DAY;
const DEVICE_LIFE: u64 = 365 * DAY;
/// How long someone may take for the second step after the password.
const HALF_LIFE: u64 = 10 * MINUTE;
/// How often a session's last use is written down and its cookie renewed.
const TOUCH_EVERY: u64 = 5 * MINUTE;
const MAX_SESSIONS: usize = 50;

pub struct Auth {
    store: Store,
    state: Mutex<Inner>,
    /// One hash at a time: each takes 64 MB and a whole core, which the game needs.
    hashing: Arc<Semaphore>,
    #[cfg(test)]
    skew: std::sync::atomic::AtomicU64,
}

/// A login's first half: who holds the token has given the password.
struct Half {
    hash: String,
    since: u64,
}

/// Something begun with one request to be finished with another, by the same session.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Task {
    /// Holds the challenge.
    SignInWithPasskey,
    /// Holds the challenge.
    AddPasskey,
    /// Holds the new secret.
    ChangeTotp,
}

impl Task {
    fn life(self) -> u64 {
        match self {
            Self::SignInWithPasskey | Self::AddPasskey => 5 * MINUTE,
            Self::ChangeTotp => 30 * MINUTE,
        }
    }
}

struct Setup {
    password: String,
    secret: Vec<u8>,
}

struct Inner {
    owner: Option<Owner>,
    sessions: Vec<Session>,
    setup_code: String,
    setup: Option<Setup>,
    halves: Vec<Half>,
    tasks: HashMap<(String, Task), (u64, Vec<u8>)>,
    password_limit: Limiter,
    second_limit: Limiter,
}

impl Inner {
    fn new(owner: Option<Owner>, sessions: Vec<Session>) -> Self {
        Self {
            owner,
            sessions,
            setup_code: BASE32_NOPAD.encode(&random::<20>()),
            setup: None,
            halves: Vec::new(),
            tasks: HashMap::new(),
            password_limit: Limiter::new(limit::password),
            second_limit: Limiter::new(limit::second),
        }
    }

    fn owner(&self) -> http::Result<&Owner> {
        self.owner.as_ref().ok_or_else(|| Error::new(StatusCode::CONFLICT, "Set up the login first."))
    }

    /// Looking a token up by its hash needs no constant time: what the time tells about a hash does not lead to a token.
    fn session(&self, headers: &HeaderMap, now: u64) -> Option<&Session> {
        let hash = hash(cookie(headers, SESSION_COOKIE)?);
        self.sessions.iter().find(|s| s.hash == hash && now.saturating_sub(s.last_used) < SESSION_LIFE)
    }

    fn half(&self, headers: &HeaderMap, now: u64) -> Option<&Half> {
        let hash = hash(cookie(headers, SESSION_COOKIE)?);
        self.halves.iter().find(|h| h.hash == hash && now.saturating_sub(h.since) < HALF_LIFE)
    }

    /// Replaces what the same session began before.
    fn begin(&mut self, session: String, task: Task, data: Vec<u8>, now: u64) {
        self.tasks.retain(|(_, task), (since, _)| now.saturating_sub(*since) < task.life());
        self.tasks.insert((session, task), (now, data));
    }

    /// Takes it away, so that a challenge can be answered only once.
    fn take(&mut self, session: String, task: Task, now: u64) -> Option<Vec<u8>> {
        let (since, data) = self.tasks.remove(&(session, task))?;
        (now.saturating_sub(since) < task.life()).then_some(data)
    }

    /// Who to count an attempt against.
    fn sources(&self, headers: &HeaderMap) -> Vec<Source> {
        if let Some(device) = self.device(headers) {
            return vec![Source::Device(device.into())];
        }
        match http::forwarded_for(headers) {
            Some(address) => vec![Source::Address(address), Source::Proxied],
            None => vec![Source::Direct],
        }
    }

    /// The id in the browser's device cookie, if this server signed it.
    fn device<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        let (id, tag) = cookie(headers, DEVICE_COOKIE)?.split_once('.')?;
        let tag = BASE64URL_NOPAD.decode(tag.as_bytes()).ok()?;
        hmac::verify(&device_key(self.owner.as_ref()?), id.as_bytes(), &tag).ok()?;
        Some(id)
    }
}

fn device_key(owner: &Owner) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, owner.device_key.as_bytes())
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("the system has no random numbers");
    bytes
}

fn random_text() -> String {
    BASE64URL_NOPAD.encode(&random::<32>())
}

fn hash(text: &str) -> String {
    BASE64URL_NOPAD.encode(digest(&SHA256, text.as_bytes()).as_ref())
}

/// RFC 9106's choice for limited memory, but with one lane, as the hash runs on one thread.
fn argon2() -> Argon2<'static> {
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(64 * 1024, 3, 1, None).expect("valid parameters"))
}

impl Auth {
    /// Fails if the owner's file is there but not readable.
    pub fn open(config_dir: &Path) -> io::Result<Arc<Self>> {
        let store = Store::open(config_dir)?;
        let owner = store.owner()?;
        let sessions = if owner.is_some() { store.sessions() } else { Vec::new() };
        Ok(Arc::new(Self {
            store,
            state: Mutex::new(Inner::new(owner, sessions)),
            hashing: Arc::new(Semaphore::new(1)),
            #[cfg(test)]
            skew: Default::default(),
        }))
    }

    /// The code that the first visitor has to know, while there is no owner. A new one appears when the login is reset
    /// while the daemon runs.
    pub fn setup_code(&self) -> Option<String> {
        let state = self.lock();
        state.owner.is_none().then(|| state.setup_code.clone())
    }

    /// Removes the owner and all sessions. A running daemon notices with its next request.
    pub fn reset(config_dir: &Path) -> io::Result<()> {
        Store::reset(config_dir)
    }

    /// Whether these are the headers of a fully signed-in browser. For streams that outlive the request, which should
    /// end with the session.
    pub fn signed_in(&self, headers: &HeaderMap) -> bool {
        self.lock().session(headers, self.now()).is_some()
    }

    /// The routes under `/api/auth`.
    pub fn router(self: &Arc<Self>) -> Router {
        api::router(self.clone())
    }

    fn now(&self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64);
        #[cfg(test)]
        let now = now + self.skew.load(std::sync::atomic::Ordering::Relaxed);
        now
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.owner.is_some() && self.store.owner_removed() {
            *state = Inner::new(None, Vec::new());
        }
        state
    }

    /// Changes the owner's settings, or nothing if they cannot be saved.
    fn change_owner(&self, state: &mut Inner, change: impl FnOnce(&mut Owner)) -> http::Result<()> {
        let mut owner = state.owner()?.clone();
        change(&mut owner);
        self.store.save_owner(&owner).map_err(Error::save)?;
        state.owner = Some(owner);
        Ok(())
    }

    /// The same for what a login leaves behind, such as a used code. A full disk must not keep the owner out, so this
    /// then holds until the daemon ends.
    fn note_owner(&self, state: &mut Inner, change: impl FnOnce(&mut Owner)) {
        if let Some(owner) = &mut state.owner {
            change(owner);
            if let Err(error) = self.store.save_owner(owner) {
                eprintln!("could not save the login: {error}");
            }
        }
    }

    fn save_sessions(&self, state: &Inner, lasting: bool) {
        if let Err(error) = self.store.save_sessions(&state.sessions, lasting) {
            eprintln!("could not save the sessions: {error}");
        }
    }

    /// Runs an Argon2 job off the async threads. It keeps its turn even if the request is given up.
    async fn hashing<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> T {
        let turn = self.hashing.clone().acquire_owned().await.expect("never closed");
        let job = move || {
            let _turn = turn;
            job()
        };
        tokio::task::spawn_blocking(job).await.expect("hashing does not panic")
    }

    async fn hash_password(&self, password: String) -> String {
        self.hashing(move || {
            argon2().hash_password_with_salt(password.as_bytes(), &random::<16>()).expect("valid salt").to_string()
        })
        .await
    }

    /// Gives the state if the password is right, still the owner's, and not tried too often.
    async fn check_password(&self, password: String, sources: Vec<Source>) -> http::Result<MutexGuard<'_, Inner>> {
        let stored = {
            let mut state = self.lock();
            state.password_limit.attempt(&sources, self.now()).map_err(Error::wait)?;
            state.owner()?.password.clone()
        };
        let checked = stored.clone();
        let right = self
            .hashing(move || {
                let stored = PasswordHash::new(&checked);
                stored.is_ok_and(|stored| argon2().verify_password(password.as_bytes(), &stored).is_ok())
            })
            .await;
        let mut state = self.lock();
        if !right || state.owner()?.password != stored {
            return Err(Error::wrong("That password is not right."));
        }
        state.password_limit.succeeded(&sources);
        Ok(state)
    }

    /// Ends the login's first half and gives the browser a new token, so that one seen earlier is worth nothing.
    fn sign_in(&self, state: &mut Inner, headers: &HeaderMap, site: &Site) -> [HeaderValue; 2] {
        let now = self.now();
        let sources = state.sources(headers);
        state.second_limit.succeeded(&sources);
        if let Some(token) = cookie(headers, SESSION_COOKIE) {
            let hash = hash(token);
            state.halves.retain(|half| half.hash != hash);
        }
        let token = random_text();
        state.sessions.retain(|s| now.saturating_sub(s.last_used) < SESSION_LIFE);
        state.sessions.sort_by_key(|s| std::cmp::Reverse(s.last_used));
        state.sessions.truncate(MAX_SESSIONS - 1);
        state.sessions.push(Session {
            id: BASE64URL_NOPAD.encode(&random::<12>()),
            hash: hash(&token),
            created: now,
            last_used: now,
            browser: http::browser(headers),
            secure: site.secure,
        });
        self.save_sessions(state, true);
        [
            set_cookie(SESSION_COOKIE, &token, SESSION_LIFE / 1000, site.secure),
            self.device_cookie(state, headers, site),
        ]
    }

    /// Keeps the browser's id if it has one.
    fn device_cookie(&self, state: &Inner, headers: &HeaderMap, site: &Site) -> HeaderValue {
        let id = state.device(headers).map_or_else(random_text, str::to_owned);
        let tag = hmac::sign(&device_key(state.owner.as_ref().expect("signed in")), id.as_bytes());
        let value = format!("{id}.{}", BASE64URL_NOPAD.encode(tag.as_ref()));
        set_cookie(DEVICE_COOKIE, &value, DEVICE_LIFE / 1000, site.secure)
    }

    /// Notes that a session is in use. From time to time that gives a renewed cookie to send.
    fn touch(&self, headers: &HeaderMap) -> Option<Option<HeaderValue>> {
        let mut state = self.lock();
        let now = self.now();
        let session = state.session(headers, now)?;
        if now.saturating_sub(session.last_used) < TOUCH_EVERY {
            return Some(None);
        }
        let (id, secure) = (session.id.clone(), session.secure);
        for session in state.sessions.iter_mut().filter(|s| s.id == id) {
            session.last_used = now;
        }
        self.save_sessions(&state, false);
        let token = cookie(headers, SESSION_COOKIE)?;
        Some(Some(set_cookie(SESSION_COOKIE, token, SESSION_LIFE / 1000, secure)))
    }

    /// Refuses what another site may have made the browser send. WebSockets are included, as browsers let any site open
    /// them, and other ports of the same host count as the same site for cookies.
    fn check_origin(&self, request: &Request) -> http::Result<()> {
        let headers = request.headers();
        let reads = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
        if reads && !headers.contains_key(UPGRADE) {
            return Ok(());
        }
        let refused = || {
            let message = "This request came from another site and was refused. If you use a reverse proxy, it has to \
                           pass the Host header on unchanged.";
            Error::new(StatusCode::FORBIDDEN, message)
        };
        let site = Site::of(headers).ok_or_else(refused)?;
        // Otherwise someone on the network could fake the http version of an https site and act through it.
        let downgraded = !site.secure && self.lock().session(headers, self.now()).is_some_and(|s| s.secure);
        if downgraded { Err(refused()) } else { Ok(()) }
    }
}

/// Middleware for everything that needs the full login.
pub async fn require(State(auth): State<Arc<Auth>>, request: Request, next: Next) -> Response {
    if let Err(error) = auth.check_origin(&request) {
        return error.into_response();
    }
    let Some(renewed) = auth.touch(request.headers()) else {
        return Error::signed_out().into_response();
    };
    let headers = request.headers().clone();
    let mut response = next.run(request).await;
    // A new token or a sign-out wins, whether set by the handler or by another request while this one took its time.
    let renewed = renewed.filter(|_| !response.headers().contains_key(SET_COOKIE) && auth.signed_in(&headers));
    if let Some(cookie) = renewed {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    response
}

/// Middleware for the routes that work without a login.
async fn open(State(auth): State<Arc<Auth>>, request: Request, next: Next) -> Response {
    match auth.check_origin(&request) {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    }
}

/// Answers hold secrets and depend on the login.
async fn no_store(request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
