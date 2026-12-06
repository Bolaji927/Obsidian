//! Calendar export: a month (or a few) of due dates as a printable page (SVG, which the apps turn
//! into PDF or PNG), as a Markdown grid that reads as a calendar in Obsidian, or as an agenda, a
//! checklist by week.
//!
//! `export` is a pure function of the work items, like `calendar::month`, so the desktop app's
//! copy of a server's data gives the same file offline.

use std::collections::HashMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::calendar::{self, CalendarDay, CalendarMonth};
use crate::db;
use crate::error::CoreError;
use crate::markdown::{day, days_from_civil, escape, priority_mark, token_hex};
use crate::model::{Priority, Project, TaskItem, TaskStatus};
use crate::store::ProjectStore;
use crate::time::{format_minutes, task_totals};

/// What the export writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum CalendarExportFormat {
    /// A printable page per month, as SVG.
    #[default]
    Page,
    /// Markdown: a table per month, a column per weekday.
    Grid,
    /// Markdown: the days with work items, as a checklist by week.
    Agenda,
}

/// Paper for the printable page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Paper {
    #[default]
    A4,
    Letter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct CalendarExportOptions {
    pub format: CalendarExportFormat,
    /// The first month, `YYYY-MM`; empty is this month.
    pub month: String,
    /// How many months, 1 to 12.
    pub months: u32,
    /// Only these projects (ids); empty is every active project.
    pub project_ids: Vec<String>,
    /// Done work items on their days, struck through.
    pub include_done: bool,
    /// The open work items with a TBD due date.
    pub tbd: bool,
    /// The open work items with no due date.
    pub undated: bool,
    /// Each work item shows its id (`WEB-12`).
    pub show_id: bool,
    /// Each work item shows its project's color (on the page) or name (in the agenda).
    pub show_project: bool,
    pub show_priority: bool,
    /// Time logged on each work item.
    pub show_time: bool,
    /// The agenda lists days with nothing due too.
    pub empty_days: bool,
    /// YAML properties for Obsidian at the top of the Markdown.
    pub front_matter: bool,
    /// The level of the Markdown's first heading, 1 to 6.
    pub heading_level: u32,
    pub landscape: bool,
    pub paper: Paper,
    /// Marks a day as today (`YYYY-MM-DD`); empty is today in UTC.
    pub today: String,
}

impl Default for CalendarExportOptions {
    fn default() -> Self {
        CalendarExportOptions {
            format: CalendarExportFormat::Page,
            month: String::new(),
            months: 1,
            project_ids: vec![],
            include_done: true,
            tbd: true,
            undated: false,
            show_id: true,
            show_project: true,
            show_priority: false,
            show_time: false,
            empty_days: false,
            front_matter: false,
            heading_level: 1,
            landscape: true,
            paper: Paper::A4,
            today: String::new(),
        }
    }
}

/// What a calendar export is made from: the projects it covers, in order, their work items, and
/// the minutes logged per work item.
pub struct CalendarSource<'a> {
    pub projects: &'a [Project],
    pub tasks: &'a [TaskItem],
    pub minutes: &'a HashMap<String, i64>,
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const SHORT_MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// The months asked for, laid out.
struct Layout<'a> {
    source: &'a CalendarSource<'a>,
    options: &'a CalendarExportOptions,
    months: Vec<CalendarMonth>,
    keys: HashMap<&'a str, &'a Project>,
}

/// The export: one SVG per month for `Page`, one Markdown text for the others.
pub fn export(source: &CalendarSource, options: &CalendarExportOptions) -> Result<Vec<String>, CoreError> {
    let today = if options.today.is_empty() { crate::markdown::today_utc() } else { options.today.clone() };
    let first = if options.month.trim().is_empty() { today[..7].to_string() } else { options.month.trim().to_string() };
    let count = options.months.clamp(1, 12);
    let ids: Vec<&str> = source.projects.iter().map(|p| p.id.as_str()).collect();
    let tasks: Vec<TaskItem> = source.tasks.iter().filter(|t| ids.contains(&t.project_id.as_str())).cloned().collect();
    let mut months = vec![];
    let mut month = first;
    for _ in 0..count {
        let shown = calendar::month(&month, &today, &tasks, options.include_done)?;
        month = shown.next.clone();
        months.push(shown);
    }
    let layout = Layout { source, options, months, keys: source.projects.iter().map(|p| (p.id.as_str(), p)).collect() };
    Ok(match options.format {
        CalendarExportFormat::Page => {
            layout.months.iter().enumerate().map(|(i, m)| layout.page(m, i == 0, &today)).collect()
        }
        CalendarExportFormat::Grid => vec![layout.markdown(false, &today)],
        CalendarExportFormat::Agenda => vec![layout.markdown(true, &today)],
    })
}

