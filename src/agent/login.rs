//! Browser login for the scoped agent listener. The server chooses the account
//! and maximum permissions from a private operator-managed credential file.
use super::{ApiError, Issued, Registry, storage_error};
use crate::{settings, transport};
use axum::{
    Form, Json as HttpJson, Router,
    extract::{DefaultBodyLimit, Path as UrlPath, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, VecDeque},
    env, fs,
    io::{IsTerminal, Read},
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const LOGIN_TTL: Duration = Duration::from_secs(300);
const CODE_TTL: Duration = Duration::from_secs(60);
const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
const MAX_PENDING: usize = 256;
// Serialize credential changes with the final credential check and issuance.
// The HTTP server holds the data-directory lock against offline provisioning.
static GRANT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

type Grants = BTreeMap<String, bool>;

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields, try_from = "StoredCredential")]
struct Credential {
    grants: Grants,
    salt: [u8; 16],
    digest: [u8; 32],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredCredential {
    grants: Option<Grants>,
    session_id: Option<String>,
    allow_send: Option<bool>,
    salt: [u8; 16],
    digest: [u8; 32],
}

impl TryFrom<StoredCredential> for Credential {
    type Error = &'static str;

    fn try_from(stored: StoredCredential) -> Result<Self, Self::Error> {
        let grants = match (stored.grants, stored.session_id, stored.allow_send) {
            (Some(grants), None, None) if !grants.is_empty() => grants,
            (None, Some(id), Some(send)) => BTreeMap::from([(id, send)]),
            _ => return Err("Invalid login grants"),
        };
        Ok(Self {
            grants,
            salt: stored.salt,
            digest: stored.digest,
        })
    }
}

impl Credential {
    fn new(grants: Grants, password: &[u8]) -> Result<Self, &'static str> {
        if !(12..=1024).contains(&password.len())
            || password.contains(&b'\n')
            || password.contains(&b'\r')
            || std::str::from_utf8(password).is_err()
        {
            return Err("Supply a single UTF-8 password of 12–1024 bytes");
        }
        let mut salt = [0; 16];
        getrandom::fill(&mut salt).map_err(|_| "Randomness unavailable")?;
        let mut digest = [0; 32];
        pbkdf2::derive(PBKDF2_HMAC_SHA256, ROUNDS, &salt, password, &mut digest);
        Ok(Self {
            grants,
            salt,
            digest,
        })
    }
}

type Users = BTreeMap<String, Credential>;

fn valid_username(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !matches!(name, "." | "..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
}

fn read_users(path: &Path) -> Result<Users, Box<dyn std::error::Error>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Users::new()),
        Err(e) => return Err(e.into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err("Invalid RustWA login file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("The login file must be private to the server user".into());
        }
    }
    let users: Users = serde_json::from_reader(file)?;
    for (username, user) in &users {
        if !valid_username(username) {
            return Err("Invalid RustWA login username".into());
        }
        for id in user.grants.keys() {
            transport::validate_id(id)?;
        }
    }
    Ok(users)
}

