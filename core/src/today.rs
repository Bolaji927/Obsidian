//! Today: the work items picked for a day, the reminders that ask about them, and the weekly review.
//!
//! - A plan is a list of work items for one day (`today_plan` table: day, task, order). Picking an
//!   item for a day doesn't change the item; done items stay on the plan, ticked.
//! - `compose` builds a day's view from the plans and the work items: what's planned, what's due
//!   today or overdue and not planned yet, and what was planned on the last planned day and is still
//!   open ("carried over"). It's a pure function, so the server's copy of the data (desktop, offline)
//!   gives the same answer as the store.
//! - `reminder` writes the 8, 12, 3, and 5 o'clock prompts; `weekly_review` sums up a week.
//! - `ReminderSettings` (times, days, ntfy) are kept in the store's `app_setting` table so the
//!   desktop app, the web app, and the server's scheduler share them.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::CoreError;
use crate::markdown::{day, days_from_civil};
use crate::model::{Priority, TaskItem, TaskStatus};
use crate::store::ProjectStore;
use crate::time::{TimeEntry, format_minutes};

/// One work item planned for one day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TodayEntry {
    pub day: String,
    pub task_id: String,
    pub sort_order: i64,
}

/// A day's view: what's planned, and what could be.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct TodayPlan {
    pub day: String,
    /// Planned for the day, in plan order, done ones included.
    pub planned: Vec<TaskItem>,
    /// Open, due that day, not planned.
    pub due: Vec<TaskItem>,
    /// Open, due before that day, not planned.
    pub overdue: Vec<TaskItem>,
    /// Open, planned on the last earlier day that had a plan, not planned again.
    pub carried: Vec<TaskItem>,
    /// That earlier day, or empty.
    pub carried_from: String,
    /// How many planned items are done.
    pub done: u32,
}

/// When `reminder` is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ReminderKind {
    /// 8 a.m.: plan the day, here's what's due.
    Morning,
    /// Noon: how's it going, change the plan?
    Midday,
    /// 3 p.m.: two hours left, what's still to finish.
    Afternoon,
    /// 5 p.m.: wrap up, move what's open to tomorrow.
    EndOfDay,
    /// Friday afternoon: the week in review.
    WeeklyReview,
}

impl ReminderKind {
    pub const ALL: [ReminderKind; 5] =
        [Self::Morning, Self::Midday, Self::Afternoon, Self::EndOfDay, Self::WeeklyReview];

    pub fn key(self) -> &'static str {
        match self {
            Self::Morning => "morning",
            Self::Midday => "midday",
            Self::Afternoon => "afternoon",
            Self::EndOfDay => "end_of_day",
            Self::WeeklyReview => "weekly_review",
        }
    }
}

/// A notification: a title and a few lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Reminder {
    pub kind: ReminderKind,
    pub title: String,
    pub body: String,
}

/// A week, Monday to Sunday, summed up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct WeeklyReview {
    pub week_start: String,
    pub week_end: String,
    /// Finished during the week, newest first.
    pub done: Vec<TaskItem>,
    /// Made during the week.
    pub created: u32,
    /// Due during the week and still open.
    pub slipped: Vec<TaskItem>,
    /// Open and due before the week.
    pub overdue: Vec<TaskItem>,
    /// Open, In Progress lanes.
    pub in_progress: Vec<TaskItem>,
    /// Open and due next week.
    pub next_week: Vec<TaskItem>,
    /// Open with a TBD due date.
    pub tbd: u32,
    /// Days of the week that had a plan, and how its items ended.
    pub planned_days: u32,
    pub planned_items: u32,
    pub planned_done: u32,
    /// Minutes of time logged during the week.
    #[serde(default)]
    pub time_minutes: i64,
    /// The review as Markdown, for the app, an agent, or a file.
    pub markdown: String,
    /// One line for a notification.
    pub summary: String,
}

/// When reminders come and where they go. Times are `HH:MM`, local to `time_zone`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct ReminderSettings {
    pub enabled: bool,
    pub morning: String,
    pub midday: String,
    pub afternoon: String,
    pub end_of_day: String,
    /// 1 Monday … 7 Sunday.
    pub review_weekday: u32,
    pub review_time: String,
    /// The days reminders come, 1 Monday … 7 Sunday.
    pub workdays: Vec<u32>,
    /// IANA name, such as `America/New_York`; the server's scheduler counts in it.
    pub time_zone: String,
    /// Desktop notifications from the app.
    pub desktop: bool,
    /// Phone pushes from the server through ntfy.
    pub phone: bool,
    /// `https://ntfy.sh` or your own ntfy server.
    pub ntfy_server: String,
    pub ntfy_topic: String,
    /// An ntfy access token for a protected topic. Kept on the server; `reminder_settings` blanks it
    /// and sets `ntfy_token_set`.
    pub ntfy_token: String,
    pub ntfy_token_set: bool,
    /// The web app's address, for a push to open Today.
    pub app_url: String,
}

impl Default for ReminderSettings {
    fn default() -> Self {
        ReminderSettings {
            enabled: true,
            morning: "08:00".into(),
            midday: "12:00".into(),
            afternoon: "15:00".into(),
            end_of_day: "17:00".into(),
            review_weekday: 5,
            review_time: "16:00".into(),
            workdays: vec![1, 2, 3, 4, 5],
            time_zone: String::new(),
            desktop: true,
            phone: false,
            ntfy_server: "https://ntfy.sh".into(),
            ntfy_topic: String::new(),
            ntfy_token: String::new(),
            ntfy_token_set: false,
            app_url: String::new(),
        }
    }
}

impl ReminderSettings {
    /// The time for a kind of reminder, `HH:MM`; empty means off.
    pub fn time(&self, kind: ReminderKind) -> &str {
        match kind {
            ReminderKind::Morning => &self.morning,
            ReminderKind::Midday => &self.midday,
            ReminderKind::Afternoon => &self.afternoon,
            ReminderKind::EndOfDay => &self.end_of_day,
            ReminderKind::WeeklyReview => &self.review_time,
        }
    }

