//! Who may use the server.
//!
//! - A browser signs in with your user name and password (and a code from your authenticator app,
//!   if two-step sign-in is on) and gets a session cookie that lasts 30 days from its last use.
//! - The desktop apps, scripts and agents send `Authorization: Bearer <token>`: an app token made in
//!   Settings › Access (revocable one by one), or the access token set as OPENBOARD_TOKEN.
//! - OPENBOARD_TOKEN is also the key that creates the login the first time and replaces a forgotten
//!   password. Until a login exists the web app signs in with it, as before.
//! - With no token and no login the server trusts its network (a private tailnet) and asks nothing.
//!   OPENBOARD_PUBLIC refuses to start like that.

use std::net::SocketAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::AppState;
use crate::accounts::{self, MIN_PASSWORD, SESSION_DAYS, check_password, equal, now};

const SESSION_COOKIE: &str = "openboard_session";
/// The cookie of the earlier sign-in with the access token, still honoured until a login exists.
const TOKEN_COOKIE: &str = "openboard_token";

/// How a request is signed in.
#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    /// No token and no login: a trusted network.
    Open,
    /// The OPENBOARD_TOKEN, as a bearer token (or, before a login exists, the old cookie).
    Master,
    /// A browser's session (its hash).
    Session(String),
    /// An app token (its id).
    App(String),
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim().to_string())
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then(|| value.to_string())
    })
}

pub fn who(state: &AppState, headers: &HeaderMap) -> Option<Who> {
    if let Some(value) = bearer(headers) {
        if state.token.as_deref().is_some_and(|token| equal(&value, token)) {
            return Some(Who::Master);
        }
        return state.accounts.app_token(&value).map(Who::App);
    }
    if let Some(secret) = cookie(headers, SESSION_COOKIE)
        && let Some(hash) = state.accounts.session(&secret)
    {
        return Some(Who::Session(hash));
    }
    let has_user = state.accounts.has_user();
    if !has_user
        && let (Some(token), Some(value)) = (&state.token, cookie(headers, TOKEN_COOKIE))
        && equal(&value, token)
    {
        return Some(Who::Master);
    }
    (state.token.is_none() && !has_user).then_some(Who::Open)
}

/// The caller's address, for locking out guessing: the first X-Forwarded-For entry (set by Tailscale
/// Serve and other proxies), else the connection's, unless that is this machine (a proxy we can't
/// see past), when it's unknown.
fn address(headers: &HeaderMap, peer: SocketAddr) -> Option<String> {
    if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        && let Some(first) = forwarded.split(',').next().map(str::trim).filter(|s| !s.is_empty())
    {
        return Some(first.to_string());
    }
    (!peer.ip().is_loopback()).then(|| peer.ip().to_string())
}

pub async fn require(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let open = matches!(request.uri().path(), "/session" | "/login" | "/logout" | "/setup")
        || request.uri().path().starts_with("/share/");
    if open {
        return next.run(request).await;
    }
    match who(&state, request.headers()) {
        Some(who) => {
            request.extensions_mut().insert(who);
            next.run(request).await
        }
        None => (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Sign in first." }))).into_response(),
    }
}

fn session_cookie(value: &str, max_age: i64, headers: &HeaderMap) -> HeaderValue {
    // Secure over HTTPS (Tailscale Serve and Funnel, a reverse proxy), so plain HTTP on a home
    // network still works.
    let https = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v == "https")
        || headers.get(header::HOST).and_then(|v| v.to_str().ok()).is_some_and(|h| h.ends_with(".ts.net"));
    let secure = if https { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{SESSION_COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}"
    ))
    .unwrap()
}

