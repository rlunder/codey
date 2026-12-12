//! What Claude Code reads for a tab besides the code: the memory folder of
//! its project, the CLAUDE.md files and settings of the project, and the
//! user's own. The files panel lists them under a Claude folder.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const INDEX: &str = "MEMORY.md";
const INDEX_LINES: usize = 200;
const INDEX_CHARS: usize = 25_000;

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

/// Claude Code's folder name for a project: the path with everything but
/// letters and digits turned into dashes.
pub(crate) fn project_key(path: &str) -> String {
    path.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The memory folder Claude Code uses for a session started in `cwd`: one
/// per repository (its main checkout, shared by worktrees), else per folder.
pub(crate) fn memory_dir(cwd: &str) -> PathBuf {
    let project = crate::diff::main_root_of(Path::new(cwd)).unwrap_or_else(|| cwd.to_string());
    home().join(".claude/projects").join(project_key(&project)).join("memory")
}

/// The first line of MEMORY.md that Claude Code leaves out when it loads
/// the index, if any.
fn index_cut(text: &str) -> Option<usize> {
    let mut chars = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        chars += line.chars().count();
        if i >= INDEX_LINES || chars > INDEX_CHARS {
            return Some(i + 1);
        }
    }
    None
}

fn status(path: &Path, since: Option<SystemTime>) -> &'static str {
    let (Some(since), Ok(meta)) = (since, std::fs::metadata(path)) else { return "" };
    if meta.created().is_ok_and(|t| t > since) {
        "A"
    } else if meta.modified().is_ok_and(|t| t > since) {
        "M"
    } else {
        ""
    }
}

