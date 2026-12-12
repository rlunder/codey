use crate::float::Panel;
use crate::stage::{self, Entry, Note, Region, Store};
use crate::{App, Tab, ipc};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use vte::prelude::*;
use webkit::prelude::*;

pub struct PendingSort {
    pub conn: gio::SocketConnection,
    pub entry: u64,
}

pub struct PendingAsk {
    pub tab: String,
    pub conn: gio::SocketConnection,
    pub labels: Vec<String>,
}

pub fn open_sandbox() {
    let Some(context) = webkit::WebContext::default() else {
        return;
    };
    let media = stage::media_root();
    let _ = std::fs::create_dir_all(&media);
    for path in [media, PathBuf::from("/tmp")] {
        if path.is_dir() {
            context.add_path_to_sandbox(&path, true);
        }
    }
}

pub fn install_stage_page() -> String {
    crate::float::install_page("stage.html", include_str!("../assets/stage.html"))
}

fn user_name() -> String {
    let real = glib::real_name().to_string_lossy().into_owned();
    real.split_whitespace()
        .next()
        .filter(|n| !n.is_empty() && *n != "Unknown")
        .map(str::to_string)
        .unwrap_or_else(|| glib::user_name().to_string_lossy().into_owned())
}

async fn send(conn: gio::SocketConnection, reply: Value) {
    let mut line = reply.to_string();
    line.push('\n');
    let _ = conn
        .output_stream()
        .write_all_future(line.into_bytes(), glib::Priority::DEFAULT)
        .await;
    let _ = conn.close_future(glib::Priority::DEFAULT).await;
}

pub(crate) fn reply_later(conn: gio::SocketConnection, reply: Value) {
    glib::spawn_future_local(send(conn, reply));
}

