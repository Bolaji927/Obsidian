//! The calendar (a month of due dates), the timer, the task panel's time log, and the Time page
//! (a project's timesheet).
//!
//! The calendar comes from the core (`calendar_month`), from the store or the copy of a server's
//! data, so it shows offline. Dropping a card on a day is a due-date edit, with undo like any other.
//! Time entries are the core's; a timer started offline waits in the outbox with the rest.

use std::collections::HashMap;

use chrono::{Datelike, Local, TimeZone};
use openboard_core::{
    TimeEntry, TimesheetFormat, TimesheetGroup, TimesheetOptions, format_minutes, parse_minutes, timesheet_range,
};
use slint::{ComponentHandle, ModelRc, VecModel};

use crate::dates;
use crate::state::State;
use crate::{App, CalendarDayItem, CardItem, MainWindow, TimeRow};

/// How long a timer runs before the app asks whether it should still run, as the server does.
const LONG_TIMER_MINUTES: i64 = 4 * 60;

/// Cards a day shows before "+3 more".
const SHOWN_PER_DAY: usize = 3;

/// What the calendar and the Time page keep between calls.
pub struct Planner {
    /// The all-projects calendar is open (on Home).
    pub open: bool,
    /// `YYYY-MM`.
    pub month: String,
    pub show_done: bool,
    /// The day whose full list is open, from "+3 more".
    pub day: Option<String>,
    /// The Time page: range 0 this week, 1 last week, 2 this month, 3 last month, 4 all, 5 custom.
    pub range: i32,
    /// 0 by work item, 1 by module.
    pub group: i32,
    pub from: String,
    pub to: String,
    /// Minutes and whether the timer runs, per work item; and the running entry.
    pub totals: HashMap<String, (i64, bool)>,
    pub running: Option<TimeEntry>,
    /// The calendar export sheet's choices, and its format: `pdf`, `png`, `grid`, or `agenda`.
    pub export: openboard_core::CalendarExportOptions,
    pub export_kind: String,
    /// The running entry already asked about for running long.
    pub warned_timer: String,
}

