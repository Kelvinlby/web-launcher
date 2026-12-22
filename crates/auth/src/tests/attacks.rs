//! What someone with a stolen cookie, or a crash at a bad moment, must not achieve.

use super::*;
use crate::store::Store;
use axum::http::header::SET_COOKIE;
use axum::routing::get;
use std::fs;
use std::os::unix::fs::MetadataExt;

fn change() -> Value {
    json!({ "current": PASSWORD, "next": "new password" })
}

#[tokio::test]
async fn a_new_password_shuts_out_a_stolen_cookie() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let mut thief = Browser::new(&server);
    thief.cookies = owner.cookies.clone();
    assert_eq!(thief.guarded().await, 200);
    owner.post("password/change", change()).await.ok();
    assert_eq!(owner.guarded().await, 200);
    assert_eq!(thief.guarded().await, 401);
}

#[tokio::test]
async fn a_password_that_cannot_be_saved_keeps_its_owner_signed_in() {
    let mut server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    // A folder in the way of the temporary file stands for a full disk.
    fs::create_dir(server.dir.join("owner.json.new")).unwrap();
    owner.post("password/change", change()).await.refused(500, "could not save");
    assert_eq!(owner.guarded().await, 200);
    server.restart();
    owner.app = server.app();
    assert_eq!(owner.guarded().await, 200);
    owner.password(PASSWORD).await.ok();
}

#[tokio::test]
async fn an_ended_session_stays_ended_when_the_disk_is_full() {
    for end in ["logout", "session", "password"] {
        let mut server = Server::new();
        let (mut owner, secret, _) = server.set_up().await;
        let mut thief = Browser::new(&server);
        thief.password(PASSWORD).await.ok();
        thief.totp(&server.next_code(&secret)).await.ok();
        let list = owner.get("security").await.ok()["sessions"].as_array().unwrap().clone();
        let other = list.iter().find(|session| session["current"] == false).unwrap()["id"].as_str().unwrap();
        let mut leaving = Browser::new(&server);
        leaving.cookies = thief.cookies.clone();
        fs::create_dir(server.dir.join("sessions.json.new")).unwrap();
        match end {
            "logout" => _ = leaving.post("logout", json!({})).await.ok(),
            "session" => _ = owner.delete(&format!("sessions/{other}")).await.ok(),
            _ => _ = owner.post("password/change", change()).await.ok(),
        }
        server.restart();
        thief.app = server.app();
        assert_eq!(thief.guarded().await, 401, "{end}");
    }
}

#[tokio::test]
async fn strangers_cannot_make_the_server_write() {
    let server = Server::new();
    server.set_up().await;
    let inode = || server.dir.join("sessions.json").metadata().unwrap().ino();
    // Keeps the inode from being used again.
    let _open = fs::File::open(server.dir.join("sessions.json")).unwrap();
    let before = inode();
    let mut stranger = Browser::new(&server);
    stranger.cookies.insert("wl_session".into(), "made-up".into());
    stranger.post("logout", json!({})).await.ok();
    assert_eq!(inode(), before);
}

#[tokio::test]
async fn sessions_from_before_a_reset_do_not_come_back() {
    let mut server = Server::new();
    let (mut old, _, _) = server.set_up().await;
    let sessions = server.file("sessions.json");
    Auth::reset(&server.dir).unwrap();
    // The daemon wrote them once more while the reset ran, and the disk is full when the new owner signs in.
    fs::write(server.dir.join("sessions.json"), sessions).unwrap();
    server.restart();
    fs::create_dir(server.dir.join("sessions.json.new")).unwrap();
    let mut owner = Browser::new(&server);
    let code = server.auth.setup_code().unwrap();
    let body = json!({ "code": code, "password": PASSWORD });
    let secret = owner.post("setup/begin", body).await.ok()["totpSecret"].as_str().unwrap().to_owned();
    let _ = owner.post("setup/finish", json!({ "code": code, "totp": server.code(&secret) })).await;
    server.restart();
    old.app = server.app();
    assert_eq!(old.guarded().await, 401);
}

#[tokio::test]
async fn a_save_under_way_does_not_undo_a_reset() {
    let server = Server::new();
    server.set_up().await;
    let store = Store::open(&server.dir).unwrap();
    let owner = store.owner().unwrap().unwrap();
    Auth::reset(&server.dir).unwrap();
    assert!(store.save_owner(&owner).is_err());
    assert!(store.owner().unwrap().is_none());
}

/// Its cookie would otherwise replace that of a login made meanwhile.
#[tokio::test]
async fn a_slow_answer_does_not_renew_an_ended_session() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let auth = server.auth.clone();
    let end = move || async move { auth.lock().sessions.clear() };
    let slow = Router::new().route("/slow", get(end)).route_layer(from_fn_with_state(server.auth.clone(), require));
    owner.app = slow;
    server.pass_time(crate::TOUCH_EVERY);
    let answer = owner.send("GET", "/slow", None).await;
    assert_eq!(answer.status, 200);
    assert!(!answer.headers.contains_key(SET_COOKIE));
}
