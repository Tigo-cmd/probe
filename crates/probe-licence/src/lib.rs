//! Licence keys for probe Pro and Shop.
//!
//! A buyer gets a licence key such as `PROBE-7K3QM-…`. The first time the app
//! uses it on a computer, it asks the licence server to activate that
//! computer. The server answers with a token signed with the seller's
//! Ed25519 key. The app checks that signature offline with the public key
//! built into it, so a token cannot be edited or made up without the
//! server's private key.
//!
//! Activations are leases: each lasts [`LEASE_DAYS`] days and is renewed
//! whenever the app is online. A computer that stops renewing frees its
//! place on its own, so one key can move from laptop to laptop as a buyer
//! checks them, while the server still limits how many computers use it at
//! once and in a month.
//!
//! The key itself is never stored by the server, only its hash, and the
//! computer is identified by a salted hash of its machine id.

use ed25519_dalek::{Signature, Signer, Verifier};
pub use ed25519_dalek::{SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(feature = "server")]
pub mod server;

/// How long one activation lasts without being renewed.
pub const LEASE_DAYS: u64 = 7;
pub const DAY: u64 = 86_400;
const TOKEN_PREFIX: &str = "PL1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Plan {
    /// Individuals: the advanced hands-on tests.
    Pro,
    /// Repair shops and businesses: Pro plus shop features.
    Shop,
}

impl Plan {
    pub fn parse(s: &str) -> Option<Plan> {
        match s.to_ascii_lowercase().as_str() {
            "pro" => Some(Plan::Pro),
            "shop" => Some(Plan::Shop),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Plan::Pro => "pro",
            Plan::Shop => "shop",
        }
    }
}

/// What a signed token says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    pub v: u8,
    pub plan: Plan,
    /// The first 16 hex digits of the key's hash: enough to tell keys apart
    /// in support, useless for recovering the key.
    pub key_id: String,
    /// The computer this activation is for: [`machine_hash`].
    pub machine: String,
    pub issued_at: u64,
    /// The activation stops working after this unless renewed.
    pub lease_until: u64,
    /// When the key itself ends (a pass or a subscription period). `None`
    /// for a key with no end date.
    pub expires_at: Option<u64>,
}

impl Claims {
    /// Whether this token unlocks the paid features on `machine` at `now`.
    pub fn check(&self, machine: &str, now: u64) -> Result<(), Refusal> {
        if self.machine != machine {
            return Err(Refusal::OtherComputer);
        }
        if self.expires_at.is_some_and(|e| now >= e) {
            return Err(Refusal::Expired);
        }
        if now >= self.lease_until {
            return Err(Refusal::LeaseEnded);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    BadToken,
    BadSignature,
    OtherComputer,
    Expired,
    LeaseEnded,
    UnknownKey,
    Revoked,
    TooManyComputers,
    MonthlyLimit,
}

impl Refusal {
    /// Plain words for the app and the server's error responses.
    pub fn message(self) -> &'static str {
        match self {
            Refusal::BadToken | Refusal::BadSignature => {
                "This licence could not be verified. Activate your key again."
            }
            Refusal::OtherComputer => "This licence was activated on another computer.",
            Refusal::Expired => "This licence key has expired. Renew it to keep using Pro.",
            Refusal::LeaseEnded => {
                "probe needs to go online once to renew your licence (it renews every 7 days)."
            }
            Refusal::UnknownKey => "This licence key was not found. Check it and try again.",
            Refusal::Revoked => "This licence key has been cancelled.",
            Refusal::TooManyComputers => {
                "This key is already active on its maximum number of computers. Release one in probe, or wait 7 days for it to free itself."
            }
            Refusal::MonthlyLimit => {
                "This key has been used on its monthly limit of computers. It resets 30 days after the first use."
            }
        }
    }
}

// ------------------------------------------------------------------ tokens

/// Sign `claims` into a token: `PL1.<payload>.<signature>`, base64url.
pub fn sign(claims: &Claims, key: &SigningKey) -> String {
    let payload = b64(&serde_json::to_vec(claims).expect("claims serialise"));
    let sig = key.sign(format!("{TOKEN_PREFIX}.{payload}").as_bytes());
    format!("{TOKEN_PREFIX}.{payload}.{}", b64(&sig.to_bytes()))
}

/// Check a token's signature and read its claims. Does not check the
/// computer or dates: see [`Claims::check`].
pub fn verify(token: &str, key: &VerifyingKey) -> Result<Claims, Refusal> {
    let mut parts = token.trim().split('.');
    let (Some(prefix), Some(payload), Some(sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(Refusal::BadToken);
    };
    if prefix != TOKEN_PREFIX {
        return Err(Refusal::BadToken);
    }
    let sig: [u8; 64] = unb64(sig)
        .and_then(|b| b.try_into().ok())
        .ok_or(Refusal::BadToken)?;
    key.verify(
        format!("{prefix}.{payload}").as_bytes(),
        &Signature::from_bytes(&sig),
    )
    .map_err(|_| Refusal::BadSignature)?;
    let claims: Claims = unb64(payload)
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or(Refusal::BadToken)?;
    if claims.v != 1 {
        return Err(Refusal::BadToken);
    }
    Ok(claims)
}

// -------------------------------------------------------------------- keys

/// A new signing key pair: (secret, public), each base64url. The secret
/// stays on the licence server; the public half is built into the app.
pub fn new_signing_key() -> (String, String) {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).expect("system randomness");
    let sk = SigningKey::from_bytes(&seed);
    (b64(&seed), b64(sk.verifying_key().as_bytes()))
}

pub fn signing_key(secret: &str) -> Option<SigningKey> {
    let seed: [u8; 32] = unb64(secret.trim())?.try_into().ok()?;
    Some(SigningKey::from_bytes(&seed))
}

pub fn verifying_key(public: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = unb64(public.trim())?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// Crockford base32, without the letters that are easy to misread (I, L, O, U).
const KEY_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new licence key: `PROBE-XXXXX-XXXXX-XXXXX-XXXXX` (100 random bits).
pub fn new_key() -> String {
    let mut raw = [0u8; 20];
    getrandom::fill(&mut raw).expect("system randomness");
    let chars: String = raw
        .iter()
        .map(|b| KEY_ALPHABET[(*b & 31) as usize] as char)
        .collect();
    format!(
        "PROBE-{}-{}-{}-{}",
        &chars[0..5],
        &chars[5..10],
        &chars[10..15],
        &chars[15..20]
    )
}

/// Tidy a key as a person typed or pasted it, or `None` if it cannot be one.
pub fn normalise_key(input: &str) -> Option<String> {
    let body: String = input
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .strip_prefix("PROBE")?
        .chars()
        // Read the look-alikes as the digits they resemble.
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    if body.len() != 20 || !body.bytes().all(|b| KEY_ALPHABET.contains(&b)) {
        return None;
    }
    Some(format!(
        "PROBE-{}-{}-{}-{}",
        &body[0..5],
        &body[5..10],
        &body[10..15],
        &body[15..20]
    ))
}

/// How the server stores a key: never the key itself.
pub fn key_hash(key: &str) -> String {
    hex(&Sha256::digest(
        format!("probe-licence-key:{key}").as_bytes(),
    ))
}

/// The short id shown in tokens and support.
pub fn key_id(key: &str) -> String {
    key_hash(key)[..16].to_string()
}

/// "PROBE-7K3QM-•••••-•••••-X9TZP": enough to recognise a key on screen.
pub fn mask_key(key: &str) -> String {
    let parts: Vec<&str> = key.split('-').collect();
    if parts.len() != 5 {
        return "PROBE-•••••".into();
    }
    format!("PROBE-{}-•••••-•••••-{}", parts[1], parts[4])
}

/// The computer's id as sent to the server: a salted hash of the operating
/// system's machine id, so the raw id never leaves the computer.
pub fn machine_hash(raw_machine_id: &str) -> String {
    hex(&Sha256::digest(
        format!(
            "probe-licence-machine:{}",
            raw_machine_id.trim().to_ascii_lowercase()
        )
        .as_bytes(),
    ))[..32]
        .to_string()
}

// ------------------------------------------------------------------ base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 3);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn unb64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        buf = (buf << 6) | B64.iter().position(|&x| x == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claims(machine: &str) -> Claims {
        Claims {
            v: 1,
            plan: Plan::Pro,
            key_id: key_id("PROBE-AAAAA-BBBBB-CCCCC-DDDDD"),
            machine: machine.into(),
            issued_at: 1_000,
            lease_until: 1_000 + LEASE_DAYS * DAY,
            expires_at: Some(1_000 + 30 * DAY),
        }
    }

