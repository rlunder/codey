mod appmenu;
mod claude;
mod command;
mod context;
mod codelink;
mod cursor;
mod demo;
mod doctor;
mod fitbox;
mod diff;
mod files;
mod gapview;
mod gst;
mod highlight;
mod fixedbox;
mod float;
mod ipc;
mod mcp;
mod menu;
mod narrate;
mod pane;
mod update;
mod plugin;
mod record;
mod refcard;
mod search;
mod keyring;
mod oidc;
mod secret_cli;
mod secrets;
mod settings;
mod shell;
mod stage;
mod state;
mod work;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use state::{Config, Saved, TabRecord};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

static RESTART: AtomicBool = AtomicBool::new(false);
use std::time::Duration;
use vte::prelude::*;

const APP_ID: &str = "io.github.codey";

fn app_id() -> String {
    std::env::var("CODEY_APP_ID").unwrap_or_else(|_| APP_ID.to_string())
}
const TAB_DRAG_PREFIX: &str = "codey-tab:";
const PALETTE: [&str; 16] = [
    "#1d1f21", "#cc6666", "#b5bd68", "#f0c674", "#81a2be", "#b294bb", "#8abeb7", "#c5c8c6",
    "#666666", "#d54e53", "#b9ca4a", "#e7c547", "#7aa6da", "#c397d8", "#70c0b1", "#eaeaea",
];

struct Tab {
    uid: String,
    page: adw::TabPage,
    term: vte::Terminal,
    paned: gtk::Paned,
    pid: Cell<i32>,
    running: Cell<bool>,
    record: RefCell<TabRecord>,
    was_busy: Cell<bool>,
    web: RefCell<Option<webkit::WebView>>,
    web_ready: Cell<bool>,
    web_token: String,
    js_queue: RefCell<Vec<String>>,
    store: RefCell<Option<stage::Store>>,
    notes: RefCell<Vec<String>>,
    prompt_dirty: Cell<bool>,
    js_errors: RefCell<Vec<String>>,
    linked: RefCell<Option<(String, String)>>,
    hooks_seen: Cell<bool>,
    /// (sessions-file id, hook id) known to be a continuation, not a mismatch.
    continued: RefCell<Option<(String, String)>>,
    started: Cell<std::time::Instant>,
    /// Retries left for "claude: command not found" (status 127), which happens
    /// while Claude Code updates itself and its binary is briefly missing.
    missing_retries: Cell<u8>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    overlay: gtk::Overlay,
    panel_buttons: Vec<(float::Panel, gtk::Button)>,
    diff: diff::DiffState,
    files: files::FilesState,
    shell: shell::ShellState,
    secrets: secrets::SecretsState,
    popup: RefCell<Option<float::Popup>>,
    toasts: RefCell<Option<webkit::WebView>>,
    toasts_ready: Cell<bool>,
    toast_height: Cell<i32>,
    toast_queue: RefCell<Vec<String>>,
    /// Plug-in badges as (text, reference), shown after the tab's name.
    badges: RefCell<Vec<(String, String)>>,
}

/// One codey window. Tabs move between windows by dragging them (AdwTabView
/// transfers the page with its terminal and stage); the tabs themselves live in
/// `App::tabs`.
struct Win {
    window: adw::ApplicationWindow,
    view: adw::TabView,
    quiet_button: gtk::ToggleButton,
    restart_banner: adw::Banner,
    doctor_banner: adw::Banner,
    pointer: cursor::Pointer,
    caption: gtk::Label,
    badges: gtk::Box,
}

struct App {
    gapp: adw::Application,
    windows: RefCell<Vec<Rc<Win>>>,
    tabs: RefCell<Vec<Rc<Tab>>>,
    config: RefCell<Config>,
    quitting: Cell<bool>,
    shutting_down: Cell<bool>,
    restoring: Cell<bool>,
    last_saved: RefCell<Saved>,
    font_scale: Cell<f64>,
    stage_uri: String,
    files_uri: String,
    socket: RefCell<Option<gio::SocketService>>,
    recorder: RefCell<Option<record::Recorder>>,
    web_session: RefCell<Option<webkit::NetworkSession>>,
    pending_asks: RefCell<HashMap<u64, pane::PendingAsk>>,
    pending_sorts: RefCell<HashMap<u64, pane::PendingSort>>,
    ask_seq: Cell<u64>,
    tab_seq: Cell<u64>,
    toast_uri: String,
    syncing_button: Cell<bool>,
    stage_total: Cell<u64>,
    restart_from: RefCell<Option<String>>,
    findings: RefCell<Vec<doctor::Finding>>,
    runtime_findings: RefCell<Vec<doctor::Finding>>,
    plugins: RefCell<Rc<Vec<plugin::Plugin>>>,
    plugins_loaded: Cell<bool>,
    plugins_generation: Cell<u64>,
    update: RefCell<Option<update::Release>>,
    update_checking: Cell<bool>,
    menu_buttons: RefCell<Vec<glib::WeakRef<gtk::MenuButton>>>,
    instructions_waiting: RefCell<Vec<gio::SocketConnection>>,
    ref_terms: RefCell<Vec<glib::WeakRef<vte::Terminal>>>,
    badges_running: Cell<bool>,
    badge_timer: RefCell<Option<glib::SourceId>>,
    /// (repository, branch, plug-in) -> (when to ask again, badge).
    work_cache: RefCell<work::WorkCache>,
    badge_cache: RefCell<HashMap<(String, String, String), (std::time::Instant, Option<(String, String)>)>>,
}

pub(crate) fn shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into())
}

fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

fn rgba(hex: &str) -> gdk::RGBA {
    gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK)
}

fn title_for(record: &TabRecord) -> String {
    record.name.clone().unwrap_or_else(|| "claude".into())
}

impl App {
    fn tab_for_page(&self, page: &adw::TabPage) -> Option<Rc<Tab>> {
        self.tabs.borrow().iter().find(|t| &t.page == page).cloned()
    }

    fn wins(&self) -> Vec<Rc<Win>> {
        self.windows.borrow().clone()
    }

    /// The focused window, else the first one.
    fn active_win(&self) -> Option<Rc<Win>> {
        let wins = self.wins();
        let active = self.gapp.active_window();
        wins.iter()
            .find(|w| active.as_ref() == Some(w.window.upcast_ref()))
            .cloned()
            .or_else(|| wins.first().cloned())
    }

    fn win_of(&self, page: &adw::TabPage) -> Option<Rc<Win>> {
        self.wins()
            .into_iter()
            .find(|w| (0..w.view.n_pages()).any(|i| &w.view.nth_page(i) == page))
    }

    fn win_of_view(&self, view: &adw::TabView) -> Option<Rc<Win>> {
        self.wins().into_iter().find(|w| &w.view == view)
    }

    fn is_selected(&self, tab: &Tab) -> bool {
        self.win_of(&tab.page)
            .is_some_and(|w| w.view.selected_page().as_ref() == Some(&tab.page))
    }

    /// Switch to a tab and bring its window forward.
    fn select(&self, tab: &Tab) {
        if let Some(w) = self.win_of(&tab.page) {
            w.view.set_selected_page(&tab.page);
            w.window.present();
        }
    }

    fn present(&self) {
        if let Some(w) = self.active_win() {
            w.window.present();
        }
    }

    fn close_tab(&self, tab: &Tab) {
        if let Some(w) = self.win_of(&tab.page) {
            w.view.close_page(&tab.page);
        }
    }

    fn current_tab(&self) -> Option<Rc<Tab>> {
        self.active_win()?
            .view
            .selected_page()
            .and_then(|p| self.tab_for_page(&p))
    }

    fn current_cwd(&self) -> String {
        self.current_tab()
            .map(|t| t.record.borrow().cwd.clone())
            .unwrap_or_else(state::home_dir)
    }

    fn ending(&self) -> bool {
        self.quitting.get() || self.shutting_down.get() || state::system_stopping()
    }

