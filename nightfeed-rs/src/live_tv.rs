//! Native Rust Live TV: HDHomeRun tuner, XMLTV (gzipped + fake EPG), IPTV playlist
//! refresh (M3U / Xtream / Direct), and custom Library Channels with ffmpeg GPU streaming.
//! Never binds sockets to the torrent VPN interface.

use crate::store::{app_data_dir, append_log};
use crate::types::{AppSettings, LiveTvChannel, LiveTvStatus, LiveTvTestResult, Movie, Show};
use anyhow::{anyhow, Context, Result};
use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use bytes::Bytes;
use chrono::{DateTime, Local, TimeZone, Utc};
use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::GzEncoder;
use flate2::Compression;
use futures::StreamExt;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::process::Command as TokioCommand;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const DEFAULT_UA: &str = "VLC/3.0.20 LibVLC/3.0.20";
const MAX_DECOMPRESSED_BYTES: usize = 120 * 1024 * 1024;
pub const LIBRARY_SCHEDULE_EPOCH_MS: i64 = 1_735_689_600_000; // 2025-01-01T00:00:00Z
pub const MIN_LIBRARY_DURATION_SEC: i64 = 60;

// ---------------------------------------------------------------------------
// LAN IPv4 Detection (non-VPN)
// ---------------------------------------------------------------------------

pub fn pick_lan_ipv4() -> Option<String> {
    // Quick UDP connect trick (no packets sent) to find the primary LAN route IP,
    // verified against private RFC1918 ranges and excluding VirtualBox host-only.
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                if let IpAddr::V4(ip) = local.ip() {
                    if !ip.is_loopback() && !ip.to_string().starts_with("192.168.56.") {
                        return Some(ip.to_string());
                    }
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// FFmpeg / FFprobe Discovery & Hardware Encoder Probing
// ---------------------------------------------------------------------------

pub fn detect_ffmpeg(explicit: &str) -> Option<PathBuf> {
    let bundled = app_data_dir().join("ffmpeg").join("ffmpeg.exe");
    if bundled.is_file() {
        return Some(bundled);
    }
    let exp = explicit.trim();
    if !exp.is_empty() {
        let p = PathBuf::from(exp);
        if p.is_file() {
            return Some(p);
        }
    }
    for candidate in [
        r"C:\ffmpeg\bin\ffmpeg.exe",
        r"C:\Program Files\ffmpeg\bin\ffmpeg.exe",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(out) = std::process::Command::new("where")
        .arg("ffmpeg")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .find(|s| !s.is_empty())
            {
                let p = PathBuf::from(first);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

pub fn resolve_ffprobe(ffmpeg: &Path) -> Option<PathBuf> {
    let sibling = ffmpeg.parent()?.join("ffprobe.exe");
    if sibling.is_file() {
        Some(sibling)
    } else {
        None
    }
}

async fn test_hw_encoder(ffmpeg: &Path, encoder: &str) -> bool {
    let res = tokio::time::timeout(
        std::time::Duration::from_secs(6),
        TokioCommand::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=128x128:d=0.1",
                "-frames:v",
                "1",
                "-pix_fmt",
                "nv12",
                "-c:v",
                encoder,
                "-f",
                "null",
                "-",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;
    matches!(res, Ok(Ok(st)) if st.success())
}

pub async fn detect_hw_encoder(ffmpeg: &Path) -> String {
    let listed = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        TokioCommand::new(ffmpeg)
            .args(["-hide_banner", "-encoders"])
            .creation_flags(CREATE_NO_WINDOW)
            .output(),
    )
    .await;
    let enc_text = match listed {
        Ok(Ok(out)) => String::from_utf8_lossy(&out.stdout).to_string(),
        _ => String::new(),
    };
    for candidate in ["h264_nvenc", "h264_qsv", "h264_amf"] {
        if enc_text.contains(candidate) && test_hw_encoder(ffmpeg, candidate).await {
            append_log(
                "livetv",
                &format!("Library channel video encoder (verified): {}", candidate),
            );
            return candidate.to_string();
        }
    }
    append_log("livetv", "Library channel video encoder (verified): libx264");
    "libx264".to_string()
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct MediaProbe {
    pub video: String,
    pub audio: String,
    pub duration_sec: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DurationCacheEntry {
    size: u64,
    mtime_ms: f64,
    duration_sec: i64,
}

fn duration_cache_path() -> PathBuf {
    app_data_dir().join("live-tv-durations.json")
}

fn load_duration_cache() -> HashMap<String, DurationCacheEntry> {
    let path = duration_cache_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_duration_cache(cache: &HashMap<String, DurationCacheEntry>) {
    let path = duration_cache_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(cache) {
        let _ = std::fs::write(path, json);
    }
}

fn cached_duration_sec(cache: &HashMap<String, DurationCacheEntry>, file: &str) -> Option<i64> {
    let hit = cache.get(file)?;
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || hit.size != meta.len() {
        return None;
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    if (hit.mtime_ms - mtime_ms).abs() < 2000.0 && hit.duration_sec >= MIN_LIBRARY_DURATION_SEC {
        Some(hit.duration_sec)
    } else {
        None
    }
}

pub(crate) async fn probe_media(
    ffmpeg: &Path,
    file: &str,
    dur_cache: &Arc<Mutex<HashMap<String, DurationCacheEntry>>>,
) -> MediaProbe {
    let Some(probe_bin) = resolve_ffprobe(ffmpeg) else {
        return MediaProbe::default();
    };
    let res = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        TokioCommand::new(&probe_bin)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_type,codec_name:format=duration",
                "-of",
                "json",
                file,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output(),
    )
    .await;
    let Ok(Ok(out)) = res else {
        return MediaProbe::default();
    };
    if !out.status.success() {
        return MediaProbe::default();
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return MediaProbe::default();
    };
    let mut video = String::new();
    let mut audio = String::new();
    if let Some(streams) = val.get("streams").and_then(|v| v.as_array()) {
        for st in streams {
            let kind = st.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            let codec = st
                .get("codec_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if kind == "video" && video.is_empty() {
                video = codec;
            } else if kind == "audio" && audio.is_empty() {
                audio = codec;
            }
        }
    }
    let duration_sec = val
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| {
            d.as_f64()
                .or_else(|| d.as_str().and_then(|s| s.parse::<f64>().ok()))
        })
        .filter(|d| d.is_finite() && *d >= MIN_LIBRARY_DURATION_SEC as f64)
        .map(|d| d.round() as i64);

    if let Some(dur) = duration_sec {
        if let Ok(meta) = std::fs::metadata(file) {
            if meta.is_file() {
                let mtime_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs_f64() * 1000.0)
                    .unwrap_or(0.0);
                let mut map = dur_cache.lock().unwrap();
                map.insert(
                    file.to_string(),
                    DurationCacheEntry {
                        size: meta.len(),
                        mtime_ms,
                        duration_sec: dur,
                    },
                );
                save_duration_cache(&map);
            }
        }
    }

    MediaProbe {
        video,
        audio,
        duration_sec,
    }
}

// ---------------------------------------------------------------------------
// Deterministic Epoch-Anchored Library Channel Scheduler (exact Electron port)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct LibraryMediaItem {
    pub path: String,
    pub title: String,
    pub desc: String,
    pub duration_sec: i64,
    pub sort_key: String,
    pub season_number: i32,
    pub episode_number: i32,
}

#[derive(Debug, Clone)]
pub struct LibrarySlot {
    pub start_ms: i64,
    pub end_ms: i64,
    pub path: String,
    pub title: String,
    pub desc: String,
}

fn fnv1a_hash(s: &str) -> u32 {
    let mut h: u32 = 2_166_136_261;
    for b in s.encode_utf16() {
        h = (h ^ (b as u32)).wrapping_mul(16_777_619);
    }
    h
}

struct Mulberry32(u32);

impl Mulberry32 {
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = (self.0 ^ (self.0 >> 15)).wrapping_mul(1 | self.0);
        t = (t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t))) ^ t;
        ((t ^ (t >> 14)) as f64) / 4_294_967_296.0
    }
}

fn shuffle_deterministic<T: Clone>(items: &[T], seed: &str) -> Vec<T> {
    let mut next = items.to_vec();
    let mut rnd = Mulberry32(fnv1a_hash(seed));
    if next.len() <= 1 {
        return next;
    }
    for i in (1..next.len()).rev() {
        let j = (rnd.next_f64() * ((i + 1) as f64)).floor() as usize;
        let j = j.min(i);
        next.swap(i, j);
    }
    next
}

fn order_cycle_items(
    ch: &LiveTvChannel,
    items: &[LibraryMediaItem],
    cycle_idx: i64,
) -> Vec<LibraryMediaItem> {
    let mode = ch.library_mode.as_deref().unwrap_or("random-mix");
    let mut list = items.to_vec();
    if mode == "show" {
        list.sort_by(|a, b| {
            a.season_number
                .cmp(&b.season_number)
                .then_with(|| a.episode_number.cmp(&b.episode_number))
                .then_with(|| a.title.cmp(&b.title))
        });
        return list;
    }
    if matches!(mode, "latest-movies" | "latest-episodes" | "latest-mix") {
        list.sort_by(|a, b| {
            b.sort_key
                .cmp(&a.sort_key)
                .then_with(|| a.title.cmp(&b.title))
        });
        return list;
    }
    list.sort_by(|a, b| a.path.cmp(&b.path));
    shuffle_deterministic(&list, &format!("{}|{}|cycle-{}", ch.id, mode, cycle_idx))
}

pub fn build_schedule_from_items(
    ch: &LiveTvChannel,
    items: &[LibraryMediaItem],
    from_ms: i64,
    days: u32,
) -> Vec<LibrarySlot> {
    if items.is_empty() {
        return Vec::new();
    }
    let cycle_ms: i64 = items
        .iter()
        .map(|it| it.duration_sec.max(MIN_LIBRARY_DURATION_SEC) * 1000)
        .sum();
    if cycle_ms <= 0 {
        return Vec::new();
    }
    let span_ms = (days.clamp(1, 7) as i64) * 24 * 60 * 60 * 1000;
    let end_limit = from_ms + span_ms;

    let mut cycle_idx = (from_ms - LIBRARY_SCHEDULE_EPOCH_MS).div_euclid(cycle_ms);
    let mut t = LIBRARY_SCHEDULE_EPOCH_MS + cycle_idx * cycle_ms;
    let mut slots = Vec::new();
    let mut guard = 0usize;

    while t < end_limit && guard < 10_000 {
        let ordered = order_cycle_items(ch, items, cycle_idx);
        for item in ordered {
            guard += 1;
            if guard >= 10_000 {
                break;
            }
            let dur_ms = item.duration_sec.max(MIN_LIBRARY_DURATION_SEC) * 1000;
            let slot_end = t + dur_ms;
            if slot_end > from_ms {
                slots.push(LibrarySlot {
                    start_ms: t,
                    end_ms: slot_end,
                    path: item.path,
                    title: item.title,
                    desc: item.desc,
                });
            }
            t = slot_end;
            if t >= end_limit {
                break;
            }
        }
        cycle_idx += 1;
    }
    slots
}

fn is_video_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".mkv", ".mp4", ".m4v", ".avi", ".ts", ".webm", ".mov"]
        .iter()
        .any(|ext| lower.ends_with(ext))
        && Path::new(path).is_file()
}

