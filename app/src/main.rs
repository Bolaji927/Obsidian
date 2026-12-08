//! OpenBoard for Linux and Windows: a native Slint window over the OpenBoard core, the same Rust
//! library and SQLite file the Mac app and the `openboard` agent command use.

// On Windows, a window app: no console window opens behind it.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod backend;
mod backup;
mod calexport;
mod dates;
mod event;
mod icons;
mod notes;
mod offline;
mod paths;
mod planner;
mod print;
mod proxy;
mod settings;
mod shortcuts;
mod state;
mod today;
mod undo;

use std::cell::RefCell;
use std::rc::Rc;

use openboard_core::ProjectStore;
use slint::{ComponentHandle, Image, SharedString};

use settings::Settings;
use state::{Hit, Pending, State};

slint::include_modules!();

/// The app id: the desktop entry, icon, AppStream file and Flatpak are named after it, and the window
/// carries it so Wayland and X11 desktops match the window to its launcher icon.
pub const APP_ID: &str = "io.github.bolaji927.OpenBoard";

/// A UI icon by name, for search results built in Rust.
pub fn ui_icon(ui: &MainWindow, name: &str) -> Image {
    let icons = ui.global::<Icons>();
    match name {
        "square-pen" => icons.get_square_pen(),
        "plus" => icons.get_plus(),
        "house" => icons.get_house(),
        "columns-3" => icons.get_columns_3(),
        "palette" => icons.get_palette(),
        "settings" => icons.get_settings(),
        "download" => icons.get_download(),
        "upload" => icons.get_upload(),
        "archive" => icons.get_archive(),
        "package" => icons.get_package(),
        "calendar" => icons.get_calendar(),
        "calendar-plus" => icons.get_calendar_plus(),
        "clock" => icons.get_clock(),
        _ => icons.get_circle(),
    }
}

fn open_store() -> Result<(std::sync::Arc<ProjectStore>, String), String> {
    let path = paths::data_file();
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
    }
    let _ = openboard_core::previous::adopt_data(&path);
    let path = path.to_string_lossy().into_owned();
    let store = ProjectStore::open(path.clone()).map_err(|e| format!("Can't open {path}: {e}"))?;
    Ok((store, path))
}