    fn spawn(&self, tab: &Rc<Tab>) {
        let record = tab.record.borrow().clone();
        if let Some(pids) = record
            .session_id
            .as_deref()
            .and_then(|id| claude::running_elsewhere(&claude::live_sessions(), id))
        {
            tab.running.set(false);
            tab.term.feed(
                format!(
                    "\x1b[2m[this session is already running in another terminal (claude pid {}). Close it there, then press Ctrl+Shift+R]\x1b[0m\r\n",
                    pids[0]
                )
                .as_bytes(),
            );
            tab.page
                .set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
            return;
        }
        let mut cmd = vec!["exec".to_string(), "claude".to_string()];
        cmd.extend(record.args.iter().cloned());
        let exe = exe_path().to_string_lossy().into_owned();
        let socket = ipc::socket_path().to_string_lossy().into_owned();
        let mcp = serde_json::json!({ "mcpServers": { "codey": {
            "command": exe, "args": ["mcp"], "env": { "CODEY_TAB": tab.uid, "CODEY_SOCKET": socket }
        } } });
        cmd.push("--mcp-config".into());
        cmd.push(mcp.to_string());
        let hook = |event: &str| {
            let mut h = serde_json::json!({ "hooks": [{ "type": "command", "command": format!("{} hook {event}", quote(&exe)), "timeout": 5 }] });
            match event {
                "PostToolUse" => h["matcher"] = format!("{}|Bash", diff::EDIT_TOOLS.join("|")).into(),
                "PreToolUse" | "PostToolUseFailure" => h["matcher"] = "Bash".into(),
                _ => {}
            }
            serde_json::json!([h])
        };
        let hooks: serde_json::Map<String, serde_json::Value> = [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "Stop",
            "StopFailure",
            "Notification",
            "SessionEnd",
        ]
        .into_iter()
        .map(|e| (e.to_string(), hook(e)))
        .collect();
        cmd.push("--settings".into());
        cmd.push(serde_json::json!({ "hooks": hooks }).to_string());
        let resumable = |id: &str| match record.transcript.as_deref() {
            Some(t) if std::path::Path::new(t).is_file() => true,
            _ => claude::has_transcript(id),
        };
        if let Some(id) = record.session_id.as_deref().filter(|id| resumable(id)) {
            cmd.push("--resume".into());
            cmd.push(claude::latest_continuation(id));
        }
        let pending = tab.record.borrow_mut().pending_note.take();
        if let Some(note) = pending {
            cmd.push(note);
        }
        let line: Vec<String> = cmd.iter().map(|a| quote(a)).collect();
        let sh = shell();
        let script = line.join(" ");
        let argv = [sh.as_str(), "-ic", script.as_str()];
        let env_tab = format!("CODEY_TAB={}", tab.uid);
        let env_socket = format!("CODEY_SOCKET={socket}");
        let mut envv = vec![env_tab.as_str(), env_socket.as_str()];
        envv.extend(record.env.iter().map(String::as_str));
        let cwd = if std::path::Path::new(&record.cwd).is_dir() {
            record.cwd.clone()
        } else {
            state::home_dir()
        };
        tab.running.set(true);
        tab.hooks_seen.set(false);
        tab.started.set(std::time::Instant::now());
        let weak_tab = Rc::downgrade(tab);
        tab.term.spawn_async(
            vte::PtyFlags::DEFAULT,
            Some(&cwd),
            &argv,
            &envv,
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            move |res| match res {
                Ok(pid) => {
                    if let Some(t) = weak_tab.upgrade() {
                        t.pid.set(pid.0);
                    }
                }
                Err(e) => eprintln!("codey: spawn failed: {e}"),
            },
        );
    }

    fn restart(&self, tab: &Rc<Tab>) {
        if tab.running.get() {
            return;
        }
        tab.term.reset(true, true);
        self.retitle(tab);
        tab.page.set_indicator_icon(None::<&gio::Icon>);
        self.spawn(tab);
    }

    fn style_term(&self, term: &vte::Terminal) {
        term.set_font(Some(&gtk::pango::FontDescription::from_string(
            &self.config.borrow().font,
        )));
        term.set_font_scale(self.font_scale.get());
        term.set_scrollback_lines(self.config.borrow().scrollback_lines);
        term.set_scroll_on_keystroke(true);
        term.set_scroll_on_output(false);
        term.set_mouse_autohide(true);
        term.set_audible_bell(false);
        term.set_hexpand(true);
        term.set_vexpand(true);
        let palette: Vec<gdk::RGBA> = PALETTE.iter().map(|c| rgba(c)).collect();
        let palette_refs: Vec<&gdk::RGBA> = palette.iter().collect();
        term.set_colors(
            Some(&rgba("#e6e6e6")),
            Some(&rgba("#282c34")),
            &palette_refs,
        );
    }

    fn open_tab(self: &Rc<Self>, record: TabRecord, select: bool) -> Rc<Tab> {
        let win = self.active_win().expect("codey has a window");
        self.open_tab_in(&win, record, select)
    }

    fn open_tab_in(self: &Rc<Self>, win: &Rc<Win>, record: TabRecord, select: bool) -> Rc<Tab> {
        let term = vte::Terminal::new();
        self.style_term(&term);

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&term)
            .build();

        let gaps = gapview::GapView::new(&scrolled, &term);
        gaps.set_gaps(self.config.borrow().inline_gaps);
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            .start_child(&gaps)
            .resize_start_child(true)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .wide_handle(true)
            .build();
        paned.set_hexpand(true);
        let strip = gtk::Box::new(gtk::Orientation::Vertical, 2);
        strip.add_css_class("codey-panel-strip");
        let panel_buttons: Vec<(float::Panel, gtk::Button)> = float::Panel::ALL
            .into_iter()
            .map(|panel| {
                let (icon, tip) = match panel {
                    float::Panel::Stage => ("codey-stage-symbolic", "Stage (Ctrl+Shift+P)"),
                    float::Panel::Files => ("folder-symbolic", "Files and changes (Ctrl+Shift+E, Ctrl+Shift+D)"),
                    float::Panel::Terminal => ("codey-terminal-symbolic", "Terminal (Ctrl+`)"),
                    float::Panel::Secrets => ("codey-secrets-symbolic", "Secrets"),
                };
                let button = gtk::Button::builder().icon_name(icon).tooltip_text(tip).build();
                button.add_css_class("flat");
                button.add_css_class("codey-panel-button");
                strip.append(&button);
                (panel, button)
            })
            .collect();
        let overlay = gtk::Overlay::builder().child(&paned).hexpand(true).build();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        row.append(&overlay);
        row.append(&strip);
        let page = win.view.append(&row);
        page.set_title(&title_for(&record));
        page.set_tooltip(&record.cwd);

