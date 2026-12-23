//! Signing in with Microsoft: device code -> Microsoft -> Xbox Live -> XSTS -> Minecraft.
use crate::net::Net;
use crate::problem::{Problem, Result};
use crate::store::{hex, now, random};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

const SCOPE: &str = "XboxLive.signin offline_access";

/// What must never leave this server, except to the game and to the services themselves.
#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Tokens {
    pub refresh: String,
    pub access: String,
    pub obtained: u64,
    pub expires: u64,
    pub xuid: String,
}

#[derive(Clone)]
pub struct Player {
    pub name: String,
    pub uuid: String,
    pub tokens: Tokens,
}

#[derive(Clone, Debug, Serialize)]
pub struct Code {
    pub code: String,
    pub url: String,
    pub expires: u64,
    #[serde(skip)]
    device: String,
    #[serde(skip)]
    interval: u64,
}

/// `Again` means that only the person can help, by signing in anew.
#[derive(Debug)]
pub enum Refused {
    Again,
    Problem(Problem),
}

impl From<Problem> for Refused {
    fn from(problem: Problem) -> Self {
        Self::Problem(problem)
    }
}

fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn wanted(value: &Value, key: &str, who: &str) -> Result<String> {
    let found = text(value, key);
    if found.is_empty() { Err(Problem::upstream(format!("{who} sent an answer that was not understood. Try again later."))) } else { Ok(found) }
}

/// Microsoft's errors that mean the client ID, not the person, is the problem.
fn client_problem(answer: &Value) -> Option<Problem> {
    let about = text(answer, "error_description");
    let has = |code: &str| about.contains(code);
    let sentence = if has("AADSTS700016") || has("AADSTS900023") || has("AADSTS7000112") {
        "Microsoft does not know this client ID. Check it in the settings, and that the app allows personal Microsoft accounts."
    } else if has("AADSTS7000218") || has("AADSTS70002") || text(answer, "error") == "invalid_client" {
        "This client ID does not allow device codes. In Azure, open the app's Authentication page and turn on \"Allow public client flows\"."
    } else if has("AADSTS50059") || has("AADSTS9002331") || has("AADSTS9002346") || text(answer, "error") == "unauthorized_client" {
        "This client ID does not work with personal Microsoft accounts. In Azure, allow them as a supported account type."
    } else {
        return None;
    };
    Some(Problem::conflict(sentence))
}

fn unexpected(who: &str, status: StatusCode) -> Problem {
    let what = if status == StatusCode::TOO_MANY_REQUESTS { "is getting too many requests. Wait some minutes and" } else { "refused the sign-in" };
    let end = if status == StatusCode::TOO_MANY_REQUESTS { " try again.".to_owned() } else { format!(" (status {}). Try again later.", status.as_u16()) };
    Problem::upstream(format!("{who} {what}{end}"))
}

pub async fn begin(net: &Net, client_id: &str) -> Result<Code> {
    let request = net.request(Method::POST, &format!("{}/devicecode", net.at.microsoft)).form(&[("client_id", client_id), ("scope", SCOPE)]);
    let (status, answer) = net.exchange(request).await?;
    if !status.is_success() {
        return Err(client_problem(&answer).unwrap_or_else(|| unexpected("Microsoft", status)));
    }
    Ok(Code {
        code: wanted(&answer, "user_code", "Microsoft")?,
        url: wanted(&answer, "verification_uri", "Microsoft")?,
        device: wanted(&answer, "device_code", "Microsoft")?,
        expires: now() + answer["expires_in"].as_u64().unwrap_or(900) * 1000,
        interval: answer["interval"].as_u64().unwrap_or(5),
    })
}

/// Waits until the person has entered the code, then signs in.
pub async fn wait(net: &Net, client_id: &str, code: Code) -> Result<Player> {
    let mut interval = code.interval;
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        if now() > code.expires {
            return Err(Problem::conflict("The code was not used in time. Start again to get a new one."));
        }
        let form = [("client_id", client_id), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", &code.device)];
        // A broken connection now and then does not matter while waiting.
        let Ok((status, answer)) = net.exchange(token_request(net, &form)).await else { continue };
        if status.is_success() {
            return player(net, &answer).await;
        }
        match answer["error"].as_str().unwrap_or_default() {
            "authorization_pending" => {}
            "slow_down" => interval += 5,
            "authorization_declined" | "access_denied" => return Err(Problem::conflict("The sign-in was declined on Microsoft's page.")),
            "expired_token" | "bad_verification_code" => return Err(Problem::conflict("The code was not used in time. Start again to get a new one.")),
            _ if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS => interval += 5,
            _ => return Err(client_problem(&answer).unwrap_or_else(|| unexpected("Microsoft", status))),
        }
    }
}

fn token_request(net: &Net, form: &[(&str, &str)]) -> reqwest::RequestBuilder {
    net.request(Method::POST, &format!("{}/token", net.at.microsoft)).form(form)
}

pub async fn refresh(net: &Net, client_id: &str, refresh: &str) -> std::result::Result<Player, Refused> {
    let form = [("client_id", client_id), ("grant_type", "refresh_token"), ("refresh_token", refresh), ("scope", SCOPE)];
    let (status, answer) = net.exchange(token_request(net, &form)).await?;
    if status.is_success() {
        return Ok(player(net, &answer).await?);
    }
    if let Some(problem) = client_problem(&answer) {
        return Err(problem.into());
    }
    match answer["error"].as_str().unwrap_or_default() {
        "invalid_grant" | "interaction_required" | "consent_required" | "login_required" => Err(Refused::Again),
        _ => Err(unexpected("Microsoft", status).into()),
    }
}