impl Default for Planner {
    fn default() -> Self {
        Planner {
            open: false,
            month: this_month(),
            show_done: true,
            day: None,
            range: 0,
            group: 0,
            from: String::new(),
            to: String::new(),
            totals: HashMap::new(),
            running: None,
            export: Default::default(),
            export_kind: "pdf".into(),
            warned_timer: String::new(),
        }
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn this_month() -> String {
    dates::days_from_today(0)[..7].to_string()
}

fn now_millis() -> i64 {
    Local::now().timestamp_millis()
}

/// `0:42:10` for a running timer.
pub fn elapsed(millis: i64) -> String {
    let seconds = (millis / 1000).max(0);
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

/// `HH:MM` on this computer's clock.
fn clock(millis: i64) -> String {
    Local.timestamp_millis_opt(millis).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// `Mon Dec 7` (with the year when it isn't this year).
fn day_label(millis: i64) -> String {
    let Some(time) = Local.timestamp_millis_opt(millis).single() else { return String::new() };
    if time.year() == Local::now().year() {
        time.format("%a %b %-d").to_string()
    } else {
        time.format("%a %b %-d, %Y").to_string()
    }
}

/// The month `step` months from `month` (`YYYY-MM`).
fn shift_month(month: &str, step: i32) -> String {
    let year: i32 = month.get(..4).and_then(|y| y.parse().ok()).unwrap_or(2026);
    let number: i32 = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let index = year * 12 + number - 1 + step;
    format!("{:04}-{:02}", index.div_euclid(12), index.rem_euclid(12) + 1)
}

/// A day typed in the log form: empty or "today", "yesterday", or `YYYY-MM-DD`.
fn typed_day(text: &str) -> Option<String> {
    match text.trim().to_lowercase().as_str() {
        "" | "today" => Some(dates::days_from_today(0)),
        "yesterday" => Some(dates::days_from_today(-1)),
        other => dates::parse(other).map(dates::string),
    }
}

impl State {
    /// Totals per work item and the running timer, for cards, the panel, and the sidebar.
    pub fn load_time(&mut self) {
        let entries = self.store.all_time_entries().unwrap_or_default();
        let now = now_millis();
        self.planner.totals = openboard_core::task_totals(&entries, now)
            .into_iter()
            .map(|(id, total)| (id, (total.minutes, total.running)))
            .collect();
        self.planner.running = entries.into_iter().filter(|e| e.ended_at.is_none()).max_by_key(|e| e.started_at);
    }

    /// What a card shows for time: `2h 15m`, `2h 15m / 4h`, or `est. 4h`.
    pub fn card_time(&self, task_id: &str, estimate: Option<i64>) -> (String, bool) {
        let (minutes, running) = self.planner.totals.get(task_id).copied().unwrap_or((0, false));
        let text = match (minutes > 0 || running, estimate) {
            (true, Some(e)) => format!("{} / {}", format_minutes(minutes), format_minutes(e)),
            (true, None) => format_minutes(minutes),
            (false, Some(e)) => format!("est. {}", format_minutes(e)),
            (false, None) => String::new(),
        };
        (text, running)
    }

    /// The sidebar's timer: the running entry and how long it has run. Called every second.
    pub fn fill_timer(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let Some(entry) = &self.planner.running else {
            app.set_timer_running(false);
            return;
        };
        if !app.get_timer_running() || app.get_timer_task() != entry.task_id.as_str() {
            let task = self.find_task(&entry.task_id);
            let key =
                task.as_ref().and_then(|t| self.project(&t.project_id)).map(|p| p.key.clone()).unwrap_or_default();
            app.set_timer_task(entry.task_id.as_str().into());
            app.set_timer_ref(task.as_ref().map(|t| format!("{key}-{}", t.number)).unwrap_or_default().into());
            app.set_timer_title(task.map(|t| t.title).unwrap_or_default().into());
            app.set_timer_running(true);
        }
        app.set_timer_elapsed(elapsed(now_millis() - entry.started_at).into());
    }

    /// Once a timer has run `LONG_TIMER_MINUTES`, asks whether it should still run: a notification
    /// and a toast, once per entry. (The server sends the same to the phone.)
    pub fn timer_reminder(&mut self, ui: &MainWindow) {
        let Some(entry) = &self.planner.running else { return };
        let minutes = entry.minutes(now_millis());
        if minutes < LONG_TIMER_MINUTES || self.planner.warned_timer == entry.id {
            return;
        }
        self.planner.warned_timer = entry.id.clone();
        let label = self
            .find_task(&entry.task_id)
            .map(|t| {
                let key = self.project(&t.project_id).map(|p| p.key.clone()).unwrap_or_default();
                format!("{key}-{} {}", t.number, t.title)
            })
            .unwrap_or_else(|| "a work item".into());
        let text = format!("The timer on {label} has run {}. Still on it?", openboard_core::format_minutes(minutes));
        crate::today::notify("Still working?", &text);
        Self::toast(ui, text);
    }

    // ---------- Calendar ----------

    pub fn go_calendar(&mut self) {
        self.destination = None;
        self.selected_task = None;
        self.today.open = false;
        self.planner.open = true;
        self.planner.day = None;
    }

    pub fn calendar_shift(&mut self, step: i32) {
        self.planner.month = if step == 0 { this_month() } else { shift_month(&self.planner.month, step) };
        self.planner.day = None;
    }

    /// A card dropped on a day (`YYYY-MM-DD`), on TBD, or on "No due date" (`none`).
    pub fn calendar_drop(&mut self, ui: &MainWindow, id: &str, day: &str) {
        let due = match day {
            "none" => None,
            "TBD" => Some("TBD".to_string()),
            day => Some(day.to_string()),
        };
        let label = match &due {
            None => "No due date".to_string(),
            Some(d) if d == "TBD" => "Due TBD".to_string(),
            Some(d) => format!("Due {}", dates::long_label(d)),
        };
        self.edit_task(ui, id, |task| task.due_date = due);
        State::toast(ui, format!("{label}. Ctrl Z takes it back."));
    }

    pub fn fill_calendar(&mut self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let all = self.destination.is_none() && self.planner.open;
        app.set_calendar_open(all);
        if !all && !(self.destination.is_some() && self.page == 5) {
            return;
        }
        let project = if all { String::new() } else { self.destination.clone().unwrap_or_default() };
        let today = dates::days_from_today(0);
        let Some(month) = State::attempt(
            ui,
            self.store.calendar(project, self.planner.month.clone(), today.clone(), self.planner.show_done),
        ) else {
            return;
        };
        let (labels, modules) = (HashMap::new(), HashMap::new());
        let cards = |tasks: &[openboard_core::TaskItem]| -> Vec<CardItem> {
            tasks.iter().map(|t| self.card(t, &labels, &modules, None)).collect()
        };
        let weeks: Vec<ModelRc<CalendarDayItem>> = month
            .days
            .chunks(7)
            .map(|week| {
                model(
                    week.iter()
                        .map(|d| CalendarDayItem {
                            day: d.day.as_str().into(),
                            date: d.date as i32,
                            in_month: d.in_month,
                            today: d.today,
                            cards: model(cards(&d.tasks[..d.tasks.len().min(SHOWN_PER_DAY)])),
                            more: d.tasks.len().saturating_sub(SHOWN_PER_DAY) as i32,
                        })
                        .collect(),
                )
            })
            .collect();
        app.set_calendar_weeks(model(weeks));
        app.set_calendar_title(month.title.as_str().into());
        app.set_calendar_is_current(month.month == today[..7]);
        app.set_calendar_tbd(model(cards(&month.tbd)));
        app.set_calendar_undated(model(cards(&month.undated)));
        app.set_calendar_show_done(self.planner.show_done);
        match self.planner.day.as_ref().and_then(|day| month.days.iter().find(|d| d.day == *day)) {
            Some(day) => {
                let title = dates::parse(&day.day).map(|d| d.format("%A, %B %-d").to_string()).unwrap_or_default();
                app.set_calendar_day(CalendarDayItem {
                    day: title.into(),
                    date: day.date as i32,
                    in_month: day.in_month,
                    today: day.today,
                    cards: model(cards(&day.tasks)),
                    more: 0,
                });
                app.set_calendar_day_open(true);
            }
            None => app.set_calendar_day_open(false),
        }
    }

    // ---------- Timer and time log ----------

    pub fn start_timer(&mut self, ui: &MainWindow, id: &str) {
        if State::attempt(ui, self.store.start_timer(id.to_string())).is_some() {
            State::toast(ui, "Timer started. Stop it from the sidebar or the work item.");
        }
    }

    pub fn stop_timer(&mut self, ui: &MainWindow) {
        if let Some(Some(entry)) = State::attempt(ui, self.store.stop_timer()) {
            State::toast(ui, format!("Logged {}.", format_minutes(entry.minutes(now_millis()))));
        }
    }

    /// Logs time by hand: `1h 30m` on a day (today by default).
    pub fn log_time(&mut self, ui: &MainWindow, id: &str, length: &str, day: &str, note: &str) {
        let Some(minutes) = State::attempt(ui, parse_minutes(length)) else { return };
        if minutes <= 0 {
            State::toast(ui, "Log at least a minute.");
            return;
        }
        let Some(day) = typed_day(day) else {
            State::toast(ui, "Type the day as YYYY-MM-DD, or leave it empty for today.");
            return;
        };
        // Today it ends now; on an earlier day it starts at 09:00, as the `openboard log` command does.
        let start = if day == dates::days_from_today(0) {
            now_millis() - minutes * 60_000
        } else {
            let date = dates::parse(&day).unwrap_or_else(dates::today);
            Local
                .from_local_datetime(&date.and_hms_opt(9, 0, 0).unwrap_or_default())
                .single()
                .map(|t| t.timestamp_millis())
                .unwrap_or_else(now_millis)
        };
        let entry = TimeEntry {
            id: String::new(),
            task_id: id.to_string(),
            started_at: start,
            ended_at: Some(start + minutes * 60_000),
            note: note.trim().to_string(),
        };
        if State::attempt(ui, self.store.save_time_entry(entry)).is_some() {
            State::toast(ui, format!("Logged {}.", format_minutes(minutes)));
        }
    }

    pub fn delete_time_entry(&mut self, ui: &MainWindow, id: &str) {
        if State::attempt(ui, self.store.delete_time_entry(id.to_string())).is_some() {
            State::toast(ui, "Time entry deleted.");
        }
    }

    /// The estimate typed in the panel: `4h`, `1h 30m`, or empty for none.
    pub fn set_estimate(&mut self, ui: &MainWindow, id: &str, text: &str) {
        let estimate = if text.trim().is_empty() {
            None
        } else {
            match State::attempt(ui, parse_minutes(text)) {
                Some(minutes) => Some(minutes),
                None => return,
            }
        };
        self.edit_task(ui, id, |task| task.estimate_minutes = estimate);
    }

    /// The task panel's time: total, estimate, whether it's timed, and its entries, newest first.
    pub fn fill_task_time(&self, ui: &MainWindow, task: &openboard_core::TaskItem) -> (String, String, f32, bool) {
        let app = ui.global::<App>();
        let entries = self.store.task_time_entries(task.id.clone()).unwrap_or_default();
        let now = now_millis();
        let rows: Vec<TimeRow> = entries.iter().rev().map(|e| entry_row(e, String::new(), now)).collect();
        app.set_task_time(model(rows));
        let total: i64 = entries.iter().map(|e| e.minutes(now)).sum();
        let timing = entries.iter().any(|e| e.ended_at.is_none());
        let estimate = task.estimate_minutes.map(format_minutes).unwrap_or_default();
        let fraction = task.estimate_minutes.filter(|e| *e > 0).map_or(0.0, |e| total as f32 / e as f32);
        let total_text = if total > 0 || timing { format_minutes(total) } else { String::new() };
        (estimate, total_text, fraction, timing)
    }

    // ---------- Time page ----------

    fn time_options(&self, format: TimesheetFormat) -> TimesheetOptions {
        let (from, to) = self.time_range();
        TimesheetOptions {
            from,
            to,
            group_by: if self.planner.group == 1 { TimesheetGroup::Module } else { TimesheetGroup::Task },
            format,
            utc_offset_minutes: dates::utc_offset_minutes(),
            ..Default::default()
        }
    }

    /// The Time page's days, `(from, to)`; empty for no limit.
    fn time_range(&self) -> (String, String) {
        let today = dates::days_from_today(0);
        let named = match self.planner.range {
            0 => "this_week",
            1 => "last_week",
            2 => "this_month",
            3 => "last_month",
            4 => return (String::new(), String::new()),
            _ => return (self.planner.from.clone(), self.planner.to.clone()),
        };
        timesheet_range(named, &today).unwrap_or_default()
    }

    pub fn time_set_custom(&mut self, ui: &MainWindow, from: &str, to: &str) {
        let (from, to) = (from.trim(), to.trim());
        for day in [from, to] {
            if !day.is_empty() && dates::parse(day).is_none() {
                State::toast(ui, format!("'{day}' isn't a day like 2026-12-01."));
                return;
            }
        }
        if !from.is_empty() && !to.is_empty() && from > to {
            State::toast(ui, "The first day comes after the last day.");
            return;
        }
        self.planner.range = 5;
        self.planner.from = from.to_string();
        self.planner.to = to.to_string();
    }

    pub fn fill_time_page(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_time_range(self.planner.range);
        app.set_time_group(self.planner.group);
        app.set_time_from(self.planner.from.as_str().into());
        app.set_time_to(self.planner.to.as_str().into());
        let Some(project_id) = self.destination.clone().filter(|_| self.page == 6) else { return };
        let (from, to) = self.time_range();
        let label = match (from.as_str(), to.as_str()) {
            ("", "") => "All time".to_string(),
            (from, "") => format!("From {}", dates::long_label(from)),
            ("", to) => format!("Up to {}", dates::long_label(to)),
            (from, to) => {
                let short = |d: &str| dates::parse(d).map(|d| d.format("%a %b %-d").to_string()).unwrap_or_default();
                if from == to { short(from) } else { format!("{} – {}", short(from), short(to)) }
            }
        };
        app.set_time_range_label(label.into());
        let entries = self.store.time_entries(project_id.clone()).unwrap_or_default();
        let offset = dates::utc_offset_minutes();
        let now = now_millis();
        let in_range: Vec<&TimeEntry> = entries
            .iter()
            .filter(|e| {
                let day = openboard_core::local_day(e.started_at, offset);
                (from.is_empty() || day >= from) && (to.is_empty() || day <= to)
            })
            .collect();
        let total: i64 = in_range.iter().map(|e| e.minutes(now)).sum();
        app.set_time_total(if in_range.is_empty() { "no time logged".into() } else { format_minutes(total).into() });

        // Groups like the timesheet: work items by their first entry, or modules in board order.
        let tasks: HashMap<String, openboard_core::TaskItem> = self
            .store
            .tasks(project_id.clone())
            .unwrap_or_default()
            .into_iter()
            .chain(self.store.archived_tasks(project_id.clone()).unwrap_or_default())
            .map(|t| (t.id.clone(), t))
            .collect();
        let key = self.project(&project_id).map(|p| p.key.clone()).unwrap_or_default();
        let modules = self.store.modules(project_id.clone()).unwrap_or_default();
        let name = |task_id: &str| {
            tasks.get(task_id).map(|t| format!("{key}-{} {}", t.number, t.title)).unwrap_or_else(|| "Deleted".into())
        };
        let mut groups: Vec<(String, usize, Vec<&TimeEntry>)> = vec![];
        for entry in &in_range {
            let (title, rank) = if self.planner.group == 1 {
                let module = tasks.get(&entry.task_id).and_then(|t| t.module_id.clone());
                match module.and_then(|id| modules.iter().position(|m| m.id == id)) {
                    Some(index) => (modules[index].name.clone(), index),
                    None => ("No module".to_string(), usize::MAX),
                }
            } else {
                (name(&entry.task_id), 0)
            };
            match groups.iter_mut().find(|(t, r, _)| *t == title && *r == rank) {
                Some(group) => group.2.push(entry),
                None => groups.push((title, rank, vec![entry])),
            }
        }
        if self.planner.group == 1 {
            groups.sort_by_key(|(_, rank, _)| *rank);
        }
        let mut rows = vec![];
        for (title, _, list) in groups {
            let minutes: i64 = list.iter().map(|e| e.minutes(now)).sum();
            let estimate = if self.planner.group == 0 {
                list.first()
                    .and_then(|e| tasks.get(&e.task_id))
                    .and_then(|t| t.estimate_minutes)
                    .map(|e| format!(" of {}", format_minutes(e)))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            rows.push(TimeRow {
                kind: 1,
                title: title.into(),
                length: format!("{}{estimate}", format_minutes(minutes)).into(),
                ..Default::default()
            });
            for entry in list {
                let title = if self.planner.group == 1 { name(&entry.task_id) } else { String::new() };
                rows.push(entry_row(entry, title, now));
            }
        }
        app.set_time_rows(model(rows));
        let text = self.store.timesheet(project_id, self.time_options(TimesheetFormat::Markdown)).unwrap_or_default();
        app.set_time_text(text.into());
    }

    /// Saves the timesheet as Markdown or CSV.
    pub fn time_save(&self, ui: &MainWindow, format: &str) {
        let Some(project) = self.destination.as_ref().and_then(|id| self.project(id)).cloned() else { return };
        let (format, extension, kind) = if format == "csv" {
            (TimesheetFormat::Csv, "csv", "CSV")
        } else {
            (TimesheetFormat::Markdown, "md", "Markdown")
        };
        let Some(text) = State::attempt(ui, self.store.timesheet(project.id.clone(), self.time_options(format))) else {
            return;
        };
        let (from, to) = self.time_range();
        let name: String = project.name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
        let range = match (from.as_str(), to.as_str()) {
            ("", "") => String::new(),
            (from, to) => format!(" {from} to {to}"),
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(kind, &[extension])
            .set_file_name(format!("{} timesheet{range}.{extension}", name.trim()))
            .set_title("Save timesheet")
            .save_file()
        else {
            return;
        };
        if State::attempt(ui, std::fs::write(&path, text)).is_some() {
            State::toast(ui, format!("Saved to {}", path.display()));
        }
    }
}

fn entry_row(entry: &TimeEntry, title: String, now: i64) -> TimeRow {
    TimeRow {
        kind: 0,
        id: entry.id.as_str().into(),
        task_id: entry.task_id.as_str().into(),
        title: title.into(),
        day: day_label(entry.started_at).into(),
        start: clock(entry.started_at).into(),
        end: entry.ended_at.map(clock).unwrap_or_default().into(),
        length: format_minutes(entry.minutes(now)).into(),
        note: entry.note.as_str().into(),
        running: entry.ended_at.is_none(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_step_over_years() {
        assert_eq!(shift_month("2026-12", 1), "2027-01");
        assert_eq!(shift_month("2026-01", -1), "2025-12");
        assert_eq!(shift_month("2026-06", 0), "2026-06");
    }

    #[test]
    fn timers_read_as_hours_minutes_seconds() {
        assert_eq!(elapsed(0), "0:00:00");
        assert_eq!(elapsed(3_723_000), "1:02:03");
    }

    #[test]
    fn days_typed_in_the_log_form() {
        assert_eq!(typed_day(""), Some(dates::days_from_today(0)));
        assert_eq!(typed_day("Yesterday"), Some(dates::days_from_today(-1)));
        assert_eq!(typed_day("2026-12-01").as_deref(), Some("2026-12-01"));
        assert_eq!(typed_day("soon"), None);
    }
}
