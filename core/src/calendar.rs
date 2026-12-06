//! The calendar: a month of due dates, Monday first, with the TBD and undated work items beside it.
//!
//! `month` is a pure function of the work items, so the desktop app's copy of a server's data gives
//! the same calendar as the store. Moving a work item to a day is an ordinary due-date change.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::CoreError;
use crate::markdown::{day, days_from_civil};
use crate::model::{Priority, TBD, TaskItem, TaskStatus};
use crate::store::ProjectStore;

/// One day on the calendar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct CalendarDay {
    /// `YYYY-MM-DD`.
    pub day: String,
    /// The day of the month, 1 to 31.
    pub date: u32,
    /// In the month shown, not a day of the weeks before or after it.
    pub in_month: bool,
    pub today: bool,
    /// Work items due that day: open ones first, by priority, then done ones.
    pub tasks: Vec<TaskItem>,
}

/// A month of due dates.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct CalendarMonth {
    /// `YYYY-MM`.
    pub month: String,
    /// `December 2026`.
    pub title: String,
    pub previous: String,
    pub next: String,
    /// Whole weeks, Monday to Sunday, from the week holding the 1st to the week holding the last day.
    pub days: Vec<CalendarDay>,
    /// Open work items with a TBD due date.
    pub tbd: Vec<TaskItem>,
    /// Open work items with no due date.
    pub undated: Vec<TaskItem>,
}

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `(year, month)` from `YYYY-MM` (or a whole day, `YYYY-MM-DD`).
fn parse_month(text: &str) -> Option<(i64, u32)> {
    let text = text.trim();
    let (year, month) = text.get(..7)?.split_once('-')?;
    let year: i64 = year.parse().ok().filter(|y| (1..=9999).contains(y))?;
    let month: u32 = month.parse().ok().filter(|m| (1..=12).contains(m))?;
    (year.to_string().len() == 4).then_some((year, month))
}

fn first_of(year: i64, month: u32) -> String {
    format!("{year:04}-{month:02}-01")
}

fn shift(year: i64, month: u32, by: i32) -> (i64, u32) {
    let index = year * 12 + i64::from(month) - 1 + i64::from(by);
    (index.div_euclid(12), (index.rem_euclid(12) + 1) as u32)
}

fn rank(priority: Priority) -> u8 {
    match priority {
        Priority::Urgent => 0,
        Priority::High => 1,
        Priority::Medium => 2,
        Priority::Low => 3,
        Priority::NoPriority => 4,
    }
}

/// The month holding `month` (`YYYY-MM`), from these work items. Archived ones are left out; done
/// ones show on their day when `include_done`, and never in the TBD or undated lists.
pub fn month(month: &str, today: &str, tasks: &[TaskItem], include_done: bool) -> Result<CalendarMonth, CoreError> {
    let (year, number) = parse_month(month)
        .ok_or_else(|| CoreError::invalid(format!("'{}' is not a month in YYYY-MM form.", month.trim())))?;
    let first = days_from_civil(&first_of(year, number)).unwrap_or_default();
    let (next_year, next_month) = shift(year, number, 1);
    let last = days_from_civil(&first_of(next_year, next_month)).unwrap_or_default() - 1;
    let monday = |d: i64| d - (d + 3).rem_euclid(7);
    let start = monday(first);
    let end = monday(last) + 6;

    let live: Vec<&TaskItem> =
        tasks.iter().filter(|t| t.archived_at.is_none() && (include_done || t.status != TaskStatus::Done)).collect();
    let mut by_day: HashMap<i64, Vec<TaskItem>> = HashMap::new();
    let (mut tbd, mut undated) = (vec![], vec![]);
    for task in live {
        match task.due_date.as_deref() {
            Some(TBD) if task.status != TaskStatus::Done => tbd.push(task.clone()),
            None if task.status != TaskStatus::Done => undated.push(task.clone()),
            Some(due) => {
                if let Some(d) = days_from_civil(due).filter(|d| (start..=end).contains(d)) {
                    by_day.entry(d).or_default().push(task.clone());
                }
            }
            None => {}
        }
    }
    let order = |t: &TaskItem| (t.status == TaskStatus::Done, rank(t.priority), t.created_at);
    let days = (start..=end)
        .map(|d| {
            let text = day(d * 86_400_000, 0);
            let mut tasks = by_day.remove(&d).unwrap_or_default();
            tasks.sort_by_key(order);
            CalendarDay {
                date: text[8..].parse().unwrap_or(1),
                in_month: (first..=last).contains(&d),
                today: text == today,
                day: text,
                tasks,
            }
        })
        .collect();
    tbd.sort_by_key(order);
    undated.sort_by_key(order);
    let (py, pm) = shift(year, number, -1);
    Ok(CalendarMonth {
        month: format!("{year:04}-{number:02}"),
        title: format!("{} {year}", MONTH_NAMES[number as usize - 1]),
        previous: format!("{py:04}-{pm:02}"),
        next: format!("{next_year:04}-{next_month:02}"),
        days,
        tbd,
        undated,
    })
}

