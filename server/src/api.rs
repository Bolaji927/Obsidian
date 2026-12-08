//! The API the web app (and, later, the desktop app) uses.
//!
//! GET  /api/state         everything on the board: projects, lanes, labels, modules, tasks, pins, templates
//! POST /api/call          one action, as {"op": "...", ...arguments}; answers with its result
//! GET  /api/events        server-sent events: `revision` whenever anything changed
//! GET  /api/export        the JSON export file (?project=<id> for one project)
//! POST /api/mcp           MCP for Claude and other agents (see mcp.rs)
//! POST /api/account       the login, two-step sign-in, sessions, app tokens (see auth.rs)
//! POST /api/shares        read-only links to one board (see shares.rs)
//!
//! Actions use the core's ids (UUIDs) and its rules, so the web app and the desktop app can't
//! disagree about what a change means.

use std::convert::Infallible;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::Query;
use axum::http::{StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use openboard_core::{
    CoreError, ImportMode, MarkdownOptions, NewProject, PinKind, Priority, Project, ProjectStore, TaskItem, TaskKind,
    TaskLabel, TaskStatus, ThemeMode,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::WatchStream;

use crate::Ws;
use axum::Extension;

pub struct Failure(StatusCode, String);

impl From<CoreError> for Failure {
    fn from(error: CoreError) -> Self {
        let status = match error {
            CoreError::NotFound { .. } => StatusCode::NOT_FOUND,
            CoreError::InvalidInput { .. } | CoreError::Import { .. } => StatusCode::BAD_REQUEST,
            CoreError::Storage { .. } => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Failure(status, error.to_string())
    }
}

impl From<serde_json::Error> for Failure {
    fn from(error: serde_json::Error) -> Self {
        Failure(StatusCode::BAD_REQUEST, error.to_string())
    }
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure(StatusCode::BAD_REQUEST, message.into())
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

type Answer = Result<Json<Value>, Failure>;

/// Runs store work off the async threads; SQLite calls block.
async fn blocking<T: Send + 'static>(
    state: &Ws,
    work: impl FnOnce(&ProjectStore) -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let store = state.store.clone();
    tokio::task::spawn_blocking(move || work(&store))
        .await
        .map_err(|_| Failure(StatusCode::INTERNAL_SERVER_ERROR, "The server stopped that request.".into()))?
}

pub async fn state(Extension(state): Extension<Ws>) -> Answer {
    let revision = state.revision.load(Ordering::SeqCst);
    let snapshot = blocking(&state, move |store| {
        let projects = store.projects(true)?;
        let (mut lanes, mut labels, mut modules, mut tasks, mut pins) = (vec![], vec![], vec![], vec![], vec![]);
        for project in &projects {
            lanes.extend(store.lanes(project.id.clone())?);
            labels.extend(store.labels(project.id.clone())?);
            modules.extend(store.modules(project.id.clone())?);
            tasks.extend(store.tasks(project.id.clone())?);
            pins.extend(store.pins(project.id.clone())?);
        }
        // Plans from three weeks back: enough for carried-over items and the weekly review.
        let since = openboard_core::add_days(&crate::reminders::today_utc(), -22).unwrap_or_default();
        Ok(json!({
            "today": store.today_entries(since)?,
            "time": store.all_time_entries()?,
            "templates": store.templates()?,
            "projects": projects,
            "lanes": lanes,
            "labels": labels,
            "modules": modules,
            "tasks": tasks,
            "pins": pins,
        }))
    })
    .await?;
    let mut snapshot = snapshot;
    snapshot["revision"] = json!(revision);
    Ok(Json(snapshot))
}

pub async fn events(
    Extension(state): Extension<Ws>,
) -> Sse<impl tokio_stream::Stream<Item = Result<Event, Infallible>>> {
    let stream = WatchStream::new(state.changes.subscribe())
        .map(|revision| Ok(Event::default().event("revision").data(revision.to_string())));
    Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(20)))
}

#[derive(Deserialize)]
pub struct ExportQuery {
    project: Option<String>,
}

pub async fn export(Extension(state): Extension<Ws>, Query(query): Query<ExportQuery>) -> Result<Response, Failure> {
    let (json, name) = blocking(&state, move |store| match query.project {
        Some(id) => {
            let project =
                store.projects(true)?.into_iter().find(|p| p.id == id).ok_or(CoreError::NotFound { id: id.clone() })?;
            Ok((
                store.export_project_json(id)?,
                format!("OpenBoard {}.json", project.name.replace(['"', '/', '\\'], "")),
            ))
        }
        None => Ok((store.export_json()?, "OpenBoard.json".to_string())),
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        json,
    )
        .into_response())
}

fn args<T: DeserializeOwned>(body: &Value) -> Result<T, Failure> {
    Ok(serde_json::from_value(body.clone())?)
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
struct Moved {
    id: String,
    index: u32,
}

#[derive(Deserialize)]
struct CreateProject {
    name: String,
    #[serde(default)]
    key: String,
    #[serde(default)]
    icon: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    theme_colors: Vec<String>,
    #[serde(default)]
    theme_mode: ThemeMode,
    #[serde(default = "half")]
    theme_intensity: i64,
    #[serde(default)]
    theme_grain: i64,
}

fn half() -> i64 {
    50
}

#[derive(Deserialize)]
struct CreateTask {
    lane_id: String,
    title: String,
    #[serde(default)]
    at_top: bool,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    kind: Option<TaskKind>,
    #[serde(default)]
    priority: Option<Priority>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    module_id: Option<String>,
    #[serde(default)]
    label_ids: Vec<String>,
}

/// Fields of a task the web app may change, as a patch: only the ones present change, so two
/// devices editing different fields of one task don't undo each other.
fn patch_task(task: &mut TaskItem, patch: &Map<String, Value>) -> Result<(), Failure> {
    fn text(value: &Value, field: &str) -> Result<String, Failure> {
        value.as_str().map(str::to_string).ok_or_else(|| invalid(format!("{field} must be text.")))
    }
    fn optional(value: &Value, field: &str) -> Result<Option<String>, Failure> {
        match value {
            Value::Null => Ok(None),
            Value::String(s) if s.is_empty() => Ok(None),
            other => text(other, field).map(Some),
        }
    }
    for (field, value) in patch {
        match field.as_str() {
            "op" | "id" | "lane_id" | "label_ids" => {}
            "title" => task.title = text(value, field)?,
            "notes" => task.notes = text(value, field)?,
            "kind" => task.kind = serde_json::from_value(value.clone())?,
            "priority" => task.priority = serde_json::from_value(value.clone())?,
            "due_date" => task.due_date = optional(value, field)?,
            "module_id" => task.module_id = optional(value, field)?,
            "estimate_minutes" => task.estimate_minutes = serde_json::from_value(value.clone())?,
            other => {
                return Err(invalid(format!("A task has no field '{other}' to change here.")));
            }
        }
    }
    Ok(())
}

pub async fn call(Extension(state): Extension<Ws>, Json(body): Json<Value>) -> Answer {
    let op = body.get("op").and_then(Value::as_str).unwrap_or_default().to_string();
    let reads = matches!(
        op.as_str(),
        "archived_tasks"
            | "history"
            | "markdown"
            | "markdown_presets"
            | "search"
            | "suggest_key"
            | "task"
            | "today"
            | "weekly_review"
            | "reminder_settings"
            | "test_reminder"
            | "timesheet"
            | "calendar"
            | "time_entries"
            | "calendar_export"
    );
    let shared = state.clone();
    let result = blocking(&state, move |store| run(store, &op, &body)).await;
    if result.is_ok() && !reads {
        shared.changed();
    }
    result.map(Json)
}

fn run(store: &ProjectStore, op: &str, body: &Value) -> Result<Value, Failure> {
    let value = match op {
        // Reading
        "task" => json!(store.task(args::<Id>(body)?.id)?),
        "archived_tasks" => {
            #[derive(Deserialize)]
            struct A {
                project_id: Option<String>,
            }
            let a: A = args(body)?;
            let projects = match a.project_id {
                Some(id) => vec![id],
                None => store.projects(true)?.into_iter().map(|p| p.id).collect(),
            };
            let mut tasks = Vec::new();
            for id in projects {
                tasks.extend(store.archived_tasks(id)?);
            }
            json!(tasks)
        }
        "history" => json!(store.task_history(args::<Id>(body)?.id)?),
        "markdown" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
                #[serde(default)]
                options: MarkdownOptions,
            }
            let a: A = args(body)?;
            json!({ "markdown": store.export_project_markdown(a.project_id, a.options)? })
        }
        "markdown_presets" => json!(store.markdown_presets()?),
        "save_markdown_preset" => {
            #[derive(Deserialize)]
            struct A {
                name: String,
                #[serde(default)]
                options: MarkdownOptions,
            }
            let a: A = args(body)?;
            json!(store.save_markdown_preset(a.name, a.options)?)
        }
        // Today
        "today" => {
            #[derive(Deserialize)]
            struct A {
                day: String,
            }
            json!(store.today_plan(args::<A>(body)?.day)?)
        }
        "plan_task" | "unplan_task" => {
            #[derive(Deserialize)]
            struct A {
                day: String,
                task_id: String,
            }
            let a: A = args(body)?;
            if op == "plan_task" {
                json!(store.plan_task(a.day, a.task_id)?)
            } else {
                json!(store.unplan_task(a.day, a.task_id)?)
            }
        }
        "set_day_plan" => {
            #[derive(Deserialize)]
            struct A {
                day: String,
                task_ids: Vec<String>,
            }
            let a: A = args(body)?;
            json!(store.set_day_plan(a.day, a.task_ids)?)
        }
        "move_open_plan" => {
            #[derive(Deserialize)]
            struct A {
                from: String,
                to: String,
            }
            let a: A = args(body)?;
            json!({ "moved": store.move_open_plan(a.from, a.to)? })
        }
        "weekly_review" => {
            #[derive(Deserialize)]
            struct A {
                day: String,
                #[serde(default)]
                utc_offset_minutes: i32,
            }
            let a: A = args(body)?;
            json!(store.weekly_review(a.day, a.utc_offset_minutes)?)
        }
        // Time
        "start_timer" => {
            #[derive(Deserialize)]
            struct A {
                task_id: String,
            }
            json!(store.start_timer(args::<A>(body)?.task_id)?)
        }
        "stop_timer" => json!(store.stop_timer()?),
        "save_time_entry" => {
            #[derive(Deserialize)]
            struct A {
                entry: openboard_core::TimeEntry,
            }
            json!(store.save_time_entry(args::<A>(body)?.entry)?)
        }
        "delete_time_entry" => {
            store.delete_time_entry(args::<Id>(body)?.id)?;
            json!({})
        }
        "time_entries" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
            }
            json!(store.time_entries(args::<A>(body)?.project_id)?)
        }
        "timesheet" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
                #[serde(default)]
                options: openboard_core::TimesheetOptions,
            }
            let a: A = args(body)?;
            json!({ "text": store.timesheet(a.project_id, a.options)? })
        }
        "task_event" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                #[serde(default)]
                options: openboard_core::EventOptions,
            }
            let a = args::<A>(body)?;
            let task = store.task(a.id.clone())?;
            let key =
                store.projects(true)?.into_iter().find(|p| p.id == task.project_id).map(|p| p.key).unwrap_or_default();
            json!({ "text": store.task_event(a.id, a.options)?, "name": openboard_core::event_file_name(&task, &key) })
        }
        "calendar_export" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                options: openboard_core::CalendarExportOptions,
            }
            json!({ "pages": store.calendar_export(args::<A>(body)?.options)? })
        }
        "calendar" => {
            #[derive(Deserialize)]
            struct A {
                #[serde(default)]
                project_id: String,
                month: String,
                #[serde(default)]
                today: String,
                #[serde(default = "yes")]
                include_done: bool,
            }
            fn yes() -> bool {
                true
            }
            let a: A = args(body)?;
            json!(store.calendar(a.project_id, a.month, a.today, a.include_done)?)
        }
        "reminder_settings" => json!(store.reminder_settings()?),
        "save_reminder_settings" => {
            #[derive(Deserialize)]
            struct A {
                settings: openboard_core::ReminderSettings,
            }
            json!(store.save_reminder_settings(args::<A>(body)?.settings)?)
        }
        "test_reminder" => {
            let settings = store.reminder_settings_with_secret()?;
            crate::reminders::send_test(store, &settings).map_err(invalid)?;
            json!({ "sent": true })
        }
        "delete_markdown_preset" => {
            store.delete_markdown_preset(args::<Id>(body)?.id)?;
            json!({})
        }
        "search" => {
            #[derive(Deserialize)]
            struct A {
                query: String,
                #[serde(default = "twenty")]
                limit: u32,
            }
            fn twenty() -> u32 {
                20
            }
            let a: A = args(body)?;
            let found = store.search(a.query, a.limit.min(200))?;
            json!({ "projects": found.projects, "tasks": found.tasks, "modules": found.modules })
        }
        "suggest_key" => {
            #[derive(Deserialize)]
            struct A {
                name: String,
            }
            json!(store.suggest_project_key(args::<A>(body)?.name)?)
        }

        // Projects
        "create_project" => {
            let a: CreateProject = args(body)?;
            json!(store.create_project_from(NewProject {
                name: a.name,
                key: a.key,
                icon: a.icon,
                color: a.color,
                theme_colors: a.theme_colors,
                theme_mode: a.theme_mode,
                theme_intensity: a.theme_intensity,
                theme_grain: a.theme_grain,
            })?)
        }
        "update_project" => {
            // A patch over the saved project, like tasks.
            let id = args::<Id>(body)?.id;
            let saved = store.projects(true)?.into_iter().find(|p| p.id == id).ok_or(CoreError::NotFound { id })?;
            let mut merged = serde_json::to_value(&saved)?;
            for (field, value) in body.as_object().into_iter().flatten() {
                if field != "op" && field != "id" {
                    merged[field] = value.clone();
                }
            }
            let project: Project = serde_json::from_value(merged)?;
            if project.archived != saved.archived {
                store.set_project_archived(project.id.clone(), project.archived)?;
            }
            json!(store.update_project(project)?)
        }
        "move_project" => {
            let a: Moved = args(body)?;
            json!(store.move_project(a.id, a.index)?)
        }
        "set_project_archived" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                archived: bool,
            }
            let a: A = args(body)?;
            json!(store.set_project_archived(a.id, a.archived)?)
        }
        "delete_project" => {
            store.delete_project(args::<Id>(body)?.id)?;
            Value::Null
        }

        // Lanes
        "create_lane" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
                name: String,
                status: TaskStatus,
            }
            let a: A = args(body)?;
            json!(store.create_lane(a.project_id, a.name, a.status)?)
        }
        "rename_lane" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                name: String,
            }
            let a: A = args(body)?;
            json!(store.rename_lane(a.id, a.name)?)
        }
        "move_lane" => {
            let a: Moved = args(body)?;
            json!(store.move_lane(a.id, a.index)?)
        }
        "delete_lane" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                move_to: String,
            }
            let a: A = args(body)?;
            store.delete_lane(a.id, a.move_to)?;
            Value::Null
        }

        // Labels
        "create_label" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
                name: String,
                color: String,
            }
            let a: A = args(body)?;
            json!(store.create_label(a.project_id, a.name, a.color)?)
        }
        "update_label" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                name: Option<String>,
                color: Option<String>,
            }
            let a: A = args(body)?;
            let saved = find_label(store, &a.id)?;
            json!(store.update_label(TaskLabel {
                name: a.name.unwrap_or(saved.name.clone()),
                color: a.color.unwrap_or(saved.color.clone()),
                ..saved
            })?)
        }
        "delete_label" => {
            store.delete_label(args::<Id>(body)?.id)?;
            Value::Null
        }

        // Modules
        "create_module" => {
            #[derive(Deserialize)]
            struct A {
                project_id: String,
                name: String,
                #[serde(default)]
                description: String,
            }
            let a: A = args(body)?;
            json!(store.create_module(a.project_id, a.name, a.description)?)
        }
        // Templates
        "save_board_template" | "save_module_template" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                #[serde(default)]
                name: String,
                #[serde(default)]
                description: String,
            }
            let a: A = args(body)?;
            if op == "save_board_template" {
                json!(store.save_board_template(a.id, a.name, a.description)?)
            } else {
                json!(store.save_module_template(a.id, a.name, a.description)?)
            }
        }
        "create_project_from_template" => {
            #[derive(Deserialize)]
            struct A {
                template_id: String,
                name: String,
                #[serde(default)]
                key: String,
            }
            let a: A = args(body)?;
            json!(store.create_project_from_template(a.template_id, a.name, a.key)?)
        }
        "add_template_to_project" => {
            #[derive(Deserialize)]
            struct A {
                template_id: String,
                project_id: String,
            }
            let a: A = args(body)?;
            json!(store.add_template_to_project(a.template_id, a.project_id)?)
        }
        "rename_template" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                name: String,
                #[serde(default)]
                description: String,
            }
            let a: A = args(body)?;
            json!(store.rename_template(a.id, a.name, a.description)?)
        }
        "delete_template" => {
            store.delete_template(args::<Id>(body)?.id)?;
            json!({})
        }
        "update_module" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                name: Option<String>,
                description: Option<String>,
            }
            let a: A = args(body)?;
            let mut saved = None;
            for project in store.projects(true)? {
                if let Some(module) = store.modules(project.id)?.into_iter().find(|m| m.id == a.id) {
                    saved = Some(module);
                    break;
                }
            }
            let mut module = saved.ok_or(CoreError::NotFound { id: a.id })?;
            if let Some(name) = a.name {
                module.name = name;
            }
            if let Some(description) = a.description {
                module.description = description;
            }
            json!(store.update_module(module)?)
        }
        "delete_module" => {
            store.delete_module(args::<Id>(body)?.id)?;
            Value::Null
        }

        // Tasks
        "create_task" => {
            let a: CreateTask = args(body)?;
            let mut task = store.create_task(a.lane_id, a.title, a.at_top)?;
            let edited = !a.notes.is_empty()
                || a.kind.is_some()
                || a.priority.is_some()
                || a.due_date.is_some()
                || a.module_id.is_some();
            if edited {
                task.notes = a.notes;
                task.kind = a.kind.unwrap_or(task.kind);
                task.priority = a.priority.unwrap_or(task.priority);
                task.due_date = a.due_date.filter(|d| !d.is_empty());
                task.module_id = a.module_id.filter(|m| !m.is_empty());
                task = store.update_task(task)?;
            }
            if !a.label_ids.is_empty() {
                task = store.set_task_labels(task.id, a.label_ids)?;
            }
            json!(task)
        }
        "update_task" => {
            let id = args::<Id>(body)?.id;
            let patch = body.as_object().cloned().unwrap_or_default();
            let mut task = store.task(id.clone())?;
            patch_task(&mut task, &patch)?;
            let mut task = store.update_task(task)?;
            if let Some(labels) = patch.get("label_ids") {
                task = store.set_task_labels(id.clone(), serde_json::from_value(labels.clone())?)?;
            }
            if let Some(lane) = patch.get("lane_id").and_then(Value::as_str).filter(|l| *l != task.lane_id) {
                // Into another lane: at the top of its open work, as the desktop app does.
                task = store.move_task(id, lane.to_string(), 0)?;
            }
            json!(task)
        }
        "move_task" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                lane_id: String,
                index: u32,
            }
            let a: A = args(body)?;
            json!(store.move_task(a.id, a.lane_id, a.index)?)
        }
        "set_task_status" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                status: TaskStatus,
            }
            let a: A = args(body)?;
            json!(store.set_task_status(a.id, a.status)?)
        }
        "set_task_labels" => {
            #[derive(Deserialize)]
            struct A {
                id: String,
                label_ids: Vec<String>,
            }
            let a: A = args(body)?;
            json!(store.set_task_labels(a.id, a.label_ids)?)
        }
        "archive_task" => json!(store.archive_task(args::<Id>(body)?.id)?),
        "restore_task" => json!(store.restore_task(args::<Id>(body)?.id)?),
        "delete_task" => {
            store.delete_task(args::<Id>(body)?.id)?;
            Value::Null
        }

        // Pins
        "pin" | "unpin" => {
            #[derive(Deserialize)]
            struct A {
                kind: PinKind,
                item_id: String,
            }
            let a: A = args(body)?;
            if op == "pin" {
                json!(store.pin_item(a.kind, a.item_id)?)
            } else {
                store.unpin_item(a.kind, a.item_id)?;
                Value::Null
            }
        }

        // Data
        "import" => {
            #[derive(Deserialize)]
            struct A {
                json: String,
                #[serde(default)]
                replace: bool,
            }
            let a: A = args(body)?;
            let summary = store.import_json(a.json, if a.replace { ImportMode::Replace } else { ImportMode::Merge })?;
            json!({ "projects": summary.projects, "tasks": summary.tasks })
        }

        "" => return Err(invalid("Say which action with \"op\".")),
        other => return Err(invalid(format!("There's no action called '{other}'."))),
    };
    Ok(value)
}

