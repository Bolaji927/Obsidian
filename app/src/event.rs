//! Add to calendar: one work item as an .ics event, made from the app's own copy of the data (so it
//! works offline too) and saved where the person picks, to open in their work calendar.

use openboard_core::{EventOptions, event_file_name, format_minutes, parse_minutes, task_event};

use crate::state::State;
use crate::{App, MainWindow};
use slint::ComponentHandle;

const REMINDERS: [&str; 4] = ["none", "start", "hour", "day"];

impl State {
    /// Opens the sheet for a work item: its due date, all day, its estimate as the length.
    pub fn open_event(&self, ui: &MainWindow, id: &str) {
        let Some(task) = self.find_task(id) else { return };
        let key = self.project(&task.project_id).map(|p| p.key.clone()).unwrap_or_default();
        let due = task.due_date.clone().filter(|d| d.len() == 10 && d != "TBD").unwrap_or_default();
        let app = ui.global::<App>();
        app.set_event_task(task.id.as_str().into());
        app.set_event_title(format!("{key}-{} {}", task.number, task.title).into());
        app.set_event_dated(!due.is_empty());
        app.set_event_day(due.into());
        app.set_event_when(0);
        app.set_event_length(format_minutes(task.estimate_minutes.filter(|m| *m > 0).unwrap_or(60)).into());
        app.set_event_error("".into());
        app.set_event_open(true);
    }

    /// Makes the event from the sheet's choices and saves it as a file.
    pub fn save_event(&self, ui: &MainWindow) {
        let app = ui.global::<App>();
        let Some(task) = self.find_task(&app.get_event_task()) else { return };
        let key = self.project(&task.project_id).map(|p| p.key.clone()).unwrap_or_default();
        let length = app.get_event_length().trim().to_string();
        let minutes = if length.is_empty() {
            0
        } else {
            match parse_minutes(&length) {
                Ok(m) => m,
                Err(_) => {
                    app.set_event_error(format!("'{length}' isn't a length. Use 45m, 1h 30m, or 1:30.").into());
                    return;
                }
            }
        };
        let link = if self.settings.server_url.is_empty() {
            String::new()
        } else {
            format!("{}/#task={key}-{}", self.settings.server_url.trim_end_matches('/'), task.number)
        };
        let options = EventOptions {
            day: app.get_event_day().trim().to_string(),
            all_day: app.get_event_when() == 0,
            start: app.get_event_start().trim().to_string(),
            minutes,
            reminder: REMINDERS[app.get_event_reminder().clamp(0, 3) as usize].to_string(),
            include_id: app.get_event_include_id(),
            link,
            now: 0,
        };
        let text = match task_event(&task, &key, &options) {
            Ok(text) => text,
            Err(error) => {
                app.set_event_error(crate::state::describe(error).into());
                return;
            }
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Calendar event", &["ics"])
            .set_file_name(event_file_name(&task, &key))
            .set_title("Add to calendar")
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, text) {
            Ok(()) => {
                app.set_event_open(false);
                State::toast(ui, format!("Saved {}. Open it to add the event to your calendar.", path.display()));
            }
            Err(error) => app.set_event_error(format!("Can't save {}: {error}", path.display()).into()),
        }
    }
}
