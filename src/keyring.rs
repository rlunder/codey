//! codey's secrets in the GNOME keyring, through the Secret Service D-Bus
//! API (what libsecret wraps), so codey needs no libsecret. One item per
//! secret in the default collection, with the schema `<app id>.Secret` and
//! the attributes `name`, `description` and `url`. Values stay in codey:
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
    /// When the value, a JWT, stops being valid.
    pub expires: Option<SystemTime>,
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

fn schema() -> String {
    format!("{}.Secret", crate::app_id())
}

fn attrs(name: Option<&str>) -> HashMap<String, String> {
    let mut a = HashMap::from([("xdg:schema".to_string(), schema())]);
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
    let items = search(&conn, attrs(None)).await?;
    let session = session(&conn).await?;
    let mut out = Vec::new();
    for item in items {
        let props = properties(&conn, &item).await?;
        let attrs = props.get("Attributes").and_then(|v| v.get::<HashMap<String, String>>()).unwrap_or_default();
        let Some(name) = attrs.get("name").cloned() else { continue };
        let modified = props.get("Modified").and_then(|v| v.get::<u64>()).unwrap_or(0);
        let expires = secret(&conn, &item, &session).await.ok().and_then(|v| jwt_expiry(&v));
        out.push(Info {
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

/// The value, for copying or comparing. Never shown.
pub async fn lookup(name: &str) -> Result<Option<String>, String> {
    let conn = bus().await?;
    let Some(item) = search(&conn, attrs(Some(name))).await?.into_iter().next() else { return Ok(None) };
    let session = session(&conn).await?;
    secret(&conn, &item, &session).await.map(Some)
}

pub async fn remove(name: &str) -> Result<(), String> {
    let conn = bus().await?;
    for item in search(&conn, attrs(Some(name))).await? {
        let reply = call(&conn, item.as_str(), ITEM_IFACE, "Delete", ().to_variant()).await?;
        prompt(&conn, &reply.child_value(0).get::<ObjectPath>().ok_or("odd Delete reply")?).await?;
    }
    Ok(())
}

/// Stores or replaces, keeping the old description and URL when none is
/// given.
pub async fn store(name: &str, value: &str, description: Option<&str>, url: Option<&str>) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!("invalid name \"{name}\": letters, digits and _, not starting with a digit"));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err("empty value".into());
    }
    let old = list().await?.into_iter().find(|s| s.name == name);
    let description = description.map(str::to_string).or_else(|| old.as_ref().map(|o| o.description.clone())).unwrap_or_default();
    let url = url.map(str::to_string).or_else(|| old.as_ref().map(|o| o.url.clone())).unwrap_or_default();
    remove(name).await?;
    let conn = bus().await?;
    let session = session(&conn).await?;
    let mut attrs = attrs(Some(name));
    for (key, v) in [("description", description), ("url", url)] {
        if !v.is_empty() {
            attrs.insert(key.into(), v);
        }
    }
    let label = format!("codey secret {name}");
    let props: HashMap<String, glib::Variant> = HashMap::from([
        ("org.freedesktop.Secret.Item.Label".to_string(), label.to_variant()),
        ("org.freedesktop.Secret.Item.Attributes".to_string(), attrs.to_variant()),
    ]);
    let secret = (session, Vec::<u8>::new(), value.as_bytes().to_vec(), "text/plain".to_string());
    let reply = call(&conn, DEFAULT_COLLECTION, "org.freedesktop.Secret.Collection", "CreateItem", (props, secret, true).to_variant()).await?;
    let (_, p) = reply.get::<(ObjectPath, ObjectPath)>().ok_or("odd CreateItem reply")?;
    if !prompt(&conn, &p).await? {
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
