//! Read-only links to one board, for people without a login.
//!
//! A link shows one project's lanes and the titles of its open work items (done ones too, as counts
//! and titles), and only the extra fields you tick when you make it: ids, type, priority, labels,
//! module, due date. Notes, history, archived items and other projects never leave the server; the
//! board is trimmed here, not in the browser. Links can expire and can be turned off one by one.
//! They live in shares.json next to the data file, not in the data or its exports.
//!
//! GET  /share/<token>               the viewer page (share.html)
//! GET  /api/share/<token>           the trimmed board
//! GET  /api/share/<token>/events    `revision` whenever anything changed, for live updates
//! POST /api/shares                  make, change, list and turn off links (signed in)

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Mutex;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use openboard_core::{ProjectStore, TaskStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::WatchStream;

use crate::AppState;
use crate::accounts::{hex, now, random_bytes, write_private};
use crate::auth::Who;

/// The fields a link can show besides titles and lanes.
pub const FIELDS: [&str; 6] = ["ids", "kind", "priority", "labels", "module", "due"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Share {
    pub token: String,
    pub project_id: String,
    /// Who it's for, so you know which to turn off. Shown only to you.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub fields: Vec<String>,
    /// Done items, which can be many; off shows only their count.
    #[serde(default = "yes")]
    pub done: bool,
    pub created: i64,
    #[serde(default)]
    pub expires: Option<i64>,
    #[serde(default)]
    pub viewed: Option<i64>,
}

fn yes() -> bool {
    true
}

impl Share {
    pub fn live(&self, time: i64) -> bool {
        self.expires.is_none_or(|expires| time < expires)
    }
    fn shows(&self, field: &str) -> bool {
        self.fields.iter().any(|f| f == field)
    }
}

pub struct Shares {
    path: PathBuf,
    pub list: Mutex<Vec<Share>>,
}

impl Shares {
    pub fn open(path: PathBuf) -> Shares {
        let list =
            std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Shares { path, list: Mutex::new(list) }
    }

    pub fn save(&self, list: &[Share]) {
        if let Ok(text) = serde_json::to_string_pretty(list) {
            write_private(&self.path, &text);
        }
    }

    /// The live link with this token. Records when it was last opened (at most hourly).
    pub fn find(&self, token: &str) -> Option<Share> {
        let mut list = self.list.lock().unwrap();
        let time = now();
        let share = list.iter_mut().find(|s| crate::accounts::equal(&s.token, token))?;
        if !share.live(time) {
            return None;
        }
        let found = share.clone();
        if share.viewed.is_none_or(|v| time - v > 3600) {
            share.viewed = Some(time);
            self.save(&list);
        }
        Some(found)
    }
}

/// What a link shows: the board trimmed to the link's fields. Nothing else is read into it.
pub fn view(store: &ProjectStore, share: &Share) -> Result<Value, String> {
    let project = store
        .projects(false)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|p| p.id == share.project_id)
        .ok_or("This board isn't there any more.")?;
    let lanes = store.lanes(project.id.clone()).map_err(|e| e.to_string())?;
    let tasks = store.tasks(project.id.clone()).map_err(|e| e.to_string())?;
    let labels =
        if share.shows("labels") { store.labels(project.id.clone()).map_err(|e| e.to_string())? } else { vec![] };
    let modules =
        if share.shows("module") { store.modules(project.id.clone()).map_err(|e| e.to_string())? } else { vec![] };
    let lanes: Vec<Value> = lanes
        .iter()
        .map(|lane| {
            let mut items: Vec<_> = tasks.iter().filter(|t| t.lane_id == lane.id && t.archived_at.is_none()).collect();
            items.sort_by_key(|t| t.sort_order);
            let count = items.len();
            let hidden = lane.status == TaskStatus::Done && !share.done;
            let items: Vec<Value> = if hidden {
                vec![]
            } else {
                items.iter().map(|t| item(share, &project.key, t, &labels, &modules)).collect()
            };
            json!({ "name": lane.name, "status": lane.status, "count": count, "items": items })
        })
        .collect();
    let total = tasks.iter().filter(|t| t.archived_at.is_none()).count();
    let done = tasks.iter().filter(|t| t.archived_at.is_none() && t.status == TaskStatus::Done).count();
    Ok(json!({
        "project": {
            "name": project.name,
            "icon": project.icon,
            "color": project.color,
            "theme_colors": project.theme_colors,
        },
        "lanes": lanes,
        "total": total,
        "done": done,
        "expires": share.expires,
    }))
}

fn item(
    share: &Share,
    key: &str,
    task: &openboard_core::TaskItem,
    labels: &[openboard_core::TaskLabel],
    modules: &[openboard_core::Module],
) -> Value {
    let mut value = json!({ "title": task.title, "done": task.status == TaskStatus::Done });
    if share.shows("ids") {
        value["id"] = json!(format!("{key}-{}", task.number));
    }
    if share.shows("kind") {
        value["kind"] = json!(task.kind);
    }
    if share.shows("priority") {
        value["priority"] = json!(task.priority);
    }
    if share.shows("due") {
        value["due"] = json!(task.due_date);
    }
    if share.shows("labels") {
        value["labels"] = task
            .label_ids
            .iter()
            .filter_map(|id| labels.iter().find(|l| &l.id == id))
            .map(|l| json!({ "name": l.name, "color": l.color }))
            .collect();
    }
    if share.shows("module") {
        value["module"] =
            json!(task.module_id.as_ref().and_then(|id| modules.iter().find(|m| &m.id == id)).map(|m| &m.name));
    }
    value
}

fn gone() -> Response {
    let mut response =
        (StatusCode::NOT_FOUND, Json(json!({ "error": "This link has expired or was turned off." }))).into_response();
    response.headers_mut().insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    response
}

fn private(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The workspace holding a share link, and the link: links are found in every account's.
fn find(state: &AppState, token: &str) -> Option<(crate::Ws, Share)> {
    state.all().into_iter().find_map(|w| w.shares.find(token).map(|s| (w, s)))
}

pub async fn data(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Some((state, share)) = find(&state, &token) else { return gone() };
    let store = state.store.clone();
    match tokio::task::spawn_blocking(move || view(&store, &share)).await {
        Ok(Ok(board)) => private(Json(board).into_response()),
        _ => gone(),
    }
}

pub async fn events(State(state): State<AppState>, Path(token): Path<String>) -> Response {
    let Some((state, _)) = find(&state, &token) else { return gone() };
    let stream = WatchStream::new(state.changes.subscribe())
        .map(|revision| Ok::<_, Infallible>(Event::default().event("revision").data(revision.to_string())));
    private(Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(20))).into_response())
}

