//! A board as a Markdown file: its work items grouped by module (or lane), with the details the
//! person picked.
//!
//! The file opens with the project's name as a heading (level 1 unless `heading_level` says
//! otherwise), optionally after YAML front matter and followed by a summary line and the board's
//! notes. Then come the groups: modules in board order (work items in no module last, under "No
//! module"), lanes, modules with their lanes as sub-headings, or one list. Within a group, work items
//! are in board order (lane, then position), or sorted by priority or due date.
//!
//! Each work item is shown in one of four layouts:
//! - `sections`: a heading, a line of details, then its notes;
//! - `checklist`: one `- [ ]` line (`- [x]` when done), details after the title, notes indented;
//! - `table`: one table per group, a row per work item, a column per detail;
//! - `work_plan`: task cards, three to a row (HTML with inline styles, which Obsidian, VS Code's
//!   preview, Typora, and browsers draw as cards; GitHub drops the styles and stacks them).
//!
//! Headings inside notes move down so they nest under their work item instead of breaking the
//! outline. Filters pick modules, a due-date range, whether TBD and undated work items stay, done
//! and archived items, and at most so many work items per group.

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::model::{Lane, Module, Priority, Project, TBD, TaskItem, TaskLabel, TaskStatus};
use crate::store::ProjectStore;

/// What goes into the file and how it's laid out. Every field has a default, so saved choices from
/// older versions still load.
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
    /// A line under the title: how many work items and modules, the date range, and `today`.
    pub summary: bool,
    /// The project's own notes, under the title.
    pub board_notes: bool,
    pub module_descriptions: bool,
    /// Work items in Done lanes.
    pub include_done: bool,
    /// Archived work items, marked as archived.
    pub include_archived: bool,
    /// Kept for choices saved by 0.2.5: one checklist line per work item. `layout` wins when set.
    pub checklist: bool,
    /// `sections`, `checklist`, `table`, or `work_plan`. Empty follows `checklist`.
    pub layout: String,
    /// `module`, `lane`, `module_lane` (lanes under each module), or `none`.
    pub group_by: String,
    /// `board` (lane, then position), `priority` (most urgent first), or `due` (soonest first, then
    /// TBD, then no date).
    pub sort: String,
    /// "3 of 8 done" by each module's heading.
    pub progress: bool,
    /// Only these modules, by id; `""` stands for work items in no module. Empty is every module.
    pub modules: Vec<String>,
    /// Due dates from this day (`YYYY-MM-DD`), inclusive. Empty is no lower bound.
    pub due_from: String,
    /// Due dates up to this day, inclusive. Empty is no upper bound.
    pub due_to: String,
    /// A range counted from `today`, which replaces `due_from` and `due_to`: `this_week` and
    /// `next_week` (Monday to Sunday), `this_month`, `next_30_days`, or `overdue` (before today).
    pub due_range: String,
    /// Work items whose due date is TBD.
    pub include_tbd: bool,
    /// Work items with no due date.
    pub include_undated: bool,
    /// At most this many work items per group (a module, or a lane within one); 0 is all.
    pub max_per_group: u32,
    /// YAML properties at the top (project, key, export date, counts), for Obsidian.
    pub front_matter: bool,
    /// Done work items struck through.
    pub strike_done: bool,
    /// Due dates before `today`, on work items not done, marked overdue.
    pub mark_overdue: bool,
    /// The title's heading level, 1 to 3; groups and work items nest below it.
    pub heading_level: u32,
    /// The day of the export (`YYYY-MM-DD`) for the summary and overdue marks; empty leaves them out.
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
            layout: String::new(),
            group_by: String::new(),
            sort: String::new(),
            progress: true,
            modules: Vec::new(),
            due_from: String::new(),
            due_to: String::new(),
            due_range: String::new(),
            include_tbd: true,
            include_undated: true,
            max_per_group: 0,
            front_matter: false,
            strike_done: true,
            mark_overdue: true,
            heading_level: 1,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layout {
    Sections,
    Checklist,
    Table,
    WorkPlan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupBy {
    Module,
    Lane,
    ModuleLane,
    None,
}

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

    /// Refuses layouts, groupings, sorts, and dates that don't exist, naming the real ones.
    pub fn check(&self) -> Result<(), CoreError> {
        let one_of = |value: &str, what: &str, known: &[&str]| {
            if value.is_empty() || known.contains(&value) {
                Ok(())
            } else {
                Err(CoreError::invalid(format!("No {what} '{value}'. Use {}.", known.join(", "))))
            }
        };
        one_of(&self.layout, "layout", &["sections", "checklist", "table", "work_plan"])?;
        one_of(&self.group_by, "grouping", &["module", "lane", "module_lane", "none"])?;
        one_of(&self.sort, "sort", &["board", "priority", "due"])?;
        one_of(&self.due_range, "date range", &["this_week", "next_week", "this_month", "next_30_days", "overdue"])?;
        if !self.due_range.is_empty() && crate::model::validate_date(&self.today).is_err() {
            return Err(CoreError::invalid("A date range like this_week needs today's date."));
        }
        for day in [&self.due_from, &self.due_to] {
            if !day.is_empty() && (day == TBD || crate::model::validate_date(day).is_err()) {
                return Err(CoreError::invalid(format!("'{day}' is not a date in YYYY-MM-DD form.")));
            }
        }
        if !self.due_from.is_empty() && !self.due_to.is_empty() && self.due_from > self.due_to {
            return Err(CoreError::invalid("The date range ends before it starts."));
        }
        Ok(())
    }

    /// `due_range` turned into days, counted from `today`.
    fn resolved(mut self) -> Self {
        let Some(today) = days_from_civil(&self.today) else { return self };
        let weekday = (today + 3).rem_euclid(7); // 0 is Monday; 1970-01-01 was a Thursday.
        let (from, to) = match self.due_range.as_str() {
            "this_week" => (Some(today - weekday), Some(today - weekday + 6)),
            "next_week" => (Some(today - weekday + 7), Some(today - weekday + 13)),
            "this_month" => {
                let first = days_from_civil(&format!("{}-01", &self.today[..7])).unwrap_or(today);
                let (year, month) =
                    (self.today[..4].parse::<i64>().unwrap_or(1970), self.today[5..7].parse::<i64>().unwrap_or(1));
                let next =
                    if month == 12 { format!("{}-01-01", year + 1) } else { format!("{year}-{:02}-01", month + 1) };
                (Some(first), days_from_civil(&next).map(|d| d - 1))
            }
            "next_30_days" => (Some(today), Some(today + 29)),
            "overdue" => (None, Some(today - 1)),
            _ => return self,
        };
        let text = |d: Option<i64>| d.map(|d| day(d * 86_400_000, 0)).unwrap_or_default();
        self.due_from = text(from);
        self.due_to = text(to);
        if self.due_range == "overdue" {
            self.include_done = false;
            self.include_tbd = false;
            self.include_undated = false;
        }
        self
    }

    fn layout(&self) -> Layout {
        match self.layout.as_str() {
            "checklist" => Layout::Checklist,
            "table" => Layout::Table,
            "work_plan" => Layout::WorkPlan,
            "sections" => Layout::Sections,
            _ if self.checklist => Layout::Checklist,
            _ => Layout::Sections,
        }
    }

    fn group_by(&self) -> GroupBy {
        match self.group_by.as_str() {
            "lane" => GroupBy::Lane,
            "module_lane" => GroupBy::ModuleLane,
            "none" => GroupBy::None,
            _ => GroupBy::Module,
        }
    }

    /// Whether a work item's due date passes the date filters.
    fn due_matches(&self, due: Option<&str>) -> bool {
        match due.filter(|d| !d.is_empty()) {
            None => self.include_undated,
            Some(TBD) => self.include_tbd,
            Some(day) => {
                (self.due_from.is_empty() || day >= self.due_from.as_str())
                    && (self.due_to.is_empty() || day <= self.due_to.as_str())
            }
        }
    }

    fn filters_dates(&self) -> bool {
        !self.due_from.is_empty() || !self.due_to.is_empty() || !self.include_tbd || !self.include_undated
    }
}