        let seq = self.tab_seq.get() + 1;
        self.tab_seq.set(seq);
        let tab = Rc::new(Tab {
            uid: format!("{}-{seq}", std::process::id()),
            page: page.clone(),
            term: term.clone(),
            paned,
            overlay,
            panel_buttons: panel_buttons.clone(),
            diff: diff::DiffState::default(),
            files: files::FilesState::default(),
            shell: shell::ShellState::default(),
            secrets: secrets::SecretsState::default(),
            popup: RefCell::new(None),
            toasts: RefCell::new(None),
            toasts_ready: Cell::new(false),
            toast_height: Cell::new(0),
            toast_queue: RefCell::new(Vec::new()),
            badges: RefCell::new(Vec::new()),
            pid: Cell::new(0),
            running: Cell::new(false),
            record: RefCell::new(record),
            was_busy: Cell::new(false),
            web: RefCell::new(None),
            web_ready: Cell::new(false),
            web_token: stage::new_key(),
            js_queue: RefCell::new(Vec::new()),
            store: RefCell::new(None),
            notes: RefCell::new(Vec::new()),
            prompt_dirty: Cell::new(false),
            js_errors: RefCell::new(Vec::new()),
            linked: RefCell::new(None),
            hooks_seen: Cell::new(false),
            continued: RefCell::new(None),
            started: Cell::new(std::time::Instant::now()),
            missing_retries: Cell::new(3),
            monitors: RefCell::new(Vec::new()),
        });
        self.tabs.borrow_mut().push(tab.clone());
        self.load_store(&tab);
        self.attach_refs(&tab.term, &tab);
        if !self.plugins.borrow().is_empty() {
            self.refresh_badges();
        }
        {
            let weak_tab = Rc::downgrade(&tab);
            let weak_app = Rc::downgrade(self);
            let resolve_tab = weak_tab.clone();
            let cwd_tab = weak_tab.clone();
            let (code_app, code_tab) = (weak_app.clone(), weak_tab.clone());
            gaps.connect(
                Box::new(move |n| {
                    let tab = resolve_tab.upgrade()?;
                    let store = tab.store.borrow();
                    let e = store.as_ref()?.entries.iter().find(|e| e.n == n && !e.expired)?;
                    Some(gapview::Item {
                        id: e.id,
                        kind: e.kind.clone(),
                        file: e.file.clone(),
                        thumb: e.thumb.clone(),
                        version: (e.version, e.thumb_version),
                    })
                }),
                Box::new(move |id| {
                    if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                        app.stage_open(&tab, id);
                    }
                }),
                Box::new(move || cwd_tab.upgrade().map(|t| t.record.borrow().cwd.clone()).unwrap_or_default()),
                Box::new(move |code| {
                    let (Some(app), Some(tab)) = (code_app.upgrade(), code_tab.upgrade()) else { return };
                    let path = code.resolve(&tab.record.borrow().cwd.clone());
                    if let Err(e) = app.files_open(&tab, &path, code.line, code.end, code.note.as_deref(), None) {
                        eprintln!("codey: {e}");
                    }
                }),
            );
        }
        for (panel, button) in &panel_buttons {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            let panel = *panel;
            button.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.toggle_panel(&tab, panel);
                }
            });
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            let click = gtk::GestureClick::new();
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed(move |_, _, _, _| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.dismiss_slide(&tab);
                }
            });
            tab.term.add_controller(click);
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(&tab);
            tab.paned.connect_position_notify(move |paned| {
                let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
                let Some(panel) = app.pinned(&tab) else { return };
                if paned.width() <= 0 {
                    return;
                }
                let w = paned.width() - paned.position();
                if w > 200 && tab.record.borrow().panel_widths.get(panel.name()) != Some(&w) {
                    tab.record.borrow_mut().panel_widths.insert(panel.name().into(), w);
                }
            });
        }
        self.attach_slide_resize(&tab);
        if let Some(panel) = self.pinned(&tab) {
            self.show_pane(&tab, panel);
        }
        self.diff_refresh(&tab);
        self.spawn(&tab);

        let app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(&tab);
        term.connect_child_exited(move |term, status| {
            let (Some(app), Some(tab)) = (app.upgrade(), weak_tab.upgrade()) else { return };
            tab.running.set(false);
            tab.pid.set(0);
            tab.page.set_loading(false);
            if app.ending() {
                return;
            }
            let not_found = status == 127 << 8 || status == 127;
            if not_found
                && tab.started.get().elapsed() < Duration::from_secs(10)
                && tab.missing_retries.get() > 0
            {
                tab.missing_retries.set(tab.missing_retries.get() - 1);
                term.feed(b"\r\n\x1b[2m[claude was not found, probably mid-update; retrying in 3 s]\x1b[0m\r\n");
                let weak_app = Rc::downgrade(&app);
                let weak_tab = Rc::downgrade(&tab);
                glib::timeout_add_local_once(Duration::from_secs(3), move || {
                    if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                        app.restart(&tab);
                    }
                });
                return;
            }
            if status == 0 {
                app.close_tab(&tab);
            } else {
                term.feed(format!("\r\n\x1b[2m[claude ended (status {status}). Ctrl+Shift+R restarts it, Ctrl+Shift+W closes the tab]\x1b[0m\r\n").as_bytes());
                tab.page.set_indicator_icon(Some(&gio::ThemedIcon::new("dialog-warning-symbolic")));
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let term_for_keys = term.clone();
        let weak_tab = Rc::downgrade(&tab);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter);
            let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let shift_enter = enter && shift && !ctrl;
            if let Some(tab) = weak_tab.upgrade() {
                if (enter && !shift)
                    || (ctrl
                        && matches!(key, gdk::Key::c | gdk::Key::C | gdk::Key::u | gdk::Key::U))
                {
                    tab.prompt_dirty.set(false);
                } else if shift_enter
                    || (!ctrl && key.to_unicode().is_some_and(|c| !c.is_control()))
                {
                    tab.prompt_dirty.set(true);
                }
            }
            if shift_enter {
                term_for_keys.feed_child(b"\x1b\r");
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        term.add_controller(keys);

        if select {
            win.view.set_selected_page(&page);
            term.grab_focus();
        }
        tab
    }

    fn snapshot(&self) -> Saved {
        let mut tabs = Vec::new();
        let mut selected = 0;
        let mut windows = Vec::new();
        let active = self.active_win();
        for w in self.wins() {
            let start = tabs.len();
            let mut sel = 0;
            let current = w.view.selected_page();
            for i in 0..w.view.n_pages() {
                let page = w.view.nth_page(i);
                let Some(t) = self.tab_for_page(&page).filter(|t| !t.record.borrow().demo) else {
                    continue;
                };
                if Some(&page) == current.as_ref() {
                    sel = tabs.len() - start;
                }
                tabs.push(t.record.borrow().clone());
            }
            if active.as_ref().is_some_and(|a| Rc::ptr_eq(a, &w)) {
                selected = start + sel;
            }
            windows.push(state::SavedWindow { tabs: tabs.len() - start, selected: sel });
        }
        if windows.len() < 2 {
            windows.clear();
        }
        Saved { tabs, selected, windows }
    }

    fn save_if_changed(&self) {
        if self.shutting_down.get() || self.restoring.get() {
            return;
        }
        let now = self.snapshot();
        if *self.last_saved.borrow() != now {
            state::save_with_history(&self.last_saved.borrow(), &now);
            *self.last_saved.borrow_mut() = now;
        }
    }

    fn poll(&self) {
        let keep: Vec<i32> = self
            .tabs
            .borrow()
            .iter()
            .map(|t| t.pid.get())
            .filter(|p| *p > 0)
            .collect();
        reap_strays(&keep);
        let sessions = claude::live_sessions();
        for tab in self.tabs.borrow().iter() {
            let pid = tab.pid.get();
            if pid == 0 {
                continue;
            }
            let live = sessions.get(&pid);
            if tab.hooks_seen.get() {
                let hook_session = tab.record.borrow().session_id.clone();
                if let Some(s) = live {
                    let continued = hook_session.as_deref().is_some_and(|h| {
                        let pair = (s.session_id.clone(), h.to_string());
                        if tab.continued.borrow().as_ref() == Some(&pair) {
                            return true;
                        }
                        let yes = claude::continued_in(&s.session_id, h);
                        if yes {
                            *tab.continued.borrow_mut() = Some(pair);
                        }
                        yes
                    });
                    if !continued && hook_session.as_deref().is_some_and(|h| h != s.session_id) {
                        self.runtime_finding(doctor::Finding::problem(
                            "hooks vs sessions files",
                            format!(
                                "tab \"{}\": codey had session {}, the sessions file for its claude (pid {pid}) says {}; corrected to the sessions file",
                                tab.page.title(),
                                hook_session.unwrap_or_default(),
                                s.session_id
                            ),
                        ));
                        let mut r = tab.record.borrow_mut();
                        r.session_id = Some(s.session_id.clone());
                        r.transcript = None;
                    }
                    if let Some(name) = &s.name {
                        tab.record.borrow_mut().name = Some(name.clone());
                    }
                }
                let r = tab.record.borrow();
                drop(r);
                self.retitle(tab);
                let r = tab.record.borrow();
                tab.page.set_tooltip(&format!(
                    "{}\n{}",
                    r.cwd,
                    r.session_id.as_deref().unwrap_or("")
                ));
            } else {
                if tab.running.get()
                    && tab.started.get().elapsed() > Duration::from_secs(20)
                    && live.is_some_and(|s| s.busy())
                {
                    self.runtime_finding(doctor::Finding::problem(
                        "hooks",
                        format!("tab \"{}\": \"{}\" is running a turn but no hook events arrived; codey falls back to the sessions files", tab.uid, tab.page.title()),
                    ));
                }
                let Some(s) = live else { continue };
                {
                    let mut r = tab.record.borrow_mut();
                    r.cwd = s.cwd.clone();
                    r.session_id = Some(s.session_id.clone());
                    r.name = s.name.clone();
                }
                self.retitle(tab);
                tab.page
                    .set_tooltip(&format!("{}\n{}", s.cwd, s.session_id));
                let busy = s.busy();
                tab.page.set_loading(busy);
                if tab.was_busy.get() && !busy && !self.is_selected(tab) {
                    tab.page.set_needs_attention(true);
                }
                tab.was_busy.set(busy);
            }
            self.link_session(tab);
            if !tab.was_busy.get() {
                self.deliver_notes(tab);
            }
        }
        self.save_if_changed();
        self.try_restart();
    }

    fn apply_hook(self: &Rc<Self>, tab: &Rc<Tab>, event: &str, data: &serde_json::Value) {
        if !tab.hooks_seen.get() {
            let marker = format!("tab \"{}\":", tab.uid);
            let before = self.runtime_findings.borrow().len();
            self.runtime_findings
                .borrow_mut()
                .retain(|f| !(f.area == "hooks" && f.detail.starts_with(&marker)));
            if self.runtime_findings.borrow().len() != before {
                self.update_doctor_banner();
            }
        }
        tab.hooks_seen.set(true);
        if matches!(event, "PostToolUse" | "PostToolUseFailure") {
            self.diff_edited(tab, data);
            return;
        }
        let field = |k: &str| data.get(k).and_then(|v| v.as_str()).map(str::to_string);
        {
            let mut r = tab.record.borrow_mut();
            if let Some(id) = field("session_id") {
                r.session_id = Some(id);
            }
            if let Some(t) = field("transcript_path") {
                r.transcript = Some(t);
            }
            if event == "SessionStart"
                && field("source").is_none_or(|s| s == "startup")
                && let Some(cwd) = field("cwd")
            {
                r.cwd = cwd;
            }
        }
        let selected = self.is_selected(tab);
        let busy = match event {
            "UserPromptSubmit" => true,
            "Notification" => {
                if !selected {
                    tab.page.set_needs_attention(true);
                }
                tab.was_busy.get()
            }
            "Stop" | "StopFailure" => {
                if tab.was_busy.get() && !selected {
                    tab.page.set_needs_attention(true);
                }
                false
            }
            _ => false,
        };
        tab.was_busy.set(busy);
        tab.page.set_loading(busy && event != "Notification");
        self.link_session(tab);
        self.save_if_changed();
        if !busy {
            self.deliver_notes(tab);
        }
        if matches!(event, "SessionStart" | "Stop" | "StopFailure") {
            self.diff_refresh(tab);
            self.files_refresh(tab);
        }
        self.try_restart();
    }

    fn runtime_finding(&self, finding: doctor::Finding) {
        let mut list = self.runtime_findings.borrow_mut();
        if list.contains(&finding) {
            return;
        }
        eprintln!("codey doctor: {}: {}", finding.area, finding.detail);
        list.push(finding);
        drop(list);
        self.update_doctor_banner();
    }

    fn all_findings(&self) -> Vec<doctor::Finding> {
        let mut all = self.findings.borrow().clone();
        all.extend(self.runtime_findings.borrow().iter().cloned());
        all.extend(self.plugin_findings());
        all
    }

    fn update_doctor_banner(&self) {
        let problems = self.all_findings().iter().filter(|f| !f.ok).count();
        let title = format!(
            "codey's checks of Claude Code's internals found {problems} problem{}. Some features may not work.",
            if problems == 1 { "" } else { "s" }
        );
        for w in self.wins() {
            w.doctor_banner.set_title(&title);
            w.doctor_banner.set_revealed(problems > 0);
        }
    }

    fn show_doctor_details(&self) {
        let dialog = adw::AlertDialog::new(
            Some("codey doctor"),
            Some(&doctor::report(&self.all_findings())),
        );
        dialog.add_response("copy", "Copy");
        dialog.add_response("close", "Close");
        dialog.set_default_response(Some("close"));
        dialog.set_close_response("close");
        let Some(win) = self.active_win() else { return };
        let window = win.window.clone();
        dialog.connect_response(Some("copy"), move |d, _| {
            window.clipboard().set_text(&d.body());
        });
        dialog.present(Some(&win.window));
    }

    fn run_static_checks(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future_seconds(30).await;
            let Ok(findings) = gio::spawn_blocking(doctor::static_checks).await else {
                return;
            };
            let Some(app) = weak.upgrade() else { return };
            for f in findings.iter().filter(|f| !f.ok) {
                eprintln!("codey doctor: {}: {}", f.area, f.detail);
            }
            *app.findings.borrow_mut() = findings;
            app.update_doctor_banner();
        });
    }

    fn open_session(self: &Rc<Self>, session_id: &str) -> Result<(), String> {
        let existing = self
            .tabs
            .borrow()
            .iter()
            .find(|t| t.record.borrow().session_id.as_deref() == Some(session_id))
            .cloned();
        match existing {
            Some(t) => {
                self.select(&t);
                return Ok(());
            }
            None => {
                if let Some(pids) = claude::running_elsewhere(&claude::live_sessions(), session_id)
                {
                    return Err(format!(
                        "session {session_id} is already running in another terminal (claude pid {}); close it there first",
                        pids[0]
                    ));
                }
                let info = claude::transcript(session_id);
                let mut record = TabRecord::new(
                    info.as_ref().and_then(|i| i.cwd.clone()).unwrap_or_else(state::home_dir),
                    self.config.borrow().claude_args.clone(),
                );
                record.session_id = Some(session_id.to_string());
                record.name = info.and_then(|i| i.title);
                record.media = stage::find_by_session(session_id);
                self.open_tab(record, true);
            }
        }
        self.present();
        Ok(())
    }

    fn new_session(self: &Rc<Self>, cwd: String) {
        self.open_tab(TabRecord::new(cwd, self.config.borrow().claude_args.clone()), true);
        self.present();
    }

    /// A tab's page was closed: stop its claude and drop it.
    fn forget_tab(&self, page: &adw::TabPage) {
        let closed: Vec<Rc<Tab>> = self.tabs.borrow().iter().filter(|t| &t.page == page).cloned().collect();
        for tab in &closed {
            let pid = tab.pid.get();
            if pid > 0 {
                unsafe { libc::kill(pid, libc::SIGTERM) };
                glib::timeout_add_local_once(Duration::from_secs(3), move || {
                    if std::fs::read_to_string(format!("/proc/{pid}/stat"))
                        .ok()
                        .and_then(|s| s.rfind(')').and_then(|i| s[i + 2..].chars().next()))
                        .is_some_and(|state| state != 'Z')
                    {
                        unsafe { libc::kill(pid, libc::SIGKILL) };
                    }
                });
            }
            self.cancel_asks(&tab.uid);
            if !self.quitting.get()
                && let Some(key) = tab.record.borrow().media.clone()
            {
                stage::mark_orphaned(&key);
            }
        }
        self.tabs.borrow_mut().retain(|t| &t.page != page);
        if !self.quitting.get() {
            self.save_if_changed();
        }
    }

    /// Close every window shortly (so a banner can show) and end the app;
    /// tabs stay saved for the next start.
    fn quit_all_later(&self) {
        self.quitting.set(true);
        let windows: Vec<adw::ApplicationWindow> = self.wins().iter().map(|w| w.window.clone()).collect();
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            for w in windows {
                w.close();
            }
        });
    }

    /// The terminal with keyboard focus (the terminal panel's shell, say), or
    /// the current tab's Claude terminal.
    fn focused_term(&self) -> Option<vte::Terminal> {
        let focused = self.active_win().and_then(|w| gtk::prelude::RootExt::focus(&w.window));
        focused
            .and_then(|f| f.downcast::<vte::Terminal>().ok())
            .or_else(|| self.current_tab().map(|t| t.term.clone()))
    }

    fn apply_config(&self, config: Config) {
        *self.config.borrow_mut() = config;
        for t in self.tabs.borrow().iter() {
            self.style_term(&t.term);
        }
    }

    fn zoom(&self, scale: f64) {
        let scale = scale.clamp(0.5, 3.0);
        self.font_scale.set(scale);
        for t in self.tabs.borrow().iter() {
            t.term.set_font_scale(scale);
            self.shell_zoom(t, scale);
        }
    }
}