    /// Minutes after midnight for a reminder's time, or `None` when it's off.
    pub fn minutes(&self, kind: ReminderKind) -> Option<u32> {
        minutes(self.time(kind))
    }

    /// Which reminders are due at `now_minutes` on `weekday` (1 Monday): those whose time has come
    /// within the last `window` minutes. The caller remembers which it already sent.
    pub fn due_at(&self, weekday: u32, now_minutes: u32, window: u32) -> Vec<ReminderKind> {
        if !self.enabled {
            return vec![];
        }
        ReminderKind::ALL
            .into_iter()
            .filter(|kind| match kind {
                ReminderKind::WeeklyReview => weekday == self.review_weekday,
                _ => self.workdays.contains(&weekday),
            })
            .filter(|kind| self.minutes(*kind).is_some_and(|at| now_minutes >= at && now_minutes < at + window))
            .collect()
    }

    fn check(&self) -> Result<(), CoreError> {
        for kind in ReminderKind::ALL {
            let time = self.time(kind);
            if !time.is_empty() && minutes(time).is_none() {
                return Err(CoreError::invalid(format!("'{time}' is not a time like 08:00.")));
            }
        }
        if !(1..=7).contains(&self.review_weekday) || self.workdays.iter().any(|d| !(1..=7).contains(d)) {
            return Err(CoreError::invalid("Days go from 1 (Monday) to 7 (Sunday)."));
        }
        if self.phone && self.ntfy_topic.trim().is_empty() {
            return Err(CoreError::invalid("Phone reminders need an ntfy topic."));
        }
        let server = self.ntfy_server.trim();
        if self.phone && !(server.starts_with("https://") || server.starts_with("http://")) {
            return Err(CoreError::invalid("The ntfy server is an address like https://ntfy.sh."));
        }
        Ok(())
    }
}

/// `HH:MM` → minutes after midnight.
fn minutes(time: &str) -> Option<u32> {
    let (h, m) = time.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60 && time.trim().len() == 5).then_some(h * 60 + m)
}

/// 1 Monday … 7 Sunday for a `YYYY-MM-DD` day.
pub fn weekday(day_text: &str) -> Option<u32> {
    // 1970-01-01 was a Thursday.
    days_from_civil(day_text).map(|days| ((days + 3).rem_euclid(7) + 1) as u32)
}

/// The day `offset` days from `day_text`.
pub fn add_days(day_text: &str, offset: i64) -> Option<String> {
    days_from_civil(day_text).map(|days| day((days + offset) * 86_400_000, 0))
}

fn is_open(task: &TaskItem) -> bool {
    task.status != TaskStatus::Done && task.archived_at.is_none()
}

/// A real due date (not TBD) as days since 1970.
fn due_days(task: &TaskItem) -> Option<i64> {
    task.due_date.as_deref().and_then(days_from_civil)
}

/// The day's view from every plan and work item. `tasks` may hold archived ones; they're left out.
pub fn compose(day_text: &str, entries: &[TodayEntry], tasks: &[TaskItem]) -> TodayPlan {
    let by_id: HashMap<&str, &TaskItem> =
        tasks.iter().filter(|t| t.archived_at.is_none()).map(|t| (t.id.as_str(), t)).collect();
    let mut planned_entries: Vec<&TodayEntry> = entries.iter().filter(|e| e.day == day_text).collect();
    planned_entries.sort_by_key(|e| e.sort_order);
    let planned: Vec<TaskItem> =
        planned_entries.iter().filter_map(|e| by_id.get(e.task_id.as_str()).map(|t| (*t).clone())).collect();
    let planned_ids: HashSet<&str> = planned.iter().map(|t| t.id.as_str()).collect();
    let today = days_from_civil(day_text);

    let mut due = vec![];
    let mut overdue = vec![];
    for task in tasks.iter().filter(|t| is_open(t) && !planned_ids.contains(t.id.as_str())) {
        match (due_days(task), today) {
            (Some(d), Some(t)) if d == t => due.push(task.clone()),
            (Some(d), Some(t)) if d < t => overdue.push(task.clone()),
            _ => {}
        }
    }
    let rank = |t: &TaskItem| (due_days(t), std::cmp::Reverse(priority_rank(t.priority)), t.created_at);
    due.sort_by_key(rank);
    overdue.sort_by_key(rank);

    // The last earlier day with a plan.
    let carried_from =
        entries.iter().filter(|e| e.day.as_str() < day_text).map(|e| e.day.clone()).max().unwrap_or_default();
    let mut earlier: Vec<&TodayEntry> = entries.iter().filter(|e| e.day == carried_from).collect();
    earlier.sort_by_key(|e| e.sort_order);
    let shown: HashSet<&str> = due.iter().chain(&overdue).map(|t| t.id.as_str()).collect();
    let carried: Vec<TaskItem> = earlier
        .iter()
        .filter_map(|e| by_id.get(e.task_id.as_str()))
        .filter(|t| is_open(t) && !planned_ids.contains(t.id.as_str()) && !shown.contains(t.id.as_str()))
        .map(|t| (*t).clone())
        .collect();
    let done = planned.iter().filter(|t| t.status == TaskStatus::Done).count() as u32;
    TodayPlan {
        day: day_text.to_string(),
        planned,
        due,
        overdue,
        carried_from: if carried.is_empty() { String::new() } else { carried_from },
        carried,
        done,
    }
}

fn priority_rank(priority: Priority) -> u8 {
    match priority {
        Priority::Urgent => 4,
        Priority::High => 3,
        Priority::Medium => 2,
        Priority::Low => 1,
        Priority::NoPriority => 0,
    }
}

/// `WEB-12 Title` for a work item, given each project's key.
fn named(task: &TaskItem, keys: &HashMap<String, String>) -> String {
    let key = keys.get(&task.project_id).map(String::as_str).unwrap_or("?");
    format!("{key}-{} {}", task.number, task.title)
}

