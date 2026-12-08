//! What agents use: the `openboard` command and its MCP server (`openboard mcp`) both call `call`
//! with a tool name and JSON arguments, and get JSON back. Everything goes through `ProjectStore`, so
//! agents follow the same rules as the app and every edit lands in the task's history.
//!
//! Agents name things the way people see them: projects by key (`WEB`), tasks by id (`WEB-12`), lanes
//! by name or status ("In Progress", "doing"), labels and modules by name.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::error::CoreError;
use crate::markdown::MarkdownOptions;
use crate::model::{Lane, Module, Priority, Project, TaskItem, TaskKind, TaskLabel, TaskStatus};
use crate::store::ProjectStore;
use crate::templates::Template;
use crate::time::{TimeEntry, TimesheetFormat, TimesheetGroup, TimesheetOptions, format_minutes, parse_minutes};

const AGENTS_MD: &str = include_str!("../../AGENTS.md");
/// Where the guide ends in `AGENTS.md`; what follows is for people and agents changing OpenBoard's code.
const GUIDE_END: &str = "<!-- The app's built-in guide";

/// The guide for agents, shown by `openboard help` and sent to MCP clients when they connect: the
/// first part of `AGENTS.md`, up to its marker line.
pub fn guide() -> &'static str {
    AGENTS_MD.split(GUIDE_END).next().unwrap_or(AGENTS_MD).trim_end()
}

/// One tool: its name, what it does, and its JSON Schema, for `tools/list`.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

