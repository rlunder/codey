//! The main menu (☰ in the header): session and codey commands, closed tabs,
//! panels and zoom, settings, the shortcuts overview, the doctor, restarting
//! and About. `KEYS` is the one table of codey's shortcuts: it sets the
//! accelerators and fills the overview.

use crate::command::{self, Command, Run};
use crate::state::TabRecord;
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gio, glib};
use vte::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

pub struct Key {
    pub group: &'static str,
    pub label: &'static str,
    pub action: Option<&'static str>,
    pub accels: &'static [&'static str],
}

const fn key(group: &'static str, label: &'static str, action: Option<&'static str>, accels: &'static [&'static str]) -> Key {
    Key { group, label, action, accels }
}

pub const KEYS: &[Key] = &[
    key("Tabs", "New session in the current tab's folder", Some("win.new-tab"), &["<Ctrl><Shift>t"]),
    key("Tabs", "New session in a folder you pick", Some("win.new-tab-in"), &["<Ctrl><Shift>o"]),
    key("Tabs", "Close tab", Some("win.close-tab"), &["<Ctrl><Shift>w"]),
    key("Tabs", "Restart an ended session", Some("win.restart-tab"), &["<Ctrl><Shift>r"]),
    key("Tabs", "Sessions menu and search", Some("win.sessions-menu"), &["<Ctrl><Shift>f"]),
    key("Tabs", "List of all tabs", Some("win.tab-list"), &["<Ctrl><Shift>a"]),
    key("Tabs", "Switch tabs", None, &["<Ctrl>Page_Up", "<Ctrl>Page_Down", "<Alt>1"]),
    key("Panels", "Stage", Some("win.toggle-stage"), &["<Ctrl><Shift>p"]),
    key("Panels", "Files panel on All files", Some("win.toggle-files"), &["<Ctrl><Shift>e"]),
    key("Panels", "Files panel on Changes", Some("win.toggle-diff"), &["<Ctrl><Shift>d"]),
    key("Panels", "Terminal panel", Some("win.toggle-terminal"), &["<Ctrl>grave"]),
    key("Panels", "Back and forward in the files panel", None, &["<Alt>Left", "<Alt>Right"]),
    key("Terminal", "Copy", Some("win.copy"), &["<Ctrl><Shift>c"]),
    key("Terminal", "Paste", Some("win.paste"), &["<Ctrl><Shift>v"]),
    key("Terminal", "Newline in the Claude prompt", None, &["<Shift>Return"]),
    key("Terminal", "Zoom in", Some("win.zoom-in"), &["<Ctrl>plus", "<Ctrl>equal"]),
    key("Terminal", "Zoom out", Some("win.zoom-out"), &["<Ctrl>minus"]),
    key("Terminal", "Reset zoom", Some("win.zoom-reset"), &["<Ctrl>0"]),
    key("codey", "Main menu", Some("win.main-menu"), &["F10"]),
    key("codey", "Settings", Some("win.settings"), &["<Ctrl>comma"]),
    key("codey", "Keyboard shortcuts", Some("win.shortcuts"), &["<Ctrl>question"]),
];

pub fn set_accels(gapp: &adw::Application) {
    for k in KEYS {
        if let Some(action) = k.action {
            gapp.set_accels_for_action(action, k.accels);
        }
    }
}

const MAX_CLOSED: usize = 12;

thread_local! {
    static SESSION_COMMANDS: RefCell<Vec<Command>> = const { RefCell::new(Vec::new()) };
}

fn item(label: &str, action: &str, target: Option<&str>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), None);
    match target {
        Some(t) => item.set_action_and_target_value(Some(action), Some(&t.to_variant())),
        None => item.set_detailed_action(action),
    }
    item
}

fn ago(secs: u64) -> String {
    match secs {
        s if s < 3600 => format!("{} min ago", (s / 60).max(1)),
        s if s < 86_400 => format!("{} h ago", s / 3600),
        s => format!("{} d ago", s / 86_400),
    }
}

/// Tabs from the saved history that aren't open now, most recently closed
/// first, one per session.
pub fn closed_tabs(open: &[String]) -> Vec<(TabRecord, u64)> {
    let dir = crate::state::history_dir();
    let mut files: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.sort();
    files.reverse();
    let mut seen: Vec<String> = open.to_vec();
    let mut out = Vec::new();
    for f in files {
        let stamp: u64 = f.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok()).unwrap_or(0);
        let Some(saved) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str::<crate::state::Saved>(&t).ok()) else { continue };
        for record in saved.tabs {
            let Some(id) = record.session_id.clone() else { continue };
            if record.demo || seen.contains(&id) {
                continue;
            }
            seen.push(id);
            out.push((record, stamp));
            if out.len() == MAX_CLOSED {
                return out;
            }
        }
    }
    out
}