fn watch_for_shutdown(app: &Rc<App>) {
    let weak = Rc::downgrade(app);
    gio::bus_get(
        gio::BusType::System,
        None::<&gio::Cancellable>,
        move |bus| {
            let Ok(bus) = bus else { return };
            let subscription = bus.subscribe_to_signal(
                Some("org.freedesktop.login1"),
                Some("org.freedesktop.login1.Manager"),
                Some("PrepareForShutdown"),
                Some("/org/freedesktop/login1"),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if signal.parameters.child_value(0).get::<bool>() == Some(true)
                        && let Some(app) = weak.upgrade()
                    {
                        app.shutting_down.set(true);
                    }
                },
            );
            std::mem::forget(subscription);
        },
    );
}

fn add_action(app: &Rc<App>, window: &adw::ApplicationWindow, name: &str, f: impl Fn(&Rc<App>) + 'static) {
    let action = gio::SimpleAction::new(name, None);
    let weak = Rc::downgrade(app);
    action.connect_activate(move |_, _| {
        if let Some(app) = weak.upgrade() {
            f(&app);
        }
    });
    window.add_action(&action);
}

fn build(gapp: &adw::Application) -> Rc<App> {
    gst::avoid_nvidia_decoders();
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::Default);
    gtk::Window::set_default_icon_name(APP_ID);

    pane::open_sandbox();
    let app = Rc::new(App {
        gapp: gapp.clone(),
        windows: RefCell::new(Vec::new()),
        tabs: RefCell::new(Vec::new()),
        config: RefCell::new(state::load_config()),
        quitting: Cell::new(false),
        shutting_down: Cell::new(false),
        restoring: Cell::new(true),
        last_saved: RefCell::new(Saved::default()),
        font_scale: Cell::new(1.0),
        stage_uri: pane::install_stage_page(),
        files_uri: files::install_page(),
        socket: RefCell::new(None),
        recorder: RefCell::new(None),
        web_session: RefCell::new(None),
        pending_asks: RefCell::new(HashMap::new()),
        pending_sorts: RefCell::new(HashMap::new()),
        ask_seq: Cell::new(0),
        tab_seq: Cell::new(0),
        toast_uri: float::install_toast_page(),
        syncing_button: Cell::new(false),
        stage_total: Cell::new(0),
        restart_from: RefCell::new(None),
        findings: RefCell::new(Vec::new()),
        runtime_findings: RefCell::new(Vec::new()),
        plugins: RefCell::new(Rc::new(Vec::new())),
        plugins_loaded: Cell::new(false),
        plugins_generation: Cell::new(0),
        update: RefCell::new(None),
        update_checking: Cell::new(false),
        menu_buttons: RefCell::new(Vec::new()),
        instructions_waiting: RefCell::new(Vec::new()),
        ref_terms: RefCell::new(Vec::new()),
        badges_running: Cell::new(false),
        badge_timer: RefCell::new(None),
        badge_cache: RefCell::new(HashMap::new()),
        work_cache: RefCell::new(HashMap::new()),
    });
    if let Some(display) = gdk::Display::default() {
        menu::install_css(&display);
        install_icons(&display);
    }
    appmenu::set_accels(gapp);
    app.start_socket();
    app.load_plugins();
    app.start_update_checks();
    app.register_file_scheme();
    watch_for_shutdown(&app);

    let saved = state::load();
    *app.last_saved.borrow_mut() = saved.clone();
    let layout = if saved.windows.iter().map(|w| w.tabs).sum::<usize>() == saved.tabs.len()
        && !saved.windows.is_empty()
    {
        saved.windows.clone()
    } else {
        vec![state::SavedWindow { tabs: saved.tabs.len(), selected: saved.selected }]
    };
    let mut records = saved.tabs.iter().cloned();
    for slot in &layout {
        let win = make_window(&app, None);
        let tabs: Vec<Rc<Tab>> = records
            .by_ref()
            .take(slot.tabs)
            .map(|r| app.open_tab_in(&win, r, false))
            .collect();
        if let Some(t) = tabs.get(slot.selected).or(tabs.first()) {
            win.view.set_selected_page(&t.page);
            t.term.grab_focus();
        }
    }
    if saved.tabs.is_empty() {
        let win = app.wins()[0].clone();
        app.open_tab_in(
            &win,
            TabRecord::new(app.config.borrow().new_tab_dir(), app.config.borrow().claude_args.clone()),
            true,
        );
    }

    app.restoring.set(false);
    app.stage_gc();
    app.run_static_checks();
    glib::spawn_future_local(async {
        let _ = gio::spawn_blocking(search::update_index).await;
    });

    let weak = Rc::downgrade(&app);
    glib::timeout_add_local(Duration::from_secs(1), move || match weak.upgrade() {
        Some(app) if !app.quitting.get() => {
            app.poll();
            glib::ControlFlow::Continue
        }
        _ => glib::ControlFlow::Break,
    });

    for w in app.wins() {
        w.window.present();
    }
    app
}

