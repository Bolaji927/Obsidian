//! OpenBoard sync server: the OpenBoard core over HTTP, and the web app built in. One data file for
//! the admin, and one for each co-worker's account (`members.rs`), all under one data folder.
//!
//! Every device (the web app in a browser or on a phone, later the desktop app) talks to this server,
//! so they all see the same work items. Open pages get a live event when anything changes, including
//! changes made with the `openboard` command against the same data file.
//!
//! Settings, all optional, as environment variables:
//!   OPENBOARD_STORE     data file (default: the platform's OpenBoard data folder, /data in the image)
//!   OPENBOARD_LISTEN    address to listen on (default 0.0.0.0:7420)
//!   OPENBOARD_TOKEN     the access token: creates the login (user name and password) on the first
//!                       visit, replaces a forgotten password, and works as a bearer token for apps
//!   OPENBOARD_PUBLIC    "1" when the server is on the public internet (Tailscale Funnel): refuses
//!                       to start without OPENBOARD_TOKEN or a login
//!   OPENBOARD_BACKUPS   "0" turns off the daily JSON backup next to the data file

mod accounts;
mod api;
mod assets;
mod auth;
mod backup;
mod mcp;
mod members;
mod oauth;
mod reminders;
mod shares;

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use axum::Router;
use axum::routing::{get, post};
use openboard_core::ProjectStore;
use tokio::sync::watch;

/// One account's data: the admin's (id "") or a co-worker's. Requests see only their own.
pub struct Workspace {
    /// Empty for the admin's.
    pub id: String,
    pub store: Arc<ProjectStore>,
    pub store_path: String,
    /// The login, browser sessions and app tokens (auth.json next to the data file).
    pub accounts: accounts::Accounts,
    /// Read-only links to boards (shares.json next to the data file).
    pub shares: shares::Shares,
    /// Goes up by one for every change, ours or another program's. Pages reload when it moves.
    pub revision: AtomicI64,
    pub changes: watch::Sender<i64>,
    /// SQLite's data_version when last looked at, to notice other programs' writes.
    seen_version: AtomicI64,
}

impl Workspace {
    pub fn open(id: &str, store_path: &std::path::Path) -> Result<Arc<Workspace>, String> {
        let path = store_path.to_string_lossy().to_string();
        let store = ProjectStore::open(path.clone()).map_err(|error| format!("can't open {path}: {error}"))?;
        let (changes, _) = watch::channel(0);
        Ok(Arc::new(Workspace {
            id: id.to_string(),
            seen_version: AtomicI64::new(store.data_version().unwrap_or(0)),
            store,
            accounts: accounts::Accounts::open_for(store_path.with_file_name("auth.json"), id),
            shares: shares::Shares::open(store_path.with_file_name("shares.json")),
            store_path: path,
            revision: AtomicI64::new(0),
            changes,
        }))
    }

    pub fn changed(&self) {
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        self.changes.send_replace(revision);
    }
}

pub type Ws = Arc<Workspace>;

pub struct Shared {
    pub token: Option<String>,
    /// The admin's data, where the server kept it before there were accounts.
    pub owner: Ws,
    /// Co-workers' accounts (members.json and accounts/ in the data folder).
    pub members: members::Members,
    /// Apps registered for OAuth sign-in (claude.ai), and codes waiting to be swapped.
    pub oauth: oauth::OAuth,
}

impl Shared {
    /// The workspace of an account id ("" is the admin's); none for an account turned off.
    pub fn workspace(&self, id: &str) -> Option<Ws> {
        if id.is_empty() {
            return Some(self.owner.clone());
        }
        let member = self.members.get(id)?;
        if member.disabled {
            return None;
        }
        self.members.workspace(id)
    }

    /// The admin's workspace and every co-worker's that is on.
    pub fn all(&self) -> Vec<Ws> {
        let mut all = vec![self.owner.clone()];
        all.extend(self.members.active());
        all
    }

    /// Whether a user name is taken by another account (any case).
    pub fn name_taken(&self, name: &str, except: &str) -> bool {
        let name = name.trim();
        let list = self.members.list.lock().unwrap().clone();
        let mut accounts: Vec<(String, Option<String>)> = vec![(String::new(), self.owner.accounts.name())];
        for member in list.iter().filter(|m| m.joined.is_some()) {
            accounts.push((member.id.clone(), self.members.workspace(&member.id).and_then(|w| w.accounts.name())));
        }
        accounts
            .iter()
            .any(|(id, taken)| id != except && taken.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(name)))
    }
}

pub type AppState = Arc<Shared>;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{}", HELP);
        return;
    }
    if args.iter().any(|a| a == "--healthcheck") {
        // For container health checks, where there is no curl: asks our own /healthz.
        std::process::exit(if healthy() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("openboard-server {}", env!("CARGO_PKG_VERSION"));
        return;
    }

    let store_path = std::env::var("OPENBOARD_STORE")
        .ok()
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(openboard_core::cli::default_store_path);
    if let Some(folder) = store_path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let owner = match Workspace::open("", &store_path) {
        Ok(owner) => owner,
        Err(error) => {
            eprintln!("openboard-server: {error}");
            std::process::exit(1);
        }
    };
    let folder = store_path.parent().unwrap_or(std::path::Path::new(".")).to_path_buf();
    let members = members::Members::open(&folder);
    let oauth = oauth::OAuth::open(&folder);
    let token = std::env::var("OPENBOARD_TOKEN").ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let listen: SocketAddr = std::env::var("OPENBOARD_LISTEN")
        .ok()
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| "0.0.0.0:7420".into())
        .parse()
        .unwrap_or_else(|error| {
            eprintln!("openboard-server: OPENBOARD_LISTEN: {error}");
            std::process::exit(1);
        });
    let backups = std::env::var("OPENBOARD_BACKUPS").map(|v| v != "0").unwrap_or(true);

    let public = std::env::var("OPENBOARD_PUBLIC").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if public && token.is_none() && !owner.accounts.has_user() {
        eprintln!(
            "openboard-server: OPENBOARD_PUBLIC is on but there is no OPENBOARD_TOKEN and no login, so anyone \
             on the internet could use it. Set OPENBOARD_TOKEN."
        );
        std::process::exit(1);
    }

    let shared = Arc::new(Shared { token, owner, members, oauth });

    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(serve(shared, listen, backups));
}