/// `Sun Dec 6, 2026`.
fn long_day(text: &str) -> String {
    let Some(days) = days_from_civil(text) else { return text.to_string() };
    let month: usize = text[5..7].parse().unwrap_or(1);
    let date: u32 = text[8..].parse().unwrap_or(1);
    format!("{} {} {date}, {}", WEEKDAYS[weekday(days)], SHORT_MONTHS[month - 1], &text[..4])
}

/// `Mon Nov 30`.
fn short_day(text: &str) -> String {
    let Some(days) = days_from_civil(text) else { return text.to_string() };
    let month: usize = text[5..7].parse().unwrap_or(1);
    let date: u32 = text[8..].parse().unwrap_or(1);
    format!("{} {} {date}", WEEKDAYS[weekday(days)], SHORT_MONTHS[month - 1])
}

/// 0 is Monday.
fn weekday(days: i64) -> usize {
    (days + 3).rem_euclid(7) as usize
}

/// The ISO week number of a day.
fn iso_week(text: &str) -> u32 {
    let Some(days) = days_from_civil(text) else { return 0 };
    let thursday = days - weekday(days) as i64 + 3;
    let year_start = days_from_civil(&format!("{}-01-01", &day(thursday * 86_400_000, 0)[..4])).unwrap_or(thursday);
    ((thursday - year_start) / 7 + 1) as u32
}

