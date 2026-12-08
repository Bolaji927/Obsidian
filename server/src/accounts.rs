//! Your login, kept in `auth.json` next to the data file (readable by the server's user only):
//! a user name and password (an Argon2 hash, never the password), an optional authenticator app
//! secret for two-step sign-in, the browsers signed in (sessions), and app tokens for the desktop
//! apps and agents. Sessions and tokens are stored as SHA-256 hashes, so the file alone signs no one in.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A browser stays signed in this long after it was last used.
pub const SESSION_DAYS: i64 = 30;
/// Wrong passwords from one address before it has to wait, and for how long.
const TRIES: u32 = 5;
const LOCK_MINUTES: i64 = 15;
pub const MIN_PASSWORD: usize = 10;

#[derive(Clone, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    pub password: String,
    /// The authenticator app secret (base32), when two-step sign-in is on.
    #[serde(default)]
    pub totp: Option<String>,
    /// The last code's time step, so a code works once.
    #[serde(default)]
    pub totp_step: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub hash: String,
    pub created: i64,
    pub seen: i64,
    #[serde(default)]
    pub device: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AppToken {
    pub id: String,
    pub name: String,
    pub hash: String,
    pub created: i64,
    #[serde(default)]
    pub used: Option<i64>,
}

/// An app connected by OAuth (Claude on claude.ai, say): its current access token and refresh
/// token, as hashes. Listed in Settings › Security, and revocable.
#[derive(Clone, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub created: i64,
    #[serde(default)]
    pub used: Option<i64>,
    pub access: String,
    pub access_expires: i64,
    pub refresh: String,
    pub refresh_expires: i64,
}

/// An OAuth access token lasts an hour; the app refreshes it, which works for 90 days from the last use.
pub const ACCESS_SECONDS: i64 = 3600;
pub const REFRESH_DAYS: i64 = 90;

#[derive(Default, Serialize, Deserialize)]
pub struct Data {
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub tokens: Vec<AppToken>,
    #[serde(default)]
    pub connections: Vec<Connection>,
}

pub struct Accounts {
    path: PathBuf,
    /// The account's id, empty for the admin's: it starts the account's app tokens
    /// (`obt_<id>_…`) and cookies (`<id>.…`), so the server knows whose they are.
    pub prefix: String,
    pub data: Mutex<Data>,
    /// A secret waiting for its first code while two-step sign-in is being set up.
    pub pending_totp: Mutex<Option<String>>,
    pub limiter: Limiter,
}

/// Writes a file only you can read, all at once (a crash leaves the old one).
pub fn write_private(path: &std::path::Path, text: &str) {
    let temporary = path.with_extension("json.tmp");
    if std::fs::write(&temporary, text).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        if let Err(error) = std::fs::rename(&temporary, path) {
            eprintln!("openboard-server: can't save {}: {error}", path.display());
        }
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// Compares every byte, so the time taken says nothing about how much of a guess was right.
pub fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}

pub fn hash_password(password: &str) -> String {
    let salt = SaltString::encode_b64(&random_bytes::<16>()).expect("a salt");
    Argon2::default().hash_password(password.as_bytes(), &salt).expect("an Argon2 hash").to_string()
}

pub fn check_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

/// Checked against when the user name is wrong, so a wrong name takes as long as a wrong password.
pub fn dummy_hash() -> &'static str {
    static HASH: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HASH.get_or_init(|| hash_password("not anyone's password"))
}

impl Accounts {
    pub fn open(path: PathBuf) -> Accounts {
        Accounts::open_for(path, "")
    }

    /// A co-worker's account, `prefix` being its id.
    pub fn open_for(path: PathBuf, prefix: &str) -> Accounts {
        let data =
            std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Accounts {
            path,
            prefix: prefix.to_string(),
            data: Mutex::new(data),
            pending_totp: Mutex::new(None),
            limiter: Limiter::default(),
        }
    }

    /// The user name, if the account has a login.
    pub fn name(&self) -> Option<String> {
        self.data.lock().unwrap().user.as_ref().map(|u| u.name.clone())
    }

    /// When a browser or app last used the account, if ever.
    pub fn last_seen(&self) -> Option<i64> {
        let data = self.data.lock().unwrap();
        data.sessions.iter().map(|s| s.seen).chain(data.tokens.iter().filter_map(|t| t.used)).max()
    }

    pub fn has_user(&self) -> bool {
        self.data.lock().unwrap().user.is_some()
    }

    pub fn save(&self, data: &Data) {
        if let Ok(text) = serde_json::to_string_pretty(data) {
            write_private(&self.path, &text);
        }
    }

