use crate::store::append_log;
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
            .get_or_init(|| Regex::new(r"(?i)s\d{1,2}e\d{1,3}").unwrap())
            .is_match(&t)
    {
        return true;
    }
    // Reject bare season packs like "Anne.Rices.Mayfair.Witches.S03.WEBDL.1080p" (has S03, no E01)
    static RE_BARE_SEASON: OnceLock<Regex> = OnceLock::new();
    if RE_BARE_SEASON
        .get_or_init(|| Regex::new(r"(?i)\bs\d{1,2}\b").unwrap())
        .is_match(&t)
        && !RE_EP
            .get_or_init(|| Regex::new(r"(?i)s\d{1,2}e\d{1,3}").unwrap())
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
    let current_year = chrono::Datelike::year(&chrono::Local::now());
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
        // A future-year movie must never match a yearless torrent, and date-stamped clips
        // (e.g. "25 04 04") are never movies.
        if year > current_year {
            return false;
        }
        static RE_YYMMDD: OnceLock<Regex> = OnceLock::new();
        if RE_YYMMDD
            .get_or_init(|| Regex::new(r"\b2\d[.\s_-](?:0[1-9]|1[0-2])[.\s_-](?:0[1-9]|[12]\d|3[01])\b").unwrap())
            .is_match(torrent_title)
        {
            return false;
        }
        return true;
    }
    let non_title: Vec<i32> = found
        .iter()
        .copied()
        .filter(|y| !title_years.contains(y))
        .collect();
    let check_years = if non_title.is_empty() { &found } else { &non_title };
    check_years.iter().any(|&y| {
        y == year
            || (y == year + 1 && y <= current_year)
            || (y == year - 1 && year <= current_year)
    })
}

