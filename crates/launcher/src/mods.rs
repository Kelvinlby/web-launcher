//! The jars in the game's `mods` folder. The folder is the truth: files put there by hand count as well.
use crate::download::Hash;
use crate::jar::{self, About};
use crate::problem::{Problem, Result};
use crate::store::{self, hex, random};
use crate::version::fits;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const OFF: &str = ".disabled";

#[derive(Clone, Debug, Serialize)]
pub struct Mod {
    pub file: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub enabled: bool,
    pub icon: Option<String>,
    pub source: Option<Source>,
    pub update: Option<Update>,
    pub problem: Option<String>,
}

/// Where on Modrinth a file came from.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub project: String,
    pub slug: String,
    pub version_id: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Update {
    pub version_id: String,
    pub version: String,
}

/// What stays the same while a file is only renamed: inode, size and time.
type Stamp = (u64, u64, i64, i64);

pub struct Known {
    pub about: Result<About>,
    /// Empty if the file could not be read.
    pub sha512: String,
}

/// One jar in the folder.
#[derive(Clone)]
pub struct Entry {
    /// The name without `.disabled`, which stays the same when it is turned off and on.
    pub file: String,
    pub path: PathBuf,
    pub enabled: bool,
    stamp: Stamp,
    pub known: Arc<Known>,
}

impl Entry {
    fn about(&self) -> Option<&About> {
        self.known.about.as_ref().ok()
    }

    pub fn name(&self) -> &str {
        self.about().map_or(&self.file, |a| &a.name)
    }
}

pub struct Mods {
    dir: PathBuf,
    /// On the same disk as `dir`, so that finished files only need renaming.
    temporary: PathBuf,
    file: PathBuf,
    known: Mutex<HashMap<Stamp, Arc<Known>>>,
    /// By the file's SHA-512.
    sources: Mutex<HashMap<String, Source>>,
    updates: Mutex<HashMap<String, Update>>,
    /// Held while files are put in, moved or removed.
    pub changing: tokio::sync::Mutex<()>,
}

/// A temporary file that is removed unless it was moved away.
pub struct Temporary(pub PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(store::beside(&self.0, ".part")); // of a download that failed
    }
}

/// Refuses names that could lead elsewhere, hide the file or confuse the game.
pub fn check_name(name: &str) -> Result<&str> {
    let odd = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    if name.len() > 200 || name.starts_with(['.', '-', ' ']) || name.contains(odd) || !name.ends_with(".jar") || name == ".jar" {
        return Err(Problem::bad("A mod's file name must end in .jar and must not contain / \\ : * ? \" < > |."));
    }
    Ok(name)
}

/// What is wrong with a mod, given everything else that will be loaded. `base` is the game, Java and the loader.
fn problem(entry: &Entry, all: &[Entry], base: &[(String, String)]) -> Option<String> {
    let about = match &entry.known.about {
        Ok(about) => about,
        Err(e) => return Some(e.text.clone()),
    };
    if !entry.enabled {
        return None;
    }
    if !about.client {
        return Some("Works only on servers and does nothing here".into());
    }
    if let Some(twin) = all.iter().find(|e| e.enabled && e.path != entry.path && e.about().is_some_and(|a| a.id == about.id)) {
        return Some(format!("Installed twice, also as {}", twin.file));
    }
    let loaded = || {
        let mods = all.iter().filter(|e| e.enabled).filter_map(Entry::about).flat_map(|a| &a.provides);
        base.iter().chain(mods)
    };
    let versions = |id: &str| loaded().filter(|(i, _)| i == id).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
    let mut problems = Vec::new();
    for (id, ranges) in &about.depends {
        let found = versions(id);
        if found.iter().any(|v| fits(v, ranges)) {
            continue;
        }
        let wanted = if ranges.is_empty() || ranges.iter().any(|r| r == "*") { id.clone() } else { format!("{id} {}", ranges.join(" or ")) };
        let off = all.iter().any(|e| !e.enabled && e.about().is_some_and(|a| a.provides.iter().any(|(i, _)| i == id)));
        problems.push(match found.first() {
            Some(version) => format!("Needs {wanted}, but {version} is installed"),
            None if off => format!("Needs {wanted}, which is turned off"),
            None => format!("Needs {wanted}"),
        });
    }
    for (id, ranges) in &about.breaks {
        if versions(id).iter().any(|v| fits(v, ranges)) {
            problems.push(format!("Does not work together with {id}"));
        }
    }
    (!problems.is_empty()).then(|| problems.join("; "))
}

