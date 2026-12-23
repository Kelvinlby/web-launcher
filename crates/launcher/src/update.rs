//! Finds out whether Mojang has changed the files of the installed version, which it does to fix them without a new
//! version. Asking costs next to nothing: its servers answer "unchanged" to someone who names what they have seen.
use crate::install::{Installed, VERSION};
use crate::net::Net;
use crate::problem::Result;
use crate::store;
use serde::{Deserialize, Serialize};
use std::path::Path;

const SEEN: &str = "seen.json";

/// One of Mojang's lists as it was last time: the server's tag for it, and the hash in it that matters to us.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Seen {
    tag: Option<String>,
    sha1: String,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Lists {
    #[serde(default)]
    version: Seen,
    /// Of the Java component of this name.
    #[serde(default)]
    java: Seen,
    #[serde(default)]
    component: String,
}

async fn look(net: &Net, url: &str, seen: &mut Seen, tries: u32, sha1: impl FnOnce(&[u8]) -> Result<String>) -> Result<()> {
    if let Some((tag, bytes)) = net.newer(url, seen.tag.as_deref(), tries).await? {
        *seen = Seen { sha1: sha1(&bytes)?, tag };
    }
    Ok(())
}

/// Whether Mojang now offers other files than those installed.
pub async fn is_there(net: &Net, root: &Path, installed: &Installed, tries: u32) -> Result<bool> {
    let file = root.join(SEEN);
    let before: Lists = store::read(&file).unwrap_or_default();
    let mut lists = before.clone();
    let component = installed.component();
    if lists.component != component {
        (lists.component, lists.java) = (component.to_owned(), Seen::default());
    }
    let (version, java) = tokio::join!(
        look(net, &net.at.versions, &mut lists.version, tries, |bytes| crate::install::version_in(bytes).map(|v| v.sha1)),
        look(net, &net.at.java, &mut lists.java, tries, |bytes| crate::install::java_in(bytes, component).map(|m| m.sha1)),
    );
    if lists != before {
        store::write(&file, &lists)?;
    }
    version?;
    java?;
    Ok(!installed.is_of(&lists.version.sha1, &lists.java.sha1))
}

/// What the page is told.
#[derive(Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    /// There is one, which waits for the game to end.
    pub waiting: bool,
    /// When Mojang was last asked, and answered.
    pub checked: Option<u64>,
    /// Why asking or updating last failed.
    pub error: Option<String>,
}

impl Update {
    pub fn asked(&mut self, waiting: bool) {
        *self = Self { waiting, checked: Some(store::now()), error: None };
    }
}

