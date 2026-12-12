//! The Secrets panel: codey's secrets in the keyring, and the place where
//! Claude's `request_secret` and `check_secret` ask the user. All native GTK,
//! no web page, so no script can read the fields; values are only handled
//! in Rust (see `keyring`).

use crate::float::Panel;
use crate::pane::reply_later;
use crate::secret_cli::{ago, expiry};
use crate::{App, Tab, keyring};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const CLIPBOARD_CLEAR_SECS: u32 = 45;

const IDENTITY_HELP: &str = "The issuer's /.well-known/openid-configuration names the endpoints; for Entra that is https://login.microsoftonline.com/<tenant or organizations>/v2.0. offline_access is added to the scopes, for the refresh token. Without a redirect URI codey listens on 127.0.0.1 on any port; the app must allow that (Entra: a \"Mobile and desktop applications\" redirect http://localhost).";

const PROMISE: &str = "Claude never sees these values.";
const HOW: &str = "Claude asks for a secret here and uses it with `codey secret run NAME -- command`: the value goes into that command's environment, and wherever it shows up in the output Claude sees *** instead. Nothing Claude can call returns a value, not the tools, the socket nor this panel, and what you type here goes into a field no page script can read. Values stay in the GNOME keyring.\n\nThis guards against accidents, not against a command written to leak a value: a program that encodes the value before printing it gets past the mask.";

#[derive(Default)]
pub struct SecretsState {
    panel: RefCell<Option<SecretsPanel>>,
    pending: RefCell<VecDeque<Pending>>,
    used: RefCell<BTreeSet<String>>,
    list: RefCell<Vec<keyring::Info>>,
    form: RefCell<Option<FormKind>>,
    seq: std::cell::Cell<u64>,
    status_seq: std::cell::Cell<u64>,
}

struct SecretsPanel {
    root: gtk::Box,
    pin: gtk::Button,
    form_slot: gtk::Box,
    rows: gtk::ListBox,
    empty: gtk::Label,
    status: gtk::Label,
    focus: RefCell<Option<gtk::Widget>>,
}

#[derive(Clone)]
enum Ask {
    Request { reason: String, description: String, url: String },
    Check,
}

struct Pending {
    id: u64,
    name: String,
    ask: Ask,
    conn: gio::SocketConnection,
}

#[derive(Clone, PartialEq)]
enum FormKind {
    Add,
    Replace(String),
    Pending(u64),
}

fn button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).valign(gtk::Align::Center).build();
    b.add_css_class("flat");
    b
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder().label(text).wrap(true).xalign(0.0).build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

fn host(url: &str) -> String {
    url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string()
}

