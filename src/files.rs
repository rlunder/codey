//! The files panel: the files of the folders the tab works in (its
//! repositories, or its folder outside any) and what the branch changes
//! (`diff`), with a view of the selected file as it is or as a diff. In a
//! repository it lists what git does (tracked and untracked, not ignored);
//! elsewhere a bounded walk that skips hidden and build folders.

use crate::float::{Panel, PanelPage};
use crate::{App, Tab};
use gtk::prelude::*;
use webkit::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const MAX_WALK: usize = 20_000;
const MAX_TEXT: u64 = 2 << 20;
/// Read-only access, for the panel's pages, to the files in the folders the
/// tabs list: rendered Markdown resolves its relative links through it, as
/// GitHub resolves them against the repository.
const TREE_WIDTH: &str = "files-tree";
pub const SCHEME: &str = "codey-file";
const SKIP_DIRS: [&str; 5] = ["node_modules", "target", "bin", "obj", "__pycache__"];

#[derive(Default)]
pub struct FilesState {
    pub page: RefCell<Option<Rc<PanelPage>>>,
    pub extra: RefCell<Vec<String>>,
    roots: RefCell<Vec<PathBuf>>,
    claude: RefCell<Vec<(PathBuf, String, String)>>,
    changes: Cell<bool>,
    running: Cell<bool>,
    again: Cell<bool>,
    pub work_running: Cell<bool>,
    pub work_again: Cell<bool>,
}

pub fn install_page() -> String {
    crate::float::install_page("files.html", &include_str!("../assets/files.html").replace("/*HIGHLIGHT*/", &crate::highlight::css()))
}

fn walk(root: &Path) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = rel.join(&name);
            match e.file_type() {
                Ok(t) if t.is_dir() => {
                    if !SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(path);
                    }
                }
                Ok(_) => {
                    out.push(path.to_string_lossy().into_owned());
                    if out.len() >= MAX_WALK {
                        return (out, true);
                    }
                }
                Err(_) => {}
            }
        }
    }
    (out, false)
}

/// Every folder the tab works in: the tab's own (its repository, or the
/// folder itself outside one) first, then the other repositories Claude
/// edited in and folders opened from outside them, by name.
pub(crate) fn all_roots(cwd: &str, edited: &[String], extra: &[String]) -> Vec<String> {
    let own = crate::diff::root_of(Path::new(cwd)).unwrap_or_else(|| cwd.to_string());
    let mut others: Vec<String> = crate::diff::known_repos(cwd, edited).into_iter().chain(extra.iter().cloned()).collect();
    let name = |r: &String| Path::new(r).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    others.sort_by_key(|r| (name(r), r.clone()));
    let mut roots = Vec::new();
    for r in std::iter::once(own).chain(others) {
        if !roots.contains(&r) && Path::new(&r).is_dir() {
            roots.push(r);
        }
    }
    roots
}

/// Each root's files with git status codes, and what Claude reads.
fn tree(cwd: &str, edited: &[String], extra: &[String], since: Option<std::time::SystemTime>) -> Value {
    let roots = all_roots(cwd, edited, extra);
    if roots.is_empty() {
        return json!({ "error": "the tab's folder is gone" });
    }
    let list = |root: &str| {
        let dir = Path::new(root);
        let git = crate::diff::root_of(dir).as_deref() == Some(root);
        let (files, truncated, status) = match crate::diff::tracked_files(dir).filter(|_| git) {
            Some(list) => {
                let files: Vec<String> = list.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
                let mut status = serde_json::Map::new();
                for entry in crate::diff::git_status(dir).split('\0').filter(|e| e.len() > 3) {
                    let code = entry[..2].trim();
                    let code = if code == "??" { "A" } else { &code[..1] };
                    status.insert(entry[3..].to_string(), code.into());
                }
                (files, false, status)
            }
            None => {
                let (files, truncated) = walk(dir);
                (files, truncated, serde_json::Map::new())
            }
        };
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.to_string());
        json!({ "root": root, "name": name, "git": git, "files": files, "status": status, "truncated": truncated })
    };
    json!({ "roots": roots.iter().map(|r| list(r)).collect::<Vec<_>>(), "claude": crate::context::listing(cwd, since) })
}

fn mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        _ => return None,
    })
}

