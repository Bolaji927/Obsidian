//! OAuth 2.1 sign-in for MCP clients, so Claude on claude.ai (a custom connector) can use an
//! OpenBoard account: the MCP authorization flow (protected resource metadata, RFC 9728;
//! authorization server metadata, RFC 8414; dynamic client registration, RFC 7591; the
//! authorization code flow with PKCE S256).
//!
//! 1. `/api/mcp` without a token answers 401 with a `WWW-Authenticate` naming the metadata.
//! 2. The client registers itself (`/oauth/register`) and opens `/oauth/authorize` in a browser.
//! 3. That page signs in (user name, password, two-step code: each person into their own account)
//!    and asks to allow the app; allowing hands the client a code, good for 5 minutes, once.
//! 4. The client swaps the code and its PKCE verifier for an access token (an hour) and a refresh
//!    token (90 days from the last use) at `/oauth/token`.
//!
//! Connections are kept with the account (`auth.json`), listed in Settings › Security and revocable
//! there. Registered clients are in `oauth-clients.json` in the data folder; registering grants
//! nothing by itself.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::accounts::{self, equal, hex, now, random_bytes, sha256, write_private};
use crate::auth::Who;
use crate::{AppState, Ws};

/// A code works this long, once.
const CODE_SECONDS: i64 = 300;
/// Clients kept; the oldest ones never connected go first.
const MAX_CLIENTS: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    /// The hash of its secret, for clients that asked for one.
    #[serde(default)]
    pub secret: Option<String>,
    pub created: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct ClientsFile {
    #[serde(default)]
    clients: Vec<Client>,
}

struct Code {
    account: String,
    client_id: String,
    redirect_uri: String,
    challenge: String,
    expires: i64,
}

pub struct OAuth {
    path: PathBuf,
    clients: Mutex<Vec<Client>>,
    /// Codes waiting to be swapped, by their hash.
    codes: Mutex<HashMap<String, Code>>,
}

impl OAuth {
    pub fn open(folder: &Path) -> OAuth {
        let path = folder.join("oauth-clients.json");
        let file: ClientsFile =
            std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        OAuth { path, clients: Mutex::new(file.clients), codes: Mutex::new(HashMap::new()) }
    }

    fn save(&self, clients: &[Client]) {
        if let Ok(text) = serde_json::to_string_pretty(&ClientsFile { clients: clients.to_vec() }) {
            write_private(&self.path, &text);
        }
    }

    pub fn client(&self, id: &str) -> Option<Client> {
        self.clients.lock().unwrap().iter().find(|c| c.id == id).cloned()
    }

    /// Registers a client; returns it and its secret when it asked for one.
    fn register(&self, name: &str, redirect_uris: Vec<String>, confidential: bool) -> (Client, Option<String>) {
        let secret = confidential.then(|| hex(&random_bytes::<24>()));
        let client = Client {
            id: hex(&random_bytes::<12>()),
            name: name.to_string(),
            redirect_uris,
            secret: secret.as_deref().map(sha256),
            created: now(),
        };
        let mut clients = self.clients.lock().unwrap();
        clients.push(client.clone());
        if clients.len() > MAX_CLIENTS {
            let extra = clients.len() - MAX_CLIENTS;
            clients.drain(..extra);
        }
        self.save(&clients);
        (client, secret)
    }

    /// A code for an account, to hand the client through the browser.
    fn issue(&self, account: &str, client_id: &str, redirect_uri: &str, challenge: &str) -> String {
        let code = hex(&random_bytes::<24>());
        let mut codes = self.codes.lock().unwrap();
        let time = now();
        codes.retain(|_, c| c.expires > time);
        codes.insert(
            sha256(&code),
            Code {
                account: account.to_string(),
                client_id: client_id.to_string(),
                redirect_uri: redirect_uri.to_string(),
                challenge: challenge.to_string(),
                expires: time + CODE_SECONDS,
            },
        );
        code
    }

