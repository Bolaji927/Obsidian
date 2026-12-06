//! Templates: a whole board, or one module with its work items, saved to start from again.
//!
//! A board template keeps the lanes, labels, modules and their work items, the work items in no
//! module, and the project's icon, color, and theme. "New project from template" makes a project
//! with all of it. A module template keeps one module and its work items; adding it to a board
//! makes the module there, so the same module can go on many boards.
//!
//! A template starts work fresh: items that were in progress or done go to the first To Do lane
//! (else the Backlog), due dates and history aren't kept, and ids are new. Items keep their title,
//! notes, type, priority, labels, and lane when the lane is a Backlog or To Do lane. On another
//! board, lanes match by name, then by status; labels match by name and missing ones are made.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::db;
use crate::error::CoreError;
use crate::model::{
    Lane, Module, NewProject, Priority, Project, TaskItem, TaskKind, TaskLabel, TaskStatus, ThemeMode, required_text,
};
use crate::store::{ProjectStore, insert_project, record};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "lowercase")]
pub enum TemplateKind {
    Board,
    Module,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TemplateLane {
    pub name: String,
    pub status: TaskStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TemplateLabel {
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TemplateTask {
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub kind: TaskKind,
    #[serde(default = "no_priority")]
    pub priority: Priority,
    /// The lane's name on the board it came from.
    #[serde(default)]
    pub lane: String,
    /// Label names.
    #[serde(default)]
    pub labels: Vec<String>,
}

fn no_priority() -> Priority {
    Priority::NoPriority
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TemplateModule {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tasks: Vec<TemplateTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Template {
    pub id: String,
    pub kind: TemplateKind,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub created_at: i64,
    #[serde(default)]
    pub sort_order: i64,
    /// Board templates only; a module template uses the lanes of the board it's added to.
    #[serde(default)]
    pub lanes: Vec<TemplateLane>,
    /// Labels the work items use (all of the project's, for a board).
    #[serde(default)]
    pub labels: Vec<TemplateLabel>,
    /// One, for a module template.
    #[serde(default)]
    pub modules: Vec<TemplateModule>,
    /// Work items in no module (board templates).
    #[serde(default)]
    pub tasks: Vec<TemplateTask>,
    /// The project's look (board templates).
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub theme_colors: Vec<String>,
    #[serde(default)]
    pub theme_mode: ThemeMode,
    #[serde(default)]
    pub theme_intensity: i64,
    #[serde(default)]
    pub theme_grain: i64,
}

impl Template {
    /// How many work items it makes.
    pub fn task_count(&self) -> usize {
        self.tasks.len() + self.modules.iter().map(|m| m.tasks.len()).sum::<usize>()
    }
}

// ---------- Storage: one row per template, its content as JSON ----------

pub(crate) fn create_table(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        r"
        CREATE TABLE template (
            id          TEXT PRIMARY KEY,
            kind        TEXT NOT NULL,
            name        TEXT NOT NULL,
            sort_order  INTEGER NOT NULL DEFAULT 0,
            created_at  INTEGER NOT NULL,
            content     TEXT NOT NULL
        );
        ",
    )?;
    Ok(())
}

fn storage(error: serde_json::Error) -> CoreError {
    CoreError::Storage { message: error.to_string() }
}

pub(crate) fn all(conn: &Connection) -> Result<Vec<Template>, CoreError> {
    let mut statement = conn.prepare_cached("SELECT content FROM template ORDER BY sort_order, created_at")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    let mut templates = vec![];
    for content in rows {
        templates.push(serde_json::from_str(&content?).map_err(storage)?);
    }
    Ok(templates)
}

pub(crate) fn one(conn: &Connection, id: &str) -> Result<Template, CoreError> {
    let content: Option<String> =
        conn.query_row("SELECT content FROM template WHERE id = ?1", [id], |row| row.get(0)).optional()?;
    let content = content.ok_or_else(|| CoreError::not_found(id))?;
    serde_json::from_str(&content).map_err(storage)
}

pub(crate) fn upsert(conn: &Connection, template: &Template) -> Result<(), CoreError> {
    let kind = match template.kind {
        TemplateKind::Board => "board",
        TemplateKind::Module => "module",
    };
    conn.prepare_cached(
        "INSERT INTO template (id, kind, name, sort_order, created_at, content) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (id) DO UPDATE SET kind = excluded.kind, name = excluded.name,
             sort_order = excluded.sort_order, created_at = excluded.created_at, content = excluded.content",
    )?
    .execute(params![
        template.id,
        kind,
        template.name,
        template.sort_order,
        template.created_at,
        serde_json::to_string(template).map_err(storage)?
    ])?;
    Ok(())
}

fn next_order(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn.query_row("SELECT COALESCE(MAX(sort_order) + 1, 0) FROM template", [], |row| row.get(0))?)
}

// ---------- Saving ----------

fn template_task(task: &TaskItem, lanes: &[Lane], labels: &[TaskLabel]) -> TemplateTask {
    TemplateTask {
        title: task.title.clone(),
        notes: task.notes.clone(),
        kind: task.kind,
        priority: task.priority,
        lane: lanes.iter().find(|l| l.id == task.lane_id).map(|l| l.name.clone()).unwrap_or_default(),
        labels: task
            .label_ids
            .iter()
            .filter_map(|id| labels.iter().find(|l| &l.id == id))
            .map(|l| l.name.clone())
            .collect(),
    }
}

fn blank(kind: TemplateKind, name: String, description: String, conn: &Connection) -> Result<Template, CoreError> {
    Ok(Template {
        id: db::new_id(),
        kind,
        name,
        description: description.trim().to_string(),
        created_at: db::now_millis(),
        sort_order: next_order(conn)?,
        lanes: vec![],
        labels: vec![],
        modules: vec![],
        tasks: vec![],
        icon: String::new(),
        color: String::new(),
        theme_colors: vec![],
        theme_mode: ThemeMode::Auto,
        theme_intensity: 0,
        theme_grain: 0,
    })
}

fn board(conn: &Connection, project: &Project, name: String, description: String) -> Result<Template, CoreError> {
    let lanes = db::lanes(conn, &project.id)?;
    let labels = db::labels(conn, &project.id)?;
    let modules = db::modules(conn, Some(&project.id))?;
    let tasks = db::tasks_in_project(conn, &project.id)?;
    let mut template = blank(TemplateKind::Board, name, description, conn)?;
    template.lanes = lanes.iter().map(|l| TemplateLane { name: l.name.clone(), status: l.status }).collect();
    template.labels = labels.iter().map(|l| TemplateLabel { name: l.name.clone(), color: l.color.clone() }).collect();
    template.modules = modules
        .iter()
        .map(|m| TemplateModule {
            name: m.name.clone(),
            description: m.description.clone(),
            tasks: tasks
                .iter()
                .filter(|t| t.module_id.as_deref() == Some(&m.id))
                .map(|t| template_task(t, &lanes, &labels))
                .collect(),
        })
        .collect();
    template.tasks = tasks
        .iter()
        .filter(|t| t.module_id.as_ref().is_none_or(|id| !modules.iter().any(|m| &m.id == id)))
        .map(|t| template_task(t, &lanes, &labels))
        .collect();
    template.icon = project.icon.clone();
    template.color = project.color.clone();
    template.theme_colors = project.theme_colors.clone();
    template.theme_mode = project.theme_mode;
    template.theme_intensity = project.theme_intensity;
    template.theme_grain = project.theme_grain;
    Ok(template)
}

fn module(conn: &Connection, module: &Module, name: String, description: String) -> Result<Template, CoreError> {
    let lanes = db::lanes(conn, &module.project_id)?;
    let labels = db::labels(conn, &module.project_id)?;
    let tasks: Vec<TaskItem> = db::tasks_in_project(conn, &module.project_id)?
        .into_iter()
        .filter(|t| t.module_id.as_deref() == Some(&module.id))
        .collect();
    let mut template = blank(TemplateKind::Module, name, description, conn)?;
    // Only the labels its work items use.
    template.labels = labels
        .iter()
        .filter(|l| tasks.iter().any(|t| t.label_ids.contains(&l.id)))
        .map(|l| TemplateLabel { name: l.name.clone(), color: l.color.clone() })
        .collect();
    template.modules = vec![TemplateModule {
        name: module.name.clone(),
        description: module.description.clone(),
        tasks: tasks.iter().map(|t| template_task(t, &lanes, &labels)).collect(),
    }];
    Ok(template)
}

// ---------- Using ----------

/// Where a template's work item lands on a board: its lane by name when that is a Backlog or To Do
/// lane, else the first To Do lane, else the Backlog, else the first lane.
fn lane_for<'a>(lanes: &'a [Lane], wanted: &str) -> &'a Lane {
    let fresh = |l: &&Lane| matches!(l.status, TaskStatus::Backlog | TaskStatus::Todo);
    lanes
        .iter()
        .filter(fresh)
        .find(|l| l.name.eq_ignore_ascii_case(wanted.trim()))
        .or_else(|| lanes.iter().find(|l| l.status == TaskStatus::Todo))
        .or_else(|| lanes.iter().find(|l| l.status == TaskStatus::Backlog))
        .unwrap_or(&lanes[0])
}

/// Makes the labels the template uses that the project lacks; returns name → id for all of them.
fn ensure_labels(
    conn: &Connection,
    project_id: &str,
    labels: &[TemplateLabel],
) -> Result<Vec<(String, String)>, CoreError> {
    let mut existing = db::labels(conn, project_id)?;
    for wanted in labels {
        if wanted.name.trim().is_empty() || existing.iter().any(|l| l.name.eq_ignore_ascii_case(wanted.name.trim())) {
            continue;
        }
        let label = TaskLabel {
            id: db::new_id(),
            project_id: project_id.to_string(),
            name: wanted.name.trim().to_string(),
            color: wanted.color.clone(),
            sort_order: db::next_label_order(conn, project_id)?,
        };
        db::upsert_label(conn, &label)?;
        existing.push(label);
    }
    Ok(existing.into_iter().map(|l| (l.name.to_lowercase(), l.id)).collect())
}

fn add_tasks(
    conn: &Connection,
    project_id: &str,
    lanes: &[Lane],
    labels: &[(String, String)],
    module_id: Option<&str>,
    tasks: &[TemplateTask],
) -> Result<(), CoreError> {
    for item in tasks {
        let Ok(title) = required_text(&item.title, "Task title") else { continue };
        let lane = lane_for(lanes, &item.lane);
        let mut order = db::task_ids_in_lane(conn, &lane.id)?;
        let task = TaskItem {
            id: db::new_id(),
            number: db::take_task_number(conn, project_id)?,
            project_id: project_id.to_string(),
            lane_id: lane.id.clone(),
            title,
            notes: item.notes.clone(),
            status: TaskStatus::Todo,
            priority: item.priority,
            due_date: None,
            sort_order: 0,
            created_at: db::now_millis(),
            completed_at: None,
            label_ids: vec![],
            kind: item.kind,
            cycle_id: None,
            module_id: module_id.map(str::to_string),
            archived_at: None,
            estimate_minutes: None,
        }
        .with_status(lane.status);
        order.push(task.id.clone());
        db::upsert_task(conn, &task)?;
        db::set_task_order(conn, &order)?;
        let label_ids: Vec<String> = item
            .labels
            .iter()
            .filter_map(|name| labels.iter().find(|(n, _)| *n == name.trim().to_lowercase()).map(|(_, id)| id.clone()))
            .collect();
        db::set_task_labels(conn, &task.id, &label_ids)?;
        record(conn, &task.id, "created", "", &lane.name)?;
    }
    Ok(())
}

/// A module name not yet used in the project: the name, else "Name 2", "Name 3"…
fn free_module_name(conn: &Connection, project_id: &str, name: &str) -> Result<String, CoreError> {
    let taken: Vec<String> = db::modules(conn, Some(project_id))?.into_iter().map(|m| m.name.to_lowercase()).collect();
    if !taken.contains(&name.to_lowercase()) {
        return Ok(name.to_string());
    }
    Ok((2..).map(|n| format!("{name} {n}")).find(|candidate| !taken.contains(&candidate.to_lowercase())).unwrap())
}

fn add_module(
    conn: &Connection,
    project_id: &str,
    lanes: &[Lane],
    labels: &[(String, String)],
    module: &TemplateModule,
) -> Result<Module, CoreError> {
    let name = required_text(&module.name, "Module name")?;
    let created = Module {
        id: db::new_id(),
        sort_order: db::next_order(conn, "module", project_id)?,
        project_id: project_id.to_string(),
        name: free_module_name(conn, project_id, &name)?,
        description: module.description.trim().to_string(),
    };
    db::upsert_module(conn, &created)?;
    add_tasks(conn, project_id, lanes, labels, Some(&created.id), &module.tasks)?;
    Ok(created)
}

/// The lanes a board template asks for, made valid: exactly one Backlog first, then the rest in
/// order, with Done lanes last.
fn board_lanes(template: &Template, project_id: &str) -> Vec<Lane> {
    let wanted: Vec<&TemplateLane> = template.lanes.iter().filter(|l| !l.name.trim().is_empty()).collect();
    if wanted.iter().all(|l| l.status != TaskStatus::Todo) {
        // No usable board lanes: the default ones.
        return db::DEFAULT_LANES
            .iter()
            .enumerate()
            .map(|(i, (name, status))| Lane {
                id: db::new_id(),
                project_id: project_id.to_string(),
                name: name.to_string(),
                status: *status,
                sort_order: i as i64,
            })
            .collect();
    }
    let backlog = wanted.iter().find(|l| l.status == TaskStatus::Backlog).map_or("Backlog", |l| l.name.trim());
    let mut lanes = vec![(backlog.to_string(), TaskStatus::Backlog)];
    let rest = wanted.iter().filter(|l| l.status != TaskStatus::Backlog);
    lanes.extend(rest.clone().filter(|l| l.status != TaskStatus::Done).map(|l| (l.name.trim().to_string(), l.status)));
    lanes.extend(rest.filter(|l| l.status == TaskStatus::Done).map(|l| (l.name.trim().to_string(), l.status)));
    lanes
        .into_iter()
        .enumerate()
        .map(|(i, (name, status))| Lane {
            id: db::new_id(),
            project_id: project_id.to_string(),
            name,
            status,
            sort_order: i as i64,
        })
        .collect()
}

#[uniffi::export]
impl ProjectStore {
    /// Every saved template, boards and modules, in the order they were made.
    pub fn templates(&self) -> Result<Vec<Template>, CoreError> {
        all(&self.connection())
    }

