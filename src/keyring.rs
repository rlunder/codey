//! codey's secrets in the GNOME keyring, through the Secret Service D-Bus
//! API (what libsecret wraps), so codey needs no libsecret. One item per
//! secret in the default collection, with the schema `<app id>.Secret` and
//! the attributes `name`, `description`, `url` and, for one filled by a
//! sign-in, the identity's (`oidc_*`) and `expires`. Refresh tokens are
//! items of their own under `<app id>.Refresh`, so nothing that lists or
//! runs secrets ever sees them. Values stay in codey:
//! they go to the keyring, the clipboard, a comparison, a child process's
//! environment or the expiry check, never to a page, a reply or a log.

use gtk::{gio, glib};
use glib::prelude::*;
use glib::variant::ObjectPath;
use std::collections::HashMap;
use std::time::{Duration, SystemTime};

const SERVICE: &str = "org.freedesktop.secrets";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const SERVICE_IFACE: &str = "org.freedesktop.Secret.Service";
const ITEM_IFACE: &str = "org.freedesktop.Secret.Item";
const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";
const DEFAULT_COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";
const TIMEOUT_MS: i32 = 60_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub name: String,
    pub description: String,
    pub url: String,
    pub modified: SystemTime,
    /// When the value stops being valid: a JWT's `exp`, or what the sign-in said.
    pub expires: Option<SystemTime>,
    pub identity: Option<crate::oidc::Identity>,
}

#[derive(Clone, Copy)]
enum Kind {
    Secret,
    Refresh,
}

/// Names are environment-variable names, so `codey secret run` can export them as they are.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

async fn bus() -> Result<gio::DBusConnection, String> {
    gio::bus_get_future(gio::BusType::Session).await.map_err(|e| e.to_string())
}

async fn call(conn: &gio::DBusConnection, object: &str, iface: &str, method: &str, args: glib::Variant) -> Result<glib::Variant, String> {
    conn.call_future(Some(SERVICE), object, iface, method, Some(&args), None, gio::DBusCallFlags::NONE, TIMEOUT_MS)
        .await
        .map_err(|e| e.message().to_string())
}

/// Runs a keyring prompt (unlocking, confirming) and waits for it; false
/// when it was dismissed.
async fn prompt(conn: &gio::DBusConnection, prompt: &ObjectPath) -> Result<bool, String> {
    if prompt.as_str() == "/" {
        return Ok(true);
    }
    let (tx, rx) = futures_channel::oneshot::channel::<bool>();
    let tx = std::cell::RefCell::new(Some(tx));
    let _sub = conn.subscribe_to_signal(Some(SERVICE), Some(PROMPT_IFACE), Some("Completed"), Some(prompt.as_str()), None, gio::DBusSignalFlags::NONE, move |s| {
        let dismissed = s.parameters.child_value(0).get::<bool>().unwrap_or(true);
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(!dismissed);
        }
    });
    call(conn, prompt.as_str(), PROMPT_IFACE, "Prompt", ("",).to_variant()).await?;
    rx.await.map_err(|_| "the keyring prompt went away".to_string())
}

async fn session(conn: &gio::DBusConnection) -> Result<ObjectPath, String> {
    let reply = call(conn, SERVICE_PATH, SERVICE_IFACE, "OpenSession", ("plain", "".to_variant()).to_variant()).await?;
    reply.child_value(1).get::<ObjectPath>().ok_or_else(|| "no keyring session".to_string())
}

/// The items matching `attrs`, unlocked (the keyring may prompt).
async fn search(conn: &gio::DBusConnection, attrs: HashMap<String, String>) -> Result<Vec<ObjectPath>, String> {
    let reply = call(conn, SERVICE_PATH, SERVICE_IFACE, "SearchItems", (attrs,).to_variant()).await?;
    let (mut unlocked, locked) = reply.get::<(Vec<ObjectPath>, Vec<ObjectPath>)>().ok_or("odd SearchItems reply")?;
    if !locked.is_empty() {
        let reply = call(conn, SERVICE_PATH, SERVICE_IFACE, "Unlock", (locked,).to_variant()).await?;
        let (done, p) = reply.get::<(Vec<ObjectPath>, ObjectPath)>().ok_or("odd Unlock reply")?;
        unlocked.extend(done);
        if !prompt(conn, &p).await? {
            return Err("the keyring stayed locked".into());
        }
    }
    Ok(unlocked)
}