    /// The account a code was issued for, when the code, client, address and PKCE verifier match.
    fn redeem(&self, code: &str, client_id: &str, redirect_uri: &str, verifier: &str) -> Option<String> {
        let found = self.codes.lock().unwrap().remove(&sha256(code))?;
        (found.expires > now()
            && found.client_id == client_id
            && found.redirect_uri == redirect_uri
            && equal(&pkce(verifier), &found.challenge))
        .then_some(found.account)
    }
}

/// base64url without padding.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (*b as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The S256 challenge of a PKCE verifier.
fn pkce(verifier: &str) -> String {
    base64url(&Sha256::digest(verifier.as_bytes()))
}

/// The server's address as browsers and Claude reach it: https behind Tailscale or a proxy.
pub fn origin(headers: &HeaderMap) -> String {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("localhost");
    let https = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).is_some_and(|v| v == "https")
        || host.ends_with(".ts.net");
    format!("{}://{host}", if https { "https" } else { "http" })
}

/// Where a client may send people back to: https, or http on this computer (desktop clients).
fn redirect_ok(uri: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host =
        host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) { h } else { host });
    !host.is_empty()
        && !uri.contains('#')
        && (scheme == "https" || (scheme == "http" && matches!(host, "localhost" | "127.0.0.1" | "[::1]")))
}

fn error(status: StatusCode, code: &str, description: &str) -> Response {
    let mut response = (status, Json(json!({ "error": code, "error_description": description }))).into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn open_cors(mut response: Response) -> Response {
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

/// RFC 9728: what the MCP endpoint is and who signs people in for it.
pub async fn protected_resource(headers: HeaderMap) -> Response {
    let origin = origin(&headers);
    open_cors(
        Json(json!({
            "resource": format!("{origin}/api/mcp"),
            "authorization_servers": [origin],
            "bearer_methods_supported": ["header"],
            "scopes_supported": ["openboard"],
            "resource_name": "OpenBoard",
        }))
        .into_response(),
    )
}

/// RFC 8414: where to register, sign in, and get tokens.
pub async fn authorization_server(headers: HeaderMap) -> Response {
    let origin = origin(&headers);
    open_cors(
        Json(json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/oauth/authorize"),
            "token_endpoint": format!("{origin}/oauth/token"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post", "client_secret_basic"],
            "scopes_supported": ["openboard"],
        }))
        .into_response(),
    )
}

/// RFC 7591: a client introduces itself. It gets an id; it can't do anything until someone allows it.
pub async fn register(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    let uris: Vec<String> = body
        .get("redirect_uris")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    if uris.is_empty() || uris.len() > 10 || !uris.iter().all(|u| u.len() < 2000 && redirect_ok(u)) {
        return error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "Give one or more https redirect addresses (or http on localhost).",
        );
    }
    let name: String =
        body.get("client_name").and_then(Value::as_str).unwrap_or("An app").trim().chars().take(80).collect();
    let name = if name.is_empty() { "An app".to_string() } else { name };
    let method = body.get("token_endpoint_auth_method").and_then(Value::as_str).unwrap_or("none").to_string();
    let confidential = matches!(method.as_str(), "client_secret_post" | "client_secret_basic");
    let (client, secret) = state.oauth.register(&name, uris, confidential);
    let mut answer = json!({
        "client_id": client.id,
        "client_id_issued_at": client.created,
        "client_name": client.name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": if confidential { method.as_str() } else { "none" },
    });
    if let Some(secret) = secret {
        answer["client_secret"] = json!(secret);
        answer["client_secret_expires_at"] = json!(0);
    }
    open_cors((StatusCode::CREATED, Json(answer)).into_response())
}

/// The sign-in and allow page (authorize.html), which reads the request from its own address.
pub async fn authorize_page() -> Response {
    let asset = crate::assets::find("authorize.html").expect("authorize.html is built in");
    let mut response = ([(header::CONTENT_TYPE, asset.mime)], asset.bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; form-action 'self'",
        ),
    );
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Deserialize)]
pub struct Request {
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    redirect_uri: String,
    #[serde(default)]
    response_type: String,
    #[serde(default)]
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: String,
    #[serde(default)]
    state: String,
}

