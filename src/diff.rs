//! The files panel's changes: what a branch changes against the branch it was branched
//! from, since the point where it left it, including uncommitted and untracked files; on the
//! default branch, the uncommitted changes. The repositories are the tab's
//! folder, every one Claude edited a file in (from `PostToolUse` hooks, or the
//! transcript for a tab that predates them), and every one a Bash command
//! changed (its state before and after, from `PreToolUse` and `PostToolUse`),
//! most recently edited first.
//! git runs off the UI thread, with optional locks off so it never contends
//! with Claude's own git commands for the index.

use crate::float::Panel;
use crate::{App, Tab};
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

const MAX_PATCH: usize = 4 << 20;
const MAX_UNTRACKED_FILE: u64 = 512 << 10;
const MAX_UNTRACKED_FILES: usize = 200;
const POLL: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct DiffState {
    pub signature: RefCell<Option<String>>,
    running: Cell<bool>,
    again: Cell<bool>,
    poll: RefCell<Option<glib::SourceId>>,
    scanned: Cell<bool>,
    before: RefCell<Vec<(String, Vec<(String, String)>)>>,
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_any(dir: &Path, args: &[&str]) -> String {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Claude Code tools that edit a file; their `file_path` (or `notebook_path`)
/// tells which repository a session works in.
pub const EDIT_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];
const MAX_REPOS: usize = 20;
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn edited_path(input: &Value) -> Option<&str> {
    input.get("file_path").or_else(|| input.get("notebook_path")).and_then(Value::as_str)
}

pub(crate) fn root_of(dir: &Path) -> Option<String> {
    let dir = dir.ancestors().find(|d| d.is_dir())?;
    git(dir, &["rev-parse", "--show-toplevel"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The main checkout of the repository holding `dir`, the same for all of
/// its worktrees.
pub(crate) fn main_root_of(dir: &Path) -> Option<String> {
    let dir = dir.ancestors().find(|d| d.is_dir())?;
    let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let common = Path::new(common.trim());
    let root = if common.file_name().is_some_and(|n| n == ".git") { common.parent()? } else { common };
    Some(root.to_string_lossy().into_owned())
}

/// The most folders one Bash command is looked at for repositories.
const MAX_COMMAND_DIRS: usize = 12;
/// Bash commands whose before-state is kept while they run.
const MAX_PENDING: usize = 16;

/// Folders a Bash command works in: its working folder, the targets of `cd`
/// and `git -C`, and the folders of absolute or `~` paths. Relative `cd`
/// targets are taken from the folder before them.
pub(crate) fn command_dirs(command: &str, cwd: &str) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let expand = |t: &str, base: &Path| -> PathBuf {
        if t == "~" {
            home.clone()
        } else if let Some(rest) = t.strip_prefix("~/") {
            home.join(rest)
        } else {
            base.join(t)
        }
    };
    let mut base = PathBuf::from(cwd);
    let mut dirs: Vec<PathBuf> = Vec::new();
    let push = |d: PathBuf, dirs: &mut Vec<PathBuf>| {
        if !d.as_os_str().is_empty() && !dirs.contains(&d) && dirs.len() < MAX_COMMAND_DIRS {
            dirs.push(d);
        }
    };
    if !cwd.is_empty() {
        push(base.clone(), &mut dirs);
    }
    let tokens: Vec<String> = command
        .split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`' | '<' | '>'))
        .map(|t| t.trim_matches(|c| matches!(c, '\'' | '"' | ',')).trim_start_matches("$("))
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    for (i, t) in tokens.iter().enumerate() {
        let prev = i.checked_sub(1).map(|j| tokens[j].as_str());
        if t.starts_with('$') || t.contains('*') {
            continue;
        }
        if prev == Some("cd") && !t.starts_with('-') {
            base = expand(t, &base);
            push(base.clone(), &mut dirs);
        } else if prev == Some("-C") && i >= 2 && tokens[..i - 1].iter().rev().take(3).any(|x| x == "git") {
            push(expand(t, &base), &mut dirs);
        } else if t.starts_with('/') || t.starts_with("~/") {
            let p = expand(t.split('=').next_back().unwrap_or(t), &base);
            push(if p.is_dir() { p } else { p.parent().map(Path::to_path_buf).unwrap_or(p) }, &mut dirs);
        }
    }
    dirs
}

/// The branch a repository's work is merged into: origin's HEAD, or the first
/// of main and master that exists.
fn default_branch(root: &Path) -> Option<String> {
    git(root, &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            ["origin/main", "origin/master", "main", "master"]
                .into_iter()
                .find(|r| git(root, &["rev-parse", "--verify", "-q", r]).is_some())
                .map(str::to_string)
        })
}

/// What a command can change in a repository: the branch, HEAD, the status,
/// and the size and time of every changed file.
fn state(root: &str) -> String {
    let root = Path::new(root);
    let head = git_any(root, &["rev-parse", "--symbolic-full-name", "HEAD", "HEAD"]);
    let status = git_status(root);
    let mut sig = format!("{head}\0{status}");
    for entry in status.split('\0').filter(|e| e.len() > 3) {
        if let Ok(m) = std::fs::metadata(root.join(&entry[3..])) {
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
            sig.push_str(&format!("\0{}:{}", m.len(), t.as_nanos()));
        }
    }
    sig
}

/// The repositories a Bash command names that aren't in `known`, with their
/// state before it runs.
fn command_states(command: &str, cwd: &str, known: &[String]) -> Vec<(String, String)> {
    let mut roots: Vec<String> = Vec::new();
    for dir in command_dirs(command, cwd) {
        if let Some(root) = root_of(&dir)
            && !roots.contains(&root)
            && !known.contains(&root)
        {
            roots.push(root);
        }
    }
    roots.into_iter().map(|r| {
        let s = state(&r);
        (r, s)
    }).collect()
}

/// Repositories a session's transcript edited files in, most recent first.
/// Bash commands aren't counted: a transcript can't tell which of the
/// repositories a command named it changed.
fn transcript_repos(transcript: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(transcript) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for line in text.lines().rev().filter(|l| l.contains("\"tool_use\"")) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(items) = v["message"]["content"].as_array() else { continue };
        for item in items.iter().rev() {
            if item["type"] != "tool_use" || !EDIT_TOOLS.contains(&item["name"].as_str().unwrap_or_default()) {
                continue;
            }
            if let Some(dir) = edited_path(&item["input"]).and_then(|p| Path::new(p).parent())
                && !dirs.iter().any(|d| d == dir)
            {
                dirs.push(dir.to_path_buf());
            }
        }
    }
    let mut roots: Vec<String> = Vec::new();
    for dir in dirs {
        if let Some(root) = root_of(&dir)
            && !roots.contains(&root)
        {
            roots.push(root);
            if roots.len() == MAX_REPOS {
                break;
            }
        }
    }
    roots
}

/// How a repository is compared: a branch against where it left the branch it
/// was branched from, or (on the default branch, detached, or without one) the
/// uncommitted changes against HEAD.
enum Mode {
    Branch { parent: String },
    Uncommitted { why: String },
}

struct Repo {
    root: PathBuf,
    branch: String,
    mode: Mode,
}

fn repo(root: &str) -> Repo {
    let root = PathBuf::from(root);
    let Some(branch) = git(&root, &["symbolic-ref", "--short", "-q", "HEAD"]).map(|b| b.trim().to_string()) else {
        return Repo { root, branch: "detached HEAD".into(), mode: Mode::Uncommitted { why: "detached HEAD".into() } };
    };
    let mode = match default_branch(&root) {
        None => Mode::Uncommitted { why: "no default branch".into() },
        Some(d) if d.strip_prefix("origin/").unwrap_or(&d) == branch => {
            Mode::Uncommitted { why: format!("on the default branch, {branch}") }
        }
        Some(default) => Mode::Branch { parent: parent_branch(&root, &branch, &default) },
    };
    Repo { root, branch, mode }
}

static PARENTS: std::sync::Mutex<Option<std::collections::HashMap<(PathBuf, String), String>>> = std::sync::Mutex::new(None);

pub fn forget_parents() {
    if let Ok(mut p) = PARENTS.lock() {
        *p = None;
    }
}

/// The branch `branch` was branched from. git doesn't record it, so: the
/// reflog's "Created from X" when X is a named ref that still exists, else the
/// branch whose fork point is fewest commits back on `branch`'s history
/// (skipping branches built on top of it and its own upstream; ties go to
/// `default`, then to local branches).
fn parent_branch(root: &Path, branch: &str, default: &str) -> String {
    let key = (root.to_path_buf(), branch.to_string());
    if let Some(p) = PARENTS.lock().ok().and_then(|p| p.as_ref().and_then(|m| m.get(&key).cloned())) {
        return p;
    }
    let found = created_from(root, branch).or_else(|| nearest_branch(root, branch, default)).unwrap_or_else(|| default.to_string());
    if let Ok(mut p) = PARENTS.lock() {
        p.get_or_insert_with(Default::default).insert(key, found.clone());
    }
    found
}

fn created_from(root: &Path, branch: &str) -> Option<String> {
    let log = git(root, &["reflog", "show", "--format=%gs", &format!("refs/heads/{branch}"), "--"])?;
    let from = log.lines().last()?.strip_prefix("branch: Created from ")?.trim();
    let from = from.strip_prefix("refs/heads/").or_else(|| from.strip_prefix("refs/remotes/")).unwrap_or(from);
    (from != "HEAD" && !from.is_empty() && from != branch && git(root, &["rev-parse", "--verify", "-q", from]).is_some())
        .then(|| from.to_string())
}

fn nearest_branch(root: &Path, branch: &str, default: &str) -> Option<String> {
    let head = git(root, &["rev-parse", "HEAD"])?.trim().to_string();
    let line: Vec<String> = git_any(root, &["rev-list", "--first-parent", "--max-count=20000", "HEAD"]).lines().map(str::to_string).collect();
    let upstream = git(root, &["rev-parse", "--abbrev-ref", &format!("{branch}@{{upstream}}")]).map(|s| s.trim().to_string());
    let own_remote = format!("origin/{branch}");
    let refs = git_any(root, &["for-each-ref", "--format=%(refname:short)%09%(objectname)%09%(refname)", "refs/heads", "refs/remotes"]);
    let mut best: Option<(usize, bool, bool, String)> = None;
    for r in refs.lines() {
        let mut f = r.split('\t');
        let (Some(name), Some(tip), Some(full)) = (f.next(), f.next(), f.next()) else { continue };
        if name == branch || Some(name) == upstream.as_deref() || name == own_remote || full.ends_with("/HEAD") {
            continue;
        }
        let Some(base) = git(root, &["merge-base", "HEAD", tip]).map(|s| s.trim().to_string()) else { continue };
        if base == head && tip != head {
            continue;
        }
        let distance = match line.iter().position(|c| *c == base) {
            Some(i) => i,
            None => git(root, &["rev-list", "--count", &format!("{base}..HEAD")]).and_then(|n| n.trim().parse().ok()).unwrap_or(usize::MAX),
        };
        let rank = (distance, name != default && name != default.strip_prefix("origin/").unwrap_or(default), full.starts_with("refs/remotes/"), name.to_string());
        if best.as_ref().is_none_or(|b| rank < *b) {
            best = Some(rank);
        }
    }
    best.map(|b| b.3)
}

/// Changes when the diff may have changed: HEAD, the default branch, the
/// status, and the size and time of every changed file.
fn signature(repo: &Repo) -> String {
    let refs: Vec<&str> = match &repo.mode {
        Mode::Branch { parent } => vec!["rev-parse", "HEAD", parent],
        Mode::Uncommitted { .. } => vec!["rev-parse", "HEAD"],
    };
    let head = git_any(&repo.root, &refs);
    let status = git_any(&repo.root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let mut sig = format!("{}\0{head}\0{status}", repo.branch);
    for entry in status.split('\0').filter(|e| e.len() > 3) {
        let path = repo.root.join(&entry[3..]);
        if let Ok(m) = std::fs::metadata(&path) {
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
            sig.push_str(&format!("\0{}:{}", m.len(), t.as_nanos()));
        }
    }
    sig
}

fn compute(repo: &Repo) -> Value {
    let (base, commits, against, why) = match &repo.mode {
        Mode::Branch { parent } => {
            let Some(base) = git(&repo.root, &["merge-base", "HEAD", parent]).map(|s| s.trim().to_string()) else {
                return json!({ "error": format!("{} has no common history with {parent}", repo.branch) });
            };
            let commits: Vec<String> = git_any(&repo.root, &["log", "--format=%h %s", &format!("{base}..HEAD")])
                .lines()
                .map(str::to_string)
                .collect();
            (base, commits, parent.clone(), None)
        }
        Mode::Uncommitted { why } => {
            let base = if git(&repo.root, &["rev-parse", "--verify", "-q", "HEAD"]).is_some() { "HEAD" } else { EMPTY_TREE };
            (base.to_string(), Vec::new(), "HEAD".to_string(), Some(why.clone()))
        }
    };
    let mut patch = git_any(&repo.root, &["diff", "--no-color", "--no-ext-diff", "-M", &base]);
    let untracked = git_any(&repo.root, &["ls-files", "--others", "--exclude-standard", "-z"]);
    let mut skipped = 0;
    for (i, path) in untracked.split('\0').filter(|p| !p.is_empty()).enumerate() {
        let size = std::fs::metadata(repo.root.join(path)).map(|m| m.len()).unwrap_or(0);
        if i >= MAX_UNTRACKED_FILES || size > MAX_UNTRACKED_FILE || patch.len() > MAX_PATCH {
            skipped += 1;
            continue;
        }
        patch.push_str(&git_any(&repo.root, &["diff", "--no-color", "--no-ext-diff", "--no-index", "--", "/dev/null", path]));
    }
    let truncated = patch.len() > MAX_PATCH;
    if truncated {
        let mut cut = MAX_PATCH;
        while !patch.is_char_boundary(cut) {
            cut -= 1;
        }
        patch.truncate(cut);
    }
    json!({
        "branch": repo.branch,
        "mode": if why.is_some() { "uncommitted" } else { "branch" },
        "base": against,
        "why": why,
        "commits": commits,
        "hl": crate::highlight::patch(&patch),
        "patch": patch,
        "truncated": truncated,
        "skipped": skipped,
    })
}

/// What a refresh found: the repositories to pick from, and the data to show
/// when the diff changed. `scanned` is the transcript's repositories, read
/// once for a tab that has none recorded yet.
struct Found {
    signature: Option<String>,
    data: Option<Value>,
    scanned: Option<Vec<String>>,
}

/// The repositories a tab works in: those Claude edited in, most recent
/// first, then the tab folder's own.
pub(crate) fn known_repos(cwd: &str, edited: &[String]) -> Vec<String> {
    let mut repos: Vec<String> = edited.to_vec();
    if let Some(root) = root_of(Path::new(cwd)) {
        repos.push(root);
    }
    let mut seen = Vec::new();
    repos.retain(|r| {
        let keep = Path::new(r).is_dir() && !seen.contains(r);
        seen.push(r.clone());
        keep
    });
    repos
}

pub(crate) fn git_status(root: &Path) -> String {
    git_any(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])
}

pub(crate) fn tracked_files(root: &Path) -> Option<String> {
    git(root, &["ls-files", "--cached", "--others", "--exclude-standard", "-z"])
}

struct Query {
    cwd: String,
    edited: Vec<String>,
    extra: Vec<String>,
    transcript: Option<String>,
    last: Option<String>,
    want: bool,
}

/// The changes of every repository among the tab's roots.
fn find(q: Query) -> Found {
    let scanned = q.transcript.as_deref().map(transcript_repos);
    let edited: Vec<String> = q.edited.iter().chain(scanned.iter().flatten()).cloned().collect();
    let repos: Vec<String> = crate::files::all_roots(&q.cwd, &edited, &q.extra)
        .into_iter()
        .filter(|r| root_of(Path::new(r)).as_deref() == Some(r.as_str()))
        .collect();
    if repos.is_empty() {
        let sig = "none".to_string();
        let data = (q.want && q.last.as_deref() != Some(sig.as_str()))
            .then(|| json!({ "error": "the session's folder isn't in a git repository, and Claude hasn't edited files in one yet" }));
        return Found { signature: Some(sig), data, scanned };
    }
    let repos: Vec<(String, Repo)> = repos.into_iter().map(|r| { let repo = repo(&r); (r, repo) }).collect();
    let sig = repos.iter().map(|(r, repo)| format!("{r}\0{}", signature(repo))).collect::<Vec<_>>().join("\0\0");
    let data = (q.want && q.last.as_deref() != Some(sig.as_str())).then(|| {
        let list: Vec<Value> = repos
            .iter()
            .map(|(r, repo)| {
                let mut d = compute(repo);
                d["repo"] = Path::new(r).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
                d["root"] = r.clone().into();
                d
            })
            .collect();
        json!({ "repos": list })
    });
    Found { signature: Some(sig), data, scanned }
}

impl App {
    fn diff_visible(&self, tab: &Tab) -> bool {
        self.panel_visible(tab, Panel::Files) && tab.files.page.borrow().is_some()
    }

    /// Re-reads the diff from scratch, the parent branch included.
    pub(crate) fn diff_reset(self: &Rc<Self>, tab: &Rc<Tab>, parents: bool) {
        if parents {
            forget_parents();
        }
        tab.diff.signature.replace(None);
        self.diff_refresh(tab);
    }

    /// When the files panel is open and a repository changed, sends the new
    /// diffs.
    pub(crate) fn diff_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        if tab.diff.running.replace(true) {
            tab.diff.again.set(true);
            return;
        }
        let record = tab.record.borrow().clone();
        let scan = !tab.diff.scanned.replace(true) && record.repos.is_empty();
        let query = Query {
            cwd: record.cwd,
            edited: record.repos,
            extra: tab.files.extra.borrow().clone(),
            transcript: record.transcript.filter(|_| scan),
            last: tab.diff.signature.borrow().clone(),
            want: self.diff_visible(tab),
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(move || find(query)).await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.diff.running.set(false);
            if let Ok(found) = found {
                if let Some(scanned) = found.scanned.filter(|s| !s.is_empty())
                    && tab.record.borrow().repos.is_empty()
                {
                    tab.record.borrow_mut().repos = scanned;
                    app.save_if_changed();
                }
                if let Some(data) = found.data {
                    tab.diff.signature.replace(found.signature);
                    crate::files::files_js(&tab, &format!("codey.diff({data})"));
                }
            }
            if tab.diff.again.replace(false) {
                app.diff_refresh(&tab);
            }
        });
    }

    /// A `PostToolUse` hook for an edit tool: the edited file's repository
    /// moves to the front of the tab's list. For Bash, see `diff_ran`.
    pub(crate) fn diff_edited(self: &Rc<Self>, tab: &Rc<Tab>, data: &Value) {
        if data["tool_name"] == "Bash" {
            return self.diff_ran(tab, data);
        }
        let Some(dir) = edited_path(&data["tool_input"]).and_then(|p| Path::new(p).parent()).map(Path::to_path_buf) else {
            return;
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let Ok(Some(root)) = gio::spawn_blocking(move || root_of(&dir)).await else { return };
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let moved = {
                let mut r = tab.record.borrow_mut();
                let changed = r.repos.first() != Some(&root);
                r.repos.retain(|x| *x != root);
                r.repos.insert(0, root);
                r.repos.truncate(MAX_REPOS);
                changed
            };
            if moved {
                app.save_if_changed();
                app.diff_refresh(&tab);
                app.files_refresh(&tab);
            }
        });
    }

    /// A `PreToolUse` hook for Bash: the state of the repositories the command
    /// names that the tab doesn't list yet, taken before `done` lets it run.
    pub(crate) fn diff_before(self: &Rc<Self>, tab: &Rc<Tab>, data: &Value, done: impl FnOnce() + 'static) {
        let id = data["tool_use_id"].as_str().unwrap_or_default().to_string();
        let command = data["tool_input"]["command"].as_str().unwrap_or_default().to_string();
        let cwd = data["cwd"].as_str().map(str::to_string).unwrap_or_else(|| tab.record.borrow().cwd.clone());
        let known = known_repos(&tab.record.borrow().cwd, &tab.record.borrow().repos);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let states = gio::spawn_blocking(move || command_states(&command, &cwd, &known)).await.unwrap_or_default();
            if let Some(tab) = weak_tab.upgrade()
                && !states.is_empty()
            {
                let mut before = tab.diff.before.borrow_mut();
                before.retain(|(i, _)| *i != id);
                before.push((id, states));
                let excess = before.len().saturating_sub(MAX_PENDING);
                before.drain(..excess);
            }
            done();
        });
    }

    /// After a Bash command: the repositories whose state it changed join the
    /// front of the tab's list.
    fn diff_ran(self: &Rc<Self>, tab: &Rc<Tab>, data: &Value) {
        let id = data["tool_use_id"].as_str().unwrap_or_default();
        let states = {
            let mut before = tab.diff.before.borrow_mut();
            let Some(at) = before.iter().position(|(i, _)| i == id) else { return };
            before.remove(at).1
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let changed = gio::spawn_blocking(move || {
                states.into_iter().filter(|(root, was)| state(root) != *was).map(|(root, _)| root).collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            if changed.is_empty() {
                return;
            }
            {
                let mut r = tab.record.borrow_mut();
                for root in changed.into_iter().rev() {
                    r.repos.retain(|x| *x != root);
                    r.repos.insert(0, root);
                }
                r.repos.truncate(MAX_REPOS);
            }
            app.save_if_changed();
            app.diff_refresh(&tab);
            app.files_refresh(&tab);
        });
    }

    /// Polls for changes while the panel is open; Claude's edits don't touch
    /// anything a file monitor could watch cheaply across a whole repository.
    pub(crate) fn diff_shown(self: &Rc<Self>, tab: &Rc<Tab>, shown: bool) {
        if let Some(id) = tab.diff.poll.borrow_mut().take() {
            id.remove();
        }
        if !shown {
            return;
        }
        self.diff_refresh(tab);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        let id = glib::timeout_add_local(POLL, move || {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else {
                return glib::ControlFlow::Break;
            };
            app.diff_refresh(&tab);
            glib::ControlFlow::Continue
        });
        tab.diff.poll.replace(Some(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs(command: &str, cwd: &str) -> Vec<String> {
        command_dirs(command, cwd).into_iter().map(|p| p.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn cd_targets_and_cwd() {
        let home = std::env::var("HOME").unwrap();
        assert_eq!(dirs("cd ~/repos/helpcenter && sed -i 's/a/b/' src/x.cs", "/w"), ["/w".to_string(), format!("{home}/repos/helpcenter")]);
        assert_eq!(dirs("cd sub; cd ../other", "/w"), ["/w", "/w/sub", "/w/sub/../other"]);
    }

    #[test]
    fn git_dash_c_and_absolute_paths() {
        assert_eq!(dirs("git -C /srv/repo status", "/w"), ["/w", "/srv/repo"]);
        assert_eq!(dirs("cat /etc/hostname", ""), ["/etc"]);
        assert_eq!(dirs("make -C build", "/w"), ["/w"]);
    }

    #[test]
    fn skips_variables_and_globs() {
        assert_eq!(dirs("cd $HOME/x && ls /tmp/*.log", "/w"), ["/w"]);
    }
}