// ---------- Presets: export choices kept under a name ----------

/// A named set of export choices. Built-in presets come with the app and can't be deleted; saved
/// ones live in the data file, so every synced device sees them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct MarkdownPreset {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub options: MarkdownOptions,
}

fn builtin_presets() -> Vec<MarkdownPreset> {
    let preset = |id: &str, name: &str, options: MarkdownOptions| MarkdownPreset {
        id: format!("builtin-{id}"),
        name: name.into(),
        builtin: true,
        options,
    };
    let base = MarkdownOptions::default();
    vec![
        preset("full", "Full board", base.clone()),
        preset(
            "work-plan",
            "Work plan",
            MarkdownOptions { layout: "work_plan".into(), include_done: false, board_notes: false, ..base.clone() },
        ),
        preset(
            "this-week",
            "Due this week",
            MarkdownOptions {
                layout: "table".into(),
                due_range: "this_week".into(),
                include_undated: false,
                include_tbd: false,
                notes: false,
                board_notes: false,
                module_descriptions: false,
                sort: "due".into(),
                ..base.clone()
            },
        ),
        preset(
            "checklist",
            "Checklist",
            MarkdownOptions {
                layout: "checklist".into(),
                notes: false,
                kind: false,
                board_notes: false,
                module_descriptions: false,
                ..base
            },
        ),
    ]
}

pub(crate) fn create_preset_table(conn: &rusqlite::Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "CREATE TABLE markdown_preset (
            id          TEXT PRIMARY KEY,
            name        TEXT NOT NULL,
            sort_order  INTEGER NOT NULL DEFAULT 0,
            options     TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn storage(error: serde_json::Error) -> CoreError {
    CoreError::Storage { message: error.to_string() }
}

#[uniffi::export]
impl ProjectStore {
    /// The built-in presets, then the saved ones in the order they were made.
    pub fn markdown_presets(&self) -> Result<Vec<MarkdownPreset>, CoreError> {
        let connection = self.connection();
        let mut statement =
            connection.prepare_cached("SELECT id, name, options FROM markdown_preset ORDER BY sort_order")?;
        let rows = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?;
        let mut presets = builtin_presets();
        for row in rows {
            let (id, name, options) = row?;
            presets.push(MarkdownPreset {
                id,
                name,
                builtin: false,
                options: serde_json::from_str(&options).map_err(storage)?,
            });
        }
        Ok(presets)
    }

    /// Saves the choices under a name; a saved preset with the same name (any case) is replaced.
    /// Today's date and the time zone aren't kept: they're filled in at export.
    pub fn save_markdown_preset(&self, name: String, options: MarkdownOptions) -> Result<MarkdownPreset, CoreError> {
        let name = crate::model::required_text(&name, "Preset name")?;
        if builtin_presets().iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return Err(CoreError::invalid(format!("{name} is a built-in preset. Pick another name.")));
        }
        MarkdownOptions { today: today_utc(), ..options.clone() }.check()?;
        let options = MarkdownOptions { today: String::new(), utc_offset_minutes: 0, ..options };
        let connection = self.connection();
        let existing: Option<String> = connection
            .query_row("SELECT id FROM markdown_preset WHERE name = ?1 COLLATE NOCASE", [&name], |row| row.get(0))
            .ok();
        let id = existing.unwrap_or_else(crate::db::new_id);
        let order: i64 =
            connection
                .query_row("SELECT COALESCE(MAX(sort_order) + 1, 0) FROM markdown_preset", [], |row| row.get(0))?;
        connection.execute(
            "INSERT INTO markdown_preset (id, name, sort_order, options) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (id) DO UPDATE SET name = excluded.name, options = excluded.options",
            rusqlite::params![id, name, order, serde_json::to_string(&options).map_err(storage)?],
        )?;
        Ok(MarkdownPreset { id, name, builtin: false, options })
    }

    pub fn delete_markdown_preset(&self, id: String) -> Result<(), CoreError> {
        if id.starts_with("builtin-") {
            return Err(CoreError::invalid("Built-in presets can't be deleted."));
        }
        let removed = self.connection().execute("DELETE FROM markdown_preset WHERE id = ?1", [&id])?;
        if removed == 0 {
            return Err(CoreError::not_found(&id));
        }
        Ok(())
    }

    /// The project's board as Markdown. See [`MarkdownOptions`].
    pub fn export_project_markdown(&self, project_id: String, options: MarkdownOptions) -> Result<String, CoreError> {
        options.check()?;
        let options = options.resolved();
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
            options,
        };
        Ok(board.markdown(tasks))
    }
}

