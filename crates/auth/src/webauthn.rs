//! Checks what `navigator.credentials` returns (WebAuthn level 2, sections 7.1 and 7.2).

use crate::store::Passkey;
use ciborium::Value;
use data_encoding::BASE64URL_NOPAD;
use ring::digest::{SHA256, digest};
use ring::signature::{self, RsaPublicKeyComponents, UnparsedPublicKey};
use serde::Deserialize;
use subtle::ConstantTimeEq;

/// COSE numbers of EdDSA, ES256 and RS256, in the order we prefer them.
pub const ALGORITHMS: [i64; 3] = [-8, -7, -257];

const USER_PRESENT: u8 = 1;
const USER_VERIFIED: u8 = 1 << 2;
const BACKUP_ELIGIBLE: u8 = 1 << 3;
const BACKED_UP: u8 = 1 << 4;
const HAS_CREDENTIAL: u8 = 1 << 6;
const HAS_EXTENSIONS: u8 = 1 << 7;

/// The JSON form of a `PublicKeyCredential`, binary fields in base64url.
#[derive(Deserialize)]
pub struct Credential<R> {
    pub id: String,
    #[serde(rename = "type")]
    kind: String,
    response: R,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Creation {
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    attestation_object: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assertion {
    #[serde(rename = "clientDataJSON")]
    client_data: String,
    authenticator_data: String,
    signature: String,
    user_handle: Option<String>,
}

/// What the answer has to belong to.
pub struct Expected<'a> {
    pub challenge: &'a [u8],
    pub origin: &'a str,
    pub domain: &'a str,
}

#[derive(Debug)]
pub struct Created {
    pub id: String,
    /// The COSE key.
    pub key: Vec<u8>,
    pub counter: u32,
}

type Result<T> = std::result::Result<T, &'static str>;

fn decode(text: &str) -> Result<Vec<u8>> {
    BASE64URL_NOPAD.decode(text.as_bytes()).map_err(|_| "it is not valid base64url")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientData {
    #[serde(rename = "type")]
    kind: String,
    challenge: String,
    origin: String,
    #[serde(default)]
    cross_origin: bool,
}

/// Gives the raw client data, which the signature covers.
fn check_client_data(text: &str, kind: &str, expected: &Expected) -> Result<Vec<u8>> {
    let raw = decode(text)?;
    let data: ClientData = serde_json::from_slice(&raw).map_err(|_| "its client data is not readable")?;
    if data.kind != kind {
        return Err("it answers a different kind of request");
    }
    if !bool::from(decode(&data.challenge)?.ct_eq(expected.challenge)) {
        return Err("it answers another challenge");
    }
    if data.origin != expected.origin || data.cross_origin {
        return Err("it was made for another site");
    }
    Ok(raw)
}

struct AuthenticatorData<'a> {
    flags: u8,
    counter: u32,
    rest: &'a [u8],
}

fn check_authenticator_data<'a>(data: &'a [u8], domain: &str) -> Result<AuthenticatorData<'a>> {
    let (hash, data) = data.split_at_checked(32).ok_or("its authenticator data is cut short")?;
    let (head, rest) = data.split_at_checked(5).ok_or("its authenticator data is cut short")?;
    if hash != digest(&SHA256, domain.as_bytes()).as_ref() {
        return Err("it belongs to another domain");
    }
    let flags = head[0];
    if flags & USER_PRESENT == 0 {
        return Err("nobody was present");
    }
    if flags & USER_VERIFIED == 0 {
        return Err("the device did not check who you are (PIN, fingerprint or face)");
    }
    if flags & BACKED_UP != 0 && flags & BACKUP_ELIGIBLE == 0 {
        return Err("its flags contradict each other");
    }
    Ok(AuthenticatorData { flags, counter: u32::from_be_bytes(head[1..].try_into().unwrap()), rest })
}

/// Reads one CBOR value off the front.
fn cbor(data: &mut &[u8]) -> Result<Value> {
    ciborium::de::from_reader_with_recursion_limit(data, 16).map_err(|_| "its data is not valid CBOR")
}

fn field<'a>(map: &'a Value, key: &Value) -> Option<&'a Value> {
    map.as_map()?.iter().find_map(|(k, v)| (k == key).then_some(v))
}

enum Key {
    Es256(Vec<u8>),
    EdDsa(Vec<u8>),
    Rs256 { n: Vec<u8>, e: Vec<u8> },
}