/// The names a Bash command passes to `codey secret run`.
fn run_names(command: &str) -> Vec<String> {
    let words: Vec<&str> = command.split_whitespace().map(|w| w.trim_matches(|c| c == '"' || c == '\'')).collect();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if *w == "secret" && words.get(i + 1) == Some(&"run") {
            for spec in words[i + 2..].iter().take_while(|s| **s != "--") {
                let name = spec.split(':').next().unwrap_or_default();
                if keyring::valid_name(name) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

impl App {
    pub(crate) fn ensure_secrets(self: &Rc<Self>, tab: &Rc<Tab>) -> gtk::Box {
        if let Some(p) = tab.secrets.panel.borrow().as_ref() {
            return p.root.clone();
        }
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        head.add_css_class("codey-secrets-head");
        let title = gtk::Label::builder().label("Secrets").hexpand(true).xalign(0.0).build();
        title.add_css_class("heading");
        let add = button("list-add-symbolic", "Add a secret");
        let pin = button("codey-pin-symbolic", "Pin next to the terminal");
        let close = button("window-close-symbolic", "Close");
        head.append(&title);
        for b in [&add, &pin, &close] {
            head.append(b);
        }

        let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
        body.add_css_class("codey-secrets-body");
        let form_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&form_slot);
        body.append(&label(PROMISE, &["heading"]));
        body.append(&label(HOW, &["dim-label", "codey-secrets-how"]));
        let status = label("", &["dim-label"]);
        status.set_visible(false);
        body.append(&status);
        let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        rows.add_css_class("boxed-list");
        let empty = label("No secrets yet. Claude asks for one when it needs it, or add one with +.", &["dim-label"]);
        body.append(&rows);
        body.append(&empty);

        let scrolled = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&body).vexpand(true).build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("codey-secrets");
        root.set_hexpand(true);
        root.set_vexpand(true);
        root.append(&head);
        root.append(&scrolled);

        for (b, kind) in [(&pin, "pin"), (&close, "close")] {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            b.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.panel_chrome(&tab, Panel::Secrets, kind);
                }
            });
        }
        {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            add.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.secrets_form(&tab, FormKind::Add);
                }
            });
        }
        {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            glib::timeout_add_seconds_local(30, move || {
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return glib::ControlFlow::Break };
                if app.panel_visible(&tab, Panel::Secrets) {
                    app.secrets_rows(&tab);
                }
                glib::ControlFlow::Continue
            });
        }
        *tab.secrets.panel.borrow_mut() = Some(SecretsPanel { root: root.clone(), pin, form_slot, rows, empty, status, focus: RefCell::new(None) });
        if let Some(kind) = tab.secrets.form.borrow_mut().take() {
            let (app, tab, kind) = (self.clone(), tab.clone(), kind);
            glib::idle_add_local_once(move || app.secrets_form(&tab, kind));
        }
        self.secrets_refresh(tab);
        root
    }

    pub(crate) fn secrets_mode(self: &Rc<Self>, tab: &Rc<Tab>, mode: &str) {
        let slot = tab.secrets.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        let pinned = mode == "pinned";
        p.pin.set_icon_name(if pinned { "codey-pin-on-symbolic" } else { "codey-pin-symbolic" });
        p.pin.set_tooltip_text(Some(if pinned { "Unpin" } else { "Pin next to the terminal" }));
        if mode == "hidden" {
            tab.term.grab_focus();
            return;
        }
        if let Some(w) = p.focus.borrow().clone() {
            glib::idle_add_local_once(move || {
                w.grab_focus();
            });
        }
        drop(slot);
        self.secrets_refresh(tab);
    }

    fn secrets_status(self: &Rc<Self>, tab: &Rc<Tab>, text: &str) {
        self.secrets_status_for(tab, text, 8);
    }

    fn secrets_status_for(self: &Rc<Self>, tab: &Rc<Tab>, text: &str, secs: u32) {
        let seq = tab.secrets.status_seq.get() + 1;
        tab.secrets.status_seq.set(seq);
        if let Some(p) = tab.secrets.panel.borrow().as_ref() {
            p.status.set_label(text);
            p.status.set_visible(!text.is_empty());
        }
        let wt = Rc::downgrade(tab);
        glib::timeout_add_seconds_local_once(secs, move || {
            if let Some(tab) = wt.upgrade()
                && tab.secrets.status_seq.get() == seq
                && let Some(p) = tab.secrets.panel.borrow().as_ref()
            {
                p.status.set_visible(false);
            }
        });
    }

    fn secrets_refresh(self: &Rc<Self>, tab: &Rc<Tab>) {
        let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
        glib::spawn_future_local(async move {
            let list = keyring::list().await;
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            match list {
                Ok(list) => *tab.secrets.list.borrow_mut() = list,
                Err(e) => app.secrets_status(&tab, &format!("The keyring: {e}")),
            }
            app.secrets_rows(&tab);
        });
    }

    fn secrets_rows(self: &Rc<Self>, tab: &Rc<Tab>) {
        let slot = tab.secrets.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        while let Some(child) = p.rows.first_child() {
            p.rows.remove(&child);
        }
        let list = tab.secrets.list.borrow();
        let used = tab.secrets.used.borrow();
        p.rows.set_visible(!list.is_empty());
        p.empty.set_visible(list.is_empty());
        for info in list.iter() {
            let mut facts = vec![format!("set {}", ago(info.modified))];
            facts.extend(expiry(info));
            if let Some(id) = &info.identity {
                facts.push(format!("signs in at {}, refreshes itself", id.provider()));
            }
            if used.contains(&info.name) {
                facts.push("used in this tab".into());
            }
            let mut subtitle = info.description.clone();
            if !subtitle.is_empty() {
                subtitle.push('\n');
            }
            subtitle.push_str(&facts.join(" · "));
            let row = adw::ActionRow::builder().title(&info.name).subtitle(&subtitle).use_markup(false).build();
            if info.expires.is_some_and(|t| t <= std::time::SystemTime::now()) {
                row.add_css_class("codey-secret-expired");
            }
            let copy = button("edit-copy-symbolic", "Copy the value (the clipboard is cleared after 45 s)");
            let replace = button("document-edit-symbolic", if info.identity.is_some() { "Sign in again, or change the sign-in" } else { "Enter a new value" });
            let delete = button("user-trash-symbolic", "Delete");
            if !info.url.is_empty() {
                let open = button("adw-external-link-symbolic", &format!("Open {}", host(&info.url)));
                let url = info.url.clone();
                let root = p.root.clone();
                open.connect_clicked(move |_| launch(&root, &url));
                row.add_suffix(&open);
            }
            for b in [&copy, &replace, &delete] {
                row.add_suffix(b);
            }
            let name = info.name.clone();
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            copy.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.secrets_copy(&tab, &name);
                }
            });
            let name = info.name.clone();
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            replace.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.secrets_form(&tab, FormKind::Replace(name.clone()));
                }
            });
            let name = info.name.clone();
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            delete.connect_clicked(move |_| {
                if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                    app.secrets_delete(&tab, &name);
                }
            });
            p.rows.append(&row);
        }
    }

    fn secrets_copy(self: &Rc<Self>, tab: &Rc<Tab>, name: &str) {
        let Some(root) = tab.secrets.panel.borrow().as_ref().map(|p| p.root.clone()) else { return };
        let (wa, wt, name) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string());
        glib::spawn_future_local(async move {
            let value = keyring::lookup(&name).await;
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            let value = match value {
                Ok(Some(v)) => v,
                Ok(None) => return app.secrets_status(&tab, &format!("{name} is gone from the keyring.")),
                Err(e) => return app.secrets_status(&tab, &format!("The keyring: {e}")),
            };
            let clipboard = root.clipboard();
            clipboard.set_text(&value);
            app.secrets_status_for(&tab, &format!("Copied {name}. The clipboard is cleared in {CLIPBOARD_CLEAR_SECS} s."), CLIPBOARD_CLEAR_SECS);
            glib::timeout_add_seconds_local_once(CLIPBOARD_CLEAR_SECS, move || {
                glib::spawn_future_local(async move {
                    if clipboard.read_text_future().await.ok().flatten().is_some_and(|t| t.as_str() == value) {
                        clipboard.set_text("");
                    }
                });
            });
        });
    }

    fn secrets_delete(self: &Rc<Self>, tab: &Rc<Tab>, name: &str) {
        let Some(root) = tab.secrets.panel.borrow().as_ref().map(|p| p.root.clone()) else { return };
        let dialog = adw::AlertDialog::new(Some(&format!("Delete {name}?")), Some("The value is removed from the keyring and can't be recovered."));
        dialog.add_responses(&[("cancel", "Cancel"), ("delete", "Delete")]);
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (wa, wt, name) = (Rc::downgrade(self), Rc::downgrade(tab), name.to_string());
        dialog.connect_response(None, move |_, response| {
            if response != "delete" {
                return;
            }
            let (wa, wt, name) = (wa.clone(), wt.clone(), name.clone());
            glib::spawn_future_local(async move {
                let done = keyring::remove(&name).await;
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
                app.secrets_status(&tab, &match done {
                    Ok(()) => format!("Deleted {name}."),
                    Err(e) => format!("The keyring: {e}"),
                });
                app.secrets_refresh(&tab);
            });
        });
        dialog.present(Some(&root));
    }

    /// `request_secret` and `check_secret` from a tab: queued, shown in the
    /// panel, answered with one word when the user is done.
    pub(crate) fn secret_ask(self: &Rc<Self>, tab: &Rc<Tab>, req: &Value, conn: &gio::SocketConnection) -> Option<Value> {
        let name = req["name"].as_str().unwrap_or_default().to_string();
        if !keyring::valid_name(&name) {
            return Some(json!({ "ok": false, "error": format!("invalid secret name \"{name}\": letters, digits and _, not starting with a digit") }));
        }
        let s = |k: &str| req[k].as_str().unwrap_or_default().trim().to_string();
        let ask = if req["cmd"] == "secret-check" {
            Ask::Check
        } else {
            let url = s("url");
            if !url.is_empty() && !url.starts_with("https://") && !url.starts_with("http://") {
                return Some(json!({ "ok": false, "error": "the url must start with http:// or https://" }));
            }
            Ask::Request { reason: s("reason"), description: s("description"), url }
        };
        let id = tab.secrets.seq.get() + 1;
        tab.secrets.seq.set(id);
        let (wa, wt, conn) = (Rc::downgrade(self), Rc::downgrade(tab), conn.clone());
        glib::spawn_future_local(async move {
            let list = keyring::list().await;
            let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
            if let Ok(list) = &list {
                *tab.secrets.list.borrow_mut() = list.clone();
            }
            if matches!(ask, Ask::Check) && list.as_ref().is_ok_and(|l| !l.iter().any(|i| i.name == name)) {
                reply_later(conn, json!({ "ok": true, "status": "missing" }));
                return;
            }
            let input = conn.input_stream();
            tab.secrets.pending.borrow_mut().push_back(Pending { id, name, ask, conn });
            {
                let (wa, wt) = (Rc::downgrade(&app), Rc::downgrade(&tab));
                glib::spawn_future_local(async move {
                    let _ = input.read_future(vec![0u8; 1], glib::Priority::DEFAULT).await;
                    if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                        app.secrets_drop(&tab, id);
                    }
                });
            }
            if !matches!(tab.secrets.form.borrow().as_ref(), Some(FormKind::Pending(_))) {
                app.secrets_form(&tab, FormKind::Pending(id));
            }
            if app.pinned(&tab) != Some(Panel::Secrets) {
                app.open_slide(&tab, Panel::Secrets, true, false);
            }
            if !app.is_selected(&tab) {
                tab.page.set_needs_attention(true);
            }
        });
        None
    }

    /// A request whose caller went away (Claude interrupted).
    fn secrets_drop(self: &Rc<Self>, tab: &Rc<Tab>, id: u64) {
        let gone = {
            let mut q = tab.secrets.pending.borrow_mut();
            let before = q.len();
            q.retain(|p| p.id != id);
            before != q.len()
        };
        if gone && tab.secrets.form.borrow().as_ref() == Some(&FormKind::Pending(id)) {
            self.secrets_next(tab);
        }
    }

    fn secrets_answer(self: &Rc<Self>, tab: &Rc<Tab>, id: u64, status: &str) {
        let pending = {
            let mut q = tab.secrets.pending.borrow_mut();
            q.iter().position(|p| p.id == id).and_then(|i| q.remove(i))
        };
        if let Some(p) = pending {
            reply_later(p.conn, json!({ "ok": true, "status": status }));
        }
        self.secrets_next(tab);
        if tab.secrets.pending.borrow().is_empty() && self.pinned(tab) != Some(Panel::Secrets) && self.panel_visible(tab, Panel::Secrets) {
            self.close_popup(tab);
        }
    }

    fn secrets_next(self: &Rc<Self>, tab: &Rc<Tab>) {
        let next = tab.secrets.pending.borrow().front().map(|p| p.id);
        match next {
            Some(id) => self.secrets_form(tab, FormKind::Pending(id)),
            None => self.secrets_clear_form(tab),
        }
    }

    fn secrets_clear_form(&self, tab: &Tab) {
        *tab.secrets.form.borrow_mut() = None;
        if let Some(p) = tab.secrets.panel.borrow().as_ref() {
            while let Some(child) = p.form_slot.first_child() {
                p.form_slot.remove(&child);
            }
            *p.focus.borrow_mut() = None;
        }
    }

    fn secrets_form(self: &Rc<Self>, tab: &Rc<Tab>, kind: FormKind) {
        if tab.secrets.panel.borrow().is_none() {
            *tab.secrets.form.borrow_mut() = Some(kind);
            return;
        }
        self.secrets_clear_form(tab);
        let (name, ask) = match &kind {
            FormKind::Add => (String::new(), Ask::Request { reason: String::new(), description: String::new(), url: String::new() }),
            FormKind::Replace(n) => (n.clone(), Ask::Request { reason: String::new(), description: String::new(), url: String::new() }),
            FormKind::Pending(id) => {
                let q = tab.secrets.pending.borrow();
                let Some(p) = q.iter().find(|p| p.id == *id) else { return };
                (p.name.clone(), p.ask.clone())
            }
        };
        let existing = tab.secrets.list.borrow().iter().find(|i| i.name == name).cloned();
        let checking = matches!(ask, Ask::Check);
        let from_claude = matches!(kind, FormKind::Pending(_));

        let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
        card.add_css_class("card");
        card.add_css_class("codey-secrets-form");
        let signs_in = existing.as_ref().is_some_and(|e| e.identity.is_some());
        let title = match (&kind, checking, existing.is_some()) {
            (FormKind::Add, _, _) => "Add a secret".to_string(),
            (FormKind::Replace(_), _, _) if signs_in => format!("Sign in for {name}"),
            (FormKind::Pending(_), false, _) if signs_in => format!("Claude asks you to sign in for {name}"),
            (_, true, _) => format!("Claude asks you to check {name}"),
            (FormKind::Replace(_), _, _) => format!("New value for {name}"),
            (_, _, true) => format!("Claude asks for a new value for {name}"),
            _ => format!("Claude asks for {name}"),
        };
        card.append(&label(&title, &["title-4"]));
        let mut notes = Vec::new();
        if let Ask::Request { reason, .. } = &ask
            && !reason.is_empty()
        {
            notes.push(format!("“{reason}”"));
        }
        if checking {
            notes.push("Type or paste the value you expect. Claude only learns whether it matches.".into());
        } else if let Some(old) = &existing {
            notes.push(format!("This replaces the value set {}.", ago(old.modified)));
        }
        if from_claude && !checking {
            notes.push("Claude learns only whether you saved or cancelled.".into());
        }
        if !notes.is_empty() {
            card.append(&label(&notes.join("\n\n"), &["dim-label"]));
        }

        let (req_desc, req_url) = match &ask {
            Ask::Request { description, url, .. } => (description.clone(), url.clone()),
            Ask::Check => (String::new(), String::new()),
        };
        let link = if req_url.is_empty() { existing.as_ref().map(|e| e.url.clone()).unwrap_or_default() } else { req_url.clone() };
        let group = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
        group.add_css_class("boxed-list");
        if !link.is_empty() {
            let open = adw::ButtonRow::builder().title(format!("Open {}", host(&link))).end_icon_name("adw-external-link-symbolic").build();
            let (root, link) = (card.clone(), link.clone());
            open.connect_activated(move |_| launch(&root, &link));
            group.append(&open);
        }
        let name_row = (kind == FormKind::Add).then(|| adw::EntryRow::builder().title("Name, e.g. GITHUB_TOKEN").build());
        let value_row = adw::PasswordEntryRow::builder().title(if checking { "Expected value" } else { "Value" }).build();
        let desc_row = (!checking).then(|| {
            let text = if req_desc.is_empty() { existing.as_ref().map(|e| e.description.clone()).unwrap_or_default() } else { req_desc.clone() };
            adw::EntryRow::builder().title("Description (optional)").text(text).build()
        });
        let url_row = (!checking).then(|| adw::EntryRow::builder().title("Where to get it: URL (optional)").text(&link).build());
        let ident = existing.as_ref().and_then(|e| e.identity.clone());
        let signin = (!checking).then(|| {
            adw::SwitchRow::builder()
                .title("Get it by signing in")
                .subtitle("OpenID Connect: codey opens your browser to sign in and refreshes the token itself")
                .active(ident.is_some())
                .build()
        });
        let id_rows = (!checking).then(|| {
            let d = ident.clone().unwrap_or_default();
            let row = |title: &str, text: &str| adw::EntryRow::builder().title(title).text(text).build();
            let rows = IdRows {
                issuer: row("Issuer URL", &d.issuer),
                client_id: row("Client id", &d.client_id),
                scopes: row("Scopes", &d.scopes),
                client_secret: row("Client secret (name of a secret, optional)", &d.client_secret),
                redirect: row("Redirect URI (optional)", &d.redirect),
                expander: adw::ExpanderRow::builder().title("Sign-in settings").subtitle(if ident.is_some() { d.provider() } else { String::new() }).expanded(ident.is_none()).build(),
            };
            for r in rows.all() {
                rows.expander.add_row(r);
            }
            rows.expander.add_row(&gtk::ListBoxRow::builder().activatable(false).child(&label(IDENTITY_HELP, &["dim-label", "codey-secrets-help"])).build());
            rows
        });
        if let Some(r) = &name_row {
            group.append(r);
        }
        if let Some(r) = &signin {
            group.append(r);
        }
        group.append(&value_row);
        if let Some(rows) = &id_rows {
            group.append(&rows.expander);
        }
        for r in [&desc_row, &url_row].into_iter().flatten() {
            group.append(r);
        }
        card.append(&group);
        let waiting = label("", &["dim-label"]);
        waiting.set_visible(false);
        card.append(&waiting);
        let error = label("", &["error"]);
        error.set_visible(false);
        card.append(&error);
        let buttons = gtk::Box::builder().spacing(8).halign(gtk::Align::End).build();
        let cancel = gtk::Button::with_label("Cancel");
        let save = gtk::Button::with_label(if checking { "Check" } else { "Save" });
        save.add_css_class("suggested-action");
        buttons.append(&cancel);
        buttons.append(&save);
        card.append(&buttons);
        if let (Some(sw), Some(rows)) = (&signin, &id_rows) {
            let sync = {
                let (value_row, rows, save) = (value_row.clone(), rows.clone(), save.clone());
                move |on: bool| {
                    value_row.set_visible(!on);
                    rows.expander.set_visible(on);
                    save.set_label(if on { "Sign in" } else { "Save" });
                }
            };
            sync(sw.is_active());
            sw.connect_active_notify(move |sw| sync(sw.is_active()));
        }
        let cancel_flag = Arc::new(AtomicBool::new(false));

        let done: Rc<dyn Fn(&str)> = {
            let (wa, wt, kind, value_row, flag) = (Rc::downgrade(self), Rc::downgrade(tab), kind.clone(), value_row.clone(), cancel_flag.clone());
            Rc::new(move |status: &str| {
                flag.store(true, Ordering::Relaxed);
                value_row.set_text("");
                let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) else { return };
                match &kind {
                    FormKind::Pending(id) => app.secrets_answer(&tab, *id, status),
                    _ => app.secrets_next(&tab),
                }
            })
        };
        {
            let done = done.clone();
            cancel.connect_clicked(move |_| done("cancelled"));
        }
        let keys = gtk::EventControllerKey::new();
        {
            let done = done.clone();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    done("cancelled");
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        card.add_controller(keys);

        let submit = {
            let (wa, wt) = (Rc::downgrade(self), Rc::downgrade(tab));
            let (name_row, value_row, desc_row, url_row, error, save) = (name_row.clone(), value_row.clone(), desc_row.clone(), url_row.clone(), error.clone(), save.clone());
            let (signin, id_rows, waiting, card, flag) = (signin.clone(), id_rows.clone(), waiting.clone(), card.clone(), cancel_flag.clone());
            let had_identity = ident.is_some();
            let fixed_name = name.clone();
            let done = done.clone();
            Rc::new(move || {
                let fail = |msg: &str| {
                    error.set_label(msg);
                    error.set_visible(true);
                };
                let name = name_row.as_ref().map(|r| r.text().trim().to_string()).unwrap_or_else(|| fixed_name.clone());
                let value = value_row.text().trim().to_string();
                let identity = signin.as_ref().filter(|s| s.is_active()).and(id_rows.as_ref()).map(IdRows::identity);
                if !keyring::valid_name(&name) {
                    return fail("Name: letters, digits and _, not starting with a digit.");
                }
                if let Some(id) = &identity {
                    if let Err(e) = id.check() {
                        return fail(&e);
                    }
                } else if value.is_empty() {
                    return fail("Enter a value.");
                }
                let desc = desc_row.as_ref().map(|r| r.text().trim().to_string());
                let url = url_row.as_ref().map(|r| r.text().trim().to_string());
                if url.as_deref().is_some_and(|u| !u.is_empty() && !u.starts_with("https://") && !u.starts_with("http://")) {
                    return fail("The URL must start with http:// or https://");
                }
                let mut changes: Vec<(&str, String)> = Vec::new();
                changes.extend(desc.map(|d| ("description", d)));
                changes.extend(url.map(|u| ("url", u)));
                error.set_visible(false);
                save.set_sensitive(false);
                let (wa, wt, error, save, done, waiting, card, flag) = (wa.clone(), wt.clone(), error.clone(), save.clone(), done.clone(), waiting.clone(), card.clone(), flag.clone());
                glib::spawn_future_local(async move {
                    let result = if checking {
                        keyring::lookup(&name).await.map(|stored| if stored.is_some_and(|s| s.trim() == value) { "match" } else { "mismatch" })
                    } else if let Some(id) = identity {
                        changes.extend(id.changes());
                        sign_in(&name, &id, changes, &card, &waiting, flag).await.map(|()| "stored")
                    } else {
                        if had_identity {
                            changes.extend(crate::oidc::Identity::default().changes());
                        }
                        let stored = keyring::store(&name, &value, &changes).await;
                        if stored.is_ok() && had_identity {
                            let _ = keyring::remove_refresh(&name).await;
                        }
                        stored.map(|()| "stored")
                    };
                    waiting.set_visible(false);
                    drop(value);
                    save.set_sensitive(true);
                    match result {
                        Ok(status) => {
                            done(status);
                            if let (Some(app), Some(tab)) = (wa.upgrade(), wt.upgrade()) {
                                if status == "stored" {
                                    app.secrets_status(&tab, &format!("Saved {name}."));
                                }
                                app.secrets_refresh(&tab);
                            }
                        }
                        Err(e) if e == "cancelled" => {}
                        Err(e) => {
                            error.set_label(&e);
                            error.set_visible(true);
                        }
                    }
                });
            })
        };
        {
            let submit = submit.clone();
            save.connect_clicked(move |_| submit());
        }
        let mut rows: Vec<adw::EntryRow> = [name_row.clone(), Some(value_row.clone().upcast::<adw::EntryRow>()), desc_row.clone(), url_row.clone()].into_iter().flatten().collect();
        rows.extend(id_rows.iter().flat_map(|r| r.all().into_iter().cloned()));
        for row in rows {
            let submit = submit.clone();
            row.connect_entry_activated(move |_| submit());
        }

        let slot = tab.secrets.panel.borrow();
        let Some(p) = slot.as_ref() else { return };
        p.form_slot.append(&card);
        let focus: gtk::Widget = match (name_row, ident.is_some()) {
            (Some(r), _) => r.upcast(),
            (None, true) => save.clone().upcast(),
            (None, false) => value_row.upcast(),
        };
        *p.focus.borrow_mut() = Some(focus.clone());
        *tab.secrets.form.borrow_mut() = Some(kind);
        glib::idle_add_local_once(move || {
            focus.grab_focus();
        });
    }

    /// A Bash command about to run: notes the secrets it passes to
    /// `codey secret run`, for "used in this tab".
    pub(crate) fn secrets_seen(self: &Rc<Self>, tab: &Rc<Tab>, data: &Value) {
        let names = run_names(data["tool_input"]["command"].as_str().unwrap_or_default());
        if names.is_empty() {
            return;
        }
        tab.secrets.used.borrow_mut().extend(names);
        self.secrets_rows(tab);
    }
}