#[uniffi::export]
impl ProjectStore {
    /// A month of due dates for one project, or every active project when `project_id` is empty.
    /// `today` marks a day (`YYYY-MM-DD`); empty uses today in UTC.
    pub fn calendar(
        &self,
        project_id: String,
        month: String,
        today: String,
        include_done: bool,
    ) -> Result<CalendarMonth, CoreError> {
        let connection = self.connection();
        let tasks = if project_id.is_empty() {
            let archived: Vec<String> =
                db::projects(&connection, true)?.into_iter().filter(|p| p.archived).map(|p| p.id).collect();
            db::all_tasks(&connection)?.into_iter().filter(|t| !archived.contains(&t.project_id)).collect()
        } else {
            db::tasks_in_project(&connection, &project_id)?
        };
        let today = if today.is_empty() { crate::markdown::today_utc() } else { today };
        self::month(&month, &today, &tasks, include_done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, due: Option<&str>, priority: Priority, status: TaskStatus) -> TaskItem {
        TaskItem {
            id: id.into(),
            project_id: "p".into(),
            lane_id: "l".into(),
            number: 1,
            title: id.into(),
            notes: String::new(),
            status,
            priority,
            due_date: due.map(str::to_string),
            sort_order: 0,
            created_at: 0,
            completed_at: None,
            label_ids: vec![],
            kind: Default::default(),
            cycle_id: None,
            module_id: None,
            archived_at: None,
            estimate_minutes: None,
        }
    }

    #[test]
    fn a_month_is_whole_weeks_from_monday() {
        let december = month("2026-12", "2026-12-07", &[], true).unwrap();
        assert_eq!(december.title, "December 2026");
        assert_eq!(december.previous, "2026-11");
        assert_eq!(december.next, "2027-01");
        // Dec 1 2026 is a Tuesday, Dec 31 a Thursday: Nov 30 to Jan 3, five weeks.
        assert_eq!(december.days.len(), 35);
        assert_eq!(december.days[0].day, "2026-11-30");
        assert!(!december.days[0].in_month);
        assert_eq!(december.days[1].date, 1);
        assert!(december.days[1].in_month);
        assert_eq!(december.days.last().unwrap().day, "2027-01-03");
        assert!(december.days.iter().find(|d| d.day == "2026-12-07").unwrap().today);
        assert_eq!(december.days.iter().filter(|d| d.today).count(), 1);
        // February 2027 starts on a Monday and has four weeks exactly.
        assert_eq!(month("2027-02-14", "", &[], true).unwrap().days.len(), 28);
        assert_eq!(month("2027-01", "", &[], true).unwrap().previous, "2026-12");
        for bad in ["", "2026", "2026-13", "December", "26-12"] {
            assert!(month(bad, "", &[], true).is_err(), "{bad}");
        }
    }

    #[test]
    fn work_items_land_on_their_days() {
        let tasks = vec![
            item("low", Some("2026-12-07"), Priority::Low, TaskStatus::Todo),
            item("urgent", Some("2026-12-07"), Priority::Urgent, TaskStatus::Todo),
            item("finished", Some("2026-12-07"), Priority::Urgent, TaskStatus::Done),
            item("spill", Some("2027-01-02"), Priority::Low, TaskStatus::Todo),
            item("far", Some("2027-03-01"), Priority::Low, TaskStatus::Todo),
            item("someday", Some(TBD), Priority::Low, TaskStatus::Todo),
            item("open", None, Priority::High, TaskStatus::Doing),
            item("done-undated", None, Priority::High, TaskStatus::Done),
            TaskItem { archived_at: Some(1), ..item("archived", Some("2026-12-07"), Priority::High, TaskStatus::Todo) },
        ];
        let december = month("2026-12", "", &tasks, true).unwrap();
        let ids = |d: &CalendarDay| d.tasks.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let monday = december.days.iter().find(|d| d.day == "2026-12-07").unwrap();
        assert_eq!(ids(monday), ["urgent", "low", "finished"]);
        // The days of January on the last row show their items too.
        assert_eq!(ids(december.days.iter().find(|d| d.day == "2027-01-02").unwrap()), ["spill"]);
        assert!(december.days.iter().all(|d| !ids(d).contains(&"far".to_string())));
        assert_eq!(december.tbd.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["someday"]);
        assert_eq!(december.undated.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["open"]);

        let open_only = month("2026-12", "", &tasks, false).unwrap();
        assert_eq!(ids(open_only.days.iter().find(|d| d.day == "2026-12-07").unwrap()), ["urgent", "low"]);
    }

    #[test]
    fn the_store_gives_a_project_or_every_project() {
        let store = ProjectStore::open(":memory:".into()).unwrap();
        let web = store.create_project("Website".into()).unwrap();
        let blog = store.create_project("Blog".into()).unwrap();
        for (project, title) in [(&web, "Header"), (&blog, "Post")] {
            let lane = store.lanes(project.id.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
            let task = store.create_task(lane.id, title.into(), false).unwrap();
            store.update_task(TaskItem { due_date: Some("2026-12-10".into()), ..task }).unwrap();
        }
        let count = |project: &str| {
            let month = store.calendar(project.into(), "2026-12".into(), "".into(), true).unwrap();
            month.days.iter().map(|d| d.tasks.len()).sum::<usize>()
        };
        assert_eq!(count(&web.id), 1);
        assert_eq!(count(""), 2);
        store.set_project_archived(blog.id, true).unwrap();
        assert_eq!(count(""), 1);
    }
}
