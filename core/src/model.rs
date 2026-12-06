use rusqlite::ToSql;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// The category of a lane. A task's status is always the status of the lane it sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Backlog,
    Todo,
    Doing,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    /// Files from before format version 3 call this "normal".
    #[serde(rename = "none", alias = "normal")]
    NoPriority,
    Low,
    Medium,
    High,
    Urgent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub archived: bool,
    pub sort_order: i64,
    pub created_at: i64,
    /// Short uppercase prefix for task ids, like `WEB` in `WEB-12`.
    #[serde(default)]
    pub key: String,
    /// SF Symbol name chosen in the app.
    #[serde(default)]
    pub icon: String,
    /// Color token chosen in the app, like `indigo`.
    #[serde(default)]
    pub color: String,
    /// Up to three `#RRGGBB` colors for the window gradient. Empty uses the project color.
    #[serde(default)]
    pub theme_colors: Vec<String>,
    /// Whether the sidebar follows the system appearance or stays light or dark for this project.
    #[serde(default)]
    pub theme_mode: ThemeMode,
    /// How strongly the theme tints the window, 0 to 100.
    #[serde(default = "default_theme_intensity")]
    pub theme_intensity: i64,
    /// Grain texture over the theme, 0 (none) to 100.
    #[serde(default)]
    pub theme_grain: i64,
}

pub const DEFAULT_THEME_INTENSITY: i64 = 50;
pub const MAX_THEME_COLORS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Light,
    Dark,
}

impl ThemeMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

impl ToSql for ThemeMode {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for ThemeMode {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Self::parse(text).ok_or_else(|| FromSqlError::Other(format!("unknown theme mode '{text}'").into()))
    }
}

/// What a sidebar pin points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum PinKind {
    Task,
    Cycle,
    Module,
}

/// A task, cycle, or module pinned to the top of its project's sidebar page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Pin {
    pub id: String,
    pub project_id: String,
    pub kind: PinKind,
    pub item_id: String,
    pub sort_order: i64,
}

/// Theme colors as stored: `#RRGGBB` in upper case, at most three.
pub(crate) fn normalized_theme_colors(colors: &[String]) -> Result<Vec<String>, CoreError> {
    if colors.len() > MAX_THEME_COLORS {
        return Err(CoreError::invalid(format!("A theme has at most {MAX_THEME_COLORS} colors.")));
    }
    colors
        .iter()
        .map(|color| {
            let color = color.trim().to_ascii_uppercase();
            let valid = color.len() == 7 && color.starts_with('#') && color[1..].chars().all(|c| c.is_ascii_hexdigit());
            if valid { Ok(color) } else { Err(CoreError::invalid(format!("'{color}' is not a #RRGGBB color."))) }
        })
        .collect()
}

fn default_theme_intensity() -> i64 {
    DEFAULT_THEME_INTENSITY
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    #[default]
    Task,
    Bug,
    Feature,
    Improvement,
}

/// A time box for a project, from `start_date` to `end_date` inclusive (both `YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Cycle {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    pub sort_order: i64,
}

