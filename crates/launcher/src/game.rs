//! Starts the one game, watches over it and stops it.
use crate::Launcher;
use crate::accounts::{Kind, Login};
use crate::crash::{self, Crash, Evidence};
use crate::install::{Installed, VERSION};
use crate::log::{Level, redact};
use crate::machine::{BESIDE_HEAP_MB, kilobytes};
use crate::problem::{Problem, Result, blocking, finish};
use crate::settings::{Values, split_args};
use crate::store::{self, now};
use rustix::process::{Pid, Signal, geteuid, kill_process, kill_process_group, set_parent_process_death_signal};
use serde::Serialize;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, PipeReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::{oneshot, watch};

/// How long the game may take to save and close.
const PATIENCE: Duration = Duration::from_secs(30);
/// No display, graphics card or sound device is needed: the picture goes to the browser.
const NO_DEVICES: [(&str, &str); 4] = [("SDL_VIDEO_DRIVER", "dummy"), ("ALSOFT_DRIVERS", "null"), ("DISPLAY", ""), ("WAYLAND_DISPLAY", "")];
/// All that the game gets of our environment. Anything else could change how Java runs, or tell mods too much.
const PASSED_ON: [&str; 6] = ["PATH", "HOME", "USER", "TZ", "XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"];
const LONGEST_LINE: u64 = 64 << 10;
const MOST_REPORT: u64 = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

/// The game's part of the status.
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub state: State,
    pub since: u64,
    pub memory_bytes: u64,
    pub watched: bool,
    pub crash: Option<Crash>,
}

/// A process that lives.
#[derive(Clone)]
pub struct Run {
    pid: Pid,
    /// Becomes true, or loses its sender, when the game is gone.
    ended: watch::Receiver<bool>,
    /// What it was started with, to notice changes since.
    signature: String,
}

impl Game {
    pub fn new() -> Self {
        Self { state: State::Stopped, since: now(), memory_bytes: 0, watched: false, crash: None }
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state, State::Starting | State::Running | State::Stopping)
    }

    fn enter(&mut self, state: State) {
        (self.state, self.since) = (state, now());
    }
}

/// Everything the command line needs.
struct Launch<'a> {
    minecraft: &'a Path,
    game: &'a Path,
    natives: &'a Path,
    mod_jar: &'a Path,
    socket: &'a Path,
    installed: &'a Installed,
    values: &'a Values,
    login: &'a Login,
}

impl Launch<'_> {
    /// Java's own arguments, which every user of the server can see.
    fn java(&self) -> Result<Vec<String>> {
        let mut args = vec![format!("-Xmx{}M", self.values.heap_mb), "-XX:+UseCompactObjectHeaders".into(), "--sun-misc-unsafe-memory-access=allow".into()];
        let fill = |arg: &String| {
            let arg = arg.replace("${natives_directory}", &self.natives.to_string_lossy());
            arg.replace("${launcher_name}", "web-launcher").replace("${launcher_version}", env!("CARGO_PKG_VERSION"))
        };
        args.extend(self.installed.jvm_args.iter().map(fill));
        args.extend([
            format!("-Dfabric.addMods={}", self.mod_jar.display()),
            format!("-Dweblauncher.socket={}", self.socket.display()),
            // Java's crash reports, memory dumps and statistics hold the command line, and with it the token.
            format!("-XX:ErrorFile={}", self.game.join("crash-reports/hs_err_pid%p.log").display()),
            "-XX:-CreateCoredumpOnCrash".into(),
            "-XX:-UsePerfData".into(),
        ]);
        args.extend(split_args(&self.values.java_args)?);
        let classpath: Vec<_> = self.installed.classpath.iter().map(|p| self.minecraft.join(p).display().to_string()).collect();
        args.extend(["-cp".into(), classpath.join(":")]);
        Ok(args)
    }

    /// The game's arguments, in the form of Java's argument files. They go through a pipe, so that nobody sees the token.
    fn game(&self) -> String {
        let (dir, assets) = (self.game.display().to_string(), self.minecraft.join("assets").display().to_string());
        let (width, height) = (self.values.width.to_string(), self.values.height.to_string());
        let tokens = self.login.tokens.as_ref();
        let mut args = vec![self.installed.main_class.as_str()];
        args.extend(["--username", &self.login.name, "--uuid", &self.login.uuid, "--accessToken", tokens.map_or("0", |t| &t.access)]);
        args.extend(["--version", VERSION, "--versionType", "release", "--gameDir", &dir, "--assetsDir", &assets, "--assetIndex", &self.installed.asset_index]);
        args.extend(["--width", &width, "--height", &height]);
        if let Some(tokens) = tokens {
            args.extend(["--xuid", &tokens.xuid, "--clientId", &self.values.microsoft_client_id]);
        }
        if self.login.kind == Kind::Test {
            args.push("--disableMultiplayer");
        }
        args.iter().map(|a| format!("\"{}\"\n", a.replace('\\', "\\\\").replace('"', "\\\""))).collect()
    }
}

