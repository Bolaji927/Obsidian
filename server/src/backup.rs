//! A daily JSON export next to the data file, as the desktop app makes. The last 14 are kept.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::Workspace;

const KEPT: usize = 14;

fn folder(store_path: &str) -> PathBuf {
    Path::new(store_path).parent().map(|p| p.join("Backups")).unwrap_or_else(|| PathBuf::from("Backups"))
}

fn backups(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> =
        entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    files
}

pub fn run_if_due(shared: &Workspace) {
    let folder = folder(&shared.store_path);
    let newest = backups(&folder)
        .iter()
        .filter_map(|p| p.metadata().and_then(|m| m.modified()).ok())
        .max()
        .unwrap_or(SystemTime::UNIX_EPOCH);
    if newest.elapsed().unwrap_or_default() < Duration::from_secs(24 * 60 * 60) {
        return;
    }
    let Ok(json) = shared.store.export_json() else {
        return;
    };
    if std::fs::create_dir_all(&folder).is_err() {
        return;
    }
    let seconds = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let path = folder.join(format!("OpenBoard {}.json", stamp(seconds)));
    if std::fs::write(&path, json).is_ok() {
        println!("Backed up to {}", path.display());
        for old in backups(&folder).into_iter().rev().skip(KEPT) {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// `2026-12-05 0930` in UTC, from seconds since 1970 (no date library for one line).
fn stamp(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let minutes = seconds.rem_euclid(86_400) / 60;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!("{year:04}-{month:02}-{day:02} {:02}{:02}", minutes / 60, minutes % 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn stamps() {
        assert_eq!(super::stamp(0), "1970-01-01 0000");
        assert_eq!(super::stamp(1_796_464_800), "2026-12-05 1000");
    }
}
