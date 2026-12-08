//! What the window shows and how actions change it. The core store is the single source of truth:
//! every action writes to it, then the affected models are rebuilt from it. With data this size a
//! rebuild takes well under a millisecond, and it keeps the window and the `openboard` command (which
//! agents use) in step with no caching to go stale.

use std::collections::HashMap;
use std::sync::Arc;

use openboard_core::{
    ImportMode, Lane, MarkdownOptions, Module, NewProject, PinKind, Priority, Project, ProjectStore, TaskItem,
    TaskKind, TaskLabel, TaskStatus, TemplateKind, ThemeMode,
};
use slint::{Color, ComponentHandle, Image, ModelRc, SharedString, VecModel};

use crate::backend::Store;
use crate::settings::{ACCENTS, Settings};
use crate::{
    App, CardItem, ChangeItem, IconChoice, LabelItem, LaneChoice, LaneItem, MainWindow, MarkdownChoice, MarkdownPick,
    MarkdownPresetItem, ModuleItem, NoteBlock, PinItem, ProjectItem, SearchHit, ShortcutRow, TaskDetail, TemplateItem,
    Theme,
};
use crate::{dates, icons};

/// What a search result does when picked.
#[derive(Clone)]
pub enum Hit {
    Task(String),
    Project(String),
    Module(String, String),
    Label(String, String),
    Command(&'static str),
}

/// A delete waiting for the confirm dialog.
#[derive(Clone)]
pub enum Pending {
    Task(String),
    Label(String),
    Module(String),
    Lane(String),
    Project(String),
    Template(String),
}

pub struct State {
    /// Where the data lives now: the local file, or the server set in Settings › Sync.
    pub store: Arc<Store>,
    /// The local data file, used when no server is set, and the source of "Copy to the server".
    pub local: Arc<ProjectStore>,
    pub store_path: String,
    pub settings: Settings,
    pub projects: Vec<Project>,
    /// The open project; `None` is Home.
    pub destination: Option<String>,
    /// The project the sidebar shows, kept while Home is open.
    pub space: Option<String>,
    pub page: i32,
    pub selected_task: Option<String>,
    pub filter_module: Option<String>,
    pub filter_label: Option<String>,
    pub priority_filter: [bool; 5],
    pub kind_filter: [bool; 4],
    pub hits: Vec<Hit>,
    pub pending: Option<Pending>,
    pub data_version: i64,
    /// The Markdown preset picked last, until a choice changes; and whether the custom due range shows.
    pub markdown_preset: Option<String>,
    pub markdown_custom: bool,
    /// Undo and redo for work items.
    pub history: crate::undo::History,
    /// The Today page and the reminders.
    pub today: crate::today::Today,
    /// Offline changes that clash with the server's, waiting for the person to pick.
    pub clashes: Vec<crate::offline::Clash>,
    /// The calendar, the timer, and the Time page.
    pub planner: crate::planner::Planner,
    // The open project's data, as last loaded.
    lanes: Vec<Lane>,
    labels: Vec<TaskLabel>,
    modules: Vec<Module>,
    tasks: Vec<TaskItem>,
}

fn plural(count: u32, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn hex(color: &str) -> Option<Color> {
    let digits = color.strip_prefix('#').unwrap_or(color);
    if digits.len() != 6 {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    Some(Color::from_rgb_u8((value >> 16) as u8, (value >> 8) as u8, value as u8))
}

pub fn to_hex(color: Color) -> String {
    format!("#{:02X}{:02X}{:02X}", color.red(), color.green(), color.blue())
}

/// Apple's system colors, which project and label color tokens are named after.
pub fn token_color(token: &str) -> Color {
    let rgb = match token {
        "indigo" => 0x5856D6,
        "blue" => 0x007AFF,
        "teal" => 0x30B0C7,
        "green" => 0x34C759,
        "yellow" => 0xFFCC00,
        "orange" => 0xFF9500,
        "red" => 0xFF3B30,
        "pink" => 0xFF2D55,
        "purple" => 0xAF52DE,
        _ => 0x8E8E93,
    };
    Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let lerp = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color::from_rgb_u8(lerp(a.red(), b.red()), lerp(a.green(), b.green()), lerp(a.blue(), b.blue()))
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn status_index(status: TaskStatus) -> i32 {
    match status {
        TaskStatus::Backlog => 0,
        TaskStatus::Todo => 1,
        TaskStatus::Doing => 2,
        TaskStatus::Done => 3,
    }
}

fn kind_index(kind: TaskKind) -> i32 {
    match kind {
        TaskKind::Task => 0,
        TaskKind::Feature => 1,
        TaskKind::Improvement => 2,
        TaskKind::Bug => 3,
    }
}

fn kind_from(index: i32) -> TaskKind {
    match index {
        1 => TaskKind::Feature,
        2 => TaskKind::Improvement,
        3 => TaskKind::Bug,
        _ => TaskKind::Task,
    }
}

fn priority_index(priority: Priority) -> i32 {
    match priority {
        Priority::NoPriority => 0,
        Priority::Low => 1,
        Priority::Medium => 2,
        Priority::High => 3,
        Priority::Urgent => 4,
    }
}

fn priority_from(index: i32) -> Priority {
    match index {
        1 => Priority::Low,
        2 => Priority::Medium,
        3 => Priority::High,
        4 => Priority::Urgent,
        _ => Priority::NoPriority,
    }
}

fn mode_index(mode: ThemeMode) -> i32 {
    match mode {
        ThemeMode::Auto => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    }
}

/// The three gradient stops of a project's theme: its colors, or its project color.
fn theme_stops(project: &Project) -> ([Color; 3], i32) {
    let colors: Vec<Color> = project.theme_colors.iter().filter_map(|c| hex(c)).collect();
    match colors.as_slice() {
        [] => {
            let c = token_color(&project.color);
            ([c, c, c], 1)
        }
        [a] => ([*a, *a, *a], 1),
        [a, b] => ([*a, mix(*a, *b, 0.5), *b], 2),
        [a, b, c, ..] => ([*a, *b, *c], 3),
    }
}

fn project_glyph(project: &Project) -> (Image, SharedString) {
    if icons::is_emoji(&project.icon) {
        (Image::default(), project.icon.as_str().into())
    } else {
        (icons::image(if project.icon.is_empty() { icons::DEFAULT_ICON } else { &project.icon }), "".into())
    }
}

/// A one-line message for the user from a core error.
pub(crate) fn describe(error: impl std::fmt::Display) -> String {
    error.to_string()
}

impl State {
    pub fn new(store: Arc<Store>, local: Arc<ProjectStore>, store_path: String, settings: Settings) -> State {
        State {
            store,
            local,
            store_path,
            settings,
            projects: Vec::new(),
            destination: None,
            space: None,
            page: 1,
            selected_task: None,
            filter_module: None,
            filter_label: None,
            priority_filter: [false; 5],
            kind_filter: [false; 4],
            hits: Vec::new(),
            pending: None,
            data_version: 0,
            markdown_preset: None,
            markdown_custom: false,
            history: Default::default(),
            today: Default::default(),
            clashes: Vec::new(),
            planner: Default::default(),
            lanes: Vec::new(),
            labels: Vec::new(),
            modules: Vec::new(),
            tasks: Vec::new(),
        }
    }

    pub(crate) fn project(&self, id: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.id == id)
    }

    fn project_index(&self, id: Option<&String>) -> i32 {
        id.and_then(|id| self.projects.iter().position(|p| &p.id == id)).map_or(-1, |i| i as i32)
    }

    fn filtering(&self) -> bool {
        self.priority_filter.iter().any(|on| *on) || self.kind_filter.iter().any(|on| *on)
    }

    fn passes(&self, task: &TaskItem) -> bool {
        if let Some(module) = &self.filter_module
            && task.module_id.as_ref() != Some(module)
        {
            return false;
        }
        if let Some(label) = &self.filter_label
            && !task.label_ids.contains(label)
        {
            return false;
        }
        if self.priority_filter.iter().any(|on| *on) && !self.priority_filter[priority_index(task.priority) as usize] {
            return false;
        }
        if self.kind_filter.iter().any(|on| *on) && !self.kind_filter[kind_index(task.kind) as usize] {
            return false;
        }
        true
    }

    // MARK: Building the UI's models

    fn project_item(&self, project: &Project, tasks: &[TaskItem]) -> ProjectItem {
        let (stops, count) = theme_stops(project);
        let (icon, emoji) = project_glyph(project);
        let done = tasks.iter().filter(|t| t.status == TaskStatus::Done).count() as i32;
        ProjectItem {
            id: project.id.as_str().into(),
            name: project.name.as_str().into(),
            key: project.key.as_str().into(),
            notes: project.notes.as_str().into(),
            icon,
            icon_name: icons::canonical(&project.icon).into(),
            emoji,
            color: token_color(&project.color),
            color_token: project.color.as_str().into(),
            c1: stops[0],
            c2: stops[1],
            c3: stops[2],
            color_count: count,
            mode: mode_index(project.theme_mode),
            intensity: project.theme_intensity.clamp(0, 100) as f32 / 100.0,
            grain: project.theme_grain.clamp(0, 100) as f32 / 100.0,
            open: tasks.len() as i32 - done,
            total: tasks.len() as i32,
            done,
            archived: project.archived,
        }
    }

    pub(crate) fn card(
        &self,
        task: &TaskItem,
        labels: &HashMap<&str, &TaskLabel>,
        modules: &HashMap<&str, &Module>,
        project: Option<&Project>,
    ) -> CardItem {
        let project = project.or_else(|| self.project(&task.project_id));
        let key = project.map(|p| p.key.as_str()).unwrap_or("");
        let task_labels: Vec<LabelItem> = task
            .label_ids
            .iter()
            .filter_map(|id| labels.get(id.as_str()))
            .map(|label| LabelItem {
                id: label.id.as_str().into(),
                name: label.name.as_str().into(),
                color: token_color(&label.color),
                total: 0,
                done: 0,
                active: true,
            })
            .collect();
        let (project_icon, project_emoji) = project.map(project_glyph).unwrap_or_default();
        let (time, timing) = self.card_time(&task.id, task.estimate_minutes);
        CardItem {
            time: time.into(),
            timing,
            id: task.id.as_str().into(),
            r#ref: format!("{key}-{}", task.number).into(),
            title: task.title.as_str().into(),
            kind: kind_index(task.kind),
            priority: priority_index(task.priority),
            status: status_index(task.status),
            labels: model(task_labels),
            module: task
                .module_id
                .as_deref()
                .and_then(|id| modules.get(id))
                .map(|m| m.name.as_str())
                .unwrap_or("")
                .into(),
            due: task.due_date.as_deref().map(dates::short_label).unwrap_or_default().into(),
            due_tone: dates::tone(task.due_date.as_deref(), task.status == TaskStatus::Done),
            project: project.map(|p| p.name.as_str()).unwrap_or("").into(),
            project_icon,
            project_emoji,
            project_color: project.map(|p| token_color(&p.color)).unwrap_or_default(),
            lane: task.lane_id.as_str().into(),
            note: task
                .archived_at
                .map(|at| format!("Archived {}", dates::relative_timestamp(at)))
                .unwrap_or_default()
                .into(),
        }
    }

    /// Everything: projects, the sidebar, the page, the task panel, and the theme.
    pub fn reload(&mut self, ui: &MainWindow) {
        self.projects = self.store.projects(false).unwrap_or_default();
        if self.destination.as_ref().is_some_and(|id| self.project(id).is_none()) {
            self.destination = None;
            self.selected_task = None;
        }
        if self.space.as_ref().is_none_or(|id| self.project(id).is_none()) {
            self.space = self.destination.clone().or_else(|| self.projects.first().map(|p| p.id.clone()));
        }
        self.load_project();
        self.load_time();

        let app = ui.global::<App>();
        let all_tasks: Vec<(Project, Vec<TaskItem>)> = self
            .projects
            .iter()
            .map(|p| {
                (
                    p.clone(),
                    if Some(&p.id) == self.destination.as_ref() {
                        self.tasks.clone()
                    } else {
                        self.store.tasks(p.id.clone()).unwrap_or_default()
                    },
                )
            })
            .collect();
        let items: Vec<ProjectItem> = all_tasks.iter().map(|(p, tasks)| self.project_item(p, tasks)).collect();
        app.set_projects(model(items.clone()));
        let index = self.project_index(self.destination.as_ref());
        app.set_project_index(index);
        if index >= 0 {
            app.set_project(items[index as usize].clone());
        }
        let space_index = self.project_index(self.space.as_ref());
        app.set_space_index(space_index);
        if space_index >= 0 {
            app.set_space(items[space_index as usize].clone());
        }
        app.set_page(self.page);
        app.set_layout(if self.settings.work_layout == "list" { 1 } else { 0 });

        self.fill_sidebar(ui);
        self.fill_templates(ui);
        self.fill_markdown(ui);
        self.fill_board(ui);
        if self.destination.is_none() {
            self.fill_home(ui, &all_tasks);
        }
        self.fill_panel(ui);
        self.fill_today(ui);
        self.fill_calendar(ui);
        self.fill_calendar_export(ui);
        self.fill_time_page(ui);
        self.fill_timer(ui);
        self.apply_theme(ui);
        self.data_version = self.store.seen_version();
    }

    fn load_project(&mut self) {
        let Some(id) = self.destination.clone() else {
            self.lanes.clear();
            self.labels.clear();
            self.modules.clear();
            self.tasks.clear();
            return;
        };
        self.lanes = self.store.lanes(id.clone()).unwrap_or_default();
        self.labels = self.store.labels(id.clone()).unwrap_or_default();
        self.modules = self.store.modules(id.clone()).unwrap_or_default();
        self.tasks = self.store.tasks(id).unwrap_or_default();
    }

    fn fill_sidebar(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_fold_pins(self.settings.is_folded("pinned"));
        app.set_fold_modules(self.settings.is_folded("modules"));
        app.set_fold_labels(self.settings.is_folded("labels"));
        let Some(space) = self.space.clone() else {
            app.set_space_pins(model(Vec::new()));
            app.set_space_modules(model(Vec::new()));
            app.set_space_labels(model(Vec::new()));
            return;
        };
        let is_open = self.destination.as_ref() == Some(&space);
        let modules =
            if is_open { self.modules.clone() } else { self.store.modules(space.clone()).unwrap_or_default() };
        let labels = if is_open { self.labels.clone() } else { self.store.labels(space.clone()).unwrap_or_default() };
        let key = self.project(&space).map(|p| p.key.clone()).unwrap_or_default();
        let tasks = if is_open { self.tasks.clone() } else { self.store.tasks(space.clone()).unwrap_or_default() };
        let pins: Vec<PinItem> = self
            .store
            .pins(space.clone())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|pin| {
                let (kind, title, detail) = match pin.kind {
                    PinKind::Task => {
                        let task = tasks.iter().find(|t| t.id == pin.item_id)?;
                        (0, task.title.clone(), format!("{key}-{}", task.number))
                    }
                    PinKind::Module => (2, modules.iter().find(|m| m.id == pin.item_id)?.name.clone(), String::new()),
                    PinKind::Cycle => return None,
                };
                Some(PinItem {
                    id: pin.id.into(),
                    kind,
                    item_id: pin.item_id.into(),
                    title: title.into(),
                    detail: detail.into(),
                })
            })
            .collect();
        app.set_space_pins(model(pins));
        app.set_space_modules(model(modules.iter().map(|m| self.module_item(m, &tasks)).collect()));
        app.set_space_labels(model(labels.iter().map(|l| self.label_item(l, &tasks, None)).collect()));
    }

    /// The Markdown export sheet: its check boxes, in rows, and the preview, while it's open.
    fn fill_markdown(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        if !app.get_markdown_open() {
            return;
        }
        let Some(project) = self.destination.as_ref().and_then(|id| self.project(id)) else {
            app.set_markdown_open(false);
            return;
        };
        let o = &self.settings.markdown;
        let choice = |key: &str, label: &str, on: bool| MarkdownChoice { key: key.into(), label: label.into(), on };
        let details = vec![
            choice("ids", "Id", o.ids),
            choice("lane", "Lane", o.lane),
            choice("priority", "Priority", o.priority),
            choice("kind", "Type", o.kind),
            choice("labels", "Labels", o.labels),
            choice("due", "Due date", o.due),
            choice("notes", "Notes", o.notes),
            choice("created", "Created", o.created),
            choice("completed", "Completed", o.completed),
        ];
        let parts = vec![
            choice("summary", "Summary line", o.summary),
            choice("progress", "Progress by module", o.progress),
            choice("board_notes", "Board notes", o.board_notes),
            choice("module_descriptions", "Module descriptions", o.module_descriptions),
            choice("include_done", "Done items", o.include_done),
            choice("include_archived", "Archived items", o.include_archived),
            choice("strike_done", "Strike out done", o.strike_done),
            choice("mark_overdue", "Mark overdue", o.mark_overdue),
            choice("front_matter", "Front matter (Obsidian)", o.front_matter),
        ];
        let due = vec![
            choice("include_tbd", "Due TBD", o.include_tbd),
            choice("include_undated", "With no due date", o.include_undated),
        ];
        let mut module_ids: Vec<(String, String)> =
            self.modules.iter().map(|m| (m.id.clone(), m.name.clone())).collect();
        module_ids.push((String::new(), "No module".into()));
        let modules: Vec<MarkdownChoice> = module_ids
            .iter()
            .map(|(id, name)| choice(&format!("module:{id}"), name, o.modules.is_empty() || o.modules.contains(id)))
            .collect();
        let rows = |items: Vec<MarkdownChoice>, per_row: usize| -> ModelRc<ModelRc<MarkdownChoice>> {
            model(items.chunks(per_row).map(|row| model(row.to_vec())).collect())
        };
        app.set_markdown_detail_rows(rows(details, 4));
        app.set_markdown_part_rows(rows(parts, 2));
        app.set_markdown_due_rows(rows(due, 2));
        app.set_markdown_module_rows(rows(modules, 3));

        let pick = |key: &str, label: &str, choices: &[(&str, &str)], current: &str| MarkdownPick {
            key: key.into(),
            label: label.into(),
            options: model(choices.iter().map(|(_, l)| SharedString::from(*l)).collect()),
            values: model(choices.iter().map(|(v, _)| SharedString::from(*v)).collect()),
            selected: choices.iter().position(|(v, _)| *v == current).map_or(-1, |i| i as i32),
        };
        let layout = match o.layout.as_str() {
            "" if o.checklist => "checklist",
            "" => "sections",
            other => other,
        };
        let max = o.max_per_group.to_string();
        let level = o.heading_level.clamp(1, 3).to_string();
        app.set_markdown_picks(model(vec![
            pick(
                "layout",
                "Layout",
                &[("sections", "Sections"), ("checklist", "Checklist"), ("table", "Table"), ("work_plan", "Work plan")],
                layout,
            ),
            pick(
                "group_by",
                "Group by",
                &[("module", "Module"), ("lane", "Lane"), ("module_lane", "Module, lane"), ("none", "None")],
                if o.group_by.is_empty() { "module" } else { &o.group_by },
            ),
            pick(
                "sort",
                "Sort",
                &[("board", "Board order"), ("priority", "Priority"), ("due", "Due date")],
                if o.sort.is_empty() { "board" } else { &o.sort },
            ),
            pick(
                "max_per_group",
                "Most per group",
                &[("0", "All"), ("3", "3"), ("5", "5"), ("10", "10"), ("20", "20")],
                &max,
            ),
            pick("heading_level", "Headings start at", &[("1", "H1"), ("2", "H2"), ("3", "H3")], &level),
        ]));
        let custom =
            self.markdown_custom || (o.due_range.is_empty() && !(o.due_from.is_empty() && o.due_to.is_empty()));
        let range = if custom { "custom" } else { o.due_range.as_str() };
        app.set_markdown_range_picks(model(vec![
            pick(
                "due_range",
                "",
                &[
                    ("", "Any time"),
                    ("this_week", "This week"),
                    ("next_week", "Next week"),
                    ("this_month", "This month"),
                ],
                range,
            ),
            pick(
                "due_range",
                "",
                &[("next_30_days", "Next 30 days"), ("overdue", "Overdue"), ("custom", "Custom…")],
                range,
            ),
        ]));
        app.set_markdown_custom(custom);
        app.set_markdown_from(o.due_from.clone().into());
        app.set_markdown_to(o.due_to.clone().into());

        let presets: Vec<MarkdownPresetItem> = self
            .store
            .markdown_presets()
            .unwrap_or_default()
            .into_iter()
            .map(|p| MarkdownPresetItem {
                on: self.markdown_preset.as_deref() == Some(p.id.as_str()),
                id: p.id.into(),
                name: p.name.into(),
                builtin: p.builtin,
            })
            .collect();
        app.set_markdown_preset_rows(model(presets.chunks(3).map(|row| model(row.to_vec())).collect()));
        app.set_markdown_project(project.name.clone().into());
        let text = self.store.export_project_markdown(project.id.clone(), self.markdown_options());
        app.set_markdown_preview(text.unwrap_or_else(|e| format!("Couldn't make the Markdown: {e}")).into());
    }

    fn markdown_options(&self) -> MarkdownOptions {
        MarkdownOptions {
            today: dates::string(dates::today()),
            utc_offset_minutes: dates::utc_offset_minutes(),
            ..self.settings.markdown.clone()
        }
    }

    pub fn set_markdown_choice(&mut self, key: &str, on: bool) {
        self.markdown_preset = None;
        if let Some(id) = key.strip_prefix("module:") {
            let all: Vec<String> = self.modules.iter().map(|m| m.id.clone()).chain([String::new()]).collect();
            let o = &mut self.settings.markdown;
            let mut picked = if o.modules.is_empty() { all.clone() } else { o.modules.clone() };
            picked.retain(|m| m != id);
            if on {
                picked.push(id.to_string());
            }
            // Every module picked is the same as none picked: new modules come in too.
            o.modules = if all.iter().all(|m| picked.contains(m)) {
                vec![]
            } else {
                all.into_iter().filter(|m| picked.contains(m)).collect()
            };
            self.settings.save();
            return;
        }
        let o = &mut self.settings.markdown;
        let field = match key {
            "ids" => &mut o.ids,
            "lane" => &mut o.lane,
            "priority" => &mut o.priority,
            "kind" => &mut o.kind,
            "labels" => &mut o.labels,
            "due" => &mut o.due,
            "notes" => &mut o.notes,
            "created" => &mut o.created,
            "completed" => &mut o.completed,
            "summary" => &mut o.summary,
            "board_notes" => &mut o.board_notes,
            "module_descriptions" => &mut o.module_descriptions,
            "include_done" => &mut o.include_done,
            "include_archived" => &mut o.include_archived,
            "checklist" => &mut o.checklist,
            "progress" => &mut o.progress,
            "strike_done" => &mut o.strike_done,
            "mark_overdue" => &mut o.mark_overdue,
            "front_matter" => &mut o.front_matter,
            "include_tbd" => &mut o.include_tbd,
            "include_undated" => &mut o.include_undated,
            _ => return,
        };
        *field = on;
        self.settings.save();
    }

    /// A segmented choice of the export: layout, grouping, sort, most per group, heading level,
    /// due range, and the custom range's ends.
    pub fn set_markdown_pick(&mut self, key: &str, value: &str) {
        self.markdown_preset = None;
        let o = &mut self.settings.markdown;
        match key {
            "layout" => {
                o.layout = value.into();
                o.checklist = false;
            }
            "group_by" => o.group_by = value.into(),
            "sort" => o.sort = value.into(),
            "max_per_group" => o.max_per_group = value.parse().unwrap_or(0),
            "heading_level" => o.heading_level = value.parse().unwrap_or(1),
            "due_range" => {
                self.markdown_custom = value == "custom";
                o.due_range = if self.markdown_custom { String::new() } else { value.into() };
                if !self.markdown_custom {
                    o.due_from.clear();
                    o.due_to.clear();
                }
            }
            "due_from" => o.due_from = value.trim().into(),
            "due_to" => o.due_to = value.trim().into(),
            _ => return,
        }
        self.settings.save();
    }

    pub fn apply_markdown_preset(&mut self, ui: &MainWindow, id: &str) {
        let Some(presets) = Self::attempt(ui, self.store.markdown_presets()) else { return };
        let Some(preset) = presets.into_iter().find(|p| p.id == id) else { return };
        self.markdown_custom = preset.options.due_range.is_empty()
            && !(preset.options.due_from.is_empty() && preset.options.due_to.is_empty());
        self.settings.markdown = preset.options;
        self.markdown_preset = Some(preset.id);
        self.settings.save();
    }

    pub fn save_markdown_preset(&mut self, ui: &MainWindow, name: &str) {
        let options = MarkdownOptions { today: String::new(), utc_offset_minutes: 0, ..self.settings.markdown.clone() };
        if let Some(preset) = Self::attempt(ui, self.store.save_markdown_preset(name.trim().to_string(), options)) {
            Self::toast(ui, format!("Saved preset {}", preset.name));
            self.markdown_preset = Some(preset.id);
        }
    }

    pub fn delete_markdown_preset(&mut self, ui: &MainWindow, id: &str) {
        if Self::attempt(ui, self.store.delete_markdown_preset(id.to_string())).is_some()
            && self.markdown_preset.as_deref() == Some(id)
        {
            self.markdown_preset = None;
        }
    }

    /// Writes the open project's Markdown to a file the person picks.
    pub fn save_markdown(&mut self, ui: &MainWindow) {
        let Some(project) = self.destination.as_ref().and_then(|id| self.project(id)).cloned() else { return };
        let Some(text) = Self::attempt(ui, self.store.export_project_markdown(project.id, self.markdown_options()))
        else {
            return;
        };
        let name: String = project.name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Markdown", &["md"])
            .set_file_name(format!("{}.md", name.trim()))
            .set_title("Export as Markdown")
            .save_file()
        else {
            return;
        };
        if Self::attempt(ui, std::fs::write(&path, text)).is_some() {
            ui.global::<App>().set_markdown_open(false);
            Self::toast(ui, format!("Exported to {}", path.display()));
        }
    }

    fn fill_templates(&self, ui: &MainWindow) {
        let items: Vec<TemplateItem> = self
            .store
            .templates()
            .unwrap_or_default()
            .iter()
            .map(|t| {
                let tasks = t.task_count();
                let mut parts = vec![];
                if t.kind == TemplateKind::Board {
                    parts.push(plural(t.lanes.len() as u32, "lane", "lanes"));
                    parts.push(plural(t.modules.len() as u32, "module", "modules"));
                }
                parts.push(plural(tasks as u32, "work item", "work items"));
                if !t.labels.is_empty() {
                    parts.push(plural(t.labels.len() as u32, "label", "labels"));
                }
                TemplateItem {
                    id: t.id.clone().into(),
                    name: t.name.clone().into(),
                    board: t.kind == TemplateKind::Board,
                    summary: parts.join(", ").into(),
                }
            })
            .collect();
        let app = ui.global::<App>();
        app.set_board_templates(model(items.iter().filter(|t| t.board).cloned().collect()));
        app.set_module_templates(model(items.iter().filter(|t| !t.board).cloned().collect()));
        app.set_templates(model(items));
    }

    pub fn save_board_template(&mut self, ui: &MainWindow) {
        let Some(project) = self.destination.as_ref().and_then(|id| self.project(id)).cloned() else { return };
        if let Some(t) = Self::attempt(ui, self.store.save_board_template(project.id, project.name)) {
            Self::toast(ui, format!("Saved the template {}. Start a project from it in New project.", t.name));
        }
    }

    pub fn save_module_template(&mut self, ui: &MainWindow, module_id: &str) {
        let Some(module) = self.modules.iter().find(|m| m.id == module_id).cloned() else { return };
        if let Some(t) = Self::attempt(ui, self.store.save_module_template(module.id, module.name)) {
            Self::toast(ui, format!("Saved the template {}. Add it to any board from its Modules page.", t.name));
        }
    }

    pub fn create_project_from_template(&mut self, ui: &MainWindow, template: &str, name: &str, key: &str) {
        let made = self.store.create_project_from_template(template.into(), name.into(), key.into());
        if let Some(project) = Self::attempt(ui, made) {
            self.destination = Some(project.id.clone());
            self.space = Some(project.id);
            self.page = 1;
            self.selected_task = None;
            self.clear_filters();
        }
    }

    pub fn add_template(&mut self, ui: &MainWindow, template: &str) {
        let Some(project) = self.destination.clone() else { return };
        if let Some(added) = Self::attempt(ui, self.store.add_template_to_project(template.into(), project)) {
            self.page = 2;
            let names: Vec<String> = added.iter().map(|m| m.name.clone()).collect();
            Self::toast(ui, format!("Added {}", names.join(", ")));
        }
    }

    fn module_item(&self, module: &Module, tasks: &[TaskItem]) -> ModuleItem {
        let members: Vec<&TaskItem> = tasks.iter().filter(|t| t.module_id.as_ref() == Some(&module.id)).collect();
        ModuleItem {
            id: module.id.as_str().into(),
            name: module.name.as_str().into(),
            description: module.description.as_str().into(),
            total: members.len() as i32,
            done: members.iter().filter(|t| t.status == TaskStatus::Done).count() as i32,
            pinned: self
                .store
                .pins(module.project_id.clone())
                .unwrap_or_default()
                .iter()
                .any(|p| p.kind == PinKind::Module && p.item_id == module.id),
            active: self.filter_module.as_ref() == Some(&module.id),
        }
    }

    fn label_item(&self, label: &TaskLabel, tasks: &[TaskItem], task: Option<&TaskItem>) -> LabelItem {
        let members: Vec<&TaskItem> = tasks.iter().filter(|t| t.label_ids.contains(&label.id)).collect();
        LabelItem {
            id: label.id.as_str().into(),
            name: label.name.as_str().into(),
            color: token_color(&label.color),
            total: members.len() as i32,
            done: members.iter().filter(|t| t.status == TaskStatus::Done).count() as i32,
            active: match task {
                Some(task) => task.label_ids.contains(&label.id),
                None => self.filter_label.as_ref() == Some(&label.id),
            },
        }
    }

    fn fill_board(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let labels: HashMap<&str, &TaskLabel> = self.labels.iter().map(|l| (l.id.as_str(), l)).collect();
        let modules: HashMap<&str, &Module> = self.modules.iter().map(|m| (m.id.as_str(), m)).collect();
        let project = self.destination.as_ref().and_then(|id| self.project(id));
        let mut shown = 0;
        let lanes: Vec<LaneItem> = self
            .lanes
            .iter()
            .map(|lane| {
                let cards: Vec<CardItem> = self
                    .tasks
                    .iter()
                    .filter(|t| t.lane_id == lane.id && self.passes(t))
                    .map(|t| self.card(t, &labels, &modules, project))
                    .collect();
                shown += cards.len();
                LaneItem {
                    id: lane.id.as_str().into(),
                    name: lane.name.as_str().into(),
                    status: status_index(lane.status),
                    count: cards.len() as i32,
                    cards: model(cards),
                }
            })
            .collect();
        app.set_lanes(model(lanes));
        app.set_lane_choices(model(
            self.lanes
                .iter()
                .map(|l| LaneChoice {
                    id: l.id.as_str().into(),
                    name: l.name.as_str().into(),
                    status: status_index(l.status),
                })
                .collect(),
        ));
        app.set_task_count(if self.filter_module.is_some() || self.filter_label.is_some() || self.filtering() {
            shown as i32
        } else {
            self.tasks.len() as i32
        });
        app.set_done_count(self.tasks.iter().filter(|t| t.status == TaskStatus::Done).count() as i32);
        app.set_labels(model(self.labels.iter().map(|l| self.label_item(l, &self.tasks, None)).collect()));
        app.set_modules(model(self.modules.iter().map(|m| self.module_item(m, &self.tasks)).collect()));
        let archived: Vec<CardItem> = match &self.destination {
            Some(id) if self.page == 4 => self
                .store
                .archived_tasks(id.clone())
                .unwrap_or_default()
                .iter()
                .map(|t| self.card(t, &labels, &modules, project))
                .collect(),
            _ => Vec::new(),
        };
        app.set_archived(model(archived));

        app.set_filter_module(self.filter_module.clone().unwrap_or_default().into());
        app.set_filter_module_name(
            self.filter_module
                .as_ref()
                .and_then(|id| modules.get(id.as_str()))
                .map(|m| m.name.as_str())
                .unwrap_or("")
                .into(),
        );
        app.set_filter_label(self.filter_label.clone().unwrap_or_default().into());
        app.set_filter_label_name(
            self.filter_label
                .as_ref()
                .and_then(|id| labels.get(id.as_str()))
                .map(|l| l.name.as_str())
                .unwrap_or("")
                .into(),
        );
        app.set_filter_priority(model(self.priority_filter.to_vec()));
        app.set_filter_kind(model(self.kind_filter.to_vec()));
        app.set_filtering(self.filtering());
    }

    fn fill_home(&self, ui: &MainWindow, all: &[(Project, Vec<TaskItem>)]) {
        let app = ui.global::<App>();
        app.set_greeting(dates::greeting().into());
        app.set_today(dates::today_long().into());
        let mut open: Vec<(&Project, &TaskItem)> = Vec::new();
        let mut labels: HashMap<&str, &TaskLabel> = HashMap::new();
        let mut modules: HashMap<&str, &Module> = HashMap::new();
        let project_labels: Vec<Vec<TaskLabel>> =
            all.iter().map(|(p, _)| self.store.labels(p.id.clone()).unwrap_or_default()).collect();
        let project_modules: Vec<Vec<Module>> =
            all.iter().map(|(p, _)| self.store.modules(p.id.clone()).unwrap_or_default()).collect();
        for list in &project_labels {
            labels.extend(list.iter().map(|l| (l.id.as_str(), l)));
        }
        for list in &project_modules {
            modules.extend(list.iter().map(|m| (m.id.as_str(), m)));
        }
        for (project, tasks) in all {
            open.extend(tasks.iter().filter(|t| t.status != TaskStatus::Done).map(|t| (project, t)));
        }
        let horizon = dates::days_from_today(7);
        let mut overdue: Vec<_> =
            open.iter().filter(|(_, t)| t.due_date.as_deref().is_some_and(dates::is_overdue)).collect();
        overdue.sort_by(|a, b| a.1.due_date.cmp(&b.1.due_date));
        let mut week: Vec<_> = open
            .iter()
            .filter(|(_, t)| t.due_date.as_deref().is_some_and(|d| !dates::is_overdue(d) && d <= horizon.as_str()))
            .collect();
        week.sort_by(|a, b| a.1.due_date.cmp(&b.1.due_date));
        let doing: Vec<_> = open.iter().filter(|(_, t)| t.status == TaskStatus::Doing).collect();
        let cards = |list: Vec<&(&Project, &TaskItem)>, limit: usize| -> ModelRc<CardItem> {
            model(list.into_iter().take(limit).map(|(p, t)| self.card(t, &labels, &modules, Some(p))).collect())
        };
        app.set_overdue(cards(overdue, 8));
        app.set_due_week(cards(week, 8));
        app.set_in_progress(cards(doing, 10));
    }

    pub fn find_task(&self, id: &str) -> Option<TaskItem> {
        if let Some(task) = self.tasks.iter().find(|t| t.id == id) {
            return Some(task.clone());
        }
        self.projects.iter().find_map(|p| {
            let mut tasks = self.store.tasks(p.id.clone()).unwrap_or_default();
            tasks.extend(self.store.archived_tasks(p.id.clone()).unwrap_or_default());
            tasks.into_iter().find(|t| t.id == id)
        })
    }

    fn fill_panel(&mut self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let task = self.selected_task.as_deref().and_then(|id| self.find_task(id));
        if task.is_none() {
            self.selected_task = None;
        }
        app.set_selected_task(self.selected_task.clone().unwrap_or_default().into());
        let Some(task) = task else { return };
        let project = self.project(&task.project_id).cloned();
        let lane = self.lanes.iter().find(|l| l.id == task.lane_id);
        let module = self.modules.iter().find(|m| Some(&m.id) == task.module_id.as_ref());
        let history = self.store.task_history(task.id.clone()).unwrap_or_default();
        let (project_icon, project_emoji) = project.as_ref().map(project_glyph).unwrap_or_default();
        let due = task.due_date.as_deref().and_then(dates::parse);
        use chrono::Datelike;
        let updated = history.first().map(|c| c.at).filter(|at| *at > task.created_at + 1000);
        let (estimate, time_total, time_fraction, timing) = self.fill_task_time(ui, &task);
        let pinned = self
            .store
            .pins(task.project_id.clone())
            .unwrap_or_default()
            .iter()
            .any(|p| p.kind == PinKind::Task && p.item_id == task.id);
        app.set_task(TaskDetail {
            id: task.id.as_str().into(),
            r#ref: format!("{}-{}", project.as_ref().map(|p| p.key.as_str()).unwrap_or(""), task.number).into(),
            title: task.title.as_str().into(),
            notes: task.notes.as_str().into(),
            note_blocks: model(
                crate::notes::blocks(&task.notes)
                    .iter()
                    .map(|b| NoteBlock {
                        kind: b.kind.into(),
                        text: crate::notes::styled(b),
                        plain: b.text.as_str().into(),
                        indent: b.indent,
                        checked: b.checked,
                        marker: b.marker.as_str().into(),
                        line: b.line,
                        has_link: b.text.contains("](") || b.text.contains("http://") || b.text.contains("https://"),
                    })
                    .collect(),
            ),
            kind: kind_index(task.kind),
            priority: priority_index(task.priority),
            status: status_index(task.status),
            lane_id: task.lane_id.as_str().into(),
            lane_name: lane.map(|l| l.name.as_str()).unwrap_or(task.status_label()).into(),
            due: task.due_date.clone().unwrap_or_default().into(),
            due_label: task.due_date.as_deref().map(dates::long_label).unwrap_or_default().into(),
            // The date picker opens on these: the due date, or today when there is none (or it's TBD).
            due_year: due.unwrap_or_else(dates::today).year(),
            due_month: due.unwrap_or_else(dates::today).month() as i32,
            due_day: due.unwrap_or_else(dates::today).day() as i32,
            module_id: task.module_id.clone().unwrap_or_default().into(),
            module_name: module.map(|m| m.name.as_str()).unwrap_or("").into(),
            labels: model(
                self.labels
                    .iter()
                    .filter(|l| task.label_ids.contains(&l.id))
                    .map(|l| self.label_item(l, &[], Some(&task)))
                    .collect(),
            ),
            created: dates::timestamp(task.created_at).into(),
            updated: updated.map(dates::timestamp).unwrap_or_default().into(),
            project: project.as_ref().map(|p| p.name.as_str()).unwrap_or("").into(),
            project_icon,
            project_emoji,
            project_color: project.as_ref().map(|p| token_color(&p.color)).unwrap_or_default(),
            pinned,
            archived: task.archived_at.is_some(),
            estimate: estimate.into(),
            time_total: time_total.into(),
            time_fraction,
            timing,
        });
        // The labels menu shows which labels the task has.
        app.set_labels(model(self.labels.iter().map(|l| self.label_item(l, &self.tasks, Some(&task))).collect()));
        let changes: Vec<ChangeItem> = history
            .iter()
            .map(|change| {
                let kind = match change.field.as_str() {
                    "created" => 1,
                    "archived" | "restored" => 2,
                    _ => 0,
                };
                let mut title = change.field.clone();
                if let Some(first) = title.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                ChangeItem {
                    field: change.field.as_str().into(),
                    title: title.into(),
                    when: dates::relative_timestamp(change.at).into(),
                    old: change.old_value.as_str().into(),
                    new: change.new_value.as_str().into(),
                    kind,
                }
            })
            .collect();
        app.set_history(model(changes));
    }

    fn apply_theme(&self, ui: &MainWindow) {
        let theme = ui.global::<Theme>();
        let s = &self.settings;
        theme.set_appearance(match s.appearance.as_str() {
            "light" => 1,
            "dark" => 2,
            _ => 0,
        });
        theme.set_accent(token_color(&s.accent));
        ui.global::<App>().set_accent_index(ACCENTS.iter().position(|a| *a == s.accent).unwrap_or(1) as i32);
        theme.set_compact(s.card_density == "compact");
        theme.set_glass_cards(s.card_style != "solid");
        theme.set_page_frame(s.page_frame);
        theme.set_show_id(s.show_task_id);
        theme.set_show_priority(s.show_priority);
        theme.set_show_due(s.show_due_date);
        theme.set_show_labels(s.show_labels);
        theme.set_show_module(s.show_module);
        theme.set_tint(match s.theme_tint.as_str() {
            "sidebar" => 1,
            "off" => 2,
            _ => 0,
        });
        let app = ui.global::<App>();
        app.set_auto_backup(s.automatic_backups);
        app.set_new_task_top(s.new_task_position == "top");

        let project = self.space.as_ref().and_then(|id| self.project(id));
        match project {
            Some(project) => {
                let (stops, _) = theme_stops(project);
                theme.set_c1(stops[0]);
                theme.set_c2(stops[1]);
                theme.set_c3(stops[2]);
                theme.set_mode(mode_index(project.theme_mode));
                theme.set_intensity(project.theme_intensity.clamp(0, 100) as f32 / 100.0);
                theme.set_grain(project.theme_grain.clamp(0, 100) as f32 / 100.0);
            }
            None => {
                let gray = token_color("gray");
                theme.set_c1(gray);
                theme.set_c2(gray);
                theme.set_c3(gray);
                theme.set_mode(0);
                theme.set_intensity(0.0);
                theme.set_grain(0.0);
            }
        }
    }

    pub fn fill_static(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        app.set_icon_choices(model(
            icons::all().map(|name| IconChoice { name: name.into(), icon: icons::image(name) }).collect(),
        ));
        app.set_data_path(self.store_path.as_str().into());
        app.set_version(env!("CARGO_PKG_VERSION").into());
        if self.settings.last_backup_at > 0 {
            use chrono::TimeZone;
            if let Some(time) = chrono::Local.timestamp_opt(self.settings.last_backup_at, 0).single() {
                app.set_last_backup(dates::timestamp(time.timestamp_millis()).into());
            }
        }
        ui.global::<Theme>().set_grain_image(grain_image());
        app.set_sidebar_visible(self.settings.sidebar_visible);
    }

    // MARK: Actions

    /// The rows of Settings › Shortcuts.
    pub fn show_shortcuts(ui: &MainWindow, changed: &std::collections::HashMap<String, Vec<String>>) {
        use crate::shortcuts;
        let mut rows = Vec::new();
        let mut group = "";
        for action in shortcuts::ACTIONS {
            rows.push(ShortcutRow {
                id: action.id.into(),
                label: action.label.into(),
                group: action.group.into(),
                keys: shortcuts::display(&shortcuts::bindings(changed, action.id)).into(),
                changed: changed.contains_key(action.id),
                first: action.group != group,
            });
            group = action.group;
        }
        for (i, (label, keys)) in shortcuts::FIXED.iter().enumerate() {
            rows.push(ShortcutRow {
                id: "".into(),
                label: (*label).into(),
                group: "Fixed".into(),
                keys: (*keys).into(),
                changed: false,
                first: i == 0,
            });
        }
        ui.global::<App>().set_shortcuts(model(rows));
    }

    pub fn toast(ui: &MainWindow, message: impl Into<String>) {
        ui.global::<App>().set_toast(message.into().into());
    }

    /// Runs a store write; on failure shows the error and leaves everything as it was.
    pub fn attempt<T, E: std::fmt::Display>(ui: &MainWindow, result: Result<T, E>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                Self::toast(ui, describe(error));
                None
            }
        }
    }