struct Board {
    project: Project,
    lanes: Vec<Lane>,
    labels: Vec<TaskLabel>,
    modules: Vec<Module>,
    options: MarkdownOptions,
}

/// A heading and what's under it: work items, or smaller groups (lanes within a module).
struct Group<'a> {
    title: String,
    description: String,
    /// "3 of 8 done", for modules.
    progress: Option<(usize, usize)>,
    items: Vec<&'a TaskItem>,
    children: Vec<Group<'a>>,
}

impl Board {
    fn markdown(&self, mut tasks: Vec<TaskItem>) -> String {
        let o = &self.options;
        let module_of = |task: &TaskItem| -> String {
            task.module_id.clone().filter(|id| self.modules.iter().any(|m| &m.id == id)).unwrap_or_default()
        };
        // Filters that hold for the whole file; Done lanes are left out after progress is counted.
        tasks.retain(|task| o.modules.is_empty() || o.modules.contains(&module_of(task)));
        tasks.retain(|task| o.due_matches(task.due_date.as_deref()));
        self.sort(&mut tasks);
        let shown: Vec<&TaskItem> =
            tasks.iter().filter(|task| o.include_done || task.status != TaskStatus::Done).collect();

        let h = |level: u32| "#".repeat((o.heading_level.clamp(1, 3) + level).min(6) as usize);
        let mut out = String::new();
        if o.front_matter {
            out.push_str(&self.front_matter(shown.len()));
        }
        let title = if o.layout() == Layout::WorkPlan {
            format!("{} · Work plan", one_line(&self.project.name))
        } else {
            one_line(&self.project.name)
        };
        out.push_str(&format!("{} {title}\n", h(0)));
        if o.summary {
            out.push_str(&format!("\n{}\n", self.summary(shown.len())));
        }
        if o.board_notes && !self.project.notes.trim().is_empty() {
            out.push_str(&format!("\n{}\n", shifted_headings(self.project.notes.trim(), o.heading_level as usize)));
        }

        let mut groups = self.groups(&tasks, &shown, &module_of);
        let hide_empty = !o.modules.is_empty() || o.filters_dates() || o.group_by() != GroupBy::Module;
        if hide_empty {
            groups.retain(|g| !g.items.is_empty() || g.children.iter().any(|c| !c.items.is_empty()));
        }
        for group in &groups {
            self.write_group(&mut out, group, 1, &h);
        }
        if groups.is_empty() {
            out.push_str("\n_No work items match._\n");
        }
        out
    }

    fn sort(&self, tasks: &mut [TaskItem]) {
        let lane_order = |task: &TaskItem| self.lanes.iter().position(|lane| lane.id == task.lane_id);
        let board = |task: &TaskItem| (lane_order(task).unwrap_or(usize::MAX), task.sort_order, task.number);
        match self.options.sort.as_str() {
            "priority" => tasks.sort_by_key(|task| (priority_rank(task.priority), board(task))),
            "due" => tasks.sort_by_key(|task| {
                let due = task.due_date.as_deref().filter(|d| !d.is_empty());
                // Real days sort as text; TBD after every day; no date last.
                let rank = match due {
                    Some(TBD) => 1,
                    Some(_) => 0,
                    None => 2,
                };
                (rank, due.unwrap_or("").to_string(), board(task))
            }),
            _ => tasks.sort_by_key(board),
        }
    }

