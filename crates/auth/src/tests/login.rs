use super::*;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn setting_up() {
    let server = Server::new();
    let mut browser = Browser::new(&server);
    assert_eq!(browser.get("state").await.ok(), json!({ "setup": true, "step": "setup", "methods": [] }));
    let code = server.auth.setup_code().unwrap();
    let begin = |code: &str, password: &str| json!({ "code": code, "password": password });
    browser.post("setup/begin", begin("AAAA", PASSWORD)).await.refused(403, "setup code");
    browser.post("setup/begin", begin("", PASSWORD)).await.refused(403, "setup code");
    browser.post("setup/begin", begin(&code, "ninechars")).await.refused(400, "at least 10");
    browser.post("setup/finish", json!({ "code": code, "totp": "123456" })).await.refused(400, "password first");
    browser.password(PASSWORD).await.refused(409, "Set up");

    let answer = browser.post("setup/begin", begin(&code, PASSWORD)).await.ok();
    let secret = answer["totpSecret"].as_str().unwrap();
    assert_eq!(
        answer["totpUri"],
        format!(
            "otpauth://totp/Web%20Launcher:localhost?secret={secret}&issuer=Web%20Launcher&algorithm=SHA1&digits=6&period=30"
        )
    );
    let totp = server.code(secret);
    let wrong = if totp == "000000" { "000001" } else { "000000" };
    browser.post("setup/finish", json!({ "code": code, "totp": wrong })).await.refused(403, "not right");
    browser.post("setup/finish", json!({ "code": "A", "totp": totp })).await.refused(403, "setup code");
    assert!(!server.dir.join("owner.json").exists());
    assert_eq!(browser.guarded().await, 401);

    let answer = browser.post("setup/finish", json!({ "code": code, "totp": totp })).await;
    assert_eq!(answer.headers["cache-control"], "no-store");
    let codes = answer.ok()["recoveryCodes"].as_array().unwrap().clone();
    assert_eq!(codes.len(), 10);
    assert!(codes.iter().all(|code| code.as_str().unwrap().len() == 9 && code.as_str().unwrap().as_bytes()[4] == b'-'));
    assert_eq!(browser.get("state").await.ok(), json!({ "setup": false, "step": "done", "methods": ["totp"] }));
    assert_eq!(browser.guarded().await, 200);

    assert_eq!(server.auth.setup_code(), None);
    browser.post("setup/begin", begin(&code, PASSWORD)).await.refused(409, "already set up");
    browser.post("setup/finish", json!({ "code": code, "totp": totp })).await.refused(409, "already set up");

    // Nothing that opens a session is on the disk, and nobody else can read what is.
    let (owner, sessions) = (server.file("owner.json"), server.file("sessions.json"));
    assert!(!owner.contains(PASSWORD) && !owner.contains(codes[0].as_str().unwrap()));
    assert!(!sessions.contains(&browser.cookies["wl_session"]));
    for name in ["owner.json", "sessions.json"] {
        assert_eq!(server.dir.join(name).metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(server.dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
}

#[tokio::test]
async fn signing_in_takes_both_steps() {
    let mut server = Server::new();
    let (_, secret, codes) = server.set_up().await;
    let mut browser = Browser::new(&server);
    assert_eq!(browser.step().await, "password");
    browser.totp(&server.next_code(&secret)).await.refused(401, "password again");
    browser.password("wrong password").await.refused(403, "password is not right");
    assert_eq!(browser.password(PASSWORD).await.ok()["step"], "second");

    // The first step alone opens nothing.
    assert_eq!(browser.step().await, "second");
    assert_eq!(browser.guarded().await, 401);
    browser.get("security").await.refused(401, "not signed in");
    browser.post("recovery", json!({ "password": PASSWORD })).await.refused(401, "not signed in");
    browser.post("passkeys/begin", json!({})).await.refused(401, "not signed in");

    browser.totp("12345").await.refused(403, "neither");
    let half = browser.cookies["wl_session"].clone();
    let code = server.next_code(&secret);
    let typed = format!("{} {}", &code[..3], &code[3..]);
    assert_eq!(browser.totp(&typed).await.ok()["step"], "done");
    assert_ne!(browser.cookies["wl_session"], half);
    assert_eq!(browser.guarded().await, 200);

    // The old token is dead, the used code too, even after a restart.
    let mut thief = Browser::new(&server);
    thief.cookies.insert("wl_session".into(), half);
    assert_eq!(thief.step().await, "password");
    server.restart();
    let mut second = Browser::new(&server);
    second.password(PASSWORD).await.ok();
    second.totp(&code).await.refused(403, "already used");

    // A recovery code works once, however it is typed.
    let typed = codes[3].to_uppercase().replace('-', " ");
    second.totp(&typed).await.ok();
    assert_eq!(second.get("security").await.ok()["recoveryCodesLeft"], 9);
    let mut third = Browser::new(&server);
    third.password(PASSWORD).await.ok();
    third.totp(&codes[3]).await.refused(403, "neither");
    third.totp(&codes[4]).await.ok();

    // The restart kept the first session.
    browser.app = server.app();
    assert_eq!(browser.guarded().await, 200);
}

#[tokio::test]
async fn sessions_end() {
    let server = Server::new();
    let (mut browser, secret, _) = server.set_up().await;
    let mut other = Browser::new(&server);
    other.headers.push(("user-agent", "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0".into()));
    other.password(PASSWORD).await.ok();

    // A half login does not last.
    server.pass_time(crate::HALF_LIFE);
    assert_eq!(other.step().await, "password");
    other.totp(&server.code(&secret)).await.refused(401, "password again");
    other.password(PASSWORD).await.ok();
    other.totp(&server.next_code(&secret)).await.ok();

    let list = browser.get("security").await.ok()["sessions"].as_array().unwrap().clone();
    assert_eq!(list.len(), 2);
    let entry = list.iter().find(|session| session["current"] == false).unwrap();
    assert_eq!(entry["browser"], "Firefox on Linux");
    let id = entry["id"].as_str().unwrap();
    assert_eq!(browser.delete(&format!("sessions/{id}")).await.ok()["sessions"].as_array().unwrap().len(), 1);
    browser.delete(&format!("sessions/{id}")).await.refused(404, "already ended");
    assert_eq!(other.guarded().await, 401);

    // Use keeps a session alive and renews its cookie, 30 days without end it.
    for _ in 0..3 {
        server.pass_time(crate::SESSION_LIFE - 1000);
        let answer = browser.send("GET", "/guarded", None).await;
        assert!(answer.headers["set-cookie"].to_str().unwrap().contains("Max-Age=2592000"));
        assert!(!browser.send("GET", "/guarded", None).await.headers.contains_key("set-cookie"));
    }
    server.pass_time(crate::SESSION_LIFE);
    assert_eq!(browser.guarded().await, 401);
    assert_eq!(browser.step().await, "password");

    browser.password(PASSWORD).await.ok();
    browser.totp(&server.code(&secret)).await.ok();
    let token = browser.cookies["wl_session"].clone();
    assert_eq!(browser.post("logout", json!({})).await.ok()["step"], "password");
    assert!(!browser.cookies.contains_key("wl_session"));
    browser.cookies.insert("wl_session".into(), token);
    assert_eq!(browser.guarded().await, 401);
}

#[tokio::test]
async fn other_sites_are_refused() {
    let server = Server::new();
    let (mut browser, _, _) = server.set_up().await;
    let good = browser.origin.clone();
    for origin in [
        "",
        "null",
        "http://evil.example",
        "http://localhost:8771",
        "http://localhost",
        "http://localhost:8770.evil.example",
        "http://evil.example/http://localhost:8770",
        "localhost:8770",
        "ftp://localhost:8770",
    ] {
        browser.origin = origin.into();
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            browser.send(method, "/guarded", Some(json!({}))).await.refused(403, "another site");
        }
        browser.password(PASSWORD).await.refused(403, "another site");
        browser.post("logout", json!({})).await.refused(403, "another site");
        assert_eq!(browser.guarded().await, 200);
        browser.headers.push(("upgrade", "websocket".into()));
        assert_eq!(browser.guarded().await, 403);
        browser.headers.clear();
    }
    browser.origin = good;
    assert_eq!(browser.send("POST", "/guarded", None).await.status, 200);
    browser.headers.push(("upgrade", "websocket".into()));
    assert_eq!(browser.guarded().await, 200);
    // Two origins or hosts are one too many.
    browser.headers = vec![("origin", "http://evil.example".into())];
    assert_eq!(browser.send("POST", "/guarded", None).await.status, 403);
    browser.headers = vec![("host", "evil.example".into())];
    assert_eq!(browser.send("POST", "/guarded", None).await.status, 403);
}

#[tokio::test]
async fn https_sessions_stay_on_https() {
    let server = Server::new();
    let (_, secret, _) = server.set_up().await;
    let mut browser = Browser::at(&server, "https://play.example.com");
    browser.password(PASSWORD).await.ok();
    browser.totp(&server.next_code(&secret)).await.ok();
    assert_eq!(browser.send("POST", "/guarded", None).await.status, 200);
    browser.origin = "http://play.example.com".into();
    assert_eq!(browser.send("POST", "/guarded", None).await.status, 403);
}

#[tokio::test]
async fn bodies_are_checked() {
    let server = Server::new();
    let (mut browser, _, _) = server.set_up().await;
    browser.password(&"x".repeat(70_000)).await.refused(413, "too large");
    browser.post("password", json!({})).await.refused(422, "expected form");
    browser.post("password", json!([])).await.refused(422, "expected form");
    let plain = |kind: &str, body: &'static str| {
        let request = Request::post("/api/auth/password").header("host", "localhost:8770");
        request.header("origin", "http://localhost:8770").header("content-type", kind).body(Body::from(body)).unwrap()
    };
    browser.request(plain("text/plain", "{}")).await.refused(415, "JSON");
    browser.request(plain("application/json", "{")).await.refused(400, "expected form");
}

#[tokio::test]
async fn guessing_the_password_is_slowed_down() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let mut stranger = Browser::new(&server);
    stranger.headers.push(("x-forwarded-for", "1.2.3.4, 5.6.7.8".into()));
    // Sent at once, no more get through than one by one.
    let tries = (0..12).map(|_| {
        let mut same = Browser::new(&server);
        same.headers = stranger.headers.clone();
        tokio::spawn(async move { same.password("wrong password").await.status.as_u16() })
    });
    let mut let_through = 0;
    for task in tries.collect::<Vec<_>>() {
        let_through += (task.await.unwrap() == 403) as u32;
    }
    assert!((5..=7).contains(&let_through), "{let_through}");
    // Until the delay is longer than this test could ever take.
    for _ in 0..5 {
        server.pass_time(60_000);
        stranger.password("wrong password").await.refused(403, "not right");
    }
    let answer = stranger.password(PASSWORD).await;
    assert!(answer.headers.contains_key("retry-after"), "{answer:?}");
    answer.refused(429, "Too many attempts");

    // Others are not held up: another address, no proxy at all, or a browser that was signed in here before.
    stranger.headers = vec![("x-forwarded-for", "5.6.7.8, 1.2.3.4".into())];
    stranger.password(PASSWORD).await.ok();
    Browser::new(&server).password(PASSWORD).await.ok();
    owner.headers = vec![("x-forwarded-for", "5.6.7.8".into())];
    owner.post("logout", json!({})).await.ok();
    owner.password(PASSWORD).await.ok();
    // A made-up device cookie does not count as one.
    let mut forger = Browser::new(&server);
    forger.headers = owner.headers.clone();
    let device = &owner.cookies["wl_device"];
    let last = if device.ends_with('A') { "E" } else { "A" };
    forger.cookies.insert("wl_device".into(), format!("{}{last}", &device[..device.len() - 1]));
    forger.password(PASSWORD).await.refused(429, "Too many attempts");
    server.pass_time(6 * 60_000);
    forger.password(PASSWORD).await.ok();
}

