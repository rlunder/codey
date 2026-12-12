use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabRecord {
    pub cwd: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default, skip_serializing)]
    pane_open: bool,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default, skip_serializing)]
    pane_width: Option<i32>,
    /// The panel docked next to the terminal ("stage", "diff"), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub panel_widths: BTreeMap<String, i32>,
    /// Repositories Claude edited files in, most recent first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// Extra environment for claude ("KEY=value"); set on demo tabs.
    #[serde(skip)]
    pub env: Vec<String>,
    /// A demo tab (`codey demo`): never saved.
    #[serde(skip)]
    pub demo: bool,
}

impl TabRecord {
    /// Records saved before panels were generic had `pane_open`/`pane_width`
    /// for the stage.
    fn upgrade(&mut self) {
        if std::mem::take(&mut self.pane_open) && self.pinned.is_none() {
            self.pinned = Some("stage".into());
        }
        if let Some(w) = self.pane_width.take() {
            self.panel_widths.entry("stage".into()).or_insert(w);
        }
        if let Some(start) = self.transcript.as_deref().and_then(crate::claude::start_folder)
            && start != self.cwd
        {
            self.cwd = start;
        }
    }

    pub fn new(cwd: String, args: Vec<String>) -> Self {
        TabRecord {
            cwd,
            session_id: None,
            args,
            name: None,
            media: None,
            pane_open: false,
            quiet: false,
            pane_width: None,
            pinned: None,
            panel_widths: BTreeMap::new(),
            repos: Vec::new(),
            pending_note: None,
            transcript: None,
            env: Vec::new(),
            demo: false,
        }
    }
}

/// `tabs` lists every tab, window after window; `windows` says how many of
/// them each window holds (empty: one window with all of them).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub tabs: Vec<TabRecord>,
    pub selected: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<SavedWindow>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub tabs: usize,
    pub selected: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    pub font: String,
    pub claude_args: Vec<String>,
    pub new_tab_folder: String,
    pub check_updates: bool,
    pub plugins_off: Vec<String>,
    pub scrollback_lines: i64,
    pub stage_max_gb: f64,
    pub stage_keep_per_tab: usize,
    pub stage_orphan_days: u64,
    pub stage_max_file_gb: f64,
    /// Open gaps in the terminal for stage entries and code cards. Off: code
    /// links on a line of their own are drawn as short links, like the ones
    /// inside a sentence, and nothing is shifted.
    pub inline_gaps: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font: "Monospace 11".into(),
            claude_args: vec!["--enable-auto-mode".into()],
            new_tab_folder: String::new(),
            check_updates: true,
            plugins_off: Vec::new(),
            scrollback_lines: 100_000,
            stage_max_gb: 5.0,
            stage_keep_per_tab: 10,
            stage_orphan_days: 14,
            stage_max_file_gb: 1.0,
            inline_gaps: true,
        }
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn state_path() -> PathBuf {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".local/state"));
    base.join("codey/tabs.json")
}

pub fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home().join(".config"));
    base.join("codey/config.json")
}

pub fn load_config() -> Config {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Writes `config`, keeping keys in the file that `Config` doesn't know.
pub fn save_config(config: &Config) {
    let path = config_path();
    let mut doc: serde_json::Value = fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(serde_json::Value::is_object)
        .unwrap_or_else(|| serde_json::json!({}));
    if let (Some(doc), Ok(serde_json::Value::Object(ours))) = (doc.as_object_mut(), serde_json::to_value(config)) {
        doc.extend(ours);
    }
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(&doc)
        && fs::write(&tmp, text + "\n").is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn load() -> Saved {
    let mut saved: Saved = fs::read_to_string(state_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    for tab in &mut saved.tabs {
        tab.args.retain(|a| !a.starts_with("[codey]"));
        tab.upgrade();
    }
    saved
}

pub fn save(saved: &Saved) {
    let path = state_path();
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(text) = serde_json::to_string_pretty(saved)
        && fs::write(&tmp, text).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn history_dir() -> PathBuf {
    state_path().with_file_name("history")
}

pub fn save_with_history(previous: &Saved, next: &Saved) {
    if next.tabs.len() < previous.tabs.len() {
        let dir = history_dir();
        let _ = fs::create_dir_all(&dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(text) = serde_json::to_string_pretty(previous) {
            let _ = fs::write(dir.join(format!("{stamp}.json")), text);
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            let excess = files.len().saturating_sub(30);
            for f in files.into_iter().take(excess) {
                let _ = fs::remove_file(f);
            }
        }
    }
    save(next);
}

pub fn system_stopping() -> bool {
    std::process::Command::new("systemctl")
        .arg("is-system-running")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "stopping")
}

pub fn home_dir() -> String {
    home().to_string_lossy().into_owned()
}

impl Config {
    /// Where new tabs start: the configured folder, or home when unset or gone.
    pub fn new_tab_dir(&self) -> String {
        let dir = self.new_tab_folder.trim();
        if !dir.is_empty() && std::path::Path::new(dir).is_dir() { dir.to_string() } else { home_dir() }
    }
}
