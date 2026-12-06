//! Due dates are calendar days (`YYYY-MM-DD`, no time zone); timestamps are milliseconds since 1970.
//! Labels read like the Mac app's: "Today", "Tomorrow", "Nov 27", and "Nov 29, 2026 at 7:35 PM".

use chrono::{Datelike, Local, NaiveDate, TimeZone, Timelike};

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

pub fn parse(day: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

pub fn string(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

pub fn days_from_today(days: i64) -> String {
    string(today() + chrono::Duration::days(days))
}

/// The short label on a card's due chip.
pub fn short_label(day: &str) -> String {
    let Some(date) = parse(day) else { return day.to_string() };
    let today = today();
    match (date - today).num_days() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        -1 => "Yesterday".into(),
        _ if date.year() == today.year() => date.format("%b %-d").to_string(),
        _ => date.format("%b %-d, %Y").to_string(),
    }
}

/// The due date in the task panel: "Today", "Tomorrow", or the full date.
pub fn long_label(day: &str) -> String {
    let Some(date) = parse(day) else { return day.to_string() };
    match (date - today()).num_days() {
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ => date.format("%a, %b %-d, %Y").to_string(),
    }
}

/// 0 none, 1 normal, 2 due today or tomorrow, 3 overdue.
pub fn tone(day: Option<&str>, done: bool) -> i32 {
    let Some(date) = day.and_then(parse) else { return 0 };
    if done {
        return 1;
    }
    match (date - today()).num_days() {
        days if days < 0 => 3,
        0 | 1 => 2,
        _ => 1,
    }
}

pub fn is_overdue(day: &str) -> bool {
    parse(day).is_some_and(|date| date < today())
}

pub fn timestamp(millis: i64) -> String {
    let Some(time) = Local.timestamp_millis_opt(millis).single() else { return String::new() };
    let (pm, hour) = time.hour12();
    format!("{} at {}:{:02} {}", time.format("%b %-d, %Y"), hour, time.minute(), if pm { "PM" } else { "AM" })
}

/// History times: "Today at 3:04 PM", "Yesterday at …", else the full timestamp.
pub fn relative_timestamp(millis: i64) -> String {
    let Some(time) = Local.timestamp_millis_opt(millis).single() else { return String::new() };
    let (pm, hour) = time.hour12();
    let clock = format!("{}:{:02} {}", hour, time.minute(), if pm { "PM" } else { "AM" });
    match (today() - time.date_naive()).num_days() {
        0 => format!("Today at {clock}"),
        1 => format!("Yesterday at {clock}"),
        _ => timestamp(millis),
    }
}

pub fn greeting() -> &'static str {
    match Local::now().hour() {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

pub fn today_long() -> String {
    Local::now().format("%A, %B %-d, %Y").to_string()
}

pub fn backup_stamp() -> String {
    Local::now().format("%Y-%m-%dT%H-%M-%S").to_string()
}

/// The local time zone's distance from UTC, for dates in exports.
pub fn utc_offset_minutes() -> i32 {
    Local::now().offset().local_minus_utc() / 60
}

pub fn now_seconds() -> i64 {
    Local::now().timestamp()
}