impl Mods {
    pub fn open(data: &Path, config: &Path, game: &Path) -> io::Result<Self> {
        let (dir, temporary, file) = (game.join("mods"), data.join("tmp"), config.join("mods.json"));
        // Whatever an interrupted upload left.
        match fs::remove_dir_all(&temporary) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        store::private_dir(&temporary)?;
        fs::create_dir_all(&dir)?;
        let sources = Mutex::new(store::read(&file)?);
        Ok(Self { dir, temporary, file, known: Mutex::default(), sources, updates: Mutex::default(), changing: tokio::sync::Mutex::default() })
    }

    pub fn temporary(&self) -> Temporary {
        Temporary(self.temporary.join(hex(&random::<8>())))
    }

    /// Looks through the folder. Blocks: new files are read whole.
    pub fn scan(&self) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for found in fs::read_dir(&self.dir)? {
            let path = found?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
            let file = name.strip_suffix(OFF).unwrap_or(name);
            let Ok(meta) = fs::metadata(&path) else { continue };
            if !file.ends_with(".jar") || !meta.is_file() {
                continue;
            }
            let stamp = (meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec());
            let known = self.known.lock().unwrap().get(&stamp).cloned();
            let known = match known {
                Some(known) => known,
                None => {
                    let mut hasher = Hash::Sha512(String::new()).hasher();
                    match hasher.read(&path) {
                        Ok(_) => Arc::new(Known { about: jar::inspect(&path), sha512: hasher.finish() }),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // removed just now
                        Err(e) => Arc::new(Known { about: Err(Problem::bad(format!("This file cannot be read: {e}"))), sha512: String::new() }),
                    }
                }
            };
            entries.push(Entry { file: file.to_owned(), enabled: name == file, stamp, known, path });
        }
        // If a jar is there both on and off, the second is only reachable by its full name.
        let on: HashSet<_> = entries.iter().filter(|e| e.enabled).map(|e| e.file.clone()).collect();
        for entry in entries.iter_mut().filter(|e| !e.enabled && on.contains(&e.file)) {
            entry.file.push_str(OFF);
        }
        entries.sort_by_key(|e| (e.name().to_lowercase(), e.file.clone()));
        // A file that could not be read is tried again next time.
        *self.known.lock().unwrap() = entries.iter().filter(|e| !e.known.sha512.is_empty()).map(|e| (e.stamp, e.known.clone())).collect();
        Ok(entries)
    }

    pub fn find(&self, file: &str) -> Result<Entry> {
        self.scan()?.into_iter().find(|e| e.file == file).ok_or_else(|| Problem::missing(format!("There is no mod file called {file} any more.")))
    }

    pub fn list(&self, base: &[(String, String)]) -> Result<Vec<Mod>> {
        let entries = self.scan()?;
        let (sources, updates) = (self.sources.lock().unwrap(), self.updates.lock().unwrap());
        let view = |entry: &Entry| {
            let about = entry.about().cloned().unwrap_or_default();
            let source = sources.get(&entry.known.sha512).cloned();
            Mod {
                file: entry.file.clone(),
                name: entry.name().to_owned(),
                icon: about.has_icon().then(|| format!("/api/mods/{}/icon", encode(&entry.file))),
                update: updates.get(&entry.known.sha512).filter(|u| source.as_ref().is_none_or(|s| s.version_id != u.version_id)).cloned(),
                source,
                problem: problem(entry, &entries, base),
                id: about.id,
                version: about.version,
                description: about.description,
                authors: about.authors,
                enabled: entry.enabled,
            }
        };
        Ok(entries.iter().map(view).collect())
    }

    /// Tells whether what the game would load has changed.
    pub fn signature(&self) -> Result<String> {
        let mut on: Vec<_> = self.scan()?.into_iter().filter(|e| e.enabled).map(|e| (e.file, e.known.sha512.clone())).collect();
        on.sort();
        Ok(format!("{on:?}"))
    }

    pub fn source(&self, entry: &Entry) -> Option<Source> {
        self.sources.lock().unwrap().get(&entry.known.sha512).cloned()
    }

    pub fn has_project(&self, project: &str) -> Result<bool> {
        Ok(self.scan()?.iter().any(|e| self.source(e).is_some_and(|s| s.project == project)))
    }

    /// Remembers where files came from, and forgets those that are gone.
    pub fn learn(&self, new: impl IntoIterator<Item = (String, Source)>) -> Result<()> {
        let here: HashSet<_> = self.scan()?.into_iter().map(|e| e.known.sha512.clone()).collect();
        let mut sources = self.sources.lock().unwrap();
        sources.extend(new);
        sources.retain(|hash, _| here.contains(hash));
        Ok(store::write(&self.file, &*sources)?)
    }

    pub fn set_updates(&self, updates: HashMap<String, Update>) {
        *self.updates.lock().unwrap() = updates;
    }

    /// Puts a checked file into the folder, in place of `old` if there is one. Never overwrites anything else.
    pub fn place(&self, new: Temporary, file: &str, old: Option<&Entry>) -> Result<()> {
        let on = self.dir.join(check_name(file)?);
        let off = store::beside(&on, OFF);
        let taken = |path: &PathBuf| fs::symlink_metadata(path).is_ok() && old.is_none_or(|o| o.path != *path);
        if taken(&on) || taken(&off) {
            return Err(Problem::conflict(format!("There already is a file called {file}. Remove that one first.")));
        }
        let to = if old.is_none_or(|o| o.enabled) { on } else { off };
        fs::rename(&new.0, &to)?;
        match old {
            Some(old) if old.path != to => Ok(fs::remove_file(&old.path)?),
            _ => Ok(()),
        }
    }

    pub fn enable(&self, file: &str, enabled: bool) -> Result<()> {
        let entry = self.find(file)?;
        if entry.enabled == enabled {
            return Ok(());
        }
        let name = entry.file.strip_suffix(OFF).unwrap_or(&entry.file);
        let to = self.dir.join(if enabled { name.to_owned() } else { format!("{name}{OFF}") });
        if fs::symlink_metadata(&to).is_ok() {
            return Err(Problem::conflict(format!("There already is another file called {name}. Remove one of them.")));
        }
        Ok(fs::rename(&entry.path, to)?)
    }

    pub fn remove(&self, file: &str) -> Result<()> {
        fs::remove_file(self.find(file)?.path)?;
        self.learn([])
    }
}