fn schema(kind: Kind) -> String {
    format!("{}.{}", crate::app_id(), match kind {
        Kind::Secret => "Secret",
        Kind::Refresh => "Refresh",
    })
}

fn attrs(kind: Kind, name: Option<&str>) -> HashMap<String, String> {
    let mut a = HashMap::from([("xdg:schema".to_string(), schema(kind))]);
    if let Some(n) = name {
        a.insert("name".into(), n.into());
    }
    a
}

async fn properties(conn: &gio::DBusConnection, item: &ObjectPath) -> Result<HashMap<String, glib::Variant>, String> {
    let reply = conn
        .call_future(Some(SERVICE), item.as_str(), "org.freedesktop.DBus.Properties", "GetAll", Some(&(ITEM_IFACE,).to_variant()), None, gio::DBusCallFlags::NONE, TIMEOUT_MS)
        .await
        .map_err(|e| e.message().to_string())?;
    reply.child_value(0).get::<HashMap<String, glib::Variant>>().ok_or_else(|| "odd item properties".into())
}

async fn secret(conn: &gio::DBusConnection, item: &ObjectPath, session: &ObjectPath) -> Result<String, String> {
    let reply = call(conn, item.as_str(), ITEM_IFACE, "GetSecret", (session.clone(),).to_variant()).await?;
    let (_, _, value, _) = reply.child_value(0).get::<(ObjectPath, Vec<u8>, Vec<u8>, String)>().ok_or("odd secret")?;
    String::from_utf8(value).map_err(|_| "the value isn't text".into())
}

/// The `exp` of a JWT: three base64url parts, the middle one JSON.
fn jwt_expiry(value: &str) -> Option<SystemTime> {
    let parts: Vec<&str> = value.trim().split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let json = base64url(parts[1])?;
    let exp = serde_json::from_slice::<serde_json::Value>(&json).ok()?.get("exp")?.as_u64()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(exp))
}