    // MARK: Sync

    /// The Sync tab and the Data file row: which data the window shows, and how the link is.
    pub fn fill_sync(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let remote = match &*self.store {
            Store::Remote(remote) => Some(remote.url.clone()),
            Store::Local(_) => None,
        };
        app.set_sync_connected(remote.is_some());
        app.set_offline(!self.store.online());
        app.set_sync_url(self.settings.server_url.as_str().into());
        app.set_sync_has_token(!self.settings.server_token.is_empty());
        let status = match &remote {
            Some(url) if self.store.online() => {
                format!("Connected to {url}. Changes show everywhere within a second.")
            }
            Some(url) => {
                format!(
                    "Offline: showing the last copy from {url}. Changes to work items and plans wait here and go to the server when it's back; it reconnects by itself."
                )
            }
            None => "Not connected. The app works on the data file on this computer.".to_string(),
        };
        app.set_sync_status(status.into());
        app.set_data_path(remote.unwrap_or_else(|| self.store_path.clone()).into());
    }

    /// Moves the window onto other data: back to the last project, if that one is there.
    fn switch_store(&mut self, ui: &MainWindow, store: Store) {
        self.store = Arc::new(store);
        self.history.clear();
        self.clashes.clear();
        self.forget_reminder_settings();
        self.destination = None;
        self.space = None;
        self.selected_task = None;
        self.clear_filters();
        self.projects = self.store.projects(false).unwrap_or_default();
        let last = self.settings.last_project_id.clone();
        if let Some(index) = self.projects.iter().position(|p| p.id == last) {
            self.go_project(index as i32);
        } else if !self.projects.is_empty() {
            self.go_project(0);
        }
        self.fill_sync(ui);
        self.fill_reminder_settings(ui);
    }

