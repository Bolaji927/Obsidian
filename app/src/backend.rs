//! Where the app's data lives: the local SQLite file (the core's `ProjectStore`), or an OpenBoard
//! server (`openboard-server`, such as the one on a TrueNAS box), shared with the web app and other
//! computers.
//!
//! Both answer the same calls with the same types, so the rest of the app doesn't know which one it
//! has. For a server, reads come from a copy of the server's state that is fetched again whenever the
//! server announces a change (server-sent events), and writes go to the server one action at a time.
//! The last copy is kept on disk, so the app opens with your work items even when the server can't
//! be reached. Changes to work items and day plans made then wait in an outbox and go to the server
//! when it's back (`offline.rs`); other changes need the server.

use std::io::BufRead;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openboard_core::{
    CalendarExportOptions, CalendarMonth, CoreError, ImportMode, ImportSummary, Lane, MarkdownOptions, MarkdownPreset,
    Module, NewProject, Pin, PinKind, Project, ProjectStore, Reminder, ReminderKind, ReminderSettings, SearchResults,
    TaskChange, TaskItem, TaskLabel, TaskStatus, Template, TimeEntry, TimesheetOptions, TodayEntry, TodayPlan,
    WeeklyReview,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::offline::{self, Change, Clash, Outbox, Plan, SyncReport};
use std::collections::HashMap;

pub enum Store {
    Local(Arc<ProjectStore>),
    Remote(Box<Remote>),
}

impl Store {
    pub fn is_remote(&self) -> bool {
        matches!(self, Store::Remote(_))
    }

    /// Changes waiting for the server.
    pub fn waiting(&self) -> usize {
        match self {
            Store::Local(_) => 0,
            Store::Remote(remote) => remote.waiting(),
        }
    }

    /// Whether the server answered lately; always true for the local file.
    pub fn online(&self) -> bool {
        match self {
            Store::Local(_) => true,
            Store::Remote(remote) => remote.online.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Forwards a call to the local store, or runs the server version.
macro_rules! either {
    ($self:ident, $local:ident => $l:expr, $remote:ident => $r:expr) => {
        match $self {
            Store::Local($local) => $l,
            Store::Remote($remote) => $r,
        }
    };
}

impl Store {
    /// The version of the data the app just loaded, for `changed_since`.
    pub fn seen_version(&self) -> i64 {
        match self {
            Store::Local(s) => s.data_version().unwrap_or_default(),
            Store::Remote(r) => r.copy.lock().unwrap().as_ref().map_or(-1, |c| c.revision),
        }
    }

    /// Whether someone else (an agent, the phone, another computer) changed the data since the app
    /// loaded `seen`, so the window should reload.
    pub fn changed_since(&self, seen: i64) -> bool {
        match self {
            Store::Local(s) => s.data_version().unwrap_or_default() != seen,
            Store::Remote(r) => {
                let live = r.live.load(Ordering::SeqCst);
                r.online.load(Ordering::Relaxed) && ((live >= 0 && live != seen) || r.stale.load(Ordering::SeqCst))
            }
        }
    }

    // ---------- Reading ----------

    pub fn projects(&self, include_archived: bool) -> Result<Vec<Project>, CoreError> {
        either!(self, s => s.projects(include_archived), r => r.read(|d| {
            let mut list: Vec<Project> = d.projects.iter().filter(|p| include_archived || !p.archived).cloned().collect();
            list.sort_by_key(|p| p.sort_order);
            list
        }))
    }
    pub fn lanes(&self, project_id: String) -> Result<Vec<Lane>, CoreError> {
        either!(self, s => s.lanes(project_id), r => r.read(|d| sorted(&d.lanes, |l| l.project_id == project_id, |l| l.sort_order)))
    }
    pub fn labels(&self, project_id: String) -> Result<Vec<TaskLabel>, CoreError> {
        either!(self, s => s.labels(project_id), r => r.read(|d| sorted(&d.labels, |l| l.project_id == project_id, |l| l.sort_order)))
    }
    pub fn modules(&self, project_id: String) -> Result<Vec<Module>, CoreError> {
        either!(self, s => s.modules(project_id), r => r.read(|d| sorted(&d.modules, |m| m.project_id == project_id, |m| m.sort_order)))
    }
    pub fn tasks(&self, project_id: String) -> Result<Vec<TaskItem>, CoreError> {
        either!(self, s => s.tasks(project_id), r => r.read(|d| sorted(&d.tasks, |t| t.project_id == project_id && t.archived_at.is_none(), |t| t.sort_order)))
    }
    pub fn pins(&self, project_id: String) -> Result<Vec<Pin>, CoreError> {
        either!(self, s => s.pins(project_id), r => r.read(|d| sorted(&d.pins, |p| p.project_id == project_id, |p| p.sort_order)))
    }
    pub fn templates(&self) -> Result<Vec<Template>, CoreError> {
        either!(self, s => s.templates(), r => r.read(|d| d.templates.clone()))
    }
    pub fn archived_tasks(&self, project_id: String) -> Result<Vec<TaskItem>, CoreError> {
        either!(self, s => s.archived_tasks(project_id), r => r.ask("archived_tasks", json!({ "project_id": project_id })))
    }
    pub fn task_history(&self, task_id: String) -> Result<Vec<TaskChange>, CoreError> {
        either!(self, s => s.task_history(task_id), r => r.ask("history", json!({ "id": task_id })))
    }
    pub fn search(&self, query: String, limit: u32) -> Result<SearchResults, CoreError> {
        either!(self, s => s.search(query, limit), r => {
            #[derive(Deserialize)]
            struct Found {
                projects: Vec<Project>,
                tasks: Vec<TaskItem>,
                modules: Vec<Module>,
            }
            let found: Found = r.ask("search", json!({ "query": query, "limit": limit }))?;
            Ok(SearchResults { projects: found.projects, tasks: found.tasks, modules: found.modules })
        })
    }
    pub fn suggest_project_key(&self, name: String) -> Result<String, CoreError> {
        either!(self, s => s.suggest_project_key(name), r => r.ask("suggest_key", json!({ "name": name })))
    }
    pub fn export_project_markdown(&self, project_id: String, options: MarkdownOptions) -> Result<String, CoreError> {
        either!(self, s => s.export_project_markdown(project_id, options), r => {
            let answer = r.call("markdown", json!({ "project_id": project_id, "options": options }))?;
            Ok(answer["markdown"].as_str().unwrap_or_default().to_string())
        })
    }

    pub fn markdown_presets(&self) -> Result<Vec<MarkdownPreset>, CoreError> {
        either!(self, s => s.markdown_presets(), r => r.ask("markdown_presets", json!({})))
    }

    pub fn save_markdown_preset(&self, name: String, options: MarkdownOptions) -> Result<MarkdownPreset, CoreError> {
        either!(self, s => s.save_markdown_preset(name, options), r => r.ask("save_markdown_preset", json!({ "name": name, "options": options })))
    }

    pub fn delete_markdown_preset(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_markdown_preset(id), r => r.call("delete_markdown_preset", json!({ "id": id })).map(|_| ()))
    }

    pub fn export_json(&self) -> Result<String, CoreError> {
        either!(self, s => s.export_json(), r => r.get_text("/api/export"))
    }
    pub fn export_project_json(&self, project_id: String) -> Result<String, CoreError> {
        either!(self, s => s.export_project_json(project_id), r => r.get_text(&format!("/api/export?project={project_id}")))
    }

    // ---------- Projects ----------

    pub fn create_project_from(&self, draft: NewProject) -> Result<Project, CoreError> {
        either!(self, s => s.create_project_from(draft), r => r.act("create_project", json!({
            "name": draft.name, "key": draft.key, "icon": draft.icon, "color": draft.color,
            "theme_colors": draft.theme_colors, "theme_mode": draft.theme_mode,
            "theme_intensity": draft.theme_intensity, "theme_grain": draft.theme_grain,
        })))
    }
    pub fn rename_project(&self, id: String, name: String) -> Result<Project, CoreError> {
        either!(self, s => s.rename_project(id, name), r => r.act("update_project", json!({ "id": id, "name": name })))
    }
    pub fn update_project(&self, project: Project) -> Result<Project, CoreError> {
        either!(self, s => s.update_project(project), r => {
            // Only what changed, so a theme edit here doesn't undo a rename made on the phone.
            let saved = r.read(|d| d.projects.iter().find(|p| p.id == project.id).cloned())?;
            let changes = diff(&saved, &project, &["name", "notes", "key", "icon", "color", "theme_colors", "theme_mode", "theme_intensity", "theme_grain"]);
            r.act("update_project", with_id(&project.id, changes))
        })
    }
    pub fn move_project(&self, id: String, index: u32) -> Result<Vec<Project>, CoreError> {
        either!(self, s => s.move_project(id, index), r => r.act("move_project", json!({ "id": id, "index": index })))
    }
    pub fn set_project_archived(&self, id: String, archived: bool) -> Result<Project, CoreError> {
        either!(self, s => s.set_project_archived(id, archived), r => r.act("set_project_archived", json!({ "id": id, "archived": archived })))
    }
    pub fn delete_project(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_project(id), r => r.act_unit("delete_project", json!({ "id": id })))
    }

    // ---------- Lanes ----------

    pub fn create_lane(&self, project_id: String, name: String, status: TaskStatus) -> Result<Lane, CoreError> {
        either!(self, s => s.create_lane(project_id, name, status), r => r.act("create_lane", json!({ "project_id": project_id, "name": name, "status": status })))
    }
    pub fn rename_lane(&self, id: String, name: String) -> Result<Lane, CoreError> {
        either!(self, s => s.rename_lane(id, name), r => r.act("rename_lane", json!({ "id": id, "name": name })))
    }
    pub fn delete_lane(&self, id: String, move_tasks_to: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_lane(id, move_tasks_to), r => r.act_unit("delete_lane", json!({ "id": id, "move_to": move_tasks_to })))
    }

    // ---------- Labels and modules ----------

    pub fn create_label(&self, project_id: String, name: String, color: String) -> Result<TaskLabel, CoreError> {
        either!(self, s => s.create_label(project_id, name, color), r => r.act("create_label", json!({ "project_id": project_id, "name": name, "color": color })))
    }
    pub fn update_label(&self, label: TaskLabel) -> Result<TaskLabel, CoreError> {
        either!(self, s => s.update_label(label), r => r.act("update_label", json!({ "id": label.id, "name": label.name, "color": label.color })))
    }
    pub fn delete_label(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_label(id), r => r.act_unit("delete_label", json!({ "id": id })))
    }
    pub fn save_board_template(&self, project_id: String, name: String) -> Result<Template, CoreError> {
        either!(self, s => s.save_board_template(project_id, name, String::new()), r => r.act("save_board_template", json!({ "id": project_id, "name": name })))
    }
    pub fn save_module_template(&self, module_id: String, name: String) -> Result<Template, CoreError> {
        either!(self, s => s.save_module_template(module_id, name, String::new()), r => r.act("save_module_template", json!({ "id": module_id, "name": name })))
    }
    pub fn create_project_from_template(
        &self,
        template_id: String,
        name: String,
        key: String,
    ) -> Result<Project, CoreError> {
        either!(self, s => s.create_project_from_template(template_id, name, key), r => r.act("create_project_from_template", json!({ "template_id": template_id, "name": name, "key": key })))
    }
    pub fn add_template_to_project(&self, template_id: String, project_id: String) -> Result<Vec<Module>, CoreError> {
        either!(self, s => s.add_template_to_project(template_id, project_id), r => r.act("add_template_to_project", json!({ "template_id": template_id, "project_id": project_id })))
    }
    pub fn delete_template(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_template(id), r => r.act_unit("delete_template", json!({ "id": id })))
    }
    pub fn create_module(&self, project_id: String, name: String, description: String) -> Result<Module, CoreError> {
        either!(self, s => s.create_module(project_id, name, description), r => r.act("create_module", json!({ "project_id": project_id, "name": name, "description": description })))
    }
    pub fn update_module(&self, module: Module) -> Result<Module, CoreError> {
        either!(self, s => s.update_module(module), r => r.act("update_module", json!({ "id": module.id, "name": module.name, "description": module.description })))
    }
    pub fn delete_module(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_module(id), r => r.act_unit("delete_module", json!({ "id": id })))
    }

    // ---------- Tasks ----------

    // Work items change offline too: see `Remote::write`.
    pub fn create_task(&self, lane_id: String, title: String, at_top: bool) -> Result<TaskItem, CoreError> {
        either!(self, s => s.create_task(lane_id, title, at_top), r => r.write(
            || r.act("create_task", json!({ "lane_id": lane_id, "title": title, "at_top": at_top })),
            |_| Ok(Change::Create { local_id: offline::local_id(), lane_id: lane_id.clone(), title: title.clone(), at_top }),
            |made| made.ok_or_else(|| CoreError::NotFound { id: lane_id.clone() }),
        ))
    }
    pub fn update_task(&self, task: TaskItem) -> Result<TaskItem, CoreError> {
        either!(self, s => s.update_task(task), r => {
            // Only the fields that changed, as the web app sends them.
            let saved = r.read(|d| d.tasks.iter().find(|t| t.id == task.id).cloned())?;
            let changes = diff(&saved, &task, &offline::FIELDS);
            if changes.is_empty() {
                return Ok(task);
            }
            let base = saved.as_ref().map(|saved| {
                let before = serde_json::to_value(saved).unwrap_or(Value::Null);
                changes.keys().map(|k| (k.clone(), before.get(k).cloned().unwrap_or(Value::Null))).collect()
            }).unwrap_or_default();
            r.write(
                || r.act("update_task", with_id(&task.id, changes.clone())),
                |_| Ok(Change::Update { id: task.id.clone(), base, changes: changes.clone() }),
                |item| item.ok_or_else(|| CoreError::NotFound { id: task.id.clone() }),
            )
        })
    }
    pub fn set_task_labels(&self, task_id: String, label_ids: Vec<String>) -> Result<TaskItem, CoreError> {
        either!(self, s => s.set_task_labels(task_id, label_ids), r => r.write(
            || r.act("set_task_labels", json!({ "id": task_id, "label_ids": label_ids })),
            |copy| {
                let base = copy.tasks.iter().find(|t| t.id == task_id).map(|t| t.label_ids.clone()).unwrap_or_default();
                Ok(Change::Labels { id: task_id.clone(), base, label_ids: label_ids.clone() })
            },
            |item| item.ok_or_else(|| CoreError::NotFound { id: task_id.clone() }),
        ))
    }
    pub fn move_task(&self, id: String, lane_id: String, index: u32) -> Result<TaskItem, CoreError> {
        either!(self, s => s.move_task(id, lane_id, index), r => r.write(
            || r.act("move_task", json!({ "id": id, "lane_id": lane_id, "index": index })),
            |copy| {
                let base_lane = copy.tasks.iter().find(|t| t.id == id).map(|t| t.lane_id.clone()).ok_or_else(|| CoreError::NotFound { id: id.clone() })?;
                Ok(Change::Move { id: id.clone(), base_lane, lane_id: lane_id.clone(), index })
            },
            |item| item.ok_or_else(|| CoreError::NotFound { id: id.clone() }),
        ))
    }
    pub fn set_task_status(&self, id: String, status: TaskStatus) -> Result<TaskItem, CoreError> {
        either!(self, s => s.set_task_status(id, status), r => r.write(
            || r.act("set_task_status", json!({ "id": id, "status": status })),
            |copy| {
                // Offline: the first lane of that status, on top.
                let task = copy.tasks.iter().find(|t| t.id == id).ok_or_else(|| CoreError::NotFound { id: id.clone() })?;
                let lane = sorted(&copy.lanes, |l| l.project_id == task.project_id && l.status == status, |l| l.sort_order)
                    .into_iter().next().ok_or_else(|| failure("No lane has that status."))?;
                Ok(Change::Move { id: id.clone(), base_lane: task.lane_id.clone(), lane_id: lane.id, index: 0 })
            },
            |item| item.ok_or_else(|| CoreError::NotFound { id: id.clone() }),
        ))
    }
    pub fn archive_task(&self, id: String) -> Result<TaskItem, CoreError> {
        either!(self, s => s.archive_task(id), r => r.write(
            || r.act("archive_task", json!({ "id": id })),
            |_| Ok(Change::Archive { id: id.clone() }),
            |item| item.ok_or_else(|| CoreError::NotFound { id: id.clone() }),
        ))
    }
    pub fn restore_task(&self, id: String) -> Result<TaskItem, CoreError> {
        either!(self, s => s.restore_task(id), r => r.write(
            || r.act("restore_task", json!({ "id": id })),
            |copy| match copy.tasks.iter().any(|t| t.id == id) {
                // Only items archived offline are in our copy.
                true => Ok(Change::Restore { id: id.clone() }),
                false => Err(CoreError::Storage { message: "Offline: restoring this needs the server.".into() }),
            },
            |item| item.ok_or_else(|| CoreError::NotFound { id: id.clone() }),
        ))
    }
    pub fn delete_task(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_task(id), r => r.act_unit("delete_task", json!({ "id": id })))
    }

    // ---------- Today ----------

    /// The day's view. On a server it's worked out from our copy, so it shows offline too.
    pub fn today_plan(&self, day: String) -> Result<TodayPlan, CoreError> {
        either!(self, s => s.today_plan(day), r => r.read(|d| {
            let archived: std::collections::HashSet<&str> =
                d.projects.iter().filter(|p| p.archived).map(|p| p.id.as_str()).collect();
            let tasks: Vec<TaskItem> = d.tasks.iter().filter(|t| !archived.contains(t.project_id.as_str())).cloned().collect();
            openboard_core::compose_today(&day, &d.today, &tasks)
        }))
    }
    pub fn plan_task(&self, day: String, task_id: String) -> Result<(), CoreError> {
        either!(self, s => s.plan_task(day, task_id).map(|_| ()), r => r.write(
            || r.act_unit("plan_task", json!({ "day": day, "task_id": task_id })),
            |copy| {
                let mut ids = offline::plan_ids(copy, &day);
                if !ids.contains(&task_id) {
                    ids.push(task_id.clone());
                }
                Ok(Change::SetPlan { day: day.clone(), task_ids: ids })
            },
            |_| Ok(()),
        ))
    }
    pub fn unplan_task(&self, day: String, task_id: String) -> Result<(), CoreError> {
        either!(self, s => s.unplan_task(day, task_id).map(|_| ()), r => r.write(
            || r.act_unit("unplan_task", json!({ "day": day, "task_id": task_id })),
            |copy| {
                let ids = offline::plan_ids(copy, &day).into_iter().filter(|id| *id != task_id).collect();
                Ok(Change::SetPlan { day: day.clone(), task_ids: ids })
            },
            |_| Ok(()),
        ))
    }
    pub fn set_day_plan(&self, day: String, task_ids: Vec<String>) -> Result<(), CoreError> {
        either!(self, s => s.set_day_plan(day, task_ids).map(|_| ()), r => r.write(
            || r.act_unit("set_day_plan", json!({ "day": day, "task_ids": task_ids })),
            |_| Ok(Change::SetPlan { day: day.clone(), task_ids: task_ids.clone() }),
            |_| Ok(()),
        ))
    }
    pub fn move_open_plan(&self, from: String, to: String) -> Result<u32, CoreError> {
        either!(self, s => s.move_open_plan(from, to), r => {
            if r.online.load(Ordering::Relaxed) && r.waiting() == 0 {
                match r.call("move_open_plan", json!({ "from": from, "to": to })) {
                    Ok(answer) => {
                        r.stale.store(true, Ordering::SeqCst);
                        return Ok(answer["moved"].as_u64().unwrap_or_default() as u32);
                    }
                    Err(CoreError::Storage { .. }) if !r.online.load(Ordering::Relaxed) => {}
                    Err(error) => return Err(error),
                }
            }
            // Offline: as two plan changes.
            let (from_ids, to_ids, open) = r.read(|d| {
                let open: Vec<String> = offline::plan_ids(d, &from)
                    .into_iter()
                    .filter(|id| d.tasks.iter().any(|t| t.id == *id && t.status != TaskStatus::Done && t.archived_at.is_none()))
                    .collect();
                (offline::plan_ids(d, &from), offline::plan_ids(d, &to), open)
            })?;
            let mut target = to_ids;
            target.extend(open.iter().filter(|id| !target.contains(id)).cloned().collect::<Vec<_>>());
            let remaining = from_ids.into_iter().filter(|id| !open.contains(id)).collect();
            self.set_day_plan(to, target)?;
            self.set_day_plan(from, remaining)?;
            Ok(open.len() as u32)
        })
    }
    /// The prompt for a time of day. On a server the day's prompts come from our copy too.
    pub fn reminder(
        &self,
        kind: ReminderKind,
        day: String,
        utc_offset_minutes: i32,
    ) -> Result<Option<Reminder>, CoreError> {
        either!(self, s => s.reminder(kind, day, utc_offset_minutes), r => {
            if kind == ReminderKind::WeeklyReview {
                let review = self.weekly_review(day, utc_offset_minutes)?;
                return Ok(Some(Reminder { kind, title: "Your week".into(), body: review.summary }));
            }
            let plan = self.today_plan(day)?;
            let keys = r.read(|d| d.projects.iter().map(|p| (p.id.clone(), p.key.clone())).collect())?;
            Ok(openboard_core::today_reminder(kind, &plan, &keys))
        })
    }
    pub fn weekly_review(&self, day: String, utc_offset_minutes: i32) -> Result<WeeklyReview, CoreError> {
        either!(self, s => s.weekly_review(day, utc_offset_minutes), r => {
            if !r.online.load(Ordering::Relaxed) {
                // Offline: from our copy.
                return r.read(|d| {
                    let keys = d.projects.iter().map(|p| (p.id.clone(), p.key.clone())).collect();
                    let lanes = d.lanes.iter().map(|l| (l.id.clone(), l.name.clone())).collect();
                    let mut names: HashMap<String, String> = d.projects.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
                    names.extend(d.modules.iter().map(|m| (m.id.clone(), m.name.clone())));
                    let tasks: Vec<TaskItem> = d.tasks.iter().filter(|t| t.archived_at.is_none()).cloned().collect();
                    openboard_core::weekly_review(&day, utc_offset_minutes, &d.today, &tasks, &keys, &lanes, &d.time, &names)
                });
            }
            r.ask("weekly_review", json!({ "day": day, "utc_offset_minutes": utc_offset_minutes }))
        })
    }
    pub fn reminder_settings(&self) -> Result<ReminderSettings, CoreError> {
        either!(self, s => s.reminder_settings(), r => r.ask("reminder_settings", json!({})))
    }
    pub fn save_reminder_settings(&self, settings: ReminderSettings) -> Result<ReminderSettings, CoreError> {
        either!(self, s => s.save_reminder_settings(settings), r => r.ask("save_reminder_settings", json!({ "settings": settings })))
    }
    /// A test push from the server; phone reminders need one.
    pub fn test_reminder(&self) -> Result<(), CoreError> {
        either!(self, _s => Err(failure("Phone reminders come from your OpenBoard server. Connect to it in Settings › Sync first.")), r => r.call("test_reminder", json!({})).map(|_| ()))
    }

    // ---------- Calendar ----------

    /// A month of due dates for a project, or every active project when `project_id` is empty. On a
    /// server it's worked out from our copy, so it shows offline too.
    pub fn calendar(
        &self,
        project_id: String,
        month: String,
        today: String,
        include_done: bool,
    ) -> Result<CalendarMonth, CoreError> {
        either!(self, s => s.calendar(project_id, month, today, include_done), r => r.read(|d| {
            let archived: std::collections::HashSet<&str> =
                d.projects.iter().filter(|p| p.archived).map(|p| p.id.as_str()).collect();
            let tasks: Vec<TaskItem> = d.tasks.iter()
                .filter(|t| !archived.contains(t.project_id.as_str()) && (project_id.is_empty() || t.project_id == project_id))
                .cloned().collect();
            openboard_core::calendar_month(&month, &today, &tasks, include_done)
        })?)
    }

    /// The calendar export's pages (see the core's `calendar_export`). On a server it's made from our
    /// copy, so it works offline too.
    pub fn calendar_export(&self, options: CalendarExportOptions) -> Result<Vec<String>, CoreError> {
        either!(self, s => s.calendar_export(options), r => r.read(|d| {
            for id in &options.project_ids {
                if !d.projects.iter().any(|p| &p.id == id) {
                    return Err(CoreError::NotFound { id: id.clone() });
                }
            }
            let projects: Vec<Project> = sorted(
                &d.projects,
                |p| !p.archived && (options.project_ids.is_empty() || options.project_ids.contains(&p.id)),
                |p| p.sort_order,
            );
            let minutes: std::collections::HashMap<String, i64> =
                openboard_core::task_totals(&d.time, now_millis()).into_iter().map(|(id, t)| (id, t.minutes)).collect();
            openboard_core::calendar_export(
                &openboard_core::CalendarSource { projects: &projects, tasks: &d.tasks, minutes: &minutes },
                &options,
            )
        })?)
    }

    // ---------- Time ----------

    /// Every time entry of a project's work items (archived ones too, locally).
    pub fn time_entries(&self, project_id: String) -> Result<Vec<TimeEntry>, CoreError> {
        either!(self, s => s.time_entries(project_id), r => r.read(|d| {
            let ids: std::collections::HashSet<&str> =
                d.tasks.iter().filter(|t| t.project_id == project_id).map(|t| t.id.as_str()).collect();
            let mut list: Vec<TimeEntry> = d.time.iter().filter(|e| ids.contains(e.task_id.as_str())).cloned().collect();
            list.sort_by_key(|e| e.started_at);
            list
        }))
    }
    /// Every time entry, for the totals on cards and the running timer.
    pub fn all_time_entries(&self) -> Result<Vec<TimeEntry>, CoreError> {
        either!(self, s => s.all_time_entries(), r => r.read(|d| d.time.clone()))
    }
    pub fn task_time_entries(&self, task_id: String) -> Result<Vec<TimeEntry>, CoreError> {
        either!(self, s => s.task_time_entries(task_id), r => r.read(|d| {
            let mut list: Vec<TimeEntry> = d.time.iter().filter(|e| e.task_id == task_id).cloned().collect();
            list.sort_by_key(|e| e.started_at);
            list
        }))
    }
    pub fn running_timer(&self) -> Result<Option<TimeEntry>, CoreError> {
        either!(self, s => s.running_timer(), r => r.read(|d| d.time.iter().filter(|e| e.ended_at.is_none()).max_by_key(|e| e.started_at).cloned()))
    }
    /// Starts a timer now; the running one stops. Offline too.
    pub fn start_timer(&self, task_id: String) -> Result<TimeEntry, CoreError> {
        if let Some(running) = self.running_timer()?.filter(|e| e.task_id == task_id) {
            return Ok(running);
        }
        self.save_time_entry(TimeEntry {
            id: String::new(),
            task_id,
            started_at: now_millis(),
            ended_at: None,
            note: String::new(),
        })
    }
    /// Stops the running timer now, if any.
    pub fn stop_timer(&self) -> Result<Option<TimeEntry>, CoreError> {
        let Some(running) = self.running_timer()? else { return Ok(None) };
        let end = now_millis().max(running.started_at);
        self.save_time_entry(TimeEntry { ended_at: Some(end), ..running }).map(Some)
    }
    /// Makes or changes an entry. A new one gets its id here, so a copy sent twice stays one.
    pub fn save_time_entry(&self, entry: TimeEntry) -> Result<TimeEntry, CoreError> {
        let entry = TimeEntry { id: if entry.id.is_empty() { new_entry_id() } else { entry.id }, ..entry };
        either!(self, s => s.save_time_entry(entry), r => r.write(
            || r.act("save_time_entry", json!({ "entry": entry })),
            |_| Ok(Change::SaveTime { entry: entry.clone() }),
            |_| Ok(entry.clone()),
        ))
    }
    pub fn delete_time_entry(&self, id: String) -> Result<(), CoreError> {
        either!(self, s => s.delete_time_entry(id), r => r.write(
            || r.act_unit("delete_time_entry", json!({ "id": id })),
            |_| Ok(Change::DeleteTime { id: id.clone() }),
            |_| Ok(()),
        ))
    }
    /// A project's timesheet. On a server: the server's (it has archived work items' time too), or,
    /// offline, from our copy.
    pub fn timesheet(&self, project_id: String, options: TimesheetOptions) -> Result<String, CoreError> {
        either!(self, s => s.timesheet(project_id, options), r => {
            if r.online.load(Ordering::Relaxed) && r.waiting() == 0 {
                match r.call("timesheet", json!({ "project_id": project_id, "options": options })) {
                    Ok(answer) => return Ok(answer["text"].as_str().unwrap_or_default().to_string()),
                    Err(CoreError::Storage { .. }) if !r.online.load(Ordering::Relaxed) => {}
                    Err(error) => return Err(error),
                }
            }
            r.read(|d| {
                let project = d.projects.iter().find(|p| p.id == project_id).cloned().ok_or_else(|| CoreError::NotFound { id: project_id.clone() })?;
                let tasks: Vec<TaskItem> = d.tasks.iter().filter(|t| t.project_id == project_id).cloned().collect();
                let modules: Vec<(String, String)> = sorted(&d.modules, |m| m.project_id == project_id, |m| m.sort_order)
                    .into_iter().map(|m| (m.id, m.name)).collect();
                openboard_core::timesheet(&openboard_core::TimesheetSource {
                    project_name: &project.name,
                    project_key: &project.key,
                    tasks: &tasks,
                    modules: &modules,
                    entries: &d.time,
                    now: now_millis(),
                }, &options)
            })?
        })
    }

    // ---------- Pins and data ----------

    pub fn pin_item(&self, kind: PinKind, item_id: String) -> Result<Pin, CoreError> {
        either!(self, s => s.pin_item(kind, item_id), r => r.act("pin", json!({ "kind": kind, "item_id": item_id })))
    }
    pub fn unpin_item(&self, kind: PinKind, item_id: String) -> Result<(), CoreError> {
        either!(self, s => s.unpin_item(kind, item_id), r => r.act_unit("unpin", json!({ "kind": kind, "item_id": item_id })))
    }
    pub fn import_json(&self, json: String, mode: ImportMode) -> Result<ImportSummary, CoreError> {
        either!(self, s => s.import_json(json, mode), r => {
            #[derive(Deserialize)]
            struct Summary {
                projects: u32,
                tasks: u32,
            }
            let summary: Summary = r.act("import", json!({ "json": json, "replace": mode == ImportMode::Replace }))?;
            Ok(ImportSummary { projects: summary.projects, tasks: summary.tasks })
        })
    }
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

