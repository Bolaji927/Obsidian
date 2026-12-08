//! Add to calendar: one work item as an iCalendar (.ics) event, for a work calendar (Outlook,
//! Google, Apple). All day on a day, or at a time for a length; an optional reminder; the notes and
//! a link back in the description. The event's UID is the work item's, so adding it again updates
//! the same event in calendars that follow UIDs.
//!
//! A pure function of the work item, like the calendar export, so the desktop app's copy of a
//! server's data gives the same file offline.

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::markdown::{day, days_from_civil};
use crate::model::TaskItem;
use crate::store::ProjectStore;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct EventOptions {
    /// The day, `YYYY-MM-DD`; empty is the work item's due date.
    pub day: String,
    /// All day, or at `start` for `minutes`.
    pub all_day: bool,
    /// The start, `HH:MM`, in the calendar's own time zone.
    pub start: String,
    /// How long; 0 is the item's estimate, or an hour.
    pub minutes: i64,
    /// `none`, `start` (when it starts), `hour` (an hour before), or `day` (a day before).
    pub reminder: String,
    /// Starts the title with the item's id (`WEB-12 Title`).
    pub include_id: bool,
    /// A link back to the work item, added to the description.
    pub link: String,
    /// Now, in milliseconds since 1970 (UTC); 0 is the clock. For DTSTAMP and SEQUENCE.
    pub now: i64,
}

impl Default for EventOptions {
    fn default() -> Self {
        EventOptions {
            day: String::new(),
            all_day: true,
            start: "09:00".into(),
            minutes: 0,
            reminder: "none".into(),
            include_id: true,
            link: String::new(),
            now: 0,
        }
    }
}

/// Text in an iCalendar value: backslashes, commas, semicolons and line breaks escaped.
fn text(value: &str) -> String {
    value.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace("\r\n", "\\n").replace('\n', "\\n")
}

/// Lines longer than 75 bytes go on folded lines starting with a space, as RFC 5545 asks.
fn fold(line: &str, out: &mut String) {
    let mut count = 0;
    for c in line.chars() {
        let n = c.len_utf8();
        if count + n > 75 {
            out.push_str("\r\n ");
            count = 1;
        }
        out.push(c);
        count += n;
    }
    out.push_str("\r\n");
}

/// Minutes after midnight for `HH:MM` (or `H:MM`).
fn clock(text: &str) -> Option<i64> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m) && m.to_string().len() <= 2).then_some(h * 60 + m)
}

fn compact(day: &str) -> String {
    day.replace('-', "")
}

/// `YYYYMMDDTHHMMSS` for a day and a number of minutes after its midnight (which may pass midnight).
fn local(days: i64, minutes: i64) -> String {
    let days = days + minutes.div_euclid(1440);
    let minutes = minutes.rem_euclid(1440);
    format!("{}T{:02}{:02}00", compact(&day(days * 86_400_000, 0)), minutes / 60, minutes % 60)
}

/// The event file for a work item, named by `project_key` (`WEB`).
pub fn event(task: &TaskItem, project_key: &str, options: &EventOptions) -> Result<String, CoreError> {
    let bad = |m: &str| CoreError::InvalidInput { message: m.to_string() };
    let day_text = if options.day.is_empty() { task.due_date.clone().unwrap_or_default() } else { options.day.clone() };
    let days = days_from_civil(&day_text)
        .ok_or_else(|| bad("Pick a day for the event (YYYY-MM-DD): the work item has no due date."))?;
    let now = if options.now > 0 { options.now } else { crate::db::now_millis() };
    let reference = format!("{project_key}-{}", task.number);
    let title = if options.include_id { format!("{reference} {}", task.title) } else { task.title.clone() };

    let mut lines: Vec<String> = vec![
        "BEGIN:VCALENDAR".into(),
        "VERSION:2.0".into(),
        "PRODID:-//OpenBoard//Add to calendar//EN".into(),
        "CALSCALE:GREGORIAN".into(),
        "METHOD:PUBLISH".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:{}@openboard", task.id),
        format!("DTSTAMP:{}Z", local(now.div_euclid(86_400_000), now.rem_euclid(86_400_000) / 60_000)),
        // Goes up each time the file is made, so a calendar takes the newer one as an update.
        format!("SEQUENCE:{}", ((now - task.created_at) / 60_000).max(0)),
    ];
    if options.all_day {
        lines.push(format!("DTSTART;VALUE=DATE:{}", compact(&day(days * 86_400_000, 0))));
        lines.push(format!("DTEND;VALUE=DATE:{}", compact(&day((days + 1) * 86_400_000, 0))));
        lines.push("TRANSP:TRANSPARENT".into());
    } else {
        let start = clock(&options.start).ok_or_else(|| bad("Give the start as HH:MM, like 09:30."))?;
        let length =
            if options.minutes > 0 { options.minutes } else { task.estimate_minutes.filter(|m| *m > 0).unwrap_or(60) };
        // Floating times: the calendar reads them in its own time zone.
        lines.push(format!("DTSTART:{}", local(days, start)));
        lines.push(format!("DTEND:{}", local(days, start + length.clamp(5, 24 * 60 * 14))));
    }
    lines.push(format!("SUMMARY:{}", text(&title)));
    let mut description = task.notes.trim().to_string();
    if !options.link.is_empty() {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str(&format!("{reference} in OpenBoard: {}", options.link));
        lines.push(format!("URL:{}", options.link));
    }
    if !description.is_empty() {
        lines.push(format!("DESCRIPTION:{}", text(&description)));
    }
    let trigger = match options.reminder.as_str() {
        "none" | "" => None,
        "start" => Some("-PT0M"),
        "hour" => Some("-PT1H"),
        "day" => Some("-P1D"),
        other => return Err(bad(&format!("Unknown reminder \"{other}\": use none, start, hour, or day."))),
    };
    if let Some(trigger) = trigger {
        lines.push("BEGIN:VALARM".into());
        lines.push("ACTION:DISPLAY".into());
        lines.push(format!("DESCRIPTION:{}", text(&title)));
        lines.push(format!("TRIGGER:{trigger}"));
        lines.push("END:VALARM".into());
    }
    lines.push("END:VEVENT".into());
    lines.push("END:VCALENDAR".into());
    let mut out = String::new();
    for line in &lines {
        fold(line, &mut out);
    }
    Ok(out)
}