    pub fn sync_connect(&mut self, ui: &MainWindow, url: &str, token: &str) {
        // An empty token field keeps the saved one, so reconnecting doesn't mean typing it again.
        let token = if token.trim().is_empty() { self.settings.server_token.clone() } else { token.trim().to_string() };
        match crate::backend::Remote::connect_typed(url, &token) {
            Ok(remote) => {
                self.settings.server_url = remote.url.clone();
                self.settings.server_token = token;
                self.settings.save();
                Self::toast(ui, format!("Connected to {}.", remote.url));
                self.switch_store(ui, Store::Remote(Box::new(remote)));
            }
            Err(error) => {
                Self::toast(ui, error);
                self.fill_sync(ui);
            }
        }
    }

    pub fn sync_disconnect(&mut self, ui: &MainWindow) {
        self.settings.server_url.clear();
        self.settings.server_token.clear();
        self.settings.save();
        self.switch_store(ui, Store::Local(self.local.clone()));
        Self::toast(ui, "Disconnected. Back on this computer's data file.");
    }

    /// Copies everything in the local data file to the server, merged: items with the same id are
    /// overwritten, so doing it twice is harmless.
    pub fn sync_upload(&mut self, ui: &MainWindow) {
        if !self.store.is_remote() {
            Self::toast(ui, "Connect to a server first.");
            return;
        }
        let Some(json) = Self::attempt(ui, self.local.export_json()) else {
            return;
        };
        if let Some(summary) = Self::attempt(ui, self.store.import_json(json, ImportMode::Merge)) {
            self.projects = self.store.projects(false).unwrap_or_default();
            Self::toast(
                ui,
                format!(
                    "Copied {} and {} to the server.",
                    plural(summary.projects, "project", "projects"),
                    plural(summary.tasks, "work item", "work items")
                ),
            );
        }
    }

