//! Finding, installing and updating mods from Modrinth, for this version of the game and Fabric only.
use crate::download::{Hash, Item, Progress, fetch_all};
use crate::install::VERSION;
use crate::jar;
use crate::mods::{Entry, Mods, Source, Temporary, Update, check_name, encode};
use crate::net::Net;
use crate::problem::{Problem, Result, blocking};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

const PAGE: u32 = 20;
const MOST_ICON: usize = 2 << 20;
/// More dependencies than this cannot be meant.
const MOST_MODS: usize = 100;

#[derive(Clone, Debug, Deserialize)]
struct Version {
    id: String,
    project_id: String,
    name: String,
    version_number: String,
    version_type: String,
    date_published: String,
    downloads: u64,
    loaders: Vec<String>,
    game_versions: Vec<String>,
    files: Vec<VersionFile>,
    dependencies: Vec<Dependency>,
}

#[derive(Clone, Debug, Deserialize)]
struct VersionFile {
    hashes: Hashes,
    url: String,
    filename: String,
    primary: bool,
    size: u64,
}

#[derive(Clone, Debug, Deserialize)]
struct Hashes {
    sha512: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Dependency {
    version_id: Option<String>,
    project_id: Option<String>,
    file_name: Option<String>,
    dependency_type: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Project {
    id: String,
    slug: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(default)]
pub struct Search {
    q: String,
    category: String,
    sort: String,
    offset: u32,
}

impl Default for Search {
    fn default() -> Self {
        Self { q: String::new(), category: String::new(), sort: "relevance".into(), offset: 0 }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    pub project: String,
    pub version_id: Option<String>,
}

pub struct Planned {
    project: Project,
    version: Version,
    dependency: bool,
    /// The installed file that this one takes the place of.
    replaces: Option<Entry>,
}

#[derive(Serialize)]
struct PlannedView<'a> {
    project: &'a str,
    title: &'a str,
    version: &'a str,
    size: u64,
    dependency: bool,
}

pub struct Plan {
    install: Vec<Planned>,
    conflicts: Vec<String>,
}

impl Version {
    fn fits(&self) -> bool {
        self.loaders.iter().any(|l| l == "fabric") && self.game_versions.iter().any(|v| v == VERSION) && !self.files.is_empty()
    }

    fn file(&self) -> &VersionFile {
        self.files.iter().find(|f| f.primary).unwrap_or(&self.files[0])
    }
}

impl Plan {
    pub fn view(&self) -> Value {
        let install: Vec<_> = self
            .install
            .iter()
            .map(|p| PlannedView { project: &p.project.id, title: &p.project.title, version: &p.version.version_number, size: p.version.file().size, dependency: p.dependency })
            .collect();
        json!({ "install": install, "conflicts": self.conflicts })
    }
}

fn icon_link(url: &Value) -> Option<String> {
    let url = url.as_str().filter(|u| !u.is_empty())?;
    Some(format!("/api/modrinth/icon?url={}", encode(url)))
}

fn on(net: &Net, path: &str) -> String {
    format!("{}{path}", net.at.modrinth)
}

fn unknown(what: &'static str) -> impl Fn(Problem) -> Problem {
    move |problem| if problem.status == StatusCode::NOT_FOUND { Problem::missing(format!("Modrinth does not have this {what} any more.")) } else { problem }
}

async fn project<T: serde::de::DeserializeOwned>(net: &Net, id: &str) -> Result<T> {
    net.json(net.get(&on(net, &format!("/project/{}", encode(id))))).await.map_err(unknown("project"))
}

async fn version(net: &Net, id: &str) -> Result<Version> {
    net.json(net.get(&on(net, &format!("/version/{}", encode(id))))).await.map_err(unknown("version"))
}

/// The versions for this game, newest first.
async fn versions(net: &Net, project: &str) -> Result<Vec<Version>> {
    let query = [("loaders", json!(["fabric"]).to_string()), ("game_versions", json!([VERSION]).to_string())];
    let all: Vec<Version> = net.json(net.get(&on(net, &format!("/project/{}/version", encode(project)))).query(&query)).await.map_err(unknown("project"))?;
    Ok(all.into_iter().filter(Version::fits).collect())
}

/// The newest release, or what comes closest to one.
fn best(versions: Vec<Version>) -> Option<Version> {
    let kind = |v: &Version| match v.version_type.as_str() {
        "release" => 0,
        "beta" => 1,
        _ => 2,
    };
    versions.into_iter().min_by_key(kind)
}

pub async fn search(net: &Net, mods: &Arc<Mods>, search: Search) -> Result<Value> {
    if !["relevance", "downloads", "updated"].contains(&search.sort.as_str()) {
        return Err(Problem::bad("Mods can be sorted by relevance, downloads or updated."));
    }
    let mut facets = vec![
        vec![format!("versions:{VERSION}")],
        vec!["categories:fabric".into()],
        vec!["project_type:mod".into()],
        vec!["client_side:required".into(), "client_side:optional".into()],
    ];
    if !search.category.is_empty() {
        if !search.category.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return Err(Problem::bad("There is no such category."));
        }
        facets.push(vec![format!("categories:{}", search.category)]);
    }
    let query = [("query", search.q), ("facets", json!(facets).to_string()), ("index", search.sort), ("offset", search.offset.to_string()), ("limit", PAGE.to_string())];
    let found: Value = net.json(net.get(&on(net, "/search")).query(&query)).await?;
    // Not knowing where a file came from only costs its mark in the list.
    let _ = identify(net, mods).await;
    let installed: HashSet<_> = installed(mods).await?.into_keys().collect();
    let hits = found["hits"].as_array().into_iter().flatten().map(|hit| {
        let categories = hit["display_categories"].as_array().or(hit["categories"].as_array()).into_iter().flatten();
        let categories: Vec<_> = categories.filter(|c| !matches!(c.as_str(), Some("fabric" | "forge" | "neoforge" | "quilt"))).collect();
        json!({
            "project": hit["project_id"], "slug": hit["slug"], "title": hit["title"], "description": hit["description"], "author": hit["author"],
            "icon": icon_link(&hit["icon_url"]), "downloads": hit["downloads"], "categories": categories,
            "installed": hit["project_id"].as_str().is_some_and(|id| installed.contains(id)),
        })
    });
    Ok(json!({ "total": found["total_hits"], "hits": hits.collect::<Vec<_>>() }))
}

pub async fn describe(net: &Net, id: &str) -> Result<Value> {
    let (about, versions) = tokio::try_join!(project::<Value>(net, id), versions(net, id))?;
    let versions: Vec<_> = versions
        .iter()
        .map(|v| json!({ "id": v.id, "name": v.name, "version": v.version_number, "type": v.version_type, "published": v.date_published, "downloads": v.downloads }))
        .collect();
    let license = about["license"]["name"].as_str().filter(|n| !n.is_empty()).or(about["license"]["id"].as_str());
    Ok(json!({
        "project": about["id"], "slug": about["slug"], "title": about["title"], "description": about["description"], "body": about["body"],
        "icon": icon_link(&about["icon_url"]), "downloads": about["downloads"], "license": license,
        "url": format!("https://modrinth.com/mod/{}", about["slug"].as_str().unwrap_or(id)), "versions": versions,
    }))
}

/// Fetches a picture for the page, from Modrinth's own file server only.
pub async fn icon(net: &Net, url: &str) -> Result<(&'static str, Vec<u8>)> {
    // Compared as text and as parsed, so that no trick in the address leads to another server.
    let parsed = reqwest::Url::parse(url).ok().filter(|u| url.starts_with(&net.at.modrinth_files) && u.as_str().starts_with(&net.at.modrinth_files));
    let parsed = parsed.ok_or_else(|| Problem::bad("Icons come only from Modrinth."))?;
    let mut answer = net.send(net.get(parsed.as_str())).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(crate::net::Fault::from)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MOST_ICON {
            return Err(Problem::upstream("This icon is too large."));
        }
    }
    let kind = jar::picture_type(&bytes).ok_or_else(|| Problem::upstream("This icon is not a picture that can be shown."))?;
    Ok((kind, bytes))
}