fn credentials_path() -> Option<PathBuf> {
    env::var_os("RUSTWA_LOGIN_FILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(super) fn grant_valid(username: &str, session_id: &str, allow_send: bool) -> bool {
    credentials_path()
        .and_then(|path| read_users(&path).ok())
        .and_then(|users| users.get(username)?.grants.get(session_id).copied())
        == Some(allow_send)
}

/// Provision an operator-selected login without putting a password in arguments.
pub(crate) fn provision() -> Result<(), Box<dyn std::error::Error>> {
    let path = credentials_path().ok_or("Set RUSTWA_LOGIN_FILE first")?;
    let mut args = env::args().skip(2);
    let username = args
        .next()
        .filter(|name| valid_username(name))
        .ok_or("Invalid username")?;
    let session_id = args.next().ok_or("Missing session ID")?;
    transport::validate_id(&session_id)?;
    let allow_send = match (args.next().as_deref(), args.next()) {
        (None, None) => false,
        (Some("--allow-send"), None) => true,
        _ => return Err("Usage: rustwa login-user USERNAME SESSION_ID [--allow-send]".into()),
    };
    if std::io::stdin().is_terminal() {
        return Err("Pipe the password through standard input from a secure prompt".into());
    }
    let mut password = Vec::new();
    std::io::stdin().take(1027).read_to_end(&mut password)?;
    if password.last() == Some(&b'\n') {
        password.pop();
        if password.last() == Some(&b'\r') {
            password.pop();
        }
    }
    let mut users = read_users(&path)?;
    let original = users.get(&username);
    let mut grants = original.map(|user| user.grants.clone()).unwrap_or_default();
    grants.insert(session_id, allow_send);
    let updated = if password.is_empty() {
        let mut existing = original
            .cloned()
            .ok_or("A password is required for a new user")?;
        existing.grants = grants;
        existing
    } else {
        Credential::new(grants, &password)?
    };
    if let Some(existing) = original
        && existing != &updated
    {
        Registry::revoke_user_offline(&crate::data_directory(), &username)?;
    }
    users.insert(username, updated);
    settings::write_atomic(&path, &users)?;
    eprintln!("RustWA login saved.");
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AccountGrant {
    id: String,
    allow_send: bool,
}

#[derive(Serialize)]
struct LoginUser {
    username: String,
    accounts: Vec<AccountGrant>,
}

#[derive(Serialize)]
struct UserList {
    users: Vec<LoginUser>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UserInput {
    username: String,
    password: Option<String>,
    accounts: Vec<AccountGrant>,
}

fn listing(users: Users) -> HttpJson<UserList> {
    HttpJson(UserList {
        users: users
            .into_iter()
            .map(|(username, user)| LoginUser {
                username,
                accounts: user
                    .grants
                    .into_iter()
                    .map(|(id, allow_send)| AccountGrant { id, allow_send })
                    .collect(),
            })
            .collect(),
    })
}

fn invalid(message: &str) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        message: message.into(),
    }
}

fn management_path() -> Result<PathBuf, ApiError> {
    credentials_path().ok_or_else(|| ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        message: "Set RUSTWA_LOGIN_FILE to enable browser sign-in".into(),
    })
}

pub(super) fn management(registry: Registry) -> Router {
    Router::new()
        .route("/api/v1/login-users", get(list_users).post(save_user))
        .route("/api/v1/login-users/{username}/revoke", post(disable_user))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(registry)
}

async fn list_users() -> Result<HttpJson<UserList>, ApiError> {
    let Some(path) = credentials_path() else {
        return Ok(listing(Users::new()));
    };
    let users = read_users(&path).map_err(|_| storage_error())?;
    Ok(listing(users))
}

async fn save_user(
    State(registry): State<Registry>,
    HttpJson(input): HttpJson<UserInput>,
) -> Result<HttpJson<UserList>, ApiError> {
    let path = management_path()?;
    let UserInput {
        username,
        password,
        accounts,
    } = input;
    if !valid_username(&username) || accounts.is_empty() {
        return Err(invalid("Provide a valid username and at least one account"));
    }
    let mut grants = Grants::new();
    for account in accounts {
        registry.state.transport.get_status(&account.id).await?;
        if grants.insert(account.id, account.allow_send).is_some() {
            return Err(invalid("Account listed more than once"));
        }
    }
    let _lock = GRANT_LOCK.lock().await;
    let mut users = read_users(&path).map_err(|_| storage_error())?;
    let old = users.get(&username);
    let new = match password {
        Some(password) => {
            tokio::task::spawn_blocking(move || Credential::new(grants, password.as_bytes()))
                .await
                .map_err(|_| storage_error())?
                .map_err(invalid)?
        }
        None => {
            let mut user = old
                .cloned()
                .ok_or_else(|| invalid("A password is required for a new user"))?;
            user.grants = grants;
            user
        }
    };
    if old != Some(&new) {
        registry.revoke_user(username.clone()).await?;
        users.insert(username, new);
        settings::write_atomic(&path, &users)?;
    }
    Ok(listing(users))
}

async fn disable_user(
    State(registry): State<Registry>,
    UrlPath(username): UrlPath<String>,
) -> Result<HttpJson<super::Revoked>, ApiError> {
    let path = management_path()?;
    if !valid_username(&username) {
        return Err(invalid("Invalid username"));
    }
    let _lock = GRANT_LOCK.lock().await;
    let mut users = read_users(&path).map_err(|_| storage_error())?;
    registry.revoke_user(username.clone()).await?;
    if users.remove(&username).is_some() {
        settings::write_atomic(&path, &users)?;
    }
    Ok(HttpJson(super::Revoked { revoked: true }))
}

