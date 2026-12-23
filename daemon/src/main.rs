mod measure;
mod mirror;
mod pace;
mod packer;
mod protocol;
mod rigid;
mod server;
mod session;
mod shaders;

use session::Session;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use wl_auth::Auth;
use wl_launcher::Launcher;

const USAGE: &str = "\
weblauncher serve [--port 8770] [--data DIR] [--host HOST] [--microsoft-client-id ID | --offline-only] [--test-account]
    The launcher, at http://localhost:PORT. DIR defaults to ~/.local/share/web-launcher. --host HOST (or WEB_LAUNCHER_HOST)
    also accepts requests for that hostname behind a reverse proxy such as Tailscale Serve. The client ID is what Microsoft
    sign-in uses unless the settings have another; WEB_LAUNCHER_MICROSOFT_CLIENT_ID does the same. None is built in.
    --offline-only (or WEB_LAUNCHER_OFFLINE_ONLY=1) skips the client ID and disables Microsoft sign-in, so only offline
    accounts can be added. The test account plays singleplayer only, for development.
weblauncher reset-login [--data DIR]
    Removes the password and second factor, so that the owner can be set up again. Worlds, mods and accounts stay.
weblauncher watch [--port 8770] [--socket run/relay.sock] [--delay MS]
    Only shows a game that was started by other means, without a login. The delay is added each way. For development.
weblauncher replay CAPTURE [--port 8770] [--speed 1] [--delay MS]
    Shows a recorded session instead.
weblauncher measure [--socket run/relay.sock | --from CAPTURE] [--report FILE] [--capture FILE] [--out FILE [--check] [--join N]]
    Stands in for the browser and prints what each benchmark scene costs. Can keep the game's stream (--capture) and
    what the browser would get (--out), also as if it joined after N frames.
weblauncher shaders CAPTURE
    Translates every shader in a recorded session and prints the failures.";

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Arguments(Vec<String>);

impl Arguments {
    fn flag(&mut self, name: &str) -> bool {
        let at = self.0.iter().position(|a| a == name);
        at.map(|at| self.0.remove(at)).is_some()
    }

    fn option(&mut self, name: &str) -> Result<Option<String>> {
        let Some(at) = self.0.iter().position(|a| a == name) else { return Ok(None) };
        if at + 1 == self.0.len() {
            return Err(format!("{name} needs a value").into());
        }
        self.0.remove(at);
        Ok(Some(self.0.remove(at)))
    }

    fn number<T: std::str::FromStr>(&mut self, name: &str, default: T) -> Result<T> {
        match self.option(name)? {
            Some(text) => text.parse().map_err(|_| format!("{name} needs a number, not {text}").into()),
            None => Ok(default),
        }
    }

    fn path(&mut self, name: &str) -> Result<Option<PathBuf>> {
        Ok(self.option(name)?.map(PathBuf::from))
    }

    fn next(&mut self, what: &str) -> Result<String> {
        if self.0.is_empty() { Err(format!("missing {what}\n\n{USAGE}").into()) } else { Ok(self.0.remove(0)) }
    }

    fn done(self) -> Result<()> {
        if self.0.is_empty() { Ok(()) } else { Err(format!("unknown arguments: {}\n\n{USAGE}", self.0.join(" ")).into()) }
    }
}

fn data_folder(arguments: &mut Arguments) -> Result<PathBuf> {
    if let Some(path) = arguments.path("--data")? {
        return Ok(std::path::absolute(path)?);
    }
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(".local/share")));
    Ok(base.ok_or("no home folder; use --data")?.join("web-launcher"))
}

/// Binds first of all, so that a daemon that cannot start leaves what a running one uses alone.
fn bind(port: u16) -> Result<TcpListener> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|e| format!("port {port}: {e}"))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()
}

/// Resolves when someone asks the daemon to stop.
async fn asked_to_stop() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return std::future::pending().await };
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
}

fn env_flag(name: &str) -> Result<bool> {
    let Ok(value) = std::env::var(name) else { return Ok(false) };
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "0" | "false" | "no" => Ok(false),
        "1" | "true" | "yes" => Ok(true),
        _ => Err(format!("{name} must be 1/true/yes or 0/false/no, not {value}").into()),
    }
}

fn check_host(host: String) -> Result<Option<String>> {
    let host = host.trim();
    if host.is_empty() {
        return Ok(None);
    }
    if !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.') {
        return Err(format!("--host must be a bare hostname like mc.example.ts.net, not {host}").into());
    }
    Ok(Some(host.to_ascii_lowercase()))
}