fn scheme_uri(path: &Path) -> String {
    let uri = glib::filename_to_uri(path, None).map(|u| u.to_string()).unwrap_or_default();
    format!("{SCHEME}{}", uri.strip_prefix("file").unwrap_or(&uri))
}

fn not_found(req: &webkit::URISchemeRequest) {
    req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "not in a folder codey lists"));
}

impl App {
    pub(crate) fn register_file_scheme(self: &Rc<Self>) {
        let Some(context) = webkit::WebContext::default() else { return };
        let weak = Rc::downgrade(self);
        context.register_uri_scheme(SCHEME, move |req| {
            let Some(app) = weak.upgrade() else { return not_found(req) };
            let Some(uri) = req.uri() else { return not_found(req) };
            let file_uri = format!("file{}", uri.strip_prefix(SCHEME).unwrap_or(&uri));
            let Ok((path, _)) = glib::filename_from_uri(file_uri.split(['?', '#']).next().unwrap_or_default()) else {
                return not_found(req);
            };
            let Ok(path) = path.canonicalize() else { return not_found(req) };
            let allowed = app.tabs.borrow().iter().any(|t| t.files.roots.borrow().iter().any(|r| path.starts_with(r)) || t.files.claude.borrow().iter().any(|c| c.0 == path));
            let Some(size) = std::fs::metadata(&path).ok().filter(|m| allowed && m.is_file()).map(|m| m.len()) else {
                return not_found(req);
            };
            let query = uri.split('#').next().unwrap_or_default().split_once('?').map(|(_, q)| q).unwrap_or_default();
            if query.split('&').any(|p| p == "render") && is_markdown(&path) {
                let Ok(text) = std::fs::read(&path) else { return not_found(req) };
                let html = glib::Bytes::from_owned(markdown_page(&String::from_utf8_lossy(&text)).into_bytes());
                let len = html.len() as i64;
                req.finish(&gio::MemoryInputStream::from_bytes(&html), len, Some("text/html"));
                return;
            }
            let file = gio::File::for_path(&path);
            match file.read(None::<&gio::Cancellable>) {
                Ok(stream) => {
                    let (guess, _) = gio::content_type_guess(Some(&path), None);
                    let mime = gio::content_type_get_mime_type(&guess);
                    req.finish(&stream, size as i64, mime.as_deref());
                }
                Err(mut e) => req.finish_error(&mut e),
            }
        });
    }
}

fn is_markdown(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "markdown"))
}

const MARKDOWN_STYLE: &str = ":root{color-scheme:light dark;--fg:#1b1e26;--bg:#f6f6f7;--code:#eceef2;--line:#d9dce4;--hit:rgba(196,85,47,.14)}@media (prefers-color-scheme: dark){:root{--fg:#e3e5ea;--bg:#1e2128;--code:#282c34;--line:#3a3f4b;--hit:rgba(232,135,95,.16)}}body{font:14px/1.6 system-ui,sans-serif;max-width:80ch;margin:16px auto;padding:0 18px;color:var(--fg);background:var(--bg)}a{color:#5a9cf0}pre{background:var(--code);padding:10px;border-radius:6px;overflow:auto}code{font-family:ui-monospace,monospace;font-size:.9em}img{max-width:100%}table{border-collapse:collapse}td,th{border:1px solid var(--line);padding:4px 8px}:target{background:var(--hit);border-radius:4px}";

