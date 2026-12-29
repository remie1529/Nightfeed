use crate::types::{AppData, AppSettings, Movie, Show};
use anyhow::{Context, Result};
use chrono::Local;
use directories::BaseDirs;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "avi", "m4v", "wmv", "ts", "mov", "flv", "webm"];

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

fn dedup_roots(primary: &str, list: &mut Vec<String>) {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |raw: &str| {
        let t = raw.trim();
        if t.is_empty() {
            return;
        }
        let key = t.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        if seen.insert(key) {
            out.push(t.to_string());
        }
    };
    for r in list.iter() {
        push(r);
    }
    // Preserve primary root if it wasn't in the list (e.g. migrated from an older config)
    push(primary);
    *list = out;
}

pub fn normalize_settings(s: &mut AppSettings) {
    dedup_roots(&s.library_root, &mut s.library_roots);
    if let Some(first) = s.library_roots.first() {
        s.library_root = first.clone();
    }
    dedup_roots(&s.movie_library_root, &mut s.movie_library_roots);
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

#[cfg(test)]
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

/// Electron-compatible `sanitizeName` (strips forbidden Windows chars instead of replacing with space).
pub fn sanitize_name_compact(input: &str) -> String {
    let mut s: String = input
        .chars()
        .filter(|&c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && (c as u32) >= 32)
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

/// Instant, zero-disk-I/O pass: flips episodes whose `air_date <= today` from `upcoming` to `missing`
/// without touching the filesystem, while preserving `downloaded` and `ignored` states.
pub fn refresh_show_air_dates_in_memory(
    show: &mut Show,
    overrides: &std::collections::HashMap<String, String>,
) {
    let today = Local::now().format("%Y-%m-%d").to_string();
    for season in &mut show.seasons {
        for ep in &mut season.episodes {
            // Downloaded episodes stay downloaded even if a stale "ignored" override existed;
            // ignored episodes never flip to missing.
            if ep.status == "downloaded" || ep.status == "downloading" || ep.status == "ignored" {
                continue;
            }
            let key = episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
            if let Some(ov) = overrides.get(&key) {
                if ov == "ignored" {
                    ep.status = "ignored".into();
                    continue;
                }
            }
            if let Some(ref air) = ep.air_date {
                if !air.is_empty() && air.as_str() <= today.as_str() {
                    ep.status = "missing".into();
                } else if !air.is_empty() && air.as_str() > today.as_str() {
                    ep.status = "upcoming".into();
                }
            }
        }
    }
}

/// Preserve existing user/local episode states (`ignored`, `local_path`, `downloaded_resolution`)
/// when replacing a show with freshly fetched TVMaze metadata.
pub fn preserve_show_state_on_refresh(existing: &Show, refreshed: &mut Show) {
    refreshed.preferred_resolution = existing.preferred_resolution.clone();
    refreshed.library_path = existing.library_path.clone();
    refreshed.monitored = existing.monitored;
    refreshed.added_at = existing.added_at.clone();
    let mut prev_map: std::collections::HashMap<(i32, i32), (String, Option<String>, Option<String>)> =
        std::collections::HashMap::new();
    for s in &existing.seasons {
        for ep in &s.episodes {
            prev_map.insert(
                (ep.season_number, ep.episode_number),
                (
                    ep.status.clone(),
                    ep.local_path.clone(),
                    ep.downloaded_resolution.clone(),
                ),
            );
        }
    }
    for s in &mut refreshed.seasons {
        for ep in &mut s.episodes {
            if let Some((st, lp, res)) = prev_map.get(&(ep.season_number, ep.episode_number)) {
                if st == "ignored" || st == "downloading" || st == "downloaded" {
                    ep.status = st.clone();
                }
                if ep.local_path.is_none() {
                    ep.local_path = lp.clone();
                }
                if ep.downloaded_resolution.is_none() {
                    ep.downloaded_resolution = res.clone();
                }
            }
        }
    }
}

fn split_title_and_year(raw: &str) -> (String, Option<i32>) {
    static RE_PAREN_YEAR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_TRAIL_YEAR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let trimmed = raw.trim();
    let re_paren =
        RE_PAREN_YEAR.get_or_init(|| regex::Regex::new(r"^(.*?)\s*[\(\[](\d{4})[\)\]]\s*$").unwrap());
    if let Some(cap) = re_paren.captures(trimmed) {
        if let Ok(y) = cap[2].parse::<i32>() {
            if (1900..=2100).contains(&y) {
                return (cap[1].trim().to_string(), Some(y));
            }
        }
    }
    let re_trail =
        RE_TRAIL_YEAR.get_or_init(|| regex::Regex::new(r"^(.*?)[.\s_-]+(\d{4})$").unwrap());
    if let Some(cap) = re_trail.captures(trimmed) {
        if let Ok(y) = cap[2].parse::<i32>() {
            if (1900..=2100).contains(&y) && !cap[1].trim().is_empty() {
                return (cap[1].trim().to_string(), Some(y));
            }
        }
    }
    (trimmed.to_string(), None)
}

fn normalize_title_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        match ch {
            '\'' | '\u{2019}' | '\u{2018}' | '`' => continue,
            '&' => {
                if !prev_space {
                    out.push(' ');
                }
                out.push_str("and ");
                prev_space = true;
            }
            c if c.is_alphanumeric() => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
                prev_space = false;
            }
            _ => {
                if !prev_space {
                    out.push(' ');
                    prev_space = true;
                }
            }
        }
    }
    out.trim().to_string()
}

