//! The licence server: issues keys, activates computers and signs tokens.
//!
//! Keys are created by the seller with the `probe-licence issue` command
//! (after a bank transfer, a payment link or, later, a payment provider's
//! webhook). The app calls `POST /v1/activate` with the key and its machine
//! hash and gets a signed token back; `POST /v1/release` frees the computer.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use ed25519_dalek::SigningKey;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{key_hash, key_id, normalise_key, sign, Claims, Plan, Refusal, DAY, LEASE_DAYS};

pub const API: &str = "v1";
/// How far back the monthly limit looks.
const MONTH: u64 = 30 * DAY;

pub struct Db {
    conn: Connection,
}

#[derive(Debug, Clone, Serialize)]
pub struct KeyInfo {
    pub id: String,
    pub plan: Plan,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub max_concurrent: u32,
    pub monthly_cap: u32,
    pub note: String,
    pub revoked: bool,
    pub active_now: u32,
}

/// The terms a new key is issued with.
pub struct NewKey<'a> {
    pub plan: Plan,
    /// Days until the key ends; `None` for no end date.
    pub days: Option<u64>,
    pub max_concurrent: u32,
    pub monthly_cap: u32,
    pub note: &'a str,
}

impl Db {
    pub fn open(path: &str) -> rusqlite::Result<Db> {
        Db::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> rusqlite::Result<Db> {
        Db::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Db> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS keys (
               id             INTEGER PRIMARY KEY,
               key_hash       TEXT NOT NULL UNIQUE,
               key_id         TEXT NOT NULL,
               plan           TEXT NOT NULL,
               created_at     INTEGER NOT NULL,
               expires_at     INTEGER,
               max_concurrent INTEGER NOT NULL,
               monthly_cap    INTEGER NOT NULL,
               note           TEXT NOT NULL DEFAULT '',
               revoked_at     INTEGER
             );
             CREATE TABLE IF NOT EXISTS activations (
               key        INTEGER NOT NULL REFERENCES keys(id),
               machine    TEXT NOT NULL,
               label      TEXT NOT NULL,
               first_seen INTEGER NOT NULL,
               last_seen  INTEGER NOT NULL,
               lease_until INTEGER NOT NULL,
               PRIMARY KEY (key, machine)
             );",
        )?;
        Ok(Db { conn })
    }