/// The tools MCP clients see. Deleting is left out on purpose: agents archive, which the user can undo
/// in the app. The command has `delete` with `--yes`.
pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_projects",
        description: "List the projects with their keys (WEB in WEB-12), task counts, lanes, labels, and modules.",
        schema: || json!({ "type": "object", "properties": {} }),
    },
    Tool {
        name: "list_tasks",
        description: "List a project's work items, optionally only one status or lane, label, or module. Done items are left out unless include_done is true.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "status": { "type": "string", "description": "Lane name or status: backlog, todo, doing, done" },
                    "label": { "type": "string" },
                    "module": { "type": "string" },
                    "include_done": { "type": "boolean" },
                    "archived": { "type": "boolean", "description": "List the archived work items instead" }
                },
                "required": ["project"]
            })
        },
    },
    Tool {
        name: "get_task",
        description: "Get one work item by id (WEB-12), with its notes and its change history.",
        schema: || json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
    },
    Tool {
        name: "search_tasks",
        description: "Search work items in every project. Every word must match the title, notes, id, labels, module, or project.",
        schema: || {
            json!({
                "type": "object",
                "properties": { "query": { "type": "string" }, "limit": { "type": "integer" } },
                "required": ["query"]
            })
        },
    },
    Tool {
        name: "create_task",
        description: "Create a work item. Lands in the first To Do lane unless status names another lane.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "title": { "type": "string" },
                    "notes": { "type": "string" },
                    "status": { "type": "string", "description": "Lane name or status: backlog, todo, doing, done" },
                    "priority": { "type": "string", "enum": ["none", "low", "medium", "high", "urgent"] },
                    "type": { "type": "string", "enum": ["task", "bug", "feature", "improvement"] },
                    "due": { "type": "string", "description": "YYYY-MM-DD, or TBD (to be decided)" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "module": { "type": "string" },
                    "estimate": { "type": "string", "description": "How long it should take, like 4h or 1h 30m" },
                    "top": { "type": "boolean", "description": "Put it at the top of the lane" }
                },
                "required": ["project", "title"]
            })
        },
    },
    Tool {
        name: "update_task",
        description: "Change a work item. Only the fields given change. due or module set to an empty string clears them. labels replaces all labels; add_labels and remove_labels change some. append_notes adds a paragraph to the notes.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Task id, like WEB-12" },
                    "title": { "type": "string" },
                    "notes": { "type": "string" },
                    "append_notes": { "type": "string" },
                    "status": { "type": "string", "description": "Lane name or status: backlog, todo, doing, done" },
                    "priority": { "type": "string", "enum": ["none", "low", "medium", "high", "urgent"] },
                    "type": { "type": "string", "enum": ["task", "bug", "feature", "improvement"] },
                    "due": { "type": "string", "description": "YYYY-MM-DD, TBD (to be decided), or empty to clear" },
                    "labels": { "type": "array", "items": { "type": "string" } },
                    "add_labels": { "type": "array", "items": { "type": "string" } },
                    "remove_labels": { "type": "array", "items": { "type": "string" } },
                    "module": { "type": "string", "description": "Module name, or empty to clear" },
                    "estimate": { "type": "string", "description": "Like 4h or 1h 30m, or empty to clear" }
                },
                "required": ["id"]
            })
        },
    },
    Tool {
        name: "create_module",
        description: "Create a module in a project: a group of work items, such as a feature or a release. Work items join it with create_task or update_task (module). Names are unique per project; labels can't be created by agents.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "name": { "type": "string" },
                    "description": { "type": "string" }
                },
                "required": ["project", "name"]
            })
        },
    },
    Tool {
        name: "list_templates",
        description: "List the saved templates. A board template makes a whole new project (lanes, labels, modules, work items); a module template adds one module and its work items to a board.",
        schema: || json!({ "type": "object", "properties": {} }),
    },
    Tool {
        name: "save_template",
        description: "Save a project's board as a template, or, with module, one module and its work items. Archived items are left out.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "module": { "type": "string", "description": "Save only this module (a module template)" },
                    "name": { "type": "string", "description": "Template name; defaults to the project's or module's" },
                    "description": { "type": "string" }
                },
                "required": ["project"]
            })
        },
    },
    Tool {
        name: "create_project_from_template",
        description: "Make a new project from a board template. Work items start fresh: in progress or done ones go to To Do, due dates aren't kept.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "template": { "type": "string", "description": "Template name" },
                    "name": { "type": "string", "description": "The new project's name" },
                    "key": { "type": "string", "description": "Its key, like WEB; picked from the name when left out" }
                },
                "required": ["template", "name"]
            })
        },
    },
    Tool {
        name: "add_template_to_project",
        description: "Add a module template (its module, work items, and labels) to a project's board. A board template adds all its modules. Lanes match by name, then status.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "template": { "type": "string", "description": "Template name" },
                    "project": { "type": "string", "description": "Project key, like WEB" }
                },
                "required": ["template", "project"]
            })
        },
    },
    Tool {
        name: "export_markdown",
        description: "A project's board as Markdown: its work items grouped by module, in board order, with the chosen details, layout, and filters. Returns the text; nothing is changed.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "details": {
                        "type": "array", "items": { "type": "string" },
                        "description": "Details to include: id, lane, priority, type, labels, due, notes, created, completed, summary, board_notes, descriptions, or all. Left out: all but created and completed."
                    },
                    "include_done": { "type": "boolean", "description": "Work items in Done lanes (default true)" },
                    "archived": { "type": "boolean", "description": "Also archived work items, marked as archived" },
                    "preset": { "type": "string", "description": "Start from a preset by name (Full board, Work plan, Due this week, Checklist, or a saved one); other fields change it" },
                    "layout": { "type": "string", "enum": ["sections", "checklist", "table", "work_plan"], "description": "sections (default), one checklist line each, a table per group, or work_plan task cards three to a row" },
                    "group_by": { "type": "string", "enum": ["module", "lane", "module_lane", "none"] },
                    "sort": { "type": "string", "enum": ["board", "priority", "due"] },
                    "modules": { "type": "array", "items": { "type": "string" }, "description": "Only these modules, by name; \"No module\" for work items in none" },
                    "from": { "type": "string", "description": "Due on or after YYYY-MM-DD" },
                    "to": { "type": "string", "description": "Due on or before YYYY-MM-DD" },
                    "range": { "type": "string", "enum": ["this_week", "next_week", "this_month", "next_30_days", "overdue"], "description": "A due range counted from today (UTC), instead of from and to" },
                    "no_tbd": { "type": "boolean", "description": "Leave out work items due TBD" },
                    "no_undated": { "type": "boolean", "description": "Leave out work items with no due date" },
                    "max": { "type": "integer", "description": "At most this many work items per module (or lane)" },
                    "no_progress": { "type": "boolean", "description": "No \"3 of 8 done\" by module headings" },
                    "front_matter": { "type": "boolean", "description": "YAML properties at the top, for Obsidian" },
                    "heading_level": { "type": "integer", "description": "The title's heading level, 1 to 3" },
                    "checklist": { "type": "boolean", "description": "Same as layout checklist" }
                },
                "required": ["project"]
            })
        },
    },
    Tool {
        name: "get_today",
        description: "The day's plan: work items picked for the day (done ones ticked), plus what's due that day, overdue, or still open from the last planned day and not planned yet. Use it before asking the user how their day is going.",
        schema: || json!({ "type": "object", "properties": { "day": { "type": "string", "description": "YYYY-MM-DD; today (UTC) when left out" } } }),
    },
    Tool {
        name: "plan_today",
        description: "Change a day's plan: add work items to it, take them off, or move the open ones to another day. Planning doesn't change the work items themselves.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "day": { "type": "string", "description": "YYYY-MM-DD; today (UTC) when left out" },
                    "add": { "type": "array", "items": { "type": "string" }, "description": "Work item ids to add, like WEB-12" },
                    "remove": { "type": "array", "items": { "type": "string" }, "description": "Work item ids to take off" },
                    "move_open_to": { "type": "string", "description": "YYYY-MM-DD: move the day's open planned items there (say, tomorrow)" }
                }
            })
        },
    },
    Tool {
        name: "weekly_review",
        description: "The week (Monday to Sunday) holding a day, summed up across projects: done, slipped, overdue, in progress, due next week, TBD, and how planned days went. Returns Markdown and the numbers; write a friendlier review from them when asked.",
        schema: || json!({ "type": "object", "properties": { "day": { "type": "string", "description": "YYYY-MM-DD in the week; today (UTC) when left out" } } }),
    },
    Tool {
        name: "get_calendar",
        description: "A month of due dates, Monday first: each day's work items, plus the open ones due TBD or with no due date. One project, or every project when project is left out.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB; left out for every project" },
                    "month": { "type": "string", "description": "YYYY-MM; this month (UTC) when left out" },
                    "include_done": { "type": "boolean", "description": "Done work items on their days too (default true)" }
                }
            })
        },
    },
    Tool {
        name: "start_timer",
        description: "Start tracking time on a work item now. One timer runs at a time: the one that was running stops.",
        schema: || {
            json!({
                "type": "object",
                "properties": { "id": { "type": "string", "description": "Task id, like WEB-12" }, "note": { "type": "string" } },
                "required": ["id"]
            })
        },
    },
    Tool {
        name: "stop_timer",
        description: "Stop the running timer, if any, and say what it logged.",
        schema: || json!({ "type": "object", "properties": { "note": { "type": "string", "description": "A note for the entry" } } }),
    },
    Tool {
        name: "log_time",
        description: "Log time spent on a work item by hand: a duration (ending now, or from start) or a start and an end. Times are HH:MM on day, in UTC unless utc_offset is given.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Task id, like WEB-12" },
                    "duration": { "type": "string", "description": "Like 1h 30m, 90m, 1.5h, or 1:30" },
                    "day": { "type": "string", "description": "YYYY-MM-DD; today when left out" },
                    "start": { "type": "string", "description": "HH:MM" },
                    "end": { "type": "string", "description": "HH:MM" },
                    "note": { "type": "string" },
                    "utc_offset": { "type": "string", "description": "The person's offset from UTC, like -05:00 or +01:00" }
                },
                "required": ["id"]
            })
        },
    },
    Tool {
        name: "list_time",
        description: "Time logged on a work item, or in a project between two days: each entry's day, start, end, length, and note, with totals.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Task id, like WEB-12" },
                    "project": { "type": "string", "description": "Project key, instead of id" },
                    "from": { "type": "string", "description": "YYYY-MM-DD" },
                    "to": { "type": "string", "description": "YYYY-MM-DD" },
                    "range": { "type": "string", "enum": ["today", "this_week", "last_week", "this_month", "last_month", "last_30_days"] },
                    "utc_offset": { "type": "string", "description": "Like -05:00; times are UTC otherwise" }
                }
            })
        },
    },
    Tool {
        name: "export_timesheet",
        description: "A project's timesheet between two days, as Markdown or CSV: entries grouped by work item or by module, each with its day, start, end, length, and note, with totals. Returns the text; nothing is changed.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "project": { "type": "string", "description": "Project key, like WEB" },
                    "from": { "type": "string", "description": "First day, YYYY-MM-DD" },
                    "to": { "type": "string", "description": "Last day, YYYY-MM-DD" },
                    "range": { "type": "string", "enum": ["today", "this_week", "last_week", "this_month", "last_month", "last_30_days"], "description": "Instead of from and to" },
                    "group_by": { "type": "string", "enum": ["task", "module"] },
                    "format": { "type": "string", "enum": ["markdown", "csv"] },
                    "modules": { "type": "array", "items": { "type": "string" }, "description": "Only these modules, by name; \"No module\" for work items in none" },
                    "utc_offset": { "type": "string", "description": "Like -05:00; times are UTC otherwise" }
                },
                "required": ["project"]
            })
        },
    },
    Tool {
        name: "export_calendar",
        description: "A month (or up to 12) of due dates to print or keep: `page` is an SVG page per month (a wall calendar, landscape A4 by default); `grid` is Markdown with a table per month that reads as a calendar in Obsidian; `agenda` is Markdown with the days that have work items, as a checklist by week. Returns the text; nothing is changed.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "projects": { "type": "array", "items": { "type": "string" }, "description": "Project keys; every active project when left out" },
                    "month": { "type": "string", "description": "First month, YYYY-MM; this month by default" },
                    "months": { "type": "integer", "minimum": 1, "maximum": 12 },
                    "format": { "type": "string", "enum": ["page", "grid", "agenda"] },
                    "include_done": { "type": "boolean", "description": "Done work items, struck through (default true)" },
                    "tbd": { "type": "boolean", "description": "List open work items with a TBD due date (default true)" },
                    "undated": { "type": "boolean", "description": "List open work items with no due date (default false)" },
                    "show": { "type": "array", "items": { "type": "string", "enum": ["id", "project", "priority", "time"] }, "description": "What each work item shows; default id and project" },
                    "empty_days": { "type": "boolean", "description": "Agenda: days with nothing due too" },
                    "front_matter": { "type": "boolean" },
                    "heading_level": { "type": "integer", "minimum": 1, "maximum": 6 },
                    "orientation": { "type": "string", "enum": ["landscape", "portrait"] },
                    "paper": { "type": "string", "enum": ["a4", "letter"] }
                }
            })
        },
    },
    Tool {
        name: "export_event",
        description: "One work item as a calendar event (.ics), to add to a work calendar like Outlook, Google, or Apple Calendar: all day on its due date by default, or at a start time for a length (the estimate, or an hour). Returns the file's text and a file name; nothing is changed. Adding the same item again updates its event in calendars that follow event ids.",
        schema: || {
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Work item id, like WEB-12" },
                    "day": { "type": "string", "description": "YYYY-MM-DD; the due date by default (needed when it's TBD or unset)" },
                    "start": { "type": "string", "description": "HH:MM in the calendar's own time zone; all day when left out" },
                    "minutes": { "type": "string", "description": "How long, like 1h 30m; the estimate or an hour by default" },
                    "reminder": { "type": "string", "enum": ["none", "start", "hour", "day"], "description": "When to remind: at the start, an hour before, or a day before" },
                    "include_id": { "type": "boolean", "description": "Start the title with the id (default true)" },
                    "link": { "type": "string", "description": "A link back to the work item, for the description" }
                },
                "required": ["id"]
            })
        },
    },
    Tool {
        name: "archive_task",
        description: "Archive a work item: it leaves the board, lists, and search but is kept, with its history, until restored. Use this instead of deleting duplicates or dropped work.",
        schema: || json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
    },
    Tool {
        name: "restore_task",
        description: "Bring an archived work item back to the board, in the lane it left.",
        schema: || json!({ "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] }),
    },
];

/// Runs one tool. `delete_task` is here too, for the command; MCP clients don't see it.
pub fn call(store: &Arc<ProjectStore>, tool: &str, args: &Value) -> Result<Value, CoreError> {
    let args = Args(args.as_object().cloned().unwrap_or_default());
    match tool {
        "list_projects" => list_projects(store),
        "list_tasks" => list_tasks(store, &args),
        "get_task" => get_task(store, &args),
        "search_tasks" => search_tasks(store, &args),
        "create_task" => create_task(store, &args),
        "update_task" => update_task(store, &args),
        "create_module" => create_module(store, &args),
        "list_templates" => list_templates(store),
        "save_template" => save_template(store, &args),
        "create_project_from_template" => create_project_from_template(store, &args),
        "add_template_to_project" => add_template_to_project(store, &args),
        "export_markdown" => export_markdown(store, &args),
        "get_today" => get_today(store, &args),
        "plan_today" => plan_today(store, &args),
        "weekly_review" => weekly_review(store, &args),
        "get_calendar" => get_calendar(store, &args),
        "start_timer" => start_timer(store, &args),
        "stop_timer" => stop_timer(store, &args),
        "log_time" => log_time(store, &args),
        "list_time" => list_time(store, &args),
        "export_timesheet" => export_timesheet(store, &args),
        "export_calendar" => export_calendar(store, &args),
        "export_event" => export_event(store, &args),
        "archive_task" => archive_task(store, &args),
        "restore_task" => restore_task(store, &args),
        "delete_task" => delete_task(store, &args),
        other => Err(CoreError::invalid(format!("Unknown tool '{other}'."))),
    }
}

struct Args(Map<String, Value>);

impl Args {
    fn text(&self, key: &str) -> Option<String> {
        match self.0.get(key)? {
            Value::String(text) => Some(text.clone()),
            Value::Null => Some(String::new()),
            other => Some(other.to_string()),
        }
    }

    fn required(&self, key: &str) -> Result<String, CoreError> {
        self.text(key)
            .filter(|text| !text.trim().is_empty())
            .ok_or_else(|| CoreError::invalid(format!("'{key}' is required.")))
    }

    fn flag(&self, key: &str) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn list(&self, key: &str) -> Option<Vec<String>> {
        match self.0.get(key)? {
            Value::Array(items) => Some(items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()),
            Value::String(text) => {
                Some(text.split(',').map(|part| part.trim().to_string()).filter(|p| !p.is_empty()).collect())
            }
            _ => None,
        }
    }
}

/// A project with what's needed to read its tasks.
struct Context {
    project: Project,
    lanes: Vec<Lane>,
    labels: Vec<TaskLabel>,
    modules: Vec<Module>,
}

impl Context {
    fn load(store: &ProjectStore, project: Project) -> Result<Self, CoreError> {
        Ok(Context {
            lanes: store.lanes(project.id.clone())?,
            labels: store.labels(project.id.clone())?,
            modules: store.modules(project.id.clone())?,
            project,
        })
    }

    fn task_json(&self, task: &TaskItem, full: bool) -> Value {
        let lane = self.lanes.iter().find(|lane| lane.id == task.lane_id);
        let mut value = json!({
            "id": format!("{}-{}", self.project.key, task.number),
            "title": task.title,
            "status": lane.map(|lane| lane.status.as_str()).unwrap_or(task.status.as_str()),
            "lane": lane.map(|lane| lane.name.as_str()).unwrap_or(""),
            "type": task.kind.as_str(),
            "priority": task.priority.as_str(),
            "due": task.due_date,
            "labels": task.label_ids.iter()
                .filter_map(|id| self.labels.iter().find(|label| &label.id == id).map(|label| label.name.clone()))
                .collect::<Vec<_>>(),
            "module": task.module_id.as_ref()
                .and_then(|id| self.modules.iter().find(|module| &module.id == id).map(|module| module.name.clone())),
        });
        if task.archived_at.is_some() {
            value["archived"] = json!(true);
        }
        if let Some(estimate) = task.estimate_minutes {
            value["estimate"] = json!(format_minutes(estimate));
        }
        if full {
            value["project"] = json!(self.project.name);
            value["notes"] = json!(task.notes);
            value["created_at"] = json!(task.created_at);
            value["completed_at"] = json!(task.completed_at);
        } else if !task.notes.is_empty() {
            value["has_notes"] = json!(true);
        }
        value
    }

    /// A lane by name ("In Progress") or status word ("doing", "to do", "done").
    fn lane(&self, wanted: &str) -> Result<&Lane, CoreError> {
        let wanted = wanted.trim().to_lowercase();
        if let Some(lane) = self.lanes.iter().find(|lane| lane.name.to_lowercase() == wanted) {
            return Ok(lane);
        }
        let status = match wanted.replace(['-', '_'], " ").as_str() {
            "backlog" => Some(TaskStatus::Backlog),
            "todo" | "to do" => Some(TaskStatus::Todo),
            "doing" | "in progress" | "started" => Some(TaskStatus::Doing),
            "done" | "complete" | "completed" | "closed" => Some(TaskStatus::Done),
            _ => None,
        };
        status.and_then(|status| self.lanes.iter().find(|lane| lane.status == status)).ok_or_else(|| {
            let names: Vec<&str> = self.lanes.iter().map(|lane| lane.name.as_str()).collect();
            CoreError::invalid(format!("No lane '{wanted}' in {}. Lanes: {}.", self.project.key, names.join(", ")))
        })
    }

    /// For filtering: the lane with this name, or every lane with this status ("doing" is In Progress
    /// and Review).
    fn lanes_matching(&self, wanted: &str) -> Result<Vec<String>, CoreError> {
        let lane = self.lane(wanted)?;
        if lane.name.eq_ignore_ascii_case(wanted.trim()) {
            return Ok(vec![lane.id.clone()]);
        }
        Ok(self.lanes.iter().filter(|other| other.status == lane.status).map(|other| other.id.clone()).collect())
    }

    fn label_ids(&self, names: &[String]) -> Result<Vec<String>, CoreError> {
        names
            .iter()
            .map(|name| {
                self.labels
                    .iter()
                    .find(|label| label.name.eq_ignore_ascii_case(name.trim()))
                    .map(|label| label.id.clone())
                    .ok_or_else(|| {
                        let known: Vec<&str> = self.labels.iter().map(|label| label.name.as_str()).collect();
                        CoreError::invalid(format!(
                            "No label '{name}' in {}. Labels: {}.",
                            self.project.key,
                            if known.is_empty() { "none yet".to_string() } else { known.join(", ") }
                        ))
                    })
            })
            .collect()
    }

    fn module_id(&self, name: &str) -> Result<Option<String>, CoreError> {
        if name.trim().is_empty() {
            return Ok(None);
        }
        self.modules
            .iter()
            .find(|module| module.name.eq_ignore_ascii_case(name.trim()))
            .map(|module| Some(module.id.clone()))
            .ok_or_else(|| {
                let known: Vec<&str> = self.modules.iter().map(|module| module.name.as_str()).collect();
                CoreError::invalid(format!(
                    "No module '{name}' in {}. Modules: {}.",
                    self.project.key,
                    if known.is_empty() { "none yet".to_string() } else { known.join(", ") }
                ))
            })
    }
}

fn project_by_key(store: &ProjectStore, key: &str) -> Result<Project, CoreError> {
    let projects = store.projects(true)?;
    projects
        .iter()
        .find(|project| project.key.eq_ignore_ascii_case(key.trim()))
        .or_else(|| projects.iter().find(|project| project.name.eq_ignore_ascii_case(key.trim())))
        .cloned()
        .ok_or_else(|| {
            let keys: Vec<String> =
                projects.iter().filter(|p| !p.archived).map(|p| format!("{} ({})", p.key, p.name)).collect();
            let known = if keys.is_empty() { "none yet; create one in the app".to_string() } else { keys.join(", ") };
            CoreError::invalid(format!("No project '{key}'. Projects: {known}."))
        })
}

/// `WEB-12` → the project's context and the task.
fn find_task(store: &ProjectStore, id: &str) -> Result<(Context, TaskItem), CoreError> {
    let id = id.trim();
    let (key, number) = id
        .rsplit_once('-')
        .and_then(|(key, number)| number.parse::<i64>().ok().map(|number| (key, number)))
        .ok_or_else(|| CoreError::invalid(format!("'{id}' is not a task id. Ids look like WEB-12.")))?;
    let context = Context::load(store, project_by_key(store, key)?)?;
    let task = store
        .tasks(context.project.id.clone())?
        .into_iter()
        .chain(store.archived_tasks(context.project.id.clone())?)
        .find(|task| task.number == number)
        .ok_or_else(|| CoreError::invalid(format!("No task {id}.")))?;
    Ok((context, task))
}

/// The `day` argument, or today in UTC.
fn day_arg(args: &Args, key: &str) -> String {
    args.text(key).map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).unwrap_or_else(crate::markdown::today_utc)
}

