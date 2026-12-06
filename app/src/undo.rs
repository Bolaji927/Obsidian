//! Undo and redo for work items (Ctrl Z, Ctrl Shift Z).
//!
//! Before a change the app keeps a copy of each work item it touches: its fields, labels, lane and
//! place in the lane, and whether it was archived. Undo puts those back through the same store calls
//! the app makes (so it works on the local file and on a server alike, and History records it), and
//! keeps the state it replaced, for redo. A new work item's "before" is "not there": undoing it
//! archives it (restorable, nothing lost). Today's plan for a day is kept the same way. Deleting
//! is not undone: it asks first, and its data is gone.

use openboard_core::{CoreError, TaskItem};

use crate::backend::Store;

/// How many changes undo remembers.
const DEPTH: usize = 50;

/// One work item as it was.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    /// `None`: it didn't exist yet.
    pub task: Option<TaskItem>,
    /// Its place in its lane, counted without itself.
    pub index: u32,
}

/// One undoable change.
#[derive(Clone, Debug, Default)]
pub struct Step {
    /// What the change was, for "Undid …".
    pub label: String,
    pub tasks: Vec<Snapshot>,
    /// Days' plans as they were: each day and its work items in order.
    pub plans: Vec<(String, Vec<String>)>,
}

#[derive(Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// The last change's key and time, so typing in one field is one step.
    last: Option<(String, std::time::Instant)>,
}