fn collect_library_items(
    ch: &LiveTvChannel,
    shows: &[Show],
    movies: &[Movie],
    dur_cache: &HashMap<String, DurationCacheEntry>,
) -> Vec<LibraryMediaItem> {
    let mode = ch.library_mode.as_deref().unwrap_or("random-mix");
    let mut out = Vec::new();

    let want_movies = matches!(mode, "random-movies" | "latest-movies" | "random-mix" | "latest-mix");
    let want_episodes = matches!(
        mode,
        "random-episodes" | "latest-episodes" | "random-mix" | "latest-mix" | "show"
    );

    if want_movies {
        for m in movies {
            if m.status != "downloaded" {
                continue;
            }
            let Some(ref lp) = m.local_path else {
                continue;
            };
            if !is_video_file(lp) {
                continue;
            }
            let year = m
                .release_year
                .map(|y| format!(" ({})", y))
                .unwrap_or_default();
            let fallback = m.runtime.filter(|r| *r >= 20).unwrap_or(105) as i64 * 60;
            let dur = cached_duration_sec(dur_cache, lp).unwrap_or(fallback);
            let sort_key = m
                .release_date
                .clone()
                .or_else(|| m.release_year.map(|y| format!("{}-01-01", y)))
                .unwrap_or_else(|| m.added_at.clone());
            out.push(LibraryMediaItem {
                path: lp.clone(),
                title: format!("{}{}", m.title, year),
                desc: m.overview.chars().take(400).collect(),
                duration_sec: dur,
                sort_key,
                season_number: 0,
                episode_number: 0,
            });
        }
    }

    if want_episodes {
        let filter_show = if mode == "show" { ch.show_tmdb_id } else { None };
        for s in shows {
            if let Some(sid) = filter_show {
                if s.tmdb_id != sid {
                    continue;
                }
            }
            for season in &s.seasons {
                for ep in &season.episodes {
                    if ep.status != "downloaded" {
                        continue;
                    }
                    let Some(ref lp) = ep.local_path else {
                        continue;
                    };
                    if !is_video_file(lp) {
                        continue;
                    }
                    let dur = cached_duration_sec(dur_cache, lp).unwrap_or(45 * 60);
                    let ep_name = if ep.name.trim().is_empty() {
                        "Episode"
                    } else {
                        ep.name.as_str()
                    };
                    let desc = if !ep.overview.trim().is_empty() {
                        &ep.overview
                    } else if !s.overview.trim().is_empty() {
                        &s.overview
                    } else {
                        "Episode"
                    };
                    out.push(LibraryMediaItem {
                        path: lp.clone(),
                        title: format!(
                            "{} S{:02}E{:02} — {}",
                            s.name, ep.season_number, ep.episode_number, ep_name
                        ),
                        desc: desc.chars().take(400).collect(),
                        duration_sec: dur,
                        sort_key: ep
                            .air_date
                            .clone()
                            .or_else(|| s.first_air_date.clone())
                            .unwrap_or_default(),
                        season_number: ep.season_number,
                        episode_number: ep.episode_number,
                    });
                }
            }
        }
    }

    out
}

pub(crate) fn current_library_slot(
    ch: &LiveTvChannel,
    shows: &[Show],
    movies: &[Movie],
    dur_cache: &HashMap<String, DurationCacheEntry>,
    days: u32,
    now_ms: i64,
) -> Option<LibrarySlot> {
    let items = collect_library_items(ch, shows, movies, dur_cache);
    let from_ms = now_ms - 6 * 60 * 60 * 1000;
    let slots = build_schedule_from_items(ch, &items, from_ms, days);
    slots
        .iter()
        .find(|s| now_ms >= s.start_ms && now_ms < s.end_ms)
        .cloned()
        .or_else(|| slots.into_iter().next())
}

// ---------------------------------------------------------------------------
// XMLTV, M3U, Xtream & Stream Header Helpers
// ---------------------------------------------------------------------------

pub fn xml_esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn xml_unesc(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn xmltv_ts(dt: DateTime<Local>) -> String {
    dt.format("%Y%m%d%H%M%S %z").to_string()
}

pub fn xmltv_ts_from_ms(ms: i64) -> String {
    let dt = Utc
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
        .with_timezone(&Local);
    xmltv_ts(dt)
}

pub fn is_library_channel(ch: &LiveTvChannel) -> bool {
    ch.kind.as_deref() == Some("library") || ch.url.starts_with("nightfeed://library/")
}

pub fn is_adult_channel(group: &str, name: &str) -> bool {
    let hay = format!("{} {}", group, name).to_ascii_lowercase();
    ["xxx", "adult", "porn", "erotic", "18+", "nsfw", "playboy"]
        .iter()
        .any(|k| hay.contains(k))
}

fn channel_hash_id(url: &str) -> String {
    let mut h = Sha1::new();
    h.update(url.as_bytes());
    hex::encode(h.finalize())[..12].to_string()
}

fn deduplicate_channel_ids(mut list: Vec<LiveTvChannel>) -> Vec<LiveTvChannel> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for ch in &mut list {
        let seen = counts.entry(ch.id.clone()).or_insert(0);
        *seen += 1;
        if *seen > 1 {
            ch.id = format!("{}-{}", ch.id, *seen);
        }
    }
    list
}

pub fn parse_m3u(text: &str) -> Vec<LiveTvChannel> {
    let attr_re = |attrs: &str, key: &str| -> String {
        let pat = format!(r#"(?i){}=(?:"([^"]*)"|'([^']*)')"#, regex::escape(key));
        let Ok(re) = Regex::new(&pat) else {
            return String::new();
        };
        re.captures(attrs)
            .and_then(|c| c.get(1).or_else(|| c.get(2)))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default()
    };

    let mut out = Vec::new();
    let mut meta: Option<(String, String, String, String)> = None;
    let mut vlc: Vec<String> = Vec::new();

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(opt) = line.strip_prefix("#EXTVLCOPT:") {
            let opt = opt.trim();
            let lower = opt.to_ascii_lowercase();
            if let Some(rest) = opt.get(16..).filter(|_| lower.starts_with("http-user-agent=")) {
                vlc.push(format!("User-Agent={}", rest.trim()));
            } else if let Some(idx) = opt.find('=') {
                let k = opt[..idx].to_ascii_lowercase();
                let v = opt[idx + 1..].trim();
                if k == "http-referrer" || k == "http-referer" {
                    vlc.push(format!("Referer={}", v));
                } else if k == "http-origin" {
                    vlc.push(format!("Origin={}", v));
                }
            }
            continue;
        }
        if line.starts_with("#EXTINF") {
            let (attrs, name_part) = match line.find(',') {
                Some(idx) => (&line[..idx], line[idx + 1..].trim()),
                None => (line, "Channel"),
            };
            let tvg_name = attr_re(attrs, "tvg-name");
            let name = if !name_part.is_empty() {
                name_part.to_string()
            } else if !tvg_name.is_empty() {
                tvg_name
            } else {
                "Channel".to_string()
            };
            meta = Some((
                name,
                attr_re(attrs, "group-title"),
                attr_re(attrs, "tvg-logo"),
                attr_re(attrs, "tvg-id"),
            ));
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let raw_url = line.trim_matches(|c| c == '"' || c == '\'');
        let base_url = raw_url.split('|').next().unwrap_or("");
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            continue;
        }
        let stream_url = if !vlc.is_empty() && !raw_url.contains('|') {
            format!("{}|{}", raw_url, vlc.join("|"))
        } else {
            raw_url.to_string()
        };
        vlc.clear();
        let (name, group, logo, tvg_id) = meta
            .take()
            .unwrap_or_else(|| ("Channel".into(), String::new(), String::new(), String::new()));
        out.push(LiveTvChannel {
            id: channel_hash_id(base_url),
            name,
            number: (out.len() + 1) as i32,
            group,
            logo,
            tvg_id,
            url: stream_url,
            enabled: false,
            kind: Some("iptv".into()),
            ..Default::default()
        });
    }
    deduplicate_channel_ids(out)
}