/// An id for a new time entry, unique enough across computers: the time and a random number.
fn new_entry_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher
        .write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let random = hasher.finish();
    let mut more = std::collections::hash_map::RandomState::new().build_hasher();
    more.write_u64(random);
    format!("time-{:x}-{random:016x}{:08x}", now_millis(), more.finish() as u32)
}

fn sorted<T: Clone>(items: &[T], keep: impl Fn(&T) -> bool, order: impl Fn(&T) -> i64) -> Vec<T> {
    let mut list: Vec<T> = items.iter().filter(|item| keep(item)).cloned().collect();
    list.sort_by_key(|item| order(item));
    list
}

/// The named fields of `edited` that differ from `saved` (all of them when there is no saved copy).
fn diff<T: Serialize>(saved: &Option<T>, edited: &T, fields: &[&str]) -> Map<String, Value> {
    let before = saved.as_ref().and_then(|s| serde_json::to_value(s).ok()).unwrap_or(Value::Null);
    let after = serde_json::to_value(edited).unwrap_or(Value::Null);
    fields
        .iter()
        .filter(|field| before.get(**field) != after.get(**field))
        .map(|field| (field.to_string(), after.get(*field).cloned().unwrap_or(Value::Null)))
        .collect()
}

fn with_id(id: &str, mut changes: Map<String, Value>) -> Value {
    changes.insert("id".into(), Value::String(id.into()));
    Value::Object(changes)
}