fn show_premiere_year(show: &Show) -> Option<i32> {
    show.first_air_date
        .as_deref()
        .and_then(|d| d.get(0..4))
        .and_then(|y| y.parse::<i32>().ok())
}

fn normalize_path_key(p: &Path) -> String {
    p.to_string_lossy()
        .trim()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

fn collect_unique_roots(list: &[String], primary: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for r in list.iter().map(|s| s.as_str()).chain(std::iter::once(primary)) {
        let t = r.trim();
        if t.is_empty() {
            continue;
        }
        let key = t.trim_end_matches(['\\', '/']).to_ascii_lowercase();
        if seen.insert(key) {
            out.push(PathBuf::from(t));
        }
    }
    out
}

/// Pre-scanned top-level index of all configured TV library roots (built ONCE per scan pass).
pub struct TvRootIndex {
    pub mounted_roots: Vec<PathBuf>,
    by_exact_lower: std::collections::HashMap<String, Vec<PathBuf>>,
    by_norm: std::collections::HashMap<String, Vec<(PathBuf, Option<i32>)>>,
}

impl TvRootIndex {
    pub fn scan(settings: &AppSettings) -> Self {
        let mut mounted_roots = Vec::new();
        let mut by_exact_lower: std::collections::HashMap<String, Vec<PathBuf>> =
            std::collections::HashMap::new();
        let mut by_norm: std::collections::HashMap<String, Vec<(PathBuf, Option<i32>)>> =
            std::collections::HashMap::new();

        for root in collect_unique_roots(&settings.library_roots, &settings.library_root) {
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            mounted_roots.push(root);
            for ent in entries.flatten() {
                let path = ent.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                by_exact_lower
                    .entry(fname.to_ascii_lowercase())
                    .or_default()
                    .push(path.clone());
                let (base_title, folder_year) = split_title_and_year(fname);
                let norm_full = normalize_title_key(fname);
                if !norm_full.is_empty() {
                    by_norm
                        .entry(norm_full)
                        .or_default()
                        .push((path.clone(), folder_year));
                }
                let norm_base = normalize_title_key(&base_title);
                if !norm_base.is_empty() && norm_base != normalize_title_key(fname) {
                    by_norm
                        .entry(norm_base)
                        .or_default()
                        .push((path, folder_year));
                }
            }
        }

        Self {
            mounted_roots,
            by_exact_lower,
            by_norm,
        }
    }

    pub fn is_mounted(&self, show: &Show) -> bool {
        if !self.mounted_roots.is_empty() {
            return true;
        }
        show.library_path
            .as_deref()
            .map(|p| !p.trim().is_empty() && Path::new(p.trim()).exists())
            .unwrap_or(false)
    }

    /// Collect ALL matching folders for `show` across EVERY mounted TV library root.
    pub fn find_show_dirs(&self, show: &Show) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut seen = HashSet::new();
        let mut push_dir = |p: PathBuf| {
            if p.is_dir() && seen.insert(normalize_path_key(&p)) {
                dirs.push(p);
            }
        };

        if let Some(ref lp) = show.library_path {
            if !lp.trim().is_empty() {
                push_dir(PathBuf::from(lp.trim()));
            }
        }

        let name_compact = sanitize_name_compact(&show.name);
        let name_space = sanitize_name(&show.name);
        for candidate in [&name_compact, &name_space] {
            if let Some(list) = self.by_exact_lower.get(&candidate.to_ascii_lowercase()) {
                for p in list {
                    push_dir(p.clone());
                }
            }
        }

        let show_year = show_premiere_year(show);
        let (show_base, show_name_year) = split_title_and_year(&show.name);
        let eff_year = show_name_year.or(show_year);
        let mut norm_keys = Vec::new();
        let k1 = normalize_title_key(&show.name);
        if !k1.is_empty() {
            norm_keys.push(k1);
        }
        let k2 = normalize_title_key(&show_base);
        if !k2.is_empty() && !norm_keys.contains(&k2) {
            norm_keys.push(k2);
        }
        for key in norm_keys {
            if let Some(list) = self.by_norm.get(&key) {
                for (p, folder_year) in list {
                    if let (Some(fy), Some(sy)) = (folder_year, eff_year) {
                        if (fy - sy).abs() > 1 {
                            continue;
                        }
                    }
                    push_dir(p.clone());
                }
            }
        }

        dirs
    }
}

/// Pre-scanned top-level index of all configured Movie library roots (built ONCE per scan pass).
pub struct MovieRootIndex {
    pub mounted_roots: Vec<PathBuf>,
    root_keys: HashSet<String>,
    dirs_by_exact: std::collections::HashMap<String, Vec<PathBuf>>,
    dirs_by_norm: std::collections::HashMap<String, Vec<(PathBuf, Option<i32>)>>,
    loose_files: Vec<(PathBuf, String, String, Option<i32>)>,
}