/// The file name for a work item's event: `WEB-12 Title.ics`, without characters files can't hold.
pub fn file_name(task: &TaskItem, project_key: &str) -> String {
    let name: String = format!("{project_key}-{} {}", task.number, task.title)
        .chars()
        // Letters, digits, and plain punctuation: browsers drop names with symbols like ⌘.
        .map(|c| if c.is_alphanumeric() || " -_.,()&'+!#@".contains(c) { c } else { ' ' })
        .collect();
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}.ics", name.chars().take(80).collect::<String>().trim_end())
}

#[uniffi::export]
impl ProjectStore {
    /// A work item as a calendar event (.ics text).
    pub fn task_event(&self, id: String, options: EventOptions) -> Result<String, CoreError> {
        let task = self.task(id)?;
        let key = self.projects(true)?.into_iter().find(|p| p.id == task.project_id).map(|p| p.key).unwrap_or_default();
        event(&task, &key, &options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task() -> TaskItem {
        serde_json::from_value(serde_json::json!({
            "id": "t1", "project_id": "p1", "number": 12, "title": "Launch, the site; finally",
            "notes": "Check DNS\n- [ ] backups", "status": "todo", "priority": "none",
            "due_date": "2026-12-31", "sort_order": 0, "created_at": 1_700_000_000_000i64, "estimate_minutes": 90
        }))
        .unwrap()
    }

    const NOW: i64 = 1_765_000_000_000; // 2025-12-06T05:46:40Z

    #[test]
    fn an_all_day_event_on_the_due_date() {
        let ics = event(&task(), "WEB", &EventOptions { now: NOW, ..Default::default() }).unwrap();
        assert!(ics.starts_with("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n"));
        assert!(ics.contains("UID:t1@openboard\r\n"));
        assert!(ics.contains("DTSTART;VALUE=DATE:20261231\r\nDTEND;VALUE=DATE:20270101\r\n"));
        assert!(ics.contains("SUMMARY:WEB-12 Launch\\, the site\\; finally\r\n"));
        assert!(ics.contains("DESCRIPTION:Check DNS\\n- [ ] backups\r\n"));
        assert!(ics.contains("DTSTAMP:20251206T054600Z\r\n"));
        assert!(!ics.contains("VALARM"));
        assert!(ics.ends_with("END:VEVENT\r\nEND:VCALENDAR\r\n"));
    }

    #[test]
    fn a_timed_event_with_a_reminder_and_a_link() {
        let options = EventOptions {
            day: "2026-12-20".into(),
            all_day: false,
            start: "23:30".into(),
            reminder: "day".into(),
            include_id: false,
            link: "https://board.example/#t1".into(),
            now: NOW,
            ..Default::default()
        };
        let ics = event(&task(), "WEB", &options).unwrap();
        // The 90 minute estimate runs past midnight.
        assert!(ics.contains("DTSTART:20261220T233000\r\nDTEND:20261221T010000\r\n"), "{ics}");
        assert!(ics.contains("SUMMARY:Launch\\, the site\\; finally\r\n"));
        assert!(ics.contains("URL:https://board.example/#t1\r\n"));
        assert!(ics.contains("BEGIN:VALARM\r\nACTION:DISPLAY\r\n"));
        assert!(ics.contains("TRIGGER:-P1D\r\n"));
    }

    #[test]
    fn long_lines_fold_and_bad_input_is_refused() {
        let long = TaskItem { notes: "é".repeat(100), ..task() };
        let ics = event(&long, "WEB", &EventOptions { now: NOW, ..Default::default() }).unwrap();
        assert!(ics.split("\r\n").all(|l| l.len() <= 75), "{ics}");
        assert!(ics.contains("\r\n é") || ics.contains("\r\n "));

        let undated = TaskItem { due_date: None, ..task() };
        assert!(event(&undated, "WEB", &EventOptions::default()).is_err());
        let tbd = TaskItem { due_date: Some("TBD".into()), ..task() };
        assert!(event(&tbd, "WEB", &EventOptions::default()).is_err());
        assert!(
            event(&task(), "WEB", &EventOptions { all_day: false, start: "9am".into(), ..Default::default() }).is_err()
        );
        assert!(event(&task(), "WEB", &EventOptions { reminder: "soon".into(), ..Default::default() }).is_err());
        assert_eq!(file_name(&task(), "WEB"), "WEB-12 Launch, the site finally.ics");
        assert_eq!(
            file_name(&TaskItem { title: "Jump with ⌘K → fast".into(), ..task() }, "WEB"),
            "WEB-12 Jump with K fast.ics"
        );
        assert_eq!(file_name(&TaskItem { title: "a/b: c?".into(), ..task() }, "WEB"), "WEB-12 a b c.ics");
    }
}
