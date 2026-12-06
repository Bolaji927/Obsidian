//! Time tracking: time spent on work items, and timesheets of it.
//!
//! - A `TimeEntry` is one stretch of work on one work item: a start, an end (none while the timer
//!   runs), and a note. Entries are a log of their own, apart from the work item's History.
//! - One timer runs at a time across the whole store: starting one (or saving an entry with no end)
//!   ends the one that was running.
//! - An entry keeps its id from whoever made it, so the desktop app can make one offline and send it
//!   later without making it twice.
//! - `timesheet` writes a project's entries in a date range as Markdown or CSV, grouped by work item
//!   or by module, with each entry's start and end.

use std::collections::HashMap;

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::CoreError;
use crate::markdown::{day, days_from_civil};
use crate::model::TaskItem;
use crate::store::ProjectStore;

/// One stretch of work on one work item. Times are milliseconds since 1970 (UTC).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TimeEntry {
    /// Empty when saving a new entry lets the store pick one.
    #[serde(default)]
    pub id: String,
    pub task_id: String,
    pub started_at: i64,
    /// None while the timer runs.
    #[serde(default)]
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub note: String,
}

impl TimeEntry {
    /// Whole minutes, rounded; a running entry counts up to `now`.
    pub fn minutes(&self, now: i64) -> i64 {
        let end = self.ended_at.unwrap_or(now).max(self.started_at);
        (end - self.started_at + 30_000) / 60_000
    }
}

/// How a timesheet groups its entries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum TimesheetGroup {
    /// A section per work item.
    #[default]
    Task,
    /// A section per module, then work items in no module.
    Module,
}

/// The file a timesheet is written as.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum TimesheetFormat {
    #[default]
    Markdown,
    Csv,
}

/// What a timesheet holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct TimesheetOptions {
    /// First day, `YYYY-MM-DD`; empty for no start.
    pub from: String,
    /// Last day, `YYYY-MM-DD`; empty for no end.
    pub to: String,
    /// Instead of `from` and `to`, a range counted from `today`: `today`, `this_week`, `last_week`
    /// (Monday to Sunday), `this_month`, `last_month`, or `last_30_days`.
    pub range: String,
    /// `YYYY-MM-DD`, for `range`; empty is today in UTC.
    pub today: String,
    pub group_by: TimesheetGroup,
    pub format: TimesheetFormat,
    /// Places entries in the reader's days and clock: minutes east of UTC.
    pub utc_offset_minutes: i32,
    /// Only these modules (ids); `none` stands for work items in no module. Empty keeps all.
    pub module_ids: Vec<String>,
}

/// Time spent on one work item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskTime {
    pub task_id: String,
    pub minutes: i64,
    /// The timer runs on it now.
    pub running: bool,
}

/// Minutes spent per work item, from a list of entries.
pub fn task_totals(entries: &[TimeEntry], now: i64) -> HashMap<String, TaskTime> {
    let mut totals: HashMap<String, TaskTime> = HashMap::new();
    for entry in entries {
        let total = totals.entry(entry.task_id.clone()).or_insert_with(|| TaskTime {
            task_id: entry.task_id.clone(),
            minutes: 0,
            running: false,
        });
        total.minutes += entry.minutes(now);
        total.running |= entry.ended_at.is_none();
    }
    totals
}

// ---------- Durations ----------

/// `1h 30m`, `45m`, `2h`; zero is `0m`.
pub fn format_minutes(minutes: i64) -> String {
    let minutes = minutes.max(0);
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Reads a length of time: `1h 30m`, `1h30`, `90m`, `90`, `1.5h`, `1:30`, `2 hours`. Plain numbers
/// are minutes.
pub fn parse_minutes(text: &str) -> Result<i64, CoreError> {
    let bad = || CoreError::invalid(format!("'{}' is not a length of time like 1h 30m, 90m, or 1:30.", text.trim()));
    let clean = text.trim().to_lowercase();
    if clean.is_empty() {
        return Err(bad());
    }
    if let Some((h, m)) = clean.split_once(':') {
        let h: i64 = h.trim().parse().map_err(|_| bad())?;
        let m: i64 = m.trim().parse().map_err(|_| bad())?;
        if h < 0 || !(0..60).contains(&m) {
            return Err(bad());
        }
        return Ok(h * 60 + m);
    }
    let mut total = 0.0_f64;
    let mut number = String::new();
    let mut unit = String::new();
    let mut parts: Vec<(String, String)> = vec![];
    for c in clean.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || c == '.' {
            if !unit.is_empty() {
                parts.push((std::mem::take(&mut number), std::mem::take(&mut unit)));
            }
            number.push(c);
        } else if c.is_alphabetic() {
            unit.push(c);
        } else if !(c.is_whitespace() || c == ',') {
            return Err(bad());
        }
    }
    if !number.is_empty() || !unit.is_empty() {
        parts.push((number, unit));
    }
    let last = parts.len().saturating_sub(1);
    for (index, (number, unit)) in parts.iter().enumerate() {
        let value: f64 = number.parse().map_err(|_| bad())?;
        let factor = match unit.as_str() {
            "h" | "hr" | "hrs" | "hour" | "hours" => 60.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 1.0,
            // `1h30`: a bare number after hours is minutes.
            "" if index == last => 1.0,
            _ => return Err(bad()),
        };
        total += value * factor;
    }
    if !total.is_finite() || total < 0.0 {
        return Err(bad());
    }
    Ok(total.round() as i64)
}

