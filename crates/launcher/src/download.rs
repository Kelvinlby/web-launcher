//! Files that are fetched, checked against their hash, and resumed when interrupted.
use crate::net::{Fault, Net, TRIES, back_off};
use crate::problem::{Result, blocking};
use crate::store::{beside, hex};
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_RANGE, RANGE};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::fs::{self, File, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tokio::io::AsyncWriteExt;

const AT_ONCE: usize = 12;

#[derive(Clone, Debug, PartialEq)]
pub enum Hash {
    Sha1(String),
    Sha512(String),
}

pub enum Hasher {
    Sha1(Sha1),
    Sha512(Sha512),
}

impl Hash {
    pub fn hasher(&self) -> Hasher {
        match self {
            Self::Sha1(_) => Hasher::Sha1(Sha1::new()),
            Self::Sha512(_) => Hasher::Sha512(Sha512::new()),
        }
    }

    pub fn fits(&self, hasher: Hasher) -> bool {
        let (Self::Sha1(wanted) | Self::Sha512(wanted)) = self;
        hasher.finish().eq_ignore_ascii_case(wanted)
    }
}

impl Hasher {
    pub fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha1(h) => h.update(bytes),
            Self::Sha512(h) => h.update(bytes),
        }
    }

    pub fn finish(self) -> String {
        match self {
            Self::Sha1(h) => hex(&h.finalize()),
            Self::Sha512(h) => hex(&h.finalize()),
        }
    }

    /// Adds a whole file and says how long it is.
    pub fn read(&mut self, path: &Path) -> io::Result<u64> {
        let (mut file, mut buffer, mut total) = (File::open(path)?, vec![0; 128 << 10], 0);
        loop {
            match file.read(&mut buffer)? {
                0 => return Ok(total),
                n => {
                    self.update(&buffer[..n]);
                    total += n as u64;
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Item {
    pub url: String,
    pub path: PathBuf,
    pub size: u64,
    pub hash: Hash,
    pub executable: bool,
}

impl Item {
    fn part(&self) -> PathBuf {
        beside(&self.path, ".part")
    }

    fn mode(&self) -> Permissions {
        Permissions::from_mode(if self.executable { 0o755 } else { 0o644 })
    }

    /// Whether the file is already here and correct.
    pub fn is_right(&self) -> bool {
        let Ok(about) = fs::symlink_metadata(&self.path) else { return false };
        let mut hasher = self.hash.hasher();
        about.is_file() && about.len() == self.size && hasher.read(&self.path).is_ok() && self.hash.fits(hasher) && fs::set_permissions(&self.path, self.mode()).is_ok()
    }

    /// How much an earlier attempt left.
    pub fn begun(&self) -> u64 {
        fs::metadata(self.part()).map_or(0, |m| m.len().min(self.size))
    }
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
}

pub async fn fetch_all(net: &Net, items: Vec<Item>, progress: &Progress) -> Result<()> {
    stream::iter(items).map(|item| async move { fetch(net, &item, progress).await }).buffer_unordered(AT_ONCE).try_collect().await
}

/// Fetches one file. It appears under its name only when complete and correct.
pub async fn fetch(net: &Net, item: &Item, progress: &Progress) -> Result<()> {
    if let Some(folder) = item.path.parent() {
        tokio::fs::create_dir_all(folder).await?;
    }
    let (mut counted, mut failures) = (0, 0);
    loop {
        let before = counted;
        match attempt(net, item, progress, &mut counted).await {
            Ok(()) => return Ok(()),
            Err(Fault::Passing(text)) => {
                // A big file may take many attempts on a bad line, as long as each brings something.
                failures = if counted > before { 1 } else { failures + 1 };
                if failures >= TRIES {
                    return Err(Fault::Passing(text).into());
                }
                back_off(failures).await;
            }
            Err(fault) => return Err(fault.into()),
        }
    }
}

/// `counted` is what this file has added to the progress so far.
async fn attempt(net: &Net, item: &Item, progress: &Progress, counted: &mut u64) -> std::result::Result<(), Fault> {
    let part = item.part();
    let mut count = |now: u64| {
        progress.done.fetch_add(now.wrapping_sub(*counted), Relaxed); // wraps back when bytes are lost
        *counted = now;
    };
    let (mut have, mut hasher) = {
        let (part, mut hasher) = (part.clone(), item.hash.hasher());
        blocking(move || (hasher.read(&part).unwrap_or(0), hasher)).await
    };
    if have > item.size {
        (have, hasher) = (0, item.hash.hasher());
    }
    let mut answer = None;
    if have < item.size {
        let mut request = net.get(&item.url);
        if have > 0 {
            request = request.header(RANGE, format!("bytes={have}-"));
        }
        let got = net.send(request).await?;
        let resumes = got.status() == StatusCode::PARTIAL_CONTENT && got.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
        if have > 0 && !resumes {
            (have, hasher) = (0, item.hash.hasher());
        }
        answer = Some(got);
    }
    count(have);
    let mut file = tokio::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&part).await?;
    file.set_len(have).await?;
    tokio::io::AsyncSeekExt::seek(&mut file, io::SeekFrom::End(0)).await?;
    if let Some(mut answer) = answer {
        loop {
            // What did arrive must be on disk before a broken connection ends this attempt.
            let chunk = match answer.chunk().await {
                Ok(chunk) => chunk,
                Err(e) => {
                    file.flush().await?;
                    return Err(e.into());
                }
            };
            let Some(chunk) = chunk else { break };
            have += chunk.len() as u64;
            if have > item.size {
                break;
            }
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
            count(have);
        }
    }
    file.flush().await?;
    drop(file);
    let name = item.path.file_name().unwrap_or_default().to_string_lossy();
    if have < item.size {
        return Err(Fault::Passing(format!("The download of {name} was cut short")));
    }
    if have > item.size || !item.hash.fits(hasher) {
        count(0);
        tokio::fs::remove_file(&part).await?;
        return Err(Fault::Passing(format!("{name} arrived damaged")));
    }
    tokio::fs::set_permissions(&part, item.mode()).await?;
    Ok(tokio::fs::rename(&part, &item.path).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Endpoints;
    use crate::testing::{Folder, serve};
    use axum::Router;
    use axum::body::{Body, Bytes};
    use axum::http::{HeaderMap, header};
    use axum::routing::get;
    use futures_util::stream;
    use std::sync::{Arc, Mutex};

    fn sha1(bytes: &[u8]) -> Hash {
        Hash::Sha1(hex(&Sha1::digest(bytes)))
    }

    /// Breaks off after a third of the file each time, and notes what was asked for.
    async fn flaky(content: &'static [u8], honours_range: bool) -> (String, Arc<Mutex<Vec<usize>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let answer = async move |headers: HeaderMap| {
            let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()?.strip_prefix("bytes=")?.strip_suffix('-')?.parse::<usize>().ok()).unwrap_or(0);
            seen.lock().unwrap().push(range);
            let from = if honours_range { range } else { 0 };
            // The last attempt of a server without ranges gets through.
            let end = if honours_range || seen.lock().unwrap().len() < 3 { (from + content.len().div_ceil(3)).min(content.len()) } else { content.len() };
            let cut = (end < content.len()).then_some(async {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await; // or the first piece is never sent
                Err(io::Error::other("cut"))
            });
            let pieces = stream::iter([Ok(Bytes::from_static(&content[from..end]))]).chain(stream::iter(cut).then(|cut| cut));
            let status = if from > 0 { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
            (status, [(header::CONTENT_RANGE, format!("bytes {from}-{}/{}", content.len() - 1, content.len()))], Body::from_stream(pieces))
        };
        (serve(Router::new().route("/file", get(answer))).await, asked)
    }

    #[tokio::test]
    async fn resumes_and_repairs() {
        const CONTENT: &[u8] = &[7; 300_000];
        let (folder, net) = (Folder::new(), Net::new(Endpoints::default()));
        for honours_range in [true, false] {
            let (url, asked) = flaky(CONTENT, honours_range).await;
            let item = Item { url: format!("{url}/file"), path: folder.0.join(format!("a/{honours_range}")), size: CONTENT.len() as u64, hash: sha1(CONTENT), executable: true };
            assert!(!item.is_right());
            let progress = Progress::default();
            fetch(&net, &item, &progress).await.unwrap();
            assert_eq!(progress.done.load(Relaxed), item.size, "lost bytes are not counted twice");
            assert!(item.is_right());
            assert_eq!(fs::metadata(&item.path).unwrap().permissions().mode() & 0o777, 0o755);
            assert_eq!(asked.lock().unwrap().len(), 3);
            assert!(asked.lock().unwrap()[1] > 0, "the second attempt goes on where the first ended");

            fs::write(&item.path, vec![8; CONTENT.len()]).unwrap();
            assert!(!item.is_right(), "the right size is not enough");
        }
    }

    #[tokio::test]
    async fn never_keeps_a_wrong_file() {
        let (folder, net) = (Folder::new(), Net::new(Endpoints::default()));
        let url = serve(Router::new().route("/file", get(async || "wrong"))).await;
        let item = Item { url: format!("{url}/file"), path: folder.0.join("x"), size: 5, hash: sha1(b"right"), executable: false };
        let progress = Progress::default();
        let problem = fetch(&net, &item, &progress).await.unwrap_err();
        assert!(problem.text.contains("damaged"), "{}", problem.text);
        assert_eq!((fs::read_dir(&folder.0).unwrap().count(), progress.done.load(Relaxed)), (0, 0));
    }
}
