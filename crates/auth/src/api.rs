//! The routes under `/api/auth`.

use crate::http::{Error, Input, Result, Site, cookie, domain, set_cookie};
use crate::limit::Source;
use crate::store::{Owner, Passkey};
use crate::totp::{self, Check};
use crate::webauthn::{ALGORITHMS, Assertion, Creation, Credential, Expected, check_assertion, check_creation};
use crate::{
    Auth, HALF_LIFE, Half, Inner, SESSION_COOKIE, SESSION_LIFE, Setup, Task, hash, no_store, open, random,
    random_text, require,
};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{AppendHeaders, IntoResponse};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use data_encoding::{BASE32_NOPAD, BASE64URL_NOPAD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// The largest real body is a new passkey, a few kilobytes.
const MAX_BODY: usize = 64 * 1024;
const MIN_PASSWORD: usize = 10;
const RECOVERY_CODES: usize = 10;
const MAX_PASSKEYS: usize = 20;
/// How long the browser may wait for the user's finger, in milliseconds.
const PASSKEY_TIMEOUT: u64 = 5 * 60_000;
const APP: &str = "Web Launcher";

const WRONG_CODE: &str = "That code is not right. Check that the clock of your phone is set automatically, or try the \
                          next code.";
const USED_CODE: &str = "That code was already used. Wait for the next one.";

type Shared = State<Arc<Auth>>;

pub fn router(auth: Arc<Auth>) -> Router {
    let open_routes = Router::new()
        .route("/api/auth/state", get(state))
        .route("/api/auth/setup/begin", post(setup_begin))
        .route("/api/auth/setup/finish", post(setup_finish))
        .route("/api/auth/password", post(password))
        .route("/api/auth/totp", post(totp))
        .route("/api/auth/passkey/begin", post(passkey_begin))
        .route("/api/auth/passkey/finish", post(passkey_finish))
        .route("/api/auth/logout", post(logout))
        .route_layer(from_fn_with_state(auth.clone(), open));
    let owner_routes = Router::new()
        .route("/api/auth/security", get(security))
        .route("/api/auth/passkeys/begin", post(new_passkey_begin))
        .route("/api/auth/passkeys/finish", post(new_passkey_finish))
        .route("/api/auth/passkeys/{id}", delete(remove_passkey))
        .route("/api/auth/password/change", post(change_password))
        .route("/api/auth/totp/begin", post(change_totp_begin))
        .route("/api/auth/totp/finish", post(change_totp_finish))
        .route("/api/auth/recovery", post(new_recovery_codes))
        .route("/api/auth/sessions/{id}", delete(end_session))
        .route_layer(from_fn_with_state(auth.clone(), require));
    open_routes
        .merge(owner_routes)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn(no_store))
        .with_state(auth)
}

fn status(state: &Inner, headers: &HeaderMap, step: &str) -> Json<Value> {
    let mut methods = Vec::new();
    if let Some(owner) = &state.owner {
        methods.push("totp");
        let domain = domain(headers);
        if owner.passkeys.iter().any(|passkey| Some(&passkey.domain) == domain.as_ref()) {
            methods.push("passkey");
        }
    }
    Json(json!({ "setup": state.owner.is_none(), "step": step, "methods": methods }))
}

async fn state(State(auth): Shared, headers: HeaderMap) -> impl IntoResponse {
    let renewed = auth.touch(&headers);
    let state = auth.lock();
    let step = if state.owner.is_none() {
        "setup"
    } else if renewed.is_some() {
        "done"
    } else if state.half(&headers, auth.now()).is_some() {
        "second"
    } else {
        "password"
    };
    let cookie = renewed.flatten().map(|cookie| [(SET_COOKIE, cookie)]);
    (cookie.map(AppendHeaders), status(&state, &headers, step))
}

/// The middleware has checked it already.
fn site(headers: &HeaderMap) -> Result<Site> {
    Site::of(headers).ok_or_else(|| Error::bad("The request does not say where it came from."))
}

fn check_strength(password: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(Error::bad(format!("The password needs at least {MIN_PASSWORD} characters.")));
    }
    Ok(())
}

fn totp_answer(secret: &[u8], headers: &HeaderMap) -> Json<Value> {
    let secret = BASE32_NOPAD.encode(secret);
    // The host tells apart the entries of someone with several servers.
    let host = domain(headers).unwrap_or_else(|| "owner".into());
    let name = APP.replace(' ', "%20");
    let uri = format!("otpauth://totp/{name}:{host}?secret={secret}&issuer={name}&algorithm=SHA1&digits=6&period=30");
    Json(json!({ "totpSecret": secret, "totpUri": uri }))
}