fn signed_in_response(state: &AppState, headers: &HeaderMap) -> Response {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let secret = state.accounts.start_session(accounts::device(agent));
    let mut response = Json(json!({ "signed_in": true })).into_response();
    response.headers_mut().insert(header::SET_COOKIE, session_cookie(&secret, SESSION_DAYS * 86_400, headers));
    response
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub async fn session(State(state): State<AppState>, headers: HeaderMap) -> Json<Value> {
    let who = who(&state, &headers);
    let user = state.accounts.data.lock().unwrap().user.clone();
    Json(json!({
        "signed_in": who.is_some(),
        "has_login": user.is_some(),
        // The first visit, before there is a login: create it with the access token.
        "setup_needed": user.is_none() && state.token.is_some(),
        "token_required": state.token.is_some() || user.is_some(),
        "user": who.is_some().then(|| user.as_ref().map(|u| u.name.clone())).flatten(),
        "two_step": who.is_some() && user.as_ref().is_some_and(|u| u.totp.is_some()),
        "via": match who { Some(Who::Session(_)) => "session", Some(Who::Master) => "token", Some(Who::App(_)) => "app", Some(Who::Open) => "open", None => "" },
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

fn valid_login(name: &str, password: &str) -> Result<(), &'static str> {
    if name.trim().is_empty() || name.trim().chars().count() > 64 {
        return Err("Choose a user name (up to 64 characters).");
    }
    if password.chars().count() < MIN_PASSWORD {
        return Err("Use a password of at least 10 characters.");
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Setup {
    #[serde(default)]
    token: String,
    name: String,
    password: String,
}

/// Creates the login: the first time with the access token, or later with the access token again to
/// replace a forgotten password (which signs out every browser).
pub async fn setup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(setup): Json<Setup>,
) -> Response {
    let address = address(&headers, peer);
    if let Some(minutes) = address.as_deref().and_then(|a| state.accounts.limiter.locked(a)) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, &format!("Too many tries. Try again in {minutes} minutes."));
    }
    let trusted = who(&state, &headers) == Some(Who::Open);
    let token_ok = state.token.as_deref().is_some_and(|token| equal(setup.token.trim(), token));
    if !trusted && !token_ok {
        tokio::time::sleep(state.accounts.limiter.failed(address.as_deref())).await;
        return refuse(StatusCode::UNAUTHORIZED, "That access token isn't right.");
    }
    if let Err(message) = valid_login(&setup.name, &setup.password) {
        return refuse(StatusCode::BAD_REQUEST, message);
    }
    let password = setup.password.clone();
    let hash = tokio::task::spawn_blocking(move || accounts::hash_password(&password)).await.unwrap();
    {
        let mut data = state.accounts.data.lock().unwrap();
        let totp = data.user.as_ref().and_then(|u| u.totp.clone());
        data.user = Some(accounts::User { name: setup.name.trim().to_string(), password: hash, totp, totp_step: 0 });
        data.sessions.clear();
        state.accounts.save(&data);
    }
    state.accounts.limiter.succeeded(address.as_deref());
    signed_in_response(&state, &headers)
}

#[derive(Deserialize)]
pub struct Login {
    #[serde(default)]
    name: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    code: String,
    /// The access token, before a login exists.
    #[serde(default)]
    token: String,
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(login): Json<Login>,
) -> Response {
    let address = address(&headers, peer);
    if let Some(minutes) = address.as_deref().and_then(|a| state.accounts.limiter.locked(a)) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, &format!("Too many tries. Try again in {minutes} minutes."));
    }
    let user = state.accounts.data.lock().unwrap().user.clone();
    let Some(user) = user else {
        // No login yet: the access token signs in, as before.
        return match &state.token {
            None => Json(json!({ "signed_in": true })).into_response(),
            Some(token) if equal(login.token.trim(), token) => signed_in_response(&state, &headers),
            Some(_) => {
                tokio::time::sleep(state.accounts.limiter.failed(address.as_deref())).await;
                refuse(StatusCode::UNAUTHORIZED, "That access token isn't right.")
            }
        };
    };
    let name_ok = login.name.trim().eq_ignore_ascii_case(&user.name);
    let (password, hash) = (login.password.clone(), user.password.clone());
    // A wrong name is checked against a stand-in hash, so it takes as long as a wrong password.
    let password_ok = tokio::task::spawn_blocking(move || {
        check_password(&password, if name_ok { &hash } else { accounts::dummy_hash() })
    })
    .await
    .unwrap_or(false);
    if !(name_ok && password_ok) {
        tokio::time::sleep(state.accounts.limiter.failed(address.as_deref())).await;
        return refuse(StatusCode::UNAUTHORIZED, "That user name and password don't match.");
    }
    if let Some(secret) = &user.totp {
        if login.code.trim().is_empty() {
            return (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "need_code": true, "error": "Enter the code from your authenticator app." })),
            )
                .into_response();
        }
        match accounts::totp_step(secret, &login.code, now()) {
            Some(step) if step > user.totp_step => {
                let mut data = state.accounts.data.lock().unwrap();
                if let Some(user) = data.user.as_mut() {
                    user.totp_step = step;
                }
                state.accounts.save(&data);
            }
            _ => {
                tokio::time::sleep(state.accounts.limiter.failed(address.as_deref())).await;
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "need_code": true, "error": "That code isn't right." })),
                )
                    .into_response();
            }
        }
    }
    state.accounts.limiter.succeeded(address.as_deref());
    signed_in_response(&state, &headers)
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(Who::Session(hash)) = who(&state, &headers) {
        state.accounts.end_session(&hash);
    }
    let mut response = Json(json!({ "signed_in": false })).into_response();
    response.headers_mut().insert(header::SET_COOKIE, session_cookie("", 0, &headers));
    let old = format!("{TOKEN_COOKIE}=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict");
    response.headers_mut().append(header::SET_COOKIE, HeaderValue::from_str(&old).unwrap());
    response
}