/// A codey window: header with the tab strip, banners, and the tab view.
/// `size` is the new window's size (a dragged-out tab takes its old window's).
fn make_window(app: &Rc<App>, size: Option<(i32, i32)>) -> Rc<Win> {
    let view = adw::TabView::new();
    let tab_bar = adw::TabBar::builder()
        .view(&view)
        .autohide(false)
        .expand_tabs(false)
        .build();

    let header = adw::HeaderBar::new();
    header.add_css_class("codey-header");
    let quiet_button = gtk::ToggleButton::builder()
        .icon_name("notifications-disabled-symbolic")
        .tooltip_text(float::quiet_hint(false))
        .build();
    header.set_show_start_title_buttons(false);
    header.set_show_end_title_buttons(false);
    tab_bar.add_css_class("codey-tabs");
    tab_bar.set_valign(gtk::Align::Fill);
    let tab_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tab_row.set_hexpand(true);
    tab_row.set_valign(gtk::Align::Fill);
    let side_end = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    side_end.add_css_class("codey-side");
    side_end.add_css_class("codey-side-end");
    let grip = gtk::Box::builder()
        .width_request(18)
        .height_request(22)
        .valign(gtk::Align::Center)
        .margin_start(8)
        .margin_end(6)
        .tooltip_text("Drag here to move the window")
        .build();
    grip.add_css_class("codey-grip");
    grip.set_cursor_from_name(Some("grab"));
    tab_row.append(&grip);
    let tab_fit = {
        let view = view.clone();
        let bar = tab_bar.clone();
        fitbox::FitBox::new(&tab_bar, move || {
            let tab = fitbox::first_by_css_name(bar.upcast_ref(), "tab");
            let natural = tab.map_or(menu::TAB_WIDTH, |t| t.measure(gtk::Orientation::Horizontal, -1).1);
            view.n_pages() * (menu::TAB_WIDTH - natural).max(0)
        })
    };
    let tab_frame = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tab_frame.add_css_class("codey-tabframe");
    tab_frame.set_overflow(gtk::Overflow::Hidden);
    tab_frame.set_hexpand(true);
    tab_frame.append(&tab_fit);
    tab_row.append(&tab_frame);
    view.connect_n_pages_notify(move |_| {
        let start = std::time::Instant::now();
        tab_fit.add_tick_callback(move |w, _| {
            w.queue_resize();
            if start.elapsed() < std::time::Duration::from_millis(500) {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    });
    let tab_actions = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    tab_actions.set_valign(gtk::Align::Center);
    tab_actions.set_margin_start(0);
    tab_actions.set_margin_end(2);
    tab_frame.append(&tab_actions);
    let tab_list = menu::tab_list(&view);
    tab_list.set_valign(gtk::Align::Center);
    tab_list.set_margin_start(6);
    tab_list.set_has_frame(false);
    tab_list.add_css_class("codey-tablist");
    let badges = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    badges.set_valign(gtk::Align::Center);
    side_end.append(&badges);
    side_end.append(&tab_list);
    quiet_button.set_valign(gtk::Align::Center);
    side_end.append(&quiet_button);
    let main_menu = app.menu_button();
    main_menu.set_valign(gtk::Align::Center);
    main_menu.set_has_frame(false);
    side_end.append(&main_menu);
    let controls = gtk::WindowControls::new(gtk::PackType::End);
    controls.set_margin_start(6);
    side_end.append(&controls);
    tab_row.append(&side_end);
    header.set_title_widget(Some(&tab_row));

    let restart_banner = adw::Banner::builder()
        .button_label("Cancel")
        .revealed(false)
        .build();
    let doctor_banner = adw::Banner::builder()
        .button_label("Details")
        .revealed(false)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&restart_banner);
    toolbar.add_top_bar(&doctor_banner);
    toolbar.set_content(Some(&view));

    let (width, height) = size.unwrap_or((1200, 800));
    let pointer = cursor::Pointer::new();
    let layers = gtk::Overlay::new();
    layers.set_child(Some(&toolbar));
    let caption = gtk::Label::new(None);
    caption.add_css_class("codey-caption");
    caption.set_halign(gtk::Align::Center);
    caption.set_valign(gtk::Align::End);
    caption.set_can_target(false);
    caption.set_wrap(true);
    caption.set_max_width_chars(70);
    caption.set_justify(gtk::Justification::Center);
    layers.add_overlay(&caption);
    layers.add_overlay(pointer.widget());
    let window = adw::ApplicationWindow::builder()
        .application(&app.gapp)
        .title("codey")
        .default_width(width)
        .default_height(height)
        .content(&layers)
        .build();

    let win = Rc::new(Win {
        window: window.clone(),
        view: view.clone(),
        quiet_button: quiet_button.clone(),
        restart_banner: restart_banner.clone(),
        doctor_banner: doctor_banner.clone(),
        pointer,
        caption,
        badges,
    });
    app.windows.borrow_mut().push(win.clone());

    let weak = Rc::downgrade(app);
    doctor_banner.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.show_doctor_details();
        }
    });
    let weak = Rc::downgrade(app);
    restart_banner.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            app.cancel_restart();
        }
    });
    let sessions_button = menu::build(app);
    tab_actions.prepend(&sessions_button);
    let sessions_action = gio::SimpleAction::new("sessions-menu", None);
    let sb = sessions_button.clone();
    sessions_action.connect_activate(move |_, _| sb.popup());
    window.add_action(&sessions_action);
    let tabs_action = gio::SimpleAction::new("tab-list", None);
    let tl = tab_list.clone();
    tabs_action.connect_activate(move |_, _| tl.popup());
    window.add_action(&tabs_action);
    let weak = Rc::downgrade(app);
    let weak_view = view.downgrade();
    quiet_button.connect_toggled(move |b| {
        b.set_tooltip_text(Some(float::quiet_hint(b.is_active())));
        if let (Some(app), Some(view)) = (weak.upgrade(), weak_view.upgrade())
            && !app.syncing_button.get()
            && let Some(t) = view.selected_page().and_then(|p| app.tab_for_page(&p))
        {
            t.record.borrow_mut().quiet = b.is_active();
            app.save_if_changed();
        }
    });

    add_action(app, &window, "new-tab", |app| {
        let record = TabRecord::new(app.config.borrow().new_tab_dir(), app.config.borrow().claude_args.clone());
        app.open_tab(record, true);
    });
    add_action(app, &window, "new-tab-in", |app| {
        let Some(win) = app.active_win() else { return };
        let dialog = gtk::FileDialog::builder()
            .title("New session in folder")
            .accept_label("Start session")
            .modal(true)
            .initial_folder(&gio::File::for_path(app.current_cwd()))
            .build();
        let weak = Rc::downgrade(app);
        dialog.select_folder(Some(&win.window), None::<&gio::Cancellable>, move |res| {
            let (Some(app), Ok(dir)) = (weak.upgrade(), res) else { return };
            if let Some(path) = dir.path() {
                app.new_session(path.to_string_lossy().into_owned());
            }
        });
    });
    add_action(app, &window, "close-tab", |app| {
        if let Some(t) = app.current_tab() {
            app.close_tab(&t);
        }
    });
    add_action(app, &window, "restart-tab", |app| {
        if let Some(t) = app.current_tab() {
            app.restart(&t);
        }
    });
    add_action(app, &window, "copy", |app| {
        if let Some(term) = app.focused_term() {
            term.copy_clipboard_format(vte::Format::Text);
        }
    });
    add_action(app, &window, "paste", |app| {
        let Some(term) = app.focused_term() else { return };
        if let Some(t) = app.current_tab()
            && t.term == term
        {
            t.prompt_dirty.set(true);
        }
        term.paste_clipboard();
    });
    add_action(app, &window, "toggle-stage", |app| {
        if let Some(t) = app.current_tab() {
            app.toggle_panel(&t, float::Panel::Stage);
        }
    });
    add_action(app, &window, "toggle-terminal", |app| {
        if let Some(t) = app.current_tab() {
            app.toggle_panel(&t, float::Panel::Terminal);
        }
    });
    add_action(app, &window, "toggle-files", |app| {
        if let Some(t) = app.current_tab() {
            app.files_toggle(&t, false);
        }
    });
    add_action(app, &window, "toggle-diff", |app| {
        if let Some(t) = app.current_tab() {
            app.files_toggle(&t, true);
        }
    });
    add_action(app, &window, "zoom-in", |app| app.zoom(app.font_scale.get() + 0.1));
    add_action(app, &window, "zoom-out", |app| app.zoom(app.font_scale.get() - 0.1));
    add_action(app, &window, "zoom-reset", |app| app.zoom(1.0));
    app.add_menu_actions(&window, &main_menu);

    let weak = Rc::downgrade(app);
    view.connect_close_page(move |view, page| {
        view.close_page_finish(page, true);
        if let Some(app) = weak.upgrade() {
            app.forget_tab(page);
        }
        glib::Propagation::Stop
    });

    // Dropping a tab outside every tab strip opens it in a new window.
    let weak = Rc::downgrade(app);
    let weak_window = window.downgrade();
    view.connect_create_window(move |_| {
        let app = weak.upgrade()?;
        let size = weak_window.upgrade().map(|w| (w.width(), w.height()));
        let win = make_window(&app, size);
        win.window.present();
        Some(win.view.clone())
    });

    // libadwaita only drags tabs out of a strip holding two or more, so a
    // window's only tab gets its own drag: drop it on another window's tab
    // area to move it there.
    let drag = gtk::DragSource::new();
    drag.set_actions(gdk::DragAction::MOVE);
    let only_one = |n: u32| if n == 1 { gtk::PropagationPhase::Capture } else { gtk::PropagationPhase::None };
    drag.set_propagation_phase(only_one(view.n_pages() as u32));
    {
        let drag = drag.clone();
        view.connect_n_pages_notify(move |view| drag.set_propagation_phase(only_one(view.n_pages() as u32)));
    }
    let weak = Rc::downgrade(app);
    let weak_view = view.downgrade();
    drag.connect_prepare(move |source, x, y| {
        let (app, view) = (weak.upgrade()?, weak_view.upgrade()?);
        if view.n_pages() != 1 || !source.widget().is_some_and(|bar| on_tab(&bar, x, y)) {
            return None;
        }
        let tab = app.tab_for_page(&view.nth_page(0))?;
        if let Some(w) = source.widget().and_then(|bar| fitbox::first_by_css_name(&bar, "tab")) {
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&w))), 0, 0);
        }
        Some(gdk::ContentProvider::for_value(&format!("{TAB_DRAG_PREFIX}{}", tab.uid).to_value()))
    });
    // Claim the press at once (except on the close button), so libadwaita's
    // reorder gesture can't take it before the drag passes its threshold.
    let claim = gtk::GestureDrag::new();
    claim.set_propagation_phase(drag.propagation_phase());
    claim.group_with(&drag);
    {
        let claim = claim.clone();
        view.connect_n_pages_notify(move |view| claim.set_propagation_phase(only_one(view.n_pages() as u32)));
    }
    claim.connect_drag_begin(|g, x, y| {
        if g.widget().is_some_and(|bar| on_tab(&bar, x, y)) {
            g.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    tab_bar.add_controller(drag);
    tab_bar.add_controller(claim);

    let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    let weak = Rc::downgrade(app);
    let weak_view = view.downgrade();
    drop.connect_drop(move |_, value, _, _| {
        let (Some(app), Some(view)) = (weak.upgrade(), weak_view.upgrade()) else { return false };
        let Some(uid) = value.get::<String>().ok().and_then(|v| v.strip_prefix(TAB_DRAG_PREFIX).map(str::to_string)) else {
            return false;
        };
        let Some(tab) = app.tab_by_uid(&uid) else { return false };
        let Some(from) = app.win_of(&tab.page) else { return false };
        if from.view == view {
            return false;
        }
        from.view.transfer_page(&tab.page, &view, view.n_pages());
        app.select(&tab);
        true
    });
    tab_frame.add_controller(drop);

    // A window whose last tab was closed or dragged away goes too; the last
    // window closing ends codey.
    let weak = Rc::downgrade(app);
    view.connect_page_detached(move |view, _, _| {
        let Some(app) = weak.upgrade() else { return };
        if view.n_pages() > 0 || app.quitting.get() {
            return;
        }
        let Some(win) = app.win_of_view(view) else { return };
        if app.wins().len() > 1 {
            app.windows.borrow_mut().retain(|w| !Rc::ptr_eq(w, &win));
            let window = win.window.clone();
            glib::idle_add_local_once(move || window.close());
            app.save_if_changed();
        } else {
            win.window.close();
        }
    });

    let weak = Rc::downgrade(app);
    view.connect_page_attached(move |_, page, _| {
        if let Some(app) = weak.upgrade() {
            if let Some(t) = app.tab_for_page(page) {
                t.term.grab_focus();
            }
            app.sync_quiet_button();
            app.save_if_changed();
        }
    });

    let weak = Rc::downgrade(app);
    view.connect_selected_page_notify(move |view| {
        if let (Some(app), Some(page)) = (weak.upgrade(), view.selected_page()) {
            page.set_needs_attention(false);
            if let Some(t) = app.tab_for_page(&page) {
                t.term.grab_focus();
            }
            app.sync_quiet_button();
            app.sync_badges();
            app.save_if_changed();
        }
    });

    // Closing the last window quits (tabs stay saved for the next start);
    // closing another window closes its tabs.
    let weak = Rc::downgrade(app);
    window.connect_close_request(move |window| {
        let Some(app) = weak.upgrade() else { return glib::Propagation::Proceed };
        if app.quitting.get() {
            return glib::Propagation::Proceed;
        }
        let Some(win) = app.wins().into_iter().find(|w| &w.window == window) else {
            return glib::Propagation::Proceed;
        };
        if app.wins().len() == 1 {
            app.poll();
            app.quitting.set(true);
            return glib::Propagation::Proceed;
        }
        app.windows.borrow_mut().retain(|w| !Rc::ptr_eq(w, &win));
        let pages: Vec<adw::TabPage> = (0..win.view.n_pages()).map(|i| win.view.nth_page(i)).collect();
        for page in pages {
            win.view.close_page(&page);
        }
        app.save_if_changed();
        glib::Propagation::Proceed
    });

    app.update_doctor_banner();
    win
}

/// Whether a point in the tab bar is on a tab, but not on its close button.
fn on_tab(bar: &gtk::Widget, x: f64, y: f64) -> bool {
    let mut w = bar.pick(x, y, gtk::PickFlags::DEFAULT);
    let mut tab = false;
    while let Some(widget) = w {
        if &widget == bar {
            break;
        }
        match widget.css_name().as_str() {
            "button" => return false,
            "tab" => tab = true,
            _ => {}
        }
        w = widget.parent();
    }
    tab
}

fn install_icons(display: &gdk::Display) {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(state::home_dir()).join(".local/state"))
        .join("codey/icons");
    let dir = base.join("hicolor/scalable/apps");
    let _ = std::fs::create_dir_all(&dir);
    for (name, svg) in [
        ("codey-stage-symbolic.svg", include_str!("../assets/icon/codey-stage-symbolic.svg")),
        ("codey-terminal-symbolic.svg", include_str!("../assets/icon/codey-terminal-symbolic.svg")),
        ("codey-secrets-symbolic.svg", include_str!("../assets/icon/codey-secrets-symbolic.svg")),
        ("codey-pin-symbolic.svg", include_str!("../assets/icon/codey-pin-symbolic.svg")),
        ("codey-pin-on-symbolic.svg", include_str!("../assets/icon/codey-pin-on-symbolic.svg")),
    ] {
        let _ = std::fs::write(dir.join(name), svg);
    }
    gtk::IconTheme::for_display(display).add_search_path(&base);
}

fn reap_strays(keep: &[i32]) {
    let me = std::process::id() as i32;
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return;
    };
    for pid in dir
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
    {
        if keep.contains(&pid) {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some(rest) = stat.rfind(')').map(|i| &stat[i + 2..]) else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        let state = fields.next();
        let ppid = fields.next().and_then(|p| p.parse::<i32>().ok());
        if state == Some("Z") && ppid == Some(me) {
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
        }
    }
}

fn drop_inherited_claude_env() {
    let inherited: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| {
            k == "CLAUDECODE"
                || k.starts_with("CLAUDE_CODE_")
                || k == "CLAUDE_PID"
                || k == "CLAUDE_EFFORT"
        })
        .collect();
    for key in inherited {
        unsafe { std::env::remove_var(key) };
    }
}

