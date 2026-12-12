//! Sign-ins that fill a secret: OpenID Connect with the authorization code
//! flow, PKCE and a loopback redirect, and refreshing with the refresh
//! token. Endpoints come from the issuer's discovery document. HTTP goes
//! through `curl` with request bodies on stdin, so no code, token or client
//! secret is ever in a process's arguments. All of it blocks: run it off
//! the main loop.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(300);

/// How a secret gets its value by signing in. Kept as `oidc_*` attributes
/// on the secret's keyring item; none of it is secret.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    /// The issuer, whose `/.well-known/openid-configuration` names the endpoints.
    pub issuer: String,
    pub client_id: String,
    /// Space-separated; `offline_access` is added for a refresh token.
    pub scopes: String,
    /// The name of another secret holding the client secret, for apps that need one.
    pub client_secret: String,
    /// The registered redirect URI, or empty for `http://127.0.0.1:<any port>/`.
    pub redirect: String,
}

impl Identity {
    pub fn from_attrs(a: &HashMap<String, String>) -> Option<Identity> {
        let get = |k: &str| a.get(&format!("oidc_{k}")).cloned().unwrap_or_default();
        let id = Identity { issuer: get("issuer"), client_id: get("client_id"), scopes: get("scopes"), client_secret: get("client_secret"), redirect: get("redirect") };
        (!id.issuer.is_empty() && !id.client_id.is_empty()).then_some(id)
    }

    /// The attribute changes for `keyring::store`; empty ones are removed.
    pub fn changes(&self) -> Vec<(&'static str, String)> {
        vec![
            ("oidc_issuer", self.issuer.clone()),
            ("oidc_client_id", self.client_id.clone()),
            ("oidc_scopes", self.scopes.clone()),
            ("oidc_client_secret", self.client_secret.clone()),
            ("oidc_redirect", self.redirect.clone()),
        ]
    }

    pub fn check(&self) -> Result<(), String> {
        if !self.issuer.starts_with("https://") && !self.issuer.starts_with("http://127.0.0.1") && !self.issuer.starts_with("http://localhost") {
            return Err("The issuer must be an https:// URL.".into());
        }
        if self.client_id.trim().is_empty() {
            return Err("Enter the client id.".into());
        }
        if !self.client_secret.is_empty() && !crate::keyring::valid_name(&self.client_secret) {
            return Err("The client secret is the name of another secret.".into());
        }
        if !self.redirect.is_empty() {
            loopback(&self.redirect)?;
        }
        Ok(())
    }

    fn scope(&self) -> String {
        let mut scopes: Vec<&str> = self.scopes.split_whitespace().collect();
        if !scopes.contains(&"offline_access") {
            scopes.push("offline_access");
        }
        scopes.join(" ")
    }

    /// What the panel shows: the issuer's host.
    pub fn provider(&self) -> String {
        self.issuer.split("://").nth(1).unwrap_or(&self.issuer).split('/').next().unwrap_or_default().to_string()
    }
}

/// What a token endpoint returned.
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<SystemTime>,
}

pub struct Endpoints {
    pub authorization: String,
    pub token: String,
}

