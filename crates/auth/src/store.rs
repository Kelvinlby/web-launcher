//! What is kept on disk: `owner.json`, which exists once setup is done, and `sessions.json`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// Binary fields are base64url, times Unix milliseconds.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    /// Argon2id in the PHC format, parameters included.
    pub password: String,
    /// Readable, because the server has to compute the same codes as the app: whoever can read this file can make codes.
    /// Encrypting it would not help, as the key would have to lie next to it. The file's mode (0600) is the protection.
    pub totp_secret: String,
    /// The time step of the last code used. Only later ones are accepted.
    pub totp_step: u64,
    /// Hashes of the codes not used yet. A fast hash is enough: the codes are random, and the secret above is here too.
    pub recovery: Vec<String>,
    /// Tells authenticators that all passkeys here belong to one user.
    pub user_id: String,
    /// Signs device cookies, see `limit.rs`.
    pub device_key: String,
    pub passkeys: Vec<Passkey>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Passkey {
    pub id: String,
    pub name: String,
    /// The only host name it works on.
    pub domain: String,
    pub key: String,
    pub counter: u32,
    pub created: u64,
    pub last_used: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// For the list of sessions. Says nothing about the token.
    pub id: String,
    /// Of the token in the cookie.
    pub hash: String,
    pub created: u64,
    pub last_used: u64,
    pub browser: String,
    /// Whether it was made over https, and so must stay there.
    pub secure: bool,
}

pub struct Store {
    owner: PathBuf,
    sessions: PathBuf,
}

impl Store {
    pub fn open(dir: &Path) -> io::Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        Ok(Self::at(dir))
    }

    fn at(dir: &Path) -> Self {
        Self { owner: dir.join("owner.json"), sessions: dir.join("sessions.json") }
    }

    /// A damaged file is an error, never "no owner": that would let someone else claim the server.
    pub fn owner(&self) -> io::Result<Option<Owner>> {
        read(&self.owner)
    }

    /// True after `weblauncher reset-login`, which another process runs.
    pub fn owner_removed(&self) -> bool {
        matches!(self.owner.try_exists(), Ok(false))
    }

    pub fn sessions(&self) -> Vec<Session> {
        // Losing them only means signing in again.
        read(&self.sessions).unwrap_or_default().unwrap_or_default()
    }

    pub fn create_owner(&self, owner: &Owner) -> io::Result<()> {
        write(&self.owner, owner, true)
    }

    /// Fails if a reset has removed the owner meanwhile, instead of bringing it back.
    pub fn save_owner(&self, owner: &Owner) -> io::Result<()> {
        let _lock = lock(self.owner.parent().unwrap())?;
        if self.owner_removed() {
            return Err(io::Error::new(ErrorKind::NotFound, "the login was reset"));
        }
        write(&self.owner, owner, true)
    }

    /// `lasting`: wait until it is on the disk. Not worth it for a mere time of use.
    pub fn save_sessions(&self, sessions: &[Session], lasting: bool) -> io::Result<()> {
        let saved = write(&self.sessions, sessions, lasting);
        if saved.is_err() && lasting {
            // The old file may list a session that was just ended. Deleting works even on a full disk.
            let _ = fs::remove_file(&self.sessions);
        }
        saved
    }

    pub fn reset(dir: &Path) -> io::Result<()> {
        let store = Self::at(dir);
        let dir = match lock(dir) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            dir => dir?,
        };
        for path in [&store.sessions, &store.owner] {
            fs::remove_file(path).or_else(|e| if e.kind() == ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
        }
        dir.sync_all()
    }
}

/// Keeps a reset and the daemon from changing the owner at once, until the result is dropped.
fn lock(dir: &Path) -> io::Result<File> {
    let dir = File::open(dir)?;
    dir.lock()?;
    Ok(dir)
}

fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("{} is damaged: {e}", path.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
}

fn write<T: Serialize + ?Sized>(path: &Path, value: &T, lasting: bool) -> io::Result<()> {
    let new = path.with_extension("json.new");
    // One left over from a crash could have another mode.
    let _ = fs::remove_file(&new);
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    if lasting {
        file.sync_all()?;
    }
    fs::rename(&new, path)?;
    if lasting {
        File::open(path.parent().unwrap())?.sync_all()?;
    }
    Ok(())
}