fn find_label(store: &ProjectStore, id: &str) -> Result<TaskLabel, Failure> {
    for project in store.projects(true)? {
        if let Some(label) = store.labels(project.id)?.into_iter().find(|l| l.id == id) {
            return Ok(label);
        }
    }
    Err(CoreError::NotFound { id: id.to_string() }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_and_calendar_ops_answer() {
        let store = ProjectStore::open(":memory:".into()).ok().unwrap();
        let project = store.create_project("Website".into()).ok().unwrap();
        let lane = store.lanes(project.id.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
        let task = store.create_task(lane.id, "Header".into(), false).ok().unwrap();
        run(&store, "patch_task", &json!({ "id": task.id, "due_date": "2026-12-10", "estimate_minutes": 120 })).ok();
        run(&store, "start_timer", &json!({ "task_id": task.id })).ok().unwrap();
        let stopped = run(&store, "stop_timer", &json!({})).ok().unwrap();
        assert!(stopped["ended_at"].is_i64());
        let options = json!({ "format": "grid", "month": "2026-12", "today": "2026-12-06" });
        let grid = run(&store, "calendar_export", &json!({ "options": options })).ok().unwrap();
        let text = grid["pages"][0].as_str().unwrap();
        assert!(text.starts_with("# December 2026"), "{text}");
        let pages =
            run(&store, "calendar_export", &json!({ "options": { "months": 2, "month": "2026-12" } })).ok().unwrap();
        assert_eq!(pages["pages"].as_array().unwrap().len(), 2);
        assert!(run(&store, "calendar_export", &json!({ "options": { "month": "soon" } })).is_err());
        let sheet = run(&store, "timesheet", &json!({ "project_id": project.id, "options": {} })).ok().unwrap();
        assert!(sheet["text"].as_str().unwrap().starts_with("# Timesheet — Website"));
    }
}
