//! Fetches Minecraft, its Java and Fabric from their official places into `minecraft/`.
use crate::download::{Hash, Hasher, Item, Progress, fetch_all};
use crate::net::{Net, parse};
use crate::problem::{Problem, Result, blocking};
use crate::store;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub const VERSION: &str = "26.3";
const RECORD: &str = "installed.json";
/// Left free for worlds, logs and the rest of the server.
const SPARE: u64 = 300 << 20;

/// What starting the game needs to know. Paths are relative to `minecraft/`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub loader: String,
    pub java: String,
    pub java_major: u32,
    pub classpath: Vec<String>,
    pub main_class: String,
    pub jvm_args: Vec<String>,
    pub asset_index: String,
    /// Every file and its size.
    files: Vec<(String, u64)>,
    /// The hashes of Mojang's lists that all this comes from: other ones mean an update.
    #[serde(default)]
    version_sha1: String,
    #[serde(default)]
    java_sha1: String,
}

impl Installed {
    pub fn load(root: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(root.join(RECORD)).ok()?).ok()
    }

    /// The name of its Java among Mojang's.
    pub fn component(&self) -> &str {
        self.java.split('/').nth(1).unwrap_or_default()
    }

    pub fn is_of(&self, version_sha1: &str, java_sha1: &str) -> bool {
        self.version_sha1 == version_sha1 && self.java_sha1 == java_sha1
    }

    /// A quick look that everything is there, by size only.
    pub fn is_whole(&self, root: &Path) -> bool {
        self.files.iter().all(|(path, size)| fs::metadata(root.join(path)).is_ok_and(|m| m.is_file() && m.len() == *size))
    }
}

#[derive(Deserialize)]
struct Versions {
    versions: Vec<Listed>,
}

#[derive(Deserialize)]
pub struct Listed {
    id: String,
    url: String,
    pub sha1: String,
}

#[derive(Deserialize)]
pub struct Remote {
    url: String,
    pub sha1: String,
    size: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    arguments: Arguments,
    asset_index: AssetIndex,
    downloads: HashMap<String, Remote>,
    java_version: JavaVersion,
    libraries: Vec<Library>,
    logging: Option<HashMap<String, Logging>>,
}