async fn scan(mods: &Arc<Mods>) -> Result<Vec<Entry>> {
    let mods = mods.clone();
    Ok(blocking(move || mods.scan()).await?)
}

async fn installed(mods: &Arc<Mods>) -> Result<HashMap<String, (Entry, Source)>> {
    let entries = scan(mods).await?;
    Ok(entries.into_iter().filter_map(|e| mods.source(&e).map(|s| (s.project.clone(), (e, s)))).collect())
}

/// Asks Modrinth which versions some files are, by hash.
async fn lookup(net: &Net, hashes: &[&str]) -> Result<HashMap<String, Version>> {
    if hashes.is_empty() {
        return Ok(HashMap::new());
    }
    net.json(net.request(Method::POST, &on(net, "/version_files")).json(&json!({ "hashes": hashes, "algorithm": "sha512" }))).await
}

/// Finds out where files came from that were uploaded or put there by hand.
async fn identify(net: &Net, mods: &Arc<Mods>) -> Result<()> {
    let entries = scan(mods).await?;
    let strange: Vec<_> = entries.iter().filter(|e| !e.known.sha512.is_empty() && mods.source(e).is_none()).map(|e| e.known.sha512.as_str()).collect();
    let found = lookup(net, &strange).await?;
    if found.is_empty() {
        return Ok(());
    }
    let ids: HashSet<_> = found.values().map(|v| &v.project_id).collect();
    let projects: Vec<Project> = net.json(net.get(&on(net, "/projects")).query(&[("ids", json!(ids).to_string())])).await?;
    let slugs: HashMap<_, _> = projects.into_iter().map(|p| (p.id, p.slug)).collect();
    let sources = found.into_iter().map(|(hash, v)| {
        let slug = slugs.get(&v.project_id).unwrap_or(&v.project_id).clone();
        (hash, Source { project: v.project_id, slug, version_id: v.id })
    });
    mods.learn(sources)
}