    /// Saves a project's board as a template: lanes, labels, modules and their work items, the other
    /// work items, and the project's look. Archived items are left out.
    pub fn save_board_template(
        &self,
        project_id: String,
        name: String,
        description: String,
    ) -> Result<Template, CoreError> {
        let connection = self.connection();
        let project = db::project(&connection, &project_id)?;
        let name = if name.trim().is_empty() { project.name.clone() } else { name.trim().to_string() };
        let template = board(&connection, &project, name, description)?;
        upsert(&connection, &template)?;
        Ok(template)
    }

    /// Saves a module and its work items as a template, to add to any board.
    pub fn save_module_template(
        &self,
        module_id: String,
        name: String,
        description: String,
    ) -> Result<Template, CoreError> {
        let connection = self.connection();
        let saved = db::module(&connection, &module_id)?;
        let name = if name.trim().is_empty() { saved.name.clone() } else { name.trim().to_string() };
        let template = module(&connection, &saved, name, description)?;
        upsert(&connection, &template)?;
        Ok(template)
    }

    /// Makes a new project from a board template, with its lanes, labels, modules, and work items.
    /// An empty key picks one from the name.
    pub fn create_project_from_template(
        &self,
        template_id: String,
        name: String,
        key: String,
    ) -> Result<Project, CoreError> {
        let mut connection = self.connection();
        let template = one(&connection, &template_id)?;
        if template.kind != TemplateKind::Board {
            return Err(CoreError::invalid("That's a module template. Add it to a board instead."));
        }
        let transaction = connection.transaction()?;
        let project = insert_project(
            &transaction,
            NewProject {
                name,
                key,
                icon: template.icon.clone(),
                color: template.color.clone(),
                theme_colors: template.theme_colors.clone(),
                theme_mode: template.theme_mode,
                theme_intensity: template.theme_intensity,
                theme_grain: template.theme_grain,
            },
        )?;
        let lanes = board_lanes(&template, &project.id);
        for lane in &lanes {
            db::upsert_lane(&transaction, lane)?;
        }
        let labels = ensure_labels(&transaction, &project.id, &template.labels)?;
        for module in &template.modules {
            add_module(&transaction, &project.id, &lanes, &labels, module)?;
        }
        add_tasks(&transaction, &project.id, &lanes, &labels, None, &template.tasks)?;
        transaction.commit()?;
        Ok(project)
    }

