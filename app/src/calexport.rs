//! The calendar export sheet: the month (or a few) as a printable page saved as PDF or PNG, as a
//! Markdown grid, or as an agenda. The core writes the pages; `print` draws them.

use openboard_core::{CalendarExportFormat, CalendarExportOptions, Paper};
use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};

use crate::state::State;
use crate::{App, MainWindow, MarkdownChoice, MarkdownPick, dates, print};

/// How wide the preview image is drawn, in pixels (sharp on a HiDPI screen).
const PREVIEW_WIDTH: u32 = 1400;

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn choice(key: &str, label: &str, on: bool) -> MarkdownChoice {
    MarkdownChoice { key: key.into(), label: label.into(), on }
}

fn pick(key: &str, label: &str, options: &[(&str, &str)], value: &str) -> MarkdownPick {
    MarkdownPick {
        key: key.into(),
        label: label.into(),
        options: model(options.iter().map(|(_, name)| (*name).into()).collect()),
        values: model(options.iter().map(|(v, _)| (*v).into()).collect()),
        selected: options.iter().position(|(v, _)| *v == value).map_or(-1, |i| i as i32),
    }
}

/// Choices laid out two or three to a row.
fn rows(items: Vec<MarkdownChoice>, per_row: usize) -> ModelRc<ModelRc<MarkdownChoice>> {
    model(items.chunks(per_row).map(|row| model(row.to_vec())).collect())
}

impl State {
    /// Opens the sheet for the calendar on screen: this project's, or every project's.
    pub fn open_calendar_export(&mut self, ui: &MainWindow) {
        let export = &mut self.planner.export;
        export.month = self.planner.month.clone();
        export.project_ids = match &self.destination {
            Some(id) => vec![id.clone()],
            // Keep the projects picked last time on the all-projects calendar, if they still exist.
            None => {
                export.project_ids.iter().filter(|id| self.projects.iter().any(|p| &p.id == *id)).cloned().collect()
            }
        };
        ui.global::<App>().set_calexp_open(true);
    }

    pub fn calexp_pick(&mut self, key: &str, value: &str) {
        let export = &mut self.planner.export;
        match key {
            "format" => self.planner.export_kind = value.to_string(),
            "months" => export.months = value.parse().unwrap_or(1),
            "orientation" => export.landscape = value == "landscape",
            "paper" => export.paper = if value == "letter" { Paper::Letter } else { Paper::A4 },
            _ => {}
        }
    }

    pub fn calexp_choice(&mut self, key: &str, on: bool) {
        if let Some(id) = key.strip_prefix("project:") {
            let all: Vec<String> = self.projects.iter().map(|p| p.id.clone()).collect();
            let mut picked = if self.planner.export.project_ids.is_empty() {
                all.clone()
            } else {
                self.planner.export.project_ids.clone()
            };
            picked.retain(|p| p != id);
            if on {
                picked.push(id.to_string());
            }
            // Every project picked is the same as none: new projects join in.
            let picked: Vec<String> = all.iter().filter(|p| picked.contains(p)).cloned().collect();
            self.planner.export.project_ids = if picked.len() == all.len() { vec![] } else { picked };
            return;
        }
        let export = &mut self.planner.export;
        match key {
            "done" => export.include_done = on,
            "tbd" => export.tbd = on,
            "undated" => export.undated = on,
            "empty_days" => export.empty_days = on,
            "front_matter" => export.front_matter = on,
            "id" => export.show_id = on,
            "project" => export.show_project = on,
            "priority" => export.show_priority = on,
            "time" => export.show_time = on,
            _ => {}
        }
    }

    /// The options as the core takes them, for the format picked.
    fn calexp_options(&self) -> CalendarExportOptions {
        let format = match self.planner.export_kind.as_str() {
            "grid" => CalendarExportFormat::Grid,
            "agenda" => CalendarExportFormat::Agenda,
            _ => CalendarExportFormat::Page,
        };
        CalendarExportOptions { format, today: dates::days_from_today(0), ..self.planner.export.clone() }
    }