/// A short list of work items for a notification: the first few, then "and 3 more".
fn listing(tasks: &[&TaskItem], keys: &HashMap<String, String>) -> String {
    const SHOWN: usize = 4;
    let mut lines: Vec<String> = tasks.iter().take(SHOWN).map(|t| format!("• {}", named(t, keys))).collect();
    if tasks.len() > SHOWN {
        lines.push(format!("…and {} more", tasks.len() - SHOWN));
    }
    lines.join("\n")
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The prompt for a time of day, or `None` when there's nothing to ask (no plan and nothing due,
/// past the morning). The weekly review comes from `weekly_review`.
pub fn reminder(kind: ReminderKind, plan: &TodayPlan, keys: &HashMap<String, String>) -> Option<Reminder> {
    let open: Vec<&TaskItem> = plan.planned.iter().filter(|t| t.status != TaskStatus::Done).collect();
    let total = plan.planned.len();
    let due_line = || {
        let mut parts = vec![];
        if !plan.due.is_empty() {
            parts.push(format!("{} due today", plan.due.len()));
        }
        if !plan.overdue.is_empty() {
            parts.push(format!("{} overdue", plan.overdue.len()));
        }
        if !plan.carried.is_empty() {
            parts.push(format!("{} still open from {}", plan.carried.len(), short_day(&plan.carried_from)));
        }
        parts.join(" · ")
    };
    let (title, body) = match kind {
        ReminderKind::Morning => {
            let extra = due_line();
            if total == 0 {
                let mut body = "Nothing planned yet. Pick what you'll work on today.".to_string();
                let suggestions: Vec<&TaskItem> = plan.overdue.iter().chain(&plan.due).chain(&plan.carried).collect();
                if !extra.is_empty() {
                    body = format!("Nothing planned yet: {extra}.\n{}", listing(&suggestions, keys));
                }
                ("Plan your day".to_string(), body)
            } else {
                let mut body =
                    format!("{} planned:\n{}", count(total, "work item", "work items"), listing(&open, keys));
                if !extra.is_empty() {
                    body.push_str(&format!("\nAlso: {extra}."));
                }
                ("Your day".to_string(), body)
            }
        }
        _ if total == 0 && plan.due.is_empty() && plan.overdue.is_empty() => return None,
        ReminderKind::Midday => {
            if total == 0 {
                (
                    "How's it going?".to_string(),
                    format!("Nothing planned for today, and {}. Add something to today?", due_line()),
                )
            } else if open.is_empty() {
                ("How's it going?".to_string(), format!("All {total} done. Add more to today?"))
            } else {
                (
                    "How's it going?".to_string(),
                    format!(
                        "{} of {total} done. Still open:\n{}\nAny updates, or change today's list?",
                        plan.done,
                        listing(&open, keys)
                    ),
                )
            }
        }
        ReminderKind::Afternoon => {
            if open.is_empty() && total > 0 {
                ("Two hours left".to_string(), format!("All {total} planned items are done. Nice work."))
            } else if total == 0 {
                ("Two hours left".to_string(), format!("{}.", capitalized(&due_line())))
            } else {
                (
                    "Two hours left".to_string(),
                    format!(
                        "Still to finish today:\n{}\nTick them off, or move them to tomorrow.",
                        listing(&open, keys)
                    ),
                )
            }
        }
        ReminderKind::EndOfDay => {
            if total == 0 {
                ("Wrap up the day".to_string(), format!("{}. Plan tomorrow?", capitalized(&due_line())))
            } else if open.is_empty() {
                ("Wrap up the day".to_string(), format!("Done {total} of {total}. Everything you planned."))
            } else {
                (
                    "Wrap up the day".to_string(),
                    format!(
                        "Done {} of {total}. {} still open:\n{}\nMove them to tomorrow?",
                        plan.done,
                        open.len(),
                        listing(&open, keys)
                    ),
                )
            }
        }
        ReminderKind::WeeklyReview => return None,
    };
    Some(Reminder { kind, title, body })
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

/// `Dec 4` for `2026-12-04`; `yesterday` style words are the apps' job.
fn short_day(day_text: &str) -> String {
    let month = day_text.get(5..7).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m));
    let date = day_text.get(8..10).and_then(|d| d.parse::<u32>().ok());
    match (month, date, weekday(day_text)) {
        (Some(m), Some(d), Some(w)) => format!("{} {} {d}", &WEEKDAYS[w as usize - 1][..3], MONTHS[m - 1]),
        _ => day_text.to_string(),
    }
}

