use crate::stage::{self, Entry};
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::path::PathBuf;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use webkit::prelude::*;

const POPUP_SECS: u64 = 20;
const TOAST_WIDTH: i32 = 360;

/// A panel on the strip at the tab's right edge. Each one slides in over the
/// terminal or is pinned next to it; one shows at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Stage,
    Files,
    Terminal,
    Secrets,
}

impl Panel {
    pub const ALL: [Panel; 4] = [Panel::Stage, Panel::Files, Panel::Terminal, Panel::Secrets];

    pub fn name(self) -> &'static str {
        match self {
            Panel::Stage => "stage",
            Panel::Files => "files",
            Panel::Terminal => "terminal",
            Panel::Secrets => "secrets",
        }
    }

    pub fn from_name(name: &str) -> Option<Panel> {
        match name {
            "diff" => Some(Panel::Files),
            _ => Panel::ALL.into_iter().find(|p| p.name() == name),
        }
    }
}

/// A panel's page: a web view on an installed HTML file that posts JSON
/// messages to codey, with scripts queued until it says it is ready.
pub struct PanelPage {
    pub web: webkit::WebView,
    ready: Cell<bool>,
    queue: RefCell<Vec<String>>,
}

impl PanelPage {
    pub fn js(&self, script: &str) {
        if self.ready.get() {
            self.web.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |_| {});
        } else {
            self.queue.borrow_mut().push(script.to_string());
        }
    }

    pub fn set_ready(&self) {
        self.ready.set(true);
        for script in self.queue.take() {
            self.js(&script);
        }
    }
}

/// Writes a panel page to the state directory, with the shared header style,
/// and returns its URL.
pub fn install_page(file: &str, html: &str) -> String {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    let path = base.join("codey").join(file);
    let _ = std::fs::create_dir_all(base.join("codey"));
    let _ = std::fs::write(&path, html.replace("/*PANEL_HEADER*/", include_str!("../assets/panel.css")));
    stage::file_url(&path.to_string_lossy())
}

pub type OnMessage = fn(&Rc<App>, &Rc<Tab>, &Value);

pub(crate) fn panel_mode(app: &Rc<App>, tab: &Rc<Tab>, panel: Panel, mode: &str) {
    match panel {
        Panel::Stage => crate::pane::stage_mode(tab, mode),
        Panel::Files => crate::files::files_js(tab, &format!("codey.mode('{mode}')")),
        Panel::Terminal => app.shell_mode(tab, mode),
        Panel::Secrets => app.secrets_mode(tab, mode),
    }
}

fn detach(tab: &Tab, widget: &gtk::Widget) {
    let Some(parent) = widget.parent() else { return };
    if parent == *tab.paned.upcast_ref::<gtk::Widget>() {
        tab.paned.set_end_child(None::<&gtk::Widget>);
    } else if let Some(b) = parent.downcast_ref::<gtk::Box>() {
        b.remove(widget);
    } else {
        widget.unparent();
    }
}

pub struct Popup {
    panel: Panel,
    revealer: gtk::Revealer,
    frame: gtk::Box,
    grip: gtk::Box,
    motion: gtk::EventControllerMotion,
    timer: Option<glib::SourceId>,
    sticky: bool,
    timed: bool,
}

pub fn install_toast_page() -> String {
    let base = std::env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    let path = base.join("codey/toasts.html");
    let _ = std::fs::create_dir_all(base.join("codey"));
    let _ = std::fs::write(&path, include_str!("../assets/toasts.html"));
    stage::file_url(&path.to_string_lossy())
}

fn toast_js(tab: &Tab, script: &str) {
    if tab.toasts_ready.get() {
        if let Some(w) = tab.toasts.borrow().as_ref() {
            w.evaluate_javascript(script, None, None, None::<&gio::Cancellable>, |res| {
                if let Err(e) = res
                    && std::env::var_os("CODEY_DEBUG").is_some()
                {
                    eprintln!("codey toast js failed: {e}");
                }
            });
        }
    } else {
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast queued (page not ready)");
        }
        tab.toast_queue.borrow_mut().push(script.to_string());
    }
}


