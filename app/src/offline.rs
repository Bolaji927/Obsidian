//! Working on a server's data while it can't be reached.
//!
//! Changes to work items and day plans made offline apply to the app's copy of the server's data at
//! once (so the window shows them) and wait in an outbox, kept on disk next to that copy, so they
//! survive a restart. When the server is back the app sends them in order. Each change remembers what
//! the field was before it: if the server still has that, the change goes through; if the server
//! already has the same new value, there is nothing to do; if someone changed the same field in the
//! meantime, it's a clash, and the person picks which version stays (`Clash`). A new work item made
//! offline has a temporary id until the server gives it a real one.
//!
//! Time entries (a timer started or stopped, time logged, edited, or deleted) wait too; each keeps
//! the id it was made with, so sending one twice changes nothing, and they never clash.
//!
//! Other changes (projects, lanes, labels, modules, templates) still need the server.

use std::collections::HashMap;

use openboard_core::{TaskItem, TaskStatus, TimeEntry, TodayEntry};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::backend::Snapshot;

/// Fields of a work item an offline edit can change.
pub const FIELDS: [&str; 7] = ["title", "notes", "kind", "priority", "due_date", "module_id", "estimate_minutes"];

/// One change waiting for the server.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Change {
    Create {
        local_id: String,
        lane_id: String,
        title: String,
        at_top: bool,
    },
    /// `base`: each changed field as it was before the first offline edit.
    Update {
        id: String,
        base: Map<String, Value>,
        changes: Map<String, Value>,
    },
    Labels {
        id: String,
        base: Vec<String>,
        label_ids: Vec<String>,
    },
    Move {
        id: String,
        base_lane: String,
        lane_id: String,
        index: u32,
    },
    Archive {
        id: String,
    },
    Restore {
        id: String,
    },
    SetPlan {
        day: String,
        task_ids: Vec<String>,
    },
    /// A time entry made or changed (a timer started or stopped too).
    SaveTime {
        entry: TimeEntry,
    },
    DeleteTime {
        id: String,
    },
}

/// The outbox, with the server it belongs to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Outbox {
    pub url: String,
    pub changes: Vec<Change>,
}

/// The same field changed here and on the server.
#[derive(Clone, Debug, PartialEq)]
pub struct Clash {
    pub task_id: String,
    /// `WEB-12 Title`, for the prompt.
    pub name: String,
    /// `title`, `notes`, …, `labels`, or `lane`.
    pub field: String,
    pub mine: Value,
    pub theirs: Value,
    /// What people see: lane and label names, "High", a date.
    pub mine_text: String,
    pub theirs_text: String,
}

fn path() -> std::path::PathBuf {
    crate::paths::server_copy_file().with_file_name("outbox.json")
}

impl Outbox {
    pub fn load(url: &str) -> Outbox {
        std::fs::read_to_string(path())
            .ok()
            .and_then(|text| serde_json::from_str::<Outbox>(&text).ok())
            .filter(|o| o.url == url)
            .unwrap_or(Outbox { url: url.to_string(), changes: Vec::new() })
    }

    pub fn save(&self) {
        let path = path();
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if self.changes.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if let Ok(text) = serde_json::to_string(self) {
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                let _ = std::fs::rename(&temporary, &path);
            }
        }
    }

    /// Adds a change, folding it into an earlier one for the same work item where it can, so the
    /// "before" stays what the server had.
    pub fn push(&mut self, change: Change) {
        match change {
            Change::Update { id, base, changes } => {
                if let Some(Change::Update { base: old_base, changes: old, .. }) =
                    self.changes.iter_mut().find(|c| matches!(c, Change::Update { id: i, .. } if *i == id))
                {
                    for (field, value) in base {
                        old_base.entry(field).or_insert(value);
                    }
                    old.extend(changes);
                    return;
                }
                self.changes.push(Change::Update { id, base, changes });
            }
            Change::Labels { id, base, label_ids } => {
                if let Some(Change::Labels { label_ids: old, .. }) =
                    self.changes.iter_mut().find(|c| matches!(c, Change::Labels { id: i, .. } if *i == id))
                {
                    *old = label_ids;
                    return;
                }
                self.changes.push(Change::Labels { id, base, label_ids });
            }
            Change::SetPlan { day, task_ids } => {
                self.changes.retain(|c| !matches!(c, Change::SetPlan { day: d, .. } if *d == day));
                self.changes.push(Change::SetPlan { day, task_ids });
            }
            Change::SaveTime { entry } => {
                // The latest version of an entry is all the server needs.
                if let Some(Change::SaveTime { entry: old }) =
                    self.changes.iter_mut().find(|c| matches!(c, Change::SaveTime { entry: e } if e.id == entry.id))
                {
                    *old = entry;
                    return;
                }
                self.changes.push(Change::SaveTime { entry });
            }
            other => self.changes.push(other),
        }
    }
}

