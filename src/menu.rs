use crate::{App, claude, search, state};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;

const CSS: &str = "
.codey-dot { font-size: 10px; }
.codey-ref > contents { padding: 12px 14px; }
.codey-ref-title { font-weight: bold; font-size: 1.1em; }
.codey-ref-state { font-size: 0.85em; font-weight: bold; padding: 1px 8px; border-radius: 99px; background-color: alpha(currentColor, 0.12); }
.codey-ref-state.tone-good { color: #8fbf7f; background-color: alpha(#8fbf7f, 0.15); }
.codey-ref-state.tone-bad { color: #e06c75; background-color: alpha(#e06c75, 0.15); }
.codey-ref-state.tone-warn { color: #e5c07b; background-color: alpha(#e5c07b, 0.15); }
.codey-ref-state.tone-accent { color: #b294bb; background-color: alpha(#b294bb, 0.18); }
.codey-ref-chip { padding: 1px 8px; min-height: 22px; border-radius: 99px; font-size: 0.9em; }
.codey-badge { padding: 0 6px; min-height: 24px; font-size: 0.85em; opacity: 0.8; }
.codey-badge:hover { opacity: 1; }
.codey-dot.busy { color: #f0c674; }
.codey-dot.attn { color: #e8875f; }
.codey-dot.idle { color: alpha(currentColor, 0.3); }
.codey-pill { font-size: smaller; padding: 1px 8px; border-radius: 999px; background-color: alpha(currentColor, 0.1); }
.codey-pill.attn { background-color: alpha(#e8875f, 0.25); }
.codey-menu-heading { margin: 12px 6px 6px 6px; }
.codey-menu-empty { margin: 18px; }
.codey-slide-grip { min-width: 6px; margin-right: -1px; }
.codey-slide-grip:hover { background-color: alpha(@accent_color, 0.5); }
.codey-slide { background-color: @window_bg_color; border-left: 1px solid alpha(currentColor, 0.15); box-shadow: -8px 0 24px alpha(black, 0.35); }
headerbar.codey-header { box-shadow: inset 0 -1px alpha(currentColor, 0.22); padding-bottom: 0; margin: 0; min-height: 40px; }
.top-bar > windowhandle > box { padding: 0; margin: 0; }
headerbar.codey-header > windowhandle > box { padding: 0; }
.codey-tabs { background: none; box-shadow: none; padding: 0; margin: 0; }
.codey-tabs > revealer > box { padding: 0; margin: 0; min-height: 0; background: none; box-shadow: none; border: none; }
headerbar.codey-header > windowhandle { padding-top: 0; padding-bottom: 0; }
headerbar.codey-header > windowhandle > box > widget { margin-bottom: 0; padding-bottom: 0; }
.codey-tabs tabbox { padding: 0; min-height: 0; }
.codey-tabs tabbox > separator { opacity: 0; }
.codey-tablist > button { background: none; box-shadow: none; }
.codey-tablist > button:hover { background-color: alpha(currentColor, 0.07); }
.codey-tablist > button:checked { background-color: alpha(currentColor, 0.12); }
.codey-tabframe { padding: 0; }
headerbar.codey-header { padding-top: 0; padding-bottom: 0; background-image: linear-gradient(alpha(black, 0.08), alpha(black, 0.08)); }
.codey-side { background-color: @headerbar_bg_color; }
.codey-side-end { border-left: 1px solid alpha(currentColor, 0.14); padding: 0 6px 0 0; }
.codey-grip { background-image: radial-gradient(circle, alpha(currentColor, 0.35) 1px, transparent 1.6px); background-size: 6px 6px; background-position: center; }
.codey-tabs tabbox > tabboxchild { border-radius: 8px 8px 0 0; }
.codey-tabs tab { min-height: 34px; margin: 6px 1px 0 1px; border: 1px solid alpha(currentColor, 0.14); border-bottom: none; border-radius: 8px 8px 0 0; background-color: alpha(currentColor, 0.04); }
.codey-tabs tab:hover { background-color: alpha(currentColor, 0.08); }
.codey-tabs tab:selected, .codey-tabs tab:selected:hover, .codey-tabs tab:selected:active, .codey-tabs tab:selected:backdrop, .codey-tabs:backdrop tab:selected { opacity: 1; background-color: #282c34; border-color: alpha(currentColor, 0.22); }
.codey-panel-strip { padding: 4px 2px; border-left: 1px solid alpha(currentColor, 0.1); background-color: alpha(currentColor, 0.03); }
.codey-panel-button { padding: 6px; min-width: 0; min-height: 0; }
.codey-panel-button.codey-panel-active { background-color: alpha(currentColor, 0.14); }
.codey-shell { background-color: #282c34; }
.codey-code-card { background-color: #2e3440; border: 1px solid rgba(255,255,255,.10); border-radius: 8px; padding-bottom: 8px; color: #d8dee9; }
.codey-code-head { padding: 5px 10px; border-bottom: 1px solid rgba(255,255,255,.08); background-color: rgba(255,255,255,.03); border-radius: 8px 8px 0 0; }
.codey-code-path { font-family: monospace; font-weight: 600; font-size: 0.92em; }
.codey-code-range { font-family: monospace; font-size: 0.92em; color: #8d93a1; }
.codey-code-body { padding: 6px 0 0 0; border-left: 3px solid #e8875f; margin: 6px 0 0 0; background-color: rgba(232,135,95,.12); }
.codey-code-ln { font-family: monospace; color: #6b7280; padding: 0 10px 6px 8px; }
.codey-code-text { font-family: monospace; padding: 0 12px 6px 0; }
.codey-code-more { font-size: 0.9em; color: #8d93a1; padding: 4px 12px 0 12px; }
.codey-bubble-tail { color: #e8875f; font-size: 13px; margin: 4px 0 -7px 22px; }
.codey-bubble { background-color: #e8875f; color: #ffffff; border-radius: 10px; padding: 6px 11px; margin: 0 12px 0 12px; }
.codey-shell-head { min-height: 40px; padding: 0 6px 0 12px; background-color: #323232; color: #f0f0f0; border-bottom: 1px solid #1f1f1f; }
.codey-shell-title { font-weight: 700; }
.codey-shell-folder { margin: 0 6px 0 8px; color: #a8a8a8; }
.codey-shell-button { min-width: 28px; min-height: 28px; padding: 0; border-radius: 6px; color: #f0f0f0; }
.codey-shell-button.codey-shell-on { background-color: rgba(255,255,255,.15); }
.codey-secrets-head { min-height: 40px; padding: 0 6px 0 12px; border-bottom: 1px solid alpha(currentColor, 0.1); }
.codey-secrets-body { padding: 12px; }
.codey-secrets-form { padding: 12px; }
.codey-secrets-help { padding: 8px 12px; font-size: 0.9em; }
.codey-secret-expired .subtitle { color: @error_color; opacity: 1; }
.codey-caption { background-color: rgba(12,14,18,.82); color: #f4f4f4; font-size: 26px; font-weight: 500; padding: 10px 24px; border-radius: 10px; margin-bottom: 110px; opacity: 0; transition: opacity 180ms ease-out; }
.codey-caption.shown { opacity: 1; }
";

pub const TAB_WIDTH: i32 = 200;

pub fn install_css(display: &gtk::gdk::Display) {
    let css = gtk::CssProvider::new();
    css.load_from_string(CSS);
    gtk::style_context_add_provider_for_display(
        display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn ago(secs: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let d = now.saturating_sub(secs);
    match d {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", d / 60),
        3600..86400 => format!("{} h ago", d / 3600),
        _ => format!("{} d ago", d / 86400),
    }
}

fn short_folder(path: &str) -> String {
    let home = state::home_dir();
    if path.is_empty() || path == home {
        return String::new();
    }
    let display = match path.strip_prefix(&format!("{home}/")) {
        Some(rest) => format!("~/{rest}"),
        None => path.to_string(),
    };
    let parts: Vec<&str> = display.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() > 3 {
        format!("…/{}", parts[parts.len() - 2..].join("/"))
    } else {
        display
    }
}

#[derive(Clone, Copy)]
enum Status {
    Busy,
    Attention,
    Idle,
}

fn dot(status: Status) -> gtk::Label {
    let l = gtk::Label::new(Some("●"));
    l.add_css_class("codey-dot");
    l.add_css_class(match status {
        Status::Busy => "busy",
        Status::Attention => "attn",
        Status::Idle => "idle",
    });
    l.set_valign(gtk::Align::Center);
    l
}

fn pill(text: &str, attention: bool) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.add_css_class("codey-pill");
    if attention {
        l.add_css_class("attn");
    }
    l.set_valign(gtk::Align::Center);
    l
}

fn session_row(title: &str, subtitle: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(title)
        .use_markup(false)
        .activatable(true)
        .title_lines(1)
        .subtitle_lines(3)
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row
}

fn section(parent: &gtk::Box, title: &str) -> gtk::ListBox {
    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("heading");
    heading.add_css_class("codey-menu-heading");
    parent.append(&heading);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    list.add_css_class("boxed-list");
    parent.append(&list);
    list
}

fn tab_status(working: bool, attention: bool) -> Status {
    if attention {
        Status::Attention
    } else if working {
        Status::Busy
    } else {
        Status::Idle
    }
}

fn decorate_tab_row(row: &adw::ActionRow, status: Status, current: bool) {
    row.add_prefix(&dot(status));
    match status {
        Status::Busy => {
            let spinner = gtk::Spinner::builder()
                .spinning(true)
                .valign(gtk::Align::Center)
                .build();
            row.add_suffix(&spinner);
        }
        Status::Attention => row.add_suffix(&pill("needs you", true)),
        Status::Idle => {}
    }
    if current {
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        check.set_valign(gtk::Align::Center);
        row.add_suffix(&check);
    }
}

fn clear(b: &gtk::Box) {
    while let Some(child) = b.first_child() {
        b.remove(&child);
    }
}

pub fn build(app: &Rc<App>) -> adw::SplitButton {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("Search sessions")
        .hexpand(true)
        .build();
    let deep = gtk::ToggleButton::builder()
        .label("Deep")
        .tooltip_text("Search what was said, not just session names")
        .build();
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.add_css_class("linked");
    bar.append(&entry);
    bar.append(&deep);

    let sections = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(560)
        .propagate_natural_height(true)
        .child(&sections)
        .build();
    let message = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    message.add_css_class("error");

    let new_session = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("tab-new-symbolic")
                .label("New session")
                .build(),
        )
        .action_name("win.new-tab")
        .build();
    new_session.add_css_class("pill");
    let new_in_folder = gtk::Button::builder()
        .child(
            &adw::ButtonContent::builder()
                .icon_name("folder-new-symbolic")
                .label("New session in folder…")
                .build(),
        )
        .action_name("win.new-tab-in")
        .tooltip_text("Pick the folder to start Claude in (Ctrl+Shift+O)")
        .build();
    new_in_folder.add_css_class("pill");
    let new_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    new_buttons.set_halign(gtk::Align::Center);
    new_buttons.append(&new_session);
    new_buttons.append(&new_in_folder);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_width_request(440);
    content.append(&bar);
    content.append(&message);
    content.append(&scroller);
    content.append(&new_buttons);
    let popover = gtk::Popover::builder().child(&content).build();
    {
        let popover = popover.clone();
        new_in_folder.connect_clicked(move |_| popover.popdown());
    }

    let button = adw::SplitButton::builder()
        .icon_name("tab-new-symbolic")
        .tooltip_text("New session (Ctrl+Shift+T)")
        .dropdown_tooltip("Sessions: open tabs, recent, search (Ctrl+Shift+F)")
        .action_name("win.new-tab")
        .popover(&popover)
        .build();

    let generation = Rc::new(Cell::new(0u64));
    let open_session: Rc<dyn Fn(&str)> = {
        let app = Rc::downgrade(app);
        let popover = popover.clone();
        let message = message.clone();
        Rc::new(move |id: &str| {
            let Some(app) = app.upgrade() else { return };
            match app.open_session(id) {
                Ok(()) => {
                    message.set_visible(false);
                    popover.popdown();
                }
                Err(e) => {
                    message.set_label(&e);
                    message.set_visible(true);
                }
            }
        })
    };

    let refresh: Rc<dyn Fn()> = {
        let app = Rc::downgrade(app);
        let sections = sections.clone();
        let entry = entry.clone();
        let deep = deep.clone();
        let generation = generation.clone();
        let open_session = open_session.clone();
        Rc::new(move || {
            let Some(app) = app.upgrade() else { return };
            let query = entry.text().trim().to_string();
            let deep_search = deep.is_active() && !query.is_empty();
            let gen_now = generation.get() + 1;
            generation.set(gen_now);
            let open: Vec<(Option<String>, String, String, Status, bool)> = app
                .tabs
                .borrow()
                .iter()
                .map(|t| {
                    let r = t.record.borrow();
                    (
                        r.session_id.clone(),
                        t.page.title().to_string(),
                        r.cwd.clone(),
                        tab_status(
                            t.running.get() && t.was_busy.get(),
                            t.page.needs_attention(),
                        ),
                        app.is_selected(t),
                    )
                })
                .collect();
            let sections = sections.clone();
            let generation = generation.clone();
            let open_session = open_session.clone();
            glib::spawn_future_local(async move {
                let q = query.clone();
                let hits = gio::spawn_blocking(move || {
                    let hits = search::search(&q, deep_search, 40);
                    let sessions = claude::live_sessions();
                    hits.into_iter()
                        .map(|h| {
                            let elsewhere =
                                claude::running_elsewhere(&sessions, &h.session_id).is_some();
                            (h, elsewhere)
                        })
                        .collect::<Vec<_>>()
                })
                .await
                .unwrap_or_default();
                if generation.get() != gen_now {
                    return;
                }
                clear(&sections);
                let open_ids: Vec<String> = open.iter().filter_map(|o| o.0.clone()).collect();
                let q_lower = query.to_lowercase();
                if !deep_search {
                    let shown: Vec<_> = open
                        .iter()
                        .filter(|(_, title, cwd, _, _)| {
                            q_lower.is_empty()
                                || title.to_lowercase().contains(&q_lower)
                                || cwd.to_lowercase().contains(&q_lower)
                        })
                        .collect();
                    if !shown.is_empty() {
                        let list = section(&sections, "Open tabs");
                        for (id, title, cwd, status, current) in shown {
                            let row = session_row(title, &short_folder(cwd));
                            decorate_tab_row(&row, *status, *current);
                            if let Some(id) = id.clone() {
                                let open_session = open_session.clone();
                                row.connect_activated(move |_| open_session(&id));
                            }
                            list.append(&row);
                        }
                    }
                }
                let rest: Vec<_> = hits
                    .into_iter()
                    .filter(|(h, _)| deep_search || !open_ids.contains(&h.session_id))
                    .take(if query.is_empty() { 10 } else { 40 })
                    .collect();
                let heading = if query.is_empty() {
                    "Recent sessions".to_string()
                } else if deep_search {
                    format!("Sessions mentioning “{query}”")
                } else {
                    format!("Sessions matching “{query}”")
                };
                if rest.is_empty() {
                    if !query.is_empty() {
                        let empty = gtk::Label::builder().label("No sessions found").build();
                        empty.add_css_class("dim-label");
                        empty.add_css_class("codey-menu-empty");
                        sections.append(&empty);
                    }
                } else {
                    let list = section(&sections, &heading);
                    for (h, elsewhere) in rest {
                        let mut meta: Vec<String> = vec![
                            short_folder(h.cwd.as_deref().unwrap_or("")),
                            ago(h.modified),
                        ];
                        if deep_search && h.matches > 0 {
                            meta.push(format!(
                                "{} match{}",
                                h.matches,
                                if h.matches == 1 { "" } else { "es" }
                            ));
                        }
                        let mut subtitle = meta
                            .into_iter()
                            .filter(|m| !m.is_empty())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        if let Some(s) = &h.snippet {
                            subtitle.push('\n');
                            subtitle.push_str(s);
                        }
                        let row = session_row(
                            h.title.as_deref().unwrap_or("Untitled session"),
                            &subtitle,
                        );
                        if open_ids.contains(&h.session_id) {
                            row.add_suffix(&pill("open", false));
                        } else if elsewhere {
                            row.add_suffix(&pill("in another terminal", false));
                        }
                        let id = h.session_id.clone();
                        let open_session = open_session.clone();
                        row.connect_activated(move |_| open_session(&id));
                        list.append(&row);
                    }
                }
            });
        })
    };

    {
        let refresh = refresh.clone();
        let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::new(Cell::new(None));
        entry.connect_search_changed(move |_| {
            if let Some(id) = pending.take() {
                id.remove();
            }
            let refresh = refresh.clone();
            let pending2 = pending.clone();
            pending.set(Some(glib::timeout_add_local_once(
                std::time::Duration::from_millis(200),
                move || {
                    pending2.set(None);
                    refresh();
                },
            )));
        });
    }
    {
        let refresh = refresh.clone();
        deep.connect_toggled(move |_| refresh());
    }
    {
        let refresh = refresh.clone();
        let entry = entry.clone();
        let message = message.clone();
        popover.connect_show(move |_| {
            message.set_visible(false);
            refresh();
            entry.grab_focus();
        });
    }
    {
        let sections = sections.clone();
        entry.connect_activate(move |_| {
            let mut child = sections.first_child();
            while let Some(w) = child {
                if let Ok(list) = w.clone().downcast::<gtk::ListBox>()
                    && let Some(row) = list.row_at_index(0)
                {
                    row.emit_activate();
                    break;
                }
                child = w.next_sibling();
            }
        });
    }
    button
}

pub fn tab_list(view: &adw::TabView) -> gtk::MenuButton {
    let sections = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(520)
        .propagate_natural_height(true)
        .child(&sections)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_margin_top(6);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.set_width_request(340);
    content.append(&scroller);
    let popover = gtk::Popover::builder().child(&content).build();
    let button = gtk::MenuButton::builder()
        .icon_name("pan-down-symbolic")
        .tooltip_text("All tabs (Ctrl+Shift+A)")
        .popover(&popover)
        .build();
    button.add_css_class("flat");
    {
        let view = view.clone();
        let sections = sections.clone();
        let popover2 = popover.clone();
        popover.connect_show(move |_| {
            clear(&sections);
            let list = section(
                &sections,
                &format!(
                    "{} tab{}",
                    view.n_pages(),
                    if view.n_pages() == 1 { "" } else { "s" }
                ),
            );
            let selected = view.selected_page();
            for i in 0..view.n_pages() {
                let page = view.nth_page(i);
                let tooltip = page.tooltip().map(|t| t.to_string()).unwrap_or_default();
                let folder = short_folder(tooltip.lines().next().unwrap_or(""));
                let row = session_row(&page.title(), &folder);
                decorate_tab_row(
                    &row,
                    tab_status(page.is_loading(), page.needs_attention()),
                    Some(&page) == selected.as_ref(),
                );
                let view = view.clone();
                let popover = popover2.clone();
                row.connect_activated(move |_| {
                    view.set_selected_page(&page);
                    popover.popdown();
                });
                list.append(&row);
            }
            if let Some(first) = list.row_at_index(0) {
                first.grab_focus();
            }
        });
    }
    button
}