/// A work item in a list: id, title, lane status, priority, due date.
fn brief(task: &TaskItem, keys: &std::collections::HashMap<String, String>) -> Value {
    json!({
        "id": format!("{}-{}", keys.get(&task.project_id).map(String::as_str).unwrap_or("?"), task.number),
        "title": task.title,
        "status": task.status.as_str(),
        "priority": task.priority.as_str(),
        "due": task.due_date,
    })
}

fn get_today(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let plan = store.today_plan(day_arg(args, "day"))?;
    let keys = store.keys_by_project()?;
    let list = |tasks: &[TaskItem]| tasks.iter().map(|t| brief(t, &keys)).collect::<Vec<_>>();
    Ok(json!({
        "day": plan.day,
        "planned": list(&plan.planned),
        "done": plan.done,
        "due_today": list(&plan.due),
        "overdue": list(&plan.overdue),
        "carried_over": list(&plan.carried),
        "carried_from": plan.carried_from,
    }))
}

fn plan_today(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let day = day_arg(args, "day");
    let mut moved = 0;
    if let Some(to) = args.text("move_open_to").filter(|t| !t.trim().is_empty()) {
        moved = store.move_open_plan(day.clone(), to.trim().to_string())?;
    }
    for id in args.list("remove").unwrap_or_default() {
        let (_, task) = find_task(store, &id)?;
        store.unplan_task(day.clone(), task.id)?;
    }
    for id in args.list("add").unwrap_or_default() {
        let (_, task) = find_task(store, &id)?;
        store.plan_task(day.clone(), task.id)?;
    }
    let mut today = get_today(store, &Args(Map::from_iter([("day".to_string(), json!(day))])))?;
    if moved > 0 {
        today["moved"] = json!(moved);
    }
    Ok(today)
}

fn weekly_review(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let review = store.weekly_review(day_arg(args, "day"), 0)?;
    let keys = store.keys_by_project()?;
    let list = |tasks: &[TaskItem]| tasks.iter().map(|t| brief(t, &keys)).collect::<Vec<_>>();
    Ok(json!({
        "week_start": review.week_start,
        "week_end": review.week_end,
        "summary": review.summary,
        "markdown": review.markdown,
        "done": list(&review.done),
        "created": review.created,
        "slipped": list(&review.slipped),
        "overdue": list(&review.overdue),
        "in_progress": list(&review.in_progress),
        "due_next_week": list(&review.next_week),
        "tbd": review.tbd,
        "planned": { "days": review.planned_days, "items": review.planned_items, "done": review.planned_done },
    }))
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// `estimate`: None when not given, Some(None) to clear, Some(Some(minutes)) to set.
fn estimate_arg(args: &Args) -> Result<Option<Option<i64>>, CoreError> {
    match args.text("estimate") {
        None => Ok(None),
        Some(text) if text.trim().is_empty() || text.trim() == "0" => Ok(Some(None)),
        Some(text) => Ok(Some(Some(parse_minutes(&text)?))),
    }
}

/// `utc_offset` as minutes east of UTC: `-05:00`, `+1`, `+0530`, or minutes like `-300`.
fn offset_arg(args: &Args) -> Result<i32, CoreError> {
    let Some(text) = args.text("utc_offset").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) else {
        return Ok(0);
    };
    let bad = || CoreError::invalid(format!("'{text}' is not a UTC offset like -05:00 or +01:00."));
    let (sign, rest) = match text.chars().next() {
        Some('-') => (-1, &text[1..]),
        Some('+') => (1, &text[1..]),
        _ => (1, text.as_str()),
    };
    let minutes = if let Some((h, m)) = rest.split_once(':') {
        h.parse::<i32>().map_err(|_| bad())? * 60 + m.parse::<i32>().map_err(|_| bad())?
    } else if rest.len() == 4 {
        rest[..2].parse::<i32>().map_err(|_| bad())? * 60 + rest[2..].parse::<i32>().map_err(|_| bad())?
    } else {
        let n: i32 = rest.parse().map_err(|_| bad())?;
        if n.abs() <= 14 { n * 60 } else { n }
    };
    if minutes.abs() > 14 * 60 {
        return Err(bad());
    }
    Ok(sign * minutes)
}

/// `HH:MM` on a day, for a reader `offset` minutes east of UTC, as milliseconds.
fn time_on(day: &str, time: &str, offset: i32) -> Result<i64, CoreError> {
    let days = crate::markdown::days_from_civil(day)
        .ok_or_else(|| CoreError::invalid(format!("'{day}' is not a day in YYYY-MM-DD form.")))?;
    let bad = || CoreError::invalid(format!("'{time}' is not a time like 09:30."));
    let (h, m) = time.trim().split_once(':').ok_or_else(bad)?;
    let (h, m): (i64, i64) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if !(0..24).contains(&h) || !(0..60).contains(&m) {
        return Err(bad());
    }
    Ok(days * 86_400_000 + (h * 60 + m - i64::from(offset)) * 60_000)
}

fn entry_json(entry: &TimeEntry, task: Option<String>, offset: i32, now: i64) -> Value {
    let clock = |millis: i64| {
        let minutes = (millis + i64::from(offset) * 60_000).div_euclid(60_000).rem_euclid(1440);
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    };
    let mut value = json!({
        "day": crate::markdown::day(entry.started_at, offset),
        "start": clock(entry.started_at),
        "end": entry.ended_at.map(clock),
        "length": format_minutes(entry.minutes(now)),
        "minutes": entry.minutes(now),
        "note": entry.note,
    });
    if entry.ended_at.is_none() {
        value["running"] = json!(true);
    }
    if let Some(task) = task {
        value["task"] = json!(task);
    }
    value
}

/// `WEB-12 Title` for a work item id (a UUID).
fn task_name(store: &ProjectStore, task_id: &str) -> Result<String, CoreError> {
    let task = store.task(task_id.to_string())?;
    let keys = store.keys_by_project()?;
    Ok(format!("{}-{} {}", keys.get(&task.project_id).map(String::as_str).unwrap_or("?"), task.number, task.title))
}

fn get_calendar(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let project = match args.text("project").filter(|p| !p.trim().is_empty()) {
        Some(key) => Some(project_by_key(store, &key)?),
        None => None,
    };
    let today = crate::markdown::today_utc();
    let month =
        args.text("month").map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).unwrap_or(today[..7].to_string());
    let include_done = args.0.get("include_done").and_then(Value::as_bool).unwrap_or(true);
    let calendar =
        store.calendar(project.as_ref().map(|p| p.id.clone()).unwrap_or_default(), month, today, include_done)?;
    let keys = store.keys_by_project()?;
    let list = |tasks: &[TaskItem]| tasks.iter().map(|t| brief(t, &keys)).collect::<Vec<_>>();
    let days: Vec<Value> = calendar
        .days
        .iter()
        .filter(|d| d.in_month && !d.tasks.is_empty())
        .map(|d| json!({ "day": d.day, "tasks": list(&d.tasks) }))
        .collect();
    Ok(json!({
        "month": calendar.month,
        "title": calendar.title,
        "project": project.map(|p| p.key),
        "days": days,
        "tbd": list(&calendar.tbd),
        "undated": list(&calendar.undated),
    }))
}

fn start_timer(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (_, task) = find_task(store, &args.required("id")?)?;
    let stopped = store.running_timer()?.filter(|e| e.task_id != task.id);
    let mut entry = store.start_timer(task.id.clone())?;
    if let Some(note) = args.text("note").filter(|n| !n.trim().is_empty()) {
        entry = store.save_time_entry(TimeEntry { note, ..entry })?;
    }
    let now = now_millis();
    let mut value = json!({ "started": entry_json(&entry, Some(task_name(store, &task.id)?), 0, now) });
    if let Some(stopped) = stopped {
        let stopped = store.task_time_entries(stopped.task_id.clone())?.into_iter().find(|e| e.id == stopped.id);
        if let Some(stopped) = stopped {
            value["stopped"] = entry_json(&stopped, Some(task_name(store, &stopped.task_id)?), 0, now);
        }
    }
    Ok(value)
}

fn stop_timer(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let Some(mut entry) = store.stop_timer()? else {
        return Ok(json!({ "stopped": null, "message": "No timer was running." }));
    };
    if let Some(note) = args.text("note").filter(|n| !n.trim().is_empty()) {
        entry = store.save_time_entry(TimeEntry { note, ..entry })?;
    }
    Ok(json!({ "stopped": entry_json(&entry, Some(task_name(store, &entry.task_id)?), 0, now_millis()) }))
}

fn log_time(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (_, task) = find_task(store, &args.required("id")?)?;
    let offset = offset_arg(args)?;
    let now = now_millis();
    let today = crate::markdown::day(now, offset);
    let day = args.text("day").map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).unwrap_or(today.clone());
    let text = |key: &str| args.text(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let (started_at, ended_at) = match (text("duration"), text("start"), text("end")) {
        (Some(duration), start, None) => {
            let minutes = parse_minutes(&duration)?;
            if minutes <= 0 {
                return Err(CoreError::invalid("Log at least a minute."));
            }
            let start = match start {
                Some(start) => time_on(&day, &start, offset)?,
                None if day == today => now - minutes * 60_000,
                None => time_on(&day, "09:00", offset)?,
            };
            (start, start + minutes * 60_000)
        }
        (None, Some(start), Some(end)) => {
            let start = time_on(&day, &start, offset)?;
            let mut end = time_on(&day, &end, offset)?;
            if end < start {
                end += 86_400_000; // past midnight
            }
            (start, end)
        }
        _ => {
            return Err(CoreError::invalid(
                "Give a duration (like 1h 30m), or a start and an end (like 09:00 and 10:30).",
            ));
        }
    };
    let entry = store.save_time_entry(TimeEntry {
        id: String::new(),
        task_id: task.id.clone(),
        started_at,
        ended_at: Some(ended_at),
        note: args.text("note").unwrap_or_default(),
    })?;
    let total: i64 = store.task_time_entries(task.id.clone())?.iter().map(|e| e.minutes(now)).sum();
    Ok(json!({
        "logged": entry_json(&entry, Some(task_name(store, &task.id)?), offset, now),
        "time_spent": format_minutes(total),
        "estimate": task.estimate_minutes.map(format_minutes),
    }))
}

/// `from` and `to`, or a named `range`, for time lists and timesheets.
fn time_range(args: &Args, offset: i32) -> Result<(String, String), CoreError> {
    let text = |key: &str| args.text(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    match text("range") {
        Some(range) => crate::time::range_days(&range, &crate::markdown::day(now_millis(), offset)),
        None => Ok((text("from").unwrap_or_default(), text("to").unwrap_or_default())),
    }
}

fn list_time(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let offset = offset_arg(args)?;
    let now = now_millis();
    let (from, to) = time_range(args, offset)?;
    let in_range = |e: &TimeEntry| {
        let day = crate::markdown::day(e.started_at, offset);
        (from.is_empty() || day >= from) && (to.is_empty() || day <= to)
    };
    let entries: Vec<TimeEntry> = match (args.text("id").filter(|i| !i.trim().is_empty()), args.text("project")) {
        (Some(id), _) => store.task_time_entries(find_task(store, &id)?.1.id)?,
        (None, Some(key)) if !key.trim().is_empty() => store.time_entries(project_by_key(store, &key)?.id)?,
        _ => return Err(CoreError::invalid("Give a work item id or a project.")),
    };
    let entries: Vec<&TimeEntry> = entries.iter().filter(|e| in_range(e)).collect();
    let mut names = std::collections::HashMap::new();
    let mut listed = vec![];
    for entry in &entries {
        if !names.contains_key(&entry.task_id) {
            names.insert(entry.task_id.clone(), task_name(store, &entry.task_id)?);
        }
        listed.push(entry_json(entry, names.get(&entry.task_id).cloned(), offset, now));
    }
    let total: i64 = entries.iter().map(|e| e.minutes(now)).sum();
    Ok(json!({ "from": from, "to": to, "total": format_minutes(total), "minutes": total, "entries": listed }))
}

fn export_timesheet(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let project = project_by_key(store, &args.required("project")?)?;
    let offset = offset_arg(args)?;
    let (from, to) = time_range(args, offset)?;
    let word = |key: &str| args.text(key).map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    let group_by = match word("group_by").as_deref() {
        None | Some("task") | Some("tasks") | Some("work_item") => TimesheetGroup::Task,
        Some("module") | Some("modules") => TimesheetGroup::Module,
        Some(other) => return Err(CoreError::invalid(format!("No grouping '{other}'. Use task or module."))),
    };
    let format = match word("format").as_deref() {
        None | Some("markdown") | Some("md") => TimesheetFormat::Markdown,
        Some("csv") => TimesheetFormat::Csv,
        Some(other) => return Err(CoreError::invalid(format!("No format '{other}'. Use markdown or csv."))),
    };
    let module_ids = match args.list("modules") {
        Some(names) => {
            let context = Context::load(store, project.clone())?;
            names
                .iter()
                .map(|name| {
                    if name.trim().eq_ignore_ascii_case("no module") {
                        Ok("none".to_string())
                    } else {
                        context.module_id(name).map(|id| id.unwrap_or_else(|| "none".into()))
                    }
                })
                .collect::<Result<Vec<_>, _>>()?
        }
        None => vec![],
    };
    let options =
        TimesheetOptions { from, to, group_by, format, utc_offset_minutes: offset, module_ids, ..Default::default() };
    let text = store.timesheet(project.id.clone(), options)?;
    Ok(
        json!({ "project": project.key, "format": if format == TimesheetFormat::Csv { "csv" } else { "markdown" }, "markdown": text }),
    )
}

fn export_event(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, task) = find_task(store, &args.required("id")?)?;
    let start = args.text("start").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let minutes = match args.0.get("minutes") {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(value) => {
            let text = value.as_str().unwrap_or("");
            parse_minutes(text)
                .map_err(|_| CoreError::invalid(format!("'{text}' isn't a length. Use 45m, 1h 30m, or 1:30.")))?
        }
    };
    let options = crate::ics::EventOptions {
        day: args.text("day").unwrap_or_default().trim().to_string(),
        all_day: start.is_none(),
        start: start.unwrap_or_else(|| "09:00".into()),
        minutes,
        reminder: args.text("reminder").map(|r| r.trim().to_ascii_lowercase()).unwrap_or_else(|| "none".into()),
        include_id: args.0.get("include_id").and_then(Value::as_bool).unwrap_or(true)
            && !args.0.get("no_id").and_then(Value::as_bool).unwrap_or(false),
        link: args.text("link").unwrap_or_default().trim().to_string(),
        now: 0,
    };
    let text = crate::ics::event(&task, &context.project.key, &options)?;
    Ok(json!({
        "id": format!("{}-{}", context.project.key, task.number),
        "name": crate::ics::file_name(&task, &context.project.key),
        "ics": text,
    }))
}