// ================= Server =================

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub projects: Vec<Project>,
    pub lanes: Vec<Lane>,
    pub labels: Vec<TaskLabel>,
    pub modules: Vec<Module>,
    /// Open work items. Ones archived offline stay here with `archived_at` until the server has them.
    pub tasks: Vec<TaskItem>,
    pub pins: Vec<Pin>,
    /// Older servers don't send templates.
    #[serde(default)]
    pub templates: Vec<Template>,
    /// Today plans from three weeks back; older servers don't send them.
    #[serde(default)]
    pub today: Vec<TodayEntry>,
    /// Every time entry; older servers don't send them.
    #[serde(default)]
    pub time: Vec<TimeEntry>,
    pub revision: i64,
}

pub struct Remote {
    pub url: String,
    token: String,
    /// For requests, through the proxy that reaches the server or directly (see `proxy.rs`). The
    /// event stream swaps it when the way to the server changes, say from the office to home.
    agent: Arc<Mutex<ureq::Agent>>,
    /// That route: a proxy, or `None` for a direct connection.
    route: Option<ureq::Proxy>,
    copy: Mutex<Option<Snapshot>>,
    /// Our copy is older than the server's data (we just changed something).
    stale: Arc<AtomicBool>,
    /// The server's latest revision, from its event stream.
    live: Arc<AtomicI64>,
    online: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Changes made while the server was away, waiting to be sent.
    outbox: Mutex<Outbox>,
}

