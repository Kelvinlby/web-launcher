use super::authenticator::{Answer as Parts, Device, Key, b64, cbor};
use super::*;
use crate::store::Passkey;
use crate::webauthn::{Expected, check_assertion, check_creation};
use ciborium::Value as Cbor;
use data_encoding::BASE64URL_NOPAD;

type Bend = fn(&mut Parts);

async fn add(browser: &mut Browser, device: &mut Device) -> Answer {
    let options = browser.post("passkeys/begin", json!({})).await.ok();
    device.user = options["publicKey"]["user"]["id"].as_str().map(str::to_owned);
    let credential = device.create(&device.answer(&options, &browser.origin));
    browser.post("passkeys/finish", json!({ "name": " My key ", "credential": credential })).await
}

/// A browser that has passed the password step.
async fn half_way(server: &Server) -> Browser {
    let mut browser = Browser::new(server);
    browser.password(PASSWORD).await.ok();
    browser
}

#[tokio::test]
async fn every_kind_of_key_signs_in() {
    let mut server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    for (i, key) in [Key::es256(), Key::eddsa(), Key::rs256()].into_iter().enumerate() {
        let mut device = Device::new(key);
        let list = add(&mut owner, &mut device).await.ok();
        assert_eq!(list["passkeys"][i]["name"], "My key");
        assert_eq!(list["passkeys"][i]["id"], b64(&device.id));
        assert_eq!(list["passkeys"][i]["lastUsed"], Value::Null);
        add(&mut owner, &mut device).await.refused(409, "already registered");
        server.restart();
        owner.app = server.app();

        let mut browser = half_way(&server).await;
        assert_eq!(browser.get("state").await.ok()["methods"], json!(["totp", "passkey"]));
        let options = browser.post("passkey/begin", json!({})).await.ok();
        assert_eq!(options["publicKey"]["rpId"], "localhost");
        assert_eq!(options["publicKey"]["userVerification"], "required");
        assert_eq!(options["publicKey"]["allowCredentials"][i]["id"], b64(&device.id));
        let answer = device.get(&device.answer(&options, &browser.origin));
        assert_eq!(browser.post("passkey/finish", answer).await.ok()["step"], "done");
        assert_eq!(browser.guarded().await, 200);
        assert!(browser.get("security").await.ok()["passkeys"][i]["lastUsed"].is_u64());
    }

    let id = owner.get("security").await.ok()["passkeys"][0]["id"].as_str().unwrap().to_owned();
    let left = owner.delete(&format!("passkeys/{id}")).await.ok();
    assert_eq!(left["passkeys"].as_array().unwrap().len(), 2);
    owner.delete(&format!("passkeys/{id}")).await.refused(404, "already removed");
}