    // MARK: Offline changes

    /// Sends what was changed offline, now that the server is back.
    pub fn sync_offline(&mut self, ui: &MainWindow) {
        let Store::Remote(remote) = &*self.store else { return };
        match remote.sync() {
            Ok(report) => {
                // Items made offline have their real ids now; undo steps name the old ones.
                self.history.clear();
                self.selected_task = self.selected_task.take().filter(|id| !crate::offline::is_local(id));
                let mut message = match report.sent {
                    0 => "Back online.".to_string(),
                    1 => "Back online: sent 1 change made offline.".to_string(),
                    n => format!("Back online: sent {n} changes made offline."),
                };
                if !report.refused.is_empty() {
                    message.push_str(&format!(
                        " The server refused {}: {}",
                        report.refused.len(),
                        report.refused.join("; ")
                    ));
                }
                Self::toast(ui, message);
                self.clashes = report.clashes;
                self.fill_clashes(ui);
            }
            Err(error) => eprintln!("openboard: sending offline changes: {error}"),
        }
    }

    fn fill_clashes(&self, ui: &MainWindow) {
        let items: Vec<crate::ClashItem> = self
            .clashes
            .iter()
            .map(|c| crate::ClashItem {
                name: c.name.as_str().into(),
                field: match c.field.as_str() {
                    "due_date" => "due date",
                    "module_id" => "module",
                    "kind" => "type",
                    "lane" => "status",
                    other => other,
                }
                .into(),
                mine: c.mine_text.as_str().into(),
                theirs: c.theirs_text.as_str().into(),
            })
            .collect();
        ui.global::<App>().set_clashes(model(items));
    }

