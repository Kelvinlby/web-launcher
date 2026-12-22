//! Origins, cookies, bodies and errors.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::header::{COOKIE, HOST, ORIGIN, RETRY_AFTER, USER_AGENT};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde_json::json;
use std::net::IpAddr;

#[derive(Debug)]
pub struct Error {
    status: StatusCode,
    message: String,
    retry_after: Option<u64>,
}

pub type Result<T = Response> = std::result::Result<T, Error>;

impl Error {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self { status, message: message.into(), retry_after: None }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    /// A wrong password or code. Not 401, which always means that the login itself is missing.
    pub fn wrong(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn signed_out() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "You are not signed in. Sign in and try again.")
    }

    pub fn wait(ms: u64) -> Self {
        let seconds = ms.div_ceil(1000);
        let time = match seconds {
            1 => "1 second".into(),
            2..120 => format!("{seconds} seconds"),
            _ => format!("{} minutes", seconds.div_ceil(60)),
        };
        let message = format!("Too many attempts. Try again in {time}.");
        Self { status: StatusCode::TOO_MANY_REQUESTS, message, retry_after: Some(seconds) }
    }

    pub fn save(error: std::io::Error) -> Self {
        let message = format!("The server could not save this ({error}). Check its free disk space and try again.");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(json!({ "error": self.message }))).into_response();
        if let Some(seconds) = self.retry_after {
            response.headers_mut().insert(RETRY_AFTER, seconds.into());
        }
        response
    }
}

/// A JSON body whose rejections are JSON too.
pub struct Input<T>(pub T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Input<T> {
    type Rejection = Error;

    async fn from_request(request: Request, state: &S) -> Result<Self> {
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(rejection) => Err(Error::new(
                rejection.status(),
                match rejection {
                    JsonRejection::MissingJsonContentType(_) => "The request has to be JSON.",
                    JsonRejection::BytesRejection(_) => "The request is too large or was cut off.",
                    _ => "The request is not in the expected form. Reload the page and try again.",
                },
            )),
        }
    }
}

/// The only value of a header. Two different ones could be read differently by a proxy.
fn single<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// Where the browser believes it is.
#[derive(Clone)]
pub struct Site {
    pub origin: String,
    pub secure: bool,
}

impl Site {
    /// None unless `Origin` names the host that the request was sent to.
    pub fn of(headers: &HeaderMap) -> Option<Self> {
        let origin = single(headers, &ORIGIN)?;
        let (secure, host) = match origin.strip_prefix("https://") {
            Some(host) => (true, host),
            None => (false, origin.strip_prefix("http://")?),
        };
        host.eq_ignore_ascii_case(single(headers, &HOST)?).then(|| Self { origin: origin.into(), secure })
    }
}

/// The host name without its port, if passkeys can belong to it: browsers refuse them for bare addresses.
pub fn domain(headers: &HeaderMap) -> Option<String> {
    let host = single(headers, &HOST)?;
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name).to_ascii_lowercase();
    let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.');
    (valid && name.parse::<IpAddr>().is_err()).then_some(name)
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let all = headers.get_all(COOKIE).iter().filter_map(|value| value.to_str().ok());
    all.flat_map(|value| value.split(';')).find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

/// `value` must be of characters that need no quoting. An age of 0 removes the cookie.
pub fn set_cookie(name: &str, value: &str, seconds: u64, secure: bool) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    let text = format!("{name}={value}; Path=/; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}");
    text.try_into().expect("cookie of plain characters")
}

/// Which client a reverse proxy says it speaks for: the last entry, as the others come from the client itself.
/// IPv6 networks count as one, since a single customer gets a whole /64.
pub fn forwarded_for(headers: &HeaderMap) -> Option<String> {
    let value = headers.get_all("x-forwarded-for").iter().next_back()?;
    let last = value.to_str().unwrap_or_default().rsplit(',').next().unwrap_or_default().trim();
    Some(match last.parse::<IpAddr>() {
        Ok(IpAddr::V6(ip)) if ip.to_ipv4_mapped().is_none() => format!("{:x?}", &ip.segments()[..4]),
        Ok(ip) => ip.to_canonical().to_string(),
        Err(_) => "unknown".into(),
    })
}

/// Such as "Firefox on Linux".
pub fn browser(headers: &HeaderMap) -> String {
    let agent = headers.get(USER_AGENT).and_then(|value| value.to_str().ok()).unwrap_or_default();
    let find = |names: &[(&str, &'static str)]| names.iter().find(|(part, _)| agent.contains(part)).map(|&(_, name)| name);
    // Most browsers also name the ones they resemble, so the order matters.
    let browser = find(&[
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = find(&[
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("CrOS", "ChromeOS"),
        ("Linux", "Linux"),
    ]);
    match (browser, system) {
        (Some(browser), Some(system)) => format!("{browser} on {system}"),
        (Some(name), None) | (None, Some(name)) => name.into(),
        (None, None) => "Unknown browser".into(),
    }
}
