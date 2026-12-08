//! Where the app keeps its data file, settings, and the offline copy of a server's data.
//!
//! Portable: when an `OpenBoard Data` folder sits next to the executable (the Windows zip ships
//! one), everything is kept in it, so the app runs from any folder or USB stick without installing
//! and leaves nothing behind. Otherwise the platform's usual folders: XDG on Linux, `%APPDATA%` and
//! `%LOCALAPPDATA%` on Windows. `OPENBOARD_STORE` still picks the data file.

use std::path::PathBuf;
use std::sync::OnceLock;

pub const PORTABLE_FOLDER: &str = "OpenBoard Data";

/// The `OpenBoard Data` folder beside the executable, if there is one.
pub fn portable() -> Option<PathBuf> {
    static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            let folder = exe.parent()?.join(PORTABLE_FOLDER);
            folder.is_dir().then_some(folder)
        })
        .clone()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The SQLite data file.
pub fn data_file() -> PathBuf {
    if let Some(path) = std::env::var_os("OPENBOARD_STORE") {
        return path.into();
    }
    match portable() {
        Some(folder) => folder.join("OpenBoard.sqlite"),
        None => openboard_core::cli::default_store_path(),
    }
}

/// `settings.json`.
pub fn settings_file() -> PathBuf {
    if let Some(folder) = portable() {
        return folder.join("settings.json");
    }
    let folder = if cfg!(windows) {
        absolute("APPDATA").unwrap_or_else(|| home().join("AppData/Roaming"))
    } else {
        absolute("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"))
    };
    folder.join("OpenBoard/settings.json")
}

/// The last copy of the server's data, for opening while it can't be reached.
pub fn server_copy_file() -> PathBuf {
    if let Some(folder) = portable() {
        return folder.join("server-copy.json");
    }
    let folder = if cfg!(windows) {
        absolute("LOCALAPPDATA").unwrap_or_else(|| home().join("AppData/Local"))
    } else {
        absolute("XDG_CACHE_HOME").unwrap_or_else(|| home().join(".cache"))
    };
    folder.join("OpenBoard/server-copy.json")
}

/// Opens a folder in the file manager; false if that didn't start.
pub fn reveal(folder: &std::path::Path) -> bool {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(folder).spawn().is_ok()
}

/// Opens a web or mail link in the default app.
pub fn open(link: &str) -> bool {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    command.arg(link).spawn().is_ok()
}
