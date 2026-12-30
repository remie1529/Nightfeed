//! Native Rust MCP Streamable HTTP Server (`http://127.0.0.1:<mcpPort>/mcp`).
//! Uses Electron's exact `mcpEnabled`, `mcpPort`, `mcpToken` settings and writes
//! `%APPDATA%\Nightfeed\mcp.json` so existing AI agents keep working seamlessly.
//! Never exposes bot tokens, passwords, or VPN profiles.

use crate::imdb;
use crate::search;
use crate::store::{app_data_dir, append_log};
use crate::tvmaze;
use crate::types::{AppSettings, DownloadItem, Movie, QualityRules, Show, TelegramRequest, APP_VERSION};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use rand::RngCore;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, RwLock};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};

const PROTOCOL: &str = "2025-03-26";
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_BATCH_SIZE: usize = 50;

#[derive(Debug, Clone)]
pub enum McpEvent {
    AddShow {
        maze_id: i64,
    },
    RemoveShow {
        maze_id: i64,
    },
    SetEpisodeStatus {
        maze_id: i64,
        season: i32,
        episode: i32,
        status: String,
    },
    DownloadEpisode {
        maze_id: i64,
        season: i32,
        episode: i32,
        magnet: Option<String>,
        ignore_min_size: bool,
    },
    AddMovie {
        movie_id: i64,
    },
    RemoveMovie {
        movie_id: i64,
    },
    DownloadMovie {
        movie_id: i64,
        magnet: Option<String>,
        ignore_min_size: bool,
    },
    PauseDownload {
        id: String,
    },
    ResumeDownload {
        id: String,
    },
    CancelDownload {
        id: String,
    },
    ResolveRequest {
        id: String,
        action: String,
    },
    RefreshShow {
        maze_id: i64,
    },
    RefreshMovie {
        movie_id: i64,
    },
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct McpStatus {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    pub url: String,
    pub error: Option<String>,
}

pub fn generate_mcp_token() -> String {
    let mut b = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut b);
    hex::encode(b)
}

pub fn token_ok(header_val: &str, expected: &str) -> bool {
    let exp = expected.trim();
    if exp.is_empty() {
        return false;
    }
    let trimmed = header_val.trim();
    let got = if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("bearer ") {
        trimmed[7..].trim()
    } else {
        trimmed
    };
    if got.len() != exp.len() {
        return false;
    }
    got.as_bytes().ct_eq(exp.as_bytes()).into()
}

fn write_mcp_json(port: u16, token: &str) {
    let dir = app_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let cfg = json!({
        "url": format!("http://127.0.0.1:{}/mcp", port),
        "token": token.trim(),
    });
    if let Ok(text) = serde_json::to_string_pretty(&cfg) {
        let _ = std::fs::write(dir.join("mcp.json"), text);
    }
}

struct McpShared {
    settings: AppSettings,
    shows: Vec<Show>,
    movies: Vec<Movie>,
    downloads: Vec<DownloadItem>,
    requests: Vec<TelegramRequest>,
    running: bool,
    actual_port: u16,
    last_error: Option<String>,
}

#[derive(Clone)]
pub struct McpManager {
    rt: Handle,
    shared: Arc<RwLock<McpShared>>,
    ev_tx: mpsc::UnboundedSender<McpEvent>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    running_port: Arc<Mutex<Option<u16>>>,
}

impl McpManager {
    pub fn new(
        rt: Handle,
        settings: &AppSettings,
        shows: Vec<Show>,
        movies: Vec<Movie>,
        requests: Vec<TelegramRequest>,
        ev_tx: mpsc::UnboundedSender<McpEvent>,
    ) -> Self {
        let shared = Arc::new(RwLock::new(McpShared {
            settings: settings.clone(),
            shows,
            movies,
            downloads: Vec::new(),
            requests,
            running: false,
            actual_port: settings.mcp_port,
            last_error: None,
        }));
        let mgr = Self {
            rt,
            shared,
            ev_tx,
            shutdown_tx: Arc::new(Mutex::new(None)),
            running_port: Arc::new(Mutex::new(None)),
        };
        mgr.sync(settings.clone());
        mgr
    }