/// The agent for requests: a 15 s limit for each.
fn request_agent(route: Option<ureq::Proxy>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .proxy(route)
        .build()
        .into()
}

/// The agent for the event stream, which stays open: no overall limit, but the server sends a
/// keep-alive every 20 s, so silence for longer means the link is gone.
fn events_agent(route: Option<ureq::Proxy>) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_recv_body(Some(Duration::from_secs(45)))
        .http_status_as_error(false)
        .proxy(route)
        .build()
        .into()
}

pub fn failure(message: impl Into<String>) -> CoreError {
    CoreError::InvalidInput { message: message.into() }
}

/// `openboard.tail1234.ts.net` → `https://openboard.tail1234.ts.net`; no trailing slash.
pub fn normalize_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() || url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

impl Remote {
    /// Connects to a server: checks the address and token, and fetches its state. With
    /// `allow_offline`, a server that can't be reached still gives a Remote, working from the copy
    /// kept on disk last time, which catches up as soon as the server answers.
    pub fn connect(url: &str, token: &str, allow_offline: bool) -> Result<Remote, String> {
        let url = normalize_url(url);
        if url.is_empty() {
            return Err("Enter the server's address.".into());
        }
        Self::open(url, token, allow_offline).map_err(|(message, _)| message)
    }

    /// Like `connect`, for an address typed in Settings › Sync: one typed without http:// or https://
    /// is tried over HTTPS (Tailscale Serve), then over plain HTTP (a server on the local network,
    /// such as 192.168.1.20:7420).
    pub fn connect_typed(typed: &str, token: &str) -> Result<Remote, String> {
        let typed = typed.trim();
        let url = normalize_url(typed);
        if url.is_empty() {
            return Err("Enter the server's address.".into());
        }
        match Self::open(url.clone(), token, false) {
            Err((message, true)) if !typed.contains("://") => {
                let plain = format!("http://{}", url.trim_start_matches("https://"));
                Self::open(plain, token, false)
                    .map_err(|(other, unreachable)| if unreachable { message } else { other })
            }
            result => result.map_err(|(message, _)| message),
        }
    }