fn origin(url: &str) -> Option<String> {
    let uri = url.parse::<Uri>().ok()?;
    let authority = uri.authority()?;
    let scheme = uri.scheme_str()?;
    if authority.as_str().contains('@')
        || authority.port_u16() == Some(0)
        || (authority.as_str() != authority.host() && authority.port_u16().is_none())
        || uri.query().is_some()
        || url.contains('#')
        || uri.path().contains("//")
        || (scheme != "https"
            && !(scheme == "http"
                && matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]")))
        || !uri.path().trim_matches('/').split('/').all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        })
    {
        return None;
    }
    let host = authority.host().to_ascii_lowercase();
    let port = authority.port_u16();
    if matches!((scheme, port), ("https", Some(443)) | ("http", Some(80))) || port.is_none() {
        Some(format!("{scheme}://{host}"))
    } else {
        Some(format!(
            "{scheme}://{}",
            authority.as_str().to_ascii_lowercase()
        ))
    }
}

pub(super) fn login_url(agent_url: Option<&str>) -> Option<String> {
    credentials_path()?;
    let url = match env::var("RUSTWA_LOGIN_URL") {
        Ok(value) if !value.is_empty() => value.trim_end_matches('/').to_owned(),
        Ok(_) | Err(env::VarError::NotPresent) => {
            format!("{}/agent/login", agent_url?.trim_end_matches('/'))
        }
        Err(env::VarError::NotUnicode(_)) => return None,
    };
    origin(&url)?;
    url.ends_with("/agent/login").then_some(url)
}

#[derive(Clone)]
struct Login {
    registry: Registry,
    origin: String,
    cookie_path: String,
    credentials: PathBuf,
    pending: Arc<Mutex<Pending>>,
}

#[derive(Default)]
struct Pending {
    forms: BTreeMap<String, FormRequest>,
    codes: BTreeMap<String, Code>,
    failures: VecDeque<Instant>,
}

struct FormRequest {
    request: Authorization,
    cookie: String,
    expires: Instant,
    approval: Option<(String, Credential)>,
}

struct Code {
    request: Authorization,
    username: String,
    user: Credential,
    expires: Instant,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    redirect_uri: String,
    state: String,
    code_challenge: String,
    client_name: String,
}

fn valid_redirect(uri: &str) -> bool {
    uri.strip_prefix("http://127.0.0.1:")
        .and_then(|v| v.strip_suffix("/callback"))
        .is_some_and(|port| {
            port.parse::<u16>()
                .is_ok_and(|n| n > 0 && n.to_string() == port)
        })
}

fn valid_value(value: &str, range: std::ops::RangeInclusive<usize>) -> bool {
    range.contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

impl Authorization {
    fn valid(&self) -> bool {
        valid_redirect(&self.redirect_uri)
            && valid_value(&self.state, 16..=128)
            && valid_value(&self.code_challenge, 43..=43)
            && URL_SAFE_NO_PAD
                .decode(&self.code_challenge)
                .is_ok_and(|hash| hash.len() == 32)
            && (1..=128).contains(&self.client_name.len())
            && !self.client_name.chars().any(char::is_control)
    }
}

fn nonce() -> Result<String, ApiError> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| storage_error())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Pending {
    fn cleanup(&mut self) {
        let now = Instant::now();
        self.forms.retain(|_, form| form.expires > now);
        self.codes.retain(|_, code| code.expires > now);
        self.failures
            .retain(|time| now.duration_since(*time) < Duration::from_secs(60));
    }
}

pub(super) fn routes(registry: Registry) -> Router {
    let Some(url) = login_url(registry.agent_url.as_deref()) else {
        return Router::new();
    };
    let login = Login {
        registry,
        origin: origin(&url).expect("validated login URL"),
        cookie_path: url
            .parse::<Uri>()
            .expect("validated login URL")
            .path()
            .to_owned(),
        credentials: credentials_path().expect("configured login file"),
        pending: Arc::default(),
    };
    login.router()
}