    pub fn update_snapshot(
        &self,
        settings: AppSettings,
        shows: Vec<Show>,
        movies: Vec<Movie>,
        downloads: Vec<DownloadItem>,
        requests: Vec<TelegramRequest>,
    ) {
        {
            let mut st = self.shared.write().unwrap();
            st.settings = settings.clone();
            st.shows = shows;
            st.movies = movies;
            st.downloads = downloads;
            st.requests = requests;
        }
        self.sync(settings);
    }

    pub fn sync(&self, settings: AppSettings) {
        if !settings.mcp_enabled {
            self.stop();
            return;
        }
        let token = settings.mcp_token.trim().to_string();
        if token.len() < 16 {
            self.stop();
            if let Ok(mut st) = self.shared.write() {
                st.last_error = Some("MCP token is missing".into());
            }
            return;
        }
        let port = if settings.mcp_port > 0 {
            settings.mcp_port
        } else {
            47321
        };
        let already = {
            let cur = self.running_port.lock().unwrap();
            *cur == Some(port) && self.shared.read().unwrap().running
        };
        if already {
            write_mcp_json(port, &token);
            return;
        }

        self.stop();
        let (tx, rx) = oneshot::channel::<()>();
        *self.shutdown_tx.lock().unwrap() = Some(tx);
        *self.running_port.lock().unwrap() = Some(port);

        let mgr = self.clone();
        self.rt.spawn(async move {
            let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    write_mcp_json(port, &token);
                    {
                        let mut st = mgr.shared.write().unwrap();
                        st.running = true;
                        st.actual_port = port;
                        st.last_error = None;
                    }
                    append_log("mcp", &format!("MCP server listening on http://{}/mcp", addr));
                    let app = Router::new()
                        .route("/mcp", post(handle_mcp_post))
                        .route("/mcp", get(handle_mcp_get))
                        .route("/mcp", delete(handle_mcp_delete))
                        .with_state(mgr.clone());
                    let serve = axum::serve(listener, app).with_graceful_shutdown(async move {
                        let _ = rx.await;
                    });
                    if let Err(e) = serve.await {
                        let mut st = mgr.shared.write().unwrap();
                        st.last_error = Some(e.to_string());
                    }
                    let mut st = mgr.shared.write().unwrap();
                    st.running = false;
                }
                Err(e) => {
                    let msg = format!("Failed to bind MCP on {}: {}", addr, e);
                    append_log("mcp", &msg);
                    let mut st = mgr.shared.write().unwrap();
                    st.running = false;
                    st.last_error = Some(msg);
                }
            }
        });
    }

    pub fn stop(&self) {
        if let Some(tx) = self.shutdown_tx.lock().unwrap().take() {
            let _ = tx.send(());
        }
        *self.running_port.lock().unwrap() = None;
        if let Ok(mut st) = self.shared.write() {
            st.running = false;
        }
    }

    pub fn status(&self) -> McpStatus {
        let st = self.shared.read().unwrap();
        let port = if st.actual_port > 0 {
            st.actual_port
        } else {
            47321
        };
        McpStatus {
            enabled: st.settings.mcp_enabled,
            running: st.running,
            port,
            url: format!("http://127.0.0.1:{}/mcp", port),
            error: st.last_error.clone(),
        }
    }
}

fn check_auth(mgr: &McpManager, headers: &HeaderMap) -> bool {
    let expected = mgr.shared.read().unwrap().settings.mcp_token.clone();
    let got = headers
        .get(header::AUTHORIZATION)
        .or_else(|| headers.get("x-nightfeed-token"))
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    token_ok(got, &expected)
}