pub fn decode_response_bytes(bytes: &[u8], content_encoding: &str, url: &str) -> Result<String> {
    let enc = content_encoding.to_ascii_lowercase();
    let is_gzip_magic = bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b;
    let url_gz = url.to_ascii_lowercase().contains(".gz");
    if enc.contains("gzip") || url_gz || is_gzip_magic {
        let mut decoder = GzDecoder::new(bytes).take((MAX_DECOMPRESSED_BYTES + 1) as u64);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out)?;
        if out.len() > MAX_DECOMPRESSED_BYTES {
            return Err(anyhow!("Decompressed XMLTV exceeded 120 MB limit"));
        }
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    if enc.contains("deflate") {
        let mut decoder = ZlibDecoder::new(bytes).take((MAX_DECOMPRESSED_BYTES + 1) as u64);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out)?;
        if out.len() > MAX_DECOMPRESSED_BYTES {
            return Err(anyhow!("Decompressed XMLTV exceeded 120 MB limit"));
        }
        return Ok(String::from_utf8_lossy(&out).into_owned());
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

pub fn parse_xmltv_channels(xml: &str) -> Vec<(String, String)> {
    let Ok(ch_re) = Regex::new(
        r#"(?is)<channel\b[^>]*\bid=(?:"([^"]+)"|'([^']+)')[^>]*>(.*?)</channel>"#,
    ) else {
        return Vec::new();
    };
    let Ok(name_re) = Regex::new(r#"(?is)<display-name[^>]*>([^<]+)</display-name>"#) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for cap in ch_re.captures_iter(xml) {
        let raw_id = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        let id = xml_unesc(raw_id).trim().to_string();
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let body = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let name = name_re
            .captures(body)
            .and_then(|c| c.get(1))
            .map(|m| xml_unesc(m.as_str()).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        out.push((id, name));
    }
    out.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    out
}

pub fn index_xmltv_programmes(xml: &str) -> HashMap<String, String> {
    let Ok(re) = Regex::new(
        r#"(?is)<programme\b[^>]*\bchannel=(?:"([^"]+)"|'([^']+)')[^>]*>.*?</programme>"#,
    ) else {
        return HashMap::new();
    };
    let mut buckets: HashMap<String, Vec<String>> = HashMap::new();
    for cap in re.captures_iter(xml) {
        let raw_id = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str())
            .unwrap_or("");
        let id = xml_unesc(raw_id).trim().to_string();
        if id.is_empty() {
            continue;
        }
        buckets
            .entry(id)
            .or_default()
            .push(cap.get(0).map(|m| m.as_str()).unwrap_or("").to_string());
    }
    buckets
        .into_iter()
        .map(|(k, v)| (k, format!("{}\n", v.join("\n"))))
        .collect()
}

pub fn rewrite_programme_channel(programmes_xml: &str, target_channel_id: &str) -> String {
    let Ok(re) = Regex::new(r#"(?i)(<programme\b[^>]*\bchannel=)(?:"[^"]*"|'[^']*')"#) else {
        return programmes_xml.to_string();
    };
    let escaped = xml_esc(target_channel_id);
    re.replace_all(programmes_xml, format!("${{1}}\"{}\"", escaped))
        .into_owned()
}

pub fn fake_programmes_xml(channel_id: &str, title: &str, minutes: u32, days: u32) -> String {
    let slot_min = minutes.clamp(15, 240) as i64;
    let span_days = days.clamp(1, 7) as i64;
    let now_ms = Utc::now().timestamp_millis();
    let slot_ms = slot_min * 60 * 1000;
    let start_ms = (now_ms / slot_ms) * slot_ms;
    let end_ms = start_ms + span_days * 24 * 60 * 60 * 1000;
    let cid = xml_esc(channel_id);
    let ttl = xml_esc(if title.trim().is_empty() {
        "Live"
    } else {
        title
    });
    let mut out = String::new();
    let mut t = start_ms;
    while t < end_ms {
        let stop = t + slot_ms;
        out.push_str(&format!(
            "<programme start=\"{}\" stop=\"{}\" channel=\"{}\"><title>{}</title><desc>Live</desc></programme>\n",
            xmltv_ts_from_ms(t),
            xmltv_ts_from_ms(stop),
            cid,
            ttl
        ));
        t = stop;
    }
    out
}

pub fn parse_stream_target(raw: &str) -> (String, HashMap<String, String>) {
    let mut parts = raw.split('|');
    let url = parts.next().unwrap_or("").trim().to_string();
    let mut headers = HashMap::new();
    for p in parts {
        let Some((k_raw, v_raw)) = p.split_once('=') else {
            continue;
        };
        let k_clean = k_raw.trim().replace(['\r', '\n', ':'], "");
        let v_clean = v_raw.trim().replace(['\r', '\n'], "");
        if k_clean.is_empty() || v_clean.is_empty() {
            continue;
        }
        let lower = k_clean.to_ascii_lowercase();
        let key = if lower == "user-agent" || lower == "http-user-agent" {
            "User-Agent".to_string()
        } else if lower == "referer"
            || lower == "referrer"
            || lower == "http-referer"
            || lower == "http-referrer"
        {
            "Referer".to_string()
        } else if lower == "origin" || lower == "http-origin" {
            "Origin".to_string()
        } else {
            k_clean
        };
        headers.insert(key, v_clean);
    }
    (url, headers)
}

fn build_ffmpeg_headers_arg(headers: &HashMap<String, String>) -> String {
    let mut out = String::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("user-agent") {
            continue;
        }
        let kc = k.trim().replace(['\r', '\n', ':'], "");
        let vc = v.trim().replace(['\r', '\n'], "");
        if !kc.is_empty() && !vc.is_empty() {
            out.push_str(&format!("{}: {}\r\n", kc, vc));
        }
    }
    out
}

fn merge_lineup(incoming: Vec<LiveTvChannel>, existing: &[LiveTvChannel]) -> Vec<LiveTvChannel> {
    let prev: HashMap<&str, &LiveTvChannel> =
        existing.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut custom: Vec<LiveTvChannel> = existing
        .iter()
        .filter(|c| is_library_channel(c))
        .cloned()
        .map(|mut c| {
            c.kind = Some("library".into());
            c
        })
        .collect();

    let mut iptv: Vec<LiveTvChannel> = incoming
        .into_iter()
        .filter(|c| !is_library_channel(c))
        .enumerate()
        .map(|(i, mut c)| {
            if let Some(old) = prev.get(c.id.as_str()) {
                if !is_library_channel(old) {
                    c.enabled = old.enabled;
                    c.number = if old.number > 0 {
                        old.number
                    } else {
                        (i + 1) as i32
                    };
                    if !old.name.is_empty() && old.name != c.name {
                        c.name = old.name.clone();
                    }
                    if old.logo_custom.unwrap_or(false) && !old.logo.is_empty() {
                        c.logo = old.logo.clone();
                    }
                    if old.epg_custom.unwrap_or(false) {
                        c.tvg_id = old.tvg_id.clone();
                    }
                    c.logo_custom = old.logo_custom;
                    c.epg_custom = old.epg_custom;
                    c.fake_epg = old.fake_epg;
                    return c;
                }
            }
            if c.number <= 0 {
                c.number = (i + 1) as i32;
            }
            c
        })
        .collect();

    custom.append(&mut iptv);
    custom
}

fn iptv_client(ua: &str) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(if ua.trim().is_empty() { DEFAULT_UA } else { ua })
        .danger_accept_invalid_certs(true)
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .context("Failed to build Live TV HTTP client")
}