fn main() -> Result<(), slint::PlatformError> {
    let (store, path) = match open_store() {
        Ok(opened) => opened,
        Err(message) => {
            eprintln!("openboard: {message}");
            // Started from a launcher there is no terminal to read that in.
            let _ = rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title("OpenBoard")
                .set_description(&message)
                .show();
            std::process::exit(1);
        }
    };
    // `openboard-app --import file.json` merges an export (from this app or the Mac app) before opening.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(position) = args.iter().position(|a| a == "--import") {
        let Some(file) = args.get(position + 1) else {
            eprintln!("openboard: --import needs a JSON file");
            std::process::exit(1);
        };
        let result = std::fs::read_to_string(file)
            .map_err(|e| e.to_string())
            .and_then(|json| store.import_json(json, openboard_core::ImportMode::Merge).map_err(|e| e.to_string()));
        match result {
            Ok(summary) => println!("Imported {} projects and {} work items.", summary.projects, summary.tasks),
            Err(error) => {
                eprintln!("openboard: {error}");
                std::process::exit(1);
            }
        }
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: openboard-app [--import FILE.json]\n\nData: {path}\nSet OPENBOARD_STORE to use another data file."
        );
        return Ok(());
    }
    // Slint's software renderer redraws only what changed. For a board app it uses far less memory than
    // OpenGL (about 30 MB in all) and next to no CPU when idle. SLINT_BACKEND=winit-femtovg picks the GPU.
    if std::env::var_os("SLINT_BACKEND").is_none() {
        let _ = slint::BackendSelector::new().backend_name("winit".into()).renderer_name("software".into()).select();
    }
    let ui = MainWindow::new()?;
    let _ = slint::set_xdg_app_id(APP_ID);
    let settings = Settings::load();
    // Work on the server when one is set in Settings › Sync; if it can't be reached, on the copy of
    // its data kept from last time, until it can.
    let mut sync_error = None;
    let backend = if settings.server_url.is_empty() {
        backend::Store::Local(store.clone())
    } else {
        match backend::Remote::connect(&settings.server_url, &settings.server_token, true) {
            Ok(remote) => backend::Store::Remote(Box::new(remote)),
            Err(error) => {
                sync_error = Some(error);
                backend::Store::Local(store.clone())
            }
        }
    };
    let mut initial = State::new(std::sync::Arc::new(backend), store, path, settings);
    // Open where the last session left off.
    let last = initial.settings.last_project_id.clone();
    initial.projects = initial.store.projects(false).unwrap_or_default();
    if let Some(index) = initial.projects.iter().position(|p| p.id == last) {
        initial.go_project(index as i32);
    }
    backup::run_if_due(&mut initial);
    initial.fill_static(&ui);
    initial.reload(&ui);
    initial.fill_sync(&ui);
    initial.fill_reminder_settings(&ui);
    if let Some(error) = sync_error {
        State::toast(&ui, format!("Working on this computer's data: {error}"));
    }
    let state = Rc::new(RefCell::new(initial));

    wire(&ui, &state);

    // Agents change the data through the `openboard` command; pick their changes up within a second.
    let poll = slint::Timer::default();
    {
        let state = state.clone();
        let weak = ui.as_weak();
        poll.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(900), move || {
            let Some(ui) = weak.upgrade() else { return };
            let Ok(mut state) = state.try_borrow_mut() else {
                return;
            };
            // Back online with changes made offline: send them before reading the server's data.
            let waiting = state.store.waiting();
            if waiting > 0 && state.store.online() {
                state.sync_offline(&ui);
                state.reload(&ui);
            }
            if ui.global::<App>().get_waiting() != state.store.waiting() as i32 {
                ui.global::<App>().set_waiting(state.store.waiting() as i32);
            }
            if state.store.changed_since(state.data_version) {
                state.reload(&ui);
            }
            state.reminder_tick(&ui);
            state.fill_timer(&ui);
            state.timer_reminder(&ui);
            let app = ui.global::<App>();
            if app.get_can_undo() != state.history.can_undo() || app.get_can_redo() != state.history.can_redo() {
                app.set_can_undo(state.history.can_undo());
                app.set_can_redo(state.history.can_redo());
            }
            let offline = !state.store.online();
            if ui.global::<App>().get_offline() != offline {
                ui.global::<App>().set_offline(offline);
                state.fill_sync(&ui);
                if !offline && ui.global::<App>().get_toast().starts_with("Offline") {
                    ui.global::<App>().set_toast("".into());
                }
            }
        });
    }

    ui.run()
}

