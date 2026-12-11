//! Commands the menu runs (Claude Code's slash commands, the user's own
//! commands and skills, and codey's commands) and the form that asks for
//! their arguments, with help for each kind: completion of files and earlier
//! values, line ranges bounded by the chosen file, and lists for choices.

use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone)]
pub enum Kind {
    Text,
    File { ext: Option<&'static str> },
    Line,
    Choice(Vec<(String, String)>),
}

#[derive(Clone)]
pub struct Arg {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub required: bool,
    pub hint: String,
    pub default: String,
}

impl Arg {
    fn new(key: &str, label: &str, kind: Kind) -> Self {
        Arg { key: key.into(), label: label.into(), kind, required: false, hint: String::new(), default: String::new() }
    }
    fn required(mut self) -> Self {
        self.required = true;
        self
    }
    fn hint(mut self, hint: &str) -> Self {
        self.hint = hint.into();
        self
    }
    fn default(mut self, value: &str) -> Self {
        self.default = value.into();
        self
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Codey {
    Open,
    Show,
    Watch,
    Demo,
}

#[derive(Clone)]
pub enum Run {
    Slash(String),
    Codey(Codey),
}

#[derive(Clone)]
pub struct Command {
    pub title: String,
    pub run: Run,
    pub args: Vec<Arg>,
    pub about: String,
}

impl Command {
    pub fn label(&self) -> String {
        match &self.run {
            Run::Slash(name) => format!("/{name}"),
            Run::Codey(c) => format!("codey {}", codey_name(*c)),
        }
    }

    fn line(&self, values: &BTreeMap<String, String>) -> String {
        let v = |k: &str| values.get(k).map(String::as_str).unwrap_or_default().trim().to_string();
        match &self.run {
            Run::Slash(name) => {
                let rest: Vec<String> = self.args.iter().map(|a| v(&a.key)).filter(|s| !s.is_empty()).collect();
                if rest.is_empty() { format!("/{name}") } else { format!("/{name} {}", rest.join(" ")) }
            }
            Run::Codey(c) => {
                let mut line = format!("codey {}", codey_name(*c));
                if !v("file").is_empty() {
                    line.push_str(&format!(" {}", shell_quote(&v("file"))));
                }
                if *c == Codey::Open && !v("from").is_empty() {
                    line.push_str(&format!(":{}", v("from")));
                    if !v("to").is_empty() {
                        line.push_str(&format!("-{}", v("to")));
                    }
                }
                for key in ["note", "title", "caption"] {
                    if !v(key).is_empty() {
                        line.push_str(&format!(" --{key} {}", shell_quote(&v(key))));
                    }
                }
                if !v("present").is_empty() && v("present") != "toast" {
                    line.push_str(&format!(" --present {}", v("present")));
                }
                line
            }
        }
    }

    /// The IPC request a codey command makes, with paths made absolute from
    /// the tab's folder.
    pub fn request(&self, values: &BTreeMap<String, String>, cwd: &str) -> Value {
        let v = |k: &str| values.get(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let num = |k: &str| v(k).and_then(|s| s.parse::<u64>().ok());
        let path = v("file").map(|f| absolute(&f, cwd).to_string_lossy().into_owned());
        let Run::Codey(c) = &self.run else { return Value::Null };
        json!({
            "cmd": codey_name(*c), "path": path, "line": num("from"), "end": num("to"),
            "note": v("note"), "title": v("title"), "caption": v("caption"), "present": v("present"),
        })
    }
}

fn codey_name(c: Codey) -> &'static str {
    match c {
        Codey::Open => "open",
        Codey::Show => "show",
        Codey::Watch => "watch",
        Codey::Demo => "demo",
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:+=,@~".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn absolute(path: &str, cwd: &str) -> PathBuf {
    let path = match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(path),
    };
    if path.is_absolute() { path } else { Path::new(cwd).join(path) }
}

pub fn codey_commands() -> Vec<Command> {
    let present = Kind::Choice(vec![
        ("toast".into(), "Toast (when the stage is closed)".into()),
        ("popup".into(), "Pop-up".into()),
        ("quiet".into(), "Quiet (history only)".into()),
    ]);
    let stage = |c: Codey, title: &str, about: &str| Command {
        title: title.into(),
        run: Run::Codey(c),
        about: about.into(),
        args: vec![
            Arg::new("file", "File", Kind::File { ext: None }).required(),
            Arg::new("title", "Title", Kind::Text).hint("the file's name"),
            Arg::new("caption", "Caption", Kind::Text).hint("optional, on the toast"),
            Arg::new("present", "Present as", present.clone()).default("toast"),
        ],
    };
    vec![
        Command {
            title: "Open in files panel…".into(),
            run: Run::Codey(Codey::Open),
            about: "Opens the file in the files panel, scrolled to and marking the lines.".into(),
            args: vec![
                Arg::new("file", "File", Kind::File { ext: None }).required(),
                Arg::new("from", "From line", Kind::Line),
                Arg::new("to", "To line", Kind::Line),
                Arg::new("note", "Note", Kind::Text).hint("optional speech bubble on the lines"),
            ],
        },
        stage(Codey::Show, "Show on stage…", "Snapshots the file into the stage's history."),
        stage(Codey::Watch, "Watch on stage…", "Shows the file and reloads it every time it changes."),
        Command {
            title: "Play demo scene…".into(),
            run: Run::Codey(Codey::Demo),
            about: "Plays a scripted session in a new tab (see the README).".into(),
            args: vec![Arg::new("file", "Scene", Kind::File { ext: Some("json") }).required()],
        },
    ]
}

pub fn builtin_commands(tab_name: &str) -> Vec<Command> {
    let slash = |name: &str, title: &str, about: &str, args: Vec<Arg>| Command {
        title: title.into(),
        run: Run::Slash(name.into()),
        args,
        about: about.into(),
    };
    let models = ["opus", "sonnet", "haiku", "fable"];
    let mut model_choices = vec![(String::new(), "Pick in Claude Code".to_string())];
    model_choices.extend(models.iter().map(|m| (m.to_string(), m.to_string())));
    vec![
        slash("compact", "Compact the conversation…", "Summarises the conversation so far to free context.",
            vec![Arg::new("instructions", "Focus", Kind::Text).hint("optional: what the summary should keep")]),
        slash("clear", "Clear the conversation", "", vec![]),
        slash("rewind", "Rewind…", "", vec![]),
        slash("model", "Change model…", "Switches the model for this session.", vec![Arg::new("model", "Model", Kind::Choice(model_choices))]),
        slash("rename", "Rename…", "Renames this session (and its tab).",
            vec![Arg::new("name", "Name", Kind::Text).required().default(tab_name)]),
        slash("context", "Context usage", "", vec![]),
        slash("usage", "Usage and limits", "", vec![]),
    ]
}

pub(crate) fn frontmatter(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(rest) = text.strip_prefix("---") else { return out };
    for line in rest.lines().skip(1).take_while(|l| l.trim() != "---") {
        if let Some((k, v)) = line.split_once(':')
            && !k.starts_with(' ')
        {
            out.insert(k.trim().to_string(), v.trim().trim_matches('"').trim_matches('\'').to_string());
        }
    }
    out
}

fn user_command(name: String, path: &Path) -> Option<Command> {
    let meta = frontmatter(&std::fs::read_to_string(path).ok()?);
    if meta.get("user-invocable").is_some_and(|v| v == "false") {
        return None;
    }
    let hint = meta.get("argument-hint").cloned().unwrap_or_default();
    let mut about = meta.get("description").cloned().unwrap_or_default();
    if about.chars().count() > 160 {
        about = about.chars().take(160).collect::<String>() + "…";
    }
    let args = vec![Arg::new("arguments", "Arguments", Kind::Text).hint(if hint.is_empty() { "optional" } else { &hint })];
    Some(Command { title: name.clone(), run: Run::Slash(name), args, about })
}

fn scan_commands(dir: &Path, prefix: &str, out: &mut Vec<Command>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if path.is_dir() {
            scan_commands(&path, &format!("{prefix}{stem}:"), out);
        } else if path.extension().is_some_and(|x| x == "md")
            && let Some(c) = user_command(format!("{prefix}{stem}"), &path)
        {
            out.push(c);
        }
    }
}

fn scan_skills(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<Command>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten().filter(|e| e.path().is_dir()) {
        let path = e.path();
        let skill = path.join("SKILL.md");
        if skill.is_file() {
            let name = std::fs::read_to_string(&skill).ok().and_then(|t| frontmatter(&t).remove("name"));
            let name = name.unwrap_or_else(|| e.file_name().to_string_lossy().into_owned());
            out.extend(user_command(format!("{prefix}{name}"), &skill));
        } else if depth > 0 {
            scan_skills(&path, prefix, depth - 1, out);
        }
    }
}

/// The user's own, project, synced and enabled plugins' commands and skills.
pub fn user_commands(cwd: &str) -> Vec<Command> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let claude = home.join(".claude");
    let mut out = Vec::new();
    scan_commands(&claude.join("commands"), "", &mut out);
    scan_commands(&Path::new(cwd).join(".claude/commands"), "", &mut out);
    let synced = claude.join("skills/synced");
    if let Ok(entries) = std::fs::read_dir(&synced) {
        for e in entries.flatten() {
            scan_skills(&e.path(), "anthropic-skills:", 0, &mut out);
        }
    }
    scan_skills(&claude.join("skills"), "", 0, &mut out);
    scan_skills(&Path::new(cwd).join(".claude/skills"), "", 0, &mut out);
    let settings: Value = std::fs::read_to_string(claude.join("settings.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let installed: Value = std::fs::read_to_string(claude.join("plugins/installed_plugins.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if let Some(enabled) = settings["enabledPlugins"].as_object() {
        for (id, on) in enabled {
            let Some(path) = on.as_bool().filter(|b| *b).and(installed["plugins"][id][0]["installPath"].as_str()) else { continue };
            let plugin = id.split('@').next().unwrap_or(id);
            scan_commands(&Path::new(path).join("commands"), &format!("{plugin}:"), &mut out);
            scan_skills(&Path::new(path).join("skills"), &format!("{plugin}:"), 0, &mut out);
        }
    }
    out.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    out.dedup_by(|a, b| a.title == b.title);
    out
}

/// The alternatives an argument hint lists, as in `[scope: all | rest]`.
fn hint_choices(hint: &str) -> Vec<String> {
    let mut out = Vec::new();
    for group in hint.split(['[', ']', '<', '>']).filter(|g| g.contains('|')) {
        let group = group.rsplit_once(':').map(|(_, g)| g).unwrap_or(group);
        out.extend(group.split('|').map(|c| c.trim().to_string()).filter(|c| !c.is_empty() && !c.contains(' ')));
    }
    out
}

fn history_path() -> PathBuf {
    let base = std::env::var("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state")
    });
    base.join("codey/arguments.json")
}

fn load_history() -> BTreeMap<String, Vec<String>> {
    std::fs::read_to_string(history_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

const HISTORY_PER_ARG: usize = 20;

fn remember(command: &Command, values: &BTreeMap<String, String>) {
    let mut history = load_history();
    for arg in command.args.iter().filter(|a| matches!(a.kind, Kind::Text | Kind::File { .. })) {
        let Some(value) = values.get(&arg.key).map(|v| v.trim()).filter(|v| !v.is_empty()) else { continue };
        let list = history.entry(format!("{}\0{}", command.label(), arg.key)).or_default();
        list.retain(|v| v != value);
        list.insert(0, value.to_string());
        list.truncate(HISTORY_PER_ARG);
    }
    let path = history_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&history) {
        let _ = std::fs::write(path, text);
    }
}

/// Files under `cwd` for completion: git's list in a repository, else a
/// shallow walk.
fn files_under(cwd: &str) -> Vec<String> {
    const MAX: usize = 20_000;
    let git = std::process::Command::new("git")
        .args(["-C", cwd, "ls-files", "--cached", "--others", "--exclude-standard", "-z"])
        .stderr(std::process::Stdio::null())
        .output();
    if let Ok(out) = git
        && out.status.success()
    {
        return String::from_utf8_lossy(&out.stdout).split('\0').filter(|s| !s.is_empty()).take(MAX).map(str::to_string).collect();
    }
    let mut out = Vec::new();
    let mut stack = vec![(PathBuf::from(cwd), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = e.path();
            if path.is_dir() {
                if depth < 4 {
                    stack.push((path, depth + 1));
                }
            } else if let Ok(rel) = path.strip_prefix(cwd) {
                out.push(rel.to_string_lossy().into_owned());
                if out.len() >= MAX {
                    return out;
                }
            }
        }
    }
    out
}

/// Candidates matching every word of `query`, best first: name matches
/// before path matches, then shorter.
fn rank(candidates: &[String], query: &str, limit: usize) -> Vec<String> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    let mut hits: Vec<(u8, usize, &String)> = candidates
        .iter()
        .filter_map(|c| {
            let low = c.to_lowercase();
            if !words.iter().all(|w| low.contains(w.as_str())) {
                return None;
            }
            let name = low.rsplit('/').next().unwrap_or(&low);
            let score = if words.is_empty() { 1 } else if name.starts_with(words[0].as_str()) { 0 } else if words.iter().all(|w| name.contains(w.as_str())) { 1 } else { 2 };
            Some((score, c.len(), c))
        })
        .collect();
    hits.sort();
    hits.into_iter().take(limit).map(|(_, _, c)| c.clone()).collect()
}

/// A completion list under an entry: Up/Down move, Enter or Tab take the
/// highlighted item, Escape hides it.
pub(crate) fn attach_completion(entry: &adw::EntryRow, source: Rc<dyn Fn(&str) -> Vec<String>>) {
    let list = gtk::ListBox::new();
    list.add_css_class("navigation-sidebar");
    list.set_selection_mode(gtk::SelectionMode::Single);
    let scroll = gtk::ScrolledWindow::builder().child(&list).propagate_natural_height(true).max_content_height(280).hscrollbar_policy(gtk::PolicyType::Never).build();
    let popover = gtk::Popover::builder().child(&scroll).autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).can_focus(false).build();
    popover.set_parent(entry);
    popover.set_size_request(360, -1);
    let suppress = Rc::new(std::cell::Cell::new(false));
    let take = {
        let entry = entry.clone();
        let popover = popover.clone();
        let suppress = suppress.clone();
        move |row: &gtk::ListBoxRow| {
            let Some(text) = row.child().and_downcast::<gtk::Label>().map(|l| l.text()) else { return };
            suppress.set(true);
            entry.set_text(&text);
            entry.set_position(-1);
            suppress.set(false);
            popover.popdown();
        }
    };
    let take = Rc::new(take);
    {
        let take = take.clone();
        list.connect_row_activated(move |_, row| take(row));
    }
    let refresh = {
        let list = list.clone();
        let popover = popover.clone();
        let entry = entry.clone();
        move || {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let items = source(&entry.text());
            if items.is_empty() || (items.len() == 1 && items[0] == entry.text().as_str()) {
                popover.popdown();
                return;
            }
            for item in items {
                let label = gtk::Label::builder().label(&item).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::Start).build();
                list.append(&label);
            }
            list.select_row(list.row_at_index(0).as_ref());
            if entry.has_focus() || entry.focus_child().is_some() {
                popover.popup();
            }
        }
    };
    let refresh = Rc::new(refresh);
    {
        let refresh = refresh.clone();
        let suppress = suppress.clone();
        entry.connect_changed(move |_| {
            if !suppress.get() {
                refresh();
            }
        });
    }
    {
        let refresh = refresh.clone();
        let popover = popover.clone();
        let focus = gtk::EventControllerFocus::new();
        focus.connect_enter(move |_| refresh());
        focus.connect_leave(move |_| popover.popdown());
        entry.add_controller(focus);
    }
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, _| {
        if !popover.is_visible() {
            return glib::Propagation::Proceed;
        }
        let selected = list.selected_row().map(|r| r.index()).unwrap_or(-1);
        let n = { let mut n = 0; while list.row_at_index(n).is_some() { n += 1; } n };
        let go = |i: i32| {
            if let Some(row) = list.row_at_index(i.clamp(0, n - 1)) {
                list.select_row(Some(&row));
                row.grab_focus();
            }
        };
        match key {
            gtk::gdk::Key::Down => { go(selected + 1); glib::Propagation::Stop }
            gtk::gdk::Key::Up => { go(selected - 1); glib::Propagation::Stop }
            gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter | gtk::gdk::Key::Tab => {
                if let Some(row) = list.selected_row() { take(&row); }
                glib::Propagation::Stop
            }
            gtk::gdk::Key::Escape => { popover.popdown(); glib::Propagation::Stop }
            _ => glib::Propagation::Proceed,
        }
    });
    entry.add_controller(keys);
}