    pub fn resolve_clash(&mut self, ui: &MainWindow, index: usize, mine: bool) {
        if index >= self.clashes.len() {
            return;
        }
        let clash = self.clashes.remove(index);
        if mine && let Store::Remote(remote) = &*self.store {
            Self::attempt(ui, remote.keep_mine(&clash));
        }
        self.fill_clashes(ui);
    }

    pub fn resolve_all(&mut self, ui: &MainWindow, mine: bool) {
        for clash in std::mem::take(&mut self.clashes) {
            if mine && let Store::Remote(remote) = &*self.store {
                Self::attempt(ui, remote.keep_mine(&clash));
            }
        }
        self.fill_clashes(ui);
    }

    pub fn go_home(&mut self) {
        self.today.open = false;
        self.planner.open = false;
        self.destination = None;
        self.selected_task = None;
        self.clear_filters();
    }

    pub fn go_project(&mut self, index: i32) {
        let Some(id) = self.projects.get(index.max(0) as usize).filter(|_| index >= 0).map(|p| p.id.clone()) else {
            return;
        };
        self.today.open = false;
        self.planner.open = false;
        if self.destination.as_ref() != Some(&id) {
            self.destination = Some(id.clone());
            self.space = Some(id.clone());
            self.selected_task = None;
            self.clear_filters();
            self.settings.last_project_id = id;
            self.settings.save();
        }
    }

