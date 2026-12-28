use crate::types::{AppData, AppSettings, Episode, Movie, Show};
use anyhow::{Context, Result};
use chrono::Local;
use directories::BaseDirs;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "avi", "m4v", "wmv", "ts", "mov", "webm"];

/// Resolve Nightfeed's shared data folder (`%APPDATA%\Nightfeed` on Windows)
/// so Stable (Electron) and Beta (Rust) share the exact same library, settings, posters, and logs.
pub fn app_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("NIGHTFEED_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(base) = BaseDirs::new() {
        let nightfeed = base.config_dir().join("Nightfeed");
        if nightfeed.join("torrent-data.json").exists() {
            return nightfeed;
        }
        let legacy = base.config_dir().join("tv-show-manager");
        if legacy.join("torrent-data.json").exists() {
            return legacy;
        }
        return nightfeed;
    }
    PathBuf::from(".")
}

pub fn store_path() -> PathBuf {
    app_data_dir().join("torrent-data.json")
}

pub fn poster_cache_dir() -> PathBuf {
    app_data_dir().join("poster-cache")
}

pub fn logs_dir() -> PathBuf {
    app_data_dir().join("logs")
}

pub fn load_app_data() -> Result<AppData> {
    let p = store_path();
    if !p.exists() {
        return Ok(AppData::default());
    }
    let raw = fs::read_to_string(&p).with_context(|| format!("Failed reading {}", p.display()))?;
    let mut data: AppData = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .with_context(|| format!("Failed parsing {}", p.display()))?;
    normalize_settings(&mut data.settings);
    Ok(data)
}

pub fn save_app_data(data: &AppData) -> Result<()> {
    let p = store_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = p.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(data)?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &p).or_else(|_| {
        // Fallback if target is briefly locked on Windows
        let _ = fs::remove_file(&p);
        fs::rename(&tmp, &p)
    })?;
    Ok(())
}

pub fn normalize_settings(s: &mut AppSettings) {
    s.library_roots.retain(|r| !r.trim().is_empty());
    if s.library_roots.is_empty() && !s.library_root.trim().is_empty() {
        s.library_roots.push(s.library_root.clone());
    }
    if let Some(first) = s.library_roots.first() {
        s.library_root = first.clone();
    }
    s.movie_library_roots.retain(|r| !r.trim().is_empty());
    if s.movie_library_roots.is_empty() && !s.movie_library_root.trim().is_empty() {
        s.movie_library_roots.push(s.movie_library_root.clone());
    }
    if let Some(first) = s.movie_library_roots.first() {
        s.movie_library_root = first.clone();
    }
    // Mirror Electron's legacy telegramAllowedChatIds migration
    if s.telegram_admin_chat_ids.trim().is_empty()
        && s.telegram_request_chat_ids.trim().is_empty()
        && !s.telegram_allowed_chat_ids.trim().is_empty()
    {
        s.telegram_admin_chat_ids = s.telegram_allowed_chat_ids.clone();
    } else if !s.telegram_admin_chat_ids.trim().is_empty() {
        s.telegram_allowed_chat_ids = s.telegram_admin_chat_ids.clone();
    }
    // Auto-generate an MCP bearer token if MCP is enabled and token is empty (matches Electron)
    if s.mcp_enabled && s.mcp_token.trim().len() < 16 {
        s.mcp_token = crate::mcp::generate_mcp_token();
    }
    if s.update_channel != "stable" && s.update_channel != "beta" {
        s.update_channel = "beta".into();
    }
}

pub fn episode_key(show_id: i64, season: i32, episode: i32) -> String {
    format!("{}:{}:{}", show_id, season, episode)
}

pub fn sanitize_name(input: &str) -> String {
    let mut s: String = input
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if (c as u32) < 32 => ' ',
            _ => c,
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    if s.is_empty() {
        return "Untitled".into();
    }
    let upper = s.to_ascii_uppercase();
    let reserved = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
        "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if reserved.contains(&upper.as_str()) {
        format!("{}_", s)
    } else {
        s
    }
}

fn is_video_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|ext| VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn matches_season_episode(filename: &str, season: i32, episode: i32) -> bool {
    let lower = filename.to_ascii_lowercase();
    let s2 = format!("{:02}", season);
    let e2 = format!("{:02}", episode);
    let patterns = [
        format!("s{}e{}", s2, e2),
        format!("s{}e{}", season, e2),
        format!("s{}e{}", s2, episode),
        format!("s{}e{}", season, episode),
        format!("{}x{}", season, e2),
        format!("{}x{}", s2, e2),
    ];
    for pat in &patterns {
        let bytes = lower.as_bytes();
        let pbytes = pat.as_bytes();
        let mut start = 0;
        while let Some(pos) = lower[start..].find(pat) {
            let idx = start + pos;
            let after = idx + pbytes.len();
            let next_is_digit = bytes
                .get(after)
                .map(|b| b.is_ascii_digit())
                .unwrap_or(false);
            let prev_is_alnum = idx > 0
                && bytes
                    .get(idx - 1)
                    .map(|b| b.is_ascii_alphanumeric())
                    .unwrap_or(false);
            if !next_is_digit && !prev_is_alnum {
                return true;
            }
            start = idx + 1;
        }
    }
    false
}