impl MovieRootIndex {
    pub fn scan(settings: &AppSettings) -> Self {
        let mut mounted_roots = Vec::new();
        let mut root_keys = HashSet::new();
        let mut dirs_by_exact: std::collections::HashMap<String, Vec<PathBuf>> =
            std::collections::HashMap::new();
        let mut dirs_by_norm: std::collections::HashMap<String, Vec<(PathBuf, Option<i32>)>> =
            std::collections::HashMap::new();
        let mut loose_files = Vec::new();

        for root in collect_unique_roots(&settings.movie_library_roots, &settings.movie_library_root) {
            root_keys.insert(normalize_path_key(&root));
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            mounted_roots.push(root);
            for ent in entries.flatten() {
                let path = ent.path();
                if path.is_dir() {
                    let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    dirs_by_exact
                        .entry(fname.to_ascii_lowercase())
                        .or_default()
                        .push(path.clone());
                    let (base_title, fy) = split_title_and_year(fname);
                    let nf = normalize_title_key(fname);
                    if !nf.is_empty() {
                        dirs_by_norm.entry(nf).or_default().push((path.clone(), fy));
                    }
                    let nb = normalize_title_key(&base_title);
                    if !nb.is_empty() && nb != normalize_title_key(fname) {
                        dirs_by_norm.entry(nb).or_default().push((path, fy));
                    }
                } else if path.is_file() && is_video_file(&path) {
                    if let Some(stem) = path.file_stem().and_then(|n| n.to_str()) {
                        let (base_title, fy) = split_title_and_year(stem);
                        loose_files.push((
                            path.clone(),
                            stem.to_ascii_lowercase(),
                            normalize_title_key(&base_title),
                            fy,
                        ));
                    }
                }
            }
        }

        Self {
            mounted_roots,
            root_keys,
            dirs_by_exact,
            dirs_by_norm,
            loose_files,
        }
    }

    pub fn is_mounted(&self, movie: &Movie) -> bool {
        if !self.mounted_roots.is_empty() {
            return true;
        }
        movie
            .library_path
            .as_deref()
            .or(movie.local_path.as_deref())
            .map(|p| !p.trim().is_empty() && Path::new(p.trim()).exists())
            .unwrap_or(false)
    }

    pub fn find_movie(&self, movie: &Movie) -> Option<String> {
        // 1. Direct existing video file path
        for cand in [movie.local_path.as_deref(), movie.library_path.as_deref()]
            .into_iter()
            .flatten()
        {
            let t = cand.trim();
            if !t.is_empty() {
                let p = Path::new(t);
                if p.is_file() && is_video_file(p) {
                    return Some(t.to_string());
                }
            }
        }

        // 2. Collect candidate dedicated movie subfolders across ALL movie roots
        let mut candidate_dirs = Vec::new();
        let mut seen = HashSet::new();
        let mut push_dir = |p: PathBuf| {
            let key = normalize_path_key(&p);
            if !self.root_keys.contains(&key) && p.is_dir() && seen.insert(key) {
                candidate_dirs.push(p);
            }
        };

        if let Some(ref lp) = movie.library_path {
            if !lp.trim().is_empty() {
                push_dir(PathBuf::from(lp.trim()));
            }
        }

        let clean_compact = sanitize_name_compact(&movie.title);
        let clean_space = sanitize_name(&movie.title);
        let mut exact_names = vec![clean_compact.clone(), clean_space.clone()];
        if let Some(y) = movie.release_year.filter(|&y| y > 1800) {
            exact_names.insert(0, format!("{} ({})", clean_compact, y));
            exact_names.insert(1, format!("{} ({})", clean_space, y));
        }
        for name in &exact_names {
            if let Some(list) = self.dirs_by_exact.get(&name.to_ascii_lowercase()) {
                for p in list {
                    push_dir(p.clone());
                }
            }
        }

        let want_title = normalize_title_key(&movie.title);
        if !want_title.is_empty() {
            if let Some(list) = self.dirs_by_norm.get(&want_title) {
                for (p, fy) in list {
                    if let (Some(fy), Some(my)) = (fy, movie.release_year.filter(|&y| y > 1800)) {
                        if (fy - my).abs() > 1 {
                            continue;
                        }
                    }
                    push_dir(p.clone());
                }
            }
        }

        for dir in candidate_dirs {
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

        // 3. Loose video file directly inside any movie library root (must match title/year)
        let exact_lowers: Vec<String> = exact_names
            .iter()
            .map(|n| n.to_ascii_lowercase())
            .collect();
        for (path, stem_lower, norm_base, fy) in &self.loose_files {
            if exact_lowers.iter().any(|e| e == stem_lower) {
                return Some(path.to_string_lossy().to_string());
            }
            if !want_title.is_empty() && norm_base == &want_title {
                if let (Some(fy), Some(my)) = (fy, movie.release_year.filter(|&y| y > 1800)) {
                    if (fy - my).abs() > 1 {
                        continue;
                    }
                }
                return Some(path.to_string_lossy().to_string());
            }
        }

        None
    }
}

fn parse_season_dir_number(name: &str) -> Option<i32> {
    static RE_SEASON: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("specials") {
        return Some(0);
    }
    let re = RE_SEASON.get_or_init(|| {
        regex::Regex::new(r"(?i)^(?:season|seizoen|staffel|series|s)\s*0*(\d+)\b").unwrap()
    });
    re.captures(trimmed)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<i32>().ok())
}

