use crate::ipc;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

type InFlight = Arc<Mutex<HashMap<String, UnixStream>>>;

fn user_name() -> String {
    let real = gtk::glib::real_name().to_string_lossy().into_owned();
    real.split_whitespace()
        .next()
        .filter(|n| !n.is_empty() && *n != "Unknown")
        .map(str::to_string)
        .unwrap_or_else(|| "the user".into())
}

/// Lines the plug-ins add to the instructions, from the running codey; it
/// answers once its plug-ins are loaded, so this waits a few seconds at most.
fn plugin_lines() -> Vec<String> {
    use std::io::{BufRead, BufReader, Write};
    let Ok(mut stream) = crate::ipc::connect() else { return Vec::new() };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(8)));
    if stream.write_all(b"{\"cmd\":\"mcp-instructions\"}\n").is_err() {
        return Vec::new();
    }
    let mut reply = String::new();
    let _ = BufReader::new(stream).read_line(&mut reply);
    serde_json::from_str::<Value>(&reply)
        .ok()
        .and_then(|v| v["lines"].as_array().map(|a| a.iter().filter_map(|l| l.as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

fn instructions(plugin_lines: &[String]) -> String {
    let name = user_name();
    let mut text = format!(
        "You are running inside codey, a terminal made for Claude Code sessions. {name} sees a pane called the stage next to this terminal, and it is the main way to show {name} your work.\n\
        - Put every visual result on the stage as soon as you make it (renders, screenshots, plots, generated images or video, HTML previews, diagrams, reports) with `show`, or `watch` for a file a loop keeps overwriting. Show intermediate results as you go, each with a short `caption` saying what changed, so {name} can follow along; see the tool for how each `present` mode appears.\n\
        - Don't describe an image or page in words when {name} can look at it on the stage. Show it, then say briefly what changed or what to look at.\n\
        - When a choice is {name}'s to make (a look, a variant, a direction), use `ask` with the options, ideally one image each, and wait for the pick instead of choosing yourself. Pass the entries it decides in `about` so they are marked decided.\n\
        - When an answer is many items that each need {name}'s decision (cleaning up issues, triaging review comments or warnings, ordering a backlog), use `sort` instead of listing them: pre-sort every item with a short reason, wait for the result, then carry it out. A sort {name} saved and finishes later arrives as a `[codey]` note.\n\
        - Notes from {name} about stage entries arrive in your prompt as `[codey] {name} on #N \"title\" (region …): text`, with the file path. Treat them as {name}'s feedback on that entry; the region is in the image's pixels.\n\
        - Pages you make for the stage (mockups, reports, comparison sheets) must work in both light and dark: define colours with `prefers-color-scheme` and set an explicit background in both, never a fixed white page.\n\
        - To put a stage entry inline in your reply, write `⟦codey:#N⟧` on a line of its own in your message text (not in a tool call), N being the number `show` returned (`present: quiet` is fine for entries only meant inline). codey draws the entry under that line, as it was when shown; clicking it opens the stage.\n\
        - When you talk about code in a reply, link it with `⟦codey:path:LINE-END \"comment\"⟧` in your message text (path relative to the session's folder or absolute; line, end and comment optional; the comment one short sentence). On a line of its own it shows the lines as a snippet with the comment beside them; inside a sentence it is a short link, so leave the comment out there. Clicking either opens the files panel on those lines. Use it instead of bare `file:line` text. `open_file` opens the files panel on code yourself, without waiting for a click.\n\
        - Secrets (tokens, passwords, API keys) live in codey's Secrets panel and you never see their values. Never ask {name} to paste one in chat or write one to a file. `codey secret ls` lists what is stored, with expiry for JWTs; use them with `codey secret run NAME[:ENV]... -- command args` (`{{{{NAME}}}}` in args is replaced; the value is masked as *** in the output). Secrets filled by a sign-in refresh themselves in `codey secret run`. When one is missing or expired, or refreshing fails, call `request_secret` with a reason and, if you know it, the URL where {name} gets a new value; to verify one, `check_secret`."
    );
    for line in plugin_lines {
        text.push_str("\n- ");
        text.push_str(line);
    }
    text
}

fn tools() -> Value {
    json!([
        {
            "name": "show",
            "description": "Show a file on the user's codey stage (a pane next to this terminal): image, video, HTML, PDF, Markdown or text. Call it every time you render or produce something visual, so the user can follow along instead of waiting. Each call adds an entry to the pane's history (the file is snapshotted, so overwriting it later is fine). The user can mark regions and send you notes about an entry; those arrive in your prompt starting with \"[codey]\".",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of the file to show" },
                    "title": { "type": "string", "description": "Short label for the history strip, e.g. \"pass 3: AO 0.5\"" },
                    "present": { "type": "string", "enum": ["toast", "popup", "quiet"], "description": "How to present it when the user's docked stage is closed: toast (default) = a small card in the top-right that fades after a few seconds, for intermediate results while you work; popup = open the stage as a panel over the terminal for ~20 s, when you want the user to look; quiet = history only. Ignored when the stage is docked open." },
                    "caption": { "type": "string", "description": "One short line for the toast, e.g. what changed in this iteration" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "watch",
            "description": "Show a file on the codey stage and reload it whenever it changes on disk. Use for render loops that keep overwriting the same output file. Not snapshotted: the entry always shows the file's current contents.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of the file to watch" },
                    "title": { "type": "string", "description": "Short label for the history strip" },
                    "present": { "type": "string", "enum": ["toast", "popup", "quiet"], "description": "As for show" },
                    "caption": { "type": "string", "description": "One short line for the toast" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "open_file",
            "description": "Open a file in the user's codey files panel (an explorer with a syntax-highlighted preview, next to this terminal), scrolled to and marking a line. Use it to point the user at code: where a change or bug is, the function you're talking about, a config to look at. A folder opens expanded in the tree.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path of the file or folder" },
                    "line": { "type": "integer", "description": "Optional 1-based line to scroll to and mark" },
                    "end_line": { "type": "integer", "description": "Optional last line of the range to mark (with line)" },
                    "comment": { "type": "string", "description": "Optional short note shown as a speech bubble under the marked lines" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "request_secret",
            "description": "Ask the user to enter or replace a secret (token, password, API key) in codey's Secrets panel and wait. You never see the value: use it afterwards with `codey secret run NAME -- command`. Returns stored or cancelled.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "An environment-variable name, e.g. GITHUB_TOKEN" },
                    "reason": { "type": "string", "description": "One sentence: what you need it for" },
                    "description": { "type": "string", "description": "What the secret is, kept with it" },
                    "url": { "type": "string", "description": "Where the user gets a new value (http or https), kept with it" }
                },
                "required": ["name", "reason"]
            }
        },
        {
            "name": "check_secret",
            "description": "Ask the user to type the value they expect for a stored secret, to find out whether the stored one is right. Returns match, mismatch, missing or cancelled; never the value.",
            "inputSchema": {
                "type": "object",
                "properties": { "name": { "type": "string" } },
                "required": ["name"]
            }
        },
        {
            "name": "ask",
            "description": "Ask the user to choose between options on the codey stage and wait for the answer. Use it when there is a real choice that is the user's to make (a look, a variant, a direction), ideally with an image per option. Blocks until the user clicks; returns the chosen label.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "question": { "type": "string" },
                    "about": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "Stage entry numbers (#N) this question decides; they are stamped decided with the answer. Default: the entry on the stage when you ask, or none when the options have images (those are shown large while the question is open)."
                    },
                    "options": {
                        "type": "array",
                        "minItems": 2,
                        "items": {
                            "type": "object",
                            "properties": {
                                "label": { "type": "string" },
                                "image": { "type": "string", "description": "Optional absolute path of an image for this option" }
                            },
                            "required": ["label"]
                        }
                    }
                },
                "required": ["question", "options"]
            }
        },
        {
            "name": "sort",
            "description": "Let the user sort many items on the codey stage and wait for the result. Use it when an answer has many items that each need a decision (cleaning up issues, triaging review comments or warnings, ordering a backlog): pre-sort every item into the bag you suggest, with a short `why`, so the user only moves the ones you got wrong. Layouts: `bags` (columns the user drags items between, can add bags), `rank` (one ordered list; `limit` draws a line such as sprint capacity), `table` (one choice per row among the bags as columns; best for many items with few choices). Returns where each item ended up, what the user changed and their notes; `done: false` means they saved it unfinished (re-send with your placement updated to continue later). Then carry the decisions out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "What is being sorted, e.g. \"Clean up the PROJ backlog\"" },
                    "intro": { "type": "string", "description": "Optional line under the title: what the bags mean or what happens after" },
                    "layout": { "type": "string", "enum": ["bags", "rank", "table"] },
                    "bags": {
                        "type": "array",
                        "description": "The destinations (bags) or choices (table columns), in order; keys 1–9 pick them. Not used by rank.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "label": { "type": "string" },
                                "detail": { "type": "string", "description": "Optional tooltip" }
                            },
                            "required": ["id", "label"]
                        }
                    },
                    "items": {
                        "type": "array",
                        "description": "The items, in your suggested order for rank",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string", "description": "Your id, returned in the result (e.g. the issue key)" },
                                "title": { "type": "string" },
                                "detail": { "type": "string", "description": "Optional second line" },
                                "why": { "type": "string", "description": "Short reason for your suggestion" },
                                "bag": { "type": "string", "description": "The bag id you suggest (bags, table)" },
                                "refs": { "type": "array", "items": { "type": "string" }, "description": "References like PROJ-123 or owner/repo#45, clickable for their card" },
                                "path": { "type": "string", "description": "Optional file (absolute or relative to the session folder), clickable to open in the files panel" },
                                "line": { "type": "integer" }
                            },
                            "required": ["id", "title"]
                        }
                    },
                    "limit": {
                        "type": "object",
                        "description": "rank only: a line after `after` items, labelled e.g. \"sprint capacity\"",
                        "properties": { "after": { "type": "integer" }, "label": { "type": "string" } }
                    },
                    "item_label": { "type": "string", "description": "table only: the first column's heading" },
                    "add_bags": { "type": "boolean", "description": "bags and table: whether the user may add bags or choice columns (default true)" }
                },
                "required": ["title", "layout", "items"]
            }
        }
    ])
}

