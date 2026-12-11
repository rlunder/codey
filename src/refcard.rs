//! Clickable references in terminals: plug-ins say what a reference looks like
//! (`DUT-1751`, `#1045`, …); clicking one opens a popover card with what the
//! plug-ins know about it, its related items and the tab working on it.

use crate::plugin::{self, Plugin, Runner};
use crate::{App, Tab};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use vte::prelude::*;

const PCRE2_UTF: u32 = 0x0008_0000;
const PCRE2_MULTILINE: u32 = 0x0000_0400;

struct View {
    app: Weak<App>,
    tab: Weak<Tab>,
    popover: gtk::Popover,
    body: gtk::Box,
    history: RefCell<Vec<String>>,
    showing: RefCell<String>,
    generation: Cell<u64>,
}

struct Looked {
    cards: Vec<(usize, Value)>,
    errors: Vec<String>,
    tab_branches: Vec<(String, Vec<String>)>,
    context: Value,
}

impl App {
    pub(crate) fn load_plugins(self: &Rc<Self>) {
        self.reload_plugins(|| {});
    }

    /// Finds and checks the plug-ins again (after a login, or a switch in
    /// Settings), then calls `done`. A newer reload wins over an older one.
    pub(crate) fn reload_plugins(self: &Rc<Self>, done: impl FnOnce() + 'static) {
        let weak = Rc::downgrade(self);
        let generation = self.plugins_generation.get() + 1;
        self.plugins_generation.set(generation);
        let turned_off = self.config.borrow().plugins_off.clone();
        glib::spawn_future_local(async move {
            let Ok(found) = gio::spawn_blocking(move || plugin::find_all(&turned_off)).await else { return };
            let Some(app) = weak.upgrade() else { return };
            if app.plugins_generation.get() != generation {
                return;
            }
            let plugins: Vec<Plugin> = found.into_iter().map(Plugin::compile).collect();
            for p in &plugins {
                match &p.off {
                    Some(why) => eprintln!("codey: plug-in {} is off: {why}", p.runner.name),
                    None => eprintln!("codey: plug-in {} is on ({} patterns)", p.runner.name, p.patterns.len()),
                }
            }
            *app.plugins.borrow_mut() = Rc::new(plugins);
            app.plugins_loaded.set(true);
            let waiting: Vec<gio::SocketConnection> = app.instructions_waiting.borrow_mut().drain(..).collect();
            for conn in waiting {
                crate::pane::reply_later(conn, app.plugin_instructions());
            }
            app.ref_terms.borrow_mut().retain(|w| w.upgrade().is_some());
            let terms: Vec<vte::Terminal> = app.ref_terms.borrow().iter().filter_map(|w| w.upgrade()).collect();
            for term in terms {
                app.add_ref_regexes(&term);
            }
            app.refresh_badges();
            done();
        });
    }

    /// The `mcp-instructions` answer: lines from the plug-ins that are on.
    pub(crate) fn plugin_instructions(&self) -> serde_json::Value {
        let lines: Vec<String> = self.plugins.borrow().iter().filter(|p| p.off.is_none()).filter_map(|p| p.instructions.clone()).collect();
        serde_json::json!({ "ok": true, "lines": lines })
    }

    pub(crate) fn plugin_findings(&self) -> Vec<crate::doctor::Finding> {
        self.plugins
            .borrow()
            .iter()
            .map(|p| {
                let area = format!("plug-in {}", p.runner.name);
                match &p.off {
                    None => crate::doctor::Finding::ok(&area, format!("on: {}", p.runner.description)),
                    Some(why) => crate::doctor::Finding::ok(&area, format!("off ({why}): {}", p.runner.description)),
                }
            })
            .collect()
    }

    fn add_ref_regexes(&self, term: &vte::Terminal) {
        term.match_remove_all();
        for p in self.plugins.borrow().iter().filter(|p| p.off.is_none()) {
            for pattern in &p.patterns {
                match vte::Regex::for_match(pattern, PCRE2_UTF | PCRE2_MULTILINE) {
                    Ok(regex) => {
                        let tag = term.match_add_regex(&regex, 0);
                        term.match_set_cursor_name(tag, "pointer");
                    }
                    Err(e) => eprintln!("codey: plug-in {}: pattern {pattern}: {e}", p.runner.name),
                }
            }
        }
    }