/// Sums up the week (Monday to Sunday) that holds `today`. `utc_offset_minutes` places finish and
/// creation times in the reader's days.
///
/// `time` is the time logged, and `names` gives project and module names by id for its section.
#[allow(clippy::too_many_arguments)]
pub fn weekly_review(
    today: &str,
    utc_offset_minutes: i32,
    entries: &[TodayEntry],
    tasks: &[TaskItem],
    keys: &HashMap<String, String>,
    lane_names: &HashMap<String, String>,
    time: &[TimeEntry],
    names: &HashMap<String, String>,
) -> WeeklyReview {
    let Some(now) = days_from_civil(today) else { return WeeklyReview::default() };
    let start = now - i64::from(weekday(today).unwrap_or(1)) + 1;
    let end = start + 6;
    let day_of = |millis: i64| days_from_civil(&day(millis, utc_offset_minutes));
    let in_week = |d: Option<i64>| d.is_some_and(|d| d >= start && d <= end);
    let live: Vec<&TaskItem> = tasks.iter().filter(|t| t.archived_at.is_none()).collect();

    let mut done: Vec<TaskItem> = live
        .iter()
        .filter(|t| t.status == TaskStatus::Done && in_week(t.completed_at.and_then(day_of)))
        .map(|t| (*t).clone())
        .collect();
    done.sort_by_key(|t| std::cmp::Reverse(t.completed_at));
    let created = live.iter().filter(|t| in_week(day_of(t.created_at))).count() as u32;
    let open: Vec<&TaskItem> = live.iter().copied().filter(|t| t.status != TaskStatus::Done).collect();
    let pick = |keep: &dyn Fn(&TaskItem) -> bool| -> Vec<TaskItem> {
        let mut list: Vec<TaskItem> = open.iter().filter(|t| keep(t)).map(|t| (*t).clone()).collect();
        list.sort_by_key(|t| (due_days(t), std::cmp::Reverse(priority_rank(t.priority))));
        list
    };
    let slipped = pick(&|t| due_days(t).is_some_and(|d| d >= start && d <= now.min(end)));
    let overdue = pick(&|t| due_days(t).is_some_and(|d| d < start));
    let next_week = pick(&|t| due_days(t).is_some_and(|d| d > end && d <= end + 7));
    let in_progress = pick(&|t| t.status == TaskStatus::Doing);
    let tbd = open.iter().filter(|t| t.due_date.as_deref() == Some(crate::model::TBD)).count() as u32;

    let status_of: HashMap<&str, TaskStatus> = tasks.iter().map(|t| (t.id.as_str(), t.status)).collect();
    let week_entries: Vec<&TodayEntry> = entries.iter().filter(|e| in_week(days_from_civil(&e.day))).collect();
    let planned_days = week_entries.iter().map(|e| e.day.as_str()).collect::<HashSet<_>>().len() as u32;
    let planned_ids: HashSet<&str> = week_entries.iter().map(|e| e.task_id.as_str()).collect();
    let planned_items = planned_ids.len() as u32;
    let planned_done = planned_ids.iter().filter(|id| status_of.get(**id) == Some(&TaskStatus::Done)).count() as u32;

    let week_start = day(start * 86_400_000, 0);
    let week_end = day(end * 86_400_000, 0);
    let now_millis = db::now_millis();
    let known: HashSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let week_time: Vec<&TimeEntry> =
        time.iter().filter(|e| known.contains(e.task_id.as_str()) && in_week(day_of(e.started_at))).collect();
    let time_minutes: i64 = week_time.iter().map(|e| e.minutes(now_millis)).sum();
    let time_section = time_markdown(&week_time, tasks, names, now_millis);
    let mut review = WeeklyReview {
        week_start,
        week_end,
        done,
        created,
        slipped,
        overdue,
        in_progress,
        next_week,
        tbd,
        planned_days,
        planned_items,
        planned_done,
        time_minutes,
        markdown: String::new(),
        summary: String::new(),
    };
    review.summary = summary_line(&review);
    review.markdown = review_markdown(&review, keys, lane_names);
    review.markdown.push_str(&time_section);
    review
}

/// A project's name, minutes, and minutes per module.
type ProjectTime = (String, i64, Vec<(String, i64)>);

/// `## Time spent` with a line per project, split by module.
fn time_markdown(entries: &[&TimeEntry], tasks: &[TaskItem], names: &HashMap<String, String>, now: i64) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let by_id: HashMap<&str, &TaskItem> = tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    // Project → (total, module name → minutes), in the order first seen.
    let mut projects: Vec<ProjectTime> = vec![];
    let mut total = 0;
    for entry in entries {
        let Some(task) = by_id.get(entry.task_id.as_str()) else { continue };
        let minutes = entry.minutes(now);
        total += minutes;
        let project = names.get(&task.project_id).cloned().unwrap_or_else(|| "Other".into());
        let module =
            task.module_id.as_ref().and_then(|id| names.get(id)).cloned().unwrap_or_else(|| "No module".into());
        let at = match projects.iter().position(|(name, _, _)| *name == project) {
            Some(at) => at,
            None => {
                projects.push((project, 0, vec![]));
                projects.len() - 1
            }
        };
        let row = &mut projects[at];
        row.1 += minutes;
        match row.2.iter_mut().find(|(name, _)| *name == module) {
            Some(part) => part.1 += minutes,
            None => row.2.push((module, minutes)),
        }
    }
    let mut out = format!("\n## Time spent ({})\n\n", format_minutes(total));
    projects.sort_by_key(|(_, minutes, _)| std::cmp::Reverse(*minutes));
    for (project, minutes, mut modules) in projects {
        modules.sort_by_key(|(_, minutes)| std::cmp::Reverse(*minutes));
        let parts: Vec<String> = modules.iter().map(|(name, m)| format!("{name} {}", format_minutes(*m))).collect();
        out.push_str(&format!("- {project} · {} ({})\n", format_minutes(minutes), parts.join(", ")));
    }
    out
}

fn summary_line(r: &WeeklyReview) -> String {
    let mut parts = vec![format!("{} done", r.done.len())];
    if r.time_minutes > 0 {
        parts.push(format!("{} logged", format_minutes(r.time_minutes)));
    }
    if !r.slipped.is_empty() {
        parts.push(format!("{} slipped", r.slipped.len()));
    }
    if !r.overdue.is_empty() {
        parts.push(format!("{} overdue", r.overdue.len()));
    }
    if !r.next_week.is_empty() {
        parts.push(format!("{} due next week", r.next_week.len()));
    }
    if r.tbd > 0 {
        parts.push(format!("{} TBD", r.tbd));
    }
    parts.join(" · ")
}

fn review_markdown(r: &WeeklyReview, keys: &HashMap<String, String>, lanes: &HashMap<String, String>) -> String {
    let mut out = format!("# Week of {} – {}\n\n{}\n", short_day(&r.week_start), short_day(&r.week_end), r.summary);
    if r.planned_days > 0 {
        out.push_str(&format!(
            "\nPlanned {} on {}: {} of {} done.\n",
            count(r.planned_items as usize, "work item", "work items"),
            count(r.planned_days as usize, "day", "days"),
            r.planned_done,
            r.planned_items
        ));
    }
    if r.created > 0 {
        out.push_str(&format!("\n{} added this week.\n", count(r.created as usize, "work item", "work items")));
    }
    let section = |out: &mut String, title: &str, tasks: &[TaskItem], show: &dyn Fn(&TaskItem) -> String| {
        if tasks.is_empty() {
            return;
        }
        out.push_str(&format!("\n## {title} ({})\n\n", tasks.len()));
        for task in tasks {
            out.push_str(&format!("- {}{}\n", named(task, keys), show(task)));
        }
    };
    let due = |t: &TaskItem| t.due_date.as_ref().map(|d| format!(" · due {d}")).unwrap_or_default();
    let lane = |t: &TaskItem| lanes.get(&t.lane_id).map(|l| format!(" · {l}")).unwrap_or_default();
    section(&mut out, "Done", &r.done, &|_| String::new());
    section(&mut out, "Slipped", &r.slipped, &due);
    section(&mut out, "Overdue", &r.overdue, &due);
    section(&mut out, "In progress", &r.in_progress, &lane);
    section(&mut out, "Due next week", &r.next_week, &due);
    if r.tbd > 0 {
        out.push_str(&format!("\n{} still have a TBD due date.\n", count(r.tbd as usize, "work item", "work items")));
    }
    out
}