/// A temporary id for a work item made offline.
pub fn local_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher
        .write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    format!("local-{:016x}", hasher.finish())
}

pub fn is_local(id: &str) -> bool {
    id.starts_with("local-")
}

fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

fn not_found(id: &str) -> openboard_core::CoreError {
    openboard_core::CoreError::NotFound { id: id.to_string() }
}

// ---------- Applying changes to the copy ----------

/// Renumbers a lane's open work items in order.
fn renumber(copy: &mut Snapshot, lane_id: &str) {
    let mut lane: Vec<&mut TaskItem> =
        copy.tasks.iter_mut().filter(|t| t.lane_id == lane_id && t.archived_at.is_none()).collect();
    lane.sort_by_key(|t| t.sort_order);
    for (i, task) in lane.into_iter().enumerate() {
        task.sort_order = i as i64;
    }
}

/// Makes a new work item in the copy, as the server would.
pub fn create(
    copy: &mut Snapshot,
    local_id: &str,
    lane_id: &str,
    title: &str,
    at_top: bool,
) -> Result<TaskItem, openboard_core::CoreError> {
    let lane = copy.lanes.iter().find(|l| l.id == lane_id).cloned().ok_or_else(|| not_found(lane_id))?;
    let title = title.trim();
    if title.is_empty() {
        return Err(crate::backend::failure("A work item needs a title."));
    }
    let number = copy.tasks.iter().filter(|t| t.project_id == lane.project_id).map(|t| t.number).max().unwrap_or(0) + 1;
    let last = copy.tasks.iter().filter(|t| t.lane_id == lane_id).map(|t| t.sort_order).max().unwrap_or(-1);
    let task = TaskItem {
        id: local_id.to_string(),
        project_id: lane.project_id.clone(),
        lane_id: lane.id.clone(),
        number,
        title: title.to_string(),
        notes: String::new(),
        status: lane.status,
        priority: openboard_core::Priority::NoPriority,
        due_date: None,
        sort_order: if at_top { -1 } else { last + 1 },
        created_at: now_millis(),
        completed_at: (lane.status == TaskStatus::Done).then(now_millis),
        label_ids: Vec::new(),
        kind: Default::default(),
        cycle_id: None,
        module_id: None,
        archived_at: None,
        estimate_minutes: None,
    };
    copy.tasks.push(task.clone());
    renumber(copy, lane_id);
    Ok(copy.tasks.iter().find(|t| t.id == local_id).cloned().unwrap_or(task))
}