impl App {
    fn session_menu(&self, tab: Option<&Rc<Tab>>) -> gio::Menu {
        let name = tab.and_then(|t| t.record.borrow().name.clone()).unwrap_or_default();
        let cwd = tab.map(|t| t.record.borrow().cwd.clone()).unwrap_or_default();
        let builtin = command::builtin_commands(&name);
        let own = command::user_commands(&cwd);
        let menu = gio::Menu::new();
        let first = gio::Menu::new();
        for (i, c) in builtin.iter().enumerate() {
            first.append_item(&item(&c.title, "win.session-cmd", Some(&i.to_string())));
        }
        menu.append_section(None, &first);
        let mine = gio::Menu::new();
        let mut sources: Vec<(String, gio::Menu)> = Vec::new();
        for (i, c) in own.iter().enumerate() {
            let target = (builtin.len() + i).to_string();
            match c.title.split_once(':') {
                Some((source, name)) => {
                    if !sources.iter().any(|(s, _)| s == source) {
                        sources.push((source.to_string(), gio::Menu::new()));
                    }
                    let sub = &sources.iter().find(|(s, _)| s == source).unwrap().1;
                    sub.append_item(&item(name, "win.session-cmd", Some(&target)));
                }
                None => mine.append_item(&item(&c.title, "win.session-cmd", Some(&target))),
            }
        }
        for (source, sub) in &sources {
            mine.append_submenu(Some(source), sub);
        }
        if mine.n_items() > 0 {
            menu.append_section(Some("Commands and skills"), &mine);
        }
        SESSION_COMMANDS.with(|s| *s.borrow_mut() = builtin.into_iter().chain(own).collect());
        menu
    }

    fn main_menu(&self) -> gio::Menu {
        let tab = self.current_tab();
        let menu = gio::Menu::new();
        let top = gio::Menu::new();
        top.append_submenu(Some("Session commands"), &self.session_menu(tab.as_ref()));
        let codey = gio::Menu::new();
        for (i, c) in command::codey_commands().iter().enumerate() {
            codey.append_item(&item(&c.title, "win.codey-cmd", Some(&i.to_string())));
        }
        codey.append_item(&item("New session in folder…", "win.new-tab-in", None));
        top.append_submenu(Some("codey commands"), &codey);
        top.append_item(&item("Restart tab", "win.restart-tab", None));
        let open: Vec<String> = self.tabs.borrow().iter().filter_map(|t| t.record.borrow().session_id.clone()).collect();
        let closed = gio::Menu::new();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        for (record, when) in closed_tabs(&open) {
            let label = format!("{} · {}", record.name.clone().unwrap_or_else(|| short_folder(&record.cwd)), ago(now.saturating_sub(when)));
            closed.append_item(&item(&label, "win.reopen-tab", record.session_id.as_deref()));
        }
        if closed.n_items() == 0 {
            let none = gio::MenuItem::new(Some("No closed tabs"), Some("win.nothing"));
            closed.append_item(&none);
        }
        top.append_submenu(Some("Reopen closed tab"), &closed);
        menu.append_section(None, &top);
        let view = gio::Menu::new();
        view.append_item(&item("Stage", "win.toggle-stage", None));
        view.append_item(&item("Files", "win.toggle-files", None));
        view.append_item(&item("Changes", "win.toggle-diff", None));
        view.append_item(&item("Terminal", "win.toggle-terminal", None));
        let zoom = gio::MenuItem::new(None, None);
        zoom.set_attribute_value("custom", Some(&"zoom".to_variant()));
        view.append_item(&zoom);
        menu.append_section(None, &view);
        let app = gio::Menu::new();
        if let Some(r) = self.update.borrow().as_ref() {
            app.append_item(&item(&format!("Update to codey {}…", r.version), "win.update", None));
        }
        app.append_item(&item("Settings", "win.settings", None));
        app.append_item(&item("Keyboard shortcuts", "win.shortcuts", None));
        app.append_item(&item("Check codey", "win.doctor", None));
        app.append_item(&item("Restart codey", "win.restart-codey", None));
        app.append_item(&item("About codey", "win.about", None));
        menu.append_section(None, &app);
        menu
    }

