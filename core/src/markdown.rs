//! A board as a Markdown file: its work items grouped by module, with the details the person
//! picked.
//!
//! The file opens with the project's name (a level 1 heading). Each module is a level 2 heading,
//! in the board's module order, followed by its description and its work items in board order (by
//! lane, then position). Work items in no module come last, under "No module" ("Work items" when
//! the board has no modules).
//!
//! A work item is either a section (a level 3 heading, a line of details, then its notes) or, with
//! `checklist`, one checklist line (`- [x]` when done) with its details after the title and its
//! notes indented below. Headings inside notes move down a level or more, so they nest under the
//! work item instead of breaking the outline.

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::model::{Lane, Module, Priority, Project, TaskItem, TaskLabel, TaskStatus};
use crate::store::ProjectStore;

/// What goes into the file. Each detail can be left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct MarkdownOptions {
    /// Ids like `WEB-12` before titles.
    pub ids: bool,
    /// The lane each work item is in.
    pub lane: bool,
    pub priority: bool,
    /// Task, Bug, Feature, or Improvement.
    pub kind: bool,
    pub labels: bool,
    pub due: bool,
    pub notes: bool,
    /// The day each work item was made.
    pub created: bool,
    /// The day each done work item was finished.
    pub completed: bool,
    /// A line under the title: how many work items and modules, and `today` when given.
    pub summary: bool,
    /// The project's own notes, under the title.
    pub board_notes: bool,
    pub module_descriptions: bool,
    /// Work items in Done lanes.
    pub include_done: bool,
    /// Archived work items, marked as archived.
    pub include_archived: bool,
    /// One checklist line per work item instead of a section each.
    pub checklist: bool,
    /// The day of the export (`YYYY-MM-DD`) for the summary line; empty leaves it out.
    pub today: String,
    /// The reader's time zone, for the created and completed days.
    pub utc_offset_minutes: i32,
}

impl Default for MarkdownOptions {
    fn default() -> Self {
        Self {
            ids: true,
            lane: true,
            priority: true,
            kind: true,
            labels: true,
            due: true,
            notes: true,
            created: false,
            completed: false,
            summary: true,
            board_notes: true,
            module_descriptions: true,
            include_done: true,
            include_archived: false,
            checklist: false,
            today: String::new(),
            utc_offset_minutes: 0,
        }
    }
}

/// The details by name, as the command, agents, and the apps' check boxes call them: the name, what
/// a check box says, and whether it's on unless turned off.
pub const DETAILS: &[(&str, &str, bool)] = &[
    ("id", "Ids", true),
    ("lane", "Lane", true),
    ("priority", "Priority", true),
    ("type", "Type", true),
    ("labels", "Labels", true),
    ("due", "Due date", true),
    ("notes", "Notes", true),
    ("created", "Created", false),
    ("completed", "Completed", false),
    ("summary", "Summary line", true),
    ("board_notes", "Board notes", true),
    ("descriptions", "Module descriptions", true),
];

impl MarkdownOptions {
    /// Only the named details (see [`DETAILS`]); `all` turns on every one. Unknown names are
    /// refused with the list of real ones.
    pub fn with_details(mut self, names: &[String]) -> Result<Self, CoreError> {
        let all = names.iter().any(|name| name.trim().eq_ignore_ascii_case("all"));
        for (name, _, _) in DETAILS {
            self.set(name, all);
        }
        for name in names.iter().map(|name| name.trim().to_ascii_lowercase()) {
            if name == "all" || name.is_empty() {
                continue;
            }
            let name = match name.as_str() {
                "ids" => "id",
                "kind" | "types" => "type",
                "status" => "lane",
                "description" | "module_descriptions" => "descriptions",
                other => other,
            };
            if !self.set(name, true) {
                let known: Vec<&str> = DETAILS.iter().map(|(name, _, _)| *name).collect();
                return Err(CoreError::invalid(format!("No detail '{name}'. Details: {}, or all.", known.join(", "))));
            }
        }
        Ok(self)
    }