#[tokio::test]
async fn forged_answers_are_refused() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let mut device = Device::new(Key::es256());
    add(&mut owner, &mut device).await.ok();
    let mut browser = half_way(&server).await;

    // What the answer says, properly signed.
    let bends: [(Bend, &str); 11] = [
        (|a| a.kind = "webauthn.create".into(), "different kind"),
        (|a| a.challenge = b64(&[7; 32]), "another challenge"),
        (|a| a.challenge = String::new(), "another challenge"),
        (|a| a.challenge = a.challenge[..40].into(), "another challenge"),
        (|a| a.origin = "https://localhost:8770".into(), "another site"),
        (|a| a.origin = "http://localhost:8771".into(), "another site"),
        (|a| a.origin = "http://localhost:8770.evil.example".into(), "another site"),
        (|a| a.cross_origin = true, "another site"),
        (|a| a.domain = "evil.example".into(), "another domain"),
        (|a| a.flags = 0x04, "nobody was present"),
        (|a| a.flags = 0x01, "did not check who you are"),
    ];
    for (bend, reason) in bends {
        let options = browser.post("passkey/begin", json!({})).await.ok();
        let mut parts = device.answer(&options, &browser.origin);
        bend(&mut parts);
        browser.post("passkey/finish", device.get(&parts)).await.refused(403, reason);
    }

    // What was changed after signing.
    type Tamper = fn(&mut Value);
    fn flip(value: &mut Value, at: usize) {
        let mut bytes = BASE64URL_NOPAD.decode(value.as_str().unwrap().as_bytes()).unwrap();
        bytes[at] ^= 1;
        *value = b64(&bytes).into();
    }
    let tampers: [(Tamper, &str); 14] = [
        (|c| flip(&mut c["response"]["signature"], 20), "signature is wrong"),
        (|c| c["response"]["signature"] = "".into(), "signature is wrong"),
        (|c| c["response"]["signature"] = b64(&[0x30, 6, 2, 1, 0, 2, 1, 0]).into(), "signature is wrong"),
        // The counter, which the signature covers.
        (|c| flip(&mut c["response"]["authenticatorData"], 33), "signature is wrong"),
        (|c| flip(&mut c["response"]["authenticatorData"], 0), "another domain"),
        (|c| c["response"]["authenticatorData"] = b64(&[0; 36]).into(), "cut short"),
        (|c| c["response"]["authenticatorData"] = "".into(), "cut short"),
        (
            |c| {
                // The same meaning in other bytes.
                let old = c["response"]["clientDataJSON"].as_str().unwrap();
                let mut bytes = BASE64URL_NOPAD.decode(old.as_bytes()).unwrap();
                bytes.push(b' ');
                c["response"]["clientDataJSON"] = b64(&bytes).into();
            },
            "signature is wrong",
        ),
        (|c| c["response"]["clientDataJSON"] = b64(b"{}").into(), "not readable"),
        (|c| c["response"]["clientDataJSON"] = "%%".into(), "base64url"),
        (|c| c["id"] = b64(&[1; 32]).into(), "not registered"),
        (|c| c["type"] = "password".into(), "not a public key"),
        (|c| c["response"]["userHandle"] = b64(b"someone").into(), "another user"),
        (|c| c["response"]["userHandle"] = "".into(), "another user"),
    ];
    for (tamper, reason) in tampers {
        let options = browser.post("passkey/begin", json!({})).await.ok();
        let mut answer = device.get(&device.answer(&options, &browser.origin));
        tamper(&mut answer);
        browser.post("passkey/finish", answer).await.refused(403, reason);
    }

    // Another key under the registered id.
    let mut impostor = Device::new(Key::es256());
    impostor.id = device.id.clone();
    impostor.counter = 1000;
    let options = browser.post("passkey/begin", json!({})).await.ok();
    let answer = impostor.get(&impostor.answer(&options, &browser.origin));
    browser.post("passkey/finish", answer).await.refused(403, "signature is wrong");
    impostor.key = Key::rs256();
    let options = browser.post("passkey/begin", json!({})).await.ok();
    let answer = impostor.get(&impostor.answer(&options, &browser.origin));
    browser.post("passkey/finish", answer).await.refused(403, "signature is wrong");

    assert_eq!(browser.step().await, "second");
    assert_eq!(browser.guarded().await, 401);
    // After all that the real one still works.
    let options = browser.post("passkey/begin", json!({})).await.ok();
    let answer = device.get(&device.answer(&options, &browser.origin));
    browser.post("passkey/finish", answer).await.ok();
}

#[tokio::test]
async fn a_challenge_works_once_soon_and_for_its_session() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let mut device = Device::new(Key::eddsa());
    add(&mut owner, &mut device).await.ok();

    let mut browser = half_way(&server).await;
    let options = browser.post("passkey/begin", json!({})).await.ok();
    let good = device.get(&device.answer(&options, &browser.origin));
    // Someone else's answer, with and without a challenge of their own.
    let mut thief = half_way(&server).await;
    thief.post("passkey/finish", good.clone()).await.refused(400, "too long or was already used");
    thief.post("passkey/begin", json!({})).await.ok();
    thief.post("passkey/finish", good.clone()).await.refused(403, "another challenge");
    Browser::new(&server).post("passkey/finish", good.clone()).await.refused(401, "password again");

    // A failed answer uses the challenge up, a new one replaces it, and time ends it.
    let mut bad = good.clone();
    bad["response"]["signature"] = "".into();
    browser.post("passkey/finish", bad).await.refused(403, "signature");
    browser.post("passkey/finish", good.clone()).await.refused(400, "already used");
    browser.post("passkey/begin", json!({})).await.ok();
    browser.post("passkey/finish", good).await.refused(403, "another challenge");
    let options = browser.post("passkey/begin", json!({})).await.ok();
    let late = device.get(&device.answer(&options, &browser.origin));
    server.pass_time(5 * 60_000);
    browser.post("passkey/finish", late).await.refused(400, "too long");

    let options = browser.post("passkey/begin", json!({})).await.ok();
    let answer = device.get(&device.answer(&options, &browser.origin));
    browser.post("passkey/finish", answer.clone()).await.ok();
    browser.post("passkey/finish", answer).await.refused(401, "password again");

    // A challenge for signing in does not add a passkey, nor the other way round.
    let options = owner.post("passkeys/begin", json!({})).await.ok();
    browser.post("logout", json!({})).await.ok();
    browser.password(PASSWORD).await.ok();
    let mut parts = device.answer(&options, &browser.origin);
    (parts.kind, parts.flags, parts.domain) = ("webauthn.get".into(), 5, "localhost".into());
    browser.post("passkey/finish", device.get(&parts)).await.refused(400, "already used");
}