    pub fn next_project(&mut self, step: i32) {
        if self.projects.is_empty() {
            return;
        }
        let count = self.projects.len() as i32;
        let current = self.project_index(self.destination.as_ref().or(self.space.as_ref()));
        let next = if current < 0 { 0 } else { (current + step).rem_euclid(count) };
        self.go_project(next);
    }

    pub fn clear_filters(&mut self) {
        self.filter_module = None;
        self.filter_label = None;
        self.priority_filter = [false; 5];
        self.kind_filter = [false; 4];
    }

    /// Keeps the work items as they are, so Ctrl Z can put them back after the change that follows.
    pub fn remember(&mut self, label: &str, ids: &[&str]) {
        let tasks = ids.iter().map(|id| crate::undo::snapshot(&self.store, id)).collect();
        self.history.push(crate::undo::Step { label: label.into(), tasks, plans: vec![] });
    }

    /// Keeps days' plans as they are, for Ctrl Z.
    pub fn remember_plans(&mut self, label: &str, days: &[&str]) {
        let plans = days.iter().map(|day| crate::undo::plan(&self.store, day)).collect();
        self.history.push(crate::undo::Step { label: label.into(), tasks: vec![], plans });
    }

    pub fn undo(&mut self, ui: &MainWindow, redo: bool) {
        let result = if redo { self.history.redo(&self.store) } else { self.history.undo(&self.store) };
        match result {
            Ok(Some(label)) => Self::toast(ui, format!("{} {label}", if redo { "Redid" } else { "Undid" })),
            Ok(None) => Self::toast(ui, if redo { "Nothing to redo" } else { "Nothing to undo" }),
            Err(openboard_core::CoreError::NotFound { .. }) => {
                Self::toast(ui, "Can't undo that: the work item was deleted.")
            }
            Err(error) => {
                Self::attempt::<(), _>(ui, Err(error));
            }
        }
    }

    pub fn edit_task(&mut self, ui: &MainWindow, id: &str, change: impl FnOnce(&mut TaskItem)) {
        let Some(mut task) = self.find_task(id) else {
            return;
        };
        let before = task.clone();
        change(&mut task);
        // Which field changed, so typing in one is one undo step.
        let field = if before.title != task.title {
            "title"
        } else if before.notes != task.notes {
            "notes"
        } else if before.due_date != task.due_date {
            "due date"
        } else if before.priority != task.priority {
            "priority"
        } else if before.kind != task.kind {
            "type"
        } else {
            "module"
        };
        let snap = crate::undo::snapshot(&self.store, id);
        let step = crate::undo::Step { label: format!("{field} change"), tasks: vec![snap], plans: vec![] };
        if matches!(field, "title" | "notes") {
            self.history.push_merging(format!("{id}:{field}"), step);
        } else {
            self.history.push(step);
        }
        Self::attempt(ui, self.store.update_task(task));
    }