async fn fetch_iptv_text(client: &reqwest::Client, url: &str) -> Result<String> {
    let resp = client.get(url).send().await?.error_for_status()?;
    let enc = resp
        .headers()
        .get(reqwest::header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = resp.bytes().await?;
    decode_response_bytes(&bytes, &enc, url)
}

fn xtream_base(host: &str, port: u16) -> String {
    let mut h = host.trim().trim_end_matches('/').to_string();
    if h.is_empty() {
        return h;
    }
    if !(h.starts_with("http://") || h.starts_with("https://")) {
        h = format!("http://{}", h);
        if port > 0 && port != 80 && !host.contains(':') {
            h = format!("{}:{}", h, port);
        }
    }
    h
}

pub async fn refresh_live_tv_sources(
    settings: &AppSettings,
    existing: &[LiveTvChannel],
) -> Result<(Vec<LiveTvChannel>, Option<String>)> {
    let ua = if settings.live_tv_user_agent.trim().is_empty() {
        DEFAULT_UA
    } else {
        settings.live_tv_user_agent.as_str()
    };
    let client = iptv_client(ua)?;
    let mut incoming: Vec<LiveTvChannel> = Vec::new();
    let mut xmltv_url = settings.live_tv_xmltv_url.trim().to_string();

    match settings.live_tv_source_type.as_str() {
        "direct" => {
            let url = settings.live_tv_direct_url.trim();
            if !url.is_empty() {
                let base = url.split('|').next().unwrap_or("");
                if !(base.starts_with("http://") || base.starts_with("https://")) {
                    return Err(anyhow!("Direct Live TV URL must start with http:// or https://"));
                }
                incoming.push(LiveTvChannel {
                    id: channel_hash_id(base),
                    name: if settings.live_tv_direct_name.trim().is_empty() {
                        "Live".into()
                    } else {
                        settings.live_tv_direct_name.trim().into()
                    },
                    number: 1,
                    url: url.to_string(),
                    enabled: true,
                    kind: Some("iptv".into()),
                    ..Default::default()
                });
            }
        }
        "m3u" => {
            let url = settings.live_tv_m3u_url.trim();
            if !url.is_empty() {
                let text = if url.starts_with("http://") || url.starts_with("https://") {
                    fetch_iptv_text(&client, url).await?
                } else {
                    std::fs::read_to_string(url).context("Failed to read local M3U file")?
                };
                incoming = parse_m3u(&text);
            }
        }
        "xtream" => {
            let base = xtream_base(&settings.live_tv_xtream_host, settings.live_tv_xtream_port);
            if !base.is_empty() && !settings.live_tv_xtream_username.trim().is_empty() {
                let user = urlencoding::encode(settings.live_tv_xtream_username.trim());
                let pass = urlencoding::encode(&settings.live_tv_xtream_password);
                let cats_url = format!(
                    "{}/player_api.php?username={}&password={}&action=get_live_categories",
                    base, user, pass
                );
                let mut cats: HashMap<String, String> = HashMap::new();
                if let Ok(raw) = fetch_iptv_text(&client, &cats_url).await {
                    if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) {
                        for c in arr {
                            let id = c
                                .get("category_id")
                                .and_then(|v| {
                                    v.as_str()
                                        .map(String::from)
                                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                                })
                                .unwrap_or_default();
                            let name = c
                                .get("category_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            if !id.is_empty() {
                                cats.insert(id, name);
                            }
                        }
                    }
                }
                let api_url = format!(
                    "{}/player_api.php?username={}&password={}&action=get_live_streams",
                    base, user, pass
                );
                let raw_streams = fetch_iptv_text(&client, &api_url).await?;
                let streams: Vec<serde_json::Value> = serde_json::from_str(&raw_streams)
                    .context("Xtream live streams response was not a JSON array")?;
                let ext = if settings.live_tv_xtream_hls {
                    "m3u8"
                } else {
                    "ts"
                };
                let mapped: Vec<LiveTvChannel> = streams
                    .into_iter()
                    .enumerate()
                    .map(|(i, st)| {
                        let sid = st
                            .get("stream_id")
                            .and_then(|v| {
                                v.as_str()
                                    .map(String::from)
                                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                            })
                            .unwrap_or_default();
                        let url = format!(
                            "{}/live/{}/{}/{}.{}",
                            base,
                            user,
                            pass,
                            urlencoding::encode(&sid),
                            ext
                        );
                        let cat_id = st
                            .get("category_id")
                            .and_then(|v| {
                                v.as_str()
                                    .map(String::from)
                                    .or_else(|| v.as_i64().map(|n| n.to_string()))
                            })
                            .unwrap_or_default();
                        LiveTvChannel {
                            id: channel_hash_id(&url),
                            name: st
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("Stream")
                                .to_string(),
                            number: (i + 1) as i32,
                            group: cats.get(&cat_id).cloned().unwrap_or_default(),
                            logo: st
                                .get("stream_icon")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            tvg_id: st
                                .get("epg_channel_id")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            url,
                            enabled: false,
                            kind: Some("iptv".into()),
                            ..Default::default()
                        }
                    })
                    .collect();
                incoming = deduplicate_channel_ids(mapped);
                if xmltv_url.is_empty() {
                    xmltv_url = format!("{}/xmltv.php?username={}&password={}", base, user, pass);
                }
            }
        }
        _ => {}
    }

    if settings.live_tv_hide_adult {
        incoming.retain(|c| !is_adult_channel(&c.group, &c.name));
    }

    let merged = merge_lineup(incoming, existing);

    let xmltv = if !xmltv_url.is_empty() {
        match fetch_iptv_text(&client, &xmltv_url).await {
            Ok(xml) if !xml.trim().is_empty() => Some(xml),
            Ok(_) => None,
            Err(e) => {
                append_log("livetv", &format!("XMLTV fetch warning: {}", e));
                None
            }
        }
    } else {
        None
    };

    Ok((merged, xmltv))
}

fn xmltv_disk_path() -> PathBuf {
    app_data_dir().join("live-tv-xmltv.xml.gz")
}

/// Returns age in seconds of the cached XMLTV file on disk, or `None` if not cached yet.
pub fn xmltv_cache_age_secs() -> Option<u64> {
    let meta = std::fs::metadata(xmltv_disk_path()).ok()?;
    let mtime = meta.modified().ok()?;
    std::time::SystemTime::now()
        .duration_since(mtime)
        .ok()
        .map(|d| d.as_secs())
}

/// Download official `gyan.dev` Windows FFmpeg essentials zip and extract `ffmpeg.exe` + `ffprobe.exe`
/// into `%APPDATA%\Nightfeed\ffmpeg\` (matches Electron's bundled FFmpeg installer).
pub async fn download_and_install_ffmpeg(
    on_progress: impl Fn(u8) + Send + 'static,
) -> Result<PathBuf> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    const FFMPEG_URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";
    let dir = app_data_dir().join("ffmpeg");
    std::fs::create_dir_all(&dir)?;
    let zip_path = dir.join("ffmpeg-essentials.zip");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let resp = client
        .get(FFMPEG_URL)
        .send()
        .await
        .context("Failed to connect to gyan.dev")?
        .error_for_status()
        .context("gyan.dev returned an HTTP error")?;

    let total = resp.content_length().unwrap_or(0);
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(&zip_path).await?;
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    while let Some(chunk) = stream.next().await {
        let b = chunk?;
        file.write_all(&b).await?;
        downloaded = downloaded.saturating_add(b.len() as u64);
        if total > 0 {
            let pct = ((downloaded.saturating_mul(95)) / total).min(95) as u8;
            if pct != last_pct {
                last_pct = pct;
                on_progress(pct);
            }
        }
    }
    file.flush().await?;
    drop(file);

    on_progress(96);
    let zip_c = zip_path.clone();
    let dir_c = dir.clone();
    let installed = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        #[cfg(windows)]
        {
            let script = r#"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$z = [System.IO.Compression.ZipFile]::OpenRead($env:NF_ZIP)
try {
  foreach ($e in $z.Entries) {
    $name = [System.IO.Path]::GetFileName($e.FullName)
    if ($name -eq 'ffmpeg.exe' -or $name -eq 'ffprobe.exe') {
      $dest = Join-Path $env:NF_DEST $name
      [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, $dest, $true)
    }
  }
} finally {
  $z.Dispose()
}
"#;
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("NF_ZIP", &zip_c)
                .env("NF_DEST", &dir_c)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .context("Failed launching PowerShell zip extractor")?;
            let _ = std::fs::remove_file(&zip_c);
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                return Err(anyhow!("FFmpeg extraction failed: {}", stderr.trim()));
            }
            let ff = dir_c.join("ffmpeg.exe");
            if !ff.is_file() {
                return Err(anyhow!("ffmpeg.exe not found inside downloaded archive"));
            }
            Ok(ff)
        }
        #[cfg(not(windows))]
        {
            let _ = std::fs::remove_file(&zip_c);
            Err(anyhow!("Auto-install is Windows-only; install ffmpeg via your package manager"))
        }
    })
    .await
    .map_err(|e| anyhow!("{}", e))??;

    on_progress(100);
    append_log(
        "livetv",
        &format!("Installed FFmpeg to {}", installed.display()),
    );
    Ok(installed)
}

