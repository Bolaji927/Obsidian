//! Where the app's data lives: the local SQLite file (the core's `ProjectStore`), or an OpenBoard
//! server (`openboard-server`, such as the one on a TrueNAS box), shared with the web app and other
//! computers.
//!
//! Both answer the same calls with the same types, so the rest of the app doesn't know which one it
//! has. For a server, reads come from a copy of the server's state that is fetched again whenever the
//! server announces a change (server-sent events), and writes go to the server one action at a time.
//! The last copy is kept on disk, so the app opens with your work items even when the server can't
//! be reached; changes need the server.

use std::io::BufRead;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openboard_core::{
    CoreError, ImportMode, ImportSummary, Lane, MarkdownOptions, MarkdownPreset, Module, NewProject, Pin, PinKind,
    Project, ProjectStore, Reminder, ReminderKind, ReminderSettings, SearchResults, TaskChange, TaskItem, TaskLabel,
    TaskStatus, Template, TodayEntry, TodayPlan, WeeklyReview,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

pub enum Store {
    Local(Arc<ProjectStore>),
    Remote(Box<Remote>),
}

impl Store {
    pub fn is_remote(&self) -> bool {
        matches!(self, Store::Remote(_))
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
        either!(self, s => s.tasks(project_id), r => r.read(|d| sorted(&d.tasks, |t| t.project_id == project_id, |t| t.sort_order)))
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

    pub fn create_task(&self, lane_id: String, title: String, at_top: bool) -> Result<TaskItem, CoreError> {
        either!(self, s => s.create_task(lane_id, title, at_top), r => r.act("create_task", json!({ "lane_id": lane_id, "title": title, "at_top": at_top })))
    }
    pub fn update_task(&self, task: TaskItem) -> Result<TaskItem, CoreError> {
        either!(self, s => s.update_task(task), r => {
            // Only the fields that changed, as the web app sends them.
            let saved = r.read(|d| d.tasks.iter().find(|t| t.id == task.id).cloned())?;
            let changes = diff(&saved, &task, &["title", "notes", "kind", "priority", "due_date", "module_id"]);
            if changes.is_empty() {
                return Ok(task);
            }
            r.act("update_task", with_id(&task.id, changes))
        })
    }
    pub fn set_task_labels(&self, task_id: String, label_ids: Vec<String>) -> Result<TaskItem, CoreError> {
        either!(self, s => s.set_task_labels(task_id, label_ids), r => r.act("set_task_labels", json!({ "id": task_id, "label_ids": label_ids })))
    }
    pub fn move_task(&self, id: String, lane_id: String, index: u32) -> Result<TaskItem, CoreError> {
        either!(self, s => s.move_task(id, lane_id, index), r => r.act("move_task", json!({ "id": id, "lane_id": lane_id, "index": index })))
    }
    pub fn set_task_status(&self, id: String, status: TaskStatus) -> Result<TaskItem, CoreError> {
        either!(self, s => s.set_task_status(id, status), r => r.act("set_task_status", json!({ "id": id, "status": status })))
    }
    pub fn archive_task(&self, id: String) -> Result<TaskItem, CoreError> {
        either!(self, s => s.archive_task(id), r => r.act("archive_task", json!({ "id": id })))
    }
    pub fn restore_task(&self, id: String) -> Result<TaskItem, CoreError> {
        either!(self, s => s.restore_task(id), r => r.act("restore_task", json!({ "id": id })))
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
        either!(self, s => s.plan_task(day, task_id).map(|_| ()), r => r.act_unit("plan_task", json!({ "day": day, "task_id": task_id })))
    }
    pub fn unplan_task(&self, day: String, task_id: String) -> Result<(), CoreError> {
        either!(self, s => s.unplan_task(day, task_id).map(|_| ()), r => r.act_unit("unplan_task", json!({ "day": day, "task_id": task_id })))
    }
    pub fn set_day_plan(&self, day: String, task_ids: Vec<String>) -> Result<(), CoreError> {
        either!(self, s => s.set_day_plan(day, task_ids).map(|_| ()), r => r.act_unit("set_day_plan", json!({ "day": day, "task_ids": task_ids })))
    }
    pub fn move_open_plan(&self, from: String, to: String) -> Result<u32, CoreError> {
        either!(self, s => s.move_open_plan(from, to), r => {
            let answer = r.call("move_open_plan", json!({ "from": from, "to": to }))?;
            r.stale.store(true, Ordering::SeqCst);
            Ok(answer["moved"].as_u64().unwrap_or_default() as u32)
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
                    openboard_core::weekly_review(&day, utc_offset_minutes, &d.today, &d.tasks, &keys, &lanes)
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
struct Snapshot {
    projects: Vec<Project>,
    lanes: Vec<Lane>,
    labels: Vec<TaskLabel>,
    modules: Vec<Module>,
    tasks: Vec<TaskItem>,
    pins: Vec<Pin>,
    /// Older servers don't send templates.
    #[serde(default)]
    templates: Vec<Template>,
    /// Today plans from three weeks back; older servers don't send them.
    #[serde(default)]
    today: Vec<TodayEntry>,
    revision: i64,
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

fn failure(message: impl Into<String>) -> CoreError {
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
        if behind && reachable {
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