    /// Create a key and return it. The key is shown once: only its hash is kept.
    pub fn issue(&mut self, k: &NewKey, now: u64) -> rusqlite::Result<String> {
        let key = crate::new_key();
        self.conn.execute(
            "INSERT INTO keys (key_hash, key_id, plan, created_at, expires_at, max_concurrent, monthly_cap, note)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                key_hash(&key),
                key_id(&key),
                k.plan.as_str(),
                now as i64,
                k.days.map(|d| (now + d * DAY) as i64),
                k.max_concurrent,
                k.monthly_cap,
                k.note,
            ],
        )?;
        Ok(key)
    }

    /// Activate (or renew) `machine` for `key` and return the claims to sign.
    pub fn activate(
        &mut self,
        key: &str,
        machine: &str,
        label: &str,
        now: u64,
    ) -> Result<Claims, ActivateError> {
        let key = normalise_key(key).ok_or(Refusal::UnknownKey)?;
        let row = self
            .conn
            .query_row(
                "SELECT id, plan, expires_at, max_concurrent, monthly_cap, revoked_at
                 FROM keys WHERE key_hash = ?1",
                params![key_hash(&key)],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, u32>(3)?,
                        r.get::<_, u32>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, plan, expires_at, max_concurrent, monthly_cap, revoked)) = row else {
            return Err(Refusal::UnknownKey.into());
        };
        if revoked.is_some() {
            return Err(Refusal::Revoked.into());
        }
        let expires_at = expires_at.map(|e| e as u64);
        if expires_at.is_some_and(|e| now >= e) {
            return Err(Refusal::Expired.into());
        }
        let plan = Plan::parse(&plan).unwrap_or(Plan::Pro);
        let now_i = now as i64;

        let known: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM activations WHERE key = ?1 AND machine = ?2",
                params![id, machine],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        let active_elsewhere: u32 = self.conn.query_row(
            "SELECT COUNT(*) FROM activations WHERE key = ?1 AND machine != ?2 AND lease_until > ?3",
            params![id, machine, now_i],
            |r| r.get(0),
        )?;
        let is_active_here: bool = self
            .conn
            .query_row(
                "SELECT 1 FROM activations WHERE key = ?1 AND machine = ?2 AND lease_until > ?3",
                params![id, machine, now_i],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !is_active_here && active_elsewhere >= max_concurrent {
            return Err(Refusal::TooManyComputers.into());
        }
        if !known {
            let this_month: u32 = self.conn.query_row(
                "SELECT COUNT(*) FROM activations WHERE key = ?1 AND first_seen > ?2",
                params![id, now_i - MONTH as i64],
                |r| r.get(0),
            )?;
            if this_month >= monthly_cap {
                return Err(Refusal::MonthlyLimit.into());
            }
        }

        let lease_until =
            expires_at.map_or(now + LEASE_DAYS * DAY, |e| e.min(now + LEASE_DAYS * DAY));
        self.conn.execute(
            "INSERT INTO activations (key, machine, label, first_seen, last_seen, lease_until)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5)
             ON CONFLICT (key, machine) DO UPDATE
               SET label = ?3, last_seen = ?4, lease_until = ?5",
            params![id, machine, label, now_i, lease_until as i64],
        )?;
        Ok(Claims {
            v: 1,
            plan,
            key_id: key_id(&key),
            machine: machine.to_string(),
            issued_at: now,
            lease_until,
            expires_at,
        })
    }

    /// End `machine`'s activation so the key can be used elsewhere.
    pub fn release(&mut self, key: &str, machine: &str, now: u64) -> Result<(), ActivateError> {
        let key = normalise_key(key).ok_or(Refusal::UnknownKey)?;
        let n = self.conn.execute(
            "UPDATE activations SET lease_until = ?3
             WHERE machine = ?2 AND key = (SELECT id FROM keys WHERE key_hash = ?1)",
            params![key_hash(&key), machine, now as i64],
        )?;
        if n == 0 {
            return Err(Refusal::UnknownKey.into());
        }
        Ok(())
    }

    /// Cancel a key, by the key itself or its short id.
    pub fn revoke(&mut self, key_or_id: &str, now: u64) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "UPDATE keys SET revoked_at = ?2 WHERE (key_hash = ?1 OR key_id = ?3) AND revoked_at IS NULL",
            params![
                normalise_key(key_or_id).map(|k| key_hash(&k)).unwrap_or_default(),
                now as i64,
                key_or_id.trim().to_ascii_lowercase()
            ],
        )?;
        Ok(n > 0)
    }

    /// Add days to a key, counted from its end date or from now if it has ended.
    pub fn extend(&mut self, key_or_id: &str, days: u64, now: u64) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "UPDATE keys SET expires_at = MAX(COALESCE(expires_at, ?2), ?2) + ?3
             WHERE key_hash = ?1 OR key_id = ?4",
            params![
                normalise_key(key_or_id)
                    .map(|k| key_hash(&k))
                    .unwrap_or_default(),
                now as i64,
                (days * DAY) as i64,
                key_or_id.trim().to_ascii_lowercase()
            ],
        )?;
        Ok(n > 0)
    }

    pub fn list(&self, now: u64) -> rusqlite::Result<Vec<KeyInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT k.key_id, k.plan, k.created_at, k.expires_at, k.max_concurrent, k.monthly_cap, k.note,
                    k.revoked_at IS NOT NULL,
                    (SELECT COUNT(*) FROM activations a WHERE a.key = k.id AND a.lease_until > ?1)
             FROM keys k ORDER BY k.created_at DESC",
        )?;
        let rows = stmt.query_map(params![now as i64], |r| {
            Ok(KeyInfo {
                id: r.get(0)?,
                plan: Plan::parse(&r.get::<_, String>(1)?).unwrap_or(Plan::Pro),
                created_at: r.get::<_, i64>(2)? as u64,
                expires_at: r.get::<_, Option<i64>>(3)?.map(|e| e as u64),
                max_concurrent: r.get(4)?,
                monthly_cap: r.get(5)?,
                note: r.get(6)?,
                revoked: r.get(7)?,
                active_now: r.get(8)?,
            })
        })?;
        rows.collect()
    }
}