/// For the log.
pub fn describe(bytes: u64) -> String {
    format!("Mojang has changed files of Minecraft {VERSION}. {} are new.", if bytes < 1 << 20 { format!("{} KB", bytes.div_ceil(1 << 10)) } else { format!("{:.1} MB", bytes as f64 / 1e6) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::State;
    use crate::testing::{Folder, endpoints, serve};
    use crate::{Config, Launcher};
    use axum::extract::{Path as At, State as With};
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use serde_json::json;
    use sha1::{Digest, Sha1};
    use sha2::Sha512;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Mojang and Fabric in small. Keeps what was asked for: an address, and whether the answer was "unchanged".
    #[derive(Clone, Default)]
    struct Mojang(Arc<Mutex<(HashMap<String, Vec<u8>>, Vec<String>, String)>>);

    fn sha1(bytes: &[u8]) -> String {
        store::hex(&Sha1::digest(bytes))
    }

    impl Mojang {
        /// Offers the version with a font library of the given build, and Fabric with a loader of the given version.
        fn offer(&self, font: &str, loader: &str) {
            let mut inner = self.0.lock().unwrap();
            let url = inner.2.clone();
            let files = &mut inner.0;
            let mut put = |path: String, bytes: Vec<u8>| {
                let remote = json!({"url": format!("{url}/{path}"), "sha1": sha1(&bytes), "size": bytes.len()});
                files.insert(path, bytes);
                remote
            };
            let with = |mut remote: serde_json::Value, key: &str, value: &str| {
                remote[key] = value.into();
                remote
            };
            let asset = b"a sound".to_vec();
            let hash = sha1(&asset);
            put(format!("assets/{}/{hash}", &hash[..2]), asset);
            let index = put("index.json".into(), json!({"objects": {"sound": {"hash": hash, "size": 7}}}).to_string().into());
            let client = put("client.jar".into(), b"the game".to_vec());
            let library = |name: &str, remote: serde_json::Value, path: String| json!({"name": name, "downloads": {"artifact": with(remote, "path", &path)}});
            let font_file = put(format!("font-{font}.jar"), format!("font {font}").into());
            let version = json!({
                "arguments": {"jvm": []}, "assetIndex": with(index, "id", "1"), "downloads": {"client": client},
                "javaVersion": {"component": "jre", "majorVersion": 25},
                "libraries": [library(&format!("org.lwjgl:font:{font}"), font_file, format!("org/lwjgl/font/{font}/font-{font}.jar"))],
            });
            let version = put("version.json".into(), version.to_string().into());
            put("versions.json".into(), json!({"versions": [with(version, "id", VERSION)]}).to_string().into());
            let java = put("bin/java".into(), b"#!/bin/sh\ntrap 'exit 0' TERM; while :; do sleep 0.05; done\n".to_vec());
            let runtime = put("runtime.json".into(), json!({"files": {"bin/java": {"type": "file", "executable": true, "downloads": {"raw": java}}}}).to_string().into());
            put("java.json".into(), json!({"linux": {"jre": [{"manifest": runtime}]}}).to_string().into());
            let loaders = [loader, "0.20.1"].map(|v| json!({"loader": {"version": v, "stable": true}}));
            put(format!("fabric/v2/versions/loader/{VERSION}"), json!(loaders).to_string().into());
            for v in [loader, "0.20.1"] {
                let jar = format!("loader {v}").into_bytes();
                let sha512 = store::hex(&Sha512::digest(&jar));
                let profile = json!({"mainClass": "Main", "libraries": [{"name": format!("net.fabricmc:loader:{v}"), "url": format!("{url}/maven"), "sha512": sha512, "size": jar.len()}]});
                put(format!("maven/net/fabricmc/loader/{v}/loader-{v}.jar"), jar);
                put(format!("fabric/v2/versions/loader/{VERSION}/{v}/profile/json"), profile.to_string().into());
            }
        }

        /// What was asked for since the last time.
        fn asked(&self) -> Vec<String> {
            let mut asked = std::mem::take(&mut self.0.lock().unwrap().1);
            asked.sort();
            asked
        }
    }

    async fn answer(With(mojang): With<Mojang>, At(path): At<String>, headers: HeaderMap) -> Response {
        let mut inner = mojang.0.lock().unwrap();
        let Some(bytes) = inner.0.get(&path).cloned() else { return StatusCode::NOT_FOUND.into_response() };
        let tag = sha1(&bytes);
        let same = headers.get(header::IF_NONE_MATCH).is_some_and(|t| t.as_bytes() == tag.as_bytes());
        inner.1.push(if same { format!("{path} unchanged") } else { path });
        if same { StatusCode::NOT_MODIFIED.into_response() } else { ([(header::ETAG, tag)], bytes).into_response() }
    }

    async fn until(launcher: &Launcher, what: &str, holds: impl Fn(&crate::Status) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !holds(&launcher.status()) {
            assert!(Instant::now() < end, "never came: {what}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    const NOTHING: [&str; 2] = ["java.json unchanged", "versions.json unchanged"];

    async fn installed(folder: &Folder) -> (Mojang, Arc<Launcher>) {
        let mojang = Mojang::default();
        let url = serve(axum::Router::new().route("/{*path}", axum::routing::get(answer)).with_state(mojang.clone())).await;
        mojang.0.lock().unwrap().2 = url.clone();
        mojang.offer("1", "0.20.1");
        let config = Config { data: folder.0.clone(), socket: folder.0.join("s"), mod_jar: b"jar", test_account: true, microsoft_client_id: None, offline_only: false };
        let launcher = Launcher::open_with(config, endpoints(&url)).unwrap();
        launcher.begin_install().await.unwrap();
        until(&launcher, "the installation", |s| s.install.state == crate::InstallState::Ready).await;
        // The first question ever has nothing to compare with.
        launcher.look_for_update().await;
        mojang.asked();
        (mojang, launcher)
    }

    /// The builds of the font library that are there.
    fn fonts(folder: &Folder) -> Vec<String> {
        let list = std::fs::read_dir(folder.0.join("minecraft/libraries/org/lwjgl/font")).unwrap();
        list.map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|v| folder.0.join(format!("minecraft/libraries/org/lwjgl/font/{v}/font-{v}.jar")).exists()).collect()
    }

    async fn play(launcher: &Arc<Launcher>) {
        launcher.start().await.unwrap();
        until(launcher, "the game", |s| s.game.is_active()).await;
    }

    async fn end(launcher: &Arc<Launcher>) {
        launcher.stop(Duration::from_secs(5)).await.unwrap().await;
        assert!(launcher.status().game.state == State::Stopped);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn downloads_nothing_while_nothing_changes() {
        let folder = Folder::new();
        let (mojang, launcher) = installed(&folder).await;
        for _ in 0..3 {
            play(&launcher).await;
            assert_eq!(mojang.asked(), NOTHING);
            end(&launcher).await;
        }
        launcher.look_for_update().await;
        assert_eq!(mojang.asked(), NOTHING);
        assert!(launcher.status().update.checked.is_some());
        // A newer loader is no change of Mojang's.
        mojang.offer("1", "0.99.0");
        play(&launcher).await;
        assert_eq!(mojang.asked(), NOTHING);
        end(&launcher).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_start_takes_what_changed_and_only_that() {
        let folder = Folder::new();
        let (mojang, launcher) = installed(&folder).await;
        mojang.offer("2-fixed", "0.99.0");
        play(&launcher).await;
        let files: Vec<_> = mojang.asked().into_iter().filter(|p| p.ends_with(".jar") || p.starts_with("assets") || p == "bin/java").collect();
        assert_eq!(files, ["font-2-fixed.jar"]);
        assert_eq!(fonts(&folder), ["2-fixed"]);
        let status = launcher.status();
        assert_eq!((status.loader.as_deref(), status.install.updating, status.update.waiting), (Some("0.20.1"), false, false));
        assert!(launcher.log.lock().unwrap().texts().join("\n").contains("Mojang has changed files"));
        end(&launcher).await;
        play(&launcher).await;
        assert_eq!(mojang.asked(), NOTHING);
        end(&launcher).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_running_game_is_left_alone() {
        let folder = Folder::new();
        let (mojang, launcher) = installed(&folder).await;
        play(&launcher).await;
        mojang.offer("2", "0.20.1");
        launcher.look_for_update().await;
        assert!(launcher.status().update.waiting && fonts(&folder) == ["1"]);
        end(&launcher).await;
        // With no game, the next look is enough.
        launcher.look_for_update().await;
        until(&launcher, "the update", |s| !s.install.updating && !s.update.waiting && s.install.state == crate::InstallState::Ready).await;
        assert_eq!(fonts(&folder), ["2"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn plays_on_when_an_update_fails() {
        let folder = Folder::new();
        let (mojang, launcher) = installed(&folder).await;
        mojang.offer("2", "0.20.1");
        mojang.0.lock().unwrap().0.remove("font-2.jar");
        play(&launcher).await;
        assert_eq!(fonts(&folder), ["1"]);
        assert!(launcher.status().update.error.is_some() && launcher.status().install.state == crate::InstallState::Ready);
        end(&launcher).await;
        mojang.offer("2", "0.20.1");
        play(&launcher).await;
        assert_eq!(fonts(&folder), ["2"]);
        assert!(launcher.status().update.error.is_none());
        end(&launcher).await;
    }
}