/// A larger piece of work inside a project that groups tasks, like an epic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Module {
    pub id: String,
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskLabel {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub color: String,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Lane {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub status: TaskStatus,
    pub sort_order: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskItem {
    pub id: String,
    pub project_id: String,
    /// Empty in files exported before lanes existed; import then picks a lane by status.
    #[serde(default)]
    pub lane_id: String,
    /// Per-project sequence number, shown as `KEY-number`. Never reused.
    #[serde(default)]
    pub number: i64,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    pub status: TaskStatus,
    pub priority: Priority,
    /// Calendar date as `YYYY-MM-DD`, with no time zone.
    #[serde(default)]
    pub due_date: Option<String>,
    pub sort_order: i64,
    pub created_at: i64,
    #[serde(default)]
    pub completed_at: Option<i64>,
    #[serde(default)]
    pub label_ids: Vec<String>,
    #[serde(default)]
    pub kind: TaskKind,
    #[serde(default)]
    pub cycle_id: Option<String>,
    #[serde(default)]
    pub module_id: Option<String>,
    /// When the task was archived: hidden from the board, lists, and search, and kept until restored.
    #[serde(default)]
    pub archived_at: Option<i64>,
    /// How long the work item should take, in minutes.
    #[serde(default)]
    pub estimate_minutes: Option<i64>,
}

/// One change to a task, for its history: which field, from what, to what, and when. Values are the
/// text people see (lane and label names, "High", a date), so the history reads the same after the
/// things it names are renamed or deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TaskChange {
    pub task_id: String,
    pub at: i64,
    /// `created`, `title`, `notes`, `status`, `type`, `priority`, `due date`, `module`, `labels`, `cycle`.
    pub field: String,
    #[serde(default)]
    pub old_value: String,
    #[serde(default)]
    pub new_value: String,
}

/// Everything a project starts with, from the New Project form in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewProject {
    pub name: String,
    /// Empty picks a free key from the name.
    pub key: String,
    /// Empty uses the default icon.
    pub icon: String,
    /// Empty takes the next color in the rotation.
    pub color: String,
    pub theme_colors: Vec<String>,
    pub theme_mode: ThemeMode,
    pub theme_intensity: i64,
    pub theme_grain: i64,
}

impl NewProject {
    pub(crate) fn named(name: String) -> Self {
        NewProject {
            name,
            key: String::new(),
            icon: String::new(),
            color: String::new(),
            theme_colors: Vec::new(),
            theme_mode: ThemeMode::Auto,
            theme_intensity: DEFAULT_THEME_INTENSITY,
            theme_grain: 0,
        }
    }
}

pub(crate) const PROJECT_COLORS: [&str; 8] = ["indigo", "blue", "teal", "green", "orange", "pink", "purple", "red"];
pub(crate) const DEFAULT_PROJECT_ICON: &str = "folder";

/// Initials of a multi-word name, else the first three letters: "Personal Website" -> "PW", "Website" -> "WEB".
pub(crate) fn suggested_key(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let raw: String = match words.as_slice() {
        [] => String::new(),
        [word] => word.chars().take(3).collect(),
        words => words.iter().filter_map(|word| word.chars().next()).collect(),
    };
    let key: String = raw.to_ascii_uppercase().chars().take(5).collect();
    if key.starts_with(|c: char| c.is_ascii_alphabetic()) { key } else { "PRJ".to_string() }
}

pub(crate) fn normalized_key(value: &str) -> Result<String, CoreError> {
    let key = value.trim().to_ascii_uppercase();
    let valid = (1..=5).contains(&key.len())
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric());
    if valid {
        Ok(key)
    } else {
        Err(CoreError::invalid("A project key is 1 to 5 letters or digits and starts with a letter."))
    }
}

impl TaskStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Done => "done",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "backlog" => Some(Self::Backlog),
            "todo" => Some(Self::Todo),
            "doing" => Some(Self::Doing),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

impl TaskStatus {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Backlog => "Backlog",
            Self::Todo => "To Do",
            Self::Doing => "In Progress",
            Self::Done => "Done",
        }
    }
}

impl TaskItem {
    /// Moving into Done stamps the completion time; moving out of Done clears it.
    pub(crate) fn with_status(self, status: TaskStatus) -> Self {
        let completed_at = match (self.status, status) {
            (TaskStatus::Done, TaskStatus::Done) => self.completed_at,
            (_, TaskStatus::Done) => Some(crate::db::now_millis()),
            _ => None,
        };
        Self { status, completed_at, ..self }
    }
}

impl Priority {
    /// How the history shows it.
    pub(crate) fn display(self) -> &'static str {
        match self {
            Self::NoPriority => "No priority",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Urgent => "Urgent",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NoPriority => "none",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "none" => Some(Self::NoPriority),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "urgent" => Some(Self::Urgent),
            _ => None,
        }
    }
}

impl ToSql for TaskStatus {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for TaskStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Self::parse(text).ok_or_else(|| FromSqlError::Other(format!("unknown task status '{text}'").into()))
    }
}