fn parse_episode_numbers_from_filename(
    name: &str,
    folder_season_hint: Option<i32>,
) -> Vec<(i32, i32)> {
    static RE_SE_MULTI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_SE_CONT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_X: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_EP_ONLY: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static RE_LEAD_NUM: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();

    let mut out = Vec::new();
    fn push_unique(out: &mut Vec<(i32, i32)>, pair: (i32, i32)) {
        if !out.contains(&pair) {
            out.push(pair);
        }
    }

    // Matches S01E02, S01E02E03, S01E02-E03, S01E02-03
    let re_se = RE_SE_MULTI.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:^|[^a-z0-9])S(\d{1,2})E(\d{1,3})((?:(?:\s*-\s*E?|\s*E)\d{1,3})*)(?:[^0-9]|$)",
        )
        .unwrap()
    });
    let re_cont =
        RE_SE_CONT.get_or_init(|| regex::Regex::new(r"(?i)(-\s*E?|E)(\d{1,3})").unwrap());

    for cap in re_se.captures_iter(name) {
        if let (Ok(s), Ok(e1)) = (cap[1].parse::<i32>(), cap[2].parse::<i32>()) {
            push_unique(&mut out, (s, e1));
            if let Some(rest) = cap.get(3).map(|m| m.as_str()).filter(|r| !r.is_empty()) {
                let mut prev = e1;
                for c2 in re_cont.captures_iter(rest) {
                    if let Ok(en) = c2[2].parse::<i32>() {
                        if c2[1].starts_with('-') && en > prev && en - prev <= 4 {
                            for ep_n in (prev + 1)..=en {
                                push_unique(&mut out, (s, ep_n));
                            }
                        } else {
                            push_unique(&mut out, (s, en));
                        }
                        prev = en;
                    }
                }
            }
        }
    }

    if out.is_empty() {
        let re_x = RE_X.get_or_init(|| {
            regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:[^0-9]|$)").unwrap()
        });
        for cap in re_x.captures_iter(name) {
            if let (Ok(s), Ok(e)) = (cap[1].parse::<i32>(), cap[2].parse::<i32>()) {
                push_unique(&mut out, (s, e));
            }
        }
    }

    // Fallback inside a known Season folder: "Episode 02.mkv", "Ep 02.mkv", "E02 - Title.mkv", "02 - Title.mkv"
    if out.is_empty() {
        if let Some(sn) = folder_season_hint {
            let re_ep = RE_EP_ONLY.get_or_init(|| {
                regex::Regex::new(r"(?i)(?:^|[^a-z0-9])(?:episode|ep\.?|e)\s*0*(\d{1,3})(?:[^0-9]|$)")
                    .unwrap()
            });
            for cap in re_ep.captures_iter(name) {
                if let Ok(e) = cap[1].parse::<i32>() {
                    if (1..=300).contains(&e) {
                        push_unique(&mut out, (sn, e));
                    }
                }
            }
            if out.is_empty() {
                let re_lead = RE_LEAD_NUM
                    .get_or_init(|| regex::Regex::new(r"^\s*0*(\d{1,3})\s*[-._ ]\s*").unwrap());
                if let Some(cap) = re_lead.captures(name) {
                    if let Ok(e) = cap[1].parse::<i32>() {
                        if (1..=200).contains(&e) {
                            push_unique(&mut out, (sn, e));
                        }
                    }
                }
            }
        }
    }

    out
}

fn index_video_file(
    path: &Path,
    folder_season_hint: Option<i32>,
    parent_name_fallback: Option<&str>,
    found: &mut std::collections::HashMap<(i32, i32), String>,
) {
    if !path.is_file() || !is_video_file(path) {
        return;
    }
    let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    let mut pairs = parse_episode_numbers_from_filename(fname, folder_season_hint);
    if pairs.is_empty() {
        if let Some(parent) = parent_name_fallback {
            pairs = parse_episode_numbers_from_filename(parent, folder_season_hint);
        }
    }
    for (sn, en) in pairs {
        found
            .entry((sn, en))
            .or_insert_with(|| path.to_string_lossy().to_string());
    }
}

/// One-pass filesystem index for a whole show across ALL matching folders in ALL configured TV roots.
pub fn index_local_episodes_with_index(
    show: &Show,
    tv_index: &TvRootIndex,
) -> std::collections::HashMap<(i32, i32), String> {
    let mut found = std::collections::HashMap::new();
    let show_roots = tv_index.find_show_dirs(show);

    for show_root in show_roots {
        let Ok(entries) = fs::read_dir(&show_root) else {
            continue;
        };
        let mut season_dirs: Vec<(i32, PathBuf)> = Vec::new();
        let mut other_dirs: Vec<PathBuf> = Vec::new();
        for ent in entries.flatten() {
            let path = ent.path();
            if path.is_dir() {
                if let Some(fname) = path.file_name().and_then(|n| n.to_str()) {
                    if let Some(sn) = parse_season_dir_number(fname) {
                        season_dirs.push((sn, path));
                    } else {
                        other_dirs.push(path);
                    }
                }
            } else {
                index_video_file(&path, None, None, &mut found);
            }
        }
        for (season_num, dir) in season_dirs {
            let Ok(files) = fs::read_dir(&dir) else {
                continue;
            };
            for ent in files.flatten() {
                let path = ent.path();
                if path.is_file() {
                    index_video_file(&path, Some(season_num), None, &mut found);
                } else if path.is_dir() {
                    // Support 1-level release subfolders inside a season folder (e.g. Season 01/Show.S01E01.1080p/*.mkv)
                    let sub_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(|s| s.to_string());
                    if let Ok(sub_entries) = fs::read_dir(&path) {
                        for sub_ent in sub_entries.flatten() {
                            index_video_file(
                                &sub_ent.path(),
                                Some(season_num),
                                sub_name.as_deref(),
                                &mut found,
                            );
                        }
                    }
                }
            }
        }
        // Also scan 1-level non-season subfolders (e.g. Show/Show.S01.1080p/*.mkv)
        for dir in other_dirs {
            let sub_name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string());
            if let Ok(files) = fs::read_dir(&dir) {
                for ent in files.flatten() {
                    index_video_file(&ent.path(), None, sub_name.as_deref(), &mut found);
                }
            }
        }
    }

    found
}