/// GitHub's heading anchors: lower case, punctuation dropped, spaces as
/// hyphens, repeats numbered.
fn slug(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// A Markdown file as a page of its own, so its links resolve against its
/// address and `#heading` links scroll within it, as on GitHub.
fn markdown_page(text: &str) -> String {
    use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd};
    let events: Vec<Event> = Parser::new_ext(text, Options::all()).collect();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = Vec::with_capacity(events.len());
    let mut skip_to = 0;
    for (i, event) in events.iter().enumerate() {
        if i < skip_to {
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(lang))) => {
                let end = events[i..].iter().position(|e| matches!(e, Event::End(TagEnd::CodeBlock))).map_or(events.len(), |p| i + p);
                let code: String = events[i + 1..end]
                    .iter()
                    .filter_map(|e| match e {
                        Event::Text(t) => Some(t.as_ref()),
                        _ => None,
                    })
                    .collect();
                match crate::highlight::snippet(lang, &code) {
                    Some(html) => {
                        out.push(Event::Html(CowStr::from(format!("<pre><code>{html}</code></pre>\n"))));
                        skip_to = end + 1;
                    }
                    None => out.push(event.clone()),
                }
            }
            Event::Start(Tag::Heading { level, id: None, classes, attrs }) => {
                let title: String = events[i + 1..]
                    .iter()
                    .take_while(|e| !matches!(e, Event::End(TagEnd::Heading(_))))
                    .filter_map(|e| match e {
                        Event::Text(t) | Event::Code(t) => Some(t.as_ref()),
                        _ => None,
                    })
                    .collect();
                let base = slug(&title);
                let n = seen.entry(base.clone()).or_default();
                let id = if *n == 0 { base } else { format!("{base}-{n}") };
                *n += 1;
                out.push(Event::Start(Tag::Heading { level: *level, id: Some(CowStr::from(id)), classes: classes.clone(), attrs: attrs.clone() }));
            }
            e => out.push(e.clone()),
        }
    }
    let mut html = format!("<!doctype html><meta charset=utf-8><style>{MARKDOWN_STYLE}\n{}</style>", crate::highlight::css());
    pulldown_cmark::html::push_html(&mut html, out.into_iter());
    html
}

fn preview(root: &str, rel: &str) -> Value {
    let path = Path::new(root).join(rel);
    if !path.starts_with(root) || rel.split('/').any(|c| c == "..") {
        return json!({ "path": rel, "kind": "error", "text": "outside the folder" });
    }
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if mime(&ext).is_some() {
        return json!({ "path": rel, "kind": "image", "size": size, "url": scheme_uri(&path) });
    }
    if size > MAX_TEXT {
        return json!({ "path": rel, "kind": "binary", "size": size, "text": "too large to preview" });
    }
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => return json!({ "path": rel, "kind": "error", "text": e.to_string() }),
    };
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return json!({ "path": rel, "kind": "binary", "size": size, "text": "binary file" });
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines = text.lines().count();
    let (lang, code) = match crate::highlight::highlight(&path, &text) {
        Some((lang, code)) => (Some(lang), Some(code)),
        None => (None, None),
    };
    if is_markdown(&path) {
        let page = format!("{}?render", scheme_uri(&path));
        return json!({ "path": rel, "kind": "markdown", "size": size, "lines": lines, "text": text, "lang": lang, "code": code, "page": page });
    }
    json!({ "path": rel, "kind": "text", "size": size, "lines": lines, "text": text, "lang": lang, "code": code })
}

/// The folder to list for a file: the tab's root that holds it, else its
/// repository, else its own folder.
fn root_for(path: &Path, roots: &[String]) -> String {
    if let Some(r) = roots.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.len()) {
        return r.clone();
    }
    let dir = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    crate::diff::root_of(dir).unwrap_or_else(|| dir.to_string_lossy().into_owned())
}

impl App {
    /// Ctrl+Shift+E (all files) and Ctrl+Shift+D (changes): opens the panel
    /// in that view, switches to it, or closes the panel when it shows it.
    pub(crate) fn files_toggle(self: &Rc<Self>, tab: &Rc<Tab>, changes: bool) {
        if self.panel_visible(tab, Panel::Files) && tab.files.changes.get() == changes {
            self.toggle_panel(tab, Panel::Files);
            return;
        }
        tab.files.changes.set(changes);
        files_js(tab, &format!("codey.scope('{}')", if changes { "changes" } else { "all" }));
        if !self.panel_visible(tab, Panel::Files) {
            self.toggle_panel(tab, Panel::Files);
        }
    }

