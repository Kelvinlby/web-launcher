//! What several tests need.
use crate::net::Endpoints;
use crate::store::{hex, random};
use std::path::PathBuf;

/// A folder that goes away with the test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("wl-launcher-{}", hex(&random::<6>())));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Serves a router on this machine and says where.
pub async fn serve(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

/// Every service at one place.
pub fn endpoints(url: &str) -> Endpoints {
    let at = |path: &str| format!("{url}{path}");
    Endpoints {
        versions: at("/versions.json"),
        java: at("/java.json"),
        assets: at("/assets"),
        fabric: at("/fabric"),
        modrinth: at("/modrinth"),
        modrinth_files: at("/files/"),
        microsoft: at("/microsoft"),
        xbox: at("/xbox"),
        xsts: at("/xsts"),
        minecraft: at("/minecraft"),
    }
}