/// Applies one change to the copy. Returns the work item as it is afterwards, if there is one.
pub fn apply(copy: &mut Snapshot, change: &Change) -> Result<Option<TaskItem>, openboard_core::CoreError> {
    let find = |copy: &mut Snapshot, id: &str| copy.tasks.iter().position(|t| t.id == id).ok_or_else(|| not_found(id));
    match change {
        Change::Create { local_id, lane_id, title, at_top } => {
            create(copy, local_id, lane_id, title, *at_top).map(Some)
        }
        Change::Update { id, changes, .. } => {
            let i = find(copy, id)?;
            let mut value = serde_json::to_value(&copy.tasks[i]).map_err(|e| crate::backend::failure(e.to_string()))?;
            for (field, v) in changes {
                value[field] = v.clone();
            }
            copy.tasks[i] = serde_json::from_value(value).map_err(|e| crate::backend::failure(e.to_string()))?;
            Ok(Some(copy.tasks[i].clone()))
        }
        Change::Labels { id, label_ids, .. } => {
            let i = find(copy, id)?;
            copy.tasks[i].label_ids = label_ids.clone();
            Ok(Some(copy.tasks[i].clone()))
        }
        Change::Move { id, lane_id, index, .. } => {
            let lane = copy.lanes.iter().find(|l| l.id == *lane_id).cloned().ok_or_else(|| not_found(lane_id))?;
            let i = find(copy, id)?;
            let from = std::mem::replace(&mut copy.tasks[i].lane_id, lane_id.clone());
            {
                let task = &mut copy.tasks[i];
                task.status = lane.status;
                task.completed_at =
                    if lane.status == TaskStatus::Done { task.completed_at.or(Some(now_millis())) } else { None };
                task.sort_order = -1;
            }
            // Its place in the new lane, counted without itself.
            let mut others: Vec<String> = {
                let mut lane: Vec<&TaskItem> = copy
                    .tasks
                    .iter()
                    .filter(|t| t.lane_id == *lane_id && t.id != *id && t.archived_at.is_none())
                    .collect();
                lane.sort_by_key(|t| t.sort_order);
                lane.into_iter().map(|t| t.id.clone()).collect()
            };
            others.insert((*index as usize).min(others.len()), id.clone());
            for (order, other) in others.iter().enumerate() {
                if let Some(t) = copy.tasks.iter_mut().find(|t| t.id == *other) {
                    t.sort_order = order as i64;
                }
            }
            renumber(copy, &from);
            Ok(copy.tasks.iter().find(|t| t.id == *id).cloned())
        }
        Change::Archive { id } => {
            let i = find(copy, id)?;
            copy.tasks[i].archived_at = Some(now_millis());
            let lane = copy.tasks[i].lane_id.clone();
            renumber(copy, &lane);
            Ok(Some(copy.tasks[i].clone()))
        }
        Change::Restore { id } => {
            let i = find(copy, id)?;
            copy.tasks[i].archived_at = None;
            copy.tasks[i].sort_order = i64::MAX / 2;
            let lane = copy.tasks[i].lane_id.clone();
            renumber(copy, &lane);
            Ok(copy.tasks.iter().find(|t| t.id == *id).cloned())
        }
        Change::SaveTime { entry } => {
            if entry.ended_at.is_none() {
                // One timer at a time, as on the server.
                for other in copy.time.iter_mut().filter(|e| e.ended_at.is_none() && e.id != entry.id) {
                    other.ended_at = Some(entry.started_at.max(other.started_at));
                }
            }
            match copy.time.iter_mut().find(|e| e.id == entry.id) {
                Some(saved) => *saved = entry.clone(),
                None => copy.time.push(entry.clone()),
            }
            Ok(None)
        }
        Change::DeleteTime { id } => {
            copy.time.retain(|e| e.id != *id);
            Ok(None)
        }
        Change::SetPlan { day, task_ids } => {
            copy.today.retain(|e| e.day != *day);
            let mut seen = std::collections::HashSet::new();
            for (order, task_id) in task_ids.iter().filter(|id| seen.insert(id.to_string())).enumerate() {
                copy.today.push(TodayEntry { day: day.clone(), task_id: task_id.clone(), sort_order: order as i64 });
            }
            Ok(None)
        }
    }
}

/// A day's plan in the copy, in order.
pub fn plan_ids(copy: &Snapshot, day: &str) -> Vec<String> {
    let mut entries: Vec<&TodayEntry> = copy.today.iter().filter(|e| e.day == day).collect();
    entries.sort_by_key(|e| e.sort_order);
    entries.into_iter().map(|e| e.task_id.clone()).collect()
}

// ---------- Sending changes when the server is back ----------

/// What to do with one change, given the server's current data.
#[derive(Debug, PartialEq)]
pub enum Plan {
    /// Send these (the change, or what's left of it).
    Send(Change),
    /// The server already has it, or the work item is gone there.
    Skip,
}

