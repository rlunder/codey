//! `codey secret …`: secrets from the keyring for Claude's commands, without
//! ever printing a value. `run` puts them in a command's environment and
//! masks them in its output; `request` and `check` ask the user in the
//! tab's Secrets panel and print one word.

use crate::{ipc, keyring};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::time::SystemTime;

const MASK: &[u8] = b"***";
const MIN_MASK_LEN: usize = 4;

pub const USAGE: &str = "usage:\n  codey secret ls   (names, descriptions, when set, expiry; never values)\n  codey secret has NAME   (exit 0 when stored)\n  codey secret run NAME[:ENV]... -- CMD ARGS...   (CMD gets the secrets in its environment, {{NAME}} in ARGS is replaced, and the values are masked in its output)\n  codey secret request NAME [--reason R] [--description D] [--url U]   (asks in the tab's Secrets panel; prints stored or cancelled)\n  codey secret check NAME   (the user types the value they expect; prints match, mismatch or missing)";

fn block<T>(f: impl std::future::Future<Output = T>) -> T {
    gtk::glib::MainContext::new().block_on(f)
}

pub fn ago(t: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    span(secs).map(|s| format!("{s} ago")).unwrap_or_else(|| "just now".into())
}

pub fn until(t: SystemTime) -> Option<String> {
    let secs = t.duration_since(SystemTime::now()).ok()?.as_secs();
    Some(span(secs).map(|s| format!("in {s}")).unwrap_or_else(|| "in under a minute".into()))
}

fn span(secs: u64) -> Option<String> {
    for (unit, n) in [("year", 31_536_000), ("month", 2_592_000), ("day", 86_400), ("hour", 3_600), ("minute", 60)] {
        let k = secs / n;
        if k >= 1 {
            return Some(format!("{k} {unit}{}", if k > 1 { "s" } else { "" }));
        }
    }
    None
}

pub fn expiry(info: &keyring::Info) -> Option<String> {
    let t = info.expires?;
    Some(until(t).map(|s| format!("expires {s}")).unwrap_or_else(|| format!("expired {}", ago(t))))
}

pub fn cli(args: &[String]) -> Result<String, String> {
    match args.first().map(String::as_str) {
        Some("ls") => {
            let all = block(keyring::list())?;
            if all.is_empty() {
                return Ok("(no secrets)".into());
            }
            let width = all.iter().map(|s| s.name.len()).max().unwrap_or(0);
            Ok(all
                .iter()
                .map(|s| {
                    let mut line = format!("{:width$}  set {:<15}", s.name, ago(s.modified));
                    for part in [expiry(s), s.identity.as_ref().map(|i| format!("signs in at {}", i.provider())), Some(s.description.clone()), (!s.url.is_empty()).then(|| format!("<{}>", s.url))].into_iter().flatten() {
                        if !part.is_empty() {
                            line.push_str("  ");
                            line.push_str(&part);
                        }
                    }
                    line.trim_end().to_string()
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        Some("has") => {
            let name = args.get(1).filter(|n| keyring::valid_name(n)).ok_or(USAGE)?;
            if block(keyring::list())?.iter().any(|s| &s.name == name) {
                Ok(format!("{name}: stored"))
            } else {
                Err(format!("{name}: not stored"))
            }
        }
        Some("run") => std::process::exit(run(&args[1..])),
        Some("request") => {
            let name = args.get(1).filter(|n| keyring::valid_name(n)).ok_or(USAGE)?;
            let mut req = json!({ "cmd": "secret-request", "name": name });
            let mut it = args[2..].iter();
            while let Some(flag) = it.next() {
                let key = match flag.as_str() {
                    "--reason" | "--description" | "--url" => &flag[2..],
                    _ => return Err(USAGE.into()),
                };
                req[key] = it.next().cloned().unwrap_or_default().into();
            }
            let reply = ipc::request(req)?;
            Ok(format!("{name}: {}", reply["status"].as_str().unwrap_or("cancelled")))
        }
        Some("check") => {
            let name = args.get(1).filter(|n| keyring::valid_name(n)).ok_or(USAGE)?;
            let reply = ipc::request(json!({ "cmd": "secret-check", "name": name }))?;
            let status = reply["status"].as_str().unwrap_or("cancelled");
            if status == "match" { Ok(format!("{name}: match")) } else { Err(format!("{name}: {status}")) }
        }
        _ => Err(USAGE.into()),
    }
}

const REFRESH_AHEAD: std::time::Duration = std::time::Duration::from_secs(120);

/// For a secret filled by a sign-in: a new token from the refresh token
/// when the value has expired or is about to. One process at a time per
/// secret; the others find it fresh once they get the lock.
fn fresh(name: &str) -> Result<(), String> {
    let due = |info: &keyring::Info| info.identity.is_some() && info.expires.is_some_and(|t| t <= SystemTime::now() + REFRESH_AHEAD);
    if !block(keyring::list())?.iter().any(|i| i.name == name && due(i)) {
        return Ok(());
    }
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(format!("{dir}/codey-refresh-{}-{name}.lock", crate::app_id())).map_err(|e| e.to_string())?;
    unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX) };
    let Some(info) = block(keyring::list())?.into_iter().find(|i| i.name == name).filter(due) else { return Ok(()) };
    let Some(id) = info.identity else { return Ok(()) };
    let token = block(keyring::lookup_refresh(name))?.ok_or("there is no refresh token")?;
    let client_secret = if id.client_secret.is_empty() {
        None
    } else {
        Some(block(keyring::lookup(&id.client_secret))?.ok_or_else(|| format!("no secret named {} holds the client secret", id.client_secret))?)
    };
    let t = crate::oidc::refresh(&id, &token, client_secret.as_deref())?;
    let expires = t.expires.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs().to_string()).unwrap_or_default();
    block(keyring::store(name, &t.access, &[("expires", expires)]))?;
    if let Some(r) = &t.refresh {
        block(keyring::store_refresh(name, r))?;
    }
    Ok(())
}

fn mask(line: &[u8], values: &[Vec<u8>]) -> Vec<u8> {
    let mut out = line.to_vec();
    for v in values {
        let mut next = Vec::with_capacity(out.len());
        let mut i = 0;
        while i < out.len() {
            if out[i..].starts_with(v) {
                next.extend_from_slice(MASK);
                i += v.len();
            } else {
                next.push(out[i]);
                i += 1;
            }
        }
        out = next;
    }
    out
}

fn pump(from: impl Read, mut to: impl Write, values: Vec<Vec<u8>>) {
    let mut reader = BufReader::new(from);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        let _ = to.write_all(&mask(&line, &values));
        let _ = to.flush();
        line.clear();
    }
}