impl Layout<'_> {
    fn project(&self, task: &TaskItem) -> Option<&Project> {
        self.keys.get(task.project_id.as_str()).copied()
    }

    fn reference(&self, task: &TaskItem) -> String {
        format!("{}-{}", self.project(task).map(|p| p.key.as_str()).unwrap_or(""), task.number)
    }

    fn many_projects(&self) -> bool {
        self.source.projects.len() > 1
    }

    /// The id, priority mark, title and time, as one line of text.
    fn line(&self, task: &TaskItem) -> (String, String) {
        let mut head = String::new();
        if self.options.show_priority && task.priority != Priority::NoPriority {
            head.push_str(priority_mark(task.priority));
            head.push(' ');
        }
        if self.options.show_id {
            head.push_str(&self.reference(task));
        }
        let mut title = task.title.split_whitespace().collect::<Vec<_>>().join(" ");
        if self.options.show_time
            && let Some(minutes) = self.source.minutes.get(&task.id).filter(|m| **m > 0)
        {
            title = format!("{title} · {}", format_minutes(*minutes));
        }
        (head.trim().to_string(), title)
    }

    fn scope(&self) -> String {
        match self.source.projects {
            [one] => one.name.clone(),
            _ => "All projects".to_string(),
        }
    }

    /// `18 due · 3 done · 1 TBD · 12 undated` for these months.
    fn summary(&self) -> String {
        let due: Vec<&TaskItem> =
            self.months.iter().flat_map(|m| m.days.iter().filter(|d| d.in_month)).flat_map(|d| &d.tasks).collect();
        let done = due.iter().filter(|t| t.status == TaskStatus::Done).count();
        let tbd = self.months.first().map_or(0, |m| m.tbd.len());
        let undated = self.months.first().map_or(0, |m| m.undated.len());
        let mut parts = vec![format!("{} due", due.len())];
        if self.options.include_done {
            parts.push(format!("{done} done"));
        }
        if self.options.tbd {
            parts.push(format!("{tbd} TBD"));
        }
        if self.options.undated {
            parts.push(format!("{undated} undated"));
        }
        parts.join(" · ")
    }

    fn title(&self) -> String {
        match (self.months.first(), self.months.last()) {
            (Some(first), Some(last)) if self.months.len() > 1 => {
                format!("{} – {}", first.title, last.title)
            }
            (Some(first), _) => first.title.clone(),
            _ => String::new(),
        }
    }

    // ---------- Markdown ----------

    fn markdown(&self, agenda: bool, today: &str) -> String {
        let level = self.options.heading_level.clamp(1, 6) as usize;
        let h = |n: usize| "#".repeat((level + n - 1).min(6));
        let mut out = String::new();
        if self.options.front_matter {
            let names: Vec<String> = self.source.projects.iter().map(|p| yaml(&p.name)).collect();
            let _ = writeln!(out, "---\ntype: calendar");
            match (self.months.first(), self.months.last()) {
                (Some(first), Some(last)) if self.months.len() > 1 => {
                    let _ = writeln!(out, "from: {}\nto: {}", first.month, last.month);
                }
                (Some(first), _) => {
                    let _ = writeln!(out, "month: {}", first.month);
                }
                _ => {}
            }
            let _ = writeln!(out, "projects: [{}]\nexported: {today}\ntags: [openboard]\n---\n", names.join(", "));
        }
        let _ = writeln!(out, "{} {}\n", h(1), self.title());
        let _ = writeln!(out, "{} · {}\n", self.scope(), self.summary());
        let several = self.months.len() > 1;
        for month in &self.months {
            if several {
                let _ = writeln!(out, "{} {}\n", h(2), month.title);
            }
            if agenda {
                self.agenda(&mut out, month, if several { h(3) } else { h(2) });
            } else {
                self.grid(&mut out, month);
            }
        }
        let first = self.months.first();
        let lists = [
            (self.options.tbd, "Date TBD", first.map(|m| &m.tbd)),
            (self.options.undated, "No due date", first.map(|m| &m.undated)),
        ];
        for (on, name, tasks) in lists {
            let Some(tasks) = tasks.filter(|_| on) else { continue };
            let _ = writeln!(out, "{} {name}\n", h(2));
            if tasks.is_empty() {
                let _ = writeln!(out, "Nothing.\n");
                continue;
            }
            for task in tasks {
                let _ = writeln!(out, "- [ ] {}", self.agenda_line(task));
            }
            out.push('\n');
        }
        out.trim_end().to_string() + "\n"
    }

    fn grid(&self, out: &mut String, month: &CalendarMonth) {
        let _ = writeln!(out, "| {} |", WEEKDAYS.join(" | "));
        let _ = writeln!(out, "|{}", "---|".repeat(7));
        for week in month.days.chunks(7) {
            let cells: Vec<String> = week
                .iter()
                .map(|d| {
                    let number = if d.in_month { format!("**{}**", d.date) } else { format!("*{}*", d.date) };
                    let mut parts = vec![number];
                    for task in &d.tasks {
                        let (head, title) = self.line(task);
                        let text = cell(&format!("{head} {}", short(&title, 34)));
                        parts.push(if task.status == TaskStatus::Done { format!("~~{text}~~") } else { text });
                    }
                    parts.join("<br>")
                })
                .collect();
            let _ = writeln!(out, "| {} |", cells.join(" | "));
        }
        out.push('\n');
    }

    fn agenda_line(&self, task: &TaskItem) -> String {
        let (head, title) = self.line(task);
        let mut text = format!("{head} {title}").trim().to_string();
        if self.options.show_project
            && self.many_projects()
            && let Some(project) = self.project(task)
        {
            text = format!("{text} · {}", project.name);
        }
        text
    }

    fn agenda(&self, out: &mut String, month: &CalendarMonth, heading: String) {
        let mut any = false;
        for week in month.days.chunks(7) {
            let days: Vec<&CalendarDay> = week.iter().filter(|d| d.in_month).collect();
            let shown: Vec<&&CalendarDay> =
                days.iter().filter(|d| self.options.empty_days || !d.tasks.is_empty()).collect();
            let (Some(first), Some(last)) = (days.first(), days.last()) else { continue };
            if shown.is_empty() {
                continue;
            }
            any = true;
            let range = if first.day == last.day {
                short_day(&first.day)
            } else {
                format!("{} – {}", short_day(&first.day), short_day(&last.day))
            };
            let _ = writeln!(out, "{heading} Week {} · {range}\n", iso_week(&first.day));
            for d in shown {
                let today = if d.today { " · today" } else { "" };
                let _ = writeln!(out, "**{}**{today}", short_day(&d.day));
                if d.tasks.is_empty() {
                    let _ = writeln!(out, "- Nothing due");
                }
                for task in &d.tasks {
                    let mark = if task.status == TaskStatus::Done { "x" } else { " " };
                    let _ = writeln!(out, "- [{mark}] {}", self.agenda_line(task));
                }
                out.push('\n');
            }
        }
        if !any {
            let _ = writeln!(out, "Nothing due.\n");
        }
    }

    // ---------- The printable page ----------

    fn color(&self, task: &TaskItem) -> String {
        match self.project(task) {
            Some(p) if self.options.show_project => token_hex(&p.color),
            _ => "#8E8E93".to_string(),
        }
    }

    fn page(&self, month: &CalendarMonth, first_page: bool, today: &str) -> String {
        let (long, short_side) = match self.options.paper {
            Paper::A4 => (842.0, 595.0),
            Paper::Letter => (792.0, 612.0),
        };
        let (w, h): (f64, f64) = if self.options.landscape { (long, short_side) } else { (short_side, long) };
        let margin = 32.0;
        let mut s = String::new();
        let (paper_w, paper_h) = match (self.options.paper, self.options.landscape) {
            (Paper::A4, true) => ("297mm", "210mm"),
            (Paper::A4, false) => ("210mm", "297mm"),
            (Paper::Letter, true) => ("11in", "8.5in"),
            (Paper::Letter, false) => ("8.5in", "11in"),
        };
        let _ = write!(
            s,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{paper_w}" height="{paper_h}" viewBox="0 0 {w} {h}" font-family="{FONT}">"#
        );
        let _ = write!(s, r##"<rect width="{w}" height="{h}" fill="#FFFFFF"/>"##);

        // Title and legend.
        let (name, year) = month.title.rsplit_once(' ').unwrap_or((&month.title, ""));
        let _ = write!(
            s,
            r##"<text x="{margin}" y="{}" font-size="26" font-weight="700" fill="#1F1F24" letter-spacing="-0.4">{} <tspan fill="#A0A0A8" font-weight="500">{}</tspan></text>"##,
            margin + 22.0,
            escape(name),
            escape(year)
        );
        if self.options.show_project && self.many_projects() {
            let mut x = w - margin;
            let room = w * 0.55;
            for project in self.source.projects.iter().rev() {
                let label = fit(&project.name, 120.0, 8.5);
                let width = text_width(&label, 8.5) + 26.0;
                if w - margin - (x - width) > room {
                    break;
                }
                x -= width;
                let _ = write!(
                    s,
                    r##"<rect x="{x:.1}" y="{:.1}" width="7" height="7" rx="2" fill="{}"/><text x="{:.1}" y="{:.1}" font-size="8.5" fill="#6B6B74">{}</text>"##,
                    margin + 14.5,
                    token_hex(&project.color),
                    x + 11.0,
                    margin + 21.0,
                    escape(&label)
                );
            }
        } else if let [one] = self.source.projects {
            let _ = write!(
                s,
                r##"<text x="{:.1}" y="{:.1}" font-size="9" fill="#6B6B74" text-anchor="end">{}</text>"##,
                w - margin,
                margin + 21.0,
                escape(&one.name)
            );
        }

        // The lists under the grid, on the first page.
        let lists: Vec<(&str, &Vec<TaskItem>)> = if first_page {
            [(self.options.tbd, "Date TBD", &month.tbd), (self.options.undated, "No due date", &month.undated)]
                .into_iter()
                .filter(|(on, _, tasks)| *on && !tasks.is_empty())
                .map(|(_, name, tasks)| (name, tasks))
                .collect()
        } else {
            vec![]
        };
        let line_h = 11.0;
        let max_rows = 4usize;
        let rows = lists
            .iter()
            .map(|(name, tasks)| {
                let columns = if lists.len() == 1 || *name == "No due date" { 2 } else { 1 };
                tasks.len().div_ceil(columns).min(max_rows)
            })
            .max()
            .unwrap_or(0);
        let footer_h = if rows > 0 { 18.0 + rows as f64 * line_h + 6.0 } else { 0.0 };
        let grid_top = margin + 38.0;
        let grid_bottom = h - margin - 12.0 - footer_h;
        let head_h = 18.0;
        let weeks = month.days.len().div_ceil(7).max(1);
        let cell_w = (w - 2.0 * margin) / 7.0;
        let row_h = (grid_bottom - grid_top - head_h) / weeks as f64;

        // Weekday header and cells.
        let _ = write!(
            s,
            r##"<rect x="{margin}" y="{grid_top}" width="{:.1}" height="{head_h}" fill="#FAFAFC"/>"##,
            w - 2.0 * margin
        );
        for (i, name) in WEEKDAYS.iter().enumerate() {
            let _ = write!(
                s,
                r##"<text x="{:.1}" y="{:.1}" font-size="7.5" font-weight="600" fill="#6B6B74" letter-spacing="0.6">{}</text>"##,
                margin + i as f64 * cell_w + 6.0,
                grid_top + 12.0,
                name.to_uppercase()
            );
        }
        let per_cell = (((row_h - 20.0) / 14.5).floor() as usize).max(1);
        for (index, d) in month.days.iter().enumerate() {
            let x = margin + (index % 7) as f64 * cell_w;
            let y = grid_top + head_h + (index / 7) as f64 * row_h;
            let weekend = index % 7 >= 5;
            let fill = if !d.in_month {
                "#F7F7FA"
            } else if weekend {
                "#FCFCFE"
            } else {
                "#FFFFFF"
            };
            let _ =
                write!(s, r##"<rect x="{x:.1}" y="{y:.1}" width="{cell_w:.1}" height="{row_h:.1}" fill="{fill}"/>"##);
            if d.today {
                let _ = write!(
                    s,
                    r##"<circle cx="{:.1}" cy="{:.1}" r="7.5" fill="#5E5CE6"/><text x="{:.1}" y="{:.1}" font-size="8.5" font-weight="700" fill="#FFFFFF" text-anchor="middle">{}</text>"##,
                    x + 10.5,
                    y + 10.0,
                    x + 10.5,
                    y + 13.0,
                    d.date
                );
            } else {
                let color = if d.in_month { "#1F1F24" } else { "#A0A0A8" };
                let _ = write!(
                    s,
                    r##"<text x="{:.1}" y="{:.1}" font-size="9" font-weight="600" fill="{color}">{}</text>"##,
                    x + 6.0,
                    y + 13.0,
                    d.date
                );
            }
            let overflow = d.tasks.len() > per_cell;
            let shown = if overflow { per_cell.saturating_sub(1) } else { d.tasks.len() };
            for (n, task) in d.tasks.iter().take(shown).enumerate() {
                self.bar(&mut s, task, x + 4.5, y + 19.0 + n as f64 * 14.5, cell_w - 9.0);
            }
            if overflow {
                let _ = write!(
                    s,
                    r##"<text x="{:.1}" y="{:.1}" font-size="7.5" font-weight="600" fill="#5E5CE6">+{} more</text>"##,
                    x + 6.0,
                    y + 19.0 + shown as f64 * 14.5 + 8.5,
                    d.tasks.len() - shown
                );
            }
        }
        // Grid lines over the cells.
        let mut lines = String::new();
        for i in 0..=7 {
            let x = margin + i as f64 * cell_w;
            let _ = write!(lines, "M{x:.1} {grid_top:.1}V{grid_bottom:.1}");
        }
        let _ = write!(lines, "M{margin:.1} {grid_top:.1}H{:.1}", w - margin);
        for i in 0..=weeks {
            let y = grid_top + head_h + i as f64 * row_h;
            let _ = write!(lines, "M{margin:.1} {y:.1}H{:.1}", w - margin);
        }
        let _ = write!(s, r##"<path d="{lines}" stroke="#E4E4EA" stroke-width="0.75" fill="none"/>"##);

        // TBD and undated lists.
        if rows > 0 {
            let top = grid_bottom + 18.0;
            let mut x = margin;
            let total_w = w - 2.0 * margin;
            for (name, tasks) in &lists {
                let columns = if lists.len() == 1 || *name == "No due date" { 2 } else { 1 };
                let part = if lists.len() == 1 {
                    1.0
                } else if columns == 2 {
                    2.0 / 3.0
                } else {
                    1.0 / 3.0
                };
                let width = total_w * part;
                let _ = write!(
                    s,
                    r##"<text x="{x:.1}" y="{top:.1}" font-size="7.5" font-weight="700" fill="#6B6B74" letter-spacing="0.6">{} · {}</text>"##,
                    name.to_uppercase(),
                    tasks.len()
                );
                let capacity = rows * columns;
                let overflow = tasks.len() > capacity;
                let shown = if overflow { capacity - 1 } else { tasks.len() };
                let column_w = width / columns as f64 - 12.0;
                for (n, task) in tasks.iter().take(shown).enumerate() {
                    let (cx, cy) =
                        (x + (n / rows) as f64 * (width / columns as f64), top + 13.0 + (n % rows) as f64 * line_h);
                    let (head, title) = self.line(task);
                    let head_w = if head.is_empty() { 0.0 } else { text_width(&head, 8.5) + 4.0 };
                    let _ = write!(
                        s,
                        r##"<text x="{cx:.1}" y="{cy:.1}" font-size="8.5" fill="#1F1F24"><tspan fill="#6B6B74" font-weight="600">{}</tspan>{}{}</text>"##,
                        escape(&head),
                        if head.is_empty() { "" } else { " " },
                        escape(&fit(&title, column_w - head_w, 8.5))
                    );
                }
                if overflow {
                    let n = shown;
                    let (cx, cy) =
                        (x + (n / rows) as f64 * (width / columns as f64), top + 13.0 + (n % rows) as f64 * line_h);
                    let _ = write!(
                        s,
                        r##"<text x="{cx:.1}" y="{cy:.1}" font-size="8.5" font-weight="600" fill="#6B6B74">…and {} more</text>"##,
                        tasks.len() - shown
                    );
                }
                x += width;
            }
        }

        // Footer line.
        let what = if self.options.include_done { "open and done work items" } else { "open work items" };
        let _ = write!(
            s,
            r##"<text x="{margin}" y="{:.1}" font-size="7.5" fill="#A0A0A8">OpenBoard · {} · {what}</text><text x="{:.1}" y="{:.1}" font-size="7.5" fill="#A0A0A8" text-anchor="end">Exported {}</text>"##,
            h - margin + 8.0,
            escape(&self.scope()),
            w - margin,
            h - margin + 8.0,
            long_day(today)
        );
        s.push_str("</svg>");
        s
    }

    /// One work item as a small colored bar.
    fn bar(&self, s: &mut String, task: &TaskItem, x: f64, y: f64, width: f64) {
        let color = self.color(task);
        let done = task.status == TaskStatus::Done;
        let _ = write!(
            s,
            r##"<rect x="{x:.1}" y="{y:.1}" width="{width:.1}" height="12" rx="2.5" fill="{color}" fill-opacity="0.1"/><rect x="{x:.1}" y="{y:.1}" width="2.5" height="12" rx="1" fill="{color}"/>"##
        );
        let (head, title) = self.line(task);
        let size = 7.5;
        let room = width - 9.0;
        let head_w = if head.is_empty() { 0.0 } else { text_width(&head, size) + 3.0 };
        let title = fit(&title, room - head_w, size);
        let fill = if done { "#A0A0A8" } else { "#1F1F24" };
        let decoration = if done { r#" text-decoration="line-through""# } else { "" };
        let _ =
            write!(s, r##"<text x="{:.1}" y="{:.1}" font-size="{size}" fill="{fill}"{decoration}>"##, x + 6.0, y + 8.6);
        if !head.is_empty() {
            let _ = write!(s, r##"<tspan font-weight="600" fill-opacity="0.75">{}</tspan> "##, escape(&head));
        }
        let _ = write!(s, "{}</text>", escape(&title));
    }
}

const FONT: &str =
    "Inter, 'Helvetica Neue', Helvetica, Arial, 'DejaVu Sans', 'Noto Sans', 'Noto Sans CJK JP', sans-serif";

/// About how wide text is in a sans-serif font, in points: wide scripts count double.
fn text_width(text: &str, size: f64) -> f64 {
    text.chars()
        .map(|c| match c {
            'i' | 'l' | 'j' | '.' | ',' | ':' | ';' | '\'' | '|' | '!' | ' ' => 0.3,
            'm' | 'w' | 'M' | 'W' | '@' => 0.85,
            c if c.is_ascii_uppercase() || c.is_ascii_digit() => 0.62,
            c if (c as u32) >= 0x1100 => 1.0,
            _ => 0.5,
        })
        .sum::<f64>()
        * size
}

/// The text, cut with "…" to fit `width` points.
fn fit(text: &str, width: f64, size: f64) -> String {
    if text_width(text, size) <= width {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        if text_width(&format!("{out}{c}…"), size) > width {
            break;
        }
        out.push(c);
    }
    format!("{}…", out.trim_end())
}

/// At most `limit` characters, cut with "…".
fn short(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let cut: String = text.chars().take(limit - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Text that stays inside a Markdown table cell.
fn cell(text: &str) -> String {
    text.trim().replace('|', "\\|")
}

fn yaml(text: &str) -> String {
    if text.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') && !text.is_empty() {
        text.to_string()
    } else {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[uniffi::export]
impl ProjectStore {
    /// The calendar export: one SVG page per month for the `page` format (the apps make PDF and PNG
    /// from it), or one Markdown text for `grid` and `agenda`.
    pub fn calendar_export(&self, options: CalendarExportOptions) -> Result<Vec<String>, CoreError> {
        let connection = self.connection();
        let active: Vec<Project> = db::projects(&connection, false)?.into_iter().filter(|p| !p.archived).collect();
        let projects: Vec<Project> = if options.project_ids.is_empty() {
            active
        } else {
            for id in &options.project_ids {
                db::project(&connection, id)?;
            }
            active.into_iter().filter(|p| options.project_ids.contains(&p.id)).collect()
        };
        let mut tasks = vec![];
        for project in &projects {
            tasks.extend(db::tasks_in_project(&connection, &project.id)?);
        }
        let entries = crate::time::all(&connection)?;
        let minutes = task_totals(&entries, db::now_millis()).into_iter().map(|(id, t)| (id, t.minutes)).collect();
        drop(connection);
        export(&CalendarSource { projects: &projects, tasks: &tasks, minutes: &minutes }, &options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TBD;

    fn project(id: &str, name: &str, key: &str, color: &str) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            key: key.into(),
            color: color.into(),
            ..ProjectStore::open(":memory:".into()).unwrap().create_project("x".into()).unwrap()
        }
    }

    fn item(project: &str, number: i64, title: &str, due: Option<&str>, status: TaskStatus) -> TaskItem {
        TaskItem {
            id: format!("{project}-{number}"),
            project_id: project.into(),
            lane_id: "l".into(),
            number,
            title: title.into(),
            notes: String::new(),
            status,
            priority: Priority::NoPriority,
            due_date: due.map(str::to_string),
            sort_order: 0,
            created_at: number,
            completed_at: None,
            label_ids: vec![],
            kind: Default::default(),
            cycle_id: None,
            module_id: None,
            archived_at: None,
            estimate_minutes: None,
        }
    }

    fn sample() -> (Vec<Project>, Vec<TaskItem>) {
        let projects = vec![project("w", "Website", "WEB", "teal"), project("h", "Home", "HOME", "orange")];
        let tasks = vec![
            item("w", 9, "Write the About page", Some("2026-12-02"), TaskStatus::Done),
            item("w", 12, "RSS feed | blog", Some("2026-12-07"), TaskStatus::Todo),
            TaskItem {
                priority: Priority::High,
                ..item("h", 6, "Book the plumber", Some("2026-12-08"), TaskStatus::Todo)
            },
            item("h", 2, "Paint the guest room", Some("2027-01-05"), TaskStatus::Todo),
            item("w", 5, "Investigate backups", Some(TBD), TaskStatus::Todo),
            item("h", 3, "Smart thermostat", None, TaskStatus::Todo),
        ];
        (projects, tasks)
    }

    fn options(format: CalendarExportFormat) -> CalendarExportOptions {
        CalendarExportOptions { format, month: "2026-12".into(), today: "2026-12-06".into(), ..Default::default() }
    }

    #[test]
    fn the_grid_is_a_table_per_month() {
        let (projects, tasks) = sample();
        let minutes = HashMap::from([("h-6".to_string(), 95)]);
        let source = CalendarSource { projects: &projects, tasks: &tasks, minutes: &minutes };
        let text = export(
            &source,
            &CalendarExportOptions { show_time: true, undated: true, ..options(CalendarExportFormat::Grid) },
        )
        .unwrap()
        .remove(0);
        assert!(text.starts_with("# December 2026\n\nAll projects · 3 due · 1 done · 1 TBD · 1 undated\n"), "{text}");
        assert!(text.contains("| Mon | Tue | Wed | Thu | Fri | Sat | Sun |\n|---|---|---|---|---|---|---|\n"));
        assert!(text.contains("| *30* | **1** | **2**<br>~~WEB-9 Write the About page~~ |"), "{text}");
        // A bar in a title can't break the table; time logged follows the title.
        assert!(text.contains("**7**<br>WEB-12 RSS feed \\| blog"), "{text}");
        assert!(text.contains("**8**<br>HOME-6 Book the plumber · 1h 35m"), "{text}");
        assert_eq!(text.matches("\n| ").count(), 6, "the header and five weeks");
        assert!(text.contains("## Date TBD\n\n- [ ] WEB-5 Investigate backups · Website\n"));
        assert!(text.contains("## No due date\n\n- [ ] HOME-3 Smart thermostat · Home\n"));

        let two = export(
            &source,
            &CalendarExportOptions {
                months: 2,
                front_matter: true,
                heading_level: 2,
                tbd: false,
                ..options(CalendarExportFormat::Grid)
            },
        )
        .unwrap()
        .remove(0);
        assert!(
            two.starts_with(
                "---\ntype: calendar\nfrom: 2026-12\nto: 2027-01\nprojects: [Website, Home]\nexported: 2026-12-06\n"
            ),
            "{two}"
        );
        assert!(two.contains("## December 2026 – January 2027\n"));
        assert!(two.contains("### December 2026\n") && two.contains("### January 2027\n"));
        assert!(two.contains("**5**<br>HOME-2 Paint the guest room"));
        assert!(!two.contains("Date TBD"));
    }

    #[test]
    fn the_agenda_lists_days_by_week() {
        let (projects, tasks) = sample();
        let minutes = HashMap::new();
        let source = CalendarSource { projects: &projects, tasks: &tasks, minutes: &minutes };
        let text =
            export(&source, &CalendarExportOptions { show_priority: true, ..options(CalendarExportFormat::Agenda) })
                .unwrap()
                .remove(0);
        assert!(
            text.contains(
                "## Week 49 · Tue Dec 1 – Sun Dec 6\n\n**Wed Dec 2**\n- [x] WEB-9 Write the About page · Website\n"
            ),
            "{text}"
        );
        assert!(text.contains("## Week 50 · Mon Dec 7 – Sun Dec 13\n\n**Mon Dec 7**\n- [ ] WEB-12 RSS feed | blog · Website\n\n**Tue Dec 8**\n- [ ] ▲ HOME-6 Book the plumber · Home\n"), "{text}");
        assert!(!text.contains("Week 51"), "weeks with nothing due are left out");

        let one = [projects[1].clone()];
        let source = CalendarSource { projects: &one, tasks: &tasks, minutes: &minutes };
        let text = export(
            &source,
            &CalendarExportOptions {
                empty_days: true,
                show_id: false,
                include_done: false,
                ..options(CalendarExportFormat::Agenda)
            },
        )
        .unwrap()
        .remove(0);
        assert!(text.contains("Home · 1 due · 0 TBD"), "{text}");
        assert!(text.contains("**Sun Dec 6** · today\n- Nothing due\n"), "{text}");
        assert!(text.contains("**Tue Dec 8**\n- [ ] Book the plumber\n"), "one project: no project names");
        assert!(!text.contains("WEB-"));
        assert!(text.contains("## Week 53 · Mon Dec 28 – Thu Dec 31"), "{text}");
    }

    #[test]
    fn the_page_is_an_svg_per_month() {
        let (projects, tasks) = sample();
        let minutes = HashMap::new();
        let source = CalendarSource { projects: &projects, tasks: &tasks, minutes: &minutes };
        let pages =
            export(&source, &CalendarExportOptions { months: 2, undated: true, ..options(CalendarExportFormat::Page) })
                .unwrap();
        assert_eq!(pages.len(), 2);
        let first = &pages[0];
        assert!(first.starts_with(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="297mm" height="210mm" viewBox="0 0 842 595""#
        ));
        assert!(first.ends_with("</svg>"));
        assert!(first.contains(">December <tspan"));
        assert!(first.contains(">WEB-12</tspan> RSS feed | blog</text>"), "{first}");
        assert!(first.contains(r#"text-decoration="line-through">"#), "done items are struck through");
        assert!(first.contains("#30B0C7") && first.contains("#FF9500"), "project colors");
        assert!(first.contains(">DATE TBD · 1</text>") && first.contains(">NO DUE DATE · 1</text>"));
        assert!(first.contains("Exported Sun Dec 6, 2026"));
        assert!(!pages[1].contains("DATE TBD"), "the lists are on the first page");
        assert!(pages[1].contains(">January <tspan"));
        let portrait = export(
            &source,
            &CalendarExportOptions { landscape: false, paper: Paper::Letter, ..options(CalendarExportFormat::Page) },
        )
        .unwrap();
        assert!(portrait[0].contains(r#"width="8.5in" height="11in" viewBox="0 0 612 792""#));
        // Names that look like markup are escaped.
        let odd = [project("o", "R&D <lab>", "RD", "pink")];
        let tasks = [item("o", 1, "Fix <script>", Some("2026-12-09"), TaskStatus::Todo)];
        let source = CalendarSource { projects: &odd, tasks: &tasks, minutes: &minutes };
        let page = export(&source, &options(CalendarExportFormat::Page)).unwrap().remove(0);
        assert!(
            page.contains("Fix &lt;script&gt;") && page.contains("R&amp;D &lt;lab&gt;") && !page.contains("<script>")
        );
    }

    #[test]
    fn long_titles_fit_their_bars() {
        assert_eq!(fit("Short", 100.0, 8.0), "Short");
        let cut = fit("A very long title that will not fit in a small calendar cell at all", 80.0, 7.5);
        assert!(cut.ends_with('…') && text_width(&cut, 7.5) <= 80.0, "{cut}");
        assert!(text_width("日本語", 10.0) > text_width("abc", 10.0));
        assert_eq!(iso_week("2026-12-07"), 50);
        assert_eq!(iso_week("2027-01-01"), 53);
        assert_eq!(iso_week("2026-01-01"), 1);
    }

    #[test]
    fn the_store_exports_projects_or_everything() {
        let store = ProjectStore::open(":memory:".into()).unwrap();
        let web = store.create_project("Website".into()).unwrap();
        let blog = store.create_project("Blog".into()).unwrap();
        for (project, title) in [(&web, "Header"), (&blog, "Post")] {
            let lane = store.lanes(project.id.clone()).unwrap().into_iter().find(|l| l.name == "To Do").unwrap();
            let task = store.create_task(lane.id, title.into(), false).unwrap();
            store.update_task(TaskItem { due_date: Some("2026-12-10".into()), ..task }).unwrap();
        }
        let grid = |ids: Vec<String>| {
            store
                .calendar_export(CalendarExportOptions { project_ids: ids, ..options(CalendarExportFormat::Grid) })
                .unwrap()
                .remove(0)
        };
        let all = grid(vec![]);
        assert!(all.contains("Header") && all.contains("Post") && all.contains("All projects"));
        let one = grid(vec![blog.id.clone()]);
        assert!(one.contains("Post") && !one.contains("Header") && one.contains("Blog · 1 due"));
        assert!(
            store
                .calendar_export(CalendarExportOptions { project_ids: vec!["nope".into()], ..Default::default() })
                .is_err()
        );
        assert!(
            store.calendar_export(CalendarExportOptions { month: "2026-13".into(), ..Default::default() }).is_err()
        );
    }
}