fn call(name: &str, args: &Value, key: &str, in_flight: &InFlight) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str());
    match name {
        "show" | "watch" => {
            let path = s("path").ok_or("path is required")?;
            let reply = ipc::request(ipc::show_request(name, path, s("title"), s("present"), s("caption")))?;
            Ok(format!("Shown on the codey stage as #{}.", reply["n"]))
        }
        "open_file" => {
            let path = s("path").ok_or("path is required")?;
            let line = args.get("line").and_then(|l| l.as_u64());
            let end = args.get("end_line").and_then(|l| l.as_u64());
            ipc::request(ipc::open_request(path, line, end, s("comment")))?;
            Ok(format!("Opened {path} in the files panel."))
        }
        "ask" => {
            let question = s("question").ok_or("question is required")?;
            let options: Vec<(String, Option<String>)> = args
                .get("options")
                .and_then(|o| o.as_array())
                .ok_or("options are required")?
                .iter()
                .map(|o| {
                    (
                        o.get("label")
                            .and_then(|l| l.as_str())
                            .unwrap_or("?")
                            .to_string(),
                        o.get("image").and_then(|l| l.as_str()).map(str::to_string),
                    )
                })
                .collect();
            let about: Vec<u64> = args
                .get("about")
                .and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|n| n.as_u64()).collect())
                .unwrap_or_default();
            let stream = ipc::connect()?;
            if let Ok(clone) = stream.try_clone() {
                in_flight
                    .lock()
                    .map_err(|e| e.to_string())?
                    .insert(key.to_string(), clone);
            }
            let reply = ipc::request_on(stream, ipc::ask_request(question, &options, &about));
            if let Ok(mut map) = in_flight.lock() {
                map.remove(key);
            }
            Ok(format!(
                "The user picked: {}",
                reply?["label"].as_str().unwrap_or_default()
            ))
        }
        "request_secret" | "check_secret" => {
            let secret = s("name").ok_or("name is required")?;
            let mut req = json!({ "cmd": if name == "check_secret" { "secret-check" } else { "secret-request" }, "name": secret });
            for k in ["reason", "description", "url"] {
                if let Some(v) = s(k) {
                    req[k] = v.into();
                }
            }
            let stream = ipc::connect()?;
            if let Ok(clone) = stream.try_clone() {
                in_flight.lock().map_err(|e| e.to_string())?.insert(key.to_string(), clone);
            }
            let reply = ipc::request_on(stream, req);
            if let Ok(mut map) = in_flight.lock() {
                map.remove(key);
            }
            Ok(format!("{secret}: {}", reply?["status"].as_str().unwrap_or("cancelled")))
        }
        "sort" => {
            let stream = ipc::connect()?;
            if let Ok(clone) = stream.try_clone() {
                in_flight.lock().map_err(|e| e.to_string())?.insert(key.to_string(), clone);
            }
            let reply = ipc::request_on(stream, json!({ "cmd": "sort", "spec": args }));
            if let Ok(mut map) = in_flight.lock() {
                map.remove(key);
            }
            let mut result = reply?["result"].clone();
            let summary = result["summary"].as_str().unwrap_or_default().to_string();
            if let Some(o) = result.as_object_mut() {
                o.remove("summary");
            }
            Ok(format!("{summary}\n\nAs JSON: {result}"))
        }
        _ => Err(format!("unknown tool {name}")),
    }
}

