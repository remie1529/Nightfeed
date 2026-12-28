//! Native Rust Web Request Portal — shares Electron's exact `webPortal*` settings,
//! scrypt password hashes (`scrypt:<salt>:<hash>`), HMAC session cookies, CSRF tokens,
//! rate limiting, and CSP security headers.

use crate::imdb;
use crate::live_tv::pick_lan_ipv4;
use crate::store::append_log;
use crate::tvmaze;
use crate::types::{AppSettings, Movie, Show, TelegramRequest, WebPortalStatus};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::Utc;
use hmac::{Hmac, Mac};
use rand::RngCore;
use scrypt::{scrypt, Params as ScryptParams};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

type HmacSha256 = Hmac<Sha256>;

const COOKIE_NAME: &str = "nf_admin";
const SESSION_TTL_MS: i64 = 12 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub enum PortalEvent {
    NewRequest(TelegramRequest),
    ResolveRequest { id: String, action: String },
}

// ---------------------------------------------------------------------------
// Electron-Compatible scrypt Password Hashing & Verification
// ---------------------------------------------------------------------------

/// Matches Node.js `crypto.scryptSync(password, salt, 64)` (N=16384/log_n=14, r=8, p=1)
/// where `salt` is the 32-char hex string encoded as UTF-8 bytes.
pub fn hash_web_portal_password(password: &str) -> String {
    let mut salt_bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt_bytes);
    let salt_hex = hex::encode(salt_bytes);
    let params = ScryptParams::new(14, 8, 1, 64).expect("valid scrypt params");
    let mut derived = [0u8; 64];
    scrypt(password.as_bytes(), salt_hex.as_bytes(), &params, &mut derived)
        .expect("scrypt derivation");
    format!("scrypt:{}:{}", salt_hex, hex::encode(derived))
}

pub fn verify_web_portal_password(password: &str, stored: &str) -> bool {
    if password.is_empty() || stored.is_empty() {
        return false;
    }
    let parts: Vec<&str> = stored.split(':').collect();
    if parts.len() != 3 || parts[0] != "scrypt" {
        return false;
    }
    let Ok(expected) = hex::decode(parts[2]) else {
        return false;
    };
    if expected.len() != 64 {
        return false;
    }
    let Ok(params) = ScryptParams::new(14, 8, 1, 64) else {
        return false;
    };
    let mut derived = [0u8; 64];
    if scrypt(password.as_bytes(), parts[1].as_bytes(), &params, &mut derived).is_err() {
        return false;
    }
    derived.ct_eq(&expected[..]).into()
}

pub fn generate_session_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn sanitize_portal_url(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 1024 {
        return None;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        Some(s.to_string())
    } else {
        None
    }
}

fn sign_session(secret: &str, exp_ms: i64) -> String {
    let payload_json = serde_json::json!({ "exp": exp_ms }).to_string();
    let payload = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(payload.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{}.{}", payload, sig)
}

fn verify_session(secret: &str, token: Option<&str>) -> bool {
    let Some(tok) = token else {
        return false;
    };
    if secret.is_empty() {
        return false;
    }
    let Some((payload, sig)) = tok.split_once('.') else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(payload.as_bytes());
    let expected = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    let ok_sig: bool = sig.as_bytes().ct_eq(expected.as_bytes()).into();
    if !ok_sig {
        return false;
    }
    let Ok(decoded) = URL_SAFE_NO_PAD.decode(payload.as_bytes()) else {
        return false;
    };
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&decoded) else {
        return false;
    };
    let exp = val.get("exp").and_then(|v| v.as_i64()).unwrap_or(0);
    exp > Utc::now().timestamp_millis()
}

fn csrf_token_for(secret: &str, session_token: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(format!("csrf:{}", session_token).as_bytes());
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

fn parse_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(
                    urlencoding::decode(v.trim())
                        .map(|s| s.into_owned())
                        .unwrap_or_else(|_| v.trim().to_string()),
                );
            }
        }
    }
    None
}

fn verify_csrf(headers: &HeaderMap, secret: &str, provided: &str) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !host.is_empty() {
            let stripped = origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
                .unwrap_or(origin)
                .split('/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if stripped != host {
                return false;
            }
        }
    }
    let session = parse_cookie(headers, COOKIE_NAME).unwrap_or_default();
    let expected = csrf_token_for(secret, &session);
    provided.as_bytes().ct_eq(expected.as_bytes()).into()
}

struct SlidingRateLimiter {
    max_hits: usize,
    window_ms: i64,
    hits: Mutex<HashMap<String, Vec<i64>>>,
}

