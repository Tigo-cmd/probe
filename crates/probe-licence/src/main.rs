//! probe-licence: issue licence keys and run the activation server.

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use probe_licence::server::{router, AppState, Db, NewKey};
use probe_licence::{mask_key, Plan};

const USAGE: &str = "\
usage:
  probe-licence keygen [--signing-key FILE]
        make the signing key pair; prints the public key to build into probe
  probe-licence issue pro|shop [--days N] [--computers N] [--monthly N] [--note TEXT] [--db FILE]
        create a licence key; it is shown once
        defaults: pro: 2 computers at once, 10 a month; shop: 5 and 50
  probe-licence list [--db FILE]                    list keys (short ids only)
  probe-licence extend KEY_OR_ID --days N [--db FILE] add time to a key
  probe-licence revoke KEY_OR_ID [--db FILE]        cancel a key
  probe-licence serve [--db FILE] [--listen ADDR] [--signing-key FILE]
        run the activation server

defaults: --db probe-licence.sqlite3  --listen 127.0.0.1:8650  --signing-key licence-signing.key

The server speaks plain HTTP: put it behind a TLS reverse proxy (Caddy, nginx).
Keep the signing key secret and backed up: losing it means every app must be
rebuilt with a new public key.

examples:
  probe-licence issue pro --days 7 --note \"7-day pass, bank transfer from Ade\"
  probe-licence issue pro --days 30 --note \"monthly, order 1042\"
  probe-licence issue shop --days 365 --computers 5 --note \"Ikeja Repairs, yearly\"";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let db = take(&mut args, "--db").unwrap_or_else(|| "probe-licence.sqlite3".into());
    let listen = take(&mut args, "--listen").unwrap_or_else(|| "127.0.0.1:8650".into());
    let key_file = take(&mut args, "--signing-key").unwrap_or_else(|| "licence-signing.key".into());
    let days = take(&mut args, "--days");
    let computers = take(&mut args, "--computers");
    let monthly = take(&mut args, "--monthly");
    let note = take(&mut args, "--note").unwrap_or_default();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let num = |v: &Option<String>| -> Result<Option<u64>, String> {
        v.as_deref()
            .map(|s| s.parse::<u64>().map_err(|_| format!("not a number: {s}")))
            .transpose()
    };
    let now = now();

    let result: Result<(), String> = match words.as_slice() {
        ["keygen"] => keygen(&key_file),
        ["issue", plan] => (|| {
            let plan = Plan::parse(plan).ok_or("plan must be pro or shop")?;
            let (def_c, def_m) = match plan {
                Plan::Pro => (2, 10),
                Plan::Shop => (5, 50),
            };
            let new = NewKey {
                plan,
                days: num(&days)?,
                max_concurrent: num(&computers)?.unwrap_or(def_c) as u32,
                monthly_cap: num(&monthly)?.unwrap_or(def_m) as u32,
                note: &note,
            };
            let key = Db::open(&db)
                .and_then(|mut d| d.issue(&new, now))
                .map_err(|e| e.to_string())?;
            println!("New {} key, shown only now:\n\n  {key}\n", plan.as_str());
            match new.days {
                Some(d) => println!("Valid for {d} days."),
                None => println!("No end date."),
            }
            println!(
                "Up to {} computers at once, {} different computers a month.",
                new.max_concurrent, new.monthly_cap
            );
            Ok(())
        })(),
        ["list"] => (|| {
            let keys = Db::open(&db)
                .and_then(|d| d.list(now))
                .map_err(|e| e.to_string())?;
            if keys.is_empty() {
                println!("No keys yet. Create one with: probe-licence issue pro --days 7");
            }
            for k in keys {
                let ends = k.expires_at.map_or("no end".to_string(), |e| {
                    if e <= now {
                        "ended".into()
                    } else {
                        format!("{} days left", (e - now).div_ceil(86_400))
                    }
                });
                let state = if k.revoked { "revoked" } else { "ok" };
                println!(
                    "{}  {:<4} {:<8} {:<14} {}/{} active  {}",
                    k.id,
                    k.plan.as_str(),
                    state,
                    ends,
                    k.active_now,
                    k.max_concurrent,
                    k.note
                );
            }
            Ok(())
        })(),
        ["extend", key] => (|| {
            let d = num(&days)?.ok_or("give --days N")?;
            let ok = Db::open(&db)
                .and_then(|mut db| db.extend(key, d, now))
                .map_err(|e| e.to_string())?;
            if !ok {
                return Err("no such key".into());
            }
            println!("Added {d} days to {}.", shown(key));
            Ok(())
        })(),
        ["revoke", key] => (|| {
            let ok = Db::open(&db)
                .and_then(|mut db| db.revoke(key, now))
                .map_err(|e| e.to_string())?;
            if !ok {
                return Err("no such key, or already revoked".into());
            }
            println!(
                "Revoked {}. Computers using it lose Pro within 7 days.",
                shown(key)
            );
            Ok(())
        })(),
        ["serve"] => serve(&db, &listen, &key_file),
        ["-h" | "--help" | "help"] | [] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(64);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("probe-licence: {e}");
            ExitCode::FAILURE
        }
    }
}

fn shown(key_or_id: &str) -> String {
    probe_licence::normalise_key(key_or_id).map_or(key_or_id.to_string(), |k| mask_key(&k))
}

fn keygen(path: &str) -> Result<(), String> {
    if std::path::Path::new(path).exists() {
        return Err(format!(
            "{path} already exists; refusing to overwrite a signing key"
        ));
    }
    let (secret, public) = probe_licence::new_signing_key();
    write_secret(path, &secret).map_err(|e| format!("{path}: {e}"))?;
    println!("Signing key written to {path}. Keep it secret and backed up.\n");
    println!("Public key, to put in probe's LICENCE_PUBLIC_KEY:\n\n  {public}\n");
    Ok(())
}

#[cfg(unix)]
fn write_secret(path: &str, secret: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(secret.as_bytes())
}

#[cfg(not(unix))]
fn write_secret(path: &str, secret: &str) -> std::io::Result<()> {
    std::fs::write(path, secret)
}

fn serve(db: &str, listen: &str, key_file: &str) -> Result<(), String> {
    let secret = std::fs::read_to_string(key_file)
        .map_err(|e| format!("{key_file}: {e} (create one with: probe-licence keygen)"))?;
    let signing_key =
        probe_licence::signing_key(&secret).ok_or(format!("{key_file}: not a signing key"))?;
    let db = Db::open(db).map_err(|e| e.to_string())?;
    let state = Arc::new(AppState {
        db: Mutex::new(db),
        signing_key,
    });
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let listener = tokio::net::TcpListener::bind(listen)
            .await
            .map_err(|e| format!("{listen}: {e}"))?;
        println!("probe-licence listening on http://{listen}");
        axum::serve(listener, router(state))
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await
            .map_err(|e| e.to_string())
    })
}

fn take(args: &mut Vec<String>, name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    args.remove(i);
    (i < args.len()).then(|| args.remove(i))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