    /// Opens the files panel on a file (or folder), scrolled to `line`.
    pub(crate) fn files_open(self: &Rc<Self>, tab: &Rc<Tab>, path: &Path, line: Option<u64>, end: Option<u64>, note: Option<&str>, anchor: Option<&str>) -> Result<(), String> {
        let path = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
        let (cwd, edited) = {
            let r = tab.record.borrow();
            (r.cwd.clone(), r.repos.clone())
        };
        let roots = all_roots(&cwd, &edited, &tab.files.extra.borrow());
        if !roots.iter().any(|r| path.starts_with(r)) {
            if tab.files.claude.borrow().iter().all(|c| c.0 != path) {
                *tab.files.claude.borrow_mut() = crate::context::paths(&crate::context::listing(&cwd, None));
            }
            let hit = tab.files.claude.borrow().iter().find(|c| c.0 == path).map(|c| (c.1.clone(), c.2.clone()));
            if let Some((root, rel)) = hit {
                self.ensure_files(tab);
                if !self.panel_visible(tab, Panel::Files) {
                    self.open_slide(tab, Panel::Files, true, false);
                }
                files_js(tab, &format!("codey.reveal({})", json!({ "root": root, "path": rel, "dir": false, "line": line, "end": end, "note": note, "anchor": anchor })));
                self.files_refresh(tab);
                return Ok(());
            }
        }
        let root = root_for(&path, &roots);
        if !roots.contains(&root) {
            tab.files.extra.borrow_mut().push(root.clone());
        }
        let rel = path.strip_prefix(&root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        self.ensure_files(tab);
        if !self.panel_visible(tab, Panel::Files) {
            self.open_slide(tab, Panel::Files, true, false);
        }
        files_js(tab, &format!("codey.reveal({})", json!({ "root": root, "path": rel, "dir": path.is_dir(), "line": line, "end": end, "note": note, "anchor": anchor })));
        self.files_refresh(tab);
        Ok(())
    }

    pub(crate) fn ensure_files(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(p) = tab.files.page.borrow().as_ref() {
            return p.web.clone();
        }
        let page = self.new_panel_page(tab, &self.files_uri, |app, tab, msg| app.on_files_message(tab, msg));
        let web = page.web.clone();
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        web.connect_decide_policy(move |web, decision, kind| {
            if kind != webkit::PolicyDecisionType::NavigationAction {
                return false;
            }
            let Some(action) = decision.downcast_ref::<webkit::NavigationPolicyDecision>().and_then(|d| d.navigation_action()) else {
                return false;
            };
            let Some(uri) = action.request().and_then(|r| r.uri()) else { return false };
            let own_page = uri.starts_with(SCHEME) && uri.split('#').next().is_some_and(|u| u.ends_with("?render"));
            if own_page
                && action.navigation_type() == webkit::NavigationType::LinkClicked
                && let (Some((_, anchor)), Some(tab)) = (uri.split_once('#'), weak_tab.upgrade())
            {
                files_js(&tab, &format!("codey.anchored({})", json!(anchor)));
            }
            if uri.starts_with("file:") || uri.starts_with("about:") || own_page {
                return false;
            }
            decision.ignore();
            if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                app.files_follow(&tab, web, &uri);
            }
            true
        });
        let click = gtk::GestureClick::new();
        click.set_button(0);
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(tab);
        click.connect_pressed(move |g, _, _, _| {
            let step = match g.current_button() {
                8 => -1,
                9 => 1,
                _ => return,
            };
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(tab) = weak.upgrade() {
                files_js(&tab, &format!("codey.travel({step})"));
            }
        });
        web.add_controller(click);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(tab);
        keys.connect_key_pressed(move |_, key, _, state| {
            let step = match key {
                gtk::gdk::Key::Left if state.contains(gtk::gdk::ModifierType::ALT_MASK) => -1,
                gtk::gdk::Key::Right if state.contains(gtk::gdk::ModifierType::ALT_MASK) => 1,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(tab) = weak.upgrade() {
                files_js(&tab, &format!("codey.travel({step})"));
            }
            glib::Propagation::Stop
        });
        web.add_controller(keys);
        tab.files.page.replace(Some(page));
        web
    }

    /// A link clicked in rendered Markdown: a file in the tab's folders opens
    /// in the panel, a web link in the browser.
    fn files_follow(self: &Rc<Self>, tab: &Rc<Tab>, web: &webkit::WebView, uri: &str) {
        if uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("mailto:") {
            let window = web.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(uri).launch(window.as_ref(), None::<&gio::Cancellable>, |_| {});
            return;
        }
        let Some(rest) = uri.strip_prefix(SCHEME) else { return };
        let (rest, anchor) = match rest.split_once('#') {
            Some((r, a)) => (r, Some(a).filter(|a| !a.is_empty())),
            None => (rest, None),
        };
        let file_uri = format!("file{}", rest.split('?').next().unwrap_or_default());
        let Ok((path, _)) = glib::filename_from_uri(&file_uri) else { return };
        let Ok(path) = path.canonicalize() else { return };
        if tab.files.roots.borrow().iter().any(|r| path.starts_with(r)) || tab.files.claude.borrow().iter().any(|c| c.0 == path) {
            let _ = self.files_open(tab, &path, None, None, None, anchor);
        }
    }

    fn on_files_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if self.panel_chrome(tab, Panel::Files, kind) || self.on_work_message(tab, kind, msg) {
            return;
        }
        match kind {
            "ready" => {
                if let Some(page) = tab.files.page.borrow().clone() {
                    page.set_ready();
                }
                if tab.files.changes.get() {
                    files_js(tab, "codey.scope('changes')");
                }
                if let Some(px) = tab.record.borrow().panel_widths.get(TREE_WIDTH) {
                    files_js(tab, &format!("codey.treeWidth({px})"));
                }
                self.files_refresh(tab);
                self.diff_reset(tab, false);
            }
            "refresh" => {
                self.files_refresh(tab);
                self.diff_reset(tab, true);
                self.files_work(tab, true, None);
            }
            "scope" => tab.files.changes.set(msg["changes"].as_bool().unwrap_or_default()),
            "tree-width" => {
                let px = msg["px"].as_i64().unwrap_or_default() as i32;
                {
                    let mut r = tab.record.borrow_mut();
                    if px > 0 {
                        r.panel_widths.insert(TREE_WIDTH.into(), px);
                    } else {
                        r.panel_widths.remove(TREE_WIDTH);
                    }
                }
                self.save_if_changed();
            }
            "open" => {
                let (Some(root), Some(rel)) = (msg["root"].as_str(), msg["path"].as_str()) else { return };
                let (root, rel) = (root.to_string(), rel.to_string());
                let weak_tab = Rc::downgrade(tab);
                glib::spawn_future_local(async move {
                    let Ok(mut data) = gio::spawn_blocking({
                        let root = root.clone();
                        move || preview(&root, &rel)
                    })
                    .await
                    else {
                        return;
                    };
                    data["root"] = root.into();
                    if let Some(tab) = weak_tab.upgrade() {
                        files_js(&tab, &format!("codey.preview({data})"));
                    }
                });
            }
            _ => {}
        }
    }