/// An estimate as stored: none for zero or less, at most 1,000 hours.
pub(crate) fn normalized_estimate(minutes: Option<i64>) -> Result<Option<i64>, CoreError> {
    match minutes {
        Some(m) if m > 60_000 => Err(CoreError::invalid("An estimate can be at most 1,000 hours.")),
        Some(m) if m > 0 => Ok(Some(m)),
        _ => Ok(None),
    }
}

/// `HH:MM` on the reader's clock.
fn clock(millis: i64, utc_offset_minutes: i32) -> String {
    let minutes = (millis + i64::from(utc_offset_minutes) * 60_000).div_euclid(60_000).rem_euclid(1440);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// `Mon Dec 7` for `2026-12-07`.
fn short_day(day_text: &str) -> String {
    let month = day_text.get(5..7).and_then(|m| m.parse::<usize>().ok()).filter(|m| (1..=12).contains(m));
    let date = day_text.get(8..10).and_then(|d| d.parse::<u32>().ok());
    match (month, date, crate::today::weekday(day_text)) {
        (Some(m), Some(d), Some(w)) => format!("{} {} {d}", WEEKDAYS[w as usize - 1], MONTHS[m - 1]),
        _ => day_text.to_string(),
    }
}

// ---------- Timesheet ----------

/// Everything a timesheet needs to know about the project, so the desktop app's copy of a server's
/// data gives the same file as the store.
pub struct TimesheetSource<'a> {
    pub project_name: &'a str,
    pub project_key: &'a str,
    pub tasks: &'a [TaskItem],
    /// Module id → name, in board order.
    pub modules: &'a [(String, String)],
    pub entries: &'a [TimeEntry],
    pub now: i64,
}

struct SheetRow<'a> {
    entry: &'a TimeEntry,
    task: &'a TaskItem,
    day: String,
}

pub const RANGES: [&str; 6] = ["today", "this_week", "last_week", "this_month", "last_month", "last_30_days"];

/// A named range as `(from, to)` days, counted from `today`.
pub fn range_days(range: &str, today: &str) -> Result<(String, String), CoreError> {
    let now = days_from_civil(today)
        .ok_or_else(|| CoreError::invalid(format!("'{today}' is not a day in YYYY-MM-DD form.")))?;
    let monday = now - (now + 3).rem_euclid(7);
    let month_start = |d: i64| days_from_civil(&format!("{}-01", &day(d * 86_400_000, 0)[..7])).unwrap_or(d);
    let (from, to) = match range.trim().replace(['-', ' '], "_").to_ascii_lowercase().as_str() {
        "today" => (now, now),
        "this_week" => (monday, monday + 6),
        "last_week" => (monday - 7, monday - 1),
        "this_month" => {
            let first = month_start(now);
            (first, month_start(first + 31) - 1)
        }
        "last_month" => {
            let first = month_start(now);
            (month_start(first - 1), first - 1)
        }
        "last_30_days" => (now - 29, now),
        other => {
            return Err(CoreError::invalid(format!("No range '{other}'. Use {}.", RANGES.join(", "))));
        }
    };
    Ok((day(from * 86_400_000, 0), day(to * 86_400_000, 0)))
}