    /// Starts a session for a browser; returns the cookie value.
    pub fn start_session(&self, device: String) -> String {
        let secret = hex(&random_bytes::<32>());
        let mut data = self.data.lock().unwrap();
        let time = now();
        data.sessions.retain(|s| time - s.seen < SESSION_DAYS * 86_400);
        data.sessions.push(Session { hash: sha256(&secret), created: time, seen: time, device });
        self.save(&data);
        secret
    }

    /// The session a cookie belongs to, if it's still good; refreshes when it was last seen.
    pub fn session(&self, secret: &str) -> Option<String> {
        let hash = sha256(secret);
        let mut data = self.data.lock().unwrap();
        let time = now();
        let session = data.sessions.iter_mut().find(|s| equal(&s.hash, &hash))?;
        if time - session.seen >= SESSION_DAYS * 86_400 {
            return None;
        }
        // Writing the file on every request would be wasteful: once an hour is enough.
        let stale = time - session.seen > 3600;
        session.seen = time;
        if stale {
            self.save(&data);
        }
        Some(hash)
    }

    pub fn end_session(&self, hash: &str) {
        let mut data = self.data.lock().unwrap();
        data.sessions.retain(|s| s.hash != hash);
        self.save(&data);
    }

    /// The app token a bearer value is, if any.
    pub fn app_token(&self, value: &str) -> Option<String> {
        if !value.starts_with("obt_") {
            return None;
        }
        let hash = sha256(value);
        let mut data = self.data.lock().unwrap();
        let time = now();
        let token = data.tokens.iter_mut().find(|t| equal(&t.hash, &hash))?;
        let stale = token.used.is_none_or(|used| time - used > 3600);
        token.used = Some(time);
        let id = token.id.clone();
        if stale {
            self.save(&data);
        }
        Some(id)
    }

    /// Makes an app token; the value is shown once and only its hash is kept.
    pub fn create_token(&self, name: &str) -> (AppToken, String) {
        let value = if self.prefix.is_empty() {
            format!("obt_{}", hex(&random_bytes::<24>()))
        } else {
            format!("obt_{}_{}", self.prefix, hex(&random_bytes::<24>()))
        };
        let token = AppToken {
            id: hex(&random_bytes::<8>()),
            name: name.to_string(),
            hash: sha256(&value),
            created: now(),
            used: None,
        };
        let mut data = self.data.lock().unwrap();
        data.tokens.push(token.clone());
        self.save(&data);
        (token, value)
    }
}

impl Accounts {
    /// A secret with the account in it: `<kind>_<hex>` for the admin, `<kind>_<id>_<hex>` otherwise.
    fn secret(&self, kind: &str) -> String {
        if self.prefix.is_empty() {
            format!("{kind}_{}", hex(&random_bytes::<24>()))
        } else {
            format!("{kind}_{}_{}", self.prefix, hex(&random_bytes::<24>()))
        }
    }

    /// Connects an app by OAuth: returns the connection, its access token and its refresh token.
    pub fn connect(&self, client_id: &str, client_name: &str) -> (Connection, String, String) {
        let (access, refresh) = (self.secret("oba"), self.secret("obr"));
        let time = now();
        let connection = Connection {
            id: hex(&random_bytes::<8>()),
            client_id: client_id.to_string(),
            client_name: client_name.to_string(),
            created: time,
            used: None,
            access: sha256(&access),
            access_expires: time + ACCESS_SECONDS,
            refresh: sha256(&refresh),
            refresh_expires: time + REFRESH_DAYS * 86_400,
        };
        let mut data = self.data.lock().unwrap();
        data.connections.push(connection.clone());
        self.save(&data);
        (connection, access, refresh)
    }

    /// The connection an OAuth access token belongs to, while it's good.
    pub fn oauth_access(&self, value: &str) -> Option<String> {
        let hash = sha256(value);
        let mut data = self.data.lock().unwrap();
        let time = now();
        let connection = data.connections.iter_mut().find(|c| equal(&c.access, &hash))?;
        if connection.access_expires < time {
            return None;
        }
        let stale = connection.used.is_none_or(|used| time - used > 3600);
        connection.used = Some(time);
        let id = connection.id.clone();
        if stale {
            self.save(&data);
        }
        Some(id)
    }

    /// Swaps a refresh token for a new access token and refresh token (the old ones stop working).
    pub fn refresh(&self, value: &str, client_id: &str) -> Option<(String, String)> {
        let hash = sha256(value);
        let (access, refresh) = (self.secret("oba"), self.secret("obr"));
        let mut data = self.data.lock().unwrap();
        let time = now();
        data.connections.retain(|c| c.refresh_expires > time);
        let connection = data.connections.iter_mut().find(|c| equal(&c.refresh, &hash) && c.client_id == client_id)?;
        connection.access = sha256(&access);
        connection.access_expires = time + ACCESS_SECONDS;
        connection.refresh = sha256(&refresh);
        connection.refresh_expires = time + REFRESH_DAYS * 86_400;
        connection.used = Some(time);
        self.save(&data);
        Some((access, refresh))
    }
}

