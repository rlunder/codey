//! Plug-ins: programs codey asks about references like `DUT-1751` or `#1045`.
//! A plug-in is a folder with `plugin.json` and a program that reads one JSON
//! request on stdin and writes one JSON answer on stdout (see "Plug-ins" in
//! the README). Built-in ones are unpacked to ~/.local/share/codey/plugins;
//! ~/.config/codey/plugins/<name> adds one or replaces a built-in.

use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const BUILTIN: &[(&str, &[(&str, &str)])] = &[
    ("github", &[
        ("plugin.json", include_str!("../plugins/github/plugin.json")),
        ("github.py", include_str!("../plugins/github/github.py")),
    ]),
    ("jira", &[
        ("plugin.json", include_str!("../plugins/jira/plugin.json")),
        ("jira.py", include_str!("../plugins/jira/jira.py")),
    ]),
];

#[derive(Deserialize)]
struct Manifest {
    name: String,
    #[serde(default)]
    description: String,
    run: Vec<String>,
    #[serde(default)]
    requires: Vec<Vec<String>>,
    #[serde(default = "default_timeout")]
    timeout: u64,
}

fn default_timeout() -> u64 {
    20
}

/// What it takes to call a plug-in; cheap to clone into a worker thread.
#[derive(Clone, Debug)]
pub struct Runner {
    pub name: String,
    pub description: String,
    dir: PathBuf,
    run: Vec<String>,
    timeout: Duration,
}

/// A plug-in as found and checked, before its patterns are compiled.
pub struct Found {
    pub runner: Runner,
    pub requires: Vec<String>,
    pub state: Result<Probe, String>,
    pub disabled: bool,
}

/// What a plug-in's `patterns` answer gives: its reference patterns and an
/// optional line for the instructions of Claude sessions in codey.
pub struct Probe {
    pub patterns: Vec<String>,
    pub instructions: Option<String>,
}

pub struct Plugin {
    pub runner: Runner,
    pub requires: Vec<String>,
    pub patterns: Vec<String>,
    pub instructions: Option<String>,
    regexes: Vec<onig::Regex>,
    pub off: Option<String>,
    pub disabled: bool,
}

impl Runner {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the plug-in comes from, for the settings: built in, or the user's own.
    pub fn source(&self) -> &'static str {
        if !self.dir.starts_with(user_dir()) {
            "Built in"
        } else if BUILTIN.iter().any(|(name, _)| *name == self.name) {
            "Yours, replacing the built-in one"
        } else {
            "Yours"
        }
    }
}

fn builtin_dir() -> PathBuf {
    gtk::glib::user_data_dir().join("codey/plugins")
}

pub fn user_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("codey/plugins")
}

fn unpack_builtin() {
    for (name, files) in BUILTIN {
        let dir = builtin_dir().join(name);
        if std::fs::create_dir_all(&dir).is_err() {
            continue;
        }
        for (file, text) in *files {
            let path = dir.join(file);
            if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
                let _ = std::fs::write(&path, text);
            }
        }
    }
}

fn manifests() -> Vec<(PathBuf, Result<Manifest, String>)> {
    let mut by_name: BTreeMap<String, (PathBuf, Result<Manifest, String>)> = BTreeMap::new();
    for base in [builtin_dir(), user_dir()] {
        let Ok(entries) = std::fs::read_dir(&base) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            let file = dir.join("plugin.json");
            if !file.is_file() {
                continue;
            }
            let folder = entry.file_name().to_string_lossy().to_string();
            let parsed = std::fs::read_to_string(&file)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Manifest>(&t).map_err(|e| format!("plugin.json: {e}")));
            let name = parsed.as_ref().map(|m| m.name.clone()).unwrap_or(folder);
            by_name.insert(name, (dir, parsed));
        }
    }
    by_name.into_values().collect()
}

/// PATH from the user's interactive shell, so tools installed by brew, nvm and
/// the like are found even when codey was started from the desktop.
fn shell_path() -> Option<&'static str> {
    static PATH: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PATH.get_or_init(|| {
        let mut cmd = Command::new(crate::shell());
        cmd.args(["-ic", "printf '\\n@@%s@@' \"$PATH\""]);
        let out = run_with_timeout_in(cmd, None, Duration::from_secs(10), None).ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let start = text.rfind("@@/")? + 2;
        let end = start + text[start..].find("@@")?;
        Some(text[start..end].to_string())
    })
    .as_deref()
}

fn run_with_timeout(cmd: Command, input: Option<String>, timeout: Duration) -> Result<std::process::Output, String> {
    run_with_timeout_in(cmd, input, timeout, shell_path())
}

fn run_with_timeout_in(mut cmd: Command, input: Option<String>, timeout: Duration, path: Option<&str>) -> Result<std::process::Output, String> {
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let _ = stdin.write_all(text.as_bytes());
    }
    let pid = child.id() as i32;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(timeout) {
        Ok(out) => out.map_err(|e| e.to_string()),
        Err(_) => {
            unsafe { libc::kill(pid, libc::SIGKILL) };
            Err(format!("no answer in {} s", timeout.as_secs()))
        }
    }
}

impl Runner {
    /// Sends one request and returns the answer; `{"error": …}` comes back as Err.
    pub fn call(&self, request: &Value) -> Result<Value, String> {
        let program = self.run.first().ok_or("empty \"run\"")?;
        let mut cmd = Command::new(program);
        cmd.args(&self.run[1..]).current_dir(&self.dir);
        let out = run_with_timeout(cmd, Some(request.to_string()), self.timeout)?;
        let answer: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
            let err = String::from_utf8_lossy(&out.stderr);
            format!("not a JSON answer{}", err.lines().last().map(|l| format!(": {l}")).unwrap_or_default())
        })?;
        match answer.get("error").and_then(Value::as_str) {
            Some(e) => Err(e.to_string()),
            None => Ok(answer),
        }
    }
}