fn first_entry(root: &gtk::Widget) -> Option<gtk::Widget> {
    let mut stack = vec![root.clone()];
    while let Some(w) = stack.pop() {
        if w.is::<adw::EntryRow>() {
            return Some(w);
        }
        let mut children = Vec::new();
        let mut c = w.first_child();
        while let Some(child) = c {
            c = child.next_sibling();
            children.push(child);
        }
        stack.extend(children.into_iter().rev());
    }
    None
}

fn line_count(path: &Path) -> Option<usize> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 64 << 20 {
        return None;
    }
    Some(std::fs::read(path).ok()?.split(|b| *b == b'\n').count())
}

/// Runs `command`, asking for its arguments first when it has any. `done`
/// gets the values once the user confirms.
pub fn ask(parent: &impl IsA<gtk::Widget>, command: &Command, cwd: &str, done: impl Fn(BTreeMap<String, String>) + 'static) {
    if command.args.is_empty() {
        done(BTreeMap::new());
        return;
    }
    let history = load_history();
    let dialog = adw::Dialog::builder().title(command.title.trim_end_matches('…')).content_width(480).build();
    let header = adw::HeaderBar::new();
    let cancel = gtk::Button::with_label("Cancel");
    let run = gtk::Button::with_label(match &command.run {
        Run::Codey(Codey::Open) => "Open",
        Run::Codey(Codey::Show | Codey::Watch) => "Show",
        Run::Codey(Codey::Demo) => "Play",
        Run::Slash(_) => "Send",
    });
    run.add_css_class("suggested-action");
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    header.pack_start(&cancel);
    header.pack_end(&run);
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    if !command.about.is_empty() {
        group.set_description(Some(&command.about));
    }
    page.add(&group);
    let preview = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).selectable(true).margin_top(12).build();
    preview.add_css_class("monospace");
    preview.add_css_class("dim-label");
    let values: Rc<RefCell<BTreeMap<String, String>>> = Rc::new(RefCell::new(BTreeMap::new()));
    let spins: Rc<RefCell<Vec<(&'static str, adw::SpinRow)>>> = Rc::new(RefCell::new(Vec::new()));
    let update = {
        let values = values.clone();
        let preview = preview.clone();
        let run = run.clone();
        let command = command.clone();
        let spins = spins.clone();
        let cwd = cwd.to_string();
        Rc::new(move || {
            let v = values.borrow();
            let lines = v.get("file").map(|f| absolute(f.trim(), &cwd)).and_then(|p| line_count(&p));
            for (_, spin) in spins.borrow().iter() {
                spin.set_sensitive(lines.is_some());
                if let Some(n) = lines {
                    spin.adjustment().set_upper(n as f64);
                    spin.set_subtitle(&format!("1 to {n}; 0 for none"));
                }
            }
            preview.set_label(&command.line(&v));
            let file_ok = |a: &Arg| match a.kind {
                Kind::File { .. } => v.get(&a.key).is_some_and(|f| absolute(f.trim(), &cwd).is_file()),
                _ => true,
            };
            run.set_sensitive(command.args.iter().all(|a| (!a.required || v.get(&a.key).is_some_and(|x| !x.trim().is_empty())) && file_ok(a)));
        })
    };
    let files: Rc<RefCell<Option<Vec<String>>>> = Rc::new(RefCell::new(None));
    for arg in &command.args {
        let key = arg.key.clone();
        values.borrow_mut().insert(key.clone(), arg.default.clone());
        let past = history.get(&format!("{}\0{}", command.label(), arg.key)).cloned().unwrap_or_default();
        match &arg.kind {
            Kind::Text | Kind::File { .. } => {
                let row = adw::EntryRow::builder().title(if arg.hint.is_empty() { arg.label.clone() } else { format!("{} ({})", arg.label, arg.hint) }).text(&arg.default).build();
                let source: Rc<dyn Fn(&str) -> Vec<String>> = match arg.kind {
                    Kind::File { ext } => {
                        let files = files.clone();
                        let cwd = cwd.to_string();
                        Rc::new(move |q: &str| {
                            let mut f = files.borrow_mut();
                            let all = f.get_or_insert_with(|| files_under(&cwd));
                            let mut pool: Vec<String> = past.iter().filter(|p| ext.is_none_or(|x| p.ends_with(&format!(".{x}")))).cloned().collect();
                            pool.extend(all.iter().filter(|p| ext.is_none_or(|x| p.ends_with(&format!(".{x}")))).cloned());
                            let mut seen = std::collections::HashSet::new();
                            pool.retain(|p| seen.insert(p.clone()));
                            if q.trim().is_empty() { pool.into_iter().take(12).collect() } else { rank(&pool, q, 12) }
                        })
                    }
                    _ => {
                        let choices = hint_choices(&arg.hint);
                        Rc::new(move |q: &str| {
                            let head = q.rfind(' ').map(|i| &q[..=i]).unwrap_or("");
                            let mut pool = past.clone();
                            pool.extend(choices.iter().map(|c| format!("{head}{c}")));
                            let mut seen = std::collections::HashSet::new();
                            pool.retain(|p| seen.insert(p.clone()));
                            if q.trim().is_empty() || q.ends_with(' ') { pool.into_iter().filter(|p| p.starts_with(q)).take(12).collect() } else { rank(&pool, q, 12) }
                        })
                    }
                };
                attach_completion(&row, source);
                if let Kind::File { ext } = arg.kind {
                    let pick = gtk::Button::builder().icon_name("document-open-symbolic").valign(gtk::Align::Center).tooltip_text("Choose…").build();
                    pick.add_css_class("flat");
                    let row_for_pick = row.clone();
                    let cwd = cwd.to_string();
                    pick.connect_clicked(move |b| {
                        let chooser = gtk::FileDialog::builder().title("Choose a file").modal(true).initial_folder(&gio::File::for_path(&cwd)).build();
                        if let Some(x) = ext {
                            let filter = gtk::FileFilter::new();
                            filter.add_suffix(x);
                            filter.set_name(Some(&format!("*.{x}")));
                            let filters = gio::ListStore::new::<gtk::FileFilter>();
                            filters.append(&filter);
                            chooser.set_filters(Some(&filters));
                        }
                        let row = row_for_pick.clone();
                        let cwd = cwd.clone();
                        let window = b.root().and_downcast::<gtk::Window>();
                        chooser.open(window.as_ref(), None::<&gio::Cancellable>, move |res| {
                            if let Ok(Some(path)) = res.map(|f| f.path()) {
                                let shown = path.strip_prefix(&cwd).map(|p| p.to_path_buf()).unwrap_or(path);
                                row.set_text(&shown.to_string_lossy());
                            }
                        });
                    });
                    row.add_suffix(&pick);
                }
                let values = values.clone();
                let update = update.clone();
                row.connect_changed(move |r| {
                    values.borrow_mut().insert(key.clone(), r.text().to_string());
                    update();
                });
                group.add(&row);
            }
            Kind::Line => {
                let row = adw::SpinRow::with_range(0.0, 1.0, 1.0);
                row.set_title(&arg.label);
                row.set_subtitle("choose a file first");
                let values = values.clone();
                let update = update.clone();
                row.connect_value_notify(move |r| {
                    let n = r.value() as u64;
                    values.borrow_mut().insert(key.clone(), if n == 0 { String::new() } else { n.to_string() });
                    update();
                });
                spins.borrow_mut().push((match arg.key.as_str() { "from" => "from", _ => "to" }, row.clone()));
                group.add(&row);
            }
            Kind::Choice(options) => {
                let labels: Vec<&str> = options.iter().map(|(_, l)| l.as_str()).collect();
                let row = adw::ComboRow::builder().title(&arg.label).model(&gtk::StringList::new(&labels)).build();
                if let Some(i) = options.iter().position(|(v, _)| *v == arg.default) {
                    row.set_selected(i as u32);
                }
                values.borrow_mut().insert(key.clone(), options.get(row.selected() as usize).map(|(v, _)| v.clone()).unwrap_or_default());
                let options = options.clone();
                let values = values.clone();
                let update = update.clone();
                row.connect_selected_notify(move |r| {
                    values.borrow_mut().insert(key.clone(), options.get(r.selected() as usize).map(|(v, _)| v.clone()).unwrap_or_default());
                    update();
                });
                group.add(&row);
            }
        }
    }
    {
        let spins = spins.borrow();
        if let (Some((_, from)), Some((_, to))) = (spins.iter().find(|(k, _)| *k == "from"), spins.iter().find(|(k, _)| *k == "to")) {
            let to = to.clone();
            from.connect_value_notify(move |f| {
                if to.value() != 0.0 && to.value() < f.value() {
                    to.set_value(f.value());
                }
            });
        }
    }
    group.add(&preview);
    update();
    if let Some(first) = group.first_child().and_then(|_| first_entry(&page.clone().upcast())) {
        dialog.set_focus(Some(&first));
    }
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&page));
    dialog.set_child(Some(&view));
    let d = dialog.clone();
    cancel.connect_clicked(move |_| { d.close(); });
    let d = dialog.clone();
    let command = command.clone();
    let done = Rc::new(done);
    run.connect_clicked(move |_| {
        let v = values.borrow().clone();
        remember(&command, &v);
        d.close();
        done(v);
    });
    dialog.set_default_widget(Some(&run));
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines() {
        let open = &codey_commands()[0];
        let v: BTreeMap<String, String> = [("file", "src/a b.rs"), ("from", "4"), ("to", "9"), ("note", "")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        assert_eq!(open.line(&v), "codey open 'src/a b.rs':4-9");
        let rename = builtin_commands("old").into_iter().find(|c| c.label() == "/rename").unwrap();
        let v: BTreeMap<String, String> = [("name".to_string(), "new name".to_string())].into();
        assert_eq!(rename.line(&v), "/rename new name");
    }

    #[test]
    fn frontmatter_reads_keys() {
        let m = frontmatter("---\nname: ship\nargument-hint: \"[pr]\"\ndescription: x: y\n---\nbody");
        assert_eq!(m["name"], "ship");
        assert_eq!(m["argument-hint"], "[pr]");
        assert_eq!(m["description"], "x: y");
    }

    #[test]
    fn choices_from_hints() {
        assert_eq!(hint_choices("[scope: all | rest | graphql] [path]"), vec!["all", "rest", "graphql"]);
        assert!(hint_choices("<name>").is_empty());
    }

    #[test]
    fn ranks_name_matches_first() {
        let c: Vec<String> = ["docs/forecast.md", "src/forecast.js", "src/fore/cast.js", "a/b/zz.js"].iter().map(|s| s.to_string()).collect();
        assert_eq!(rank(&c, "forecast", 5), vec!["src/forecast.js", "docs/forecast.md"]);
        assert_eq!(rank(&c, "fore js", 5), vec!["src/forecast.js", "src/fore/cast.js"]);
    }
}