    pub fn lane_step(&mut self, ui: &MainWindow, id: &str, step: i32) {
        let Some(task) = self.find_task(id) else {
            return;
        };
        let lanes = self.store.lanes(task.project_id.clone()).unwrap_or_default();
        let Some(index) = lanes.iter().position(|l| l.id == task.lane_id) else {
            return;
        };
        let next = index as i32 + step;
        if next >= 0 && (next as usize) < lanes.len() {
            self.remember("move", &[id]);
            Self::attempt(ui, self.store.move_task(id.into(), lanes[next as usize].id.clone(), 0));
        }
    }

    pub fn mark_done(&mut self, ui: &MainWindow, id: &str) {
        let Some(task) = self.find_task(id) else {
            return;
        };
        self.remember(if task.status == TaskStatus::Done { "reopen" } else { "done" }, &[id]);
        let status = if task.status == TaskStatus::Done { TaskStatus::Todo } else { TaskStatus::Done };
        Self::attempt(ui, self.store.set_task_status(id.into(), status));
    }

    pub fn drop_task(&mut self, ui: &MainWindow, id: &str, lane_id: &str, slot: i32) {
        let Some(task) = self.find_task(id) else {
            return;
        };
        if lane_id.is_empty() || slot < 0 {
            return;
        }
        // Slots count the dragged card's own place; the store counts without it.
        let mut index = slot as u32;
        if task.lane_id == lane_id {
            let visible: Vec<&TaskItem> =
                self.tasks.iter().filter(|t| t.lane_id == lane_id && self.passes(t)).collect();
            let from = visible.iter().position(|t| t.id == id).unwrap_or(0) as u32;
            if index == from || index == from + 1 {
                return;
            }
            if index > from {
                index -= 1;
            }
        }
        // With a filter on, place the card relative to the visible card it lands before.
        if self.filter_module.is_some() || self.filter_label.is_some() || self.filtering() {
            let lane_tasks: Vec<&TaskItem> = self.tasks.iter().filter(|t| t.lane_id == lane_id && t.id != id).collect();
            let visible: Vec<&TaskItem> = lane_tasks.iter().copied().filter(|t| self.passes(t)).collect();
            index = match visible.get(index as usize) {
                Some(before) => lane_tasks.iter().position(|t| t.id == before.id).unwrap_or(0) as u32,
                None => lane_tasks.len() as u32,
            };
        }
        self.remember("move", &[id]);
        Self::attempt(ui, self.store.move_task(id.into(), lane_id.into(), index));
    }

    pub fn create_task(&mut self, ui: &MainWindow, lane: &str, title: &str) -> Option<TaskItem> {
        let lane = if lane.is_empty() {
            // New work items land in the first lane that isn't the backlog, as on the Mac.
            self.lanes.iter().find(|l| l.status == TaskStatus::Todo).or(self.lanes.first()).map(|l| l.id.clone())?
        } else {
            lane.to_string()
        };
        let mut task =
            Self::attempt(ui, self.store.create_task(lane, title.into(), self.settings.new_task_position == "top"))?;
        // A filtered board would hide the new card: give it the filter's module and label.
        if let Some(module) = &self.filter_module {
            task.module_id = Some(module.clone());
            task = Self::attempt(ui, self.store.update_task(task.clone())).unwrap_or(task);
        }
        if let Some(label) = &self.filter_label {
            task = Self::attempt(ui, self.store.set_task_labels(task.id.clone(), vec![label.clone()])).unwrap_or(task);
        }
        let made = crate::undo::Snapshot { id: task.id.clone(), task: None, index: 0 };
        self.history.push(crate::undo::Step { label: "new work item".into(), tasks: vec![made], plans: vec![] });
        Some(task)
    }

    pub fn create_full(&mut self, ui: &MainWindow, lane: &str, title: &str, notes: &str, kind: i32, priority: i32) {
        let Some(mut task) = self.create_task(ui, lane, title) else {
            return;
        };
        if !notes.is_empty() || kind != 0 || priority != 0 {
            task.notes = notes.into();
            task.kind = kind_from(kind);
            task.priority = priority_from(priority);
            Self::attempt(ui, self.store.update_task(task.clone()));
        }
        self.selected_task = Some(task.id);
    }

    pub fn set_kind(&mut self, ui: &MainWindow, id: &str, kind: i32) {
        self.edit_task(ui, id, |t| t.kind = kind_from(kind));
    }

    pub fn set_priority(&mut self, ui: &MainWindow, id: &str, priority: i32) {
        self.edit_task(ui, id, |t| t.priority = priority_from(priority));
    }

    pub fn toggle_label(&mut self, ui: &MainWindow, id: &str, label: &str) {
        let Some(task) = self.find_task(id) else {
            return;
        };
        self.remember("label change", &[id]);
        let mut ids = task.label_ids.clone();
        if let Some(position) = ids.iter().position(|l| l == label) {
            ids.remove(position);
        } else {
            ids.push(label.into());
        }
        Self::attempt(ui, self.store.set_task_labels(id.into(), ids));
    }

    pub fn toggle_pin(&self, ui: &MainWindow, kind: i32, item: &str) {
        let kind = match kind {
            0 => PinKind::Task,
            1 => PinKind::Cycle,
            _ => PinKind::Module,
        };
        let project = match kind {
            PinKind::Task => self.find_task(item).map(|t| t.project_id),
            _ => self.destination.clone(),
        };
        let Some(project) = project else { return };
        let pinned = self.store.pins(project).unwrap_or_default().iter().any(|p| p.kind == kind && p.item_id == item);
        if pinned {
            Self::attempt(ui, self.store.unpin_item(kind, item.into()));
        } else {
            Self::attempt(ui, self.store.pin_item(kind, item.into()));
        }
    }

    pub fn ask(&mut self, ui: &MainWindow, pending: Pending, message: String) {
        if self.settings.confirm_deletes {
            self.pending = Some(pending);
            ui.global::<App>().set_confirm_text(message.into());
        } else {
            self.pending = Some(pending);
            self.confirm(ui);
        }
    }

    pub fn confirm(&mut self, ui: &MainWindow) {
        ui.global::<App>().set_confirm_text("".into());
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending {
            Pending::Task(id) => {
                if Self::attempt(ui, self.store.delete_task(id.clone())).is_some()
                    && self.selected_task.as_ref() == Some(&id)
                {
                    self.selected_task = None;
                }
            }
            Pending::Label(id) => {
                if self.filter_label.as_ref() == Some(&id) {
                    self.filter_label = None;
                }
                Self::attempt(ui, self.store.delete_label(id));
            }
            Pending::Module(id) => {
                if self.filter_module.as_ref() == Some(&id) {
                    self.filter_module = None;
                }
                Self::attempt(ui, self.store.delete_module(id));
            }
            Pending::Lane(id) => {
                let target = self
                    .lanes
                    .iter()
                    .find(|l| l.id != id && l.status == TaskStatus::Backlog)
                    .or_else(|| self.lanes.iter().find(|l| l.id != id))
                    .map(|l| l.id.clone());
                if let Some(target) = target {
                    Self::attempt(ui, self.store.delete_lane(id, target));
                }
            }
            Pending::Template(id) => {
                Self::attempt(ui, self.store.delete_template(id));
            }
            Pending::Project(id) => {
                if Self::attempt(ui, self.store.delete_project(id)).is_some() {
                    self.destination = None;
                    self.space = None;
                    self.selected_task = None;
                }
            }
        }
    }

    pub fn create_project(&mut self, ui: &MainWindow, name: &str, key: &str, color: &str) {
        let draft = NewProject {
            name: name.into(),
            key: key.into(),
            icon: String::new(),
            color: color.into(),
            theme_colors: Vec::new(),
            theme_mode: ThemeMode::Auto,
            theme_intensity: 50,
            theme_grain: 0,
        };
        if let Some(project) = Self::attempt(ui, self.store.create_project_from(draft)) {
            self.destination = Some(project.id.clone());
            self.space = Some(project.id);
            self.page = 1;
            self.selected_task = None;
            self.clear_filters();
        }
    }

    pub fn edit_project(&self, ui: &MainWindow, change: impl FnOnce(&mut Project)) {
        let Some(mut project) = self.destination.as_ref().and_then(|id| self.project(id)).cloned() else {
            return;
        };
        change(&mut project);
        Self::attempt(ui, self.store.update_project(project));
    }