/// Connects every callback in `Api` to the state. Each one changes the store, then reloads the view.
fn wire(ui: &MainWindow, state: &Rc<RefCell<State>>) {
    let api = ui.global::<Api>();

    // `on!(callback, |state, ui, args…| body)`: runs body with the state borrowed, then reloads.
    macro_rules! on {
        ($callback:ident, |$s:ident, $ui:ident $(, $arg:ident : $t:ty)*| $body:block) => {{
            let state = state.clone();
            let weak = ui.as_weak();
            api.$callback(move |$($arg: $t),*| {
                let Some($ui) = weak.upgrade() else { return };
                let Ok(mut guard) = state.try_borrow_mut() else { return };
                let $s = &mut *guard;
                $body;
                $s.reload(&$ui);
            });
        }};
    }

    // Navigation
    on!(on_go_home, |s, ui| {
        s.go_home();
    });
    on!(on_go_today, |s, ui| {
        s.go_today();
    });
    on!(on_go_calendar, |s, ui| {
        s.go_calendar();
    });
    on!(on_calendar_shift, |s, ui, step: i32| {
        s.calendar_shift(step);
    });
    on!(on_calendar_drop, |s, ui, id: SharedString, day: SharedString| {
        s.calendar_drop(&ui, &id, &day);
    });
    on!(on_calendar_show_day, |s, ui, day: SharedString| {
        s.planner.day = (!day.is_empty()).then(|| day.to_string());
    });
    on!(on_calendar_toggle_done, |s, ui| {
        s.planner.show_done = !s.planner.show_done;
    });
    on!(on_start_timer, |s, ui, id: SharedString| {
        s.start_timer(&ui, &id);
    });
    on!(on_stop_timer, |s, ui| {
        s.stop_timer(&ui);
    });
    on!(on_log_time, |s, ui, id: SharedString, length: SharedString, day: SharedString, note: SharedString| {
        s.log_time(&ui, &id, &length, &day, &note);
    });
    on!(on_delete_time_entry, |s, ui, id: SharedString| {
        s.delete_time_entry(&ui, &id);
    });
    on!(on_set_estimate, |s, ui, id: SharedString, text: SharedString| {
        s.set_estimate(&ui, &id, &text);
    });
    on!(on_time_set_range, |s, ui, range: i32| {
        s.planner.range = range;
    });
    on!(on_time_set_custom, |s, ui, from: SharedString, to: SharedString| {
        s.time_set_custom(&ui, &from, &to);
    });
    on!(on_time_set_group, |s, ui, group: i32| {
        s.planner.group = group;
    });
    on!(on_time_save, |s, ui, format: SharedString| {
        s.time_save(&ui, &format);
    });
    on!(on_time_copy, |s, ui| {
        let _ = &s;
        State::toast(&ui, "Timesheet copied as Markdown.");
    });
    on!(on_today_shift, |s, ui, step: i32| {
        s.today.offset = if step == 0 { 0 } else { s.today.offset + step as i64 };
    });
    on!(on_plan_task, |s, ui, id: SharedString| {
        s.plan(&ui, &id);
    });
    on!(on_unplan_task, |s, ui, id: SharedString| {
        s.unplan(&ui, &id);
    });
    on!(on_plan_tomorrow, |s, ui, id: SharedString| {
        s.plan_tomorrow(&ui, &id);
    });
    on!(on_move_open_tomorrow, |s, ui| {
        s.move_open_tomorrow(&ui);
    });
    on!(on_today_search, |s, ui, query: SharedString| {
        s.today.query = query.to_string();
    });
    on!(on_toggle_today, |s, ui, id: SharedString| {
        s.toggle_today(&ui, &id);
    });
    on!(on_checkin_close, |s, ui| {
        s.close_checkin(&ui);
    });
    on!(on_open_review, |s, ui| {
        s.open_review(&ui);
    });
    on!(on_review_shift, |s, ui, step: i32| {
        s.shift_review(&ui, step as i64);
    });
    on!(on_reminder_setting, |s, ui, key: SharedString, value: SharedString| {
        s.set_reminder(&ui, &key, &value);
    });
    on!(on_test_reminder, |s, ui| {
        s.test_reminder(&ui);
    });
    on!(on_resolve_clash, |s, ui, index: i32, mine: bool| {
        s.resolve_clash(&ui, index.max(0) as usize, mine);
    });
    on!(on_resolve_all, |s, ui, mine: bool| {
        s.resolve_all(&ui, mine);
    });
    on!(on_undo, |s, ui| {
        s.undo(&ui, false);
    });
    on!(on_redo, |s, ui| {
        s.undo(&ui, true);
    });
    on!(on_go_project, |s, ui, index: i32| {
        s.go_project(index);
    });
    on!(on_go_page, |s, ui, page: i32| {
        s.page = page;
        if page != 1 {
            s.clear_filters();
        }
    });
    on!(on_next_project, |s, ui, step: i32| {
        s.next_project(step);
    });
    on!(on_set_layout, |s, ui, layout: i32| {
        s.settings.work_layout = if layout == 1 { "list" } else { "kanban" }.into();
        s.settings.save();
    });
    on!(on_toggle_fold, |s, ui, section: SharedString| {
        s.settings.toggle_fold(&section);
        s.settings.save();
    });

    // Filters
    on!(on_filter_by_module, |s, ui, id: SharedString| {
        s.filter_label = None;
        s.filter_module = (!id.is_empty() && s.filter_module.as_deref() != Some(id.as_str())).then(|| id.to_string());
        s.page = 1;
    });
    on!(on_filter_by_label, |s, ui, id: SharedString| {
        s.filter_module = None;
        s.filter_label = (!id.is_empty() && s.filter_label.as_deref() != Some(id.as_str())).then(|| id.to_string());
        s.page = 1;
    });
    on!(on_toggle_priority_filter, |s, ui, p: i32| {
        if let Some(on) = s.priority_filter.get_mut(p as usize) {
            *on = !*on;
        }
    });
    on!(on_toggle_kind_filter, |s, ui, k: i32| {
        if let Some(on) = s.kind_filter.get_mut(k as usize) {
            *on = !*on;
        }
    });
    on!(on_clear_filters, |s, ui| {
        s.clear_filters();
    });

    // Tasks
    on!(on_select_task, |s, ui, id: SharedString| {
        s.selected_task = if s.selected_task.as_deref() == Some(id.as_str()) { None } else { Some(id.to_string()) };
    });
    on!(on_open_task, |s, ui, _project: SharedString, id: SharedString| {
        s.open_task(&id);
    });
    on!(on_close_panel, |s, ui| {
        s.selected_task = None;
    });
    on!(on_create_task, |s, ui, lane: SharedString, title: SharedString| {
        s.create_task(&ui, &lane, &title);
    });
    on!(on_create_task_full, |s,
                              ui,
                              lane: SharedString,
                              title: SharedString,
                              notes: SharedString,
                              kind: i32,
                              priority: i32| {
        s.create_full(&ui, &lane, &title, &notes, kind, priority);
    });
    on!(on_drop_task, |s, ui, id: SharedString, lane: SharedString, slot: i32| {
        s.drop_task(&ui, &id, &lane, slot);
    });
    on!(on_rename_task, |s, ui, id: SharedString, title: SharedString| {
        let title = title.trim().to_string();
        if !title.is_empty() {
            s.edit_task(&ui, &id, |t| t.title = title);
        }
    });
    on!(on_toggle_note_check, |s, ui, id: SharedString, line: i32| {
        if let Some(notes) = s.find_task(&id).and_then(|t| notes::toggle_check(&t.notes, line.max(0) as usize)) {
            s.edit_task(&ui, &id, |t| t.notes = notes);
        }
    });
    api.on_open_link(|link| {
        // Only web and mail links; anything else in notes stays text.
        if link.starts_with("https://") || link.starts_with("http://") || link.starts_with("mailto:") {
            paths::open(&link);
        }
    });
    on!(on_set_notes, |s, ui, id: SharedString, notes: SharedString| {
        let notes = notes.to_string();
        if s.find_task(&id).is_some_and(|t| t.notes != notes) {
            s.edit_task(&ui, &id, |t| t.notes = notes);
        }
    });
    on!(on_set_kind, |s, ui, id: SharedString, kind: i32| {
        s.set_kind(&ui, &id, kind);
    });
    on!(on_set_priority, |s, ui, id: SharedString, priority: i32| {
        s.set_priority(&ui, &id, priority);
    });
    on!(on_set_lane, |s, ui, id: SharedString, lane: SharedString| {
        s.remember("lane change", &[&id]);
        State::attempt(&ui, s.store.move_task(id.to_string(), lane.to_string(), 0));
    });
    on!(on_move_lane_step, |s, ui, id: SharedString, step: i32| {
        s.lane_step(&ui, &id, step);
    });
    on!(on_mark_done, |s, ui, id: SharedString| {
        s.mark_done(&ui, &id);
    });
    on!(on_toggle_label, |s, ui, id: SharedString, label: SharedString| {
        s.toggle_label(&ui, &id, &label);
    });
    on!(on_set_due, |s, ui, id: SharedString, year: i32, month: i32, day: i32| {
        // Years before 1900 come from a picker that opened on no date; they're never meant.
        match chrono::NaiveDate::from_ymd_opt(year, month as u32, day as u32).filter(|_| year >= 1900) {
            Some(date) => {
                let day = dates::string(date);
                s.edit_task(&ui, &id, |t| t.due_date = Some(day));
            }
            None => State::toast(&ui, "Pick a date in the date picker, like today's."),
        }
    });
    on!(on_set_due_tbd, |s, ui, id: SharedString| {
        s.edit_task(&ui, &id, |t| t.due_date = Some(openboard_core::TBD.into()));
    });
    on!(on_clear_due, |s, ui, id: SharedString| {
        s.edit_task(&ui, &id, |t| t.due_date = None);
    });
    on!(on_set_module, |s, ui, id: SharedString, module: SharedString| {
        let module = (!module.is_empty()).then(|| module.to_string());
        s.edit_task(&ui, &id, |t| t.module_id = module);
    });
    on!(on_archive_task, |s, ui, id: SharedString| {
        s.remember("archive", &[&id]);
        if State::attempt(&ui, s.store.archive_task(id.to_string())).is_some() {
            s.selected_task = None;
            State::toast(&ui, "Archived. Ctrl Z brings it back, or find it under Archive.");
        }
    });
    on!(on_restore_task, |s, ui, id: SharedString| {
        s.remember("restore", &[&id]);
        if State::attempt(&ui, s.store.restore_task(id.to_string())).is_some() {
            State::toast(&ui, "Restored to the board.");
        }
    });
    on!(on_delete_task, |s, ui, id: SharedString| {
        let title = s.find_task(&id).map(|t| t.title).unwrap_or_default();
        s.ask(
            &ui,
            Pending::Task(id.to_string()),
            format!("“{title}” and its history will be deleted. Archive keeps it instead."),
        );
    });
    on!(on_toggle_pin, |s, ui, kind: i32, id: SharedString| {
        s.toggle_pin(&ui, kind, &id);
    });
    on!(on_copy_text, |s, ui, _text: SharedString| {
        let _ = &s;
    });

    // Lanes
    on!(on_add_lane, |s, ui, name: SharedString| {
        if let Some(project) = s.destination.clone() {
            State::attempt(&ui, s.store.create_lane(project, name.to_string(), openboard_core::TaskStatus::Todo));
        }
    });
    on!(on_rename_lane, |s, ui, id: SharedString, name: SharedString| {
        if !name.trim().is_empty() {
            State::attempt(&ui, s.store.rename_lane(id.to_string(), name.to_string()));
        }
    });
    on!(on_delete_lane, |s, ui, id: SharedString| {
        s.ask(
            &ui,
            Pending::Lane(id.to_string()),
            "The lane will be deleted. Its work items move to the backlog.".into(),
        );
    });

    // Labels and modules
    on!(on_create_label, |s, ui, name: SharedString, color: SharedString| {
        if let Some(project) = s.destination.clone() {
            let color = if color.is_empty() {
                let count = s.store.labels(project.clone()).map(|l| l.len()).unwrap_or(0);
                ["blue", "green", "orange", "pink", "purple", "teal", "red", "yellow", "indigo"][count % 9].to_string()
            } else {
                color.to_string()
            };
            State::attempt(&ui, s.store.create_label(project, name.to_string(), color));
        }
    });
    on!(on_rename_label, |s, ui, id: SharedString, name: SharedString| {
        if let Some(mut label) = s
            .destination
            .clone()
            .and_then(|p| s.store.labels(p).ok())
            .and_then(|l| l.into_iter().find(|l| l.id == id.as_str()))
        {
            label.name = name.to_string();
            State::attempt(&ui, s.store.update_label(label));
        }
    });
    on!(on_recolor_label, |s, ui, id: SharedString, color: SharedString| {
        if let Some(mut label) = s
            .destination
            .clone()
            .and_then(|p| s.store.labels(p).ok())
            .and_then(|l| l.into_iter().find(|l| l.id == id.as_str()))
        {
            label.color = color.to_string();
            State::attempt(&ui, s.store.update_label(label));
        }
    });
    on!(on_delete_label, |s, ui, id: SharedString| {
        s.ask(&ui, Pending::Label(id.to_string()), "The label will be deleted and taken off its work items.".into());
    });
    on!(on_create_module, |s, ui, name: SharedString, description: SharedString| {
        if let Some(project) = s.destination.clone() {
            State::attempt(&ui, s.store.create_module(project, name.to_string(), description.to_string()));
        }
    });
    on!(on_rename_module, |s, ui, id: SharedString, name: SharedString, description: SharedString| {
        if let Some(mut module) = s
            .destination
            .clone()
            .and_then(|p| s.store.modules(p).ok())
            .and_then(|m| m.into_iter().find(|m| m.id == id.as_str()))
        {
            module.name = name.to_string();
            module.description = description.to_string();
            State::attempt(&ui, s.store.update_module(module));
        }
    });
    on!(on_delete_module, |s, ui, id: SharedString| {
        s.ask(
            &ui,
            Pending::Module(id.to_string()),
            "The module will be deleted. Its work items stay, without a module.".into(),
        );
    });

    // Templates
    on!(on_save_board_template, |s, ui| {
        s.save_board_template(&ui);
    });
    on!(on_save_module_template, |s, ui, id: SharedString| {
        s.save_module_template(&ui, &id);
    });
    on!(on_create_project_from_template, |s, ui, template: SharedString, name: SharedString, key: SharedString| {
        s.create_project_from_template(&ui, &template, &name, &key);
    });
    on!(on_add_template, |s, ui, id: SharedString| {
        s.add_template(&ui, &id);
    });
    on!(on_delete_template, |s, ui, id: SharedString| {
        s.ask(
            &ui,
            Pending::Template(id.to_string()),
            "The template will be deleted. Projects made from it stay.".into(),
        );
    });

    // Projects
    on!(on_create_project, |s, ui, name: SharedString, key: SharedString, _icon: SharedString, color: SharedString| {
        s.create_project(&ui, &name, &key, &color);
    });
    {
        let state = state.clone();
        api.on_suggest_key(move |name| {
            let Ok(state) = state.try_borrow() else {
                return SharedString::new();
            };
            state.store.suggest_project_key(name.to_string()).unwrap_or_default().into()
        });
    }
    on!(on_rename_project, |s, ui, name: SharedString| {
        if let Some(id) = s.destination.clone() {
            State::attempt(&ui, s.store.rename_project(id, name.to_string()));
        }
    });
    on!(on_set_project_notes, |s, ui, notes: SharedString| {
        s.edit_project(&ui, |p| p.notes = notes.to_string());
    });
    on!(on_set_project_icon, |s, ui, icon: SharedString| {
        s.edit_project(&ui, |p| p.icon = icon.to_string());
    });
    on!(on_set_project_emoji, |s, ui, emoji: SharedString| {
        // One emoji; an empty field goes back to a symbol.
        let emoji: String = emoji.trim().to_string();
        s.edit_project(&ui, |p| p.icon = if emoji.is_empty() { icons::DEFAULT_ICON.into() } else { emoji });
    });
    on!(on_set_project_color, |s, ui, token: SharedString| {
        s.edit_project(&ui, |p| p.color = token.to_string());
    });
    on!(on_set_theme_color, |s, ui, index: i32, color: slint::Color| {
        s.set_theme_color(&ui, index, color);
    });
    on!(on_set_theme_color_count, |s, ui, count: i32| {
        s.set_theme_color_count(&ui, count);
    });
    on!(on_set_theme_mode, |s, ui, mode: i32| {
        s.edit_project(&ui, |p| {
            p.theme_mode = match mode {
                1 => openboard_core::ThemeMode::Light,
                2 => openboard_core::ThemeMode::Dark,
                _ => openboard_core::ThemeMode::Auto,
            }
        });
    });
    on!(on_set_theme_intensity, |s, ui, value: f32| {
        s.edit_project(&ui, |p| p.theme_intensity = (value * 100.0).round() as i64);
    });
    on!(on_set_theme_grain, |s, ui, value: f32| {
        s.edit_project(&ui, |p| p.theme_grain = (value * 100.0).round() as i64);
    });
    on!(on_archive_project, |s, ui| {
        if let Some(id) = s.destination.clone()
            && State::attempt(&ui, s.store.set_project_archived(id, true)).is_some()
        {
            s.go_home();
            s.space = None;
            State::toast(&ui, "Project archived. Its data is kept.");
        }
    });
    on!(on_delete_project, |s, ui| {
        if let Some(id) = s.destination.clone() {
            let name = s.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()).unwrap_or_default();
            s.ask(&ui, Pending::Project(id), format!("“{name}” and all of its work items will be deleted for good. Export it first if you might want it back."));
        }
    });
    on!(on_move_project, |s, ui, step: i32| {
        s.move_project(&ui, step);
    });

    // Search
    {
        let state = state.clone();
        let weak = ui.as_weak();
        api.on_search(move |query| {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(mut state) = state.try_borrow_mut() {
                state.search(&ui, &query);
            }
        });
    }
    on!(on_search_pick, |s, ui, index: i32| {
        let app = ui.global::<App>();
        if let Some(hit) = s.hits.get(index.max(0) as usize).cloned() {
            app.set_search_open(false);
            match hit {
                Hit::Task(id) => s.open_task(&id),
                Hit::Project(id) => {
                    if let Some(i) = s.projects.iter().position(|p| p.id == id) {
                        s.go_project(i as i32);
                    }
                }
                Hit::Module(project, id) => {
                    if let Some(i) = s.projects.iter().position(|p| p.id == project) {
                        s.go_project(i as i32);
                    }
                    s.filter_label = None;
                    s.filter_module = Some(id);
                    s.page = 1;
                }
                Hit::Label(project, id) => {
                    if let Some(i) = s.projects.iter().position(|p| p.id == project) {
                        s.go_project(i as i32);
                    }
                    s.filter_module = None;
                    s.filter_label = Some(id);
                    s.page = 1;
                }
                Hit::Command(command) => match command {
                    "new-task" => {
                        if s.destination.is_none() && !s.projects.is_empty() {
                            let index = s.projects.iter().position(|p| Some(&p.id) == s.space.as_ref()).unwrap_or(0);
                            s.go_project(index as i32);
                        }
                        if s.destination.is_some() {
                            app.set_new_task_lane("".into());
                            app.set_new_task_open(true);
                        } else {
                            app.set_new_project_open(true);
                        }
                    }
                    "new-project" => app.set_new_project_open(true),
                    "home" => s.go_home(),
                    "calendar" => s.go_calendar(),
                    "timesheet" if s.destination.is_some() => s.page = 6,
                    "layout" => {
                        s.settings.work_layout =
                            if s.settings.work_layout == "list" { "kanban" } else { "list" }.into();
                        s.settings.save();
                    }
                    "theme" => {
                        if s.destination.is_some() {
                            app.set_theme_open(true);
                        }
                    }
                    "settings" => app.set_settings_open(true),
                    "export" => state::export_file(s, &ui, false),
                    "import" => state::import_file(s, &ui, false),
                    "archive" if s.destination.is_some() => s.page = 4,
                    "add-to-calendar" => {
                        if let Some(id) = s.selected_task.clone() {
                            s.open_event(&ui, &id);
                        }
                    }
                    _ => {}
                },
            }
        }
    });

    // Data and settings
    on!(on_export_all, |s, ui| {
        state::export_file(s, &ui, false);
    });
    on!(on_export_project, |s, ui| {
        state::export_file(s, &ui, true);
    });
    on!(on_open_markdown, |s, ui| {
        if s.destination.is_some() {
            ui.global::<App>().set_markdown_open(true);
        }
    });
    on!(on_open_calendar_export, |s, ui| {
        s.open_calendar_export(&ui);
    });
    on!(on_calexp_choice, |s, ui, key: SharedString, on: bool| {
        s.calexp_choice(&key, on);
    });
    on!(on_calexp_pick, |s, ui, key: SharedString, value: SharedString| {
        s.calexp_pick(&key, &value);
    });
    on!(on_open_event, |s, ui, id: SharedString| {
        s.open_event(&ui, &id);
    });
    on!(on_event_save, |s, ui| {
        s.save_event(&ui);
    });
    on!(on_calexp_save, |s, ui| {
        s.calexp_save(&ui);
    });
    on!(on_calexp_copied, |s, ui| {
        let _ = &s;
        State::toast(&ui, "Copied the calendar as Markdown.");
    });
    on!(on_markdown_choice, |s, ui, key: SharedString, on: bool| {
        s.set_markdown_choice(&key, on);
    });
    on!(on_markdown_pick, |s, ui, key: SharedString, value: SharedString| {
        s.set_markdown_pick(&key, &value);
    });
    on!(on_markdown_apply_preset, |s, ui, id: SharedString| {
        s.apply_markdown_preset(&ui, &id);
    });
    on!(on_markdown_save_preset, |s, ui, name: SharedString| {
        s.save_markdown_preset(&ui, &name);
    });
    on!(on_markdown_delete_preset, |s, ui, id: SharedString| {
        s.delete_markdown_preset(&ui, &id);
    });
    on!(on_save_markdown, |s, ui| {
        s.save_markdown(&ui);
    });
    on!(on_markdown_copied, |s, ui| {
        State::toast(&ui, "Markdown copied");
    });
    on!(on_import_data, |s, ui, replace: bool| {
        state::import_file(s, &ui, replace);
    });
    on!(on_back_up_now, |s, ui| {
        if backup::back_up(s) {
            State::toast(&ui, format!("Backed up to {}", backup::folder(&s.store_path).display()));
            ui.global::<App>().set_last_backup(dates::timestamp(dates::now_seconds() * 1000).into());
        } else {
            State::toast(&ui, "Backup failed.");
        }
    });
    on!(on_open_data_folder, |s, ui| {
        if let Some(folder) = std::path::Path::new(&s.store_path).parent()
            && !paths::reveal(folder)
        {
            State::toast(&ui, format!("Your data is in {}", folder.display()));
        }
    });
    on!(on_setting_changed, |s, ui, key: SharedString, value: SharedString| {
        if s.settings.set(&key, &value) {
            s.settings.save();
        }
    });
    on!(on_sync_connect, |s, ui, url: SharedString, token: SharedString| {
        s.sync_connect(&ui, &url, &token);
    });
    on!(on_sync_disconnect, |s, ui| {
        s.sync_disconnect(&ui);
    });
    on!(on_sync_upload, |s, ui| {
        s.sync_upload(&ui);
    });
    on!(on_confirm, |s, ui| {
        s.confirm(&ui);
    });
    on!(on_dismiss_toast, |s, ui| {
        let _ = &s;
        ui.global::<App>().set_toast("".into());
    });

    api.on_hsb_to_color(|h, s, b| {
        let (r, g, bl) = hsb_to_rgb(h, s, b);
        slint::Color::from_rgb_f32(r, g, bl)
    });

    wire_shortcuts(ui, state);

    // Remember whether the sidebar was hidden.
    {
        let state = state.clone();
        let weak = ui.as_weak();
        let timer = Box::leak(Box::new(slint::Timer::default()));
        timer.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(2), move || {
            let Some(ui) = weak.upgrade() else { return };
            let Ok(mut state) = state.try_borrow_mut() else {
                return;
            };
            let visible = ui.global::<App>().get_sidebar_visible();
            if state.settings.sidebar_visible != visible {
                state.settings.sidebar_visible = visible;
                state.settings.save();
            }
        });
    }
}