fn respond(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn write(out: &Arc<Mutex<std::io::Stdout>>, reply: &Value) {
    if let Ok(mut out) = out.lock() {
        let _ = writeln!(out, "{reply}");
        let _ = out.flush();
    }
}

pub fn serve() {
    let stdin = std::io::stdin();
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let in_flight: InFlight = Arc::new(Mutex::new(HashMap::new()));
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = msg["method"].as_str().unwrap_or_default().to_string();
        if method == "notifications/cancelled" {
            let key = msg["params"]["requestId"].to_string();
            if let Some(stream) = in_flight.lock().ok().and_then(|mut m| m.remove(&key)) {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
            continue;
        }
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        match method.as_str() {
            "initialize" => write(
                &out,
                &respond(
                    &id,
                    json!({
                        "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                        "capabilities": { "tools": {} },
                        "instructions": instructions(&plugin_lines()),
                        "serverInfo": { "name": "codey", "version": env!("CARGO_PKG_VERSION") }
                    }),
                ),
            ),
            "ping" => write(&out, &respond(&id, json!({}))),
            "tools/list" => write(&out, &respond(&id, json!({ "tools": tools() }))),
            "tools/call" => {
                let out = out.clone();
                let in_flight = in_flight.clone();
                std::thread::spawn(move || {
                    let name = msg["params"]["name"].as_str().unwrap_or_default();
                    let args = msg["params"].get("arguments").cloned().unwrap_or(json!({}));
                    let reply = match call(name, &args, &id.to_string(), &in_flight) {
                        Ok(text) => respond(
                            &id,
                            json!({ "content": [{ "type": "text", "text": text }] }),
                        ),
                        Err(e) => respond(
                            &id,
                            json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                        ),
                    };
                    write(&out, &reply);
                });
            }
            _ => write(
                &out,
                &json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("unknown method {method}") } }),
            ),
        }
    }
}