pub fn refresh_show_local_statuses_with_index(
    show: &mut Show,
    overrides: &std::collections::HashMap<String, String>,
    tv_index: &TvRootIndex,
) {
    let today = Local::now().format("%Y-%m-%d").to_string();
    let mounted = tv_index.is_mounted(show);
    let local_index = if mounted {
        index_local_episodes_with_index(show, tv_index)
    } else {
        std::collections::HashMap::new()
    };
    let show_id = show.tmdb_id;
    for season in &mut show.seasons {
        for ep in &mut season.episodes {
            let key = episode_key(show_id, ep.season_number, ep.episode_number);

            // 1. File on disk ALWAYS wins -> "downloaded" (even if episode was previously "ignored")
            let indexed = local_index
                .get(&(ep.season_number, ep.episode_number))
                .cloned();
            let existing_ok = indexed.is_none()
                && ep
                    .local_path
                    .as_deref()
                    .map(|p| !p.trim().is_empty() && Path::new(p).is_file() && is_video_file(Path::new(p)))
                    .unwrap_or(false);
            if let Some(local) = indexed {
                ep.local_path = Some(local);
                ep.status = "downloaded".into();
                continue;
            }
            if existing_ok {
                ep.status = "downloaded".into();
                continue;
            }

            // 2. Active download stays "downloading"
            if ep.status == "downloading" {
                continue;
            }

            // 3. If no configured TV drive is mounted right now, don't wipe existing `downloaded` state
            if !mounted && ep.status == "downloaded" {
                continue;
            }

            ep.local_path = None;

            // 4. Explicit user overrides (e.g. "ignored", "missing", "upcoming", "downloaded")
            if let Some(ov) = overrides.get(&key) {
                ep.status = ov.clone();
                continue;
            }

            // 5. Never turn an already-ignored episode into "missing" when no file is found
            if ep.status == "ignored" {
                continue;
            }

            // 6. TBA (no air date) or future air date -> "upcoming"; aired -> "missing"
            match ep.air_date.as_deref() {
                None | Some("") => {
                    ep.status = "upcoming".into();
                }
                Some(air) if air > today.as_str() => {
                    ep.status = "upcoming".into();
                }
                Some(_) => {
                    ep.status = "missing".into();
                }
            }
        }
    }
}

pub fn refresh_show_local_statuses(
    show: &mut Show,
    settings: &AppSettings,
    overrides: &std::collections::HashMap<String, String>,
) {
    let tv_index = TvRootIndex::scan(settings);
    refresh_show_local_statuses_with_index(show, overrides, &tv_index);
}

pub fn find_local_movie(movie: &Movie, settings: &AppSettings) -> Option<String> {
    let idx = MovieRootIndex::scan(settings);
    idx.find_movie(movie)
}

/// Query available free disk space (in bytes) for `path` (walking up to its nearest existing ancestor).
#[cfg(windows)]
pub fn free_disk_space_bytes(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let mut cur = Some(path);
    while let Some(p) = cur {
        if p.exists() {
            let mut wide: Vec<u16> = p.as_os_str().encode_wide().collect();
            wide.push(0);
            let mut avail: u64 = 0;
            let mut total: u64 = 0;
            let mut free: u64 = 0;
            let ok = unsafe {
                GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free)
            };
            if ok != 0 {
                return Some(avail);
            }
            return None;
        }
        cur = p.parent();
    }
    None
}

#[cfg(not(windows))]
pub fn free_disk_space_bytes(_path: &Path) -> Option<u64> {
    None
}

fn find_existing_season_dir(show_root: &Path, season_number: i32) -> Option<PathBuf> {
    let entries = fs::read_dir(show_root).ok()?;
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.is_dir() {
            continue;
        }
        if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
            if parse_season_dir_number(fname) == Some(season_number) {
                return Some(p);
            }
        }
    }
    None
}

fn is_under_root(dir: &Path, root: &Path) -> bool {
    let dk = normalize_path_key(dir);
    let rk = normalize_path_key(root);
    if rk.is_empty() {
        return false;
    }
    dk == rk || dk.starts_with(&format!("{}\\", rk)) || dk.starts_with(&format!("{}/", rk))
}

/// Resolve `(show_root, season_dir)` for saving an episode according to multi-library rules:
/// 1. New shows or new seasons save to the **top-position** TV library (`library_roots[0]`).
/// 2. If `season_number` already exists in another configured library (e.g. position #2), reuse
///    that existing season folder — UNLESS that drive's free space is below `min_free_space_gb`
///    (default 30 GB), in which case it falls back to the **top-position** library instead.
pub fn resolve_episode_save_dir_with_free_space<F>(
    show: &Show,
    settings: &AppSettings,
    season_number: i32,
    fallback_root: &str,
    free_space_fn: F,
) -> (PathBuf, PathBuf)
where
    F: Fn(&Path) -> Option<u64>,
{
    let roots = collect_unique_roots(&settings.library_roots, &settings.library_root);
    let top_root = roots
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(fallback_root.trim()));
    let default_show_name = sanitize_name_compact(&show.name);

    // Search all matching existing show folders across show.library_path + all configured TV roots
    let tv_index = TvRootIndex::scan(settings);
    let existing_show_dirs = tv_index.find_show_dirs(show);

    let min_bytes: u64 = settings
        .min_free_space_gb
        .saturating_mul(1024 * 1024 * 1024);

    // Rule 2: reuse an existing Season XX folder on any library unless its drive is below min_free_space_gb
    for show_dir in &existing_show_dirs {
        if let Some(season_dir) = find_existing_season_dir(show_dir, season_number) {
            let on_top_root = is_under_root(show_dir, &top_root);
            if min_bytes > 0 && !on_top_root {
                if let Some(free) = free_space_fn(&season_dir) {
                    if free < min_bytes {
                        let free_gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
                        append_log(
                            "library",
                            &format!(
                                "Drive for {} is low on free space ({:.1} GB < {} GB limit) — redirecting {} S{:02} to top library {}",
                                season_dir.display(),
                                free_gb,
                                settings.min_free_space_gb,
                                show.name,
                                season_number,
                                top_root.display()
                            ),
                        );
                        break;
                    }
                }
            }
            return (show_dir.clone(), season_dir);
        }
    }

    // Rule 1 (and low-space fallback): save to the top-position library!
    // Reuse an existing show folder already on the top root if one matches, otherwise create `top_root / ShowName`.
    let top_show_dir = existing_show_dirs
        .iter()
        .find(|d| is_under_root(d, &top_root))
        .cloned()
        .unwrap_or_else(|| top_root.join(&default_show_name));
    let season_dir = find_existing_season_dir(&top_show_dir, season_number)
        .unwrap_or_else(|| top_show_dir.join(format!("Season {:02}", season_number)));
    (top_show_dir, season_dir)
}