    /// Adds a module template to a board: the module, its work items, and the labels they use.
    /// A board template adds all its modules (and not its other work items or lanes).
    pub fn add_template_to_project(&self, template_id: String, project_id: String) -> Result<Vec<Module>, CoreError> {
        let mut connection = self.connection();
        let template = one(&connection, &template_id)?;
        db::project(&connection, &project_id)?;
        let transaction = connection.transaction()?;
        let lanes = db::lanes(&transaction, &project_id)?;
        if lanes.is_empty() {
            return Err(CoreError::invalid("That project has no lanes."));
        }
        let labels = ensure_labels(&transaction, &project_id, &template.labels)?;
        let mut added = vec![];
        for module in &template.modules {
            added.push(add_module(&transaction, &project_id, &lanes, &labels, module)?);
        }
        transaction.commit()?;
        Ok(added)
    }

    /// Renames a template and changes its description.
    pub fn rename_template(&self, id: String, name: String, description: String) -> Result<Template, CoreError> {
        let name = required_text(&name, "Template name")?;
        let connection = self.connection();
        let template = Template { name, description: description.trim().to_string(), ..one(&connection, &id)? };
        upsert(&connection, &template)?;
        Ok(template)
    }

    pub fn delete_template(&self, id: String) -> Result<(), CoreError> {
        let deleted = self.connection().execute("DELETE FROM template WHERE id = ?1", [&id])?;
        if deleted == 0 {
            return Err(CoreError::not_found(&id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::IN_MEMORY;
    use std::sync::Arc;

    fn store() -> Arc<ProjectStore> {
        ProjectStore::open(IN_MEMORY.into()).unwrap()
    }

    fn lane(store: &ProjectStore, project: &str, status: TaskStatus) -> Lane {
        store.lanes(project.into()).unwrap().into_iter().find(|l| l.status == status).unwrap()
    }

    /// A small project: a Review lane, two labels, a module with two items, a loose item, a done one.
    fn sample(store: &ProjectStore) -> (Project, Module) {
        let project = store.create_project("Kitchen".into()).unwrap();
        store.create_lane(project.id.clone(), "Review".into(), TaskStatus::Doing).unwrap();
        let tiles = store.create_label(project.id.clone(), "Tiles".into(), "orange".into()).unwrap();
        store.create_label(project.id.clone(), "Unused".into(), "gray".into()).unwrap();
        let module = store.create_module(project.id.clone(), "Demolition".into(), "Strip it".into()).unwrap();
        let todo = lane(store, &project.id, TaskStatus::Todo);
        let mut a = store.create_task(todo.id.clone(), "Remove cabinets".into(), false).unwrap();
        a.module_id = Some(module.id.clone());
        a.notes = "Mind the pipes".into();
        a.priority = Priority::High;
        a.due_date = Some("2026-12-24".into());
        store.update_task(a.clone()).unwrap();
        store.set_task_labels(a.id.clone(), vec![tiles.id.clone()]).unwrap();
        let backlog = lane(store, &project.id, TaskStatus::Backlog);
        let mut b = store.create_task(backlog.id.clone(), "Rent a skip".into(), false).unwrap();
        b.module_id = Some(module.id.clone());
        store.update_task(b).unwrap();
        store.create_task(todo.id.clone(), "Pick a sink".into(), false).unwrap();
        let done = store.create_task(todo.id.clone(), "Measure the room".into(), false).unwrap();
        store.set_task_status(done.id.clone(), TaskStatus::Done).unwrap();
        let gone = store.create_task(todo.id, "Old idea".into(), false).unwrap();
        store.archive_task(gone.id).unwrap();
        (project, module)
    }

    #[test]
    fn a_board_template_makes_the_same_board_fresh() {
        let store = store();
        let (project, _) = sample(&store);
        let template = store.save_board_template(project.id.clone(), "".into(), "For kitchens".into()).unwrap();
        assert_eq!(template.name, "Kitchen");
        assert_eq!(template.lanes.len(), 5);
        assert_eq!(template.task_count(), 4, "archived items are left out");

        let made = store.create_project_from_template(template.id.clone(), "Bathroom".into(), "".into()).unwrap();
        assert_eq!(made.name, "Bathroom");
        assert_ne!(made.key, project.key);
        assert_eq!(made.color, project.color);
        let lanes: Vec<String> = store.lanes(made.id.clone()).unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(lanes, ["Backlog", "To Do", "In Progress", "Review", "Done"]);
        let labels: Vec<String> = store.labels(made.id.clone()).unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(labels, ["Tiles", "Unused"]);
        let modules = store.modules(made.id.clone()).unwrap();
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0].description, "Strip it");

        let tasks = store.tasks(made.id.clone()).unwrap();
        assert_eq!(tasks.len(), 4);
        let cabinets = tasks.iter().find(|t| t.title == "Remove cabinets").unwrap();
        assert_eq!(cabinets.notes, "Mind the pipes");
        assert_eq!(cabinets.priority, Priority::High);
        assert_eq!(cabinets.due_date, None, "due dates aren't kept");
        assert_eq!(cabinets.module_id.as_deref(), Some(modules[0].id.as_str()));
        assert_eq!(cabinets.label_ids.len(), 1);
        let skip = tasks.iter().find(|t| t.title == "Rent a skip").unwrap();
        assert_eq!(skip.status, TaskStatus::Backlog, "a Backlog item stays in the Backlog");
        let measured = tasks.iter().find(|t| t.title == "Measure the room").unwrap();
        assert_eq!(measured.status, TaskStatus::Todo, "done work starts again");
        let numbers: Vec<i64> = tasks.iter().map(|t| t.number).collect();
        assert!(numbers.iter().all(|n| (1..=4).contains(n)));
        assert_eq!(store.task_history(cabinets.id.clone()).unwrap().len(), 1, "only 'created'");
        // The original is untouched.
        assert_eq!(store.tasks(project.id).unwrap().len(), 4);
    }

    #[test]
    fn a_module_template_goes_on_any_board() {
        let store = store();
        let (project, module) = sample(&store);
        let template = store.save_module_template(module.id.clone(), "".into(), "".into()).unwrap();
        assert_eq!(template.kind, TemplateKind::Module);
        assert_eq!(template.labels.len(), 1, "only the labels its items use");
        assert!(template.lanes.is_empty() && template.tasks.is_empty());

        // A board with other lanes and a label of the same name in another case.
        let other = store.create_project("Garage".into()).unwrap();
        store.create_label(other.id.clone(), "tiles".into(), "red".into()).unwrap();
        let todo = lane(&store, &other.id, TaskStatus::Todo);
        store.rename_lane(todo.id.clone(), "Next".into()).unwrap();
        let added = store.add_template_to_project(template.id.clone(), other.id.clone()).unwrap();
        assert_eq!(added[0].name, "Demolition");
        assert_eq!(store.labels(other.id.clone()).unwrap().len(), 1, "labels match by name");
        let tasks = store.tasks(other.id.clone()).unwrap();
        assert_eq!(tasks.len(), 2);
        let cabinets = tasks.iter().find(|t| t.title == "Remove cabinets").unwrap();
        assert_eq!(cabinets.lane_id, todo.id, "no lane called To Do: the first To Do lane");
        assert_eq!(cabinets.label_ids.len(), 1);

        // Again on the same board: a second module, named so it can be told apart.
        let again = store.add_template_to_project(template.id.clone(), other.id.clone()).unwrap();
        assert_eq!(again[0].name, "Demolition 2");
        // And back on its own board.
        store.add_template_to_project(template.id, project.id.clone()).unwrap();
        assert_eq!(store.modules(project.id).unwrap().len(), 2);
    }

    #[test]
    fn templates_are_renamed_listed_and_deleted() {
        let store = store();
        let (project, module) = sample(&store);
        let board = store.save_board_template(project.id.clone(), "House".into(), "".into()).unwrap();
        let part = store.save_module_template(module.id, "Demo".into(), "".into()).unwrap();
        assert!(store.create_project_from_template(part.id.clone(), "X".into(), "".into()).is_err());
        assert!(store.rename_template(board.id.clone(), " ".into(), "".into()).is_err());
        store.rename_template(board.id.clone(), "Home".into(), "A whole house".into()).unwrap();
        let names: Vec<String> = store.templates().unwrap().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["Home", "Demo"]);
        store.delete_template(board.id.clone()).unwrap();
        assert!(store.delete_template(board.id).is_err());
        assert_eq!(store.templates().unwrap().len(), 1);
        // Deleting the project leaves its templates.
        store.delete_project(project.id).unwrap();
        assert_eq!(store.templates().unwrap().len(), 1);
    }

    #[test]
    fn a_template_without_usable_lanes_gets_the_default_ones() {
        let store = store();
        let project = store.create_project("Empty".into()).unwrap();
        let mut template = store.save_board_template(project.id, "Bare".into(), "".into()).unwrap();
        template.lanes = vec![TemplateLane { name: "Only".into(), status: TaskStatus::Done }];
        upsert(&store.connection(), &template).unwrap();
        let made = store.create_project_from_template(template.id, "New".into(), "".into()).unwrap();
        assert_eq!(store.lanes(made.id).unwrap().len(), 4);
    }
}
