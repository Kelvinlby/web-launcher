//! The launcher alone, for trying it with curl: no login, no picture. Never for use on a real server.
//!   cargo run --example serve -- DATA_FOLDER WEBLAUNCHER_JAR [PORT]
//! The game connects to DATA_FOLDER/game.sock, where everything it sends is thrown away. Ctrl+C or SIGTERM ends both.
use std::error::Error;
use std::path::PathBuf;
use tokio::net::{TcpListener, UnixListener};
use tokio::signal::unix::{SignalKind, signal};
use wl_launcher::{Config, Launcher};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(data), Some(jar)) = (args.next(), args.next()) else { return Err("usage: serve DATA_FOLDER WEBLAUNCHER_JAR [PORT]".into()) };
    let port: u16 = args.next().map_or(Ok(8790), |p| p.parse())?;
    let socket = PathBuf::from(&data).join("game.sock");
    let launcher = Launcher::open(Config { data: data.into(), socket: socket.clone(), mod_jar: std::fs::read(jar)?.leak(), test_account: true, microsoft_client_id: None, offline_only: false })?;

    let _ = std::fs::remove_file(&socket);
    let games = UnixListener::bind(&socket)?;
    let own = launcher.clone();
    tokio::spawn(async move {
        while let Ok((mut game, _)) = games.accept().await {
            println!("game connected");
            own.set_watched(true);
            let received = tokio::io::copy(&mut game, &mut tokio::io::sink()).await;
            own.set_watched(false);
            println!("game gone after {received:?} bytes");
        }
    });

    let (mut interrupt, mut terminate) = (signal(SignalKind::interrupt())?, signal(SignalKind::terminate())?);
    let own = launcher.clone();
    let stop = async move {
        tokio::select! { _ = interrupt.recv() => {}, _ = terminate.recv() => {} }
        println!("stopping");
        own.shutdown().await;
    };
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    println!("http://127.0.0.1:{port}/api/status");
    Ok(axum::serve(listener, launcher.router()).with_graceful_shutdown(stop).await?)
}
