//! Daily JSON exports next to the data file, so a bad import or a slip of the mouse can be undone.

use std::path::PathBuf;

use crate::dates;
use crate::state::State;

pub const KEPT: usize = 14;

pub fn folder(store_path: &str) -> PathBuf {
    PathBuf::from(store_path).parent().map(|p| p.join("Backups")).unwrap_or_else(|| PathBuf::from("Backups"))
}

/// Backs up when automatic backups are on and the last one is a day old.
pub fn run_if_due(state: &mut State) {
    if state.settings.automatic_backups && dates::now_seconds() - state.settings.last_backup_at >= 24 * 60 * 60 {
        back_up(state);
    }
}

pub fn back_up(state: &mut State) -> bool {
    let Ok(json) = state.store.export_json() else { return false };
    let folder = folder(&state.store_path);
    if std::fs::create_dir_all(&folder).is_err() {
        return false;
    }
    let path = folder.join(format!("OpenBoard {}.json", dates::backup_stamp()));
    if std::fs::write(&path, json).is_err() {
        return false;
    }
    state.settings.last_backup_at = dates::now_seconds();
    state.settings.save();
    prune(&folder);
    true
}

fn prune(folder: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut backups: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    backups.sort();
    backups.reverse();
    for old in backups.into_iter().skip(KEPT) {
        let _ = std::fs::remove_file(old);
    }
}