    /// The ☰ button. Its menu is rebuilt each time it opens, so commands,
    /// skills and closed tabs are current.
    pub(crate) fn menu_button(self: &Rc<Self>) -> gtk::MenuButton {
        let popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
        let button = gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main menu").popover(&popover).build();
        self.menu_buttons.borrow_mut().push(button.downgrade());
        if let Some(r) = self.update.borrow().as_ref() {
            button.add_css_class("accent");
            button.set_tooltip_text(Some(&format!("Main menu · codey {} is available", r.version)));
        }
        let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        zoom.set_margin_start(12);
        zoom.set_margin_end(12);
        let out = gtk::Button::builder().icon_name("zoom-out-symbolic").action_name("win.zoom-out").tooltip_text("Zoom out").build();
        let level = gtk::Button::builder().label("100 %").action_name("win.zoom-reset").tooltip_text("Reset zoom").hexpand(true).build();
        let into = gtk::Button::builder().icon_name("zoom-in-symbolic").action_name("win.zoom-in").tooltip_text("Zoom in").build();
        for b in [&out, &level, &into] {
            b.add_css_class("flat");
            zoom.append(b);
        }
        let weak = Rc::downgrade(self);
        let pop = popover.clone();
        let lvl = level.clone();
        button.connect_active_notify(move |b| {
            let Some(app) = weak.upgrade() else { return };
            if b.is_active() {
                pop.set_menu_model(Some(&app.main_menu()));
                pop.add_child(&zoom, "zoom");
                lvl.set_label(&format!("{:.0} %", app.font_scale.get() * 100.0));
            }
        });
        let weak = Rc::downgrade(self);
        let lvl = level.clone();
        for b in [&out, &into, &level] {
            let weak = weak.clone();
            let lvl = lvl.clone();
            b.connect_clicked(move |_| {
                let weak = weak.clone();
                let lvl = lvl.clone();
                glib::idle_add_local_once(move || {
                    if let Some(app) = weak.upgrade() {
                        lvl.set_label(&format!("{:.0} %", app.font_scale.get() * 100.0));
                    }
                });
            });
        }
        button
    }

