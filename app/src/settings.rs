//! App settings, kept as JSON in `$XDG_CONFIG_HOME/OpenBoard/settings.json` (else `~/.config/…`), in
//! `%APPDATA%\OpenBoard` on Windows, or in the portable `OpenBoard Data` folder (see `paths.rs`).
//! Keys and values match the Mac app's settings where they overlap.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub appearance: String,
    pub accent: String,
    pub card_density: String,
    #[serde(rename = "showTaskID")]
    pub show_task_id: bool,
    pub show_priority: bool,
    pub show_due_date: bool,
    pub show_labels: bool,
    pub show_module: bool,
    pub work_layout: String,
    pub new_task_position: String,
    pub confirm_deletes: bool,
    pub automatic_backups: bool,
    pub last_backup_at: i64,
    pub theme_tint: String,
    pub card_style: String,
    pub page_frame: bool,
    #[serde(rename = "lastProjectID")]
    pub last_project_id: String,
    pub folded_sidebar_sections: Vec<String>,
    pub sidebar_visible: bool,
    /// The OpenBoard server to work on (Settings › Sync); empty means the local data file.
    pub server_url: String,
    /// Its access token. The settings file is readable by you only.
    pub server_token: String,
    /// What the last Markdown export included, to start from next time.
    pub markdown: openboard_core::MarkdownOptions,
    /// The day each reminder last showed, by kind, so it shows once a day.
    pub reminders_shown: std::collections::HashMap<String, String>,
    /// Shortcuts changed in Settings › Shortcuts, by action; the rest keep their defaults.
    pub shortcuts: std::collections::HashMap<String, Vec<String>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            appearance: "system".into(),
            accent: "blue".into(),
            card_density: "comfortable".into(),
            show_task_id: true,
            show_priority: true,
            show_due_date: true,
            show_labels: true,
            show_module: true,
            work_layout: "kanban".into(),
            new_task_position: "bottom".into(),
            confirm_deletes: true,
            automatic_backups: true,
            last_backup_at: 0,
            theme_tint: "window".into(),
            card_style: "glass".into(),
            page_frame: true,
            last_project_id: String::new(),
            folded_sidebar_sections: Vec::new(),
            sidebar_visible: true,
            server_url: String::new(),
            server_token: String::new(),
            markdown: openboard_core::MarkdownOptions::default(),
            reminders_shown: Default::default(),
            shortcuts: Default::default(),
        }
    }
}

pub const ACCENTS: [&str; 9] = ["indigo", "blue", "purple", "pink", "red", "orange", "green", "teal", "gray"];

impl Settings {
    fn path() -> PathBuf {
        crate::paths::settings_file()
    }

    pub fn load() -> Settings {
        std::fs::read_to_string(Self::path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            // Write then rename, so a crash never leaves half a file.
            let temporary = path.with_extension("json.tmp");
            if std::fs::write(&temporary, text).is_ok() {
                // It can hold the server's access token: readable by you only.
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&temporary, &path);
            }
        }
    }

    /// Applies one change from the settings sheet. Returns false for a key it doesn't know.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let on = value == "true";
        match key {
            "appearance" => self.appearance = value.into(),
            "accent" => self.accent = value.into(),
            "cardDensity" => self.card_density = value.into(),
            "showTaskID" => self.show_task_id = on,
            "showPriority" => self.show_priority = on,
            "showDueDate" => self.show_due_date = on,
            "showLabels" => self.show_labels = on,
            "showModule" => self.show_module = on,
            "newTaskPosition" => self.new_task_position = value.into(),
            "automaticBackups" => self.automatic_backups = on,
            "themeTint" => self.theme_tint = value.into(),
            "cardStyle" => self.card_style = value.into(),
            "pageFrame" => self.page_frame = on,
            _ => return false,
        }
        true
    }

    pub fn is_folded(&self, section: &str) -> bool {
        self.folded_sidebar_sections.iter().any(|name| name == section)
    }

    pub fn toggle_fold(&mut self, section: &str) {
        if self.is_folded(section) {
            self.folded_sidebar_sections.retain(|name| name != section);
        } else {
            self.folded_sidebar_sections.push(section.to_string());
        }
    }
}