    fn set(&mut self, name: &str, on: bool) -> bool {
        let field = match name {
            "id" => &mut self.ids,
            "lane" => &mut self.lane,
            "priority" => &mut self.priority,
            "type" => &mut self.kind,
            "labels" => &mut self.labels,
            "due" => &mut self.due,
            "notes" => &mut self.notes,
            "created" => &mut self.created,
            "completed" => &mut self.completed,
            "summary" => &mut self.summary,
            "board_notes" => &mut self.board_notes,
            "descriptions" => &mut self.module_descriptions,
            _ => return false,
        };
        *field = on;
        true
    }
}

#[uniffi::export]
impl ProjectStore {
    /// The project's board as Markdown, grouped by module. See [`MarkdownOptions`].
    pub fn export_project_markdown(&self, project_id: String, options: MarkdownOptions) -> Result<String, CoreError> {
        let project = self
            .projects(true)?
            .into_iter()
            .find(|project| project.id == project_id)
            .ok_or_else(|| CoreError::not_found(&project_id))?;
        let mut tasks = self.tasks(project_id.clone())?;
        if options.include_archived {
            tasks.extend(self.archived_tasks(project_id.clone())?);
        }
        let board = Board {
            lanes: self.lanes(project_id.clone())?,
            labels: self.labels(project_id.clone())?,
            modules: self.modules(project_id)?,
            project,
        };
        Ok(board.markdown(tasks, &options))
    }
}

struct Board {
    project: Project,
    lanes: Vec<Lane>,
    labels: Vec<TaskLabel>,
    modules: Vec<Module>,
}

impl Board {
    fn markdown(&self, mut tasks: Vec<TaskItem>, options: &MarkdownOptions) -> String {
        tasks.retain(|task| options.include_done || task.status != TaskStatus::Done);
        let lane_order = |task: &TaskItem| self.lanes.iter().position(|lane| lane.id == task.lane_id);
        tasks.sort_by_key(|task| (lane_order(task).unwrap_or(usize::MAX), task.sort_order, task.number));

        let mut out = format!("# {}\n", one_line(&self.project.name));
        if options.summary {
            let mut parts = vec![plural(tasks.len(), "work item")];
            if !self.modules.is_empty() {
                parts.push(plural(self.modules.len(), "module"));
            }
            if !options.today.is_empty() {
                parts.push(format!("exported {}", options.today));
            }
            out.push_str(&format!("\n{}\n", capitalized(&parts.join(" · "))));
        }
        if options.board_notes && !self.project.notes.trim().is_empty() {
            out.push_str(&format!("\n{}\n", shifted_headings(self.project.notes.trim(), 1)));
        }

        let mut groups: Vec<(String, &str, Vec<&TaskItem>)> = self
            .modules
            .iter()
            .map(|module| {
                let items = tasks.iter().filter(|task| task.module_id.as_deref() == Some(module.id.as_str())).collect();
                (module.name.clone(), module.description.as_str(), items)
            })
            .collect();
        let loose: Vec<&TaskItem> = tasks
            .iter()
            .filter(|task| task.module_id.as_ref().is_none_or(|id| !self.modules.iter().any(|m| &m.id == id)))
            .collect();
        if !loose.is_empty() || self.modules.is_empty() {
            let title = if self.modules.is_empty() { "Work items" } else { "No module" };
            groups.push((title.to_string(), "", loose));
        }

        for (name, description, items) in groups {
            out.push_str(&format!("\n## {}\n", one_line(&name)));
            if options.module_descriptions && !description.trim().is_empty() {
                out.push_str(&format!("\n{}\n", shifted_headings(description.trim(), 2)));
            }
            if items.is_empty() {
                out.push_str("\n_No work items._\n");
                continue;
            }
            if options.checklist {
                out.push('\n');
                for task in items {
                    out.push_str(&self.checklist_item(task, options));
                }
            } else {
                for task in items {
                    out.push_str(&self.section(task, options));
                }
            }
        }
        out
    }