fn export_calendar(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    use crate::calendar_export::{CalendarExportFormat, CalendarExportOptions, Paper};
    let word = |key: &str| args.text(key).map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    let format = match word("format").as_deref() {
        None | Some("page") | Some("svg") => CalendarExportFormat::Page,
        Some("grid") | Some("markdown") | Some("md") => CalendarExportFormat::Grid,
        Some("agenda") | Some("list") => CalendarExportFormat::Agenda,
        Some(other) => return Err(CoreError::invalid(format!("No format '{other}'. Use page, grid, or agenda."))),
    };
    let mut project_ids = vec![];
    let mut keys = args.list("projects").unwrap_or_default();
    keys.extend(args.text("project").filter(|p| !p.trim().is_empty()));
    for key in &keys {
        project_ids.push(project_by_key(store, key)?.id);
    }
    let months = match args.0.get("months") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_str().and_then(|v| v.trim().parse().ok()))
            .filter(|n| (1..=12).contains(n))
            .ok_or_else(|| CoreError::invalid("months is a number from 1 to 12."))? as u32,
    };
    let heading_level = match args.0.get("heading_level") {
        None | Some(Value::Null) => 1,
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_str().and_then(|v| v.trim().parse().ok()))
            .filter(|n| (1..=6).contains(n))
            .ok_or_else(|| CoreError::invalid("heading_level is a number from 1 to 6."))? as u32,
    };
    let defaults = CalendarExportOptions::default();
    let boolean = |key: &str, default: bool| args.0.get(key).and_then(Value::as_bool).unwrap_or(default);
    let (mut show_id, mut show_project, mut show_priority, mut show_time) =
        (defaults.show_id, defaults.show_project, defaults.show_priority, defaults.show_time);
    if let Some(show) = args.list("show") {
        (show_id, show_project, show_priority, show_time) = (false, false, false, false);
        for item in show {
            match item.trim().to_ascii_lowercase().as_str() {
                "id" => show_id = true,
                "project" => show_project = true,
                "priority" => show_priority = true,
                "time" => show_time = true,
                other => {
                    return Err(CoreError::invalid(format!(
                        "Can't show '{other}'. Use id, project, priority, or time."
                    )));
                }
            }
        }
    }
    let landscape = match word("orientation").as_deref() {
        None | Some("landscape") => !boolean("portrait", false),
        Some("portrait") => false,
        Some(other) => return Err(CoreError::invalid(format!("No orientation '{other}'. Use landscape or portrait."))),
    };
    let paper = match word("paper").as_deref() {
        None | Some("a4") => {
            if boolean("letter", false) {
                Paper::Letter
            } else {
                Paper::A4
            }
        }
        Some("letter") => Paper::Letter,
        Some(other) => return Err(CoreError::invalid(format!("No paper '{other}'. Use a4 or letter."))),
    };
    let options = CalendarExportOptions {
        format,
        month: args.text("month").unwrap_or_default().trim().to_string(),
        months,
        project_ids,
        include_done: boolean("include_done", defaults.include_done),
        tbd: boolean("tbd", defaults.tbd) && !boolean("no_tbd", false),
        undated: boolean("undated", defaults.undated),
        show_id,
        show_project,
        show_priority,
        show_time,
        empty_days: boolean("empty_days", false),
        front_matter: boolean("front_matter", false),
        heading_level,
        landscape,
        paper,
        today: String::new(),
    };
    let today = crate::markdown::today_utc();
    let first = if options.month.is_empty() { today[..7].to_string() } else { options.month.clone() };
    let pages = store.calendar_export(options)?;
    let mut month_list = vec![];
    let mut month = first;
    for _ in 0..months {
        month_list.push(month.clone());
        month = next_month(&month);
    }
    Ok(match format {
        CalendarExportFormat::Page => json!({ "format": "page", "months": month_list, "svg": pages }),
        _ => json!({
            "format": if format == CalendarExportFormat::Grid { "grid" } else { "agenda" },
            "months": month_list,
            "markdown": pages.into_iter().next().unwrap_or_default(),
        }),
    })
}

/// The month after `YYYY-MM`.
fn next_month(month: &str) -> String {
    let year: i64 = month.get(..4).and_then(|y| y.parse().ok()).unwrap_or(2000);
    let number: i64 = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let index = year * 12 + number;
    format!("{:04}-{:02}", index.div_euclid(12), index.rem_euclid(12) + 1)
}

fn parse_priority(text: &str) -> Result<Priority, CoreError> {
    let text = text.trim().to_lowercase();
    let text = if text == "no priority" || text.is_empty() { "none".to_string() } else { text };
    Priority::parse(&text)
        .ok_or_else(|| CoreError::invalid(format!("Priority '{text}' is not one of none, low, medium, high, urgent.")))
}

fn parse_kind(text: &str) -> Result<TaskKind, CoreError> {
    let text = text.trim().to_lowercase();
    TaskKind::parse(&text)
        .ok_or_else(|| CoreError::invalid(format!("Type '{text}' is not one of task, bug, feature, improvement.")))
}

fn list_projects(store: &ProjectStore) -> Result<Value, CoreError> {
    let mut projects = Vec::new();
    for project in store.projects(false)? {
        let context = Context::load(store, project)?;
        let tasks = store.tasks(context.project.id.clone())?;
        let open = tasks.iter().filter(|task| task.status != TaskStatus::Done).count();
        projects.push(json!({
            "key": context.project.key,
            "name": context.project.name,
            "open_tasks": open,
            "done_tasks": tasks.len() - open,
            "lanes": context.lanes.iter().map(|lane| json!({ "name": lane.name, "status": lane.status.as_str() })).collect::<Vec<_>>(),
            "labels": context.labels.iter().map(|label| label.name.clone()).collect::<Vec<_>>(),
            "modules": context.modules.iter().map(|module| module.name.clone()).collect::<Vec<_>>(),
        }));
    }
    Ok(json!(projects))
}

fn list_tasks(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let context = Context::load(store, project_by_key(store, &args.required("project")?)?)?;
    let lanes = args.text("status").filter(|s| !s.is_empty()).map(|s| context.lanes_matching(&s)).transpose()?;
    // The command sends `labels` (from --label); MCP sends `label`.
    let label_names = args.text("label").filter(|s| !s.is_empty()).map(|s| vec![s]).or_else(|| args.list("labels"));
    let label = label_names.filter(|names| !names.is_empty()).map(|names| context.label_ids(&names)).transpose()?;
    let module = args.text("module").filter(|s| !s.is_empty()).map(|s| context.module_id(&s)).transpose()?.flatten();
    let include_done = args.flag("include_done")
        || lanes.as_ref().is_some_and(|ids| {
            context.lanes.iter().any(|lane| ids.contains(&lane.id) && lane.status == TaskStatus::Done)
        });
    if args.flag("archived") {
        let archived = store.archived_tasks(context.project.id.clone())?;
        return Ok(json!(archived.iter().map(|task| context.task_json(task, false)).collect::<Vec<_>>()));
    }
    // Board order: lane by lane, then each lane's order.
    let mut tasks = store.tasks(context.project.id.clone())?;
    tasks.sort_by_key(|task| {
        (context.lanes.iter().position(|lane| lane.id == task.lane_id).unwrap_or(usize::MAX), task.sort_order)
    });
    let listed: Vec<Value> = tasks
        .iter()
        .filter(|task| include_done || task.status != TaskStatus::Done)
        .filter(|task| lanes.as_ref().is_none_or(|ids| ids.contains(&task.lane_id)))
        .filter(|task| label.as_ref().is_none_or(|ids| ids.iter().all(|id| task.label_ids.contains(id))))
        .filter(|task| module.as_ref().is_none_or(|id| task.module_id.as_ref() == Some(id)))
        .map(|task| context.task_json(task, false))
        .collect();
    Ok(json!(listed))
}

fn get_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, task) = find_task(store, &args.required("id")?)?;
    let mut value = context.task_json(&task, true);
    let entries = store.task_time_entries(task.id.clone())?;
    if !entries.is_empty() {
        let now = now_millis();
        let total: i64 = entries.iter().map(|e| e.minutes(now)).sum();
        value["time_spent"] = json!(format_minutes(total));
        value["time"] = json!(entries.iter().map(|e| entry_json(e, None, 0, now)).collect::<Vec<_>>());
    }
    value["history"] = json!(
        store
            .task_history(task.id.clone())?
            .into_iter()
            .map(|change| json!({ "at": change.at, "field": change.field, "from": change.old_value, "to": change.new_value }))
            .collect::<Vec<_>>()
    );
    Ok(value)
}

fn search_tasks(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let limit = args.0.get("limit").and_then(Value::as_u64).unwrap_or(20).min(100) as u32;
    let found = store.search(args.required("query")?, limit)?;
    let projects = store.projects(false)?;
    let mut results = Vec::new();
    for task in found.tasks {
        if let Some(project) = projects.iter().find(|project| project.id == task.project_id) {
            results.push(Context::load(store, project.clone())?.task_json(&task, false));
        }
    }
    Ok(json!(results))
}

fn create_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let context = Context::load(store, project_by_key(store, &args.required("project")?)?)?;
    let lane = match args.text("status").filter(|s| !s.is_empty()) {
        Some(status) => context.lane(&status)?.clone(),
        None => context.lane("todo").or_else(|_| context.lane("backlog"))?.clone(),
    };
    // Check everything before creating, so a bad label leaves no half-made task behind.
    let labels = args.list("labels").map(|names| context.label_ids(&names)).transpose()?;
    let module = args.text("module").map(|name| context.module_id(&name)).transpose()?.flatten();
    let priority = args.text("priority").map(|p| parse_priority(&p)).transpose()?;
    let kind = args.text("type").map(|k| parse_kind(&k)).transpose()?;
    let due = crate::model::normalized_due(args.text("due"))?;
    let estimate = estimate_arg(args)?;

    let created = store.create_task(lane.id.clone(), args.required("title")?, args.flag("top"))?;
    let task = TaskItem {
        notes: args.text("notes").unwrap_or_default(),
        priority: priority.unwrap_or(created.priority),
        kind: kind.unwrap_or(created.kind),
        due_date: due,
        module_id: module,
        estimate_minutes: estimate.flatten(),
        ..created.clone()
    };
    let mut task = if task != created { store.update_task(task)? } else { task };
    if let Some(labels) = labels.filter(|labels| !labels.is_empty()) {
        task = store.set_task_labels(task.id.clone(), labels)?;
    }
    Ok(context.task_json(&task, true))
}