/// Works out what has to be installed for a mod, with everything it needs.
pub async fn plan(net: &Net, mods: &Arc<Mods>, wanted: &Wanted) -> Result<Plan> {
    identify(net, mods).await?;
    let installed = installed(mods).await?;
    let root: Project = project(net, &wanted.project).await?;
    let chosen = match &wanted.version_id {
        Some(id) => {
            let chosen = version(net, id).await?;
            if chosen.project_id != root.id {
                return Err(Problem::bad("This version belongs to another project."));
            }
            Some(chosen).filter(Version::fits)
        }
        None => best(versions(net, &root.id).await?),
    };
    let chosen = chosen.ok_or_else(|| Problem::conflict(format!("{} has no version for Minecraft {VERSION} with Fabric.", root.title)))?;
    let old = installed.get(&root.id);
    if old.is_some_and(|(_, source)| source.version_id == chosen.id) {
        return Err(Problem::conflict(format!("{} {} is already installed.", root.title, chosen.version_number)));
    }

    let mut plan = Plan { install: vec![], conflicts: vec![] };
    let mut seen = HashSet::from([root.id.clone()]);
    let mut refused = Vec::new();
    let mut queue = VecDeque::from([Planned { replaces: old.map(|(e, _)| e.clone()), project: root, version: chosen, dependency: false }]);
    while let Some(next) = queue.pop_front() {
        for needed in next.version.dependencies.clone() {
            let title = &next.project.title;
            let named = match &needed.version_id {
                Some(id) => version(net, id).await.ok(),
                None => None,
            };
            let Some(id) = needed.project_id.or_else(|| named.as_ref().map(|v| v.project_id.clone())) else {
                if needed.dependency_type == "required" {
                    let what = needed.file_name.unwrap_or_else(|| "another mod".into());
                    plan.conflicts.push(format!("{title} needs {what}, which is not on Modrinth. Add it yourself."));
                }
                continue;
            };
            match needed.dependency_type.as_str() {
                // Only if it is about every version, or the one that is there.
                "incompatible" => refused.push((title.clone(), id, needed.version_id)),
                "required" if seen.insert(id.clone()) => {
                    if let Some((entry, _)) = installed.get(&id) {
                        if !entry.enabled {
                            plan.conflicts.push(format!("{title} needs {}, which is turned off. Turn it on.", entry.name()));
                        }
                        continue;
                    }
                    if seen.len() > MOST_MODS {
                        return Err(Problem::conflict("This mod needs too many others."));
                    }
                    let project: Project = project(net, &id).await?;
                    let version = match named.filter(Version::fits) {
                        Some(version) => Some(version),
                        None => best(versions(net, &id).await?),
                    };
                    match version {
                        Some(version) => queue.push_back(Planned { project, version, dependency: true, replaces: None }),
                        None => plan.conflicts.push(format!("{title} needs {}, which has no version for Minecraft {VERSION}.", project.title)),
                    }
                }
                _ => {}
            }
        }
        plan.install.push(next);
    }
    for (title, id, version) in refused {
        let applies = |here: &str| version.as_deref().is_none_or(|v| v == here);
        let other = plan.install.iter().find(|p| p.project.id == id && applies(&p.version.id)).map(|p| p.project.title.clone());
        let other = other.or_else(|| installed.get(&id).filter(|(e, s)| e.enabled && applies(&s.version_id)).map(|(e, _)| e.name().to_owned()));
        if let Some(other) = other {
            plan.conflicts.push(format!("{title} does not work together with {other}."));
        }
    }
    Ok(plan)
}