impl Request {
    /// The client, when the request is one this server can answer.
    fn check(&self, oauth: &OAuth) -> Result<Client, &'static str> {
        let client = oauth.client(&self.client_id).ok_or("This app isn't registered here. Try connecting it again.")?;
        if !client.redirect_uris.iter().any(|u| u == &self.redirect_uri) {
            return Err("The app asked to come back to an address it didn't register.");
        }
        if self.response_type != "code" {
            return Err("The app asked for a kind of sign-in this server doesn't offer.");
        }
        if self.code_challenge_method != "S256" || self.code_challenge.len() < 43 || self.code_challenge.len() > 128 {
            return Err("The app didn't send a PKCE challenge (S256).");
        }
        Ok(client)
    }
}

/// For the page: which app is asking, and where it goes back to. Open, like the sign-in page.
pub async fn client_info(State(state): State<AppState>, Query(request): Query<Request>) -> Response {
    match request.check(&state.oauth) {
        Ok(client) => {
            let host = client_host(&request.redirect_uri);
            Json(json!({ "name": client.name, "host": host })).into_response()
        }
        Err(message) => error(StatusCode::BAD_REQUEST, "invalid_request", message),
    }
}

fn client_host(uri: &str) -> String {
    uri.split_once("://").map(|(_, rest)| rest.split(['/', '?']).next().unwrap_or("")).unwrap_or("").to_string()
}

fn with_query(uri: &str, pairs: &[(&str, &str)]) -> String {
    let joined: Vec<String> =
        pairs.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={}", encode(v))).collect();
    format!("{uri}{}{}", if uri.contains('?') { '&' } else { '?' }, joined.join("&"))
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The signed-in person allows (or turns down) the app: the answer is where to send the browser.
pub async fn approve(
    State(state): State<AppState>,
    axum::Extension(workspace): axum::Extension<Ws>,
    axum::Extension(who): axum::Extension<Who>,
    Json(body): Json<Value>,
) -> Response {
    if matches!(who, Who::App(..)) {
        return error(StatusCode::FORBIDDEN, "access_denied", "Sign in in a browser to connect apps.");
    }
    let request: Request = match serde_json::from_value(body.clone()) {
        Ok(request) => request,
        Err(_) => return error(StatusCode::BAD_REQUEST, "invalid_request", "That request isn't complete."),
    };
    if let Err(message) = request.check(&state.oauth) {
        return error(StatusCode::BAD_REQUEST, "invalid_request", message);
    }
    let allow = body.get("allow").and_then(Value::as_bool).unwrap_or(false);
    let redirect = if allow {
        let code = state.oauth.issue(&workspace.id, &request.client_id, &request.redirect_uri, &request.code_challenge);
        with_query(&request.redirect_uri, &[("code", &code), ("state", &request.state)])
    } else {
        with_query(&request.redirect_uri, &[("error", "access_denied"), ("state", &request.state)])
    };
    Json(json!({ "redirect": redirect })).into_response()
}

/// The fields of a token request, as a form (the standard) or JSON.
fn fields(headers: &HeaderMap, body: &Bytes) -> HashMap<String, String> {
    let text = String::from_utf8_lossy(body);
    let json = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("json"));
    let mut map: HashMap<String, String> = if json {
        serde_json::from_str::<HashMap<String, Value>>(&text)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string())))
            .collect()
    } else {
        text.split('&').filter_map(|pair| pair.split_once('=').map(|(k, v)| (decode(k), decode(v)))).collect()
    };
    // client_secret_basic: the id and secret in an Authorization header.
    if let Some(basic) =
        headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Basic "))
        && let Some(decoded) = unbase64(basic.trim())
        && let Some((id, secret)) = decoded.split_once(':')
    {
        map.entry("client_id".into()).or_insert_with(|| decode(id));
        map.insert("client_secret".into(), decode(secret));
    }
    map
}