fn environment() -> Vec<(OsString, OsString)> {
    let mut all: Vec<(OsString, OsString)> = PASSED_ON.iter().filter_map(|name| Some((name.into(), std::env::var_os(name)?))).collect();
    // A system service does not know its user's own systemd unless told.
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        let runtime = PathBuf::from(format!("/run/user/{}", geteuid().as_raw()));
        if runtime.is_dir() {
            all.push(("XDG_RUNTIME_DIR".into(), runtime.into()));
        }
    }
    // Without a UTF-8 locale, worlds and files with other letters in their names break.
    all.push(("LC_ALL".into(), "C.UTF-8".into()));
    all.extend(NO_DEVICES.map(|(name, value)| (name.into(), value.into())));
    all
}

/// The start of a command that limits the memory of what follows, where systemd lets us.
async fn cap(limit_mb: u32) -> Option<Vec<String>> {
    let mut command: Vec<String> = vec!["systemd-run".into()];
    if !geteuid().is_root() {
        command.push("--user".into());
    }
    let memory = format!("MemoryMax={limit_mb}M");
    command.extend(["--scope", "-q", "-p", &memory, "-p", "MemorySwapMax=0", "--"].map(str::to_owned));
    let mut probe = tokio::process::Command::new(&command[0]);
    probe.args(&command[1..]).arg("true").env_clear().envs(environment()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let works = tokio::time::timeout(Duration::from_secs(5), probe.status()).await;
    matches!(works, Ok(Ok(status)) if status.success()).then_some(command)
}

/// A started game: its process, what it prints, and how it ends.
struct Started {
    pid: Pid,
    output: PipeReader,
    exit: oneshot::Receiver<io::Result<ExitStatus>>,
}

/// Starts Java, inside the limit if there is one. The limiter becomes Java, so that the process is the same.
async fn spawn(cap: Option<Vec<String>>, java: &Path, args: Vec<String>, piped: String, dir: &Path) -> io::Result<Started> {
    let (output, writer) = io::pipe()?;
    let mut words: Vec<OsString> = cap.into_iter().flatten().map(OsString::from).collect();
    words.push(java.into());
    let mut command = Command::new(&words[0]);
    command.args(&words[1..]).args(args).arg("@/dev/stdin").current_dir(dir).env_clear().envs(environment());
    command.stdin(Stdio::piped()).stderr(writer.try_clone()?).stdout(writer);
    command.process_group(0); // Ctrl+C is for Web Launcher, which then stops the game properly
    // SAFETY: only makes one system call.
    unsafe {
        // Without Web Launcher nobody could see or stop the game, so it saves and ends too.
        command.pre_exec(|| Ok(set_parent_process_death_signal(Some(Signal::TERM))?));
    }
    let ((started, pid), (over, exit)) = (oneshot::channel(), oneshot::channel());
    // The signal comes when the thread that started the game ends, so that has to be one that waits for it.
    std::thread::Builder::new().name("game".into()).spawn(move || {
        let child = command.spawn();
        drop(command); // closes our end of the output
        match child {
            Ok(mut child) => {
                let _ = started.send(Ok(child.id()));
                // An error here means that Java is gone already; its output says why.
                let _ = child.stdin.take().map(|mut stdin| stdin.write_all(piped.as_bytes()));
                let exit = child.wait();
                // What a mod started ends with the game.
                let _ = Pid::from_raw(child.id() as i32).map(|group| kill_process_group(group, Signal::KILL));
                let _ = over.send(exit);
            }
            Err(e) => {
                let _ = started.send(Err(e));
            }
        }
    })?;
    let lost = || io::Error::other("the game could not be started");
    let pid = pid.await.map_err(|_| lost())??;
    Ok(Started { pid: Pid::from_raw(pid as i32).ok_or_else(lost)?, output, exit })
}

/// Whether a file has this text in it. Reads little at once.
fn holds(path: &Path, text: &str) -> io::Result<bool> {
    let (file, mut window, text) = (File::open(path)?, Vec::new(), text.as_bytes());
    loop {
        if (&file).take(64 << 10).read_to_end(&mut window)? == 0 {
            return Ok(false);
        }
        if window.windows(text.len()).any(|w| w == text) {
            return Ok(true);
        }
        // It may have begun at the end of this piece.
        window.drain(..window.len().saturating_sub(text.len() - 1));
    }
}

/// Reports and logs written since the game started. Takes the token out of all of them, and returns the report to show.
fn collect_reports(game: &Path, since: SystemTime, secret: Option<&str>) -> Option<String> {
    let mut reports = Vec::new();
    for folder in ["crash-reports", "logs"] {
        for entry in fs::read_dir(game.join(folder)).into_iter().flatten().flatten() {
            let (path, meta) = (entry.path(), entry.metadata());
            let Some(modified) = meta.ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()) else { continue };
            if modified < since || path.extension().is_some_and(|e| e == "gz") {
                continue;
            }
            // Read whole only if needed: after some days a log can be larger than the server's memory.
            if secret.is_some_and(|s| holds(&path, s).unwrap_or(false)) {
                let _ = fs::read(&path).and_then(|bytes| store::write_bytes(&path, redact(&String::from_utf8_lossy(&bytes), secret).as_bytes()));
            }
            if folder == "crash-reports" {
                reports.push((modified, path));
            }
        }
    }
    let (_, newest) = reports.into_iter().max_by_key(|(modified, _)| *modified)?;
    let mut bytes = Vec::new();
    File::open(newest).ok()?.take(MOST_REPORT).read_to_end(&mut bytes).ok()?;
    Some(redact(&String::from_utf8_lossy(&bytes), secret))
}