#[derive(serde::Serialize)]
struct OpenTab {
    session_id: Option<String>,
    title: String,
    cwd: String,
    status: String,
    attention: bool,
    selected: bool,
    elsewhere_pids: Option<Vec<i32>>,
}

#[derive(serde::Serialize)]
struct Recent {
    #[serde(flatten)]
    transcript: claude::Transcript,
    elsewhere_pids: Option<Vec<i32>>,
}

#[derive(serde::Serialize)]
struct Listing {
    codey_running: bool,
    open: Vec<OpenTab>,
    recent: Vec<Recent>,
    problems: Vec<String>,
}

fn codey_running() -> bool {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.chars().all(|c| c.is_ascii_digit())
                && name != me
                && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "codey")
        })
}

fn print_listing() {
    let saved = state::load();
    let sessions = claude::live_sessions();
    let live: Vec<&claude::LiveSession> = sessions.values().collect();
    let elsewhere =
        |id: Option<&String>| id.and_then(|id| claude::running_elsewhere(&sessions, id));
    let running = ipc::request_tabless(serde_json::json!({ "cmd": "status" }))
        .ok()
        .filter(|r| r["ok"].as_bool() == Some(true));
    let problems: Vec<String> = running
        .as_ref()
        .and_then(|r| r["problems"].as_array())
        .map(|a| {
            a.iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let from_codey: Option<Vec<OpenTab>> =
        running
            .as_ref()
            .and_then(|r| r["tabs"].as_array())
            .map(|tabs| {
                tabs.iter()
                    .map(|t| OpenTab {
                        session_id: t["session_id"].as_str().map(str::to_string),
                        title: t["title"].as_str().unwrap_or("claude").to_string(),
                        cwd: t["cwd"].as_str().unwrap_or_default().to_string(),
                        status: t["status"].as_str().unwrap_or("idle").to_string(),
                        attention: t["attention"].as_bool().unwrap_or(false),
                        selected: t["selected"].as_bool().unwrap_or(false),
                        elsewhere_pids: None,
                    })
                    .collect()
            });
    let open: Vec<OpenTab> = from_codey.unwrap_or_else(|| {
        saved
            .tabs
            .iter()
            .map(|r| {
                let l = live
                    .iter()
                    .find(|l| Some(&l.session_id) == r.session_id.as_ref());
                OpenTab {
                    session_id: r.session_id.clone(),
                    title: l
                        .and_then(|l| l.name.clone())
                        .or_else(|| r.name.clone())
                        .unwrap_or_else(|| "claude".into()),
                    cwd: r.cwd.clone(),
                    status: l
                        .map(|l| if l.busy() { "busy" } else { "idle" })
                        .unwrap_or("stopped")
                        .into(),
                    attention: false,
                    selected: false,
                    elsewhere_pids: elsewhere(r.session_id.as_ref()),
                }
            })
            .collect()
    });
    let open_ids: Vec<&String> = open.iter().filter_map(|t| t.session_id.as_ref()).collect();
    let recent = claude::recent_transcripts(40)
        .into_iter()
        .filter(|t| !open_ids.contains(&&t.session_id))
        .take(12)
        .map(|t| Recent {
            elsewhere_pids: elsewhere(Some(&t.session_id)),
            transcript: t,
        })
        .collect();
    let listing = Listing {
        codey_running: running.is_some() || codey_running(),
        open,
        recent,
        problems,
    };
    println!("{}", serde_json::to_string(&listing).unwrap_or_default());
}

fn handle_args(app: &Rc<App>, args: &[String], cwd: Option<String>) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("--session") => match args.get(1) {
            Some(id) => return app.open_session(id),
            None => app.present(),
        },
        Some("--new") => {
            let dir = match args.get(1) {
                Some(dir) => session_dir(dir, cwd.as_deref())?,
                None => cwd.unwrap_or_else(|| app.config.borrow().new_tab_dir()),
            };
            app.new_session(dir);
        }
        Some(dir) if !dir.starts_with('-') => app.new_session(session_dir(dir, cwd.as_deref())?),
        _ => app.present(),
    }
    Ok(())
}