/// The account id in a token or secret (`obt_…`, `oba_…`, `obr_…`): "" for the admin's.
pub fn account_in(value: &str) -> &str {
    let rest = ["obt_", "oba_", "obr_"].iter().find_map(|p| value.strip_prefix(p)).unwrap_or("");
    rest.split_once('_').map_or("", |(id, _)| id)
}

// ---------- Two-step sign-in (TOTP, RFC 6238: 6 digits every 30 seconds) ----------

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for &byte in bytes {
        buffer = (buffer << 8) | byte as u32;
        bits += 8;
        while bits >= 5 {
            out.push(BASE32[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn unbase32(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for c in text.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let value = BASE32.iter().position(|&b| b as char == c.to_ascii_uppercase())? as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            out.push((buffer >> (bits - 8)) as u8);
            bits -= 8;
        }
    }
    Some(out)
}

pub fn totp_code(secret: &[u8], step: u64) -> u32 {
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(secret).expect("any key length");
    mac.update(&step.to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let offset = (hash[19] & 0xf) as usize;
    let value = u32::from_be_bytes([hash[offset] & 0x7f, hash[offset + 1], hash[offset + 2], hash[offset + 3]]);
    value % 1_000_000
}

/// The time step a code matches, allowing for a clock 30 seconds off either way.
pub fn totp_step(secret_base32: &str, code: &str, time: i64) -> Option<u64> {
    let secret = unbase32(secret_base32)?;
    let code: u32 = code.trim().replace(' ', "").parse().ok()?;
    let step = (time / 30) as u64;
    [step - 1, step, step + 1].into_iter().find(|&s| totp_code(&secret, s) == code)
}

pub fn totp_uri(secret_base32: &str, name: &str) -> String {
    let label: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
    format!("otpauth://totp/OpenBoard:{label}?secret={secret_base32}&issuer=OpenBoard&digits=6&period=30")
}

pub fn qr_svg(text: &str) -> String {
    qrcode::QrCode::new(text.as_bytes())
        .map(|code| {
            code.render::<qrcode::render::svg::Color>()
                .min_dimensions(180, 180)
                .dark_color(qrcode::render::svg::Color("#000000"))
                .light_color(qrcode::render::svg::Color("#ffffff"))
                .build()
        })
        .unwrap_or_default()
}

// ---------- Slowing down guessing ----------

/// Five wrong tries from one address lock it out for 15 minutes. Behind Tailscale every request
/// may come from the same local address; when the real one isn't known, nobody is locked out (that
/// would lock you out too), and every wrong try takes longer instead, up to a few seconds.
#[derive(Default)]
pub struct Limiter {
    by_address: Mutex<HashMap<String, (u32, i64)>>,
    recent: Mutex<VecDeque<i64>>,
}

impl Limiter {
    /// Minutes left before this address may try again, if it's locked out.
    pub fn locked(&self, address: &str) -> Option<i64> {
        let map = self.by_address.lock().unwrap();
        let &(fails, last) = map.get(address)?;
        let left = last + LOCK_MINUTES * 60 - now();
        (fails >= TRIES && left > 0).then(|| (left + 59) / 60)
    }

    /// Records a wrong try; returns how long to wait before answering.
    pub fn failed(&self, address: Option<&str>) -> std::time::Duration {
        let time = now();
        if let Some(address) = address {
            let mut map = self.by_address.lock().unwrap();
            map.retain(|_, (_, last)| time - *last < LOCK_MINUTES * 60);
            let entry = map.entry(address.to_string()).or_insert((0, time));
            entry.0 += 1;
            entry.1 = time;
        }
        let mut recent = self.recent.lock().unwrap();
        recent.push_back(time);
        while recent.front().is_some_and(|&t| time - t > 600) {
            recent.pop_front();
        }
        // 0.6 s, plus a quarter second for every wrong try in the last ten minutes, up to 5 s.
        std::time::Duration::from_millis((600 + 250 * recent.len() as u64).min(5000))
    }

    pub fn succeeded(&self, address: Option<&str>) {
        if let Some(address) = address {
            self.by_address.lock().unwrap().remove(address);
        }
    }
}

/// "Firefox on Linux", from a User-Agent, for the list of signed-in browsers.
pub fn device(agent: &str) -> String {
    let browser = if agent.contains("Edg/") {
        "Edge"
    } else if agent.contains("Firefox/") {
        "Firefox"
    } else if agent.contains("Chrome/") {
        "Chrome"
    } else if agent.contains("Safari/") {
        "Safari"
    } else {
        "A browser"
    };
    let system = if agent.contains("iPhone") {
        "iPhone"
    } else if agent.contains("iPad") {
        "iPad"
    } else if agent.contains("Android") {
        "Android"
    } else if agent.contains("Windows") {
        "Windows"
    } else if agent.contains("Mac OS") {
        "Mac"
    } else if agent.contains("Linux") {
        "Linux"
    } else {
        "an unknown system"
    };
    format!("{browser} on {system}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_hashed_and_checked() {
        let hash = hash_password("correct horse battery");
        assert!(hash.starts_with("$argon2"));
        assert!(check_password("correct horse battery", &hash));
        assert!(!check_password("correct horse batterY", &hash));
        assert!(!check_password("anything", "not a hash"));
    }

    #[test]
    fn authenticator_codes_match_the_rfc() {
        // RFC 6238's SHA-1 test key, at 59 s: 94287082, of which an app shows the last six digits.
        let secret = b"12345678901234567890";
        assert_eq!(totp_code(secret, 59 / 30), 287082);
        let encoded = base32(secret);
        assert_eq!(unbase32(&encoded).unwrap(), secret);
        assert_eq!(totp_step(&encoded, "287 082", 59), Some(1));
        assert_eq!(totp_step(&encoded, "287082", 59 + 30), Some(1), "a code 30 s old still works");
        assert_eq!(totp_step(&encoded, "000000", 59), None);
    }

    #[test]
    fn five_wrong_tries_lock_an_address_out() {
        let limiter = Limiter::default();
        for _ in 0..4 {
            limiter.failed(Some("1.2.3.4"));
        }
        assert_eq!(limiter.locked("1.2.3.4"), None);
        limiter.failed(Some("1.2.3.4"));
        assert_eq!(limiter.locked("1.2.3.4"), Some(15));
        assert_eq!(limiter.locked("5.6.7.8"), None);
        limiter.succeeded(Some("1.2.3.4"));
        assert_eq!(limiter.locked("1.2.3.4"), None);
    }

    #[test]
    fn sessions_and_app_tokens_sign_in_by_their_secret_only() {
        let dir = std::env::temp_dir().join(format!("openboard-auth-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let accounts = Accounts::open(dir.join("auth.json"));
        let cookie = accounts.start_session("Firefox on Linux".into());
        let hash = accounts.session(&cookie).expect("a fresh session");
        assert!(accounts.session("obt_guess").is_none());
        let (token, value) = accounts.create_token("Work laptop");
        assert_eq!(accounts.app_token(&value), Some(token.id.clone()));
        assert_eq!(accounts.app_token(&format!("{value}x")), None);

        let reopened = Accounts::open(dir.join("auth.json"));
        assert!(reopened.session(&cookie).is_some(), "sessions survive a restart");
        let text = std::fs::read_to_string(dir.join("auth.json")).unwrap();
        assert!(!text.contains(&cookie) && !text.contains(&value), "only hashes are stored");
        reopened.end_session(&hash);
        assert!(reopened.session(&cookie).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn oauth_connections_refresh_and_expire() {
        let dir = std::env::temp_dir().join(format!("openboard-oauth-{}", hex(&random_bytes::<6>())));
        std::fs::create_dir_all(&dir).unwrap();
        let accounts = Accounts::open_for(dir.join("auth.json"), "ab12");
        let (connection, access, refresh) = accounts.connect("client1", "Claude");
        assert!(access.starts_with("oba_ab12_") && refresh.starts_with("obr_ab12_"));
        assert_eq!(account_in(&access), "ab12");
        assert_eq!(account_in("obt_0123abcd"), "");
        assert_eq!(accounts.oauth_access(&access), Some(connection.id.clone()));
        assert!(accounts.refresh(&refresh, "someone-else").is_none(), "only its own app may refresh");
        let (access2, refresh2) = accounts.refresh(&refresh, "client1").unwrap();
        assert!(accounts.oauth_access(&access).is_none(), "the old access token stops working");
        assert!(accounts.refresh(&refresh, "client1").is_none(), "a refresh token works once");
        assert_eq!(accounts.oauth_access(&access2), Some(connection.id.clone()));
        accounts.data.lock().unwrap().connections[0].access_expires = now() - 1;
        assert!(accounts.oauth_access(&access2).is_none(), "an hour later the access token is done");
        assert!(accounts.refresh(&refresh2, "client1").is_some());
        let text = std::fs::read_to_string(dir.join("auth.json")).unwrap();
        assert!(!text.contains(&access2) && !text.contains(&refresh2));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn devices_are_named_plainly() {
        let firefox = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
        assert_eq!(device(firefox), "Firefox on Linux");
        let safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 26_0 like Mac OS X) AppleWebKit/605.1.15 Version/26.0 Mobile/15E148 Safari/604.1";
        assert_eq!(device(safari), "Safari on iPhone");
    }
}
