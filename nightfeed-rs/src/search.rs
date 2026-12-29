use crate::types::{AppSettings, QualityRules, SearchResult};
use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::task::JoinSet;

const UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Nightfeed/3.0";

const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.openbittorrent.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.moeking.me:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://open.demonii.com:1337/announce",
    "udp://tracker1.bt.moack.co.kr:80/announce",
    "udp://tracker.theoks.net:6969/announce",
];

pub fn build_magnet(hash: &str, name: &str) -> String {
    let mut m = format!(
        "magnet:?xt=urn:btih:{}&dn={}",
        hash.to_ascii_lowercase(),
        urlencoding::encode(name)
    );
    for tr in TRACKERS {
        m.push_str("&tr=");
        m.push_str(&urlencoding::encode(tr));
    }
    m
}

pub fn extract_info_hash(magnet: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)btih:([a-f0-9]{40}|[a-z2-7]{32})").unwrap());
    re.captures(magnet)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn resolution_rank(res: Option<&str>) -> u8 {
    match res {
        Some("2160p") => 3,
        Some("1080p") => 2,
        Some("720p") => 1,
        _ => 0,
    }
}

pub fn meets_min_resolution(res: Option<&str>, minimum: &str) -> bool {
    resolution_rank(res) >= resolution_rank(Some(minimum))
}

pub fn detect_resolution(title: &str) -> Option<String> {
    static RE_2160: OnceLock<Regex> = OnceLock::new();
    static RE_1080: OnceLock<Regex> = OnceLock::new();
    static RE_720: OnceLock<Regex> = OnceLock::new();
    let t = title.to_ascii_lowercase().replace(['.', '_'], " ");
    if RE_2160
        .get_or_init(|| Regex::new(r"\b(2160p|3840\s*[x×]\s*2160|uhd|4k)\b").unwrap())
        .is_match(&t)
    {
        return Some("2160p".into());
    }
    if RE_1080
        .get_or_init(|| Regex::new(r"\b(1080p|1080i|1920\s*[x×]\s*1080|full\s*hd|fhd)\b").unwrap())
        .is_match(&t)
    {
        return Some("1080p".into());
    }
    if RE_720
        .get_or_init(|| Regex::new(r"\b(720p|1280\s*[x×]\s*720)\b").unwrap())
        .is_match(&t)
    {
        return Some("720p".into());
    }
    None
}

pub fn is_junk_release(title: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let t = title.to_ascii_lowercase().replace(['.', '_'], " ");
    RE.get_or_init(|| {
        Regex::new(r"\b(camrip|hdcam|cam|telesync|ts|tc|dvdscr|screener|scr|workprint|wp|r5|trailer|teaser|sample)\b")
            .unwrap()
    })
    .is_match(&t)
}

pub fn is_multi_episode_pack(title: &str) -> bool {
    static RE1: OnceLock<Regex> = OnceLock::new();
    static RE2: OnceLock<Regex> = OnceLock::new();
    static RE3: OnceLock<Regex> = OnceLock::new();
    static RE4: OnceLock<Regex> = OnceLock::new();
    static RE_EP: OnceLock<Regex> = OnceLock::new();
    let t = title.replace(['.', '_'], " ");
    if RE1
        .get_or_init(|| Regex::new(r"(?i)s\d{2}e\d{2}\s*(?:[-–]|\bto\b)\s*(?:s\d{2}e|e)?\d{2}\b").unwrap())
        .is_match(&t)
    {
        // Guard against "to 1080p" — the trailing \d{2}\b already blocks 4-digit 1080p.
        return true;
    }
    if RE2
        .get_or_init(|| Regex::new(r"(?i)\be\d{2}\s*[-–]\s*e\d{2}\b").unwrap())
        .is_match(&t)
    {
        return true;
    }
    if RE3
        .get_or_init(|| Regex::new(r"(?i)\bcomplete\s+(season|series)\b").unwrap())
        .is_match(&t)
    {
        return true;
    }
    if RE4
        .get_or_init(|| Regex::new(r"(?i)\bseason\s+\d+\b").unwrap())
        .is_match(&t)
        && !RE_EP
            .get_or_init(|| Regex::new(r"(?i)s\d{2}e\d{2}").unwrap())
            .is_match(&t)
    {
        return true;
    }
    false
}

pub fn torrent_title_blocked(title: &str, block_list: &str) -> bool {
    if block_list.trim().is_empty() {
        return false;
    }
    let hay = title
        .to_ascii_lowercase()
        .replace(['.', '_', '-', '[', ']', '(', ')'], " ");
    let hay_words: HashSet<&str> = hay.split_whitespace().collect();
    for raw in block_list.split([',', '\n', ';']) {
        let term = raw.trim().to_ascii_lowercase();
        if term.is_empty() {
            continue;
        }
        if term.contains(' ') {
            if hay.contains(&term) {
                return true;
            }
        } else if hay_words.contains(term.as_str()) {
            return true;
        }
    }
    false
}

fn normalize_words(s: &str) -> Vec<String> {
    s.to_ascii_lowercase()
        .replace('\'', "")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .map(|w| w.to_string())
        .collect()
}