/// The viewer page. An unknown or expired token still gets the page, which says so.
pub async fn page() -> Response {
    let asset = crate::assets::find("share.html").expect("share.html is built in");
    let mut response = ([(header::CONTENT_TYPE, asset.mime)], asset.bytes).into_response();
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'",
        ),
    );
    response.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    private(response)
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Make, change, list and turn off links. Not with an app token: an agent can't publish your board.
pub async fn manage(
    axum::Extension(state): axum::Extension<crate::Ws>,
    axum::Extension(who): axum::Extension<Who>,
    Json(body): Json<Value>,
) -> Response {
    if matches!(who, Who::App(..)) {
        return refuse(StatusCode::FORBIDDEN, "App tokens can't make share links. Use the web app.");
    }
    let op = body.get("op").and_then(Value::as_str).unwrap_or("");
    let project_id = body.get("project_id").and_then(Value::as_str).unwrap_or("").to_string();
    let token = body.get("token").and_then(Value::as_str).unwrap_or("").to_string();
    let fields: Vec<String> = body
        .get("fields")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).filter(|f| FIELDS.contains(f)).map(str::to_string).collect())
        .unwrap_or_default();
    let name: String = body.get("name").and_then(Value::as_str).unwrap_or("").trim().chars().take(80).collect();
    let done = body.get("done").and_then(Value::as_bool).unwrap_or(true);
    // Days from now, or none for a link that doesn't expire.
    let expires = body.get("days").and_then(Value::as_f64).filter(|d| *d > 0.0).map(|d| now() + (d * 86_400.0) as i64);
    let shares = &state.shares;
    match op {
        "list" => {
            let time = now();
            let list = shares.list.lock().unwrap();
            let list: Vec<Value> = list
                .iter()
                .filter(|s| project_id.is_empty() || s.project_id == project_id)
                .map(|s| {
                    let mut value = json!(s);
                    value["live"] = json!(s.live(time));
                    value
                })
                .collect();
            Json(json!({ "shares": list, "fields": FIELDS })).into_response()
        }
        "create" => {
            let exists = {
                let store = state.store.clone();
                let id = project_id.clone();
                tokio::task::spawn_blocking(move || {
                    store.projects(false).map(|p| p.iter().any(|p| p.id == id)).unwrap_or(false)
                })
                .await
                .unwrap_or(false)
            };
            if !exists {
                return refuse(StatusCode::NOT_FOUND, "There's no such project.");
            }
            let share = Share {
                token: hex(&random_bytes::<18>()),
                project_id,
                name,
                fields,
                done,
                created: now(),
                expires,
                viewed: None,
            };
            let mut list = shares.list.lock().unwrap();
            list.push(share.clone());
            shares.save(&list);
            Json(json!(share)).into_response()
        }
        "update" => {
            let mut list = shares.list.lock().unwrap();
            let Some(share) = list.iter_mut().find(|s| s.token == token) else {
                return refuse(StatusCode::NOT_FOUND, "There's no such link.");
            };
            share.name = name;
            share.fields = fields;
            share.done = done;
            if body.get("days").is_some() {
                share.expires = expires;
            }
            let share = share.clone();
            shares.save(&list);
            Json(json!(share)).into_response()
        }
        "revoke" => {
            let mut list = shares.list.lock().unwrap();
            list.retain(|s| s.token != token);
            shares.save(&list);
            Json(json!({ "ok": true })).into_response()
        }
        other => refuse(StatusCode::BAD_REQUEST, &format!("Unknown action '{other}'.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn share(project_id: &str, fields: &[&str]) -> Share {
        Share {
            token: "t".into(),
            project_id: project_id.into(),
            name: String::new(),
            fields: fields.iter().map(|f| f.to_string()).collect(),
            done: true,
            created: 0,
            expires: None,
            viewed: None,
        }
    }

    fn store() -> (std::sync::Arc<ProjectStore>, String, PathBuf) {
        let dir = std::env::temp_dir().join(format!("openboard-share-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let store = ProjectStore::open(dir.join("s.sqlite").to_string_lossy().to_string()).unwrap();
        let project = store.create_project("Website".into()).unwrap();
        (store, project.id, dir)
    }

    #[test]
    fn a_link_shows_titles_and_lanes_and_nothing_private() {
        let (store, id, dir) = store();
        let lane = store.lanes(id.clone()).unwrap().into_iter().find(|l| l.status == TaskStatus::Todo).unwrap();
        let mut task = store.create_task(lane.id.clone(), "Header".into(), false).unwrap();
        task.notes = "secret notes".into();
        let task = store.update_task(task).unwrap();
        let other = store.create_task(lane.id.clone(), "Old idea".into(), false).unwrap();
        store.archive_task(other.id.clone()).unwrap();
        let key = store.projects(false).unwrap()[0].key.clone();
        let board = view(&store, &share(&id, &[])).unwrap();
        let text = board.to_string();
        assert!(text.contains("Header"));
        assert!(!text.contains("secret notes"), "notes never leave the server");
        assert!(!text.contains("Old idea"), "archived items aren't shown");
        assert!(!text.contains(&task.id), "no internal ids");
        assert!(!text.contains(&format!("{key}-")), "ids only when ticked");
        assert!(!text.contains("priority"));
        assert_eq!(board["total"], 1);
        let with_ids = view(&store, &share(&id, &["ids", "priority"])).unwrap().to_string();
        assert!(with_ids.contains(&format!("{key}-1")) && with_ids.contains("priority"));
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn links_expire_and_survive_a_restart() {
        let mut s = share("p", &[]);
        assert!(s.live(100));
        s.expires = Some(50);
        assert!(!s.live(100));
        let dir = std::env::temp_dir().join(format!("openboard-shares-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let shares = Shares::open(dir.join("shares.json"));
        let mut live = share("p", &["ids"]);
        live.token = "abc".into();
        shares.list.lock().unwrap().extend([s, live.clone()]);
        shares.save(&shares.list.lock().unwrap());
        let again = Shares::open(dir.join("shares.json"));
        assert!(again.find("t").is_none(), "expired");
        assert_eq!(again.find("abc").map(|s| s.fields), Some(vec!["ids".to_string()]));
        assert!(again.find("nope").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
