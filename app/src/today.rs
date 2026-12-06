//! The Today page, check-ins, the weekly review, and the app's own reminders.
//!
//! The plan lives in the store (`today_plan` table), so the window, the web app, agents and the
//! server's phone reminders see the same day. While the app is open it checks every 20 seconds
//! whether a reminder's time has come (in this computer's time zone); then it shows a desktop
//! notification and opens the check-in in the window. Each reminder shows once a day: the day it
//! showed is kept in the app settings. The morning one also shows when the app opens later in the
//! day, until the end-of-day time.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, Timelike};
use openboard_core::{ReminderKind, ReminderSettings, TaskItem, TaskStatus};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::dates;
use crate::state::State;
use crate::{App, CardItem, MainWindow};

/// How late a reminder may still show, in minutes.
const WINDOW: u32 = 30;

/// What the Today page and the reminders keep between calls.
#[derive(Default)]
pub struct Today {
    pub open: bool,
    /// Days from today the page shows.
    pub offset: i64,
    pub query: String,
    /// Weeks back the review shows.
    pub review_offset: i64,
    settings: Option<(Instant, ReminderSettings)>,
    last_check: Option<Instant>,
    /// The kind the open check-in is for.
    pub checkin: Option<ReminderKind>,
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn kind_index(kind: ReminderKind) -> i32 {
    ReminderKind::ALL.iter().position(|k| *k == kind).unwrap_or(0) as i32
}

/// `8`, `8:30`, `830`, `8pm`, `20:00` → `HH:MM`; empty stays empty (off).
pub fn normalize_time(text: &str) -> Option<String> {
    let text = text.trim().to_lowercase();
    if text.is_empty() || text == "off" {
        return Some(String::new());
    }
    let (body, pm, am) = if let Some(b) = text.strip_suffix("pm") {
        (b.trim(), true, false)
    } else if let Some(b) = text.strip_suffix("am") {
        (b.trim(), false, true)
    } else {
        (text.as_str(), false, false)
    };
    let (h, m) = match body.split_once(':').or_else(|| body.split_once('.')) {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if body.len() > 2 => (body[..body.len() - 2].parse().ok()?, body[body.len() - 2..].parse().ok()?),
        None => (body.parse().ok()?, 0),
    };
    let h = match (pm, am, h) {
        (true, _, 1..=11) => h + 12,
        (_, true, 12) => 0,
        (true, _, 12) | (_, true, _) | (false, false, _) => h,
        _ => return None,
    };
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

/// A long random ntfy topic: anyone who knows a topic on a public server can read it.
pub fn random_topic() -> String {
    use std::hash::{BuildHasher, Hasher};
    let alphabet = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut out = String::from("openboard-");
    for round in 0..2u64 {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u64(round ^ dates::now_seconds() as u64);
        hasher.write_u32(std::process::id());
        let mut bits = hasher.finish();
        for _ in 0..8 {
            out.push(alphabet[(bits & 31) as usize] as char);
            bits >>= 5;
        }
    }
    out
}

/// This computer's time zone, such as `Europe/London`.
fn local_zone() -> String {
    std::env::var("TZ")
        .ok()
        .filter(|z| z.contains('/'))
        .or_else(|| iana_time_zone::get_timezone().ok())
        .unwrap_or_default()
}

/// Shows a desktop notification. Where there is no notification service it does nothing.
pub(crate) fn notify(title: &str, body: &str) {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        let title = title.to_string();
        let body = body.to_string();
        // D-Bus can take a moment; keep the window responsive.
        std::thread::spawn(move || {
            let mut notification = notify_rust::Notification::new();
            notification.summary(&title).body(&body).appname("OpenBoard");
            #[cfg(target_os = "linux")]
            notification.icon(crate::APP_ID);
            if let Err(error) = notification.show() {
                eprintln!("openboard: notification: {error}");
            }
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (title, body);
    }
}

impl State {
    pub fn today_day(&self) -> String {
        dates::days_from_today(self.today.offset)
    }

    fn cards(&self, tasks: &[TaskItem]) -> ModelRc<CardItem> {
        let (labels, modules) = (HashMap::new(), HashMap::new());
        model(tasks.iter().map(|t| self.card(t, &labels, &modules, None)).collect())
    }

    /// The Today page, the sidebar's count, and whether the selected item is planned today.
    pub fn fill_today(&mut self, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_today_open(self.today.open && self.destination.is_none());
        let today = dates::days_from_today(0);
        let today_plan = self.store.today_plan(today.clone()).ok();
        let open_today =
            today_plan.as_ref().map_or(0, |p| p.planned.iter().filter(|t| t.status != TaskStatus::Done).count());
        app.set_today_open_count(open_today as i32);
        app.set_task_planned(
            self.selected_task
                .as_ref()
                .is_some_and(|id| today_plan.as_ref().is_some_and(|p| p.planned.iter().any(|t| &t.id == id))),
        );
        let day = self.today_day();
        let plan = if day == today { today_plan } else { self.store.today_plan(day.clone()).ok() };
        let Some(plan) = plan else { return };
        app.set_today_offset(self.today.offset as i32);
        app.set_today_title(
            match self.today.offset {
                0 => "Today".to_string(),
                1 => "Tomorrow".to_string(),
                -1 => "Yesterday".to_string(),
                _ => dates::long_label(&day),
            }
            .into(),
        );
        let date = dates::parse(&day).map(|d| d.format("%A, %B %-d").to_string()).unwrap_or_default();
        let subtitle = if plan.planned.is_empty() {
            format!("{date} · Nothing planned yet")
        } else {
            format!("{date} · {} of {} done", plan.done, plan.planned.len())
        };
        app.set_today_subtitle(subtitle.into());
        app.set_today_planned(self.cards(&plan.planned));
        app.set_today_done(plan.done as i32);
        app.set_today_total(plan.planned.len() as i32);
        app.set_today_overdue(self.cards(&plan.overdue));
        app.set_today_due(self.cards(&plan.due));
        app.set_today_carried(self.cards(&plan.carried));
        app.set_today_carried_from(
            if plan.carried_from.is_empty() { String::new() } else { dates::short_label(&plan.carried_from) }.into(),
        );
        let mut suggestions: Vec<TaskItem> =
            plan.overdue.iter().chain(&plan.due).chain(&plan.carried).cloned().collect();
        suggestions.dedup_by(|a, b| a.id == b.id);
        suggestions.truncate(6);
        app.set_checkin_suggestions(self.cards(&suggestions));
        self.fill_today_results(ui, &plan.planned);
    }

    /// Open work items matching the Add to Today search, best first.
    fn fill_today_results(&self, ui: &MainWindow, planned: &[TaskItem]) {
        let app = ui.global::<App>();
        let query = self.today.query.trim();
        if query.is_empty() {
            app.set_today_results(model(Vec::new()));
            return;
        }
        let hits = self.store.search(query.to_string(), 30).map(|r| r.tasks).unwrap_or_default();
        let tasks: Vec<TaskItem> = hits
            .into_iter()
            .filter_map(|hit| self.find_task(&hit.id))
            .filter(|t| {
                t.status != TaskStatus::Done && t.archived_at.is_none() && !planned.iter().any(|p| p.id == t.id)
            })
            .take(8)
            .collect();
        app.set_today_results(self.cards(&tasks));
    }

    pub fn go_today(&mut self) {
        self.destination = None;
        self.selected_task = None;
        self.today.open = true;
        self.today.offset = 0;
        self.planner.open = false;
    }

    pub fn plan(&mut self, ui: &MainWindow, id: &str) {
        let day = self.today_day();
        self.remember_plans("plan change", &[&day]);
        if Self::attempt(ui, self.store.plan_task(day, id.to_string())).is_some() {
            self.today.query.clear();
        }
    }

    pub fn unplan(&mut self, ui: &MainWindow, id: &str) {
        let day = self.today_day();
        self.remember_plans("plan change", &[&day]);
        Self::attempt(ui, self.store.unplan_task(day, id.to_string()));
    }

    /// Moves a planned item to the next day.
    pub fn plan_tomorrow(&mut self, ui: &MainWindow, id: &str) {
        let day = self.today_day();
        let next = dates::days_from_today(self.today.offset + 1);
        self.remember_plans("move to tomorrow", &[&day, &next]);
        if Self::attempt(ui, self.store.plan_task(next, id.to_string())).is_some() {
            Self::attempt(ui, self.store.unplan_task(day, id.to_string()));
            Self::toast(ui, "Moved to tomorrow.");
        }
    }

    /// Ctrl D and the panel's Today button: adds the item to today, or takes it off.
    pub fn toggle_today(&mut self, ui: &MainWindow, id: &str) {
        if id.is_empty() {
            return;
        }
        let day = dates::days_from_today(0);
        let planned = self.store.today_plan(day.clone()).is_ok_and(|p| p.planned.iter().any(|t| t.id == id));
        self.remember_plans("plan change", &[&day]);
        if planned {
            Self::attempt(ui, self.store.unplan_task(day, id.to_string()));
            Self::toast(ui, "Taken off today's plan.");
        } else if Self::attempt(ui, self.store.plan_task(day, id.to_string())).is_some() {
            Self::toast(ui, "Added to today's plan.");
        }
    }

    pub fn move_open_tomorrow(&mut self, ui: &MainWindow) {
        let day = self.today_day();
        let next = dates::days_from_today(self.today.offset + 1);
        self.remember_plans("move to tomorrow", &[&day, &next]);
        if let Some(moved) = Self::attempt(ui, self.store.move_open_plan(day, next)) {
            Self::toast(
                ui,
                match moved {
                    0 => "Nothing open to move.".to_string(),
                    1 => "Moved 1 open item to tomorrow.".to_string(),
                    n => format!("Moved {n} open items to tomorrow."),
                },
            );
        }
    }

    // MARK: Check-ins and the weekly review

    /// Opens the check-in for a time of day. Returns false when there is nothing to say.
    pub fn open_checkin(&mut self, ui: &MainWindow, kind: ReminderKind) -> bool {
        let day = dates::days_from_today(0);
        let Ok(Some(reminder)) = self.store.reminder(kind, day, dates::utc_offset_minutes()) else {
            return false;
        };
        let app = ui.global::<App>();
        self.today.offset = 0;
        self.today.checkin = Some(kind);
        app.set_checkin_title(reminder.title.into());
        // The window lists the items itself; keep the notification's other lines.
        let body: Vec<&str> = reminder.body.lines().filter(|l| !l.starts_with('•')).collect();
        app.set_checkin_body(body.join("\n").trim_end_matches(':').into());
        app.set_checkin_kind(kind_index(kind));
        app.set_checkin_open(true);
        true
    }

    pub fn close_checkin(&mut self, ui: &MainWindow) {
        self.today.checkin = None;
        ui.global::<App>().set_checkin_open(false);
    }

    pub fn open_review(&mut self, ui: &MainWindow) {
        self.today.review_offset = 0;
        self.fill_review(ui);
        ui.global::<App>().set_review_open(true);
    }

    pub fn shift_review(&mut self, ui: &MainWindow, step: i64) {
        self.today.review_offset = (self.today.review_offset + step).min(0);
        self.fill_review(ui);
    }

    fn fill_review(&self, ui: &MainWindow) {
        let day = dates::days_from_today(self.today.review_offset * 7);
        if let Some(review) = Self::attempt(ui, self.store.weekly_review(day, dates::utc_offset_minutes())) {
            let app = ui.global::<App>();
            let from = dates::parse(&review.week_start).map(|d| d.format("%b %-d").to_string()).unwrap_or_default();
            let to = dates::parse(&review.week_end).map(|d| d.format("%b %-d").to_string()).unwrap_or_default();
            app.set_review_summary(format!("{from} – {to} · {}", review.summary).into());
            app.set_review_text(review.markdown.into());
        }
    }

    // MARK: Reminder settings

    fn reminder_settings(&mut self, fresh: bool) -> Option<ReminderSettings> {
        let stale = self.today.settings.as_ref().is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(300));
        if fresh || stale {
            match self.store.reminder_settings() {
                Ok(settings) => self.today.settings = Some((Instant::now(), settings)),
                Err(_) if self.today.settings.is_some() => {}
                Err(_) => return None,
            }
        }
        self.today.settings.as_ref().map(|(_, s)| s.clone())
    }

    /// Forgets the cached settings, for a switch to other data.
    pub fn forget_reminder_settings(&mut self) {
        self.today.settings = None;
    }

    /// Settings › Reminders.
    pub fn fill_reminder_settings(&mut self, ui: &MainWindow) {
        let Some(s) = self.reminder_settings(true) else { return };
        let app = ui.global::<App>();
        app.set_reminders_enabled(s.enabled);
        app.set_reminders_desktop(s.desktop);
        app.set_reminders_phone(s.phone);
        let times: Vec<SharedString> = ReminderKind::ALL.iter().map(|k| s.time(*k).into()).collect();
        app.set_reminder_times(model(times));
        app.set_reminders_topic(s.ntfy_topic.as_str().into());
        app.set_reminders_ntfy_server(s.ntfy_server.as_str().into());
        app.set_reminders_token_set(s.ntfy_token_set);
        app.set_reminders_review_day(s.review_weekday as i32);
        app.set_reminders_weekends(s.workdays.contains(&6) && s.workdays.contains(&7));
        let zone = local_zone();
        app.set_reminders_zone(if zone.is_empty() { "this computer's time zone".into() } else { zone.into() });
    }

    pub fn set_reminder(&mut self, ui: &MainWindow, key: &str, value: &str) {
        let Some(mut s) = self.reminder_settings(true) else {
            Self::toast(ui, "Can't read the reminder settings.");
            return;
        };
        let on = value == "true";
        match key {
            "enabled" => s.enabled = on,
            "desktop" => s.desktop = on,
            "phone" => {
                s.phone = on;
                if on && s.ntfy_topic.trim().is_empty() {
                    s.ntfy_topic = random_topic();
                }
                if s.ntfy_server.trim().is_empty() {
                    s.ntfy_server = "https://ntfy.sh".into();
                }
            }
            "weekends" => s.workdays = if on { (1..=7).collect() } else { (1..=5).collect() },
            "review_day" => s.review_weekday = value.parse().unwrap_or(5),
            "ntfy_server" => s.ntfy_server = value.trim().trim_end_matches('/').to_string(),
            "ntfy_topic" => s.ntfy_topic = value.trim().to_string(),
            "new_topic" => s.ntfy_topic = random_topic(),
            // Empty keeps the saved token (the field never shows it).
            "ntfy_token" if value.trim().is_empty() => {}
            "ntfy_token" => s.ntfy_token = value.trim().to_string(),
            _ if key.starts_with("time") => {
                let Some(time) = normalize_time(value) else {
                    Self::toast(ui, format!("'{value}' is not a time. Try 8:00, 15:30 or 3pm."));
                    self.fill_reminder_settings(ui);
                    return;
                };
                match key {
                    "time0" => s.morning = time,
                    "time1" => s.midday = time,
                    "time2" => s.afternoon = time,
                    "time3" => s.end_of_day = time,
                    _ => s.review_time = time,
                }
            }
            _ => return,
        }
        s.time_zone = local_zone();
        if let crate::backend::Store::Remote(remote) = &*self.store {
            s.app_url = remote.url.clone();
        }
        Self::attempt(ui, self.store.save_reminder_settings(s));
        self.fill_reminder_settings(ui);
    }

    pub fn test_reminder(&mut self, ui: &MainWindow) {
        if Self::attempt(ui, self.store.test_reminder()).is_some() {
            Self::toast(ui, "Sent. It should show on your phone in a few seconds.");
        }
    }

    // MARK: The reminder clock

    /// Called by the window's poll: shows reminders whose time has come.
    pub fn reminder_tick(&mut self, ui: &MainWindow) {
        let first = self.today.last_check.is_none();
        if self.today.last_check.is_some_and(|at| at.elapsed() < Duration::from_secs(20)) {
            return;
        }
        self.today.last_check = Some(Instant::now());
        let Some(settings) = self.reminder_settings(false) else { return };
        if !settings.enabled {
            return;
        }
        let now = Local::now();
        let day = dates::string(now.date_naive());
        let weekday = now.weekday().number_from_monday();
        let minutes = now.hour() * 60 + now.minute();
        let mut due = settings.due_at(weekday, minutes, WINDOW);
        // Opened later in the day: the morning check-in, once, until the end of the day.
        if first && settings.workdays.contains(&weekday) && !due.contains(&ReminderKind::Morning) {
            let start = settings.minutes(ReminderKind::Morning);
            let end = settings.minutes(ReminderKind::EndOfDay).unwrap_or(24 * 60);
            if start.is_some_and(|start| minutes >= start && minutes < end) {
                due.insert(0, ReminderKind::Morning);
            }
        }
        for kind in due {
            if self.settings.reminders_shown.get(kind.key()).is_some_and(|d| *d == day) {
                continue;
            }
            self.settings.reminders_shown.insert(kind.key().to_string(), day.clone());
            self.settings.save();
            self.show_reminder(ui, kind, &settings, &day);
        }
    }

    fn show_reminder(&mut self, ui: &MainWindow, kind: ReminderKind, settings: &ReminderSettings, day: &str) {
        let app = ui.global::<App>();
        let busy = app.get_search_open()
            || app.get_new_task_open()
            || app.get_new_project_open()
            || app.get_settings_open()
            || app.get_markdown_open()
            || app.get_calexp_open()
            || app.get_theme_open()
            || app.get_checkin_open()
            || app.get_review_open()
            || !app.get_confirm_text().is_empty();
        if kind == ReminderKind::WeeklyReview {
            if settings.desktop
                && let Ok(review) = self.store.weekly_review(day.to_string(), dates::utc_offset_minutes())
            {
                notify("Your week in review", &review.summary);
            }
            if !busy {
                self.open_review(ui);
            }
            return;
        }
        let Ok(Some(reminder)) = self.store.reminder(kind, day.to_string(), dates::utc_offset_minutes()) else {
            return;
        };
        if settings.desktop {
            notify(&reminder.title, &reminder.body);
        }
        if !busy {
            self.open_checkin(ui, kind);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_like_people_type_them() {
        assert_eq!(normalize_time("8").as_deref(), Some("08:00"));
        assert_eq!(normalize_time("8:30").as_deref(), Some("08:30"));
        assert_eq!(normalize_time("830").as_deref(), Some("08:30"));
        assert_eq!(normalize_time("1730").as_deref(), Some("17:30"));
        assert_eq!(normalize_time("3pm").as_deref(), Some("15:00"));
        assert_eq!(normalize_time("12 am").as_deref(), Some("00:00"));
        assert_eq!(normalize_time("12pm").as_deref(), Some("12:00"));
        assert_eq!(normalize_time("").as_deref(), Some(""));
        assert_eq!(normalize_time("25:00"), None);
        assert_eq!(normalize_time("13pm"), None);
        assert_eq!(normalize_time("soon"), None);
    }

    #[test]
    fn topics_are_long_and_random() {
        let (a, b) = (random_topic(), random_topic());
        assert_eq!(a.len(), "openboard-".len() + 16);
        assert_ne!(a, b);
    }
}