fn description(path: &Path) -> String {
    if path.extension().is_none_or(|e| e != "md") {
        return String::new();
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let meta = crate::command::frontmatter(&text);
    meta.get("description").or_else(|| meta.get("name")).cloned().unwrap_or_default()
}

fn tilde(path: &Path) -> String {
    match path.strip_prefix(home()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn item(base: &Path, path: &Path, since: Option<SystemTime>) -> Value {
    let (root, rel, label) = match path.strip_prefix(base) {
        Ok(rel) => (base.to_path_buf(), rel.to_string_lossy().into_owned(), rel.to_string_lossy().into_owned()),
        Err(_) => {
            let parent = path.parent().unwrap_or(Path::new("/")).to_path_buf();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            (parent, name, tilde(path))
        }
    };
    json!({ "root": root, "path": rel, "label": label, "desc": description(path), "st": status(path, since) })
}

fn markdown_under(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            markdown_under(&p, out);
        } else if p.extension().is_some_and(|e| e == "md") {
            out.push(p);
        }
    }
}

/// The settings, rules, agents, commands and skills in a `.claude` folder.
fn claude_folder(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = ["settings.json", "settings.local.json"].iter().map(|f| dir.join(f)).filter(|p| p.is_file()).collect();
    for sub in ["rules", "agents", "commands"] {
        markdown_under(&dir.join(sub), &mut out);
    }
    if let Ok(skills) = std::fs::read_dir(dir.join("skills")) {
        let mut skills: Vec<PathBuf> = skills.flatten().map(|e| e.path().join("SKILL.md")).filter(|p| p.is_file()).collect();
        skills.sort();
        out.extend(skills);
    }
    out
}

fn memory_group(cwd: &str, since: Option<SystemTime>) -> Value {
    let dir = memory_dir(cwd);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md") && p.file_name().is_some_and(|n| n != INDEX))
        .collect();
    files.sort();
    let mut items = Vec::new();
    let mut warn = None;
    let index = dir.join(INDEX);
    if let Ok(text) = std::fs::read_to_string(&index) {
        let mut it = item(&dir, &index, None);
        it["desc"] = "the index Claude reads at the start".into();
        it["st"] = status(&index, since).into();
        if let Some(cut) = index_cut(&text) {
            let total = text.lines().count();
            let unread = total + 1 - cut;
            let why = format!("Claude reads only the first {INDEX_LINES} lines or {} characters of {INDEX}, so it never sees the last {unread} line{}", INDEX_CHARS, if unread == 1 { "" } else { "s" });
            it["cut"] = json!({ "line": cut, "end": total, "note": why });
            warn = Some(format!("{INDEX} is {total} lines; Claude never reads the last {unread}"));
        }
        items.push(it);
    }
    items.extend(files.iter().map(|p| item(&dir, p, since)));
    json!({ "name": "Memory", "dir": tilde(&dir), "items": items, "warn": warn, "empty": "No memories for this folder yet" })
}

fn project_group(cwd: &str, since: Option<SystemTime>) -> Value {
    let home = home();
    let base = PathBuf::from(crate::diff::root_of(Path::new(cwd)).unwrap_or_else(|| cwd.to_string()));
    let mut files = Vec::new();
    let mut dirs: Vec<&Path> = Path::new(cwd).ancestors().collect();
    dirs.reverse();
    for d in dirs {
        for name in ["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"] {
            let p = d.join(name);
            if p.is_file() && !(d == home && name == ".claude/CLAUDE.md") {
                files.push(p);
            }
        }
    }
    if base != home {
        files.extend(claude_folder(&base.join(".claude")));
        let mcp = base.join(".mcp.json");
        if mcp.is_file() {
            files.push(mcp);
        }
    }
    let items: Vec<Value> = files.iter().map(|p| item(&base, p, since)).collect();
    json!({ "name": "This project", "dir": tilde(&base), "items": items, "empty": "No CLAUDE.md or .claude folder here" })
}

fn user_group(since: Option<SystemTime>) -> Value {
    let dir = home().join(".claude");
    let mut files: Vec<PathBuf> = vec![dir.join("CLAUDE.md")].into_iter().filter(|p| p.is_file()).collect();
    files.extend(claude_folder(&dir));
    let items: Vec<Value> = files.iter().map(|p| item(&dir, p, since)).collect();
    json!({ "name": "All projects", "dir": tilde(&dir), "items": items, "empty": "Nothing in ~/.claude yet" })
}

/// The Claude folder of the files panel, with files changed since `since`
/// (the session's start) marked.
pub(crate) fn listing(cwd: &str, since: Option<SystemTime>) -> Value {
    json!({ "groups": [memory_group(cwd, since), project_group(cwd, since), user_group(since)] })
}

/// Every file the listing shows, with the folder and path the panel opens
/// it by, for the panel's read-only file access.
pub(crate) fn paths(listing: &Value) -> Vec<(PathBuf, String, String)> {
    listing["groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["items"].as_array().into_iter().flatten())
        .filter_map(|i| {
            let (root, rel) = (i["root"].as_str()?, i["path"].as_str()?);
            Some((Path::new(root).join(rel).canonicalize().ok()?, root.to_string(), rel.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_keys_match_claude_code() {
        assert_eq!(project_key("/home/a/repos-private/codey"), "-home-a-repos-private-codey");
        assert_eq!(project_key("/home/a/.claude/x"), "-home-a--claude-x");
    }

    #[test]
    fn start_folder_from_the_transcript_where_claude_filed_it() {
        let start = std::env::temp_dir().join(format!("codey-start-{}", std::process::id()));
        let moved = start.join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let start_s = start.to_string_lossy().into_owned();
        let filed = std::env::temp_dir().join(format!("codey-projects-{}", std::process::id())).join(project_key(&start_s));
        std::fs::create_dir_all(&filed).unwrap();
        let t = filed.join("s.jsonl");
        let line = |c: &Path| format!("{}\n", json!({ "cwd": c }));
        std::fs::write(&t, format!("{{}}\n{}{}", line(&start), line(&moved))).unwrap();
        assert_eq!(crate::claude::start_folder(t.to_str().unwrap()), Some(start_s));
        std::fs::write(&t, line(&moved)).unwrap();
        assert_eq!(crate::claude::start_folder(t.to_str().unwrap()), None);
        std::fs::remove_dir_all(&start).unwrap();
        std::fs::remove_dir_all(filed.parent().unwrap()).unwrap();
    }

    #[test]
    fn index_cut_at_lines_or_bytes() {
        assert_eq!(index_cut(&"x\n".repeat(200)), None);
        assert_eq!(index_cut(&"x\n".repeat(231)), Some(201));
        let long = format!("{}\n", "—".repeat(999));
        assert_eq!(index_cut(&long.repeat(30)), Some(26));
    }
}
