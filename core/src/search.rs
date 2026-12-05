//! ⌘K search across every active project.
//!
//! The query is split into words. A result matches when every word is found somewhere on it: a task's
//! title, notes, id (`WEB-12`), labels, module, or its project's name and key. At least one word
//! has to hit the task itself, so typing a project name lists the project, not all of its tasks.
//! Matching ignores case for any script, not only ASCII. Results are ranked: an exact id first, then
//! titles that start with a word, then titles that contain it, then labels, modules, and notes. Open
//! work comes before done work, and newer before older.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::db;
use crate::error::CoreError;
use crate::model::{Module, Project, TaskItem, TaskStatus};

#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct SearchResults {
    pub projects: Vec<Project>,
    pub tasks: Vec<TaskItem>,
    pub modules: Vec<Module>,
}

/// Projects and modules are capped at this many each; tasks at the caller's limit.
const MAX_OTHER_RESULTS: usize = 8;

pub(crate) fn search(conn: &Connection, query: &str, limit: u32) -> Result<SearchResults, CoreError> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Ok(SearchResults::default());
    }
    let projects = db::projects(conn, false)?;
    let mut results = SearchResults::default();
    let mut scored_tasks: Vec<(i64, TaskItem)> = Vec::new();

    for project in &projects {
        let project_text = [project.name.to_lowercase(), project.key.to_lowercase()];
        let in_project = |word: &str| project_text.iter().any(|text| text.contains(word));

        if words.iter().all(|word| in_project(word) || project.notes.to_lowercase().contains(word)) {
            results.projects.push(project.clone());
        }

        let labels: HashMap<String, String> =
            db::labels(conn, &project.id)?.into_iter().map(|label| (label.id, label.name.to_lowercase())).collect();
        let modules = db::modules(conn, Some(&project.id))?;
        let module_names: HashMap<&str, String> =
            modules.iter().map(|module| (module.id.as_str(), module.name.to_lowercase())).collect();

        for module in &modules {
            let text = format!("{} {}", module.name.to_lowercase(), module.description.to_lowercase());
            if words.iter().any(|word| text.contains(word.as_str()))
                && words.iter().all(|word| text.contains(word.as_str()) || in_project(word))
            {
                results.modules.push(module.clone());
            }
        }

        for task in db::tasks_in_project(conn, &project.id)? {
            let id = format!("{}-{}", project.key, task.number).to_lowercase();
            let title = task.title.to_lowercase();
            let notes = task.notes.to_lowercase();
            let task_labels: Vec<&str> =
                task.label_ids.iter().filter_map(|id| labels.get(id).map(String::as_str)).collect();
            let module = task.module_id.as_deref().and_then(|id| module_names.get(id)).map(String::as_str);

            let mut score = 0;
            let mut hits_task = false;
            let mut all_found = true;
            for word in &words {
                let word = word.as_str();
                let hit = if id == word {
                    100
                } else if id.starts_with(word) && word.contains('-') {
                    80
                } else if title.starts_with(word) {
                    40
                } else if title.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(word)) {
                    30
                } else if title.contains(word) {
                    20
                } else if task_labels.iter().any(|label| label.contains(word)) {
                    12
                } else if module.is_some_and(|name| name.contains(word)) {
                    10
                } else if notes.contains(word) {
                    6
                } else if in_project(word) {
                    1
                } else {
                    0
                };
                if hit == 0 {
                    all_found = false;
                    break;
                }
                hits_task |= hit > 1;
                score += hit;
            }
            if all_found && hits_task {
                if task.status != TaskStatus::Done {
                    score += 5;
                }
                scored_tasks.push((score, task));
            }
        }
    }

    scored_tasks.sort_by(|(a_score, a), (b_score, b)| {
        // Newer first; tasks made in the same millisecond fall back to their number, which only grows.
        b_score.cmp(a_score).then(b.created_at.cmp(&a.created_at)).then(b.number.cmp(&a.number))
    });
    results.tasks = scored_tasks.into_iter().take(limit as usize).map(|(_, task)| task).collect();
    results.projects.truncate(MAX_OTHER_RESULTS);
    results.modules.truncate(MAX_OTHER_RESULTS);
    Ok(results)
}