fn update_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, saved) = find_task(store, &args.required("id")?)?;
    let mut task = saved.clone();
    if let Some(title) = args.text("title") {
        task.title = title;
    }
    if let Some(notes) = args.text("notes") {
        task.notes = notes;
    }
    if let Some(more) = args.text("append_notes").filter(|text| !text.trim().is_empty()) {
        task.notes = if task.notes.trim().is_empty() { more } else { format!("{}\n\n{}", task.notes.trim_end(), more) };
    }
    if let Some(priority) = args.text("priority") {
        task.priority = parse_priority(&priority)?;
    }
    if let Some(kind) = args.text("type") {
        task.kind = parse_kind(&kind)?;
    }
    if let Some(due) = args.text("due") {
        task.due_date = if due.trim().is_empty() { None } else { Some(due.trim().to_string()) };
    }
    if let Some(module) = args.text("module") {
        task.module_id = context.module_id(&module)?;
    }
    if let Some(estimate) = estimate_arg(args)? {
        task.estimate_minutes = estimate;
    }
    let mut labels = task.label_ids.clone();
    if let Some(names) = args.list("labels") {
        labels = context.label_ids(&names)?;
    }
    for id in args.list("add_labels").map(|names| context.label_ids(&names)).transpose()?.unwrap_or_default() {
        if !labels.contains(&id) {
            labels.push(id);
        }
    }
    let removed = args.list("remove_labels").map(|names| context.label_ids(&names)).transpose()?.unwrap_or_default();
    labels.retain(|id| !removed.contains(id));
    let lane =
        args.text("status").filter(|s| !s.is_empty()).map(|status| context.lane(&status).cloned()).transpose()?;

    if task != saved {
        task = store.update_task(task)?;
    }
    let mut sorted_old = saved.label_ids.clone();
    sorted_old.sort();
    let mut sorted_new = labels.clone();
    sorted_new.sort();
    if sorted_old != sorted_new {
        task = store.set_task_labels(task.id.clone(), labels)?;
    }
    if let Some(lane) = lane.filter(|lane| lane.id != task.lane_id) {
        task = store.move_task(task.id.clone(), lane.id, 0)?;
    }
    Ok(context.task_json(&task, true))
}

fn create_module(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let project = project_by_key(store, &args.required("project")?)?;
    let name = args.required("name")?.trim().to_string();
    let modules = store.modules(project.id.clone())?;
    if let Some(existing) = modules.iter().find(|module| module.name.eq_ignore_ascii_case(&name)) {
        return Err(CoreError::invalid(format!(
            "{} already has a module '{}'. Use it as it is: module \"{}\" on create_task or update_task.",
            project.key, existing.name, existing.name
        )));
    }
    let module = store.create_module(project.id.clone(), name, args.text("description").unwrap_or_default())?;
    Ok(json!({ "project": project.key, "name": module.name, "description": module.description }))
}

fn template_json(template: &Template) -> Value {
    json!({
        "name": template.name,
        "kind": template.kind,
        "description": template.description,
        "lanes": template.lanes.iter().map(|l| &l.name).collect::<Vec<_>>(),
        "labels": template.labels.iter().map(|l| &l.name).collect::<Vec<_>>(),
        "modules": template.modules.iter().map(|m| json!({ "name": m.name, "tasks": m.tasks.len() })).collect::<Vec<_>>(),
        "tasks": template.task_count(),
    })
}

fn template_named(store: &ProjectStore, name: &str) -> Result<Template, CoreError> {
    let templates = store.templates()?;
    templates
        .iter()
        .find(|t| t.id == name.trim())
        .or_else(|| templates.iter().find(|t| t.name.eq_ignore_ascii_case(name.trim())))
        .cloned()
        .ok_or_else(|| {
            let names: Vec<String> = templates.iter().map(|t| t.name.clone()).collect();
            let known =
                if names.is_empty() { "none yet; save one with save_template".to_string() } else { names.join(", ") };
            CoreError::invalid(format!("No template '{name}'. Templates: {known}."))
        })
}

fn list_templates(store: &ProjectStore) -> Result<Value, CoreError> {
    Ok(Value::Array(store.templates()?.iter().map(template_json).collect()))
}

fn save_template(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let project = project_by_key(store, &args.required("project")?)?;
    let name = args.text("name").unwrap_or_default();
    let description = args.text("description").unwrap_or_default();
    let template = match args.text("module").filter(|m| !m.trim().is_empty()) {
        Some(module) => {
            let modules = store.modules(project.id.clone())?;
            let found = modules.iter().find(|m| m.name.eq_ignore_ascii_case(module.trim())).ok_or_else(|| {
                let names: Vec<&str> = modules.iter().map(|m| m.name.as_str()).collect();
                CoreError::invalid(format!("{} has no module '{module}'. Modules: {}.", project.key, names.join(", ")))
            })?;
            store.save_module_template(found.id.clone(), name, description)?
        }
        None => store.save_board_template(project.id.clone(), name, description)?,
    };
    Ok(template_json(&template))
}

fn create_project_from_template(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let template = template_named(store, &args.required("template")?)?;
    let project = store.create_project_from_template(
        template.id,
        args.required("name")?,
        args.text("key").unwrap_or_default(),
    )?;
    let tasks = store.tasks(project.id.clone())?.len();
    Ok(json!({ "project": project.key, "name": project.name, "tasks": tasks }))
}

fn add_template_to_project(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let template = template_named(store, &args.required("template")?)?;
    let project = project_by_key(store, &args.required("project")?)?;
    let modules = store.add_template_to_project(template.id, project.id.clone())?;
    Ok(json!({ "project": project.key, "modules": modules.iter().map(|m| &m.name).collect::<Vec<_>>() }))
}

fn export_markdown(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let project = project_by_key(store, &args.required("project")?)?;
    let mut options = match args.text("preset").filter(|p| !p.trim().is_empty()) {
        Some(name) => {
            let presets = store.markdown_presets()?;
            let found = presets.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim())).ok_or_else(|| {
                let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
                CoreError::invalid(format!("No preset '{name}'. Presets: {}.", names.join(", ")))
            })?;
            found.options.clone()
        }
        None => MarkdownOptions::default(),
    };
    if let Some(details) = args.list("details") {
        options = options.with_details(&details)?;
    }
    if let Some(done) = args.0.get("include_done").and_then(Value::as_bool) {
        options.include_done = done;
    }
    options.include_archived |= args.flag("archived");
    if args.flag("checklist") {
        options.layout = "checklist".into();
    }
    let text = |key: &str| args.text(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let word = |value: String| value.replace(['-', ' '], "_").to_ascii_lowercase();
    if let Some(layout) = text("layout") {
        options.layout = word(layout);
    }
    if let Some(group) = text("group_by") {
        options.group_by = word(group);
    }
    if let Some(sort) = text("sort") {
        options.sort = word(sort);
    }
    if let Some(range) = text("range") {
        options.due_range = word(range);
    }
    if let Some(from) = text("from") {
        options.due_from = from;
    }
    if let Some(to) = text("to") {
        options.due_to = to;
    }
    let number = |key: &str| -> Result<Option<u32>, CoreError> {
        match args.0.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(n)) => Ok(n.as_u64().map(|n| n.min(1000) as u32)),
            Some(other) => other
                .as_str()
                .unwrap_or_default()
                .trim()
                .parse::<u32>()
                .map(Some)
                .map_err(|_| CoreError::invalid(format!("'{key}' takes a number."))),
        }
    };
    if let Some(max) = number("max")? {
        options.max_per_group = max;
    }
    if let Some(level) = number("heading_level")? {
        options.heading_level = level.clamp(1, 3);
    }
    options.include_tbd &= !args.flag("no_tbd");
    options.include_undated &= !args.flag("no_undated");
    options.progress &= !args.flag("no_progress");
    options.front_matter |= args.flag("front_matter");
    if let Some(names) = args.list("modules") {
        let modules = store.modules(project.id.clone())?;
        let mut ids = vec![];
        for name in names {
            if name.eq_ignore_ascii_case("no module") || name.eq_ignore_ascii_case("none") {
                ids.push(String::new());
                continue;
            }
            let found = modules.iter().find(|m| m.name.eq_ignore_ascii_case(&name)).ok_or_else(|| {
                let known: Vec<&str> = modules.iter().map(|m| m.name.as_str()).collect();
                CoreError::invalid(format!(
                    "{} has no module '{name}'. Modules: {}, or No module.",
                    project.key,
                    known.join(", ")
                ))
            })?;
            ids.push(found.id.clone());
        }
        options.modules = ids;
    }
    options.today = crate::markdown::today_utc();
    let markdown = store.export_project_markdown(project.id, options)?;
    Ok(json!({ "project": project.key, "markdown": markdown }))
}

fn archive_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, task) = find_task(store, &args.required("id")?)?;
    Ok(context.task_json(&store.archive_task(task.id)?, true))
}

fn restore_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, task) = find_task(store, &args.required("id")?)?;
    Ok(context.task_json(&store.restore_task(task.id)?, true))
}

fn delete_task(store: &ProjectStore, args: &Args) -> Result<Value, CoreError> {
    let (context, task) = find_task(store, &args.required("id")?)?;
    let id = format!("{}-{}", context.project.key, task.number);
    store.delete_task(task.id)?;
    Ok(json!({ "deleted": id }))
}

// MARK: MCP

/// Answers one MCP (JSON-RPC 2.0) message. Notifications get no answer.
pub fn handle_mcp(store: &Arc<ProjectStore>, message: &Value) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "openboard", "version": env!("CARGO_PKG_VERSION") },
            "instructions": guide(),
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({
            "tools": TOOLS.iter().map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": (tool.schema)(),
            })).collect::<Vec<_>>()
        })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            // Tool errors are answers the agent can read and fix, not protocol errors.
            let (text, is_error) = if TOOLS.iter().any(|tool| tool.name == name) {
                match call(store, name, &args) {
                    Ok(value) => (serde_json::to_string_pretty(&value).unwrap_or_default(), false),
                    Err(error) => (error.to_string(), true),
                }
            } else {
                (format!("Unknown tool '{name}'."), true)
            };
            Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }))
        }
        _ if id.is_none() => return None,
        _ => Err(json!({ "code": -32601, "message": format!("Method not found: {method}") })),
    };
    let id = id?;
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    })
}

// MARK: Command line

/// What a command line asks for.
#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Mcp,
    Tool(&'static str, Value),
    /// Delete needs `--yes`; without it the command explains instead.
    Refused(String),
}

