//! New versions from GitHub releases: a daily check, and an update the user
//! starts, which installs only a download signed with the release key.

use crate::App;
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

const REPO: &str = "rlunder/codey";
const RELEASE_KEY: &str = include_str!("../assets/release-key.pub");
const DAY: u64 = 24 * 60 * 60;

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes_url: String,
    assets: Vec<(String, String)>,
}

impl Release {
    /// A release with no files, for `codey debug update`.
    pub fn pretend(version: &str) -> Release {
        Release { version: version.to_string(), notes_url: format!("https://github.com/{REPO}/releases"), assets: Vec::new() }
    }

    fn asset(&self, name: &str) -> Option<&str> {
        self.assets.iter().find(|(n, _)| n == name).map(|(_, u)| u.as_str())
    }
}

/// How this copy of codey was installed, which decides how it can update.
pub enum Install {
    /// From a release tarball's install.sh: codey can replace it.
    Release(PathBuf),
    Cargo,
    Package,
    Other,
}

pub fn install_kind() -> Install {
    let exe = crate::exe_path();
    let marker = glib::user_data_dir().join("codey/release-install");
    if std::fs::read_to_string(marker).is_ok_and(|m| Path::new(m.trim()) == exe) {
        return Install::Release(exe);
    }
    let shown = exe.to_string_lossy();
    if shown.starts_with("/usr/") {
        Install::Package
    } else if shown.contains("/.cargo/bin/") {
        Install::Cargo
    } else {
        Install::Other
    }
}

fn parts(version: &str) -> Vec<u64> {
    version.trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

/// Whether `other` is a newer version than `mine` (major.minor.patch).
pub fn newer(other: &str, mine: &str) -> bool {
    parts(other) > parts(mine)
}

fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "120"])
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("download failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(out.stdout)
}

/// The latest published release. Blocking.
pub fn latest() -> Result<Release, String> {
    let body = curl(&[
        "--max-time",
        "15",
        "-H",
        "Accept: application/vnd.github+json",
        &format!("https://api.github.com/repos/{REPO}/releases/latest"),
    ])?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let tag = v["tag_name"].as_str().ok_or("no release found")?;
    Ok(Release {
        version: tag.trim_start_matches('v').to_string(),
        notes_url: v["html_url"].as_str().unwrap_or_default().to_string(),
        assets: v["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
            .collect(),
    })
}

fn decode_key(text: &str) -> Option<minisign_verify::PublicKey> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))?;
    minisign_verify::PublicKey::from_base64(line).ok()
}

fn release_key() -> Option<minisign_verify::PublicKey> {
    decode_key(RELEASE_KEY)
}

/// Whether this build can verify releases, and so update itself.
pub fn can_verify() -> bool {
    release_key().is_some()
}

/// Checks `data` against its minisign signature and that the signature was
/// made for this file of this version, so an older signed file can't be passed
/// off as the new one.
fn verify(key: &minisign_verify::PublicKey, data: &[u8], signature: &str, version: &str, name: &str) -> Result<(), String> {
    let sig = minisign_verify::Signature::decode(signature).map_err(|e| format!("bad signature file: {e}"))?;
    key.verify(data, &sig, false).map_err(|_| "the download's signature doesn't match the release key".to_string())?;
    if sig.trusted_comment() != format!("codey v{version} {name}") {
        return Err(format!("the signature is for “{}”, not this download", sig.trusted_comment()));
    }
    Ok(())
}

/// Downloads, verifies and installs `release` over the codey at `exe`, keeping
/// the old binary as `codey.old` next to it. Blocking.
pub fn install(release: &Release, exe: &Path) -> Result<(), String> {
    let name = format!("codey-{}-x86_64-linux.tar.gz", release.version);
    let url = release.asset(&name).ok_or_else(|| format!("the release has no {name}"))?;
    let sig_url = release.asset(&format!("{name}.minisig")).ok_or("the release isn't signed")?;
    let data = curl(&[url])?;
    let signature = String::from_utf8(curl(&[sig_url])?).map_err(|_| "bad signature file".to_string())?;
    let key = release_key().ok_or("this build of codey has no release key")?;
    install_verified(&key, &data, &signature, &release.version, exe)
}