#[derive(Deserialize)]
struct Arguments {
    jvm: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct AssetIndex {
    id: String,
    #[serde(flatten)]
    file: Remote,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JavaVersion {
    component: String,
    major_version: u32,
}

#[derive(Deserialize)]
struct Library {
    name: String,
    #[serde(default)]
    rules: Vec<Rule>,
    downloads: LibraryFiles,
}

#[derive(Deserialize)]
struct LibraryFiles {
    artifact: Option<LibraryFile>,
}

#[derive(Deserialize)]
struct LibraryFile {
    path: String,
    #[serde(flatten)]
    file: Remote,
}

#[derive(Deserialize)]
struct Rule {
    action: String,
    os: Option<Os>,
    features: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Os {
    name: Option<String>,
    arch: Option<String>,
}

#[derive(Deserialize)]
struct Logging {
    file: LoggingFile,
}

#[derive(Deserialize)]
struct LoggingFile {
    id: String,
    #[serde(flatten)]
    file: Remote,
}

#[derive(Deserialize)]
struct Assets {
    objects: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
    size: u64,
}

#[derive(Deserialize)]
struct Runtime {
    manifest: Remote,
}

#[derive(Deserialize)]
struct RuntimeFiles {
    files: HashMap<String, RuntimeFile>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RuntimeFile {
    Directory,
    Link { target: String },
    File { #[serde(default)] executable: bool, downloads: RuntimeDownloads },
}

#[derive(Deserialize)]
struct RuntimeDownloads {
    raw: Remote,
}

#[derive(Deserialize)]
struct Loader {
    loader: LoaderVersion,
}

#[derive(Deserialize)]
struct LoaderVersion {
    version: String,
    stable: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    main_class: String,
    #[serde(default)]
    arguments: ProfileArguments,
    libraries: Vec<LoaderLibrary>,
}

#[derive(Default, Deserialize)]
struct ProfileArguments {
    #[serde(default)]
    jvm: Vec<String>,
}

#[derive(Deserialize)]
struct LoaderLibrary {
    name: String,
    url: String,
    sha512: Option<String>,
    size: Option<u64>,
}

fn applies(rules: &[Rule]) -> bool {
    let fits = |r: &Rule| r.features.is_none() && r.os.as_ref().is_none_or(|os| os.name.as_deref().is_none_or(|n| n == "linux") && os.arch.as_deref().is_none_or(|a| a == "x86_64"));
    rules.is_empty() || rules.iter().rfind(|r| fits(r)).is_some_and(|r| r.action == "allow")
}

/// Mojang's rules name only the system, so natives for other processors have to be told by their classifier.
fn other_processor(name: &str) -> bool {
    let classifier = name.split(':').nth(3).unwrap_or_default();
    ["aarch", "arm", "riscv", "ppc", "x86_32"].iter().any(|cpu| classifier.contains(cpu))
}

/// What makes two libraries the same one in different versions.
fn library_key(name: &str) -> String {
    let parts: Vec<_> = name.split(':').collect();
    [0, 1, 3].map(|i| *parts.get(i).unwrap_or(&"")).join(":")
}

fn maven_path(name: &str) -> Option<String> {
    let mut parts = name.split(':');
    let (group, artifact, version) = (parts.next()?, parts.next()?, parts.next()?);
    let classifier = parts.next().map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!("{}/{artifact}/{version}/{artifact}-{version}{classifier}.jar", group.replace('.', "/")))
}

/// Refuses names from the network that would lead out of the folder they belong to.
fn inside(path: &str) -> Result<&str> {
    let plain = !path.is_empty() && Path::new(path).components().all(|c| matches!(c, Component::Normal(_)));
    if plain { Ok(path) } else { Err(Problem::upstream(format!("The download list has a file name that is not allowed: {path}."))) }
}

/// Whether a link stays within `depth` folders of the runtime.
fn link_stays(at: &str, target: &str) -> bool {
    let mut depth = Path::new(at).components().count() as i32 - 1;
    Path::new(target).components().all(|c| {
        match c {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            _ => return false,
        }
        depth >= 0
    })
}

struct Plan {
    root: PathBuf,
    java: Vec<Item>,
    links: Vec<(PathBuf, String)>,
    game: Vec<Item>,
    assets: Vec<Item>,
    /// Lists the game itself reads, by path.
    lists: Vec<(String, Vec<u8>)>,
}

impl Plan {
    fn item(&self, path: &str, file: Remote) -> Result<Item> {
        Ok(Item { url: file.url, path: self.root.join(inside(path)?), size: file.size, hash: Hash::Sha1(file.sha1), executable: false })
    }

    fn all(&self) -> impl Iterator<Item = &Item> {
        self.java.iter().chain(&self.game).chain(&self.assets)
    }
}

/// Our version in Mojang's list of versions.
pub fn version_in(list: &[u8]) -> Result<Listed> {
    let versions: Versions = parse(list)?;
    versions.versions.into_iter().find(|v| v.id == VERSION).ok_or_else(|| Problem::upstream(format!("Mojang does not offer Minecraft {VERSION} any more.")))
}

/// One Java component in Mojang's list of runtimes.
pub fn java_in(list: &[u8], component: &str) -> Result<Remote> {
    let mut runtimes: HashMap<String, HashMap<String, Vec<Runtime>>> = parse(list)?;
    let runtime = runtimes.remove("linux").and_then(|mut l| l.remove(component)).and_then(|l| l.into_iter().next());
    Ok(runtime.ok_or_else(|| Problem::upstream(format!("Mojang does not offer {component} for Linux.")))?.manifest)
}

/// Fetches a list whose hash is known.
async fn listed(net: &Net, url: &str, sha1: &str) -> Result<Vec<u8>> {
    let bytes = net.bytes(net.get(url)).await?;
    let mut hasher = Hasher::Sha1(Sha1::new());
    hasher.update(&bytes);
    if Hash::Sha1(sha1.to_owned()).fits(hasher) { Ok(bytes) } else { Err(Problem::upstream("A download list arrived damaged. Try again.")) }
}

/// Works out everything that belongs to the installation. `keep` is the loader to stay with, if Fabric still has it.
async fn plan(net: &Net, root: &Path, keep: Option<&str>) -> Result<(Plan, Installed)> {
    let mut plan = Plan { root: root.to_owned(), java: vec![], links: vec![], game: vec![], assets: vec![], lists: vec![] };
    let entry = version_in(&net.bytes(net.get(&net.at.versions)).await?)?;
    let bytes = listed(net, &entry.url, &entry.sha1).await?;
    let version: Version = parse(&bytes)?;
    plan.lists.push((format!("versions/{VERSION}/{VERSION}.json"), bytes));

    // The loader's libraries win over the game's, as other versions of the same one.
    let mut libraries: Vec<(String, String, Item)> = Vec::new();
    let mut add = |name: &str, path: String, item: Item| {
        let key = library_key(name);
        match libraries.iter_mut().find(|(k, ..)| *k == key) {
            Some(same) => *same = (key, path, item),
            None => libraries.push((key, path, item)),
        }
    };
    for library in version.libraries.into_iter().filter(|l| applies(&l.rules) && !other_processor(&l.name)) {
        if let Some(artifact) = library.downloads.artifact {
            let path = format!("libraries/{}", artifact.path);
            let item = plan.item(&path, artifact.file)?;
            add(&library.name, path, item);
        }
    }

    let loaders: Vec<Loader> = net.json(net.get(&format!("{}/v2/versions/loader/{VERSION}", net.at.fabric))).await?;
    let kept = loaders.iter().position(|l| keep == Some(&*l.loader.version));
    let pick = kept.or_else(|| loaders.iter().position(|l| l.loader.stable));
    let loader = pick.and_then(|at| loaders.into_iter().nth(at)).ok_or_else(|| Problem::upstream(format!("Fabric has no stable loader for Minecraft {VERSION}.")))?.loader.version;
    let profile: Profile = net.json(net.get(&format!("{}/v2/versions/loader/{VERSION}/{loader}/profile/json", net.at.fabric))).await?;
    for library in profile.libraries {
        let maven = maven_path(&library.name).ok_or_else(|| Problem::upstream(format!("Fabric names a library in an unknown way: {}.", library.name)))?;
        let url = format!("{}/{maven}", library.url.trim_end_matches('/'));
        // The loader itself is listed without a hash; the Maven server has it in a file beside it.
        let hash = match library.sha512 {
            Some(hash) => hash,
            None => String::from_utf8_lossy(&net.bytes(net.get(&format!("{url}.sha512"))).await?).trim().to_owned(),
        };
        let size = match library.size {
            Some(size) => size,
            None => {
                let head = net.send(net.request(reqwest::Method::HEAD, &url)).await?;
                let length = head.headers().get(reqwest::header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse().ok());
                length.ok_or_else(|| Problem::upstream(format!("The size of {} is unknown. Try again later.", library.name)))?
            }
        };
        let path = format!("libraries/{maven}");
        let item = Item { url, path: root.join(inside(&path)?), size, hash: Hash::Sha512(hash), executable: false };
        add(&library.name, path, item);
    }
    let mut classpath = Vec::new();
    for (_, path, item) in libraries {
        classpath.push(path);
        plan.game.push(item);
    }

    let mut downloads = version.downloads;
    let client = downloads.remove("client").ok_or_else(|| Problem::upstream("Mojang's list has no client."))?;
    let path = format!("versions/{VERSION}/{VERSION}.jar");
    plan.game.push(plan.item(&path, client)?);
    classpath.push(path);
    if let Some(logging) = version.logging.and_then(|mut l| l.remove("client")) {
        plan.game.push(plan.item(&format!("log_configs/{}", logging.file.id), logging.file.file)?);
    }

    let component = inside(&version.java_version.component)?.to_owned();
    let manifest = java_in(&net.bytes(net.get(&net.at.java)).await?, &component)?;
    let files: RuntimeFiles = parse(&listed(net, &manifest.url, &manifest.sha1).await?)?;
    for (path, file) in files.files {
        let full = format!("java/{component}/{}", inside(&path)?);
        match file {
            RuntimeFile::Directory => {}
            RuntimeFile::Link { target } if link_stays(&path, &target) => plan.links.push((root.join(full), target)),
            RuntimeFile::Link { .. } => return Err(Problem::upstream("The Java runtime has a link that leads out of its folder.")),
            RuntimeFile::File { executable, downloads } => plan.java.push(Item { executable, ..plan.item(&full, downloads.raw)? }),
        }
    }

    let index = version.asset_index;
    let bytes = listed(net, &index.file.url, &index.file.sha1).await?;
    let assets: Assets = parse(&bytes)?;
    plan.lists.push((format!("assets/indexes/{}.json", inside(&index.id)?), bytes));
    let mut seen = HashSet::new();
    for asset in assets.objects.into_values() {
        if asset.hash.len() != 40 || !asset.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Problem::upstream("Mojang's list of assets is damaged. Try again later."));
        }
        if seen.insert(asset.hash.clone()) {
            let path = format!("{}/{}", &asset.hash[..2], asset.hash);
            let file = Remote { url: format!("{}/{path}", net.at.assets), sha1: asset.hash, size: asset.size };
            plan.assets.push(plan.item(&format!("assets/objects/{path}"), file)?);
        }
    }

    let relative = |item: &Item| (item.path.strip_prefix(root).unwrap_or(&item.path).to_string_lossy().into_owned(), item.size);
    let mut files: Vec<_> = plan.all().map(relative).collect();
    files.extend(plan.lists.iter().map(|(path, bytes)| (path.clone(), bytes.len() as u64)));
    // Rules in here only pick other systems, whose arguments are not for us.
    let game_args = version.arguments.jvm.into_iter().filter_map(|a| a.as_str().map(str::to_owned)).filter(|a| a != "-cp" && a != "${classpath}");
    let installed = Installed {
        loader,
        java: format!("java/{component}/bin/java"),
        java_major: version.java_version.major_version,
        classpath,
        main_class: profile.main_class,
        jvm_args: game_args.chain(profile.arguments.jvm).collect(),
        asset_index: index.id,
        files,
        version_sha1: entry.sha1,
        java_sha1: manifest.sha1,
    };
    Ok((plan, installed))
}

/// Which items still have to be fetched. Counts the right ones as done.
fn check(items: Vec<Item>, progress: &Progress, cancelled: &AtomicBool) -> Vec<Item> {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(item) = items.get(next.fetch_add(1, Relaxed)) {
                    if cancelled.load(Relaxed) {
                        return;
                    }
                    if item.is_right() {
                        progress.done.fetch_add(item.size, Relaxed);
                    } else {
                        wrong.lock().unwrap().push(item.clone());
                    }
                }
            });
        }
    });
    wrong.into_inner().unwrap()
}