impl App {
    pub(crate) fn new_panel_page(self: &Rc<Self>, tab: &Rc<Tab>, uri: &str, on_message: OnMessage) -> Rc<PanelPage> {
        let ucm = webkit::UserContentManager::new();
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            on_message(&app, &tab, &msg);
        });
        let settings = webkit::Settings::new();
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_enable_developer_extras(true);
        settings.set_default_charset("utf-8");
        let web = webkit::WebView::builder()
            .user_content_manager(&ucm)
            .settings(&settings)
            .network_session(&self.offline_session())
            .build();
        web.set_hexpand(true);
        web.set_vexpand(true);
        web.load_uri(uri);
        Rc::new(PanelPage { web, ready: Cell::new(false), queue: RefCell::new(Vec::new()) })
    }

    /// The pin and close buttons every panel page has.
    pub(crate) fn panel_chrome(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel, kind: &str) -> bool {
        match kind {
            "pin" => {
                if self.pinned(tab) == Some(panel) {
                    self.unpin(tab);
                } else {
                    self.show_pane(tab, panel);
                }
            }
            "close" => {
                if self.pinned(tab) == Some(panel) {
                    self.unpin(tab);
                } else {
                    self.close_popup(tab);
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn panel_visible(&self, tab: &Tab, panel: Panel) -> bool {
        self.pinned(tab) == Some(panel) || tab.popup.borrow().as_ref().is_some_and(|p| p.panel == panel)
    }

    fn finish_close(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(p) = tab.popup.borrow_mut().take() else { return };
        while let Some(child) = p.frame.first_child() {
            p.frame.remove(&child);
        }
        tab.overlay.remove_overlay(&p.revealer);
        self.panel_hidden(tab, p.panel);
    }

    fn panel_hidden(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        panel_mode(self, tab, panel, "hidden");
        if panel == Panel::Files {
            self.diff_shown(tab, false);
        }
        self.sync_strip(tab);
    }

    fn panel_showing(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel, mode: &str) {
        panel_mode(self, tab, panel, mode);
        match panel {
            Panel::Files => {
                self.files_refresh(tab);
                self.diff_shown(tab, true);
            }
            Panel::Stage | Panel::Terminal | Panel::Secrets => {}
        }
        self.sync_strip(tab);
    }

    pub(crate) fn pinned(&self, tab: &Tab) -> Option<Panel> {
        tab.record.borrow().pinned.as_deref().and_then(Panel::from_name)
    }

    /// Whether the stage is pinned next to the terminal.
    pub(crate) fn docked(&self, tab: &Tab) -> bool {
        self.pinned(tab) == Some(Panel::Stage)
    }

    pub(crate) fn panel_widget(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) -> gtk::Widget {
        match panel {
            Panel::Stage => self.ensure_web(tab).upcast(),
            Panel::Files => self.ensure_files(tab).upcast(),
            Panel::Terminal => self.ensure_shell(tab).upcast(),
            Panel::Secrets => self.ensure_secrets(tab).upcast(),
        }
    }

    fn panel_width(&self, tab: &Tab, panel: Panel, total: i32) -> i32 {
        tab.record
            .borrow()
            .panel_widths
            .get(panel.name())
            .copied()
            .unwrap_or(if total > 0 { (total as f64 * 0.42) as i32 } else { 560 })
    }

    pub(crate) fn sync_strip(&self, tab: &Tab) {
        let pinned = self.pinned(tab);
        let sliding = tab.popup.borrow().as_ref().map(|p| p.panel);
        for (panel, button) in &tab.panel_buttons {
            if pinned == Some(*panel) || sliding == Some(*panel) {
                button.add_css_class("codey-panel-active");
            } else {
                button.remove_css_class("codey-panel-active");
            }
        }
    }

    pub(crate) fn show_pane(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        self.close_popup_now(tab);
        if let Some(old) = self.pinned(tab)
            && old != panel
        {
            tab.paned.set_end_child(None::<&gtk::Widget>);
            tab.record.borrow_mut().pinned = None;
            self.panel_hidden(tab, old);
        }
        let widget = self.panel_widget(tab, panel);
        if self.pinned(tab) != Some(panel) {
            tab.record.borrow_mut().pinned = Some(panel.name().into());
            self.save_if_changed();
        }
        if tab.paned.end_child().as_ref() != Some(&widget) {
            detach(tab, &widget);
            tab.paned.set_end_child(Some(&widget));
        }
        widget.set_visible(true);
        let total = tab.paned.width();
        let width = self.panel_width(tab, panel, total);
        tab.paned.set_position(if total > 0 { (total - width).max(200) } else { 560 });
        self.panel_showing(tab, panel, "pinned");
    }

    pub(crate) fn unpin(self: &Rc<Self>, tab: &Rc<Tab>) {
        let Some(panel) = self.pinned(tab) else { return };
        tab.paned.set_end_child(None::<&gtk::Widget>);
        tab.record.borrow_mut().pinned = None;
        self.save_if_changed();
        self.panel_hidden(tab, panel);
        tab.term.grab_focus();
    }

    pub(crate) fn toggle_panel(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel) {
        if panel == Panel::Stage && tab.store.borrow().is_none() {
            self.load_store(tab);
        }
        if self.pinned(tab) == Some(panel) {
            self.unpin(tab);
        } else if tab.popup.borrow().as_ref().is_some_and(|p| p.panel == panel) {
            self.close_popup(tab);
        } else {
            self.open_slide(tab, panel, false, false);
        }
    }

    pub(crate) fn stage_open(self: &Rc<Self>, tab: &Rc<Tab>, id: u64) {
        if !self.docked(tab) {
            self.open_popup(tab, false);
        }
        self.stage_select(tab, id);
    }

    pub(crate) fn open_popup(self: &Rc<Self>, tab: &Rc<Tab>, sticky: bool) {
        self.open_slide(tab, Panel::Stage, sticky, true);
    }

    pub(crate) fn open_slide(self: &Rc<Self>, tab: &Rc<Tab>, panel: Panel, sticky: bool, timed: bool) {
        if self.pinned(tab) == Some(panel) {
            return;
        }
        if tab.popup.borrow().as_ref().is_some_and(|p| p.panel != panel) {
            self.close_popup_now(tab);
        }
        let existing = {
            let mut slot = tab.popup.borrow_mut();
            match slot.as_mut() {
                Some(p) => {
                    p.sticky |= sticky;
                    p.timed &= timed;
                    p.revealer.set_reveal_child(true);
                    true
                }
                None => false,
            }
        };
        if existing {
            self.arm_popup_timer(tab);
            return;
        }
        let web = self.panel_widget(tab, panel);
        detach(tab, &web);
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("codey-slide");
        let width = self.panel_width(tab, panel, tab.overlay.width()).min(tab.overlay.width() - 60).max(320);
        frame.set_size_request(width, -1);
        web.set_visible(true);
        web.set_vexpand(true);
        frame.append(&web);
        let holder = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let grip = gtk::Box::new(gtk::Orientation::Vertical, 0);
        grip.add_css_class("codey-slide-grip");
        grip.set_cursor_from_name(Some("col-resize"));
        grip.set_tooltip_text(Some("Drag to resize"));
        holder.append(&grip);
        holder.append(&frame);
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideLeft)
            .transition_duration(180)
            .halign(gtk::Align::End)
            .valign(gtk::Align::Fill)
            .child(&holder)
            .build();
        let motion = gtk::EventControllerMotion::new();
        holder.add_controller(motion.clone());
        tab.overlay.add_overlay(&revealer);
        revealer.set_reveal_child(true);
        *tab.popup.borrow_mut() = Some(Popup { panel, revealer, frame, grip, motion, timer: None, sticky, timed });
        self.panel_showing(tab, panel, "floating");
        self.arm_popup_timer(tab);
    }

    /// Dragging a sliding panel's left edge sets its width, the same one it
    /// has when pinned. The drag is the tab's, not the edge's: the pointer
    /// leaves the thin edge as soon as it moves.
    pub(crate) fn attach_slide_resize(self: &Rc<Self>, tab: &Rc<Tab>) {
        let drag = gtk::GestureDrag::new();
        let start = Rc::new(std::cell::Cell::new(0));
        {
            let (start, weak) = (start.clone(), Rc::downgrade(tab));
            drag.connect_drag_begin(move |g, x, y| {
                let Some(tab) = weak.upgrade() else { return };
                let slot = tab.popup.borrow();
                let on_grip = slot.as_ref().and_then(|p| Some((p, p.grip.compute_bounds(&tab.overlay)?))).filter(|(_, b)| b.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
                match on_grip {
                    Some((p, _)) => {
                        start.set(p.frame.width());
                        g.set_state(gtk::EventSequenceState::Claimed);
                    }
                    None => {
                        start.set(0);
                        g.set_state(gtk::EventSequenceState::Denied);
                    }
                }
            });
        }
        {
            let (start, weak) = (start.clone(), Rc::downgrade(tab));
            drag.connect_drag_update(move |_, dx, _| {
                let Some(tab) = weak.upgrade().filter(|_| start.get() > 0) else { return };
                let max = (tab.overlay.width() - 60).max(320);
                if let Some(p) = tab.popup.borrow().as_ref() {
                    p.frame.set_size_request((start.get() - dx as i32).clamp(320, max), -1);
                }
            });
        }
        {
            let (weak_app, weak_tab) = (Rc::downgrade(self), Rc::downgrade(tab));
            drag.connect_drag_end(move |_, _, _| {
                let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
                if start.replace(0) == 0 {
                    return;
                }
                let Some((panel, w)) = tab.popup.borrow().as_ref().map(|p| (p.panel, p.frame.size_request().0)) else { return };
                tab.record.borrow_mut().panel_widths.insert(panel.name().into(), w);
                app.save_if_changed();
            });
        }
        tab.overlay.add_controller(drag);
    }

    fn arm_popup_timer(self: &Rc<Self>, tab: &Rc<Tab>) {
        let mut slot = tab.popup.borrow_mut();
        let Some(p) = slot.as_mut() else { return };
        if let Some(t) = p.timer.take() {
            t.remove();
        }
        if p.sticky || !p.timed {
            return;
        }
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        p.timer = Some(glib::timeout_add_local_once(Duration::from_secs(POPUP_SECS), move || {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let hovered = tab.popup.borrow().as_ref().is_some_and(|p| p.motion.contains_pointer());
            if let Some(p) = tab.popup.borrow_mut().as_mut() {
                p.timer = None;
            }
            if hovered {
                app.arm_popup_timer(&tab);
            } else {
                app.close_popup(&tab);
            }
        }));
    }

    pub(crate) fn popup_answered(self: &Rc<Self>, tab: &Rc<Tab>) {
        let timed = {
            let mut slot = tab.popup.borrow_mut();
            match slot.as_mut() {
                Some(p) => {
                    p.sticky = false;
                    Some(p.timed)
                }
                None => None,
            }
        };
        if timed == Some(true) {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade())
                    && tab.popup.borrow().as_ref().is_some_and(|p| !p.sticky && !p.motion.contains_pointer())
                {
                    app.close_popup(&tab);
                }
            });
        }
    }

    pub(crate) fn dismiss_slide(self: &Rc<Self>, tab: &Rc<Tab>) {
        let dismiss = tab.popup.borrow().as_ref().is_some_and(|p| !p.sticky);
        if dismiss {
            self.close_popup(tab);
        }
    }

    pub(crate) fn close_popup(self: &Rc<Self>, tab: &Rc<Tab>) {
        let revealer = {
            let mut slot = tab.popup.borrow_mut();
            let Some(p) = slot.as_mut() else { return };
            if let Some(t) = p.timer.take() {
                t.remove();
            }
            p.revealer.set_reveal_child(false);
            p.revealer.clone()
        };
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        glib::timeout_add_local_once(Duration::from_millis(220), move || {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let still = tab.popup.borrow().as_ref().is_some_and(|p| p.revealer == revealer && !p.revealer.reveals_child());
            if still {
                app.finish_close(&tab);
            }
        });
    }

    pub(crate) fn close_popup_now(self: &Rc<Self>, tab: &Rc<Tab>) {
        if let Some(p) = tab.popup.borrow_mut().as_mut()
            && let Some(t) = p.timer.take()
        {
            t.remove();
        }
        self.finish_close(tab);
    }

    fn ensure_toasts(self: &Rc<Self>, tab: &Rc<Tab>) -> webkit::WebView {
        if let Some(w) = tab.toasts.borrow().as_ref() {
            return w.clone();
        }
        let ucm = webkit::UserContentManager::new();
        ucm.register_script_message_handler("codey", None);
        let weak_app = Rc::downgrade(self);
        let weak_tab = Rc::downgrade(tab);
        ucm.connect_script_message_received(Some("codey"), move |_, value| {
            let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
            let msg: Value = serde_json::from_str(&value.to_str()).unwrap_or_default();
            app.on_toast_message(&tab, &msg);
        });
        let settings = webkit::Settings::new();
        settings.set_allow_file_access_from_file_urls(false);
        settings.set_allow_universal_access_from_file_urls(false);
        settings.set_media_playback_requires_user_gesture(false);
        settings.set_default_charset("utf-8");
        let web = webkit::WebView::builder()
            .user_content_manager(&ucm)
            .settings(&settings)
            .network_session(&self.offline_session())
            .build();
        web.set_background_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.0));
        web.set_can_focus(false);
        web.load_uri(&self.toast_uri);

        let holder = crate::fixedbox::FixedBox::new(&web, TOAST_WIDTH, 1);
        holder.set_halign(gtk::Align::End);
        holder.set_valign(gtk::Align::Start);
        holder.set_margin_top(10);
        holder.set_margin_end(14);
        holder.set_visible(false);
        holder.add_css_class("codey-toasts");
        tab.overlay.add_overlay(&holder);
        *tab.toasts.borrow_mut() = Some(web.clone());
        web
    }

    pub(crate) fn toast(self: &Rc<Self>, tab: &Rc<Tab>, entry: &Entry, caption: Option<&str>) {
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast for #{}", entry.n);
        }
        self.ensure_toasts(tab);
        let mut v = entry.to_js();
        if let Some(c) = caption {
            v["caption"] = Value::String(c.to_string());
        }
        toast_js(tab, &format!("codey.toast({v})"));
    }

    fn on_toast_message(self: &Rc<Self>, tab: &Rc<Tab>, msg: &Value) {
        let kind = msg["type"].as_str().unwrap_or_default();
        if std::env::var_os("CODEY_DEBUG").is_some() {
            eprintln!("codey toast message: {msg}");
        }
        if kind != "ready" && msg["token"].as_str() != Some(tab.web_token.as_str()) {
            return;
        }
        match kind {
            "ready" => {
                tab.toasts_ready.set(true);
                if let Some(w) = tab.toasts.borrow().as_ref() {
                    w.evaluate_javascript(
                        &format!("codey.token = {}", Value::String(tab.web_token.clone())),
                        None,
                        None,
                        None::<&gio::Cancellable>,
                        |_| {},
                    );
                }
                let queued: Vec<String> = tab.toast_queue.borrow_mut().drain(..).collect();
                for q in queued {
                    toast_js(tab, &q);
                }
            }
            "size" => {
                let h = msg["h"].as_i64().unwrap_or(0) as i32;
                tab.toast_height.set(h);
                if let Some(holder) = tab
                    .toasts
                    .borrow()
                    .as_ref()
                    .and_then(|w| w.parent())
                    .and_downcast::<crate::fixedbox::FixedBox>()
                {
                    let width = TOAST_WIDTH.min(tab.overlay.width() - 28).max(1);
                    holder.set_fixed_size(width, h.clamp(1, (tab.overlay.height() - 20).max(1)));
                    holder.set_visible(h > 0);
                    if std::env::var_os("CODEY_DEBUG").is_some() {
                        glib::timeout_add_local_once(Duration::from_millis(500), move || {
                            eprintln!("codey toast holder: visible={} {}x{}", holder.is_visible(), holder.width(), holder.height());
                        });
                    }
                }
            }
            "open" => self.stage_open(tab, msg["id"].as_u64().unwrap_or_default()),
            _ => {}
        }
    }

    pub(crate) fn sync_quiet_button(&self) {
        for w in self.wins() {
            let quiet = w
                .view
                .selected_page()
                .and_then(|p| self.tab_for_page(&p))
                .is_some_and(|t| t.record.borrow().quiet);
            if w.quiet_button.is_active() != quiet {
                self.syncing_button.set(true);
                w.quiet_button.set_active(quiet);
                self.syncing_button.set(false);
            }
        }
    }
}

pub fn quiet_hint(active: bool) -> &'static str {
    if active {
        "Quiet: no toasts or pop-ups from Claude (questions still pop up)"
    } else {
        "Toasts and pop-ups from Claude are on"
    }
}