pub fn resolve_episode_save_dir(
    show: &Show,
    settings: &AppSettings,
    season_number: i32,
    fallback_root: &str,
) -> (PathBuf, PathBuf) {
    resolve_episode_save_dir_with_free_space(
        show,
        settings,
        season_number,
        fallback_root,
        free_disk_space_bytes,
    )
}

/// Resolve the destination directory for saving a movie:
/// Reuses an existing dedicated movie folder unless its drive is below `min_free_space_gb`,
/// otherwise places it under the top-position movie library (`movie_library_roots[0]`).
pub fn resolve_movie_save_dir_with_free_space<F>(
    movie: &Movie,
    settings: &AppSettings,
    fallback_root: &str,
    free_space_fn: F,
) -> PathBuf
where
    F: Fn(&Path) -> Option<u64>,
{
    let roots = collect_unique_roots(&settings.movie_library_roots, &settings.movie_library_root);
    let top_root = roots
        .first()
        .cloned()
        .unwrap_or_else(|| PathBuf::from(fallback_root.trim()));
    let clean = sanitize_name_compact(&movie.title);
    let folder = match movie.release_year {
        Some(y) if y > 1800 => format!("{} ({})", clean, y),
        _ => clean,
    };
    let min_bytes: u64 = settings
        .min_free_space_gb
        .saturating_mul(1024 * 1024 * 1024);

    // Check if movie already has a dedicated folder on any library
    let root_keys: HashSet<String> = roots.iter().map(|r| normalize_path_key(r)).collect();
    let mut existing: Option<PathBuf> = None;
    if let Some(ref lp) = movie.library_path {
        let p = PathBuf::from(lp.trim());
        if p.is_dir() && !root_keys.contains(&normalize_path_key(&p)) {
            existing = Some(p);
        }
    }
    if existing.is_none() {
        for r in &roots {
            let cand = r.join(&folder);
            if cand.is_dir() {
                existing = Some(cand);
                break;
            }
        }
    }
    if let Some(dir) = existing {
        let on_top = is_under_root(&dir, &top_root);
        if min_bytes > 0 && !on_top {
            if let Some(free) = free_space_fn(&dir) {
                if free < min_bytes {
                    let free_gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
                    append_log(
                        "library",
                        &format!(
                            "Drive for {} is low on free space ({:.1} GB < {} GB limit) — saving {} to top library {}",
                            dir.display(),
                            free_gb,
                            settings.min_free_space_gb,
                            movie.title,
                            top_root.display()
                        ),
                    );
                    return top_root.join(&folder);
                }
            }
        }
        return dir;
    }

    top_root.join(&folder)
}

pub fn resolve_movie_save_dir(movie: &Movie, settings: &AppSettings, fallback_root: &str) -> PathBuf {
    resolve_movie_save_dir_with_free_space(movie, settings, fallback_root, free_disk_space_bytes)
}

#[derive(Debug, Clone, Default)]
pub struct LocalScanSummary {
    pub tv_roots_mounted: usize,
    pub movie_roots_mounted: usize,
    pub episodes_downloaded: usize,
    pub episodes_total: usize,
    pub movies_downloaded: usize,
    pub movies_total: usize,
}

/// Fast 1-pass scan across ALL configured TV & movie library roots for the entire library.
pub fn scan_all_local_statuses(
    shows: &mut [Show],
    movies: &mut [Movie],
    settings: &AppSettings,
    overrides: &std::collections::HashMap<String, String>,
) -> LocalScanSummary {
    let tv_index = TvRootIndex::scan(settings);
    let movie_index = MovieRootIndex::scan(settings);

    let mut summary = LocalScanSummary {
        tv_roots_mounted: tv_index.mounted_roots.len(),
        movie_roots_mounted: movie_index.mounted_roots.len(),
        movies_total: movies.len(),
        ..Default::default()
    };

    for show in shows.iter_mut() {
        refresh_show_local_statuses_with_index(show, overrides, &tv_index);
        for s in &show.seasons {
            summary.episodes_total += s.episodes.len();
            summary.episodes_downloaded += s
                .episodes
                .iter()
                .filter(|e| e.status == "downloaded")
                .count();
        }
    }

    for movie in movies.iter_mut() {
        let mounted = movie_index.is_mounted(movie);
        if let Some(p) = movie_index.find_movie(movie) {
            movie.local_path = Some(p);
            movie.status = "downloaded".into();
        } else if mounted && movie.status == "downloaded" {
            movie.local_path = None;
            movie.status = "missing".into();
        }
        if movie.status == "downloaded" {
            summary.movies_downloaded += 1;
        }
    }

    summary
}