impl SlidingRateLimiter {
    fn new(max_hits: usize, window_ms: i64) -> Self {
        Self {
            max_hits,
            window_ms,
            hits: Mutex::new(HashMap::new()),
        }
    }

    fn allow(&self, key: &str) -> Result<(), i64> {
        let now = Utc::now().timestamp_millis();
        let cutoff = now - self.window_ms;
        let mut map = self.hits.lock().unwrap();
        let entry = map.entry(key.to_string()).or_default();
        entry.retain(|t| *t > cutoff);
        if entry.len() >= self.max_hits {
            let oldest = entry.first().copied().unwrap_or(now);
            let retry_sec = ((oldest + self.window_ms - now) as f64 / 1000.0).ceil() as i64;
            return Err(retry_sec.max(1));
        }
        entry.push(now);
        Ok(())
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn with_security_headers(mut resp: Response, is_html: bool) -> Response {
    let h = resp.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    if is_html {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src http: https: data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'",
            ),
        );
    }
    resp
}

// ---------------------------------------------------------------------------
// Portal Manager + Server State
// ---------------------------------------------------------------------------

struct PortalShared {
    settings: AppSettings,
    shows: Vec<Show>,
    movies: Vec<Movie>,
    requests: Vec<TelegramRequest>,
    ephemeral_secret: String,
    listening: bool,
    last_error: Option<String>,
}

#[derive(Clone)]
pub struct WebPortalManager {
    rt: Handle,
    shared: Arc<RwLock<PortalShared>>,
    ev_tx: mpsc::UnboundedSender<PortalEvent>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    running_bind: Arc<Mutex<Option<(String, u16)>>>,
    login_limiter: Arc<SlidingRateLimiter>,
    request_limiter: Arc<SlidingRateLimiter>,
}

impl WebPortalManager {
    pub fn new(
        rt: Handle,
        settings: &AppSettings,
        shows: Vec<Show>,
        movies: Vec<Movie>,
        requests: Vec<TelegramRequest>,
        ev_tx: mpsc::UnboundedSender<PortalEvent>,
    ) -> Self {
        let shared = Arc::new(RwLock::new(PortalShared {
            settings: settings.clone(),
            shows,
            movies,
            requests,
            ephemeral_secret: generate_session_secret(),
            listening: false,
            last_error: None,
        }));
        let mgr = Self {
            rt,
            shared,
            ev_tx,
            shutdown_tx: Arc::new(Mutex::new(None)),
            running_bind: Arc::new(Mutex::new(None)),
            login_limiter: Arc::new(SlidingRateLimiter::new(8, 15 * 60 * 1000)),
            request_limiter: Arc::new(SlidingRateLimiter::new(20, 10 * 60 * 1000)),
        };
        mgr.sync(settings.clone());
        mgr
    }

    pub fn update_snapshot(
        &self,
        settings: AppSettings,
        shows: Vec<Show>,
        movies: Vec<Movie>,
        requests: Vec<TelegramRequest>,
    ) {
        {
            let mut st = self.shared.write().unwrap();
            st.settings = settings.clone();
            st.shows = shows;
            st.movies = movies;
            st.requests = requests;
        }
        self.sync(settings);
    }

