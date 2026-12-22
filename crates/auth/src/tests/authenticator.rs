//! A security key in software. Every part of its answers can be bent, to see that forgeries are refused.

use ciborium::Value;
use data_encoding::BASE64URL_NOPAD;
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::rsa::PublicKeyComponents;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair, RSA_PKCS1_SHA256, RsaKeyPair,
};
use serde_json::json;

pub fn b64(data: &[u8]) -> String {
    BASE64URL_NOPAD.encode(data)
}

pub enum Key {
    Es256(EcdsaKeyPair),
    EdDsa(Ed25519KeyPair),
    Rs256(RsaKeyPair),
}

impl Key {
    pub fn es256() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        Self::Es256(EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng).unwrap())
    }

    pub fn eddsa() -> Self {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Self::EdDsa(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
    }

    /// Ring cannot make RSA keys. This one was made for the tests and is used nowhere else.
    pub fn rs256() -> Self {
        Self::Rs256(RsaKeyPair::from_pkcs8(include_bytes!("rsa.pk8")).unwrap())
    }

    pub fn cose(&self) -> Vec<(Value, Value)> {
        let int = |k: i64, v: i64| (k.into(), v.into());
        let bytes = |k: i64, v: &[u8]| (Value::from(k), Value::Bytes(v.to_vec()));
        match self {
            Self::Es256(pair) => {
                let point = pair.public_key().as_ref();
                vec![int(1, 2), int(3, -7), int(-1, 1), bytes(-2, &point[1..33]), bytes(-3, &point[33..])]
            }
            Self::EdDsa(pair) => vec![int(1, 1), int(3, -8), int(-1, 6), bytes(-2, pair.public_key().as_ref())],
            Self::Rs256(pair) => {
                let PublicKeyComponents { n, e } = PublicKeyComponents::<Vec<u8>>::from(pair.public());
                vec![int(1, 3), int(3, -257), bytes(-1, &n), bytes(-2, &e)]
            }
        }
    }

    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        let rng = SystemRandom::new();
        match self {
            Self::Es256(pair) => pair.sign(&rng, data).unwrap().as_ref().to_vec(),
            Self::EdDsa(pair) => pair.sign(data).as_ref().to_vec(),
            Self::Rs256(pair) => {
                let mut signature = vec![0; pair.public().modulus_len()];
                pair.sign(&RSA_PKCS1_SHA256, &rng, data, &mut signature).unwrap();
                signature
            }
        }
    }
}

pub struct Device {
    pub key: Key,
    pub id: Vec<u8>,
    pub counter: u32,
    pub user: Option<String>,
}

/// What goes into an answer. The defaults are honest.
pub struct Answer {
    pub kind: String,
    pub challenge: String,
    pub origin: String,
    pub cross_origin: bool,
    pub domain: String,
    pub flags: u8,
    /// Appended to the authenticator data.
    pub extra: Vec<u8>,
    pub cose: Vec<(Value, Value)>,
    /// Instead of the id in the authenticator data.
    pub inner_id: Option<Vec<u8>>,
}

pub fn cbor(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).unwrap();
    out
}

impl Device {
    pub fn new(key: Key) -> Self {
        Self { key, id: crate::random::<32>().to_vec(), counter: 1, user: None }
    }

    /// `options` as the daemon gave them.
    pub fn answer(&self, options: &serde_json::Value, origin: &str) -> Answer {
        let options = &options["publicKey"];
        let create = options.get("rp").is_some();
        let domain = if create { &options["rp"]["id"] } else { &options["rpId"] };
        Answer {
            kind: if create { "webauthn.create" } else { "webauthn.get" }.into(),
            challenge: options["challenge"].as_str().unwrap().into(),
            origin: origin.into(),
            cross_origin: false,
            domain: domain.as_str().unwrap().into(),
            flags: if create { 0x45 } else { 0x05 },
            extra: Vec::new(),
            cose: self.key.cose(),
            inner_id: None,
        }
    }

    fn client_data(answer: &Answer) -> Vec<u8> {
        let data = json!({
            "type": answer.kind, "challenge": answer.challenge, "origin": answer.origin,
            "crossOrigin": answer.cross_origin,
        });
        data.to_string().into_bytes()
    }

    fn head(&self, answer: &Answer) -> Vec<u8> {
        let mut data = digest(&SHA256, answer.domain.as_bytes()).as_ref().to_vec();
        data.push(answer.flags);
        data.extend(self.counter.to_be_bytes());
        data
    }

    pub fn create(&self, answer: &Answer) -> serde_json::Value {
        let mut data = self.head(answer);
        if answer.flags & 0x40 != 0 {
            let id = answer.inner_id.as_ref().unwrap_or(&self.id);
            data.extend([0; 16]);
            data.extend((id.len() as u16).to_be_bytes());
            data.extend(id);
            data.extend(cbor(&Value::Map(answer.cose.clone())));
        }
        data.extend(&answer.extra);
        self.creation_of(answer, data)
    }

    pub fn creation_of(&self, answer: &Answer, authenticator_data: Vec<u8>) -> serde_json::Value {
        let attestation = cbor(&Value::Map(vec![
            ("fmt".into(), "none".into()),
            ("attStmt".into(), Value::Map(Vec::new())),
            ("authData".into(), Value::Bytes(authenticator_data)),
        ]));
        json!({
            "id": b64(&self.id), "rawId": b64(&self.id), "type": "public-key", "clientExtensionResults": {},
            "response": {
                "clientDataJSON": b64(&Self::client_data(answer)), "attestationObject": b64(&attestation),
                "transports": ["internal"],
            },
        })
    }

    pub fn get(&mut self, answer: &Answer) -> serde_json::Value {
        self.counter = self.counter.wrapping_add(1);
        let mut data = self.head(answer);
        data.extend(&answer.extra);
        let client_data = Self::client_data(answer);
        let signed = [&data[..], digest(&SHA256, &client_data).as_ref()].concat();
        json!({
            "id": b64(&self.id), "rawId": b64(&self.id), "type": "public-key", "clientExtensionResults": {},
            "response": {
                "clientDataJSON": b64(&client_data), "authenticatorData": b64(&data),
                "signature": b64(&self.key.sign(&signed)), "userHandle": self.user,
            },
        })
    }
}
