//! Native Rust Telegram Bot — uses Electron's exact Telegram settings, supports Admin
//! & Requests roles, inline Approve/Deny buttons, and strict token redaction.

use crate::imdb;
use crate::store::append_log;
use crate::tvmaze;
use crate::types::{AppSettings, DownloadItem, Movie, Show, TelegramRequest, TelegramStatus};
use anyhow::{anyhow, Result};
use chrono::Utc;
use regex::Regex;
use serde::Deserialize;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, RwLock};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelegramRole {
    Admin,
    Requests,
    Unknown,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum TelegramEvent {
    NewRequest(TelegramRequest),
    ResolveRequest {
        id: String,
        action: String,
        by_chat_id: i64,
    },
    AddShow {
        tmdb_id: i64,
        chat_id: i64,
    },
    AddMovie {
        imdb_id: String,
        chat_id: i64,
    },
    CheckNow {
        chat_id: i64,
    },
    PauseDownloads {
        id: Option<String>,
        chat_id: i64,
    },
    ResumeDownloads {
        id: Option<String>,
        chat_id: i64,
    },
    VpnCommand {
        action: String,
        chat_id: i64,
    },
}

pub fn normalize_chat_id_token(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.starts_with('-') {
        if s.len() > 1 && s[1..].chars().all(|c| c.is_ascii_digit()) {
            return Some(s.to_string());
        }
        return None;
    }
    if s.chars().all(|c| c.is_ascii_digit()) {
        Some(s.to_string())
    } else {
        None
    }
}

pub fn parse_chat_ids(raw: &str) -> HashSet<String> {
    raw.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter_map(normalize_chat_id_token)
        .collect()
}

pub fn resolve_telegram_chat_lists(settings: &AppSettings) -> (HashSet<String>, HashSet<String>) {
    let mut admin_raw = settings.telegram_admin_chat_ids.trim().to_string();
    let req_raw = settings.telegram_request_chat_ids.trim();
    let legacy = settings.telegram_allowed_chat_ids.trim();
    if admin_raw.is_empty() && req_raw.is_empty() && !legacy.is_empty() {
        admin_raw = legacy.to_string();
    }
    (parse_chat_ids(&admin_raw), parse_chat_ids(req_raw))
}

pub fn telegram_role_for_chat(
    settings: &AppSettings,
    chat_id: i64,
    from_id: Option<i64>,
) -> TelegramRole {
    let (admin, requests) = resolve_telegram_chat_lists(settings);
    let mut candidates = vec![chat_id.to_string()];
    if let Some(fid) = from_id {
        candidates.push(fid.to_string());
    }
    for c in &candidates {
        if admin.contains(c) {
            return TelegramRole::Admin;
        }
    }
    for c in &candidates {
        if requests.contains(c) {
            return TelegramRole::Requests;
        }
    }
    TelegramRole::Unknown
}

pub fn redact_telegram_token(msg: &str, token: &str) -> String {
    let mut out = msg.to_string();
    let t = token.trim();
    if !t.is_empty() {
        out = out.replace(t, "[redacted]");
    }
    if let Ok(re) = Regex::new(r"bot\d+:[A-Za-z0-9_-]+") {
        out = re.replace_all(&out, "bot[redacted]").into_owned();
    }
    out
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unknown_chat_hint(chat_id: i64) -> String {
    format!(
        "Your chat ID: {}\n\nAdd this exact ID under Admin or Requests in Settings, then Save.",
        chat_id
    )
}

fn api_url(token: &str, method: &str) -> String {
    format!("https://api.telegram.org/bot{}/{}", token.trim(), method)
}

pub async fn send_message(
    client: &reqwest::Client,
    token: &str,
    chat_id: &str,
    text: &str,
    extra: Option<serde_json::Value>,
) -> Result<()> {
    let mut body = serde_json::json!({
        "chat_id": chat_id,
        "text": text,
    });
    if let Some(serde_json::Value::Object(ref map)) = extra {
        if let Some(obj) = body.as_object_mut() {
            for (k, v) in map {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    let resp = client
        .post(api_url(token, "sendMessage"))
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| anyhow!(redact_telegram_token(&e.to_string(), token)))?;
    if !resp.status().is_success() {
        let st = resp.status();
        let raw = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "Telegram sendMessage HTTP {}: {}",
            st.as_u16(),
            redact_telegram_token(&raw.chars().take(140).collect::<String>(), token)
        ));
    }
    Ok(())
}

pub async fn send_photo(
    client: &reqwest::Client,
    token: &str,
    chat_id: &str,
    photo_url: &str,
    caption: &str,
    extra: Option<serde_json::Value>,
) -> Result<()> {
    let mut body = serde_json::json!({
        "chat_id": chat_id,
        "photo": photo_url,
        "caption": caption.chars().take(1000).collect::<String>(),
    });
    if let Some(serde_json::Value::Object(ref map)) = extra {
        if let Some(obj) = body.as_object_mut() {
            for (k, v) in map {
                obj.insert(k.clone(), v.clone());
            }
        }
    }
    let resp = client
        .post(api_url(token, "sendPhoto"))
        .json(&body)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await;
    match resp {
        Ok(r) if r.status().is_success() => Ok(()),
        _ => send_message(client, token, chat_id, caption, extra).await,
    }
}

async fn answer_callback_query(client: &reqwest::Client, token: &str, cq_id: &str) {
    let _ = client
        .post(api_url(token, "answerCallbackQuery"))
        .json(&serde_json::json!({ "callback_query_id": cq_id }))
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await;
}

pub async fn send_test(settings: &AppSettings) -> Result<()> {
    let token = settings.telegram_bot_token.trim();
    if token.is_empty() {
        return Err(anyhow!("Bot token required"));
    }
    let (admin, requests) = resolve_telegram_chat_lists(settings);
    let target = admin
        .iter()
        .next()
        .or_else(|| requests.iter().next())
        .ok_or_else(|| anyhow!("At least one Admin or Requests chat ID is required"))?;
    let client = reqwest::Client::new();
    send_message(&client, token, target, "Nightfeed (Rust): test message OK.", None).await
}

/// Send the daily 24-hour download digest once per local calendar day at/after
/// `settings.telegram_daily_briefing_hour` (matches Electron's `maybeSendDailyBriefing`).
pub async fn maybe_send_daily_briefing(
    settings: &AppSettings,
    history: &[serde_json::Value],
) -> bool {
    use chrono::{DateTime, Local, Timelike};
    if !settings.telegram_enabled || !settings.telegram_daily_briefing {
        return false;
    }
    let token = settings.telegram_bot_token.trim();
    if token.is_empty() {
        return false;
    }
    let (admins, _) = resolve_telegram_chat_lists(settings);
    if admins.is_empty() {
        return false;
    }
    let now_local = Local::now();
    if (now_local.hour() as u8) < settings.telegram_daily_briefing_hour {
        return false;
    }
    let today = now_local.format("%Y-%m-%d").to_string();
    let marker_path = crate::store::app_data_dir().join("telegram-briefing-date.txt");
    if let Ok(prev) = std::fs::read_to_string(&marker_path) {
        if prev.trim() == today {
            return false;
        }
    }

    let cutoff = Utc::now() - chrono::Duration::hours(24);
    let mut recent: Vec<String> = Vec::new();
    for entry in history.iter().rev() {
        let Some(at_str) = entry.get("at").and_then(|v| v.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(at_str) else {
            continue;
        };
        if dt.with_timezone(&Utc) < cutoff {
            continue;
        }
        let title = entry
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown");
        let res = entry
            .get("resolution")
            .and_then(|v| v.as_str())
            .map(|r| format!(" [{}]", r))
            .unwrap_or_default();
        recent.push(format!("• {}{}", escape_html(title), escape_html(&res)));
        if recent.len() >= 40 {
            break;
        }
    }

    let body = if recent.is_empty() {
        format!(
            "<b>Nightfeed Daily Briefing ({})</b>\nNo new downloads in the last 24 hours.",
            escape_html(&today)
        )
    } else {
        format!(
            "<b>Nightfeed Daily Briefing ({})</b>\n{} download(s) completed in the last 24h:\n\n{}",
            escape_html(&today),
            recent.len(),
            recent.join("\n")
        )
    };

    let client = reqwest::Client::new();
    let extra = Some(serde_json::json!({ "parse_mode": "HTML" }));
    let mut any_ok = false;
    for cid in &admins {
        if send_message(&client, token, cid, &body, extra.clone())
            .await
            .is_ok()
        {
            any_ok = true;
        }
    }
    if any_ok {
        let _ = std::fs::write(&marker_path, &today);
        append_log(
            "telegram",
            &format!("Sent daily briefing ({} recent item(s))", recent.len()),
        );
    }
    any_ok
}

pub async fn notify_chat_text(
    settings: &AppSettings,
    chat_id: i64,
    text: &str,
    photo_url: Option<&str>,
) {
    let token = settings.telegram_bot_token.trim();
    if token.is_empty() || chat_id == 0 {
        return;
    }
    let client = reqwest::Client::new();
    let cid = chat_id.to_string();
    let extra = if text.contains('<') && text.contains('>') {
        Some(serde_json::json!({ "parse_mode": "HTML" }))
    } else {
        None
    };
    let _ = match photo_url.filter(|u| u.starts_with("http://") || u.starts_with("https://")) {
        Some(u) => send_photo(&client, token, &cid, u, text, extra).await,
        None => send_message(&client, token, &cid, text, extra).await,
    };
}

pub async fn notify_admins_request(settings: &AppSettings, req: &TelegramRequest) {
    let token = settings.telegram_bot_token.trim();
    if token.is_empty() {
        return;
    }
    let (admin, _) = resolve_telegram_chat_lists(settings);
    if admin.is_empty() {
        return;
    }
    let kind_label = if req.media_type == "movie" {
        "Movie"
    } else {
        "TV Show"
    };
    let year_str = req.year.map(|y| format!(" ({})", y)).unwrap_or_default();
    let who = req
        .requester_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("User");
    let text = format!(
        "<b>New {} request</b>\n<b>{}{}</b>\nFrom: {}\nID: <code>{}</code>",
        kind_label,
        escape_html(&req.title),
        year_str,
        escape_html(who),
        escape_html(&req.id)
    );
    let extra = serde_json::json!({
        "parse_mode": "HTML",
        "reply_markup": {
            "inline_keyboard": [[
                { "text": "✅ Approve", "callback_data": format!("approve:{}", req.id) },
                { "text": "❌ Deny", "callback_data": format!("deny:{}", req.id) }
            ]]
        }
    });
    let client = reqwest::Client::new();
    for id in admin {
        let _ = match req
            .poster_url
            .as_deref()
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
        {
            Some(url) => send_photo(&client, token, &id, url, &text, Some(extra.clone())).await,
            None => send_message(&client, token, &id, &text, Some(extra.clone())).await,
        };
    }
}

// ---------------------------------------------------------------------------
// Telegram Update Deserialization
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct TgUpdatesResp {
    ok: bool,
    #[serde(default)]
    result: Vec<TgUpdate>,
}

#[derive(Debug, Deserialize)]
struct TgUpdate {
    update_id: i64,
    message: Option<TgMessage>,
    callback_query: Option<TgCallbackQuery>,
}

#[derive(Debug, Deserialize)]
struct TgMessage {
    text: Option<String>,
    chat: TgChat,
    from: Option<TgUser>,
}

#[derive(Debug, Deserialize)]
struct TgChat {
    id: i64,
    #[serde(rename = "type")]
    chat_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TgUser {
    id: i64,
    username: Option<String>,
    first_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TgCallbackQuery {
    id: String,
    data: Option<String>,
    from: Option<TgUser>,
    message: Option<TgCbMsg>,
}

#[derive(Debug, Deserialize)]
struct TgCbMsg {
    chat: TgChat,
}

// ---------------------------------------------------------------------------
// Manager + Background Polling Loop
// ---------------------------------------------------------------------------

struct TelegramShared {
    settings: AppSettings,
    shows: Vec<Show>,
    movies: Vec<Movie>,
    downloads: Vec<DownloadItem>,
    requests: Vec<TelegramRequest>,
    polling: bool,
    offset: i64,
    last_error: Option<String>,
    last_ok_at: Option<String>,
}

#[derive(Clone)]
pub struct TelegramManager {
    rt: Handle,
    shared: Arc<RwLock<TelegramShared>>,
    ev_tx: mpsc::UnboundedSender<TelegramEvent>,
    stop_flag: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl TelegramManager {
    pub fn new(
        rt: Handle,
        settings: &AppSettings,
        shows: Vec<Show>,
        movies: Vec<Movie>,
        requests: Vec<TelegramRequest>,
        ev_tx: mpsc::UnboundedSender<TelegramEvent>,
    ) -> Self {
        let shared = Arc::new(RwLock::new(TelegramShared {
            settings: settings.clone(),
            shows,
            movies,
            downloads: Vec::new(),
            requests,
            polling: false,
            offset: 0,
            last_error: None,
            last_ok_at: None,
        }));
        let mgr = Self {
            rt,
            shared,
            ev_tx,
            stop_flag: Arc::new(Mutex::new(None)),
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
        let should_run = settings.telegram_enabled && !settings.telegram_bot_token.trim().is_empty();
        let mut handle_guard = self.stop_flag.lock().unwrap();
        if !should_run {
            if let Some(h) = handle_guard.take() {
                h.abort();
            }
            if let Ok(mut st) = self.shared.write() {
                st.polling = false;
            }
            return;
        }
        if handle_guard.is_some() {
            return;
        }
        if let Ok(mut st) = self.shared.write() {
            st.polling = true;
            st.last_error = None;
        }
        let shared = self.shared.clone();
        let ev_tx = self.ev_tx.clone();
        let h = self.rt.spawn(async move {
            let client = reqwest::Client::new();
            append_log("telegram", "Telegram bot polling started");
            loop {
                let (settings, offset) = {
                    let st = shared.read().unwrap();
                    (st.settings.clone(), st.offset)
                };
                if !settings.telegram_enabled || settings.telegram_bot_token.trim().is_empty() {
                    break;
                }
                match poll_once(&client, &shared, &ev_tx, &settings, offset).await {
                    Ok(new_offset) => {
                        let mut st = shared.write().unwrap();
                        st.offset = new_offset;
                        st.last_ok_at = Some(Utc::now().to_rfc3339());
                        st.last_error = None;
                    }
                    Err(e) => {
                        let clean = redact_telegram_token(&e.to_string(), &settings.telegram_bot_token);
                        let mut st = shared.write().unwrap();
                        st.last_error = Some(clean);
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
            }
            if let Ok(mut st) = shared.write() {
                st.polling = false;
            }
        });
        *handle_guard = Some(h);
    }

    pub fn stop(&self) {
        if let Some(h) = self.stop_flag.lock().unwrap().take() {
            h.abort();
        }
        if let Ok(mut st) = self.shared.write() {
            st.polling = false;
        }
    }

    pub fn status(&self) -> TelegramStatus {
        let st = self.shared.read().unwrap();
        let (admin, requests) = resolve_telegram_chat_lists(&st.settings);
        TelegramStatus {
            enabled: st.settings.telegram_enabled,
            configured: !st.settings.telegram_bot_token.trim().is_empty()
                && (!admin.is_empty() || !requests.is_empty()),
            polling: st.polling,
            last_update_id: if st.offset > 0 { Some(st.offset) } else { None },
            last_error: st.last_error.clone(),
            last_ok_at: st.last_ok_at.clone(),
            admin_chat_id_count: admin.len(),
            request_chat_id_count: requests.len(),
        }
    }
}

async fn poll_once(
    client: &reqwest::Client,
    shared: &Arc<RwLock<TelegramShared>>,
    ev_tx: &mpsc::UnboundedSender<TelegramEvent>,
    settings: &AppSettings,
    mut offset: i64,
) -> Result<i64> {
    let token = settings.telegram_bot_token.trim();
    let allowed = urlencoding::encode(r#"["message","callback_query"]"#);
    let url = format!(
        "{}?timeout=0&offset={}&allowed_updates={}",
        api_url(token, "getUpdates"),
        offset,
        allowed
    );
    let resp = client
        .get(&url)
        .timeout(std::time::Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| anyhow!(redact_telegram_token(&e.to_string(), token)))?;
    if !resp.status().is_success() {
        let st = resp.status();
        let body = resp.text().await.unwrap_or_default();
        return Err(anyhow!(
            "getUpdates HTTP {}: {}",
            st.as_u16(),
            redact_telegram_token(&body.chars().take(160).collect::<String>(), token)
        ));
    }
    let parsed: TgUpdatesResp = resp.json().await?;
    if !parsed.ok {
        return Err(anyhow!("getUpdates returned ok=false"));
    }

    for upd in parsed.result {
        offset = offset.max(upd.update_id + 1);
        if let Some(cq) = upd.callback_query {
            handle_callback(client, shared, ev_tx, settings, cq).await;
            continue;
        }
        if let Some(msg) = upd.message {
            if let Some(text) = msg.text {
                let chat_id = msg.chat.id;
                let from_id = msg.from.as_ref().map(|u| u.id);
                let from_name = msg
                    .from
                    .as_ref()
                    .and_then(|u| u.username.clone().or_else(|| u.first_name.clone()))
                    .unwrap_or_else(|| chat_id.to_string());
                let match_from = if msg.chat.chat_type.as_deref() == Some("private") {
                    from_id
                } else {
                    None
                };
                handle_message(
                    client,
                    shared,
                    ev_tx,
                    settings,
                    chat_id,
                    text.trim(),
                    &from_name,
                    match_from,
                )
                .await;
            }
        }
    }
    Ok(offset)
}

async fn handle_callback(
    client: &reqwest::Client,
    _shared: &Arc<RwLock<TelegramShared>>,
    ev_tx: &mpsc::UnboundedSender<TelegramEvent>,
    settings: &AppSettings,
    cq: TgCallbackQuery,
) {
    let token = settings.telegram_bot_token.trim();
    answer_callback_query(client, token, &cq.id).await;
    let chat_id = cq
        .message
        .as_ref()
        .map(|m| m.chat.id)
        .or_else(|| cq.from.as_ref().map(|u| u.id));
    let Some(chat_id) = chat_id else {
        return;
    };
    let role = telegram_role_for_chat(settings, chat_id, cq.from.as_ref().map(|u| u.id));
    if role == TelegramRole::Unknown {
        let _ = send_message(client, token, &chat_id.to_string(), &unknown_chat_hint(chat_id), None).await;
        return;
    }
    if role != TelegramRole::Admin {
        let _ = send_message(
            client,
            token,
            &chat_id.to_string(),
            "Only admins can approve or deny requests.",
            None,
        )
        .await;
        return;
    }
    let Some(data) = cq.data else {
        return;
    };
    if let Some(id) = data.strip_prefix("approve:") {
        let _ = ev_tx.send(TelegramEvent::ResolveRequest {
            id: id.trim().to_string(),
            action: "approved".into(),
            by_chat_id: chat_id,
        });
        let _ = send_message(
            client,
            token,
            &chat_id.to_string(),
            &format!("Approved request {}", id.trim()),
            None,
        )
        .await;
    } else if let Some(id) = data.strip_prefix("deny:") {
        let _ = ev_tx.send(TelegramEvent::ResolveRequest {
            id: id.trim().to_string(),
            action: "denied".into(),
            by_chat_id: chat_id,
        });
        let _ = send_message(
            client,
            token,
            &chat_id.to_string(),
            &format!("Denied request {}", id.trim()),
            None,
        )
        .await;
    } else if let Some(id_str) = data.strip_prefix("addshow:") {
        if let Ok(maze_id) = id_str.trim().parse::<i64>() {
            let _ = ev_tx.send(TelegramEvent::AddShow {
                tmdb_id: maze_id,
                chat_id,
            });
            let _ = send_message(
                client,
                token,
                &chat_id.to_string(),
                &format!("Adding TV show #{} to Nightfeed…", maze_id),
                None,
            )
            .await;
        }
    } else if let Some(imdb_id) = data.strip_prefix("addmovie:") {
        let id = imdb_id.trim().to_string();
        if !id.is_empty() {
            let _ = ev_tx.send(TelegramEvent::AddMovie {
                imdb_id: id.clone(),
                chat_id,
            });
            let _ = send_message(
                client,
                token,
                &chat_id.to_string(),
                &format!("Adding movie {} to Nightfeed…", id),
                None,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_message(
    client: &reqwest::Client,
    shared: &Arc<RwLock<TelegramShared>>,
    ev_tx: &mpsc::UnboundedSender<TelegramEvent>,
    settings: &AppSettings,
    chat_id: i64,
    text: &str,
    from_name: &str,
    from_id: Option<i64>,
) {
    let token = settings.telegram_bot_token.trim();
    let cid = chat_id.to_string();
    let role = telegram_role_for_chat(settings, chat_id, from_id);
    if role == TelegramRole::Unknown {
        let _ = send_message(client, token, &cid, &unknown_chat_hint(chat_id), None).await;
        return;
    }
    if !text.starts_with('/') {
        let hint = if role == TelegramRole::Requests {
            "Use /request-show <name> or /request-movie <name>. Try /help"
        } else {
            "Unknown input. Try /help"
        };
        let _ = send_message(client, token, &cid, hint, None).await;
        return;
    }

    let mut parts = text[1..].splitn(2, char::is_whitespace);
    let raw_cmd = parts.next().unwrap_or("");
    let cmd = raw_cmd.split('@').next().unwrap_or(raw_cmd).to_ascii_lowercase();
    let args = parts.next().unwrap_or("").trim();

    if role == TelegramRole::Requests {
        match cmd.as_str() {
            "request-show" => {
                handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, "show", args).await;
            }
            "request-movie" => {
                handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, "movie", args).await;
            }
            "request" => {
                let mut sp = args.splitn(2, char::is_whitespace);
                let k = sp.next().unwrap_or("").to_ascii_lowercase();
                let q = sp.next().unwrap_or("").trim();
                if k == "show" || k == "movie" {
                    handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, &k, q).await;
                } else {
                    let _ = send_message(
                        client,
                        token,
                        &cid,
                        "Usage: /request-show <name> or /request-movie <name>",
                        None,
                    )
                    .await;
                }
            }
            "myrequests" | "my-requests" | "requests" | "status" => {
                let list = {
                    let st = shared.read().unwrap();
                    st.requests
                        .iter()
                        .filter(|r| r.requester_chat_id == chat_id)
                        .rev()
                        .take(15)
                        .map(|r| format!("- {} ({}) [{}]", r.title, r.media_type, r.status))
                        .collect::<Vec<_>>()
                };
                let msg = if list.is_empty() {
                    "You have no requests yet.".into()
                } else {
                    format!("Your requests:\n{}", list.join("\n"))
                };
                let _ = send_message(client, token, &cid, &msg, None).await;
            }
            "help" | "start" => {
                let _ = send_message(
                    client,
                    token,
                    &cid,
                    "Nightfeed Requests commands:\n\
                     /request-show <name> — request a TV show\n\
                     /request-movie <name> — request a movie\n\
                     /status · /myrequests — view your request status\n\
                     /help — show this help",
                    None,
                )
                .await;
            }
            _ => {
                let _ = send_message(
                    client,
                    token,
                    &cid,
                    &format!(
                        "Unknown command /{}. Requests chats can use /request-show, /request-movie, /status, /myrequests, /help.",
                        cmd
                    ),
                    None,
                )
                .await;
            }
        }
        return;
    }

    // Admin commands
    match cmd.as_str() {
        "status" => {
            let msg = {
                let st = shared.read().unwrap();
                let missing: usize = st.shows.iter().map(|s| s.missing_count()).sum();
                let pending = st.requests.iter().filter(|r| r.status == "pending").count();
                format!(
                    "Nightfeed (Rust Beta)\nShows: {} ({} missing eps)\nMovies: {}\nActive downloads: {}\nPending requests: {}",
                    st.shows.len(),
                    missing,
                    st.movies.len(),
                    st.downloads.len(),
                    pending
                )
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "shows" => {
            let msg = {
                let st = shared.read().unwrap();
                if st.shows.is_empty() {
                    "No TV shows in library.".into()
                } else {
                    st.shows
                        .iter()
                        .take(30)
                        .map(|s| format!("- {} ({} missing)", s.name, s.missing_count()))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "movies" => {
            let msg = {
                let st = shared.read().unwrap();
                if st.movies.is_empty() {
                    "No movies in library.".into()
                } else {
                    st.movies
                        .iter()
                        .take(30)
                        .map(|m| format!("- {} [{}]", m.title, m.status))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "downloads" => {
            let msg = {
                let st = shared.read().unwrap();
                if st.downloads.is_empty() {
                    "No active downloads.".into()
                } else {
                    st.downloads
                        .iter()
                        .map(|d| format!("- {} ({:.0}% · {})", d.name, d.progress * 100.0, d.status))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "missing" => {
            let msg = {
                let st = shared.read().unwrap();
                let mut lines = Vec::new();
                for s in &st.shows {
                    let m = s.missing_count();
                    if m > 0 {
                        lines.push(format!("- {}: {} missing", s.name, m));
                    }
                }
                for m in &st.movies {
                    if m.status != "downloaded" {
                        lines.push(format!("- Movie: {}", m.title));
                    }
                }
                if lines.is_empty() {
                    "Nothing missing.".into()
                } else {
                    lines.into_iter().take(25).collect::<Vec<_>>().join("\n")
                }
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "check" => {
            let _ = ev_tx.send(TelegramEvent::CheckNow { chat_id });
            let _ = send_message(
                client,
                token,
                &cid,
                "Checking library for new episodes and running auto-hunt…",
                None,
            )
            .await;
        }
        "pause" => {
            let id = (!args.is_empty()).then(|| args.to_string());
            let _ = ev_tx.send(TelegramEvent::PauseDownloads { id, chat_id });
        }
        "resume" => {
            let id = (!args.is_empty()).then(|| args.to_string());
            let _ = ev_tx.send(TelegramEvent::ResumeDownloads { id, chat_id });
        }
        "vpn" => {
            let action = if args.is_empty() {
                "status".to_string()
            } else {
                args.to_ascii_lowercase()
            };
            let _ = ev_tx.send(TelegramEvent::VpnCommand { action, chat_id });
        }
        "search" => {
            if args.is_empty() {
                let _ = send_message(client, token, &cid, "Usage: /search <title>", None).await;
            } else {
                let (shows_res, movies_res) =
                    tokio::join!(tvmaze::search_shows(args), imdb::search_movies(args));
                let shows = shows_res.unwrap_or_default();
                let movies = movies_res.unwrap_or_default();
                let mut rows: Vec<serde_json::Value> = Vec::new();
                let mut lines: Vec<String> = Vec::new();
                for s in shows.iter().take(3) {
                    let yr = s
                        .first_air_date
                        .as_deref()
                        .and_then(|d| d.get(0..4))
                        .map(|y| format!(" ({})", y))
                        .unwrap_or_default();
                    lines.push(format!("📺 {}{}", s.name, yr));
                    rows.push(serde_json::json!([{
                        "text": format!("➕ TV: {}{}", s.name, yr),
                        "callback_data": format!("addshow:{}", s.id)
                    }]));
                }
                for m in movies.iter().take(3) {
                    let yr = m
                        .release_year
                        .map(|y| format!(" ({})", y))
                        .unwrap_or_default();
                    lines.push(format!("🎬 {}{}", m.title, yr));
                    rows.push(serde_json::json!([{
                        "text": format!("➕ Movie: {}{}", m.title, yr),
                        "callback_data": format!("addmovie:{}", m.imdb_id)
                    }]));
                }
                if lines.is_empty() {
                    let _ = send_message(
                        client,
                        token,
                        &cid,
                        &format!("No TV shows or movies found for \"{}\".", args),
                        None,
                    )
                    .await;
                } else {
                    let extra = serde_json::json!({
                        "reply_markup": { "inline_keyboard": rows }
                    });
                    let _ = send_message(
                        client,
                        token,
                        &cid,
                        &format!("Search results for \"{}\":\n{}", args, lines.join("\n")),
                        Some(extra),
                    )
                    .await;
                }
            }
        }
        "request-show" => {
            handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, "show", args).await;
        }
        "request-movie" => {
            handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, "movie", args).await;
        }
        "request" => {
            let mut sp = args.splitn(2, char::is_whitespace);
            let k = sp.next().unwrap_or("").to_ascii_lowercase();
            let q = sp.next().unwrap_or("").trim();
            if k == "show" || k == "movie" {
                handle_request_cmd(client, shared, ev_tx, settings, chat_id, from_name, &k, q)
                    .await;
            } else {
                let _ = send_message(
                    client,
                    token,
                    &cid,
                    "Usage: /request show <name> or /request movie <name>",
                    None,
                )
                .await;
            }
        }
        "requests" | "myrequests" | "my-requests" => {
            let msg = {
                let st = shared.read().unwrap();
                let pending: Vec<String> = st
                    .requests
                    .iter()
                    .filter(|r| r.status == "pending")
                    .rev()
                    .take(15)
                    .map(|r| {
                        format!(
                            "• [{}] {} ({}) — by {}",
                            r.id,
                            r.title,
                            r.media_type,
                            r.requester_name.as_deref().unwrap_or("User")
                        )
                    })
                    .collect();
                let recent: Vec<String> = st
                    .requests
                    .iter()
                    .filter(|r| r.status != "pending")
                    .rev()
                    .take(10)
                    .map(|r| format!("• {} ({}) [{}]", r.title, r.media_type, r.status))
                    .collect();
                if pending.is_empty() && recent.is_empty() {
                    "No requests yet.".into()
                } else {
                    let mut out = String::new();
                    if !pending.is_empty() {
                        out.push_str(&format!(
                            "Pending ({}):\n{}\nUse /approve <id> or /deny <id>\n",
                            pending.len(),
                            pending.join("\n")
                        ));
                    }
                    if !recent.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&format!("Recent:\n{}", recent.join("\n")));
                    }
                    out
                }
            };
            let _ = send_message(client, token, &cid, &msg, None).await;
        }
        "approve" => {
            if args.is_empty() {
                let _ = send_message(client, token, &cid, "Usage: /approve <request-id>", None).await;
            } else {
                let _ = ev_tx.send(TelegramEvent::ResolveRequest {
                    id: args.to_string(),
                    action: "approved".into(),
                    by_chat_id: chat_id,
                });
                let _ = send_message(client, token, &cid, &format!("Approved {}", args), None).await;
            }
        }
        "deny" => {
            if args.is_empty() {
                let _ = send_message(client, token, &cid, "Usage: /deny <request-id>", None).await;
            } else {
                let _ = ev_tx.send(TelegramEvent::ResolveRequest {
                    id: args.to_string(),
                    action: "denied".into(),
                    by_chat_id: chat_id,
                });
                let _ = send_message(client, token, &cid, &format!("Denied {}", args), None).await;
            }
        }
        "add" => {
            if args.is_empty() {
                let _ = send_message(client, token, &cid, "Usage: /add <show name>", None).await;
            } else {
                match tvmaze::search_shows(args).await {
                    Ok(list) if list.len() == 1 => {
                        let first = &list[0];
                        let _ = ev_tx.send(TelegramEvent::AddShow {
                            tmdb_id: first.id,
                            chat_id,
                        });
                        let _ = send_message(
                            client,
                            token,
                            &cid,
                            &format!("Adding show: {}", first.name),
                            None,
                        )
                        .await;
                    }
                    Ok(list) if !list.is_empty() => {
                        let rows: Vec<serde_json::Value> = list
                            .iter()
                            .take(5)
                            .map(|s| {
                                let yr = s
                                    .first_air_date
                                    .as_deref()
                                    .and_then(|d| d.get(0..4))
                                    .map(|y| format!(" ({})", y))
                                    .unwrap_or_default();
                                serde_json::json!([{
                                    "text": format!("➕ {}{}", s.name, yr),
                                    "callback_data": format!("addshow:{}", s.id)
                                }])
                            })
                            .collect();
                        let extra = serde_json::json!({
                            "reply_markup": { "inline_keyboard": rows }
                        });
                        let _ = send_message(
                            client,
                            token,
                            &cid,
                            &format!("Pick which TV show to add for \"{}\":", args),
                            Some(extra),
                        )
                        .await;
                    }
                    _ => {
                        let _ = send_message(client, token, &cid, "No TV show found.", None).await;
                    }
                }
            }
        }
        "addmovie" | "add-movie" => {
            if args.is_empty() {
                let _ = send_message(client, token, &cid, "Usage: /add-movie <movie name>", None).await;
            } else {
                match imdb::search_movies(args).await {
                    Ok(list) if list.len() == 1 => {
                        let first = &list[0];
                        let _ = ev_tx.send(TelegramEvent::AddMovie {
                            imdb_id: first.imdb_id.clone(),
                            chat_id,
                        });
                        let _ = send_message(
                            client,
                            token,
                            &cid,
                            &format!("Adding movie: {}", first.title),
                            None,
                        )
                        .await;
                    }
                    Ok(list) if !list.is_empty() => {
                        let rows: Vec<serde_json::Value> = list
                            .iter()
                            .take(5)
                            .map(|m| {
                                let yr = m
                                    .release_year
                                    .map(|y| format!(" ({})", y))
                                    .unwrap_or_default();
                                serde_json::json!([{
                                    "text": format!("➕ {}{}", m.title, yr),
                                    "callback_data": format!("addmovie:{}", m.imdb_id)
                                }])
                            })
                            .collect();
                        let extra = serde_json::json!({
                            "reply_markup": { "inline_keyboard": rows }
                        });
                        let _ = send_message(
                            client,
                            token,
                            &cid,
                            &format!("Pick which movie to add for \"{}\":", args),
                            Some(extra),
                        )
                        .await;
                    }
                    _ => {
                        let _ = send_message(client, token, &cid, "No movie found.", None).await;
                    }
                }
            }
        }
        "plex" => {
            let sub = args.split_whitespace().next().unwrap_or("status").to_ascii_lowercase();
            let plex_token = crate::addons::read_addon_settings()
                .get("nightfeed.plex-control")
                .and_then(|m| m.get("plexToken"))
                .cloned()
                .unwrap_or_default();
            let reply_txt = match sub.as_str() {
                "start" => tokio::task::spawn_blocking(|| crate::plex_control::start_plex(None))
                    .await
                    .ok()
                    .and_then(|r| r.err())
                    .map(|e| format!("Plex start failed: {}", e))
                    .unwrap_or_else(|| "Started Plex Media Server.".into()),
                "stop" => tokio::task::spawn_blocking(|| crate::plex_control::stop_plex(false))
                    .await
                    .ok()
                    .and_then(|r| r.err())
                    .map(|e| format!("Plex stop failed: {}", e))
                    .unwrap_or_else(|| "Stopped Plex Media Server.".into()),
                "kill" => tokio::task::spawn_blocking(|| crate::plex_control::stop_plex(true))
                    .await
                    .ok()
                    .and_then(|r| r.err())
                    .map(|e| format!("Plex kill failed: {}", e))
                    .unwrap_or_else(|| "Killed Plex Media Server.".into()),
                "restart" => {
                    tokio::task::spawn_blocking(|| crate::plex_control::restart_plex(None))
                        .await
                        .ok()
                        .and_then(|r| r.err())
                        .map(|e| format!("Plex restart failed: {}", e))
                        .unwrap_or_else(|| "Restarted Plex Media Server.".into())
                }
                _ => {
                    let st = crate::plex_control::query_plex_status(plex_token).await;
                    let state = if st.running {
                        "Running"
                    } else if st.found {
                        "Stopped"
                    } else {
                        "Not installed"
                    };
                    let mut out = format!(
                        "Plex Media Server: {}{}\nPID: {} · Memory: {}",
                        state,
                        st.version
                            .as_deref()
                            .map(|v| format!(" (v{})", v))
                            .unwrap_or_default(),
                        st.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
                        st.memory_mb
                            .map(|m| format!("{:.1} MB", m))
                            .unwrap_or_else(|| "—".into()),
                    );
                    if !st.sessions.is_empty() {
                        out.push_str(&format!("\n\nWatching ({}):", st.sessions.len()));
                        for s in &st.sessions {
                            out.push_str(&format!("\n• {} — {} [{}]", s.user, s.title, s.state));
                        }
                    }
                    out
                }
            };
            let _ = send_message(client, token, &cid, &reply_txt, None).await;
        }
        "help" | "start" => {
            let _ = send_message(
                client,
                token,
                &cid,
                "Nightfeed Admin commands:\n\
                 /status — library & downloads summary\n\
                 /shows · /movies · /missing\n\
                 /check — refresh library & run auto-hunt\n\
                 /downloads · /pause [id] · /resume [id]\n\
                 /vpn [connect|disconnect] — VPN status & control\n\
                 /search <query> — search TV & movies\n\
                 /add <show> · /add-movie <movie>\n\
                 /request-show <name> · /request-movie <name>\n\
                 /requests · /approve <id> · /deny <id>\n\
                 /plex [status|start|stop|restart|kill]",
                None,
            )
            .await;
        }
        _ => {
            let _ = send_message(
                client,
                token,
                &cid,
                &format!("Unknown command /{}. Try /help", cmd),
                None,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_request_cmd(
    client: &reqwest::Client,
    shared: &Arc<RwLock<TelegramShared>>,
    ev_tx: &mpsc::UnboundedSender<TelegramEvent>,
    settings: &AppSettings,
    chat_id: i64,
    from_name: &str,
    media_type: &str,
    query: &str,
) {
    let token = settings.telegram_bot_token.trim();
    let cid = chat_id.to_string();
    if query.trim().is_empty() {
        let _ = send_message(
            client,
            token,
            &cid,
            &format!("Usage: /request-{} <name>", media_type),
            None,
        )
        .await;
        return;
    }

    let req_item = if media_type == "movie" {
        match imdb::search_movies(query).await {
            Ok(list) if !list.is_empty() => {
                let top = &list[0];
                let already = shared
                    .read()
                    .unwrap()
                    .movies
                    .iter()
                    .any(|m| m.tmdb_id == top.id);
                if already {
                    let _ = send_message(
                        client,
                        token,
                        &cid,
                        &format!("Already in library: {}", top.title),
                        None,
                    )
                    .await;
                    return;
                }
                TelegramRequest {
                    id: format!("req-{}", Utc::now().timestamp_millis()),
                    media_type: "movie".into(),
                    media_id: top.id,
                    title: top.title.clone(),
                    year: top.release_year,
                    overview: Some(top.overview.clone()),
                    poster_url: top.poster_url.clone(),
                    requester_chat_id: chat_id,
                    requester_name: Some(from_name.to_string()),
                    requester_client_id: None,
                    status: "pending".into(),
                    created_at: Utc::now().to_rfc3339(),
                    resolved_at: None,
                    resolved_by_chat_id: None,
                    source: Some("telegram".into()),
                    extra: Default::default(),
                }
            }
            _ => {
                let _ = send_message(client, token, &cid, "No matching movie found.", None).await;
                return;
            }
        }
    } else {
        match tvmaze::search_shows(query).await {
            Ok(list) if !list.is_empty() => {
                let top = &list[0];
                let already = shared
                    .read()
                    .unwrap()
                    .shows
                    .iter()
                    .any(|s| s.tmdb_id == top.id);
                if already {
                    let _ = send_message(
                        client,
                        token,
                        &cid,
                        &format!("Already in library: {}", top.name),
                        None,
                    )
                    .await;
                    return;
                }
                let year = top
                    .first_air_date
                    .as_deref()
                    .and_then(|d| d.get(0..4))
                    .and_then(|y| y.parse::<i32>().ok());
                TelegramRequest {
                    id: format!("req-{}", Utc::now().timestamp_millis()),
                    media_type: "show".into(),
                    media_id: top.id,
                    title: top.name.clone(),
                    year,
                    overview: Some(top.overview.clone()),
                    poster_url: top.poster_url.clone(),
                    requester_chat_id: chat_id,
                    requester_name: Some(from_name.to_string()),
                    requester_client_id: None,
                    status: "pending".into(),
                    created_at: Utc::now().to_rfc3339(),
                    resolved_at: None,
                    resolved_by_chat_id: None,
                    source: Some("telegram".into()),
                    extra: Default::default(),
                }
            }
            _ => {
                let _ = send_message(client, token, &cid, "No matching TV show found.", None).await;
                return;
            }
        }
    };

    let _ = ev_tx.send(TelegramEvent::NewRequest(req_item.clone()));
    let _ = send_message(
        client,
        token,
        &cid,
        &format!("Request submitted: {} (pending admin approval)", req_item.title),
        None,
    )
    .await;
    notify_admins_request(settings, &req_item).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_bot_tokens_completely() {
        let tok = "123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11";
        let err = format!("HTTP 401 on https://api.telegram.org/bot{}/getUpdates", tok);
        let clean = redact_telegram_token(&err, tok);
        assert!(!clean.contains(tok));
        assert!(clean.contains("[redacted]"));
    }

    #[test]
    fn resolves_admin_requests_and_legacy_chat_ids() {
        let mut s = AppSettings::default();
        s.telegram_allowed_chat_ids = "111, -222".into();
        assert_eq!(telegram_role_for_chat(&s, 111, None), TelegramRole::Admin);
        assert_eq!(telegram_role_for_chat(&s, -222, None), TelegramRole::Admin);
        assert_eq!(telegram_role_for_chat(&s, 333, None), TelegramRole::Unknown);

        s.telegram_admin_chat_ids = "111".into();
        s.telegram_request_chat_ids = "333".into();
        assert_eq!(telegram_role_for_chat(&s, 333, None), TelegramRole::Requests);
    }
}