    pub fn sync(&self, settings: AppSettings) {
        if !settings.web_portal_enabled {
            self.stop();
            return;
        }
        let target = (
            if settings.web_portal_bind == "lan" {
                "0.0.0.0".to_string()
            } else {
                "127.0.0.1".to_string()
            },
            if settings.web_portal_port > 0 {
                settings.web_portal_port
            } else {
                8787
            },
        );
        let already = {
            let cur = self.running_bind.lock().unwrap();
            cur.as_ref() == Some(&target) && self.shared.read().unwrap().listening
        };
        if already {
            return;
        }
        self.stop();
        let (tx, rx) = oneshot::channel::<()>();
        *self.shutdown_tx.lock().unwrap() = Some(tx);
        *self.running_bind.lock().unwrap() = Some(target.clone());

        let mgr = self.clone();
        self.rt.spawn(async move {
            let ip: Ipv4Addr = target.0.parse().unwrap_or(Ipv4Addr::LOCALHOST);
            let addr = SocketAddr::new(IpAddr::V4(ip), target.1);
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    {
                        let mut st = mgr.shared.write().unwrap();
                        st.listening = true;
                        st.last_error = None;
                    }
                    append_log("portal", &format!("Web Request Portal listening on http://{}", addr));
                    let app = Router::new()
                        .route("/", get(handle_request_page))
                        .route("/request", get(handle_request_page))
                        .route("/admin", get(handle_admin_page))
                        .route("/admin/login", post(handle_admin_login))
                        .route("/admin/logout", post(handle_admin_logout))
                        .route("/admin/approve", post(handle_admin_approve))
                        .route("/admin/deny", post(handle_admin_deny))
                        .route("/api/search", post(handle_api_search))
                        .route("/api/request", post(handle_api_request))
                        .route("/api/my-requests", get(handle_api_my_requests))
                        .route("/api/request/{id}", get(handle_api_request_by_id))
                        .route("/api/admin/requests", get(handle_api_admin_requests))
                        .with_state(mgr.clone());

                    let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
                        let _ = rx.await;
                    });
                    if let Err(e) = serve.await {
                        let mut st = mgr.shared.write().unwrap();
                        st.last_error = Some(e.to_string());
                    }
                    let mut st = mgr.shared.write().unwrap();
                    st.listening = false;
                }
                Err(e) => {
                    let msg = format!("Web Portal bind error on {}: {}", addr, e);
                    append_log("portal", &msg);
                    let mut st = mgr.shared.write().unwrap();
                    st.listening = false;
                    st.last_error = Some(msg);
                }
            }
        });
    }

    pub fn stop(&self) {
        if let Some(tx) = self.shutdown_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        *self.running_bind.lock().unwrap() = None;
        if let Ok(mut st) = self.shared.write() {
            st.listening = false;
        }
    }

    pub fn status(&self) -> WebPortalStatus {
        let st = self.shared.read().unwrap();
        let port = if st.settings.web_portal_port > 0 {
            st.settings.web_portal_port
        } else {
            8787
        };
        let mut urls = vec![format!("http://127.0.0.1:{}", port)];
        if st.settings.web_portal_bind == "lan" {
            if let Some(lan) = pick_lan_ipv4() {
                urls.push(format!("http://{}:{}", lan, port));
            }
        }
        WebPortalStatus {
            enabled: st.settings.web_portal_enabled,
            listening: st.listening,
            port,
            bind: st.settings.web_portal_bind.clone(),
            urls,
            last_error: st.last_error.clone(),
            password_set: !st.settings.web_portal_admin_password_hash.trim().is_empty(),
        }
    }

    fn session_secret(&self) -> String {
        let st = self.shared.read().unwrap();
        if !st.settings.web_portal_session_secret.trim().is_empty() {
            st.settings.web_portal_session_secret.clone()
        } else {
            st.ephemeral_secret.clone()
        }
    }

    fn is_authed(&self, headers: &HeaderMap) -> bool {
        let secret = self.session_secret();
        let tok = parse_cookie(headers, COOKIE_NAME);
        verify_session(&secret, tok.as_deref())
    }
}

// ---------------------------------------------------------------------------
// Route Handlers
// ---------------------------------------------------------------------------

async fn handle_request_page() -> Response {
    with_security_headers(
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            REQUEST_HTML.to_string(),
        )
            .into_response(),
        true,
    )
}

async fn handle_admin_page(State(mgr): State<WebPortalManager>, headers: HeaderMap) -> Response {
    if !mgr.is_authed(&headers) {
        return with_security_headers(
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                render_admin_login(None),
            )
                .into_response(),
            true,
        );
    }
    let secret = mgr.session_secret();
    let sess = parse_cookie(&headers, COOKIE_NAME).unwrap_or_default();
    let csrf = csrf_token_for(&secret, &sess);
    let requests = mgr.shared.read().unwrap().requests.clone();
    with_security_headers(
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            render_admin_dashboard(&requests, &csrf),
        )
            .into_response(),
        true,
    )
}

#[derive(Deserialize)]
struct LoginForm {
    password: String,
}

async fn handle_admin_login(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let key = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("local");
    if let Err(retry) = mgr.login_limiter.allow(key) {
        return with_security_headers(
            (
                StatusCode::TOO_MANY_REQUESTS,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                render_admin_login(Some(&format!(
                    "Too many login attempts. Try again in {}s.",
                    retry
                ))),
            )
                .into_response(),
            true,
        );
    }
    let hash = mgr
        .shared
        .read()
        .unwrap()
        .settings
        .web_portal_admin_password_hash
        .clone();
    if hash.trim().is_empty() {
        return with_security_headers(
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                render_admin_login(Some("Set an admin password in Nightfeed Settings first.")),
            )
                .into_response(),
            true,
        );
    }
    if !verify_web_portal_password(&form.password, &hash) {
        return with_security_headers(
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                render_admin_login(Some("Invalid password.")),
            )
                .into_response(),
            true,
        );
    }
    let secret = mgr.session_secret();
    let token = sign_session(&secret, Utc::now().timestamp_millis() + SESSION_TTL_MS);
    let cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        COOKIE_NAME,
        urlencoding::encode(&token),
        SESSION_TTL_MS / 1000
    );
    let mut resp = Redirect::to("/admin").into_response();
    if let Ok(val) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, val);
    }
    with_security_headers(resp, false)
}