/// Strict movie title matcher: rejects TV episodes (`SxxExx` / `NxNN` / `Season N`) and `XXX`
/// adult releases, extracts the title *before* the release year or quality tag, and requires an
/// exact word-sequence match against `movie_title` (so `"The Rescue"` never matches
/// `"Christmas to the Rescue"`, `"Pokemon S19E107 Big Brother to the Rescue"`, or `"Neighbor To The Rescue XXX"`).
pub fn title_matches_movie(
    torrent_title: &str,
    movie_title: &str,
    expected_year: Option<i32>,
) -> bool {
    let movie_words = normalize_words(movie_title);
    if movie_words.is_empty() {
        return true;
    }

    static RE_TV_MARKER: OnceLock<Regex> = OnceLock::new();
    if RE_TV_MARKER
        .get_or_init(|| {
            Regex::new(r"(?i)(?:^|[^a-z0-9])(?:s\d{1,2}e\d{1,3}|\d{1,2}x\d{2}|season\s+\d+|complete\s+(?:season|series))(?:[^a-z0-9]|$)")
                .unwrap()
        })
        .is_match(torrent_title)
    {
        return false;
    }

    static RE_XXX: OnceLock<Regex> = OnceLock::new();
    if !movie_title.to_ascii_lowercase().contains("xxx")
        && RE_XXX
            .get_or_init(|| Regex::new(r"(?i)(?:^|[^a-z0-9])xxx(?:[^a-z0-9]|$)").unwrap())
            .is_match(torrent_title)
    {
        return false;
    }

    // Strip leading release group tags / leading dashes (e.g. "[YTS.MX] ", "- ")
    static RE_LEAD: OnceLock<Regex> = OnceLock::new();
    let stripped = RE_LEAD
        .get_or_init(|| Regex::new(r"^\s*(?:(?:\[[^\]]+\]\s*)+|[-–—]+\s*)+").unwrap())
        .replace(torrent_title, "");

    // Find the release-year boundary (skipping years that belong to the movie title itself,
    // e.g. "2049" in "Blade Runner 2049 2017"). Use zero-width `\b` so adjacent `.2049.2017.`
    // matches both years without consuming the separator dot.
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();
    let re_year = RE_YEAR.get_or_init(|| Regex::new(r"\b(19\d{2}|20\d{2})\b").unwrap());
    let title_years: HashSet<i32> = re_year
        .captures_iter(movie_title)
        .filter_map(|c| c.get(1)?.as_str().parse::<i32>().ok())
        .collect();

    let mut cut_idx: Option<usize> = None;
    for cap in re_year.captures_iter(&stripped) {
        if let Some(ym) = cap.get(1) {
            if let Ok(y) = ym.as_str().parse::<i32>() {
                let is_release_year = !title_years.contains(&y)
                    || expected_year.map(|ey| (ey - y).abs() <= 1).unwrap_or(false)
                        && ym.start() > movie_title.len() / 2;
                if is_release_year {
                    cut_idx = Some(ym.start());
                    break;
                }
            }
        }
    }

    static RE_TECH: OnceLock<Regex> = OnceLock::new();
    let tech_idx = RE_TECH
        .get_or_init(|| {
            Regex::new(r"(?i)(?:^|[^a-z0-9])(2160p|1080p|1080i|720p|480p|4k|uhd|web[\s._-]?dl|webrip|bluray|blu[\s._-]?ray|bdrip|brrip|hdrip|dvdrip|remux|hdtv|x264|x265|h264|h265|hevc|av1)(?:[^a-z0-9]|$)")
                .unwrap()
        })
        .find(&stripped)
        .map(|m| m.start());

    let boundary = match (cut_idx, tech_idx) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let prefix = match boundary {
        Some(idx) => &stripped[..idx],
        None => &stripped,
    };

    let mut prefix_words = normalize_words(prefix);
    if prefix_words.is_empty() {
        return false;
    }

    let movie_word_set: HashSet<&str> = movie_words.iter().map(|s| s.as_str()).collect();
    // Strip trailing edition descriptors only when not part of the movie's own title
    while prefix_words.len() > 1 {
        let last = prefix_words.last().unwrap().as_str();
        let is_edition = matches!(
            last,
            "extended"
                | "unrated"
                | "uncut"
                | "remastered"
                | "repack"
                | "proper"
                | "directors"
                | "director"
                | "cut"
                | "theatrical"
                | "imax"
                | "edition"
                | "special"
                | "ultimate"
                | "hybrid"
                | "dc"
                | "ee"
        );
        if is_edition && !movie_word_set.contains(last) {
            prefix_words.pop();
        } else {
            break;
        }
    }

    if prefix_words.join("") == movie_words.join("") {
        return true;
    }

    let stop: HashSet<&str> = ["the", "a", "an", "of", "and"].into();
    let movie_sig: Vec<&str> = movie_words
        .iter()
        .map(|s| s.as_str())
        .filter(|w| !stop.contains(w))
        .collect();
    let prefix_sig: Vec<&str> = prefix_words
        .iter()
        .map(|s| s.as_str())
        .filter(|w| !stop.contains(w))
        .collect();

    if !movie_sig.is_empty()
        && !prefix_sig.is_empty()
        && (prefix_sig == movie_sig || prefix_sig.join("") == movie_sig.join(""))
    {
        return true;
    }

    false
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

fn decode_html_entities_basic(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn strip_html_tags(s: &str) -> String {
    static RE_TAGS: OnceLock<Regex> = OnceLock::new();
    let re = RE_TAGS.get_or_init(|| Regex::new(r"<[^>]+>").unwrap());
    decode_html_entities_basic(&re.replace_all(s, " "))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_rss_feed_xml(xml: &str, source: &'static str, category_filter: Option<&str>) -> Vec<SearchResult> {
    static RE_ITEM: OnceLock<Regex> = OnceLock::new();
    static RE_TITLE: OnceLock<Regex> = OnceLock::new();
    static RE_CAT: OnceLock<Regex> = OnceLock::new();
    static RE_HASH_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_HASH_DESC: OnceLock<Regex> = OnceLock::new();
    static RE_HASH_URL: OnceLock<Regex> = OnceLock::new();
    static RE_SIZE_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_SIZE_DESC: OnceLock<Regex> = OnceLock::new();
    static RE_SEEDS_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_SEEDS_DESC: OnceLock<Regex> = OnceLock::new();
    static RE_LEECH_TAG: OnceLock<Regex> = OnceLock::new();
    static RE_LEECH_DESC: OnceLock<Regex> = OnceLock::new();
    static RE_MAG: OnceLock<Regex> = OnceLock::new();
    static RE_PUB: OnceLock<Regex> = OnceLock::new();

    let mut out = Vec::new();
    for cap in RE_ITEM
        .get_or_init(|| Regex::new(r"(?is)<item\b[^>]*>([\s\S]*?)</item>").unwrap())
        .captures_iter(xml)
    {
        let body = &cap[1];
        if let Some(want_cat) = category_filter {
            if let Some(c) = RE_CAT
                .get_or_init(|| {
                    Regex::new(r"(?is)<category>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</category>")
                        .unwrap()
                })
                .captures(body)
            {
                let cat = c[1].trim().to_ascii_lowercase();
                if !cat.is_empty() {
                    if want_cat == "movies" && cat != "movies" {
                        continue;
                    }
                    if want_cat == "tv" && cat != "tv" && cat != "television" && cat != "anime" {
                        continue;
                    }
                }
            }
        }
        let title = RE_TITLE
            .get_or_init(|| {
                Regex::new(r"(?is)<title>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</title>").unwrap()
            })
            .captures(body)
            .map(|c| decode_html_entities_basic(c[1].trim()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let mag = RE_MAG
            .get_or_init(|| Regex::new(r#"(?i)magnet:\?[^"'\s<]+"#).unwrap())
            .find(body)
            .map(|m| decode_html_entities_basic(m.as_str()))
            .unwrap_or_default();
        let hash = RE_HASH_TAG
            .get_or_init(|| {
                Regex::new(r"(?i)<(?:nyaa:)?info_?hash>\s*([a-f0-9]{40})\s*<").unwrap()
            })
            .captures(body)
            .map(|c| c[1].to_ascii_lowercase())
            .or_else(|| {
                let h = extract_info_hash(&mag);
                (!h.is_empty()).then_some(h)
            })
            .or_else(|| {
                RE_HASH_DESC
                    .get_or_init(|| Regex::new(r"(?i)\bHash:\s*([a-f0-9]{40})\b").unwrap())
                    .captures(body)
                    .map(|c| c[1].to_ascii_lowercase())
            })
            .or_else(|| {
                RE_HASH_URL
                    .get_or_init(|| {
                        Regex::new(r"(?i)(?:/|=)([a-f0-9]{40})(?:\.torrent|/|\b)").unwrap()
                    })
                    .captures(body)
                    .map(|c| c[1].to_ascii_lowercase())
            })
            .unwrap_or_default();
        if hash.is_empty() {
            continue;
        }
        let size_text = RE_SIZE_TAG
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?size>([^<]+)<").unwrap())
            .captures(body)
            .map(|c| c[1].trim().to_string())
            .or_else(|| {
                RE_SIZE_DESC
                    .get_or_init(|| {
                        Regex::new(r"(?i)\bSize:\s*([0-9.,]+\s*(?:TiB|GiB|MiB|KiB|TB|GB|MB|KB|B))\b")
                            .unwrap()
                    })
                    .captures(body)
                    .map(|c| c[1].trim().to_string())
            })
            .unwrap_or_default();
        let size = size_text
            .parse::<u64>()
            .unwrap_or_else(|_| parse_size_to_bytes(&size_text));
        let seeders = RE_SEEDS_TAG
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?seeders>\s*(\d+)\s*<").unwrap())
            .captures(body)
            .and_then(|c| c[1].parse::<u64>().ok())
            .or_else(|| {
                RE_SEEDS_DESC
                    .get_or_init(|| Regex::new(r"(?i)\bSeeds?:\s*(\d+)").unwrap())
                    .captures(body)
                    .and_then(|c| c[1].parse::<u64>().ok())
            })
            .unwrap_or(0);
        let leechers = RE_LEECH_TAG
            .get_or_init(|| Regex::new(r"(?i)<(?:nyaa:)?leechers>\s*(\d+)\s*<").unwrap())
            .captures(body)
            .and_then(|c| c[1].parse::<u64>().ok())
            .or_else(|| {
                RE_LEECH_DESC
                    .get_or_init(|| Regex::new(r"(?i)\b(?:Peers?|Leeches?):\s*(\d+)").unwrap())
                    .captures(body)
                    .and_then(|c| c[1].parse::<u64>().ok())
            })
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
            size,
            seeders,
            leechers,
            source: source.into(),
            resolution: detect_resolution(&title),
            info_hash: hash,
            published_at,
        });
    }
    out
}

async fn search_rss_feed(
    client: reqwest::Client,
    url: String,
    source: &'static str,
    category_filter: Option<&'static str>,
) -> Result<Vec<SearchResult>> {
    let xml = client
        .get(&url)
        .header("Accept", "application/rss+xml, application/xml, text/xml, */*")
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    Ok(parse_rss_feed_xml(&xml, source, category_filter))
}

async fn search_json_index(
    client: reqwest::Client,
    origin: &'static str,
    source: &'static str,
    query: String,
    category: &'static str,
) -> Result<Vec<SearchResult>> {
    let url = format!(
        "{}/api/search.json?q={}&category={}&limit=50&sort=seeds",
        origin,
        urlencoding::encode(&query),
        urlencoding::encode(category)
    );
    let data: Value = client
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let mag = item.get("magnet").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("infohash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .filter(|h| h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit()))
                .unwrap_or_else(|| extract_info_hash(mag));
            if title.is_empty() || hash.len() != 40 {
                continue;
            }
            let seeds = item.get("seeds").and_then(|v| v.as_u64()).unwrap_or(0);
            let peers = item.get("peers").and_then(|v| v.as_u64()).unwrap_or(0);
            let size = item.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
            let published_at =
                parse_timestamp_val(item.get("added_iso").or_else(|| item.get("added")));
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if mag.starts_with("magnet:") {
                    mag.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size,
                seeders: seeds,
                leechers: peers.saturating_sub(seeds),
                source: source.into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at,
            });
        }
    }
    Ok(out)
}

async fn search_therarbg(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    const HOSTS: &[&str] = &["therarbg.com", "torrentgalaxy.info", "therarbg.to"];
    let enc = urlencoding::encode(&query);
    let mut data: Option<Value> = None;
    for host in HOSTS {
        let url = format!("https://{}/get-posts/keywords:{}/?format=json", host, enc);
        if let Ok(resp) = client
            .get(&url)
            .header("Accept", "application/json")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    data = Some(val);
                    break;
                }
            }
        }
    }
    let Some(data) = data else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    if let Some(arr) = data.get("results").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("n").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("h")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if title.is_empty() || hash.len() != 40 {
                continue;
            }
            let size = item.get("s").and_then(|v| v.as_u64()).unwrap_or(0);
            let seeders = item.get("se").and_then(|v| v.as_u64()).unwrap_or(0);
            let leechers = item.get("le").and_then(|v| v.as_u64()).unwrap_or(0);
            let published_at = parse_timestamp_val(item.get("a"));
            out.push(SearchResult {
                title: title.to_string(),
                magnet: build_magnet(&hash, title),
                size,
                seeders,
                leechers,
                source: "therarbg".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at,
            });
        }
    }
    Ok(out)
}