/// Strict TV episode show-name matcher: extracts the release title *before* `SxxExx` / `NxNN`
/// (stripping optional leading `[Group]` tags and optional trailing release year / country code)
/// and ensures it matches `show_name` with NO extra unrelated show words — preventing spin-offs
/// and unrelated shows (e.g. "Private Eyes West Coast" vs "Private Eyes", or "Marble Hall Murders"
/// vs "The Murders") from cross-matching.
pub fn title_matches_episode_show(torrent_title: &str, show_name: &str) -> bool {
    let show_words = normalize_words(show_name);
    if show_words.is_empty() {
        return true;
    }

    static RE_LEAD_GROUP: OnceLock<Regex> = OnceLock::new();
    static RE_EP_BOUNDARY: OnceLock<Regex> = OnceLock::new();
    let stripped = RE_LEAD_GROUP
        .get_or_init(|| Regex::new(r"^\s*(?:\[[^\]]+\]\s*)+").unwrap())
        .replace(torrent_title, "");
    let prefix = match RE_EP_BOUNDARY
        .get_or_init(|| Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s\d{1,2}e\d{1,3}|\d{1,2}x\d{1,3})(?:[^0-9]|$)").unwrap())
        .find(&stripped)
    {
        Some(m) => &stripped[..m.start()],
        None => return title_matches_show(torrent_title, show_name),
    };

    let mut prefix_words = normalize_words(prefix);
    if prefix_words.is_empty() {
        return false;
    }

    let show_word_set: HashSet<&str> = show_words.iter().map(|s| s.as_str()).collect();
    // Strip optional trailing release year (e.g. "19-2 2014") or country tag ("US"/"UK"/"AU"/"CA")
    // unless that token is part of the show's own name.
    while prefix_words.len() > 1 {
        let last = prefix_words.last().unwrap().as_str();
        let is_year = last.len() == 4
            && last.chars().all(|c| c.is_ascii_digit())
            && (last.starts_with("19") || last.starts_with("20"));
        let is_country = matches!(last, "us" | "uk" | "au" | "ca" | "nz");
        if (is_year || is_country) && !show_word_set.contains(last) {
            prefix_words.pop();
        } else {
            break;
        }
    }

    let show_joined = show_words.join("");
    let prefix_joined = prefix_words.join("");
    if show_joined == prefix_joined {
        return true;
    }

    let stop: HashSet<&str> = ["the", "a", "an", "of", "and"].into();
    let show_sig: Vec<&str> = show_words
        .iter()
        .map(|s| s.as_str())
        .filter(|w| !stop.contains(w))
        .collect();
    let prefix_sig: Vec<&str> = prefix_words
        .iter()
        .map(|s| s.as_str())
        .filter(|w| !stop.contains(w))
        .collect();

    if !show_sig.is_empty() && !prefix_sig.is_empty() {
        if show_sig == prefix_sig || show_sig.join("") == prefix_sig.join("") {
            return true;
        }
    }

    false
}

pub fn title_matches_show(torrent_title: &str, show_name: &str) -> bool {
    let show_words = normalize_words(show_name);
    if show_words.is_empty() {
        return true;
    }
    let stop: HashSet<&str> = ["the", "a", "an", "of", "and", "in", "on", "to", "for"].into();
    let title_words: Vec<String> = normalize_words(torrent_title);
    let title_word_set: HashSet<&str> = title_words.iter().map(|s| s.as_str()).collect();
    let title_joined = title_words.join("");
    let show_joined = show_words.join("");

    // Whole-word check for numbered/short shows like "9-1-1" -> "911" or "9 1 1"
    if show_joined.chars().all(|c| c.is_ascii_digit()) {
        if title_word_set.contains(show_joined.as_str()) {
            return true;
        }
        let spaced = show_words.join(" ");
        let t_spaced = format!(" {} ", title_words.join(" "));
        return t_spaced.contains(&format!(" {} ", spaced));
    }

    let sig: Vec<&String> = show_words
        .iter()
        .filter(|w| !stop.contains(w.as_str()))
        .collect();
    let check = if sig.is_empty() {
        show_words.iter().collect::<Vec<_>>()
    } else {
        sig
    };
    let mut matched = 0usize;
    for w in &check {
        if w.len() <= 2 || w.chars().all(|c| c.is_ascii_digit()) {
            if title_word_set.contains(w.as_str()) {
                matched += 1;
            }
        } else if title_word_set.contains(w.as_str()) || title_joined.contains(w.as_str()) {
            matched += 1;
        }
    }
    matched == check.len() || (check.len() >= 3 && matched * 4 >= check.len() * 3)
}

pub fn title_matches_episode(torrent_title: &str, season: i32, episode: i32) -> bool {
    let lower = torrent_title.to_ascii_lowercase();
    let s2 = format!("{:02}", season);
    let e2 = format!("{:02}", episode);
    let patterns = [
        format!("s{}e{}", s2, e2),
        format!("s{}e{}", season, e2),
        format!("{}x{}", season, e2),
        format!("{}x{}", s2, e2),
    ];
    for pat in &patterns {
        let bytes = lower.as_bytes();
        let mut start = 0;
        while let Some(pos) = lower[start..].find(pat) {
            let idx = start + pos;
            let after = idx + pat.len();
            let next_digit = bytes.get(after).map(|b| b.is_ascii_digit()).unwrap_or(false);
            let prev_alnum = idx > 0 && bytes[idx - 1].is_ascii_alphanumeric();
            if !next_digit && !prev_alnum {
                return true;
            }
            start = idx + 1;
        }
    }
    false
}