impl Login {
    fn router(self) -> Router {
        Router::new()
            .route("/login", get(show).post(authorize))
            .route("/login/token", post(exchange))
            .layer(DefaultBodyLimit::max(8192))
            .layer(middleware::from_fn(private_response))
            .with_state(self)
    }
}

async fn private_response(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(
        "default-src 'none'; style-src 'unsafe-inline'; form-action 'self' http://127.0.0.1:*/callback; frame-ancestors 'none'; base-uri 'none'",
    ));
    response
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn page(id: &str, client: &str, fields: &str) -> Html<String> {
    let client = escape(client);
    Html(format!(
        r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>RustWA sign in</title>
<style>
:root {{ color-scheme: light dark; font: 16px system-ui, sans-serif; --accent: #b43721; }}
body {{ margin: 0; padding: 1rem; display: grid; place-items: center; min-height: 85dvh; }}
main {{ width: min(100%, 25rem); overflow-wrap: anywhere; }}
h1 {{ font-size: 1.6rem; margin: 0.6rem 0; }}
p {{ line-height: 1.55; }}
label {{ display: block; font-weight: 550; margin: 1rem 0 0.4rem; }}
input, button {{ box-sizing: border-box; width: 100%; border: 1px solid #999; border-radius: 0.5rem; font: inherit; padding: 0.75rem; }}
button {{ margin-top: 1rem; cursor: pointer; }}
button.primary {{ background: var(--accent); border-color: var(--accent); color: white; }}
button.cancel {{ background: transparent; border: none; }}
strong {{ font-weight: 650; }}
</style></head><body><main><strong>RustWA</strong><h1>Sign in to RustWA</h1>
<p><bdi>{client}</bdi> wants to connect to your WhatsApp account.</p>
<form method="post" action="login"><input type="hidden" name="request_id" value="{id}">
{fields}
<button class="cancel" type="submit" formnovalidate name="action" value="cancel">Cancel</button>
</form></main></body></html>"#
    ))
}

async fn show(
    State(login): State<Login>,
    Query(request): Query<Authorization>,
) -> Result<Response, ApiError> {
    if !request.valid() {
        return Ok((
            StatusCode::BAD_REQUEST,
            "Open sign-in from the RustWA plugin.",
        )
            .into_response());
    }
    let id = nonce()?;
    let cookie = nonce()?;
    let mut pending = login.pending.lock().map_err(|_| storage_error())?;
    pending.cleanup();
    if pending.forms.len() >= MAX_PENDING {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    let secure = if login.origin.starts_with("https:") {
        "; Secure"
    } else {
        ""
    };
    let cookie_header = format!(
        "rustwa_login={cookie}; Path={}; HttpOnly; SameSite=Strict; Max-Age=300{secure}",
        login.cookie_path
    );
    let screen = sign_in(&id, &request.client_name, false);
    pending.forms.insert(
        id,
        FormRequest {
            request,
            cookie,
            expires: Instant::now() + LOGIN_TTL,
            approval: None,
        },
    );
    Ok(([(header::SET_COOKIE, cookie_header)], screen).into_response())
}

fn sign_in(id: &str, client_name: &str, error: bool) -> Html<String> {
    let notice = if error {
        r#"<p role="alert">Check your username and password, then try again.</p>"#
    } else {
        ""
    };
    let fields = format!(
        r#"{notice}
<label for="username">Username</label><input id="username" name="username" autocomplete="username" maxlength="64" required autofocus>
<label for="password">Password</label><input id="password" type="password" name="password" autocomplete="current-password" maxlength="1024" required>
<button class="primary" type="submit" name="action" value="signin">Sign in</button>"#
    );
    page(id, client_name, &fields)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginForm {
    request_id: String,
    action: String,
    username: Option<String>,
    password: Option<String>,
}

fn browser_cookie(headers: &HeaderMap) -> Option<&str> {
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|h| h.split(';'))
        .filter_map(|v| v.trim().strip_prefix("rustwa_login="));
    let value = cookies.next()?;
    cookies.next().is_none().then_some(value)
}

fn callback(request: &Authorization, outcome: &str) -> Response {
    // The loopback target and the state have both passed the strict allowlist.
    let location = format!(
        "{}?{}&state={}",
        request.redirect_uri, outcome, request.state
    );
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

async fn authorize(
    State(login): State<Login>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Result<Response, ApiError> {
    let forbidden = || StatusCode::FORBIDDEN.into_response();
    if headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()) != Some(login.origin.as_str()) {
        return Ok(forbidden());
    }
    let Some(cookie) = browser_cookie(&headers) else {
        return Ok(forbidden());
    };
    let mut active = {
        let mut pending = login.pending.lock().map_err(|_| storage_error())?;
        pending.cleanup();
        let Some(active) = pending.forms.get(&form.request_id) else {
            return Ok(forbidden());
        };
        if !bool::from(active.cookie.as_bytes().ct_eq(cookie.as_bytes())) {
            return Ok(forbidden());
        }
        if form.action == "signin" {
            if pending.failures.len() >= 30 {
                return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
            }
            pending.failures.push_back(Instant::now());
        }
        pending
            .forms
            .remove(&form.request_id)
            .expect("request is still locked")
    };
    if form.action == "cancel" {
        return Ok(callback(&active.request, "error=access_denied"));
    }
    if form.action == "approve" {
        let Some((username, user)) = active.approval else {
            return Ok(forbidden());
        };
        let mut pending = login.pending.lock().map_err(|_| storage_error())?;
        if pending.codes.len() >= MAX_PENDING {
            return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        let code = nonce()?;
        let redirect = callback(&active.request, &format!("code={code}"));
        pending.codes.insert(
            code,
            Code {
                request: active.request,
                username,
                user,
                expires: Instant::now() + CODE_TTL,
            },
        );
        return Ok(redirect);
    }
    if form.action != "signin" || active.approval.is_some() {
        return Ok(forbidden());
    }
    let (Some(username), Some(password)) = (form.username, form.password) else {
        return Ok(forbidden());
    };
    if !valid_username(&username) || password.len() > 1024 {
        return Ok(forbidden());
    }
    let path = login.credentials.clone();
    let account = tokio::task::spawn_blocking(move || {
        let users = read_users(&path).map_err(|_| storage_error())?;
        // Use the same work factor for unknown usernames.
        let user = users.get(&username);
        let salt = user.map(|u| &u.salt).unwrap_or(&[0; 16]);
        let digest = user.map(|u| &u.digest).unwrap_or(&[0; 32]);
        let valid = pbkdf2::verify(
            PBKDF2_HMAC_SHA256,
            ROUNDS,
            salt,
            password.as_bytes(),
            digest,
        )
        .is_ok();
        Ok::<_, ApiError>(user.filter(|_| valid).cloned().map(|u| (username, u)))
    })
    .await
    .map_err(|_| storage_error())??;
    let id = nonce()?;
    let Some((username, user)) = account else {
        let screen = sign_in(&id, &active.request.client_name, true);
        login
            .pending
            .lock()
            .map_err(|_| storage_error())?
            .forms
            .insert(id, active);
        return Ok((StatusCode::UNAUTHORIZED, screen).into_response());
    };
    let mut fields = String::from("<p>WhatsApp accounts</p><ul>");
    for (session, send) in &user.grants {
        let profile = login.registry.state.transport.get_status(session).await?;
        let account = login.registry.state.session_view(profile).await;
        let scope = if *send {
            "Read and send messages"
        } else {
            "Read only"
        };
        fields.push_str(&format!(
            "<li><strong>{}</strong> ({})<br>{scope}</li>",
            escape(&account.display_name),
            escape(session)
        ));
    }
    fields.push_str(r#"</ul><button name="action" value="approve" class="primary" type="submit">Allow connection</button>"#);
    let screen = page(&id, &active.request.client_name, &fields);
    active.approval = Some((username, user));
    login
        .pending
        .lock()
        .map_err(|_| storage_error())?
        .forms
        .insert(id, active);
    Ok(screen.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    code: String,
    code_verifier: String,
    redirect_uri: String,
}

async fn exchange(
    State(login): State<Login>,
    headers: HeaderMap,
    HttpJson(body): HttpJson<Exchange>,
) -> Result<HttpJson<Issued>, ApiError> {
    let unauthorized = || ApiError {
        status: StatusCode::UNAUTHORIZED,
        message: "Invalid or expired authorization code".into(),
    };
    if headers.contains_key(header::ORIGIN)
        || !valid_value(&body.code, 43..=43)
        || !valid_value(&body.code_verifier, 43..=128)
    {
        return Err(unauthorized());
    }
    let grant = {
        let mut pending = login.pending.lock().map_err(|_| storage_error())?;
        pending.cleanup();
        let code = pending.codes.get(&body.code).ok_or_else(unauthorized)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(body.code_verifier.as_bytes()));
        if code.request.redirect_uri != body.redirect_uri
            || !bool::from(
                code.request
                    .code_challenge
                    .as_bytes()
                    .ct_eq(challenge.as_bytes()),
            )
        {
            return Err(unauthorized());
        }
        pending
            .codes
            .remove(&body.code)
            .expect("code is still locked")
    };
    let _lock = GRANT_LOCK.lock().await;
    let user = grant.user;
    let path = login.credentials.clone();
    let users = tokio::task::spawn_blocking(move || read_users(&path).map_err(|_| storage_error()))
        .await
        .map_err(|_| storage_error())??;
    if users.get(&grant.username) != Some(&user) {
        return Err(unauthorized());
    }
    login
        .registry
        .issue(grant.username, grant.request.client_name, user.grants)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppState, HTTP_ADDRESS, transport::TransportManager};
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use serde_json::{Value, json};
    use tower::ServiceExt;

    const ORIGIN: &str = "https://rustwa.example";
    const REDIRECT: &str = "http://127.0.0.1:39874/callback";
    const STATE: &str = "state_for_test_client";
    const VERIFIER: &str = "abcdefghijklmnopqrstuvwxyz1234567890ABCDE1234567890";
    const PASSWORD: &str = "test-login-fixture";

    #[test]
    fn rejects_non_loopback_or_ambiguous_redirects_and_unsafe_origins() {
        assert!(valid_redirect(REDIRECT));
        for uri in [
            "http://128.0.0.1:39874/callback",
            "http://127.0.0.1:0/callback",
            "http://127.0.0.1:65536/callback",
            "http://127.0.0.1:123/callback?next=elsewhere",
            "http://127.0.0.1:123/callback#fragment",
            "http://127.0.0.1:123@host/callback",
        ] {
            assert!(!valid_redirect(uri));
        }
        assert_eq!(
            origin("https://rustwa.example/instance").as_deref(),
            Some(ORIGIN)
        );
        assert!(origin("http://rustwa.example").is_none());
        assert!(origin("https://rustwa.example/../admin").is_none());
        assert!(origin("https://user@rustwa.example").is_none());
    }

    async fn fixture() -> (Login, PathBuf) {
        let root = env::temp_dir().join(format!("rustwa-login-test-{}", nonce().unwrap()));
        for name in ["business", "team"] {
            let folder = root.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("session.sqlite"), "").unwrap();
            fs::write(folder.join("paused"), "").unwrap();
        }
        let state = AppState {
            transport: TransportManager::open(&root).await.unwrap(),
            settings: settings::SettingsStore::open(&root).await.unwrap(),
            bind_address: HTTP_ADDRESS.into(),
            bind_overridden: false,
        };
        let mut digest = [0; 32];
        let salt = [42; 16];
        pbkdf2::derive(
            PBKDF2_HMAC_SHA256,
            ROUNDS,
            &salt,
            PASSWORD.as_bytes(),
            &mut digest,
        );
        let user = Credential {
            grants: BTreeMap::from([("business".into(), false), ("team".into(), true)]),
            salt,
            digest,
        };
        let credentials = root.join("logins.json");
        settings::write_atomic(&credentials, &BTreeMap::from([("tester", user)])).unwrap();
        let login = Login {
            registry: Registry::open(state, &root, None).unwrap(),
            origin: ORIGIN.into(),
            cookie_path: "/instance/agent/login".into(),
            credentials,
            pending: Arc::default(),
        };
        (login, root)
    }

    async fn form_id(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), 10000).await.unwrap();
        let html = std::str::from_utf8(&bytes).unwrap();
        assert!(!html.contains(PASSWORD));
        assert!(!html.contains("<script>"));
        html.split_once("name=\"request_id\" value=\"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap()
            .to_owned()
    }

    fn post_form(cookie: &str, origin: &str, fields: String) -> Request<Body> {
        Request::post("/login")
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(fields))
            .unwrap()
    }

    fn token_request(code: &str, verifier: &str) -> Request<Body> {
        Request::post("/login/token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"code":code,"code_verifier":verifier,"redirect_uri":REDIRECT}).to_string(),
            ))
            .unwrap()
    }

    #[tokio::test]
    async fn browser_login_requires_same_origin_approval_and_one_time_pkce_exchange() {
        let (login, root) = fixture().await;
        let router = login.router();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER));
        let request = Request::get(format!("/login?redirect_uri={REDIRECT}&state={STATE}&code_challenge={challenge}&client_name=%3Cscript%3E"))
            .body(Body::empty()).unwrap();
        let screen = router.clone().oneshot(request).await.unwrap();
        assert_eq!(screen.status(), StatusCode::OK);
        assert_eq!(screen.headers()[header::CACHE_CONTROL], "no-store");
        let cookie = screen.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(
            cookie.contains("HttpOnly")
                && cookie.contains("Secure")
                && cookie.contains("Path=/instance/agent/login")
        );
        let cookie = cookie.split(';').next().unwrap().to_string();
        let id = form_id(screen).await;
        let fields = format!("request_id={id}&action=signin&username=tester&password={PASSWORD}");
        let invalid = post_form(&cookie, "https://other.example", fields.clone());
        assert_eq!(
            router.clone().oneshot(invalid).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let invalid = post_form("rustwa_login=wrong", ORIGIN, fields.clone());
        assert_eq!(
            router.clone().oneshot(invalid).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        let wrong = post_form(
            &cookie,
            ORIGIN,
            format!("request_id={id}&action=signin&username=tester&password=incorrect"),
        );
        let retry = router.clone().oneshot(wrong).await.unwrap();
        assert_eq!(retry.status(), StatusCode::UNAUTHORIZED);
        let id = form_id(retry).await;
        let fields = format!("request_id={id}&action=signin&username=tester&password={PASSWORD}");
        let approval = router
            .clone()
            .oneshot(post_form(&cookie, ORIGIN, fields))
            .await
            .unwrap();
        assert_eq!(approval.status(), StatusCode::OK);
        let id = form_id(approval).await;
        let request = post_form(&cookie, ORIGIN, format!("request_id={id}&action=approve"));
        let redirect = router.clone().oneshot(request).await.unwrap();
        assert_eq!(redirect.status(), StatusCode::SEE_OTHER);
        let location = redirect.headers()[header::LOCATION].to_str().unwrap();
        assert!(location.starts_with(REDIRECT) && location.ends_with(STATE));
        let code = location
            .split_once("?code=")
            .unwrap()
            .1
            .split('&')
            .next()
            .unwrap();
        assert_eq!(
            router
                .clone()
                .oneshot(token_request(code, &"a".repeat(43)))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let issued = router
            .clone()
            .oneshot(token_request(code, VERIFIER))
            .await
            .unwrap();
        assert_eq!(issued.status(), StatusCode::OK);
        let credentials: Value =
            serde_json::from_slice(&to_bytes(issued.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(credentials["accounts"][0]["id"], "business");
        assert_eq!(credentials["accounts"][0]["allow_send"], false);
        assert_eq!(credentials["accounts"][1]["id"], "team");
        assert_eq!(credentials["accounts"][1]["allow_send"], true);
        assert_ne!(
            credentials["accounts"][0]["access_token"],
            credentials["accounts"][1]["access_token"]
        );
        assert_eq!(credentials["token_type"], "Bearer");
        assert_eq!(
            credentials["accounts"][0]["access_token"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
        assert_eq!(
            router
                .oneshot(token_request(code, VERIFIER))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_single_account_config_preserves_scope_and_listing_omits_password_material() {
        let salt = [1u8; 16];
        let digest = [2u8; 32];
        let old = json!({"session_id":"business","allow_send":true,"salt":salt,"digest":digest});
        let credential: Credential = serde_json::from_value(old).unwrap();
        assert_eq!(
            credential.grants,
            BTreeMap::from([("business".into(), true)])
        );
        let view = listing(BTreeMap::from([("tester".into(), credential)]));
        assert_eq!(
            serde_json::to_value(view.0).unwrap(),
            json!({"users":[{"username":"tester","accounts":[{"id":"business","allow_send":true}]}]})
        );
    }
}