fn parse_tpb_mirror_html(html: &str) -> Vec<SearchResult> {
    static RE_ROW: OnceLock<Regex> = OnceLock::new();
    static RE_MAG: OnceLock<Regex> = OnceLock::new();
    static RE_TITLE_ATTR: OnceLock<Regex> = OnceLock::new();
    static RE_LINK_TEXT: OnceLock<Regex> = OnceLock::new();
    static RE_TD: OnceLock<Regex> = OnceLock::new();
    static RE_SIZE: OnceLock<Regex> = OnceLock::new();

    let re_row = RE_ROW.get_or_init(|| Regex::new(r"(?is)<tr[^>]*>([\s\S]*?)</tr>").unwrap());
    let re_mag = RE_MAG.get_or_init(|| Regex::new(r#"(?i)href=["'](magnet:\?[^"']+)["']"#).unwrap());
    let re_title_attr =
        RE_TITLE_ATTR.get_or_init(|| Regex::new(r#"(?i)title=["']Details for ([^"']+)["']"#).unwrap());
    let re_link_text = RE_LINK_TEXT.get_or_init(|| Regex::new(r"(?i)<a[^>]+>([^<]{3,})</a>").unwrap());
    let re_td = RE_TD.get_or_init(|| Regex::new(r"(?is)<td[^>]*>([\s\S]*?)</td>").unwrap());
    let re_size =
        RE_SIZE.get_or_init(|| Regex::new(r"(?i)(\d+(?:\.\d+)?\s*[KMGT]i?B)").unwrap());

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in re_row.captures_iter(html) {
        let row = &cap[1];
        let Some(mag_cap) = re_mag.captures(row) else {
            continue;
        };
        let magnet = decode_html_entities_basic(&mag_cap[1]);
        let hash = extract_info_hash(&magnet);
        if hash.is_empty() || !seen.insert(hash.clone()) {
            continue;
        }
        let title = re_title_attr
            .captures(row)
            .or_else(|| re_link_text.captures(row))
            .map(|c| decode_html_entities_basic(c[1].trim()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let tds: Vec<String> = re_td
            .captures_iter(row)
            .map(|c| strip_html_tags(&c[1]))
            .collect();
        let mut size = 0u64;
        for td in &tds {
            if size == 0 {
                if let Some(sc) = re_size.captures(td) {
                    size = parse_size_to_bytes(&sc[1]);
                }
            }
        }
        let nums: Vec<u64> = tds
            .iter()
            .filter_map(|td| td.trim().parse::<u64>().ok())
            .collect();
        let seeders = nums.first().copied().unwrap_or(0);
        let leechers = nums.get(1).copied().unwrap_or(0);
        out.push(SearchResult {
            title: title.clone(),
            magnet: if magnet.starts_with("magnet:") {
                magnet
            } else {
                build_magnet(&hash, &title)
            },
            size,
            seeders,
            leechers,
            source: "tpbmirror".into(),
            resolution: detect_resolution(&title),
            info_hash: hash,
            published_at: None,
        });
    }
    out
}

async fn search_tpbmirror(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let enc = urlencoding::encode(&query);
    let paths = [
        format!("https://pirateproxy.live/search/{}/1/99/0", enc),
        format!("https://thepiratebay10.info/search/{}/1/99/0", enc),
    ];
    for url in &paths {
        if let Ok(resp) = client.get(url).header("Accept", "text/html").send().await {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    if html.to_ascii_lowercase().contains("magnet:?") {
                        return Ok(parse_tpb_mirror_html(&html));
                    }
                }
            }
        }
    }
    Ok(Vec::new())
}

async fn search_animetosho(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let url = format!(
        "https://feed.animetosho.org/json?q={}",
        urlencoding::encode(&query)
    );
    let data: Value = client
        .get(&url)
        .header("Accept", "application/json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::new();
    if let Some(arr) = data.as_array() {
        for item in arr {
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let mag = item.get("magnet_uri").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("info_hash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .filter(|h| h.len() == 40)
                .unwrap_or_else(|| extract_info_hash(mag));
            if title.is_empty() || hash.is_empty() {
                continue;
            }
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if mag.starts_with("magnet:") {
                    mag.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size: item.get("total_size").and_then(|v| v.as_u64()).unwrap_or(0),
                seeders: item.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.get("leechers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "animetosho".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at: parse_timestamp_val(item.get("timestamp")),
            });
        }
    }
    Ok(out)
}

async fn search_bangumi(client: reqwest::Client, query: String) -> Result<Vec<SearchResult>> {
    let body = json!({ "query": query, "limit": 50 });
    let data: Value = client
        .post("https://bangumi.moe/api/v2/torrent/search")
        .header("Accept", "application/json")
        .json(&body)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let mut out = Vec::new();
    if let Some(arr) = data.get("torrents").and_then(|v| v.as_array()) {
        for item in arr {
            let title = item.get("title").and_then(|v| v.as_str()).unwrap_or("");
            let mag = item.get("magnet").and_then(|v| v.as_str()).unwrap_or("");
            let hash = item
                .get("infoHash")
                .and_then(|v| v.as_str())
                .map(|s| s.to_ascii_lowercase())
                .filter(|h| !h.is_empty())
                .unwrap_or_else(|| extract_info_hash(mag));
            if title.is_empty() || hash.is_empty() {
                continue;
            }
            let size = item
                .get("size")
                .and_then(|v| v.as_u64().or_else(|| v.as_str().map(parse_size_to_bytes)))
                .unwrap_or(0);
            let published_at = parse_timestamp_val(
                item.get("publish_time")
                    .or_else(|| item.get("created"))
                    .or_else(|| item.get("update_time")),
            );
            out.push(SearchResult {
                title: title.to_string(),
                magnet: if mag.starts_with("magnet:") {
                    mag.to_string()
                } else {
                    build_magnet(&hash, title)
                },
                size,
                seeders: item.get("seeders").and_then(|v| v.as_u64()).unwrap_or(0),
                leechers: item.get("leechers").and_then(|v| v.as_u64()).unwrap_or(0),
                source: "bangumi".into(),
                resolution: detect_resolution(title),
                info_hash: hash,
                published_at,
            });
        }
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

    if src.apibay {
        set.spawn(search_apibay(client.clone(), query.to_string()));
    }
    if src.tpbmirror {
        set.spawn(search_tpbmirror(client.clone(), query.to_string()));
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
    let json_cat = if is_movie { "movies" } else { "television" };
    if src.yourbittorrent {
        set.spawn(search_json_index(
            client.clone(),
            "https://yourbittorrent.com",
            "yourbittorrent",
            query.to_string(),
            json_cat,
        ));
    }
    if src.torrentfunk {
        set.spawn(search_json_index(
            client.clone(),
            "https://www.torrentfunk.com",
            "torrentfunk",
            query.to_string(),
            json_cat,
        ));
    }
    if src.torrentz {
        let u = format!("https://torrentz.cc/feed?q={}", enc);
        let tz_cat = if is_movie { "movies" } else { "tv" };
        set.spawn(search_rss_feed(client.clone(), u, "torrentz", Some(tz_cat)));
    }
    if src.therarbg {
        set.spawn(search_therarbg(client.clone(), query.to_string()));
    }
    if src.torrentdownloads {
        let u = format!("https://www.torrentdownloads.pro/rss.xml?type=search&search={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "torrentdownloads", None));
    }
    if src.torrentdownload {
        let u = format!("https://www.torrentdownload.info/feed?q={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "torrentdownload", None));
    }
    if src.limetorrents {
        let u = format!("https://www.limetorrents.lol/searchrss/{}/", enc);
        set.spawn(search_rss_feed(client.clone(), u, "limetorrents", None));
    }
    // Anime indexers
    if src.nyaa {
        let u = format!("https://nyaa.si/?page=rss&q={}&c=1_0&f=0", enc);
        set.spawn(search_rss_feed(client.clone(), u, "nyaa", None));
    }
    if src.sukebei {
        let u = format!("https://sukebei.nyaa.si/?page=rss&q={}&c=0_0&f=0", enc);
        set.spawn(search_rss_feed(client.clone(), u, "sukebei", None));
    }
    if src.animetosho {
        set.spawn(search_animetosho(client.clone(), query.to_string()));
    }
    if src.tokyotosho {
        let u = format!("https://www.tokyotosho.info/rss.php?terms={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "tokyotosho", None));
    }
    if src.bangumi {
        set.spawn(search_bangumi(client.clone(), query.to_string()));
    }
    if src.mikan {
        let u = format!("https://mikanani.me/RSS/Search?searchstr={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "mikan", None));
    }
    if src.dmhy {
        let u = format!("https://share.dmhy.org/topics/rss/rss.xml?keyword={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "dmhy", None));
    }
    if src.acgnx {
        let u = format!("https://share.acgnx.se/rss.xml?keyword={}", enc);
        set.spawn(search_rss_feed(client.clone(), u, "acgnx", None));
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
    let mut per_source: HashMap<String, usize> = HashMap::new();
    while let Some(res) = set.join_next().await {
        if let Ok(Ok(list)) = res {
            for item in list {
                *per_source.entry(item.source.clone()).or_insert(0) += 1;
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
    let mut src_parts: Vec<String> = per_source
        .into_iter()
        .map(|(k, v)| format!("{}={}", k, v))
        .collect();
    src_parts.sort();
    append_log(
        "search",
        &format!(
            "Indexers for \"{}\": {} unique raw hit(s) [{}]",
            query,
            by_hash.len(),
            src_parts.join(", ")
        ),
    );
    by_hash.into_values().collect()
}

fn clean_search_query_name(name: &str) -> String {
    name.replace(['\'', '’', ':'], "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Extract a short alias when a TVMaze show title has a leading author/studio possessive prefix
/// that torrent releases commonly omit, e.g.:
/// - `"Anne Rice's Mayfair Witches"` -> `Some("Mayfair Witches")`
/// - `"Tom Clancy's Jack Ryan"` -> `Some("Jack Ryan")`
/// - `"Marvel's Daredevil"` -> `Some("Daredevil")`
/// Safely skips single-word possessive show titles like `"Grey's Anatomy"`, `"Bob's Burgers"`,
/// `"RuPaul's Drag Race"`, or contractions like `"It's Always Sunny in Philadelphia"`.
pub fn strip_possessive_prefix(show_name: &str) -> Option<String> {
    static RE_POSS: OnceLock<Regex> = OnceLock::new();
    let re = RE_POSS.get_or_init(|| Regex::new(r"(?i)^([^']+?)(?:['’]s|s['’])\s+(.+)$").unwrap());
    let caps = re.captures(show_name.trim())?;
    let prefix = caps.get(1)?.as_str().trim();
    let rest = caps.get(2)?.as_str().trim();
    if rest.len() < 4 {
        return None;
    }
    let prefix_words = normalize_words(prefix);
    if prefix_words.is_empty() {
        return None;
    }
    let is_studio = prefix_words.len() == 1
        && matches!(
            prefix_words[0].as_str(),
            "marvel" | "disney" | "dc" | "hbo" | "bbc" | "amc" | "syfy" | "netflix"
        );
    let is_full_author = prefix_words.len() >= 2;
    if is_full_author || is_studio {
        Some(rest.to_string())
    } else {
        None
    }
}

pub async fn search_episode_torrents(
    settings: &AppSettings,
    show_name: &str,
    season: i32,
    episode: i32,
    preferred: &str,
    imdb_id: Option<&str>,
) -> Vec<SearchResult> {
    let clean_name = clean_search_query_name(show_name);
    let primary_query = format!("{} S{:02}E{:02}", clean_name, season, episode);
    let alias = strip_possessive_prefix(show_name);

    let raw: Vec<SearchResult> = if let Some(ref alias_name) = alias {
        let alias_query = format!(
            "{} S{:02}E{:02}",
            clean_search_query_name(alias_name),
            season,
            episode
        );
        let (primary_raw, alias_raw) = tokio::join!(
            run_parallel_indexers(settings, &primary_query, false, imdb_id),
            run_parallel_indexers(settings, &alias_query, false, None),
        );
        let mut merged: HashMap<String, SearchResult> = HashMap::new();
        for item in primary_raw.into_iter().chain(alias_raw.into_iter()) {
            let key = if item.info_hash.is_empty() {
                item.magnet.clone()
            } else {
                item.info_hash.clone()
            };
            match merged.get_mut(&key) {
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
                    merged.insert(key, item);
                }
            }
        }
        merged.into_values().collect()
    } else {
        run_parallel_indexers(settings, &primary_query, false, imdb_id).await
    };

    let raw_count = raw.len();
    let mut filtered: Vec<SearchResult> = raw
        .into_iter()
        .filter(|r| {
            !is_multi_episode_pack(&r.title)
                && !torrent_title_blocked(&r.title, &settings.torrent_block_tv)
                && title_matches_episode(&r.title, season, episode)
                && (title_matches_episode_show(&r.title, show_name)
                    || alias
                        .as_deref()
                        .map(|a| title_matches_episode_show(&r.title, a))
                        .unwrap_or(false))
        })
        .collect();
    append_log(
        "search",
        &format!(
            "Episode filter for \"{} S{:02}E{:02}\"{}: {}/{} kept",
            show_name,
            season,
            episode,
            alias
                .as_deref()
                .map(|a| format!(" (alias \"{}\")", a))
                .unwrap_or_default(),
            filtered.len(),
            raw_count
        ),
    );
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
    let clean_title = clean_search_query_name(title);
    let query = match year {
        Some(y) => format!("{} {}", clean_title, y),
        None => clean_title,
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
    let raw_count = raw.len();
    let mut filtered: Vec<SearchResult> = raw
        .into_iter()
        .filter(|r| {
            !torrent_title_blocked(&r.title, &settings.torrent_block_movies)
                && known_titles.iter().any(|t| {
                    title_matches_movie(&r.title, t, year)
                        && title_matches_movie_year(&r.title, year, t)
                })
        })
        .collect();
    append_log(
        "search",
        &format!(
            "Movie filter for \"{}{}\": {}/{} kept",
            title,
            year.map(|y| format!(" ({})", y)).unwrap_or_default(),
            filtered.len(),
            raw_count
        ),
    );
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

        // Strict movie matcher rejects TV episodes, XXX clips, and unrelated titles sharing one word
        assert!(title_matches_movie(
            "The.Rescue.2027.1080p.WEB-DL.DDP5.1.H.264",
            "The Rescue",
            Some(2027)
        ));
        assert!(title_matches_movie(
            "Blade.Runner.2049.2017.EXTENDED.2160p.UHD.BluRay",
            "Blade Runner 2049",
            Some(2017)
        ));
        assert!(title_matches_movie(
            "The Hunger Games Sunrise On The Reaping (2026) [1080p] [WEBRip]",
            "The Hunger Games: Sunrise on the Reaping",
            Some(2026)
        ));
        assert!(!title_matches_movie(
            "- Pokemon S19E107 Big Brother to the Rescue 1080p AMZN WEB-DL",
            "The Rescue",
            Some(2027)
        ));
        assert!(!title_matches_movie(
            "Milfed 25 04 04 Kenzie Taylor Neighbor To The Rescue XXX 1080p MP4-WRB",
            "The Rescue",
            Some(2027)
        ));
        assert!(!title_matches_movie(
            "Make That Movie S01E06 The Rescue Most Brave 1080p ALL4 WEB DL",
            "The Rescue",
            Some(2027)
        ));
        assert!(!title_matches_movie(
            "Christmas to the Rescue 2026 1080p WEB-DL HEVC x265 5 1 BONE mkv",
            "The Rescue",
            Some(2027)
        ));
        assert!(!title_matches_movie(
            "PAW Patrol S11E19 Hum-Patrol to the Rescue 1080p",
            "The Rescue",
            Some(2027)
        ));
        use chrono::Datelike;
        let next_year = chrono::Utc::now().year() + 1;
        assert!(!title_matches_movie_year(
            &format!("Christmas to the Rescue {} 1080p WEB-DL", next_year - 1),
            Some(next_year),
            "The Rescue"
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

    #[test]
    fn torrentz_rss_and_tpb_mirror_parsers_extract_metadata() {
        let xml = r#"
        <rss><channel>
          <item>
            <title>Test.Movie.2026.2160p.WEB-DL</title>
            <category>Movies</category>
            <description>Size: 12.5 GB Seeds: 142 Peers: 19 Hash: 0123456789abcdef0123456789abcdef01234567</description>
            <pubDate>Tue, 29 Dec 2026 18:00:00 +0000</pubDate>
          </item>
          <item>
            <title>Wrong.Cat.2026.1080p</title>
            <category>Games</category>
            <description>Size: 5 GB Seeds: 50 Peers: 2 Hash: fedcba9876543210fedcba9876543210fedcba98</description>
          </item>
        </channel></rss>"#;
        let tz = parse_rss_feed_xml(xml, "torrentz", Some("movies"));
        assert_eq!(tz.len(), 1);
        assert_eq!(tz[0].seeders, 142);
        assert_eq!(tz[0].leechers, 19);
        assert_eq!(tz[0].resolution.as_deref(), Some("2160p"));
        assert!(tz[0].size > 12_000_000_000);
        assert!(tz[0].published_at.is_some());

        let html = r#"
        <tr>
          <td>Video</td>
          <td><a title="Details for Test.Show.S01E01.1080p" href="/t/1">Test.Show.S01E01.1080p</a>
              <a href="magnet:?xt=urn:btih:abcdef0123456789abcdef0123456789abcdef01&amp;dn=Test">M</a></td>
          <td>2.4 GiB</td>
          <td>88</td>
          <td>12</td>
        </tr>"#;
        let tpb = parse_tpb_mirror_html(html);
        assert_eq!(tpb.len(), 1);
        assert_eq!(tpb[0].title, "Test.Show.S01E01.1080p");
        assert_eq!(tpb[0].seeders, 88);
        assert_eq!(tpb[0].leechers, 12);
        assert!(tpb[0].size > 2_000_000_000);

        // Bare season packs without an episode number must be rejected as multi-episode packs
        assert!(is_multi_episode_pack("Anne.Rices.Mayfair.Witches.S03.WEBDL.1080p"));
        assert!(!is_multi_episode_pack("Anne.Rices.Mayfair.Witches.S03E01.WEBDL.1080p"));
        assert_eq!(
            clean_search_query_name("Anne Rice's Mayfair Witches"),
            "Anne Rices Mayfair Witches"
        );

        // Possessive author/studio prefixes produce clean short aliases without breaking normal shows
        assert_eq!(
            strip_possessive_prefix("Anne Rice's Mayfair Witches").as_deref(),
            Some("Mayfair Witches")
        );
        assert_eq!(
            strip_possessive_prefix("Tom Clancy's Jack Ryan").as_deref(),
            Some("Jack Ryan")
        );
        assert_eq!(
            strip_possessive_prefix("Marvel's Daredevil").as_deref(),
            Some("Daredevil")
        );
        assert!(strip_possessive_prefix("Grey's Anatomy").is_none());
        assert!(strip_possessive_prefix("Bob's Burgers").is_none());
        assert!(strip_possessive_prefix("RuPaul's Drag Race").is_none());
        assert!(strip_possessive_prefix("It's Always Sunny in Philadelphia").is_none());
    }
}