    /// Connects to exactly this address. The error says whether the server couldn't be reached at all.
    fn open(url: String, token: &str, allow_offline: bool) -> Result<Remote, (String, bool)> {
        // Through the proxy or directly, in the order `proxy::routes` gives; the first that reaches
        // the server is kept. An answer from the server (a wrong token, say) ends the search.
        let routes = crate::proxy::routes(&url);
        let last = routes.len() - 1;
        for (index, route) in routes.into_iter().enumerate() {
            let remote = Remote {
                url: url.clone(),
                token: token.trim().to_string(),
                agent: Arc::new(Mutex::new(request_agent(route.clone()))),
                route,
                copy: Mutex::new(None),
                stale: Arc::new(AtomicBool::new(true)),
                live: Arc::new(AtomicI64::new(-1)),
                online: Arc::new(AtomicBool::new(false)),
                stop: Arc::new(AtomicBool::new(false)),
                outbox: Mutex::new(Outbox::load(&url)),
            };
            match remote.fetch() {
                Err(_) if index < last && !remote.online.load(Ordering::Relaxed) => continue,
                result => return remote.finish(result, allow_offline),
            }
        }
        unreachable!("there is always at least one route")
    }

    /// Takes the first fetch's result: the server's data, or the copy saved last time when the
    /// server can't be reached and that is allowed.
    fn finish(self, result: Result<Snapshot, CoreError>, allow_offline: bool) -> Result<Remote, (String, bool)> {
        let remote = self;
        let url = remote.url.clone();
        match result {
            Ok(snapshot) => {
                remote.live.store(snapshot.revision, Ordering::SeqCst);
                *remote.copy.lock().unwrap() = Some(snapshot);
                remote.stale.store(false, Ordering::SeqCst);
                remote.replay();
            }
            Err(error) => {
                let unreachable = !remote.online.load(Ordering::Relaxed);
                let saved = std::fs::read_to_string(crate::paths::server_copy_file())
                    .ok()
                    .and_then(|text| serde_json::from_str::<(String, Snapshot)>(&text).ok())
                    .filter(|(saved_url, _)| *saved_url == url);
                match saved {
                    Some((_, snapshot)) if allow_offline && unreachable => {
                        *remote.copy.lock().unwrap() = Some(snapshot);
                        remote.replay();
                    }
                    _ if allow_offline && unreachable => {}
                    _ => return Err((error.to_string(), unreachable)),
                }
            }
        }
        remote.listen();
        Ok(remote)
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<String, CoreError> {
        // While the server is away, fail at once rather than freeze the window on every click. The
        // event stream notices when it's back.
        if path != "/api/state" && !self.online.load(Ordering::Relaxed) {
            return Err(CoreError::Storage {
                message: "Offline: changes need the server, which can't be reached.".into(),
            });
        }
        let address = format!("{}{}", self.url, path);
        let auth = format!("Bearer {}", self.token);
        let agent = self.agent.lock().unwrap().clone();
        let result = match body {
            Some(body) => agent.post(&address).header("Authorization", &auth).send_json(body),
            None if method == "GET" => agent.get(&address).header("Authorization", &auth).call(),
            None => agent.post(&address).header("Authorization", &auth).send_empty(),
        };
        let mut response = match result {
            Ok(response) => response,
            Err(error) => {
                self.online.store(false, Ordering::Relaxed);
                eprintln!("openboard: {address}: {error}");
                return Err(CoreError::Storage { message: format!("Can't reach {}.", self.url) });
            }
        };
        self.online.store(true, Ordering::Relaxed);
        let status = response.status().as_u16();
        let text = response.body_mut().with_config().limit(512 * 1024 * 1024).read_to_string().unwrap_or_default();
        match status {
            200..=299 => Ok(text),
            401 => Err(failure(
                "The server wants a token, or a different one (it may have been revoked). Set it in Settings › Sync.",
            )),
            _ => {
                let message = serde_json::from_str::<Value>(&text)
                    .ok()
                    .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
                    .unwrap_or_else(|| format!("The server answered {status}."));
                Err(failure(message))
            }
        }
    }

    fn get_text(&self, path: &str) -> Result<String, CoreError> {
        self.request("GET", path, None)
    }

    fn fetch(&self) -> Result<Snapshot, CoreError> {
        let text = self.get_text("/api/state")?;
        let snapshot: Snapshot =
            serde_json::from_str(&text).map_err(|e| failure(format!("The server sent something unexpected: {e}")))?;
        // Keep a copy on disk, so the app opens with your work items when the server is away.
        let path = crate::paths::server_copy_file();
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Ok(text) = serde_json::to_string(&(&self.url, &snapshot)) {
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                let _ = std::fs::rename(&temporary, &path);
            }
        }
        Ok(snapshot)
    }

