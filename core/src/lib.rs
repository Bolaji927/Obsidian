uniffi::setup_scaffolding!();

pub mod agent;
mod calendar;
mod calendar_export;
pub mod cli;
mod db;
mod error;
mod ics;
mod markdown;
mod model;
pub mod previous;
mod search;
mod store;
mod templates;
mod time;
mod today;
mod transfer;

pub use calendar::{CalendarDay, CalendarMonth, month as calendar_month};
pub use calendar_export::{
    CalendarExportFormat, CalendarExportOptions, CalendarSource, Paper, export as calendar_export,
};
pub use error::CoreError;
pub use ics::{EventOptions, event as task_event, file_name as event_file_name};
pub use markdown::{DETAILS as MARKDOWN_DETAILS, MarkdownOptions, MarkdownPreset};
pub use model::{
    Cycle, Lane, Module, NewProject, Pin, PinKind, Priority, Project, TBD, TaskChange, TaskItem, TaskKind, TaskLabel,
    TaskStatus, ThemeMode,
};
pub use search::SearchResults;
pub use store::ProjectStore;
pub use templates::{Template, TemplateKind, TemplateLabel, TemplateLane, TemplateModule, TemplateTask};
pub use time::{
    TaskTime, TimeEntry, TimesheetFormat, TimesheetGroup, TimesheetOptions, TimesheetSource, format_minutes, local_day,
    parse_minutes, range_days as timesheet_range, task_totals, timesheet,
};
pub use today::{
    Reminder, ReminderKind, ReminderSettings, TodayEntry, TodayPlan, WeeklyReview, add_days, compose as compose_today,
    reminder as today_reminder, weekday, weekly_review,
};
pub use transfer::{ImportMode, ImportSummary};

/// The `openboard` command, for the app's executable when it starts under that name.
#[uniffi::export]
pub fn run_command_line(arguments: Vec<String>) -> i32 {
    cli::run(arguments)
}