#[tokio::test]
async fn the_counter_must_rise() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let mut device = Device::new(Key::es256());
    device.counter = 10;
    add(&mut owner, &mut device).await.ok();
    async fn sign_in(server: &Server, device: &mut Device, counter: u32) -> Answer {
        let mut browser = half_way(server).await;
        let options = browser.post("passkey/begin", json!({})).await.ok();
        // `get` adds one.
        device.counter = counter.wrapping_sub(1);
        let answer = device.get(&device.answer(&options, &browser.origin));
        browser.post("passkey/finish", answer).await
    }
    sign_in(&server, &mut device, 10).await.refused(403, "counter");
    sign_in(&server, &mut device, 11).await.ok();
    sign_in(&server, &mut device, 11).await.refused(403, "counter");
    sign_in(&server, &mut device, 0).await.refused(403, "counter");
    sign_in(&server, &mut device, 500).await.ok();

    // One that never counts, as synced passkeys do.
    let mut synced = Device::new(Key::es256());
    synced.counter = 0;
    add(&mut owner, &mut synced).await.ok();
    sign_in(&server, &mut synced, 0).await.ok();
    sign_in(&server, &mut synced, 0).await.ok();
}

#[tokio::test]
async fn passkeys_belong_to_one_domain() {
    let server = Server::new();
    let (mut owner, secret, _) = server.set_up().await;
    add(&mut owner, &mut Device::new(Key::es256())).await.ok();
    let mut elsewhere = Browser::at(&server, "https://play.example.com");
    elsewhere.password(PASSWORD).await.ok();
    assert_eq!(elsewhere.get("state").await.ok()["methods"], json!(["totp"]));
    elsewhere.post("passkey/begin", json!({})).await.refused(400, "no passkey for this address");
    elsewhere.totp(&server.next_code(&secret)).await.ok();
    let options = elsewhere.post("passkeys/begin", json!({})).await.ok();
    assert_eq!(options["publicKey"]["rp"]["id"], "play.example.com");
    assert_eq!(options["publicKey"]["excludeCredentials"], json!([]));

    for origin in ["http://127.0.0.1:8770", "http://[::1]:8770"] {
        let mut numbered = Browser::at(&server, origin);
        numbered.password(PASSWORD).await.ok();
        numbered.post("passkey/begin", json!({})).await.refused(400, "domain name");
    }
}