/// A change to the changed shortcuts, returning a message to show.
type ShortcutChange<'a> = dyn Fn(&mut std::collections::HashMap<String, Vec<String>>) -> Option<String> + 'a;

/// Keyboard shortcuts. The key-press lookup and the hints read a copy of the changed shortcuts, not
/// the state, so they work while the state is busy.
fn wire_shortcuts(ui: &MainWindow, state: &Rc<RefCell<State>>) {
    let api = ui.global::<Api>();
    let changed = Rc::new(RefCell::new(state.borrow().settings.shortcuts.clone()));
    State::show_shortcuts(ui, &changed.borrow());
    {
        let changed = changed.clone();
        api.on_shortcut(move |text, control, alt, shift| {
            shortcuts::action_for(&changed.borrow(), &text, control, alt, shift).unwrap_or("").into()
        });
    }
    {
        let changed = changed.clone();
        api.on_keys_for(move |id, _| shortcuts::display(&shortcuts::bindings(&changed.borrow(), &id)).into());
    }
    // Saves a change: in the settings file, the copy, and the Settings rows.
    let save = {
        let state = state.clone();
        let changed = changed.clone();
        let weak = ui.as_weak();
        Rc::new(move |change: &ShortcutChange<'_>| {
            let Some(ui) = weak.upgrade() else { return };
            let message = change(&mut changed.borrow_mut());
            if let Ok(mut state) = state.try_borrow_mut() {
                state.settings.shortcuts = changed.borrow().clone();
                state.settings.save();
            }
            let app = ui.global::<App>();
            app.set_recording_shortcut("".into());
            app.set_shortcut_version(app.get_shortcut_version() + 1);
            State::show_shortcuts(&ui, &changed.borrow());
            if let Some(message) = message {
                State::toast(&ui, message);
            }
        })
    };
    {
        let save = save.clone();
        let weak = ui.as_weak();
        api.on_record_shortcut(move |id, text, control, alt, shift| {
            let refused = std::cell::Cell::new(false);
            save(&|map| match shortcuts::record(map, &id, &text, control, alt, shift) {
                shortcuts::Recorded::Set { binding, taken_from: Some(other) } => Some(format!(
                    "{} moved from {} to {}.",
                    shortcuts::show(&binding),
                    shortcuts::find(other).map_or(other, |a| a.label),
                    shortcuts::find(&id).map_or("", |a| a.label)
                )),
                shortcuts::Recorded::Set { .. } => None,
                shortcuts::Recorded::Refused(why) => {
                    refused.set(true);
                    Some(why)
                }
            });
            // A refused key keeps the row waiting for another.
            if refused.get()
                && let Some(ui) = weak.upgrade()
            {
                ui.global::<App>().set_recording_shortcut(id.clone());
            }
        });
    }
    {
        let save = save.clone();
        api.on_clear_shortcut(move |id| {
            save(&|map| {
                shortcuts::set(map, &id, Vec::new());
                None
            })
        });
    }
    {
        let save = save.clone();
        api.on_reset_shortcut(move |id| {
            save(&|map| {
                shortcuts::reset(map, &id);
                None
            })
        });
    }
    api.on_reset_shortcuts(move || {
        save(&|map| {
            map.clear();
            Some("All shortcuts are back to their defaults.".into())
        })
    });
}

fn hsb_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}