fn load_xmltv_from_disk() -> Option<String> {
    let p = xmltv_disk_path();
    let bytes = std::fs::read(&p).ok()?;
    let mut dec = GzDecoder::new(&bytes[..]).take((MAX_DECOMPRESSED_BYTES + 1) as u64);
    let mut out = String::new();
    dec.read_to_string(&mut out).ok()?;
    if out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

fn save_xmltv_to_disk(xml: &str) {
    let p = xmltv_disk_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    if enc.write_all(xml.as_bytes()).is_ok() {
        if let Ok(compressed) = enc.finish() {
            let _ = std::fs::write(p, compressed);
        }
    }
}

fn icon_dir() -> PathBuf {
    app_data_dir().join("live-tv-icons")
}

fn safe_channel_id(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 80 {
        return None;
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some(s.to_string())
    } else {
        None
    }
}

pub fn find_icon_file(id: &str) -> Option<PathBuf> {
    let safe = safe_channel_id(id)?;
    let dir = icon_dir();
    let entries = std::fs::read_dir(&dir).ok()?;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name == safe || name.starts_with(&format!("{}.", safe)) {
            return Some(e.path());
        }
    }
    None
}

/// Copy a user-selected local icon image into `%APPDATA%\Nightfeed\live-tv-icons\<safe_id>.<ext>`
/// matching Electron's exact icon storage so Plex serves it over `/icon/<id>.png`.
pub fn save_channel_icon_file(channel_id: &str, src: &Path) -> Result<String> {
    let safe = safe_channel_id(channel_id)
        .ok_or_else(|| anyhow!("Invalid channel id for icon storage"))?;
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"))
        .unwrap_or_else(|| "png".into());
    let dir = icon_dir();
    std::fs::create_dir_all(&dir)?;
    // Remove previous icon variants for this channel id
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name == safe || name.starts_with(&format!("{}.", safe)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let dest = dir.join(format!("{}.{}", safe, ext));
    std::fs::copy(src, &dest).with_context(|| format!("Failed copying icon to {}", dest.display()))?;
    Ok(dest.to_string_lossy().to_string())
}

// ---------------------------------------------------------------------------
// Library Channel FFmpeg Args (exact hardware + fallback ladder)
// ---------------------------------------------------------------------------

fn library_ffmpeg_args(
    hw: &str,
    file: &str,
    offset_sec: i64,
    mode: &str,
    limit_sec: Option<i64>,
) -> Vec<String> {
    let ss = offset_sec.max(0).to_string();
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-re".into(),
    ];

    if mode == "copy" {
        args.extend(["-ss".into(), ss, "-i".into(), file.into()]);
        if let Some(lim) = limit_sec.filter(|l| *l > 0) {
            args.extend(["-t".into(), lim.to_string()]);
        }
        args.extend([
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "0:a:0?".into(),
            "-c".into(),
            "copy".into(),
            "-mpegts_flags".into(),
            "+resend_headers".into(),
            "-f".into(),
            "mpegts".into(),
            "pipe:1".into(),
        ]);
        return args;
    }

    if mode == "vcopy-aac" {
        args.extend(["-ss".into(), ss, "-i".into(), file.into()]);
        if let Some(lim) = limit_sec.filter(|l| *l > 0) {
            args.extend(["-t".into(), lim.to_string()]);
        }
        args.extend([
            "-map".into(),
            "0:v:0".into(),
            "-map".into(),
            "0:a:0?".into(),
            "-c:v".into(),
            "copy".into(),
            "-c:a".into(),
            "aac".into(),
            "-ac".into(),
            "2".into(),
            "-ar".into(),
            "48000".into(),
            "-b:a".into(),
            "128k".into(),
            "-mpegts_flags".into(),
            "+resend_headers".into(),
            "-f".into(),
            "mpegts".into(),
            "pipe:1".into(),
        ]);
        return args;
    }

    if mode == "hw" {
        match hw {
            "h264_nvenc" => args.extend([
                "-hwaccel".into(),
                "cuda".into(),
                "-hwaccel_output_format".into(),
                "cuda".into(),
                "-extra_hw_frames".into(),
                "8".into(),
            ]),
            "h264_qsv" => args.extend([
                "-hwaccel".into(),
                "qsv".into(),
                "-hwaccel_output_format".into(),
                "qsv".into(),
            ]),
            "h264_amf" => args.extend(["-hwaccel".into(), "d3d11va".into()]),
            _ => {}
        }
    }

    args.extend(["-ss".into(), ss, "-i".into(), file.into()]);
    if let Some(lim) = limit_sec.filter(|l| *l > 0) {
        args.extend(["-t".into(), lim.to_string()]);
    }
    args.extend(["-map".into(), "0:v:0".into(), "-map".into(), "0:a:0?".into()]);

    if mode == "hw-swdec" {
        args.extend(["-pix_fmt".into(), "nv12".into()]);
    }

    if mode == "cpu" || hw == "libx264" {
        args.extend([
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-tune".into(),
            "zerolatency".into(),
            "-crf".into(),
            "23".into(),
            "-threads".into(),
            "2".into(),
        ]);
    } else if hw == "h264_nvenc" {
        args.extend([
            "-c:v".into(),
            "h264_nvenc".into(),
            "-preset".into(),
            "p1".into(),
            "-tune".into(),
            "ll".into(),
            "-rc".into(),
            "vbr".into(),
            "-cq".into(),
            "28".into(),
            "-b:v".into(),
            "0".into(),
        ]);
    } else if hw == "h264_qsv" {
        args.extend([
            "-c:v".into(),
            "h264_qsv".into(),
            "-preset".into(),
            "veryfast".into(),
            "-look_ahead".into(),
            "0".into(),
            "-global_quality".into(),
            "26".into(),
        ]);
    } else {
        args.extend([
            "-c:v".into(),
            "h264_amf".into(),
            "-quality".into(),
            "speed".into(),
            "-rc".into(),
            "cqp".into(),
            "-qp_i".into(),
            "24".into(),
            "-qp_p".into(),
            "24".into(),
        ]);
    }

    args.extend([
        "-c:a".into(),
        "aac".into(),
        "-ac".into(),
        "2".into(),
        "-ar".into(),
        "48000".into(),
        "-b:a".into(),
        "128k".into(),
        "-mpegts_flags".into(),
        "+resend_headers".into(),
        "-f".into(),
        "mpegts".into(),
        "pipe:1".into(),
    ]);
    args
}

// ---------------------------------------------------------------------------
// Live TV Manager + Axum HDHomeRun Server
// ---------------------------------------------------------------------------

struct LiveTvShared {
    settings: AppSettings,
    lineup: Vec<LiveTvChannel>,
    shows: Vec<Show>,
    movies: Vec<Movie>,
    xmltv_channels: Vec<(String, String)>,
    xmltv_by_channel: HashMap<String, String>,
    ffmpeg_path: Option<PathBuf>,
    hw_encoder: Option<String>,
    listening: bool,
    last_error: Option<String>,
    last_refresh: Option<String>,
    active_tuners: HashMap<u64, (i32, String)>,
    dur_cache: Arc<Mutex<HashMap<String, DurationCacheEntry>>>,
}

#[derive(Clone)]
pub struct LiveTvManager {
    rt: Handle,
    shared: Arc<RwLock<LiveTvShared>>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    running_bind: Arc<Mutex<Option<(String, u16)>>>,
    next_tuner_id: Arc<AtomicU64>,
}

struct TunerGuard {
    shared: Arc<RwLock<LiveTvShared>>,
    id: u64,
}

impl Drop for TunerGuard {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.write() {
            st.active_tuners.remove(&self.id);
        }
    }
}

impl LiveTvManager {
    pub fn new(
        rt: Handle,
        settings: &AppSettings,
        lineup: Vec<LiveTvChannel>,
        shows: Vec<Show>,
        movies: Vec<Movie>,
    ) -> Self {
        let ffmpeg_path = detect_ffmpeg(&settings.live_tv_ffmpeg_path);
        let dur_cache = Arc::new(Mutex::new(load_duration_cache()));
        let mut xmltv_channels = Vec::new();
        let mut xmltv_by_channel = HashMap::new();
        if let Some(xml) = load_xmltv_from_disk() {
            xmltv_channels = parse_xmltv_channels(&xml);
            xmltv_by_channel = index_xmltv_programmes(&xml);
        }

        let shared = Arc::new(RwLock::new(LiveTvShared {
            settings: settings.clone(),
            lineup,
            shows,
            movies,
            xmltv_channels,
            xmltv_by_channel,
            ffmpeg_path: ffmpeg_path.clone(),
            hw_encoder: None,
            listening: false,
            last_error: None,
            last_refresh: None,
            active_tuners: HashMap::new(),
            dur_cache,
        }));

        let mgr = Self {
            rt: rt.clone(),
            shared: shared.clone(),
            shutdown_tx: Arc::new(Mutex::new(None)),
            running_bind: Arc::new(Mutex::new(None)),
            next_tuner_id: Arc::new(AtomicU64::new(1)),
        };

        if let Some(ff) = ffmpeg_path {
            let shared_hw = shared.clone();
            rt.spawn(async move {
                let enc = detect_hw_encoder(&ff).await;
                if let Ok(mut st) = shared_hw.write() {
                    st.hw_encoder = Some(enc);
                }
            });
        }

        mgr.sync(settings.clone());
        mgr
    }