pub fn find_local_episode(
    show: &Show,
    season: i32,
    episode: i32,
    settings: &AppSettings,
) -> Option<String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(ref lp) = show.library_path {
        if !lp.trim().is_empty() {
            roots.push(PathBuf::from(lp));
        }
    }
    let show_folder = sanitize_name(&show.name);
    let mut seen = HashSet::new();
    for r in settings
        .library_roots
        .iter()
        .chain(std::iter::once(&settings.library_root))
    {
        if r.trim().is_empty() || !seen.insert(r.to_ascii_lowercase()) {
            continue;
        }
        roots.push(PathBuf::from(r).join(&show_folder));
    }
    for base in roots {
        let season_dirs = [
            base.join(format!("Season {}", season)),
            base.join(format!("Season {:02}", season)),
            base.clone(),
        ];
        for dir in season_dirs {
            if let Ok(entries) = fs::read_dir(&dir) {
                for ent in entries.flatten() {
                    let path = ent.path();
                    if !path.is_file() || !is_video_file(&path) {
                        continue;
                    }
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if matches_season_episode(name, season, episode) {
                            return Some(path.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn refresh_show_local_statuses(
    show: &mut Show,
    settings: &AppSettings,
    overrides: &std::collections::HashMap<String, String>,
) {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let show_clone = show.clone();
    for season in &mut show.seasons {
        for ep in &mut season.episodes {
            apply_episode_status(ep, &show_clone, settings, overrides, &today);
        }
    }
}

fn apply_episode_status(
    ep: &mut Episode,
    show: &Show,
    settings: &AppSettings,
    overrides: &std::collections::HashMap<String, String>,
    today: &str,
) {
    let key = episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
    if let Some(ov) = overrides.get(&key) {
        if ov == "ignored" {
            ep.status = "ignored".into();
            return;
        }
    }
    if let Some(local) = find_local_episode(show, ep.season_number, ep.episode_number, settings) {
        ep.local_path = Some(local);
        ep.status = "downloaded".into();
        return;
    }
    ep.local_path = None;
    if let Some(ov) = overrides.get(&key) {
        ep.status = ov.clone();
        return;
    }
    if let Some(ref air) = ep.air_date {
        if !air.is_empty() && air.as_str() > today {
            ep.status = "upcoming".into();
            return;
        }
    }
    if ep.status != "downloading" {
        ep.status = "missing".into();
    }
}

pub fn find_local_movie(movie: &Movie, settings: &AppSettings) -> Option<String> {
    if let Some(ref lp) = movie.local_path {
        let p = PathBuf::from(lp);
        if p.is_file() && is_video_file(&p) {
            return Some(lp.clone());
        }
    }
    let clean = sanitize_name(&movie.title);
    let with_year = match movie.release_year {
        Some(y) if y > 1800 => format!("{} ({})", clean, y),
        _ => clean.clone(),
    };
    let mut seen = HashSet::new();
    for r in settings
        .movie_library_roots
        .iter()
        .chain(std::iter::once(&settings.movie_library_root))
    {
        if r.trim().is_empty() || !seen.insert(r.to_ascii_lowercase()) {
            continue;
        }
        let root = PathBuf::from(r);
        for folder in [&with_year, &clean] {
            let dir = root.join(folder);
            if let Ok(entries) = fs::read_dir(&dir) {
                let mut best: Option<(u64, PathBuf)> = None;
                for ent in entries.flatten() {
                    let p = ent.path();
                    if p.is_file() && is_video_file(&p) {
                        let sz = ent.metadata().map(|m| m.len()).unwrap_or(0);
                        if best.as_ref().map(|b| sz > b.0).unwrap_or(true) {
                            best = Some((sz, p));
                        }
                    }
                }
                if let Some((_, p)) = best {
                    return Some(p.to_string_lossy().to_string());
                }
            }
        }
    }
    None
}

pub fn read_latest_log_tail(max_lines: usize) -> (Option<PathBuf>, String) {
    let dir = logs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return (None, String::new());
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("log"))
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    let Some(latest) = files.pop() else {
        return (None, String::new());
    };
    let content = fs::read_to_string(&latest).unwrap_or_default();
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    (Some(latest), lines[start..].join("\n"))
}

pub fn append_log(category: &str, msg: &str) {
    let dir = logs_dir();
    let _ = fs::create_dir_all(&dir);
    let now = Local::now();
    let file = dir.join(format!("nightfeed-{}.log", now.format("%Y-%m-%d")));
    let line = format!(
        "{} [INFO] [{}] [rust] {}\n",
        now.format("%Y-%m-%d %H:%M:%S"),
        category,
        msg
    );
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(file) {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_matcher_avoids_s1e1_matching_s1e10() {
        assert!(matches_season_episode("Show.S01E01.1080p.mkv", 1, 1));
        assert!(matches_season_episode("Show.S1E1.1080p.mkv", 1, 1));
        assert!(!matches_season_episode("Show.S1E10.1080p.mkv", 1, 1));
        assert!(!matches_season_episode("Show.S01E11.1080p.mkv", 1, 1));
    }

    #[test]
    fn sanitize_strips_dots_and_reserved() {
        assert_eq!(sanitize_name("Show: Test..."), "Show Test");
        assert_eq!(sanitize_name("CON"), "CON_");
    }

    #[test]
    fn electron_store_json_roundtrips_losslessly() {
        let electron_json = r#"{
            "settings": {
                "libraryRoot": "D:\\TV",
                "libraryRoots": ["D:\\TV", "E:\\TV2"],
                "movieLibraryRoot": "D:\\Movies",
                "movieLibraryRoots": ["D:\\Movies"],
                "processFolder": "D:\\Staging",
                "defaultResolution": "2160p",
                "defaultMovieResolution": "1080p",
                "minSizeMbTv1080p": 750,
                "minSizeMbMovie1080p": 1500,
                "autoDownload": false,
                "minSeeders": 12,
                "maxConnections": 60,
                "maxDownloadSpeedKBps": 5000,
                "torrentSources": { "apibay": true, "yts": false, "jackett": true },
                "jackettUrl": "http://127.0.0.1:9117",
                "jackettApiKey": "abc123",
                "vpnEnabled": true,
                "vpnConfigName": "myvpn.ovpn",
                "vpnRequireForTorrents": true,
                "liveTvEnabled": true,
                "liveTvPort": 34401,
                "liveTvSourceType": "m3u",
                "liveTvM3uUrl": "https://iptv.example/list.m3u",
                "telegramEnabled": true,
                "telegramBotToken": "123:tok",
                "telegramAdminChatIds": "99999",
                "webPortalEnabled": true,
                "webPortalPort": 8788,
                "webPortalAdminPasswordHash": "scrypt:001122:aabbcc",
                "ftpEnabled": true,
                "ftpHost": "nas.local",
                "ftpPort": 2121,
                "mcpEnabled": true,
                "mcpPort": 47321,
                "mcpToken": "0123456789abcdef0123456789abcdef",
                "updateChannel": "beta",
                "launchOnStartup": true
            },
            "shows": [],
            "movies": [],
            "downloadHistory": [{"at": "2026-01-01", "title": "Test", "kind": "movie"}]
        }"#;

        let mut data: AppData = serde_json::from_str(electron_json).unwrap();
        normalize_settings(&mut data.settings);
        assert_eq!(data.settings.library_root, "D:\\TV");
        assert_eq!(data.settings.library_roots.len(), 2);
        assert_eq!(data.settings.movie_library_root, "D:\\Movies");
        assert_eq!(data.settings.process_folder, "D:\\Staging");
        assert_eq!(data.settings.default_resolution, "2160p");
        assert_eq!(data.settings.min_size_mb_tv_1080p, 750);
        assert!(!data.settings.auto_download_enabled);
        assert!(!data.settings.torrent_sources.yts);
        assert!(data.settings.torrent_sources.jackett);
        assert!(data.settings.vpn_enabled);
        assert!(data.settings.vpn_require_for_torrents);
        assert_eq!(data.settings.live_tv_port, 34401);
        assert_eq!(data.settings.telegram_admin_chat_ids, "99999");
        assert_eq!(data.settings.web_portal_port, 8788);
        assert_eq!(data.settings.ftp_host, "nas.local");
        assert_eq!(data.settings.mcp_token, "0123456789abcdef0123456789abcdef");

        let saved = serde_json::to_string(&data).unwrap();
        let val: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(val["settings"]["launchOnStartup"], true);
        assert_eq!(val["settings"]["autoDownload"], false);
        assert_eq!(val["downloadHistory"][0]["title"], "Test");
    }
}