#[derive(Debug)]
pub enum ActivateError {
    Refused(Refusal),
    Db(rusqlite::Error),
}

impl From<Refusal> for ActivateError {
    fn from(r: Refusal) -> Self {
        ActivateError::Refused(r)
    }
}

impl From<rusqlite::Error> for ActivateError {
    fn from(e: rusqlite::Error) -> Self {
        ActivateError::Db(e)
    }
}

// -------------------------------------------------------------------- HTTP

pub struct AppState {
    pub db: Mutex<Db>,
    pub signing_key: SigningKey,
}

#[derive(Deserialize)]
pub struct ActivateRequest {
    pub key: String,
    pub machine: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Deserialize)]
pub struct ReleaseRequest {
    pub key: String,
    pub machine: String,
}

#[derive(Serialize)]
pub struct TokenResponse {
    pub token: String,
}

#[derive(Serialize)]
pub struct ErrorResponse {
    pub error: Refusal,
    pub message: &'static str,
}

type Reply<T> = Result<Json<T>, (StatusCode, Json<ErrorResponse>)>;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn refused(e: ActivateError) -> (StatusCode, Json<ErrorResponse>) {
    match e {
        ActivateError::Refused(r) => {
            let code = match r {
                Refusal::UnknownKey => StatusCode::NOT_FOUND,
                Refusal::TooManyComputers | Refusal::MonthlyLimit => StatusCode::CONFLICT,
                _ => StatusCode::FORBIDDEN,
            };
            (
                code,
                Json(ErrorResponse {
                    error: r,
                    message: r.message(),
                }),
            )
        }
        ActivateError::Db(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: Refusal::BadToken,
                message: "The licence server had a problem. Try again in a minute.",
            }),
        ),
    }
}

fn valid_machine(m: &str) -> bool {
    m.len() == 32 && m.bytes().all(|b| b.is_ascii_hexdigit())
}

async fn activate(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ActivateRequest>,
) -> Reply<TokenResponse> {
    if !valid_machine(&req.machine) {
        return Err(refused(Refusal::BadToken.into()));
    }
    let label: String = req.label.chars().take(80).collect();
    let claims =
        s.db.lock()
            .expect("db lock")
            .activate(&req.key, &req.machine, &label, now())
            .map_err(refused)?;
    Ok(Json(TokenResponse {
        token: sign(&claims, &s.signing_key),
    }))
}

async fn release(
    State(s): State<Arc<AppState>>,
    Json(req): Json<ReleaseRequest>,
) -> Reply<serde_json::Value> {
    s.db.lock()
        .expect("db lock")
        .release(&req.key, &req.machine, now())
        .map_err(refused)?;
    Ok(Json(serde_json::json!({ "released": true })))
}

