//! The settings window: edits `config.json`, keeping keys it doesn't know.

use crate::App;
use crate::state::Config;
use adw::prelude::*;
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;

/// `claude`'s long options, from `claude --help`, for completing the flags.
fn claude_flags() -> Vec<String> {
    let out = std::process::Command::new(std::env::var("SHELL").unwrap_or_else(|_| "sh".into()))
        .args(["-ic", "claude --help"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut flags: Vec<String> = text
        .lines()
        .flat_map(|l| l.split([' ', ',']).map(str::to_string).collect::<Vec<_>>())
        .filter(|w| w.starts_with("--") && w.len() > 2 && w[2..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .collect();
    flags.sort();
    flags.dedup();
    flags
}

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcInitBringUptoDate() -> i32;
}

/// Picks up fonts installed since codey started: fontconfig rescans its
/// folders and Pango drops its cached font list.
fn refresh_fonts(widget: &impl IsA<gtk::Widget>) {
    // SAFETY: fontconfig's own reload entry point; takes no arguments and only touches fontconfig's global state on this thread.
    unsafe {
        FcInitBringUptoDate();
    }
    if let Some(map) = widget.as_ref().pango_context().font_map() {
        gtk::pango::prelude::FontMapExt::changed(&map);
    }
}

pub fn present(parent: &impl IsA<gtk::Widget>, app: &Rc<App>, config: Config, apply: impl Fn(Config) + 'static) {
    refresh_fonts(parent);
    let dialog = adw::PreferencesDialog::builder().title("Settings").search_enabled(true).build();
    let config = Rc::new(RefCell::new(config));
    let apply = Rc::new(apply);
    let save = {
        let config = config.clone();
        let apply = apply.clone();
        Rc::new(move || {
            let c = config.borrow().clone();
            crate::state::save_config(&c);
            apply(c);
        })
    };

    let page = adw::PreferencesPage::builder().title("General").icon_name("preferences-system-symbolic").build();

    let terminal = adw::PreferencesGroup::builder().title("Terminal").build();
    let font_row = adw::ActionRow::builder().title("Font").build();
    let font_button = gtk::FontDialogButton::new(Some(gtk::FontDialog::builder().title("Terminal font").build()));
    font_button.set_font_desc(&gtk::pango::FontDescription::from_string(&config.borrow().font));
    font_button.set_valign(gtk::Align::Center);
    font_button.set_use_font(true);
    font_row.add_suffix(&font_button);
    font_row.set_activatable_widget(Some(&font_button));
    {
        let config = config.clone();
        let save = save.clone();
        font_button.connect_font_desc_notify(move |b| {
            if let Some(desc) = b.font_desc() {
                config.borrow_mut().font = desc.to_string();
                save();
            }
        });
    }
    terminal.add(&font_row);
    let scrollback = adw::SpinRow::with_range(1_000.0, 10_000_000.0, 1_000.0);
    scrollback.set_title("Scrollback lines");
    scrollback.set_value(config.borrow().scrollback_lines as f64);
    {
        let config = config.clone();
        let save = save.clone();
        scrollback.connect_value_notify(move |r| {
            config.borrow_mut().scrollback_lines = r.value() as i64;
            save();
        });
    }
    terminal.add(&scrollback);
    page.add(&terminal);

    let claude = adw::PreferencesGroup::builder()
        .title("Claude Code")
        .description("New tabs start in this folder with these flags; New session in folder… picks another folder. Restored tabs reuse the flags their session started with.")
        .build();
    let flags = adw::EntryRow::builder().title("Flags").text(config.borrow().claude_args.join(" ")).show_apply_button(true).build();
    let known: Rc<RefCell<Option<Vec<String>>>> = Rc::new(RefCell::new(None));
    {
        let known = known.clone();
        glib::spawn_future_local(async move {
            let found = gtk::gio::spawn_blocking(claude_flags).await.unwrap_or_default();
            *known.borrow_mut() = Some(found);
        });
    }
    crate::command::attach_completion(
        &flags,
        Rc::new(move |text: &str| {
            let (head, last) = match text.rfind(' ') {
                Some(i) => (&text[..=i], &text[i + 1..]),
                None => ("", text),
            };
            if !last.starts_with('-') {
                return Vec::new();
            }
            let known = known.borrow();
            let Some(all) = known.as_ref() else { return Vec::new() };
            all.iter().filter(|f| f.starts_with(last) && f.as_str() != last).take(12).map(|f| format!("{head}{f}")).collect()
        }),
    );
    {
        let config = config.clone();
        let save = save.clone();
        flags.connect_apply(move |r| {
            config.borrow_mut().claude_args = r.text().split_whitespace().map(str::to_string).collect();
            save();
        });
    }
    claude.add(&flags);
    let folder = adw::ActionRow::builder().title("Folder for new tabs").build();
    let show = |row: &adw::ActionRow, dir: &str| {
        let home = crate::state::home_dir();
        row.set_subtitle(&match dir.strip_prefix(&home) { Some(rest) => format!("~{rest}"), None if dir.is_empty() => "~".into(), None => dir.into() });
    };
    show(&folder, &config.borrow().new_tab_folder);
    let choose = gtk::Button::builder().label("Choose…").valign(gtk::Align::Center).build();
    {
        let (config, save, folder) = (config.clone(), save.clone(), folder.clone());
        choose.connect_clicked(move |button| {
            let dialog = gtk::FileDialog::builder()
                .title("Folder for new tabs")
                .modal(true)
                .initial_folder(&gtk::gio::File::for_path(config.borrow().new_tab_dir()))
                .build();
            let (config, save, folder) = (config.clone(), save.clone(), folder.clone());
            let window = button.root().and_downcast::<gtk::Window>();
            dialog.select_folder(window.as_ref(), None::<&gtk::gio::Cancellable>, move |res| {
                let Some(path) = res.ok().and_then(|d| d.path()) else { return };
                let dir = path.to_string_lossy().into_owned();
                show(&folder, &dir);
                config.borrow_mut().new_tab_folder = dir;
                save();
            });
        });
    }
    folder.add_suffix(&choose);
    claude.add(&folder);
    page.add(&claude);

    let updates = adw::PreferencesGroup::builder().title("Updates").build();
    let check = adw::SwitchRow::builder()
        .title("Check for new versions")
        .subtitle("Once a day, codey asks GitHub for the latest release and shows it in the main menu. Nothing else is sent.")
        .active(config.borrow().check_updates)
        .build();
    {
        let (config, save) = (config.clone(), save.clone());
        check.connect_active_notify(move |r| {
            config.borrow_mut().check_updates = r.is_active();
            save();
        });
    }
    updates.add(&check);
    page.add(&updates);

    let stage = adw::PreferencesGroup::builder().title("Stage history").description("How much of the stage's history codey keeps on disk.").build();
    let spin = |title: &str, subtitle: &str, lo: f64, hi: f64, step: f64, digits: u32, value: f64, set: fn(&mut Config, f64)| {
        let row = adw::SpinRow::with_range(lo, hi, step);
        row.set_title(title);
        row.set_subtitle(subtitle);
        row.set_digits(digits);
        row.set_value(value);
        let config = config.clone();
        let save = save.clone();
        row.connect_value_notify(move |r| {
            set(&mut config.borrow_mut(), r.value());
            save();
        });
        row
    };
    let c = config.borrow().clone();
    stage.add(&spin("Total size", "GB, over all tabs", 0.5, 1000.0, 0.5, 1, c.stage_max_gb, |c, v| c.stage_max_gb = v));
    stage.add(&spin("Largest file", "GB; bigger files are shown but not kept", 0.1, 100.0, 0.1, 1, c.stage_max_file_gb, |c, v| c.stage_max_file_gb = v));
    stage.add(&spin("Entries kept per tab", "older ones are removed first", 1.0, 1000.0, 1.0, 0, c.stage_keep_per_tab as f64, |c, v| c.stage_keep_per_tab = v as usize));
    stage.add(&spin("Closed tabs' history", "days kept after a tab closes", 1.0, 365.0, 1.0, 0, c.stage_orphan_days as f64, |c, v| c.stage_orphan_days = v as u64));
    page.add(&stage);

    let file = adw::PreferencesGroup::new();
    let path_row = adw::ActionRow::builder().title("Settings file").subtitle(crate::state::config_path().to_string_lossy()).build();
    let open = gtk::Button::builder().icon_name("document-open-symbolic").valign(gtk::Align::Center).tooltip_text("Open the file").build();
    open.add_css_class("flat");
    open.connect_clicked(|b| {
        let file = gtk::gio::File::for_path(crate::state::config_path());
        let window = b.root().and_downcast::<gtk::Window>();
        gtk::FileLauncher::new(Some(&file)).launch(window.as_ref(), None::<&gtk::gio::Cancellable>, |_| {});
    });
    path_row.add_suffix(&open);
    file.add(&path_row);
    page.add(&file);

    dialog.add(&page);
    let save_dyn: Rc<dyn Fn()> = save.clone();
    dialog.add(&plugins_page(app, &config, &save_dyn));
    dialog.present(Some(parent));
}

fn open_folder(widget: &impl IsA<gtk::Widget>, dir: &std::path::Path) {
    let _ = std::fs::create_dir_all(dir);
    let window = widget.as_ref().root().and_downcast::<gtk::Window>();
    gtk::FileLauncher::new(Some(&gtk::gio::File::for_path(dir))).launch(window.as_ref(), None::<&gtk::gio::Cancellable>, |_| {});
}

fn detail(title: &str, text: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title(title).subtitle(glib::markup_escape_text(text)).subtitle_selectable(true).build();
    row.add_css_class("property");
    row
}

/// One plug-in: on or off and why, a switch, and what it does when expanded.
fn plugin_row(p: &crate::plugin::Plugin, toggle: impl Fn(&str, bool) + 'static) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder().title(&p.runner.name).subtitle(glib::markup_escape_text(&p.runner.description)).build();
    if p.off.is_some() && !p.disabled {
        let state = gtk::Label::builder().label("Not working").valign(gtk::Align::Center).build();
        state.add_css_class("warning");
        state.add_css_class("caption-heading");
        row.add_suffix(&state);
    }
    let switch = gtk::Switch::builder().active(!p.disabled).valign(gtk::Align::Center).tooltip_text("Use this plug-in").build();
    let name = p.runner.name.clone();
    switch.connect_state_set(move |_, on| {
        toggle(&name, on);
        glib::Propagation::Proceed
    });
    row.add_suffix(&switch);

    if let (Some(why), false) = (&p.off, p.disabled) {
        row.add_row(&detail("Why it isn't working", why));
    }
    if !p.requires.is_empty() {
        row.add_row(&detail("Needs these commands to succeed", &p.requires.join("\n")));
    }
    if !p.patterns.is_empty() {
        row.add_row(&detail("Makes these clickable (patterns)", &p.patterns.join("\n")));
    }
    if let Some(text) = &p.instructions {
        row.add_row(&detail("Tells Claude sessions", text));
    }
    let folder = detail(p.runner.source(), &crate::shell::tilde(&p.runner.dir().to_string_lossy()));
    let open = gtk::Button::builder().icon_name("folder-open-symbolic").valign(gtk::Align::Center).tooltip_text("Open the folder").build();
    open.add_css_class("flat");
    let dir = p.runner.dir().to_path_buf();
    open.connect_clicked(move |b| open_folder(b, &dir));
    folder.add_suffix(&open);
    row.add_row(&folder);
    row
}

fn plugins_page(app: &Rc<App>, config: &Rc<RefCell<Config>>, save: &Rc<dyn Fn()>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder().title("Plug-ins").icon_name("application-x-addon-symbolic").build();
    let group = adw::PreferencesGroup::builder()
        .title("Plug-ins")
        .description("Plug-ins make references like PROJ-123 or #45 clickable in the terminal, and show what a branch is about in the files panel. They run with your permissions.")
        .build();
    let again = gtk::Button::builder().label("Check again").valign(gtk::Align::Center).tooltip_text("Check every plug-in again, for example after logging in to gh or jira").build();
    again.add_css_class("flat");
    group.set_header_suffix(Some(&again));
    page.add(&group);

    let rows: Rc<RefCell<Vec<adw::ExpanderRow>>> = Rc::default();
    let fill: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let reload = {
        let (app, again, fill) = (Rc::downgrade(app), again.clone(), Rc::downgrade(&fill));
        Rc::new(move || {
            let Some(app) = app.upgrade() else { return };
            again.set_sensitive(false);
            again.set_label("Checking…");
            let (again, fill) = (again.clone(), fill.clone());
            app.reload_plugins(move || {
                again.set_sensitive(true);
                again.set_label("Check again");
                if let Some(fill) = fill.upgrade().and_then(|f| f.borrow().clone()) {
                    fill();
                }
            });
        })
    };
    {
        let (reload, keep) = (reload.clone(), fill.clone());
        again.connect_clicked(move |_| {
            let _ = &keep;
            reload();
        });
    }
    let toggle: Rc<dyn Fn(&str, bool)> = {
        let (config, save, reload) = (config.clone(), save.clone(), reload.clone());
        Rc::new(move |name: &str, on: bool| {
            {
                let mut c = config.borrow_mut();
                c.plugins_off.retain(|n| n != name);
                if !on {
                    c.plugins_off.push(name.to_string());
                }
            }
            save();
            reload();
        })
    };
    *fill.borrow_mut() = Some({
        let (app, group, rows) = (Rc::downgrade(app), group.clone(), rows.clone());
        Rc::new(move || {
            let Some(app) = app.upgrade() else { return };
            for row in rows.borrow_mut().drain(..) {
                group.remove(&row);
            }
            for p in app.plugins.borrow().iter() {
                let toggle = toggle.clone();
                let row = plugin_row(p, move |name, on| {
                    let (toggle, name) = (toggle.clone(), name.to_string());
                    glib::idle_add_local_once(move || toggle(&name, on));
                });
                group.add(&row);
                rows.borrow_mut().push(row);
            }
        })
    });
    if let Some(fill) = fill.borrow().clone() {
        fill();
    }

    let own = adw::PreferencesGroup::builder()
        .title("Your own")
        .description("A plug-in is a folder with a plugin.json and a program in any language. One with a built-in's name replaces it. Press Check again after adding one.")
        .build();
    let folder = adw::ActionRow::builder().title("Your plug-ins folder").subtitle(crate::shell::tilde(&crate::plugin::user_dir().to_string_lossy())).build();
    let open = gtk::Button::builder().icon_name("folder-open-symbolic").valign(gtk::Align::Center).tooltip_text("Open the folder").build();
    open.add_css_class("flat");
    open.connect_clicked(|b| open_folder(b, &crate::plugin::user_dir()));
    folder.add_suffix(&open);
    own.add(&folder);
    let how = adw::ActionRow::builder().title("How to write a plug-in").activatable(true).build();
    how.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
    how.connect_activated(|row| {
        let window = row.root().and_downcast::<gtk::Window>();
        gtk::UriLauncher::new("https://github.com/rlunder/codey#plug-ins").launch(window.as_ref(), None::<&gtk::gio::Cancellable>, |_| {});
    });
    own.add(&how);
    page.add(&own);
    page
}