    /// Sets theme color `index`. With two colors the second picker edits the last stop.
    pub fn set_theme_color(&self, ui: &MainWindow, index: i32, color: Color) {
        self.edit_project(ui, |project| {
            let mut colors = project.theme_colors.clone();
            if colors.is_empty() {
                colors.push(to_hex(token_color(&project.color)));
            }
            let index = (index.max(0) as usize).min(2);
            while colors.len() <= index {
                let last = colors.last().cloned().unwrap_or_default();
                colors.push(last);
            }
            colors[index] = to_hex(color);
            project.theme_colors = colors;
        });
    }

    pub fn set_theme_color_count(&self, ui: &MainWindow, count: i32) {
        self.edit_project(ui, |project| {
            let mut colors = project.theme_colors.clone();
            if colors.is_empty() {
                colors.push(to_hex(token_color(&project.color)));
            }
            let count = count.clamp(1, 3) as usize;
            colors.truncate(count);
            let defaults = ["#B8A9F0", "#F2B8D8", "#A8D8F0"];
            while colors.len() < count {
                colors.push(defaults[colors.len()].into());
            }
            project.theme_colors = colors;
        });
    }

    pub fn move_project(&mut self, ui: &MainWindow, step: i32) {
        let Some(id) = self.destination.clone() else {
            return;
        };
        let index = self.project_index(Some(&id));
        let target = index + step;
        if target >= 0 && (target as usize) < self.projects.len() {
            Self::attempt(ui, self.store.move_project(id, target as u32));
        }
    }

    pub fn search(&mut self, ui: &MainWindow, query: &str) {
        let mut hits: Vec<(Hit, SearchHit)> = Vec::new();
        let mut commands: Vec<(&'static str, &str, Image)> = vec![
            ("new-task", "New work item", crate::ui_icon(ui, "square-pen")),
            ("new-project", "New project", crate::ui_icon(ui, "plus")),
            ("home", "Go to Home", crate::ui_icon(ui, "house")),
            ("calendar", "Calendar, all projects", crate::ui_icon(ui, "calendar")),
            ("timesheet", "Project timesheet", crate::ui_icon(ui, "clock")),
            ("layout", "Switch Kanban and List", crate::ui_icon(ui, "columns-3")),
            ("theme", "Edit project theme", crate::ui_icon(ui, "palette")),
            ("settings", "Settings", crate::ui_icon(ui, "settings")),
            ("export", "Export everything as JSON", crate::ui_icon(ui, "download")),
            ("import", "Import from JSON", crate::ui_icon(ui, "upload")),
            ("archive", "Show archived work items", crate::ui_icon(ui, "archive")),
        ];
        if self.selected_task.is_some() {
            commands.insert(
                0,
                ("add-to-calendar", "Add the work item to a calendar (.ics)", crate::ui_icon(ui, "calendar-plus")),
            );
        }
        let lower = query.to_lowercase();
        let words: Vec<&str> = lower.split_whitespace().collect();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        };
        if !query.trim().is_empty() {
            let results = self.store.search(query.into(), 30).unwrap_or_default();
            for project in &results.projects {
                let (icon, emoji) = project_glyph(project);
                hits.push((
                    Hit::Project(project.id.clone()),
                    SearchHit {
                        kind: 1,
                        id: project.id.as_str().into(),
                        title: project.name.as_str().into(),
                        detail: "Project".into(),
                        task_kind: 0,
                        icon,
                        emoji,
                        color: token_color(&project.color),
                    },
                ));
            }
            for task in &results.tasks {
                let project = self.project(&task.project_id);
                hits.push((
                    Hit::Task(task.id.clone()),
                    SearchHit {
                        kind: 0,
                        id: task.id.as_str().into(),
                        title: task.title.as_str().into(),
                        detail: format!("{}-{}", project.map(|p| p.key.as_str()).unwrap_or(""), task.number).into(),
                        task_kind: kind_index(task.kind),
                        icon: Image::default(),
                        emoji: "".into(),
                        color: Color::default(),
                    },
                ));
            }
            for module in &results.modules {
                let project = self.project(&module.project_id).map(|p| p.name.clone()).unwrap_or_default();
                hits.push((
                    Hit::Module(module.project_id.clone(), module.id.clone()),
                    SearchHit {
                        kind: 2,
                        id: module.id.as_str().into(),
                        title: module.name.as_str().into(),
                        detail: format!("Module in {project}").into(),
                        task_kind: 0,
                        icon: crate::ui_icon(ui, "package"),
                        emoji: "".into(),
                        color: Color::default(),
                    },
                ));
            }
            for project in &self.projects {
                for label in self.store.labels(project.id.clone()).unwrap_or_default() {
                    if matches(&label.name) {
                        hits.push((
                            Hit::Label(project.id.clone(), label.id.clone()),
                            SearchHit {
                                kind: 3,
                                id: label.id.as_str().into(),
                                title: label.name.as_str().into(),
                                detail: format!("Label in {}", project.name).into(),
                                task_kind: 0,
                                icon: Image::default(),
                                emoji: "".into(),
                                color: token_color(&label.color),
                            },
                        ));
                    }
                }
            }
        }
        for (id, title, icon) in commands {
            if query.trim().is_empty() || matches(title) {
                hits.push((
                    Hit::Command(id),
                    SearchHit {
                        kind: 4,
                        id: id.into(),
                        title: title.into(),
                        detail: "Command".into(),
                        task_kind: 0,
                        icon,
                        emoji: "".into(),
                        color: Color::default(),
                    },
                ));
            }
        }
        let app = ui.global::<App>();
        self.hits = hits.iter().map(|(hit, _)| hit.clone()).collect();
        app.set_search_results(model(hits.into_iter().map(|(_, item)| item).collect()));
        app.set_search_index(0);
    }

    pub fn open_task(&mut self, id: &str) {
        let Some(task) = self.find_task(id) else {
            return;
        };
        // From the all-projects calendar, the project's own calendar, so the panel has its lanes.
        let from_calendar = self.destination.is_none() && self.planner.open;
        self.planner.open = false;
        self.today.open = false;
        if self.destination.as_ref() != Some(&task.project_id) {
            self.destination = Some(task.project_id.clone());
            self.space = Some(task.project_id.clone());
            self.clear_filters();
        }
        if task.archived_at.is_some() {
            self.page = 4;
        } else if from_calendar {
            self.page = 5;
        } else if ![0, 1, 5, 6].contains(&self.page) {
            self.page = 1;
        }
        self.selected_task = Some(task.id);
    }
}

trait StatusLabel {
    fn status_label(&self) -> &'static str;
}

impl StatusLabel for TaskItem {
    fn status_label(&self) -> &'static str {
        match self.status {
            TaskStatus::Backlog => "Backlog",
            TaskStatus::Todo => "To Do",
            TaskStatus::Doing => "In Progress",
            TaskStatus::Done => "Done",
        }
    }
}

/// A small tile of fixed noise, tiled over the theme. Seeded, so it looks the same every run.
fn grain_image() -> Image {
    let side = 128u32;
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for pixel in buffer.make_mut_slice() {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let value = (state >> 56) as u8;
        *pixel = slint::Rgba8Pixel { r: 0, g: 0, b: 0, a: value };
    }
    Image::from_rgba8(buffer)
}

/// Import or replace from a JSON file the user picks. Replace backs up first.
pub fn import_file(state: &mut State, ui: &MainWindow, replace: bool) {
    let Some(path) =
        rfd::FileDialog::new().add_filter("JSON", &["json"]).set_title("Import OpenBoard data").pick_file()
    else {
        return;
    };
    let Some(json) = State::attempt(ui, std::fs::read_to_string(&path)) else {
        return;
    };
    if replace && !crate::backup::back_up(state) {
        State::toast(ui, "Couldn't make a backup first, so nothing was replaced.");
        return;
    }
    let mode = if replace { ImportMode::Replace } else { ImportMode::Merge };
    if let Some(summary) = State::attempt(ui, state.store.import_json(json, mode)) {
        State::toast(ui, format!("Imported {} projects and {} work items.", summary.projects, summary.tasks));
    }
}

/// Export everything, or the open project, to a JSON file the user picks.
pub fn export_file(state: &State, ui: &MainWindow, project_only: bool) {
    let (json, name) = if project_only {
        let Some(project) = state.destination.as_ref().and_then(|id| state.project(id)) else {
            return;
        };
        (state.store.export_project_json(project.id.clone()), format!("{}.json", project.name))
    } else {
        (state.store.export_json(), format!("OpenBoard {}.json", dates::backup_stamp()))
    };
    let Some(json) = State::attempt(ui, json) else {
        return;
    };
    let Some(path) = rfd::FileDialog::new()
        .add_filter("JSON", &["json"])
        .set_file_name(&name)
        .set_title("Export OpenBoard data")
        .save_file()
    else {
        return;
    };
    if State::attempt(ui, std::fs::write(&path, json)).is_some() {
        State::toast(ui, format!("Exported to {}", path.display()));
    }
}
