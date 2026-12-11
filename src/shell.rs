use crate::float::Panel;
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::rc::Rc;
use vte::prelude::*;

/// The terminal panel: the user's shell in the tab's folder, kept running
/// while the panel is hidden and dropped when the shell exits.
#[derive(Default)]
pub struct ShellState {
    panel: RefCell<Option<ShellPanel>>,
}

struct ShellPanel {
    root: gtk::Box,
    term: vte::Terminal,
    pin: gtk::Button,
}

impl App {
    pub(crate) fn ensure_shell(self: &Rc<Self>, tab: &Rc<Tab>) -> gtk::Box {
        if let Some(p) = tab.shell.panel.borrow().as_ref() {
            return p.root.clone();
        }
        let term = vte::Terminal::new();
        self.style_term(&term);
        self.attach_refs(&term, tab);
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&term)
            .vexpand(true)
            .build();

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head.add_css_class("codey-shell-head");
        let title = gtk::Label::new(Some("Terminal"));
        title.add_css_class("codey-shell-title");
        let folder = gtk::Label::builder()
            .hexpand(true)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .build();
        folder.add_css_class("codey-shell-folder");
        let pin = gtk::Button::builder().icon_name("codey-pin-symbolic").tooltip_text("Pin next to the terminal").build();
        let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close (Ctrl+`)").build();
        for b in [&pin, &close] {
            b.add_css_class("flat");
            b.add_css_class("codey-shell-button");
        }
        head.append(&title);
        head.append(&folder);
        head.append(&pin);
        head.append(&close);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("codey-shell");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&head);
        root.append(&scrolled);

        for (button, kind) in [(&pin, "pin"), (&close, "close")] {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            button.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.panel_chrome(&tab, Panel::Terminal, kind);
                }
            });
        }
        {
            let weak_app = Rc::downgrade(self);
            let weak_tab = Rc::downgrade(tab);
            term.connect_child_exited(move |_, _| {
                let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) else { return };
                if app.ending() {
                    return;
                }
                if app.panel_visible(&tab, Panel::Terminal) {
                    app.toggle_panel(&tab, Panel::Terminal);
                }
                glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                    tab.shell.panel.borrow_mut().take();
                });
            });
        }
        self.spawn_shell(tab, &term, &folder);
        *tab.shell.panel.borrow_mut() = Some(ShellPanel { root: root.clone(), term, pin });
        root
    }

    fn spawn_shell(&self, tab: &Tab, term: &vte::Terminal, folder: &gtk::Label) {
        let cwd = tab.record.borrow().cwd.clone();
        let cwd = if std::path::Path::new(&cwd).is_dir() { cwd } else { crate::state::home_dir() };
        folder.set_text(&tilde(&cwd));
        let sh = crate::shell();
        let env_tab = format!("CODEY_TAB={}", tab.uid);
        let env_socket = format!("CODEY_SOCKET={}", crate::ipc::socket_path().to_string_lossy());
        term.spawn_async(
            vte::PtyFlags::DEFAULT,
            Some(&cwd),
            &[sh.as_str()],
            &[env_tab.as_str(), env_socket.as_str()],
            glib::SpawnFlags::DEFAULT,
            || {},
            -1,
            None::<&gio::Cancellable>,
            |res| {
                if let Err(e) = res {
                    eprintln!("codey: shell spawn failed: {e}");
                }
            },
        );
    }

    pub(crate) fn shell_mode(&self, tab: &Tab, mode: &str) {
        let slot = tab.shell.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        if mode == "pinned" {
            p.pin.add_css_class("codey-shell-on");
            p.pin.set_icon_name("codey-pin-on-symbolic");
            p.pin.set_tooltip_text(Some("Unpin"));
        } else {
            p.pin.remove_css_class("codey-shell-on");
            p.pin.set_icon_name("codey-pin-symbolic");
            p.pin.set_tooltip_text(Some("Pin next to the terminal"));
        }
        if mode == "hidden" {
            tab.term.grab_focus();
        } else {
            let term = p.term.clone();
            glib::idle_add_local_once(move || {
                term.grab_focus();
            });
        }
    }

    pub(crate) fn shell_zoom(&self, tab: &Tab, scale: f64) {
        if let Some(p) = tab.shell.panel.borrow().as_ref() {
            p.term.set_font_scale(scale);
        }
    }
}

pub(crate) fn tilde(path: &str) -> String {
    let home = crate::state::home_dir();
    match path.strip_prefix(&home) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}