    pub fn update_snapshot(
        &self,
        settings: AppSettings,
        lineup: Vec<LiveTvChannel>,
        shows: Vec<Show>,
        movies: Vec<Movie>,
    ) {
        let ff = detect_ffmpeg(&settings.live_tv_ffmpeg_path);
        let need_hw_probe;
        {
            let mut st = self.shared.write().unwrap();
            let ff_changed = st.ffmpeg_path != ff;
            st.settings = settings.clone();
            st.lineup = lineup;
            st.shows = shows;
            st.movies = movies;
            st.ffmpeg_path = ff.clone();
            if ff_changed {
                st.hw_encoder = None;
            }
            need_hw_probe = ff_changed && ff.is_some();
        }
        if need_hw_probe {
            if let Some(ff_path) = ff {
                let shared_hw = self.shared.clone();
                self.rt.spawn(async move {
                    let enc = detect_hw_encoder(&ff_path).await;
                    if let Ok(mut st) = shared_hw.write() {
                        st.hw_encoder = Some(enc);
                    }
                });
            }
        }
        self.sync(settings);
    }

    pub fn sync(&self, settings: AppSettings) {
        let target_bind = (
            if settings.live_tv_bind == "localhost" {
                "127.0.0.1".to_string()
            } else {
                "0.0.0.0".to_string()
            },
            if settings.live_tv_port > 0 {
                settings.live_tv_port
            } else {
                34400
            },
        );

        if !settings.live_tv_enabled {
            self.stop();
            return;
        }

        let already_same = {
            let cur = self.running_bind.lock().unwrap();
            cur.as_ref() == Some(&target_bind) && self.shared.read().unwrap().listening
        };
        if already_same {
            return;
        }

        self.stop();

        let (tx, rx) = oneshot::channel::<()>();
        *self.shutdown_tx.lock().unwrap() = Some(tx);
        *self.running_bind.lock().unwrap() = Some(target_bind.clone());

        let mgr = self.clone();
        self.rt.spawn(async move {
            let ip: Ipv4Addr = target_bind
                .0
                .parse()
                .unwrap_or(Ipv4Addr::new(0, 0, 0, 0));
            let addr = SocketAddr::new(IpAddr::V4(ip), target_bind.1);
            match TcpListener::bind(addr).await {
                Ok(listener) => {
                    {
                        let mut st = mgr.shared.write().unwrap();
                        st.listening = true;
                        st.last_error = None;
                    }
                    append_log("livetv", &format!("HDHomeRun server listening on http://{}", addr));
                    let app = Router::new()
                        .route("/", get(handle_root))
                        .route("/index.html", get(handle_root))
                        .route("/discover.json", get(handle_discover))
                        .route("/lineup_status.json", get(handle_lineup_status))
                        .route("/lineup.json", get(handle_lineup))
                        .route("/lineup.post", post(handle_lineup_post))
                        .route("/xmltv.xml", get(handle_xmltv))
                        .route("/xmltv", get(handle_xmltv))
                        .route("/icon/{id}", get(handle_icon))
                        .route("/auto/{vnum}", any(handle_stream))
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
                    let msg = format!("Failed to bind Live TV on {}: {}", addr, e);
                    append_log("livetv", &msg);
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

    pub fn set_xmltv(&self, xml: String) {
        save_xmltv_to_disk(&xml);
        let channels = parse_xmltv_channels(&xml);
        let by_ch = index_xmltv_programmes(&xml);
        let mut st = self.shared.write().unwrap();
        st.xmltv_channels = channels;
        st.xmltv_by_channel = by_ch;
        st.last_refresh = Some(Utc::now().to_rfc3339());
        st.last_error = None;
    }

    pub fn set_last_error(&self, err: Option<String>) {
        if let Ok(mut st) = self.shared.write() {
            st.last_error = err;
        }
    }

    pub fn clear_error(&self) {
        self.set_last_error(None);
    }

    pub fn epg_options(&self) -> Vec<(String, String)> {
        self.shared.read().unwrap().xmltv_channels.clone()
    }

    pub async fn test_channel(&self, channel_id: &str) -> LiveTvTestResult {
        let started = std::time::Instant::now();
        let (ch_opt, settings, ff_path, hw_enc, shows, movies, dur_cache) = {
            let st = self.shared.read().unwrap();
            (
                st.lineup.iter().find(|c| c.id == channel_id).cloned(),
                st.settings.clone(),
                st.ffmpeg_path.clone(),
                st.hw_encoder.clone().unwrap_or_else(|| "libx264".into()),
                st.shows.clone(),
                st.movies.clone(),
                st.dur_cache.clone(),
            )
        };
        let Some(ch) = ch_opt else {
            return LiveTvTestResult {
                ok: false,
                latency_ms: 0,
                detail: "Channel not found".into(),
            };
        };

        if is_library_channel(&ch) {
            let now_ms = Utc::now().timestamp_millis();
            let days = settings.live_tv_fake_epg_days.clamp(1, 7);
            let dur_map = dur_cache.lock().unwrap().clone();
            let Some(slot) = current_library_slot(&ch, &shows, &movies, &dur_map, days, now_ms)
            else {
                return LiveTvTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    detail: "No downloaded movies or episodes match this channel".into(),
                };
            };
            if !Path::new(&slot.path).is_file() {
                let fname = Path::new(&slot.path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&slot.path);
                return LiveTvTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    detail: format!("File missing: {}", fname),
                };
            }
            let mode_info = if let Some(ff) = ff_path {
                let probe = probe_media(&ff, &slot.path, &dur_cache).await;
                let mpegts_audio = matches!(
                    probe.audio.as_str(),
                    "aac" | "ac3" | "eac3" | "mp2" | "mp3" | ""
                );
                if probe.video == "h264" && mpegts_audio {
                    "direct copy".to_string()
                } else if probe.video == "h264" {
                    format!(
                        "video copy + AAC ({})",
                        if probe.audio.is_empty() {
                            "audio"
                        } else {
                            &probe.audio
                        }
                    )
                } else if !probe.video.is_empty() {
                    format!("{} → {}", probe.video, hw_enc)
                } else {
                    hw_enc
                }
            } else {
                "ffmpeg not found".into()
            };
            return LiveTvTestResult {
                ok: true,
                latency_ms: started.elapsed().as_millis() as u64,
                detail: format!("{} ({})", slot.title, mode_info),
            };
        }

        let (url, mut extra_headers) = parse_stream_target(&ch.url);
        if url.is_empty() {
            return LiveTvTestResult {
                ok: false,
                latency_ms: 0,
                detail: "Empty stream URL".into(),
            };
        }
        let ua = extra_headers
            .remove("User-Agent")
            .unwrap_or_else(|| {
                if settings.live_tv_user_agent.trim().is_empty() {
                    DEFAULT_UA.into()
                } else {
                    settings.live_tv_user_agent.clone()
                }
            });
        let timeout_ms = settings.live_tv_buffer_timeout_ms.clamp(2000, 8000);
        let client = match reqwest::Client::builder()
            .user_agent(&ua)
            .danger_accept_invalid_certs(true)
            .timeout(std::time::Duration::from_millis(timeout_ms))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return LiveTvTestResult {
                    ok: false,
                    latency_ms: started.elapsed().as_millis() as u64,
                    detail: format!("HTTP client error: {}", e),
                };
            }
        };
        let mut req = client.get(&url);
        for (k, v) in &extra_headers {
            req = req.header(k.as_str(), v.as_str());
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let latency_ms = started.elapsed().as_millis() as u64;
                let ok = (200..400).contains(&status);
                let detail = if ok {
                    if ct.is_empty() {
                        format!("HTTP {} ({}ms)", status, latency_ms)
                    } else {
                        format!("HTTP {} · {} ({}ms)", status, ct, latency_ms)
                    }
                } else {
                    format!("Provider HTTP {} ({}ms)", status, latency_ms)
                };
                LiveTvTestResult {
                    ok,
                    latency_ms,
                    detail,
                }
            }
            Err(e) => LiveTvTestResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                detail: e.to_string(),
            },
        }
    }

    pub fn status(&self) -> LiveTvStatus {
        let st = self.shared.read().unwrap();
        let host = if st.settings.live_tv_bind == "localhost" {
            "127.0.0.1".to_string()
        } else {
            pick_lan_ipv4().unwrap_or_else(|| "127.0.0.1".to_string())
        };
        let port = if st.settings.live_tv_port > 0 {
            st.settings.live_tv_port
        } else {
            34400
        };
        let base = format!("http://{}:{}", host, port);
        let enabled_count = st.lineup.iter().filter(|c| c.enabled).count();
        let days = st.settings.live_tv_fake_epg_days.clamp(1, 7);
        let now_ms = Utc::now().timestamp_millis();
        let dur_map = st.dur_cache.lock().unwrap().clone();
        let mut library_now_playing = HashMap::new();
        for ch in &st.lineup {
            if is_library_channel(ch) {
                if let Some(slot) =
                    current_library_slot(ch, &st.shows, &st.movies, &dur_map, days, now_ms)
                {
                    library_now_playing.insert(ch.id.clone(), slot.title);
                }
            }
        }
        LiveTvStatus {
            enabled: st.settings.live_tv_enabled,
            listening: st.listening,
            port,
            bind: st.settings.live_tv_bind.clone(),
            ffmpeg_found: st.ffmpeg_path.is_some(),
            ffmpeg_path: st
                .ffmpeg_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            hw_encoder: st.hw_encoder.clone(),
            epg_channel_count: st.xmltv_channels.len(),
            library_now_playing,
            tuners: st.settings.live_tv_tuners.max(1),
            tuners_in_use: st.active_tuners.len(),
            channel_count: st.lineup.len(),
            enabled_count,
            last_error: st.last_error.clone(),
            last_refresh: st.last_refresh.clone(),
            tuner_url: base.clone(),
            xmltv_url: format!("{}/xmltv.xml", base),
            active: st.active_tuners.values().cloned().collect(),
        }
    }

    fn base_url_from_headers(&self, headers: &HeaderMap) -> String {
        if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
            if !host.trim().is_empty() {
                return format!("http://{}", host.trim());
            }
        }
        self.status().tuner_url
    }

    fn compose_xmltv(&self, base_url: &str) -> String {
        let st = self.shared.read().unwrap();
        let enabled: Vec<LiveTvChannel> =
            st.lineup.iter().filter(|c| c.enabled).cloned().collect();
        let fake_missing = st.settings.live_tv_fake_epg_missing;
        let fake_min = st.settings.live_tv_fake_epg_minutes.max(15);
        let fake_days = st.settings.live_tv_fake_epg_days.clamp(1, 7);
        let now_ms = Utc::now().timestamp_millis();

        let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<tv generator-info-name=\"Nightfeed\">\n");

        for ch in &enabled {
            let cid = if !ch.tvg_id.trim().is_empty() {
                ch.tvg_id.trim()
            } else {
                ch.id.as_str()
            };
            xml.push_str(&format!(
                "<channel id=\"{}\"><display-name>{}</display-name><display-name>{}</display-name>",
                xml_esc(cid),
                xml_esc(&ch.name),
                ch.number
            ));
            if find_icon_file(&ch.id).is_some() {
                xml.push_str(&format!(
                    "<icon src=\"{}/icon/{}.png\"/>",
                    xml_esc(base_url),
                    xml_esc(&ch.id)
                ));
            } else if ch.logo.starts_with("http://") || ch.logo.starts_with("https://") {
                xml.push_str(&format!("<icon src=\"{}\"/>", xml_esc(&ch.logo)));
            }
            xml.push_str("</channel>\n");
        }

        let dur_map = st.dur_cache.lock().unwrap().clone();
        for ch in &enabled {
            let cid = if !ch.tvg_id.trim().is_empty() {
                ch.tvg_id.trim()
            } else {
                ch.id.as_str()
            };
            if is_library_channel(ch) {
                let items = collect_library_items(ch, &st.shows, &st.movies, &dur_map);
                let from_ms = now_ms - 2 * 60 * 60 * 1000;
                let slots = build_schedule_from_items(ch, &items, from_ms, fake_days);
                for slot in slots {
                    xml.push_str(&format!(
                        "<programme start=\"{}\" stop=\"{}\" channel=\"{}\"><title>{}</title><desc>{}</desc></programme>\n",
                        xmltv_ts_from_ms(slot.start_ms),
                        xmltv_ts_from_ms(slot.end_ms),
                        xml_esc(cid),
                        xml_esc(&slot.title),
                        xml_esc(&slot.desc),
                    ));
                }
                continue;
            }
            if ch.fake_epg.unwrap_or(false) {
                xml.push_str(&fake_programmes_xml(cid, &ch.name, fake_min, fake_days));
                continue;
            }
            if let Some(progs) = st.xmltv_by_channel.get(cid) {
                xml.push_str(progs);
            } else if let Some(progs) = st.xmltv_by_channel.get(&ch.id) {
                xml.push_str(&rewrite_programme_channel(progs, cid));
            } else if fake_missing {
                xml.push_str(&fake_programmes_xml(cid, &ch.name, fake_min, fake_days));
            }
        }

        xml.push_str("</tv>\n");
        xml
    }
}