fn base64url(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Every secret, by name. Reads the values only to find JWT expiry.
pub async fn list() -> Result<Vec<Info>, String> {
    let conn = bus().await?;
    let items = search(&conn, attrs(Kind::Secret, None)).await?;
    let session = session(&conn).await?;
    let mut out = Vec::new();
    for item in items {
        let props = properties(&conn, &item).await?;
        let attrs = props.get("Attributes").and_then(|v| v.get::<HashMap<String, String>>()).unwrap_or_default();
        let Some(name) = attrs.get("name").cloned() else { continue };
        let modified = props.get("Modified").and_then(|v| v.get::<u64>()).unwrap_or(0);
        let expires = secret(&conn, &item, &session)
            .await
            .ok()
            .and_then(|v| jwt_expiry(&v))
            .or_else(|| attrs.get("expires").and_then(|e| e.parse().ok()).map(|e| SystemTime::UNIX_EPOCH + Duration::from_secs(e)));
        out.push(Info {
            identity: crate::oidc::Identity::from_attrs(&attrs),
            description: attrs.get("description").cloned().unwrap_or_default(),
            url: attrs.get("url").cloned().unwrap_or_default(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(modified),
            expires,
            name,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

async fn lookup_kind(kind: Kind, name: &str) -> Result<Option<String>, String> {
    let conn = bus().await?;
    let Some(item) = search(&conn, attrs(kind, Some(name))).await?.into_iter().next() else { return Ok(None) };
    let session = session(&conn).await?;
    secret(&conn, &item, &session).await.map(Some)
}

/// The value, for copying, comparing or a command's environment. Never shown.
pub async fn lookup(name: &str) -> Result<Option<String>, String> {
    lookup_kind(Kind::Secret, name).await
}

/// The refresh token of a secret filled by a sign-in. Only for the token endpoint.
pub async fn lookup_refresh(name: &str) -> Result<Option<String>, String> {
    lookup_kind(Kind::Refresh, name).await
}

async fn remove_kind(conn: &gio::DBusConnection, kind: Kind, name: &str) -> Result<HashMap<String, String>, String> {
    let mut old = HashMap::new();
    for item in search(conn, attrs(kind, Some(name))).await? {
        if let Some(a) = properties(conn, &item).await?.get("Attributes").and_then(|v| v.get::<HashMap<String, String>>()) {
            old = a;
        }
        let reply = call(conn, item.as_str(), ITEM_IFACE, "Delete", ().to_variant()).await?;
        prompt(conn, &reply.child_value(0).get::<ObjectPath>().ok_or("odd Delete reply")?).await?;
    }
    Ok(old)
}

/// Deletes the secret and its refresh token.
pub async fn remove(name: &str) -> Result<(), String> {
    let conn = bus().await?;
    remove_kind(&conn, Kind::Secret, name).await?;
    remove_kind(&conn, Kind::Refresh, name).await?;
    Ok(())
}

pub async fn store_refresh(name: &str, token: &str) -> Result<(), String> {
    let conn = bus().await?;
    remove_kind(&conn, Kind::Refresh, name).await?;
    create(&conn, Kind::Refresh, name, token, HashMap::new()).await
}

pub async fn remove_refresh(name: &str) -> Result<(), String> {
    remove_kind(&bus().await?, Kind::Refresh, name).await.map(|_| ())
}

/// Stores or replaces the value. The old attributes are kept, then
/// `changes` applied: an empty value removes that attribute.
pub async fn store(name: &str, value: &str, changes: &[(&str, String)]) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!("invalid name \"{name}\": letters, digits and _, not starting with a digit"));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err("empty value".into());
    }
    let conn = bus().await?;
    let mut fields = remove_kind(&conn, Kind::Secret, name).await?;
    for (key, v) in changes {
        if v.is_empty() {
            fields.remove(*key);
        } else {
            fields.insert(key.to_string(), v.clone());
        }
    }
    if !changes.iter().any(|(k, _)| *k == "expires") {
        fields.remove("expires");
    }
    create(&conn, Kind::Secret, name, value, fields).await
}

async fn create(conn: &gio::DBusConnection, kind: Kind, name: &str, value: &str, mut fields: HashMap<String, String>) -> Result<(), String> {
    let session = session(conn).await?;
    fields.extend(attrs(kind, Some(name)));
    let attrs = fields;
    let label = match kind {
        Kind::Secret => format!("codey secret {name}"),
        Kind::Refresh => format!("codey refresh token for {name}"),
    };
    let props: HashMap<String, glib::Variant> = HashMap::from([
        ("org.freedesktop.Secret.Item.Label".to_string(), label.to_variant()),
        ("org.freedesktop.Secret.Item.Attributes".to_string(), attrs.to_variant()),
    ]);
    let secret = (session, Vec::<u8>::new(), value.as_bytes().to_vec(), "text/plain".to_string());
    let reply = call(conn, DEFAULT_COLLECTION, "org.freedesktop.Secret.Collection", "CreateItem", (props, secret, true).to_variant()).await?;
    let (_, p) = reply.get::<(ObjectPath, ObjectPath)>().ok_or("odd CreateItem reply")?;
    if !prompt(conn, &p).await? {
        return Err("the keyring stayed locked".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_like_environment_variables() {
        assert!(valid_name("DEV_TOKEN") && valid_name("_x1"));
        assert!(!valid_name("1X") && !valid_name("A-B") && !valid_name(""));
    }

    #[test]
    fn jwt_expiry_from_the_payload() {
        let payload = "eyJzdWIiOiJ4IiwiZXhwIjoxNzAwMDAwMDAwfQ";
        assert_eq!(jwt_expiry(&format!("aGVhZA.{payload}.c2ln")), Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)));
        assert_eq!(jwt_expiry("not-a-jwt"), None);
    }
}