    fn groups<'a>(
        &self,
        all: &'a [TaskItem],
        shown: &[&'a TaskItem],
        module_of: &dyn Fn(&TaskItem) -> String,
    ) -> Vec<Group<'a>> {
        let o = &self.options;
        let by_lane = |items: &[&'a TaskItem]| -> Vec<Group<'a>> {
            self.lanes
                .iter()
                .map(|lane| Group {
                    title: lane.name.clone(),
                    description: String::new(),
                    progress: None,
                    items: items.iter().copied().filter(|t| t.lane_id == lane.id).collect(),
                    children: vec![],
                })
                .filter(|g| !g.items.is_empty())
                .collect()
        };
        let module_group = |id: &str, title: String, description: String| -> Group<'a> {
            let mine: Vec<&'a TaskItem> = all.iter().filter(|t| module_of(t) == id).collect();
            let done = mine.iter().filter(|t| t.status == TaskStatus::Done).count();
            let items: Vec<&'a TaskItem> = shown.iter().copied().filter(|t| module_of(t) == id).collect();
            let children = if o.group_by() == GroupBy::ModuleLane { by_lane(&items) } else { vec![] };
            Group {
                title,
                description,
                progress: o.progress.then_some((done, mine.len())),
                items: if children.is_empty() { items } else { vec![] },
                children,
            }
        };
        match o.group_by() {
            GroupBy::None => {
                vec![Group {
                    title: String::new(),
                    description: String::new(),
                    progress: None,
                    items: shown.to_vec(),
                    children: vec![],
                }]
            }
            GroupBy::Lane => by_lane(shown),
            GroupBy::Module | GroupBy::ModuleLane => {
                let mut groups: Vec<Group<'a>> = self
                    .modules
                    .iter()
                    .filter(|m| o.modules.is_empty() || o.modules.contains(&m.id))
                    .map(|m| module_group(&m.id, m.name.clone(), m.description.clone()))
                    .collect();
                let loose_wanted = o.modules.is_empty() || o.modules.iter().any(|m| m.is_empty());
                let has_loose = all.iter().any(|t| module_of(t).is_empty());
                if loose_wanted && (has_loose || self.modules.is_empty()) {
                    let title = if self.modules.is_empty() { "Work items" } else { "No module" };
                    let mut loose = module_group("", title.into(), String::new());
                    if self.modules.is_empty() {
                        loose.progress = None;
                    }
                    groups.push(loose);
                }
                groups
            }
        }
    }

    fn write_group(&self, out: &mut String, group: &Group, depth: u32, h: &dyn Fn(u32) -> String) {
        let o = &self.options;
        // A group without a title (no grouping) puts its work items right under the title.
        let depth = if group.title.is_empty() {
            depth - 1
        } else {
            let mut heading = one_line(&group.title);
            if let Some((done, total)) = group.progress
                && total > 0
            {
                heading.push_str(&format!(" · {done} of {total} done"));
            }
            out.push_str(&format!("\n{} {heading}\n", h(depth)));
            if o.module_descriptions && !group.description.trim().is_empty() {
                let shift = (o.heading_level + depth) as usize;
                out.push_str(&format!("\n{}\n", shifted_headings(group.description.trim(), shift)));
            }
            depth
        };
        for child in &group.children {
            self.write_group(out, child, depth + 1, h);
        }
        if !group.children.is_empty() {
            return;
        }
        if group.items.is_empty() {
            out.push_str("\n_No work items._\n");
            return;
        }
        let limit = if o.max_per_group == 0 { usize::MAX } else { o.max_per_group as usize };
        let items: Vec<&TaskItem> = group.items.iter().copied().take(limit).collect();
        match o.layout() {
            Layout::Sections => {
                for task in &items {
                    out.push_str(&self.section(task, &h(depth + 1), depth + 1));
                }
            }
            Layout::Checklist => {
                out.push('\n');
                for task in &items {
                    out.push_str(&self.checklist_item(task, depth + 1));
                }
            }
            Layout::Table => out.push_str(&self.table(&items)),
            Layout::WorkPlan => out.push_str(&self.cards(&items)),
        }
        let more = group.items.len() - items.len();
        if more > 0 {
            out.push_str(&format!("\n_…and {more} more._\n"));
        }
    }

    fn summary(&self, count: usize) -> String {
        let o = &self.options;
        let mut parts = vec![plural(count, "work item")];
        let modules = self.modules.iter().filter(|m| o.modules.is_empty() || o.modules.contains(&m.id)).count();
        if modules > 0 && matches!(o.group_by(), GroupBy::Module | GroupBy::ModuleLane) {
            parts.push(plural(modules, "module"));
        }
        match (o.due_from.as_str(), o.due_to.as_str()) {
            ("", "") => {}
            (from, "") => parts.push(format!("due from {from}")),
            ("", to) => parts.push(format!("due by {to}")),
            (from, to) => parts.push(format!("due {from} to {to}")),
        }
        if !o.today.is_empty() {
            parts.push(format!("exported {}", o.today));
        }
        capitalized(&parts.join(" · "))
    }

    fn front_matter(&self, count: usize) -> String {
        let o = &self.options;
        let quote = |text: &str| serde_json::to_string(text).unwrap_or_default();
        let mut lines = vec![
            "---".to_string(),
            format!("project: {}", quote(&self.project.name)),
            format!("key: {}", quote(&self.project.key)),
        ];
        if !o.today.is_empty() {
            lines.push(format!("exported: {}", o.today));
        }
        lines.push(format!("work_items: {count}"));
        let modules: Vec<String> = self
            .modules
            .iter()
            .filter(|m| o.modules.is_empty() || o.modules.contains(&m.id))
            .map(|m| quote(&m.name))
            .collect();
        if !modules.is_empty() {
            lines.push(format!("modules: [{}]", modules.join(", ")));
        }
        if !o.due_from.is_empty() {
            lines.push(format!("due_from: {}", o.due_from));
        }
        if !o.due_to.is_empty() {
            lines.push(format!("due_to: {}", o.due_to));
        }
        lines.push("tags: [openboard]".into());
        lines.push("---".into());
        lines.push(String::new());
        lines.join("\n")
    }

    fn is_done(task: &TaskItem) -> bool {
        task.status == TaskStatus::Done
    }

    fn is_overdue(&self, task: &TaskItem) -> bool {
        let o = &self.options;
        o.mark_overdue
            && !o.today.is_empty()
            && !Self::is_done(task)
            && task.due_date.as_deref().is_some_and(|d| d != TBD && !d.is_empty() && d < o.today.as_str())
    }

    fn reference(&self, task: &TaskItem) -> String {
        format!("{}-{}", self.project.key, task.number)
    }

    fn title(&self, task: &TaskItem) -> String {
        let o = &self.options;
        let mut title = one_line(&task.title);
        if o.strike_done && Self::is_done(task) {
            title = format!("~~{title}~~");
        }
        if o.ids {
            title = match o.layout() {
                Layout::Checklist => format!("**{}** {title}", self.reference(task)),
                _ => format!("{} · {title}", self.reference(task)),
            };
        }
        if task.archived_at.is_some() {
            title.push_str(" _(archived)_");
        }
        title
    }

    fn label_names(&self, task: &TaskItem) -> Vec<&TaskLabel> {
        task.label_ids.iter().filter_map(|id| self.labels.iter().find(|label| &label.id == id)).collect()
    }

    fn lane_name(&self, task: &TaskItem) -> String {
        let lane = self.lanes.iter().find(|lane| lane.id == task.lane_id);
        lane.map(|lane| lane.name.clone()).unwrap_or_else(|| task.status.label().into())
    }

    fn due_text(&self, task: &TaskItem) -> Option<String> {
        let due = task.due_date.as_ref().filter(|due| !due.is_empty())?;
        Some(if self.is_overdue(task) { format!("{due} (overdue)") } else { due.clone() })
    }

    /// The chosen details that have a value, as (name, value).
    fn details(&self, task: &TaskItem) -> Vec<(&'static str, String)> {
        let o = &self.options;
        let mut details = vec![];
        if o.lane {
            details.push(("Lane", self.lane_name(task)));
        }
        if o.priority && task.priority != Priority::NoPriority {
            details.push(("Priority", task.priority.display().into()));
        }
        if o.kind {
            details.push(("Type", task.kind.display().into()));
        }
        if o.labels {
            let names: Vec<&str> = self.label_names(task).iter().map(|label| label.name.as_str()).collect();
            if !names.is_empty() {
                details.push(("Labels", names.join(", ")));
            }
        }
        if o.due
            && let Some(due) = self.due_text(task)
        {
            details.push(("Due", due));
        }
        if o.created {
            details.push(("Created", day(task.created_at, o.utc_offset_minutes)));
        }
        if o.completed
            && let Some(at) = task.completed_at
        {
            details.push(("Completed", day(at, o.utc_offset_minutes)));
        }
        details
    }

    fn section(&self, task: &TaskItem, heading: &str, depth: u32) -> String {
        let o = &self.options;
        let mut out = format!("\n{heading} {}\n", self.title(task));
        let details = self.details(task);
        if !details.is_empty() {
            let line: Vec<String> = details.iter().map(|(name, value)| format!("**{name}:** {value}")).collect();
            out.push_str(&format!("\n{}\n", line.join(" · ")));
        }
        if o.notes && !task.notes.trim().is_empty() {
            let shift = (o.heading_level + depth) as usize;
            out.push_str(&format!("\n{}\n", shifted_headings(task.notes.trim(), shift)));
        }
        out
    }

    fn checklist_item(&self, task: &TaskItem, depth: u32) -> String {
        let o = &self.options;
        let check = if Self::is_done(task) { "x" } else { " " };
        let mut line = format!("- [{check}] {}", self.title(task));
        let details = self.details(task);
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
        if o.notes && !task.notes.trim().is_empty() {
            // Indented under the item, with a blank line before, so it stays part of the item.
            line.push('\n');
            let shift = (o.heading_level + depth) as usize;
            for note in shifted_headings(task.notes.trim(), shift).lines() {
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

    /// One table for the group: a column per chosen detail, notes as their first lines.
    fn table(&self, items: &[&TaskItem]) -> String {
        let o = &self.options;
        let mut columns: Vec<&str> = vec![];
        if o.ids {
            columns.push("Id");
        }
        columns.push("Title");
        let detail_names = ["Lane", "Priority", "Type", "Labels", "Due", "Created", "Completed"];
        let rows: Vec<Vec<(&str, String)>> = items.iter().map(|task| self.details(task)).collect();
        for name in detail_names {
            if rows.iter().any(|row| row.iter().any(|(n, _)| *n == name)) {
                columns.push(name);
            }
        }
        let with_notes = o.notes && items.iter().any(|task| !task.notes.trim().is_empty());
        if with_notes {
            columns.push("Notes");
        }
        let mut out = format!("\n| {} |\n|{}|\n", columns.join(" | "), vec!["---"; columns.len()].join("|"));
        for (task, details) in items.iter().zip(&rows) {
            let mut cells = vec![];
            if o.ids {
                cells.push(self.reference(task));
            }
            let mut title = one_line(&task.title);
            if o.strike_done && Self::is_done(task) {
                title = format!("~~{title}~~");
            }
            if task.archived_at.is_some() {
                title.push_str(" _(archived)_");
            }
            cells.push(title);
            for name in &columns[cells.len()..] {
                if *name == "Notes" {
                    cells.push(short_notes(&task.notes, 140));
                } else {
                    cells.push(details.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()).unwrap_or_default());
                }
            }
            let cells: Vec<String> = cells.iter().map(|cell| cell.replace('|', "\\|")).collect();
            out.push_str(&format!("| {} |\n", cells.join(" | ")));
        }
        out
    }

    /// Task cards, three to a row. One HTML block with no blank lines, so Markdown readers keep it
    /// whole; every value is escaped.
    fn cards(&self, items: &[&TaskItem]) -> String {
        const MUTED: &str = "opacity:.72";
        let o = &self.options;
        let chip = |content: String, extra: &str| {
            format!(
                "<span style=\"font-size:11.5px;border:1px solid rgba(128,128,128,.35);border-radius:999px;\
                 padding:1px 8px;display:inline-block;max-width:100%;box-sizing:border-box;overflow-wrap:anywhere;{extra}\">{content}</span>"
            )
        };
        let mut out = String::from(
            "\n<div class=\"openboard-work-plan\" style=\"display:grid;grid-template-columns:repeat(3,minmax(0,1fr));\
             gap:12px;margin:8px 0 18px\">\n",
        );
        for task in items {
            let done = Self::is_done(task);
            let stripe = if done { "#34C759" } else { priority_color(task.priority) };
            let mut top_left = vec![];
            if o.ids {
                top_left.push(self.reference(task));
            }
            if o.kind {
                top_left.push(task.kind.display().to_string());
            }
            let lane = if o.lane {
                format!(
                    "<span style=\"font-weight:600;padding:0 7px;border-radius:6px;\
                     background:rgba(128,128,128,.15)\">{}</span>",
                    escape(&self.lane_name(task))
                )
            } else {
                String::new()
            };
            let mut title = escape(&one_line(&task.title));
            if o.strike_done && done {
                title = format!("<s>{title}</s>");
            }
            if task.archived_at.is_some() {
                title.push_str(" <i style=\"font-weight:400\">(archived)</i>");
            }
            let mut chips = vec![];
            if o.priority && task.priority != Priority::NoPriority {
                chips.push(chip(format!("{} {}", priority_mark(task.priority), task.priority.display()), ""));
            }
            if o.due
                && let Some(due) = task.due_date.as_deref().filter(|d| !d.is_empty())
            {
                if self.is_overdue(task) {
                    chips.push(chip(format!("Due {} · overdue", escape(due)), "color:#E5484D;border-color:#E5484D80"));
                } else {
                    chips.push(chip(format!("Due {}", escape(due)), ""));
                }
            }
            if o.labels {
                for label in self.label_names(task) {
                    let dot = format!(
                        "<span style=\"display:inline-block;width:7px;height:7px;border-radius:50%;\
                         background:{};margin-right:5px\"></span>",
                        token_hex(&label.color)
                    );
                    chips.push(chip(format!("{dot}{}", escape(&label.name)), ""));
                }
            }
            if o.created {
                chips.push(chip(format!("Created {}", day(task.created_at, o.utc_offset_minutes)), MUTED));
            }
            if o.completed
                && let Some(at) = task.completed_at
            {
                chips.push(chip(format!("Done {}", day(at, o.utc_offset_minutes)), MUTED));
            }
            let notes = if o.notes && !task.notes.trim().is_empty() {
                format!(
                    "<div style=\"font-size:12.5px;{MUTED};margin-top:8px;padding-top:6px;\
                     border-top:1px dashed rgba(128,128,128,.35)\">{}</div>",
                    escape(&short_notes(&task.notes, 180))
                )
            } else {
                String::new()
            };
            out.push_str(&format!(
                "<div style=\"border:1px solid rgba(128,128,128,.3);border-left:4px solid {stripe};border-radius:10px;\
                 padding:10px 12px;{}\"><div style=\"display:flex;justify-content:space-between;gap:8px;\
                 font-size:12px\"><span style=\"{MUTED}\">{}</span>{lane}</div><div style=\"font-weight:600;\
                 margin:4px 0 8px;line-height:1.35\">{title}</div><div style=\"display:flex;flex-wrap:wrap;\
                 gap:5px\">{}</div>{notes}</div>\n",
                if done { "opacity:.6" } else { "" },
                escape(&top_left.join(" · ")),
                chips.join("")
            ));
        }
        out.push_str("</div>\n");
        out
    }
}

fn priority_rank(priority: Priority) -> u8 {
    match priority {
        Priority::Urgent => 0,
        Priority::High => 1,
        Priority::Medium => 2,
        Priority::Low => 3,
        Priority::NoPriority => 4,
    }
}

fn priority_color(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "#E5484D",
        Priority::High => "#FF9500",
        Priority::Medium => "#F5C518",
        Priority::Low => "#007AFF",
        Priority::NoPriority => "#8E8E93",
    }
}

