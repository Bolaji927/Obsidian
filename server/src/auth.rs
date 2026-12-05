//! One person, one token. When OPENBOARD_TOKEN is set, API calls need it, either as
//! `Authorization: Bearer <token>` (scripts, the desktop app) or as the cookie the web app's login
//! page sets. Without a token the server trusts its network, such as a private Tailscale tailnet.

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use crate::AppState;

const COOKIE: &str = "openboard_token";

fn equal(a: &str, b: &str) -> bool {
    // Compare every byte, so the time taken says nothing about how much of a guess was right.
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

fn presented(headers: &HeaderMap) -> Option<String> {
    if let Some(bearer) =
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "))
    {
        return Some(bearer.trim().to_string());
    }
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|pair| {
        let (name, value) = pair.trim().split_once('=')?;
        (name == COOKIE).then(|| value.to_string())
    })
}

fn signed_in(state: &AppState, headers: &HeaderMap) -> bool {
    match &state.token {
        None => true,
        Some(token) => presented(headers).is_some_and(|given| equal(&given, token)),
    }
}

pub async fn require(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let open = matches!(request.uri().path(), "/session" | "/login" | "/logout");
    if open || signed_in(&state, request.headers()) {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, Json(json!({ "error": "Sign in with your access token." }))).into_response()
    }
}

pub async fn session(State(state): State<AppState>, headers: HeaderMap) -> Json<serde_json::Value> {
    Json(json!({
        "signed_in": signed_in(&state, &headers),
        "token_required": state.token.is_some(),
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(Deserialize)]
pub struct Login {
    token: String,
}

fn cookie(value: &str, max_age: i64, headers: &HeaderMap) -> HeaderValue {
    // Secure when the page came over HTTPS (Tailscale Serve, a reverse proxy), so plain-HTTP use on
    // a home network still works.
    let https = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v == "https");
    let secure = if https { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}"))
        .unwrap()
}

pub async fn login(State(state): State<AppState>, headers: HeaderMap, Json(login): Json<Login>) -> Response {
    let Some(token) = &state.token else {
        return Json(json!({ "signed_in": true })).into_response();
    };
    let given = login.token.trim();
    if !equal(given, token) {
        // A pause makes guessing slow.
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "That token isn't right." }))).into_response();
    }
    let mut response = Json(json!({ "signed_in": true })).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie(token, 400 * 24 * 60 * 60, &headers));
    response
}

pub async fn logout(headers: HeaderMap) -> Response {
    let mut response = Json(json!({ "signed_in": false })).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie("", 0, &headers));
    response
}