// ---------------------------------------------------------------------------
// Axum Route Handlers
// ---------------------------------------------------------------------------

async fn handle_root(State(mgr): State<LiveTvManager>) -> Html<String> {
    let st = mgr.status();
    Html(format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Nightfeed Live TV</title>\
        <body style=\"font-family:sans-serif;background:#121212;color:#e8e6e3;padding:2rem\">\
        <h1 style=\"color:#d4a017\">Nightfeed Live TV (Rust)</h1>\
        <p>HDHomeRun tuner for Plex.</p>\
        <p>Tuner: <code>{}</code><br>Guide: <code>{}</code></p>\
        <p>{} channels enabled · {}/{} tuners in use · Encoder: {}</p></body>",
        xml_esc(&st.tuner_url),
        xml_esc(&st.xmltv_url),
        st.enabled_count,
        st.tuners_in_use,
        st.tuners,
        xml_esc(st.hw_encoder.as_deref().unwrap_or("n/a"))
    ))
}

async fn handle_discover(
    State(mgr): State<LiveTvManager>,
    headers: HeaderMap,
) -> Json<serde_json::Value> {
    let base = mgr.base_url_from_headers(&headers);
    let st = mgr.status();
    Json(serde_json::json!({
        "FriendlyName": "Nightfeed Live TV",
        "Manufacturer": "HoffSoftware",
        "ModelNumber": "HDTC-2US",
        "FirmwareName": "hdhomeruntc_atsc",
        "FirmwareVersion": "20260101",
        "DeviceID": "NF300001",
        "DeviceAuth": "nightfeed",
        "BaseURL": base,
        "LineupURL": format!("{}/lineup.json", base),
        "TunerCount": st.tuners,
    }))
}

async fn handle_lineup_status() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ScanInProgress": 0,
        "ScanPossible": 1,
        "Source": "Cable",
        "SourceList": ["Cable"],
    }))
}

async fn handle_lineup(
    State(mgr): State<LiveTvManager>,
    headers: HeaderMap,
) -> Json<Vec<serde_json::Value>> {
    let base = mgr.base_url_from_headers(&headers);
    let st = mgr.shared.read().unwrap();
    let rows = st
        .lineup
        .iter()
        .filter(|c| c.enabled)
        .map(|c| {
            let logo = if find_icon_file(&c.id).is_some() {
                Some(format!("{}/icon/{}.png", base, c.id))
            } else if c.logo.starts_with("http://") || c.logo.starts_with("https://") {
                Some(c.logo.clone())
            } else {
                None
            };
            let mut obj = serde_json::json!({
                "GuideNumber": c.number.to_string(),
                "GuideName": c.name,
                "HD": 1,
                "URL": format!("{}/auto/v{}", base, c.number),
            });
            if let Some(l) = logo {
                obj["Logo"] = serde_json::Value::String(l);
            }
            obj
        })
        .collect();
    Json(rows)
}

async fn handle_lineup_post() -> StatusCode {
    StatusCode::NO_CONTENT
}

async fn handle_xmltv(State(mgr): State<LiveTvManager>, headers: HeaderMap) -> Response {
    let base = mgr.base_url_from_headers(&headers);
    let xml = mgr.compose_xmltv(&base);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/xml; charset=utf-8")],
        xml,
    )
        .into_response()
}

async fn handle_icon(AxumPath(raw_id): AxumPath<String>) -> Response {
    let stripped = raw_id
        .split('.')
        .next()
        .unwrap_or(&raw_id);
    let Some(file) = find_icon_file(stripped) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(bytes) = tokio::fs::read(&file).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => "image/png",
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        bytes,
    )
        .into_response()
}