/// Gives ten codes and what to store of them.
fn recovery_codes() -> (Vec<String>, Vec<String>) {
    let codes = (0..RECOVERY_CODES).map(|_| {
        let code = BASE32_NOPAD.encode(&random::<5>()).to_lowercase();
        (format!("{}-{}", &code[..4], &code[4..]), hash(&code))
    });
    codes.unzip()
}

/// People copy codes with spaces and dashes.
fn plain(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_lowercase()
}

fn check_setup_code(state: &Inner, code: &str) -> Result<()> {
    if state.owner.is_some() {
        return Err(Error::new(StatusCode::CONFLICT, "This server is already set up. Sign in instead."));
    }
    // 160 random bits, so guessing needs no limit.
    if !bool::from(code.trim().as_bytes().ct_eq(state.setup_code.as_bytes())) {
        let message = "The setup code is not right. Open the link that the server printed when it started last.";
        return Err(Error::wrong(message));
    }
    Ok(())
}

#[derive(Deserialize)]
struct SetupBegin {
    code: String,
    password: String,
}

async fn setup_begin(State(auth): Shared, headers: HeaderMap, Input(body): Input<SetupBegin>) -> Result {
    check_setup_code(&auth.lock(), &body.code)?;
    check_strength(&body.password)?;
    let password = auth.hash_password(body.password).await;
    let mut state = auth.lock();
    check_setup_code(&state, &body.code)?;
    let secret = random::<20>().to_vec();
    let answer = totp_answer(&secret, &headers);
    state.setup = Some(Setup { password, secret });
    Ok(answer.into_response())
}

#[derive(Deserialize)]
struct SetupFinish {
    code: String,
    totp: String,
}