impl ToSql for Priority {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for Priority {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Self::parse(text).ok_or_else(|| FromSqlError::Other(format!("unknown priority '{text}'").into()))
    }
}

impl TaskKind {
    pub(crate) fn display(self) -> &'static str {
        match self {
            Self::Task => "Task",
            Self::Bug => "Bug",
            Self::Feature => "Feature",
            Self::Improvement => "Improvement",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Task => "task",
            Self::Bug => "bug",
            Self::Feature => "feature",
            Self::Improvement => "improvement",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "task" => Some(Self::Task),
            "bug" => Some(Self::Bug),
            "feature" => Some(Self::Feature),
            "improvement" => Some(Self::Improvement),
            _ => None,
        }
    }
}

impl ToSql for TaskKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for TaskKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let text = value.as_str()?;
        Self::parse(text).ok_or_else(|| FromSqlError::Other(format!("unknown task type '{text}'").into()))
    }
}

pub(crate) fn validate_cycle_dates(start: &str, end: &str) -> Result<(), CoreError> {
    validate_date(start)?;
    validate_date(end)?;
    if start > end {
        return Err(CoreError::invalid("A cycle must end on or after the day it starts."));
    }
    Ok(())
}

pub(crate) fn required_text(value: &str, field: &str) -> Result<String, CoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CoreError::invalid(format!("{field} cannot be empty.")));
    }
    Ok(trimmed.to_string())
}

/// A due date that's still to be decided: not a day yet, but not "no date" either, so exports can
/// keep or leave out these work items. Sorts after every real date.
pub const TBD: &str = "TBD";

/// A due date as typed: blank is none, `tbd` in any case is [`TBD`], else a `YYYY-MM-DD` day.
pub(crate) fn normalized_due(value: Option<String>) -> Result<Option<String>, CoreError> {
    let Some(value) = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) else { return Ok(None) };
    if value.eq_ignore_ascii_case(TBD) {
        return Ok(Some(TBD.into()));
    }
    validate_date(&value)?;
    Ok(Some(value))
}

/// A `YYYY-MM-DD` day, or [`TBD`].
pub(crate) fn validate_date(value: &str) -> Result<(), CoreError> {
    if value == TBD {
        return Ok(());
    }
    let invalid = || CoreError::invalid(format!("'{value}' is not a date in YYYY-MM-DD form, or TBD."));
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes.iter().enumerate().all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shaped {
        return Err(invalid());
    }
    let year: u32 = value[0..4].parse().map_err(|_| invalid())?;
    let month: u32 = value[5..7].parse().map_err(|_| invalid())?;
    let day: u32 = value[8..10].parse().map_err(|_| invalid())?;
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return Err(invalid());
    }
    Ok(())
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_real_dates() {
        for date in ["2026-01-31", "2024-02-29", "2000-02-29", "2026-12-01"] {
            assert!(validate_date(date).is_ok(), "{date}");
        }
    }

    #[test]
    fn rejects_malformed_or_impossible_dates() {
        for date in [
            "",
            "2026-1-01",
            "2026/01/01",
            "2026-13-01",
            "2026-00-10",
            "2025-02-29",
            "1900-02-29",
            "2026-04-31",
            "abcd-ef-gh",
        ] {
            assert!(validate_date(date).is_err(), "{date}");
        }
    }

    #[test]
    fn suggests_keys_from_names() {
        assert_eq!(suggested_key("Personal Website"), "PW");
        assert_eq!(suggested_key("website"), "WEB");
        assert_eq!(suggested_key("A b c d e f g"), "ABCDE");
        assert_eq!(suggested_key("Ремонт"), "PRJ");
        assert_eq!(suggested_key("2026 plans"), "PRJ");
    }

    #[test]
    fn validates_keys() {
        assert_eq!(normalized_key(" web2 ").unwrap(), "WEB2");
        for bad in ["", "TOOLONG", "2WEB", "WE-B"] {
            assert!(normalized_key(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn trims_required_text() {
        assert_eq!(required_text("  Launch  ", "Name").unwrap(), "Launch");
        assert!(required_text("   ", "Name").is_err());
    }
}