    fn title(&self, task: &TaskItem, options: &MarkdownOptions) -> String {
        let mut title = one_line(&task.title);
        if options.ids {
            title = if options.checklist {
                format!("**{}-{}** {title}", self.project.key, task.number)
            } else {
                format!("{}-{} · {title}", self.project.key, task.number)
            };
        }
        if task.archived_at.is_some() {
            title.push_str(" _(archived)_");
        }
        title
    }

    /// The chosen details that have a value, as (name, value).
    fn details(&self, task: &TaskItem, options: &MarkdownOptions) -> Vec<(&'static str, String)> {
        let mut details = vec![];
        if options.lane {
            let lane = self.lanes.iter().find(|lane| lane.id == task.lane_id);
            details.push(("Lane", lane.map(|lane| lane.name.clone()).unwrap_or_else(|| task.status.label().into())));
        }
        if options.priority && task.priority != Priority::NoPriority {
            details.push(("Priority", task.priority.display().into()));
        }
        if options.kind {
            details.push(("Type", task.kind.display().into()));
        }
        if options.labels {
            let names: Vec<&str> = task
                .label_ids
                .iter()
                .filter_map(|id| self.labels.iter().find(|label| &label.id == id))
                .map(|label| label.name.as_str())
                .collect();
            if !names.is_empty() {
                details.push(("Labels", names.join(", ")));
            }
        }
        if options.due
            && let Some(due) = task.due_date.as_ref().filter(|due| !due.is_empty())
        {
            details.push(("Due", due.clone()));
        }
        if options.created {
            details.push(("Created", day(task.created_at, options.utc_offset_minutes)));
        }
        if options.completed
            && let Some(at) = task.completed_at
        {
            details.push(("Completed", day(at, options.utc_offset_minutes)));
        }
        details
    }

    fn section(&self, task: &TaskItem, options: &MarkdownOptions) -> String {
        let mut out = format!("\n### {}\n", self.title(task, options));
        let details = self.details(task, options);
        if !details.is_empty() {
            let line: Vec<String> = details.iter().map(|(name, value)| format!("**{name}:** {value}")).collect();
            out.push_str(&format!("\n{}\n", line.join(" · ")));
        }
        if options.notes && !task.notes.trim().is_empty() {
            out.push_str(&format!("\n{}\n", shifted_headings(task.notes.trim(), 3)));
        }
        out
    }

    fn checklist_item(&self, task: &TaskItem, options: &MarkdownOptions) -> String {
        let check = if task.status == TaskStatus::Done { "x" } else { " " };
        let mut line = format!("- [{check}] {}", self.title(task, options));
        let details = self.details(task, options);
        if !details.is_empty() {
            let values: Vec<String> = details
                .iter()
                .map(|(name, value)| match *name {
                    "Due" | "Created" | "Completed" => format!("{name} {value}"),
                    _ => value.clone(),
                })
                .collect();
            line.push_str(&format!(" — {}", values.join(" · ")));
        }
        line.push('\n');
        if options.notes && !task.notes.trim().is_empty() {
            // Indented under the item, with a blank line before, so it stays part of the item.
            line.push('\n');
            for note in shifted_headings(task.notes.trim(), 3).lines() {
                if note.is_empty() {
                    line.push('\n');
                } else {
                    line.push_str(&format!("  {note}\n"));
                }
            }
            line.push('\n');
        }
        line
    }
}

