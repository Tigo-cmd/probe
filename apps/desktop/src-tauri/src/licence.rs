//! probe Pro and Shop licences on this computer.
//!
//! The app keeps the licence key and the last signed token from the licence
//! server in the app data folder. Whether Pro is unlocked is decided offline
//! from the token: its signature must check out against the public key built
//! in here, it must name this computer, and its lease and key must not have
//! ended. When online, the app renews the lease; a computer that stays
//! offline keeps Pro until the lease ends (7 days).

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use probe_licence::{mask_key, normalise_key, Claims, Plan, Refusal};
use serde::{Deserialize, Serialize};

/// The licence server. `None` until it is deployed: then every licence
/// action says licensing is not set up yet, and Pro stays locked.
pub const LICENCE_SERVER: Option<&str> = None;
/// The public half of the server's signing key (`probe-licence keygen`).
pub const LICENCE_PUBLIC_KEY: Option<&str> = None;
/// Where the Get Pro button sends people.
pub const BUY_URL: &str = "https://probe-pc.github.io/pro.html";

/// Renew when the lease has less than this left.
const RENEW_WITHIN: u64 = 5 * probe_licence::DAY;
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    key: String,
    token: String,
}

/// What the app shows about the licence.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LicenceStatus {
    /// "free", "pro" or "shop".
    pub plan: &'static str,
    /// Whether licences can be activated in this build at all.
    pub available: bool,
    /// The key in use, masked.
    pub key: Option<String>,
    /// When the key itself ends (Unix seconds).
    pub expires_at: Option<u64>,
    /// When this computer's activation ends unless renewed.
    pub lease_until: Option<u64>,
    /// Why a stored key is not unlocking Pro, in plain words.
    pub problem: Option<String>,
    pub buy_url: &'static str,
}

pub struct Licence {
    path: Option<PathBuf>,
    stored: Mutex<Option<Stored>>,
}

impl Licence {
    pub fn open(path: Option<PathBuf>) -> Self {
        let stored = path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok());
        Licence {
            path,
            stored: Mutex::new(stored),
        }
    }

    /// The current plan, decided offline.
    pub fn plan(&self) -> Option<Plan> {
        self.claims().ok().map(|c| c.plan)
    }

    pub fn status(&self) -> LicenceStatus {
        let stored = self.stored.lock().expect("licence lock").clone();
        let available = configured().is_some();
        let base = LicenceStatus {
            plan: "free",
            available,
            key: stored.as_ref().map(|s| mask_key(&s.key)),
            expires_at: None,
            lease_until: None,
            problem: None,
            buy_url: BUY_URL,
        };
        if stored.is_none() {
            return base;
        }
        match self.claims() {
            Ok(c) => LicenceStatus {
                plan: c.plan.as_str(),
                expires_at: c.expires_at,
                lease_until: Some(c.lease_until),
                ..base
            },
            Err(problem) => LicenceStatus {
                problem: Some(problem),
                ..base
            },
        }
    }

    fn claims(&self) -> Result<Claims, String> {
        let stored = self.stored.lock().expect("licence lock").clone();
        let stored = stored.ok_or("no licence key")?;
        let (_, public) = configured().ok_or("licensing is not set up in this version of probe")?;
        let claims =
            probe_licence::verify(&stored.token, &public).map_err(|r| r.message().to_string())?;
        claims
            .check(&machine()?, now())
            .map_err(|r| r.message().to_string())?;
        Ok(claims)
    }

    /// Activate `key` on this computer.
    pub fn activate(&self, key: &str) -> Result<LicenceStatus, String> {
        let key = normalise_key(key)
            .ok_or("That does not look like a probe licence key. It starts with PROBE- and has four groups of five characters.")?;
        let token = request("activate", &key, &label())?;
        self.save(Some(Stored { key, token }))?;
        Ok(self.status())
    }

    /// Renew this computer's activation if it is due. Network failures are
    /// quiet: the stored token keeps working until its lease ends.
    pub fn renew_if_due(&self) -> LicenceStatus {
        let stored = self.stored.lock().expect("licence lock").clone();
        let Some(stored) = stored else {
            return self.status();
        };
        let due = match self.claims() {
            Ok(c) => c.lease_until.saturating_sub(now()) < RENEW_WITHIN,
            Err(_) => true,
        };
        // If the server refuses or can't be reached, keep the key so the
        // person sees why; the old token keeps working until it ends.
        if due {
            if let Ok(token) = request("activate", &stored.key, &label()) {
                let _ = self.save(Some(Stored {
                    key: stored.key,
                    token,
                }));
            }
        }
        self.status()
    }

    /// Free this computer's place on the key and forget the key here.
    pub fn release(&self) -> Result<LicenceStatus, String> {
        let stored = self.stored.lock().expect("licence lock").clone();
        if let Some(s) = stored {
            let (server, _) =
                configured().ok_or("licensing is not set up in this version of probe")?;
            post(
                server,
                "release",
                &serde_json::json!({ "key": s.key, "machine": machine()? }),
            )?;
        }
        self.save(None)?;
        Ok(self.status())
    }

    fn save(&self, stored: Option<Stored>) -> Result<(), String> {
        if let Some(path) = &self.path {
            match &stored {
                Some(s) => {
                    if let Some(dir) = path.parent() {
                        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                    }
                    let text = serde_json::to_string(s).map_err(|e| e.to_string())?;
                    fs::write(path, text)
                        .map_err(|e| format!("could not save the licence: {e}"))?;
                }
                None => {
                    let _ = fs::remove_file(path);
                }
            }
        }
        *self.stored.lock().expect("licence lock") = stored;
        Ok(())
    }
}

