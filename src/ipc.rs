use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let name = match std::env::var("CODEY_APP_ID") {
        Ok(id) => format!("codey-{}.sock", id.replace(['/', ' '], "_")),
        Err(_) => "codey.sock".into(),
    };
    PathBuf::from(dir).join(name)
}

pub fn client_socket() -> PathBuf {
    std::env::var("CODEY_SOCKET")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(socket_path)
}

pub fn tab() -> Result<String, String> {
    std::env::var("CODEY_TAB")
        .map_err(|_| "CODEY_TAB is not set: run this inside a codey tab".to_string())
}

pub fn connect() -> Result<UnixStream, String> {
    UnixStream::connect(client_socket()).map_err(|e| format!("codey is not reachable: {e}"))
}

pub fn request(req: Value) -> Result<Value, String> {
    request_on(connect()?, req)
}

pub fn request_tab(uid: &str, mut req: Value) -> Result<Value, String> {
    req["tab"] = Value::String(uid.to_string());
    request_tabless(req)
}

pub fn request_on(mut stream: UnixStream, mut req: Value) -> Result<Value, String> {
    req["tab"] = Value::String(tab()?);
    let mut line = req.to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_str(&reply).map_err(|_| {
        "no answer: the question was cancelled or codey closed the connection".to_string()
    })?;
    if reply["ok"].as_bool() == Some(true) {
        Ok(reply)
    } else {
        Err(reply["error"]
            .as_str()
            .unwrap_or("unknown error")
            .to_string())
    }
}

fn absolute(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

pub fn show_request(cmd: &str, path: &str, title: Option<&str>, present: Option<&str>, caption: Option<&str>) -> Value {
    json!({ "cmd": cmd, "path": absolute(path), "title": title, "present": present, "caption": caption })
}

pub fn ask_request(question: &str, options: &[(String, Option<String>)], about: &[u64]) -> Value {
    let options: Vec<Value> = options
        .iter()
        .map(|(label, image)| json!({ "label": label, "path": image.as_deref().map(absolute) }))
        .collect();
    json!({ "cmd": "ask", "question": question, "options": options, "about": about })
}

const DEBUG_USAGE: &str = "usage: codey debug js [--panel files] <expression> | codey debug errors | codey debug screen [--html] | codey debug feed <text> | codey debug type <text> | codey debug cursor move|click|hide [<target json>] [ms] | codey debug record <file.mp4> [fps] | codey debug record stop | codey debug shot <png> | codey debug action <name> [string target] | codey debug text <text>   (into the focused field) | codey debug ref <reference>   (opens its card) | codey debug update <version>   (pretends that release exists, to see the update UI)";

/// `file:12` → (`file`, Some(12)), when the file doesn't itself end that way.
pub fn open_request(path: &str, line: Option<u64>, end: Option<u64>, note: Option<&str>) -> Value {
    json!({ "cmd": "open", "path": path, "line": line, "end": end, "note": note })
}

fn usage() -> String {
    "usage:\n  codey restart [note]   (waits until other tabs are idle; `codey restart cancel` drops it)\n  codey show <file> [--title T] [--present toast|popup|quiet] [--caption C]\n  codey watch <file> [--title T] [--present toast|popup|quiet] [--caption C]\n  codey open <file>[:line[-end]] [--note N]   (shows the file in the files panel)\n  codey ask <question> <option> <option> ...   (option: \"label\" or \"label::/path/to/image.png\")\n  codey sort <spec.json>   (items to sort on the stage; prints the result; see the README)\n  codey secret ls|has|run|request|check …   (`codey secret --help`)\n  codey debug …   (`codey debug --help`)\n  codey demo <scene.json>   (plays a scripted session in a new tab; see the README)".into()
}

fn nearest_claude() -> Option<i32> {
    let mut pid = std::os::unix::process::parent_id() as i32;
    for _ in 0..16 {
        if std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "claude")
        {
            return Some(pid);
        }
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rest = &stat[stat.rfind(')')? + 2..];
        pid = rest.split_whitespace().nth(1)?.parse().ok()?;
        if pid <= 1 {
            return None;
        }
    }
    None
}

pub fn hook(event: &str) {
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let data: Value = serde_json::from_str(&input).unwrap_or(Value::Null);
    let Ok(stream) = connect() else { return };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
    let _ = request_on(
        stream,
        json!({ "cmd": "hook", "event": event, "data": data, "claude_pid": nearest_claude() }),
    );
}

pub fn request_tabless(req: Value) -> Result<Value, String> {
    let mut stream = connect()?;
    let mut line = req.to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .map_err(|e| e.to_string())?;
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&reply).map_err(|e| e.to_string())
}