    /// Re-lists the roots while the panel is open.
    pub(crate) fn files_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        if !self.panel_visible(tab, Panel::Files) || tab.files.page.borrow().is_none() {
            return;
        }
        if tab.files.running.replace(true) {
            tab.files.again.set(true);
            return;
        }
        let (cwd, edited) = {
            let r = tab.record.borrow();
            (r.cwd.clone(), r.repos.clone())
        };
        let extra = tab.files.extra.borrow().clone();
        let since = std::fs::metadata(format!("/proc/{}", tab.pid.get())).and_then(|m| m.modified()).ok().filter(|_| tab.pid.get() > 0);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::spawn_future_local(async move {
            let data = gio::spawn_blocking(move || tree(&cwd, &edited, &extra, since)).await;
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            tab.files.running.set(false);
            if let Ok(data) = data {
                let roots: Vec<PathBuf> = data["roots"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["root"].as_str().and_then(|r| Path::new(r).canonicalize().ok()))
                    .collect();
                let changed = *tab.files.roots.borrow() != roots;
                *tab.files.roots.borrow_mut() = roots;
                *tab.files.claude.borrow_mut() = crate::context::paths(&data["claude"]);
                files_js(&tab, &format!("codey.tree({data})"));
                if changed {
                    app.diff_reset(&tab, false);
                }
                app.files_work(&tab, false, None);
            }
            if tab.files.again.replace(false) {
                app.files_refresh(&tab);
            }
        });
    }
}

pub(crate) fn files_js(tab: &Tab, script: &str) {
    if let Some(page) = tab.files.page.borrow().clone() {
        page.js(script);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_get_github_anchors() {
        let page = markdown_page("# Hello, World!\n\n## Hello, World!\n\n## The `files` panel {#custom}\n");
        assert!(page.contains(r#"<h1 id="hello-world">"#), "{page}");
        assert!(page.contains(r#"<h2 id="hello-world-1">"#), "{page}");
        assert!(page.contains(r#"<h2 id="custom">"#), "{page}");
        assert_eq!(slug("Keys & shortcuts (GTK)"), "keys--shortcuts-gtk");
    }
}
