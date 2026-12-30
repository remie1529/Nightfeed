use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppData {
    #[serde(default)]
    pub settings: AppSettings,
    #[serde(default)]
    pub shows: Vec<Show>,
    #[serde(default)]
    pub movies: Vec<Movie>,
    #[serde(default)]
    pub downloads: Vec<DownloadItem>,
    #[serde(default)]
    pub tried_torrents: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub episode_overrides: HashMap<String, String>,
    #[serde(default)]
    pub episode_resolutions: HashMap<String, String>,
    #[serde(default)]
    pub telegram_requests: Vec<TelegramRequest>,
    #[serde(default)]
    pub live_tv_lineup: Vec<LiveTvChannel>,
    #[serde(default)]
    pub live_tv_custom_channels: Vec<LiveTvChannel>,
    /// Preserves all additional Electron keys (downloadHistory, xmltv cache, etc.) losslessly.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentSources {
    #[serde(default = "default_true")]
    pub apibay: bool,
    #[serde(default = "default_true")]
    pub knaben: bool,
    #[serde(default = "default_true")]
    pub yourbittorrent: bool,
    #[serde(default = "default_true")]
    pub torrentfunk: bool,
    #[serde(default = "default_true")]
    pub torrentz: bool,
    #[serde(default = "default_true")]
    pub torrentscsv: bool,
    #[serde(default = "default_true")]
    pub eztv: bool,
    #[serde(default = "default_true")]
    pub yts: bool,
    #[serde(default = "default_true")]
    pub therarbg: bool,
    #[serde(default = "default_true")]
    pub torrentdownloads: bool,
    #[serde(default = "default_true")]
    pub solidtorrents: bool,
    #[serde(default = "default_true")]
    pub torrentdownload: bool,
    #[serde(default = "default_true")]
    pub tpbmirror: bool,
    #[serde(default = "default_true")]
    pub limetorrents: bool,
    #[serde(default)]
    pub animetosho: bool,
    #[serde(default = "default_true")]
    pub nyaa: bool,
    #[serde(default = "default_true")]
    pub tokyotosho: bool,
    #[serde(default)]
    pub bangumi: bool,
    #[serde(default)]
    pub mikan: bool,
    #[serde(default)]
    pub dmhy: bool,
    #[serde(default)]
    pub acgnx: bool,
    #[serde(default)]
    pub subsplease: bool,
    #[serde(default)]
    pub sukebei: bool,
    #[serde(default)]
    pub jackett: bool,
    #[serde(default)]
    pub uindex: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for TorrentSources {
    fn default() -> Self {
        Self {
            apibay: true,
            knaben: true,
            yourbittorrent: true,
            torrentfunk: true,
            torrentz: true,
            torrentscsv: true,
            eztv: true,
            yts: true,
            therarbg: true,
            torrentdownloads: true,
            solidtorrents: true,
            torrentdownload: true,
            tpbmirror: true,
            limetorrents: true,
            animetosho: false,
            nyaa: true,
            tokyotosho: true,
            bangumi: false,
            mikan: false,
            dmhy: false,
            acgnx: false,
            subsplease: false,
            sukebei: false,
            jackett: false,
            uindex: false,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub library_root: String,
    #[serde(default)]
    pub library_roots: Vec<String>,
    #[serde(default)]
    pub movie_library_root: String,
    #[serde(default)]
    pub movie_library_roots: Vec<String>,
    #[serde(default)]
    pub process_folder: String,
    #[serde(default = "default_30")]
    pub min_free_space_gb: u64,
    #[serde(default = "default_1080p")]
    pub default_resolution: String,
    #[serde(default = "default_1080p")]
    pub default_movie_resolution: String,
    #[serde(default = "default_720p")]
    pub minimum_resolution: String,
    #[serde(default = "default_720p")]
    pub minimum_movie_resolution: String,
    #[serde(default = "default_200")]
    pub min_size_mb_tv_720p: u64,
    #[serde(default = "default_500")]
    pub min_size_mb_tv_1080p: u64,
    #[serde(default = "default_2000")]
    pub min_size_mb_tv_2160p: u64,
    #[serde(default = "default_200")]
    pub min_size_mb_movie_720p: u64,
    #[serde(default = "default_500")]
    pub min_size_mb_movie_1080p: u64,
    #[serde(default = "default_2000")]
    pub min_size_mb_movie_2160p: u64,
    #[serde(default = "default_refresh")]
    pub refresh_interval_minutes: u64,
    #[serde(default = "default_true", rename = "autoDownload", alias = "autoDownloadEnabled")]
    pub auto_download_enabled: bool,
    #[serde(default)]
    pub auto_upgrade_enabled: bool,
    #[serde(default)]
    pub auto_download_delay_minutes: u64,
    #[serde(default)]
    pub launch_on_startup: bool,
    #[serde(default)]
    pub restart_on_crash: bool,
    #[serde(default)]
    pub torrent_sources: TorrentSources,
    #[serde(default = "default_jackett_url")]
    pub jackett_url: String,
    #[serde(default)]
    pub jackett_api_key: String,
    #[serde(default)]
    pub webclaw_path: String,
    #[serde(default)]
    pub torrent_block_tv: String,
    #[serde(default)]
    pub torrent_block_movies: String,
    #[serde(default = "default_8")]
    pub min_seeders: u64,
    #[serde(default = "default_55")]
    pub max_connections: u64,
    #[serde(default, rename = "maxDownloadSpeedKBps")]
    pub max_download_speed_kbps: u64,
    #[serde(default, rename = "maxUploadSpeedKBps")]
    pub max_upload_speed_kbps: u64,
    #[serde(default = "default_beta")]
    pub update_channel: String,
    #[serde(default)]
    pub vpn_enabled: bool,
    #[serde(default)]
    pub vpn_config_path: String,
    #[serde(default)]
    pub vpn_config_name: String,
    #[serde(default)]
    pub vpn_username: String,
    #[serde(default)]
    pub vpn_password: String,
    #[serde(default)]
    pub vpn_require_for_torrents: bool,

    // Live TV (shared directly with Electron AppSettings)
    #[serde(default)]
    pub live_tv_enabled: bool,
    #[serde(default = "default_livetv_port")]
    pub live_tv_port: u16,
    #[serde(default = "default_lan")]
    pub live_tv_bind: String,
    #[serde(default = "default_3")]
    pub live_tv_tuners: usize,
    #[serde(default = "default_memory")]
    pub live_tv_buffer_mode: String,
    #[serde(default = "default_1024")]
    pub live_tv_buffer_kb: u64,
    #[serde(default = "default_8000")]
    pub live_tv_buffer_timeout_ms: u64,
    #[serde(default = "default_ua")]
    pub live_tv_user_agent: String,
    #[serde(default)]
    pub live_tv_ffmpeg_path: String,
    #[serde(default = "default_true")]
    pub live_tv_hide_adult: bool,
    #[serde(default = "default_none_str")]
    pub live_tv_source_type: String,
    #[serde(default)]
    pub live_tv_direct_url: String,
    #[serde(default)]
    pub live_tv_direct_name: String,
    #[serde(default)]
    pub live_tv_m3u_url: String,
    #[serde(default)]
    pub live_tv_xmltv_url: String,
    #[serde(default)]
    pub live_tv_xtream_host: String,
    #[serde(default)]
    pub live_tv_xtream_username: String,
    #[serde(default)]
    pub live_tv_xtream_password: String,
    #[serde(default = "default_80")]
    pub live_tv_xtream_port: u16,
    #[serde(default)]
    pub live_tv_xtream_hls: bool,
    #[serde(default = "default_true")]
    pub live_tv_fake_epg_missing: bool,
    #[serde(default = "default_60")]
    pub live_tv_fake_epg_minutes: u32,
    #[serde(default = "default_2")]
    pub live_tv_fake_epg_days: u32,

    // Telegram Bot (shared directly with Electron AppSettings)
    #[serde(default)]
    pub telegram_enabled: bool,
    #[serde(default)]
    pub telegram_bot_token: String,
    #[serde(default)]
    pub telegram_allowed_chat_ids: String,
    #[serde(default)]
    pub telegram_admin_chat_ids: String,
    #[serde(default)]
    pub telegram_request_chat_ids: String,
    #[serde(default)]
    pub telegram_daily_briefing: bool,
    #[serde(default = "default_9")]
    pub telegram_daily_briefing_hour: u8,

    // Web Request Portal (shared directly with Electron AppSettings)
    #[serde(default)]
    pub web_portal_enabled: bool,
    #[serde(default = "default_portal_port")]
    pub web_portal_port: u16,
    #[serde(default = "default_localhost")]
    pub web_portal_bind: String,
    #[serde(default)]
    pub web_portal_admin_password_hash: String,
    #[serde(default)]
    pub web_portal_session_secret: String,

    // FTP auto-upload (shared directly with Electron AppSettings)
    #[serde(default)]
    pub ftp_enabled: bool,
    #[serde(default)]
    pub ftp_host: String,
    #[serde(default = "default_21")]
    pub ftp_port: u16,
    #[serde(default)]
    pub ftp_user: String,
    #[serde(default)]
    pub ftp_password: String,
    #[serde(default)]
    pub ftp_remote_base_path: String,

    // MCP (Milestone 4)
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,
    #[serde(default = "default_mcp_port")]
    pub mcp_port: u16,
    #[serde(default)]
    pub mcp_token: String,

    /// Preserves all remaining Electron settings untouched.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_1080p() -> String {
    "1080p".into()
}
fn default_720p() -> String {
    "720p".into()
}
fn default_beta() -> String {
    "beta".into()
}
fn default_jackett_url() -> String {
    "http://127.0.0.1:9117".into()
}
fn default_lan() -> String {
    "lan".into()
}
fn default_localhost() -> String {
    "localhost".into()
}
fn default_memory() -> String {
    "memory".into()
}
fn default_none_str() -> String {
    "none".into()
}
fn default_ua() -> String {
    "VLC/3.0.20 LibVLC/3.0.20".into()
}
fn default_200() -> u64 {
    200
}
fn default_500() -> u64 {
    500
}
fn default_2000() -> u64 {
    2000
}
fn default_30() -> u64 {
    30
}
fn default_refresh() -> u64 {
    60
}
fn default_8() -> u64 {
    8
}
fn default_55() -> u64 {
    55
}
fn default_3() -> usize {
    3
}
fn default_1024() -> u64 {
    1024
}
fn default_8000() -> u64 {
    8000
}
fn default_80() -> u16 {
    80
}
fn default_60() -> u32 {
    60
}
fn default_2() -> u32 {
    2
}
fn default_9() -> u8 {
    9
}
fn default_21() -> u16 {
    21
}
fn default_true() -> bool {
    true
}
fn default_livetv_port() -> u16 {
    34400
}
fn default_portal_port() -> u16 {
    8787
}
fn default_mcp_port() -> u16 {
    47321
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            library_root: String::new(),
            library_roots: Vec::new(),
            movie_library_root: String::new(),
            movie_library_roots: Vec::new(),
            process_folder: String::new(),
            min_free_space_gb: 30,
            default_resolution: default_1080p(),
            default_movie_resolution: default_1080p(),
            minimum_resolution: default_720p(),
            minimum_movie_resolution: default_720p(),
            min_size_mb_tv_720p: 200,
            min_size_mb_tv_1080p: 500,
            min_size_mb_tv_2160p: 2000,
            min_size_mb_movie_720p: 200,
            min_size_mb_movie_1080p: 500,
            min_size_mb_movie_2160p: 2000,
            refresh_interval_minutes: 60,
            auto_download_enabled: true,
            auto_upgrade_enabled: false,
            auto_download_delay_minutes: 0,
            launch_on_startup: false,
            restart_on_crash: false,
            torrent_sources: TorrentSources::default(),
            jackett_url: default_jackett_url(),
            jackett_api_key: String::new(),
            webclaw_path: String::new(),
            torrent_block_tv: String::new(),
            torrent_block_movies: String::new(),
            min_seeders: 8,
            max_connections: 55,
            max_download_speed_kbps: 0,
            max_upload_speed_kbps: 0,
            update_channel: default_beta(),
            vpn_enabled: false,
            vpn_config_path: String::new(),
            vpn_config_name: String::new(),
            vpn_username: String::new(),
            vpn_password: String::new(),
            vpn_require_for_torrents: false,
            live_tv_enabled: false,
            live_tv_port: 34400,
            live_tv_bind: default_lan(),
            live_tv_tuners: 3,
            live_tv_buffer_mode: default_memory(),
            live_tv_buffer_kb: 1024,
            live_tv_buffer_timeout_ms: 8000,
            live_tv_user_agent: default_ua(),
            live_tv_ffmpeg_path: String::new(),
            live_tv_hide_adult: true,
            live_tv_source_type: default_none_str(),
            live_tv_direct_url: String::new(),
            live_tv_direct_name: String::new(),
            live_tv_m3u_url: String::new(),
            live_tv_xmltv_url: String::new(),
            live_tv_xtream_host: String::new(),
            live_tv_xtream_username: String::new(),
            live_tv_xtream_password: String::new(),
            live_tv_xtream_port: 80,
            live_tv_xtream_hls: false,
            live_tv_fake_epg_missing: true,
            live_tv_fake_epg_minutes: 60,
            live_tv_fake_epg_days: 2,
            telegram_enabled: false,
            telegram_bot_token: String::new(),
            telegram_allowed_chat_ids: String::new(),
            telegram_admin_chat_ids: String::new(),
            telegram_request_chat_ids: String::new(),
            telegram_daily_briefing: false,
            telegram_daily_briefing_hour: 9,
            web_portal_enabled: false,
            web_portal_port: 8787,
            web_portal_bind: default_localhost(),
            web_portal_admin_password_hash: String::new(),
            web_portal_session_secret: String::new(),
            ftp_enabled: false,
            ftp_host: String::new(),
            ftp_port: 21,
            ftp_user: String::new(),
            ftp_password: String::new(),
            ftp_remote_base_path: String::new(),
            mcp_enabled: true,
            mcp_port: 47321,
            mcp_token: String::new(),
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub season_number: i32,
    #[serde(default)]
    pub episode_number: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub still_path: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub downloaded_resolution: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Season {
    #[serde(default)]
    pub season_number: i32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub episodes: Vec<Episode>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Show {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub tmdb_id: i64,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub preferred_resolution: Option<String>,
    #[serde(default)]
    pub minimum_resolution: Option<String>,
    #[serde(default)]
    pub min_size_mb_720p: Option<u64>,
    #[serde(default)]
    pub min_size_mb_1080p: Option<u64>,
    #[serde(default)]
    pub min_size_mb_2160p: Option<u64>,
    #[serde(default)]
    pub library_path: Option<String>,
    #[serde(default)]
    pub monitored: Option<bool>,
    #[serde(default)]
    pub seasons: Vec<Season>,
    #[serde(default)]
    pub added_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Movie {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub tmdb_id: i64,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub release_year: Option<i32>,
    #[serde(default)]
    pub runtime: Option<i32>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub local_path: Option<String>,
    #[serde(default)]
    pub library_path: Option<String>,
    #[serde(default)]
    pub preferred_resolution: Option<String>,
    #[serde(default)]
    pub downloaded_resolution: Option<String>,
    #[serde(default)]
    pub monitored: Option<bool>,
    #[serde(default)]
    pub added_at: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TorrentCandidate {
    #[serde(default)]
    pub magnet: String,
    #[serde(default)]
    pub info_hash: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub info_hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub show_id: i64,
    #[serde(default)]
    pub show_name: String,
    #[serde(default)]
    pub season_number: i32,
    #[serde(default)]
    pub episode_number: i32,
    #[serde(default)]
    pub episode_title: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub movie_id: Option<i64>,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub download_speed: f64,
    #[serde(default)]
    pub upload_speed: f64,
    #[serde(default)]
    pub num_peers: i32,
    #[serde(default)]
    pub num_seeders: i32,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub save_path: String,
    #[serde(default)]
    pub magnet: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub tried_info_hashes: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual_override: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TelegramRequest {
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_show_str", alias = "kind")]
    pub media_type: String,
    #[serde(default)]
    pub media_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub poster_url: Option<String>,
    #[serde(default)]
    pub requester_chat_id: i64,
    #[serde(default)]
    pub requester_name: Option<String>,
    #[serde(default)]
    pub requester_client_id: Option<String>,
    #[serde(default = "default_pending_str")]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub resolved_at: Option<String>,
    #[serde(default)]
    pub resolved_by_chat_id: Option<i64>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_show_str() -> String {
    "show".into()
}
fn default_pending_str() -> String {
    "pending".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LiveTvChannel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub number: i32,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub logo: String,
    #[serde(default)]
    pub tvg_id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub logo_custom: Option<bool>,
    #[serde(default)]
    pub epg_custom: Option<bool>,
    #[serde(default)]
    pub fake_epg: Option<bool>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub library_mode: Option<String>,
    #[serde(default)]
    pub show_tmdb_id: Option<i64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct LiveTvStatus {
    pub enabled: bool,
    pub listening: bool,
    pub port: u16,
    pub bind: String,
    pub ffmpeg_found: bool,
    pub ffmpeg_path: Option<String>,
    pub hw_encoder: Option<String>,
    pub epg_channel_count: usize,
    pub library_now_playing: HashMap<String, String>,
    pub tuners: usize,
    pub tuners_in_use: usize,
    pub channel_count: usize,
    pub enabled_count: usize,
    pub last_error: Option<String>,
    pub last_refresh: Option<String>,
    pub tuner_url: String,
    pub xmltv_url: String,
    pub active: Vec<(i32, String)>,
}

#[derive(Debug, Clone)]
pub struct LiveTvTestResult {
    pub ok: bool,
    #[allow(dead_code)]
    pub latency_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct TelegramStatus {
    pub enabled: bool,
    pub configured: bool,
    pub polling: bool,
    pub last_update_id: Option<i64>,
    pub last_error: Option<String>,
    pub last_ok_at: Option<String>,
    pub admin_chat_id_count: usize,
    pub request_chat_id_count: usize,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct WebPortalStatus {
    pub enabled: bool,
    pub listening: bool,
    pub port: u16,
    pub bind: String,
    pub urls: Vec<String>,
    pub last_error: Option<String>,
    pub password_set: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TvSearchResult {
    pub id: i64,
    pub name: String,
    pub overview: String,
    pub poster_url: Option<String>,
    pub first_air_date: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct MovieSearchResult {
    pub id: i64,
    pub imdb_id: String,
    pub title: String,
    pub overview: String,
    pub poster_url: Option<String>,
    pub release_year: Option<i32>,
}

#[derive(Debug, Clone)]
pub struct SearchResult {
    pub title: String,
    pub magnet: String,
    pub size: u64,
    pub seeders: u64,
    #[allow(dead_code)]
    pub leechers: u64,
    pub source: String,
    pub resolution: Option<String>,
    pub info_hash: String,
    pub published_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct QualityRules {
    pub preferred: String,
    pub minimum: String,
    pub min_size_mb_720p: u64,
    pub min_size_mb_1080p: u64,
    pub min_size_mb_2160p: u64,
    pub min_seeders: u64,
    /// When true (user manually picked a torrent, pasted a magnet, or uploaded a .torrent),
    /// bypass all pre-download and post-download resolution/size rejections.
    pub manual_override: bool,
}

impl QualityRules {
    pub fn for_episode(settings: &AppSettings, show: Option<&Show>) -> Self {
        let preferred = show
            .and_then(|s| s.preferred_resolution.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| settings.default_resolution.clone());
        let min_720 = show
            .and_then(|s| s.min_size_mb_720p)
            .unwrap_or(settings.min_size_mb_tv_720p);
        let min_1080 = show
            .and_then(|s| s.min_size_mb_1080p)
            .unwrap_or(settings.min_size_mb_tv_1080p);
        let min_2160 = show
            .and_then(|s| s.min_size_mb_2160p)
            .unwrap_or(settings.min_size_mb_tv_2160p);
        let minimum = show
            .and_then(|s| s.minimum_resolution.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| settings.minimum_resolution.clone());
        Self {
            preferred,
            minimum,
            min_size_mb_720p: min_720,
            min_size_mb_1080p: min_1080,
            min_size_mb_2160p: min_2160,
            min_seeders: settings.min_seeders,
            manual_override: false,
        }
    }

    pub fn for_movie(settings: &AppSettings, movie: Option<&Movie>) -> Self {
        let preferred = movie
            .and_then(|m| m.preferred_resolution.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| {
                if settings.default_movie_resolution.is_empty() {
                    settings.default_resolution.clone()
                } else {
                    settings.default_movie_resolution.clone()
                }
            });
        let minimum = if settings.minimum_movie_resolution.is_empty() {
            settings.minimum_resolution.clone()
        } else {
            settings.minimum_movie_resolution.clone()
        };
        Self {
            preferred,
            minimum,
            min_size_mb_720p: settings.min_size_mb_movie_720p,
            min_size_mb_1080p: settings.min_size_mb_movie_1080p,
            min_size_mb_2160p: settings.min_size_mb_movie_2160p,
            min_seeders: settings.min_seeders,
            manual_override: false,
        }
    }

    /// Bypass all resolution and minimum-size rejections for manually added torrents
    /// (torrent search picks, manual magnet links, and `.torrent` file uploads).
    pub fn manual_override(mut self) -> Self {
        self.minimum = "any".into();
        self.min_size_mb_720p = 0;
        self.min_size_mb_1080p = 0;
        self.min_size_mb_2160p = 0;
        self.min_seeders = 0;
        self.manual_override = true;
        self
    }

    pub fn min_mb_for(&self, res: &str) -> u64 {
        match res {
            "720p" => self.min_size_mb_720p,
            "1080p" => self.min_size_mb_1080p,
            "2160p" => self.min_size_mb_2160p,
            _ => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VpnConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Error,
}

#[derive(Debug, Clone)]
pub struct VpnStatus {
    pub enabled: bool,
    pub state: VpnConnectionState,
    pub message: String,
    pub openvpn_found: bool,
    pub openvpn_path: Option<String>,
    pub openvpn_version: Option<String>,
    pub config_path: Option<String>,
    pub config_name: Option<String>,
    pub bind_address: Option<String>,
    pub bind_if_index: Option<u32>,
    pub bind_device_name: Option<String>,
    pub require_for_torrents: bool,
    pub kill_switch: bool,
    pub last_error: Option<String>,
}

impl Default for VpnStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            state: VpnConnectionState::Disconnected,
            message: "Disconnected".into(),
            openvpn_found: false,
            openvpn_path: None,
            openvpn_version: None,
            config_path: None,
            config_name: None,
            bind_address: None,
            bind_if_index: None,
            bind_device_name: None,
            require_for_torrents: false,
            kill_switch: false,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct UpdateInfo {
    pub version: String,
    pub installer_name: String,
    pub download_url: String,
    pub sha512: String,
    pub size: u64,
    pub channel: String,
}

impl Show {
    pub fn missing_count(&self) -> usize {
        self.seasons
            .iter()
            .flat_map(|s| s.episodes.iter())
            .filter(|e| matches!(e.status.as_str(), "missing" | "aired"))
            .count()
    }

    pub fn downloaded_count(&self) -> usize {
        self.seasons
            .iter()
            .flat_map(|s| s.episodes.iter())
            .filter(|e| e.status == "downloaded")
            .count()
    }

    pub fn total_episodes(&self) -> usize {
        self.seasons.iter().map(|s| s.episodes.len()).sum()
    }
}