async fn handle_mcp_get(State(mgr): State<McpManager>, headers: HeaderMap) -> Response {
    if !check_auth(&mgr, &headers) {
        return (StatusCode::UNAUTHORIZED, r#"{"error":"Unauthorized"}"#).into_response();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        ": nightfeed\n\n",
    )
        .into_response()
}

async fn handle_mcp_delete(State(mgr): State<McpManager>, headers: HeaderMap) -> Response {
    if !check_auth(&mgr, &headers) {
        return (StatusCode::UNAUTHORIZED, r#"{"error":"Unauthorized"}"#).into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn handle_mcp_post(
    State(mgr): State<McpManager>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !check_auth(&mgr, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"Unauthorized"}"#,
        )
            .into_response();
    }
    if body.len() > MAX_BODY_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Request body too large"}}"#,
        )
            .into_response();
    }
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#,
            )
                .into_response();
        }
    };

    let is_batch = payload.is_array();
    let messages: Vec<Value> = if let Some(arr) = payload.as_array() {
        if arr.len() > MAX_BATCH_SIZE {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Batch too large"}}"#,
            )
                .into_response();
        }
        arr.clone()
    } else {
        vec![payload]
    };

    let mut replies = Vec::new();
    let mut new_session: Option<String> = None;

    for msg in messages {
        if msg.get("method").and_then(|v| v.as_str()) == Some("initialize") {
            let mut b = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut b);
            new_session = Some(hex::encode(b));
        }
        if let Some(reply) = dispatch_rpc(&mgr, &msg).await {
            replies.push(reply);
        }
    }

    if replies.is_empty() {
        return StatusCode::ACCEPTED.into_response();
    }
    let out_val = if is_batch {
        Value::Array(replies)
    } else {
        replies.into_iter().next().unwrap_or(Value::Null)
    };
    let mut resp = (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        out_val.to_string(),
    )
        .into_response();
    if let Some(sid) = new_session {
        if let Ok(val) = HeaderValue::from_str(&sid) {
            resp.headers_mut().insert("mcp-session-id", val);
        }
    }
    resp
}

