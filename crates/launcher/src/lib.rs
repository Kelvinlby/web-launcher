//! Installs, manages and runs Minecraft for Web Launcher. The web interface is described in docs/API.md; whoever serves
//! the router has to check logins and the `Origin` header first.
mod accounts;
mod api;
mod crash;
mod download;
mod game;
mod install;
mod jar;
mod log;
mod machine;
mod microsoft;
mod modrinth;
mod mods;
mod net;
mod problem;
mod settings;
mod store;
#[cfg(test)]
mod testing;
mod update;
mod version;

use accounts::{Account, Accounts};
use download::Progress;
use game::{Game, Run};
use install::{Installed, VERSION};
use log::{Level, Log};
use machine::Machine;
use mods::Mods;
use net::{Endpoints, Net};
use problem::{Problem, Result, blocking};
use serde::Serialize;
use serde_json::{Value, json};
use settings::Settings;
use update::Update;
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// How often to ask Mojang whether it has changed anything.
const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long a start waits for the answer.
const ASK_FOR: Duration = Duration::from_secs(5);

pub struct Config {
    /// Where everything lives.
    pub data: PathBuf,
    /// Where the game's mod connects. Someone must listen there before the game starts.
    pub socket: PathBuf,
    /// Our mod, written to disk at each start.
    pub mod_jar: &'static [u8],
    /// Offers an account for development, which plays singleplayer only.
    pub test_account: bool,
    /// The Microsoft client ID to sign in with unless the settings have another: for groups that have their own.
    pub microsoft_client_id: Option<String>,
    /// Disables Microsoft sign-in and client ID configuration so only offline accounts can be added.
    pub offline_only: bool,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum InstallState {
    Missing,
    Running,
    Ready,
    Failed,
}

struct Install {
    state: InstallState,
    step: &'static str,
    progress: Arc<Progress>,
    error: Option<String>,
    /// It only follows a change of Mojang's.
    updating: bool,
    /// The installed loader's version and Java's.
    loader: Option<(String, u32)>,
}

impl Install {
    fn is_running(&self) -> bool {
        self.state == InstallState::Running
    }

    fn fail(&mut self, error: &str) {
        self.updating = false;
        (self.state, self.step, self.error) = (InstallState::Failed, "", Some(error.to_owned()));
    }

    fn found(&mut self, installed: Option<Installed>) {
        self.updating = false;
        (self.state, self.step) = (if installed.is_some() { InstallState::Ready } else { InstallState::Missing }, "");
        self.loader = installed.map(|i| (i.loader, i.java_major));
    }
}

struct State {
    install: Install,
    update: Update,
    game: Game,
    /// The game's process, while there is one.
    run: Option<Run>,
    restart_needed: bool,
    closing: bool,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallView {
    state: InstallState,
    updating: bool,
    step: &'static str,
    done_bytes: u64,
    total_bytes: u64,
    error: Option<String>,
}

#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    version: &'static str,
    loader: Option<String>,
    install: InstallView,
    update: Update,
    game: Game,
    account: Option<Account>,
    offline_only: bool,
    restart_needed: bool,
    machine: Machine,
}

enum SignIn {
    Waiting(JoinHandle<()>),
    Done,
    Failed(String),
}

pub struct Launcher {
    data: PathBuf,
    minecraft: PathBuf,
    game: PathBuf,
    socket: PathBuf,
    mod_jar: &'static [u8],
    net: Net,
    machine: Machine,
    settings: Mutex<Settings>,
    accounts: Accounts,
    offline_only: bool,
    mods: Arc<Mods>,
    log: Mutex<Log>,
    state: Mutex<State>,
    changed: watch::Sender<()>,
    sign_in: Mutex<Option<SignIn>>,
    installing: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    /// Held while the game is being started or told to stop, so that only one of these happens.
    turn: tokio::sync::Mutex<()>,
    /// Keeps a second process away from the same data.
    _lock: File,
}

impl Launcher {
    pub fn open(config: Config) -> io::Result<Arc<Self>> {
        Self::open_with(config, Endpoints::default())
    }