async fn setup_finish(State(auth): Shared, headers: HeaderMap, Input(body): Input<SetupFinish>) -> Result {
    let site = site(&headers)?;
    let mut state = auth.lock();
    check_setup_code(&state, &body.code)?;
    let setup = state.setup.as_ref().ok_or_else(|| Error::bad("Choose a password first."))?;
    let Check::Good(totp_step) = totp::check(&setup.secret, &plain(&body.totp), auth.now(), 0) else {
        return Err(Error::wrong(WRONG_CODE));
    };
    let (codes, recovery) = recovery_codes();
    let owner = Owner {
        password: setup.password.clone(),
        totp_secret: BASE32_NOPAD.encode(&setup.secret),
        totp_step,
        recovery,
        user_id: BASE64URL_NOPAD.encode(&random::<16>()),
        device_key: random_text(),
        passkeys: Vec::new(),
    };
    // Empties the file: sessions left over from before a reset must not become valid with the new owner.
    auth.save_sessions(&state, true);
    auth.store.create_owner(&owner).map_err(Error::save)?;
    state.owner = Some(owner);
    state.setup = None;
    let cookies = auth.sign_in(&mut state, &headers, &site).map(|cookie| (SET_COOKIE, cookie));
    Ok((AppendHeaders(cookies), Json(json!({ "recoveryCodes": codes }))).into_response())
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

async fn password(State(auth): Shared, headers: HeaderMap, Input(body): Input<Password>) -> Result {
    let site = site(&headers)?;
    let sources = auth.lock().sources(&headers);
    let mut state = auth.check_password(body.password, sources).await?;
    let now = auth.now();
    // The cookie is about to be replaced, which would leave a session behind that nobody can use.
    if let Some(old) = state.session(&headers, now).map(|session| session.hash.clone()) {
        state.sessions.retain(|session| session.hash != old);
        auth.save_sessions(&state, true);
    }
    let token = random_text();
    state.halves.retain(|half| now.saturating_sub(half.since) < HALF_LIFE);
    state.halves.push(Half { hash: hash(&token), since: now });
    let cookie = set_cookie(SESSION_COOKIE, &token, HALF_LIFE / 1000, site.secure);
    Ok(([(SET_COOKIE, cookie)], status(&state, &headers, "second")).into_response())
}

/// The token hash of a login that waits for its second step.
fn half(state: &Inner, headers: &HeaderMap, now: u64) -> Result<String> {
    let half = state.half(headers, now);
    half.map(|half| half.hash.clone())
        .ok_or_else(|| Error::new(StatusCode::UNAUTHORIZED, "The sign-in took too long. Enter your password again."))
}

fn signed_in(auth: &Auth, state: &mut Inner, headers: &HeaderMap, site: &Site) -> Result {
    let cookies = auth.sign_in(state, headers, site).map(|cookie| (SET_COOKIE, cookie));
    Ok((AppendHeaders(cookies), status(state, headers, "done")).into_response())
}

#[derive(Deserialize)]
struct Code {
    code: String,
}

async fn totp(State(auth): Shared, headers: HeaderMap, Input(body): Input<Code>) -> Result {
    let site = site(&headers)?;
    let mut state = auth.lock();
    let now = auth.now();
    half(&state, &headers, now)?;
    let code = plain(&body.code);
    let sources = state.sources(&headers);
    state.second_limit.attempt(&sources, now).map_err(Error::wait)?;
    let owner = state.owner()?;
    if code.len() == 6 {
        let secret = BASE32_NOPAD.decode(owner.totp_secret.as_bytes()).unwrap_or_default();
        match totp::check(&secret, &code, now, owner.totp_step) {
            Check::Good(step) => auth.note_owner(&mut state, |owner| owner.totp_step = step),
            Check::Used => return Err(Error::wrong(USED_CODE)),
            Check::Wrong => return Err(Error::wrong(WRONG_CODE)),
        }
    } else {
        // As with sessions, comparing hashes gives nothing away.
        let hash = hash(&code);
        if !owner.recovery.contains(&hash) {
            return Err(Error::wrong("That is neither a code from your app nor an unused recovery code."));
        }
        auth.note_owner(&mut state, |owner| owner.recovery.retain(|left| *left != hash));
    }
    signed_in(&auth, &mut state, &headers, &site)
}

fn passkey_domain(headers: &HeaderMap) -> Result<String> {
    domain(headers).ok_or_else(|| {
        Error::bad("Passkeys need a domain name. Open this page by its name instead of an IP address, or use a code.")
    })
}

fn descriptors(owner: &Owner, domain: &str) -> Vec<Value> {
    let here = owner.passkeys.iter().filter(|passkey| passkey.domain == domain);
    here.map(|passkey| json!({ "type": "public-key", "id": passkey.id })).collect()
}

async fn passkey_begin(State(auth): Shared, headers: HeaderMap) -> Result {
    let domain = passkey_domain(&headers)?;
    let mut state = auth.lock();
    let now = auth.now();
    let session = half(&state, &headers, now)?;
    let allowed = descriptors(state.owner()?, &domain);
    if allowed.is_empty() {
        return Err(Error::bad("There is no passkey for this address. Use a code instead."));
    }
    let challenge = random::<32>();
    state.begin(session, Task::SignInWithPasskey, challenge.to_vec(), now);
    let options = json!({ "publicKey": {
        "challenge": BASE64URL_NOPAD.encode(&challenge),
        "rpId": domain,
        "allowCredentials": allowed,
        "userVerification": "required",
        "timeout": PASSKEY_TIMEOUT,
    }});
    Ok(Json(options).into_response())
}

fn refused(reason: &str) -> Error {
    Error::wrong(format!("The passkey was refused: {reason}."))
}

fn too_late() -> Error {
    Error::bad("This took too long or was already used. Try the passkey again.")
}

/// Not limited in rate: a signature cannot be guessed, and this stays a way in while codes are.
async fn passkey_finish(
    State(auth): Shared,
    headers: HeaderMap,
    Input(credential): Input<Credential<Assertion>>,
) -> Result {
    let site = site(&headers)?;
    let domain = passkey_domain(&headers)?;
    let mut state = auth.lock();
    let now = auth.now();
    let session = half(&state, &headers, now)?;
    let challenge = state.take(session, Task::SignInWithPasskey, now).ok_or_else(too_late)?;
    let expected = Expected { challenge: &challenge, origin: &site.origin, domain: &domain };
    let owner = state.owner()?;
    let at = owner.passkeys.iter().position(|passkey| passkey.id == credential.id);
    let at = at.ok_or_else(|| refused("it is not registered here"))?;
    let counter = check_assertion(&credential, &expected, &owner.passkeys[at], &owner.user_id).map_err(refused)?;
    auth.note_owner(&mut state, |owner| {
        owner.passkeys[at].counter = counter;
        owner.passkeys[at].last_used = Some(now);
    });
    signed_in(&auth, &mut state, &headers, &site)
}

async fn logout(State(auth): Shared, headers: HeaderMap) -> Result {
    let site = site(&headers)?;
    let mut state = auth.lock();
    if let Some(token) = cookie(&headers, SESSION_COOKIE) {
        let hash = hash(token);
        state.halves.retain(|half| half.hash != hash);
        let before = state.sessions.len();
        state.sessions.retain(|session| session.hash != hash);
        // Otherwise strangers could keep the disk busy, while everyone else waits for the lock.
        if state.sessions.len() != before {
            auth.save_sessions(&state, true);
        }
    }
    let step = if state.owner.is_none() { "setup" } else { "password" };
    let cookie = set_cookie(SESSION_COOKIE, "", 0, site.secure);
    Ok(([(SET_COOKIE, cookie)], status(&state, &headers, step)).into_response())
}

/// The token hash of the full session. Asked again in each handler, as it may have ended since the middleware.
fn session(state: &Inner, headers: &HeaderMap, now: u64) -> Result<String> {
    state.session(headers, now).map(|session| session.hash.clone()).ok_or_else(Error::signed_out)
}

fn overview(state: &Inner, current: &str) -> Result<Json<Value>> {
    let owner = state.owner()?;
    let passkeys = owner.passkeys.iter().map(|passkey| {
        json!({
            "id": passkey.id,
            "name": passkey.name,
            "domain": passkey.domain,
            "created": passkey.created,
            "lastUsed": passkey.last_used,
        })
    });
    let sessions = state.sessions.iter().map(|session| {
        json!({
            "id": session.id,
            "created": session.created,
            "lastUsed": session.last_used,
            "browser": session.browser,
            "current": session.hash == current,
        })
    });
    Ok(Json(json!({
        "passkeys": passkeys.collect::<Vec<_>>(),
        "recoveryCodesLeft": owner.recovery.len(),
        "sessions": sessions.collect::<Vec<_>>(),
    })))
}

async fn security(State(auth): Shared, headers: HeaderMap) -> Result<Json<Value>> {
    let state = auth.lock();
    overview(&state, &session(&state, &headers, auth.now())?)
}

async fn new_passkey_begin(State(auth): Shared, headers: HeaderMap) -> Result<Json<Value>> {
    let domain = passkey_domain(&headers)?;
    let mut state = auth.lock();
    let now = auth.now();
    let session = session(&state, &headers, now)?;
    let challenge = random::<32>();
    state.begin(session, Task::AddPasskey, challenge.to_vec(), now);
    let owner = state.owner()?;
    let algorithms = ALGORITHMS.map(|number| json!({ "type": "public-key", "alg": number }));
    Ok(Json(json!({ "publicKey": {
        "challenge": BASE64URL_NOPAD.encode(&challenge),
        "rp": { "id": domain, "name": APP },
        "user": { "id": owner.user_id, "name": "owner", "displayName": format!("{APP} owner") },
        "pubKeyCredParams": algorithms,
        "excludeCredentials": descriptors(owner, &domain),
        "authenticatorSelection": { "residentKey": "preferred", "userVerification": "required" },
        "attestation": "none",
        "timeout": PASSKEY_TIMEOUT,
    }})))
}

#[derive(Deserialize)]
struct NewPasskey {
    #[serde(default)]
    name: String,
    credential: Credential<Creation>,
}

async fn new_passkey_finish(
    State(auth): Shared,
    headers: HeaderMap,
    Input(body): Input<NewPasskey>,
) -> Result<Json<Value>> {
    let site = site(&headers)?;
    let domain = passkey_domain(&headers)?;
    let mut state = auth.lock();
    let now = auth.now();
    let session = session(&state, &headers, now)?;
    let challenge = state.take(session.clone(), Task::AddPasskey, now).ok_or_else(too_late)?;
    let expected = Expected { challenge: &challenge, origin: &site.origin, domain: &domain };
    let created = check_creation(&body.credential, &expected).map_err(refused)?;
    let known = &state.owner()?.passkeys;
    if known.iter().any(|passkey| passkey.id == created.id) {
        return Err(Error::new(StatusCode::CONFLICT, "This passkey is already registered."));
    }
    if known.len() >= MAX_PASSKEYS {
        return Err(Error::new(StatusCode::CONFLICT, "There are too many passkeys. Remove one first."));
    }
    let name: String = body.name.trim().chars().take(60).collect();
    let passkey = Passkey {
        id: created.id,
        name: if name.is_empty() { "Passkey".into() } else { name },
        domain,
        key: BASE64URL_NOPAD.encode(&created.key),
        counter: created.counter,
        created: now,
        last_used: None,
    };
    auth.change_owner(&mut state, |owner| owner.passkeys.push(passkey))?;
    overview(&state, &session)
}

async fn remove_passkey(State(auth): Shared, headers: HeaderMap, Path(id): Path<String>) -> Result<Json<Value>> {
    let mut state = auth.lock();
    let session = session(&state, &headers, auth.now())?;
    if !state.owner()?.passkeys.iter().any(|passkey| passkey.id == id) {
        return Err(Error::new(StatusCode::NOT_FOUND, "This passkey was already removed."));
    }
    auth.change_owner(&mut state, |owner| owner.passkeys.retain(|passkey| passkey.id != id))?;
    overview(&state, &session)
}

/// For a signed-in session that has to give the password again. Counted per session, so that a stolen one cannot
/// guess freely, nor get in the way of the others.
fn confirming(auth: &Auth, headers: &HeaderMap) -> Result<Vec<Source>> {
    Ok(vec![Source::Session(session(&auth.lock(), headers, auth.now())?)])
}

#[derive(Deserialize)]
struct ChangePassword {
    current: String,
    next: String,
}

async fn change_password(State(auth): Shared, headers: HeaderMap, Input(body): Input<ChangePassword>) -> Result {
    let site = site(&headers)?;
    check_strength(&body.next)?;
    let old = auth.check_password(body.current, confirming(&auth, &headers)?).await?.owner()?.password.clone();
    let password = auth.hash_password(body.next).await;
    let mut state = auth.lock();
    let session = session(&state, &headers, auth.now())?;
    if state.owner()?.password != old {
        return Err(Error::new(StatusCode::CONFLICT, "The password was just changed elsewhere."));
    }
    // This session gets a new token too, as its cookie may be the one that was stolen. Sessions end before the password
    // changes, so that a crash in between cannot leave them alive with the new password.
    let token = random_text();
    let current = hash(&token);
    state.sessions.retain(|other| other.hash == session);
    state.sessions.iter_mut().for_each(|session| session.hash = current.clone());
    state.halves.clear();
    auth.save_sessions(&state, true);
    let changed = auth.change_owner(&mut state, |owner| {
        owner.password = password;
        // Other browsers become strangers again.
        owner.device_key = random_text();
    });
    // Even after a failure the browser needs its new token.
    let cookies = [
        set_cookie(SESSION_COOKIE, &token, SESSION_LIFE / 1000, site.secure),
        auth.device_cookie(&state, &headers, &site),
    ];
    let answer = changed.and_then(|()| overview(&state, &current));
    Ok((AppendHeaders(cookies.map(|cookie| (SET_COOKIE, cookie))), answer).into_response())
}

async fn change_totp_begin(State(auth): Shared, headers: HeaderMap) -> Result<Json<Value>> {
    let mut state = auth.lock();
    let now = auth.now();
    let session = session(&state, &headers, now)?;
    let secret = random::<20>().to_vec();
    let answer = totp_answer(&secret, &headers);
    state.begin(session, Task::ChangeTotp, secret, now);
    Ok(answer)
}

#[derive(Deserialize)]
struct ChangeTotp {
    password: String,
    totp: String,
}

async fn change_totp_finish(
    State(auth): Shared,
    headers: HeaderMap,
    Input(body): Input<ChangeTotp>,
) -> Result<Json<Value>> {
    let mut state = auth.check_password(body.password, confirming(&auth, &headers)?).await?;
    let now = auth.now();
    let session = session(&state, &headers, now)?;
    let secret = state.take(session.clone(), Task::ChangeTotp, now);
    let secret = secret.ok_or_else(|| Error::bad("This took too long. Start again with a new QR code."))?;
    let Check::Good(step) = totp::check(&secret, &plain(&body.totp), now, 0) else {
        // Unlike a challenge, the secret is still good for another try.
        state.begin(session, Task::ChangeTotp, secret, now);
        return Err(Error::wrong(WRONG_CODE));
    };
    auth.change_owner(&mut state, |owner| {
        owner.totp_secret = BASE32_NOPAD.encode(&secret);
        owner.totp_step = step;
    })?;
    overview(&state, &session)
}

async fn new_recovery_codes(
    State(auth): Shared,
    headers: HeaderMap,
    Input(body): Input<Password>,
) -> Result<Json<Value>> {
    let mut state = auth.check_password(body.password, confirming(&auth, &headers)?).await?;
    session(&state, &headers, auth.now())?;
    let (codes, recovery) = recovery_codes();
    auth.change_owner(&mut state, |owner| owner.recovery = recovery)?;
    Ok(Json(json!({ "recoveryCodes": codes })))
}

async fn end_session(State(auth): Shared, headers: HeaderMap, Path(id): Path<String>) -> Result<Json<Value>> {
    let mut state = auth.lock();
    let current = session(&state, &headers, auth.now())?;
    let before = state.sessions.len();
    state.sessions.retain(|session| session.id != id);
    if state.sessions.len() == before {
        return Err(Error::new(StatusCode::NOT_FOUND, "This session has already ended."));
    }
    auth.save_sessions(&state, true);
    overview(&state, &current)
}