fn unbase64(text: &str) -> Option<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = ALPHABET.iter().position(|&a| a == c)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            out.push((buffer >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    String::from_utf8(out).ok()
}

/// Swaps a code (with its PKCE verifier) or a refresh token for tokens.
pub async fn token(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    let form = fields(&headers, &body);
    let get = |key: &str| form.get(key).cloned().unwrap_or_default();
    let client_id = get("client_id");
    let Some(client) = state.oauth.client(&client_id) else {
        return error(StatusCode::UNAUTHORIZED, "invalid_client", "This app isn't registered here.");
    };
    if let Some(hash) = &client.secret
        && !equal(hash, &sha256(&get("client_secret")))
    {
        return error(StatusCode::UNAUTHORIZED, "invalid_client", "The app's secret isn't right.");
    }
    let (access, refresh) = match get("grant_type").as_str() {
        "authorization_code" => {
            let Some(account) =
                state.oauth.redeem(&get("code"), &client_id, &get("redirect_uri"), &get("code_verifier"))
            else {
                return error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "That code has expired, was used, or doesn't match.",
                );
            };
            let Some(workspace) = state.workspace(&account) else {
                return error(StatusCode::BAD_REQUEST, "invalid_grant", "That account is turned off.");
            };
            let (_, access, refresh) = workspace.accounts.connect(&client.id, &client.name);
            (access, refresh)
        }
        "refresh_token" => {
            let value = get("refresh_token");
            let workspace = state.workspace(accounts::account_in(&value));
            match workspace.and_then(|w| w.accounts.refresh(&value, &client.id)) {
                Some(pair) => pair,
                None => {
                    return error(StatusCode::BAD_REQUEST, "invalid_grant", "Sign in again: that connection ended.");
                }
            }
        }
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                "Use authorization_code or refresh_token.",
            );
        }
    };
    let mut response = Json(json!({
        "access_token": access,
        "token_type": "Bearer",
        "expires_in": accounts::ACCESS_SECONDS,
        "refresh_token": refresh,
        "scope": "openboard",
    }))
    .into_response();
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    open_cors(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_the_rfc_example() {
        // RFC 7636, appendix B.
        assert_eq!(pkce("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(unbase64("Y2xpZW50OnNlY3JldA==").as_deref(), Some("client:secret"));
    }

    #[test]
    fn redirects_must_be_https_or_this_computer() {
        assert!(redirect_ok("https://claude.ai/api/mcp/auth_callback"));
        assert!(redirect_ok("http://localhost:6274/oauth/callback"));
        assert!(redirect_ok("http://127.0.0.1/cb"));
        assert!(!redirect_ok("http://evil.example/cb"));
        assert!(!redirect_ok("javascript:alert(1)"));
        assert!(!redirect_ok("https://claude.ai/cb#frag"));
        assert_eq!(decode("a%2Fb+c%3D"), "a/b c=");
        assert_eq!(
            with_query("https://x.example/cb?k=1", &[("code", "a b"), ("state", "")]),
            "https://x.example/cb?k=1&code=a%20b"
        );
    }

    #[test]
    fn codes_work_once_for_their_client_address_and_verifier() {
        let dir = std::env::temp_dir().join(format!("openboard-oauth-codes-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let oauth = OAuth::open(&dir);
        let (client, secret) = oauth.register("Claude", vec!["https://claude.ai/cb".into()], false);
        assert!(secret.is_none());
        let verifier = "a-verifier-that-is-long-enough-to-count-for-pkce-0123456789";
        let code = oauth.issue("ab12", &client.id, "https://claude.ai/cb", &pkce(verifier));
        assert!(oauth.redeem(&code, &client.id, "https://claude.ai/cb", "wrong").is_none());
        let code = oauth.issue("ab12", &client.id, "https://claude.ai/cb", &pkce(verifier));
        assert!(oauth.redeem(&code, &client.id, "https://other.example/cb", verifier).is_none());
        let code = oauth.issue("ab12", &client.id, "https://claude.ai/cb", &pkce(verifier));
        assert_eq!(oauth.redeem(&code, &client.id, "https://claude.ai/cb", verifier).as_deref(), Some("ab12"));
        assert!(oauth.redeem(&code, &client.id, "https://claude.ai/cb", verifier).is_none(), "once");
        assert_eq!(OAuth::open(&dir).client(&client.id), Some(client));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
