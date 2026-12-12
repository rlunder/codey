use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SessionFile {
    pid: i32,
    session_id: String,
    cwd: String,
    proc_start: Option<String>,
    kind: Option<String>,
    name: Option<String>,
    status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveSession {
    pub pid: i32,
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    pub status: Option<String>,
    pub args: Vec<String>,
}

impl LiveSession {
    pub fn busy(&self) -> bool {
        matches!(self.status.as_deref(), Some("busy") | Some("shell"))
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn stat_fields(pid: i32) -> Option<Vec<String>> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rfind(')')?;
    let mut fields = vec![stat[..after + 1].to_string()];
    fields.extend(stat[after + 2..].split_whitespace().map(str::to_string));
    Some(fields)
}

fn parent_of(pid: i32) -> Option<i32> {
    stat_fields(pid)?.get(2)?.parse().ok()
}

fn start_time(pid: i32) -> Option<String> {
    stat_fields(pid)?.get(20).cloned()
}

fn ancestors(pid: i32) -> Vec<i32> {
    let mut out = vec![pid];
    let mut cur = pid;
    while let Some(p) = parent_of(cur).filter(|p| *p > 1 && out.len() < 64) {
        out.push(p);
        cur = p;
    }
    out
}

fn comm(pid: i32) -> String {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn running_elsewhere(
    sessions: &HashMap<i32, LiveSession>,
    session_id: &str,
) -> Option<Vec<i32>> {
    sessions
        .values()
        .filter(|s| s.session_id == session_id)
        .map(|s| ancestors(s.pid))
        .find(|chain| !chain.iter().any(|p| comm(*p) == "codey"))
}

fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5
        && parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
        && s.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
}

pub fn resume_args(pid: i32) -> Vec<String> {
    let Ok(raw) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return Vec::new();
    };
    let argv: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let mut out = Vec::new();
    let mut skip = false;
    for a in argv.into_iter().skip(1) {
        if skip {
            skip = false;
            continue;
        }
        match a.as_str() {
            "-r" | "-resume" | "--resume" | "--session-id" | "-n" | "--name" | "--mcp-config"
            | "--settings" => skip = true,
            "-c" | "--continue" | "--fork-session" | "-p" | "--print" => {}
            s if s.starts_with("--resume=")
                || s.starts_with("--session-id=")
                || s.starts_with("--name=")
                || s.starts_with("--mcp-config=")
                || s.starts_with("--settings=") => {}
            s if is_uuid(s) => {}
            _ => out.push(a),
        }
    }
    out
}

pub fn live_sessions() -> HashMap<i32, LiveSession> {
    let mut out = HashMap::new();
    let Ok(dir) = fs::read_dir(home().join(".claude/sessions")) else {
        return out;
    };
    for entry in dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(s) = serde_json::from_str::<SessionFile>(&text) else {
            continue;
        };
        if s.kind.as_deref() != Some("interactive") {
            continue;
        }
        let comm = fs::read_to_string(format!("/proc/{}/comm", s.pid)).unwrap_or_default();
        if comm.trim() != "claude" || start_time(s.pid) != s.proc_start {
            continue;
        }
        out.insert(
            s.pid,
            LiveSession {
                pid: s.pid,
                args: resume_args(s.pid),
                session_id: s.session_id,
                cwd: s.cwd,
                name: s.name,
                status: s.status,
            },
        );
    }
    out
}

pub fn has_transcript(session_id: &str) -> bool {
    let Ok(dir) = fs::read_dir(home().join(".claude/projects")) else {
        return false;
    };
    dir.flatten()
        .any(|d| d.path().join(format!("{session_id}.jsonl")).is_file())
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Transcript {
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub modified: u64,
}

fn transcript_path(session_id: &str) -> Option<PathBuf> {
    fs::read_dir(home().join(".claude/projects"))
        .ok()?
        .flatten()
        .map(|d| d.path().join(format!("{session_id}.jsonl")))
        .find(|p| p.is_file())
}

fn head(path: &std::path::Path, bytes: u64) -> String {
    use std::io::Read;
    let Ok(f) = fs::File::open(path) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let _ = f.take(bytes).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// The folder the session started in: its transcript's first `cwd`, when
/// that is the folder Claude Code filed the transcript under (a continued
/// session's transcript can begin elsewhere) and still exists.
pub fn start_folder(transcript: &str) -> Option<String> {
    let path = std::path::Path::new(transcript);
    let filed = path.parent()?.file_name()?.to_str()?;
    first_cwd(path).filter(|c| crate::context::project_key(c) == filed && std::path::Path::new(c).is_dir())
}

fn first_cwd(path: &std::path::Path) -> Option<String> {
    head(path, 256 * 1024).lines().find_map(|line| {
        serde_json::from_str::<serde_json::Value>(line)
            .ok()?
            .get("cwd")?
            .as_str()
            .map(str::to_string)
    })
}

fn tail(path: &std::path::Path, bytes: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else {
        return String::new();
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(len.saturating_sub(bytes)));
    let mut buf = Vec::new();
    let _ = f.read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn read_transcript(path: &std::path::Path) -> Option<Transcript> {
    let session_id = path.file_stem()?.to_str()?.to_string();
    let modified = path
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let text = tail(path, 512 * 1024);
    let (mut custom, mut ai) = (None, None);
    for line in text.lines().rev() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let field = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        match v.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") if custom.is_none() => custom = field("customTitle"),
            Some("ai-title") if ai.is_none() => ai = field("aiTitle"),
            _ => {}
        }
        if custom.is_some() {
            break;
        }
    }
    Some(Transcript {
        session_id,
        title: custom.or(ai),
        cwd: first_cwd(path),
        modified,
    })
}

pub fn transcript(session_id: &str) -> Option<Transcript> {
    read_transcript(&transcript_path(session_id)?)
}

pub fn recent_transcripts(limit: usize) -> Vec<Transcript> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> =
        fs::read_dir(home().join(".claude/projects"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|d| fs::read_dir(d.path()).ok())
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
            .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
            .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files
        .into_iter()
        .take(limit)
        .filter_map(|(_, p)| read_transcript(&p))
        .collect()
}

pub fn head_of(path: &std::path::Path, bytes: u64) -> String {
    head(path, bytes)
}

pub fn tail_of(path: &std::path::Path, bytes: u64) -> String {
    tail(path, bytes)
}

/// True when `older`'s transcript ends by handing over to `newer` (Claude
/// writes a `continued-in` record and keeps the old id in its sessions file).
pub fn continued_in(older: &str, newer: &str) -> bool {
    older != newer && latest_continuation(older) == newer
}

/// Follows `continued-in` hand-overs from `id` to the session that carries on.
pub fn latest_continuation(id: &str) -> String {
    let mut id = id.to_string();
    for _ in 0..16 {
        let Some(next) = transcript_path(&id)
            .map(|p| tail_of(&p, 64 * 1024))
            .and_then(|t| {
                t.lines().rev().find_map(|l| {
                    let v: serde_json::Value = serde_json::from_str(l).ok()?;
                    (v["type"] == "continued-in")
                        .then(|| v["continuedInSessionId"].as_str().map(str::to_string))
                        .flatten()
                })
            })
            .filter(|n| has_transcript(n))
        else {
            break;
        };
        id = next;
    }
    id
}