fn text(field: &str, value: &Value, copy: &Snapshot) -> String {
    match (field, value) {
        (_, Value::Null) => "None".into(),
        ("estimate_minutes", Value::Number(n)) => openboard_core::format_minutes(n.as_i64().unwrap_or_default()),
        ("module_id", Value::String(id)) => {
            copy.modules.iter().find(|m| m.id == *id).map(|m| m.name.clone()).unwrap_or_else(|| id.clone())
        }
        ("lane", Value::String(id)) => {
            copy.lanes.iter().find(|l| l.id == *id).map(|l| l.name.clone()).unwrap_or_else(|| id.clone())
        }
        ("labels", Value::Array(ids)) => {
            let names: Vec<String> = ids
                .iter()
                .filter_map(Value::as_str)
                .map(|id| copy.labels.iter().find(|l| l.id == id).map(|l| l.name.clone()).unwrap_or_else(|| id.into()))
                .collect();
            if names.is_empty() { "None".into() } else { names.join(", ") }
        }
        (_, Value::String(s)) => {
            let mut chars = s.chars();
            match chars.next() {
                // "high" → "High", like the app shows.
                Some(first) if matches!(field, "priority" | "kind") => first.to_uppercase().chain(chars).collect(),
                _ => s.clone(),
            }
        }
        (_, other) => other.to_string(),
    }
}