/// The project's entries in the options' range as Markdown or CSV.
pub fn timesheet(source: &TimesheetSource, options: &TimesheetOptions) -> Result<String, CoreError> {
    let mut options = options.clone();
    if !options.range.trim().is_empty() {
        let today =
            if options.today.is_empty() { day(source.now, options.utc_offset_minutes) } else { options.today.clone() };
        (options.from, options.to) = range_days(&options.range, &today)?;
    }
    let options = &options;
    for (name, value) in [("from", &options.from), ("to", &options.to)] {
        if !value.is_empty() && days_from_civil(value).is_none() {
            return Err(CoreError::invalid(format!("'{value}' is not a day in YYYY-MM-DD form ({name}).")));
        }
    }
    if !options.from.is_empty() && !options.to.is_empty() && options.from > options.to {
        return Err(CoreError::invalid("The first day comes after the last day."));
    }
    let offset = options.utc_offset_minutes;
    let tasks: HashMap<&str, &TaskItem> = source.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let keep_module = |task: &TaskItem| {
        options.module_ids.is_empty()
            || options.module_ids.iter().any(|id| match &task.module_id {
                Some(module) => module == id,
                None => id == "none",
            })
    };
    let mut rows: Vec<SheetRow> = source
        .entries
        .iter()
        .filter_map(|entry| {
            let task = *tasks.get(entry.task_id.as_str())?;
            let day = day(entry.started_at, offset);
            let in_range = (options.from.is_empty() || day >= options.from)
                && (options.to.is_empty() || day <= options.to)
                && keep_module(task);
            in_range.then_some(SheetRow { entry, task, day })
        })
        .collect();
    rows.sort_by_key(|row| row.entry.started_at);

    let module_order: HashMap<&str, usize> =
        source.modules.iter().enumerate().map(|(index, (id, _))| (id.as_str(), index)).collect();
    let module_name: HashMap<&str, &str> =
        source.modules.iter().map(|(id, name)| (id.as_str(), name.as_str())).collect();
    let task_name = |task: &TaskItem| format!("{}-{} {}", source.project_key, task.number, task.title);
    let module_of = |task: &TaskItem| {
        task.module_id.as_deref().and_then(|id| module_name.get(id).copied()).unwrap_or("No module").to_string()
    };

    // Groups in order: modules in board order then "No module"; work items by their first entry.
    let mut groups: Vec<(String, Option<&TaskItem>, Vec<&SheetRow>)> = vec![];
    match options.group_by {
        TimesheetGroup::Task => {
            let mut index: HashMap<&str, usize> = HashMap::new();
            for row in &rows {
                let at = *index.entry(row.task.id.as_str()).or_insert_with(|| {
                    groups.push((task_name(row.task), Some(row.task), vec![]));
                    groups.len() - 1
                });
                groups[at].2.push(row);
            }
        }
        TimesheetGroup::Module => {
            let mut keyed: Vec<(usize, String, Vec<&SheetRow>)> = vec![];
            for row in &rows {
                let rank =
                    row.task.module_id.as_deref().and_then(|id| module_order.get(id).copied()).unwrap_or(usize::MAX);
                match keyed.iter_mut().find(|(r, name, _)| *r == rank && *name == module_of(row.task)) {
                    Some(group) => group.2.push(row),
                    None => keyed.push((rank, module_of(row.task), vec![row])),
                }
            }
            keyed.sort_by_key(|(rank, _, _)| *rank);
            groups = keyed.into_iter().map(|(_, name, rows)| (name, None, rows)).collect();
        }
    }

    let total: i64 = rows.iter().map(|r| r.entry.minutes(source.now)).sum();
    let range = match (options.from.as_str(), options.to.as_str()) {
        ("", "") => "All time".to_string(),
        (from, "") => format!("From {}", short_day(from)),
        ("", to) => format!("Up to {}", short_day(to)),
        (from, to) if from == to => short_day(from),
        (from, to) => format!("{} – {}", short_day(from), short_day(to)),
    };
    let end_of = |row: &SheetRow| row.entry.ended_at.map(|end| clock(end, offset)).unwrap_or_else(|| "running".into());

    match options.format {
        TimesheetFormat::Csv => {
            let mut out = String::from("Group,Day,Start,End,Minutes,Hours,Work item,Title,Module,Note\n");
            for (name, _, group_rows) in &groups {
                for row in group_rows {
                    let minutes = row.entry.minutes(source.now);
                    let fields = [
                        name.clone(),
                        row.day.clone(),
                        clock(row.entry.started_at, offset),
                        end_of(row),
                        minutes.to_string(),
                        format!("{:.2}", minutes as f64 / 60.0),
                        format!("{}-{}", source.project_key, row.task.number),
                        row.task.title.clone(),
                        module_of(row.task),
                        row.entry.note.clone(),
                    ];
                    out.push_str(&fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
                    out.push('\n');
                }
            }
            Ok(out)
        }
        TimesheetFormat::Markdown => {
            let mut out = format!(
                "# Timesheet — {}\n\n{range} · {}\n",
                inline(source.project_name),
                if rows.is_empty() { "no time logged".to_string() } else { format_minutes(total) }
            );
            if groups.len() > 1 {
                out.push_str("\n| ");
                out.push_str(if options.group_by == TimesheetGroup::Task { "Work item" } else { "Module" });
                out.push_str(" | Time |\n|---|---:|\n");
                for (name, _, group_rows) in &groups {
                    let minutes: i64 = group_rows.iter().map(|r| r.entry.minutes(source.now)).sum();
                    out.push_str(&format!("| {} | {} |\n", cell(name), format_minutes(minutes)));
                }
            }
            for (name, task, group_rows) in &groups {
                let minutes: i64 = group_rows.iter().map(|r| r.entry.minutes(source.now)).sum();
                let estimate = task
                    .and_then(|t| t.estimate_minutes)
                    .map(|e| format!(" of {}", format_minutes(e)))
                    .unwrap_or_default();
                out.push_str(&format!("\n## {} · {}{estimate}\n\n", inline(name), format_minutes(minutes)));
                if options.group_by == TimesheetGroup::Task {
                    out.push_str("| Day | Start | End | Time | Note |\n|---|---|---|---:|---|\n");
                } else {
                    out.push_str("| Day | Work item | Start | End | Time | Note |\n|---|---|---|---|---:|---|\n");
                }
                for row in group_rows {
                    let item = if options.group_by == TimesheetGroup::Task {
                        String::new()
                    } else {
                        format!(" {} |", cell(&task_name(row.task)))
                    };
                    out.push_str(&format!(
                        "| {} |{item} {} | {} | {} | {} |\n",
                        short_day(&row.day),
                        clock(row.entry.started_at, offset),
                        end_of(row),
                        format_minutes(row.entry.minutes(source.now)),
                        cell(&row.entry.note)
                    ));
                }
            }
            Ok(out)
        }
    }
}

fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_string() }
}