pub fn title_matches_movie_year(
    torrent_title: &str,
    expected_year: Option<i32>,
    movie_title: &str,
) -> bool {
    let Some(year) = expected_year else {
        return true;
    };
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let re = RE_YEAR.get_or_init(|| Regex::new(r"\b(19\d{2}|20\d{2})\b").unwrap());
    let title_years: HashSet<i32> = re
        .captures_iter(movie_title)
        .filter_map(|c| c.get(1)?.as_str().parse::<i32>().ok())
        .collect();
    let found: Vec<i32> = re
        .captures_iter(torrent_title)
        .filter_map(|c| c.get(1)?.as_str().parse::<i32>().ok())
        .collect();
    if found.is_empty() {
        return true;
    }
    if found.iter().any(|&y| (y - year).abs() <= 1) {
        return true;
    }
    // Reject if the only years present are non-title mismatched years
    let non_title: Vec<i32> = found
        .into_iter()
        .filter(|y| !title_years.contains(y))
        .collect();
    non_title.is_empty()
}

pub fn size_ok_for_auto(size: u64, is_movie: bool, res: Option<&str>, rules: &QualityRules) -> bool {
    if size == 0 {
        return true;
    }
    let cap: u64 = if is_movie {
        50 * 1024 * 1024 * 1024
    } else {
        8 * 1024 * 1024 * 1024
    };
    if size > cap {
        return false;
    }
    let key = res.unwrap_or(&rules.minimum);
    let min_mb = rules.min_mb_for(key);
    if min_mb > 0 && size < min_mb * 1024 * 1024 {
        return false;
    }
    let hard_floor = if is_movie { 400 * 1024 * 1024 } else { 80 * 1024 * 1024 };
    if size < hard_floor {
        return false;
    }
    true
}

/// Pre-download metadata check invoked at 0% downloaded (via `librqbit` `list_only` metadata)
/// before downloading a single byte of video!
pub fn check_metadata_quality(
    video_file_name: &str,
    video_file_size: u64,
    torrent_name: &str,
    quality: &QualityRules,
) -> Result<(), String> {
    if video_file_size == 0 {
        return Ok(());
    }
    let detected = detect_resolution(video_file_name).or_else(|| detect_resolution(torrent_name));
    if let Some(ref res) = detected {
        if resolution_rank(Some(res.as_str())) < resolution_rank(Some(&quality.minimum)) {
            return Err(format!(
                "Resolution {} is below minimum {}",
                res, quality.minimum
            ));
        }
        let min_mb = quality.min_mb_for(res);
        if min_mb > 0 && video_file_size < min_mb * 1024 * 1024 {
            return Err(format!(
                "File too small for {} ({} MB < {} MB)",
                res,
                (video_file_size as f64 / (1024.0 * 1024.0)).round() as u64,
                min_mb
            ));
        }
    } else {
        let min_rank = resolution_rank(Some(&quality.minimum));
        let floors: Vec<u64> = ["720p", "1080p", "2160p"]
            .into_iter()
            .filter(|r| resolution_rank(Some(r)) >= min_rank)
            .map(|r| quality.min_mb_for(r))
            .collect();
        if !floors.is_empty() && floors.iter().all(|&mb| mb > 0) {
            let lowest = *floors.iter().min().unwrap();
            if video_file_size < lowest * 1024 * 1024 {
                return Err(format!(
                    "File too small ({} MB < {} MB min)",
                    (video_file_size as f64 / (1024.0 * 1024.0)).round() as u64,
                    lowest
                ));
            }
        }
    }
    Ok(())
}