fn curl(url: &str, body: Option<&str>) -> Result<Value, String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "30", "-H", "Accept: application/json"]);
    if body.is_some() {
        cmd.args(["-H", "Content-Type: application/x-www-form-urlencoded", "--data-binary", "@-"]);
    }
    let mut child = cmd.arg("--").arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take()
        && let Some(b) = body
    {
        stdin.write_all(b.as_bytes()).map_err(|e| format!("curl: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("{}: {}", host(url), String::from_utf8_lossy(&out.stderr).trim()));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| format!("{} didn't answer with JSON", host(url)))?;
    if let Some(e) = v["error"].as_str() {
        let detail = v["error_description"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
        return Err(if detail.is_empty() { e.to_string() } else { format!("{e}: {detail}") });
    }
    Ok(v)
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).unwrap_or(url).split('/').next().unwrap_or(url)
}

pub fn discover(issuer: &str) -> Result<Endpoints, String> {
    let v = curl(&format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/')), None)?;
    let get = |k: &str| v[k].as_str().map(str::to_string).ok_or_else(|| format!("the issuer's discovery document has no {k}"));
    Ok(Endpoints { authorization: get("authorization_endpoint")?, token: get("token_endpoint")? })
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => match s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                Some(b) => {
                    out.push(b);
                    i += 2;
                }
                None => out.push(b'%'),
            },
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{}={}", encode(k), encode(v))).collect::<Vec<_>>().join("&")
}

fn base64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn random(n: usize) -> Result<String, String> {
    let mut buf = vec![0u8; n];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).map_err(|e| format!("/dev/urandom: {e}"))?;
    Ok(base64url(&buf))
}

fn challenge(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// (address to listen on, path to expect) for a registered redirect URI;
/// only plain-http loopback addresses.
fn loopback(redirect: &str) -> Result<(String, String), String> {
    let rest = redirect.strip_prefix("http://").ok_or("The redirect must be an http:// loopback address such as http://localhost:5173/callback.")?;
    let (authority, path) = rest.split_once('/').map(|(a, p)| (a, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let (host, port) = authority.rsplit_once(':').unwrap_or((authority, "80"));
    if !["localhost", "127.0.0.1", "[::1]"].contains(&host) {
        return Err("The redirect must be a loopback address: localhost, 127.0.0.1 or [::1].".into());
    }
    let port: u16 = port.parse().map_err(|_| "The redirect's port isn't a number.")?;
    let ip = if host == "[::1]" { "[::1]" } else { "127.0.0.1" };
    Ok((format!("{ip}:{port}"), path))
}

/// A sign-in waiting for the browser to come back.
pub struct SignIn {
    pub url: String,
    listener: TcpListener,
    path: String,
    redirect: String,
    state: String,
    verifier: String,
    token_endpoint: String,
}

/// Discovers the endpoints and starts listening; open `url` in the browser
/// and call `finish`.
pub fn start(id: &Identity) -> Result<SignIn, String> {
    let ends = discover(&id.issuer)?;
    let (listener, path, redirect) = if id.redirect.is_empty() {
        let l = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("can't listen on 127.0.0.1: {e}"))?;
        let port = l.local_addr().map_err(|e| e.to_string())?.port();
        (l, "/".to_string(), format!("http://127.0.0.1:{port}/"))
    } else {
        let (addr, path) = loopback(&id.redirect)?;
        let l = TcpListener::bind(&addr).map_err(|e| format!("can't listen on {addr} for the redirect: {e}"))?;
        (l, path, id.redirect.clone())
    };
    let state = random(16)?;
    let verifier = random(48)?;
    let sep = if ends.authorization.contains('?') { '&' } else { '?' };
    let url = format!(
        "{}{sep}{}",
        ends.authorization,
        form(&[
            ("client_id", &id.client_id),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", &id.scope()),
            ("state", &state),
            ("code_challenge", &challenge(&verifier)),
            ("code_challenge_method", "S256"),
        ])
    );
    Ok(SignIn { url, listener, path, redirect, state, verifier, token_endpoint: ends.token })
}

fn query(target: &str) -> HashMap<String, String> {
    target
        .split_once('?')
        .map(|(_, q)| q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect())
        .unwrap_or_default()
}

fn answer(stream: &mut std::net::TcpStream, ok: bool, text: &str) {
    let html = format!(
        "<!doctype html><meta charset=utf-8><title>codey</title><style>body{{font:16px system-ui;margin:3em;color:#222;background:#fafafa}}@media(prefers-color-scheme:dark){{body{{color:#eee;background:#222}}}}</style><h2>{}</h2><p>{}</p>",
        if ok { "Signed in" } else { "Sign-in failed" },
        text.replace('<', "&lt;")
    );
    let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
}

impl SignIn {
    /// Waits for the browser's redirect (until `cancel` or five minutes),
    /// then trades the code for tokens.
    pub fn finish(self, id: &Identity, client_secret: Option<&str>, cancel: Arc<AtomicBool>) -> Result<Tokens, String> {
        self.listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let began = Instant::now();
        let code = loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            if began.elapsed() > SIGN_IN_TIMEOUT {
                return Err("the sign-in timed out".into());
            }
            let mut stream = match self.listener.accept() {
                Ok((s, _)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(e) => return Err(e.to_string()),
            };
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let target = line.split_whitespace().nth(1).unwrap_or_default().to_string();
            if target.split('?').next() != Some(self.path.as_str()) {
                let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let q = query(&target);
            if q.get("state") != Some(&self.state) {
                answer(&mut stream, false, "The answer didn't belong to this sign-in. Start it again from codey.");
                return Err("the browser came back with the wrong state".into());
            }
            if let Some(e) = q.get("error") {
                let detail = q.get("error_description").map(|d| d.lines().next().unwrap_or_default().to_string()).unwrap_or_default();
                answer(&mut stream, false, &format!("{e} {detail}"));
                return Err(format!("{e}: {detail}"));
            }
            let Some(code) = q.get("code").cloned() else {
                answer(&mut stream, false, "No code came back.");
                return Err("no code came back".into());
            };
            answer(&mut stream, true, "You can close this tab and go back to codey.");
            break code;
        };
        let mut fields = vec![
            ("grant_type", "authorization_code"),
            ("client_id", id.client_id.as_str()),
            ("code", code.as_str()),
            ("redirect_uri", self.redirect.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        if let Some(s) = client_secret {
            fields.push(("client_secret", s));
        }
        tokens(&curl(&self.token_endpoint, Some(&form(&fields)))?)
    }
}

fn tokens(v: &Value) -> Result<Tokens, String> {
    Ok(Tokens {
        access: v["access_token"].as_str().ok_or("no access_token in the answer")?.to_string(),
        refresh: v["refresh_token"].as_str().map(str::to_string),
        expires: v["expires_in"].as_u64().map(|s| SystemTime::now() + Duration::from_secs(s)),
    })
}

pub fn refresh(id: &Identity, refresh_token: &str, client_secret: Option<&str>) -> Result<Tokens, String> {
    let ends = discover(&id.issuer)?;
    let scope = id.scope();
    let mut fields = vec![("grant_type", "refresh_token"), ("client_id", id.client_id.as_str()), ("refresh_token", refresh_token), ("scope", scope.as_str())];
    if let Some(s) = client_secret {
        fields.push(("client_secret", s));
    }
    tokens(&curl(&ends.token, Some(&form(&fields)))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_challenge_matches_the_rfc_example() {
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn query_strings_round_trip() {
        let q = query(&format!("/cb?{}", form(&[("code", "a b+c/=&"), ("state", "x")])));
        assert_eq!(q["code"], "a b+c/=&");
        assert_eq!(q["state"], "x");
    }

    #[test]
    fn only_loopback_redirects() {
        assert_eq!(loopback("http://localhost:5173/authentication/login-callback").unwrap(), ("127.0.0.1:5173".into(), "/authentication/login-callback".into()));
        assert!(loopback("https://localhost:5173/x").is_err());
        assert!(loopback("http://example.com:80/x").is_err());
    }
}