fn done_json(res: Result<String, String>) -> Value {
    match res {
        Ok(r) => json!({ "ok": true, "result": r }),
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

/// Render the window (and each open popover, as `<name>-popoverN.png`) to
/// PNGs. A widget waiting for a new size renders empty, as do all above it
/// (a web page resizing, say); the caller tries again on a later frame.
fn render_shot(window: &adw::ApplicationWindow, path: &str) -> Result<Vec<String>, String> {
    let mut targets: Vec<(gtk::Widget, String)> = vec![(window.clone().upcast(), path.to_string())];
    let stem = path.strip_suffix(".png").unwrap_or(path).to_string();
    let mut stack = vec![window.clone().upcast::<gtk::Widget>()];
    while let Some(w) = stack.pop() {
        if w.is::<gtk::Popover>() && w.is_mapped() {
            targets.push((w.clone(), format!("{stem}-popover{}.png", targets.len())));
        }
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            stack.push(child);
        }
    }
    let mut saved = Vec::new();
    let mut error = None;
    for (w, out) in targets {
        let paintable = gtk::WidgetPaintable::new(Some(&w));
        let snap = gtk::Snapshot::new();
        paintable.snapshot(&snap, w.width() as f64, w.height() as f64);
        match (snap.to_node(), w.native().map(|n| n.renderer())) {
            (Some(node), Some(Some(r))) => {
                match r.render_texture(&node, None).save_to_png(&out) {
                    Ok(()) => saved.push(out),
                    Err(e) => error = Some(e.to_string()),
                }
            }
            _ => error = Some(format!("nothing to render for {out}")),
        }
    }
    match (saved.is_empty(), error) {
        (true, Some(e)) => Err(e),
        _ => Ok(saved),
    }
}

impl App {
    pub(crate) fn tab_by_uid(&self, uid: &str) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| t.uid == uid).cloned()
    }

    pub(crate) fn start_socket(self: &Rc<Self>) {
        let path = ipc::socket_path();
        let _ = std::fs::remove_file(&path);
        let service = gio::SocketService::new();
        let address = gio::UnixSocketAddress::new(&path);
        if let Err(e) = service.add_address(
            &address,
            gio::SocketType::Stream,
            gio::SocketProtocol::Default,
            None::<&glib::Object>,
        ) {
            eprintln!("codey: cannot listen on {}: {e}", path.display());
            return;
        }
        let weak = Rc::downgrade(self);
        service.connect_incoming(move |_, conn, _| {
            let conn = conn.clone();
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let input = gio::DataInputStream::new(&conn.input_stream());
                input.set_close_base_stream(false);
                let Ok(Some(line)) = input.read_line_utf8_future(glib::Priority::DEFAULT).await
                else {
                    return;
                };
                let Some(app) = weak.upgrade() else { return };
                let req: Value = serde_json::from_str(&line).unwrap_or_default();
                if let Some(reply) = app.handle_request(&req, &conn) {
                    send(conn, reply).await;
                }
            });
            false
        });
        service.start();
        *self.socket.borrow_mut() = Some(service);
    }

    /// `codey open`, `show` and `watch` for a tab, from the socket or the menu.
    pub(crate) fn tab_command(self: &Rc<Self>, tab: &Rc<Tab>, req: &Value) -> Option<Value> {
        let json_err = |e: String| Some(json!({ "ok": false, "error": e }));
        let tab = tab.clone();
        match req["cmd"].as_str().unwrap_or_default() {
            "open" => {
                let path = PathBuf::from(req["path"].as_str().unwrap_or_default());
                Some(match self.files_open(&tab, &path, req["line"].as_u64(), req["end"].as_u64(), req["note"].as_str(), None) {
                    Ok(()) => json!({ "ok": true }),
                    Err(e) => json!({ "ok": false, "error": e }),
                })
            }
            cmd @ ("show" | "watch") => {
                let path = PathBuf::from(req["path"].as_str().unwrap_or_default());
                let live = cmd == "watch";
                let added = {
                    let mut store = self.ensure_store(&tab);
                    store.add(&path, req["title"].as_str(), live, self.limits().max_file)
                };
                match added {
                    Ok(entry) => {
                        if live {
                            self.monitor(&tab, &entry);
                        }
                        self.js(&tab, &format!("codey.add({})", entry.to_js()));
                        if !self.docked(&tab) && !tab.record.borrow().quiet {
                            match req["present"].as_str().unwrap_or("toast") {
                                "quiet" => {}
                                "popup" => self.open_popup(&tab, false),
                                _ => self.toast(&tab, &entry, req["caption"].as_str()),
                            }
                        }
                        self.stage_gc();
                        Some(json!({ "ok": true, "n": entry.n, "id": entry.id }))
                    }
                    Err(e) => json_err(e),
                }
            }
            _ => None,
        }
    }

    fn handle_request(self: &Rc<Self>, req: &Value, conn: &gio::SocketConnection) -> Option<Value> {
        let err = |e: String| Some(json!({ "ok": false, "error": e }));
        match req["cmd"].as_str().unwrap_or_default() {
            "mcp-instructions" => {
                if self.plugins_loaded.get() {
                    return Some(self.plugin_instructions());
                }
                self.instructions_waiting.borrow_mut().push(conn.clone());
                return None;
            }
            "doctor" => {
                let weak = Rc::downgrade(self);
                let conn = conn.clone();
                glib::spawn_future_local(async move {
                    let fresh = gio::spawn_blocking(crate::doctor::static_checks)
                        .await
                        .unwrap_or_default();
                    let Some(app) = weak.upgrade() else { return };
                    *app.findings.borrow_mut() = fresh;
                    app.update_doctor_banner();
                    let report = crate::doctor::report(&app.all_findings());
                    send(conn, json!({ "ok": true, "report": report })).await;
                });
                return None;
            }
            "status" => {
                let tabs: Vec<Value> = self
                    .tabs
                    .borrow()
                    .iter()
                    .map(|t| {
                        let r = t.record.borrow();
                        json!({
                            "uid": t.uid,
                            "session_id": r.session_id,
                            "title": r.name.clone().unwrap_or_else(|| "claude".into()),
                            "cwd": r.cwd,
                            "status": if !t.running.get() { "stopped" } else if t.was_busy.get() { "busy" } else { "idle" },
                            "hooks": t.hooks_seen.get(),
                            "attention": t.page.needs_attention(),
                            "selected": self.is_selected(t),
                            "notes_waiting": t.notes.borrow().len(),
                            "prompt_dirty": t.prompt_dirty.get(),
                        })
                    })
                    .collect();
                let problems: Vec<String> = self
                    .all_findings()
                    .into_iter()
                    .filter(|f| !f.ok)
                    .map(|f| format!("{}: {}", f.area, f.detail))
                    .collect();
                return Some(json!({ "ok": true, "tabs": tabs, "problems": problems }));
            }
            "demo-open" => {
                let strings = |k: &str| -> Vec<String> {
                    req[k].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
                };
                let mut record = crate::state::TabRecord::new(req["cwd"].as_str().unwrap_or_default().to_string(), strings("args"));
                record.env = strings("env");
                record.name = req["name"].as_str().map(str::to_string);
                record.demo = true;
                let tab = self.open_tab(record, true);
                return Some(json!({ "ok": true, "uid": tab.uid }));
            }
            _ => {}
        }
        let uid = req["tab"].as_str().unwrap_or_default();
        let Some(tab) = self.tab_by_uid(uid) else {
            return err(format!("no codey tab {uid}"));
        };
        match req["cmd"].as_str().unwrap_or_default() {
            "open" | "show" | "watch" => self.tab_command(&tab, req),
            "sort" => {
                let id = self.ask_seq.get() + 1;
                self.ask_seq.set(id);
                let mut spec = req["spec"].clone();
                if spec["items"].as_array().is_none_or(|a| a.is_empty()) {
                    return err("sort needs items".into());
                }
                spec["id"] = id.into();
                let html = include_str!("../assets/sort.html").replace("/*SPEC*/{}", &spec.to_string().replace("</", "<\\/"));
                let dir = std::env::temp_dir().join("codey-sort");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join(format!("sort-{}-{id}.html", std::process::id()));
                if let Err(e) = std::fs::write(&path, html) {
                    return err(format!("{}: {e}", path.display()));
                }
                let title = spec["title"].as_str().unwrap_or("Sort").to_string();
                let added = {
                    let mut store = self.ensure_store(&tab);
                    store.add(&path, Some(&title), false, self.limits().max_file)
                };
                let entry = match added {
                    Ok(entry) => entry,
                    Err(e) => return err(e),
                };
                self.js(&tab, &format!("codey.add({})", entry.to_js()));
                self.pending_sorts.borrow_mut().insert(id, PendingSort { conn: conn.clone(), entry: entry.id });
                let weak = Rc::downgrade(self);
                let input = conn.input_stream();
                glib::spawn_future_local(async move {
                    let _ = input.read_future(vec![0u8; 1], glib::Priority::DEFAULT).await;
                    if let Some(app) = weak.upgrade() {
                        app.pending_sorts.borrow_mut().remove(&id);
                    }
                });
                if !self.docked(&tab) {
                    self.open_popup(&tab, true);
                }
                if !self.is_selected(&tab) {
                    tab.page.set_needs_attention(true);
                }
                None
            }
            "secret-request" | "secret-check" => self.secret_ask(&tab, req, conn),
            "ask" => {
                let question = req["question"].as_str().unwrap_or_default();
                let options: Vec<(String, Option<String>)> = req["options"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|o| {
                                (
                                    o["label"].as_str().unwrap_or("?").to_string(),
                                    o["path"]
                                        .as_str()
                                        .filter(|p| !p.is_empty())
                                        .map(str::to_string),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if options.len() < 2 {
                    return err("ask needs at least two options".into());
                }
                let id = self.ask_seq.get() + 1;
                self.ask_seq.set(id);
                let js_options: Vec<Value> = options
                    .iter()
                    .map(|(label, path)| json!({ "label": label, "url": path.as_deref().map(stage::file_url) }))
                    .collect();
                self.pending_asks.borrow_mut().insert(
                    id,
                    PendingAsk {
                        tab: tab.uid.clone(),
                        conn: conn.clone(),
                        labels: options.into_iter().map(|o| o.0).collect(),
                    },
                );
                let weak = Rc::downgrade(self);
                let input = conn.input_stream();
                glib::spawn_future_local(async move {
                    let _ = input
                        .read_future(vec![0u8; 1], glib::Priority::DEFAULT)
                        .await;
                    let Some(app) = weak.upgrade() else { return };
                    let gone = app.pending_asks.borrow_mut().remove(&id);
                    if let Some(a) = gone
                        && let Some(tab) = app.tab_by_uid(&a.tab)
                    {
                        tab_js(&tab, &format!("codey.askCancelled({id})"));
                    }
                });
                self.js(
                    &tab,
                    &format!(
                        "codey.ask({})",
                        json!({ "id": id, "question": question, "options": js_options, "about": req["about"] })
                    ),
                );
                if !self.docked(&tab) {
                    self.open_popup(&tab, true);
                }
                if !self.is_selected(&tab) {
                    tab.page.set_needs_attention(true);
                }
                None
            }
            "debug-js" => {
                let web = match req["panel"].as_str().and_then(Panel::from_name) {
                    Some(p) => self.panel_widget(&tab, p).downcast::<webkit::WebView>().expect("panels are web views"),
                    None => self.ensure_web(&tab),
                };
                let conn = conn.clone();
                let expr = req["expr"].as_str().unwrap_or_default().to_string();
                web.evaluate_javascript(&format!("JSON.stringify((() => {{ try {{ return {expr}; }} catch (e) {{ return 'error: ' + e; }} }})())"), None, None, None::<&gio::Cancellable>, move |res| {
                    let result = match res {
                        Ok(v) => v.to_str().to_string(),
                        Err(e) => format!("evaluate failed: {e}"),
                    };
                    reply_later(conn, json!({ "ok": true, "result": result }));
                });
                None
            }
            "restart" => {
                if req["note"].as_str() == Some("cancel") {
                    let had = self.cancel_restart();
                    return Some(json!({ "ok": true, "busy": [], "cancelled": had }));
                }
                let note = req["note"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        "[codey] codey restarted on the new build; carry on where you left off."
                            .into()
                    });
                tab.record.borrow_mut().pending_note = Some(note);
                *self.restart_from.borrow_mut() = Some(tab.uid.clone());
                let busy = self.busy_tabs(&tab.uid);
                self.try_restart();
                Some(json!({ "ok": true, "busy": busy }))
            }
            "hook" => {
                if std::env::var_os("CODEY_DEBUG").is_some() {
                    eprintln!(
                        "codey hook {} from claude {}: {}",
                        req["event"], req["claude_pid"], req["data"]
                    );
                }
                if let Some(from) = req["claude_pid"].as_i64()
                    && from as i32 != tab.pid.get()
                {
                    return Some(json!({ "ok": true, "ignored": "not this tab's own claude" }));
                }
                if req["event"] == "PreToolUse" {
                    self.secrets_seen(&tab, &req["data"]);
                    let conn = conn.clone();
                    self.diff_before(&tab, &req["data"], move || reply_later(conn, json!({ "ok": true })));
                    return None;
                }
                self.apply_hook(
                    &tab,
                    req["event"].as_str().unwrap_or_default(),
                    &req["data"],
                );
                Some(json!({ "ok": true }))
            }
            "debug-shot" => {
                let path = req["path"].as_str().unwrap_or_default().to_string();
                let Some(win) = self.win_of(&tab.page).or_else(|| self.active_win()) else {
                    return err("no window".into());
                };
                let conn = conn.clone();
                let tries = std::cell::Cell::new(0);
                glib::timeout_add_local(std::time::Duration::from_millis(16), move || match render_shot(&win.window, &path) {
                    Err(e) if e.starts_with("nothing to render") && tries.replace(tries.get() + 1) < 60 => glib::ControlFlow::Continue,
                    res => {
                        reply_later(conn.clone(), match res {
                            Ok(saved) => json!({ "ok": true, "result": saved.join("\n") }),
                            Err(e) => json!({ "ok": false, "error": e }),
                        });
                        glib::ControlFlow::Break
                    }
                });
                None
            }
            "record" => {
                let conn = conn.clone();
                let fps = req["fps"].as_u64().unwrap_or(30).clamp(1, 60) as u32;
                let window = self.win_of(&tab.page).map(|w| w.window.clone().upcast());
                self.record_start(window, req["path"].as_str().unwrap_or_default(), fps, move |res| reply_later(conn, done_json(res)));
                None
            }
            "record-stop" => {
                let conn = conn.clone();
                self.record_stop(move |res| reply_later(conn, done_json(res)));
                None
            }
            "panel-visible" => {
                let Some(panel) = req["panel"].as_str().and_then(Panel::from_name) else { return err("no such panel".into()) };
                Some(json!({ "ok": true, "visible": self.panel_visible(&tab, panel) }))
            }
            "zoom" => {
                let before = self.font_scale.get();
                if let Some(scale) = req["scale"].as_f64() {
                    self.zoom(scale.clamp(0.5, 4.0));
                }
                if let Some(pages) = req["pages"].as_f64() {
                    let demo: Vec<Rc<Tab>> = self.tabs.borrow().iter().filter(|t| t.record.borrow().demo).cloned().collect();
                    for t in demo {
                        self.ensure_web(&t).set_zoom_level(pages);
                        if let Ok(web) = self.panel_widget(&t, Panel::Files).downcast::<webkit::WebView>() {
                            web.set_zoom_level(pages);
                        }
                    }
                }
                Some(json!({ "ok": true, "scale": before }))
            }
            "window-monitor" => {
                let Some(win) = self.win_of(&tab.page) else { return err("the tab has no window".into()) };
                let name = req["monitor"].as_str().unwrap_or_default();
                if name.is_empty() {
                    win.window.unfullscreen();
                    return Some(json!({ "ok": true }));
                }
                let monitors = gtk::gdk::Display::default().map(|d| d.monitors()).into_iter().flat_map(|l| l.iter::<gtk::gdk::Monitor>().flatten().collect::<Vec<_>>());
                let pick = monitors.into_iter().find(|m| {
                    let c = m.connector().map(|c| c.to_string()).unwrap_or_default();
                    if name == "builtin" { ["eDP", "LVDS", "DSI"].iter().any(|p| c.starts_with(p)) } else { c == name }
                });
                let Some(monitor) = pick else { return err(format!("no monitor {name}")) };
                win.window.fullscreen();
                let g = monitor.geometry();
                Some(json!({ "ok": true, "width": g.width(), "height": g.height() }))
            }
            "window-size" => {
                let Some(win) = self.win_of(&tab.page) else { return err("the tab has no window".into()) };
                let want = (req["width"].as_i64().unwrap_or(0) as i32, req["height"].as_i64().unwrap_or(0) as i32);
                if want.0 > 0 && want != (win.window.width(), win.window.height()) {
                    if win.window.is_maximized() {
                        win.window.unmaximize();
                    }
                    win.window.set_default_size(want.0, want.1);
                }
                Some(json!({ "ok": true, "width": win.window.width(), "height": win.window.height() }))
            }
            "caption" => {
                let Some(win) = self.win_of(&tab.page) else { return err("the tab has no window".into()) };
                let text = req["text"].as_str().unwrap_or_default();
                if text.is_empty() {
                    win.caption.remove_css_class("shown");
                } else {
                    win.caption.set_text(text);
                    win.caption.add_css_class("shown");
                }
                Some(json!({ "ok": true }))
            }
            "cursor" => {
                let conn = conn.clone();
                let op = req["op"].as_str().unwrap_or("move").to_string();
                let ms = req["ms"].as_u64().unwrap_or(700);
                self.pointer(&tab, &op, &req["target"], ms, move |res| {
                    reply_later(conn, done_json(res));
                });
                None
            }
            "debug-feed" => {
                let text = req["text"].as_str().unwrap_or_default().replace("\\n", "\r\n");
                tab.term.feed(text.as_bytes());
                Some(json!({ "ok": true, "result": "fed" }))
            }
            "debug-type" => {
                let text = req["text"].as_str().unwrap_or_default().replace("\\n", "\r");
                tab.term.feed_child(text.as_bytes());
                Some(json!({ "ok": true, "result": "typed" }))
            }
            "debug-text" => {
                let window = self.win_of(&tab.page).or_else(|| self.active_win()).map(|w| w.window.clone());
                let field = window.and_then(|w| gtk::prelude::RootExt::focus(&w)).and_then(|f| f.downcast::<gtk::Text>().ok());
                Some(match field {
                    Some(field) => {
                        let mut at = gtk::prelude::EditableExt::position(&field);
                        gtk::prelude::EditableExt::insert_text(&field, req["text"].as_str().unwrap_or_default(), &mut at);
                        gtk::prelude::EditableExt::set_position(&field, at);
                        json!({ "ok": true, "result": "inserted" })
                    }
                    None => json!({ "ok": false, "error": "no text field has focus" }),
                })
            }
            "debug-update" => {
                self.set_update(Some(crate::update::Release::pretend(req["version"].as_str().unwrap_or_default())));
                Some(json!({ "ok": true, "result": "update shown" }))
            }
            "debug-ref" => {
                let text = req["text"].as_str().unwrap_or_default();
                let (w, h) = (tab.term.width() as f64, tab.term.height() as f64);
                self.show_ref(&tab, &tab.term, w / 3.0, h / 4.0, text);
                Some(json!({ "ok": true, "result": "opened" }))
            }
            "debug-screen" => {
                let format = if req["html"] == true { vte::Format::Html } else { vte::Format::Text };
                let text = tab
                    .term
                    .text_format(format)
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                Some(json!({ "ok": true, "result": text }))
            }
            "close" => {
                let fresh = req["fresh"].as_bool().unwrap_or(false);
                let keep: Vec<&str> = req["keep"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let title = req["title"].as_str().map(str::to_lowercase);
                let targets: Vec<Rc<Tab>> = self
                    .tabs
                    .borrow()
                    .iter()
                    .filter(|t| t.uid != tab.uid)
                    .filter(|t| !keep.contains(&t.uid.as_str()))
                    .filter(|t| {
                        let r = t.record.borrow();
                        let never_used = match (&r.session_id, &r.transcript) {
                            (None, _) => true,
                            (Some(_), Some(path)) => !std::path::Path::new(path).is_file(),
                            (Some(id), None) => !crate::claude::has_transcript(id),
                        };
                        (fresh && (never_used || (!keep.is_empty() && r.demo)))
                            || title
                                .as_deref()
                                .is_some_and(|w| t.page.title().to_lowercase() == w)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                let n = targets.len();
                for t in targets {
                    self.close_tab(&t);
                }
                Some(json!({ "ok": true, "closed": n }))
            }
            "debug-action" => {
                let name = req["name"].as_str().unwrap_or_default().to_string();
                let window = self.win_of(&tab.page).or_else(|| self.active_win()).map(|w| w.window.clone());
                let ok = window.as_ref().is_some_and(|w| gio::prelude::ActionGroupExt::has_action(w, &name));
                if let (true, Some(w)) = (ok, window) {
                    let target = req["target"].as_str().map(|t| t.to_variant());
                    gio::prelude::ActionGroupExt::activate_action(&w, &name, target.as_ref());
                }
                Some(
                    json!({ "ok": ok, "result": if ok { "activated" } else { "no such action" }, "error": "no such action" }),
                )
            }
            "debug-errors" => {
                Some(json!({ "ok": true, "result": tab.js_errors.borrow().join("\n") }))
            }
            other => err(format!("unknown command {other}")),
        }
    }

    pub(crate) fn limits(&self) -> stage::Limits {
        stage::Limits {
            max_total: stage::gb(self.config.borrow().stage_max_gb),
            keep_per_tab: self.config.borrow().stage_keep_per_tab,
            orphan_secs: self.config.borrow().stage_orphan_days * 86_400,
            max_file: stage::gb(self.config.borrow().stage_max_file_gb),
        }
    }

    fn usage_text(&self) -> String {
        format!(
            "Stage history: {} of {}",
            stage::human(self.stage_total.get()),
            stage::human(stage::gb(self.config.borrow().stage_max_gb))
        )
    }

    pub(crate) fn stage_gc(&self) {
        let open_keys: Vec<String> = self
            .tabs
            .borrow()
            .iter()
            .filter_map(|t| t.record.borrow().media.clone())
            .collect();
        let result = stage::gc(&self.limits(), &open_keys);
        self.stage_total.set(result.total);
        let usage = Value::String(self.usage_text());
        for tab in self.tabs.borrow().iter() {
            let key = tab.record.borrow().media.clone();
            if let Some(key) = key.filter(|k| result.changed.contains(k)) {
                let store = Store::open(&key);
                let entries: Vec<Value> = store.entries.iter().map(Entry::to_js).collect();
                *tab.store.borrow_mut() = Some(store);
                if tab.web.borrow().is_some() {
                    tab_js(tab, &format!("codey.reset({})", Value::Array(entries)));
                }
            }
            if tab.web.borrow().is_some() {
                tab_js(tab, &format!("codey.usage({usage})"));
            }
        }
    }

    pub(crate) fn link_session(&self, tab: &Rc<Tab>) {
        let (key, session) = {
            let r = tab.record.borrow();
            (r.media.clone(), r.session_id.clone())
        };
        let (Some(key), Some(session)) = (key, session) else {
            return;
        };
        let pair = (key.clone(), session.clone());
        if tab.linked.borrow().as_ref() != Some(&pair) {
            stage::note_session(&key, &session);
            *tab.linked.borrow_mut() = Some(pair);
        }
    }

    fn busy_tabs(&self, except: &str) -> Vec<String> {
        self.tabs
            .borrow()
            .iter()
            .filter(|t| t.uid != except && t.running.get() && t.was_busy.get())
            .map(|t| t.page.title().to_string())
            .collect()
    }

    pub(crate) fn cancel_restart(&self) -> bool {
        let Some(from) = self.restart_from.borrow_mut().take() else {
            return false;
        };
        if let Some(tab) = self.tab_by_uid(&from) {
            tab.record.borrow_mut().pending_note = None;
        }
        for w in self.wins() {
            w.restart_banner.set_revealed(false);
        }
        true
    }

    pub(crate) fn try_restart(&self) {
        let Some(from) = self.restart_from.borrow().clone() else {
            return;
        };
        let busy = self.busy_tabs(&from);
        if !busy.is_empty() {
            let title = format!(
                "codey restarts on the new build as soon as {} {} idle: {}",
                if busy.len() == 1 {
                    "this tab"
                } else {
                    "these tabs"
                },
                if busy.len() == 1 { "is" } else { "are" },
                busy.join(", ")
            );
            for w in self.wins() {
                w.restart_banner.set_title(&title);
                w.restart_banner.set_revealed(true);
            }
            return;
        }
        for w in self.wins() {
            w.restart_banner.set_title("Restarting codey on the new build…");
            w.restart_banner.set_button_label(None);
            w.restart_banner.set_revealed(true);
        }
        self.restart_from.borrow_mut().take();
        self.save_if_changed();
        crate::RESTART.store(true, std::sync::atomic::Ordering::SeqCst);
        self.quit_all_later();
    }

    pub(crate) fn cancel_asks(&self, uid: &str) {
        let ids: Vec<u64> = self
            .pending_asks
            .borrow()
            .iter()
            .filter(|(_, a)| a.tab == uid)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(a) = self.pending_asks.borrow_mut().remove(&id) {
                reply_later(
                    a.conn,
                    json!({ "ok": false, "error": "the codey tab was closed before the user answered" }),
                );
            }
        }
    }

    fn ensure_store<'a>(&self, tab: &'a Rc<Tab>) -> std::cell::RefMut<'a, Store> {
        if tab.store.borrow().is_none() {
            let key = tab
                .record
                .borrow()
                .media
                .clone()
                .unwrap_or_else(stage::new_key);
            tab.record.borrow_mut().media = Some(key.clone());
            *tab.store.borrow_mut() = Some(Store::open(&key));
            self.save_if_changed();
        }
        std::cell::RefMut::map(tab.store.borrow_mut(), |s| s.as_mut().expect("store"))
    }

    pub(crate) fn load_store(&self, tab: &Rc<Tab>) {
        let Some(key) = tab.record.borrow().media.clone() else {
            return;
        };
        let store = Store::open(&key);
        let live: Vec<Entry> = store.entries.iter().filter(|e| e.live).cloned().collect();
        *tab.store.borrow_mut() = Some(store);
        for e in live {
            self.monitor(tab, &e);
        }
    }

    fn monitor(&self, tab: &Rc<Tab>, entry: &Entry) {
        let file = gio::File::for_path(Path::new(entry.source.as_deref().unwrap_or(&entry.file)));
        let Ok(monitor) = file.monitor_file(
            gio::FileMonitorFlags::WATCH_MOVES,
            None::<&gio::Cancellable>,
        ) else {
            return;
        };
        let weak_tab = Rc::downgrade(tab);
        let id = entry.id;
        let pending = Rc::new(std::cell::Cell::new(false));
        monitor.connect_changed(move |_, _, _, event| {
            if matches!(
                event,
                gio::FileMonitorEvent::Deleted
                    | gio::FileMonitorEvent::AttributeChanged
                    | gio::FileMonitorEvent::PreUnmount
            ) || pending.get()
            {
                return;
            }
            pending.set(true);
            let weak_tab = weak_tab.clone();
            let pending = pending.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
                pending.set(false);
                let Some(tab) = weak_tab.upgrade() else {
                    return;
                };
                let bumped = tab.store.borrow_mut().as_mut().and_then(|s| s.bump(id));
                if let Some(e) = bumped {
                    tab_js(&tab, &format!("codey.update({})", e.to_js()));
                }
            });
        });
        tab.monitors.borrow_mut().push(monitor);
    }

    pub(crate) fn ensure_web(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(w) = tab.web.borrow().as_ref() {
            return w.clone();
        }
        let ucm = webkit::UserContentManager::new();
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else {
                return;
            };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            app.on_stage_message(&tab, &msg);
        });
        let settings = webkit::Settings::new();
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_enable_developer_extras(true);
        settings.set_media_playback_requires_user_gesture(false);
        settings.set_default_charset("utf-8");
        let web = webkit::WebView::builder()
            .user_content_manager(&ucm)
            .settings(&settings)
            .network_session(&self.offline_session())
            .build();
        web.set_hexpand(true);
        web.set_vexpand(true);
        web.load_uri(&self.stage_uri);
        *tab.web.borrow_mut() = Some(web.clone());
        web
    }

    pub(crate) fn offline_session(&self) -> webkit::NetworkSession {
        if let Some(s) = self.web_session.borrow().as_ref() {
            return s.clone();
        }
        let session = webkit::NetworkSession::new_ephemeral();
        let dead_end = webkit::NetworkProxySettings::new(Some("http://127.0.0.1:9"), &[]);
        session.set_proxy_settings(webkit::NetworkProxyMode::Custom, Some(&dead_end));
        *self.web_session.borrow_mut() = Some(session.clone());
        session
    }

    fn on_stage_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey stage message: {msg}");
        }
        if kind != "ready" && msg["token"].as_str() != Some(tab.web_token.as_str()) {
            return;
        }
        match kind {
            "ready" => {
                tab.web_ready.set(true);
                run_js(
                    tab,
                    &format!("codey.token = {}", Value::String(tab.web_token.clone())),
                );
                run_js(
                    tab,
                    &format!("codey.usage({})", Value::String(self.usage_text())),
                );
                let mode = if self.docked(tab) {
                    "pinned"
                } else if tab.popup.borrow().is_some() {
                    "floating"
                } else {
                    "hidden"
                };
                run_js(tab, &format!("codey.mode('{mode}')"));
                let entries: Vec<Value> = tab
                    .store
                    .borrow()
                    .as_ref()
                    .map(|s| s.entries.iter().map(Entry::to_js).collect())
                    .unwrap_or_default();
                let queued: Vec<String> = tab.js_queue.borrow_mut().drain(..).collect();
                run_js(tab, &format!("codey.reset({})", Value::Array(entries)));
                for q in queued
                    .into_iter()
                    .filter(|q| !q.starts_with("codey.add(") && !q.starts_with("codey.update("))
                {
                    run_js(tab, &q);
                }
            }
            "note" => {
                let id = msg["id"].as_u64().unwrap_or_default();
                let region: Option<Region> = serde_json::from_value(msg["region"].clone()).ok();
                let text = msg["text"].as_str().unwrap_or_default().to_string();
                let entry = tab.store.borrow_mut().as_mut().and_then(|s| {
                    s.set_note(
                        id,
                        Note {
                            region: region.clone(),
                            text: text.clone(),
                        },
                    )
                });
                let Some(entry) = entry else { return };
                let place = region
                    .map(|r| format!(" (region x {}, y {}, {}×{} px)", r.x, r.y, r.w, r.h))
                    .unwrap_or_default();
                let demo = tab.record.borrow().demo;
                let shown = |p: &str| match (demo, crate::state::home_dir()) {
                    (true, home) if p.starts_with(&format!("{home}/")) => format!("~{}", &p[home.len()..]),
                    _ => p.to_string(),
                };
                let file = shown(&entry.source.clone().unwrap_or(entry.file.clone()));
                let note = format!(
                    "[codey] {} on #{} \"{}\"{place}: {text}  (file: {file}; snapshot: {})",
                    if demo { "You".to_string() } else { user_name() },
                    entry.n,
                    entry.title,
                    shown(&entry.file)
                );
                tab.notes.borrow_mut().push(note);
                self.deliver_notes(tab);
            }
            "thumb" => self.make_thumb(tab, msg),
            "flush" => self.send_notes(tab, !tab.prompt_dirty.get()),
            "pin" => {
                if self.docked(tab) {
                    self.unpin(tab);
                } else {
                    self.show_pane(tab, Panel::Stage);
                }
            }
            "close" => {
                if self.docked(tab) {
                    self.unpin(tab);
                } else {
                    self.close_popup(tab);
                }
            }
            "error" => {
                let text = msg["message"].as_str().unwrap_or_default().to_string();
                eprintln!("codey stage error: {text}");
                let mut errors = tab.js_errors.borrow_mut();
                errors.push(text);
                let excess = errors.len().saturating_sub(50);
                errors.drain(..excess);
            }
            "sort" => {
                let s = |k: &str| msg[k].as_str().unwrap_or_default().to_string();
                let (x, y) = (msg["x"].as_f64().unwrap_or(0.0), msg["y"].as_f64().unwrap_or(0.0));
                match msg["kind"].as_str().unwrap_or_default() {
                    "answer" => {
                        let id = msg["sort"].as_u64().unwrap_or_default();
                        let mut result = msg["result"].clone();
                        let done = result["done"].as_bool().unwrap_or(true);
                        let state = result.as_object_mut().and_then(|o| o.remove("state")).unwrap_or_default();
                        let pending = self.pending_sorts.borrow_mut().remove(&id);
                        let entry = pending.as_ref().map(|p| p.entry).or(msg["entry"].as_u64());
                        if let Some(entry) = entry {
                            self.save_sort_state(tab, entry, state, done);
                        }
                        match pending {
                            Some(p) => {
                                reply_later(p.conn, json!({ "ok": true, "result": result }));
                                self.popup_answered(tab);
                            }
                            None => {
                                let n = tab.store.borrow().as_ref().and_then(|s| s.entries.iter().find(|e| Some(e.id) == entry).map(|e| e.n)).unwrap_or_default();
                                let summary = result["summary"].as_str().unwrap_or_default();
                                tab.notes.borrow_mut().push(format!("[codey] {} carried on with the sort #{n} on the stage, saved earlier: {summary}", user_name()));
                                self.deliver_notes(tab);
                            }
                        }
                    }
                    "ref" => {
                        let web = self.ensure_web(tab);
                        self.show_ref(tab, &web, x, y, &s("text"));
                    }
                    "open" => {
                        let path = PathBuf::from(s("path"));
                        let path = if path.is_absolute() { path } else { PathBuf::from(tab.record.borrow().cwd.clone()).join(path) };
                        if let Err(e) = self.files_open(tab, &path, msg["line"].as_u64(), None, None, None) {
                            eprintln!("codey: {e}");
                        }
                    }
                    _ => {}
                }
            }
            "answer" => {
                let id = msg["ask"].as_u64().unwrap_or_default();
                let index = msg["index"].as_u64().unwrap_or_default() as usize;
                if let Some(a) = self.pending_asks.borrow_mut().remove(&id) {
                    let label = a.labels.get(index).cloned().unwrap_or_default();
                    let decided: Vec<u64> = msg["decided"]
                        .as_array()
                        .map(|d| d.iter().filter_map(|v| v.as_u64()).collect())
                        .unwrap_or_default();
                    if let Some(store) = tab.store.borrow_mut().as_mut() {
                        for entry in decided {
                            store.set_decided(entry, &label);
                        }
                    }
                    reply_later(
                        a.conn,
                        json!({ "ok": true, "index": index, "label": label }),
                    );
                    self.popup_answered(tab);
                }
            }
            _ => {}
        }
    }

    /// Writes a sort's state into its stage entry, so reopening it shows the
    /// user's placement (locked once done, editable when saved for later).
    fn save_sort_state(&self, tab: &Rc<Tab>, entry: u64, state: Value, done: bool) {
        let bumped = {
            let mut store = tab.store.borrow_mut();
            let Some(store) = store.as_mut() else { return };
            let Some(e) = store.entries.iter().find(|e| e.id == entry).cloned() else { return };
            let Ok(html) = std::fs::read_to_string(&e.file) else { return };
            let prefix = "const SPEC = ";
            let Some(start) = html.find(prefix).map(|i| i + prefix.len()) else { return };
            let Some(len) = html[start..].find(";\n") else { return };
            let Ok(mut spec) = serde_json::from_str::<Value>(&html[start..start + len].replace("<\\/", "</")) else { return };
            spec["state"] = state;
            let html = format!("{}{}{}", &html[..start], spec.to_string().replace("</", "<\\/"), &html[start + len..]);
            for path in std::iter::once(e.file.as_str()).chain(e.source.as_deref()) {
                let _ = std::fs::write(path, &html);
            }
            if done {
                store.set_decided(entry, "sorted");
            }
            store.bump(entry)
        };
        if let Some(e) = bumped {
            tab_js(tab, &format!("codey.update({})", e.to_js()));
        }
    }

    fn make_thumb(&self, tab: &Rc<Tab>, msg: &Value) {
        let Some(web) = tab
            .web
            .borrow()
            .clone()
            .filter(|w| w.is_visible() && w.width() > 0)
        else {
            return;
        };
        let id = msg["id"].as_u64().unwrap_or_default();
        let rect = ["x", "y", "w", "h"].map(|k| msg[k].as_f64().unwrap_or(0.0));
        if rect[2] < 8.0 || rect[3] < 8.0 {
            return;
        }
        let Some(target) = tab.store.borrow().as_ref().map(|s| s.thumb_path(id)) else {
            return;
        };
        let view_width = web.width() as f64;
        let weak_tab = Rc::downgrade(tab);
        web.snapshot(
            webkit::SnapshotRegion::Visible,
            webkit::SnapshotOptions::NONE,
            None::<&gio::Cancellable>,
            move |res| {
                let (Ok(texture), Some(tab)) = (res, weak_tab.upgrade()) else {
                    return;
                };
                let raw = target.with_extension("raw.png");
                if texture.save_to_png(&raw).is_err() {
                    return;
                }
                let Ok(full) = gtk::gdk_pixbuf::Pixbuf::from_file(&raw) else {
                    return;
                };
                let _ = std::fs::remove_file(&raw);
                let scale = full.width() as f64 / view_width;
                let x = (rect[0] * scale).max(0.0) as i32;
                let y = (rect[1] * scale).max(0.0) as i32;
                let w = ((rect[2] * scale) as i32).min(full.width() - x);
                let h = ((rect[3] * scale) as i32).min(full.height() - y);
                if w < 8 || h < 8 {
                    return;
                }
                let crop = full.new_subpixbuf(x, y, w, h);
                let tw = 240;
                let th = ((h as f64) * tw as f64 / w as f64).round().max(1.0) as i32;
                let Some(thumb) = crop.scale_simple(tw, th, gtk::gdk_pixbuf::InterpType::Bilinear)
                else {
                    return;
                };
                if thumb.savev(&target, "png", &[]).is_err() {
                    return;
                }
                let updated = tab
                    .store
                    .borrow_mut()
                    .as_mut()
                    .and_then(|s| s.set_thumb(id, &target));
                if let Some(e) = updated {
                    tab_js(&tab, &format!("codey.update({})", e.to_js()));
                }
            },
        );
    }

    pub(crate) fn deliver_notes(&self, tab: &Rc<Tab>) {
        let waiting = tab.notes.borrow().len();
        if waiting == 0 {
            return;
        }
        if !tab.running.get()
            || tab.was_busy.get()
            || tab.record.borrow().session_id.is_none()
            || tab.prompt_dirty.get()
        {
            let why = if tab.prompt_dirty.get() {
                "prompt"
            } else {
                "busy"
            };
            tab_js(tab, &format!("codey.queued({waiting}, '{why}')"));
            return;
        }
        self.send_notes(tab, true);
    }

    fn send_notes(&self, tab: &Rc<Tab>, submit: bool) {
        if !tab.running.get() {
            return;
        }
        let notes: Vec<String> = tab.notes.borrow_mut().drain(..).collect();
        if notes.is_empty() {
            return;
        }
        let text = notes.join("\n");
        tab.term.feed_child(b"\x1b[200~");
        tab.term.feed_child(text.as_bytes());
        tab.term.feed_child(b"\x1b[201~");
        if submit {
            let term = tab.term.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
                term.feed_child(b"\r")
            });
            let weak_tab = Rc::downgrade(tab);
            glib::timeout_add_local_once(std::time::Duration::from_millis(2000), move || {
                if let Some(tab) = weak_tab.upgrade()
                    && tab.hooks_seen.get()
                    && !tab.was_busy.get()
                {
                    tab.term.feed_child(b"\r");
                }
            });
            tab.prompt_dirty.set(false);
        } else {
            tab.prompt_dirty.set(true);
        }
        tab_js(tab, "codey.queued(0, '')");
    }

    fn js(self: &Rc<Self>, tab: &Rc<Tab>, script: &str) {
        self.ensure_web(tab);
        tab_js(tab, script);
    }

    pub(crate) fn stage_select(self: &Rc<Self>, tab: &Rc<Tab>, id: u64) {
        self.ensure_web(tab);
        tab_js(tab, &format!("codey.select({id})"));
    }
}

fn run_js(tab: &Tab, script: &str) {
    if let Some(w) = tab.web.borrow().as_ref() {
        w.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
    }
}

pub(crate) fn stage_mode(tab: &Tab, mode: &str) {
    tab_js(tab, &format!("codey.mode('{mode}')"));
}

fn tab_js(tab: &Tab, script: &str) {
    if tab.web_ready.get() {
        run_js(tab, script);
    } else {
        tab.js_queue.borrow_mut().push(script.to_string());
    }
}
