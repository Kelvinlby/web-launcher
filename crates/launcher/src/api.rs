//! The web interface, as docs/API.md describes it.
use crate::jar;
use crate::log::Line;
use crate::mods::{Mod, check_name};
use crate::problem::{Input, Params, Problem, Result, blocking, finish};
use crate::{Launcher, Status, modrinth};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

type App = State<Arc<Launcher>>;

const MOST_UPLOAD: u64 = 200 << 20;
/// At most five updates a second.
const PAUSE: Duration = Duration::from_millis(200);
const LINES_AT_ONCE: usize = 1000;

pub fn router(launcher: Arc<Launcher>) -> Router {
    Router::new()
        .route("/api/status", get(async |State(app): App| Json(app.status())))
        .route("/api/events", get(events))
        .route("/api/install", post(install))
        .route("/api/install/cancel", post(cancel_install))
        .route("/api/game/start", post(start))
        .route("/api/game/stop", post(stop))
        .route("/api/game/kill", post(kill))
        .route("/api/log", get(log))
        .route("/api/accounts", get(async |State(app): App| Json(app.accounts_view())))
        .route("/api/accounts/microsoft/begin", post(async |State(app): App| app.begin_sign_in().await.map(Json)))
        .route("/api/accounts/microsoft/poll", get(async |State(app): App| app.poll_sign_in().map(Json)))
        .route("/api/accounts/microsoft/cancel", post(async |State(app): App| Json(app.cancel_sign_in())))
        .route("/api/accounts/offline", post(add_offline))
        .route("/api/accounts/{id}/select", post(select_account))
        .route("/api/accounts/{id}", delete(remove_account))
        .route("/api/mods", get(async |State(app): App| app.mods_view().await))
        .route("/api/mods/upload", post(upload))
        .route("/api/mods/check-updates", post(check_updates))
        .route("/api/mods/{file}", patch(enable_mod).delete(remove_mod))
        .route("/api/mods/{file}/update", post(update_mod))
        .route("/api/mods/{file}/icon", get(mod_icon))
        .route("/api/modrinth/search", get(async |State(app): App, Params(search): Params<modrinth::Search>| modrinth::search(&app.net, &app.mods, search).await.map(Json)))
        .route("/api/modrinth/icon", get(modrinth_icon))
        .route("/api/modrinth/project/{id}", get(async |State(app): App, Path(id): Path<String>| modrinth::describe(&app.net, &id).await.map(Json)))
        .route("/api/modrinth/plan", post(async |State(app): App, Input(wanted): Input<modrinth::Wanted>| Ok::<_, Problem>(Json(modrinth::plan(&app.net, &app.mods, &wanted).await?.view()))))
        .route("/api/modrinth/install", post(modrinth_install))
        .route("/api/settings", get(async |State(app): App| Json(app.settings.lock().unwrap().view())).put(change_settings))
        .with_state(launcher)
}

async fn install(State(app): App) -> Result<Json<Status>> {
    app.begin_install().await?;
    Ok(Json(app.status()))
}

async fn cancel_install(State(app): App) -> Json<Status> {
    app.cancel_install().await;
    Json(app.status())
}

async fn start(State(app): App) -> Result<Json<Status>> {
    app.start().await?;
    Ok(Json(app.status()))
}

async fn stop(State(app): App) -> Result<Json<Status>> {
    app.stop_politely().await?;
    Ok(Json(app.status()))
}

async fn kill(State(app): App) -> Result<Json<Status>> {
    app.stop(Duration::ZERO).await.map(drop).ok_or_else(|| Problem::conflict("The game is not running."))?;
    Ok(Json(app.status()))
}

#[derive(Deserialize)]
struct LogQuery {
    before: Option<u64>,
    limit: Option<usize>,
}

async fn log(State(app): App, Params(query): Params<LogQuery>) -> Json<Value> {
    Json(json!({ "lines": app.log.lock().unwrap().before(query.before.unwrap_or(u64::MAX), query.limit.unwrap_or(500).min(5000)) }))
}