#[derive(Deserialize)]
struct CsrfForm {
    #[serde(default)]
    csrf: String,
    #[serde(default)]
    id: String,
}

async fn handle_admin_logout(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    if mgr.is_authed(&headers) && !verify_csrf(&headers, &mgr.session_secret(), &form.csrf) {
        return with_security_headers((StatusCode::FORBIDDEN, "Invalid CSRF token").into_response(), false);
    }
    let mut resp = Redirect::to("/admin").into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("nf_admin=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
    );
    with_security_headers(resp, false)
}

async fn handle_admin_approve(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    handle_admin_resolve(mgr, headers, form, "approved").await
}

async fn handle_admin_deny(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    Form(form): Form<CsrfForm>,
) -> Response {
    handle_admin_resolve(mgr, headers, form, "denied").await
}

async fn handle_admin_resolve(
    mgr: WebPortalManager,
    headers: HeaderMap,
    form: CsrfForm,
    action: &str,
) -> Response {
    if !mgr.is_authed(&headers) {
        return with_security_headers(Redirect::to("/admin").into_response(), false);
    }
    if !verify_csrf(&headers, &mgr.session_secret(), &form.csrf) {
        return with_security_headers((StatusCode::FORBIDDEN, "Invalid CSRF token").into_response(), false);
    }
    let id = form.id.trim().to_string();
    if !id.is_empty() {
        let _ = mgr.ev_tx.send(PortalEvent::ResolveRequest {
            id,
            action: action.to_string(),
        });
    }
    with_security_headers(Redirect::to("/admin").into_response(), false)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiSearchReq {
    media_type: Option<String>,
    query: Option<String>,
}

async fn handle_api_search(
    State(mgr): State<WebPortalManager>,
    Json(body): Json<ApiSearchReq>,
) -> Response {
    let query = body.query.unwrap_or_default().trim().chars().take(200).collect::<String>();
    if query.is_empty() {
        return with_security_headers(
            (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": "Query required" })))
                .into_response(),
            false,
        );
    }
    let media_type = if body.media_type.as_deref() == Some("movie") {
        "movie"
    } else {
        "show"
    };

    if media_type == "movie" {
        match imdb::search_movies(&query).await {
            Ok(list) => {
                let st = mgr.shared.read().unwrap();
                let results: Vec<serde_json::Value> = list
                    .into_iter()
                    .take(12)
                    .map(|m| {
                        let in_lib = st.movies.iter().any(|x| x.tmdb_id == m.id);
                        serde_json::json!({
                            "id": m.id,
                            "title": m.title,
                            "overview": m.overview,
                            "releaseYear": m.release_year,
                            "posterUrl": m.poster_url,
                            "inLibrary": in_lib,
                        })
                    })
                    .collect();
                with_security_headers(
                    Json(serde_json::json!({ "ok": true, "results": results })).into_response(),
                    false,
                )
            }
            Err(e) => with_security_headers(
                (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": e.to_string() })))
                    .into_response(),
                false,
            ),
        }
    } else {
        match tvmaze::search_shows(&query).await {
            Ok(list) => {
                let st = mgr.shared.read().unwrap();
                let results: Vec<serde_json::Value> = list
                    .into_iter()
                    .take(12)
                    .map(|s| {
                        let in_lib = st.shows.iter().any(|x| x.tmdb_id == s.id);
                        serde_json::json!({
                            "id": s.id,
                            "name": s.name,
                            "overview": s.overview,
                            "firstAirDate": s.first_air_date,
                            "posterUrl": s.poster_url,
                            "inLibrary": in_lib,
                        })
                    })
                    .collect();
                with_security_headers(
                    Json(serde_json::json!({ "ok": true, "results": results })).into_response(),
                    false,
                )
            }
            Err(e) => with_security_headers(
                (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "ok": false, "message": e.to_string() })))
                    .into_response(),
                false,
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiSubmitReq {
    media_type: Option<String>,
    media_id: i64,
    title: String,
    year: Option<i32>,
    overview: Option<String>,
    poster_url: Option<String>,
    requester_name: Option<String>,
    requester_client_id: Option<String>,
}

async fn handle_api_request(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    Json(body): Json<ApiSubmitReq>,
) -> Response {
    let key = headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("local");
    if mgr.request_limiter.allow(key).is_err() {
        return with_security_headers(
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({ "ok": false, "message": "Too many requests. Please wait a moment." })),
            )
                .into_response(),
            false,
        );
    }
    let title: String = body.title.trim().chars().take(200).collect();
    if body.media_id <= 0 || title.is_empty() {
        return with_security_headers(
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "message": "mediaId and title required" })),
            )
                .into_response(),
            false,
        );
    }
    let media_type = if body.media_type.as_deref() == Some("movie") {
        "movie"
    } else {
        "show"
    };
    {
        let st = mgr.shared.read().unwrap();
        let in_lib = if media_type == "movie" {
            st.movies.iter().any(|m| m.tmdb_id == body.media_id)
        } else {
            st.shows.iter().any(|s| s.tmdb_id == body.media_id)
        };
        if in_lib {
            return with_security_headers(
                Json(serde_json::json!({
                    "ok": false,
                    "alreadyAvailable": true,
                    "message": format!("Already available in the library: {}", title)
                }))
                .into_response(),
                false,
            );
        }
    }

    let req_item = TelegramRequest {
        id: format!("web-{}", Utc::now().timestamp_millis()),
        media_type: media_type.into(),
        media_id: body.media_id,
        title: title.clone(),
        year: body.year,
        overview: body
            .overview
            .map(|s| s.trim().chars().take(2000).collect()),
        poster_url: sanitize_portal_url(body.poster_url.as_deref()),
        requester_chat_id: 0,
        requester_name: body
            .requester_name
            .map(|s| s.trim().chars().take(80).collect())
            .filter(|s: &String| !s.is_empty())
            .or_else(|| Some("Web guest".into())),
        requester_client_id: body
            .requester_client_id
            .map(|s| s.trim().chars().take(80).collect())
            .filter(|s: &String| !s.is_empty()),
        status: "pending".into(),
        created_at: Utc::now().to_rfc3339(),
        resolved_at: None,
        resolved_by_chat_id: None,
        source: Some("web".into()),
        extra: Default::default(),
    };
    let _ = mgr.ev_tx.send(PortalEvent::NewRequest(req_item.clone()));
    with_security_headers(
        Json(serde_json::json!({
            "ok": true,
            "message": format!("Request submitted: {}", title),
            "request": req_item
        }))
        .into_response(),
        false,
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientIdQuery {
    client_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicRequestView {
    id: String,
    title: String,
    year: Option<i32>,
    status: String,
    media_type: String,
    poster_url: Option<String>,
    created_at: String,
    resolved_at: Option<String>,
}

async fn handle_api_my_requests(
    State(mgr): State<WebPortalManager>,
    Query(q): Query<ClientIdQuery>,
) -> Response {
    let cid = q.client_id.unwrap_or_default().trim().to_string();
    if cid.len() < 8 {
        return with_security_headers(
            (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "ok": false, "message": "clientId required" })))
                .into_response(),
            false,
        );
    }
    let st = mgr.shared.read().unwrap();
    let mine: Vec<PublicRequestView> = st
        .requests
        .iter()
        .rev()
        .filter(|r| r.source.as_deref() == Some("web") && r.requester_client_id.as_deref() == Some(cid.as_str()))
        .take(50)
        .map(|r| PublicRequestView {
            id: r.id.clone(),
            title: r.title.clone(),
            year: r.year,
            status: r.status.clone(),
            media_type: r.media_type.clone(),
            poster_url: sanitize_portal_url(r.poster_url.as_deref()),
            created_at: r.created_at.clone(),
            resolved_at: r.resolved_at.clone(),
        })
        .collect();
    with_security_headers(
        Json(serde_json::json!({ "ok": true, "requests": mine })).into_response(),
        false,
    )
}