fn serve(mut arguments: Arguments) -> Result<()> {
    let port: u16 = arguments.number("--port", 8770)?;
    let data = data_folder(&mut arguments)?;
    let host = arguments.option("--host")?.or_else(|| std::env::var("WEB_LAUNCHER_HOST").ok()).map(check_host).transpose()?.flatten();
    let test_account = arguments.flag("--test-account");
    let offline_only = arguments.flag("--offline-only") || env_flag("WEB_LAUNCHER_OFFLINE_ONLY")?;
    let microsoft_client_id = arguments.option("--microsoft-client-id")?.or_else(|| std::env::var("WEB_LAUNCHER_MICROSOFT_CLIENT_ID").ok());
    if offline_only && microsoft_client_id.as_deref().is_some_and(|id| !id.trim().is_empty()) {
        return Err("--offline-only cannot be used together with --microsoft-client-id".into());
    }
    arguments.done()?;
    let listener = bind(port)?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(data.join("config"))?;
    let socket = data.join("game.sock");
    let session = Session::new(Duration::ZERO);
    session.clone().accept(session::listen(&socket).map_err(|e| format!("{}: {e}", socket.display()))?);
    runtime()?.block_on(async {
        let auth = Auth::open(&data.join("config"))?;
        let launcher = Launcher::open(wl_launcher::Config { data, socket, mod_jar: include_bytes!("../../mod/build/weblauncher.jar"), test_account, microsoft_client_id, offline_only })?;
        let base_url = match &host {
            Some(host) => format!("https://{host}"),
            None => format!("http://localhost:{port}"),
        };
        println!("http://localhost:{port}");
        if host.is_some() {
            println!("{base_url}");
        }
        tokio::spawn(launcher.clone().keep_updated());
        let app = server::app(session.clone(), &auth, launcher.router(), host);
        let (told, login) = (launcher.clone(), auth.clone());
        tokio::spawn(async move {
            let mut shown = None;
            loop {
                let code = login.setup_code(); // a new one after reset-login
                if code != shown {
                    if let Some(code) = &code {
                        println!("Set up your login at {base_url}/#setup={code}");
                    }
                    shown = code;
                }
                told.set_watched(session.watched.load(std::sync::atomic::Ordering::Relaxed));
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        });
        let result = server::serve(app, listener, asked_to_stop()).await;
        println!("stopping");
        launcher.shutdown().await;
        Ok(result?)
    })
}

/// Shows a game started elsewhere, or a capture, with nothing around it.
fn watch(mut arguments: Arguments, replay: Option<PathBuf>) -> Result<()> {
    let port: u16 = arguments.number("--port", 8770)?;
    let delay = Duration::from_millis(arguments.number("--delay", 0)?);
    let speed: f64 = if replay.is_some() { arguments.number("--speed", 1.0)? } else { 1.0 };
    if !(speed > 0.0 && speed.is_finite()) {
        return Err("--speed must be above 0".into());
    }
    let socket = if replay.is_none() { Some(arguments.path("--socket")?.unwrap_or("run/relay.sock".into())) } else { None };
    arguments.done()?;
    let listener = bind(port)?;
    let session = Session::new(delay);
    if let Some(capture) = replay {
        session.clone().replay(capture, speed);
    }
    if let Some(path) = socket {
        session.clone().accept(session::listen(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    println!("http://localhost:{port}/play");
    Ok(runtime()?.block_on(server::serve(server::bare(session), listener, asked_to_stop()))?)
}

fn measure(mut arguments: Arguments) -> Result<()> {
    let (from, socket) = (arguments.path("--from")?, arguments.path("--socket")?);
    let options = measure::Options { report: arguments.path("--report")?, capture: arguments.path("--capture")?, out: arguments.path("--out")?, check: arguments.flag("--check"), join: arguments.option("--join")?.map(|n| n.parse()).transpose()? };
    arguments.done()?;
    match from {
        Some(path) => measure::run(session::open_capture(&path)?, &options)?,
        None => {
            let listener = session::listen(&socket.unwrap_or("run/relay.sock".into()))?;
            measure::run(listener.accept()?.0, &options)?;
        }
    }
    Ok(())
}

fn check_shaders(path: PathBuf) -> Result<()> {
    let (mut source, mut chunk) = (session::open_capture(&path)?, Vec::new());
    let (mut good, mut failed) = (0, 0);
    while protocol::read_chunk(&mut source, &mut chunk)? {
        let mut list = Vec::new();
        protocol::records(&chunk, &mut list)?;
        for pipeline in packer::pipelines(&list)?.into_values() {
            let info: serde_json::Value = serde_json::from_slice(&pipeline.json)?;
            for stage in info["stages"].as_array().into_iter().flatten() {
                if stage["wgsl"].is_string() {
                    good += 1;
                } else {
                    failed += 1;
                    println!("{} {}: {}", info["name"], stage["type"], info["error"]);
                }
            }
        }
    }
    println!("{good} of {} shaders translated", good + failed);
    Ok(())
}

fn run() -> Result<()> {
    let mut arguments = Arguments(std::env::args().skip(1).collect());
    match arguments.next("command")?.as_str() {
        "serve" => serve(arguments),
        "reset-login" => {
            let data = data_folder(&mut arguments)?;
            arguments.done()?;
            Auth::reset(&data.join("config"))?;
            println!("The login is removed. The running daemon prints a new link for setting it up.");
            Ok(())
        }
        "watch" => watch(arguments, None),
        "replay" => {
            let file = arguments.next("capture")?.into();
            watch(arguments, Some(file))
        }
        "measure" => measure(arguments),
        "shaders" => {
            let file = arguments.next("capture")?.into();
            arguments.done()?;
            check_shaders(file)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