#[derive(Clone)]
struct IdRows {
    expander: adw::ExpanderRow,
    issuer: adw::EntryRow,
    client_id: adw::EntryRow,
    scopes: adw::EntryRow,
    client_secret: adw::EntryRow,
    redirect: adw::EntryRow,
}

impl IdRows {
    fn all(&self) -> [&adw::EntryRow; 5] {
        [&self.issuer, &self.client_id, &self.scopes, &self.client_secret, &self.redirect]
    }

    fn identity(&self) -> crate::oidc::Identity {
        let t = |r: &adw::EntryRow| r.text().trim().to_string();
        crate::oidc::Identity {
            issuer: t(&self.issuer).trim_end_matches('/').to_string(),
            client_id: t(&self.client_id),
            scopes: t(&self.scopes),
            client_secret: t(&self.client_secret),
            redirect: t(&self.redirect),
        }
    }
}

/// Runs a sign-in for `name` and stores what it brings back: the access
/// token as the value, the refresh token as its own item.
async fn sign_in(name: &str, id: &crate::oidc::Identity, mut changes: Vec<(&str, String)>, card: &gtk::Box, waiting: &gtk::Label, cancel: Arc<AtomicBool>) -> Result<(), String> {
    let client_secret = if id.client_secret.is_empty() {
        None
    } else {
        Some(keyring::lookup(&id.client_secret).await?.ok_or_else(|| format!("No secret named {} holds the client secret.", id.client_secret))?)
    };
    waiting.set_label(&format!("Finding {}…", id.provider()));
    waiting.set_visible(true);
    let start = id.clone();
    let pending = gio::spawn_blocking(move || crate::oidc::start(&start)).await.map_err(|_| "the sign-in stopped".to_string())??;
    launch(card, &pending.url);
    waiting.set_label("Waiting for the sign-in in your browser…");
    let finish = id.clone();
    let tokens = gio::spawn_blocking(move || pending.finish(&finish, client_secret.as_deref(), cancel)).await.map_err(|_| "the sign-in stopped".to_string())??;
    changes.push(("expires", tokens.expires.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs().to_string()).unwrap_or_default()));
    keyring::store(name, &tokens.access, &changes).await?;
    match &tokens.refresh {
        Some(r) => keyring::store_refresh(name, r).await,
        None => keyring::remove_refresh(name).await,
    }
}

fn launch(widget: &impl IsA<gtk::Widget>, url: &str) {
    let window = widget.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(window.as_ref(), gio::Cancellable::NONE, |_| {});
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_secret_run_commands() {
        assert_eq!(run_names("codey secret run DEV_TOKEN GH:GITHUB_TOKEN -- curl -H x"), vec!["DEV_TOKEN", "GH"]);
        assert_eq!(run_names("cd x && codey secret run 'A' -- y; codey secret run B -- z"), vec!["A", "B"]);
        assert!(run_names("echo secret run").is_empty());
    }
}