/// Downloads everything first, then puts it in place. Returns the new files' names, the wanted mod first.
pub async fn install(net: &Net, mods: &Arc<Mods>, plan: Plan) -> Result<Vec<String>> {
    let mut ready: Vec<(Temporary, Planned)> = Vec::new();
    let mut items = Vec::new();
    for planned in plan.install {
        let file = planned.version.file();
        check_name(&file.filename)?;
        if !file.url.starts_with(&net.at.modrinth_files) {
            return Err(Problem::upstream(format!("{} is not on Modrinth's own server and has to be added by hand.", planned.project.title)));
        }
        let temporary = mods.temporary();
        items.push(Item { url: file.url.clone(), path: temporary.0.clone(), size: file.size, hash: Hash::Sha512(file.hashes.sha512.clone()), executable: false });
        ready.push((temporary, planned));
    }
    fetch_all(net, items, &Progress::default()).await?;

    let changing = mods.changing.lock().await;
    let store = mods.clone();
    let files = blocking(move || {
        for (temporary, planned) in &ready {
            jar::inspect(&temporary.0).map_err(|e| Problem::upstream(format!("{}: {}", planned.project.title, e.text)))?;
        }
        let (mut files, mut sources) = (Vec::new(), Vec::new());
        // What a mod needs comes before it, so that after an error in the middle the whole can be asked for again.
        for (temporary, planned) in ready.into_iter().rev() {
            // Another installation may have brought it in the meantime.
            if planned.dependency && store.has_project(&planned.project.id)? {
                continue;
            }
            let file = planned.version.file();
            // It may have been turned off or on since the plan was made.
            let old = planned.replaces.as_ref().map(|old| store.find(&old.file)).transpose()?;
            store.place(temporary, &file.filename, old.as_ref())?;
            files.push(file.filename.clone());
            sources.push((file.hashes.sha512.to_lowercase(), Source { project: planned.project.id, slug: planned.project.slug, version_id: planned.version.id.clone() }));
            // Kept after each file, so that an error in the middle does not lose the earlier ones.
            store.learn(sources.clone())?;
        }
        files.reverse();
        Ok::<_, Problem>(files)
    })
    .await?;
    drop(changing);
    Ok(files)
}