pub fn filter_quality_results(
    results: &[SearchResult],
    is_movie: bool,
    rules: &QualityRules,
    upgrade_only: bool,
) -> Vec<SearchResult> {
    let mut pool: Vec<SearchResult> = results
        .iter()
        .filter(|r| {
            if r.magnet.is_empty() {
                return false;
            }
            if r.seeders < rules.min_seeders {
                return false;
            }
            if is_junk_release(&r.title) {
                return false;
            }
            if upgrade_only {
                if resolution_rank(r.resolution.as_deref()) < resolution_rank(Some(&rules.preferred)) {
                    return false;
                }
                if !size_ok_for_auto(r.size, is_movie, r.resolution.as_deref(), rules) {
                    return false;
                }
            } else {
                if let Some(ref res) = r.resolution {
                    if !meets_min_resolution(Some(res.as_str()), &rules.minimum) {
                        return false;
                    }
                }
                if !size_ok_for_auto(r.size, is_movie, r.resolution.as_deref(), rules) {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect();

    pool.sort_by(|a, b| {
        let ap = (a.resolution.as_deref() == Some(rules.preferred.as_str())) as u8;
        let bp = (b.resolution.as_deref() == Some(rules.preferred.as_str())) as u8;
        bp.cmp(&ap)
            .then_with(|| resolution_rank(b.resolution.as_deref()).cmp(&resolution_rank(a.resolution.as_deref())))
            .then_with(|| b.seeders.cmp(&a.seeders))
    });
    pool
}

pub fn summarize_auto_rejects(
    results: &[SearchResult],
    is_movie: bool,
    rules: &QualityRules,
    upgrade_only: bool,
    tried_skipped: usize,
) -> String {
    if results.is_empty() {
        return if tried_skipped > 0 {
            format!("no results left after skipping {} tried hash(es)", tried_skipped)
        } else {
            "no search results".into()
        };
    }
    let mut below_seeders = 0usize;
    let mut junk = 0usize;
    let mut wrong_res = 0usize;
    let mut size_fail = 0usize;
    for r in results {
        if r.seeders < rules.min_seeders {
            below_seeders += 1;
        } else if is_junk_release(&r.title) {
            junk += 1;
        } else if upgrade_only
            && resolution_rank(r.resolution.as_deref()) < resolution_rank(Some(&rules.preferred))
        {
            wrong_res += 1;
        } else if !upgrade_only
            && r.resolution.is_some()
            && !meets_min_resolution(r.resolution.as_deref(), &rules.minimum)
        {
            wrong_res += 1;
        } else if !size_ok_for_auto(r.size, is_movie, r.resolution.as_deref(), rules) {
            size_fail += 1;
        }
    }
    let mut parts = Vec::new();
    if tried_skipped > 0 {
        parts.push(format!("{} already tried", tried_skipped));
    }
    if below_seeders > 0 {
        parts.push(format!("{} below min seeders ({})", below_seeders, rules.min_seeders));
    }
    if wrong_res > 0 {
        parts.push(format!(
            "{} below {}",
            wrong_res,
            if upgrade_only { &rules.preferred } else { &rules.minimum }
        ));
    }
    if junk > 0 {
        parts.push(format!("{} junk/cam", junk));
    }
    if size_fail > 0 {
        parts.push(format!("{} size fail", size_fail));
    }
    if parts.is_empty() {
        format!("{} result(s), none usable", results.len())
    } else {
        format!("{} result(s): {}", results.len(), parts.join(", "))
    }
}

fn parse_size_to_bytes(text: &str) -> u64 {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)([\d.,]+)\s*([KMGT])?i?B").unwrap());
    let Some(caps) = re.captures(text) else {
        return 0;
    };
    let num: f64 = caps
        .get(1)
        .map(|m| m.as_str().replace(',', ""))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let unit = caps
        .get(2)
        .map(|m| m.as_str().to_ascii_uppercase())
        .unwrap_or_default();
    let mult: f64 = match unit.as_str() {
        "T" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "G" => 1024.0 * 1024.0 * 1024.0,
        "M" => 1024.0 * 1024.0,
        "K" => 1024.0,
        _ => 1.0,
    };
    (num * mult).max(0.0) as u64
}

fn parse_date_str(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        if n > 10_000_000_000 {
            return Some(n / 1000);
        }
        if n > 946_684_800 {
            return Some(n);
        }
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(s) {
        return Some(dt.timestamp());
    }
    if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S") {
        return Some(ndt.and_utc().timestamp());
    }
    if let Ok(nd) = chrono::NaiveDate::parse_from_str(s.get(0..10).unwrap_or(s), "%Y-%m-%d") {
        return nd.and_hms_opt(0, 0, 0).map(|dt| dt.and_utc().timestamp());
    }
    None
}

fn parse_timestamp_val(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    if let Some(n) = v.as_i64() {
        if n > 10_000_000_000 {
            return Some(n / 1000);
        }
        if n > 946_684_800 {
            return Some(n);
        }
    }
    v.as_str().and_then(parse_date_str)
}

fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .timeout(Duration::from_secs(14))
        .user_agent(UA)
        .build()?)
}

async fn search_apibay(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let url = format!("https://apibay.org/q.php?q={}&cat=200", urlencoding::encode(&query));
    let rows: Vec<Value> = client.get(&url).send().await?.error_for_status()?.json().await?;
    let mut out = Vec::new();
    for item in rows {
        let hash = item
            .get("info_hash")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if hash.len() != 40 || hash.chars().all(|c| c == '0') || name.is_empty() {
            continue;
        }
        let size = item
            .get("size")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
            .unwrap_or(0);
        let seeders = item
            .get("seeders")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
            .unwrap_or(0);
        let leechers = item
            .get("leechers")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
            .unwrap_or(0);
        let published_at = parse_timestamp_val(item.get("added"));
        out.push(SearchResult {
            title: name.to_string(),
            magnet: build_magnet(&hash, name),
            size,
            seeders,
            leechers,
            source: "apibay".into(),
            resolution: detect_resolution(name),
            info_hash: hash,
            published_at,
        });
    }
    Ok(out)
}

async fn search_knaben(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let body = json!({ "query": query, "size": 50, "search_type": "100%" });
    let data: Value = client
        .post("https://api.knaben.org/v1")
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::new();
    if let Some(hits) = data.get("hits").and_then(|v| v.as_array()) {
        for hit in hits {
            let title = hit.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let magnet_raw = hit.get("magnetUrl").and_then(|v| v.as_str()).unwrap_or("");
            let hash = hit
                .get("hash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .filter(|s| s.len() >= 32)
                .unwrap_or_else(|| extract_info_hash(magnet_raw));
            if title.is_empty() || hash.is_empty() {
                continue;
            }
            let magnet = if magnet_raw.starts_with("magnet:") {
                magnet_raw.to_string()
            } else {
                build_magnet(&hash, title)
            };
            out.push(SearchResult {
                title: title.to_string(),
                magnet,
                size: hit.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                seeders: hit.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: hit.get("peers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "knaben".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(hit.get("date")),
            });
        }
    }
    Ok(out)
}

async fn search_torrentscsv(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let url = format!(
        "https://torrents-csv.com/service/search?q={}&size=50",
        urlencoding::encode(&query)
    );
    let data: Value = client.get(&url).send().await?.error_for_status()?.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("torrents").and_then(|v| v.as_array()) {
        for item in arr {
            let hash = item
                .get("infohash")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let title = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if hash.len() < 32 || title.is_empty() {
                continue;
            }
            out.push(SearchResult {
                title: title.to_string(),
                magnet: build_magnet(&hash, title),
                size: item.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                seeders: item.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.get("leechers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "torrentscsv".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(item.get("created_unix")),
            });
        }
    }
    Ok(out)
}

async fn search_yts(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let hosts = ["https://yts.gg", "https://yts.mx", "https://yts.lt"];
    let mut data: Option<Value> = None;
    for host in hosts {
        let url = format!(
            "{}/api/v2/list_movies.json?query_term={}&limit=30&sort_by=seeds",
            host,
            urlencoding::encode(&query)
        );
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(json) = resp.json::<Value>().await {
                    data = Some(json);
                    break;
                }
            }
        }
    }
    let Some(data) = data else {
        return Err(anyhow!("YTS unreachable"));
    };
    let mut out = Vec::new();
    if let Some(movies) = data.pointer("/data/movies").and_then(|v| v.as_array()) {
        for m in movies {
            let mtitle = m.get("title_long").or_else(|| m.get("title")).and_then(|v| v.as_str()).unwrap_or("");
            if let Some(torrents) = m.get("torrents").and_then(|v| v.as_array()) {
                for t in torrents {
                    let hash = t.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
                    if hash.len() < 32 {
                        continue;
                    }
                    let qual = t.get("quality").and_then(|v| v.as_str()).unwrap_or("");
                    let typ = t.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    let full_title = format!("{} [{}] [{}] [YTS]", mtitle, qual, typ);
                    out.push(SearchResult {
                        title: full_title.clone(),
                        magnet: build_magnet(&hash, &full_title),
                        size: t.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0),
                        seeders: t.get("seeds").and_then(|v| v.as_u64()).unwrap_or(0),
                        leechers: t.get("peers").and_then(|v| v.as_u64()).unwrap_or(0),
                        source: "yts".into(),
                        resolution: detect_resolution(&full_title),
                        info_hash: hash,
                        published_at: parse_timestamp_val(
                            t.get("date_uploaded_unix").or_else(|| t.get("date_uploaded")),
                        ),
                    });
                }
            }
        }
    }
    Ok(out)
}