/// A folder given on the command line, relative to the folder the command was
/// run from. `..` is taken off lexically, as the shell's `cd ..` does.
fn session_dir(arg: &str, cwd: Option<&str>) -> Result<String, String> {
    let base = cwd.map(PathBuf::from).or_else(|| std::env::current_dir().ok()).unwrap_or_default();
    let mut path = PathBuf::new();
    for part in base.join(arg).components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                path.pop();
            }
            other => path.push(other),
        }
    }
    if path.is_dir() {
        Ok(path.to_string_lossy().into_owned())
    } else {
        Err(format!("{arg}: no such folder"))
    }
}

fn usage() {
    println!(
        "codey: a terminal for Claude Code sessions\n\n  codey                  open (or show) the window\n  codey --session <id>   switch to that session's tab, or open it in a new one\n  codey <dir>            new session in dir (codey . for the current folder)\n  codey --new [dir]      the same; without dir, the current folder\n  codey --list-json      print open tabs and recent sessions as JSON\n  codey --version        print the version\n\nInside a codey tab:\n  codey show <file> [--title T]     show a file on the stage\n  codey watch <file> [--title T]    show it and reload on every change\n  codey ask <question> <opt> <opt>  ask the user to pick (opt: \"label\" or \"label::image.png\")"
    );
}