    pub fn fill_calendar_export(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        if !app.get_calexp_open() {
            return;
        }
        let kind = self.planner.export_kind.as_str();
        let export = &self.planner.export;
        let page = kind == "pdf" || kind == "png";
        let mut picks = vec![
            pick(
                "format",
                "Format",
                &[("pdf", "PDF"), ("png", "PNG"), ("grid", "Markdown grid"), ("agenda", "Agenda")],
                kind,
            ),
            pick(
                "months",
                "Months",
                &[("1", "1 month"), ("2", "2 months"), ("3", "3 months"), ("6", "6 months")],
                &export.months.to_string(),
            ),
        ];
        if page {
            picks.push(pick(
                "orientation",
                "Page",
                &[("landscape", "Landscape"), ("portrait", "Portrait")],
                if export.landscape { "landscape" } else { "portrait" },
            ));
            picks.push(pick(
                "paper",
                "",
                &[("a4", "A4"), ("letter", "Letter")],
                if export.paper == Paper::Letter { "letter" } else { "a4" },
            ));
        }
        app.set_calexp_picks(model(picks));
        let projects = if self.destination.is_none() {
            let items = self
                .projects
                .iter()
                .map(|p| {
                    let on = export.project_ids.is_empty() || export.project_ids.contains(&p.id);
                    choice(&format!("project:{}", p.id), &p.name, on)
                })
                .collect();
            rows(items, 2)
        } else {
            model(vec![])
        };
        app.set_calexp_project_rows(projects);
        let mut include = vec![
            choice("done", "Done items", export.include_done),
            choice("tbd", "TBD list", export.tbd),
            choice("undated", "No due date list", export.undated),
        ];
        if kind == "agenda" {
            include.push(choice("empty_days", "Days with nothing due", export.empty_days));
        }
        if !page {
            include.push(choice("front_matter", "Front matter (Obsidian)", export.front_matter));
        }
        app.set_calexp_include_rows(rows(include, 2));
        let project_label = if page { "Project color" } else { "Project name" };
        app.set_calexp_show_rows(rows(
            vec![
                choice("id", "ID", export.show_id),
                choice("project", project_label, export.show_project),
                choice("priority", "Priority", export.show_priority),
                choice("time", "Time logged", export.show_time),
            ],
            2,
        ));
        let first = openboard_core::calendar_month(&export.month, "", &[], true).map(|m| m.title).unwrap_or_default();
        app.set_calexp_title(
            format!(
                "Export the calendar · {first}{}",
                if export.months > 1 { format!(" + {}", export.months - 1) } else { String::new() }
            )
            .into(),
        );
        app.set_calexp_save_label(
            match kind {
                "png" => "Save PNG…",
                "grid" | "agenda" => "Save .md…",
                _ => "Save PDF…",
            }
            .into(),
        );
        app.set_calexp_is_text(!page);
        let pages = match self.store.calendar_export(self.calexp_options()) {
            Ok(pages) => pages,
            Err(error) => {
                app.set_calexp_note(error.to_string().into());
                return;
            }
        };
        if page {
            let note = match (kind, pages.len()) {
                ("png", n) if n > 1 => format!("{n} PNG files, one per month"),
                (_, 1) => "1 page".to_string(),
                (_, n) => format!("{n} pages · showing the first"),
            };
            app.set_calexp_note(note.into());
            if let Some(svg) = pages.first() {
                match print::pixmap(svg, PREVIEW_WIDTH) {
                    Ok(pixmap) => {
                        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                            pixmap.data(),
                            pixmap.width(),
                            pixmap.height(),
                        );
                        app.set_calexp_image(Image::from_rgba8_premultiplied(buffer));
                    }
                    Err(error) => app.set_calexp_note(error.into()),
                }
            }
        } else {
            let text = pages.into_iter().next().unwrap_or_default();
            app.set_calexp_note(format!("{} lines", text.lines().count()).into());
            app.set_calexp_text(text.into());
        }
    }

    /// Saves the export where the person picks: one PDF, a PNG per month, or a Markdown file.
    pub fn calexp_save(&self, ui: &MainWindow) {
        let options = self.calexp_options();
        let Some(pages) = State::attempt(ui, self.store.calendar_export(options.clone())) else { return };
        let kind = self.planner.export_kind.as_str();
        let scope = match &self.destination {
            Some(id) => self.project(id).map(|p| p.name.clone()).unwrap_or_default(),
            None => "Calendar".to_string(),
        };
        let scope: String = scope.chars().filter(|c| !r#"\\/:*?"<>|"#.contains(*c)).collect();
        let months = if options.months > 1 {
            format!("{} +{}", options.month, options.months - 1)
        } else {
            options.month.clone()
        };
        let (extension, filter) = match kind {
            "png" => ("png", "PNG image"),
            "grid" | "agenda" => ("md", "Markdown"),
            _ => ("pdf", "PDF"),
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter, &[extension])
            .set_file_name(format!("{} {months}.{extension}", scope.trim()))
            .set_title("Save the calendar")
            .save_file()
        else {
            return;
        };
        let written: Result<String, String> = match kind {
            "png" => {
                let mut files = vec![];
                let mut month = options.month.clone();
                let result = pages.iter().try_for_each(|svg| {
                    let file = if pages.len() == 1 {
                        path.clone()
                    } else {
                        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        path.with_file_name(format!("{stem} {month}.png"))
                    };
                    month = openboard_core::calendar_month(&month, "", &[], true).map(|m| m.next).unwrap_or_default();
                    let png = print::png(svg)?;
                    std::fs::write(&file, png).map_err(|e| e.to_string())?;
                    files.push(file);
                    Ok::<(), String>(())
                });
                result.map(|_| {
                    if files.len() == 1 {
                        files[0].display().to_string()
                    } else {
                        format!(
                            "{} PNG files in {}",
                            files.len(),
                            path.parent().map(|p| p.display().to_string()).unwrap_or_default()
                        )
                    }
                })
            }
            "grid" | "agenda" => {
                std::fs::write(&path, pages.concat()).map(|_| path.display().to_string()).map_err(|e| e.to_string())
            }
            _ => print::pdf(&pages)
                .and_then(|pdf| std::fs::write(&path, pdf).map_err(|e| e.to_string()))
                .map(|_| path.display().to_string()),
        };
        match written {
            Ok(place) => {
                ui.global::<App>().set_calexp_open(false);
                State::toast(ui, format!("Saved to {place}"));
            }
            Err(error) => State::toast(ui, format!("Couldn't save: {error}")),
        }
    }
}