    fn run_session_command(self: &Rc<Self>, index: usize) {
        let Some(command) = SESSION_COMMANDS.with(|s| s.borrow().get(index).cloned()) else { return };
        let (Some(tab), Some(win)) = (self.current_tab(), self.active_win()) else { return };
        let cwd = tab.record.borrow().cwd.clone();
        let weak_tab = Rc::downgrade(&tab);
        command::ask(&win.window, &command.clone(), &cwd, move |values| {
            let Some(tab) = weak_tab.upgrade() else { return };
            let Run::Slash(name) = &command.run else { return };
            let rest: Vec<String> = command.args.iter().filter_map(|a| values.get(&a.key)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
            let line = if rest.is_empty() { format!("/{name}") } else { format!("/{name} {}", rest.join(" ")) };
            let Some(typed) = typed_prompt(&tab.term).filter(|t| !t.is_empty()) else {
                type_command(&tab, &line);
                return;
            };
            let shown: String = typed.chars().take(200).collect();
            let dialog = adw::AlertDialog::new(
                Some("The prompt already has text"),
                Some(&format!("“{shown}”\n\n{line} would be added after it and sent together as one message.")),
            );
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("send", "Send together");
            if !tab.was_busy.get() {
                dialog.add_response("clear", "Clear and send");
            }
            let weak_clear = Rc::downgrade(&tab);
            let cleared_line = line.clone();
            dialog.connect_response(Some("clear"), move |_, _| {
                if let Some(tab) = weak_clear.upgrade() {
                    clear_then_type(&tab, &cleared_line);
                }
            });
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let weak_tab = Rc::downgrade(&tab);
            dialog.connect_response(Some("send"), move |_, _| {
                if let Some(tab) = weak_tab.upgrade() {
                    type_command(&tab, &line);
                }
            });
            if let Some(window) = tab.term.root().and_downcast::<gtk::Window>() {
                dialog.present(Some(&window));
            }
        });
    }

    fn run_codey_command(self: &Rc<Self>, index: usize) {
        let Some(command) = command::codey_commands().into_iter().nth(index) else { return };
        let (Some(tab), Some(win)) = (self.current_tab(), self.active_win()) else { return };
        let cwd = tab.record.borrow().cwd.clone();
        let weak = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(&tab);
        let window = win.window.clone();
        let here = cwd.clone();
        command::ask(&win.window, &command.clone(), &here, move |values| {
            let (Some(app), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else { return };
            let req = command.request(&values, &cwd);
            let result = if req["cmd"] == "demo" {
                std::process::Command::new(crate::exe_path())
                    .args(["demo", req["path"].as_str().unwrap_or_default()])
                    .env("CODEY_SOCKET", crate::ipc::socket_path())
                    .env("CODEY_TAB", &tab.uid)
                    .current_dir(&cwd)
                    .stdout(std::process::Stdio::null())
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            } else {
                match app.tab_command(&tab, &req) {
                    Some(reply) if reply["ok"] == false => Err(reply["error"].as_str().unwrap_or("failed").to_string()),
                    _ => Ok(()),
                }
            };
            if let Err(e) = result {
                adw::AlertDialog::new(Some(&format!("{} failed", command.label())), Some(&e)).choose(Some(&window), None::<&gio::Cancellable>, |_| {});
            }
        });
    }

    fn reopen_tab(self: &Rc<Self>, session_id: &str) {
        let open: Vec<String> = self.tabs.borrow().iter().filter_map(|t| t.record.borrow().session_id.clone()).collect();
        if open.iter().any(|s| s == session_id) {
            let _ = self.open_session(session_id);
            return;
        }
        let found = closed_tabs(&open).into_iter().find(|(r, _)| r.session_id.as_deref() == Some(session_id));
        match found {
            Some((mut record, _)) => {
                record.pending_note = None;
                self.open_tab(record, true);
                self.present();
            }
            None => {
                let _ = self.open_session(session_id);
            }
        }
    }

    fn show_shortcuts(&self) {
        let Some(win) = self.active_win() else { return };
        let dialog = adw::Dialog::builder().title("Keyboard shortcuts").content_width(560).content_height(640).build();
        let page = adw::PreferencesPage::new();
        let mut groups: Vec<(&str, adw::PreferencesGroup)> = Vec::new();
        for k in KEYS {
            if !groups.iter().any(|(g, _)| *g == k.group) {
                let g = adw::PreferencesGroup::builder().title(k.group).build();
                page.add(&g);
                groups.push((k.group, g));
            }
            let group = &groups.iter().find(|(g, _)| *g == k.group).unwrap().1;
            let row = adw::ActionRow::builder().title(k.label).build();
            let labels: Vec<String> = k
                .accels
                .iter()
                .map(|accel| {
                    let label = gtk::accelerator_parse(*accel).map(|(key, mods)| gtk::accelerator_get_label(key, mods).to_string()).unwrap_or_else(|| accel.to_string());
                    if *accel == "<Alt>1" { format!("{label}…9") } else { label }
                })
                .collect();
            let keys = gtk::Label::new(Some(&labels.join(" / ")));
            keys.add_css_class("dim-label");
            keys.add_css_class("monospace");
            row.add_suffix(&keys);
            group.add(&row);
        }
        let view = adw::ToolbarView::new();
        view.add_top_bar(&adw::HeaderBar::new());
        view.set_content(Some(&page));
        dialog.set_child(Some(&view));
        dialog.present(Some(&win.window));
    }

    fn check_codey(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let fresh = gio::spawn_blocking(crate::doctor::static_checks).await.unwrap_or_default();
            let Some(app) = weak.upgrade() else { return };
            *app.findings.borrow_mut() = fresh;
            app.update_doctor_banner();
            app.show_doctor_details();
        });
    }

    fn show_about(&self) {
        let Some(win) = self.active_win() else { return };
        let about = adw::AboutDialog::builder()
            .application_name("codey")
            .application_icon(crate::app_id())
            .version(env!("CARGO_PKG_VERSION"))
            .comments("A terminal made for Claude Code sessions")
            .website("https://github.com/rlunder/codey")
            .issue_url("https://github.com/rlunder/codey/issues")
            .license_type(gtk::License::MitX11)
            .developer_name("Rolf Lunder")
            .build();
        about.present(Some(&win.window));
    }

    fn open_settings(self: &Rc<Self>) {
        let Some(win) = self.active_win() else { return };
        let weak = Rc::downgrade(self);
        crate::settings::present(&win.window, self, self.config.borrow().clone(), move |config| {
            if let Some(app) = weak.upgrade() {
                app.apply_config(config);
            }
        });
    }

    pub(crate) fn restart_codey(&self) {
        let Some(tab) = self.current_tab() else { return };
        *self.restart_from.borrow_mut() = Some(tab.uid.clone());
        self.try_restart();
    }