fn main() -> glib::ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("search") => {
            return match search::cli(&argv[1..]) {
                Ok(out) => {
                    print!("{out}");
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("codey: {e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        Some("demo") => {
            return match demo::cli(&argv[1..]) {
                Ok(out) => {
                    println!("{out}");
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("codey demo: {e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        Some("hook") => {
            ipc::hook(argv.get(1).map(String::as_str).unwrap_or_default());
            return glib::ExitCode::SUCCESS;
        }
        Some("doctor") => {
            match ipc::request_tabless(serde_json::json!({ "cmd": "doctor" }))
                .ok()
                .and_then(|r| r["report"].as_str().map(str::to_string))
            {
                Some(report) => print!("{report}"),
                None => {
                    println!("(no running codey answered: static checks only)");
                    print!("{}", doctor::report(&doctor::static_checks()));
                }
            }
            return glib::ExitCode::SUCCESS;
        }
        Some("show" | "watch" | "open" | "ask" | "sort" | "debug" | "restart" | "close" | "secret") => {
            return match ipc::cli(&argv) {
                Ok(out) => {
                    println!("{out}");
                    glib::ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("codey: {e}");
                    glib::ExitCode::FAILURE
                }
            };
        }
        Some("mcp") => {
            mcp::serve();
            return glib::ExitCode::SUCCESS;
        }
        Some("--list-json") => {
            print_listing();
            return glib::ExitCode::SUCCESS;
        }
        Some("--version" | "-V") => {
            println!("codey {}", env!("CARGO_PKG_VERSION"));
            return glib::ExitCode::SUCCESS;
        }
        Some("--help" | "-h") => {
            usage();
            return glib::ExitCode::SUCCESS;
        }
        _ => {}
    }
    drop_inherited_claude_env();
    let gapp = adw::Application::builder()
        .application_id(app_id())
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let holder: Rc<RefCell<Option<Rc<App>>>> = Rc::new(RefCell::new(None));
    gapp.connect_command_line(move |gapp, cmdline| {
        let args: Vec<String> = cmdline
            .arguments()
            .into_iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let cwd = cmdline.cwd().map(|p| p.to_string_lossy().into_owned());
        let existing = holder.borrow().clone();
        let result = match existing {
            Some(app) if !app.quitting.get() => handle_args(&app, &args, cwd),
            _ => {
                let app = build(gapp);
                *holder.borrow_mut() = Some(app.clone());
                if args.is_empty() {
                    Ok(())
                } else {
                    handle_args(&app, &args, cwd)
                }
            }
        };
        match result {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(msg) => {
                cmdline.printerr_literal(&format!("codey: {msg}\n"));
                glib::ExitCode::FAILURE
            }
        }
    });
    let code = gapp.run();
    if RESTART.load(Ordering::SeqCst) {
        use std::os::unix::process::CommandExt;
        let exe = exe_path();
        let err = std::process::Command::new(&exe).exec();
        eprintln!("codey: restart failed: {err}");
    }
    code
}

/// Our own binary. After `cargo install` replaces it while we run, Linux
/// reports the old inode as "<path> (deleted)"; the path itself holds the new
/// build, which is what hooks, the MCP server and restarts should run.
fn exe_path() -> PathBuf {
    std::env::current_exe()
        .map(|p| PathBuf::from(p.to_string_lossy().trim_end_matches(" (deleted)")))
        .unwrap_or_else(|_| PathBuf::from("codey"))
}

#[cfg(test)]
mod tests {
    use super::session_dir;

    #[test]
    fn session_dir_resolves_relative_folders() {
        let base = std::env::temp_dir().join(format!("codey-dir-{}", std::process::id()));
        std::fs::create_dir_all(base.join("a/b")).unwrap();
        let b = base.join("a/b").to_string_lossy().into_owned();
        let a = base.join("a").to_string_lossy().into_owned();
        assert_eq!(session_dir(".", Some(&b)).unwrap(), b);
        assert_eq!(session_dir("..", Some(&b)).unwrap(), a);
        assert_eq!(session_dir("./b/", Some(&a)).unwrap(), b);
        assert_eq!(session_dir(&b, Some("/")).unwrap(), b);
        assert!(session_dir("missing", Some(&a)).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