impl History {
    /// Like `push`, but a change with the same key within a minute of the last joins it.
    pub fn push_merging(&mut self, key: String, step: Step) {
        let now = std::time::Instant::now();
        let joins = self.last.as_ref().is_some_and(|(k, at)| *k == key && now.duration_since(*at).as_secs() < 60);
        self.last = Some((key, now));
        if joins && !self.undo.is_empty() {
            self.redo.clear();
            return;
        }
        self.undo.push(step);
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn push(&mut self, step: Step) {
        self.last = None;
        self.undo.push(step);
        if self.undo.len() > DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Forgets everything, for a switch to another data file or server.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    /// Undoes the last change; returns its label.
    pub fn undo(&mut self, store: &Store) -> Result<Option<String>, CoreError> {
        let Some(step) = self.undo.pop() else { return Ok(None) };
        let inverse = capture_like(store, &step);
        match restore(store, &step) {
            Ok(()) => {
                self.redo.push(inverse);
                Ok(Some(step.label))
            }
            Err(error) => Err(error),
        }
    }

    pub fn redo(&mut self, store: &Store) -> Result<Option<String>, CoreError> {
        let Some(step) = self.redo.pop() else { return Ok(None) };
        let inverse = capture_like(store, &step);
        restore(store, &step)?;
        self.undo.push(inverse);
        Ok(Some(step.label))
    }
}

/// Finds a work item, archived ones included.
pub fn find(store: &Store, id: &str) -> Option<TaskItem> {
    let projects = store.projects(true).ok()?;
    projects.iter().find_map(|p| {
        let mut tasks = store.tasks(p.id.clone()).unwrap_or_default();
        if !tasks.iter().any(|t| t.id == id) {
            tasks.extend(store.archived_tasks(p.id.clone()).unwrap_or_default());
        }
        tasks.into_iter().find(|t| t.id == id)
    })
}

/// A work item as it is now.
pub fn snapshot(store: &Store, id: &str) -> Snapshot {
    let task = find(store, id);
    let index = task
        .as_ref()
        .and_then(|task| {
            let lane: Vec<TaskItem> = store
                .tasks(task.project_id.clone())
                .ok()?
                .into_iter()
                .filter(|t| t.lane_id == task.lane_id && t.archived_at.is_none())
                .collect();
            lane.iter().position(|t| t.id == task.id)
        })
        .unwrap_or(0) as u32;
    Snapshot { id: id.to_string(), task, index }
}

/// A day's plan as it is now.
pub fn plan(store: &Store, day: &str) -> (String, Vec<String>) {
    let ids =
        store.today_plan(day.to_string()).map(|p| p.planned.into_iter().map(|t| t.id).collect()).unwrap_or_default();
    (day.to_string(), ids)
}

/// The current state of everything `step` would change: undoing `step` and then this gets back here.
fn capture_like(store: &Store, step: &Step) -> Step {
    Step {
        label: step.label.clone(),
        tasks: step.tasks.iter().map(|s| snapshot(store, &s.id)).collect(),
        plans: step.plans.iter().map(|(day, _)| plan(store, day)).collect(),
    }
}

fn sorted(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

/// Puts each work item (and the plan) back as `step` recorded it.
fn restore(store: &Store, step: &Step) -> Result<(), CoreError> {
    for snap in &step.tasks {
        let current = find(store, &snap.id);
        match (&snap.task, current) {
            // It was made by the change: archive it.
            (None, Some(current)) if current.archived_at.is_none() => {
                store.archive_task(current.id)?;
            }
            (None, _) => {}
            // Deleted since: nothing to put back.
            (Some(_), None) => {
                return Err(CoreError::NotFound { id: snap.id.clone() });
            }
            (Some(want), Some(current)) => {
                if want.archived_at.is_none() && current.archived_at.is_some() {
                    store.restore_task(current.id.clone())?;
                }
                let fields_differ = want.title != current.title
                    || want.notes != current.notes
                    || want.kind != current.kind
                    || want.priority != current.priority
                    || want.due_date != current.due_date
                    || want.module_id != current.module_id;
                if fields_differ {
                    store.update_task(TaskItem {
                        title: want.title.clone(),
                        notes: want.notes.clone(),
                        kind: want.kind,
                        priority: want.priority,
                        due_date: want.due_date.clone(),
                        module_id: want.module_id.clone(),
                        ..current.clone()
                    })?;
                }
                if sorted(&want.label_ids) != sorted(&current.label_ids) {
                    store.set_task_labels(current.id.clone(), want.label_ids.clone())?;
                }
                let now = snapshot(store, &current.id);
                let moved = now.task.as_ref().is_some_and(|t| t.lane_id != want.lane_id) || now.index != snap.index;
                if want.archived_at.is_none() && moved {
                    store.move_task(current.id.clone(), want.lane_id.clone(), snap.index)?;
                }
                if want.archived_at.is_some() && current.archived_at.is_none() {
                    store.archive_task(current.id.clone())?;
                }
            }
        }
    }
    for (day, ids) in &step.plans {
        store.set_day_plan(day.clone(), ids.clone())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openboard_core::{Priority, ProjectStore, TaskStatus};
    use std::sync::Arc;

    fn store() -> (Store, String, String, String) {
        let path = std::env::temp_dir().join(format!("openboard-undo-{}.sqlite", uuid_like()));
        let local = ProjectStore::open(path.to_string_lossy().into_owned()).unwrap();
        let project = local.create_project("Site".into()).unwrap();
        let lanes = local.lanes(project.id.clone()).unwrap();
        let todo = lanes.iter().find(|l| l.status == TaskStatus::Todo).unwrap().id.clone();
        let done = lanes.iter().find(|l| l.status == TaskStatus::Done).unwrap().id.clone();
        (Store::Local(Arc::clone(&local)), project.id, todo, done)
    }

    fn uuid_like() -> String {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        format!("{}-{nanos}", std::process::id())
    }

    #[test]
    fn undo_and_redo_edits_moves_labels_and_new_items() {
        let (store, project, todo, done) = store();
        let mut history = History::default();
        let a = store.create_task(todo.clone(), "First".into(), false).unwrap();
        let b = store.create_task(todo.clone(), "Second".into(), false).unwrap();

        // An edit.
        history.push(Step { label: "edit".into(), tasks: vec![snapshot(&store, &a.id)], plans: vec![] });
        store
            .update_task(TaskItem { title: "Renamed".into(), priority: Priority::High, ..find(&store, &a.id).unwrap() })
            .unwrap();
        assert_eq!(history.undo(&store).unwrap().as_deref(), Some("edit"));
        let back = find(&store, &a.id).unwrap();
        assert_eq!((back.title.as_str(), back.priority), ("First", Priority::NoPriority));
        history.redo(&store).unwrap();
        assert_eq!(find(&store, &a.id).unwrap().title, "Renamed");
        history.undo(&store).unwrap();

        // A move to Done and back to its place (second of two).
        history.push(Step { label: "move".into(), tasks: vec![snapshot(&store, &b.id)], plans: vec![] });
        store.move_task(b.id.clone(), done.clone(), 0).unwrap();
        history.undo(&store).unwrap();
        let lane: Vec<String> =
            store.tasks(project.clone()).unwrap().into_iter().filter(|t| t.lane_id == todo).map(|t| t.title).collect();
        assert_eq!(lane, ["First", "Second"]);
        assert_eq!(find(&store, &b.id).unwrap().status, TaskStatus::Todo);

        // A new work item: undo archives it, redo brings it back.
        let made = store.create_task(todo.clone(), "Third".into(), false).unwrap();
        history.push(Step {
            label: "new".into(),
            tasks: vec![Snapshot { id: made.id.clone(), task: None, index: 0 }],
            plans: vec![],
        });
        history.undo(&store).unwrap();
        assert!(find(&store, &made.id).unwrap().archived_at.is_some());
        history.redo(&store).unwrap();
        assert!(find(&store, &made.id).unwrap().archived_at.is_none());

        // Archive, undone.
        history.push(Step { label: "archive".into(), tasks: vec![snapshot(&store, &a.id)], plans: vec![] });
        store.archive_task(a.id.clone()).unwrap();
        history.undo(&store).unwrap();
        assert!(find(&store, &a.id).unwrap().archived_at.is_none());

        // Today's plan.
        let day = "2026-12-07".to_string();
        history.push(Step { label: "plan".into(), tasks: vec![], plans: vec![plan(&store, &day)] });
        store.plan_task(day.clone(), a.id.clone()).unwrap();
        history.undo(&store).unwrap();
        assert!(store.today_plan(day.clone()).unwrap().planned.is_empty());
        history.redo(&store).unwrap();
        assert_eq!(store.today_plan(day).unwrap().planned.len(), 1);

        // A new change clears redo; deleted items can't come back.
        history.push(Step { label: "edit".into(), tasks: vec![snapshot(&store, &b.id)], plans: vec![] });
        assert!(!history.can_redo());
        store.delete_task(b.id.clone()).unwrap();
        assert!(history.undo(&store).is_err());
    }
}