async fn health() -> &'static str {
    "ok"
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route(&format!("/{API}/health"), get(health))
        .route(&format!("/{API}/activate"), post(activate))
        .route(&format!("/{API}/release"), post(release))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{verify, verifying_key};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const T0: u64 = 1_800_000_000;
    const M1: &str = "11111111111111111111111111111111";
    const M2: &str = "22222222222222222222222222222222";
    const M3: &str = "33333333333333333333333333333333";

    fn pass(db: &mut Db, days: Option<u64>, concurrent: u32, monthly: u32) -> String {
        db.issue(
            &NewKey {
                plan: Plan::Pro,
                days,
                max_concurrent: concurrent,
                monthly_cap: monthly,
                note: "test",
            },
            T0,
        )
        .unwrap()
    }

    fn refusal(r: Result<Claims, ActivateError>) -> Refusal {
        match r {
            Err(ActivateError::Refused(r)) => r,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn activation_leases_move_between_computers() {
        let mut db = Db::open_in_memory().unwrap();
        let key = pass(&mut db, Some(30), 1, 10);

        let c = db.activate(&key, M1, "Lenovo", T0).unwrap();
        assert_eq!(c.lease_until, T0 + LEASE_DAYS * DAY);
        // Renewing the same computer is always allowed.
        db.activate(&key, M1, "Lenovo", T0 + DAY).unwrap();
        // A second computer waits while the first holds the only place...
        assert_eq!(
            refusal(db.activate(&key, M2, "Dell", T0 + DAY)),
            Refusal::TooManyComputers
        );
        // ...until the first is released,
        db.release(&key, M1, T0 + DAY).unwrap();
        db.activate(&key, M2, "Dell", T0 + DAY).unwrap();
        // or its lease runs out without renewal.
        let later = T0 + DAY + LEASE_DAYS * DAY;
        db.activate(&key, M3, "HP", later).unwrap();
    }

    #[test]
    fn monthly_cap_stops_key_sharing() {
        let mut db = Db::open_in_memory().unwrap();
        let key = pass(&mut db, None, 5, 2);
        db.activate(&key, M1, "a", T0).unwrap();
        db.activate(&key, M2, "b", T0).unwrap();
        assert_eq!(
            refusal(db.activate(&key, M3, "c", T0)),
            Refusal::MonthlyLimit
        );
        // Known computers still renew.
        db.activate(&key, M1, "a", T0 + DAY).unwrap();
        // A month later the count starts again.
        db.activate(&key, M3, "c", T0 + MONTH + DAY).unwrap();
    }

    #[test]
    fn passes_expire_and_leases_never_outlive_them() {
        let mut db = Db::open_in_memory().unwrap();
        let key = pass(&mut db, Some(3), 2, 10);
        let c = db.activate(&key, M1, "a", T0).unwrap();
        assert_eq!(c.lease_until, T0 + 3 * DAY);
        assert_eq!(c.expires_at, Some(T0 + 3 * DAY));
        assert_eq!(
            refusal(db.activate(&key, M1, "a", T0 + 3 * DAY)),
            Refusal::Expired
        );
        assert!(db.extend(&key, 30, T0 + 4 * DAY).unwrap());
        db.activate(&key, M1, "a", T0 + 4 * DAY).unwrap();
    }

    #[test]
    fn unknown_and_revoked_keys_are_refused() {
        let mut db = Db::open_in_memory().unwrap();
        assert_eq!(
            refusal(db.activate("PROBE-AAAAA-BBBBB-CCCCC-DDDDD", M1, "a", T0)),
            Refusal::UnknownKey
        );
        assert_eq!(
            refusal(db.activate("not a key", M1, "a", T0)),
            Refusal::UnknownKey
        );
        let key = pass(&mut db, None, 2, 10);
        let id = db.list(T0).unwrap()[0].id.clone();
        assert!(db.revoke(&id, T0).unwrap());
        assert_eq!(refusal(db.activate(&key, M1, "a", T0)), Refusal::Revoked);
    }

    #[tokio::test]
    async fn http_activation_returns_a_verifiable_token() {
        let (secret, public) = crate::new_signing_key();
        let mut db = Db::open_in_memory().unwrap();
        let key = pass(&mut db, None, 2, 10);
        let state = Arc::new(AppState {
            db: Mutex::new(db),
            signing_key: crate::signing_key(&secret).unwrap(),
        });
        let app = router(state);

        let body = serde_json::json!({ "key": key, "machine": M1, "label": "test" }).to_string();
        let res = app
            .clone()
            .oneshot(
                Request::post("/v1/activate")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let token: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let claims = verify(
            token["token"].as_str().unwrap(),
            &verifying_key(&public).unwrap(),
        )
        .unwrap();
        assert_eq!(claims.machine, M1);

        let bad = serde_json::json!({ "key": "PROBE-AAAAA-BBBBB-CCCCC-DDDDD", "machine": M1 })
            .to_string();
        let res = app
            .oneshot(
                Request::post("/v1/activate")
                    .header("content-type", "application/json")
                    .body(Body::from(bad))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}