#[tokio::test]
async fn forged_registrations_are_refused() {
    let server = Server::new();
    let (mut owner, _, _) = server.set_up().await;
    let device = Device::new(Key::es256());
    fn set(parts: &mut Parts, key: i64, value: Cbor) {
        parts.cose.retain(|(k, _)| *k != key.into());
        parts.cose.push((key.into(), value));
    }
    let bends: [(Bend, &str); 18] = [
        (|a| a.kind = "webauthn.get".into(), "different kind"),
        (|a| a.challenge = b64(&[7; 32]), "another challenge"),
        (|a| a.origin = "http://evil.example".into(), "another site"),
        (|a| a.cross_origin = true, "another site"),
        (|a| a.domain = "evil.example".into(), "another domain"),
        (|a| a.flags = 0x44, "nobody was present"),
        (|a| a.flags = 0x41, "did not check who you are"),
        (|a| a.flags = 0x55, "contradict"),
        (|a| a.flags = 0x05, "holds no key"),
        (|a| a.inner_id = Some(vec![1; 32]), "ids differ"),
        (|a| a.inner_id = Some(Vec::new()), "wrong length"),
        (|a| a.inner_id = Some(vec![1; 1024]), "wrong length"),
        (|a| a.extra = vec![0], "too long"),
        // Extensions announced but missing.
        (|a| a.flags = 0xc5, "not valid CBOR"),
        // ES384, a wrong curve, a short coordinate, and a key type that does not fit the algorithm.
        (|a| set(a, 3, (-35).into()), "not supported"),
        (|a| set(a, -1, 2.into()), "not supported"),
        (|a| set(a, -2, Cbor::Bytes(vec![1; 31])), "not supported"),
        (|a| set(a, 1, 3.into()), "not supported"),
    ];
    for (bend, reason) in bends {
        let options = owner.post("passkeys/begin", json!({})).await.ok();
        let mut parts = device.answer(&options, &owner.origin);
        bend(&mut parts);
        let body = json!({ "name": "x", "credential": device.create(&parts) });
        owner.post("passkeys/finish", body).await.refused(403, reason);
    }

    // Cut off anywhere, it is refused without a panic.
    let options = owner.post("passkeys/begin", json!({})).await.ok();
    let parts = device.answer(&options, &owner.origin);
    let whole = device.create(&parts);
    let raw = BASE64URL_NOPAD.decode(whole["response"]["attestationObject"].as_str().unwrap().as_bytes()).unwrap();
    let challenge = BASE64URL_NOPAD.decode(parts.challenge.as_bytes()).unwrap();
    let expected = Expected { challenge: &challenge, origin: &owner.origin, domain: "localhost" };
    let check = |credential: Value| check_creation(&serde_json::from_value(credential).unwrap(), &expected);
    for end in 0..raw.len() {
        let mut cut = whole.clone();
        cut["response"]["attestationObject"] = b64(&raw[..end]).into();
        assert!(check(cut).is_err(), "{end}");
    }
    let data_length = 37 + 18 + 32 + cbor(&Cbor::Map(parts.cose.clone())).len();
    let map = ciborium::from_reader::<Cbor, _>(&raw[..]).unwrap();
    let data = map.as_map().unwrap()[2].1.as_bytes().unwrap().clone();
    assert_eq!(data.len(), data_length);
    for end in 0..data_length {
        assert!(check(device.creation_of(&parts, data[..end].to_vec())).is_err(), "{end}");
    }
    // Deeply nested CBOR must not exhaust the stack.
    let mut nested = whole.clone();
    nested["response"]["attestationObject"] = b64(&[0x81; 40_000]).into();
    assert!(check(nested).is_err());

    // Extensions are allowed. The challenge above was never spent, as those checks went past the server.
    let mut parts = device.answer(&options, &owner.origin);
    parts.flags = 0xc5;
    parts.extra = cbor(&Cbor::Map(vec![("credProtect".into(), 2.into())]));
    let body = json!({ "credential": device.create(&parts) });
    assert_eq!(owner.post("passkeys/finish", body.clone()).await.ok()["passkeys"][0]["name"], "Passkey");
    owner.post("passkeys/finish", body).await.refused(400, "already used");
}

/// Recorded from real devices. The data comes from the tests of webauthn-rs, a Windows Hello TPM and a Touch ID sensor.
#[test]
fn real_devices_are_understood() {
    let devices: Value = serde_json::from_str(include_str!("devices.json")).unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let bytes = |value: &Value| BASE64URL_NOPAD.decode(value.as_str().unwrap().as_bytes()).unwrap();
    for device in [&devices["windowsHello"], &devices["touchId"]] {
        let (origin, domain) = (text(&device["origin"]), text(&device["domain"]));
        let expected = |challenge| Expected { challenge, origin: &origin, domain: &domain };
        let challenge = bytes(&device["createChallenge"]);
        let create = serde_json::from_value(device["create"].clone()).unwrap();
        let created = check_creation(&create, &expected(&challenge)).unwrap();
        if device.get("get").is_none() {
            continue;
        }
        let passkey = Passkey {
            id: created.id,
            name: String::new(),
            domain: domain.clone(),
            key: b64(&created.key),
            counter: created.counter,
            created: 0,
            last_used: None,
        };
        let get = serde_json::from_value(device["get"].clone()).unwrap();
        let challenge = bytes(&device["getChallenge"]);
        assert_eq!(check_assertion(&get, &expected(&challenge), &passkey, &text(&device["user"])), Ok(1));
    }
}