/// Moves Markdown headings down `by` levels (to at most level 6), leaving code blocks alone.
fn shifted_headings(text: &str, by: usize) -> String {
    let mut fence: Option<String> = None;
    let mut lines = vec![];
    for line in text.lines() {
        let trimmed = line.trim_start();
        let marker: String = trimmed.chars().take_while(|c| *c == '`' || *c == '~').collect();
        if marker.len() >= 3 && marker.chars().all(|c| c == marker.chars().next().unwrap_or('`')) {
            match &fence {
                Some(open) if marker.starts_with(open.as_str()) && trimmed.trim() == marker => fence = None,
                None => fence = Some(marker),
                _ => {}
            }
            lines.push(line.to_string());
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        let is_heading = fence.is_none()
            && (1..=6).contains(&hashes)
            && trimmed[hashes..].chars().next().is_none_or(|c| c == ' ' || c == '\t');
        if is_heading {
            let level = (hashes + by).min(6);
            lines.push(format!("{}{}", "#".repeat(level), &trimmed[hashes..]));
        } else {
            lines.push(line.to_string());
        }
    }
    lines.join("\n")
}

/// Titles and names stay on their heading's line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 { format!("1 {word}") } else { format!("{count} {word}s") }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `YYYY-MM-DD` for a time in milliseconds, in the reader's time zone.
pub(crate) fn day(millis: i64, utc_offset_minutes: i32) -> String {
    let days = (millis + i64::from(utc_offset_minutes) * 60_000).div_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Today, `YYYY-MM-DD`, in UTC: for the command and agents, which don't know the reader's zone.
pub(crate) fn today_utc() -> String {
    day(crate::db::now_millis(), 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Priority, TaskKind};
    use std::sync::Arc;

    fn store() -> Arc<ProjectStore> {
        let path = std::env::temp_dir().join(format!("openboard-markdown-{}.sqlite", crate::db::new_id()));
        ProjectStore::open(path.to_string_lossy().into_owned()).unwrap()
    }

    /// A board with two modules (one empty), a loose item, a done item, and an archived one.
    fn board(store: &ProjectStore) -> Project {
        let project = store.create_project("Launch site".into()).unwrap();
        let project = store.update_project(Project { notes: "Ship it by **Friday**.".into(), ..project }).unwrap();
        let lanes = store.lanes(project.id.clone()).unwrap();
        let lane = |status: TaskStatus| lanes.iter().find(|lane| lane.status == status).unwrap().id.clone();
        let design = store.create_module(project.id.clone(), "Design".into(), "Look and feel".into()).unwrap();
        store.create_module(project.id.clone(), "Later".into(), String::new()).unwrap();
        let bug = store.create_label(project.id.clone(), "Bug".into(), "red".into()).unwrap();

        let header = store.create_task(lane(TaskStatus::Doing), "Fix the header".into(), false).unwrap();
        let header = store
            .update_task(TaskItem {
                notes: "# Steps\n- [ ] measure\n\n```md\n# not a heading\n```".into(),
                priority: Priority::High,
                kind: TaskKind::Bug,
                due_date: Some("2026-12-01".into()),
                module_id: Some(design.id.clone()),
                ..header
            })
            .unwrap();
        store.set_task_labels(header.id, vec![bug.id]).unwrap();
        let logo = store.create_task(lane(TaskStatus::Todo), "Draw the logo".into(), false).unwrap();
        store.update_task(TaskItem { module_id: Some(design.id.clone()), ..logo }).unwrap();
        let done = store.create_task(lane(TaskStatus::Todo), "Pick fonts".into(), false).unwrap();
        store.update_task(TaskItem { module_id: Some(design.id), ..done.clone() }).unwrap();
        store.set_task_status(done.id, TaskStatus::Done).unwrap();
        store.create_task(lane(TaskStatus::Backlog), "Write the about page".into(), false).unwrap();
        let old = store.create_task(lane(TaskStatus::Todo), "Old idea".into(), false).unwrap();
        store.archive_task(old.id).unwrap();
        project
    }

    #[test]
    fn a_board_becomes_markdown_grouped_by_module_in_board_order() {
        let store = store();
        let project = board(&store);
        let options = MarkdownOptions { today: "2026-12-06".into(), ..MarkdownOptions::default() };
        let text = store.export_project_markdown(project.id, options).unwrap();
        let key = &project.key;
        let expected = format!(
            "# Launch site\n\n4 work items · 2 modules · exported 2026-12-06\n\nShip it by **Friday**.\n\n\
             ## Design\n\nLook and feel\n\n\
             ### {key}-2 · Draw the logo\n\n**Lane:** To Do · **Type:** Task\n\n\
             ### {key}-1 · Fix the header\n\n**Lane:** In Progress · **Priority:** High · **Type:** Bug · **Labels:** Bug · **Due:** 2026-12-01\n\n\
             #### Steps\n- [ ] measure\n\n```md\n# not a heading\n```\n\n\
             ### {key}-3 · Pick fonts\n\n**Lane:** Done · **Type:** Task\n\n\
             ## Later\n\n_No work items._\n\n\
             ## No module\n\n### {key}-4 · Write the about page\n\n**Lane:** Backlog · **Type:** Task\n"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn details_left_out_and_the_checklist_layout() {
        let store = store();
        let project = board(&store);
        let options = MarkdownOptions {
            include_done: false,
            include_archived: true,
            checklist: true,
            ..MarkdownOptions::default().with_details(&["id".into(), "due".into(), "notes".into()]).unwrap()
        };
        let text = store.export_project_markdown(project.id.clone(), options).unwrap();
        let key = &project.key;
        assert!(!text.contains("Pick fonts"), "done items are left out");
        assert!(!text.contains("Ship it"), "board notes are left out");
        assert!(!text.contains("work items ·"), "no summary line");
        assert!(!text.contains("Look and feel"), "no module descriptions");
        assert!(!text.contains("Lane") && !text.contains("In Progress"));
        assert!(text.contains(&format!(
            "- [ ] **{key}-1** Fix the header — Due 2026-12-01\n\n  #### Steps\n  - [ ] measure\n"
        )));
        assert!(text.contains(&format!("- [ ] **{key}-5** Old idea _(archived)_\n")));

        let all = MarkdownOptions { checklist: true, ..MarkdownOptions::default() };
        let text = store.export_project_markdown(project.id.clone(), all).unwrap();
        assert!(text.contains(&format!("- [x] **{key}-3** Pick fonts — Done · Task\n")));
        assert!(!text.contains("Old idea"), "archived items stay out unless asked for");

        let bare = MarkdownOptions { checklist: false, ..MarkdownOptions::default().with_details(&[]).unwrap() };
        let text = store.export_project_markdown(project.id, bare).unwrap();
        assert!(text.contains("\n### Fix the header\n\n### Pick fonts\n"), "titles only: {text}");
    }

    #[test]
    fn details_are_named_and_unknown_names_are_refused() {
        let options = MarkdownOptions::default().with_details(&["all".into()]).unwrap();
        assert!(options.created && options.completed && options.ids && options.module_descriptions);
        let options = MarkdownOptions::default().with_details(&["Status".into(), "kind".into()]).unwrap();
        assert!(options.lane && options.kind && !options.ids && !options.notes);
        let error = MarkdownOptions::default().with_details(&["colour".into()]).unwrap_err().to_string();
        assert!(error.contains("No detail 'colour'") && error.contains("descriptions"), "{error}");
        assert_eq!(DETAILS.iter().filter(|(_, _, on)| !on).count(), 2);
    }

    #[test]
    fn days_follow_the_readers_time_zone() {
        // 2026-12-06 23:30 UTC.
        let at = 1_796_599_800_000;
        assert_eq!(day(at, 0), "2026-12-06");
        assert_eq!(day(at, 60), "2026-12-07");
        assert_eq!(day(at, -300), "2026-12-06");
        assert_eq!(day(0, 0), "1970-01-01");
        assert_eq!(day(951_782_400_000, 0), "2000-02-29");
    }

    #[test]
    fn note_headings_move_down_but_code_stays() {
        let text = "# One\n####### seven\n#tag\n~~~\n# code\n~~~\n###### Six";
        assert_eq!(shifted_headings(text, 3), "#### One\n####### seven\n#tag\n~~~\n# code\n~~~\n###### Six");
    }
}