fn check_space(root: &Path, items: &[&[Item]]) -> Result<()> {
    let needed: u64 = items.iter().flat_map(|i| i.iter()).map(|i| i.size - i.begun()).sum();
    let disk = rustix::fs::statvfs(root).map_err(io::Error::from)?;
    let free = disk.f_bavail * disk.f_frsize;
    if needed > 0 && free < needed + SPARE {
        let mb = |bytes: u64| bytes.div_ceil(1 << 20);
        return Err(Problem::new(StatusCode::INSUFFICIENT_STORAGE, format!("There is not enough disk space: {} MB are needed and {} MB are free. Free some space and try again.", mb(needed + SPARE), mb(free))));
    }
    Ok(())
}

fn link(path: &Path, target: &str) -> io::Result<()> {
    if fs::read_link(path).is_ok_and(|now| now == Path::new(target)) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    symlink(target, path)
}

/// Removes what an earlier version left, so that nothing old gets in the way.
fn tidy(folder: &Path, keep: &HashSet<PathBuf>) -> io::Result<()> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let (path, kind) = entry.map(|e| (e.path(), e.file_type()))?;
        if kind?.is_dir() {
            tidy(&path, keep)?;
            let _ = fs::remove_dir(&path); // only works when empty
        } else if !keep.contains(&path) {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Tells the threads that check files to stop when the installation is dropped.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// Installs, or repairs what is there. Dropping it cancels; what was fetched stays for the next time.
/// With `keep` it only follows what Mojang changed, and stays with that loader.
pub async fn install(net: &Net, root: &Path, keep: Option<&str>, progress: &Arc<Progress>, report: impl Fn(&'static str)) -> Result<Installed> {
    report("Asking Mojang and Fabric what is needed");
    fs::create_dir_all(root)?;
    let (mut plan, installed) = plan(net, root, keep).await?;
    progress.total.store(plan.all().map(|i| i.size).sum(), Relaxed);

    report("Checking files");
    let wanted: HashSet<_> = plan.all().map(|i| i.path.clone()).chain(plan.links.iter().map(|(path, _)| path.clone())).collect();
    let cancel = CancelOnDrop(Arc::default());
    let mut phases = Vec::new();
    for (step, items) in [("Downloading Java", &mut plan.java), ("Downloading Minecraft", &mut plan.game), ("Downloading assets", &mut plan.assets)] {
        let (items, progress, cancelled) = (std::mem::take(items), progress.clone(), cancel.0.clone());
        phases.push((step, blocking(move || check(items, &progress, &cancelled)).await));
    }
    if keep.is_some() {
        // Nearly everything is there already, so progress is about the rest.
        progress.total.store(phases.iter().flat_map(|(_, items)| items).map(|i| i.size).sum(), Relaxed);
        progress.done.store(0, Relaxed);
    }
    check_space(root, &phases.iter().map(|(_, items)| items.as_slice()).collect::<Vec<_>>())?;
    for (step, items) in phases {
        if !items.is_empty() {
            report(step);
            fetch_all(net, items, progress).await?;
        }
    }

    report("Finishing");
    let (root, links, lists) = (root.to_owned(), plan.links, plan.lists);
    blocking(move || {
        for (path, target) in &links {
            link(path, target)?;
        }
        // Last, like the record: until here the old installation is whole.
        for (path, bytes) in &lists {
            let at = root.join(path);
            fs::create_dir_all(at.parent().unwrap_or(&root))?;
            store::write_bytes(&at, bytes)?;
        }
        tidy(&root.join("java"), &wanted)?;
        tidy(&root.join("libraries"), &wanted)?;
        store::write(&root.join(RECORD), &installed)?;
        Ok(installed)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn picks_what_linux_needs() {
        assert!(applies(&[]));
        assert!(applies(&rules(r#"[{"action":"allow","os":{"name":"linux"}}]"#)));
        assert!(!applies(&rules(r#"[{"action":"allow","os":{"name":"osx"}}]"#)));
        assert!(!applies(&rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"linux"}}]"#)));
        assert!(!applies(&rules(r#"[{"action":"allow","features":{"is_demo_user":true}}]"#)));
        assert!(other_processor("io.netty:netty-transport-native-epoll:4.2.16.Final:linux-aarch_64"));
        assert!(!other_processor("io.netty:netty-transport-native-epoll:4.2.16.Final:linux-x86_64"));
    }

    #[test]
    fn names_libraries() {
        assert_eq!(library_key("org.ow2.asm:asm:9.10.1"), library_key("org.ow2.asm:asm:9.8"));
        assert_ne!(library_key("org.lwjgl:lwjgl:3.4.3"), library_key("org.lwjgl:lwjgl:3.4.3:natives-linux"));
        assert_eq!(maven_path("org.lwjgl:lwjgl:3.4.3:natives-linux").unwrap(), "org/lwjgl/lwjgl/3.4.3/lwjgl-3.4.3-natives-linux.jar");
    }

    #[test]
    fn stays_inside() {
        for bad in ["../x", "/etc/passwd", "a/../../b", "", "./a"] {
            assert!(inside(bad).is_err(), "{bad}");
        }
        assert!(inside("bin/java").is_ok());
        assert!(link_stays("legal/a/LICENSE", "../java.base/LICENSE"));
        assert!(!link_stays("legal/LICENSE", "../../x"));
        assert!(!link_stays("legal/LICENSE", "/etc/passwd"));
    }
}