    /// Answers a read from our copy, fetching a fresh one first when the server has moved on.
    fn read<T>(&self, pick: impl FnOnce(&Snapshot) -> T) -> Result<T, CoreError> {
        let mut copy = self.copy.lock().unwrap();
        let live = self.live.load(Ordering::SeqCst);
        let behind =
            copy.as_ref().is_none_or(|c| self.stale.load(Ordering::SeqCst) || (live >= 0 && c.revision != live));
        let reachable = self.online.load(Ordering::Relaxed) || copy.is_none();
        // Changes waiting in the outbox show in our copy only: keep it until they're sent.
        let waiting = copy.is_some() && !self.outbox.lock().unwrap().changes.is_empty();
        if behind && reachable && !waiting {
            match self.fetch() {
                Ok(snapshot) => {
                    // A change can land between the event and the fetch; take the newer revision.
                    self.live.fetch_max(snapshot.revision, Ordering::SeqCst);
                    *copy = Some(snapshot);
                    self.stale.store(false, Ordering::SeqCst);
                }
                Err(error) if copy.is_none() => return Err(error),
                Err(_) => {
                    // Offline: keep showing what we have, and don't try again until the server is back.
                    if let Some(c) = copy.as_mut() {
                        c.revision = live;
                    }
                    self.stale.store(false, Ordering::SeqCst);
                }
            }
        }
        Ok(pick(copy.as_ref().unwrap()))
    }

    fn call(&self, op: &str, mut args: Value) -> Result<Value, CoreError> {
        args["op"] = Value::String(op.into());
        let text = self.request("POST", "/api/call", Some(&args))?;
        serde_json::from_str(&text).map_err(|e| failure(format!("The server sent something unexpected: {e}")))
    }

    /// A read the copy can't answer (search, history, archived work items).
    fn ask<T: DeserializeOwned>(&self, op: &str, args: Value) -> Result<T, CoreError> {
        serde_json::from_value(self.call(op, args)?)
            .map_err(|e| failure(format!("The server sent something unexpected: {e}")))
    }

    /// A change: on success our copy is out of date until it's fetched again.
    fn act<T: DeserializeOwned>(&self, op: &str, args: Value) -> Result<T, CoreError> {
        let result = self.call(op, args)?;
        self.stale.store(true, Ordering::SeqCst);
        serde_json::from_value(result).map_err(|e| failure(format!("The server sent something unexpected: {e}")))
    }