/// Delete daily `nightfeed-*.log` files older than 7 days (matches Electron's 7-day retention).
pub fn prune_old_logs() {
    let dir = logs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let cutoff = std::time::SystemTime::now()
        .checked_sub(std::time::Duration::from_secs(7 * 24 * 3600))
        .unwrap_or(std::time::UNIX_EPOCH);
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let is_nf_log = p
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.starts_with("nightfeed-") && n.ends_with(".log"))
            .unwrap_or(false);
        if !is_nf_log {
            continue;
        }
        if let Ok(meta) = ent.metadata() {
            if let Ok(mtime) = meta.modified() {
                if mtime < cutoff {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }
}

pub fn read_latest_log_tail_with_size(max_lines: usize) -> (Option<PathBuf>, String, u64) {
    let dir = logs_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return (None, String::new(), 0);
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
        return (None, String::new(), 0);
    };
    let size_bytes = fs::metadata(&latest).map(|m| m.len()).unwrap_or(0);
    let content = fs::read_to_string(&latest).unwrap_or_default();
    let lines: Vec<&str> = content.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    (Some(latest), lines[start..].join("\n"), size_bytes)
}

#[allow(dead_code)]
pub fn read_latest_log_tail(max_lines: usize) -> (Option<PathBuf>, String) {
    let (p, t, _) = read_latest_log_tail_with_size(max_lines);
    (p, t)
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
        assert_eq!(parse_episode_numbers_from_filename("Show.S01E01.1080p.mkv", None), vec![(1, 1)]);
        assert_eq!(parse_episode_numbers_from_filename("Show.S1E10.1080p.mkv", None), vec![(1, 10)]);
        assert_eq!(parse_episode_numbers_from_filename("Show.S01E01E02.1080p.mkv", None), vec![(1, 1), (1, 2)]);
        assert_eq!(parse_episode_numbers_from_filename("Show.S01E03-E05.1080p.mkv", None), vec![(1, 3), (1, 4), (1, 5)]);
        assert_eq!(parse_episode_numbers_from_filename("Show.2x05.720p.mkv", None), vec![(2, 5)]);
        assert_eq!(parse_episode_numbers_from_filename("04 - Episode Title.mkv", Some(2)), vec![(2, 4)]);
        assert_eq!(parse_season_dir_number("Season 01"), Some(1));
        assert_eq!(parse_season_dir_number("Seizoen 2"), Some(2));
        assert_eq!(parse_season_dir_number("S03"), Some(3));
        assert_eq!(parse_season_dir_number("Specials"), Some(0));
        assert_eq!(sanitize_name_compact("9-1-1: Nashville"), "9-1-1 Nashville");
    }

    #[test]
    fn multi_root_scan_finds_all_libraries_and_respects_ignored_vs_downloaded() {
        use crate::types::{Episode, Season};
        let base = std::env::temp_dir().join(format!(
            "nf_scan_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root_a = base.join("TV_A");
        let root_b = base.join("TV_B");
        let movie_root = base.join("Movies");
        // Show folder across TWO roots with punctuation/year differences & nested release dir
        fs::create_dir_all(root_a.join("Allo Allo (1982)").join("Season 01")).unwrap();
        fs::create_dir_all(root_b.join("'Allo 'Allo!").join("Season 02").join("Allo.S02E01.1080p")).unwrap();
        fs::create_dir_all(&movie_root).unwrap();

        let ep1_file = root_a
            .join("Allo Allo (1982)")
            .join("Season 01")
            .join("Allo Allo - S01E01.mkv");
        let ep2_file = root_b
            .join("'Allo 'Allo!")
            .join("Season 02")
            .join("Allo.S02E01.1080p")
            .join("allo.s02e01.1080p.mkv");
        let movie_file = movie_root.join("Inception (2010).mkv");
        fs::write(&ep1_file, b"video").unwrap();
        fs::write(&ep2_file, b"video").unwrap();
        fs::write(&movie_file, b"movie").unwrap();

        let mut settings = AppSettings::default();
        settings.library_roots = vec![
            root_a.to_string_lossy().to_string(),
            root_b.to_string_lossy().to_string(),
        ];
        settings.library_root = settings.library_roots[0].clone();
        settings.movie_library_roots = vec![movie_root.to_string_lossy().to_string()];
        settings.movie_library_root = settings.movie_library_roots[0].clone();

        let mut show = Show {
            id: 42,
            tmdb_id: 42,
            name: "'Allo 'Allo!".into(),
            first_air_date: Some("1982-12-30".into()),
            seasons: vec![
                Season {
                    season_number: 1,
                    name: "Season 1".into(),
                    episodes: vec![
                        // Previously IGNORED, file EXISTS on root A -> MUST become downloaded!
                        Episode {
                            id: 1,
                            season_number: 1,
                            episode_number: 1,
                            name: "Pilot".into(),
                            air_date: Some("1982-12-30".into()),
                            status: "ignored".into(),
                            ..Default::default()
                        },
                        // Previously IGNORED (without override entry), NO file -> MUST stay ignored!
                        Episode {
                            id: 2,
                            season_number: 1,
                            episode_number: 2,
                            name: "Ep 2".into(),
                            air_date: Some("1984-09-07".into()),
                            status: "ignored".into(),
                            ..Default::default()
                        },
                        // Previously IGNORED (with override entry), NO file -> MUST stay ignored!
                        Episode {
                            id: 3,
                            season_number: 1,
                            episode_number: 3,
                            name: "Ep 3".into(),
                            air_date: Some("1984-09-14".into()),
                            status: "ignored".into(),
                            ..Default::default()
                        },
                        // Aired, not ignored, no file -> MUST be missing
                        Episode {
                            id: 4,
                            season_number: 1,
                            episode_number: 4,
                            name: "Ep 4".into(),
                            air_date: Some("1984-09-21".into()),
                            status: "upcoming".into(),
                            ..Default::default()
                        },
                        // No air date (TBA), no file -> MUST be upcoming
                        Episode {
                            id: 5,
                            season_number: 1,
                            episode_number: 5,
                            name: "TBA".into(),
                            air_date: None,
                            status: "upcoming".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                Season {
                    season_number: 2,
                    name: "Season 2".into(),
                    episodes: vec![
                        // Found on root B inside a nested release folder -> downloaded!
                        Episode {
                            id: 6,
                            season_number: 2,
                            episode_number: 1,
                            name: "S2E1".into(),
                            air_date: Some("1985-10-21".into()),
                            status: "missing".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let mut overrides = std::collections::HashMap::new();
        overrides.insert(episode_key(42, 1, 1), "ignored".into());
        overrides.insert(episode_key(42, 1, 3), "ignored".into());

        let mut movies = vec![Movie {
            id: 99,
            tmdb_id: 99,
            title: "Inception".into(),
            release_year: Some(2010),
            status: "missing".into(),
            ..Default::default()
        }];

        let mut shows = vec![show];
        let summary = scan_all_local_statuses(&mut shows, &mut movies, &settings, &overrides);
        show = shows.remove(0);

        assert_eq!(summary.tv_roots_mounted, 2);
        assert_eq!(summary.movie_roots_mounted, 1);
        assert_eq!(summary.episodes_downloaded, 2);
        assert_eq!(summary.movies_downloaded, 1);

        let s1 = &show.seasons[0].episodes;
        assert_eq!(s1[0].status, "downloaded", "ignored episode with file on disk must become downloaded");
        assert!(s1[0].local_path.is_some());
        assert_eq!(s1[1].status, "ignored", "ignored episode without override entry must NOT flip to missing");
        assert_eq!(s1[2].status, "ignored", "ignored episode with override entry must NOT flip to missing");
        assert_eq!(s1[3].status, "missing", "aired episode without file must become missing");
        assert_eq!(s1[4].status, "upcoming", "TBA episode without air date must stay upcoming");
        assert_eq!(show.seasons[1].episodes[0].status, "downloaded", "episode on 2nd TV root inside release subfolder must be found");
        assert_eq!(movies[0].status, "downloaded", "loose movie file in movie root must be found");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn episode_save_placement_follows_top_library_existing_season_and_free_space_limit() {
        let base = std::env::temp_dir().join(format!(
            "nf_placement_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let top_lib = base.join("Drive1_Top");
        let second_lib = base.join("Drive2_Secondary");
        fs::create_dir_all(&top_lib).unwrap();
        // Season 02 already exists on Drive2_Secondary
        fs::create_dir_all(second_lib.join("Bad Monkey").join("Season 02")).unwrap();

        let mut settings = AppSettings::default();
        settings.library_roots = vec![
            top_lib.to_string_lossy().to_string(),
            second_lib.to_string_lossy().to_string(),
        ];
        settings.library_root = settings.library_roots[0].clone();
        settings.min_free_space_gb = 30;

        let show = Show {
            id: 77,
            tmdb_id: 77,
            name: "Bad Monkey".into(),
            ..Default::default()
        };

        let gib = 1024u64 * 1024 * 1024;

        // 1. New season (Season 03 doesn't exist anywhere) -> saves to TOP library (Drive1_Top)
        let (_, s3_dir) = resolve_episode_save_dir_with_free_space(
            &show,
            &settings,
            3,
            &settings.library_root,
            |_| Some(500 * gib),
        );
        assert_eq!(s3_dir, top_lib.join("Bad Monkey").join("Season 03"));

        // 2. Existing Season 02 on Drive2_Secondary with plenty of space (100 GB >= 30 GB) -> stays on Drive2_Secondary!
        let (_, s2_dir_ok) = resolve_episode_save_dir_with_free_space(
            &show,
            &settings,
            2,
            &settings.library_root,
            |p| {
                if is_under_root(p, &second_lib) {
                    Some(100 * gib)
                } else {
                    Some(500 * gib)
                }
            },
        );
        assert_eq!(s2_dir_ok, second_lib.join("Bad Monkey").join("Season 02"));

        // 3. Existing Season 02 on Drive2_Secondary is low on space (12 GB < 30 GB) -> redirects to TOP library (Drive1_Top)!
        let (_, s2_dir_full) = resolve_episode_save_dir_with_free_space(
            &show,
            &settings,
            2,
            &settings.library_root,
            |p| {
                if is_under_root(p, &second_lib) {
                    Some(12 * gib)
                } else {
                    Some(500 * gib)
                }
            },
        );
        assert_eq!(s2_dir_full, top_lib.join("Bad Monkey").join("Season 02"));

        // 4. User disables free space limit (0 GB) -> stays on Drive2_Secondary even with 12 GB free
        settings.min_free_space_gb = 0;
        let (_, s2_dir_nolimit) = resolve_episode_save_dir_with_free_space(
            &show,
            &settings,
            2,
            &settings.library_root,
            |_| Some(12 * gib),
        );
        assert_eq!(s2_dir_nolimit, second_lib.join("Bad Monkey").join("Season 02"));

        let _ = fs::remove_dir_all(&base);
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