/// Installs a downloaded release tarball once its signature checks out.
fn install_verified(key: &minisign_verify::PublicKey, data: &[u8], signature: &str, version: &str, exe: &Path) -> Result<(), String> {
    let name = format!("codey-{version}-x86_64-linux.tar.gz");
    verify(key, data, signature, version, &name)?;
    let dir = std::env::temp_dir().join(format!("codey-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let result = (|| {
        let tarball = dir.join(&name);
        std::fs::write(&tarball, data).map_err(|e| e.to_string())?;
        let status = Command::new("tar").arg("-xzf").arg(&tarball).arg("-C").arg(&dir).status().map_err(|e| format!("tar: {e}"))?;
        if !status.success() {
            return Err("couldn't unpack the download".to_string());
        }
        let folder = dir.join(name.trim_end_matches(".tar.gz"));
        let reported = Command::new(folder.join("bin/codey")).arg("--version").output().map_err(|e| format!("the new codey doesn't start: {e}"))?;
        if String::from_utf8_lossy(&reported.stdout).trim() != format!("codey {version}") {
            return Err("the new codey reports a different version".to_string());
        }
        let bin = exe.parent().ok_or("codey's folder is unknown")?;
        let out = Command::new("sh").arg(folder.join("install.sh")).env("XDG_BIN_HOME", bin).output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(format!("installing failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn stamp_path() -> PathBuf {
    glib::user_state_dir().join("codey/update-check")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

impl App {
    /// Checks for a new version a minute after start and then daily, at most
    /// once a day across restarts, unless turned off in Settings.
    pub(crate) fn start_update_checks(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(60, move || {
            let Some(app) = weak.upgrade() else { return glib::ControlFlow::Break };
            app.check_for_update(false);
            glib::ControlFlow::Continue
        });
    }

    /// `force` checks even if the last check was less than a day ago.
    pub(crate) fn check_for_update(self: &Rc<Self>, force: bool) {
        if !force && !self.config.borrow().check_updates {
            return;
        }
        let last: u64 = std::fs::read_to_string(stamp_path()).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        if !force && now().saturating_sub(last) < DAY {
            return;
        }
        if self.update_checking.replace(true) {
            return;
        }
        let path = stamp_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, now().to_string());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(latest).await.unwrap_or_else(|_| Err("check failed".into()));
            let Some(app) = weak.upgrade() else { return };
            app.update_checking.set(false);
            match found {
                Ok(r) if newer(&r.version, env!("CARGO_PKG_VERSION")) => app.set_update(Some(r)),
                Ok(_) => app.set_update(None),
                Err(e) => eprintln!("codey: update check: {e}"),
            }
        });
    }

    pub(crate) fn set_update(&self, release: Option<Release>) {
        let tip = release.as_ref().map(|r| format!("Main menu · codey {} is available", r.version));
        *self.update.borrow_mut() = release;
        self.menu_buttons.borrow_mut().retain(|w| w.upgrade().is_some());
        for button in self.menu_buttons.borrow().iter().filter_map(|w| w.upgrade()) {
            if tip.is_some() {
                button.add_css_class("accent");
            } else {
                button.remove_css_class("accent");
            }
            button.set_tooltip_text(Some(tip.as_deref().unwrap_or("Main menu")));
        }
    }

    /// The dialog behind "Update to codey X…" in the main menu.
    pub(crate) fn show_update(self: &Rc<Self>) {
        let Some(release) = self.update.borrow().clone() else { return };
        let Some(window) = self.active_win().map(|w| w.window.clone()) else { return };
        let kind = install_kind();
        let mine = env!("CARGO_PKG_VERSION");
        let (body, can_install) = match &kind {
            Install::Release(_) if can_verify() => (
                format!("You have codey {mine}. Updating downloads the new version, checks its signature, installs it and restarts codey; your tabs and sessions come back."),
                true,
            ),
            Install::Release(_) => (format!("You have codey {mine}. This build can't check release signatures, so download the new version from the release page."), false),
            Install::Cargo => (
                format!("You have codey {mine}, built from source. To update, run this in your codey folder:\n\ngit pull && cargo install --path . --locked"),
                false,
            ),
            Install::Package => (format!("You have codey {mine} from a package. Download the new .deb or .rpm from the release page and install it."), false),
            Install::Other => (format!("You have codey {mine}. Download the new version from the release page."), false),
        };
        let dialog = adw::AlertDialog::new(Some(&format!("codey {} is available", release.version)), Some(&body));
        dialog.add_response("close", "Close");
        dialog.add_response("notes", "Release page");
        if can_install {
            dialog.add_response("update", "Update and restart");
            dialog.set_response_appearance("update", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("update"));
        }
        dialog.set_close_response("close");
        let url = release.notes_url.clone();
        let parent = window.clone();
        dialog.connect_response(Some("notes"), move |_, _| {
            gtk::UriLauncher::new(&url).launch(Some(&parent), None::<&gio::Cancellable>, |_| {});
        });
        let weak = Rc::downgrade(self);
        dialog.connect_response(Some("update"), move |_, _| {
            let (Some(app), Install::Release(exe)) = (weak.upgrade(), install_kind()) else { return };
            app.run_update(release.clone(), exe);
        });
        dialog.present(Some(&window));
    }

    fn run_update(self: &Rc<Self>, release: Release, exe: PathBuf) {
        for w in self.wins() {
            w.restart_banner.set_title(&format!("Downloading codey {}…", release.version));
            w.restart_banner.set_button_label(None);
            w.restart_banner.set_revealed(true);
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let version = release.version.clone();
            let result = gio::spawn_blocking(move || install(&release, &exe)).await.unwrap_or_else(|_| Err("the update stopped".into()));
            let Some(app) = weak.upgrade() else { return };
            match result {
                Ok(()) => {
                    eprintln!("codey: updated to {version}; restarting once no tab is busy");
                    *app.restart_from.borrow_mut() = Some(String::new());
                    app.try_restart();
                }
                Err(e) => {
                    for w in app.wins() {
                        w.restart_banner.set_revealed(false);
                    }
                    if let Some(window) = app.active_win().map(|w| w.window.clone()) {
                        adw::AlertDialog::new(Some("codey wasn't updated"), Some(&format!("{e}\n\nNothing was changed."))).choose(Some(&window), None::<&gio::Cancellable>, |_| {});
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_key, newer, verify};

    const TEST_KEY: &str = "untrusted comment: minisign public key D90CA5A7EAFA2C1E\nRWQeLPrqp6UM2R9yTYMoDKTM076wJfNdLwora0r5ciZxdEwWnmkeHvLo\n";
    const SIGNATURE: &str = "untrusted comment: signature from minisign secret key\nRUQeLPrqp6UM2VgtS99mbKGNEfYV0BJ6MQdWPBzAx2M6JqoEVJX+nB10iLL/1ufbTrCxNHpiOjEG1SM4gqaIqAet0WJZBzWf1QU=\ntrusted comment: codey v9.9.9 small.txt\n4jJwE8K6jXy7wSM0POR3Cng2oFZxSK2kioV8tvHho0BPohAZGYvQUF7zKEfkZge7f7nTxmEeVSQQd6uM9wxjCQ==\n";

    #[test]
    fn verifies_signature_and_what_it_was_for() {
        let key = decode_key(TEST_KEY).unwrap();
        assert!(verify(&key, b"hello codey\n", SIGNATURE, "9.9.9", "small.txt").is_ok());
        assert!(verify(&key, b"hello codey!\n", SIGNATURE, "9.9.9", "small.txt").is_err());
        assert!(verify(&key, b"hello codey\n", SIGNATURE, "9.9.10", "small.txt").is_err());
        assert!(verify(&key, b"hello codey\n", SIGNATURE, "9.9.9", "other.txt").is_err());
        assert!(decode_key("").is_none());
    }

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(newer("0.1.10", "0.1.9"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
    }

    /// Installs a real release tarball signed with the test key into a
    /// scratch home. Run with CODEY_TEST_RELEASE=<folder with the tarball and
    /// its .minisig> cargo test -- --ignored
    #[test]
    #[ignore]
    fn installs_a_signed_release() {
        let dir = std::path::PathBuf::from(std::env::var("CODEY_TEST_RELEASE").unwrap());
        let name = "codey-0.1.0-x86_64-linux.tar.gz";
        let data = std::fs::read(dir.join(name)).unwrap();
        let sig = std::fs::read_to_string(dir.join(format!("{name}.minisig"))).unwrap();
        let key = decode_key(TEST_KEY).unwrap();
        let home = std::env::temp_dir().join(format!("codey-update-test-{}", std::process::id()));
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("codey"), "old").unwrap();
        unsafe { std::env::set_var("XDG_DATA_HOME", home.join("data")) };
        assert!(super::install_verified(&key, &data[..data.len() - 1], &sig, "0.1.0", &bin.join("codey")).is_err());
        super::install_verified(&key, &data, &sig, "0.1.0", &bin.join("codey")).unwrap();
        assert_eq!(std::fs::read_to_string(bin.join("codey.old")).unwrap(), "old");
        let out = std::process::Command::new(bin.join("codey")).arg("--version").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "codey 0.1.0");
        let marker = std::fs::read_to_string(home.join("data/codey/release-install")).unwrap();
        assert_eq!(marker.trim(), bin.join("codey").to_string_lossy());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