fn xbox_problem(status: StatusCode, answer: &Value) -> Problem {
    let sentence = match answer["XErr"].as_u64() {
        Some(2148916227) => "Xbox has banned this account.",
        Some(2148916229) => "A parent has to allow this account to play online, at account.microsoft.com/family.",
        Some(2148916233) => "This Microsoft account has no Xbox profile yet. Create one at xbox.com/live, then sign in again.",
        Some(2148916234) => "This account has to accept Xbox's terms first. Sign in once at xbox.com, then try again.",
        Some(2148916235) => "Xbox Live is not available in this account's country or region.",
        Some(2148916236 | 2148916237) => "This account needs to prove its owner's age first. Sign in at xbox.com and follow the steps there.",
        Some(2148916238) => "This is a child account. An adult has to add it to a family at account.microsoft.com/family first.",
        _ => return unexpected("Xbox Live", status),
    };
    Problem::conflict(sentence)
}

async fn xbox(net: &Net, url: String, properties: Value, party: &str) -> Result<Value> {
    let body = json!({ "Properties": properties, "RelyingParty": party, "TokenType": "JWT" });
    let (status, answer) = net.exchange(net.request(Method::POST, &url).header("Accept", "application/json").json(&body)).await?;
    if status.is_success() { Ok(answer) } else { Err(xbox_problem(status, &answer)) }
}

/// From Microsoft's tokens to a player who may start the game.
async fn player(net: &Net, microsoft: &Value) -> Result<Player> {
    let ticket = format!("d={}", wanted(microsoft, "access_token", "Microsoft")?);
    let refresh = wanted(microsoft, "refresh_token", "Microsoft")?;
    let properties = json!({ "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": ticket });
    let user = xbox(net, format!("{}/user/authenticate", net.at.xbox), properties, "http://auth.xboxlive.com").await?;
    let properties = json!({ "SandboxId": "RETAIL", "UserTokens": [wanted(&user, "Token", "Xbox Live")?] });
    let xsts = xbox(net, format!("{}/xsts/authorize", net.at.xsts), properties, "rp://api.minecraftservices.com/").await?;
    let hash = wanted(&xsts["DisplayClaims"]["xui"][0], "uhs", "Xbox Live")?;

    let identity = format!("XBL3.0 x={hash};{}", wanted(&xsts, "Token", "Xbox Live")?);
    let request = net.request(Method::POST, &format!("{}/authentication/login_with_xbox", net.at.minecraft)).json(&json!({ "identityToken": identity }));
    let (status, login) = net.exchange(request).await?;
    if status == StatusCode::FORBIDDEN {
        return Err(Problem::conflict("Mojang has not approved this client ID yet. Request it at aka.ms/mce-reviewappid; until then nobody can sign in with it."));
    }
    if !status.is_success() {
        return Err(unexpected("Minecraft", status));
    }
    let access = wanted(&login, "access_token", "Minecraft")?;
    let ask = |path: String| net.exchange(net.get(&format!("{}{path}", net.at.minecraft)).bearer_auth(&access));

    // This one also knows about Game Pass, unlike /entitlements/mcstore.
    let (status, owned) = ask(format!("/entitlements/license?requestId={}", uuid(&random()))).await?;
    if !status.is_success() {
        return Err(unexpected("Minecraft", status));
    }
    let owns = owned["items"].as_array().is_some_and(|items| items.iter().any(|i| matches!(i["name"].as_str(), Some("product_minecraft" | "game_minecraft"))));
    if !owns {
        return Err(Problem::conflict("This Microsoft account does not own Minecraft: Java Edition. Sign in with the one that bought it."));
    }
    let (status, profile) = ask("/minecraft/profile".into()).await?;
    if status == StatusCode::NOT_FOUND {
        return Err(Problem::conflict("This account owns Minecraft but has no player name yet. Choose one at minecraft.net, then sign in again."));
    }
    if !status.is_success() {
        return Err(unexpected("Minecraft", status));
    }
    let obtained = now();
    let tokens = Tokens { refresh, xuid: xuid(&access), expires: obtained + login["expires_in"].as_u64().unwrap_or(86400) * 1000, access, obtained };
    Ok(Player { name: wanted(&profile, "name", "Minecraft")?, uuid: dashed(&wanted(&profile, "id", "Minecraft")?), tokens })
}

/// The Xbox user ID, which the game only reports back; it is written inside the token.
fn xuid(token: &str) -> String {
    let claims = token.split('.').nth(1).and_then(|part| URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).ok());
    claims.and_then(|c| serde_json::from_slice::<Value>(&c).ok()).map(|c| text(&c, "xuid")).unwrap_or_default()
}

pub fn dashed(id: &str) -> String {
    match id.len() {
        32 if id.is_ascii() => format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..]),
        _ => id.to_owned(),
    }
}

pub fn uuid(bytes: &[u8; 16]) -> String {
    dashed(&hex(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_xuid() {
        let token = format!("x.{}.y", URL_SAFE_NO_PAD.encode(r#"{"xuid":"2535","sub":"a"}"#));
        assert_eq!(xuid(&token), "2535");
        assert_eq!(xuid("not a token"), "");
    }
}