impl Launcher {
    /// What the next start depends on. If it differs from what the running game started with, a restart is needed.
    fn signature(&self) -> Result<String> {
        let settings = self.settings.lock().unwrap().signature();
        let account = self.accounts.selected().map(|a| a.id);
        Ok(format!("{settings} {account:?} {}", self.mods.signature()?))
    }

    /// Looks again whether the running game is out of date. Called after every change of mods, settings and accounts.
    pub(crate) async fn check_restart(self: &Arc<Self>) {
        let own = self.clone();
        let now = blocking(move || own.signature()).await;
        self.change(|state| state.restart_needed = now.is_ok_and(|now| state.run.as_ref().is_some_and(|run| run.signature != now)));
    }

    pub(crate) async fn start(self: &Arc<Self>) -> Result<()> {
        let own = self.clone();
        finish(async move { own.start_now().await }).await
    }

    async fn start_now(self: Arc<Self>) -> Result<()> {
        let _turn = self.turn.lock().await;
        let earlier = {
            let mut state = self.state.lock().unwrap();
            if state.closing {
                return Err(Problem::conflict("Web Launcher is shutting down."));
            }
            if state.install.is_running() {
                return Err(Problem::conflict("Wait until the installation is finished."));
            }
            if state.game.is_active() {
                return Err(Problem::conflict("The game is already running."));
            }
            let earlier = state.game.clone();
            state.game.enter(State::Starting);
            state.game.crash = None;
            earlier
        };
        self.changed();
        let result = self.launch().await;
        if let Err(problem) = &result {
            self.say(Level::Error, &problem.text);
            self.change(|state| state.game = Game { watched: state.game.watched, ..earlier });
        }
        result
    }