fn configured() -> Option<(&'static str, probe_licence::VerifyingKey)> {
    let server = LICENCE_SERVER?;
    let public = probe_licence::verifying_key(LICENCE_PUBLIC_KEY?)?;
    Some((server, public))
}

fn request(action: &str, key: &str, label: &str) -> Result<String, String> {
    let (server, _) =
        configured().ok_or("Licences can't be activated yet: probe Pro is coming soon.")?;
    #[derive(Deserialize)]
    struct TokenReply {
        token: String,
    }
    let reply: TokenReply = serde_json::from_value(post(
        server,
        action,
        &serde_json::json!({ "key": key, "machine": machine()?, "label": label }),
    )?)
    .map_err(|_| "The licence server sent an unexpected reply.".to_string())?;
    Ok(reply.token)
}

fn post(server: &str, action: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();
    let url = format!("{}/v1/{action}", server.trim_end_matches('/'));
    let mut res = agent.post(&url).send_json(body).map_err(|_| {
        "Could not reach the licence server. Check the internet connection and try again."
            .to_string()
    })?;
    let status = res.status().as_u16();
    let text = res.body_mut().read_to_string().unwrap_or_default();
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    if (200..300).contains(&status) {
        return Ok(value);
    }
    // The server sends a refusal code; turn it into this build's wording.
    let refusal: Option<Refusal> = serde_json::from_value(value["error"].clone()).ok();
    Err(refusal.map_or_else(
        || format!("The licence server could not handle the request (error {status})."),
        |r| r.message().to_string(),
    ))
}

/// This computer's id as the licence server sees it: a salted hash.
fn machine() -> Result<String, String> {
    machine_uid::get()
        .map(|id| probe_licence::machine_hash(&id))
        .map_err(|_| {
            "This computer has no machine id, so a licence cannot be tied to it.".to_string()
        })
}

/// A label for the activation, so a key's owner can tell computers apart.
fn label() -> String {
    format!(
        "probe {} on {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    )
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_server_everything_stays_free() {
        let dir = std::env::temp_dir().join(format!("probe-licence-test-{}", std::process::id()));
        let l = Licence::open(Some(dir.join("licence.json")));
        let s = l.status();
        assert_eq!(s.plan, "free");
        assert_eq!(s.available, LICENCE_SERVER.is_some());
        assert!(l.plan().is_none());
        let err = l.activate("PROBE-AAAAA-BBBBB-CCCCC-DDDDD").unwrap_err();
        assert!(err.contains("coming soon"), "{err}");
        assert!(l
            .activate("hello")
            .unwrap_err()
            .contains("does not look like"));
    }

    #[test]
    fn this_computer_has_a_stable_hashed_id() {
        if let Ok(m) = machine() {
            assert_eq!(m.len(), 32);
            assert_eq!(m, machine().unwrap());
        }
    }
}