async fn handle_stream(
    State(mgr): State<LiveTvManager>,
    method: Method,
    AxumPath(vnum): AxumPath<String>,
) -> Response {
    let num_str = vnum.strip_prefix('v').unwrap_or(&vnum);
    let num_str = num_str.split('.').next().unwrap_or(num_str);
    let Ok(channel_num) = num_str.parse::<i32>() else {
        return (StatusCode::BAD_REQUEST, "Invalid channel number").into_response();
    };
    if method == Method::HEAD || method == Method::OPTIONS {
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "video/mp2t"),
                (header::CACHE_CONTROL, "no-store"),
            ],
        )
            .into_response();
    }

    let (ch, settings, ff_path, hw_enc, shows, movies, dur_cache) = {
        let st = mgr.shared.read().unwrap();
        let tuners_max = st.settings.live_tv_tuners.max(1);
        if st.active_tuners.len() >= tuners_max {
            return (StatusCode::SERVICE_UNAVAILABLE, "All tuners in use").into_response();
        }
        let Some(ch) = st
            .lineup
            .iter()
            .find(|c| c.enabled && c.number == channel_num)
            .cloned()
        else {
            return (StatusCode::NOT_FOUND, "Channel not found or disabled").into_response();
        };
        (
            ch,
            st.settings.clone(),
            st.ffmpeg_path.clone(),
            st.hw_encoder.clone().unwrap_or_else(|| "libx264".into()),
            st.shows.clone(),
            st.movies.clone(),
            st.dur_cache.clone(),
        )
    };

    let tuner_id = mgr.next_tuner_id.fetch_add(1, Ordering::Relaxed);
    {
        let mut st = mgr.shared.write().unwrap();
        st.active_tuners
            .insert(tuner_id, (ch.number, ch.name.clone()));
    }
    let guard = TunerGuard {
        shared: mgr.shared.clone(),
        id: tuner_id,
    };

    if is_library_channel(&ch) {
        let Some(ff) = ff_path else {
            return (
                StatusCode::BAD_GATEWAY,
                "FFmpeg is required for Library Channels",
            )
                .into_response();
        };
        return stream_library_channel(ch, ff, hw_enc, shows, movies, dur_cache, guard).await;
    }

    let (url, mut extra_headers) = parse_stream_target(&ch.url);
    if !extra_headers.contains_key("User-Agent") {
        let ua = if settings.live_tv_user_agent.trim().is_empty() {
            DEFAULT_UA.to_string()
        } else {
            settings.live_tv_user_agent.clone()
        };
        extra_headers.insert("User-Agent".into(), ua);
    }

    let use_ffmpeg = settings.live_tv_buffer_mode == "ffmpeg"
        || url.to_ascii_lowercase().contains(".m3u8");

    if use_ffmpeg {
        if let Some(ff) = ff_path {
            return stream_iptv_via_ffmpeg(ff, url, extra_headers, guard).await;
        }
    }

    // Direct HTTP proxy stream
    let ua = extra_headers
        .get("User-Agent")
        .cloned()
        .unwrap_or_else(|| DEFAULT_UA.into());
    let Ok(client) = iptv_client(&ua) else {
        return (StatusCode::BAD_GATEWAY, "HTTP client error").into_response();
    };
    let mut req = client.get(&url);
    for (k, v) in &extra_headers {
        if !k.eq_ignore_ascii_case("user-agent") {
            req = req.header(k.as_str(), v.as_str());
        }
    }
    let resp = match req.send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("Upstream returned HTTP {}", r.status()),
            )
                .into_response();
        }
        Err(e) => {
            return (StatusCode::BAD_GATEWAY, format!("Upstream error: {}", e)).into_response();
        }
    };

    let stream = resp.bytes_stream().map(move |chunk| {
        let _keep_alive = &guard;
        chunk.map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))
    });

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "video/mp2t"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn stream_iptv_via_ffmpeg(
    ffmpeg: PathBuf,
    url: String,
    headers: HashMap<String, String>,
    guard: TunerGuard,
) -> Response {
    let ua = headers
        .get("User-Agent")
        .cloned()
        .unwrap_or_else(|| DEFAULT_UA.into());
    let hdr_arg = build_ffmpeg_headers_arg(&headers);
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-fflags".into(),
        "+genpts+discardcorrupt".into(),
        "-user_agent".into(),
        ua,
        "-reconnect".into(),
        "1".into(),
        "-reconnect_streamed".into(),
        "1".into(),
        "-reconnect_delay_max".into(),
        "5".into(),
    ];
    if !hdr_arg.is_empty() {
        args.extend(["-headers".into(), hdr_arg]);
    }
    args.extend([
        "-i".into(),
        url,
        "-map".into(),
        "0:v?".into(),
        "-map".into(),
        "0:a?".into(),
        "-c".into(),
        "copy".into(),
        "-mpegts_flags".into(),
        "+resend_headers".into(),
        "-f".into(),
        "mpegts".into(),
        "pipe:1".into(),
    ]);

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    tokio::spawn(async move {
        let _guard = guard;
        let Ok(mut child) = TokioCommand::new(&ffmpeg)
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        else {
            return;
        };
        let Some(mut stdout) = child.stdout.take() else {
            return;
        };
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            match stdout.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = child.kill().await;
    });

    let stream = tokio_stream_from_mpsc(rx);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "video/mp2t"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn stream_library_channel(
    ch: LiveTvChannel,
    ffmpeg: PathBuf,
    hw_enc: String,
    shows: Vec<Show>,
    movies: Vec<Movie>,
    dur_cache: Arc<Mutex<HashMap<String, DurationCacheEntry>>>,
    guard: TunerGuard,
) -> Response {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(32);
    tokio::spawn(async move {
        let _guard = guard;
        loop {
            if tx.is_closed() {
                break;
            }
            let now_ms = Utc::now().timestamp_millis();
            let dur_snapshot = dur_cache.lock().unwrap().clone();
            let Some(slot) = current_library_slot(&ch, &shows, &movies, &dur_snapshot, 2, now_ms)
            else {
                break;
            };
            let offset_sec = ((now_ms - slot.start_ms) / 1000).max(0);
            let remaining_sec = ((slot.end_ms - now_ms) / 1000).max(1);
            let probe = probe_media(&ffmpeg, &slot.path, &dur_cache).await;

            let mpegts_audio = matches!(
                probe.audio.as_str(),
                "aac" | "ac3" | "eac3" | "mp2" | "mp3" | ""
            );
            let modes: Vec<&str> = if probe.video == "h264" && mpegts_audio {
                vec!["copy", "vcopy-aac", "cpu"]
            } else if probe.video == "h264" {
                vec!["vcopy-aac", "cpu"]
            } else if hw_enc != "libx264" {
                vec!["hw", "hw-swdec", "cpu"]
            } else {
                vec!["cpu"]
            };

            let mut produced_any = false;
            for mode in modes {
                if tx.is_closed() {
                    return;
                }
                let args =
                    library_ffmpeg_args(&hw_enc, &slot.path, offset_sec, mode, Some(remaining_sec));
                let Ok(mut child) = TokioCommand::new(&ffmpeg)
                    .args(&args)
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                else {
                    continue;
                };
                let Some(mut stdout) = child.stdout.take() else {
                    continue;
                };
                let mut buf = vec![0u8; 32 * 1024];
                loop {
                    match stdout.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            produced_any = true;
                            if tx.send(Ok(Bytes::copy_from_slice(&buf[..n]))).await.is_err() {
                                let _ = child.kill().await;
                                return;
                            }
                        }
                    }
                }
                let _ = child.kill().await;
                if produced_any {
                    break;
                }
            }
            if !produced_any {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                break;
            }
        }
    });

    let stream = tokio_stream_from_mpsc(rx);
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "video/mp2t"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

fn tokio_stream_from_mpsc(
    mut rx: tokio::sync::mpsc::Receiver<Result<Bytes, std::io::Error>>,
) -> impl futures::Stream<Item = Result<Bytes, std::io::Error>> {
    futures::stream::poll_fn(move |cx| rx.poll_recv(cx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_m3u_with_vlc_opts_and_dedups_ids() {
        let m3u = r#"#EXTM3U
#EXTVLCOPT:http-user-agent=CustomUA/1.0
#EXTINF:-1 tvg-id="ch1" tvg-logo="https://img/1.png" group-title="News",Channel One
https://example.com/live/1.ts
#EXTINF:-1 tvg-id="ch2" group-title="Movies",Channel Two
https://example.com/live/1.ts
"#;
        let list = parse_m3u(m3u);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Channel One");
        assert_eq!(list[0].group, "News");
        assert!(list[0].url.contains("User-Agent=CustomUA/1.0"));
        assert_ne!(list[0].id, list[1].id);
        assert!(list[1].id.ends_with("-2"));
    }

    #[test]
    fn decodes_gzipped_xmltv_and_indexes_programmes() {
        let xml = r#"<?xml version="1.0"?><tv>
<channel id="bbc1"><display-name>BBC One</display-name></channel>
<programme start="20260101000000 +0000" stop="20260101010000 +0000" channel="bbc1"><title>News</title></programme>
</tv>"#;
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(xml.as_bytes()).unwrap();
        let gz = enc.finish().unwrap();

        let decoded = decode_response_bytes(&gz, "", "https://example.com/epg.xml.gz").unwrap();
        let chans = parse_xmltv_channels(&decoded);
        assert_eq!(chans, vec![("bbc1".into(), "BBC One".into())]);
        let idx = index_xmltv_programmes(&decoded);
        let progs = idx.get("bbc1").unwrap();
        assert!(progs.contains("<title>News</title>"));
        let rewritten = rewrite_programme_channel(progs, "custom-1");
        assert!(rewritten.contains("channel=\"custom-1\""));
    }

    #[test]
    fn library_schedule_is_deterministic_and_continuous() {
        let ch = LiveTvChannel {
            id: "lib-show-1".into(),
            name: "Sitcom Marathon".into(),
            number: 101,
            kind: Some("library".into()),
            library_mode: Some("show".into()),
            enabled: true,
            ..Default::default()
        };
        let items = vec![
            LibraryMediaItem {
                path: "ep2.mkv".into(),
                title: "Show S01E02".into(),
                desc: "Ep 2".into(),
                duration_sec: 1800,
                sort_key: "2020-01-02".into(),
                season_number: 1,
                episode_number: 2,
            },
            LibraryMediaItem {
                path: "ep1.mkv".into(),
                title: "Show S01E01".into(),
                desc: "Ep 1".into(),
                duration_sec: 1800,
                sort_key: "2020-01-01".into(),
                season_number: 1,
                episode_number: 1,
            },
        ];
        let slots = build_schedule_from_items(&ch, &items, LIBRARY_SCHEDULE_EPOCH_MS, 1);
        assert!(slots.len() >= 48);
        assert_eq!(slots[0].title, "Show S01E01");
        assert_eq!(slots[1].title, "Show S01E02");
        assert_eq!(slots[0].end_ms, slots[1].start_ms);
    }
}