pub(crate) fn priority_mark(priority: Priority) -> &'static str {
    match priority {
        Priority::Urgent => "‼",
        Priority::High => "▲",
        Priority::Medium => "■",
        Priority::Low => "▼",
        Priority::NoPriority => "",
    }
}

/// A label color token as the apps draw it; a `#RRGGBB` color passes through.
pub(crate) fn token_hex(token: &str) -> String {
    let hex = match token {
        "indigo" => "#5856D6",
        "blue" => "#007AFF",
        "teal" => "#30B0C7",
        "green" => "#34C759",
        "yellow" => "#FFCC00",
        "orange" => "#FF9500",
        "red" => "#FF3B30",
        "pink" => "#FF2D55",
        "purple" => "#AF52DE",
        other if other.starts_with('#') && other.len() == 7 && other[1..].chars().all(|c| c.is_ascii_hexdigit()) => {
            other
        }
        _ => "#8E8E93",
    };
    hex.to_string()
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The first paragraph of notes on one line, without Markdown markers, at most `limit` characters.
fn short_notes(notes: &str, limit: usize) -> String {
    let paragraph: Vec<String> = notes
        .trim()
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .filter(|line| !line.trim_start().starts_with("```") && !line.trim_start().starts_with("~~~"))
        .map(|line| {
            let line = line.trim().trim_start_matches(['#', '>']).trim_start();
            let line = line.strip_prefix("- [ ] ").or_else(|| line.strip_prefix("- [x] ")).unwrap_or(line);
            let line = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).unwrap_or(line);
            line.replace("**", "").replace('`', "")
        })
        .collect();
    let text = one_line(&paragraph.join(" "));
    if text.chars().count() > limit {
        let cut: String = text.chars().take(limit).collect();
        format!("{}…", cut.trim_end())
    } else {
        text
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

pub(crate) fn plural(count: usize, word: &str) -> String {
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

/// Days since 1970-01-01 for a `YYYY-MM-DD` day (Howard Hinnant's days_from_civil).
pub(crate) fn days_from_civil(text: &str) -> Option<i64> {
    crate::model::validate_date(text).ok().filter(|_| text != TBD)?;
    let (y, m, d): (i64, i64, i64) = (text[..4].parse().ok()?, text[5..7].parse().ok()?, text[8..].parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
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
        store
            .update_task(TaskItem { module_id: Some(design.id.clone()), due_date: Some("TBD".into()), ..logo })
            .unwrap();
        let done = store.create_task(lane(TaskStatus::Todo), "Pick fonts".into(), false).unwrap();
        store.update_task(TaskItem { module_id: Some(design.id), ..done.clone() }).unwrap();
        store.set_task_status(done.id, TaskStatus::Done).unwrap();
        let about = store.create_task(lane(TaskStatus::Backlog), "Write the about page".into(), false).unwrap();
        store
            .update_task(TaskItem { due_date: Some("2026-12-20".into()), priority: Priority::Urgent, ..about })
            .unwrap();
        let old = store.create_task(lane(TaskStatus::Todo), "Old idea".into(), false).unwrap();
        store.archive_task(old.id).unwrap();
        project
    }

    fn export(store: &ProjectStore, project: &Project, options: MarkdownOptions) -> String {
        store.export_project_markdown(project.id.clone(), options).unwrap()
    }

    #[test]
    fn a_board_becomes_markdown_grouped_by_module_in_board_order() {
        let store = store();
        let project = board(&store);
        let options = MarkdownOptions { today: "2026-12-06".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, options);
        let key = &project.key;
        let expected = format!(
            "# Launch site\n\n4 work items · 2 modules · exported 2026-12-06\n\nShip it by **Friday**.\n\n\
             ## Design · 1 of 3 done\n\nLook and feel\n\n\
             ### {key}-2 · Draw the logo\n\n**Lane:** To Do · **Type:** Task · **Due:** TBD\n\n\
             ### {key}-1 · Fix the header\n\n**Lane:** In Progress · **Priority:** High · **Type:** Bug · **Labels:** Bug · **Due:** 2026-12-01 (overdue)\n\n\
             #### Steps\n- [ ] measure\n\n```md\n# not a heading\n```\n\n\
             ### {key}-3 · ~~Pick fonts~~\n\n**Lane:** Done · **Type:** Task\n\n\
             ## Later\n\n_No work items._\n\n\
             ## No module · 0 of 1 done\n\n### {key}-4 · Write the about page\n\n**Lane:** Backlog · **Priority:** Urgent · **Type:** Task · **Due:** 2026-12-20\n"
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
            layout: "checklist".into(),
            ..MarkdownOptions::default().with_details(&["id".into(), "due".into(), "notes".into()]).unwrap()
        };
        let text = export(&store, &project, options);
        let key = &project.key;
        assert!(!text.contains("Pick fonts"), "done items are left out");
        assert!(text.contains("## Design · 1 of 3 done"), "progress still counts done items");
        assert!(!text.contains("Ship it"), "board notes are left out");
        assert!(!text.contains("work items ·"), "no summary line");
        assert!(!text.contains("Look and feel"), "no module descriptions");
        assert!(!text.contains("Lane") && !text.contains("In Progress"));
        assert!(
            text.contains(&format!(
                "- [ ] **{key}-1** Fix the header — Due 2026-12-01\n\n  #### Steps\n  - [ ] measure\n"
            )),
            "{text}"
        );
        assert!(text.contains(&format!("- [ ] **{key}-5** Old idea _(archived)_\n")));

        // Choices saved by 0.2.5 had only the checklist flag.
        let old = MarkdownOptions { checklist: true, ..MarkdownOptions::default() };
        let text = export(&store, &project, old);
        assert!(text.contains(&format!("- [x] **{key}-3** ~~Pick fonts~~ — Done · Task\n")), "{text}");
        assert!(!text.contains("Old idea"), "archived items stay out unless asked for");

        let bare = MarkdownOptions { strike_done: false, ..MarkdownOptions::default().with_details(&[]).unwrap() };
        let text = export(&store, &project, bare);
        assert!(text.contains("\n### Fix the header\n\n### Pick fonts\n"), "titles only: {text}");
    }

    #[test]
    fn due_ranges_tbd_and_undated_filter_work_items() {
        let store = store();
        let project = board(&store);
        let december = MarkdownOptions {
            due_from: "2026-12-01".into(),
            due_to: "2026-12-07".into(),
            ..MarkdownOptions::default()
        };
        let text = export(&store, &project, december.clone());
        assert!(text.contains("Fix the header") && !text.contains("about page"), "dated items outside the range go");
        assert!(text.contains("Draw the logo") && text.contains("Pick fonts"), "TBD and undated stay by default");
        assert!(text.contains("3 work items · 2 modules · due 2026-12-01 to 2026-12-07"), "{text}");
        assert!(!text.contains("## Later"), "empty modules are left out once filtered");

        let strict = MarkdownOptions { include_tbd: false, include_undated: false, ..december };
        let text = export(&store, &project, strict);
        assert!(text.contains("Fix the header") && !text.contains("Draw the logo") && !text.contains("Pick fonts"));

        let no_tbd = MarkdownOptions { include_tbd: false, ..MarkdownOptions::default() };
        let text = export(&store, &project, no_tbd);
        assert!(!text.contains("Draw the logo") && text.contains("Pick fonts") && text.contains("about page"));

        let nothing = MarkdownOptions {
            due_from: "2030-01-01".into(),
            include_tbd: false,
            include_undated: false,
            ..MarkdownOptions::default()
        };
        assert!(export(&store, &project, nothing).contains("_No work items match._"));

        for (options, error) in [
            (MarkdownOptions { due_from: "12/01".into(), ..MarkdownOptions::default() }, "not a date"),
            (
                MarkdownOptions {
                    due_from: "2026-12-09".into(),
                    due_to: "2026-12-01".into(),
                    ..MarkdownOptions::default()
                },
                "ends before",
            ),
            (MarkdownOptions { layout: "grid".into(), ..MarkdownOptions::default() }, "No layout 'grid'"),
            (MarkdownOptions { group_by: "label".into(), ..MarkdownOptions::default() }, "No grouping 'label'"),
        ] {
            let message = store.export_project_markdown(project.id.clone(), options).unwrap_err().to_string();
            assert!(message.contains(error), "{message}");
        }
    }

    #[test]
    fn modules_picked_most_per_group_grouping_and_sorting() {
        let store = store();
        let project = board(&store);
        let design = store.modules(project.id.clone()).unwrap().into_iter().find(|m| m.name == "Design").unwrap();
        let only_design = MarkdownOptions { modules: vec![design.id.clone()], ..MarkdownOptions::default() };
        let text = export(&store, &project, only_design);
        assert!(text.contains("## Design") && !text.contains("No module") && !text.contains("Later"));
        assert!(text.contains("3 work items · 1 module"), "{text}");

        let loose_only = MarkdownOptions { modules: vec![String::new()], ..MarkdownOptions::default() };
        let text = export(&store, &project, loose_only);
        assert!(text.contains("## No module") && !text.contains("## Design"));

        let two = MarkdownOptions { max_per_group: 2, ..MarkdownOptions::default() };
        let text = export(&store, &project, two);
        assert!(text.contains("_…and 1 more._") && !text.contains("Pick fonts"), "{text}");

        let by_priority =
            MarkdownOptions { group_by: "none".into(), sort: "priority".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, by_priority);
        let at = |title: &str| text.find(title).unwrap();
        assert!(at("about page") < at("Fix the header") && at("Fix the header") < at("Draw the logo"), "{text}");
        assert!(!text.contains("## Design") && text.contains("\n## LS-4"), "no group headings: {text}");

        let by_due = MarkdownOptions { group_by: "none".into(), sort: "due".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, by_due);
        let at = |title: &str| text.find(title).unwrap();
        assert!(at("Fix the header") < at("about page") && at("about page") < at("Draw the logo"));
        assert!(at("Draw the logo") < at("Pick fonts"), "TBD before no date");

        let lanes = MarkdownOptions { group_by: "module_lane".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, lanes);
        assert!(text.contains("## Design · 1 of 3 done\n\nLook and feel\n\n### To Do\n\n#### "), "{text}");
        assert!(text.contains("### In Progress") && !text.contains("## Later"));

        let by_lane = MarkdownOptions { group_by: "lane".into(), progress: false, ..MarkdownOptions::default() };
        let text = export(&store, &project, by_lane);
        assert!(text.contains("## Backlog\n") && text.contains("## Done\n") && !text.contains("## Design"));
    }

    #[test]
    fn tables_cards_front_matter_and_heading_levels() {
        let store = store();
        let project = board(&store);
        let key = &project.key;
        let table =
            MarkdownOptions { layout: "table".into(), today: "2026-12-06".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, table);
        assert!(
            text.contains(
                "| Id | Title | Lane | Priority | Type | Labels | Due | Notes |\n|---|---|---|---|---|---|---|---|\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "| {key}-1 | Fix the header | In Progress | High | Bug | Bug | 2026-12-01 (overdue) | Steps measure |"
            )),
            "{text}"
        );

        let plan = MarkdownOptions {
            layout: "work_plan".into(),
            today: "2026-12-06".into(),
            front_matter: true,
            ..MarkdownOptions::default()
        };
        let text = export(&store, &project, plan);
        assert!(text.starts_with(&format!("---\nproject: \"Launch site\"\nkey: \"{key}\"\nexported: 2026-12-06\nwork_items: 4\nmodules: [\"Design\", \"Later\"]\ntags: [openboard]\n---\n# Launch site · Work plan\n")), "{text}");
        let grid = text.split("<div class=\"openboard-work-plan\"").nth(1).unwrap();
        let block = &grid[..grid.find("</div>\n</div>\n").unwrap()];
        assert!(!block.contains("\n\n"), "one HTML block, no blank lines");
        assert!(block.contains("repeat(3,minmax(0,1fr))"));
        assert!(
            block.contains("Due 2026-12-01 · overdue") && block.contains("background:#FF3B30"),
            "overdue and the label's color"
        );
        assert!(block.contains("<s>Pick fonts</s>") && block.contains("Due TBD"));
        assert_eq!(block.matches("border-left:4px").count(), 3, "three cards in Design");

        let escaped =
            store.tasks(project.id.clone()).unwrap().into_iter().find(|t| t.title == "Write the about page").unwrap();
        store.update_task(TaskItem { title: "About <page> & \"us\"".into(), ..escaped }).unwrap();
        let text =
            export(&store, &project, MarkdownOptions { layout: "work_plan".into(), ..MarkdownOptions::default() });
        assert!(text.contains("About &lt;page&gt; &amp; &quot;us&quot;") && !text.contains("<page>"));

        let nested = MarkdownOptions { heading_level: 2, ..MarkdownOptions::default() };
        let text = export(&store, &project, nested);
        assert!(
            text.starts_with("## Launch site\n")
                && text.contains("\n### Design")
                && text.contains(&format!("\n#### {key}-1"))
        );
        assert!(text.contains("\n##### Steps"), "note headings nest below: {text}");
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
        // Saved choices from before these options load with their defaults.
        let old: MarkdownOptions = serde_json::from_str(r#"{"ids":false,"checklist":true}"#).unwrap();
        assert!(
            !old.ids
                && old.include_tbd
                && old.progress
                && old.heading_level == 1
                && old.layout().eq(&Layout::Checklist)
        );
    }

    #[test]
    fn quick_ranges_count_from_today() {
        let range = |name: &str, today: &str| {
            let o = MarkdownOptions { due_range: name.into(), today: today.into(), ..MarkdownOptions::default() }
                .resolved();
            (o.due_from, o.due_to)
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        // 2026-12-06 is a Sunday.
        assert_eq!(range("this_week", "2026-12-06"), pair("2026-11-30", "2026-12-06"));
        assert_eq!(range("this_week", "2026-12-07"), pair("2026-12-07", "2026-12-13"));
        assert_eq!(range("next_week", "2026-12-06"), pair("2026-12-07", "2026-12-13"));
        assert_eq!(range("this_month", "2026-12-06"), pair("2026-12-01", "2026-12-31"));
        assert_eq!(range("this_month", "2028-02-10"), pair("2028-02-01", "2028-02-29"));
        assert_eq!(range("next_30_days", "2026-12-06"), pair("2026-12-06", "2027-01-04"));
        assert_eq!(range("overdue", "2026-12-06"), pair("", "2026-12-05"));

        let store = store();
        let project = board(&store);
        let overdue =
            MarkdownOptions { due_range: "overdue".into(), today: "2026-12-06".into(), ..MarkdownOptions::default() };
        let text = export(&store, &project, overdue);
        assert!(
            text.contains("Fix the header") && !text.contains("Draw the logo") && !text.contains("Pick fonts"),
            "{text}"
        );
        let no_today = MarkdownOptions { due_range: "this_week".into(), ..MarkdownOptions::default() };
        assert!(store.export_project_markdown(project.id, no_today).unwrap_err().to_string().contains("today"));
    }

    #[test]
    fn presets_are_built_in_or_saved_by_name() {
        let store = store();
        let builtin = store.markdown_presets().unwrap();
        assert!(builtin.iter().all(|p| p.builtin) && builtin.iter().any(|p| p.name == "Work plan"));
        for preset in &builtin {
            let options = MarkdownOptions { today: "2026-12-06".into(), ..preset.options.clone() };
            options.check().unwrap();
        }
        let mine = MarkdownOptions { layout: "table".into(), today: "2026-12-06".into(), ..MarkdownOptions::default() };
        let saved = store.save_markdown_preset("Status".into(), mine.clone()).unwrap();
        assert_eq!(saved.options.today, "", "today isn't kept");
        let again = store.save_markdown_preset("status".into(), MarkdownOptions { notes: false, ..mine }).unwrap();
        assert_eq!(again.id, saved.id, "the same name replaces");
        let all = store.markdown_presets().unwrap();
        let status: Vec<&MarkdownPreset> = all.iter().filter(|p| !p.builtin).collect();
        assert_eq!(status.len(), 1);
        assert!(!status[0].options.notes && status[0].name == "status");
        assert!(store.save_markdown_preset("Work Plan".into(), MarkdownOptions::default()).is_err());
        assert!(store.save_markdown_preset(" ".into(), MarkdownOptions::default()).is_err());
        assert!(store.delete_markdown_preset("builtin-full".into()).is_err());
        store.delete_markdown_preset(saved.id.clone()).unwrap();
        assert!(store.delete_markdown_preset(saved.id).is_err());
        assert_eq!(store.markdown_presets().unwrap().len(), builtin.len());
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
        for text in ["1970-01-01", "2000-02-29", "2026-12-06", "2100-03-01"] {
            assert_eq!(day(days_from_civil(text).unwrap() * 86_400_000, 0), text);
        }
    }

    #[test]
    fn note_headings_move_down_but_code_stays() {
        let text = "# One\n####### seven\n#tag\n~~~\n# code\n~~~\n###### Six";
        assert_eq!(shifted_headings(text, 3), "#### One\n####### seven\n#tag\n~~~\n# code\n~~~\n###### Six");
        assert_eq!(short_notes("# Steps\n- [ ] measure `it`\n\nlater", 80), "Steps measure it");
        assert_eq!(short_notes(&"word ".repeat(50), 12), "word word wo…");
    }
}