/// Settings › Access: the login, two-step sign-in, signed-in browsers, and app tokens. A browser
/// session or the access token may change these; an app token may not (an agent can't make itself
/// more tokens or change your password).
pub async fn account(
    State(state): State<AppState>,
    axum::Extension(who): axum::Extension<Who>,
    Json(body): Json<Value>,
) -> Response {
    if matches!(who, Who::App(_)) {
        return refuse(StatusCode::FORBIDDEN, "App tokens can't change the login. Use the web app.");
    }
    let op = body.get("op").and_then(Value::as_str).unwrap_or("").to_string();
    let text = |key: &str| body.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let current = match &who {
        Who::Session(hash) => Some(hash.clone()),
        _ => None,
    };
    let accounts = &state.accounts;
    let user = accounts.data.lock().unwrap().user.clone();
    if user.is_none() && op != "summary" {
        return refuse(StatusCode::BAD_REQUEST, "Create a login first.");
    }
    // Changing the password or turning two-step sign-in off needs the current password.
    let password_ok = |given: String| {
        let hash = user.as_ref().map(|u| u.password.clone()).unwrap_or_default();
        tokio::task::spawn_blocking(move || check_password(&given, &hash))
    };
    match op.as_str() {
        "summary" => {
            let data = accounts.data.lock().unwrap();
            Json(json!({
                "name": data.user.as_ref().map(|u| u.name.clone()),
                "two_step": data.user.as_ref().is_some_and(|u| u.totp.is_some()),
                "sessions": data.sessions.iter().filter(|s| now() - s.seen < SESSION_DAYS * 86_400).map(|s| json!({
                    "id": &s.hash[..12], "device": s.device, "created": s.created, "seen": s.seen,
                    "current": current.as_deref() == Some(s.hash.as_str()),
                })).collect::<Vec<_>>(),
                "tokens": data.tokens.iter().map(|t| json!({ "id": t.id, "name": t.name, "created": t.created, "used": t.used })).collect::<Vec<_>>(),
                "server_token": state.token.is_some(),
            }))
            .into_response()
        }
        "change_password" => {
            if !password_ok(text("current")).await.unwrap_or(false) {
                return refuse(StatusCode::UNAUTHORIZED, "Your current password isn't right.");
            }
            let new = text("new");
            if let Err(message) = valid_login(&user.as_ref().unwrap().name, &new) {
                return refuse(StatusCode::BAD_REQUEST, message);
            }
            let hash = tokio::task::spawn_blocking(move || accounts::hash_password(&new)).await.unwrap();
            let mut data = accounts.data.lock().unwrap();
            data.user.as_mut().unwrap().password = hash;
            // Everyone else out: a changed password usually means a worry.
            data.sessions.retain(|s| current.as_deref() == Some(s.hash.as_str()));
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        "rename" => {
            let name = text("name");
            if name.trim().is_empty() || name.trim().chars().count() > 64 {
                return refuse(StatusCode::BAD_REQUEST, "Choose a user name (up to 64 characters).");
            }
            let mut data = accounts.data.lock().unwrap();
            data.user.as_mut().unwrap().name = name.trim().to_string();
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        "two_step_start" => {
            let secret = accounts::base32(&accounts::random_bytes::<20>());
            let uri = accounts::totp_uri(&secret, &user.as_ref().unwrap().name);
            *accounts.pending_totp.lock().unwrap() = Some(secret.clone());
            Json(json!({ "secret": secret, "uri": uri, "qr": accounts::qr_svg(&uri) })).into_response()
        }
        "two_step_confirm" => {
            let Some(secret) = accounts.pending_totp.lock().unwrap().clone() else {
                return refuse(StatusCode::BAD_REQUEST, "Start setting up two-step sign-in again.");
            };
            let Some(step) = accounts::totp_step(&secret, &text("code"), now()) else {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "That code doesn't match. Check the time on your phone, and try the next code.",
                );
            };
            let mut data = accounts.data.lock().unwrap();
            let user = data.user.as_mut().unwrap();
            user.totp = Some(secret);
            user.totp_step = step;
            accounts.save(&data);
            *accounts.pending_totp.lock().unwrap() = None;
            Json(json!({ "ok": true })).into_response()
        }
        "two_step_off" => {
            if !password_ok(text("password")).await.unwrap_or(false) {
                return refuse(StatusCode::UNAUTHORIZED, "Your password isn't right.");
            }
            let mut data = accounts.data.lock().unwrap();
            data.user.as_mut().unwrap().totp = None;
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        "sign_out_others" => {
            let mut data = accounts.data.lock().unwrap();
            data.sessions.retain(|s| current.as_deref() == Some(s.hash.as_str()));
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        "end_session" => {
            let id = text("id");
            let mut data = accounts.data.lock().unwrap();
            data.sessions.retain(|s| id.is_empty() || !s.hash.starts_with(&id));
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        "create_token" => {
            let name = text("name");
            let name = if name.trim().is_empty() { "App".to_string() } else { name.trim().chars().take(64).collect() };
            let (token, value) = accounts.create_token(&name);
            Json(json!({ "id": token.id, "name": token.name, "token": value })).into_response()
        }
        "revoke_token" => {
            let id = text("id");
            let mut data = accounts.data.lock().unwrap();
            data.tokens.retain(|t| t.id != id);
            accounts.save(&data);
            Json(json!({ "ok": true })).into_response()
        }
        other => refuse(StatusCode::BAD_REQUEST, &format!("Unknown action '{other}'.")),
    }
}