/// Looks for newer versions of all files. Someone on a release is not offered a beta.
pub async fn check_updates(net: &Net, mods: &Arc<Mods>) -> Result<()> {
    identify(net, mods).await?;
    let entries = scan(mods).await?;
    let hashes: Vec<_> = entries.iter().map(|e| e.known.sha512.as_str()).filter(|h| !h.is_empty()).collect();
    let current = lookup(net, &hashes).await?;
    let mut updates = HashMap::new();
    for stable in [true, false] {
        let hashes: Vec<_> = current.iter().filter(|(_, v)| (v.version_type == "release") == stable).map(|(hash, _)| hash).collect();
        if hashes.is_empty() {
            continue;
        }
        let mut body = json!({ "hashes": hashes, "algorithm": "sha512", "loaders": ["fabric"], "game_versions": [VERSION] });
        if stable {
            body["version_types"] = json!(["release"]);
        }
        let newest: HashMap<String, Version> = net.json(net.request(Method::POST, &on(net, "/version_files/update")).json(&body)).await?;
        for (hash, new) in newest {
            // Both dates are written the same way, so they compare as text.
            let newer = current.get(&hash).is_some_and(|old| old.id != new.id && old.date_published < new.date_published);
            if newer && (!stable || new.version_type == "release") {
                updates.insert(hash, Update { version_id: new.id, version: new.version_number });
            }
        }
    }
    mods.set_updates(updates);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jar::tests::jar;
    use crate::testing::{Folder, endpoints, serve};
    use axum::extract::{Path, State};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use sha2::{Digest, Sha512};
    use std::sync::Mutex;

    struct Shop {
        url: Mutex<String>,
        /// Project, version, type, date, what it depends on, its jar.
        versions: Vec<(&'static str, &'static str, &'static str, u32, Value, Vec<u8>)>,
    }

    impl Shop {
        fn version(&self, id: &str) -> Value {
            let (project, id, kind, date, dependencies, jar) = self.versions.iter().find(|v| v.1 == id).unwrap();
            json!({
                "id": id, "project_id": project, "name": id, "version_number": id, "version_type": kind, "date_published": format!("2026-0{date}-01"), "downloads": 1,
                "loaders": ["fabric"], "game_versions": ["26.3"], "dependencies": dependencies,
                "files": [{"hashes": {"sha512": crate::store::hex(&Sha512::digest(jar))}, "url": format!("{}/files/{id}.jar", self.url.lock().unwrap()), "filename": format!("{id}.jar"), "primary": true, "size": jar.len()}],
            })
        }

        fn of(&self, project: &str) -> Vec<Value> {
            let mut all: Vec<_> = self.versions.iter().filter(|v| v.0 == project).collect();
            all.sort_by_key(|v| std::cmp::Reverse(v.3));
            all.iter().map(|v| self.version(v.1)).collect()
        }
    }

    type At = State<Arc<Shop>>;

    fn needs(project: &str) -> Value {
        json!({"version_id": null, "project_id": project, "file_name": null, "dependency_type": "required"})
    }

    async fn shop() -> Net {
        let mod_jar = |id: &str, version: &str| jar(&[("fabric.mod.json", json!({"id": id, "version": version}).to_string().as_bytes())]);
        let never = json!({"version_id": null, "project_id": "old", "file_name": null, "dependency_type": "incompatible"});
        let shop = Arc::new(Shop {
            url: Mutex::default(),
            versions: vec![
                ("menu", "menu-1", "release", 1, json!([needs("api")]), mod_jar("menu", "1")),
                ("menu", "menu-2", "release", 2, json!([needs("api"), needs("text"), never]), mod_jar("menu", "2")),
                ("menu", "menu-3", "beta", 3, json!([]), mod_jar("menu", "3")),
                ("api", "api-1", "release", 1, json!([]), mod_jar("api", "1")),
                // Needs what needs it, and something without a version for this game.
                ("text", "text-1", "beta", 1, json!([needs("api"), needs("menu"), needs("gone")]), mod_jar("text", "1")),
                ("old", "old-1", "release", 1, json!([]), mod_jar("old", "1")),
            ],
        });
        let router = Router::new()
            .route("/modrinth/project/{id}", get(|Path(id): Path<String>| async move { Json(json!({"id": id, "slug": format!("{id}-slug"), "title": id.to_uppercase()})) }))
            .route("/modrinth/projects", get(|| async { Json(json!([{"id": "old", "slug": "old-slug", "title": "OLD"}])) }))
            .route("/modrinth/project/{id}/version", get(|State(s): At, Path(id): Path<String>| async move { Json(s.of(&id)) }))
            .route("/modrinth/version/{id}", get(|State(s): At, Path(id): Path<String>| async move { Json(s.version(&id)) }))
            .route("/modrinth/version_files", post(|State(s): At, Json(body): Json<Value>| async move {
                let all = s.versions.iter().map(|v| s.version(v.1));
                Json(all.filter_map(|v| { let hash = v["files"][0]["hashes"]["sha512"].as_str()?.to_owned(); body["hashes"].as_array()?.contains(&json!(hash)).then_some((hash, v)) }).collect::<HashMap<_, _>>())
            }))
            .route("/modrinth/version_files/update", post(|State(s): At, Json(body): Json<Value>| async move {
                let all = s.versions.iter().map(|v| (v.0, s.version(v.1)));
                let newest = |project: &str| s.of(project).into_iter().find(|v| body["version_types"].as_array().is_none_or(|t| t.contains(&v["version_type"]))).unwrap();
                Json(all.filter_map(|(p, v)| { let hash = v["files"][0]["hashes"]["sha512"].as_str()?.to_owned(); body["hashes"].as_array()?.contains(&json!(hash)).then(|| (hash, newest(p))) }).collect::<HashMap<_, _>>())
            }))
            .route("/files/{name}", get(|State(s): At, Path(name): Path<String>| async move { s.versions.iter().find(|v| name == format!("{}.jar", v.1)).unwrap().5.clone() }))
            .with_state(shop.clone());
        let url = serve(router).await;
        *shop.url.lock().unwrap() = url.clone();
        Net::new(endpoints(&url))
    }

    fn wanted(project: &str, version: Option<&str>) -> Wanted {
        Wanted { project: project.into(), version_id: version.map(str::to_owned) }
    }

    #[tokio::test]
    async fn installs_with_dependencies_and_updates() {
        let (net, folder) = (shop().await, Folder::new());
        let mods = Arc::new(Mods::open(&folder.0, &folder.0, &folder.0).unwrap());
        // Put there by hand, and recognized by its hash.
        std::fs::write(folder.0.join("mods/mine.jar"), jar(&[("fabric.mod.json", json!({"id": "old", "version": "1"}).to_string().as_bytes())])).unwrap();

        let first = plan(&net, &mods, &wanted("menu", Some("menu-1"))).await.unwrap();
        assert_eq!(first.view()["install"].as_array().unwrap().len(), 2);
        assert_eq!(install(&net, &mods, first).await.unwrap(), ["menu-1.jar", "api-1.jar"]);
        assert!(plan(&net, &mods, &wanted("menu", Some("menu-1"))).await.is_err(), "already there");

        check_updates(&net, &mods).await.unwrap();
        let list = mods.list(&[]).unwrap();
        let menu = list.iter().find(|m| m.id == "menu").unwrap();
        assert_eq!(menu.update.as_ref().unwrap().version_id, "menu-2", "not the beta");
        assert_eq!(list.iter().filter(|m| m.update.is_some()).count(), 1);
        assert_eq!(list.iter().find(|m| m.id == "old").unwrap().source.as_ref().unwrap().slug, "old-slug");

        mods.enable("menu-1.jar", false).unwrap();
        let second = plan(&net, &mods, &wanted("menu", None)).await.unwrap();
        assert_eq!(second.conflicts, ["TEXT needs GONE, which has no version for Minecraft 26.3.", "MENU does not work together with old."]);
        assert_eq!(install(&net, &mods, second).await.unwrap(), ["menu-2.jar", "text-1.jar"]);
        let list = mods.list(&[]).unwrap();
        assert_eq!(list.iter().map(|m| (m.file.as_str(), m.enabled)).collect::<Vec<_>>(), [("api-1.jar", true), ("menu-2.jar", false), ("mine.jar", true), ("text-1.jar", true)]);
        assert!(list.iter().all(|m| m.update.is_none()));
    }

    #[tokio::test]
    async fn icons_come_from_one_place() {
        let net = shop().await;
        let base = net.at.modrinth_files.clone();
        for bad in ["http://127.0.0.1:1/x.png".to_owned(), "file:///etc/passwd".into(), format!("{base}../modrinth/project/x"), base.replace("//", "//user@")] {
            assert_eq!(icon(&net, &bad).await.unwrap_err().status, 400, "{bad}");
        }
        assert!(icon(&net, &format!("{base}api-1.jar")).await.unwrap_err().text.contains("not a picture"));
    }

    #[tokio::test]
    async fn icons_follow_no_link_elsewhere() {
        let visits = Arc::new(Mutex::new(0));
        let seen = visits.clone();
        let inner = serve(Router::new().route("/secret", get(async move || { *seen.lock().unwrap() += 1; "x" }))).await;
        let target = format!("{inner}/secret");
        let url = serve(Router::new().route("/files/x.png", get(async move || axum::response::Redirect::temporary(&target)))).await;
        assert!(icon(&Net::new(endpoints(&url)), &format!("{url}/files/x.png")).await.is_err());
        assert_eq!(*visits.lock().unwrap(), 0, "another server was asked");
    }

    #[tokio::test]
    async fn two_mods_at_once_may_need_the_same_one() {
        let (net, folder) = (shop().await, Folder::new());
        let mods = Arc::new(Mods::open(&folder.0, &folder.0, &folder.0).unwrap());
        // Both are planned before either is there.
        let menu = plan(&net, &mods, &wanted("menu", Some("menu-1"))).await.unwrap();
        let text = plan(&net, &mods, &wanted("text", None)).await.unwrap();
        install(&net, &mods, menu).await.unwrap();
        assert_eq!(install(&net, &mods, text).await.unwrap(), ["text-1.jar"]);
        assert_eq!(mods.list(&[]).unwrap().len(), 3);
    }

    #[tokio::test]
    async fn a_failed_install_can_be_repeated() {
        let (net, folder) = (shop().await, Folder::new());
        let mods = Arc::new(Mods::open(&folder.0, &folder.0, &folder.0).unwrap());
        let in_the_way = folder.0.join("mods/api-1.jar");
        std::fs::write(&in_the_way, "something else").unwrap();
        let first = plan(&net, &mods, &wanted("menu", Some("menu-1"))).await.unwrap();
        assert_eq!(install(&net, &mods, first).await.unwrap_err().status, 409);
        std::fs::remove_file(&in_the_way).unwrap();
        let again = plan(&net, &mods, &wanted("menu", Some("menu-1"))).await.unwrap();
        assert_eq!(install(&net, &mods, again).await.unwrap(), ["menu-1.jar", "api-1.jar"]);
    }
}
