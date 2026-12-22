//! Talking to the services the launcher needs, with patience for bad connections.
use crate::problem::{Problem, Result};
use crate::store::random;
use reqwest::redirect::Policy;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;

/// Where each service is. Only tests use other places than these.
pub struct Endpoints {
    pub versions: String,
    pub java: String,
    /// Where asset files are, by hash.
    pub assets: String,
    pub fabric: String,
    pub modrinth: String,
    /// The one place mods and icons may come from.
    pub modrinth_files: String,
    pub microsoft: String,
    pub xbox: String,
    pub xsts: String,
    pub minecraft: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        let at = |url: &str| url.to_owned();
        Self {
            versions: at("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json"),
            java: at("https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json"),
            assets: at("https://resources.download.minecraft.net"),
            fabric: at("https://meta.fabricmc.net"),
            modrinth: at("https://api.modrinth.com/v2"),
            modrinth_files: at("https://cdn.modrinth.com/"),
            microsoft: at("https://login.microsoftonline.com/consumers/oauth2/v2.0"),
            xbox: at("https://user.auth.xboxlive.com"),
            xsts: at("https://xsts.auth.xboxlive.com"),
            minecraft: at("https://api.minecraftservices.com"),
        }
    }
}

/// Why a request failed, and whether trying again could help.
#[derive(Debug)]
pub enum Fault {
    Passing(String),
    Final(Problem),
}

impl From<Fault> for Problem {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Passing(text) => Problem::upstream(format!("{text}. Check the server's internet connection and try again.")),
            Fault::Final(problem) => problem,
        }
    }
}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self {
        Self::Final(e.into())
    }
}

impl From<reqwest::Error> for Fault {
    fn from(e: reqwest::Error) -> Self {
        let host = e.url().and_then(|u| u.host_str()).unwrap_or("The other server").to_owned();
        let what = if e.is_connect() { "could not be reached" } else if e.is_timeout() { "took too long to answer" } else { "broke off the connection" };
        Self::Passing(format!("{host} {what}"))
    }
}

pub const TRIES: u32 = 5;

/// Waits longer after each failure, and not the same time as the other downloads.
pub async fn back_off(failures: u32) {
    let [random] = random::<1>();
    tokio::time::sleep(Duration::from_millis((250 << failures) + u64::from(random) * 2)).await;
}

pub struct Net {
    client: Client,
    pub at: Endpoints,
}

impl Net {
    pub fn new(at: Endpoints) -> Self {
        // Addresses there can come from the page or a mod's author, so none may lead on to a server we did not mean to ask.
        let files = at.modrinth_files.clone();
        let redirects = Policy::custom(move |next| {
            let leaves = next.previous().iter().any(|u| u.as_str().starts_with(&files)) && !next.url().as_str().starts_with(&files);
            if leaves { next.stop() } else { Policy::default().redirect(next) }
        });
        let client = Client::builder()
            .redirect(redirects)
            .user_agent("web-launcher")
            .https_only(!cfg!(test))
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .expect("the TLS setup is built in");
        Self { client, at }
    }

    pub fn request(&self, method: Method, url: &str) -> RequestBuilder {
        self.client.request(method, url)
    }

    pub fn get(&self, url: &str) -> RequestBuilder {
        self.request(Method::GET, url)
    }

    /// Sends once. Only a successful answer counts.
    pub async fn send(&self, request: RequestBuilder) -> std::result::Result<Response, Fault> {
        self.judge(request.send().await?)
    }

    fn judge(&self, answer: Response) -> std::result::Result<Response, Fault> {
        let status = answer.status();
        let host = answer.url().host_str().unwrap_or_default();
        match status {
            s if s.is_success() => Ok(answer),
            StatusCode::NOT_FOUND => Err(Fault::Final(Problem::missing(format!("{host} does not have this.")))),
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS => Err(Fault::Passing(format!("{host} is busy"))),
            s if s.is_server_error() => Err(Fault::Passing(format!("{host} has a problem (status {})", s.as_u16()))),
            s => Err(Fault::Final(Problem::upstream(format!("{host} refused the request (status {}).", s.as_u16())))),
        }
    }

    /// Sends, and again after passing failures.
    pub async fn bytes(&self, request: RequestBuilder) -> Result<Vec<u8>> {
        for failures in 1.. {
            let once = request.try_clone().expect("the body is not a stream");
            let result = async { Ok::<_, Fault>(self.send(once).await?.bytes().await?) }.await;
            match result {
                Ok(bytes) => return Ok(bytes.into()),
                Err(Fault::Passing(_)) if failures < TRIES => back_off(failures).await,
                Err(fault) => return Err(fault.into()),
            }
        }
        unreachable!()
    }

    /// What is at an address and the server's tag for it, or None if it still is what had the given tag.
    pub async fn newer(&self, url: &str, tag: Option<&str>, tries: u32) -> Result<Option<(Option<String>, Vec<u8>)>> {
        use reqwest::header::{ETAG, IF_NONE_MATCH};
        for failures in 1.. {
            let request = self.get(url);
            let request = if let Some(tag) = tag { request.header(IF_NONE_MATCH, tag) } else { request };
            let result = async {
                let answer = request.send().await?;
                if answer.status() == StatusCode::NOT_MODIFIED && tag.is_some() {
                    return Ok(None);
                }
                let answer = self.judge(answer)?;
                let tag = answer.headers().get(ETAG).and_then(|t| t.to_str().ok()).map(str::to_owned);
                Ok::<_, Fault>(Some((tag, answer.bytes().await?.into())))
            };
            match result.await {
                Err(Fault::Passing(_)) if failures < tries => back_off(failures).await,
                other => return Ok(other?),
            }
        }
        unreachable!()
    }

    pub async fn json<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        parse(&self.bytes(request).await?)
    }

    /// Sends once and hands back whatever answer comes, for services that explain their refusals in it.
    pub async fn exchange(&self, request: RequestBuilder) -> Result<(StatusCode, Value)> {
        let read = async {
            let answer = request.send().await?;
            Ok::<_, reqwest::Error>((answer.status(), answer.bytes().await?))
        };
        let (status, body) = read.await.map_err(Fault::from)?;
        Ok((status, serde_json::from_slice(&body).unwrap_or_default()))
    }
}

pub fn parse<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| Problem::upstream(format!("A server sent something unexpected: {e}. Try again later.")))
}