#[tokio::test]
async fn guessing_the_code_is_slowed_down() {
    let server = Server::new();
    let (mut owner, secret, _) = server.set_up().await;
    let mut thief = Browser::new(&server);
    thief.password(PASSWORD).await.ok();
    for _ in 0..5 {
        thief.totp("aaaaaa").await.refused(403, "not right");
    }
    for _ in 0..5 {
        server.pass_time(60_000);
        thief.totp("aaaaaa").await.refused(403, "not right");
    }
    // Neither the right code nor a new first step helps.
    thief.totp(&server.code(&secret)).await.refused(429, "Too many attempts");
    thief.password(PASSWORD).await.ok();
    thief.totp(&server.code(&secret)).await.refused(429, "Too many attempts");
    // The owner's own browser gets in.
    owner.post("logout", json!({})).await.ok();
    owner.password(PASSWORD).await.ok();
    owner.totp(&server.next_code(&secret)).await.ok();
}

#[tokio::test]
async fn changing_the_password() {
    let server = Server::new();
    let (mut browser, secret, _) = server.set_up().await;
    let mut other = Browser::new(&server);
    other.password(PASSWORD).await.ok();
    other.totp(&server.next_code(&secret)).await.ok();
    let mut half = Browser::new(&server);
    half.password(PASSWORD).await.ok();
    let device = browser.cookies["wl_device"].clone();

    let change = |current: &str, next: &str| json!({ "current": current, "next": next });
    browser.post("password/change", change("wrong password", "new password")).await.refused(403, "not right");
    browser.post("password/change", change(PASSWORD, "short")).await.refused(400, "at least 10");
    assert_eq!(other.guarded().await, 200);
    let answer = browser.post("password/change", change(PASSWORD, "new password")).await.ok();
    assert_eq!(answer["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(browser.guarded().await, 200);
    assert_ne!(browser.cookies["wl_device"], device);
    assert_eq!(other.guarded().await, 401);
    assert_eq!(half.step().await, "password");
    other.password(PASSWORD).await.refused(403, "not right");
    other.password("new password").await.ok();
}

#[tokio::test]
async fn changing_the_app_and_the_recovery_codes() {
    let server = Server::new();
    let (mut browser, old, codes) = server.set_up().await;
    let finish = |password: &str, totp: &str| json!({ "password": password, "totp": totp });
    browser.post("totp/finish", finish(PASSWORD, "123456")).await.refused(400, "Start again");
    let new = browser.post("totp/begin", json!({})).await.ok()["totpSecret"].as_str().unwrap().to_owned();
    browser.post("totp/finish", finish("wrong password", &server.code(&new))).await.refused(403, "password");
    browser.post("totp/finish", finish(PASSWORD, &server.code(&old))).await.refused(403, "not right");
    browser.post("totp/finish", finish(PASSWORD, &server.code(&new))).await.ok();
    browser.post("recovery", json!({ "password": "wrong password" })).await.refused(403, "password");
    let fresh = browser.post("recovery", json!({ "password": PASSWORD })).await.ok()["recoveryCodes"].clone();

    let mut other = Browser::new(&server);
    other.password(PASSWORD).await.ok();
    other.totp(&server.next_code(&old)).await.refused(403, "not right");
    other.totp(&codes[0]).await.refused(403, "neither");
    other.totp(fresh[0].as_str().unwrap()).await.ok();
    other.post("logout", json!({})).await.ok();
    other.password(PASSWORD).await.ok();
    other.totp(&server.code(&new)).await.ok();
}

#[tokio::test]
async fn resetting_while_it_runs() {
    let mut server = Server::new();
    let (mut browser, _, _) = server.set_up().await;
    Auth::reset(&server.dir).unwrap();
    assert_eq!(browser.guarded().await, 401);
    assert_eq!(browser.step().await, "setup");
    assert!(server.auth.setup_code().is_some());
    server.set_up().await;
    assert_eq!(browser.guarded().await, 401);
    Auth::reset(&server.dir).unwrap();
    Auth::reset(&server.dir).unwrap();
    server.restart();
    assert!(server.auth.setup_code().is_some());
}

#[tokio::test]
async fn a_damaged_owner_file_is_not_an_open_door() {
    let server = Server::new();
    server.set_up().await;
    for text in ["", "{}", "null!"] {
        std::fs::write(server.dir.join("owner.json"), text).unwrap();
        assert!(Auth::open(&server.dir).is_err());
    }
}