    pub(crate) fn add_menu_actions(self: &Rc<Self>, window: &adw::ApplicationWindow, button: &gtk::MenuButton) {
        let with_index = |name: &str, f: fn(&Rc<App>, usize)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, v| {
                if let (Some(app), Some(i)) = (weak.upgrade(), v.and_then(|v| v.str()).and_then(|s| s.parse().ok())) {
                    f(&app, i);
                }
            });
            window.add_action(&action);
        };
        with_index("session-cmd", |app, i| app.run_session_command(i));
        with_index("codey-cmd", |app, i| app.run_codey_command(i));
        let reopen = gio::SimpleAction::new("reopen-tab", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(self);
        reopen.connect_activate(move |_, v| {
            if let (Some(app), Some(id)) = (weak.upgrade(), v.and_then(|v| v.str())) {
                app.reopen_tab(id);
            }
        });
        window.add_action(&reopen);
        let nothing = gio::SimpleAction::new("nothing", None);
        nothing.set_enabled(false);
        window.add_action(&nothing);
        let menu = gio::SimpleAction::new("main-menu", None);
        let b = button.clone();
        menu.connect_activate(move |_, _| b.popup());
        window.add_action(&menu);
        crate::add_action(self, window, "settings", |app| app.open_settings());
        crate::add_action(self, window, "shortcuts", |app| app.show_shortcuts());
        crate::add_action(self, window, "doctor", |app| app.check_codey());
        crate::add_action(self, window, "restart-codey", |app| app.restart_codey());
        crate::add_action(self, window, "about", |app| app.show_about());
        crate::add_action(self, window, "update", |app| app.show_update());
    }
}

/// The text in Claude Code's prompt box on `screen`: the lines from the last
/// `❯` up to the rule under it. None when no prompt box is showing.
fn prompt_text(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines.iter().rposition(|l| l.trim_start().starts_with('❯'))?;
    let mut text = Vec::new();
    for (i, line) in lines[start..].iter().enumerate() {
        let line = line.trim_end();
        if line.chars().next().is_some_and(|c| c == '─') {
            break;
        }
        text.push(if i == 0 { line.trim_start().trim_start_matches('❯').trim() } else { line.trim() });
    }
    Some(text.join("\n").trim().to_string())
}

/// What the user has typed in the tab's Claude prompt. With the cursor right
/// after `❯` on a one-line prompt the prompt is empty: what follows is Claude
/// Code's placeholder, which reads like text on the screen.
fn typed_prompt(term: &vte::Terminal) -> Option<String> {
    let screen = term.text_format(vte::Format::Text).map(|t| t.to_string()).unwrap_or_default();
    let text = prompt_text(&screen)?;
    let (col, row) = term.cursor_position();
    let line = term.text_range_format(vte::Format::Text, row, 0, row, term.column_count() - 1).0.map(|s| s.to_string()).unwrap_or_default();
    let at_start = line.trim_start().starts_with('❯') && col <= (line.find('❯').unwrap_or(0) + 2) as i64;
    Some(if at_start && !text.contains('\n') { String::new() } else { text })
}

/// Clears Claude Code's prompt (Ctrl+C, only while Claude is idle, since it
/// also interrupts a turn) and types `line` once the screen shows it empty.
fn clear_then_type(tab: &Rc<Tab>, line: &str) {
    if !tab.running.get() || tab.was_busy.get() {
        return;
    }
    tab.term.feed_child(b"\x03");
    let weak = Rc::downgrade(tab);
    let line = line.to_string();
    let tries = std::cell::Cell::new(0);
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let Some(tab) = weak.upgrade() else { return glib::ControlFlow::Break };
        if typed_prompt(&tab.term).is_some_and(|t| t.is_empty()) {
            type_command(&tab, &line);
            return glib::ControlFlow::Break;
        }
        tries.set(tries.get() + 1);
        if tries.get() < 20 {
            return glib::ControlFlow::Continue;
        }
        if let Some(window) = tab.term.root().and_downcast::<gtk::Window>() {
            let dialog = adw::AlertDialog::new(Some("The prompt didn't clear"), Some(&format!("{line} wasn't sent.")));
            dialog.add_response("ok", "OK");
            dialog.present(Some(&window));
        }
        glib::ControlFlow::Break
    });
}

/// Types a command into the tab's Claude prompt and submits it, as if typed.
fn type_command(tab: &Rc<Tab>, line: &str) {
    if !tab.running.get() {
        return;
    }
    tab.term.feed_child(line.as_bytes());
    let term = tab.term.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || term.feed_child(b"\r"));
}

#[cfg(test)]
mod tests {
    use super::prompt_text;

    #[test]
    fn reads_the_prompt_box() {
        let rule = "─".repeat(20);
        assert_eq!(prompt_text(&format!("❯ earlier\nout\n{rule}\n❯ \n{rule}\n  ⏵⏵ auto mode")).as_deref(), Some(""));
        assert_eq!(prompt_text(&format!("{rule}\n❯ half a\n  thought\n{rule}\n")).as_deref(), Some("half a\nthought"));
        assert_eq!(prompt_text("no prompt here"), None);
    }
}

fn short_folder(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => path.to_string(),
    }
}