async fn handle_api_request_by_id(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ClientIdQuery>,
) -> Response {
    let st = mgr.shared.read().unwrap();
    let Some(r) = st.requests.iter().find(|x| x.id == id) else {
        return with_security_headers(
            (StatusCode::NOT_FOUND, Json(serde_json::json!({ "ok": false, "message": "Not found" })))
                .into_response(),
            false,
        );
    };
    let cid = q.client_id.unwrap_or_default();
    let owns = r.source.as_deref() == Some("web")
        && r.requester_client_id.as_deref() == Some(cid.as_str())
        && !cid.is_empty();
    if !owns && !mgr.is_authed(&headers) {
        return with_security_headers(
            (StatusCode::FORBIDDEN, Json(serde_json::json!({ "ok": false, "message": "Forbidden" })))
                .into_response(),
            false,
        );
    }
    with_security_headers(
        Json(serde_json::json!({
            "ok": true,
            "request": PublicRequestView {
                id: r.id.clone(),
                title: r.title.clone(),
                year: r.year,
                status: r.status.clone(),
                media_type: r.media_type.clone(),
                poster_url: sanitize_portal_url(r.poster_url.as_deref()),
                created_at: r.created_at.clone(),
                resolved_at: r.resolved_at.clone(),
            }
        }))
        .into_response(),
        false,
    )
}