    #[test]
    fn signed_tokens_verify_and_cannot_be_edited() {
        let (secret, public) = new_signing_key();
        let sk = signing_key(&secret).unwrap();
        let vk = verifying_key(&public).unwrap();
        let token = sign(&claims("m1"), &sk);
        assert_eq!(verify(&token, &vk).unwrap(), claims("m1"));

        // Change the payload: the signature no longer matches.
        let mut c = claims("m1");
        c.plan = Plan::Shop;
        let forged_payload = b64(&serde_json::to_vec(&c).unwrap());
        let parts: Vec<&str> = token.split('.').collect();
        let forged = format!("{}.{}.{}", parts[0], forged_payload, parts[2]);
        assert_eq!(verify(&forged, &vk), Err(Refusal::BadSignature));

        // A token from another server's key is refused.
        let (_, other_public) = new_signing_key();
        assert_eq!(
            verify(&token, &verifying_key(&other_public).unwrap()),
            Err(Refusal::BadSignature)
        );
        assert_eq!(verify("nonsense", &vk), Err(Refusal::BadToken));
    }

    #[test]
    fn claims_check_computer_lease_and_expiry() {
        let c = claims("m1");
        assert_eq!(c.check("m1", 2_000), Ok(()));
        assert_eq!(c.check("m2", 2_000), Err(Refusal::OtherComputer));
        assert_eq!(c.check("m1", c.lease_until), Err(Refusal::LeaseEnded));
        assert_eq!(c.check("m1", c.expires_at.unwrap()), Err(Refusal::Expired));
    }

    #[test]
    fn keys_are_well_formed_and_forgiving_to_type() {
        let k = new_key();
        assert_eq!(normalise_key(&k).as_deref(), Some(k.as_str()));
        assert_eq!(k.len(), "PROBE-XXXXX-XXXXX-XXXXX-XXXXX".len());
        let messy = format!("  {} ", k.to_lowercase().replace('-', " "));
        assert_eq!(normalise_key(&messy).as_deref(), Some(k.as_str()));
        assert_eq!(
            normalise_key("probe-0o0o0-11111-22222-33333").as_deref(),
            Some("PROBE-00000-11111-22222-33333")
        );
        assert_eq!(normalise_key("PROBE-123"), None);
        assert_eq!(normalise_key("HELLO-AAAAA-BBBBB-CCCCC-DDDDD"), None);
        assert_eq!(mask_key(&k).chars().count(), k.chars().count());
    }

    #[test]
    fn machine_ids_are_hashed() {
        let h = machine_hash("4C4C4544-0042-3510-8051-B4C04F384D32");
        assert_eq!(h.len(), 32);
        assert!(!h.contains("4c4c4544"));
        assert_eq!(h, machine_hash(" 4c4c4544-0042-3510-8051-b4c04f384d32 "));
    }
}