/// Text in a table cell: one line, pipes escaped.
fn cell(text: &str) -> String {
    inline(text).replace('|', "\\|")
}

fn inline(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------- Storage ----------

pub(crate) fn create_table(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE time_entry (
            id          TEXT PRIMARY KEY,
            task_id     TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
            started_at  INTEGER NOT NULL,
            ended_at    INTEGER,
            note        TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX time_entry_by_task ON time_entry (task_id, started_at);
        CREATE INDEX time_entry_running ON time_entry (ended_at) WHERE ended_at IS NULL;",
    )?;
    Ok(())
}

const COLUMNS: &str = "e.id, e.task_id, e.started_at, e.ended_at, e.note";

fn from_row(row: &Row) -> rusqlite::Result<TimeEntry> {
    Ok(TimeEntry {
        id: row.get(0)?,
        task_id: row.get(1)?,
        started_at: row.get(2)?,
        ended_at: row.get(3)?,
        note: row.get(4)?,
    })
}

fn query(conn: &Connection, filter: &str, value: Option<&str>) -> Result<Vec<TimeEntry>, CoreError> {
    let sql = format!("SELECT {COLUMNS} FROM time_entry e {filter} ORDER BY e.started_at");
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = match value {
        Some(value) => statement.query_map([value], from_row)?.collect::<Result<_, _>>()?,
        None => statement.query_map([], from_row)?.collect::<Result<_, _>>()?,
    };
    Ok(rows)
}

pub(crate) fn all(conn: &Connection) -> Result<Vec<TimeEntry>, CoreError> {
    query(conn, "", None)
}

pub(crate) fn in_project(conn: &Connection, project_id: &str) -> Result<Vec<TimeEntry>, CoreError> {
    query(conn, "JOIN task t ON t.id = e.task_id WHERE t.project_id = ?1", Some(project_id))
}

fn running(conn: &Connection) -> Result<Option<TimeEntry>, CoreError> {
    Ok(query(conn, "WHERE e.ended_at IS NULL", None)?.pop())
}

pub(crate) fn upsert(conn: &Connection, entry: &TimeEntry) -> Result<(), CoreError> {
    conn.prepare_cached(
        "INSERT INTO time_entry (id, task_id, started_at, ended_at, note) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET task_id = excluded.task_id, started_at = excluded.started_at,
             ended_at = excluded.ended_at, note = excluded.note",
    )?
    .execute(params![entry.id, entry.task_id, entry.started_at, entry.ended_at, entry.note])?;
    Ok(())
}

/// Leaves one timer running, the latest started; the others end where the next one starts.
pub(crate) fn end_extra_timers(conn: &Connection) -> Result<(), CoreError> {
    let running = query(conn, "WHERE e.ended_at IS NULL", None)?;
    for pair in running.windows(2) {
        let end = pair[1].started_at.max(pair[0].started_at).min(pair[0].started_at + LONGEST);
        upsert(conn, &TimeEntry { ended_at: Some(end), ..pair[0].clone() })?;
    }
    Ok(())
}

/// Longest single entry: a week, so a forgotten timer can't count for months.
const LONGEST: i64 = 7 * 86_400_000;

impl ProjectStore {
    fn save_entry(&self, entry: TimeEntry) -> Result<TimeEntry, CoreError> {
        let mut connection = self.connection();
        let task = db::task(&connection, &entry.task_id)?;
        if let Some(end) = entry.ended_at {
            if end < entry.started_at {
                return Err(CoreError::invalid("A time entry can't end before it starts."));
            }
            if end - entry.started_at > LONGEST {
                return Err(CoreError::invalid("A time entry can be at most a week long."));
            }
        } else if task.archived_at.is_some() {
            return Err(CoreError::invalid("A timer can't run on an archived work item. Restore it first."));
        }
        if entry.started_at <= 0 {
            return Err(CoreError::invalid("A time entry needs a start time."));
        }
        let entry = TimeEntry {
            id: if entry.id.trim().is_empty() { db::new_id() } else { entry.id.trim().to_string() },
            note: entry.note.trim().to_string(),
            ..entry
        };
        let transaction = connection.transaction()?;
        if entry.ended_at.is_none() {
            // One timer at a time: the one that was running ends where this one starts.
            if let Some(other) = running(&transaction)?.filter(|other| other.id != entry.id) {
                let end = entry.started_at.max(other.started_at).min(other.started_at + LONGEST);
                upsert(&transaction, &TimeEntry { ended_at: Some(end), ..other })?;
            }
        }
        upsert(&transaction, &entry)?;
        transaction.commit()?;
        Ok(entry)
    }
}

#[uniffi::export]
impl ProjectStore {
    /// Every time entry of a project, oldest first.
    pub fn time_entries(&self, project_id: String) -> Result<Vec<TimeEntry>, CoreError> {
        db::project(&self.connection(), &project_id)?;
        in_project(&self.connection(), &project_id)
    }

    /// Every time entry in the store, oldest first: for a copy of the data (the server's state).
    pub fn all_time_entries(&self) -> Result<Vec<TimeEntry>, CoreError> {
        all(&self.connection())
    }

    /// One work item's entries, oldest first.
    pub fn task_time_entries(&self, task_id: String) -> Result<Vec<TimeEntry>, CoreError> {
        db::task(&self.connection(), &task_id)?;
        query(&self.connection(), "WHERE e.task_id = ?1", Some(&task_id))
    }

    /// The entry whose timer runs now, if any.
    pub fn running_timer(&self) -> Result<Option<TimeEntry>, CoreError> {
        running(&self.connection())
    }

    /// Starts a timer on a work item now; the one that was running stops.
    pub fn start_timer(&self, task_id: String) -> Result<TimeEntry, CoreError> {
        if let Some(running) = self.running_timer()?.filter(|e| e.task_id == task_id) {
            return Ok(running);
        }
        self.save_entry(TimeEntry {
            id: String::new(),
            task_id,
            started_at: db::now_millis(),
            ended_at: None,
            note: String::new(),
        })
    }

    /// Stops the running timer now. Nothing running gives None.
    pub fn stop_timer(&self) -> Result<Option<TimeEntry>, CoreError> {
        let Some(running) = self.running_timer()? else { return Ok(None) };
        let end = db::now_millis().clamp(running.started_at, running.started_at + LONGEST);
        self.save_entry(TimeEntry { ended_at: Some(end), ..running }).map(Some)
    }

    /// Makes or changes an entry: logs time by hand, edits one, or (with no end) starts a timer.
    /// A new entry may bring its own id.
    pub fn save_time_entry(&self, entry: TimeEntry) -> Result<TimeEntry, CoreError> {
        self.save_entry(entry)
    }

    /// Deletes an entry for good.
    pub fn delete_time_entry(&self, id: String) -> Result<(), CoreError> {
        if self.connection().execute("DELETE FROM time_entry WHERE id = ?1", [&id])? == 0 {
            return Err(CoreError::not_found(&id));
        }
        Ok(())
    }

    /// A project's time in a date range as Markdown or CSV (see `TimesheetOptions`).
    pub fn timesheet(&self, project_id: String, options: TimesheetOptions) -> Result<String, CoreError> {
        let connection = self.connection();
        let project = db::project(&connection, &project_id)?;
        let mut tasks = db::tasks_in_project(&connection, &project_id)?;
        tasks.extend(db::archived_tasks_in_project(&connection, &project_id)?);
        let modules: Vec<(String, String)> =
            db::modules(&connection, Some(&project_id))?.into_iter().map(|m| (m.id, m.name)).collect();
        let entries = in_project(&connection, &project_id)?;
        timesheet(
            &TimesheetSource {
                project_name: &project.name,
                project_key: &project.key,
                tasks: &tasks,
                modules: &modules,
                entries: &entries,
                now: db::now_millis(),
            },
            &options,
        )
    }

    /// Minutes spent per work item of a project.
    pub fn time_totals(&self, project_id: String) -> Result<Vec<TaskTime>, CoreError> {
        let entries = self.time_entries(project_id)?;
        let mut totals: Vec<TaskTime> = task_totals(&entries, db::now_millis()).into_values().collect();
        totals.sort_by(|a, b| a.task_id.cmp(&b.task_id));
        Ok(totals)
    }
}

/// `YYYY-MM-DD` of a time for the reader; re-exported for the apps.
pub fn local_day(millis: i64, utc_offset_minutes: i32) -> String {
    day(millis, utc_offset_minutes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const HOUR: i64 = 3_600_000;
    /// 2026-12-07 00:00 UTC, a Monday.
    const MONDAY: i64 = 1_796_601_600_000;

    fn store_with_task() -> (Arc<ProjectStore>, String, TaskItem) {
        let store = ProjectStore::open(":memory:".into()).unwrap();
        let project = store.create_project("Website".into()).unwrap();
        let lane = store.lanes(project.id.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
        let task = store.create_task(lane.id, "Fix the header".into(), false).unwrap();
        (store, project.id, task)
    }

    fn logged(task: &str, start: i64, hours: i64, note: &str) -> TimeEntry {
        TimeEntry {
            id: String::new(),
            task_id: task.into(),
            started_at: start,
            ended_at: Some(start + hours * HOUR),
            note: note.into(),
        }
    }

    #[test]
    fn monday_is_a_monday() {
        assert_eq!(day(MONDAY, 0), "2026-12-07");
        assert_eq!(crate::today::weekday("2026-12-07"), Some(1));
    }

    #[test]
    fn durations_read_and_write() {
        for (text, minutes) in [
            ("1h 30m", 90),
            ("1h30", 90),
            ("90m", 90),
            ("90", 90),
            ("1.5h", 90),
            ("1:30", 90),
            ("2 hours", 120),
            ("45 min", 45),
            ("0:05", 5),
        ] {
            assert_eq!(parse_minutes(text).unwrap(), minutes, "{text}");
        }
        for bad in ["", "soon", "1x", "1:75", "-2h", "h"] {
            assert!(parse_minutes(bad).is_err(), "{bad}");
        }
        assert_eq!(format_minutes(90), "1h 30m");
        assert_eq!(format_minutes(120), "2h");
        assert_eq!(format_minutes(5), "5m");
        assert_eq!(format_minutes(0), "0m");
    }

    #[test]
    fn one_timer_runs_at_a_time() {
        let (store, project, first) = store_with_task();
        let lane = store.lanes(project).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
        let second = store.create_task(lane.id, "Write the about page".into(), false).unwrap();

        let a = store.start_timer(first.id.clone()).unwrap();
        assert_eq!(store.running_timer().unwrap().unwrap().id, a.id);
        // Starting the same one again keeps it.
        assert_eq!(store.start_timer(first.id.clone()).unwrap().id, a.id);
        let b = store.start_timer(second.id.clone()).unwrap();
        let entries = store.all_time_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().find(|e| e.id == a.id).unwrap().ended_at.is_some());
        assert_eq!(store.running_timer().unwrap().unwrap().id, b.id);

        let stopped = store.stop_timer().unwrap().unwrap();
        assert_eq!(stopped.id, b.id);
        assert!(stopped.ended_at.is_some());
        assert!(store.running_timer().unwrap().is_none());
        assert!(store.stop_timer().unwrap().is_none());
    }

    #[test]
    fn entries_are_checked() {
        let (store, _, task) = store_with_task();
        let backwards = TimeEntry { ended_at: Some(MONDAY - HOUR), ..logged(&task.id, MONDAY, 1, "") };
        assert!(store.save_time_entry(backwards).is_err());
        assert!(store.save_time_entry(logged(&task.id, MONDAY, 24 * 8, "")).is_err());
        assert!(store.save_time_entry(logged("nope", MONDAY, 1, "")).is_err());
        store.archive_task(task.id.clone()).unwrap();
        // Logging past work on an archived item is fine; running a timer on it isn't.
        assert!(store.save_time_entry(logged(&task.id, MONDAY, 1, "")).is_ok());
        assert!(store.start_timer(task.id.clone()).is_err());
    }

    #[test]
    fn an_entry_keeps_its_own_id_and_saving_again_edits_it() {
        let (store, project, task) = store_with_task();
        let made = store
            .save_time_entry(TimeEntry { id: "offline-1".into(), ..logged(&task.id, MONDAY, 1, "  draft ") })
            .unwrap();
        assert_eq!(made.id, "offline-1");
        assert_eq!(made.note, "draft");
        store.save_time_entry(TimeEntry { note: "Header".into(), ..made.clone() }).unwrap();
        let entries = store.time_entries(project.clone()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].note, "Header");
        let totals = store.time_totals(project.clone()).unwrap();
        assert_eq!(totals[0].minutes, 60);
        store.delete_time_entry(made.id.clone()).unwrap();
        assert!(store.time_entries(project).unwrap().is_empty());
        assert!(store.delete_time_entry(made.id).is_err());
    }

    #[test]
    fn deleting_a_work_item_deletes_its_time() {
        let (store, project, task) = store_with_task();
        store.save_time_entry(logged(&task.id, MONDAY, 1, "")).unwrap();
        store.delete_task(task.id).unwrap();
        assert!(store.time_entries(project).unwrap().is_empty());
    }

    #[test]
    fn estimates_are_saved_and_kept_in_history() {
        let (store, _, task) = store_with_task();
        let saved = store.update_task(TaskItem { estimate_minutes: Some(240), ..task.clone() }).unwrap();
        assert_eq!(saved.estimate_minutes, Some(240));
        assert_eq!(store.task(task.id.clone()).unwrap().estimate_minutes, Some(240));
        let history = store.task_history(task.id.clone()).unwrap();
        assert!(history.iter().any(|c| c.field == "estimate" && c.new_value == "4h"));
        let cleared = store.update_task(TaskItem { estimate_minutes: Some(0), ..saved }).unwrap();
        assert_eq!(cleared.estimate_minutes, None);
        assert!(store.update_task(TaskItem { estimate_minutes: Some(70_000), ..cleared }).is_err());
    }

    fn sheet_store() -> (Arc<ProjectStore>, String) {
        let (store, project, header) = store_with_task();
        let lane = store.lanes(project.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
        let design = store.create_module(project.clone(), "Design".into(), "".into()).unwrap();
        let header =
            store.update_task(TaskItem { module_id: Some(design.id), estimate_minutes: Some(240), ..header }).unwrap();
        let about = store.create_task(lane.id, "About page".into(), false).unwrap();
        // Monday 09:00–11:00 header, 13:00–14:00 about; Tuesday 10:00–11:30 header; next Monday about.
        store.save_time_entry(logged(&header.id, MONDAY + 9 * HOUR, 2, "Layout")).unwrap();
        store.save_time_entry(logged(&about.id, MONDAY + 13 * HOUR, 1, "Draft, first | pass")).unwrap();
        store
            .save_time_entry(TimeEntry {
                ended_at: Some(MONDAY + 24 * HOUR + 11 * HOUR + HOUR / 2),
                ..logged(&header.id, MONDAY + 24 * HOUR + 10 * HOUR, 0, "")
            })
            .unwrap();
        store.save_time_entry(logged(&about.id, MONDAY + 7 * 24 * HOUR + 9 * HOUR, 3, "")).unwrap();
        (store, project)
    }

    #[test]
    fn timesheet_by_work_item_in_a_range() {
        let (store, project) = sheet_store();
        let options = TimesheetOptions { from: "2026-12-07".into(), to: "2026-12-13".into(), ..Default::default() };
        let sheet = store.timesheet(project, options).unwrap();
        assert!(sheet.starts_with("# Timesheet — Website\n\nMon Dec 7 – Sun Dec 13 · 4h 30m\n"), "{sheet}");
        assert!(sheet.contains("## WEB-1 Fix the header · 3h 30m of 4h"), "{sheet}");
        assert!(sheet.contains("| Mon Dec 7 | 09:00 | 11:00 | 2h | Layout |"), "{sheet}");
        assert!(sheet.contains("| Tue Dec 8 | 10:00 | 11:30 | 1h 30m |  |"), "{sheet}");
        assert!(sheet.contains("## WEB-2 About page · 1h"), "{sheet}");
        assert!(sheet.contains("Draft, first \\| pass"), "{sheet}");
        // Next week's entry is out of range.
        assert!(!sheet.contains("Dec 14"), "{sheet}");
        // A summary table of the groups comes first.
        assert!(sheet.contains("| WEB-1 Fix the header | 3h 30m |"), "{sheet}");
    }

    #[test]
    fn timesheet_by_module_and_in_another_time_zone() {
        let (store, project) = sheet_store();
        let options = TimesheetOptions {
            from: "2026-12-07".into(),
            to: "2026-12-07".into(),
            group_by: TimesheetGroup::Module,
            utc_offset_minutes: -300,
            ..Default::default()
        };
        let sheet = store.timesheet(project.clone(), options).unwrap();
        // 09:00 UTC is 04:00 in New York; 13:00 is 08:00.
        assert!(sheet.contains("## Design · 2h"), "{sheet}");
        assert!(sheet.contains("| Mon Dec 7 | WEB-1 Fix the header | 04:00 | 06:00 | 2h | Layout |"), "{sheet}");
        assert!(sheet.contains("## No module · 1h"), "{sheet}");
        assert!(sheet.find("## Design").unwrap() < sheet.find("## No module").unwrap());

        let only_design = TimesheetOptions {
            group_by: TimesheetGroup::Module,
            module_ids: vec!["none".into()],
            ..Default::default()
        };
        let sheet = store.timesheet(project, only_design).unwrap();
        assert!(!sheet.contains("Design"), "{sheet}");
        assert!(sheet.contains("All time · 4h"), "{sheet}");
    }

    #[test]
    fn timesheet_as_csv() {
        let (store, project) = sheet_store();
        let options = TimesheetOptions {
            from: "2026-12-07".into(),
            to: "2026-12-08".into(),
            format: TimesheetFormat::Csv,
            ..Default::default()
        };
        let csv = store.timesheet(project.clone(), options).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "Group,Day,Start,End,Minutes,Hours,Work item,Title,Module,Note");
        assert_eq!(lines[1], "WEB-1 Fix the header,2026-12-07,09:00,11:00,120,2.00,WEB-1,Fix the header,Design,Layout");
        assert_eq!(lines.len(), 4);
        assert!(csv.contains("\"Draft, first | pass\""), "{csv}");

        let backwards = TimesheetOptions { from: "2026-12-08".into(), to: "2026-12-07".into(), ..Default::default() };
        assert!(store.timesheet(project.clone(), backwards).is_err());
        let bad = TimesheetOptions { from: "Monday".into(), ..Default::default() };
        assert!(store.timesheet(project, bad).is_err());
    }

    #[test]
    fn time_and_estimates_travel_in_exports() {
        let (store, project, task) = store_with_task();
        store.update_task(TaskItem { estimate_minutes: Some(90), ..task.clone() }).unwrap();
        store.save_time_entry(logged(&task.id, MONDAY, 1, "Layout")).unwrap();
        let copy = ProjectStore::open(":memory:".into()).unwrap();
        copy.import_json(store.export_project_json(project.clone()).unwrap(), crate::ImportMode::Replace).unwrap();
        assert_eq!(copy.task(task.id.clone()).unwrap().estimate_minutes, Some(90));
        let entries = copy.time_entries(project).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].note, "Layout");
        // Two running timers from two files: the older one ends where the newer starts.
        let other = ProjectStore::open(":memory:".into()).unwrap();
        let theirs = other.create_project("Blog".into()).unwrap();
        let lane = other.lanes(theirs.id.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
        let post = other.create_task(lane.id, "Post".into(), false).unwrap();
        other.save_time_entry(TimeEntry { ended_at: None, ..logged(&post.id, MONDAY + 5 * HOUR, 0, "") }).unwrap();
        copy.save_time_entry(TimeEntry { ended_at: None, ..logged(&task.id, MONDAY + 2 * HOUR, 0, "") }).unwrap();
        copy.import_json(other.export_json().unwrap(), crate::ImportMode::Merge).unwrap();
        let running: Vec<TimeEntry> =
            copy.all_time_entries().unwrap().into_iter().filter(|e| e.ended_at.is_none()).collect();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].task_id, post.id);
    }

    #[test]
    fn named_ranges() {
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(range_days("this_week", "2026-12-09").unwrap(), pair("2026-12-07", "2026-12-13"));
        assert_eq!(range_days("last week", "2026-12-07").unwrap(), pair("2026-11-30", "2026-12-06"));
        assert_eq!(range_days("this_month", "2026-12-09").unwrap(), pair("2026-12-01", "2026-12-31"));
        assert_eq!(range_days("last_month", "2026-03-15").unwrap(), pair("2026-02-01", "2026-02-28"));
        assert_eq!(range_days("last_month", "2027-01-02").unwrap(), pair("2026-12-01", "2026-12-31"));
        assert_eq!(range_days("last_30_days", "2026-12-30").unwrap(), pair("2026-12-01", "2026-12-30"));
        assert_eq!(range_days("today", "2026-12-30").unwrap(), pair("2026-12-30", "2026-12-30"));
        assert!(range_days("forever", "2026-12-30").is_err());
        let (store, project) = sheet_store();
        let options = TimesheetOptions { range: "last_week".into(), today: "2026-12-16".into(), ..Default::default() };
        assert!(store.timesheet(project, options).unwrap().contains("Mon Dec 7 – Sun Dec 13 · 4h 30m"));
    }

    #[test]
    fn a_running_timer_shows_as_running() {
        let (store, project, task) = store_with_task();
        store.start_timer(task.id).unwrap();
        let sheet = store.timesheet(project, TimesheetOptions::default()).unwrap();
        assert!(sheet.contains("| running |"), "{sheet}");
    }
}