pub fn tool_definitions() -> Vec<Value> {
    let empty = json!({ "type": "object", "properties": {} });
    vec![
        json!({ "name": "nightfeed_status", "description": "Library counts, active downloads, and pending requests.", "inputSchema": empty }),
        json!({ "name": "nightfeed_list_shows", "description": "TV shows in the library. Ids are TVMaze ids.", "inputSchema": empty }),
        json!({ "name": "nightfeed_get_show", "description": "One TV show, including seasons and episode statuses.", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" } }, "required": ["mazeId"] } }),
        json!({ "name": "nightfeed_search_shows", "description": "Search TVMaze for shows that can be added.", "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] } }),
        json!({ "name": "nightfeed_add_show", "description": "Add a TVMaze show to the library.", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" }, "policy": { "type": "string", "enum": ["all", "future", "manual"] } }, "required": ["mazeId"] } }),
        json!({ "name": "nightfeed_remove_show", "description": "Remove a TV show from the library (does not delete video files).", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" } }, "required": ["mazeId"] } }),
        json!({ "name": "nightfeed_set_episode_status", "description": "Set one episode to missing, downloaded, ignored, or upcoming.", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" }, "season": { "type": "number" }, "episode": { "type": "number" }, "status": { "type": "string", "enum": ["missing", "downloaded", "ignored", "upcoming"] } }, "required": ["mazeId", "season", "episode", "status"] } }),
        json!({ "name": "nightfeed_search_episode_torrents", "description": "Search torrents for one episode.", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" }, "season": { "type": "number" }, "episode": { "type": "number" } }, "required": ["mazeId", "season", "episode"] } }),
        json!({ "name": "nightfeed_download_episode", "description": "Download an episode (auto-pick best or explicit magnet).", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" }, "season": { "type": "number" }, "episode": { "type": "number" }, "magnet": { "type": "string" }, "ignoreMinSize": { "type": "boolean" } }, "required": ["mazeId", "season", "episode"] } }),
        json!({ "name": "nightfeed_list_movies", "description": "Movies in the library.", "inputSchema": empty }),
        json!({ "name": "nightfeed_get_movie", "description": "One movie by IMDb numeric id.", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_search_movies", "description": "Search IMDb for movies.", "inputSchema": { "type": "object", "properties": { "query": { "type": "string" } }, "required": ["query"] } }),
        json!({ "name": "nightfeed_add_movie", "description": "Add a movie by IMDb numeric id.", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_remove_movie", "description": "Remove a movie from the library.", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_search_movie_torrents", "description": "Search torrents for one movie.", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_download_movie", "description": "Download a movie (auto-pick best or explicit magnet).", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" }, "magnet": { "type": "string" }, "ignoreMinSize": { "type": "boolean" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_list_downloads", "description": "Active torrent downloads.", "inputSchema": empty }),
        json!({ "name": "nightfeed_pause_download", "description": "Pause a download by id.", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_resume_download", "description": "Resume a paused download by id.", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_cancel_download", "description": "Cancel a download by id.", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] } }),
        json!({ "name": "nightfeed_list_requests", "description": "Pending and recent user requests.", "inputSchema": empty }),
        json!({ "name": "nightfeed_resolve_request", "description": "Approve or deny a pending request.", "inputSchema": { "type": "object", "properties": { "id": { "type": "string" }, "action": { "type": "string", "enum": ["approved", "denied"] } }, "required": ["id", "action"] } }),
        json!({ "name": "nightfeed_refresh_show", "description": "Refresh TVMaze metadata & local file statuses for one show.", "inputSchema": { "type": "object", "properties": { "mazeId": { "type": "number" } }, "required": ["mazeId"] } }),
        json!({ "name": "nightfeed_refresh_movie", "description": "Refresh IMDb metadata & local file status for one movie.", "inputSchema": { "type": "object", "properties": { "id": { "type": "number" } }, "required": ["id"] } }),
        json!({ "name": "webclaw_scrape", "description": "Scrape a web page into clean markdown, json, text, llm, or html using the optional installed Webclaw CLI.", "inputSchema": { "type": "object", "properties": { "url": { "type": "string" }, "format": { "type": "string", "enum": ["markdown", "json", "text", "llm", "html"] }, "onlyMainContent": { "type": "boolean" } }, "required": ["url"] } }),
        json!({ "name": "webclaw_select", "description": "Extract elements from a web page using CSS selectors (and optional field map) via the optional installed Webclaw CLI.", "inputSchema": { "type": "object", "properties": { "url": { "type": "string" }, "selector": { "type": "string" }, "fields": { "type": "object", "additionalProperties": { "type": "string" } } }, "required": ["url", "selector"] } }),
        json!({ "name": "webclaw_tables", "description": "Extract structured HTML data tables as JSON via the optional installed Webclaw CLI.", "inputSchema": { "type": "object", "properties": { "url": { "type": "string" } }, "required": ["url"] } }),
    ]
}

async fn dispatch_rpc(mgr: &McpManager, msg: &Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32600, "message": "Invalid request" } }));
    };
    let method = obj.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = obj.get("id").cloned();

    match method {
        "notifications/initialized" | "notifications/cancelled" => None,
        "initialize" => {
            let requested = obj
                .get("params")
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .unwrap_or(PROTOCOL);
            let proto = if matches!(requested, "2024-11-05" | "2025-03-26" | "2025-06-18") {
                requested
            } else {
                PROTOCOL
            };
            Some(json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "result": {
                    "protocolVersion": proto,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "nightfeed", "version": APP_VERSION }
                }
            }))
        }
        "ping" => Some(json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": {} })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "result": { "tools": tool_definitions() }
        })),
        "tools/call" => {
            let params = obj.get("params").cloned().unwrap_or(json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match run_tool(mgr, name, &args).await {
                Ok(val) => {
                    let txt = if let Some(s) = val.as_str() {
                        s.to_string()
                    } else {
                        serde_json::to_string_pretty(&val).unwrap_or_default()
                    };
                    Some(json!({
                        "jsonrpc": "2.0",
                        "id": id.unwrap_or(Value::Null),
                        "result": {
                            "content": [{ "type": "text", "text": txt.chars().take(100_000).collect::<String>() }],
                            "isError": false
                        }
                    }))
                }
                Err(e) => Some(json!({
                    "jsonrpc": "2.0",
                    "id": id.unwrap_or(Value::Null),
                    "result": {
                        "content": [{ "type": "text", "text": e.chars().take(4000).collect::<String>() }],
                        "isError": true
                    }
                })),
            }
        }
        _ => {
            let id_val = id?;
            Some(json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": { "code": -32601, "message": format!("Method not found: {}", method) }
            }))
        }
    }
}

fn arg_i64(args: &Value, key: &str) -> Result<i64, String> {
    args.get(key)
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        })
        .ok_or_else(|| format!("{} must be a number", key))
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{} is required", key))
}

async fn run_tool(mgr: &McpManager, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "nightfeed_status" => {
            let st = mgr.shared.read().unwrap();
            let pending = st.requests.iter().filter(|r| r.status == "pending").count();
            Ok(json!({
                "version": APP_VERSION,
                "runtime": "rust",
                "shows": st.shows.len(),
                "movies": st.movies.len(),
                "activeDownloads": st.downloads.len(),
                "pendingRequests": pending,
            }))
        }
        "nightfeed_list_shows" => {
            let st = mgr.shared.read().unwrap();
            let rows: Vec<Value> = st
                .shows
                .iter()
                .map(|s| {
                    json!({
                        "mazeId": s.tmdb_id,
                        "name": s.name,
                        "status": s.status,
                        "missingCount": s.missing_count(),
                        "downloadedCount": s.downloaded_count(),
                        "monitored": s.monitored.unwrap_or(true),
                    })
                })
                .collect();
            Ok(Value::Array(rows))
        }
        "nightfeed_get_show" => {
            let id = arg_i64(args, "mazeId")?;
            let st = mgr.shared.read().unwrap();
            let show = st
                .shows
                .iter()
                .find(|s| s.tmdb_id == id)
                .ok_or_else(|| format!("Show {} not found", id))?;
            serde_json::to_value(show).map_err(|e| e.to_string())
        }
        "nightfeed_search_shows" => {
            let q = arg_str(args, "query")?;
            let list = tvmaze::search_shows(&q).await.map_err(|e| e.to_string())?;
            Ok(Value::Array(
                list.into_iter()
                    .take(12)
                    .map(|s| {
                        json!({
                            "id": s.id,
                            "name": s.name,
                            "firstAirDate": s.first_air_date,
                            "status": s.status,
                            "overview": s.overview,
                        })
                    })
                    .collect(),
            ))
        }
        "nightfeed_add_show" => {
            let id = arg_i64(args, "mazeId")?;
            let _ = mgr.ev_tx.send(McpEvent::AddShow { maze_id: id });
            Ok(json!({ "ok": true, "mazeId": id }))
        }
        "nightfeed_remove_show" => {
            let id = arg_i64(args, "mazeId")?;
            let _ = mgr.ev_tx.send(McpEvent::RemoveShow { maze_id: id });
            Ok(json!({ "ok": true, "mazeId": id }))
        }
        "nightfeed_set_episode_status" => {
            let id = arg_i64(args, "mazeId")?;
            let season = arg_i64(args, "season")? as i32;
            let episode = arg_i64(args, "episode")? as i32;
            let status = arg_str(args, "status")?;
            if !matches!(status.as_str(), "missing" | "downloaded" | "ignored" | "upcoming") {
                return Err("status must be missing, downloaded, ignored, or upcoming".into());
            }
            let _ = mgr.ev_tx.send(McpEvent::SetEpisodeStatus {
                maze_id: id,
                season,
                episode,
                status,
            });
            Ok(json!({ "ok": true }))
        }
        "nightfeed_search_episode_torrents" => {
            let id = arg_i64(args, "mazeId")?;
            let season = arg_i64(args, "season")? as i32;
            let episode = arg_i64(args, "episode")? as i32;
            let (show, settings) = {
                let st = mgr.shared.read().unwrap();
                let s = st
                    .shows
                    .iter()
                    .find(|x| x.tmdb_id == id)
                    .cloned()
                    .ok_or_else(|| format!("Show {} not found", id))?;
                (s, st.settings.clone())
            };
            let rules = QualityRules::for_episode(&settings, Some(&show));
            let results = search::search_episode_torrents(
                &settings,
                &show.name,
                season,
                episode,
                &rules.preferred,
                show.imdb_id.as_deref(),
            )
            .await;
            let filtered = search::filter_quality_results(&results, false, &rules, false);
            let out = if filtered.is_empty() { &results } else { &filtered };
            Ok(Value::Array(
                out.iter()
                    .take(15)
                    .map(|r| {
                        json!({
                            "title": r.title,
                            "size": r.size,
                            "seeders": r.seeders,
                            "resolution": r.resolution,
                            "source": r.source,
                            "magnet": r.magnet,
                        })
                    })
                    .collect(),
            ))
        }
        "nightfeed_download_episode" => {
            let id = arg_i64(args, "mazeId")?;
            let season = arg_i64(args, "season")? as i32;
            let episode = arg_i64(args, "episode")? as i32;
            let magnet = args
                .get("magnet")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(ref m) = magnet {
                if !m.to_ascii_lowercase().starts_with("magnet:") {
                    return Err("magnet must start with magnet:".into());
                }
            }
            let ignore_min_size = args
                .get("ignoreMinSize")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let _ = mgr.ev_tx.send(McpEvent::DownloadEpisode {
                maze_id: id,
                season,
                episode,
                magnet,
                ignore_min_size,
            });
            Ok(json!({ "ok": true, "queued": true }))
        }
        "nightfeed_list_movies" => {
            let st = mgr.shared.read().unwrap();
            Ok(Value::Array(
                st.movies
                    .iter()
                    .map(|m| {
                        json!({
                            "id": m.tmdb_id,
                            "title": m.title,
                            "releaseYear": m.release_year,
                            "status": m.status,
                            "monitored": m.monitored.unwrap_or(true),
                        })
                    })
                    .collect(),
            ))
        }
        "nightfeed_get_movie" => {
            let id = arg_i64(args, "id")?;
            let st = mgr.shared.read().unwrap();
            let movie = st
                .movies
                .iter()
                .find(|m| m.tmdb_id == id)
                .ok_or_else(|| format!("Movie {} not found", id))?;
            serde_json::to_value(movie).map_err(|e| e.to_string())
        }
        "nightfeed_search_movies" => {
            let q = arg_str(args, "query")?;
            let list = imdb::search_movies(&q).await.map_err(|e| e.to_string())?;
            Ok(Value::Array(
                list.into_iter()
                    .take(12)
                    .map(|m| {
                        json!({
                            "id": m.id,
                            "title": m.title,
                            "releaseYear": m.release_year,
                            "overview": m.overview,
                        })
                    })
                    .collect(),
            ))
        }
        "nightfeed_add_movie" => {
            let id = arg_i64(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::AddMovie { movie_id: id });
            Ok(json!({ "ok": true, "id": id }))
        }
        "nightfeed_remove_movie" => {
            let id = arg_i64(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::RemoveMovie { movie_id: id });
            Ok(json!({ "ok": true, "id": id }))
        }
        "nightfeed_search_movie_torrents" => {
            let id = arg_i64(args, "id")?;
            let (movie, settings) = {
                let st = mgr.shared.read().unwrap();
                let m = st
                    .movies
                    .iter()
                    .find(|x| x.tmdb_id == id)
                    .cloned()
                    .ok_or_else(|| format!("Movie {} not found", id))?;
                (m, st.settings.clone())
            };
            let rules = QualityRules::for_movie(&settings, Some(&movie));
            let results = search::search_movie_torrents(
                &settings,
                &movie.title,
                movie.release_year,
                &rules.preferred,
                movie.imdb_id.as_deref(),
            )
            .await;
            let filtered = search::filter_quality_results(&results, true, &rules, false);
            let out = if filtered.is_empty() { &results } else { &filtered };
            Ok(Value::Array(
                out.iter()
                    .take(15)
                    .map(|r| {
                        json!({
                            "title": r.title,
                            "size": r.size,
                            "seeders": r.seeders,
                            "resolution": r.resolution,
                            "source": r.source,
                            "magnet": r.magnet,
                        })
                    })
                    .collect(),
            ))
        }
        "nightfeed_download_movie" => {
            let id = arg_i64(args, "id")?;
            let magnet = args
                .get("magnet")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Some(ref m) = magnet {
                if !m.to_ascii_lowercase().starts_with("magnet:") {
                    return Err("magnet must start with magnet:".into());
                }
            }
            let ignore_min_size = args
                .get("ignoreMinSize")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let _ = mgr.ev_tx.send(McpEvent::DownloadMovie {
                movie_id: id,
                magnet,
                ignore_min_size,
            });
            Ok(json!({ "ok": true, "queued": true }))
        }
        "nightfeed_list_downloads" => {
            let st = mgr.shared.read().unwrap();
            serde_json::to_value(&st.downloads).map_err(|e| e.to_string())
        }
        "nightfeed_pause_download" => {
            let id = arg_str(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::PauseDownload { id });
            Ok(json!({ "ok": true }))
        }
        "nightfeed_resume_download" => {
            let id = arg_str(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::ResumeDownload { id });
            Ok(json!({ "ok": true }))
        }
        "nightfeed_cancel_download" => {
            let id = arg_str(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::CancelDownload { id });
            Ok(json!({ "ok": true }))
        }
        "nightfeed_list_requests" => {
            let st = mgr.shared.read().unwrap();
            serde_json::to_value(&st.requests).map_err(|e| e.to_string())
        }
        "nightfeed_resolve_request" => {
            let id = arg_str(args, "id")?;
            let action = arg_str(args, "action")?;
            if action != "approved" && action != "denied" {
                return Err("action must be approved or denied".into());
            }
            let _ = mgr.ev_tx.send(McpEvent::ResolveRequest { id, action });
            Ok(json!({ "ok": true }))
        }
        "nightfeed_refresh_show" => {
            let maze_id = arg_i64(args, "mazeId")?;
            let _ = mgr.ev_tx.send(McpEvent::RefreshShow { maze_id });
            Ok(json!({ "ok": true, "mazeId": maze_id }))
        }
        "nightfeed_refresh_movie" => {
            let movie_id = arg_i64(args, "id")?;
            let _ = mgr.ev_tx.send(McpEvent::RefreshMovie { movie_id });
            Ok(json!({ "ok": true, "id": movie_id }))
        }
        "webclaw_scrape" => {
            let url = arg_str(args, "url")?;
            let fmt = args
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("markdown");
            let only_main = args
                .get("onlyMainContent")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let wc_path = mgr.shared.read().unwrap().settings.webclaw_path.clone();
            let bin = crate::webclaw::detect_webclaw(&wc_path).ok_or_else(|| {
                "Webclaw is not installed. Install it in Nightfeed Settings -> Sources.".to_string()
            })?;
            let content = crate::webclaw::scrape_page(&bin, &url, fmt, only_main, 25)
                .await
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "url": url, "format": fmt, "content": content }))
        }
        "webclaw_select" => {
            let url = arg_str(args, "url")?;
            let selector = arg_str(args, "selector")?;
            let mut fields = Vec::new();
            if let Some(obj) = args.get("fields").and_then(|v| v.as_object()) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        fields.push((k.clone(), s.to_string()));
                    }
                }
            }
            let wc_path = mgr.shared.read().unwrap().settings.webclaw_path.clone();
            let bin = crate::webclaw::detect_webclaw(&wc_path).ok_or_else(|| {
                "Webclaw is not installed. Install it in Nightfeed Settings -> Sources.".to_string()
            })?;
            let raw = crate::webclaw::select_css(&bin, &url, &selector, &fields, 25)
                .await
                .map_err(|e| e.to_string())?;
            let parsed = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| Value::String(raw));
            Ok(json!({ "ok": true, "url": url, "selector": selector, "matches": parsed }))
        }
        "webclaw_tables" => {
            let url = arg_str(args, "url")?;
            let wc_path = mgr.shared.read().unwrap().settings.webclaw_path.clone();
            let bin = crate::webclaw::detect_webclaw(&wc_path).ok_or_else(|| {
                "Webclaw is not installed. Install it in Nightfeed Settings -> Sources.".to_string()
            })?;
            let raw = crate::webclaw::extract_tables(&bin, &url, 25)
                .await
                .map_err(|e| e.to_string())?;
            let parsed = serde_json::from_str::<Value>(&raw).unwrap_or_else(|_| Value::String(raw));
            Ok(json!({ "ok": true, "url": url, "tables": parsed }))
        }
        _ => Err(format!("Unknown tool {}", name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bearer_token_verification_is_exact() {
        let tok = generate_mcp_token();
        assert_eq!(tok.len(), 48);
        assert!(token_ok(&format!("Bearer {}", tok), &tok));
        assert!(token_ok(&format!("bearer {}", tok), &tok));
        assert!(!token_ok("Bearer wrong", &tok));
        assert!(!token_ok("", &tok));
    }

    #[test]
    fn lists_all_core_mcp_tools() {
        let defs = tool_definitions();
        assert!(defs.len() >= 25);
        assert!(defs.iter().any(|t| t["name"] == "nightfeed_status"));
        assert!(defs.iter().any(|t| t["name"] == "nightfeed_download_movie"));
        assert!(defs.iter().any(|t| t["name"] == "webclaw_scrape"));
        assert!(defs.iter().any(|t| t["name"] == "webclaw_select"));
        assert!(defs.iter().any(|t| t["name"] == "webclaw_tables"));
    }
}