fn label_set(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

/// Compares one change with the server's data: what to send, and the clashes to ask about.
/// `ids` maps temporary ids to the server's, for items made offline.
pub fn reconcile(change: &Change, server: &Snapshot, ids: &HashMap<String, String>) -> (Plan, Vec<Clash>) {
    let real = |id: &str| ids.get(id).cloned().unwrap_or_else(|| id.to_string());
    let name = |task: &TaskItem| {
        let key = server.projects.iter().find(|p| p.id == task.project_id).map(|p| p.key.as_str()).unwrap_or("");
        format!("{key}-{} {}", task.number, task.title)
    };
    // Made offline and just sent: not in the server's data we compare with, and nobody else has it.
    let fresh = |id: &str| ids.contains_key(id);
    match change {
        Change::Create { .. } => (Plan::Send(change.clone()), vec![]),
        Change::Update { id, changes, .. } if fresh(id) => {
            (Plan::Send(Change::Update { id: real(id), base: Map::new(), changes: changes.clone() }), vec![])
        }
        Change::Labels { id, label_ids, .. } if fresh(id) => {
            (Plan::Send(Change::Labels { id: real(id), base: vec![], label_ids: label_ids.clone() }), vec![])
        }
        Change::Move { id, lane_id, index, .. } if fresh(id) => (
            Plan::Send(Change::Move {
                id: real(id),
                base_lane: String::new(),
                lane_id: lane_id.clone(),
                index: *index,
            }),
            vec![],
        ),
        Change::Archive { id } | Change::Restore { id } if fresh(id) => {
            let id = real(id);
            let change =
                if matches!(change, Change::Archive { .. }) { Change::Archive { id } } else { Change::Restore { id } };
            (Plan::Send(change), vec![])
        }
        Change::Update { id, base, changes } => {
            let id = real(id);
            let Some(theirs) = server.tasks.iter().find(|t| t.id == id) else { return (Plan::Skip, vec![]) };
            let now = serde_json::to_value(theirs).unwrap_or(Value::Null);
            let mut send = Map::new();
            let mut clashes = vec![];
            for (field, mine) in changes {
                let current = now.get(field).cloned().unwrap_or(Value::Null);
                let before = base.get(field).cloned().unwrap_or(Value::Null);
                if current == *mine {
                    continue;
                }
                if current == before {
                    send.insert(field.clone(), mine.clone());
                } else {
                    clashes.push(Clash {
                        task_id: id.clone(),
                        name: name(theirs),
                        field: field.clone(),
                        mine_text: text(field, mine, server),
                        theirs_text: text(field, &current, server),
                        mine: mine.clone(),
                        theirs: current,
                    });
                }
            }
            let plan = if send.is_empty() {
                Plan::Skip
            } else {
                Plan::Send(Change::Update { id, base: Map::new(), changes: send })
            };
            (plan, clashes)
        }
        Change::Labels { id, base, label_ids } => {
            let id = real(id);
            let Some(theirs) = server.tasks.iter().find(|t| t.id == id) else { return (Plan::Skip, vec![]) };
            let current = label_set(&theirs.label_ids);
            if current == label_set(label_ids) {
                (Plan::Skip, vec![])
            } else if current == label_set(base) {
                (Plan::Send(Change::Labels { id, base: vec![], label_ids: label_ids.clone() }), vec![])
            } else {
                let (mine, theirs_value) = (serde_json::json!(label_ids), serde_json::json!(theirs.label_ids));
                let clash = Clash {
                    task_id: id.clone(),
                    name: name(theirs),
                    field: "labels".into(),
                    mine_text: text("labels", &mine, server),
                    theirs_text: text("labels", &theirs_value, server),
                    mine,
                    theirs: theirs_value,
                };
                (Plan::Skip, vec![clash])
            }
        }
        Change::Move { id, base_lane, lane_id, index } => {
            let id = real(id);
            let Some(theirs) = server.tasks.iter().find(|t| t.id == id) else { return (Plan::Skip, vec![]) };
            if theirs.lane_id == *base_lane || theirs.lane_id == *lane_id {
                (
                    Plan::Send(Change::Move { id, base_lane: String::new(), lane_id: lane_id.clone(), index: *index }),
                    vec![],
                )
            } else {
                let (mine, theirs_value) = (Value::String(lane_id.clone()), Value::String(theirs.lane_id.clone()));
                let clash = Clash {
                    task_id: id.clone(),
                    name: name(theirs),
                    field: "lane".into(),
                    mine_text: text("lane", &mine, server),
                    theirs_text: text("lane", &theirs_value, server),
                    mine,
                    theirs: theirs_value,
                };
                (Plan::Skip, vec![clash])
            }
        }
        Change::Archive { id } => {
            let id = real(id);
            // Archived items aren't in the state: there already, or gone.
            match server.tasks.iter().any(|t| t.id == id) {
                true => (Plan::Send(Change::Archive { id }), vec![]),
                false => (Plan::Skip, vec![]),
            }
        }
        Change::Restore { id } => {
            let id = real(id);
            match server.tasks.iter().any(|t| t.id == id) {
                true => (Plan::Skip, vec![]),
                false => (Plan::Send(Change::Restore { id }), vec![]),
            }
        }
        Change::SetPlan { day, task_ids } => {
            let task_ids = task_ids.iter().map(|id| real(id)).filter(|id| !is_local(id)).collect();
            (Plan::Send(Change::SetPlan { day: day.clone(), task_ids }), vec![])
        }
        Change::SaveTime { entry } => {
            let task_id = real(&entry.task_id);
            // On a work item made offline that never reached the server: nothing to attach it to.
            if is_local(&task_id) {
                return (Plan::Skip, vec![]);
            }
            (Plan::Send(Change::SaveTime { entry: TimeEntry { task_id, ..entry.clone() } }), vec![])
        }
        Change::DeleteTime { .. } => (Plan::Send(change.clone()), vec![]),
    }
}

/// The change with the server's ids for items made offline, for the changes still waiting when
/// the server went away again partway through.
pub fn with_ids(change: &Change, ids: &HashMap<String, String>) -> Change {
    let real = |id: &String| ids.get(id).cloned().unwrap_or_else(|| id.clone());
    let mut change = change.clone();
    match &mut change {
        Change::Create { .. } => {}
        Change::Update { id, .. }
        | Change::Labels { id, .. }
        | Change::Move { id, .. }
        | Change::Archive { id }
        | Change::Restore { id } => *id = real(id),
        Change::SetPlan { task_ids, .. } => task_ids.iter_mut().for_each(|id| *id = real(id)),
        Change::SaveTime { entry } => entry.task_id = real(&entry.task_id),
        Change::DeleteTime { .. } => {}
    }
    change
}

/// What was sent when the server came back.
#[derive(Debug, Default)]
pub struct SyncReport {
    pub sent: usize,
    pub clashes: Vec<Clash>,
    /// Changes the server refused (a lane deleted meanwhile, say), as messages.
    pub refused: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use openboard_core::{Lane, Priority, Project, TaskKind};
    use serde_json::json;

    fn snapshot() -> Snapshot {
        let project: Project = serde_json::from_value(json!({
            "id": "p", "name": "Site", "key": "WEB", "color": "blue", "icon": "", "notes": "",
            "sort_order": 0, "archived": false, "created_at": 0
        }))
        .unwrap();
        let lane = |id: &str, status: TaskStatus, order: i64| Lane {
            id: id.into(),
            project_id: "p".into(),
            name: id.into(),
            status,
            sort_order: order,
        };
        let task = |id: &str, number: i64, order: i64| TaskItem {
            id: id.into(),
            project_id: "p".into(),
            lane_id: "todo".into(),
            number,
            title: format!("Task {number}"),
            notes: String::new(),
            status: TaskStatus::Todo,
            priority: Priority::NoPriority,
            due_date: None,
            sort_order: order,
            created_at: 0,
            completed_at: None,
            label_ids: vec![],
            kind: TaskKind::Task,
            cycle_id: None,
            module_id: None,
            archived_at: None,
            estimate_minutes: None,
        };
        Snapshot {
            projects: vec![project],
            lanes: vec![
                lane("todo", TaskStatus::Todo, 1),
                lane("doing", TaskStatus::Doing, 2),
                lane("done", TaskStatus::Done, 3),
            ],
            tasks: vec![task("a", 1, 0), task("b", 2, 1)],
            ..Default::default()
        }
    }

    fn update(id: &str, field: &str, before: Value, after: Value) -> Change {
        let mut base = Map::new();
        base.insert(field.into(), before);
        let mut changes = Map::new();
        changes.insert(field.into(), after);
        Change::Update { id: id.into(), base, changes }
    }

    #[test]
    fn offline_changes_show_in_the_copy() {
        let mut copy = snapshot();
        let made = create(&mut copy, "local-1", "todo", "Offline idea", true).unwrap();
        assert_eq!((made.number, made.sort_order), (3, 0));
        apply(&mut copy, &update("a", "title", json!("Task 1"), json!("Renamed"))).unwrap();
        apply(&mut copy, &Change::Move { id: "b".into(), base_lane: "todo".into(), lane_id: "done".into(), index: 0 })
            .unwrap();
        let b = copy.tasks.iter().find(|t| t.id == "b").unwrap();
        assert_eq!((b.status, b.completed_at.is_some()), (TaskStatus::Done, true));
        assert_eq!(copy.tasks.iter().find(|t| t.id == "a").unwrap().title, "Renamed");
        apply(&mut copy, &Change::Archive { id: "a".into() }).unwrap();
        assert!(copy.tasks.iter().find(|t| t.id == "a").unwrap().archived_at.is_some());
        apply(
            &mut copy,
            &Change::SetPlan { day: "2026-12-07".into(), task_ids: vec!["b".into(), "local-1".into(), "b".into()] },
        )
        .unwrap();
        assert_eq!(plan_ids(&copy, "2026-12-07"), ["b", "local-1"]);
    }

    #[test]
    fn edits_fold_together_and_keep_the_first_before() {
        let mut outbox = Outbox::default();
        outbox.push(update("a", "title", json!("Task 1"), json!("One")));
        outbox.push(update("a", "title", json!("One"), json!("Two")));
        outbox.push(update("a", "priority", json!("none"), json!("high")));
        assert_eq!(outbox.changes.len(), 1);
        let Change::Update { base, changes, .. } = &outbox.changes[0] else { panic!() };
        assert_eq!((base["title"].clone(), changes["title"].clone()), (json!("Task 1"), json!("Two")));
        assert_eq!(changes["priority"], json!("high"));
        outbox.push(Change::SetPlan { day: "d".into(), task_ids: vec!["a".into()] });
        outbox.push(Change::SetPlan { day: "d".into(), task_ids: vec![] });
        assert_eq!(outbox.changes.len(), 2);
    }

    #[test]
    fn only_fields_both_sides_changed_clash() {
        let mut server = snapshot();
        server.tasks[0].title = "Changed on the phone".into();
        let ids = HashMap::new();
        // The server still has what we started from: send.
        let (plan, clashes) = reconcile(&update("a", "priority", json!("none"), json!("high")), &server, &ids);
        assert!(clashes.is_empty() && matches!(plan, Plan::Send(_)));
        // Both changed the title: ask.
        let (plan, clashes) = reconcile(&update("a", "title", json!("Task 1"), json!("Mine")), &server, &ids);
        assert_eq!(plan, Plan::Skip);
        assert_eq!((clashes[0].mine_text.as_str(), clashes[0].theirs_text.as_str()), ("Mine", "Changed on the phone"));
        assert_eq!(clashes[0].name, "WEB-1 Changed on the phone");
        // Both made the same change: nothing to do.
        let (plan, clashes) =
            reconcile(&update("a", "title", json!("Task 1"), json!("Changed on the phone")), &server, &ids);
        assert!(clashes.is_empty() && plan == Plan::Skip);
        // Moved elsewhere on the server meanwhile: ask, with lane names.
        server.tasks[1].lane_id = "doing".into();
        let (_, clashes) = reconcile(
            &Change::Move { id: "b".into(), base_lane: "todo".into(), lane_id: "done".into(), index: 0 },
            &server,
            &ids,
        );
        assert_eq!((clashes[0].mine_text.as_str(), clashes[0].theirs_text.as_str()), ("done", "doing"));
        // Deleted on the server: dropped.
        let (plan, _) = reconcile(&update("zzz", "title", json!("x"), json!("y")), &server, &ids);
        assert_eq!(plan, Plan::Skip);
    }

    #[test]
    fn items_made_offline_get_their_server_ids() {
        let server = snapshot();
        let mut ids = HashMap::new();
        ids.insert("local-1".to_string(), "b".to_string());
        let (plan, _) = reconcile(&update("local-1", "notes", Value::Null, json!("Written offline")), &server, &ids);
        let Plan::Send(Change::Update { id, .. }) = plan else { panic!("{plan:?}") };
        assert_eq!(id, "b");
        let (plan, _) = reconcile(
            &Change::SetPlan { day: "d".into(), task_ids: vec!["local-1".into(), "local-9".into()] },
            &server,
            &ids,
        );
        assert_eq!(plan, Plan::Send(Change::SetPlan { day: "d".into(), task_ids: vec!["b".into()] }));
    }

    #[test]
    fn time_entries_wait_and_are_sent_once() {
        let mut copy = snapshot();
        let entry = |id: &str, task: &str, start: i64, end: Option<i64>| TimeEntry {
            id: id.into(),
            task_id: task.into(),
            started_at: start,
            ended_at: end,
            note: String::new(),
        };
        apply(&mut copy, &Change::SaveTime { entry: entry("t1", "a", 1_000, None) }).unwrap();
        // Starting another ends the first where the second starts.
        apply(&mut copy, &Change::SaveTime { entry: entry("t2", "b", 5_000, None) }).unwrap();
        assert_eq!(copy.time.iter().find(|e| e.id == "t1").unwrap().ended_at, Some(5_000));
        apply(&mut copy, &Change::SaveTime { entry: entry("t2", "b", 5_000, Some(9_000)) }).unwrap();
        assert_eq!(copy.time.len(), 2);
        apply(&mut copy, &Change::DeleteTime { id: "t1".into() }).unwrap();
        assert_eq!(copy.time.len(), 1);

        // Saving the same entry twice keeps one change: its latest version.
        let mut outbox = Outbox::default();
        outbox.push(Change::SaveTime { entry: entry("t3", "a", 1, None) });
        outbox.push(Change::SaveTime { entry: entry("t3", "a", 1, Some(2)) });
        assert_eq!(outbox.changes, vec![Change::SaveTime { entry: entry("t3", "a", 1, Some(2)) }]);

        // Time on a work item made offline gets its server id, or is dropped if it never got one.
        let mut ids = HashMap::new();
        ids.insert("local-1".to_string(), "b".to_string());
        let (plan, _) = reconcile(&Change::SaveTime { entry: entry("t4", "local-1", 1, Some(2)) }, &copy, &ids);
        assert_eq!(plan, Plan::Send(Change::SaveTime { entry: entry("t4", "b", 1, Some(2)) }));
        let (plan, _) = reconcile(&Change::SaveTime { entry: entry("t5", "local-9", 1, Some(2)) }, &copy, &ids);
        assert_eq!(plan, Plan::Skip);
    }
}