    /// Makes plug-in references in `term` clickable; `tab` is whose context and prompt they use.
    pub(crate) fn attach_refs(self: &Rc<Self>, term: &vte::Terminal, tab: &Rc<Tab>) {
        self.ref_terms.borrow_mut().push(term.downgrade());
        self.add_ref_regexes(term);
        let raw = gtk::EventControllerLegacy::new();
        raw.set_propagation_phase(gtk::PropagationPhase::Capture);
        let pressed_at: Rc<Cell<Option<(f64, f64, u32)>>> = Rc::new(Cell::new(None));
        let (weak_app, weak_tab) = (Rc::downgrade(self), Rc::downgrade(tab));
        raw.connect_event(move |controller, event| {
            let button = event.downcast_ref::<gtk::gdk::ButtonEvent>().map(|b| b.button());
            if button != Some(1) {
                return glib::Propagation::Proceed;
            }
            let Some(term) = controller.widget().and_downcast::<vte::Terminal>() else { return glib::Propagation::Proceed };
            let Some((x, y)) = widget_point(&term, event) else { return glib::Propagation::Proceed };
            match event.event_type() {
                gtk::gdk::EventType::ButtonPress => pressed_at.set(Some((x, y, event.time()))),
                gtk::gdk::EventType::ButtonRelease => {
                    let Some((px, py, t)) = pressed_at.take() else { return glib::Propagation::Proceed };
                    let plain = !event.modifier_state().intersects(gtk::gdk::ModifierType::SHIFT_MASK | gtk::gdk::ModifierType::CONTROL_MASK);
                    if plain && (px - x).abs() <= 3.0 && (py - y).abs() <= 3.0 && event.time().wrapping_sub(t) < 600 {
                        if let (Some(text), _) = term.check_match_at(x, y)
                            && let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade())
                        {
                            let text = text.trim().to_string();
                            glib::idle_add_local_once(move || app.show_ref(&tab, &term, x, y, &text));
                        }
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        term.add_controller(raw);
    }

    pub(crate) fn tab_roots(&self, tab: &Tab) -> Vec<String> {
        let record = tab.record.borrow();
        crate::files::all_roots(&record.cwd, &record.repos, &tab.files.extra.borrow())
    }

    pub(crate) fn show_ref(self: &Rc<Self>, tab: &Rc<Tab>, anchor: &impl IsA<gtk::Widget>, x: f64, y: f64, text: &str) {
        let popover = gtk::Popover::new();
        popover.add_css_class("codey-ref");
        popover.set_parent(anchor);
        popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        let below = y < anchor.as_ref().height() as f64 / 2.0;
        popover.set_position(if below { gtk::PositionType::Bottom } else { gtk::PositionType::Top });
        let body = gtk::Box::new(gtk::Orientation::Vertical, 8);
        body.set_width_request(420);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(560)
            .child(&body)
            .build();
        popover.set_child(Some(&scroll));
        let view = Rc::new(View {
            app: Rc::downgrade(self),
            tab: Rc::downgrade(tab),
            popover: popover.clone(),
            body,
            history: RefCell::new(Vec::new()),
            showing: RefCell::new(String::new()),
            generation: Cell::new(0),
        });
        let keep = RefCell::new(Some(view.clone()));
        popover.connect_closed(move |p| {
            keep.take();
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        open(&view, text, false);
        popover.popup();
    }
}

/// An event's position in `widget`'s coordinates (events come in surface coordinates).
fn widget_point(widget: &impl IsA<gtk::Widget>, event: &gtk::gdk::Event) -> Option<(f64, f64)> {
    let (x, y) = event.position()?;
    let native = widget.native()?;
    let (sx, sy) = native.surface_transform();
    let p = native.compute_point(widget, &gtk::graphene::Point::new((x - sx) as f32, (y - sy) as f32))?;
    Some((p.x() as f64, p.y() as f64))
}

/// Pastes `text` into Claude's prompt without sending it.
pub(crate) fn paste_to_prompt(tab: &Tab, text: &str) {
    tab.term.feed_child(b"\x1b[200~");
    tab.term.feed_child(format!("{text} ").as_bytes());
    tab.term.feed_child(b"\x1b[201~");
    tab.prompt_dirty.set(true);
    tab.term.grab_focus();
}

fn clear(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

fn label(text: &str, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .max_width_chars(56)
        .build();
    for c in classes {
        l.add_css_class(c);
    }
    l
}

fn head(view: &Rc<View>, text: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    if !view.history.borrow().is_empty() {
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.add_css_class("flat");
        back.set_tooltip_text(Some("Back"));
        let weak = Rc::downgrade(view);
        back.connect_clicked(move |_| {
            let Some(view) = weak.upgrade() else { return };
            let prev = view.history.borrow_mut().pop();
            if let Some(prev) = prev {
                open(&view, &prev, false);
            }
        });
        row.append(&back);
    }
    let l = label(text, &["dim-label", "caption"]);
    l.set_hexpand(true);
    row.append(&l);
    row
}

fn relayout(view: &View) {
    if view.popover.is_visible() {
        view.popover.present();
    }
}

fn open(view: &Rc<View>, text: &str, push: bool) {
    let Some(app) = view.app.upgrade() else { return };
    let Some(tab) = view.tab.upgrade() else { return };
    if push {
        let current = view.showing.borrow().clone();
        view.history.borrow_mut().push(current);
    }
    *view.showing.borrow_mut() = text.to_string();
    let generation = view.generation.get() + 1;
    view.generation.set(generation);

    clear(&view.body);
    view.body.append(&head(view, text));
    let spinner = adw::Spinner::new();
    spinner.set_size_request(24, 24);
    spinner.set_margin_top(12);
    spinner.set_margin_bottom(12);
    view.body.append(&spinner);

    let plugins = app.plugins.borrow().clone();
    let claimed: Vec<(usize, Runner)> = plugins
        .iter()
        .enumerate()
        .filter(|(_, p)| p.off.is_none() && p.claims(text))
        .map(|(i, p)| (i, p.runner.clone()))
        .collect();
    let roots = app.tab_roots(&tab);
    let tabs: Vec<(String, Vec<String>)> = app.tabs.borrow().iter().map(|t| (t.uid.clone(), app.tab_roots(t))).collect();
    let reference = text.to_string();
    let weak = Rc::downgrade(view);
    glib::spawn_future_local(async move {
        let looked = gio::spawn_blocking(move || {
            let context = plugin::context(&roots);
            let mut cards = Vec::new();
            let mut errors = Vec::new();
            for (i, runner) in &claimed {
                match runner.call(&json!({"request": "lookup", "ref": reference, "context": context})) {
                    Ok(answer) => cards.extend(answer["cards"].as_array().into_iter().flatten().map(|c| (*i, c.clone()))),
                    Err(e) => errors.push(format!("{}: {e}", runner.name)),
                }
            }
            let tab_branches = tabs
                .into_iter()
                .map(|(uid, roots)| (uid, roots.iter().filter_map(|r| plugin::git(r, &["rev-parse", "--abbrev-ref", "HEAD"])).collect()))
                .collect();
            Looked { cards, errors, tab_branches, context }
        })
        .await;
        let Some(view) = weak.upgrade() else { return };
        if view.generation.get() != generation {
            return;
        }
        let Ok(looked) = looked else { return };
        show_cards(&view, &plugins, looked, generation);
    });
}

fn show_cards(view: &Rc<View>, plugins: &Rc<Vec<Plugin>>, looked: Looked, generation: u64) {
    let Some(app) = view.app.upgrade() else { return };
    let text = view.showing.borrow().clone();
    clear(&view.body);
    if looked.cards.is_empty() {
        view.body.append(&head(view, &text));
        let why = if looked.errors.is_empty() { "No plug-in knows this reference.".to_string() } else { looked.errors.join("\n") };
        view.body.append(&label(&why, &["dim-label"]));
        relayout(view);
        return;
    }
    if !view.history.borrow().is_empty() {
        view.body.append(&head(view, ""));
    }
    for (n, (index, card)) in looked.cards.iter().enumerate() {
        if n > 0 {
            view.body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
        let widget = card_widget(view, &app, plugins, *index, card, &looked.tab_branches);
        view.body.append(&widget);
        ask_related(view, plugins, *index, card, &looked.context, &widget, generation);
    }
    relayout(view);
}

fn card_widget(view: &Rc<View>, app: &Rc<App>, plugins: &[Plugin], index: usize, card: &Value, tab_branches: &[(String, Vec<String>)]) -> gtk::Box {
    let s = |key: &str| card[key].as_str().unwrap_or_default().to_string();
    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let kind = label(&format!("{} · {}", s("kind"), s("id")), &["dim-label", "caption"]);
    kind.set_hexpand(true);
    kind.set_selectable(true);
    top.append(&kind);
    if let Some(state) = card["state"]["label"].as_str() {
        let pill = gtk::Label::new(Some(state));
        pill.add_css_class("codey-ref-state");
        pill.add_css_class(&format!("tone-{}", card["state"]["tone"].as_str().unwrap_or("neutral")));
        pill.set_valign(gtk::Align::Center);
        top.append(&pill);
    }
    b.append(&top);
    let title = label(&s("title"), &["codey-ref-title"]);
    title.set_selectable(true);
    b.append(&title);

    let grid = gtk::Grid::builder().column_spacing(12).row_spacing(3).build();
    for (row, fact) in card["facts"].as_array().into_iter().flatten().enumerate() {
        let (Some(k), Some(v)) = (fact[0].as_str(), fact[1].as_str()) else { continue };
        if v.is_empty() {
            continue;
        }
        let key = label(k, &["dim-label"]);
        key.set_valign(gtk::Align::Start);
        let value = label(v, &[]);
        value.set_selectable(true);
        value.set_hexpand(true);
        grid.attach(&key, 0, row as i32, 1, 1);
        grid.attach(&value, 1, row as i32, 1, 1);
    }
    b.append(&grid);

    let own_id = s("id");
    let mut chips: Vec<String> = card["refs"].as_array().into_iter().flatten().filter_map(|r| r.as_str().map(String::from)).collect();
    let mut scan = s("title");
    for branch in card["branches"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        scan.push(' ');
        scan.push_str(branch);
    }
    for (i, found) in plugin::refs_in(plugins, &scan) {
        if i != index && !chips.contains(&found) {
            chips.push(found);
        }
    }
    chips.retain(|c| *c != own_id && *c != *view.showing.borrow());
    if !chips.is_empty() {
        let flow = chip_row();
        for c in chips {
            flow.append(&chip(view, &c, &c));
        }
        b.append(&section("Mentions"));
        b.append(&flow);
    }

    let branches: Vec<String> = card["branches"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
    let working: Vec<Rc<Tab>> = app
        .tabs
        .borrow()
        .iter()
        .filter(|t| {
            tab_branches
                .iter()
                .find(|(uid, _)| *uid == t.uid)
                .is_some_and(|(_, bs)| bs.iter().any(|tb| branches.iter().any(|c| plugin::branch_has(tb, c))))
        })
        .cloned()
        .collect();
    if !working.is_empty() {
        b.append(&section("Being worked on in"));
        let flow = chip_row();
        for t in working {
            let name = crate::title_for(&t.record.borrow());
            let button = gtk::Button::with_label(&name);
            button.add_css_class("codey-ref-chip");
            button.set_tooltip_text(Some("Go to this tab"));
            let (weak_app, weak_tab, popover) = (Rc::downgrade(app), Rc::downgrade(&t), view.popover.clone());
            button.connect_clicked(move |_| {
                popover.popdown();
                if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                    app.select(&tab);
                    tab.term.grab_focus();
                }
            });
            flow.append(&button);
        }
        b.append(&flow);
    }

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    actions.set_margin_top(4);
    for link in card["links"].as_array().into_iter().flatten() {
        let (Some(text), Some(url)) = (link["label"].as_str(), link["url"].as_str()) else { continue };
        let button = gtk::Button::with_label(text);
        button.set_tooltip_text(Some(url));
        let (url, popover) = (url.to_string(), view.popover.clone());
        button.connect_clicked(move |button| {
            let window = button.root().and_downcast::<gtk::Window>();
            gtk::UriLauncher::new(&url).launch(window.as_ref(), None::<&gio::Cancellable>, |_| {});
            popover.popdown();
        });
        actions.append(&button);
    }
    let note = s("note");
    if !note.is_empty() {
        let add = gtk::Button::with_label("Add to prompt");
        add.set_tooltip_text(Some("Paste this summary into Claude's prompt, without sending it"));
        let (weak_tab, popover) = (view.tab.clone(), view.popover.clone());
        add.connect_clicked(move |_| {
            popover.popdown();
            if let Some(tab) = weak_tab.upgrade() {
                paste_to_prompt(&tab, &note);
            }
        });
        actions.append(&add);
    }
    b.append(&actions);
    b
}

fn section(text: &str) -> gtk::Label {
    let l = label(text, &["dim-label", "caption"]);
    l.set_margin_top(4);
    l
}

fn chip_row() -> gtk::FlowBox {
    gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(4)
        .row_spacing(4)
        .max_children_per_line(6)
        .build()
}

fn chip(view: &Rc<View>, text: &str, reference: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let l = gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(48).build();
    button.set_child(Some(&l));
    button.add_css_class("codey-ref-chip");
    let (weak, reference) = (Rc::downgrade(view), reference.to_string());
    button.connect_clicked(move |_| {
        if let Some(view) = weak.upgrade() {
            open(&view, &reference, true);
        }
    });
    button
}

fn ask_related(view: &Rc<View>, plugins: &Rc<Vec<Plugin>>, index: usize, card: &Value, context: &Value, into: &gtk::Box, generation: u64) {
    let id = card["id"].as_str().unwrap_or_default().to_string();
    let others: Vec<Runner> = plugins
        .iter()
        .enumerate()
        .filter(|(i, p)| *i != index && p.off.is_none())
        .map(|(_, p)| p.runner.clone())
        .collect();
    if others.is_empty() || id.is_empty() {
        return;
    }
    let context = context.clone();
    let (weak, into) = (Rc::downgrade(view), into.clone());
    glib::spawn_future_local(async move {
        let items = gio::spawn_blocking(move || {
            others
                .iter()
                .filter_map(|r| r.call(&json!({"request": "related", "ref": id, "context": context})).ok())
                .flat_map(|a| a["items"].as_array().cloned().unwrap_or_default())
                .collect::<Vec<Value>>()
        })
        .await
        .unwrap_or_default();
        let Some(view) = weak.upgrade() else { return };
        if view.generation.get() != generation || items.is_empty() {
            return;
        }
        let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
        for item in &items {
            let (Some(reference), Some(text)) = (item["ref"].as_str(), item["label"].as_str()) else { continue };
            let shown = match item["state"].as_str() {
                Some(state) if !state.is_empty() => format!("{text}  ·  {state}"),
                _ => text.to_string(),
            };
            let button = chip(&view, &shown, reference);
            button.set_halign(gtk::Align::Start);
            list.append(&button);
        }
        let at = into.last_child();
        let heading = section("Related");
        into.insert_child_after(&heading, at.and_then(|a| a.prev_sibling()).as_ref());
        into.insert_child_after(&list, Some(&heading));
        relayout(&view);
    });
}

impl App {
    /// The tab's name with its plug-in badges after it, e.g. "core 5.x  DUT-1751 · #1045 ✓".
    pub(crate) fn retitle(&self, tab: &Tab) {
        let name = crate::title_for(&tab.record.borrow());
        let badges = tab.badges.borrow();
        if badges.is_empty() {
            tab.page.set_title(&name);
        } else {
            let texts: Vec<&str> = badges.iter().map(|(t, _)| t.as_str()).collect();
            tab.page.set_title(&format!("{name}  {}", texts.join(" · ")));
        }
    }

    /// Shows the selected tab's badges in each window's header as clickable references.
    pub(crate) fn sync_badges(self: &Rc<Self>) {
        for win in self.wins() {
            clear(&win.badges);
            let Some(tab) = win.view.selected_page().and_then(|p| self.tab_for_page(&p)) else { continue };
            for (text, reference) in tab.badges.borrow().iter() {
                let button = gtk::Button::with_label(text);
                button.add_css_class("flat");
                button.add_css_class("codey-badge");
                button.set_valign(gtk::Align::Center);
                button.set_tooltip_text(Some(&format!("What is {reference}?")));
                let (weak_app, weak_tab, reference) = (Rc::downgrade(self), Rc::downgrade(&tab), reference.clone());
                button.connect_clicked(move |button| {
                    if let (Some(app), Some(tab)) = (weak_app.upgrade(), weak_tab.upgrade()) {
                        let (w, h) = (button.width() as f64, button.height() as f64);
                        app.show_ref(&tab, button, w / 2.0, h, &reference);
                    }
                });
                win.badges.append(&button);
            }
        }
    }

    /// Asks the plug-ins for badges. Each (repository, branch, plug-in) is
    /// asked once however many tabs share it, and again only after the wait
    /// its answer asked for (three times longer when no selected tab has it).
    pub(crate) fn refresh_badges(self: &Rc<Self>) {
        if self.badges_running.replace(true) {
            return;
        }
        let plugins = self.plugins.borrow().clone();
        let runners: Vec<(Runner, Vec<String>)> = plugins
            .iter()
            .filter(|p| p.off.is_none())
            .map(|p| (p.runner.clone(), p.patterns.clone()))
            .collect();
        let tabs: Vec<(String, bool, Vec<String>)> = self
            .tabs
            .borrow()
            .iter()
            .map(|t| (t.uid.clone(), self.is_selected(t), self.tab_roots(t)))
            .collect();
        let cache = self.badge_cache.borrow().clone();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let now = std::time::Instant::now();
                let mut cache = cache;
                let mut roots: Vec<(String, bool)> = Vec::new();
                for (_, selected, rs) in &tabs {
                    for r in rs.iter().filter(|r| std::path::Path::new(r).join(".git").exists()).take(4) {
                        match roots.iter_mut().find(|(x, _)| x == r) {
                            Some(e) => e.1 |= *selected,
                            None => roots.push((r.clone(), *selected)),
                        }
                    }
                }
                let mut branch_of = std::collections::HashMap::new();
                for (root, selected) in &roots {
                    let repo = plugin::repo_info(root);
                    let branch = repo["branch"].as_str().unwrap_or_default().to_string();
                    branch_of.insert(root.clone(), branch.clone());
                    for (runner, patterns) in &runners {
                        let key = (root.clone(), branch.clone(), runner.name.clone());
                        if cache.get(&key).is_some_and(|(due, _)| *due > now) {
                            continue;
                        }
                        let answer = runner.call(&json!({"request": "badge", "repo": repo, "patterns": patterns})).unwrap_or_default();
                        let badge = match (answer["text"].as_str(), answer["ref"].as_str()) {
                            (Some(t), Some(r)) => Some((t.to_string(), r.to_string())),
                            _ => None,
                        };
                        let wait = answer["refresh"].as_u64().unwrap_or(300).max(30) * if *selected { 1 } else { 3 };
                        cache.insert(key, (now + std::time::Duration::from_secs(wait), badge));
                    }
                }
                cache.retain(|(root, branch, _), _| branch_of.get(root) == Some(branch));
                let out: Vec<(String, Vec<(String, String)>)> = tabs
                    .iter()
                    .map(|(uid, _, rs)| {
                        let mut badges: Vec<(String, String)> = Vec::new();
                        for r in rs {
                            let Some(branch) = branch_of.get(r) else { continue };
                            for (runner, _) in &runners {
                                if let Some((_, Some(b))) = cache.get(&(r.clone(), branch.clone(), runner.name.clone()))
                                    && !badges.iter().any(|(_, x)| *x == b.1)
                                {
                                    badges.push(b.clone());
                                }
                            }
                        }
                        (uid.clone(), badges)
                    })
                    .collect();
                (out, cache)
            })
            .await;
            let Some(app) = weak.upgrade() else { return };
            app.badges_running.set(false);
            let Ok((all, cache)) = result else { return };
            *app.badge_cache.borrow_mut() = cache;
            for (uid, badges) in all {
                let tab = app.tabs.borrow().iter().find(|t| t.uid == uid).cloned();
                if let Some(tab) = tab
                    && *tab.badges.borrow() != badges
                {
                    *tab.badges.borrow_mut() = badges;
                    app.retitle(&tab);
                }
            }
            app.sync_badges();
            let tabs: Vec<Rc<Tab>> = app.tabs.borrow().clone();
            for tab in &tabs {
                app.files_work(tab, false, None);
            }
            if app.badge_timer.borrow().is_none() {
                let weak = Rc::downgrade(&app);
                let id = glib::timeout_add_seconds_local(30, move || match weak.upgrade() {
                    Some(app) => {
                        app.refresh_badges();
                        glib::ControlFlow::Continue
                    }
                    None => glib::ControlFlow::Break,
                });
                app.badge_timer.replace(Some(id));
            }
        });
    }
}