    fn open_with(config: Config, endpoints: Endpoints) -> io::Result<Arc<Self>> {
        store::private_dir(&config.data)?;
        fs::set_permissions(&config.data, Permissions::from_mode(0o700))?;
        let data = config.data.canonicalize()?;
        let lock = File::create(data.join("lock"))?;
        lock.try_lock().map_err(|_| io::Error::new(io::ErrorKind::AddrInUse, format!("another Web Launcher already uses {}", data.display())))?;
        let (own, minecraft, game) = (data.join("config"), data.join("minecraft"), data.join("game"));
        for folder in [&own, &minecraft, &game] {
            store::private_dir(folder)?;
        }
        let machine = Machine::look();
        let mut install = Install { state: InstallState::Missing, step: "", progress: Arc::default(), error: None, updating: false, loader: None };
        install.found(Installed::load(&minecraft).filter(|i| i.is_whole(&minecraft)));
        Ok(Arc::new(Self {
            net: Net::new(endpoints),
            settings: Mutex::new(Settings::open(&own, &game, &machine, config.microsoft_client_id.as_deref(), config.offline_only)?),
            accounts: Accounts::open(&own, config.test_account, config.offline_only)?,
            offline_only: config.offline_only,
            mods: Arc::new(Mods::open(&data, &own, &game)?),
            log: Mutex::new(Log::new()),
            state: Mutex::new(State { install, update: Update::default(), game: Game::new(), run: None, restart_needed: false, closing: false }),
            changed: watch::channel(()).0,
            sign_in: Mutex::default(),
            installing: tokio::sync::Mutex::default(),
            turn: tokio::sync::Mutex::default(),
            // Java runs in the game's folder, so the socket must not depend on where we run.
            socket: std::path::absolute(config.socket)?,
            mod_jar: config.mod_jar,
            _lock: lock,
            data,
            minecraft,
            game,
            machine,
        }))
    }

    /// The part of `/api` that this crate answers.
    pub fn router(self: &Arc<Self>) -> axum::Router {
        api::router(self.clone())
    }

    /// Tells whether a browser shows the game now.
    pub fn set_watched(&self, watched: bool) {
        self.change(|state| state.game.watched = watched);
    }

    fn changed(&self) {
        self.changed.send_replace(());
    }

    fn change<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let result = change(&mut self.state.lock().unwrap());
        self.changed();
        result
    }