fn check(runner: &Runner, requires: &[Vec<String>]) -> Result<Probe, String> {
    for argv in requires {
        let Some(program) = argv.first() else { continue };
        let mut cmd = Command::new(program);
        cmd.args(&argv[1..]);
        match run_with_timeout(cmd, None, Duration::from_secs(10)) {
            Ok(out) if out.status.success() => {}
            Ok(_) => return Err(format!("`{}` failed", argv.join(" "))),
            Err(e) => return Err(format!("`{}`: {e}", argv.join(" "))),
        }
    }
    let answer = runner.call(&json!({"request": "patterns"}))?;
    Ok(Probe {
        patterns: answer["patterns"]
            .as_array()
            .map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect())
            .unwrap_or_default(),
        instructions: answer["instructions"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from),
    })
}

/// Unpacks the built-ins, then finds and checks every plug-in except those
/// named in `turned_off`, which aren't run at all. Blocking.
pub fn find_all(turned_off: &[String]) -> Vec<Found> {
    unpack_builtin();
    manifests()
        .into_iter()
        .map(|(dir, manifest)| match manifest {
            Ok(m) => {
                let runner = Runner {
                    name: m.name,
                    description: m.description,
                    dir,
                    run: m.run,
                    timeout: Duration::from_secs(m.timeout),
                };
                let requires = m.requires.iter().map(|argv| argv.join(" ")).collect();
                let disabled = turned_off.contains(&runner.name);
                let state = if disabled { Err("turned off in Settings".into()) } else { check(&runner, &m.requires) };
                Found { runner, requires, state, disabled }
            }
            Err(e) => {
                let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let disabled = turned_off.contains(&name);
                Found {
                    runner: Runner { name, description: String::new(), dir, run: vec![], timeout: Duration::from_secs(1) },
                    requires: vec![],
                    state: Err(e),
                    disabled,
                }
            }
        })
        .collect()
}

impl Plugin {
    pub fn compile(found: Found) -> Plugin {
        let (patterns, instructions, off) = match found.state {
            Ok(p) => (p.patterns, p.instructions, None),
            Err(e) => (vec![], None, Some(e)),
        };
        let mut regexes = Vec::new();
        let mut good = Vec::new();
        for p in patterns {
            match onig::Regex::new(&p) {
                Ok(r) => {
                    regexes.push(r);
                    good.push(p);
                }
                Err(e) => eprintln!("codey: plug-in {}: bad pattern {p}: {e}", found.runner.name),
            }
        }
        Plugin { runner: found.runner, requires: found.requires, patterns: good, instructions, regexes, off, disabled: found.disabled }
    }

    /// Whether `text` as a whole is one of this plug-in's references.
    pub fn claims(&self, text: &str) -> bool {
        self.regexes.iter().any(|r| r.find(text) == Some((0, text.len())))
    }

    fn find_in(&self, text: &str, out: &mut Vec<(usize, String)>, index: usize) {
        for r in &self.regexes {
            for (a, b) in r.find_iter(text) {
                let found = text[a..b].to_string();
                if !out.iter().any(|(_, s)| *s == found) {
                    out.push((index, found));
                }
            }
        }
    }
}

/// Every reference any plug-in recognises in `text`, as (plug-in index, text).
pub fn refs_in(plugins: &[Plugin], text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (i, p) in plugins.iter().enumerate() {
        p.find_in(text, &mut out, i);
    }
    out
}

pub fn git(root: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A repository as plug-ins see it: folder, branch and remotes. Blocking.
pub fn repo_info(root: &str) -> Value {
    let mut remotes = serde_json::Map::new();
    for line in git(root, &["remote", "-v"]).unwrap_or_default().lines() {
        let mut parts = line.split_whitespace();
        if let (Some(name), Some(url)) = (parts.next(), parts.next()) {
            remotes.entry(name.to_string()).or_insert(Value::String(url.to_string()));
        }
    }
    json!({
        "root": root,
        "branch": git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default(),
        "remotes": remotes,
    })
}

pub fn context(roots: &[String]) -> Value {
    json!({"repos": roots.iter().filter(|r| Path::new(r).join(".git").exists()).map(|r| repo_info(r)).collect::<Vec<_>>()})
}

/// Whether `branch` contains `name` as a whole part (so DUT-17 is not in DUT-175-x).
pub fn branch_has(branch: &str, name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    branch.match_indices(name).any(|(i, _)| {
        let before = branch[..i].chars().next_back();
        let after = branch[i + name.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_parts() {
        assert!(branch_has("DUT-1751-guid-usage-finder", "DUT-1751"));
        assert!(branch_has("feature/DUT-1751", "DUT-1751"));
        assert!(!branch_has("DUT-17510-x", "DUT-1751"));
        assert!(!branch_has("master", ""));
    }

    #[test]
    fn claims_whole_text() {
        let p = Plugin::compile(Found {
            runner: Runner { name: "t".into(), description: String::new(), dir: PathBuf::new(), run: vec![], timeout: Duration::from_secs(1) },
            requires: vec![],
            state: Ok(Probe { patterns: vec![r"\bDUT-[0-9]+\b".into(), r"(?<![A-Za-z0-9_/#&])#[0-9]{1,6}\b".into()], instructions: None }),
            disabled: false,
        });
        assert!(p.claims("DUT-12"));
        assert!(p.claims("#45"));
        assert!(!p.claims("xDUT-12"));
        let found: Vec<String> = refs_in(&[p], "see DUT-12 and a#4 and #45, DUT-12").into_iter().map(|(_, s)| s).collect();
        assert_eq!(found, ["DUT-12", "#45"]);
    }
}