/// Sends the status when it changes, and new log lines. A slow page gets fewer but complete updates.
async fn events(State(app): App) -> impl IntoResponse {
    let changed = app.changes();
    let last = app.log.lock().unwrap().last_n();
    let batches = stream::unfold((app, changed, None::<Status>, last), |(app, mut changed, mut shown, mut last)| async move {
        loop {
            if shown.is_some() {
                tokio::time::sleep(PAUSE).await;
                changed.changed().await.ok()?;
            }
            if app.is_closing() {
                return None;
            }
            let (status, lines): (_, Vec<Line>) = (app.status(), app.log.lock().unwrap().after(last, LINES_AT_ONCE));
            let mut events = Vec::new();
            if shown.as_ref() != Some(&status) {
                events.extend(Event::default().event("status").json_data(&status));
                shown = Some(status);
            }
            if let Some(line) = lines.last() {
                last = line.n;
                events.extend(Event::default().event("log").json_data(json!({ "lines": lines })));
            }
            if lines.len() == LINES_AT_ONCE {
                changed.mark_changed(); // there may be more
            }
            if !events.is_empty() {
                return Some((stream::iter(events.into_iter().map(Ok::<_, Infallible>)), (app, changed, shown, last)));
            }
        }
    });
    ([(header::HeaderName::from_static("x-accel-buffering"), "no")], Sse::new(batches.flatten()).keep_alive(KeepAlive::default()))
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

async fn add_offline(State(app): App, Input(body): Input<Named>) -> Result<Json<Value>> {
    app.accounts.add_offline(&body.name)?;
    Ok(app.accounts_changed().await)
}

async fn select_account(State(app): App, Path(id): Path<String>) -> Result<Json<Value>> {
    app.accounts.select(&id)?;
    Ok(app.accounts_changed().await)
}

async fn remove_account(State(app): App, Path(id): Path<String>) -> Result<Json<Value>> {
    app.accounts.remove(&id)?;
    Ok(app.accounts_changed().await)
}

async fn upload(State(app): App, Params(Named { name }): Params<Named>, body: Body) -> Result<Json<Mod>> {
    check_name(&name)?;
    let temporary = app.mods.temporary();
    let mut file = tokio::fs::File::create(&temporary.0).await?;
    let (mut body, mut size) = (body.into_data_stream(), 0);
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|_| Problem::bad("The upload was interrupted. Try again."))?;
        size += chunk.len() as u64;
        if size > MOST_UPLOAD {
            return Err(Problem::new(StatusCode::PAYLOAD_TOO_LARGE, "This file is larger than 200 MB."));
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    drop(file);
    finish(async move {
        let _changing = app.mods.changing.lock().await;
        let (mods, file) = (app.mods.clone(), name.clone());
        blocking(move || {
            jar::inspect(&temporary.0)?;
            mods.place(temporary, &file, None)
        })
        .await?;
        app.check_restart().await;
        app.mod_view(&name).await
    })
    .await
}

#[derive(Deserialize)]
struct Enabled {
    enabled: bool,
}

async fn enable_mod(State(app): App, Path(file): Path<String>, Input(body): Input<Enabled>) -> Result<Json<Mod>> {
    finish(async move {
        let _changing = app.mods.changing.lock().await;
        let (mods, name) = (app.mods.clone(), file.clone());
        blocking(move || mods.enable(&name, body.enabled)).await?;
        app.check_restart().await;
        app.mod_view(file.strip_suffix(".disabled").unwrap_or(&file)).await
    })
    .await
}

async fn remove_mod(State(app): App, Path(file): Path<String>) -> Result<Json<Value>> {
    finish(async move {
        let _changing = app.mods.changing.lock().await;
        let mods = app.mods.clone();
        blocking(move || mods.remove(&file)).await?;
        app.check_restart().await;
        app.mods_view().await
    })
    .await
}

/// A picture from outside, which must not do anything but be seen.
fn picture((kind, bytes): (&'static str, Vec<u8>)) -> Response {
    let headers = [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=86400"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox")];
    (headers, bytes).into_response()
}

async fn mod_icon(State(app): App, Path(file): Path<String>) -> Result<Response> {
    blocking(move || {
        let entry = app.mods.find(&file)?;
        let bytes = entry.known.about.as_ref().ok().and_then(|about| jar::read_icon(&entry.path, about));
        let found = bytes.and_then(|bytes| Some((jar::picture_type(&bytes)?, bytes)));
        found.map(picture).ok_or_else(|| Problem::missing("This mod has no icon."))
    })
    .await
}

#[derive(Deserialize)]
struct Url {
    url: String,
}

async fn modrinth_icon(State(app): App, Params(Url { url }): Params<Url>) -> Result<Response> {
    modrinth::icon(&app.net, &url).await.map(picture)
}

async fn check_updates(State(app): App) -> Result<Json<Value>> {
    modrinth::check_updates(&app.net, &app.mods).await?;
    app.mods_view().await
}

/// Installs a mod with what it needs, and returns the new files.
async fn add_mods(app: &Arc<Launcher>, wanted: &modrinth::Wanted) -> Result<Vec<Mod>> {
    let plan = modrinth::plan(&app.net, &app.mods, wanted).await?;
    let result = modrinth::install(&app.net, &app.mods, plan).await;
    app.check_restart().await; // some may be in place even if one failed
    let files = result?;
    let all = app.list_mods().await?;
    Ok(files.iter().filter_map(|f| all.iter().find(|m| m.file == *f).cloned()).collect())
}

async fn modrinth_install(State(app): App, Input(wanted): Input<modrinth::Wanted>) -> Result<Json<Value>> {
    finish(async move { Ok(Json(json!({ "mods": add_mods(&app, &wanted).await? }))) }).await
}

async fn update_mod(State(app): App, Path(file): Path<String>) -> Result<Json<Mod>> {
    finish(async move {
        let found = app.list_mods().await?.into_iter().find(|m| m.file == file).ok_or_else(|| Problem::missing("This mod is not here any more."))?;
        let (Some(source), Some(update)) = (found.source, found.update) else { return Err(Problem::conflict("There is no update for this mod. Check for updates first.")) };
        let mods = add_mods(&app, &modrinth::Wanted { project: source.project, version_id: Some(update.version_id) }).await?;
        mods.into_iter().next().map(Json).ok_or_else(|| Problem::missing("This mod is not here any more."))
    })
    .await
}

async fn change_settings(State(app): App, Input(body): Input<Value>) -> Result<Json<Value>> {
    let own = app.clone();
    let view = blocking(move || {
        let active = own.state.lock().unwrap().game.is_active();
        let mut settings = own.settings.lock().unwrap();
        settings.change(body)?;
        if !active {
            settings.apply_options()?;
        }
        Ok::<_, Problem>(settings.view())
    })
    .await?;
    app.check_restart().await;
    Ok(Json(view))
}

impl Launcher {
    fn accounts_view(&self) -> Value {
        let client_id = self.settings.lock().unwrap().values().microsoft_client_id;
        self.accounts.view(&client_id)
    }

    async fn accounts_changed(self: &Arc<Self>) -> Json<Value> {
        self.check_restart().await;
        Json(self.accounts_view())
    }

    async fn list_mods(self: &Arc<Self>) -> Result<Vec<Mod>> {
        let own = self.clone();
        blocking(move || own.mods.list(&own.base())).await
    }

    async fn mods_view(self: &Arc<Self>) -> Result<Json<Value>> {
        Ok(Json(json!({ "mods": self.list_mods().await? })))
    }

    async fn mod_view(self: &Arc<Self>, file: &str) -> Result<Json<Mod>> {
        let all = self.list_mods().await?;
        all.into_iter().find(|m| m.file == file).map(Json).ok_or_else(|| Problem::missing("This mod is not here any more."))
    }
}