pub fn cli(args: &[String]) -> Result<String, String> {
    let cmd = args.first().map(String::as_str).unwrap_or_default();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        return Ok(match cmd {
            "debug" => DEBUG_USAGE.into(),
            "secret" => crate::secret_cli::USAGE.into(),
            _ => usage(),
        });
    }
    match cmd {
        "show" | "watch" => {
            let mut path = None;
            let mut title = None;
            let mut present = None;
            let mut caption = None;
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                if a == "--title" {
                    title = it.next().cloned();
                } else if a == "--present" {
                    present = it.next().cloned();
                } else if a == "--caption" {
                    caption = it.next().cloned();
                } else if path.is_none() {
                    path = Some(a.clone());
                } else {
                    return Err(usage());
                }
            }
            let path = path.ok_or_else(usage)?;
            let reply = request(show_request(cmd, &path, title.as_deref(), present.as_deref(), caption.as_deref()))?;
            Ok(format!("shown as #{}", reply["n"]))
        }
        "open" => {
            let arg = args.get(1).ok_or_else(usage)?;
            let note = match args.get(2).map(String::as_str) {
                Some("--note") => Some(args.get(3).ok_or_else(usage)?.as_str()),
                Some(_) => return Err(usage()),
                None => None,
            };
            let (path, line, end) = crate::codelink::split_range(arg);
            let path = std::path::absolute(path).map_err(|e| e.to_string())?;
            request(open_request(&path.to_string_lossy(), line, end, note))?;
            Ok(format!("opened {} in the files panel", path.display()))
        }
        "ask" => {
            let question = args.get(1).ok_or_else(usage)?;
            let options: Vec<(String, Option<String>)> = args[2..]
                .iter()
                .map(|o| match o.split_once("::") {
                    Some((l, p)) => (l.to_string(), Some(p.to_string())),
                    None => (o.clone(), None),
                })
                .collect();
            if options.len() < 2 {
                return Err(usage());
            }
            let reply = request(ask_request(question, &options, &[]))?;
            Ok(reply["label"].as_str().unwrap_or_default().to_string())
        }
        "sort" => {
            let file = args.get(1).ok_or_else(usage)?;
            let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
            let spec: Value = serde_json::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            let reply = request(json!({ "cmd": "sort", "spec": spec }))?;
            Ok(reply["result"]["summary"].as_str().unwrap_or_default().to_string())
        }
        "secret" => crate::secret_cli::cli(&args[1..]),
        "restart" => {
            let note = args.get(1).cloned().unwrap_or_default();
            let reply = request(json!({ "cmd": "restart", "note": note }))?;
            if note == "cancel" {
                return Ok(if reply["cancelled"].as_bool() == Some(true) {
                    "restart cancelled".into()
                } else {
                    "no restart was waiting".into()
                });
            }
            let busy: Vec<&str> = reply["busy"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            Ok(if busy.is_empty() {
                "codey is restarting; this tab's session resumes with the note as its first prompt"
                    .into()
            } else {
                format!(
                    "restart waits until these tabs are idle: {}. It happens by itself then; `codey restart cancel` drops it.",
                    busy.join(", ")
                )
            })
        }
        "close" => {
            let req = match args.get(1).map(String::as_str) {
                Some("--fresh") => json!({ "cmd": "close", "fresh": true }),
                Some("--title") => {
                    json!({ "cmd": "close", "title": args.get(2).ok_or("usage: codey close --fresh | --title <name>")? })
                }
                _ => return Err("usage: codey close --fresh | --title <name>".into()),
            };
            let reply = request(req)?;
            Ok(format!("closed {} tab(s)", reply["closed"]))
        }
        "debug" => {
            let what = args.get(1).map(String::as_str).unwrap_or_default();
            let req = match what {
                "js" => match args.get(2).map(String::as_str) {
                    Some("--panel") => json!({ "cmd": "debug-js", "panel": args.get(3).ok_or_else(usage)?, "expr": args.get(4).ok_or_else(usage)? }),
                    _ => json!({ "cmd": "debug-js", "expr": args.get(2).ok_or_else(usage)? }),
                },
                "errors" => json!({ "cmd": "debug-errors" }),
                "update" => json!({ "cmd": "debug-update", "version": args.get(2).ok_or_else(usage)? }),
                "screen" => json!({ "cmd": "debug-screen", "html": args.get(2).is_some_and(|a| a == "--html") }),
                "feed" => json!({ "cmd": "debug-feed", "text": args[2..].join(" ") }),
                "type" => json!({ "cmd": "debug-type", "text": args[2..].join(" ") }),
                "record" => match args.get(2).map(String::as_str) {
                    Some("stop") => json!({ "cmd": "record-stop" }),
                    Some(file) => {
                        let path = std::path::absolute(file).map_err(|e| e.to_string())?;
                        json!({ "cmd": "record", "path": path.to_string_lossy(), "fps": args.get(3).and_then(|f| f.parse::<u64>().ok()).unwrap_or(30) })
                    }
                    None => return Err(usage()),
                },
                "cursor" => {
                    let target: Value = match args.get(3) {
                        Some(t) => serde_json::from_str(t).map_err(|e| format!("target: {e}"))?,
                        None => Value::Null,
                    };
                    let mut req = json!({ "cmd": "cursor", "op": args.get(2).ok_or_else(usage)?, "target": target });
                    if let Some(ms) = args.get(4).and_then(|m| m.parse::<u64>().ok()) {
                        req["ms"] = ms.into();
                    }
                    req
                }
                "shot" => {
                    let file = std::path::absolute(args.get(2).ok_or_else(usage)?).map_err(|e| e.to_string())?;
                    json!({ "cmd": "debug-shot", "path": file.to_string_lossy() })
                }
                "text" => json!({ "cmd": "debug-text", "text": args.get(2).ok_or_else(usage)? }),
                "ref" => json!({ "cmd": "debug-ref", "text": args.get(2).ok_or_else(usage)? }),
                "action" => {
                    json!({ "cmd": "debug-action", "name": args.get(2).ok_or_else(usage)?, "target": args.get(3) })
                }
                _ => return Err(DEBUG_USAGE.into()),
            };
            let reply = request(req)?;
            Ok(reply["result"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| reply["result"].to_string()))
        }
        _ => Err(usage()),
    }
}