    async fn launch(self: &Arc<Self>) -> Result<()> {
        let (own, minecraft) = (self.clone(), self.minecraft.clone());
        let installed = blocking(move || Installed::load(&minecraft).map(|i| (i.is_whole(&minecraft), i))).await;
        let installed = match installed {
            Some((true, installed)) => {
                self.log.lock().unwrap().restart();
                self.update_first(installed).await
            }
            Some((false, _)) => {
                self.change(|state| state.install.fail("Some of the game's files are missing or damaged. Repair the installation."));
                return Err(Problem::conflict("Some of the game's files are missing or damaged. Repair the installation first."));
            }
            None => return Err(Problem::conflict("Install the game first.")),
        };
        let client_id = self.settings.lock().unwrap().values().microsoft_client_id;
        let login = self.accounts.login(&self.net, &client_id, |note| self.say(Level::Warn, note)).await?;
        let secret = login.tokens.as_ref().map(|t| t.access.clone());
        self.log.lock().unwrap().hide(secret.clone());

        let natives = self.minecraft.join("natives");
        let mod_jar = self.data.join("weblauncher.jar");
        let (values, signature) = {
            let (natives, mod_jar) = (natives.clone(), mod_jar.clone());
            blocking(move || {
                store::write_bytes(&mod_jar, own.mod_jar)?;
                // The places the game's libraries unpack to, as /tmp is often too small or does not allow programs.
                for folder in ["java", "jna", "lwjgl", "netty"] {
                    fs::create_dir_all(natives.join(folder))?;
                }
                fs::create_dir_all(own.game.join("crash-reports"))?;
                let values = {
                    let mut settings = own.settings.lock().unwrap();
                    settings.apply_options()?;
                    settings.values()
                };
                Ok::<_, Problem>((values, own.signature()?))
            })
            .await?
        };

        let launch = Launch { minecraft: &self.minecraft, game: &self.game, natives: &natives, mod_jar: &mod_jar, socket: &self.socket, installed: &installed, values: &values, login: &login };
        let cap = cap(values.heap_mb + BESIDE_HEAP_MB).await;
        let limit = cap.is_some().then_some(u64::from(values.heap_mb + BESIDE_HEAP_MB) << 20);
        self.say(Level::Info, &format!("Starting Minecraft {VERSION} with Fabric Loader {} as {}, with {} MB of memory.", installed.loader, login.name, values.heap_mb));
        if geteuid().is_root() {
            self.say(Level::Warn, "Web Launcher runs as root, and so do the game and all mods. Run it as a user of its own.");
        }
        if limit.is_none() {
            self.say(Level::Warn, "systemd cannot limit the game's memory here. If the server runs out of memory, other programs may suffer.");
        }
        let free = fs::read_to_string("/proc/meminfo").ok().and_then(|m| kilobytes(&m, "MemAvailable"));
        if free.is_some_and(|free| free >> 20 < u64::from(values.heap_mb) + 256) {
            self.say(Level::Warn, "Little memory is free on this server. The game may be stopped, or slow down everything else.");
        }

        let began = SystemTime::now();
        let java = self.minecraft.join(&installed.java);
        // The limiter would only say that Java failed, not why.
        let started = match File::open(&java) {
            Ok(_) => spawn(cap, &java, launch.java()?, launch.game(), &self.game).await,
            Err(e) => Err(e),
        };
        let Started { pid, output, exit } = match started {
            Ok(started) => started,
            Err(e) => {
                self.change(|state| {
                    state.game.enter(State::Crashed);
                    state.game.crash = Some(crash::no_java(&e));
                });
                return Ok(());
            }
        };
        let (over, ended) = watch::channel(false);
        self.change(|state| {
            state.run = Some(Run { pid, ended, signature });
            state.restart_needed = false;
        });
        let (done, reading) = oneshot::channel();
        // A thread of its own: a program that got away from the game could keep the output open, and a runtime waits for its threads.
        let own = self.clone();
        let _ = std::thread::Builder::new().name("output".into()).spawn(move || own.read_output(output, done));
        let own = self.clone();
        tokio::spawn(async move {
            own.watch(pid, exit, reading, began, secret, limit).await;
            let _ = over.send(true);
        });
        Ok(())
    }