    fn changes(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    fn is_closing(&self) -> bool {
        self.state.lock().unwrap().closing
    }

    fn say(&self, level: Level, text: &str) {
        self.log.lock().unwrap().say(level, text);
        self.changed();
    }

    /// What every mod can count on.
    fn base(&self) -> Vec<(String, String)> {
        let state = self.state.lock().unwrap();
        // Before the installation nothing is known, and nothing is missing.
        let (loader, java) = state.install.loader.as_ref().map_or(("", 25), |(loader, java)| (loader, *java));
        mods::base(VERSION, java, loader)
    }

    fn status(&self) -> Status {
        let account = self.accounts.selected();
        let state = self.state.lock().unwrap();
        let install = &state.install;
        Status {
            version: VERSION,
            loader: install.loader.as_ref().map(|(loader, _)| loader.clone()),
            install: InstallView {
                state: install.state,
                updating: install.updating,
                step: install.step,
                done_bytes: install.progress.done.load(Relaxed),
                total_bytes: install.progress.total.load(Relaxed),
                error: install.error.clone(),
            },
            update: state.update.clone(),
            game: state.game.clone(),
            account,
            offline_only: self.offline_only,
            restart_needed: state.restart_needed,
            machine: self.machine.clone(),
        }
    }

    /// Watches for changes of Mojang's to the installed version, for as long as the launcher runs, and puts them in place
    /// while no game runs. A game that runs gets them at its next start.
    pub async fn keep_updated(self: Arc<Self>) {
        while !self.is_closing() {
            if self.state.lock().unwrap().install.state == InstallState::Ready {
                self.look_for_update().await;
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    }

    async fn look_for_update(self: &Arc<Self>) {
        let Some(installed) = self.installed().await else { return };
        match update::is_there(&self.net, &self.minecraft, &installed, net::TRIES).await {
            Err(problem) => self.change(|state| state.update.error = Some(problem.text)),
            Ok(there) => {
                let playing = self.change(|state| {
                    state.update.asked(there && state.game.is_active());
                    state.game.is_active()
                });
                // If something else began meanwhile, the next look or start sees to it.
                if there && !playing {
                    let _ = self.begin(Some(installed.loader)).await;
                }
            }
        }
    }

    /// The installation, if nothing is missing from it.
    async fn installed(&self) -> Option<Installed> {
        let minecraft = self.minecraft.clone();
        blocking(move || Installed::load(&minecraft).filter(|i| i.is_whole(&minecraft))).await
    }

    /// Before a start: takes over what Mojang has changed. The game must not depend on that, so any failure only gets logged.
    async fn update_first(self: &Arc<Self>, installed: Installed) -> Installed {
        match tokio::time::timeout(ASK_FOR, update::is_there(&self.net, &self.minecraft, &installed, 1)).await {
            Ok(Ok(false)) => {
                self.change(|state| state.update.asked(false));
                return installed;
            }
            Ok(Ok(true)) => {}
            Ok(Err(problem)) => {
                self.say(Level::Warn, &format!("Could not ask Mojang for updates: {}", problem.text));
                return installed;
            }
            Err(_) => {
                self.say(Level::Warn, "Mojang did not answer in time whether there are updates. Starting without.");
                return installed;
            }
        }
        let progress = Arc::new(Progress::default());
        self.change(|state| {
            (state.install.state, state.install.step, state.install.error, state.install.updating) = (InstallState::Running, "", None, true);
            state.install.progress = progress.clone();
        });
        let result = self.run_install(progress, Some(installed.loader.clone())).await;
        // Changed files take the old ones' place only when complete, so the old installation is nearly always still whole.
        match (result, self.installed().await) {
            (Ok(new), _) => new,
            (Err(problem), Some(old)) => {
                self.say(Level::Warn, &format!("The update did not work: {} Starting without it.", problem.text));
                old
            }
            (Err(_), None) => installed,
        }
    }

    /// Installs and notes the outcome. With `keep`, an update that stays with that loader.
    async fn run_install(self: &Arc<Self>, progress: Arc<Progress>, keep: Option<String>) -> Result<Installed> {
        let ticker = async {
            let mut tick = tokio::time::interval(Duration::from_millis(250));
            loop {
                tick.tick().await;
                self.changed();
            }
        };
        let result = tokio::select! {
            result = install::install(&self.net, &self.minecraft, keep.as_deref(), &progress, |step| self.change(|state| state.install.step = step)) => result,
            () = ticker => unreachable!(),
        };
        let old = if result.is_err() && keep.is_some() { self.installed().await } else { None };
        if result.is_ok() && keep.is_some() {
            self.say(Level::Info, &update::describe(progress.total.load(Relaxed)));
        }
        self.change(|state| match &result {
            Ok(installed) => {
                state.update.asked(false);
                state.install.found(Some(installed.clone()));
            }
            Err(problem) if old.is_some() => {
                state.update.error = Some(problem.text.clone());
                state.install.found(old);
            }
            Err(problem) => state.install.fail(&problem.text),
        });
        result
    }

    async fn begin_install(self: &Arc<Self>) -> Result<()> {
        self.begin(None).await
    }

    async fn begin(self: &Arc<Self>, keep: Option<String>) -> Result<()> {
        let mut installing = self.installing.lock().await;
        let progress = Arc::new(Progress::default());
        self.change(|state| {
            if state.closing || state.install.is_running() {
                return Err(Problem::conflict("The installation is already running."));
            }
            if state.game.is_active() {
                return Err(Problem::conflict("Stop the game before repairing it."));
            }
            (state.install.state, state.install.step, state.install.error, state.install.updating) = (InstallState::Running, "", None, keep.is_some());
            state.install.progress = progress.clone();
            Ok(())
        })?;
        let own = self.clone();
        *installing = Some(tokio::spawn(async move { drop(own.run_install(progress, keep).await) }));
        Ok(())
    }

    /// Goes on even if nobody waits for it, or the state would say for ever that an installation is running.
    async fn cancel_install(self: &Arc<Self>) {
        let own = self.clone();
        let _ = tokio::spawn(async move { own.cancel_install_now().await }).await;
    }

    async fn cancel_install_now(self: Arc<Self>) {
        // Held to the end, so that no new installation is taken for the cancelled one.
        let mut installing = self.installing.lock().await;
        let Some(task) = installing.take() else { return };
        task.abort();
        let _ = task.await;
        if self.state.lock().unwrap().install.is_running() {
            // A repair that was cancelled leaves an installation that may still be good.
            let minecraft = self.minecraft.clone();
            let installed = blocking(move || Installed::load(&minecraft).filter(|i| i.is_whole(&minecraft))).await;
            self.change(|state| state.install.found(installed));
        }
    }

    async fn begin_sign_in(self: &Arc<Self>) -> Result<Value> {
        if self.offline_only {
            return Err(Problem::forbidden("Microsoft sign-in is disabled in offline-only mode."));
        }
        let client_id = self.settings.lock().unwrap().values().microsoft_client_id;
        if client_id.is_empty() {
            return Err(Problem::conflict("Set the Microsoft client ID in the settings first."));
        }
        let code = microsoft::begin(&self.net, &client_id).await?;
        let shown = json!(code);
        let mut sign_in = self.sign_in.lock().unwrap();
        let own = self.clone();
        let earlier = sign_in.replace(SignIn::Waiting(tokio::spawn(async move {
            let result = match microsoft::wait(&own.net, &client_id, code).await {
                Ok(player) => own.accounts.signed_in(player),
                Err(problem) => Err(problem),
            };
            *own.sign_in.lock().unwrap() = Some(result.map_or_else(|e| SignIn::Failed(e.text), |()| SignIn::Done));
            own.check_restart().await;
        })));
        // In one step with the replacing, or a second request could leave a sign-in that later reports into this one.
        if let Some(SignIn::Waiting(task)) = earlier {
            task.abort();
        }
        Ok(shown)
    }

    fn poll_sign_in(&self) -> Result<Value> {
        let (state, error) = match &*self.sign_in.lock().unwrap() {
            Some(SignIn::Waiting(_)) => ("waiting", None),
            Some(SignIn::Done) => ("done", None),
            Some(SignIn::Failed(error)) => ("failed", Some(error.clone())),
            None => return Err(Problem::missing("No sign-in is going on.")),
        };
        Ok(json!({ "state": state, "error": error }))
    }

    fn cancel_sign_in(&self) -> Value {
        if let Some(SignIn::Waiting(task)) = self.sign_in.lock().unwrap().take() {
            task.abort();
        }
        json!({})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, endpoints, serve};
    use axum::routing::post;

    #[tokio::test]
    async fn a_second_sign_in_ends_the_first() {
        let router = axum::Router::new().route("/microsoft/devicecode", post(async || {
            axum::Json(json!({"user_code": "ABCD", "device_code": "device", "verification_uri": "https://microsoft.com/link", "expires_in": 900, "interval": 600}))
        }));
        let folder = Folder::new();
        let config = Config { data: folder.0.clone(), socket: folder.0.join("s"), mod_jar: b"", test_account: false, microsoft_client_id: None, offline_only: false };
        let launcher = Launcher::open_with(config, endpoints(&serve(router).await)).unwrap();
        launcher.settings.lock().unwrap().change(json!({"microsoftClientId": "00000000-0000-0000-0000-000000000000"})).unwrap();
        let before = Arc::strong_count(&launcher);
        for (one, two) in [tokio::join!(launcher.begin_sign_in(), launcher.begin_sign_in()), tokio::join!(launcher.begin_sign_in(), launcher.begin_sign_in())] {
            assert!(one.is_ok() && two.is_ok());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(Arc::strong_count(&launcher), before + 1, "only one still waits");
        assert_eq!(launcher.poll_sign_in().unwrap()["state"], "waiting");
        launcher.cancel_sign_in();
        assert!(launcher.poll_sign_in().is_err());
    }

    #[tokio::test]
    async fn offline_only_forbids_microsoft_sign_in() {
        let folder = Folder::new();
        let config = Config { data: folder.0.clone(), socket: folder.0.join("s"), mod_jar: b"", test_account: false, microsoft_client_id: None, offline_only: true };
        let launcher = Launcher::open_with(config, endpoints("http://127.0.0.1:1")).unwrap();
        assert!(launcher.status().offline_only);
        assert_eq!(launcher.begin_sign_in().await.unwrap_err().status, axum::http::StatusCode::FORBIDDEN);
        launcher.accounts.add_offline("Alex").unwrap();
        assert_eq!(launcher.status().account.unwrap().name, "Alex");
    }
}