async fn handle_api_admin_requests(
    State(mgr): State<WebPortalManager>,
    headers: HeaderMap,
) -> Response {
    if !mgr.is_authed(&headers) {
        return with_security_headers(
            (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "ok": false, "message": "Unauthorized" })))
                .into_response(),
            false,
        );
    }
    let list: Vec<TelegramRequest> = mgr
        .shared
        .read()
        .unwrap()
        .requests
        .iter()
        .rev()
        .take(100)
        .cloned()
        .collect();
    with_security_headers(
        Json(serde_json::json!({ "ok": true, "requests": list })).into_response(),
        false,
    )
}

// ---------------------------------------------------------------------------
// Minimal Clean Nightfeed Dark HTML Templates
// ---------------------------------------------------------------------------

fn render_admin_login(error: Option<&str>) -> String {
    let err_html = error
        .map(|e| format!("<div class=\"err\">{}</div>", escape_html(e)))
        .unwrap_or_default();
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
        <title>Admin · Nightfeed</title><style>\
        body{{margin:0;background:#121212;color:#e8e6e3;font-family:system-ui,sans-serif;padding:2rem}}\
        .box{{max-width:420px;margin:3rem auto;background:#1a1a1a;border:1px solid #2a2a2a;border-radius:12px;padding:1.5rem}}\
        h1{{color:#d4a017;margin-top:0}}input,button{{width:100%;padding:.65rem;border-radius:8px;box-sizing:border-box;font:inherit}}\
        input{{background:#0e0e0e;border:1px solid #333;color:#fff;margin:.5rem 0 1rem}}\
        button{{background:#d4a017;color:#111;border:none;font-weight:600;cursor:pointer}}\
        .err{{background:#2b1616;border:1px solid #c45c5c;color:#f0c0c0;padding:.6rem;border-radius:8px;margin-bottom:1rem}}\
        a{{color:#d4a017}}\
        </style></head><body><div class=\"box\"><h1>Nightfeed Admin</h1>{}\
        <form method=\"POST\" action=\"/admin/login\"><label>Admin password</label>\
        <input type=\"password\" name=\"password\" required autofocus />\
        <button type=\"submit\">Sign in</button></form>\
        <p style=\"margin-top:1rem\"><a href=\"/request\">← Back to Request portal</a></p></div></body></html>",
        err_html
    )
}

fn render_admin_dashboard(requests: &[TelegramRequest], csrf: &str) -> String {
    let pending: Vec<&TelegramRequest> = requests
        .iter()
        .rev()
        .filter(|r| r.status == "pending")
        .take(50)
        .collect();
    let recent: Vec<&TelegramRequest> = requests
        .iter()
        .rev()
        .filter(|r| r.status != "pending")
        .take(30)
        .collect();

    let mut pending_rows = String::new();
    for r in &pending {
        let who = r.requester_name.as_deref().unwrap_or("User");
        pending_rows.push_str(&format!(
            "<tr><td><b>{}</b> ({})</td><td>{}</td><td>\
            <form method=\"POST\" action=\"/admin/approve\" style=\"display:inline\">\
            <input type=\"hidden\" name=\"csrf\" value=\"{}\"/><input type=\"hidden\" name=\"id\" value=\"{}\"/>\
            <button class=\"ok\" type=\"submit\">Approve</button></form> \
            <form method=\"POST\" action=\"/admin/deny\" style=\"display:inline\">\
            <input type=\"hidden\" name=\"csrf\" value=\"{}\"/><input type=\"hidden\" name=\"id\" value=\"{}\"/>\
            <button class=\"bad\" type=\"submit\">Deny</button></form></td></tr>",
            escape_html(&r.title),
            escape_html(&r.media_type),
            escape_html(who),
            escape_html(csrf),
            escape_html(&r.id),
            escape_html(csrf),
            escape_html(&r.id),
        ));
    }
    if pending_rows.is_empty() {
        pending_rows.push_str("<tr><td colspan=\"3\" style=\"color:#999\">No pending requests.</td></tr>");
    }

    let mut recent_rows = String::new();
    for r in &recent {
        recent_rows.push_str(&format!(
            "<tr><td>{} ({})</td><td>{}</td><td>{}</td></tr>",
            escape_html(&r.title),
            escape_html(&r.media_type),
            escape_html(r.requester_name.as_deref().unwrap_or("User")),
            escape_html(&r.status)
        ));
    }

    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
        <title>Admin · Nightfeed</title><style>\
        body{{margin:0;background:#121212;color:#e8e6e3;font-family:system-ui,sans-serif;padding:1.5rem}}\
        .wrap{{max-width:960px;margin:0 auto}}.top{{display:flex;justify-content:space-between;align-items:center;margin-bottom:1.2rem}}\
        h1{{color:#d4a017;margin:0}}a{{color:#d4a017}}table{{width:100%;border-collapse:collapse;background:#1a1a1a;border-radius:10px;overflow:hidden;margin-bottom:1.5rem}}\
        th,td{{padding:.7rem;border-bottom:1px solid #2a2a2a;text-align:left}}\
        button{{padding:.4rem .75rem;border-radius:6px;border:1px solid #444;background:#222;color:#fff;cursor:pointer}}\
        button.ok{{border-color:#6a9a6a;color:#c8e0c8}}button.bad{{border-color:#c45c5c;color:#f0c0c0}}\
        </style></head><body><div class=\"wrap\"><div class=\"top\"><h1>Nightfeed Requests Admin</h1><div>\
        <a href=\"/request\" style=\"margin-right:1rem\">Request portal</a>\
        <form method=\"POST\" action=\"/admin/logout\" style=\"display:inline\"><input type=\"hidden\" name=\"csrf\" value=\"{}\"/><button type=\"submit\">Log out</button></form>\
        </div></div><h2>Pending ({})</h2><table><thead><tr><th>Title</th><th>From</th><th>Actions</th></tr></thead><tbody>{}</tbody></table>\
        <h2>Recent</h2><table><thead><tr><th>Title</th><th>From</th><th>Status</th></tr></thead><tbody>{}</tbody></table></div></body></html>",
        escape_html(csrf),
        pending.len(),
        pending_rows,
        recent_rows
    )
}

const REQUEST_HTML: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Request · Nightfeed</title><style>
body{margin:0;background:#121212;color:#e8e6e3;font-family:system-ui,sans-serif}
.wrap{max-width:860px;margin:0 auto;padding:1.5rem}.top{display:flex;justify-content:space-between;align-items:center;margin-bottom:1.2rem}
h1{color:#d4a017;margin:0}a{color:#d4a017;text-decoration:none}
.card{background:#1a1a1a;border:1px solid #2a2a2a;border-radius:12px;padding:1rem;margin-bottom:1rem}
.row{display:flex;gap:.5rem;flex-wrap:wrap;align-items:center}
input{flex:1;background:#0e0e0e;border:1px solid #333;color:#fff;padding:.6rem .75rem;border-radius:8px;font:inherit}
button{padding:.55rem .9rem;border-radius:8px;border:1px solid #3a3a3a;background:#222;color:#fff;cursor:pointer;font:inherit}
button.primary{background:#d4a017;border-color:#d4a017;color:#111;font-weight:600}
.item{display:flex;gap:.8rem;align-items:center;padding:.7rem;border:1px solid #2a2a2a;border-radius:10px;background:#161616;margin-bottom:.6rem}
.item img{width:56px;height:84px;object-fit:cover;border-radius:6px;background:#090909}
.msg{margin-top:.7rem;padding:.6rem;border-radius:8px;border:1px solid #444;background:#1e1c14}
.badge{font-size:.75rem;padding:.15rem .45rem;border-radius:999px;border:1px solid #555;text-transform:uppercase}
</style></head><body><div class="wrap">
<div class="top"><h1>Nightfeed</h1><a href="/admin">Admin</a></div>
<div class="card">
  <div class="row" style="margin-bottom:.7rem">
    <button id="tShow" class="primary">TV Show</button>
    <button id="tMovie">Movie</button>
    <input id="who" placeholder="Your name (optional)" style="max-width:220px" />
  </div>
  <div class="row">
    <input id="q" placeholder="Search TV shows or movies…" autofocus />
    <button id="go" class="primary">Search</button>
  </div>
  <div id="msg"></div>
</div>
<div id="hist" class="card" style="display:none"></div>
<div id="res"></div>
</div>
<script>
(function(){
  const $ = id => document.getElementById(id);
  let mediaType = 'show';
  function cid(){
    let id = localStorage.getItem('nf_client_id');
    if(!id || id.length < 8){ id = 'c' + Date.now().toString(36) + Math.random().toString(36).slice(2,10); localStorage.setItem('nf_client_id', id); }
    return id;
  }
  function esc(s){ return String(s||'').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;'); }
  function setMsg(t){ $('msg').innerHTML = t ? '<div class="msg">'+esc(t)+'</div>' : ''; }
  $('tShow').onclick = ()=>{ mediaType='show'; $('tShow').className='primary'; $('tMovie').className=''; };
  $('tMovie').onclick = ()=>{ mediaType='movie'; $('tMovie').className='primary'; $('tShow').className=''; };
  async function loadHist(){
    try{
      const r = await fetch('/api/my-requests?clientId='+encodeURIComponent(cid()));
      const d = await r.json();
      if(!d.ok || !d.requests.length){ $('hist').style.display='none'; return; }
      $('hist').style.display='block';
      $('hist').innerHTML = '<h3 style="margin-top:0">Your requests</h3>' + d.requests.map(x =>
        '<div class="item"><div style="flex:1"><b>'+esc(x.title)+'</b> ('+esc(x.mediaType)+')</div><span class="badge">'+esc(x.status)+'</span></div>'
      ).join('');
    }catch(_){}
  }
  async function search(){
    const q = $('q').value.trim(); if(!q) return;
    setMsg('Searching…');
    const r = await fetch('/api/search',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({mediaType,query:q})});
    const d = await r.json();
    if(!d.ok){ setMsg(d.message||'Search failed'); return; }
    setMsg('');
    $('res').innerHTML = (d.results||[]).map((x,i) => {
      const title = x.title || x.name;
      const year = x.releaseYear || (x.firstAirDate ? Number(x.firstAirDate.slice(0,4)) : null);
      const img = x.posterUrl ? '<img src="'+esc(x.posterUrl)+'" />' : '';
      const btn = x.inLibrary ? '<span class="badge">In library</span>' : '<button class="primary" data-i="'+i+'">Request</button>';
      return '<div class="item">'+img+'<div style="flex:1"><b>'+esc(title)+'</b>'+(year?' ('+year+')':'')+'<div style="color:#9a9690;font-size:.85rem">'+esc((x.overview||'').slice(0,180))+'</div></div>'+btn+'</div>';
    }).join('');
    $('res').querySelectorAll('button[data-i]').forEach(b => {
      b.onclick = async () => {
        const x = d.results[Number(b.dataset.i)];
        const title = x.title || x.name;
        const year = x.releaseYear || (x.firstAirDate ? Number(x.firstAirDate.slice(0,4)) : null);
        b.disabled = true;
        const rr = await fetch('/api/request',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({
          mediaType, mediaId: x.id, title, year, overview: x.overview, posterUrl: x.posterUrl,
          requesterName: $('who').value.trim(), requesterClientId: cid()
        })});
        const dd = await rr.json();
        setMsg(dd.message || (dd.ok ? 'Requested!' : 'Failed'));
        loadHist();
      };
    });
  }
  $('go').onclick = search;
  $('q').onkeydown = e => { if(e.key === 'Enter') search(); };
  loadHist();
})();
</script></body></html>"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrypt_hash_and_verify_roundtrip() {
        let hash = hash_web_portal_password("nightfeed-secret-42");
        assert!(hash.starts_with("scrypt:"));
        assert_eq!(hash.split(':').count(), 3);
        assert!(verify_web_portal_password("nightfeed-secret-42", &hash));
        assert!(!verify_web_portal_password("wrong-password", &hash));
    }

    #[test]
    fn hmac_session_and_rate_limiter_work() {
        let secret = generate_session_secret();
        let tok = sign_session(&secret, Utc::now().timestamp_millis() + 60_000);
        assert!(verify_session(&secret, Some(&tok)));
        assert!(!verify_session("different-secret", Some(&tok)));

        let expired = sign_session(&secret, Utc::now().timestamp_millis() - 1000);
        assert!(!verify_session(&secret, Some(&expired)));

        let lim = SlidingRateLimiter::new(2, 60_000);
        assert!(lim.allow("1.2.3.4").is_ok());
        assert!(lim.allow("1.2.3.4").is_ok());
        assert!(lim.allow("1.2.3.4").is_err());
    }
}
