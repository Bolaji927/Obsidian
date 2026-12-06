//! OpenBoard sync server: one data file, the OpenBoard core over HTTP, and the web app built in.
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

pub struct Shared {
    pub store: Arc<ProjectStore>,
    pub store_path: String,
    pub token: Option<String>,
    /// The login, browser sessions and app tokens (auth.json next to the data file).
    pub accounts: accounts::Accounts,
    /// Read-only links to boards (shares.json next to the data file).
    pub shares: shares::Shares,
    /// Goes up by one for every change, ours or another program's. Pages reload when it moves.
    pub revision: AtomicI64,
    pub changes: watch::Sender<i64>,
}

impl Shared {
    pub fn changed(&self) {
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        self.changes.send_replace(revision);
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
    let store_path = store_path.to_string_lossy().to_string();
    let store = match ProjectStore::open(store_path.clone()) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("openboard-server: can't open {store_path}: {error}");
            std::process::exit(1);
        }
    };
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

    let accounts_path = std::path::Path::new(&store_path).with_file_name("auth.json");
    let accounts = accounts::Accounts::open(accounts_path);
    let shares = shares::Shares::open(std::path::Path::new(&store_path).with_file_name("shares.json"));
    let public = std::env::var("OPENBOARD_PUBLIC").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    if public && token.is_none() && !accounts.has_user() {
        eprintln!(
            "openboard-server: OPENBOARD_PUBLIC is on but there is no OPENBOARD_TOKEN and no login, so anyone \
             on the internet could use it. Set OPENBOARD_TOKEN."
        );
        std::process::exit(1);
    }

    let (changes, _) = watch::channel(0);
    let shared = Arc::new(Shared { store, store_path, token, accounts, shares, revision: AtomicI64::new(0), changes });

    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    runtime.block_on(serve(shared, listen, backups));
}

async fn serve(shared: AppState, listen: SocketAddr, backups: bool) {
    // Writes from other programs on the same data file (the `openboard` command, an agent) bump
    // SQLite's data_version on our connection; turn those into change events too.
    let watcher = shared.clone();
    tokio::spawn(async move {
        let mut last = watcher.store.data_version().unwrap_or(0);
        let mut tick = tokio::time::interval(Duration::from_millis(750));
        loop {
            tick.tick().await;
            let store = watcher.store.clone();
            let version = tokio::task::spawn_blocking(move || store.data_version().unwrap_or(0)).await.unwrap_or(last);
            if version != last {
                last = version;
                watcher.changed();
            }
        }
    });

    reminders::start(shared.clone());

    if backups {
        let backup = shared.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
            loop {
                tick.tick().await;
                let shared = backup.clone();
                let _ = tokio::task::spawn_blocking(move || backup::run_if_due(&shared)).await;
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
        .route("/shares", post(shares::manage))
        .route("/share/{token}", get(shares::data))
        .route("/share/{token}/events", get(shares::events))
        .layer(axum::middleware::from_fn_with_state(shared.clone(), auth::require));

    let app = Router::new()
        .nest("/api", api)
        .route("/healthz", get(|| async { "ok" }))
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
        shared.store_path,
        if shared.accounts.has_user() {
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

Open http://<host>:7420 in a browser. The `openboard` command works on the same data file, and the
web app shows its changes within a second.";