    /// Puts the game's output into the log until it ends, or until nobody waits for `done` any more.
    fn read_output(&self, output: impl Read, done: oneshot::Sender<()>) {
        let (mut output, mut line) = (BufReader::new(output), Vec::new());
        while output.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line).is_ok_and(|n| n > 0) && !done.is_closed() {
            let text = String::from_utf8_lossy(&line);
            let text = text.trim_end();
            self.log.lock().unwrap().game(text);
            // Sound comes last while loading, right before the title screen.
            if text.contains("Sound engine started") || text.contains("Error starting SoundSystem") {
                self.loaded();
            } else {
                self.changed();
            }
            line.clear();
        }
        let _ = done.send(());
    }

    fn loaded(&self) {
        self.change(|state| {
            if state.game.state == State::Starting {
                state.game.enter(State::Running);
            }
        });
    }

    /// Follows the game until it is gone, and finds out why it went.
    async fn watch(&self, pid: Pid, mut exit: oneshot::Receiver<io::Result<ExitStatus>>, reading: oneshot::Receiver<()>, began: SystemTime, secret: Option<String>, limit: Option<u64>) {
        let status = format!("/proc/{}/status", pid.as_raw_nonzero());
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        let mut full = false;
        let exit = loop {
            tokio::select! {
                exit = &mut exit => break exit.unwrap_or_else(|_| Err(io::Error::other("the game was lost"))),
                _ = tick.tick() => {
                    let memory = fs::read_to_string(&status).ok().and_then(|s| kilobytes(&s, "VmRSS")).unwrap_or(0);
                    self.change(|state| state.game.memory_bytes = memory);
                    full = limit.is_some_and(|limit| memory > limit / 10 * 9);
                    // A mod may have changed what the log says.
                    if began.elapsed().is_ok_and(|t| t > Duration::from_secs(240)) {
                        self.loaded();
                    }
                }
            }
        };
        // Its last words may still be on their way. A program it started could keep the pipe open for ever.
        let _ = tokio::time::timeout(Duration::from_secs(3), reading).await;
        let game = self.game.clone();
        let report = blocking(move || collect_reports(&game, began, secret.as_deref())).await;
        let before = self.state.lock().unwrap().game.state;
        let crash = match exit {
            _ if before == State::Stopping => None,
            // Someone else asked it to end, such as the system when it shuts down.
            Ok(exit) if exit.code() == Some(143) || exit.signal() == Some(15) => None,
            Ok(exit) if exit.success() && before == State::Running && report.is_none() => None,
            Ok(exit) => {
                let log = self.log.lock().unwrap().texts();
                let mods = self.mods.clone();
                Some(blocking(move || crash::explain(&Evidence { exit, log, report, full, mods: mods.scan().unwrap_or_default() })).await)
            }
            Err(e) => Some(crash::no_java(&e)),
        };
        match &crash {
            Some(crash) => self.say(Level::Error, &format!("{}. {}", crash.title, crash.advice)),
            None => self.say(Level::Info, "The game has ended."),
        }
        self.change(|state| {
            state.game.enter(if crash.is_some() { State::Crashed } else { State::Stopped });
            (state.game.crash, state.run, state.game.memory_bytes) = (crash, None, 0);
            state.restart_needed = false;
        });
    }

    /// Asks the game to save and close, and makes it after a while. Returns at once; what is returned waits for the end.
    pub(crate) async fn stop(self: &Arc<Self>, patience: Duration) -> Option<impl Future<Output = ()> + use<>> {
        let _turn = self.turn.lock().await; // a start under way has a process afterwards
        let run = {
            let mut state = self.state.lock().unwrap();
            let run = state.run.clone()?;
            state.game.enter(State::Stopping);
            run
        };
        self.changed();
        self.say(Level::Info, if patience.is_zero() { "Killing the game." } else { "Asking the game to save and close." });
        let _ = kill_process(run.pid, if patience.is_zero() { Signal::KILL } else { Signal::TERM });
        let (own, mut ended) = (self.clone(), run.ended);
        let end = tokio::spawn(async move {
            if tokio::time::timeout(patience, ended.wait_for(|e| *e)).await.is_err() && !patience.is_zero() {
                own.say(Level::Warn, "The game did not close in time and is killed.");
                let _ = kill_process(run.pid, Signal::KILL);
            }
            let _ = ended.wait_for(|e| *e).await;
        });
        Some(async {
            let _ = end.await;
        })
    }

    pub(crate) async fn stop_politely(self: &Arc<Self>) -> Result<()> {
        self.stop(PATIENCE).await.map(drop).ok_or_else(|| Problem::conflict("The game is not running."))
    }

    /// Stops the game cleanly, and everything else that is under way. The event streams end, so that a server can close.
    pub async fn shutdown(self: &Arc<Self>) {
        self.change(|state| state.closing = true);
        self.cancel_install().await;
        if let Some(end) = self.stop(PATIENCE).await {
            end.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::microsoft::{Player, Tokens};
    use crate::net::Endpoints;
    use crate::testing::{Folder, endpoints};
    use crate::{Config, InstallState};
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    /// A launcher whose Java is a shell script.
    fn launcher(folder: &Folder, java: &str, at: Endpoints) -> Arc<Launcher> {
        let minecraft = folder.0.join("minecraft");
        fs::create_dir_all(&minecraft).unwrap();
        fs::write(minecraft.join("java"), format!("#!/bin/sh\n{java}\n")).unwrap();
        fs::set_permissions(minecraft.join("java"), fs::Permissions::from_mode(0o755)).unwrap();
        let installed = serde_json::json!({"loader": "0.20.1", "java": "java", "javaMajor": 25, "classpath": [], "mainClass": "Main", "jvmArgs": [], "assetIndex": "1", "files": []});
        fs::write(minecraft.join("installed.json"), installed.to_string()).unwrap();
        let config = Config { data: folder.0.clone(), socket: folder.0.join("game.sock"), mod_jar: b"jar", test_account: true, microsoft_client_id: None, offline_only: false };
        Launcher::open_with(config, at).unwrap()
    }

    async fn until(launcher: &Launcher, what: impl Fn(&Game) -> bool) -> Game {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let game = launcher.status().game;
            if what(&game) {
                return game;
            }
            assert!(Instant::now() < end, "still {:?}", game.state);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn log(launcher: &Launcher) -> String {
        launcher.log.lock().unwrap().texts().join("\n")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn starts_once_and_stops() {
        let folder = Folder::new();
        let launcher = launcher(&folder, "trap '' TERM; echo ready; while :; do sleep 0.1; done", endpoints("http://127.0.0.1:1"));
        let (one, two) = tokio::join!(launcher.start(), launcher.start());
        assert_eq!(one.is_ok() as u32 + two.is_ok() as u32, 1);
        assert!(launcher.begin_install().await.is_err(), "no repair under a running game");
        while !log(&launcher).contains("ready") {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // It ignores the question, so it has to be killed.
        launcher.stop(Duration::from_millis(300)).await.unwrap().await;
        assert!(launcher.status().game.state == State::Stopped && log(&launcher).contains("is killed"));

        // A stop that comes while it starts waits for the start, and then works.
        let (started, stopped) = tokio::join!(launcher.start(), async {
            until(&launcher, |g| g.state == State::Starting).await;
            launcher.stop(Duration::ZERO).await
        });
        started.unwrap();
        stopped.unwrap().await;
        assert_eq!(launcher.status().game.state, State::Stopped);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn hides_the_token() {
        let folder = Folder::new();
        let launcher = launcher(&folder, "echo args \"$@\"; cat > said; cat said; cp said logs/latest.log; cp said crash-reports/crash.txt; exit 1", endpoints("http://127.0.0.1:1"));
        fs::create_dir_all(folder.0.join("game/logs")).unwrap();
        let tokens = Tokens { refresh: "SECRET-refresh".into(), access: "SECRET-access".into(), obtained: now(), expires: now() + 86_400_000, xuid: "1".into() };
        launcher.accounts.signed_in(Player { name: "Owner".into(), uuid: "u".into(), tokens }).unwrap();
        launcher.start().await.unwrap();
        let game = until(&launcher, |g| g.state == State::Crashed).await;
        assert!(game.crash.unwrap().report.contains("[hidden]"));
        assert!(log(&launcher).contains("[hidden]"));
        assert!(!serde_json::to_string(&launcher.status()).unwrap().contains("SECRET") && !log(&launcher).contains("SECRET"));
        for file in ["logs/latest.log", "crash-reports/crash.txt"] {
            let text = fs::read_to_string(folder.0.join("game").join(file)).unwrap();
            assert!(text.contains("[hidden]") && !text.contains("SECRET"), "{file}");
        }
    }

    #[test]
    fn nothing_the_game_started_is_left() {
        let folder = Folder::new();
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let children = runtime.block_on(async {
            let launcher = launcher(&folder, "sleep 25 & echo child $!; setsid sleep 25 & echo child $!; exit 0", endpoints("http://127.0.0.1:1"));
            launcher.start().await.unwrap();
            until(&launcher, |g| g.state == State::Crashed).await;
            log(&launcher).lines().filter_map(|l| l.strip_prefix("child ")?.parse().ok()).collect::<Vec<i32>>()
        });
        let alive = |pid: i32| fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "));
        let (began, first) = (Instant::now(), alive(children[0]));
        drop(runtime);
        let (waited, _) = (began.elapsed(), kill_process(Pid::from_raw(children[1]).unwrap(), Signal::KILL));
        assert!(!first, "a child of the game lives on");
        assert!(waited < Duration::from_secs(5), "a program that got away keeps Web Launcher from closing: {waited:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_abandoned_cancel_still_cancels() {
        let folder = Folder::new();
        // Answers never, as a dead connection does.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let launcher = launcher(&folder, "", endpoints(&format!("http://{}", silent.local_addr().unwrap())));
        launcher.begin_install().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The browser hangs up at the first chance.
        {
            let mut cancel = Box::pin(launcher.cancel_install());
            let _ = std::future::poll_fn(|c| std::task::Poll::Ready(cancel.as_mut().poll(c))).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(launcher.status().install.state == InstallState::Ready, "the installation is stuck");
    }

    #[test]
    fn cleans_only_what_holds_the_secret() {
        let folder = Folder::new();
        fs::create_dir_all(folder.0.join("logs")).unwrap();
        let file = folder.0.join("logs/latest.log");
        // Across the border of what is read at once.
        for before in [0, (64 << 10) - 3, (128 << 10) - 5] {
            fs::write(&file, format!("{}SECRET\u{e9}", "x".repeat(before))).unwrap();
            collect_reports(&folder.0, SystemTime::UNIX_EPOCH, Some("SECRET"));
            assert_eq!(fs::read_to_string(&file).unwrap(), format!("{}[hidden]\u{e9}", "x".repeat(before)));
        }
    }
}