/// Turns `openboard edit WEB-12 --title X --add-label Bug` into a tool and its arguments. `--store`
/// is taken out before this.
pub fn parse_command(args: &[String]) -> Result<Command, CoreError> {
    let Some((command, rest)) = args.split_first() else { return Ok(Command::Help) };
    let mut positional = Vec::new();
    let mut options = Map::new();
    let mut index = 0;
    while index < rest.len() {
        let arg = &rest[index];
        if let Some(name) = arg.strip_prefix("--") {
            let key = name.replace('-', "_");
            match key.as_str() {
                "all" | "top" | "yes" | "archived" | "checklist" | "no_tbd" | "no_undated" | "no_progress"
                | "front_matter" | "remove" | "undated" | "empty_days" | "portrait" | "letter" | "no_id" => {
                    options.insert(key, json!(true));
                }
                "no_done" => {
                    options.insert("include_done".into(), json!(false));
                }
                "no_due" => {
                    options.insert("due".into(), json!(""));
                }
                "no_module" => {
                    options.insert("module".into(), json!(""));
                }
                _ => {
                    let value =
                        rest.get(index + 1).ok_or_else(|| CoreError::invalid(format!("--{name} needs a value.")))?;
                    index += 1;
                    let key = match key.as_str() {
                        "label" => "labels".to_string(),
                        "add_label" => "add_labels".to_string(),
                        "remove_label" => "remove_labels".to_string(),
                        "detail" => "details".to_string(),
                        _ => key,
                    };
                    let key = if key == "module" && (command == "markdown" || command == "timesheet") {
                        "modules".to_string()
                    } else {
                        key
                    };
                    if key.ends_with("labels") || key == "details" || key == "modules" {
                        let list = options.entry(key).or_insert_with(|| json!([]));
                        if let Some(items) = list.as_array_mut() {
                            items.extend(value.split(',').map(|part| json!(part.trim())));
                        }
                    } else if key == "limit" {
                        options.insert(
                            key,
                            json!(value.parse::<u64>().map_err(|_| CoreError::invalid("--limit takes a number."))?),
                        );
                    } else {
                        options.insert(key, json!(value));
                    }
                }
            }
        } else {
            positional.push(arg.clone());
        }
        index += 1;
    }
    let need = |count: usize, usage: &str| -> Result<(), CoreError> {
        if positional.len() < count { Err(CoreError::invalid(format!("Usage: openboard {usage}"))) } else { Ok(()) }
    };
    let tool = match command.as_str() {
        "help" | "--help" | "-h" => return Ok(Command::Help),
        "mcp" => return Ok(Command::Mcp),
        "projects" => "list_projects",
        "tasks" => {
            need(1, "tasks <PROJECT> [--status S] [--label L] [--module M] [--all]")?;
            options.insert("project".into(), json!(positional[0]));
            if options.remove("all").is_some() {
                options.insert("include_done".into(), json!(true));
            }
            "list_tasks"
        }
        "show" | "history" => {
            need(1, "show <ID>")?;
            options.insert("id".into(), json!(positional[0]));
            "get_task"
        }
        "search" => {
            need(1, "search <WORDS> [--limit N]")?;
            options.insert("query".into(), json!(positional.join(" ")));
            "search_tasks"
        }
        "add" => {
            need(
                2,
                "add <PROJECT> <TITLE> [--notes …] [--status …] [--priority …] [--type …] [--due …] [--label …] [--module …]",
            )?;
            options.insert("project".into(), json!(positional[0]));
            options.insert("title".into(), json!(positional[1..].join(" ")));
            "create_task"
        }
        "edit" => {
            need(1, "edit <ID> [--title …] [--notes …] [--append-notes …] [--status …] [--priority …] [--label …] …")?;
            options.insert("id".into(), json!(positional[0]));
            "update_task"
        }
        "move" => {
            need(2, "move <ID> <LANE OR STATUS>")?;
            options.insert("id".into(), json!(positional[0]));
            options.insert("status".into(), json!(positional[1..].join(" ")));
            "update_task"
        }
        "done" => {
            need(1, "done <ID>")?;
            options.insert("id".into(), json!(positional[0]));
            options.insert("status".into(), json!("done"));
            "update_task"
        }
        "add-module" => {
            need(2, "add-module <PROJECT> <NAME> [--description …]")?;
            options.insert("project".into(), json!(positional[0]));
            options.insert("name".into(), json!(positional[1..].join(" ")));
            "create_module"
        }
        "templates" => "list_templates",
        "save-template" => {
            need(1, "save-template <PROJECT> [--module M] [--name …] [--description …]")?;
            options.insert("project".into(), json!(positional[0]));
            "save_template"
        }
        "new-project" => {
            need(2, "new-project <TEMPLATE> <NAME> [--key K]")?;
            options.insert("template".into(), json!(positional[0]));
            options.insert("name".into(), json!(positional[1..].join(" ")));
            "create_project_from_template"
        }
        "use-template" => {
            need(2, "use-template <TEMPLATE> <PROJECT>")?;
            options.insert("template".into(), json!(positional[0]));
            options.insert("project".into(), json!(positional[1]));
            "add_template_to_project"
        }
        "markdown" => {
            need(
                1,
                "markdown <PROJECT> [--preset NAME] [--layout sections|checklist|table|work_plan] [--group-by …] \
                 [--sort …] [--details id,lane,notes,…] [--module NAME]… [--from DAY] [--to DAY] [--range this_week|…] \
                 [--no-tbd] [--no-undated] [--max N] [--no-done] [--archived] [--front-matter] [--out FILE]",
            )?;
            options.insert("project".into(), json!(positional[0]));
            "export_markdown"
        }
        "today" => {
            if let Some(day) = positional.first() {
                options.insert("day".into(), json!(day));
            }
            "get_today"
        }
        "plan" => {
            need(1, "plan <ID>… [--remove] [--day YYYY-MM-DD] | plan --move-open-to YYYY-MM-DD")
                .or_else(|e| if options.contains_key("move_open_to") { Ok(()) } else { Err(e) })?;
            let key = if options.remove("remove").is_some() { "remove" } else { "add" };
            if !positional.is_empty() {
                options.insert(key.into(), json!(positional));
            }
            "plan_today"
        }
        "review" => {
            if let Some(day) = positional.first() {
                options.insert("day".into(), json!(day));
            }
            "weekly_review"
        }
        "calendar" => {
            if let Some(first) = positional.first() {
                // `calendar WEB 2026-12`, `calendar 2026-12`, or `calendar WEB`.
                if first.len() == 7 && first.as_bytes()[4] == b'-' {
                    options.insert("month".into(), json!(first));
                } else {
                    options.insert("project".into(), json!(first));
                    if let Some(month) = positional.get(1) {
                        options.insert("month".into(), json!(month));
                    }
                }
            }
            if options.remove("all").is_some() {
                options.insert("include_done".into(), json!(true));
            }
            "get_calendar"
        }
        "start" => {
            need(1, "start <ID> [--note …]")?;
            options.insert("id".into(), json!(positional[0]));
            "start_timer"
        }
        "stop" => "stop_timer",
        "log" => {
            need(1, "log <ID> <DURATION> [--day D] [--start HH:MM] [--end HH:MM] [--note …] [--utc-offset -05:00]")?;
            options.insert("id".into(), json!(positional[0]));
            if positional.len() > 1 {
                options.insert("duration".into(), json!(positional[1..].join(" ")));
            }
            "log_time"
        }
        "time" => {
            need(1, "time <ID or PROJECT> [--from D] [--to D] [--range this_week|…]")?;
            let key = if positional[0].rsplit_once('-').is_some_and(|(_, n)| n.parse::<i64>().is_ok()) {
                "id"
            } else {
                "project"
            };
            options.insert(key.into(), json!(positional[0]));
            "list_time"
        }
        "timesheet" => {
            need(
                1,
                "timesheet <PROJECT> [--from D] [--to D] [--range this_week|…] [--group-by task|module] [--format markdown|csv] [--module M]… [--out FILE]",
            )?;
            options.insert("project".into(), json!(positional[0]));
            "export_timesheet"
        }
        "calendar-export" => {
            for key in &positional {
                let list = options.entry("projects").or_insert_with(|| json!([]));
                if let Some(items) = list.as_array_mut() {
                    items.push(json!(key));
                }
            }
            if let Some(show) = options.remove("show") {
                options.insert(
                    "show".into(),
                    json!(show.as_str().unwrap_or("").split(',').map(str::trim).collect::<Vec<_>>()),
                );
            }
            "export_calendar"
        }
        "event" => {
            need(
                1,
                "event <ID> [--day D] [--start HH:MM] [--minutes 1h] [--reminder none|start|hour|day] [--no-id] [--link URL] [--out FILE.ics]",
            )?;
            options.insert("id".into(), json!(positional[0]));
            "export_event"
        }
        "archive" | "restore" => {
            need(1, &format!("{command} <ID>"))?;
            options.insert("id".into(), json!(positional[0]));
            if command == "archive" { "archive_task" } else { "restore_task" }
        }
        "delete" => {
            need(1, "delete <ID> --yes")?;
            if options.remove("yes").is_none() {
                return Ok(Command::Refused(format!(
                    "Deleting {} can't be undone. Run `openboard delete {} --yes` to confirm.",
                    positional[0], positional[0]
                )));
            }
            options.insert("id".into(), json!(positional[0]));
            "delete_task"
        }
        other => return Err(CoreError::invalid(format!("Unknown command '{other}'. Run `openboard help`."))),
    };
    Ok(Command::Tool(tool, Value::Object(options)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_built_in_guide_stops_before_the_notes_for_code_changes() {
        let guide = super::guide();
        assert!(guide.starts_with("# Working with OpenBoard tasks"));
        assert!(guide.contains("## Where the data is"));
        assert!(!guide.contains("Working on OpenBoard's code"));
        assert!(!guide.contains("<!--"));
    }

    use super::*;
    use crate::store::IN_MEMORY;

    fn store() -> Arc<ProjectStore> {
        let store = ProjectStore::open(IN_MEMORY.into()).unwrap();
        let project = store.create_project("Website".into()).unwrap();
        let project = store.update_project(Project { key: "WEB".into(), ..project }).unwrap();
        store.create_label(project.id.clone(), "Bug".into(), "red".into()).unwrap();
        store.create_label(project.id.clone(), "Design".into(), "pink".into()).unwrap();
        store.create_module(project.id.clone(), "Launch".into(), String::new()).unwrap();
        store
    }

    fn run(store: &Arc<ProjectStore>, tool: &str, args: Value) -> Result<Value, CoreError> {
        call(store, tool, &args)
    }

    #[test]
    fn agents_plan_the_day_and_review_the_week() {
        let store = store();
        for title in ["Write copy", "Fix header", "Ship"] {
            run(&store, "create_task", json!({ "project": "WEB", "title": title })).unwrap();
        }
        run(&store, "update_task", json!({ "id": "WEB-3", "due": "2026-12-07" })).unwrap();
        let plan = run(&store, "plan_today", json!({ "day": "2026-12-07", "add": ["WEB-1", "web-2"] })).unwrap();
        assert_eq!(plan["planned"].as_array().unwrap().len(), 2);
        assert_eq!(plan["planned"][0]["id"], "WEB-1");
        assert_eq!(plan["due_today"][0]["id"], "WEB-3");
        run(&store, "update_task", json!({ "id": "WEB-1", "status": "done" })).unwrap();
        let plan = run(&store, "plan_today", json!({ "day": "2026-12-07", "remove": ["WEB-2"] })).unwrap();
        assert_eq!((plan["planned"].as_array().unwrap().len(), plan["done"].as_u64()), (1, Some(1)));
        run(&store, "plan_today", json!({ "day": "2026-12-07", "add": ["WEB-2"] })).unwrap();
        let moved = run(&store, "plan_today", json!({ "day": "2026-12-07", "move_open_to": "2026-12-08" })).unwrap();
        assert_eq!(moved["moved"], 1);
        let tomorrow = run(&store, "get_today", json!({ "day": "2026-12-08" })).unwrap();
        assert_eq!(tomorrow["planned"][0]["id"], "WEB-2");
        assert_eq!(tomorrow["overdue"][0]["id"], "WEB-3");
        assert!(run(&store, "plan_today", json!({ "add": ["WEB-99"] })).is_err());

        let review = run(&store, "weekly_review", json!({ "day": "2026-12-08" })).unwrap();
        assert_eq!(review["week_start"], "2026-12-07");
        assert_eq!(review["planned"]["days"], 2);
        assert!(review["markdown"].as_str().unwrap().starts_with("# Week of Mon Dec 7"));

        assert_eq!(parse_command(&argv("today")).unwrap(), Command::Tool("get_today", json!({})));
        assert_eq!(
            parse_command(&argv("plan|WEB-1|WEB-2|--day|2026-12-08")).unwrap(),
            Command::Tool("plan_today", json!({ "add": ["WEB-1", "WEB-2"], "day": "2026-12-08" }))
        );
        assert_eq!(
            parse_command(&argv("plan|WEB-1|--remove")).unwrap(),
            Command::Tool("plan_today", json!({ "remove": ["WEB-1"] }))
        );
        assert_eq!(
            parse_command(&argv("plan|--move-open-to|2026-12-08")).unwrap(),
            Command::Tool("plan_today", json!({ "move_open_to": "2026-12-08" }))
        );
        assert_eq!(parse_command(&argv("review")).unwrap(), Command::Tool("weekly_review", json!({})));
    }

    #[test]
    fn agents_create_edit_and_move_tasks_by_names() {
        let store = store();
        let created = run(
            &store,
            "create_task",
            json!({
                "project": "web", "title": "Fix the header", "priority": "high", "type": "bug",
                "labels": ["bug"], "module": "launch", "due": "2026-12-01", "notes": "Repro on Safari."
            }),
        )
        .unwrap();
        assert_eq!(created["id"], "WEB-1");
        assert_eq!((created["status"].as_str(), created["lane"].as_str()), (Some("todo"), Some("To Do")));
        assert_eq!((created["priority"].as_str(), created["type"].as_str()), (Some("high"), Some("bug")));
        assert_eq!(created["labels"], json!(["Bug"]));
        assert_eq!(created["module"], "Launch");

        let updated = run(
            &store,
            "update_task",
            json!({
                "id": "web-1", "title": "Fix the sticky header", "append_notes": "Also on Chrome.",
                "add_labels": ["Design"], "remove_labels": ["Bug"], "status": "In Progress", "due": ""
            }),
        )
        .unwrap();
        assert_eq!(updated["title"], "Fix the sticky header");
        assert_eq!(updated["notes"], "Repro on Safari.\n\nAlso on Chrome.");
        assert_eq!(updated["labels"], json!(["Design"]));
        assert_eq!(updated["status"], "doing");
        assert_eq!(updated["due"], Value::Null);

        let task = run(&store, "get_task", json!({ "id": "WEB-1" })).unwrap();
        let fields: Vec<&str> =
            task["history"].as_array().unwrap().iter().filter_map(|c| c["field"].as_str()).collect();
        for field in ["created", "title", "notes", "labels", "status", "due date", "priority", "type", "module"] {
            assert!(fields.contains(&field), "history has no {field}: {fields:?}");
        }

        let web = store.projects(false).unwrap().remove(0);
        store.create_lane(web.id.clone(), "Review".into(), TaskStatus::Doing).unwrap();
        run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "In review", "status": "Review", "labels": "Bug" }),
        )
        .unwrap();
        let doing = run(&store, "list_tasks", json!({ "project": "WEB", "status": "doing" })).unwrap();
        assert_eq!(doing.as_array().unwrap().len(), 2, "doing covers In Progress and Review: {doing}");
        assert_eq!(
            run(&store, "list_tasks", json!({ "project": "WEB", "status": "review" }))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            run(&store, "list_tasks", json!({ "project": "WEB", "labels": ["Bug"] })).unwrap()[0]["id"],
            "WEB-2"
        );
        assert!(run(&store, "list_tasks", json!({ "project": "WEB", "label": "Nope" })).is_err());
        run(&store, "delete_task", json!({ "id": "WEB-2" })).unwrap();

        run(&store, "update_task", json!({ "id": "WEB-1", "status": "done" })).unwrap();
        assert_eq!(run(&store, "list_tasks", json!({ "project": "WEB" })).unwrap(), json!([]));
        assert_eq!(
            run(&store, "list_tasks", json!({ "project": "WEB", "include_done": true }))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            run(&store, "list_tasks", json!({ "project": "WEB", "status": "done" })).unwrap().as_array().unwrap().len(),
            1
        );
        assert_eq!(run(&store, "search_tasks", json!({ "query": "sticky" })).unwrap()[0]["id"], "WEB-1");
        assert_eq!(run(&store, "list_projects", json!({})).unwrap()[0]["done_tasks"], 1);
    }

    #[test]
    fn bad_names_explain_what_exists_and_change_nothing() {
        let store = store();
        let error =
            run(&store, "create_task", json!({ "project": "WEB", "title": "X", "labels": ["Nope"] })).unwrap_err();
        assert!(error.to_string().contains("Labels: Bug, Design"), "{error}");
        assert!(
            run(&store, "list_tasks", json!({ "project": "WEB", "include_done": true }))
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );

        assert!(
            run(&store, "create_task", json!({ "project": "NOPE", "title": "X" }))
                .unwrap_err()
                .to_string()
                .contains("WEB (Website)")
        );
        assert!(run(&store, "get_task", json!({ "id": "WEB" })).unwrap_err().to_string().contains("look like WEB-12"));
        assert!(run(&store, "update_task", json!({ "id": "WEB-9" })).is_err());
        assert!(
            run(&store, "create_task", json!({ "project": "WEB", "title": "X", "status": "later" }))
                .unwrap_err()
                .to_string()
                .contains("Lanes:")
        );
        assert!(run(&store, "create_task", json!({ "project": "WEB", "title": "X", "priority": "huge" })).is_err());
        assert!(run(&store, "create_task", json!({ "project": "WEB", "title": "X", "due": "2026-13-01" })).is_err());
        assert!(run(&store, "create_task", json!({ "project": "WEB", "title": "  " })).is_err());
        assert!(
            run(&store, "list_tasks", json!({ "project": "WEB", "include_done": true }))
                .unwrap()
                .as_array()
                .unwrap()
                .is_empty()
        );

        run(&store, "create_task", json!({ "project": "WEB", "title": "Keep" })).unwrap();
        // Archive hides it, get_task still finds it, restore brings it back.
        assert_eq!(run(&store, "archive_task", json!({ "id": "WEB-1" })).unwrap()["archived"], true);
        assert!(run(&store, "list_tasks", json!({ "project": "WEB" })).unwrap().as_array().unwrap().is_empty());
        assert_eq!(run(&store, "list_tasks", json!({ "project": "WEB", "archived": true })).unwrap()[0]["id"], "WEB-1");
        assert_eq!(run(&store, "get_task", json!({ "id": "WEB-1" })).unwrap()["archived"], true);
        assert!(run(&store, "restore_task", json!({ "id": "WEB-1" })).unwrap().get("archived").is_none());
        assert_eq!(run(&store, "list_tasks", json!({ "project": "WEB" })).unwrap().as_array().unwrap().len(), 1);
        assert_eq!(run(&store, "delete_task", json!({ "id": "WEB-1" })).unwrap()["deleted"], "WEB-1");
        assert!(!TOOLS.iter().any(|tool| tool.name == "delete_task"));
    }

    fn argv(line: &str) -> Vec<String> {
        line.split('|').map(str::to_string).collect()
    }

    #[test]
    fn agents_save_and_use_templates() {
        let store = store();
        assert!(run(&store, "list_templates", json!({})).unwrap().as_array().unwrap().is_empty());
        run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "Write copy", "module": "Launch", "labels": ["Design"] }),
        )
        .unwrap();
        let board = run(&store, "save_template", json!({ "project": "WEB", "name": "Site" })).unwrap();
        assert_eq!(board["kind"], "board");
        let part = run(&store, "save_template", json!({ "project": "WEB", "module": "launch" })).unwrap();
        assert_eq!((part["name"].as_str(), part["kind"].as_str()), (Some("Launch"), Some("module")));
        assert!(run(&store, "save_template", json!({ "project": "WEB", "module": "Nope" })).is_err());

        let made =
            run(&store, "create_project_from_template", json!({ "template": "site", "name": "Blog", "key": "BLG" }))
                .unwrap();
        assert_eq!((made["project"].as_str(), made["tasks"].as_u64()), (Some("BLG"), Some(1)));
        let listed = run(&store, "list_tasks", json!({ "project": "BLG" })).unwrap().to_string();
        assert!(listed.contains("Write copy") && listed.contains("Launch") && listed.contains("Design"));

        let added = run(&store, "add_template_to_project", json!({ "template": "Launch", "project": "BLG" })).unwrap();
        assert_eq!(added["modules"], json!(["Launch 2"]));
        let missing =
            run(&store, "add_template_to_project", json!({ "template": "Other", "project": "BLG" })).unwrap_err();
        assert!(missing.to_string().contains("Site, Launch"), "{missing}");
        assert_eq!(run(&store, "list_templates", json!({})).unwrap().as_array().unwrap().len(), 2);

        assert_eq!(
            parse_command(&argv("new-project|Site|My|Blog|--key|MB")).unwrap(),
            Command::Tool(
                "create_project_from_template",
                json!({ "template": "Site", "name": "My Blog", "key": "MB" })
            )
        );
        assert_eq!(
            parse_command(&argv("save-template|WEB|--module|Launch")).unwrap(),
            Command::Tool("save_template", json!({ "project": "WEB", "module": "Launch" }))
        );
        assert_eq!(
            parse_command(&argv("use-template|Launch|BLG")).unwrap(),
            Command::Tool("add_template_to_project", json!({ "template": "Launch", "project": "BLG" }))
        );
    }

    #[test]
    fn agents_create_modules_and_put_work_items_in_them() {
        let store = store();
        let made = run(&store, "create_module", json!({ "project": "WEB", "name": "Release 2", "description": "v2" }))
            .unwrap();
        assert_eq!((made["project"].as_str(), made["name"].as_str()), (Some("WEB"), Some("Release 2")));
        let again = run(&store, "create_module", json!({ "project": "web", "name": "launch" })).unwrap_err();
        assert!(again.to_string().contains("already has a module 'Launch'"), "{again}");
        assert!(run(&store, "create_module", json!({ "project": "WEB", "name": "  " })).is_err());
        assert!(run(&store, "create_module", json!({ "project": "NOPE", "name": "X" })).is_err());
        let task =
            run(&store, "create_task", json!({ "project": "WEB", "title": "Ship it", "module": "release 2" })).unwrap();
        assert_eq!(task["module"], "Release 2");
        assert_eq!(
            parse_command(&argv("add-module|WEB|Big|Launch|--description|Soon")).unwrap(),
            Command::Tool("create_module", json!({ "project": "WEB", "name": "Big Launch", "description": "Soon" }))
        );
    }

    #[test]
    fn agents_export_a_board_as_markdown() {
        let store = store();
        run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "Ship it", "module": "Launch", "notes": "Soon" }),
        )
        .unwrap();
        let all = run(&store, "export_markdown", json!({ "project": "web" })).unwrap();
        assert_eq!(all["project"], "WEB");
        let text = all["markdown"].as_str().unwrap();
        assert!(text.contains("## Launch") && text.contains("Ship it") && text.contains("Soon"), "{text}");
        let lean = run(
            &store,
            "export_markdown",
            json!({ "project": "WEB", "details": ["id"], "checklist": true, "include_done": false }),
        )
        .unwrap();
        let text = lean["markdown"].as_str().unwrap();
        assert!(text.contains("- [ ] **WEB-") && !text.contains("Soon"), "{text}");
        let bad = run(&store, "export_markdown", json!({ "project": "WEB", "details": "id,colour" })).unwrap_err();
        assert!(bad.to_string().contains("No detail 'colour'"), "{bad}");
        assert_eq!(
            parse_command(&argv("markdown|WEB|--details|id,notes|--detail|due|--no-done|--checklist|--out|b.md"))
                .unwrap(),
            Command::Tool(
                "export_markdown",
                json!({
                    "project": "WEB", "details": ["id", "notes", "due"], "include_done": false,
                    "checklist": true, "out": "b.md"
                })
            )
        );

        // Layouts, filters, and presets.
        run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "Decide later", "due": "tbd", "module": "Launch" }),
        )
        .unwrap();
        let plan = run(
            &store,
            "export_markdown",
            json!({ "project": "WEB", "preset": "work plan", "modules": ["launch"], "max": "1", "no_tbd": true }),
        )
        .unwrap();
        let text = plan["markdown"].as_str().unwrap();
        assert!(text.contains("· Work plan") && text.contains("openboard-work-plan"), "{text}");
        assert!(!text.contains("Decide later"), "TBD left out");
        let tbd = run(&store, "export_markdown", json!({ "project": "WEB", "layout": "table", "range": "overdue" }));
        assert!(tbd.is_ok());
        let bad = run(&store, "export_markdown", json!({ "project": "WEB", "modules": ["Nope"] })).unwrap_err();
        assert!(bad.to_string().contains("Modules: Launch"), "{bad}");
        let bad = run(&store, "export_markdown", json!({ "project": "WEB", "preset": "Nope" })).unwrap_err();
        assert!(bad.to_string().contains("Work plan"), "{bad}");
        assert_eq!(
            parse_command(&argv(
                "markdown|WEB|--layout|work-plan|--module|Launch|--module|No module|--max|3|--no-tbd|--range|this_week"
            ))
            .unwrap(),
            Command::Tool(
                "export_markdown",
                json!({
                    "project": "WEB", "layout": "work-plan", "modules": ["Launch", "No module"], "max": "3",
                    "no_tbd": true, "range": "this_week"
                })
            )
        );
    }

    #[test]
    fn command_lines_become_tool_calls() {
        assert_eq!(parse_command(&[]).unwrap(), Command::Help);
        assert_eq!(
            parse_command(&argv("add|WEB|Fix the header|--label|Bug,Design|--priority|high|--top")).unwrap(),
            Command::Tool(
                "create_task",
                json!({
                    "project": "WEB", "title": "Fix the header", "labels": ["Bug", "Design"], "priority": "high", "top": true
                })
            )
        );
        assert_eq!(
            parse_command(&argv("edit|WEB-1|--add-label|Bug|--add-label|Docs|--no-due|--append-notes|Done.")).unwrap(),
            Command::Tool(
                "update_task",
                json!({ "id": "WEB-1", "add_labels": ["Bug", "Docs"], "due": "", "append_notes": "Done." })
            )
        );
        assert_eq!(
            parse_command(&argv("move|WEB-1|In|Progress")).unwrap(),
            Command::Tool("update_task", json!({ "id": "WEB-1", "status": "In Progress" }))
        );
        assert_eq!(
            parse_command(&argv("tasks|WEB|--all")).unwrap(),
            Command::Tool("list_tasks", json!({ "project": "WEB", "include_done": true }))
        );
        assert!(matches!(parse_command(&argv("delete|WEB-1")).unwrap(), Command::Refused(_)));
        assert_eq!(
            parse_command(&argv("archive|WEB-1")).unwrap(),
            Command::Tool("archive_task", json!({ "id": "WEB-1" }))
        );
        assert_eq!(
            parse_command(&argv("restore|WEB-1")).unwrap(),
            Command::Tool("restore_task", json!({ "id": "WEB-1" }))
        );
        assert_eq!(
            parse_command(&argv("tasks|WEB|--archived")).unwrap(),
            Command::Tool("list_tasks", json!({ "project": "WEB", "archived": true }))
        );
        assert_eq!(
            parse_command(&argv("delete|WEB-1|--yes")).unwrap(),
            Command::Tool("delete_task", json!({ "id": "WEB-1" }))
        );
        assert!(parse_command(&argv("add|WEB")).is_err());
        assert!(parse_command(&argv("edit|WEB-1|--title")).is_err());
        assert!(parse_command(&argv("frobnicate")).is_err());
    }

    #[test]
    fn mcp_lists_tools_and_answers_calls() {
        let store = store();
        let init = handle_mcp(&store, &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } })).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "openboard");
        assert!(init["result"]["instructions"].as_str().unwrap().contains("WEB-12"));
        assert!(handle_mcp(&store, &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());

        let list = handle_mcp(&store, &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })).unwrap();
        let names: Vec<&str> =
            list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(
            names,
            [
                "list_projects",
                "list_tasks",
                "get_task",
                "search_tasks",
                "create_task",
                "update_task",
                "create_module",
                "list_templates",
                "save_template",
                "create_project_from_template",
                "add_template_to_project",
                "export_markdown",
                "get_today",
                "plan_today",
                "weekly_review",
                "get_calendar",
                "start_timer",
                "stop_timer",
                "log_time",
                "list_time",
                "export_timesheet",
                "export_calendar",
                "export_event",
                "archive_task",
                "restore_task"
            ]
        );

        let created = handle_mcp(
            &store,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "create_task", "arguments": { "project": "WEB", "title": "From MCP" } } }),
        )
        .unwrap();
        assert_eq!(created["result"]["isError"], false);
        assert!(created["result"]["content"][0]["text"].as_str().unwrap().contains("WEB-1"));

        let refused = handle_mcp(
            &store,
            &json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "delete_task", "arguments": { "id": "WEB-1" } } }),
        )
        .unwrap();
        assert_eq!(refused["result"]["isError"], true);
        let bad = handle_mcp(
            &store,
            &json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call",
            "params": { "name": "update_task", "arguments": { "id": "WEB-1", "priority": "huge" } } }),
        )
        .unwrap();
        assert_eq!(bad["result"]["isError"], true);
        let unknown = handle_mcp(&store, &json!({ "jsonrpc": "2.0", "id": 6, "method": "resources/list" })).unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn agents_track_time_and_read_the_calendar() {
        let store = store();
        run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "Header", "estimate": "4h", "module": "Launch", "due": "2026-12-10" }),
        )
        .unwrap();
        run(&store, "create_task", json!({ "project": "WEB", "title": "Footer", "due": "TBD" })).unwrap();
        let shown = run(&store, "get_task", json!({ "id": "WEB-1" })).unwrap();
        assert_eq!(shown["estimate"], "4h");
        let edited = run(&store, "update_task", json!({ "id": "WEB-1", "estimate": "2h 30m" })).unwrap();
        assert_eq!(edited["estimate"], "2h 30m");

        let started = run(&store, "start_timer", json!({ "id": "WEB-1", "note": "Layout" })).unwrap();
        assert_eq!(started["started"]["task"], "WEB-1 Header");
        assert_eq!(started["started"]["running"], true);
        let switched = run(&store, "start_timer", json!({ "id": "WEB-2" })).unwrap();
        assert_eq!(switched["stopped"]["task"], "WEB-1 Header");
        let stopped = run(&store, "stop_timer", json!({})).unwrap();
        assert_eq!(stopped["stopped"]["task"], "WEB-2 Footer");
        assert!(run(&store, "stop_timer", json!({})).unwrap()["stopped"].is_null());

        let logged = run(
            &store,
            "log_time",
            json!({ "id": "WEB-1", "day": "2026-11-02", "start": "09:00", "end": "10:30", "utc_offset": "-05:00", "note": "Review" }),
        )
        .unwrap();
        assert_eq!(logged["logged"]["start"], "09:00");
        assert_eq!(logged["logged"]["end"], "10:30");
        assert_eq!(logged["logged"]["length"], "1h 30m");
        assert_eq!(logged["estimate"], "2h 30m");
        run(&store, "log_time", json!({ "id": "WEB-1", "day": "2026-11-03", "duration": "45m", "start": "13:00" }))
            .unwrap();
        assert!(run(&store, "log_time", json!({ "id": "WEB-1" })).is_err());
        assert!(run(&store, "log_time", json!({ "id": "WEB-1", "duration": "soon" })).is_err());
        assert!(run(&store, "log_time", json!({ "id": "WEB-1", "duration": "1h", "utc_offset": "+25:00" })).is_err());

        let listed =
            run(&store, "list_time", json!({ "project": "WEB", "from": "2026-11-02", "to": "2026-11-03" })).unwrap();
        assert_eq!(listed["total"], "2h 15m");
        // 09:00 in New York is 14:00 UTC.
        assert_eq!(listed["entries"][0]["start"], "14:00");
        assert_eq!(listed["entries"][1]["day"], "2026-11-03");

        let sheet = run(&store, "export_timesheet", json!({ "project": "WEB", "from": "2026-11-02", "to": "2026-11-03", "group_by": "module", "utc_offset": "-05:00" })).unwrap();
        let text = sheet["markdown"].as_str().unwrap();
        assert!(text.contains("## Launch · 2h 15m"), "{text}");
        assert!(text.contains("| Mon Nov 2 | WEB-1 Header | 09:00 | 10:30 | 1h 30m | Review |"), "{text}");
        let csv =
            run(&store, "export_timesheet", json!({ "project": "WEB", "format": "csv", "modules": ["No module"] }))
                .unwrap();
        assert!(csv["markdown"].as_str().unwrap().starts_with("Group,Day,"));
        assert!(!csv["markdown"].as_str().unwrap().contains("Header"));
        assert!(run(&store, "export_timesheet", json!({ "project": "WEB", "group_by": "day" })).is_err());

        let calendar = run(&store, "get_calendar", json!({ "project": "WEB", "month": "2026-12" })).unwrap();
        assert_eq!(calendar["title"], "December 2026");
        assert_eq!(calendar["days"][0]["day"], "2026-12-10");
        assert_eq!(calendar["days"][0]["tasks"][0]["id"], "WEB-1");
        assert_eq!(calendar["tbd"][0]["id"], "WEB-2");
        let shown = run(&store, "get_task", json!({ "id": "WEB-1" })).unwrap();
        assert!(shown["time"].as_array().unwrap().len() >= 3);
    }

    #[test]
    fn time_and_calendar_commands_parse() {
        let parse = |line: &str| match parse_command(&line.split(' ').map(str::to_string).collect::<Vec<_>>()).unwrap()
        {
            Command::Tool(tool, args) => (tool, args),
            _ => panic!("not a tool"),
        };
        assert_eq!(
            parse("log WEB-12 1h 30m --note Draft"),
            ("log_time", json!({ "id": "WEB-12", "duration": "1h 30m", "note": "Draft" }))
        );
        assert_eq!(parse("start WEB-12"), ("start_timer", json!({ "id": "WEB-12" })));
        assert_eq!(parse("stop"), ("stop_timer", json!({})));
        assert_eq!(parse("time WEB-12").1, json!({ "id": "WEB-12" }));
        assert_eq!(parse("time WEB --range this_week").1, json!({ "project": "WEB", "range": "this_week" }));
        assert_eq!(
            parse("timesheet WEB --from 2026-12-01 --to 2026-12-31 --module Launch --format csv"),
            (
                "export_timesheet",
                json!({ "project": "WEB", "from": "2026-12-01", "to": "2026-12-31", "modules": ["Launch"], "format": "csv" })
            )
        );
        assert_eq!(parse("calendar 2026-12").1, json!({ "month": "2026-12" }));
        assert_eq!(parse("calendar WEB 2026-12").1, json!({ "project": "WEB", "month": "2026-12" }));
        assert_eq!(parse("edit WEB-1 --estimate 4h").1, json!({ "id": "WEB-1", "estimate": "4h" }));
        assert_eq!(
            parse(
                "calendar-export WEB HOME --month 2026-12 --months 2 --format agenda --show id,time --undated --no-done --portrait"
            ),
            (
                "export_calendar",
                json!({ "projects": ["WEB", "HOME"], "month": "2026-12", "months": "2", "format": "agenda",
                        "show": ["id", "time"], "undated": true, "include_done": false, "portrait": true })
            )
        );
        assert_eq!(parse("calendar-export --no-tbd --letter").1, json!({ "no_tbd": true, "letter": true }));
    }

    #[test]
    fn agents_export_the_calendar() {
        let store = store();
        let task = run(&store, "create_task", json!({ "project": "WEB", "title": "Launch day", "due": "2026-12-10" }))
            .unwrap();
        let grid = run(&store, "export_calendar", json!({ "projects": ["WEB"], "month": "2026-12", "format": "grid" }))
            .unwrap();
        assert_eq!(grid["months"], json!(["2026-12"]));
        let text = grid["markdown"].as_str().unwrap();
        assert!(text.starts_with("# December 2026\n"), "{text}");
        assert!(text.contains(&format!("**10**<br>{} Launch day", task["id"].as_str().unwrap())), "{text}");
        let agenda = run(
            &store,
            "export_calendar",
            json!({ "month": "2026-12", "months": 2, "format": "agenda", "show": ["time"] }),
        )
        .unwrap();
        assert_eq!(agenda["months"], json!(["2026-12", "2027-01"]));
        assert!(agenda["markdown"].as_str().unwrap().contains("- [ ] Launch day"));
        let page =
            run(&store, "export_calendar", json!({ "month": "2026-12", "orientation": "portrait", "paper": "letter" }))
                .unwrap();
        assert_eq!(page["format"], "page");
        assert!(page["svg"][0].as_str().unwrap().contains(r#"viewBox="0 0 612 792""#));
        for bad in [
            json!({ "format": "pdf" }),
            json!({ "months": 13 }),
            json!({ "show": ["notes"] }),
            json!({ "projects": ["NOPE"] }),
            json!({ "paper": "a3" }),
            json!({ "month": "December" }),
        ] {
            assert!(run(&store, "export_calendar", bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn agents_export_an_event() {
        let store = store();
        let task = run(
            &store,
            "create_task",
            json!({ "project": "WEB", "title": "Launch day", "due": "2026-12-10", "notes": "Ship it", "estimate": "2h" }),
        )
        .unwrap();
        let id = task["id"].as_str().unwrap().to_string();
        let all_day = run(&store, "export_event", json!({ "id": id })).unwrap();
        let text = all_day["ics"].as_str().unwrap();
        assert!(text.contains("DTSTART;VALUE=DATE:20261210"), "{text}");
        assert!(text.contains(&format!("SUMMARY:{id} Launch day")), "{text}");
        assert!(text.contains("Ship it"), "{text}");
        assert_eq!(all_day["name"], format!("{id} Launch day.ics"));
        let timed =
            run(&store, "export_event", json!({ "id": id, "start": "14:00", "reminder": "hour", "include_id": false }))
                .unwrap();
        let text = timed["ics"].as_str().unwrap();
        assert!(text.contains("DTSTART:20261210T140000"), "{text}");
        assert!(text.contains("DTEND:20261210T160000"), "{text}");
        assert!(text.contains("SUMMARY:Launch day"), "{text}");
        assert!(text.contains("BEGIN:VALARM"), "{text}");
        let undated = run(&store, "create_task", json!({ "project": "WEB", "title": "Someday" })).unwrap();
        assert!(run(&store, "export_event", json!({ "id": undated["id"] })).is_err());
        assert!(run(&store, "export_event", json!({ "id": undated["id"], "day": "2026-12-12" })).is_ok());
        assert!(run(&store, "export_event", json!({ "id": id, "reminder": "week" })).is_err());
        assert!(run(&store, "export_event", json!({ "id": id, "start": "25:00" })).is_err());
        let parse = |line: &str| match parse_command(&line.split(' ').map(str::to_string).collect::<Vec<_>>()).unwrap()
        {
            Command::Tool(tool, args) => (tool, args),
            _ => panic!("not a tool"),
        };
        assert_eq!(
            parse("event WEB-1 --start 09:30 --reminder day --no-id"),
            ("export_event", json!({ "id": "WEB-1", "start": "09:30", "reminder": "day", "no_id": true }))
        );
    }
}