fn run(args: &[String]) -> i32 {
    let fail = |msg: String, code: i32| {
        eprintln!("codey secret: {msg}");
        code
    };
    let Some(sep) = args.iter().position(|a| a == "--").filter(|&s| s > 0 && s + 1 < args.len()) else {
        return fail(USAGE.into(), 2);
    };
    let mut argv: Vec<String> = args[sep + 1..].to_vec();
    let mut cmd_env = Vec::new();
    let mut values: Vec<Vec<u8>> = Vec::new();
    let mut missing = Vec::new();
    for spec in &args[..sep] {
        let (name, env) = spec.split_once(':').unwrap_or((spec, spec));
        if !keyring::valid_name(name) || !keyring::valid_name(env) {
            return fail(format!("invalid secret \"{spec}\""), 2);
        }
        if let Err(e) = fresh(name) {
            return fail(format!("{name} has expired and refreshing it failed ({e}): ask the user to sign in again with the request_secret tool"), 3);
        }
        let value = match block(keyring::lookup(name)) {
            Ok(Some(v)) => v.trim().to_string(),
            Ok(None) => {
                missing.push(name.to_string());
                continue;
            }
            Err(e) => return fail(e, 2),
        };
        for a in &mut argv {
            *a = a.replace(&format!("{{{{{name}}}}}"), &value);
        }
        if value.len() >= MIN_MASK_LEN {
            values.push(value.clone().into_bytes());
        }
        cmd_env.push((env.to_string(), value));
    }
    if !missing.is_empty() {
        return fail(format!("not stored: {} (ask for it with the request_secret tool or `codey secret request NAME --reason \"…\"`)", missing.join(", ")), 3);
    }
    values.sort_by_key(|v| std::cmp::Reverse(v.len()));
    let mut child = match Command::new(&argv[0]).args(&argv[1..]).envs(cmd_env).stdin(Stdio::inherit()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => return fail(format!("cannot run {}: {e}", argv[0]), 127),
    };
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let v2 = values.clone();
    let t1 = out.map(|o| std::thread::spawn(move || pump(o, std::io::stdout(), values)));
    let t2 = err.map(|e| std::thread::spawn(move || pump(e, std::io::stderr(), v2)));
    for t in [t1, t2].into_iter().flatten() {
        let _ = t.join();
    }
    match child.wait() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&s).unwrap_or(0)),
        Err(e) => fail(e.to_string(), 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_every_value_longest_first() {
        let values = vec![b"abcdef".to_vec(), b"abcd".to_vec()];
        assert_eq!(mask(b"x abcdef y abcd z\n", &values), b"x *** y *** z\n");
    }
}