impl Key {
    fn parse(mut cose: &[u8]) -> Result<Self> {
        const BAD: &str = "its key is of a kind that is not supported";
        let map = cbor(&mut cose)?;
        let number = |key: i64| field(&map, &key.into())?.as_integer().and_then(|n| i64::try_from(n).ok());
        let bytes = |key: i64| field(&map, &key.into())?.as_bytes().cloned();
        let coordinate = |key| bytes(key).filter(|b| b.len() == 32).ok_or(BAD);
        // Labels: 1 key type, 3 algorithm, -1 curve or RSA modulus, -2 x or RSA exponent, -3 y.
        match (number(1), number(3)) {
            (Some(2), Some(-7)) if number(-1) == Some(1) => {
                Ok(Self::Es256([&[4][..], &coordinate(-2)?, &coordinate(-3)?].concat()))
            }
            (Some(1), Some(-8)) if number(-1) == Some(6) => Ok(Self::EdDsa(coordinate(-2)?)),
            (Some(3), Some(-257)) => {
                let trimmed = |b: Vec<u8>| b.into_iter().skip_while(|&b| b == 0).collect::<Vec<_>>();
                let (n, e) = (trimmed(bytes(-1).ok_or(BAD)?), trimmed(bytes(-2).ok_or(BAD)?));
                if (256..=1024).contains(&n.len()) && (1..=4).contains(&e.len()) {
                    Ok(Self::Rs256 { n, e })
                } else {
                    Err(BAD)
                }
            }
            _ => Err(BAD),
        }
    }

    fn verify(&self, message: &[u8], signature: &[u8]) -> Result<()> {
        match self {
            Self::Es256(point) => {
                UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, point).verify(message, signature)
            }
            Self::EdDsa(x) => UnparsedPublicKey::new(&signature::ED25519, x).verify(message, signature),
            Self::Rs256 { n, e } => {
                RsaPublicKeyComponents { n, e }.verify(&signature::RSA_PKCS1_2048_8192_SHA256, message, signature)
            }
        }
        .map_err(|_| "its signature is wrong")
    }
}

pub fn check_creation(credential: &Credential<Creation>, expected: &Expected) -> Result<Created> {
    if credential.kind != "public-key" {
        return Err("it is not a public key");
    }
    check_client_data(&credential.response.client_data, "webauthn.create", expected)?;
    let raw = decode(&credential.response.attestation_object)?;
    let attestation = cbor(&mut &raw[..])?;
    // The attestation statement tells the maker of the device, which we neither ask for nor use. A device may send one
    // that it signed itself even so, therefore "fmt" and "attStmt" are ignored rather than required to be "none".
    let data = field(&attestation, &"authData".into()).and_then(Value::as_bytes).ok_or("it holds no key")?;
    let AuthenticatorData { flags, counter, rest } = check_authenticator_data(data, expected.domain)?;
    if flags & HAS_CREDENTIAL == 0 {
        return Err("it holds no key");
    }
    // 16 bytes name the model of the device, 2 give the length of the id.
    let (head, rest) = rest.split_at_checked(18).ok_or("its authenticator data is cut short")?;
    let length = u16::from_be_bytes([head[16], head[17]]) as usize;
    if !(1..=1023).contains(&length) {
        return Err("its id has a wrong length");
    }
    let (id, mut rest) = rest.split_at_checked(length).ok_or("its authenticator data is cut short")?;
    if decode(&credential.id)? != id {
        return Err("its ids differ");
    }
    let from_key = rest;
    cbor(&mut rest)?;
    let key = &from_key[..from_key.len() - rest.len()];
    Key::parse(key)?;
    if flags & HAS_EXTENSIONS != 0 {
        cbor(&mut rest)?;
    }
    if !rest.is_empty() {
        return Err("its authenticator data is too long");
    }
    Ok(Created { id: BASE64URL_NOPAD.encode(id), key: key.to_vec(), counter })
}

/// Gives the new signature counter.
pub fn check_assertion(
    credential: &Credential<Assertion>,
    expected: &Expected,
    passkey: &Passkey,
    user_id: &str,
) -> Result<u32> {
    let response = &credential.response;
    if credential.kind != "public-key" {
        return Err("it is not a public key");
    }
    if credential.id != passkey.id || passkey.domain != expected.domain {
        return Err("it is not registered here");
    }
    if response.user_handle.as_ref().is_some_and(|user| user != user_id) {
        return Err("it belongs to another user");
    }
    let client_data = check_client_data(&response.client_data, "webauthn.get", expected)?;
    let mut signed = decode(&response.authenticator_data)?;
    let AuthenticatorData { counter, .. } = check_authenticator_data(&signed, expected.domain)?;
    signed.extend_from_slice(digest(&SHA256, &client_data).as_ref());
    Key::parse(&decode(&passkey.key)?)?.verify(&signed, &decode(&response.signature)?)?;
    // Passkeys that sync between devices always say 0. Any other counter must rise, or there is a copy of the key.
    if (counter != 0 || passkey.counter != 0) && counter <= passkey.counter {
        return Err("its signature counter went back, so it may have been copied");
    }
    Ok(counter)
}
