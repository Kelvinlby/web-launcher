//! Who plays. Microsoft tokens are encrypted on disk and never given to the page.
use crate::microsoft::{self, Player, Refused, Tokens};
use crate::net::Net;
use crate::problem::{Problem, Result};
use crate::store::{self, now, random};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const HOUR: u64 = 3_600_000;
const AGAIN: &str = "Sign in again";
const TEST: &str = "test";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Microsoft,
    Offline,
    Test,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub uuid: String,
    pub kind: Kind,
    pub selected: bool,
    pub problem: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Saved {
    id: String,
    name: String,
    uuid: String,
    kind: Kind,
    #[serde(default)]
    problem: Option<String>,
    /// Encrypted `Tokens`, only for Microsoft accounts.
    #[serde(default)]
    tokens: Option<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct State {
    accounts: Vec<Saved>,
    selected: Option<String>,
}

/// What the game is told about the player.
pub struct Login {
    pub name: String,
    pub uuid: String,
    pub kind: Kind,
    pub tokens: Option<Tokens>,
}

pub struct Accounts {
    file: PathBuf,
    cipher: XChaCha20Poly1305,
    state: Mutex<State>,
    test: bool,
    offline_only: bool,
}

/// The UUID that servers without account checks give to a name.
pub fn offline_uuid(name: &str) -> String {
    let mut hash: [u8; 16] = Md5::digest(format!("OfflinePlayer:{name}")).into();
    hash[6] = hash[6] & 0x0f | 0x30;
    hash[8] = hash[8] & 0x3f | 0x80;
    microsoft::uuid(&hash)
}

fn key(path: &Path) -> io::Result<[u8; 32]> {
    match fs::read(path) {
        Ok(bytes) => bytes.try_into().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("{} is damaged", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let key = random();
            store::write_bytes(path, &key)?;
            Ok(key)
        }
        Err(e) => Err(e),
    }
}

impl State {
    fn has_microsoft(&self) -> bool {
        self.accounts.iter().any(|a| a.kind == Kind::Microsoft)
    }
}

impl Accounts {
    pub fn open(config: &Path, test: bool, offline_only: bool) -> io::Result<Self> {
        let file = config.join("accounts.json");
        let cipher = XChaCha20Poly1305::new(&key(&config.join("accounts.key"))?.into());
        Ok(Self { state: Mutex::new(store::read(&file)?), file, cipher, test, offline_only })
    }

    fn encrypt(&self, id: &str, tokens: &Tokens) -> String {
        let nonce: [u8; 24] = random();
        let plain = serde_json::to_vec(tokens).expect("plain values");
        let mut sealed = nonce.to_vec();
        sealed.extend(self.cipher.encrypt(XNonce::from_slice(&nonce), Payload { msg: &plain, aad: id.as_bytes() }).expect("tokens are short"));
        STANDARD.encode(sealed)
    }

    /// None when the key or the file has changed since.
    fn decrypt(&self, id: &str, sealed: &str) -> Option<Tokens> {
        let sealed = STANDARD.decode(sealed).ok()?;
        let (nonce, sealed) = sealed.split_at_checked(24)?;
        serde_json::from_slice(&self.cipher.decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad: id.as_bytes() }).ok()?).ok()
    }

    /// Changes the list on disk first, then here.
    fn change<T>(&self, change: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let result = change(&mut next)?;
        store::write(&self.file, &next)?;
        *state = next;
        Ok(result)
    }

    pub fn list(&self) -> Vec<Account> {
        let state = self.state.lock().unwrap();
        let mut saved: Vec<Saved> = state.accounts.iter().filter(|a| !self.offline_only || a.kind != Kind::Microsoft).cloned().collect();
        if self.test {
            saved.push(Saved { id: TEST.into(), name: "TestPlayer".into(), uuid: offline_uuid("TestPlayer"), kind: Kind::Test, problem: None, tokens: None });
        }
        // Whatever is there plays when nothing was chosen, or the chosen one is gone.
        let selected = saved.iter().find(|a| Some(&a.id) == state.selected.as_ref()).or(saved.first()).map(|a| a.id.clone());
        let locked = !self.offline_only && !state.has_microsoft();
        let view = |a: Saved| {
            let problem = if a.kind == Kind::Offline && locked { Some("Sign in with Microsoft first".into()) } else { a.problem };
            Account { selected: Some(&a.id) == selected.as_ref(), id: a.id, name: a.name, uuid: a.uuid, kind: a.kind, problem }
        };
        saved.into_iter().map(view).collect()
    }

    pub fn selected(&self) -> Option<Account> {
        self.list().into_iter().find(|a| a.selected)
    }

    pub fn view(&self, client_id: &str) -> Value {
        let offline_allowed = self.offline_only || self.state.lock().unwrap().has_microsoft();
        let microsoft_ready = !self.offline_only && !client_id.is_empty();
        json!({ "accounts": self.list(), "offlineAllowed": offline_allowed, "microsoftReady": microsoft_ready, "offlineOnly": self.offline_only })
    }

    pub fn add_offline(&self, name: &str) -> Result<()> {
        self.change(|state| {
            if !self.offline_only && !state.has_microsoft() {
                return Err(Problem::forbidden("Offline accounts unlock once a Microsoft account that owns Minecraft is signed in here."));
            }
            if !(1..=16).contains(&name.len()) || !name.bytes().all(|b| b.is_ascii_graphic()) {
                return Err(Problem::bad("A name has 1 to 16 printable ASCII characters, with no spaces."));
            }
            // Case matters to the UUID, but two names that differ only in case would be a mistake.
            if state.accounts.iter().any(|a| a.kind == Kind::Offline && a.name.eq_ignore_ascii_case(name)) {
                return Err(Problem::conflict(format!("There already is an offline account called {name}.")));
            }
            let uuid = offline_uuid(name);
            let id = format!("offline-{uuid}");
            state.selected = Some(id.clone());
            state.accounts.push(Saved { id, name: name.into(), uuid, kind: Kind::Offline, problem: None, tokens: None });
            Ok(())
        })
    }

    pub fn select(&self, id: &str) -> Result<()> {
        if !self.list().iter().any(|a| a.id == id) {
            return Err(Problem::missing("This account is not here any more."));
        }
        self.change(|state| {
            state.selected = Some(id.into());
            Ok(())
        })
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        if id == TEST {
            return Err(Problem::conflict("The test account belongs to development mode and cannot be removed."));
        }
        self.change(|state| {
            let before = state.accounts.len();
            state.accounts.retain(|a| a.id != id);
            if state.accounts.len() == before { Err(Problem::missing("This account is not here any more.")) } else { Ok(()) }
        })
    }

    /// Adds someone who has just signed in, or renews them.
    pub fn signed_in(&self, player: Player) -> Result<()> {
        if self.offline_only {
            return Err(Problem::forbidden("Microsoft sign-in is disabled in offline-only mode."));
        }
        let id = format!("microsoft-{}", player.uuid);
        let saved = Saved { tokens: Some(self.encrypt(&id, &player.tokens)), id: id.clone(), name: player.name, uuid: player.uuid, kind: Kind::Microsoft, problem: None };
        self.change(|state| {
            match state.accounts.iter_mut().find(|a| a.id == id) {
                Some(old) => *old = saved,
                None => state.accounts.push(saved),
            }
            state.selected = Some(id);
            Ok(())
        })
    }

    fn renewed(&self, id: &str, player: &Player) -> Result<()> {
        self.change(|state| {
            // It may have been removed in the meantime.
            if let Some(old) = state.accounts.iter_mut().find(|a| a.id == id) {
                (old.name, old.problem, old.tokens) = (player.name.clone(), None, Some(self.encrypt(id, &player.tokens)));
            }
            Ok(())
        })
    }

    fn must_sign_in(&self, id: &str) -> Problem {
        let marked = self.change(|state| {
            state.accounts.iter_mut().filter(|a| a.id == id).for_each(|a| a.problem = Some(AGAIN.into()));
            Ok(())
        });
        marked.err().unwrap_or_else(|| Problem::conflict("Microsoft wants you to sign in again. Do that on the accounts page, then start the game."))
    }

    /// The selected account, with tokens that are good for a long session. `note` gets what the owner should know.
    pub async fn login(&self, net: &Net, client_id: &str, note: impl FnOnce(&str)) -> Result<Login> {
        let account = self.selected().ok_or_else(|| Problem::conflict("Add an account first."))?;
        let mut login = Login { name: account.name, uuid: account.uuid, kind: account.kind, tokens: None };
        match account.kind {
            Kind::Test => return Ok(login),
            Kind::Offline => return if self.offline_only || self.state.lock().unwrap().has_microsoft() { Ok(login) } else { Err(Problem::conflict("Offline accounts work only while a Microsoft account that owns Minecraft is signed in here.")) },
            Kind::Microsoft if self.offline_only => return Err(Problem::forbidden("Microsoft accounts are disabled in offline-only mode.")),
            Kind::Microsoft => {}
        }
        let sealed = self.state.lock().unwrap().accounts.iter().find(|a| a.id == account.id).and_then(|a| a.tokens.clone());
        let Some(tokens) = sealed.and_then(|s| self.decrypt(&account.id, &s)) else { return Err(self.must_sign_in(&account.id)) };
        if now() < tokens.obtained + HOUR && account.problem.is_none() {
            login.tokens = Some(tokens);
            return Ok(login);
        }
        let refused = if client_id.is_empty() {
            Refused::Problem(Problem::conflict("Set the Microsoft client ID in the settings first."))
        } else {
            match microsoft::refresh(net, client_id, &tokens.refresh).await {
                Ok(player) => {
                    self.renewed(&account.id, &player)?;
                    (login.name, login.tokens) = (player.name, Some(player.tokens));
                    return Ok(login);
                }
                Err(refused) => refused,
            }
        };
        match refused {
            Refused::Again => Err(self.must_sign_in(&account.id)),
            Refused::Problem(problem) if now() + HOUR < tokens.expires => {
                note(&format!("The sign-in could not be renewed; the last one still works for {} hours. {}", (tokens.expires - now()) / HOUR, problem.text));
                login.tokens = Some(tokens);
                Ok(login)
            }
            Refused::Problem(problem) => Err(problem),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Folder, endpoints, serve};
    use axum::extract::{Form, State as Shared};
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    /// Microsoft, Xbox and Minecraft, failing as told.
    #[derive(Default)]
    struct Fake {
        fail: Mutex<&'static str>,
        polls: Mutex<u32>,
    }

    type At = Shared<Arc<Fake>>;
    type Answer = (StatusCode, Json<Value>);

    fn yes(value: Value) -> Answer {
        (StatusCode::OK, Json(value))
    }

    fn no(status: u16, value: Value) -> Answer {
        (StatusCode::from_u16(status).unwrap(), Json(value))
    }

    async fn token(Shared(fake): At, Form(form): Form<HashMap<String, String>>) -> Answer {
        let fail = *fake.fail.lock().unwrap();
        if form["grant_type"] == "refresh_token" {
            return match fail {
                "revoked" => no(400, json!({"error": "invalid_grant"})),
                "down" => no(503, json!({})),
                _ => yes(json!({"access_token": "ms", "refresh_token": "refresh-2"})),
            };
        }
        assert_eq!(form["device_code"], "device");
        let mut polls = fake.polls.lock().unwrap();
        *polls += 1;
        match (*polls, fail) {
            (1, _) => no(400, json!({"error": "authorization_pending"})),
            (_, "declined") => no(400, json!({"error": "authorization_declined"})),
            _ => yes(json!({"access_token": "ms", "refresh_token": "refresh-1"})),
        }
    }

    async fn fake() -> (Arc<Fake>, Net) {
        let fake = Arc::new(Fake::default());
        let router = Router::new()
            .route("/microsoft/devicecode", post(|Shared(f): At, Form(form): Form<HashMap<String, String>>| async move {
                assert_eq!(form["scope"], "XboxLive.signin offline_access");
                match *f.fail.lock().unwrap() {
                    "client" => no(400, json!({"error": "unauthorized_client", "error_description": "AADSTS700016: Application not found"})),
                    _ => yes(json!({"user_code": "ABCD", "device_code": "device", "verification_uri": "https://microsoft.com/link", "expires_in": 900, "interval": 0})),
                }
            }))
            .route("/microsoft/token", post(token))
            .route("/xbox/user/authenticate", post(|Json(body): Json<Value>| async move {
                assert_eq!(body["Properties"]["RpsTicket"], "d=ms");
                yes(json!({"Token": "user"}))
            }))
            .route("/xsts/xsts/authorize", post(|Shared(f): At, Json(body): Json<Value>| async move {
                assert_eq!(body["RelyingParty"], "rp://api.minecraftservices.com/");
                match *f.fail.lock().unwrap() {
                    "noxbox" => no(401, json!({"XErr": 2148916233u64})),
                    "child" => no(401, json!({"XErr": 2148916238u64})),
                    "region" => no(401, json!({"XErr": 2148916235u64})),
                    _ => yes(json!({"Token": "xsts", "DisplayClaims": {"xui": [{"uhs": "hash"}]}})),
                }
            }))
            .route("/minecraft/authentication/login_with_xbox", post(|Shared(f): At, Json(body): Json<Value>| async move {
                assert_eq!(body["identityToken"], "XBL3.0 x=hash;xsts");
                match *f.fail.lock().unwrap() {
                    "unapproved" => no(403, json!({"errorMessage": "Invalid app registration"})),
                    _ => yes(json!({"access_token": "minecraft-token", "expires_in": 86400})),
                }
            }))
            .route("/minecraft/entitlements/license", get(|Shared(f): At| async move {
                let owns = *f.fail.lock().unwrap() != "poor";
                yes(json!({"items": if owns { json!([{"name": "game_minecraft"}]) } else { json!([]) }}))
            }))
            .route("/minecraft/minecraft/profile", get(|Shared(f): At| async move {
                match *f.fail.lock().unwrap() {
                    "nameless" => no(404, json!({})),
                    _ => yes(json!({"id": "069a79f444e94726a5befca90e38aaf5", "name": "Owner"})),
                }
            }))
            .with_state(fake.clone());
        let net = Net::new(endpoints(&serve(router).await));
        (fake, net)
    }

    async fn sign_in(net: &Net) -> Result<Player> {
        let code = microsoft::begin(net, "id").await?;
        microsoft::wait(net, "id", code).await
    }

    #[tokio::test]
    async fn signs_in_and_renews() {
        let ((fake, net), folder) = (fake().await, Folder::new());
        let accounts = Accounts::open(&folder.0, true, false).unwrap();
        assert_eq!(accounts.selected().unwrap().kind, Kind::Test);
        assert_eq!(accounts.add_offline("Steve").unwrap_err().status, StatusCode::FORBIDDEN);

        accounts.signed_in(sign_in(&net).await.unwrap()).unwrap();
        let owner = accounts.selected().unwrap();
        assert_eq!((owner.name.as_str(), owner.uuid.as_str(), owner.kind), ("Owner", "069a79f4-44e9-4726-a5be-fca90e38aaf5", Kind::Microsoft));

        let on_disk = fs::read_to_string(folder.0.join("accounts.json")).unwrap();
        let shown = accounts.view("id").to_string();
        for secret in ["minecraft-token", "refresh-1"] {
            assert!(!on_disk.contains(secret) && !shown.contains(secret));
        }
        assert_eq!(fs::metadata(folder.0.join("accounts.key")).unwrap().permissions().mode() & 0o777, 0o600);

        // A fresh token is used as it is; an old one is renewed, and what is new is kept.
        let age = |hours: u64| {
            let mut tokens = accounts.decrypt(&owner.id, accounts.state.lock().unwrap().accounts[0].tokens.as_ref().unwrap()).unwrap();
            (tokens.obtained, tokens.expires) = (now() - hours * HOUR, now() + 24 * HOUR - hours * HOUR);
            accounts.state.lock().unwrap().accounts[0].tokens = Some(accounts.encrypt(&owner.id, &tokens));
        };
        let login = async || accounts.login(&net, "id", |_| {}).await;
        assert_eq!(login().await.unwrap().tokens.unwrap().refresh, "refresh-1");
        age(2);
        assert_eq!(login().await.unwrap().tokens.unwrap().refresh, "refresh-2");

        // Microsoft being down does not matter while the last token is good, but does afterwards.
        *fake.fail.lock().unwrap() = "down";
        age(2);
        assert!(login().await.is_ok());
        age(24);
        assert_eq!(login().await.err().unwrap().status, StatusCode::BAD_GATEWAY);
        *fake.fail.lock().unwrap() = "revoked";
        assert_eq!(login().await.err().unwrap().status, StatusCode::CONFLICT);
        assert_eq!(accounts.selected().unwrap().problem.as_deref(), Some(AGAIN));

        // Offline accounts live only beside a Microsoft account.
        for bad in ["", "seventeen_letters", "sp ace", "Jos\u{e9}", "a\nb"] {
            assert_eq!(accounts.add_offline(bad).unwrap_err().status, StatusCode::BAD_REQUEST);
        }
        accounts.add_offline("Steve").unwrap();
        assert!(accounts.add_offline("steve").is_err());
        assert_eq!(login().await.unwrap().name, "Steve");
        let again = Accounts::open(&folder.0, false, false).unwrap();
        assert_eq!(again.list().len(), 2);
        again.remove(&owner.id).unwrap();
        assert!(again.login(&net, "id", |_| {}).await.is_err());
        assert!(again.selected().unwrap().problem.is_some());
        assert!(again.add_offline("Alex").is_err());
    }

    #[tokio::test]
    async fn explains_failures() {
        let (fake, net) = fake().await;
        for (fail, says) in [
            ("client", "does not know this client ID"),
            ("declined", "declined"),
            ("noxbox", "no Xbox profile"),
            ("child", "child account"),
            ("region", "country or region"),
            ("unapproved", "not approved"),
            ("poor", "does not own"),
            ("nameless", "no player name"),
        ] {
            *fake.fail.lock().unwrap() = fail;
            *fake.polls.lock().unwrap() = 0;
            let problem = sign_in(&net).await.err().unwrap();
            assert!(problem.text.contains(says), "{fail}: {}", problem.text);
        }
    }

    #[test]
    fn offline_uuids_are_the_usual_ones() {
        assert_eq!(offline_uuid("Notch"), "b50ad385-829d-3141-a216-7e7d7539ba7f");
    }

    #[test]
    fn tokens_belong_to_one_account() {
        let folder = Folder::new();
        let accounts = Accounts::open(&folder.0, false, false).unwrap();
        let tokens = Tokens { refresh: "r".into(), access: "a".into(), obtained: 1, expires: 2, xuid: "x".into() };
        let sealed = accounts.encrypt("one", &tokens);
        assert!(accounts.decrypt("one", &sealed) == Some(tokens));
        assert!(accounts.decrypt("two", &sealed).is_none());
        assert!(accounts.decrypt("one", "AAAA").is_none());
    }

    #[tokio::test]
    async fn offline_only_allows_offline_accounts_without_microsoft() {
        let ((_, net), folder) = (fake().await, Folder::new());
        let accounts = Accounts::open(&folder.0, false, true).unwrap();
        let view = accounts.view("11111111-2222-3333-4444-555555555555");
        assert_eq!((view["offlineOnly"].as_bool(), view["offlineAllowed"].as_bool(), view["microsoftReady"].as_bool()), (Some(true), Some(true), Some(false)));

        accounts.add_offline(".Steve").unwrap();
        let selected = accounts.selected().unwrap();
        assert_eq!((selected.name.as_str(), selected.kind, selected.problem), (".Steve", Kind::Offline, None));
        let login = accounts.login(&net, "", |_| {}).await.unwrap();
        assert_eq!((login.name.as_str(), login.kind, login.tokens.is_none()), (".Steve", Kind::Offline, true));

        let player = sign_in(&net).await.unwrap();
        assert_eq!(accounts.signed_in(player.clone()).unwrap_err().status, StatusCode::FORBIDDEN);

        // Existing Microsoft accounts on disk stay hidden in offline-only mode, and come back when normal mode resumes.
        let normal = Accounts::open(&folder.0, false, false).unwrap();
        normal.signed_in(player).unwrap();
        assert_eq!(normal.list().len(), 2);
        let offline = Accounts::open(&folder.0, false, true).unwrap();
        assert_eq!(offline.list().len(), 1);
        assert_eq!(offline.selected().unwrap().name, ".Steve");
        assert!(offline.login(&net, "", |_| {}).await.is_ok());
        let back = Accounts::open(&folder.0, false, false).unwrap();
        assert_eq!(back.list().len(), 2);
    }
}