async fn search_eztv(client: reqwest::Client, imdb_id: Option<String>) -> Result<Vec<SearchResult>> {
    let Some(imdb) = imdb_id else {
        return Ok(Vec::new());
    };
    let digits = imdb.trim().trim_start_matches("tt").trim_start_matches("TT");
    if digits.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("https://eztvx.to/api/get-torrents?imdb_id={}&limit=100", digits);
    let data: Value = client.get(&url).send().await?.error_for_status()?.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("torrents").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let magnet = item.get("magnet_url").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("hash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| extract_info_hash(magnet));
            if title.is_empty() || hash.is_empty() {
                continue;
            }
            let size = item
                .get("size_bytes")
                .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
                .unwrap_or(0);
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if magnet.starts_with("magnet:") {
                    magnet.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size,
                seeders: item.get("seeds").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.get("peers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "eztv".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(item.get("date_released_unix")),
            });
        }
    }
    Ok(out)
}

async fn search_solidtorrents(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let url = format!(
        "https://solidtorrents.to/api/v1/search?q={}&category=Video&sort=seeders",
        urlencoding::encode(&query)
    );
    let data: Value = client.get(&url).send().await?.error_for_status()?.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let magnet = item.get("magnet").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("infohash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| extract_info_hash(magnet));
            if title.is_empty() || hash.is_empty() {
                continue;
            }
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if magnet.starts_with("magnet:") {
                    magnet.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size: item.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                seeders: item.pointer("/swarm/seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.pointer("/swarm/leechers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "solidtorrents".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(item.get("imported")),
            });
        }
    }
    Ok(out)
}