/// Makes a text safe inside a URL.
pub fn encode(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-._~".contains(&b);
    text.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The mods that something in a crash points to: those named, then those whose code is in the stack trace.
pub fn culprit(entries: &[Entry], ids: &[String], classes: &[String]) -> Option<(String, String)> {
    let loaded: Vec<_> = entries.iter().filter(|e| e.enabled).filter_map(|e| Some((e, e.about()?))).collect();
    let named = ids.iter().find_map(|id| loaded.iter().find(|(_, a)| a.provides.iter().any(|(i, _)| i == id)));
    let found = named.or_else(|| loaded.iter().filter_map(|l| Some((jar::first_class(&l.0.path, classes)?, l))).min_by_key(|(at, _)| *at).map(|(_, l)| l));
    found.map(|(_, a)| (a.id.clone(), a.name.clone()))
}

/// IDs that the game itself brings.
pub fn base(minecraft: &str, java: u32, loader: &str) -> Vec<(String, String)> {
    let own = |id: &str, version: &str| (id.to_owned(), version.to_owned());
    // The loader brings MixinExtras in a version only it knows.
    vec![own("minecraft", minecraft), own("java", &java.to_string()), own("fabricloader", loader), own("mixinextras", "")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jar::tests::jar;
    use crate::testing::Folder;

    fn setup() -> (Folder, Mods) {
        let folder = Folder::new();
        let mods = Mods::open(&folder.0, &folder.0, &folder.0).unwrap();
        (folder, mods)
    }

    fn put(mods: &Mods, file: &str, json: &str) -> Result<()> {
        let temporary = mods.temporary();
        fs::write(&temporary.0, jar(&[("fabric.mod.json", json.as_bytes())])).unwrap();
        mods.place(temporary, file, None)
    }

    fn problems(mods: &Mods) -> Vec<Option<String>> {
        mods.list(&base("26.3", 25, "0.20.1")).unwrap().into_iter().map(|m| m.problem).collect()
    }

    #[test]
    fn finds_missing_dependencies() {
        let (_folder, mods) = setup();
        put(&mods, "a.jar", r#"{"id":"a","version":"1","depends":{"minecraft":"~26.3","java":">=25","fabricloader":">=0.20","mixinextras":">=0.5","fabric-api":"*"}}"#).unwrap();
        assert_eq!(problems(&mods), [Some("Needs fabric-api".into())]);
        put(&mods, "api.jar", r#"{"id":"fabric-api","version":"0.150.0+26.3"}"#).unwrap();
        assert_eq!(problems(&mods), [None, None]);
        mods.enable("api.jar", false).unwrap();
        assert_eq!(problems(&mods), [Some("Needs fabric-api, which is turned off".into()), None]);
        put(&mods, "b.jar", r#"{"id":"b","version":"1","depends":{"minecraft":"1.21.x"},"breaks":{"a":"<2"}}"#).unwrap();
        assert_eq!(problems(&mods)[1].as_deref(), Some("Needs minecraft 1.21.x, but 26.3 is installed; Does not work together with a"));
        put(&mods, "a2.jar", r#"{"id":"a","version":"2"}"#).unwrap();
        assert!(problems(&mods)[0].as_ref().unwrap().starts_with("Installed twice"));
    }

    #[test]
    fn moves_files_without_surprises() {
        let (folder, mods) = setup();
        let json = r#"{"id":"a","version":"1"}"#;
        put(&mods, "a.jar", json).unwrap();
        assert_eq!(put(&mods, "a.jar", json).unwrap_err().status, 409);
        mods.enable("a.jar", false).unwrap();
        assert!(folder.0.join("mods/a.jar.disabled").exists());
        assert_eq!(put(&mods, "a.jar", json).unwrap_err().status, 409, "a disabled mod keeps its name");

        // An update keeps a mod turned off.
        let old = mods.find("a.jar").unwrap();
        let temporary = mods.temporary();
        fs::write(&temporary.0, jar(&[("fabric.mod.json", br#"{"id":"a","version":"2"}"#)])).unwrap();
        mods.place(temporary, "a-2.jar", Some(&old)).unwrap();
        let list = mods.list(&[]).unwrap();
        assert_eq!((list.len(), list[0].file.as_str(), list[0].enabled, list[0].version.as_str()), (1, "a-2.jar", false, "2"));

        // Both forms put there by hand stay apart.
        fs::copy(folder.0.join("mods/a-2.jar.disabled"), folder.0.join("mods/a-2.jar")).unwrap();
        assert!(mods.enable("a-2.jar.disabled", true).is_err());
        mods.remove("a-2.jar").unwrap();
        assert!(mods.find("a-2.jar").is_ok());
        assert_eq!(fs::read_dir(folder.0.join("tmp")).unwrap().count(), 0);
    }

    #[test]
    fn refuses_names_that_lead_elsewhere() {
        for bad in ["../a.jar", "/etc/a.jar", "a/b.jar", "a\\b.jar", ".a.jar", "a.zip", ".jar", "a\n.jar", "-a.jar", ""] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        assert!(check_name("Sodium Extra (fabric)+26.3 \u{e9}.jar").is_ok());
        assert_eq!(encode("a b+\u{e9}.jar"), "a%20b%2B%C3%A9.jar");
    }

    #[test]
    fn one_bad_file_does_not_hide_the_others() {
        use std::os::unix::fs::PermissionsExt;
        let (folder, mods) = setup();
        put(&mods, "a.jar", r#"{"id":"a","version":"1"}"#).unwrap();
        let bad = folder.0.join("mods/b.jar");
        fs::write(&bad, jar(&[("fabric.mod.json", br#"{"id":"b","version":"1"}"#)])).unwrap();
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&bad).is_ok() {
            return; // root reads everything
        }
        let list = mods.list(&[]).unwrap();
        assert_eq!((list.len(), list[0].problem.is_none()), (2, true));
        assert!(list[1].problem.as_ref().unwrap().contains("cannot be read"), "{:?}", list[1].problem);
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(mods.list(&[]).unwrap()[1].problem.is_none(), "looked at again");
    }

    #[test]
    fn leaves_no_half_downloads() {
        let (folder, mods) = setup();
        let temporary = mods.temporary();
        fs::write(store::beside(&temporary.0, ".part"), "half").unwrap();
        drop(temporary);
        assert_eq!(fs::read_dir(folder.0.join("tmp")).unwrap().count(), 0);
    }
}