async fn serve(shared: AppState, listen: SocketAddr, backups: bool) {
    // Writes from other programs on the same data file (the `openboard` command, an agent) bump
    // SQLite's data_version on our connection; turn those into change events too.
    let watcher = shared.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(750));
        loop {
            tick.tick().await;
            let all = watcher.all();
            let _ = tokio::task::spawn_blocking(move || {
                for workspace in all {
                    let version = workspace.store.data_version().unwrap_or(0);
                    if workspace.seen_version.swap(version, Ordering::SeqCst) != version {
                        workspace.changed();
                    }
                }
            })
            .await;
        }
    });

    reminders::start(shared.clone());

    if backups {
        let backup = shared.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                tick.tick().await;
                let all = backup.all();
                let _ = tokio::task::spawn_blocking(move || all.iter().for_each(|w| backup::run_if_due(w))).await;
            }
        });
    }

    let api = Router::new()
        .route("/state", get(api::state))
        .route("/call", post(api::call))
        .route("/events", get(api::events))
        .route("/export", get(api::export))
        .route("/mcp", post(mcp::post).get(mcp::get))
        .route("/session", get(auth::session))
        .route("/login", post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/setup", post(auth::setup))
        .route("/account", post(auth::account))
        .route("/invite", post(auth::invite))
        .route("/oauth/client", get(oauth::client_info))
        .route("/oauth/approve", post(oauth::approve))
        .route("/shares", post(shares::manage))
        .route("/share/{token}", get(shares::data))
        .route("/share/{token}/events", get(shares::events))
        .layer(axum::middleware::from_fn_with_state(shared.clone(), auth::require));

    let app = Router::new()
        .nest("/api", api)
        .route("/healthz", get(|| async { "ok" }))
        .route("/.well-known/oauth-protected-resource", get(oauth::protected_resource))
        .route("/.well-known/oauth-protected-resource/api/mcp", get(oauth::protected_resource))
        .route("/.well-known/oauth-authorization-server", get(oauth::authorization_server))
        .route("/.well-known/oauth-authorization-server/api/mcp", get(oauth::authorization_server))
        .route("/.well-known/openid-configuration", get(oauth::authorization_server))
        .route("/oauth/authorize", get(oauth::authorize_page))
        .route("/oauth/register", post(oauth::register))
        .route("/oauth/token", post(oauth::token))
        .route("/share/{token}", get(shares::page))
        .fallback(get(assets::serve))
        .with_state(shared.clone());

    let listener = match tokio::net::TcpListener::bind(listen).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("openboard-server: can't listen on {listen}: {error}");
            std::process::exit(1);
        }
    };
    println!(
        "OpenBoard server on http://{listen} — data: {} — {}",
        shared.owner.store_path,
        if shared.owner.accounts.has_user() {
            "sign-in required"
        } else if shared.token.is_some() {
            "token required (open it in a browser to create your login)"
        } else {
            "no token (anyone who can reach it can use it)"
        }
    );
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown())
        .await
        .unwrap();
}

fn healthy() -> bool {
    use std::io::{Read, Write};
    let listen =
        std::env::var("OPENBOARD_LISTEN").ok().filter(|a| !a.is_empty()).unwrap_or_else(|| "0.0.0.0:7420".into());
    let port = listen.rsplit(':').next().unwrap_or("7420");
    let Ok(mut stream) = std::net::TcpStream::connect(format!("127.0.0.1:{port}")) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    if stream.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n").is_err() {
        return false;
    }
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    answer.starts_with("HTTP/1.1 200") || answer.starts_with("HTTP/1.0 200")
}

async fn shutdown() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term.recv() => {},
    }
}

const HELP: &str = "openboard-server: OpenBoard over HTTP, with the web app built in.

Usage: openboard-server

Environment:
  OPENBOARD_STORE     data file (default: ~/.local/share/OpenBoard/OpenBoard.sqlite)
  OPENBOARD_LISTEN    address and port (default 0.0.0.0:7420)
  OPENBOARD_TOKEN     access token: create your login with it on the first visit, reset a forgotten
                      password with it, or send it as a bearer token from apps and agents
  OPENBOARD_PUBLIC    1 when it's on the public internet: refuses to start without a token or login
  OPENBOARD_BACKUPS   0 turns off the daily JSON backup in <data folder>/Backups

Co-workers get their own accounts, each with its own data, by invite from the admin (Settings ›
Security › Accounts); theirs live in <data folder>/accounts/.

Open http://<host>:7420 in a browser. The `openboard` command works on the same data file, and the
web app shows its changes within a second.";