async fn search_nyaa_rss(
    client: reqwest::Client,
    url: String,
    source: &'static str,
) -> Result<Vec<SearchResult>> {
    let xml = client.get(&url).send().await?.error_for_status()?.text().await?;
    static RE_ITEM: OnceLock<Regex> = OnceLock::new();
    static RE_TITLE: OnceLock<Regex> = OnceLock::new();
    static RE_HASH: OnceLock<Regex> = OnceLock::new();
    static RE_SIZE: OnceLock<Regex> = OnceLock::new();
    static RE_SEEDS: OnceLock<Regex> = OnceLock::new();
    static RE_LEECH: OnceLock<Regex> = OnceLock::new();
    static RE_MAG: OnceLock<Regex> = OnceLock::new();
    static RE_PUB: OnceLock<Regex> = OnceLock::new();

    let mut out = Vec::new();
    for cap in RE_ITEM
        .get_or_init(|| Regex::new(r"(?is)<item\b[^>]*>([\s\S]*?)</item>").unwrap())
        .captures_iter(&xml)
    {
        let body = &cap[1];
        let title = RE_TITLE
            .get_or_init(|| Regex::new(r"(?is)<title>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</title>").unwrap())
            .captures(body)
            .map(|c| c[1].trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let mag = RE_MAG
            .get_or_init(|| Regex::new(r#"(?i)magnet:\?[^"'\s<]+"#).unwrap())
            .find(body)
            .map(|m| m.as_str().replace("&amp;", "&"))
            .unwrap_or_default();
        let hash = RE_HASH
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?infoHash>([a-f0-9]{40})<").unwrap())
            .captures(body)
            .map(|c| c[1].to_ascii_lowercase())
            .unwrap_or_else(|| extract_info_hash(&mag));
        if hash.is_empty() {
            continue;
        }
        let size_text = RE_SIZE
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?size>([^<]+)<").unwrap())
            .captures(body)
            .map(|c| c[1].to_string())
            .unwrap_or_default();
        let seeders = RE_SEEDS
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?seeders>(\d+)<").unwrap())
            .captures(body)
            .and_then(|c| c[1].parse::<u64>().ok())
            .unwrap_or(0);
        let leechers = RE_LEECH
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?leechers>(\d+)<").unwrap())
            .captures(body)
            .and_then(|c| c[1].parse::<u64>().ok())
            .unwrap_or(0);
        let published_at = RE_PUB
            .get_or_init(|| Regex::new(r"(?is)<pubDate>([^<]+)</pubDate>").unwrap())
            .captures(body)
            .and_then(|c| parse_date_str(&c[1]));
        out.push(SearchResult {
            title: title.clone(),
            magnet: if mag.starts_with("magnet:") {
                mag
            } else {
                build_magnet(&hash, &title)
            },
            size: parse_size_to_bytes(&size_text),
            seeders,
            leechers,
            source: source.into(),
            resolution: detect_resolution(&title),
            info_hash: hash,
            published_at,
        });
    }
    Ok(out)
}

async fn search_jackett(
    client: reqwest::Client,
    base_url: String,
    api_key: String,
    query: String,
    category: u32,
) -> Result<Vec<SearchResult>> {
    if base_url.trim().is_empty() || api_key.trim().is_empty() {
        return Ok(Vec::new());
    }
    let url = format!(
        "{}/api/v2.0/indexers/all/results?apikey={}&Query={}&Category[]={}",
        base_url.trim().trim_end_matches('/'),
        urlencoding::encode(api_key.trim()),
        urlencoding::encode(&query),
        category
    );
    let resp = client.get(&url).send().await.map_err(|e| {
        anyhow!(
            "Jackett request failed: {}",
            e.to_string().replace(api_key.trim(), "[redacted]")
        )
    })?;
    if !resp.status().is_success() {
        return Err(anyhow!("Jackett HTTP {}", resp.status()));
    }
    let data: Value = resp.json().await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("Results").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("Title").and_then(|v| v.as_str()).unwrap_or("");
            let magnet = item.get("MagnetUri").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("InfoHash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_else(|| extract_info_hash(magnet));
            if title.is_empty() || (magnet.is_empty() && hash.is_empty()) {
                continue;
            }
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if magnet.starts_with("magnet:") {
                    magnet.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size: item.get("Size").and_then(|v| v.as_u64()).unwrap_or(0),
                seeders: item.get("Seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.get("Peers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "jackett".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(item.get("PublishDate")),
            });
        }
    }
    Ok(out)
}

async fn search_html_magnets(
    client: reqwest::Client,
    url: String,
    source: &'static str,
) -> Result<Vec<SearchResult>> {
    let html = client
        .get(&url)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    static RE_MAG: OnceLock<Regex> = OnceLock::new();
    static RE_DN: OnceLock<Regex> = OnceLock::new();
    static RE_SIZE: OnceLock<Regex> = OnceLock::new();
    static RE_NUM: OnceLock<Regex> = OnceLock::new();
    static RE_ISO: OnceLock<Regex> = OnceLock::new();

    let re_mag = RE_MAG.get_or_init(|| Regex::new(r#"(?i)magnet:\?[^"'\s<>]+"#).unwrap());
    let re_dn = RE_DN.get_or_init(|| Regex::new(r"(?i)[?&]dn=([^&]+)").unwrap());
    let re_size = RE_SIZE
        .get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?\s*(?:GiB|MiB|GB|MB))").unwrap());
    let re_num = RE_NUM.get_or_init(|| Regex::new(r"<td[^>]*>\s*(\d{1,6})\s*</td>").unwrap());
    let re_iso = RE_ISO.get_or_init(|| Regex::new(r"\b(20\d{2}-\d{2}-\d{2})\b").unwrap());

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for m in re_mag.find_iter(&html) {
        let mag = m.as_str().replace("&amp;", "&");
        let hash = extract_info_hash(&mag);
        if hash.is_empty() || !seen.insert(hash.clone()) {
            continue;
        }
        let title = re_dn
            .captures(&mag)
            .and_then(|c| urlencoding::decode(&c[1]).ok().map(|s| s.into_owned()))
            .map(|s| s.replace('+', " "))
            .unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        // Inspect nearby HTML snippet (~400 bytes around magnet link) for size & seeders
        let start = m.start().saturating_sub(250);
        let end = (m.end() + 450).min(html.len());
        let mut s_idx = start;
        while s_idx > 0 && !html.is_char_boundary(s_idx) {
            s_idx -= 1;
        }
        let mut e_idx = end;
        while e_idx < html.len() && !html.is_char_boundary(e_idx) {
            e_idx += 1;
        }
        let ctx = &html[s_idx..e_idx];
        let size = re_size
            .captures(ctx)
            .map(|c| parse_size_to_bytes(&c[1]))
            .unwrap_or(0);
        let seeders = re_num
            .captures(ctx)
            .and_then(|c| c[1].parse::<u64>().ok())
            .unwrap_or(1);
        let published_at = re_iso.captures(ctx).and_then(|c| parse_date_str(&c[1]));
        out.push(SearchResult {
            title: title.trim().to_string(),
            magnet: mag,
            size,
            seeders,
            leechers: 0,
            source: source.into(),
            resolution: detect_resolution(&title),
            info_hash: hash,
            published_at,
        });
    }
    Ok(out)
}

async fn search_subsplease(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let url = format!(
        "https://subsplease.org/api/?f=search&tz=UTC&s={}",
        urlencoding::encode(&query)
    );
    let data: Value = client.get(&url).send().await?.error_for_status()?.json().await?;
    let mut out = Vec::new();
    if let Some(obj) = data.as_object() {
        for (title, entry) in obj {
            let published_at = parse_timestamp_val(entry.get("release_date"));
            if let Some(dls) = entry.get("downloads").and_then(|v| v.as_array()) {
                for d in dls {
                    let mag = d.get("magnet").and_then(|v| v.as_str()).unwrap_or("");
                    let res = d.get("res").and_then(|v| v.as_str()).unwrap_or("");
                    let hash = extract_info_hash(mag);
                    if hash.is_empty() {
                        continue;
                    }
                    let full_title = if res.is_empty() {
                        title.clone()
                    } else {
                        format!("{} [{}p]", title, res)
                    };
                    out.push(SearchResult {
                        title: full_title.clone(),
                        magnet: mag.to_string(),
                        size: 0,
                        seeders: 25,
                        leechers: 0,
                        source: "subsplease".into(),
                        resolution: detect_resolution(&full_title),
                        info_hash: hash,
                        published_at,
                    });
                }
            }
        }
    }
    Ok(out)
}

async fn run_parallel_indexers(
    settings: &AppSettings,
    query: &str,
    is_movie: bool,
    imdb_id: Option<&str>,
) -> Vec<SearchResult> {
    let Ok(client) = http_client() else {
        return Vec::new();
    };
    let src = &settings.torrent_sources;
    let mut set: JoinSet<Result<Vec<SearchResult>>> = JoinSet::new();
    let enc = urlencoding::encode(query).into_owned();

    if src.apibay || src.tpbmirror {
        set.spawn(search_apibay(client.clone(), query.to_string()));
    }
    if src.knaben {
        set.spawn(search_knaben(client.clone(), query.to_string()));
    }
    if src.torrentscsv {
        set.spawn(search_torrentscsv(client.clone(), query.to_string()));
    }
    if is_movie && src.yts {
        set.spawn(search_yts(client.clone(), query.to_string()));
    }
    if !is_movie && src.eztv {
        set.spawn(search_eztv(client.clone(), imdb_id.map(|s| s.to_string())));
    }
    if src.solidtorrents {
        set.spawn(search_solidtorrents(client.clone(), query.to_string()));
    }
    if src.yourbittorrent {
        let u = format!("https://yourbittorrent.com/?q={}", enc);
        set.spawn(search_html_magnets(client.clone(), u, "yourbittorrent"));
    }
    if src.torrentfunk {
        let u = format!("https://www.torrentfunk.com/all/torrents/{}.html", enc);
        set.spawn(search_html_magnets(client.clone(), u, "torrentfunk"));
    }
    if src.torrentz {
        let u = format!("https://torrentz2.nz/search?q={}", enc);
        set.spawn(search_html_magnets(client.clone(), u, "torrentz"));
    }
    if src.therarbg {
        let u = format!("https://therarbg.to/get-posts/keywords:{}/", enc);
        set.spawn(search_html_magnets(client.clone(), u, "therarbg"));
    }
    if src.torrentdownloads {
        let u = format!("https://www.torrentdownloads.pro/rss.xml?type=search&search={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "torrentdownloads"));
    }
    if src.torrentdownload {
        let u = format!("https://www.torrentdownload.info/feed?q={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "torrentdownload"));
    }
    if src.limetorrents {
        let u = format!("https://www.limetorrents.lol/searchrss/{}/", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "limetorrents"));
    }
    // Anime indexers
    if src.nyaa {
        let u = format!("https://nyaa.si/?page=rss&q={}&c=1_0&f=0", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "nyaa"));
    }
    if src.sukebei {
        let u = format!("https://sukebei.nyaa.si/?page=rss&q={}&c=0_0&f=0", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "sukebei"));
    }
    if src.animetosho {
        let u = format!("https://feed.animetosho.org/rss2?q={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "animetosho"));
    }
    if src.tokyotosho {
        let u = format!("https://www.tokyotosho.info/rss.php?terms={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "tokyotosho"));
    }
    if src.bangumi {
        let u = format!("https://bangumi.moe/rss/search/{}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "bangumi"));
    }
    if src.mikan {
        let u = format!("https://mikanani.me/RSS/Search?searchstr={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "mikan"));
    }
    if src.dmhy {
        let u = format!("https://share.dmhy.org/topics/rss/rss.xml?keyword={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "dmhy"));
    }
    if src.acgnx {
        let u = format!("https://share.acgnx.se/rss.xml?keyword={}", enc);
        set.spawn(search_nyaa_rss(client.clone(), u, "acgnx"));
    }
    if src.subsplease {
        set.spawn(search_subsplease(client.clone(), query.to_string()));
    }
    if src.jackett && !settings.jackett_api_key.trim().is_empty() {
        set.spawn(search_jackett(
            client.clone(),
            settings.jackett_url.clone(),
            settings.jackett_api_key.clone(),
            query.to_string(),
            if is_movie { 2000 } else { 5000 },
        ));
    }

    let mut by_hash: HashMap<String, SearchResult> = HashMap::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Ok(list)) = res {
            for item in list {
                let key = if item.info_hash.is_empty() {
                    item.magnet.clone()
                } else {
                    item.info_hash.clone()
                };
                match by_hash.get_mut(&key) {
                    Some(prev) => {
                        if item.seeders > prev.seeders {
                            prev.seeders = item.seeders;
                        }
                        if item.size > prev.size {
                            prev.size = item.size;
                        }
                        if prev.published_at.is_none() {
                            prev.published_at = item.published_at;
                        }
                    }
                    None => {
                        by_hash.insert(key, item);
                    }
                }
            }
        }
    }
    by_hash.into_values().collect()
}

pub async fn search_episode_torrents(
    settings: &AppSettings,
    show_name: &str,
    season: i32,
    episode: i32,
    preferred: &str,
    imdb_id: Option<&str>,
) -> Vec<SearchResult> {
    let query = format!("{} S{:02}E{:02}", show_name, season, episode);
    let raw = run_parallel_indexers(settings, &query, false, imdb_id).await;
    let mut filtered: Vec<SearchResult> = raw
        .into_iter()
        .filter(|r| {
            !is_multi_episode_pack(&r.title)
                && !torrent_title_blocked(&r.title, &settings.torrent_block_tv)
                && title_matches_episode(&r.title, season, episode)
                && title_matches_episode_show(&r.title, show_name)
        })
        .collect();
    filtered.sort_by(|a, b| {
        let ap = (a.resolution.as_deref() == Some(preferred)) as u8;
        let bp = (b.resolution.as_deref() == Some(preferred)) as u8;
        bp.cmp(&ap)
            .then_with(|| is_junk_release(&a.title).cmp(&is_junk_release(&b.title)))
            .then_with(|| b.seeders.cmp(&a.seeders))
    });
    filtered
}

pub async fn search_movie_torrents(
    settings: &AppSettings,
    title: &str,
    year: Option<i32>,
    preferred: &str,
    imdb_id: Option<&str>,
) -> Vec<SearchResult> {
    let query = match year {
        Some(y) => format!("{} {}", title, y),
        None => title.to_string(),
    };
    let (raw, akas) = tokio::join!(
        run_parallel_indexers(settings, &query, true, imdb_id),
        async {
            if let Some(id) = imdb_id {
                crate::imdb::fetch_movie_akas(id).await
            } else {
                Vec::new()
            }
        }
    );
    let mut known_titles: Vec<String> = vec![title.to_string()];
    for aka in akas {
        if !known_titles.iter().any(|k| k.eq_ignore_ascii_case(&aka)) {
            known_titles.push(aka);
        }
    }
    let mut filtered: Vec<SearchResult> = raw
        .into_iter()
        .filter(|r| {
            !torrent_title_blocked(&r.title, &settings.torrent_block_movies)
                && known_titles.iter().any(|t| {
                    title_matches_show(&r.title, t) && title_matches_movie_year(&r.title, year, t)
                })
        })
        .collect();
    filtered.sort_by(|a, b| {
        let ap = (a.resolution.as_deref() == Some(preferred)) as u8;
        let bp = (b.resolution.as_deref() == Some(preferred)) as u8;
        bp.cmp(&ap)
            .then_with(|| is_junk_release(&a.title).cmp(&is_junk_release(&b.title)))
            .then_with(|| b.seeders.cmp(&a.seeders))
    });
    filtered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_show_and_year_movie_matching() {
        assert!(title_matches_show("9-1-1.S10E01.1080p.WEB.h264", "9-1-1"));
        assert!(!title_matches_show("South.Park.1997.S10E01.2160p", "9-1-1"));
        assert!(title_matches_episode_show("9-1-1.S10E01.1080p.WEB.h264", "9-1-1"));
        assert!(title_matches_episode_show("911.S10E01.1080p.WEB.h264", "9-1-1"));
        assert!(!title_matches_episode_show("9-1-1.Nashville.S01E01.1080p.WEB", "9-1-1"));
        assert!(title_matches_episode_show("19-2.2014.S02E01.1080p.WEB-DL", "19-2"));
        assert!(title_matches_episode_show("Alien.Earth.S01E01.1080p.WEB", "Alien: Earth"));
        assert!(title_matches_episode_show("Vikings.S05E14.The.Lost.Moment.1080p", "Vikings"));
        assert!(!title_matches_episode_show("Vikings.Valhalla.S01E01.1080p", "Vikings"));
        assert!(!title_matches_episode_show(
            "Private Eyes West Coast S01E01 Changing Tides 1080p AMZN WEB-DL",
            "Private Eyes"
        ));
        assert!(!title_matches_episode_show(
            "Marble Hall Murders S01E04 1080p AMZN WEB-DL",
            "The Murders"
        ));
        assert!(title_matches_episode_show(
            "The Murders S01E04 1080p AMZN WEB-DL",
            "The Murders"
        ));
        assert!(title_matches_episode_show(
            "[SubsPlease] Solo Leveling S02E01 (1080p).mkv",
            "Solo Leveling"
        ));
        assert!(title_matches_movie_year(
            "Blade.Runner.2049.2017.1080p.BluRay",
            Some(2017),
            "Blade Runner 2049"
        ));
        assert!(!title_matches_movie_year(
            "The.Odyssey.1954.1080p.BluRay",
            Some(2026),
            "The Odyssey"
        ));
    }

    #[test]
    fn metadata_quality_rejects_undersized_before_download() {
        let rules = QualityRules {
            preferred: "1080p".into(),
            minimum: "720p".into(),
            min_size_mb_720p: 1500,
            min_size_mb_1080p: 4000,
            min_size_mb_2160p: 8000,
            min_seeders: 8,
            manual_override: false,
        };
        let mb = 1024 * 1024;
        assert!(check_metadata_quality("Bad.Day.2026.1080p.YTS.mp4", 1941 * mb, "Bad Day 1080p", &rules).is_err());
        assert!(check_metadata_quality("Bad.Day.2026.1080p.WEB-DL.mkv", 4500 * mb, "Bad Day 1080p", &rules).is_ok());
        assert!(check_metadata_quality("Bad.Day.2026.mkv", 900 * mb, "Bad Day", &rules).is_err());
        assert!(check_metadata_quality("Bad.Day.2026.mkv", 2000 * mb, "Bad Day", &rules).is_ok());
    }
}