    fn act_unit(&self, op: &str, args: Value) -> Result<(), CoreError> {
        self.call(op, args)?;
        self.stale.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Puts the outbox's changes on a copy fresh from the server or the disk, so it shows them.
    fn replay(&self) {
        let outbox = self.outbox.lock().unwrap();
        if let Some(copy) = self.copy.lock().unwrap().as_mut() {
            for change in &outbox.changes {
                let _ = offline::apply(copy, change);
            }
        }
    }

    pub fn waiting(&self) -> usize {
        self.outbox.lock().unwrap().changes.len()
    }

    /// A change to a work item or plan: sent at once when the server answers (and nothing is waiting
    /// before it), otherwise applied to our copy and kept in the outbox.
    fn write<T>(
        &self,
        send: impl FnOnce() -> Result<T, CoreError>,
        change: impl FnOnce(&Snapshot) -> Result<Change, CoreError>,
        done: impl FnOnce(Option<TaskItem>) -> Result<T, CoreError>,
    ) -> Result<T, CoreError> {
        if self.online.load(Ordering::Relaxed) && self.waiting() == 0 {
            match send() {
                // It couldn't be sent: the server went away just now. Keep it for later.
                Err(CoreError::Storage { .. }) if !self.online.load(Ordering::Relaxed) => {}
                result => return result,
            }
        }
        let item = {
            let mut copy = self.copy.lock().unwrap();
            let copy = copy.as_mut().ok_or_else(|| CoreError::Storage {
                message: "Offline, with no copy of the server's data yet.".into(),
            })?;
            let change = change(copy)?;
            let item = offline::apply(copy, &change)?;
            let mut outbox = self.outbox.lock().unwrap();
            outbox.push(change);
            outbox.save();
            item
        };
        done(item)
    }

    /// Sends the outbox now that the server is back. Clashes come back for the person to settle.
    pub fn sync(&self) -> Result<SyncReport, CoreError> {
        let changes = self.outbox.lock().unwrap().changes.clone();
        let mut report = SyncReport::default();
        if changes.is_empty() {
            return Ok(report);
        }
        let server = self.fetch()?;
        let mut ids: HashMap<String, String> = HashMap::new();
        for (index, change) in changes.iter().enumerate() {
            let (plan, clashes) = offline::reconcile(change, &server, &ids);
            report.clashes.extend(clashes);
            let Plan::Send(change) = plan else { continue };
            let result = match &change {
                Change::Create { local_id, lane_id, title, at_top } => self
                    .call("create_task", json!({ "lane_id": lane_id, "title": title, "at_top": at_top }))
                    .map(|made| {
                        if let Some(id) = made["id"].as_str() {
                            ids.insert(local_id.clone(), id.to_string());
                        }
                    }),
                Change::Update { id, changes, .. } => self.call("update_task", with_id(id, changes.clone())).map(drop),
                Change::Labels { id, label_ids, .. } => {
                    self.call("set_task_labels", json!({ "id": id, "label_ids": label_ids })).map(drop)
                }
                Change::Move { id, lane_id, index, .. } => {
                    self.call("move_task", json!({ "id": id, "lane_id": lane_id, "index": index })).map(drop)
                }
                Change::Archive { id } => self.call("archive_task", json!({ "id": id })).map(drop),
                Change::Restore { id } => self.call("restore_task", json!({ "id": id })).map(drop),
                Change::SetPlan { day, task_ids } => {
                    self.call("set_day_plan", json!({ "day": day, "task_ids": task_ids })).map(drop)
                }
                Change::SaveTime { entry } => self.call("save_time_entry", json!({ "entry": entry })).map(drop),
                Change::DeleteTime { id } => match self.call("delete_time_entry", json!({ "id": id })) {
                    // Gone already (deleted elsewhere, or with its work item): nothing left to do.
                    Err(CoreError::InvalidInput { .. }) => Ok(()),
                    other => other.map(drop),
                },
            };
            match result {
                Ok(()) => report.sent += 1,
                Err(CoreError::Storage { message }) => {
                    // Away again: keep the rest, with the ids the server gave so far.
                    let mut outbox = self.outbox.lock().unwrap();
                    outbox.changes = changes[index..].iter().map(|c| offline::with_ids(c, &ids)).collect();
                    outbox.save();
                    self.stale.store(true, Ordering::SeqCst);
                    return Err(CoreError::Storage { message });
                }
                Err(error) => report.refused.push(error.to_string()),
            }
        }
        let mut outbox = self.outbox.lock().unwrap();
        outbox.changes.clear();
        outbox.save();
        self.stale.store(true, Ordering::SeqCst);
        Ok(report)
    }

    /// Settles a clash: keeps this computer's version (sends it) or the server's (nothing to do).
    pub fn keep_mine(&self, clash: &Clash) -> Result<(), CoreError> {
        match clash.field.as_str() {
            "labels" => self.act_unit("set_task_labels", json!({ "id": clash.task_id, "label_ids": clash.mine })),
            "lane" => self.act_unit("move_task", json!({ "id": clash.task_id, "lane_id": clash.mine, "index": 0 })),
            field => {
                let mut changes = Map::new();
                changes.insert(field.to_string(), clash.mine.clone());
                self.act_unit("update_task", with_id(&clash.task_id, changes))
            }
        }
    }

    /// Follows the server's event stream on its own thread and records each new revision; the app's
    /// once-a-second check then reloads. Reconnects after a few seconds when the stream drops.
    fn listen(&self) {
        let (url, token, route) = (self.url.clone(), self.token.clone(), self.route.clone());
        let (live, online, stop, stale, shared) =
            (self.live.clone(), self.online.clone(), self.stop.clone(), self.stale.clone(), self.agent.clone());
        std::thread::Builder::new()
            .name("openboard-events".into())
            .spawn(move || {
                // Start on the route that worked; when the server can't be reached that way, go
                // through the others (worked out afresh each round, as the network may have changed).
                let mut routes = vec![route];
                let mut index = 0;
                let mut moved = false;
                while !stop.load(Ordering::Relaxed) {
                    let agent = events_agent(routes[index].clone());
                    let response = agent
                        .get(format!("{url}/api/events"))
                        .header("Authorization", format!("Bearer {token}"))
                        .call();
                    let unreachable = response.is_err();
                    if let Ok(response) = response
                        && response.status().is_success()
                    {
                        if moved {
                            // Requests take the new way too.
                            *shared.lock().unwrap() = request_agent(routes[index].clone());
                            moved = false;
                        }
                        online.store(true, Ordering::Relaxed);
                        // We may have missed changes while away: fetch afresh on the next read.
                        stale.store(true, Ordering::SeqCst);
                        let reader = std::io::BufReader::new(response.into_body().into_reader());
                        for line in reader.lines() {
                            if stop.load(Ordering::Relaxed) {
                                return;
                            }
                            let Ok(line) = line else { break };
                            online.store(true, Ordering::Relaxed); // keep-alives count too
                            if let Some(revision) =
                                line.strip_prefix("data:").and_then(|v| v.trim().parse::<i64>().ok())
                            {
                                live.store(revision, Ordering::SeqCst);
                            }
                        }
                    }
                    online.store(false, Ordering::Relaxed);
                    if unreachable {
                        index += 1;
                        if index >= routes.len() {
                            routes = crate::proxy::routes(&url);
                            index = 0;
                        }
                        moved = true;
                    }
                    for _ in 0..30 {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_get_a_scheme_and_lose_the_trailing_slash() {
        assert_eq!(normalize_url(" openboard.tail1234.ts.net/ "), "https://openboard.tail1234.ts.net");
        assert_eq!(normalize_url("http://192.168.1.20:7420/"), "http://192.168.1.20:7420");
        assert_eq!(normalize_url("  "), "");
    }

    #[test]
    fn only_changed_fields_are_sent() {
        let saved = TaskLabel {
            id: "l".into(),
            project_id: "p".into(),
            name: "Bug".into(),
            color: "red".into(),
            sort_order: 0,
        };
        let edited = TaskLabel { color: "blue".into(), ..saved.clone() };
        let changes = diff(&Some(saved), &edited, &["name", "color"]);
        assert_eq!(Value::Object(changes), json!({ "color": "blue" }));
        let all = diff(&None, &edited, &["name", "color"]);
        assert_eq!(all.len(), 2);
    }

    #[test]
    fn an_unreachable_server_is_an_error_unless_offline_is_allowed() {
        // Port 9 (discard) on localhost: nothing listens there.
        assert!(Remote::connect("http://127.0.0.1:9", "", false).is_err());
        let remote = Remote::connect("http://127.0.0.1:9", "", true).expect("works from the saved copy");
        assert!(!Store::Remote(Box::new(remote)).online());
    }

    /// Offline changes against a running server (see `works_with_a_live_server`): made while "offline",
    /// with a clash from another client meanwhile, then sent.
    #[test]
    #[ignore]
    fn offline_changes_reach_the_server() {
        let address = std::env::var("OPENBOARD_TEST_SERVER").expect("OPENBOARD_TEST_SERVER");
        let token = std::env::var("OPENBOARD_TEST_TOKEN").unwrap_or_default();
        let other = Store::Remote(Box::new(Remote::connect_typed(&address, &token).expect("connects")));
        let remote = Remote::connect_typed(&address, &token).expect("connects");
        let project = other.projects(false).unwrap().into_iter().next().expect("a project");
        let lanes = other.lanes(project.id.clone()).unwrap();
        let todo = lanes.iter().find(|l| l.status == TaskStatus::Todo).unwrap().id.clone();
        let done = lanes.iter().find(|l| l.status == TaskStatus::Done).unwrap().id.clone();
        let task = other.create_task(todo.clone(), "Offline test".into(), true).unwrap();
        let store = Store::Remote(Box::new(remote));
        let Store::Remote(remote) = &store else { unreachable!() };
        store.tasks(project.id.clone()).unwrap();

        // Offline: changes show at once and wait.
        remote.online.store(false, Ordering::Relaxed);
        let title = format!("Made offline {}", crate::dates::now_seconds());
        let made = store.create_task(todo.clone(), title.clone(), false).unwrap();
        assert!(made.id.starts_with("local-"));
        store.update_task(TaskItem { notes: "Notes from offline".into(), ..made.clone() }).unwrap();
        store
            .update_task(TaskItem { title: "Mine".into(), priority: openboard_core::Priority::High, ..task.clone() })
            .unwrap();
        store.move_task(task.id.clone(), done.clone(), 0).unwrap();
        store.plan_task("2026-12-07".into(), made.id.clone()).unwrap();
        store
            .update_task(TaskItem {
                notes: "Edited again".into(),
                ..store.tasks(project.id.clone()).unwrap().into_iter().find(|t| t.id == made.id).unwrap()
            })
            .unwrap();
        assert_eq!(remote.waiting(), 5, "two edits of one item fold together");
        assert!(store.tasks(project.id.clone()).unwrap().iter().any(|t| t.title == "Mine" && t.lane_id == done));

        // Meanwhile, on the phone: the same title changed.
        other.update_task(TaskItem { title: "Theirs".into(), ..task.clone() }).unwrap();

        remote.online.store(true, Ordering::Relaxed);
        let report = remote.sync().unwrap();
        assert_eq!(report.clashes.len(), 1, "{:?}", report.clashes);
        assert_eq!((report.clashes[0].mine_text.as_str(), report.clashes[0].theirs_text.as_str()), ("Mine", "Theirs"));
        assert!(report.refused.is_empty(), "{:?}", report.refused);
        assert_eq!(remote.waiting(), 0);
        let tasks = store.tasks(project.id.clone()).unwrap();
        let saved = tasks.iter().find(|t| t.id == task.id).unwrap();
        assert_eq!(
            (saved.title.as_str(), saved.priority, saved.lane_id.as_str()),
            ("Theirs", openboard_core::Priority::High, done.as_str())
        );
        let new = tasks.iter().find(|t| t.title == title).expect("made on the server");
        assert_eq!(new.notes, "Edited again");
        assert!(!new.id.starts_with("local-"));
        let planned = store.today_plan("2026-12-07".into()).unwrap().planned;
        assert_eq!(planned.last().map(|t| t.id.clone()), Some(new.id.clone()), "planned under its server id");
        // Keeping mine sends it.
        remote.keep_mine(&report.clashes[0]).unwrap();
        assert_eq!(store.tasks(project.id.clone()).unwrap().iter().find(|t| t.id == task.id).unwrap().title, "Mine");
        other.archive_task(task.id).unwrap();
        other.archive_task(new.id.clone()).unwrap();
    }

    /// Against a running server: `OPENBOARD_TEST_SERVER=127.0.0.1:7420 OPENBOARD_TEST_TOKEN=… cargo test
    /// -p openboard -- --ignored`. It adds a project there.
    #[test]
    #[ignore]
    fn works_with_a_live_server() {
        let address = std::env::var("OPENBOARD_TEST_SERVER").expect("OPENBOARD_TEST_SERVER");
        let token = std::env::var("OPENBOARD_TEST_TOKEN").unwrap_or_default();
        if !token.is_empty() {
            let error = Remote::connect_typed(&address, "wrong").err().expect("a wrong token is refused");
            assert!(error.contains("wants a token"), "{error}");
        }
        let store = Store::Remote(Box::new(Remote::connect_typed(&address, &token).expect("connects")));
        assert!(store.online());

        let draft = NewProject {
            name: "Sync test".into(),
            key: String::new(),
            icon: String::new(),
            color: "blue".into(),
            theme_colors: Vec::new(),
            theme_mode: openboard_core::ThemeMode::Auto,
            theme_intensity: 50,
            theme_grain: 0,
        };
        let project = store.create_project_from(draft).unwrap();
        assert!(store.projects(false).unwrap().iter().any(|p| p.id == project.id), "reads see the new project");
        let lane = store.lanes(project.id.clone()).unwrap().into_iter().find(|l| l.status == TaskStatus::Todo).unwrap();
        let mut task = store.create_task(lane.id.clone(), "From the desktop".into(), false).unwrap();
        task.notes = "Only this changed".into();
        let saved = store.update_task(task.clone()).unwrap();
        assert_eq!(saved.notes, "Only this changed");
        assert_eq!(store.tasks(project.id.clone()).unwrap()[0].notes, "Only this changed");
        let mut fields: Vec<String> =
            store.task_history(task.id.clone()).unwrap().into_iter().map(|c| c.field).collect();
        fields.sort();
        assert_eq!(fields, ["created", "notes"], "only the notes were sent");
        // The board as Markdown, made by the server.
        let options = MarkdownOptions { checklist: true, ..MarkdownOptions::default() };
        let markdown = store.export_project_markdown(project.id.clone(), options).unwrap();
        assert!(markdown.contains("- [ ] **") && markdown.contains("From the desktop"), "{markdown}");
        let preset = store.save_markdown_preset("Desktop preset".into(), MarkdownOptions::default()).unwrap();
        assert!(store.markdown_presets().unwrap().iter().any(|p| p.id == preset.id));
        store.delete_markdown_preset(preset.id).unwrap();
        // Templates, saved and used through the server.
        let template = store.save_board_template(project.id.clone(), "Desktop template".into()).unwrap();
        assert!(store.templates().unwrap().iter().any(|t| t.id == template.id), "reads see the new template");
        let copy =
            store.create_project_from_template(template.id.clone(), "From a template".into(), "".into()).unwrap();
        assert_eq!(store.tasks(copy.id.clone()).unwrap()[0].title, "From the desktop");
        store.delete_project(copy.id).unwrap();
        store.delete_template(template.id.clone()).unwrap();
        assert!(!store.templates().unwrap().iter().any(|t| t.id == template.id));
        store.delete_project(project.id.clone()).unwrap();
        assert!(!store.projects(true).unwrap().iter().any(|p| p.id == project.id));
    }
}