// ---------- Storage ----------

pub(crate) fn create_tables(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE today_plan (
            day         TEXT NOT NULL,
            task_id     TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
            sort_order  INTEGER NOT NULL DEFAULT 0,
            added_at    INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (day, task_id)
        );
        CREATE INDEX today_plan_task ON today_plan(task_id);
        CREATE TABLE app_setting (
            key    TEXT PRIMARY KEY,
            value  TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn entries_since(conn: &Connection, since: &str) -> Result<Vec<TodayEntry>, CoreError> {
    let mut statement = conn
        .prepare_cached("SELECT day, task_id, sort_order FROM today_plan WHERE day >= ?1 ORDER BY day, sort_order")?;
    let rows = statement
        .query_map([since], |row| Ok(TodayEntry { day: row.get(0)?, task_id: row.get(1)?, sort_order: row.get(2)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn check_day(day_text: &str) -> Result<(), CoreError> {
    if days_from_civil(day_text).is_none() {
        return Err(CoreError::invalid(format!("'{day_text}' is not a day in YYYY-MM-DD form.")));
    }
    Ok(())
}

pub(crate) fn setting(conn: &Connection, key: &str) -> Result<Option<String>, CoreError> {
    Ok(conn.query_row("SELECT value FROM app_setting WHERE key = ?1", [key], |row| row.get(0)).optional()?)
}

pub(crate) fn set_setting(conn: &Connection, key: &str, value: &str) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO app_setting (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

const SETTINGS_KEY: &str = "reminders";

/// How far back plans are kept in reads: carried-over items and the weekly review look back a week.
const LOOK_BACK_DAYS: i64 = 21;

impl ProjectStore {
    fn live_tasks(&self) -> Result<Vec<TaskItem>, CoreError> {
        let connection = self.connection();
        let archived_projects: HashSet<String> =
            db::projects(&connection, true)?.into_iter().filter(|p| p.archived).map(|p| p.id).collect();
        Ok(db::all_tasks(&connection)?
            .into_iter()
            .filter(|t| t.archived_at.is_none() && !archived_projects.contains(&t.project_id))
            .collect())
    }

    fn project_keys(&self) -> Result<HashMap<String, String>, CoreError> {
        Ok(db::projects(&self.connection(), true)?.into_iter().map(|p| (p.id, p.key)).collect())
    }

    fn lane_names(&self) -> Result<HashMap<String, String>, CoreError> {
        let connection = self.connection();
        let mut names = HashMap::new();
        for project in db::projects(&connection, true)? {
            for lane in db::lanes(&connection, &project.id)? {
                names.insert(lane.id, lane.name);
            }
        }
        Ok(names)
    }
}

#[uniffi::export]
impl ProjectStore {
    /// Plans from `since` (`YYYY-MM-DD`) on, for a copy of the data (the server's state).
    pub fn today_entries(&self, since: String) -> Result<Vec<TodayEntry>, CoreError> {
        check_day(&since)?;
        entries_since(&self.connection(), &since)
    }

    /// The day's view: planned, due, overdue, carried over.
    pub fn today_plan(&self, day: String) -> Result<TodayPlan, CoreError> {
        check_day(&day)?;
        let since = add_days(&day, -LOOK_BACK_DAYS).unwrap_or_default();
        let entries = entries_since(&self.connection(), &since)?;
        Ok(compose(&day, &entries, &self.live_tasks()?))
    }

    /// Adds a work item to a day's plan, at the end; already there, nothing changes.
    pub fn plan_task(&self, day: String, task_id: String) -> Result<Vec<TodayEntry>, CoreError> {
        check_day(&day)?;
        let connection = self.connection();
        let task = db::task(&connection, &task_id)?;
        if task.archived_at.is_some() {
            return Err(CoreError::invalid("An archived work item can't be planned. Restore it first."));
        }
        let next: i64 = connection.query_row(
            "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM today_plan WHERE day = ?1",
            [&day],
            |row| row.get(0),
        )?;
        connection.execute(
            "INSERT OR IGNORE INTO today_plan (day, task_id, sort_order, added_at) VALUES (?1, ?2, ?3, ?4)",
            params![day, task_id, next, db::now_millis()],
        )?;
        entries_since(&connection, &day).map(|e| e.into_iter().filter(|e| e.day == day).collect())
    }

    /// Takes a work item off a day's plan. The work item itself doesn't change.
    pub fn unplan_task(&self, day: String, task_id: String) -> Result<Vec<TodayEntry>, CoreError> {
        check_day(&day)?;
        let connection = self.connection();
        connection.execute("DELETE FROM today_plan WHERE day = ?1 AND task_id = ?2", params![day, task_id])?;
        entries_since(&connection, &day).map(|e| e.into_iter().filter(|e| e.day == day).collect())
    }

    /// Puts a day's plan in this order; ids not on the plan are added, ones left out are removed.
    pub fn set_day_plan(&self, day: String, task_ids: Vec<String>) -> Result<Vec<TodayEntry>, CoreError> {
        check_day(&day)?;
        let mut connection = self.connection();
        for id in &task_ids {
            db::task(&connection, id)?;
        }
        let transaction = connection.transaction()?;
        transaction.execute("DELETE FROM today_plan WHERE day = ?1", [&day])?;
        let now = db::now_millis();
        let mut seen = HashSet::new();
        for (order, id) in task_ids.iter().filter(|id| seen.insert(id.as_str())).enumerate() {
            transaction.execute(
                "INSERT INTO today_plan (day, task_id, sort_order, added_at) VALUES (?1, ?2, ?3, ?4)",
                params![day, id, order as i64 + 1, now],
            )?;
        }
        transaction.commit()?;
        entries_since(&connection, &day).map(|e| e.into_iter().filter(|e| e.day == day).collect())
    }

    /// Moves a day's open planned items to another day (say, tomorrow), keeping their order.
    pub fn move_open_plan(&self, from: String, to: String) -> Result<u32, CoreError> {
        check_day(&from)?;
        check_day(&to)?;
        let plan = self.today_plan(from.clone())?;
        let open: Vec<String> =
            plan.planned.iter().filter(|t| t.status != TaskStatus::Done).map(|t| t.id.clone()).collect();
        for id in &open {
            self.plan_task(to.clone(), id.clone())?;
            self.unplan_task(from.clone(), id.clone())?;
        }
        Ok(open.len() as u32)
    }

    /// The prompt for a time of day, or `None` when there's nothing to ask.
    pub fn reminder(
        &self,
        kind: ReminderKind,
        day: String,
        utc_offset_minutes: i32,
    ) -> Result<Option<Reminder>, CoreError> {
        if kind == ReminderKind::WeeklyReview {
            let review = self.weekly_review(day, utc_offset_minutes)?;
            return Ok(Some(Reminder { kind, title: "Your week".into(), body: review.summary }));
        }
        let plan = self.today_plan(day)?;
        Ok(reminder(kind, &plan, &self.project_keys()?))
    }

    /// The week (Monday to Sunday) holding `day`, summed up.
    pub fn weekly_review(&self, day: String, utc_offset_minutes: i32) -> Result<WeeklyReview, CoreError> {
        check_day(&day)?;
        let since = add_days(&day, -LOOK_BACK_DAYS).unwrap_or_default();
        let entries = entries_since(&self.connection(), &since)?;
        let connection = self.connection();
        let mut names: HashMap<String, String> =
            db::projects(&connection, true)?.into_iter().map(|p| (p.id, p.name)).collect();
        names.extend(db::modules(&connection, None)?.into_iter().map(|m| (m.id, m.name)));
        let time = crate::time::all(&connection)?;
        drop(connection);
        Ok(weekly_review(
            &day,
            utc_offset_minutes,
            &entries,
            &self.live_tasks()?,
            &self.project_keys()?,
            &self.lane_names()?,
            &time,
            &names,
        ))
    }

    /// Reminder times and where they go. The ntfy token isn't given back, only whether it's set.
    pub fn reminder_settings(&self) -> Result<ReminderSettings, CoreError> {
        let mut settings = self.reminder_settings_with_secret()?;
        settings.ntfy_token_set = !settings.ntfy_token.is_empty();
        settings.ntfy_token = String::new();
        Ok(settings)
    }

    /// Saves reminder settings. A blank token keeps the saved one unless `ntfy_token_set` is false,
    /// which clears it.
    pub fn save_reminder_settings(&self, settings: ReminderSettings) -> Result<ReminderSettings, CoreError> {
        settings.check()?;
        let saved = self.reminder_settings_with_secret()?;
        let token = match (settings.ntfy_token.trim(), settings.ntfy_token_set) {
            ("", true) => saved.ntfy_token,
            ("", false) => String::new(),
            (token, _) => token.to_string(),
        };
        let mut workdays = settings.workdays.clone();
        workdays.sort_unstable();
        workdays.dedup();
        let stored = ReminderSettings {
            ntfy_token: token,
            ntfy_token_set: false,
            ntfy_server: settings.ntfy_server.trim().trim_end_matches('/').to_string(),
            ntfy_topic: settings.ntfy_topic.trim().to_string(),
            app_url: settings.app_url.trim().trim_end_matches('/').to_string(),
            workdays,
            ..settings
        };
        let json = serde_json::to_string(&stored).map_err(|e| CoreError::Storage { message: e.to_string() })?;
        set_setting(&self.connection(), SETTINGS_KEY, &json)?;
        self.reminder_settings()
    }
}

impl ProjectStore {
    /// The settings with the ntfy token, for the server's scheduler.
    pub fn reminder_settings_with_secret(&self) -> Result<ReminderSettings, CoreError> {
        Ok(setting(&self.connection(), SETTINGS_KEY)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default())
    }

    /// A value the server keeps for itself (which reminders it sent today).
    pub fn app_setting(&self, key: &str) -> Result<Option<String>, CoreError> {
        setting(&self.connection(), key)
    }

    pub fn set_app_setting(&self, key: &str, value: &str) -> Result<(), CoreError> {
        set_setting(&self.connection(), key, value)
    }

    /// Project keys by id, for naming work items `WEB-12`.
    pub fn keys_by_project(&self) -> Result<HashMap<String, String>, CoreError> {
        self.project_keys()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn store() -> Arc<ProjectStore> {
        let path = std::env::temp_dir().join(format!("openboard-today-{}.sqlite", db::new_id()));
        ProjectStore::open(path.to_string_lossy().into_owned()).unwrap()
    }

    fn draft(name: &str) -> crate::model::NewProject {
        crate::model::NewProject {
            name: name.into(),
            key: String::new(),
            icon: String::new(),
            color: String::new(),
            theme_colors: vec![],
            theme_mode: crate::model::ThemeMode::Auto,
            theme_intensity: 50,
            theme_grain: 0,
        }
    }

    fn lane(store: &ProjectStore, project: &str, status: TaskStatus) -> String {
        store.lanes(project.into()).unwrap().into_iter().find(|l| l.status == status).unwrap().id
    }

    #[test]
    fn days_and_weekdays() {
        assert_eq!(weekday("2026-12-07"), Some(1)); // a Monday
        assert_eq!(weekday("2026-12-06"), Some(7));
        assert_eq!(add_days("2026-12-31", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(add_days("2026-03-01", -1).as_deref(), Some("2026-02-28"));
        assert_eq!(minutes("08:30"), Some(510));
        assert_eq!(minutes("8:30"), None);
        assert_eq!(minutes("24:00"), None);
        assert_eq!(short_day("2026-12-04"), "Fri Dec 4");
    }

    #[test]
    fn plans_and_the_days_view() {
        let store = store();
        let project = store.create_project("Site".into()).unwrap();
        let todo = lane(&store, &project.id, TaskStatus::Todo);
        let make = |title: &str, due: Option<&str>| {
            let task = store.create_task(todo.clone(), title.into(), false).unwrap();
            store.update_task(TaskItem { due_date: due.map(str::to_string), ..task }).unwrap()
        };
        let a = make("Write copy", None);
        let b = make("Fix header", Some("2026-12-07"));
        let c = make("Old bug", Some("2026-12-01"));
        let d = make("Someday", Some("TBD"));

        store.plan_task("2026-12-04".into(), a.id.clone()).unwrap();
        store.plan_task("2026-12-04".into(), d.id.clone()).unwrap();
        let entries = store.plan_task("2026-12-07".into(), d.id.clone()).unwrap();
        assert_eq!(entries.len(), 1);
        store.plan_task("2026-12-07".into(), d.id.clone()).unwrap(); // twice is once

        let plan = store.today_plan("2026-12-07".into()).unwrap();
        assert_eq!(plan.planned.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Someday"]);
        assert_eq!(plan.due.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Fix header"]);
        assert_eq!(plan.overdue.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Old bug"]);
        assert_eq!(
            plan.carried.iter().map(|t| &t.title).collect::<Vec<_>>(),
            ["Write copy"],
            "Someday is planned again"
        );
        assert_eq!(plan.carried_from, "2026-12-04");

        // Done items stay on the plan, ticked; done items aren't carried.
        store.set_task_status(d.id.clone(), TaskStatus::Done).unwrap();
        store.set_task_status(a.id.clone(), TaskStatus::Done).unwrap();
        let plan = store.today_plan("2026-12-07".into()).unwrap();
        assert_eq!((plan.planned.len(), plan.done), (1, 1));
        assert!(plan.carried.is_empty() && plan.carried_from.is_empty());

        // Order, removal, moving what's open to tomorrow.
        store.set_day_plan("2026-12-07".into(), vec![c.id.clone(), b.id.clone(), d.id.clone()]).unwrap();
        let plan = store.today_plan("2026-12-07".into()).unwrap();
        assert_eq!(plan.planned.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Old bug", "Fix header", "Someday"]);
        assert!(plan.due.is_empty() && plan.overdue.is_empty());
        assert_eq!(store.move_open_plan("2026-12-07".into(), "2026-12-08".into()).unwrap(), 2);
        assert_eq!(store.today_plan("2026-12-07".into()).unwrap().planned.len(), 1, "the done one stays");
        assert_eq!(store.today_plan("2026-12-08".into()).unwrap().planned.len(), 2);
        store.unplan_task("2026-12-08".into(), b.id.clone()).unwrap();
        assert_eq!(store.today_entries("2026-12-08".into()).unwrap().len(), 1);

        // Archived items drop out; deleted ones leave the plan.
        store.archive_task(c.id.clone()).unwrap();
        assert!(store.today_plan("2026-12-08".into()).unwrap().planned.is_empty());
        assert!(store.plan_task("2026-12-09".into(), c.id.clone()).is_err());
        store.delete_task(c.id.clone()).unwrap();
        assert!(store.today_entries("2026-12-01".into()).unwrap().iter().all(|e| e.task_id != c.id));
        assert!(store.plan_task("12/07".into(), b.id).is_err());
    }

    #[test]
    fn reminders_say_whats_left() {
        let store = store();
        let project =
            store.create_project_from(crate::model::NewProject { key: "SITE".into(), ..draft("Site") }).unwrap();
        let todo = lane(&store, &project.id, TaskStatus::Todo);
        let day = "2026-12-07".to_string();
        let morning = store.reminder(ReminderKind::Morning, day.clone(), 0).unwrap().unwrap();
        assert_eq!(morning.title, "Plan your day");
        assert!(store.reminder(ReminderKind::Afternoon, day.clone(), 0).unwrap().is_none(), "nothing to ask");

        let a = store.create_task(todo.clone(), "Write copy".into(), false).unwrap();
        let b = store.create_task(todo.clone(), "Fix header".into(), false).unwrap();
        let due = store.create_task(todo, "Ship it".into(), false).unwrap();
        store.update_task(TaskItem { due_date: Some(day.clone()), ..due }).unwrap();
        store.set_day_plan(day.clone(), vec![a.id.clone(), b.id.clone()]).unwrap();
        let morning = store.reminder(ReminderKind::Morning, day.clone(), 0).unwrap().unwrap();
        assert_eq!(morning.title, "Your day");
        assert!(morning.body.contains("2 work items planned") && morning.body.contains("SITE-1 Write copy"));
        assert!(morning.body.contains("1 due today"), "{}", morning.body);

        store.set_task_status(a.id, TaskStatus::Done).unwrap();
        let midday = store.reminder(ReminderKind::Midday, day.clone(), 0).unwrap().unwrap();
        assert!(midday.body.starts_with("1 of 2 done") && midday.body.contains("SITE-2 Fix header"), "{}", midday.body);
        let afternoon = store.reminder(ReminderKind::Afternoon, day.clone(), 0).unwrap().unwrap();
        assert_eq!(afternoon.title, "Two hours left");
        assert!(afternoon.body.contains("Fix header") && !afternoon.body.contains("Write copy"));
        let end = store.reminder(ReminderKind::EndOfDay, day.clone(), 0).unwrap().unwrap();
        assert!(end.body.starts_with("Done 1 of 2. 1 still open"), "{}", end.body);
        store.set_task_status(b.id, TaskStatus::Done).unwrap();
        let end = store.reminder(ReminderKind::EndOfDay, day, 0).unwrap().unwrap();
        assert!(end.body.contains("Everything you planned"));
    }

    #[test]
    fn the_weekly_review() {
        let store = store();
        let project =
            store.create_project_from(crate::model::NewProject { key: "SITE".into(), ..draft("Site") }).unwrap();
        let todo = lane(&store, &project.id, TaskStatus::Todo);
        let doing = lane(&store, &project.id, TaskStatus::Doing);
        let today = day(db::now_millis(), 0);
        let monday = add_days(&today, 1 - i64::from(weekday(&today).unwrap())).unwrap();
        let make = |title: &str, due: Option<String>| {
            let task = store.create_task(todo.clone(), title.into(), false).unwrap();
            store.update_task(TaskItem { due_date: due, ..task }).unwrap()
        };
        let done = make("Shipped", None);
        store.set_task_status(done.id.clone(), TaskStatus::Done).unwrap();
        make("Late", Some(add_days(&monday, -3).unwrap()));
        make("Slipping", Some(monday.clone()));
        make("Next", Some(add_days(&monday, 8).unwrap()));
        make("Decide", Some("TBD".into()));
        let working = make("Working", None);
        store.move_task(working.id.clone(), doing, 0).unwrap();
        store.plan_task(monday.clone(), done.id.clone()).unwrap();
        store.plan_task(monday.clone(), working.id.clone()).unwrap();

        let review = store.weekly_review(today.clone(), 0).unwrap();
        assert_eq!(review.week_start, monday);
        assert_eq!(review.done.len(), 1);
        assert_eq!(review.created, 6);
        assert_eq!(review.slipped.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Slipping"]);
        assert_eq!(review.overdue.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Late"]);
        assert_eq!(review.next_week.iter().map(|t| &t.title).collect::<Vec<_>>(), ["Next"]);
        assert_eq!(review.in_progress.len(), 1);
        assert_eq!((review.tbd, review.planned_days, review.planned_items, review.planned_done), (1, 1, 2, 1));
        assert_eq!(review.summary, "1 done · 1 slipped · 1 overdue · 1 due next week · 1 TBD");
        assert!(review.markdown.starts_with("# Week of Mon "), "{}", review.markdown);
        assert!(review.markdown.contains("## Done (1)\n\n- SITE-1 Shipped"));
        assert!(review.markdown.contains("Planned 2 work items on 1 day: 1 of 2 done."));
        assert!(review.markdown.contains("- SITE-6 Working · In Progress"));
        let reminder = store.reminder(ReminderKind::WeeklyReview, today.clone(), 0).unwrap().unwrap();
        assert_eq!(reminder.body, review.summary);
        assert!(!review.markdown.contains("Time spent"));

        // Time logged this week shows by project and module.
        let design = store.create_module(project.id.clone(), "Design".into(), "".into()).unwrap();
        let working =
            store.update_task(TaskItem { module_id: Some(design.id), ..store.task(working.id).unwrap() }).unwrap();
        let start = days_from_civil(&monday).unwrap() * 86_400_000 + 9 * 3_600_000;
        let entry = |task: &str, hours: i64| crate::time::TimeEntry {
            id: String::new(),
            task_id: task.into(),
            started_at: start,
            ended_at: Some(start + hours * 3_600_000),
            note: String::new(),
        };
        store.save_time_entry(entry(&working.id, 2)).unwrap();
        store.save_time_entry(entry(&done.id, 1)).unwrap();
        let review = store.weekly_review(today, 0).unwrap();
        assert_eq!(review.time_minutes, 180);
        assert!(review.summary.starts_with("1 done · 3h logged · "), "{}", review.summary);
        assert!(
            review.markdown.contains("## Time spent (3h)\n\n- Site · 3h (Design 2h, No module 1h)"),
            "{}",
            review.markdown
        );
    }

    #[test]
    fn reminder_settings_keep_the_token_to_themselves() {
        let store = store();
        let defaults = store.reminder_settings().unwrap();
        assert_eq!(
            (defaults.morning.as_str(), defaults.afternoon.as_str(), defaults.review_weekday),
            ("08:00", "15:00", 5)
        );
        assert_eq!(defaults.due_at(1, 8 * 60 + 2, 30), [ReminderKind::Morning]);
        assert!(defaults.due_at(6, 8 * 60 + 2, 30).is_empty(), "not on Saturday");
        assert_eq!(defaults.due_at(5, 16 * 60, 30), [ReminderKind::WeeklyReview]);
        assert!(defaults.due_at(1, 8 * 60 + 31, 30).is_empty(), "too late to send");

        let mut settings = ReminderSettings {
            phone: true,
            ntfy_topic: " openboard-abc ".into(),
            ntfy_token: "tk_secret".into(),
            ntfy_server: "https://ntfy.example.com/".into(),
            time_zone: "America/New_York".into(),
            workdays: vec![5, 1, 1],
            ..defaults
        };
        let saved = store.save_reminder_settings(settings.clone()).unwrap();
        assert_eq!((saved.ntfy_token.as_str(), saved.ntfy_token_set), ("", true));
        assert_eq!(
            (saved.ntfy_topic.as_str(), saved.ntfy_server.as_str()),
            ("openboard-abc", "https://ntfy.example.com")
        );
        assert_eq!(saved.workdays, [1, 5]);
        assert_eq!(store.reminder_settings_with_secret().unwrap().ntfy_token, "tk_secret");
        // Saving what the app was given keeps the token; unsetting clears it.
        store.save_reminder_settings(saved.clone()).unwrap();
        assert_eq!(store.reminder_settings_with_secret().unwrap().ntfy_token, "tk_secret");
        store.save_reminder_settings(ReminderSettings { ntfy_token_set: false, ..saved }).unwrap();
        assert_eq!(store.reminder_settings_with_secret().unwrap().ntfy_token, "");

        settings.morning = "8am".into();
        assert!(store.save_reminder_settings(settings.clone()).is_err());
        settings.morning = "08:00".into();
        settings.ntfy_topic = String::new();
        assert!(store.save_reminder_settings(settings).is_err(), "phone needs a topic");
    }
}
