use crate::live_tv::{detect_ffmpeg, resolve_ffprobe};
use crate::nfo;
use crate::search::{
    check_metadata_quality, detect_resolution, extract_info_hash, meets_min_resolution,
    title_matches_episode,
};
use crate::store::{
    append_log, resolve_episode_save_dir, resolve_movie_save_dir, sanitize_name,
    sanitize_name_compact,
};
use crate::types::{AppSettings, DownloadItem, Movie, QualityRules, Show, TorrentCandidate};
use anyhow::Result;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ConnectionOptions, ListenerMode,
    ListenerOptions, ManagedTorrent, PeerConnectionOptions, Session, SessionOptions,
};
use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::mpsc;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const VALID_VIDEO_EXTS: &[&str] = &["mkv", "mp4", "avi", "m4v", "wmv", "ts", "mov", "webm"];
const BAD_EXTS: &[&str] = &["exe", "msi", "bat", "cmd", "scr", "com", "vbs", "ps1", "lnk"];
const STUCK_NO_PROGRESS_SECS: u64 = 60 * 60; // 60 minutes without >= 1 KiB progress -> abandon & try next
const STATS_LOG_INTERVAL_SECS: u64 = 15;
const MIB_TO_BYTES: f64 = 1024.0 * 1024.0;

/// librqbit's `Speed::mbps` is actually MiB/s (`Speed::as_bytes()` multiplies by `1024 * 1024`),
/// NOT megabits/s. Convert to bytes/sec for Nightfeed's UI and logs.
fn rqbit_mbps_to_bps(mbps: f64) -> f64 {
    if mbps.is_finite() && mbps > 0.0 {
        mbps * MIB_TO_BYTES
    } else {
        0.0
    }
}

#[derive(Debug, Clone)]
pub enum DownloadTarget {
    Episode {
        show: Show,
        season: i32,
        episode: i32,
        episode_title: String,
        library_root: String,
    },
    Movie {
        movie: Movie,
        movie_root: String,
    },
}

#[derive(Debug, Clone)]
pub struct StartDownloadRequest {
    pub magnet: String,
    pub target: DownloadTarget,
    pub quality: QualityRules,
    pub candidates: Vec<TorrentCandidate>,
    pub tried_hashes: Vec<String>,
    /// Optional existing staging folder to reuse when resuming a persisted download after restart.
    pub resume_work_dir: Option<PathBuf>,
    /// Optional raw `.torrent` bytes when added from a local `.torrent` file.
    pub torrent_bytes: Option<Vec<u8>>,
    /// Optional path to delete after completion when added from a local `.torrent` file.
    pub source_torrent_file: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    Updated(Vec<DownloadItem>),
    Completed {
        item: DownloadItem,
        dest_path: String,
        probed_resolution: Option<String>,
    },
    Rejected {
        item: DownloadItem,
        reason: String,
        candidates: Vec<TorrentCandidate>,
        tried_hashes: Vec<String>,
        target: DownloadTarget,
        quality: QualityRules,
        /// False when the failure was caused by a broken/stale VPN tunnel rather than a bad
        /// torrent — callers must NOT permanently blacklist the info_hash or cascade retries.
        burn_hash: bool,
    },
    /// Emitted when a live VPN egress check fails during a download/metadata timeout so the
    /// app can refresh the split-tunnel route / soft-restart OpenVPN and retry shortly after.
    VpnEgressFailed {
        bind: String,
        reason: String,
    },
}

const MAX_CONCURRENT_DOWNLOADS: usize = 3;

/// Pure helper for stall tracking so we never poison `last_progress_bytes` during
/// `state=initializing` (when librqbit reports disk hash-check bytes up to 100% before
/// dropping back to the real resumed byte count in `state=live`).
/// Returns `true` if the job should be considered stalled and auto-abandoned.
fn update_stall_tracker(
    is_live: bool,
    manual_override: bool,
    progress_bytes: u64,
    fetched_bytes: u64,
    last_progress_bytes: &mut u64,
    last_fetched_bytes: &mut u64,
    last_progress_at: &mut Instant,
    now: Instant,
) -> bool {
    if !is_live {
        // Still hash-checking existing files or initializing — never latch progress high-water
        // marks and never accrue stall time.
        *last_progress_at = now;
        return false;
    }
    if progress_bytes < *last_progress_bytes {
        // Re-sync downward if a recheck or state transition lowered verified bytes.
        *last_progress_bytes = progress_bytes;
        *last_progress_at = now;
    } else if progress_bytes >= last_progress_bytes.saturating_add(1024) {
        *last_progress_bytes = progress_bytes;
        *last_progress_at = now;
    }
    if fetched_bytes < *last_fetched_bytes {
        *last_fetched_bytes = fetched_bytes;
    } else if fetched_bytes >= last_fetched_bytes.saturating_add(16 * 1024) {
        *last_fetched_bytes = fetched_bytes;
        *last_progress_at = now;
    }
    if manual_override {
        return false;
    }
    now.saturating_duration_since(*last_progress_at).as_secs() >= STUCK_NO_PROGRESS_SECS
}

struct ActiveJob {
    item: DownloadItem,
    rqbit_id: Option<usize>,
    handle: Option<Arc<ManagedTorrent>>,
    permit: Option<tokio::sync::OwnedSemaphorePermit>,
    target: DownloadTarget,
    quality: QualityRules,
    settings: AppSettings,
    candidates: Vec<TorrentCandidate>,
    work_dir: PathBuf,
    selected_file_idx: Option<usize>,
    selected_file_rel: Option<String>,
    cached_torrent_bytes: Option<Vec<u8>>,
    source_torrent_file: Option<PathBuf>,
    last_progress_bytes: u64,
    last_fetched_bytes: u64,
    last_progress_at: Instant,
    started_at: Instant,
    last_stats_log: Instant,
}

struct SessionState {
    session: Option<Arc<Session>>,
    bound_device: Option<String>,
    /// Result of the last VPN egress probe (Ok(public_ip) / Err(reason)).
    egress: Option<std::result::Result<String, String>>,
    last_egress_probe_at: Option<Instant>,
}

/// Same extra public trackers Nightfeed Electron appends to every magnet (minus wss://,
/// which librqbit does not speak). Greatly improves peer discovery when DHT is slow over VPN.
const DEFAULT_TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker.openbittorrent.com:6969/announce",
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://tracker.moeking.me:6969/announce",
    "udp://tracker.dler.org:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker1.bt.moack.co.kr:80/announce",
    "udp://tracker.theoks.net:6969/announce",
    "udp://open.demonii.com:1337/announce",
    "http://tracker.opentrackr.org:1337/announce",
];

fn default_trackers() -> std::collections::HashSet<reqwest::Url> {
    DEFAULT_TRACKERS
        .iter()
        .filter_map(|t| reqwest::Url::parse(t).ok())
        .collect()
}

/// Opens a TCP connection exactly the way librqbit's peer sockets do (Windows
/// local VPN IP bind + `IP_UNICAST_IF`) and checks reachability + public IP.
/// Logs detailed diagnostics without hard-blocking torrent peer connections.
pub async fn probe_bound_egress(bind: &str) -> std::result::Result<String, String> {
    use librqbit_dualstack_sockets::{tcp_connect, BindDevice, ConnectOpts};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let bd = BindDevice::new_from_name(bind).map_err(|e| format!("adapter lookup failed: {e}"))?;
    append_log(
        "download",
        &format!(
            "VPN bind device resolved: index={} name=\"{}\" ipv4={:?}",
            bd.index(),
            bd.name(),
            bd.ipv4()
        ),
    );

    // Try public-IP endpoints first, then raw 1.1.1.1:80 (no DNS, never rate-limits VPNs).
    let targets: &[(&str, &str, bool)] = &[
        ("checkip.amazonaws.com:80", "checkip.amazonaws.com", true),
        ("api.ipify.org:80", "api.ipify.org", true),
        ("1.1.1.1:80", "1.1.1.1", false),
    ];

    let mut last_err = String::from("no targets tried");
    for &(host_port, host_hdr, expect_ip) in targets {
        let addr = match tokio::net::lookup_host(host_port).await {
            Ok(mut it) => match it.find(|a| a.is_ipv4()) {
                Some(a) => a,
                None => {
                    last_err = format!("DNS returned no IPv4 for {host_hdr}");
                    continue;
                }
            },
            Err(e) => {
                last_err = format!("DNS failed for {host_hdr}: {e}");
                continue;
            }
        };
        match tokio::time::timeout(
            Duration::from_secs(6),
            tcp_connect(
                addr,
                ConnectOpts {
                    source_port: None,
                    bind_device: Some(&bd),
                },
            ),
        )
        .await
        {
            Ok(Ok(mut stream)) => {
                let local = stream.local_addr().map(|a| a.to_string()).unwrap_or_default();
                let req = format!(
                    "GET / HTTP/1.1\r\nHost: {host_hdr}\r\nUser-Agent: Nightfeed\r\nConnection: close\r\n\r\n"
                );
                if stream.write_all(req.as_bytes()).await.is_ok() {
                    let mut buf = Vec::new();
                    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut buf)).await;
                    let text = String::from_utf8_lossy(&buf);
                    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").trim().to_string();
                    if expect_ip && body.parse::<std::net::Ipv4Addr>().is_ok() {
                        return Ok(format!("{body} via {host_hdr} (local {local})"));
                    }
                    if !expect_ip && !text.is_empty() {
                        return Ok(format!("reachable via {host_hdr} (local {local})"));
                    }
                }
                return Ok(format!("TCP connected to {host_hdr} (local {local})"));
            }
            Ok(Err(e)) => {
                let src = std::error::Error::source(&e)
                    .map(|s| format!(": {s}"))
                    .unwrap_or_default();
                last_err = format!("{host_hdr}: {e}{src}");
            }
            Err(_) => {
                last_err = format!("{host_hdr}: TCP connect timed out");
            }
        }
    }

    // Extra diagnostic: test IP_UNICAST_IF with 0.0.0.0:0 (no explicit local IP bind) on 1.1.1.1:80
    #[cfg(windows)]
    {
        let raw_diag = probe_unicast_if_only(&bd).await;
        append_log("download", &format!("VPN diagnostic (IP_UNICAST_IF without local IP bind): {raw_diag}"));
    }

    Err(format!(
        "TCP connect through VPN adapter failed ({last_err})"
    ))
}

#[cfg(windows)]
async fn probe_unicast_if_only(bd: &librqbit_dualstack_sockets::BindDevice) -> String {
    let target: std::net::SocketAddr = "1.1.1.1:80".parse().unwrap();
    match tokio::time::timeout(
        Duration::from_secs(5),
        librqbit_dualstack_sockets::tcp_connect_unicast_if_only(target, bd),
    )
    .await
    {
        Ok(Ok(stream)) => {
            let local = stream.local_addr().map(|a| a.to_string()).unwrap_or_default();
            format!("CONNECTED local={local}")
        }
        Ok(Err(e)) => {
            let src = std::error::Error::source(&e)
                .map(|s| format!(": {s}"))
                .unwrap_or_default();
            format!("connect err: {e}{src}")
        }
        Err(_) => "timed out".into(),
    }
}

static NEXT_JOB_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_job_id_suffix() -> String {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let seq = NEXT_JOB_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}", now_ms, seq)
}

#[derive(Clone)]
pub struct TorrentEngine {
    rt: Handle,
    jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
    session_state: Arc<Mutex<SessionState>>,
    session_init_lock: Arc<tokio::sync::Mutex<()>>,
    rebind_lock: Arc<tokio::sync::Mutex<()>>,
    egress_probe_lock: Arc<tokio::sync::Mutex<()>>,
    download_slots: Arc<tokio::sync::Semaphore>,
    ev_tx: mpsc::UnboundedSender<EngineEvent>,
}

fn is_valid_video(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| VALID_VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_bad_exec(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| BAD_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

fn is_sample(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("sample") || lower.contains("trailer")
}

fn build_dest_path(
    target: &DownloadTarget,
    settings: &AppSettings,
    ext: &str,
    resolution: Option<&str>,
) -> PathBuf {
    match target {
        DownloadTarget::Episode {
            show,
            season,
            episode,
            episode_title,
            library_root,
        } => {
            let (_show_dir, season_dir) =
                resolve_episode_save_dir(show, settings, *season, library_root);
            let show_clean = sanitize_name_compact(&show.name);
            let ep_clean = sanitize_name_compact(episode_title);
            let filename = if ep_clean.is_empty() || ep_clean == "Untitled" {
                format!("{} - S{:02}E{:02}.{}", show_clean, season, episode, ext)
            } else {
                format!(
                    "{} - S{:02}E{:02} - {}.{}",
                    show_clean, season, episode, ep_clean, ext
                )
            };
            season_dir.join(filename)
        }
        DownloadTarget::Movie { movie, movie_root } => {
            let movie_dir = resolve_movie_save_dir(movie, settings, movie_root);
            let clean = sanitize_name_compact(&movie.title);
            let base = match movie.release_year {
                Some(y) if y > 1800 => format!("{} ({})", clean, y),
                _ => clean,
            };
            // Include resolution suffix on movie files (Plex/Kodi multi-version naming) so
            // multiple qualities (e.g. 1080p and 2160p/4K) coexist cleanly in the same folder.
            let filename = match resolution.map(str::trim).filter(|r| !r.is_empty()) {
                Some(res) => format!("{} - {}.{}", base, res, ext),
                None => format!("{}.{}", base, ext),
            };
            movie_dir.join(filename)
        }
    }
}

/// Classify video resolution from pixel dimensions, accounting for widescreen
/// letterbox-cropped releases (e.g. 1920x800 cinemascope = 1080p, 3840x1600 = 2160p).
fn classify_video_dimensions(width: u32, height: u32) -> Option<String> {
    if width >= 3400 || height >= 1600 {
        Some("2160p".into())
    } else if width >= 1700 || height >= 900 {
        Some("1080p".into())
    } else if width >= 1100 || height >= 650 {
        Some("720p".into())
    } else if height > 0 {
        Some(format!("{}p", height))
    } else {
        None
    }
}

/// Remove a staging `work_dir` reliably on Windows by retrying briefly while librqbit or
/// Windows Defender finishes releasing file handles.
fn remove_work_dir_with_retry(work_dir: &Path) {
    if !work_dir.exists() {
        return;
    }
    const BACKOFF_MS: &[u64] = &[150, 300, 500, 1000, 1500, 2000];
    let mut last_err: Option<std::io::Error> = None;
    for (attempt, &delay_ms) in std::iter::once(&0u64).chain(BACKOFF_MS.iter()).enumerate() {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        if !work_dir.exists() {
            return;
        }
        match fs::remove_dir_all(work_dir) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => last_err = Some(e),
        }
    }
    if let Some(err) = last_err {
        append_log(
            "download",
            &format!(
                "Could not remove staging folder {} yet (will retry on next sweep): {}",
                work_dir.display(),
                err
            ),
        );
    }
}

fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(meta) = ent.metadata() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

fn normalize_dir_key(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Look for an existing unclaimed `nf-*` staging directory in `process_folder` that already
/// contains a non-empty partial file matching `best_rel` so re-adding a magnet automatically
/// resumes from existing partial data on disk instead of starting over at 0%.
fn find_existing_partial_work_dir(
    process_folder: &str,
    best_rel: &str,
    protected_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if best_rel.trim().is_empty() {
        return None;
    }
    let protected: std::collections::HashSet<String> = protected_dirs
        .iter()
        .map(|p| normalize_dir_key(p))
        .collect();

    let mut roots: Vec<PathBuf> = Vec::new();
    let trimmed = process_folder.trim();
    if !trimmed.is_empty() {
        roots.push(PathBuf::from(trimmed));
    }
    let default_tmp = std::env::temp_dir().join("nightfeed-rs-downloads");
    if !roots
        .iter()
        .any(|r| normalize_dir_key(r) == normalize_dir_key(&default_tmp))
    {
        roots.push(default_tmp);
    }

    let mut best: Option<(u64, std::time::SystemTime, PathBuf)> = None;
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for ent in entries.flatten() {
            let dir = ent.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().starts_with("nf-") {
                continue;
            }
            if protected.contains(&normalize_dir_key(&dir)) {
                continue;
            }
            let candidate = dir.join(best_rel);
            if let Ok(meta) = fs::metadata(&candidate) {
                if meta.is_file() && meta.len() > 0 {
                    let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                    let better = match &best {
                        None => true,
                        Some((sz, mt, _)) => meta.len() > *sz || (meta.len() == *sz && mtime > *mt),
                    };
                    if better {
                        best = Some((meta.len(), mtime, dir));
                    }
                }
            }
        }
    }
    best.map(|(_, _, p)| p)
}

/// Sweep orphaned `nf-*` staging directories in `process_folder` (and the default temp staging
/// dir) that do not belong to any active or persisted download. Never touches folders without
/// the `nf-` prefix.
pub fn cleanup_orphaned_work_dirs(
    process_folder: &str,
    protected_dirs: &[PathBuf],
) -> (usize, u64) {
    let protected: std::collections::HashSet<String> = protected_dirs
        .iter()
        .map(|p| normalize_dir_key(p))
        .collect();

    let mut roots: Vec<PathBuf> = Vec::new();
    let trimmed = process_folder.trim();
    if !trimmed.is_empty() {
        roots.push(PathBuf::from(trimmed));
    }
    let default_tmp = std::env::temp_dir().join("nightfeed-rs-downloads");
    if !roots
        .iter()
        .any(|r| normalize_dir_key(r) == normalize_dir_key(&default_tmp))
    {
        roots.push(default_tmp);
    }

    let mut removed = 0usize;
    let mut freed_bytes = 0u64;
    for root in roots {
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        for ent in entries.flatten() {
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().starts_with("nf-") {
                continue;
            }
            if protected.contains(&normalize_dir_key(&path)) {
                continue;
            }
            let sz = dir_size_bytes(&path);
            if fs::remove_dir_all(&path).is_ok() {
                removed += 1;
                freed_bytes = freed_bytes.saturating_add(sz);
            }
        }
    }

    if removed > 0 {
        append_log(
            "download",
            &format!(
                "Cleaned up {} orphaned staging folder(s) (freed {:.1} MB)",
                removed,
                freed_bytes as f64 / MIB_TO_BYTES
            ),
        );
    }
    (removed, freed_bytes)
}

/// Remove any older sibling video file replaced by `new_dest`:
/// - Episodes: removes older sibling files for the same `SxxExx` (different extension/title).
/// - Movies: allows multiple resolutions (e.g. `1080p` and `2160p`/4K) to coexist side-by-side,
///   so only removes an older sibling movie file if it has the *same* explicit resolution tag.
fn remove_replaced_sibling_videos(
    target: &DownloadTarget,
    new_dest: &Path,
    new_resolution: Option<&str>,
) {
    let Some(parent) = new_dest.parent() else {
        return;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let new_lower = new_dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ep_tag = match target {
        DownloadTarget::Episode {
            season, episode, ..
        } => Some(format!("s{:02}e{:02}", season, episode)),
        DownloadTarget::Movie { .. } => None,
    };
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if lower == new_lower || lower.starts_with(".nf-") || !is_valid_video(fname) {
            continue;
        }
        let matches = match &ep_tag {
            Some(tag) => lower.contains(tag),
            None => match new_resolution {
                Some(res) => detect_resolution(fname).as_deref() == Some(res),
                None => false,
            },
        };
        if matches {
            if fs::remove_file(&p).is_ok() {
                append_log(
                    "download",
                    &format!("Overwrote previous library file: {}", p.display()),
                );
            }
        }
    }
}

/// Probe real video dimensions via `ffprobe`, falling back to filename resolution detection
/// if `ffprobe` is unavailable.
fn probe_video_resolution(video_path: &Path, settings: &AppSettings) -> Option<String> {
    if let Some(ffprobe) =
        detect_ffmpeg(&settings.live_tv_ffmpeg_path).and_then(|f| resolve_ffprobe(&f))
    {
        let mut cmd = std::process::Command::new(&ffprobe);
        cmd.args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0:s=x",
        ])
        .arg(video_path);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                if let Some(line) = text.lines().map(str::trim).find(|l| l.contains('x')) {
                    let mut parts = line.split('x');
                    let w = parts
                        .next()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                        .unwrap_or(0);
                    let h = parts
                        .next()
                        .and_then(|s| s.trim().parse::<u32>().ok())
                        .unwrap_or(0);
                    if let Some(res) = classify_video_dimensions(w, h) {
                        return Some(res);
                    }
                }
            }
        }
    }
    video_path
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(detect_resolution)
}

/// Atomic safe file placement (mirrors Electron's `moveFileAsync`):
/// when upgrading/replacing an existing file, stages `.nf-new-*`, backs up existing `.nf-bak-*`,
/// swaps into place, and restores backup if the final rename fails.
fn move_file_cross_device(src: &Path, dest: &Path) -> Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Invalid destination path"))?;
    fs::create_dir_all(parent)?;

    if !dest.exists() {
        if fs::rename(src, dest).is_ok() {
            return Ok(());
        }
        let tmp_name = format!(
            ".nf-new-{}-{}",
            chrono::Utc::now().timestamp_millis(),
            dest.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("video")
        );
        let tmp_dest = parent.join(tmp_name);
        fs::copy(src, &tmp_dest)?;
        if let Err(e) = fs::rename(&tmp_dest, dest) {
            let _ = fs::remove_file(&tmp_dest);
            return Err(e.into());
        }
        let _ = fs::remove_file(src);
        return Ok(());
    }

    // Safe atomic replacement of an existing library file (e.g. quality upgrade)
    let stamp = chrono::Utc::now().timestamp_millis();
    let fname = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("video");
    let staged_new = parent.join(format!(".nf-new-{}-{}", stamp, fname));
    let backup_old = parent.join(format!(".nf-bak-{}-{}", stamp, fname));

    if fs::rename(src, &staged_new).is_err() {
        fs::copy(src, &staged_new)?;
        let _ = fs::remove_file(src);
    }

    if let Err(e) = fs::rename(dest, &backup_old) {
        let _ = fs::remove_file(&staged_new);
        return Err(e.into());
    }

    if let Err(e) = fs::rename(&staged_new, dest) {
        let _ = fs::rename(&backup_old, dest);
        let _ = fs::remove_file(&staged_new);
        return Err(e.into());
    }

    let _ = fs::remove_file(&backup_old);
    Ok(())
}

impl TorrentEngine {
    pub fn new(rt: Handle, ev_tx: mpsc::UnboundedSender<EngineEvent>) -> Self {
        let engine = Self {
            rt: rt.clone(),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            session_state: Arc::new(Mutex::new(SessionState {
                session: None,
                bound_device: None,
                egress: None,
                last_egress_probe_at: None,
            })),
            session_init_lock: Arc::new(tokio::sync::Mutex::new(())),
            rebind_lock: Arc::new(tokio::sync::Mutex::new(())),
            egress_probe_lock: Arc::new(tokio::sync::Mutex::new(())),
            download_slots: Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_DOWNLOADS)),
            ev_tx,
        };
        engine.start_stats_loop();
        engine
    }

    fn emit_snapshot(&self) {
        let list: Vec<DownloadItem> = self
            .jobs
            .lock()
            .unwrap()
            .values()
            .map(|j| j.item.clone())
            .collect();
        let _ = self.ev_tx.send(EngineEvent::Updated(list));
    }

    /// Drop and cleanly stop the cached `librqbit` session (for example after a failed live
    /// VPN egress probe) so the next download builds fresh sockets bound to the active VPN.
    pub fn invalidate_session(&self, reason: &str) {
        let old = {
            let mut g = self.session_state.lock().unwrap();
            let prev = g.session.take();
            g.bound_device = None;
            g.egress = None;
            g.last_egress_probe_at = None;
            prev
        };
        if let Some(sess) = old {
            append_log("download", &format!("Resetting librqbit session ({})", reason));
            self.rt.spawn(async move {
                sess.stop().await;
            });
        }
    }

    /// Gracefully rebuild the `librqbit` session on a new/refreshed VPN IP and seamlessly
    /// re-attach every active or paused download so in-flight transfers automatically resume
    /// where they left off after an internet drop / OpenVPN soft-reconnect.
    pub fn rebind_session(
        &self,
        settings: AppSettings,
        new_bind_device: Option<String>,
        reason: &str,
    ) {
        let engine = self.clone();
        let reason_s = reason.to_string();
        self.rt.spawn(async move {
            let _rebind_guard = engine.rebind_lock.lock().await;

            // Give NightfeedSplitTunnel a brief moment to finish applying the new TAP default route
            // before opening bound sockets and re-attaching active downloads.
            if new_bind_device.is_some() {
                tokio::time::sleep(Duration::from_secs(2)).await;
            }

            struct RebindSpec {
                id: String,
                name: String,
                magnet: String,
                cached_torrent_bytes: Option<Vec<u8>>,
                selected_file_idx: Option<usize>,
                work_dir: PathBuf,
                settings: AppSettings,
                keep_paused: bool,
                progress_pct: f64,
            }

            let specs: Vec<RebindSpec> = {
                let mut g = engine.jobs.lock().unwrap();
                let mut out = Vec::new();
                for (id, job) in g.iter_mut() {
                    if job.handle.is_none() {
                        continue;
                    }
                    let kill_switch_paused = job.item.status == "paused"
                        && job.item.error.as_deref() == Some("VPN kill switch");
                    let should_be_live = job.item.status == "downloading" || kill_switch_paused;
                    let keep_paused = !should_be_live;
                    if !should_be_live && job.item.status != "paused" {
                        continue;
                    }
                    // Detach handle before stopping the old session so Windows releases file locks.
                    job.handle = None;
                    job.rqbit_id = None;
                    if should_be_live {
                        job.item.download_speed = 0.0;
                        job.item.upload_speed = 0.0;
                        job.item.num_peers = 0;
                        job.item.num_seeders = 0;
                        job.item.error = None;
                    }
                    out.push(RebindSpec {
                        id: id.clone(),
                        name: job.item.name.clone(),
                        magnet: job.item.magnet.clone(),
                        cached_torrent_bytes: job.cached_torrent_bytes.clone(),
                        selected_file_idx: job.selected_file_idx,
                        work_dir: job.work_dir.clone(),
                        settings: job.settings.clone(),
                        keep_paused,
                        progress_pct: job.item.progress * 100.0,
                    });
                }
                out
            };

            let old = {
                let mut g = engine.session_state.lock().unwrap();
                let prev = g.session.take();
                g.bound_device = None;
                g.egress = None;
                g.last_egress_probe_at = None;
                prev
            };
            if let Some(sess) = old {
                append_log(
                    "download",
                    &format!(
                        "Resetting librqbit session ({}) — migrating {} active/paused download(s)",
                        reason_s,
                        specs.len()
                    ),
                );
                sess.stop().await;
                if !specs.is_empty() {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                }
            }

            if specs.is_empty() {
                return;
            }

            let sess = match engine
                .get_or_create_session(&settings, new_bind_device.clone())
                .await
            {
                Ok(s) => s,
                Err(e) => {
                    append_log(
                        "download",
                        &format!("Could not rebuild librqbit session after VPN refresh: {}", e),
                    );
                    for spec in specs {
                        engine.mark_error(&spec.id, format!("Session rebind failed: {}", e));
                    }
                    return;
                }
            };

            for spec in specs {
                if !engine.jobs.lock().unwrap().contains_key(&spec.id) {
                    continue;
                }
                let peer_limit = ((spec.settings.max_connections as usize).saturating_mul(3))
                    .clamp(150, 400);
                let add_opts = AddTorrentOptions {
                    only_files: spec.selected_file_idx.map(|i| vec![i]),
                    overwrite: true,
                    paused: spec.keep_paused,
                    output_folder: Some(spec.work_dir.to_string_lossy().to_string()),
                    peer_limit: Some(peer_limit),
                    ..Default::default()
                };
                let add_input = match spec.cached_torrent_bytes {
                    Some(bytes) if !bytes.is_empty() => AddTorrent::from_bytes(bytes),
                    _ => AddTorrent::from_url(&spec.magnet),
                };
                match tokio::time::timeout(
                    Duration::from_secs(60),
                    sess.add_torrent(add_input, Some(add_opts)),
                )
                .await
                {
                    Ok(Ok(AddTorrentResponse::Added(rq_id, handle)))
                    | Ok(Ok(AddTorrentResponse::AlreadyManaged(rq_id, handle))) => {
                        let now = Instant::now();
                        {
                            let mut g = engine.jobs.lock().unwrap();
                            if let Some(job) = g.get_mut(&spec.id) {
                                job.rqbit_id = Some(rq_id);
                                job.handle = Some(handle);
                                job.item.status = if spec.keep_paused {
                                    "paused".into()
                                } else {
                                    "downloading".into()
                                };
                                job.item.error = None;
                                job.last_progress_at = now;
                                job.last_stats_log = now;
                            }
                        }
                        append_log(
                            "download",
                            &format!(
                                "Re-attached download to refreshed VPN session: {} ({:.1}%, {})",
                                spec.name,
                                spec.progress_pct,
                                if spec.keep_paused { "paused" } else { "resuming" }
                            ),
                        );
                    }
                    Ok(Ok(AddTorrentResponse::ListOnly(_))) => {
                        engine.mark_error(&spec.id, "Could not resume torrent after VPN reconnect".into());
                    }
                    Ok(Err(e)) => {
                        append_log(
                            "download",
                            &format!("Failed to re-attach {} after VPN refresh: {}", spec.name, e),
                        );
                        engine.mark_error(&spec.id, format!("Resume after VPN reconnect failed: {}", e));
                    }
                    Err(_) => {
                        append_log(
                            "download",
                            &format!("Timed out re-attaching {} after VPN refresh", spec.name),
                        );
                        engine.mark_error(&spec.id, "Timed out resuming after VPN reconnect".into());
                    }
                }
            }
            engine.emit_snapshot();
        });
    }

    async fn get_or_create_session(
        &self,
        settings: &AppSettings,
        bind_device: Option<String>,
    ) -> Result<Arc<Session>> {
        // Fast path: reuse existing matching session without waiting on init lock.
        {
            let g = self.session_state.lock().unwrap();
            if let Some(ref s) = g.session {
                if g.bound_device == bind_device {
                    return Ok(s.clone());
                }
            }
        }

        // Serialize session creation so simultaneous auto-hunt downloads never race to open
        // multiple librqbit sessions / DHT sockets at once.
        let _init_guard = self.session_init_lock.lock().await;
        {
            let g = self.session_state.lock().unwrap();
            if let Some(ref s) = g.session {
                if g.bound_device == bind_device {
                    return Ok(s.clone());
                }
            }
        }

        let base_dir = if !settings.process_folder.trim().is_empty() {
            PathBuf::from(&settings.process_folder)
        } else {
            std::env::temp_dir().join("nightfeed-rs-downloads")
        };
        let _ = fs::create_dir_all(&base_dir);

        let dl_bps = if settings.max_download_speed_kbps > 0 {
            NonZeroU32::new((settings.max_download_speed_kbps.saturating_mul(1024)).min(u32::MAX as u64) as u32)
        } else {
            None
        };
        let ul_bps = if settings.max_upload_speed_kbps > 0 {
            NonZeroU32::new((settings.max_upload_speed_kbps.saturating_mul(1024)).min(u32::MAX as u64) as u32)
        } else {
            None
        };

        let vpn_bound = bind_device.is_some();
        let trackers = default_trackers();
        let tracker_count = trackers.len();
        let peer_opts = PeerConnectionOptions {
            // 5s connect timeout doubles uTP's handshake window (uTP starts 1s after TCP), lets
            // TCP finish a SYN retry over VPN, and reduces OpenVPN TAP dial-storm load by ~40%.
            connect_timeout: Some(Duration::from_secs(5)),
            // Stay above BitTorrent BEP 3's 120s keep-alive so busy seeders stay connected across
            // choke/unchoke rotations instead of being disconnected & banished into 6x backoff.
            read_write_timeout: Some(Duration::from_secs(135)),
            keep_alive_interval: Some(Duration::from_secs(60)),
            // 128 chunks (2 MiB) saturates ~20 MB/s per peer at 100ms RTT with half the in-flight
            // churn if a peer drops mid-piece.
            max_request_window: Some(128),
            ..Default::default()
        };
        let utp_mtu = if vpn_bound { 1360usize } else { 1500usize };
        let utp_opts = librqbit_utp::SocketOpts {
            // Shrink uTP MTU under OpenVPN TAP encapsulation so IP_DONTFRAGMENT packets don't
            // blackhole or stall on repeated MTU probe timeouts.
            link_mtu: vpn_bound.then(|| std::num::NonZeroUsize::new(utp_mtu).unwrap()),
            // Default 10s inactivity timeout drops uTP seeders during routine VPN jitter.
            remote_inactivity_timeout: Some(Duration::from_secs(30)),
            mtu_probe_max_retransmissions: Some(0),
            ..Default::default()
        };
        let opts = SessionOptions {
            bind_device_name: bind_device.clone(),
            ipv4_only: vpn_bound,
            disable_local_service_discovery: vpn_bound,
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpAndUtp,
                ipv4_only: vpn_bound,
                utp_opts: Some(utp_opts),
                ..Default::default()
            }),
            connect: Some(ConnectionOptions {
                enable_tcp: true,
                peer_opts: Some(peer_opts),
                ..Default::default()
            }),
            dht: Some(librqbit::DhtSessionConfig {
                persistence: None,
                ..Default::default()
            }),
            trackers,
            persistence: None,
            ratelimits: LimitsConfig {
                download_bps: dl_bps,
                upload_bps: ul_bps,
            },
            ..Default::default()
        };

        let session = Session::new_with_opts(base_dir, opts).await?;
        let dl_cap = if settings.max_download_speed_kbps > 0 {
            format!("{} KB/s", settings.max_download_speed_kbps)
        } else {
            "unlimited".to_string()
        };
        let ul_cap = if settings.max_upload_speed_kbps > 0 {
            format!("{} KB/s", settings.max_upload_speed_kbps)
        } else {
            "unlimited".to_string()
        };
        let effective_peer_limit = ((settings.max_connections as usize).saturating_mul(3)).clamp(150, 400);
        append_log(
            "download",
            &format!(
                "librqbit session ready (bind={}, ipv4_only={}, listen=tcp+utp, dht=on, trackers={}, dl_limit={}, ul_limit={}, max_conns={}->slots={}, conn_timeout=5s, rw_timeout=135s, keepalive=60s, req_win=128, utp_mtu={}, utp_inact=30s)",
                bind_device.as_deref().unwrap_or("default"),
                vpn_bound,
                tracker_count,
                dl_cap,
                ul_cap,
                settings.max_connections,
                effective_peer_limit,
                utp_mtu
            ),
        );
        let old_session = {
            let mut g = self.session_state.lock().unwrap();
            let prev = g.session.replace(session.clone());
            g.bound_device = bind_device.clone();
            g.egress = None;
            g.last_egress_probe_at = None;
            prev
        };
        if let Some(prev) = old_session {
            self.rt.spawn(async move {
                prev.stop().await;
            });
        }
        if let Some(bind) = bind_device {
            let state = self.session_state.clone();
            self.rt.spawn(async move {
                let res = probe_bound_egress(&bind).await;
                match &res {
                    Ok(ip) => append_log(
                        "download",
                        &format!("VPN torrent egress OK via {bind}: public IP {ip}"),
                    ),
                    Err(e) => append_log(
                        "download",
                        &format!("VPN torrent egress FAILED via {bind}: {e}"),
                    ),
                }
                let mut g = state.lock().unwrap();
                if g.bound_device.as_deref() == Some(bind.as_str()) {
                    g.egress = Some(res);
                    g.last_egress_probe_at = Some(Instant::now());
                }
            });
        }
        Ok(session)
    }

    /// Fetch lightweight torrent metadata (`list_only`) over the VPN-bound `librqbit` session
    /// for a bare magnet link (one without `&dn=`), returning `(name, video_file_names, torrent_bytes)`
    /// so we can detect whether it's a TV Show or Movie before starting the download.
    pub async fn fetch_magnet_metadata_preview(
        &self,
        magnet: String,
        settings: AppSettings,
        bind_device: Option<String>,
    ) -> Result<(String, Vec<String>, Vec<u8>)> {
        let sess = self.get_or_create_session(&settings, bind_device).await?;
        let opts = AddTorrentOptions {
            list_only: true,
            // Fast per-peer read timeout during magnet metadata lookup only.
            peer_opts: Some(PeerConnectionOptions {
                connect_timeout: Some(Duration::from_secs(5)),
                read_write_timeout: Some(Duration::from_secs(15)),
                ..Default::default()
            }),
            ..Default::default()
        };
        let res = tokio::time::timeout(
            Duration::from_secs(45),
            sess.add_torrent(AddTorrent::from_url(&magnet), Some(opts)),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "Timed out fetching magnet metadata (no peers reachable — try selecting TV Show or Movie manually)"
            )
        })??;

        let AddTorrentResponse::ListOnly(lo) = res else {
            return Err(anyhow::anyhow!("Unexpected metadata response"));
        };
        let name = lo
            .info
            .name()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let mut files: Vec<(String, u64)> = lo
            .info
            .iter_file_details()
            .map(|fd| (fd.filename.to_string(), fd.len))
            .filter(|(f, _)| is_valid_video(f) && !is_sample(f))
            .collect();
        files.sort_by(|a, b| b.1.cmp(&a.1));
        let file_names = files.into_iter().map(|(f, _)| f).collect();
        Ok((name, file_names, lo.torrent_bytes.to_vec()))
    }

    pub fn list(&self) -> Vec<DownloadItem> {
        self.jobs
            .lock()
            .unwrap()
            .values()
            .map(|j| j.item.clone())
            .collect()
    }

    pub fn active_work_dirs(&self) -> Vec<PathBuf> {
        self.jobs
            .lock()
            .unwrap()
            .values()
            .map(|j| j.work_dir.clone())
            .collect()
    }

    pub fn has_episode_activity(&self, show_id: i64, season: i32, episode: i32) -> bool {
        self.jobs.lock().unwrap().values().any(|j| {
            j.item.kind.as_deref() != Some("movie")
                && j.item.show_id == show_id
                && j.item.season_number == season
                && j.item.episode_number == episode
                && matches!(j.item.status.as_str(), "downloading" | "queued" | "paused" | "metadata")
        })
    }

    pub fn has_movie_activity(&self, movie_id: i64) -> bool {
        self.jobs.lock().unwrap().values().any(|j| {
            j.item.kind.as_deref() == Some("movie")
                && j.item.movie_id == Some(movie_id)
                && matches!(j.item.status.as_str(), "downloading" | "queued" | "paused" | "metadata")
        })
    }

    /// Returns `Some((job_id, display_name, status))` if a torrent with the same `info_hash`
    /// is already queued, fetching metadata, downloading, or paused.
    pub fn find_active_by_hash(&self, info_hash: &str) -> Option<(String, String, String)> {
        let needle = info_hash.trim();
        if needle.is_empty() {
            return None;
        }
        self.jobs
            .lock()
            .unwrap()
            .values()
            .find(|j| {
                j.item.info_hash.eq_ignore_ascii_case(needle)
                    && matches!(
                        j.item.status.as_str(),
                        "downloading" | "queued" | "paused" | "metadata"
                    )
            })
            .map(|j| (j.item.id.clone(), j.item.name.clone(), j.item.status.clone()))
    }

    pub fn pause_all_for_kill_switch(&self) {
        let handles: Vec<(String, Arc<ManagedTorrent>)> = {
            let mut g = self.jobs.lock().unwrap();
            let mut out = Vec::new();
            for (id, job) in g.iter_mut() {
                if job.item.status == "downloading" {
                    job.item.status = "paused".into();
                    job.item.error = Some("VPN kill switch".into());
                    if let Some(ref h) = job.handle {
                        out.push((id.clone(), h.clone()));
                    }
                }
            }
            out
        };
        if handles.is_empty() {
            return;
        }
        self.emit_snapshot();
        let session = self.session_state.lock().unwrap().session.clone();
        if let Some(sess) = session {
            self.rt.spawn(async move {
                for (_, h) in handles {
                    let _ = sess.pause(&h).await;
                }
            });
        }
    }

    pub fn start_download(
        &self,
        req: StartDownloadRequest,
        settings: AppSettings,
        bind_device: Option<String>,
    ) -> bool {
        let hash = extract_info_hash(&req.magnet);
        if let Some((existing_id, existing_name, existing_status)) = self.find_active_by_hash(&hash) {
            if existing_status == "paused" {
                append_log(
                    "download",
                    &format!(
                        "Duplicate magnet matches paused download {} ({}) — resuming existing job",
                        existing_name, hash
                    ),
                );
                self.resume(&existing_id);
            } else {
                append_log(
                    "download",
                    &format!(
                        "Ignored duplicate magnet for {} ({}) — already {}",
                        existing_name, hash, existing_status
                    ),
                );
            }
            return false;
        }

        let suffix = next_job_id_suffix();
        let (id, label, show_id, show_name, season, episode, ep_title, kind, movie_id) =
            match &req.target {
                DownloadTarget::Episode {
                    show,
                    season,
                    episode,
                    episode_title,
                    ..
                } => (
                    format!("{}-S{}E{}-{}", show.tmdb_id, season, episode, suffix),
                    format!("{} S{:02}E{:02}", show.name, season, episode),
                    show.tmdb_id,
                    show.name.clone(),
                    *season,
                    *episode,
                    episode_title.clone(),
                    Some("episode".to_string()),
                    None,
                ),
                DownloadTarget::Movie { movie, .. } => (
                    format!("movie-{}-{}", movie.tmdb_id, suffix),
                    movie.title.clone(),
                    movie.tmdb_id,
                    movie.title.clone(),
                    0,
                    0,
                    movie.release_year.map(|y| y.to_string()).unwrap_or_default(),
                    Some("movie".to_string()),
                    Some(movie.tmdb_id),
                ),
            };

        let explicit_resume_dir = req.resume_work_dir.is_some();
        let work_dir = match req.resume_work_dir {
            Some(ref existing) if !existing.as_os_str().is_empty() => existing.clone(),
            _ => {
                let work_base = if !settings.process_folder.trim().is_empty() {
                    PathBuf::from(&settings.process_folder)
                } else {
                    std::env::temp_dir().join("nightfeed-rs-downloads")
                };
                work_base.join(sanitize_name(&format!("nf-{}", id)))
            }
        };

        let item = DownloadItem {
            id: id.clone(),
            info_hash: hash.clone(),
            name: label,
            show_id,
            show_name,
            season_number: season,
            episode_number: episode,
            episode_title: ep_title,
            kind,
            movie_id,
            progress: 0.0,
            download_speed: 0.0,
            upload_speed: 0.0,
            num_peers: 0,
            num_seeders: 0,
            status: "queued".into(),
            save_path: work_dir.to_string_lossy().to_string(),
            magnet: req.magnet.clone(),
            error: None,
            tried_info_hashes: req.tried_hashes.clone(),
            manual_override: req.quality.manual_override,
            extra: Default::default(),
        };

        {
            let mut g = self.jobs.lock().unwrap();
            g.insert(
                id.clone(),
                ActiveJob {
                    item: item.clone(),
                    rqbit_id: None,
                    handle: None,
                    permit: None,
                    target: req.target.clone(),
                    quality: req.quality.clone(),
                    settings: settings.clone(),
                    candidates: req.candidates.clone(),
                    work_dir: work_dir.clone(),
                    selected_file_idx: None,
                    selected_file_rel: None,
                    cached_torrent_bytes: req.torrent_bytes.clone(),
                    source_torrent_file: req.source_torrent_file.clone(),
                    last_progress_bytes: 0,
                    last_fetched_bytes: 0,
                    last_progress_at: Instant::now(),
                    started_at: Instant::now(),
                    last_stats_log: Instant::now(),
                },
            );
        }
        self.emit_snapshot();

        let engine = self.clone();
        self.rt.spawn(async move {
            // Queue up to MAX_CONCURRENT_DOWNLOADS (3) active torrents at once (matches Electron).
            let Ok(permit) = engine.download_slots.clone().acquire_owned().await else {
                return;
            };
            {
                let mut g = engine.jobs.lock().unwrap();
                let Some(job) = g.get_mut(&id) else {
                    // Job was cancelled while waiting in queue.
                    return;
                };
                job.permit = Some(permit);
                job.item.status = "metadata".into();
            }
            engine.emit_snapshot();

            let sess = match engine
                .get_or_create_session(&settings, bind_device.clone())
                .await
            {
                Ok(s) => s,
                Err(e) => {
                    engine.mark_error(&id, format!("Session init failed: {}", e));
                    return;
                }
            };

            // Step 1: Fetch metadata ONLY (`list_only = true`) so we check .exe payloads AND minSizeMb at 0% downloaded!
            // Note: do NOT hard-block on the background HTTP egress probe — sockets are already strictly
            // pinned to the VPN adapter via IP_UNICAST_IF + local VPN IP bind, and if the probe times out
            // on HTTP port 80 we still let librqbit try trackers & peers directly.
            let meta_started = Instant::now();
            let list_opts = AddTorrentOptions {
                list_only: true,
                // Keep metadata resolution snappy even while live downloads use 135s rw_timeout.
                peer_opts: Some(PeerConnectionOptions {
                    connect_timeout: Some(Duration::from_secs(5)),
                    read_write_timeout: Some(Duration::from_secs(15)),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let list_input = match req.torrent_bytes {
                Some(ref bytes) => AddTorrent::from_bytes(bytes.clone()),
                None => AddTorrent::from_url(&req.magnet),
            };
            let meta_res = tokio::time::timeout(
                Duration::from_secs(90),
                sess.add_torrent(list_input, Some(list_opts)),
            )
            .await;

            let list_only = match meta_res {
                Ok(Ok(AddTorrentResponse::ListOnly(lo))) => lo,
                Ok(Ok(_)) => {
                    engine.mark_error(&id, "Unexpected metadata response".into());
                    return;
                }
                Ok(Err(e)) => {
                    let err_str = e.to_string();
                    let session_changed = {
                        let g = engine.session_state.lock().unwrap();
                        g.bound_device != bind_device
                    };
                    let is_session_reset = session_changed
                        || err_str.to_ascii_lowercase().contains("cancel")
                        || err_str.to_ascii_lowercase().contains("stopped");
                    append_log(
                        "download",
                        &format!(
                            "Metadata failed for {} after {:.1}s: {}{}",
                            item.name,
                            meta_started.elapsed().as_secs_f64(),
                            err_str,
                            if is_session_reset { " (session reset — hash preserved)" } else { "" }
                        ),
                    );
                    engine.reject_and_try_next(
                        &id,
                        format!("Metadata failed: {}", err_str),
                        !is_session_reset,
                    );
                    return;
                }
                Err(_) => {
                    // When VPN is bound, run a serialized live egress check right now instead of
                    // trusting a hours-old startup probe: if OpenVPN soft-reconnected or lost its
                    // TAP default route, reset the stale session & trigger VPN recovery without
                    // burning this healthy torrent's info_hash.
                    if let Some(ref bind) = bind_device {
                        let live_res = {
                            let _probe_guard = engine.egress_probe_lock.lock().await;
                            let cached_fresh = {
                                let g = engine.session_state.lock().unwrap();
                                g.last_egress_probe_at
                                    .filter(|t| t.elapsed() < Duration::from_secs(15))
                                    .and_then(|_| g.egress.clone())
                            };
                            match cached_fresh {
                                Some(res) => res,
                                None => {
                                    let res = probe_bound_egress(bind).await;
                                    let mut g = engine.session_state.lock().unwrap();
                                    g.egress = Some(res.clone());
                                    g.last_egress_probe_at = Some(Instant::now());
                                    res
                                }
                            }
                        };
                        if let Err(e) = live_res {
                            let reason = format!(
                                "Timed out fetching torrent metadata — live VPN egress check FAILED via {bind}: {e}"
                            );
                            append_log("download", &format!("{}: {}", item.name, reason));
                            engine.invalidate_session("VPN egress failed during metadata fetch");
                            let _ = engine.ev_tx.send(EngineEvent::VpnEgressFailed {
                                bind: bind.clone(),
                                reason: e,
                            });
                            engine.reject_and_try_next(&id, reason, false);
                            return;
                        }
                    }

                    let reason =
                        "Timed out fetching torrent metadata (no peers reachable)".to_string();
                    append_log("download", &format!("{}: {}", item.name, reason));
                    engine.reject_and_try_next(&id, reason, true);
                    return;
                }
            };
            let meta_elapsed_secs = meta_started.elapsed().as_secs_f64();
            let info_hash_hex = list_only.info_hash.as_string();
            let seen_peers = list_only.seen_peers;
            let seen_peer_count = seen_peers.len();
            let cached_torrent_bytes = list_only.torrent_bytes;

            let torrent_name = list_only
                .info
                .name()
                .map(|s| s.to_string())
                .unwrap_or_else(|| item.name.clone());

            let mut files: Vec<(usize, String, u64)> = Vec::new();
            for (idx, fd) in list_only.info.iter_file_details().enumerate() {
                let rel = fd.filename.to_string();
                files.push((idx, rel, fd.len));
            }

            let has_video = files.iter().any(|(_, n, _)| is_valid_video(n));
            let has_bad = files.iter().any(|(_, n, _)| is_bad_exec(n));
            if !has_video || (has_bad && files.iter().all(|(_, n, _)| !is_valid_video(n))) {
                engine.reject_and_try_next(&id, "Rejected non-video / executable payload".into(), true);
                return;
            }

            // Pick the best playable video file:
            // - For TV episodes: strongly prefer a video file matching SxxExx (so even if a
            //   torrent is a multi-file pack, we select ONLY the requested episode), and for
            //   non-manual auto-hunt downloads reject at 0% if neither the file nor torrent name
            //   matches SxxExx (prevents downloading a wrong episode or bare season pack).
            let best = match &req.target {
                DownloadTarget::Episode {
                    season, episode, ..
                } => {
                    let ep_match = files
                        .iter()
                        .filter(|(_, n, _)| {
                            is_valid_video(n)
                                && !is_sample(n)
                                && title_matches_episode(n, *season, *episode)
                        })
                        .max_by_key(|(_, _, len)| *len)
                        .cloned();
                    if let Some(m) = ep_match {
                        Some(m)
                    } else if !req.quality.manual_override
                        && !title_matches_episode(&torrent_name, *season, *episode)
                    {
                        let reason = format!(
                            "Torrent metadata '{}' does not contain S{:02}E{:02}",
                            torrent_name, season, episode
                        );
                        append_log("download", &format!("Pre-download reject at 0%: {}", reason));
                        engine.reject_and_try_next(&id, reason, true);
                        return;
                    } else {
                        files
                            .iter()
                            .filter(|(_, n, _)| is_valid_video(n) && !is_sample(n))
                            .max_by_key(|(_, _, len)| *len)
                            .or_else(|| {
                                files
                                    .iter()
                                    .filter(|(_, n, _)| is_valid_video(n))
                                    .max_by_key(|(_, _, len)| *len)
                            })
                            .cloned()
                    }
                }
                DownloadTarget::Movie { .. } => files
                    .iter()
                    .filter(|(_, n, _)| is_valid_video(n) && !is_sample(n))
                    .max_by_key(|(_, _, len)| *len)
                    .or_else(|| {
                        files
                            .iter()
                            .filter(|(_, n, _)| is_valid_video(n))
                            .max_by_key(|(_, _, len)| *len)
                    })
                    .cloned(),
            };

            let Some((best_idx, best_rel, best_len)) = best else {
                engine.reject_and_try_next(&id, "No playable video file found in torrent".into(), true);
                return;
            };

            // Enforce minSizeMb & minimum resolution at 0% BEFORE downloading a single byte
            // (bypassed for manual user picks, manual magnet links, and .torrent uploads).
            if !req.quality.manual_override {
                if let Err(reason) =
                    check_metadata_quality(&best_rel, best_len, &torrent_name, &req.quality)
                {
                    append_log(
                        "download",
                        &format!("Pre-download reject at 0%: {} ({})", torrent_name, reason),
                    );
                    engine.reject_and_try_next(&id, reason, true);
                    return;
                }
            }

            // Early tvshow.nfo upsert as soon as an episode download begins (matches Electron)
            if let DownloadTarget::Episode {
                ref show,
                season,
                ref library_root,
                ..
            } = req.target
            {
                let show_c = show.clone();
                let settings_c = settings.clone();
                let root_c = library_root.clone();
                tokio::task::spawn_blocking(move || {
                    let (show_dir, _) =
                        resolve_episode_save_dir(&show_c, &settings_c, season, &root_c);
                    let _ = nfo::write_tvshow_nfo(&show_c, &show_dir);
                });
            }

            // Step 2: Start actual download selecting ONLY `best_idx`, reusing the metadata bytes
            // and peers already discovered during Step 1 instead of fetching metadata twice!
            // If no explicit resume folder was passed, check Process-Folder for an unclaimed
            // `nf-*` staging folder that already contains a partial copy of `best_rel` so
            // re-adding a magnet automatically resumes from disk instead of restarting at 0%.
            let mut active_work_dir = work_dir.clone();
            if !explicit_resume_dir {
                let protected: Vec<PathBuf> = engine
                    .jobs
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(k, _)| k.as_str() != id.as_str())
                    .map(|(_, j)| j.work_dir.clone())
                    .collect();
                let pf = settings.process_folder.clone();
                let rel_c = best_rel.clone();
                if let Ok(Some(reused)) = tokio::task::spawn_blocking(move || {
                    find_existing_partial_work_dir(&pf, &rel_c, &protected)
                })
                .await
                {
                    append_log(
                        "download",
                        &format!(
                            "Found existing partial download for \"{}\" in {} — resuming from disk",
                            best_rel,
                            reused.display()
                        ),
                    );
                    active_work_dir = reused.clone();
                    let mut g = engine.jobs.lock().unwrap();
                    if let Some(job) = g.get_mut(&id) {
                        job.work_dir = reused.clone();
                        job.item.save_path = reused.to_string_lossy().to_string();
                    }
                }
            }

            // librqbit's peer_limit semaphore covers BOTH connecting and live peers together, so
            // give 3x headroom over settings.max_connections (clamped 150..=400) so half-open
            // connects on public swarms never starve live seeders.
            let _ = fs::create_dir_all(&active_work_dir);
            let peer_limit = ((settings.max_connections as usize).saturating_mul(3)).clamp(150, 400);
            let add_opts = AddTorrentOptions {
                only_files: Some(vec![best_idx]),
                overwrite: true,
                output_folder: Some(active_work_dir.to_string_lossy().to_string()),
                peer_limit: Some(peer_limit),
                initial_peers: (!seen_peers.is_empty()).then_some(seen_peers),
                ..Default::default()
            };

            let stored_bytes: Option<Vec<u8>> = if !cached_torrent_bytes.is_empty() {
                Some(cached_torrent_bytes.to_vec())
            } else {
                req.torrent_bytes.clone()
            };
            let add_input = if !cached_torrent_bytes.is_empty() {
                AddTorrent::from_bytes(cached_torrent_bytes)
            } else if let Some(ref bytes) = req.torrent_bytes {
                AddTorrent::from_bytes(bytes.clone())
            } else {
                AddTorrent::from_url(&req.magnet)
            };
            match sess.add_torrent(add_input, Some(add_opts)).await {
                Ok(AddTorrentResponse::Added(rq_id, handle))
                | Ok(AddTorrentResponse::AlreadyManaged(rq_id, handle)) => {
                    let now = Instant::now();
                    let short_hash = &info_hash_hex[..info_hash_hex.len().min(8)];
                    append_log(
                        "download",
                        &format!(
                            "Started: {} | hash={} | meta={:.1}s | seed_peers={} | file=\"{}\" ({:.1} MB) | peer_limit={}",
                            torrent_name,
                            short_hash,
                            meta_elapsed_secs,
                            seen_peer_count,
                            best_rel,
                            best_len as f64 / MIB_TO_BYTES,
                            peer_limit
                        ),
                    );
                    {
                        let mut g = engine.jobs.lock().unwrap();
                        if let Some(job) = g.get_mut(&id) {
                            job.rqbit_id = Some(rq_id);
                            job.handle = Some(handle);
                            job.selected_file_idx = Some(best_idx);
                            job.selected_file_rel = Some(best_rel);
                            if stored_bytes.is_some() {
                                job.cached_torrent_bytes = stored_bytes;
                            }
                            job.item.name = torrent_name;
                            job.item.status = "downloading".into();
                            job.last_progress_bytes = 0;
                            job.last_fetched_bytes = 0;
                            job.last_progress_at = now;
                            job.started_at = now;
                            job.last_stats_log = now;
                        }
                    }
                    engine.emit_snapshot();
                }
                Ok(AddTorrentResponse::ListOnly(_)) => {
                    engine.mark_error(&id, "Torrent did not start".into());
                }
                Err(e) => {
                    engine.reject_and_try_next(&id, format!("Download start failed: {}", e), true);
                }
            }
        });
        true
    }

    fn mark_error(&self, id: &str, err: String) {
        {
            let mut g = self.jobs.lock().unwrap();
            if let Some(job) = g.get_mut(id) {
                job.item.status = "error".into();
                job.item.error = Some(err);
                // Release active download slot so the next queued torrent starts immediately.
                job.permit = None;
            }
        }
        self.emit_snapshot();
    }

    fn reject_and_try_next(&self, id: &str, reason: String, burn_hash: bool) {
        let removed = self.jobs.lock().unwrap().remove(id);
        self.emit_snapshot();
        if let Some(mut job) = removed {
            // Release librqbit handle before deleting files on Windows.
            job.handle = None;
            let mut tried = job.item.tried_info_hashes.clone();
            if burn_hash && !job.item.info_hash.is_empty() && !tried.contains(&job.item.info_hash) {
                tried.push(job.item.info_hash.clone());
            }
            let sess = self.session_state.lock().unwrap().session.clone();
            let rq_id = job.rqbit_id;
            let work_dir = job.work_dir.clone();
            self.rt.spawn(async move {
                if let (Some(s), Some(rid)) = (sess, rq_id) {
                    let _ = s.delete(librqbit::api::TorrentIdOrHash::Id(rid), true).await;
                }
                let _ = tokio::task::spawn_blocking(move || remove_work_dir_with_retry(&work_dir)).await;
            });
            let _ = self.ev_tx.send(EngineEvent::Rejected {
                item: job.item,
                reason,
                candidates: job.candidates,
                tried_hashes: tried,
                target: job.target,
                quality: job.quality,
                burn_hash,
            });
        }
    }

    pub fn pause(&self, id: &str) {
        let mut paused_info: Option<(String, f64)> = None;
        let handle = {
            let mut g = self.jobs.lock().unwrap();
            if let Some(job) = g.get_mut(id) {
                job.item.status = "paused".into();
                job.item.download_speed = 0.0;
                paused_info = Some((job.item.name.clone(), job.item.progress * 100.0));
                job.handle.clone()
            } else {
                None
            }
        };
        if let Some((name, pct)) = paused_info {
            append_log("download", &format!("Paused: {} ({:.1}%)", name, pct));
        }
        self.emit_snapshot();
        if let (Some(sess), Some(h)) = (self.session_state.lock().unwrap().session.clone(), handle) {
            self.rt.spawn(async move {
                let _ = sess.pause(&h).await;
            });
        }
    }

    pub fn resume(&self, id: &str) {
        let mut resumed_info: Option<(String, f64)> = None;
        let handle = {
            let mut g = self.jobs.lock().unwrap();
            if let Some(job) = g.get_mut(id) {
                job.item.status = "downloading".into();
                job.item.error = None;
                let now = Instant::now();
                job.last_progress_at = now;
                job.last_stats_log = now;
                resumed_info = Some((job.item.name.clone(), job.item.progress * 100.0));
                job.handle.clone()
            } else {
                None
            }
        };
        if let Some((name, pct)) = resumed_info {
            append_log("download", &format!("Resumed: {} ({:.1}%)", name, pct));
        }
        self.emit_snapshot();
        if let (Some(sess), Some(h)) = (self.session_state.lock().unwrap().session.clone(), handle) {
            self.rt.spawn(async move {
                let _ = sess.unpause(&h).await;
            });
        }
    }

    pub fn cancel(&self, id: &str) {
        let (removed, shared_rq_id) = {
            let mut g = self.jobs.lock().unwrap();
            let rem = g.remove(id);
            let shared = rem
                .as_ref()
                .and_then(|j| j.rqbit_id)
                .map(|rid| g.values().any(|other| other.rqbit_id == Some(rid)))
                .unwrap_or(false);
            (rem, shared)
        };
        self.emit_snapshot();
        if let Some(mut job) = removed {
            // Release ManagedTorrent handle before deleting so Windows releases open file handles.
            job.handle = None;
            append_log(
                "download",
                &format!(
                    "Cancelled: {} ({:.1}%, {:.1} MB downloaded)",
                    job.item.name,
                    job.item.progress * 100.0,
                    job.last_progress_bytes as f64 / MIB_TO_BYTES
                ),
            );
            let sess = self.session_state.lock().unwrap().session.clone();
            let rq_id = if shared_rq_id { None } else { job.rqbit_id };
            let work_dir = job.work_dir;
            self.rt.spawn(async move {
                if let (Some(s), Some(rid)) = (sess, rq_id) {
                    let _ = s.delete(librqbit::api::TorrentIdOrHash::Id(rid), true).await;
                }
                let _ = tokio::task::spawn_blocking(move || remove_work_dir_with_retry(&work_dir)).await;
            });
        }
    }

    fn start_stats_loop(&self) {
        let jobs = self.jobs.clone();
        let session_state = self.session_state.clone();
        let ev_tx = self.ev_tx.clone();
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(1200)).await;
                let mut completed_ids: Vec<String> = Vec::new();
                let mut stalled_ids: Vec<String> = Vec::new();
                let mut stats_logs: Vec<String> = Vec::new();
                let mut changed = false;
                let sess_for_stats = session_state.lock().unwrap().session.clone();
                {
                    let mut g = jobs.lock().unwrap();
                    for (id, job) in g.iter_mut() {
                        if job.item.status != "downloading" {
                            continue;
                        }
                        let Some(ref handle) = job.handle else {
                            continue;
                        };
                        let st = handle.stats();
                        let total = st.total_bytes.max(1) as f64;
                        let prog = (st.progress_bytes as f64 / total).clamp(0.0, 1.0);
                        let dl_bps = st
                            .live
                            .as_ref()
                            .map(|l| rqbit_mbps_to_bps(l.download_speed.mbps))
                            .unwrap_or(0.0);
                        let ul_bps = st
                            .live
                            .as_ref()
                            .map(|l| rqbit_mbps_to_bps(l.upload_speed.mbps))
                            .unwrap_or(0.0);
                        let peers = st
                            .live
                            .as_ref()
                            .map(|l| l.snapshot.peer_stats.live as i32)
                            .unwrap_or(0);
                        let seeders = st
                            .live
                            .as_ref()
                            .map(|l| l.snapshot.peer_stats.live_seeders as i32)
                            .unwrap_or(0);
                        job.item.progress = prog;
                        job.item.download_speed = dl_bps;
                        job.item.upload_speed = ul_bps;
                        job.item.num_peers = peers;
                        job.item.num_seeders = seeders;
                        let is_live = st.live.is_some();
                        let fetched_bytes = st
                            .live
                            .as_ref()
                            .map(|l| l.snapshot.fetched_bytes)
                            .unwrap_or(0);
                        let is_stalled = update_stall_tracker(
                            is_live,
                            job.quality.manual_override,
                            st.progress_bytes,
                            fetched_bytes,
                            &mut job.last_progress_bytes,
                            &mut job.last_fetched_bytes,
                            &mut job.last_progress_at,
                            Instant::now(),
                        );
                        if job.last_stats_log.elapsed().as_secs() >= STATS_LOG_INTERVAL_SECS {
                            job.last_stats_log = Instant::now();
                            let elapsed_s = job.started_at.elapsed().as_secs_f64().max(0.1);
                            let done_mb = st.progress_bytes as f64 / MIB_TO_BYTES;
                            let total_mb = st.total_bytes as f64 / MIB_TO_BYTES;
                            let avg_mb_s = done_mb / elapsed_s;
                            let dl_mb_s = dl_bps / MIB_TO_BYTES;
                            let ul_mb_s = ul_bps / MIB_TO_BYTES;
                            let tcp_diag = sess_for_stats
                                .as_ref()
                                .map(|s| {
                                    let ss = s.stats_snapshot();
                                    let tv4 = &ss.connections.tcp.v4;
                                    let uv4 = &ss.connections.utp.v4;
                                    format!(
                                        " | tcp_dial=ok:{}/att:{}/err:{} utp_dial=ok:{}/att:{}/err:{}",
                                        tv4.successes,
                                        tv4.attempts,
                                        tv4.errors,
                                        uv4.successes,
                                        uv4.attempts,
                                        uv4.errors
                                    )
                                })
                                .unwrap_or_default();
                            if let Some(ref l) = st.live {
                                let ps = &l.snapshot.peer_stats;
                                let piece_ms = l
                                    .average_piece_download_time
                                    .map(|d| format!("{}ms", d.as_millis()))
                                    .unwrap_or_else(|| "-".into());
                                let eta = l
                                    .time_remaining
                                    .as_ref()
                                    .map(|e| e.to_string())
                                    .unwrap_or_else(|| "-".into());
                                let fetched_mb = l.snapshot.fetched_bytes as f64 / MIB_TO_BYTES;
                                stats_logs.push(format!(
                                    "Progress: {} | {:.1}% ({:.1}/{:.1} MB, fetched={:.1} MB) | down={:.2} MB/s (avg={:.2} MB/s) up={:.2} MB/s | peers: live={} (seed={} tcp={} utp={}) conn={} queue={} seen={} dead={} skip={} steals={} | piece_avg={} | eta={}{}",
                                    job.item.name,
                                    prog * 100.0,
                                    done_mb,
                                    total_mb,
                                    fetched_mb,
                                    dl_mb_s,
                                    avg_mb_s,
                                    ul_mb_s,
                                    ps.live,
                                    ps.live_seeders,
                                    ps.live_tcp,
                                    ps.live_utp,
                                    ps.connecting,
                                    ps.queued,
                                    ps.seen,
                                    ps.dead,
                                    ps.not_needed,
                                    ps.steals,
                                    piece_ms,
                                    eta,
                                    tcp_diag
                                ));
                            } else {
                                stats_logs.push(format!(
                                    "Progress: {} | state={} | {:.1}% ({:.1}/{:.1} MB) | err={:?}{}",
                                    job.item.name,
                                    st.state,
                                    prog * 100.0,
                                    done_mb,
                                    total_mb,
                                    st.error,
                                    tcp_diag
                                ));
                            }
                        }
                        changed = true;
                        if st.finished {
                            completed_ids.push(id.clone());
                        } else if is_stalled {
                            stalled_ids.push(id.clone());
                        }
                    }
                }
                for line in stats_logs {
                    append_log("download", &line);
                }

                // Abandon torrents stalled with <1 KiB progress for 60 min & auto-try next candidate
                for id in stalled_ids {
                    let removed = jobs.lock().unwrap().remove(&id);
                    if let Some(mut job) = removed {
                        job.permit = None;
                        // Drop ManagedTorrent handle before sess.delete so Windows releases all file handles.
                        job.handle = None;
                        let sess_opt = session_state.lock().unwrap().session.clone();
                        let ev_tx_c = ev_tx.clone();
                        tokio::spawn(async move {
                            if let (Some(sess), Some(rid)) = (sess_opt, job.rqbit_id) {
                                let _ = sess
                                    .delete(librqbit::api::TorrentIdOrHash::Id(rid), true)
                                    .await;
                            }
                            let wd = job.work_dir.clone();
                            let _ = tokio::task::spawn_blocking(move || remove_work_dir_with_retry(&wd)).await;
                            if let Some(ref src_tor) = job.source_torrent_file {
                                let _ = fs::remove_file(src_tor);
                            }
                            let mut tried = job.item.tried_info_hashes.clone();
                            if !job.item.info_hash.is_empty() && !tried.contains(&job.item.info_hash)
                            {
                                tried.push(job.item.info_hash.clone());
                            }
                            append_log(
                                "download",
                                &format!(
                                    "Abandoned stalled download ({}m no progress, verified={:.1} MB, fetched={:.1} MB): {}",
                                    STUCK_NO_PROGRESS_SECS / 60,
                                    job.last_progress_bytes as f64 / MIB_TO_BYTES,
                                    job.last_fetched_bytes as f64 / MIB_TO_BYTES,
                                    job.item.name
                                ),
                            );
                            let _ = ev_tx_c.send(EngineEvent::Rejected {
                                item: job.item,
                                reason: "Stalled with no progress for 60 minutes".into(),
                                candidates: job.candidates,
                                tried_hashes: tried,
                                target: job.target,
                                quality: job.quality,
                                burn_hash: true,
                            });
                        });
                        changed = true;
                    }
                }

                for id in completed_ids {
                    let job = jobs.lock().unwrap().remove(&id);
                    let Some(mut job) = job else {
                        continue;
                    };
                    // Drop the semaphore slot AND librqbit handle immediately so the next queued
                    // torrent starts and Windows releases all open file handles before move/cleanup.
                    job.permit = None;
                    job.handle = None;
                    let sess_opt = session_state.lock().unwrap().session.clone();
                    let ev_tx_c = ev_tx.clone();
                    tokio::spawn(async move {
                        if let (Some(sess), Some(rid)) = (sess_opt, job.rqbit_id) {
                            let _ = sess.delete(librqbit::api::TorrentIdOrHash::Id(rid), false).await;
                        }
                        enum FinalizeOutcome {
                            Completed {
                                item: DownloadItem,
                                dest_path: String,
                                probed_resolution: Option<String>,
                            },
                            Rejected {
                                item: DownloadItem,
                                reason: String,
                                candidates: Vec<TorrentCandidate>,
                                tried_hashes: Vec<String>,
                                target: DownloadTarget,
                                quality: QualityRules,
                            },
                            Failed,
                        }
                        let outcome = tokio::task::spawn_blocking(move || {
                            let src = job
                                .selected_file_rel
                                .as_ref()
                                .map(|rel| job.work_dir.join(rel))
                                .filter(|p| p.is_file())
                                .or_else(|| find_largest_video_in(&job.work_dir));
                            let Some(src_path) = src else {
                                remove_work_dir_with_retry(&job.work_dir);
                                if let Some(ref src_tor) = job.source_torrent_file {
                                    let _ = fs::remove_file(src_tor);
                                }
                                return FinalizeOutcome::Failed;
                            };

                            // Post-download ffprobe resolution + real file size verification.
                            // Manual downloads always override quality/size rejections while still
                            // recording the probed resolution for library metadata.
                            let probed_res = probe_video_resolution(&src_path, &job.settings);
                            let file_bytes = fs::metadata(&src_path).map(|m| m.len()).unwrap_or(0);
                            if !job.quality.manual_override {
                                if let Some(ref res) = probed_res {
                                    if !meets_min_resolution(Some(res.as_str()), &job.quality.minimum) {
                                        let reason = format!(
                                            "Verified resolution {} is below minimum {}",
                                            res, job.quality.minimum
                                        );
                                        append_log(
                                            "download",
                                            &format!("Post-download reject: {} ({})", job.item.name, reason),
                                        );
                                        remove_work_dir_with_retry(&job.work_dir);
                                        if let Some(ref src_tor) = job.source_torrent_file {
                                            let _ = fs::remove_file(src_tor);
                                        }
                                        let mut tried = job.item.tried_info_hashes.clone();
                                        if !job.item.info_hash.is_empty()
                                            && !tried.contains(&job.item.info_hash)
                                        {
                                            tried.push(job.item.info_hash.clone());
                                        }
                                        return FinalizeOutcome::Rejected {
                                            item: job.item,
                                            reason,
                                            candidates: job.candidates,
                                            tried_hashes: tried,
                                            target: job.target,
                                            quality: job.quality,
                                        };
                                    }
                                    let min_mb = job.quality.min_mb_for(res);
                                    if min_mb > 0 && file_bytes < min_mb.saturating_mul(1024 * 1024) {
                                        let actual_mb = file_bytes / (1024 * 1024);
                                        let reason = format!(
                                            "Verified file too small for {} ({} MB < {} MB)",
                                            res, actual_mb, min_mb
                                        );
                                        append_log(
                                            "download",
                                            &format!("Post-download reject: {} ({})", job.item.name, reason),
                                        );
                                        remove_work_dir_with_retry(&job.work_dir);
                                        if let Some(ref src_tor) = job.source_torrent_file {
                                            let _ = fs::remove_file(src_tor);
                                        }
                                        let mut tried = job.item.tried_info_hashes.clone();
                                        if !job.item.info_hash.is_empty()
                                            && !tried.contains(&job.item.info_hash)
                                        {
                                            tried.push(job.item.info_hash.clone());
                                        }
                                        return FinalizeOutcome::Rejected {
                                            item: job.item,
                                            reason,
                                            candidates: job.candidates,
                                            tried_hashes: tried,
                                            target: job.target,
                                            quality: job.quality,
                                        };
                                    }
                                }
                            }

                            let ext = src_path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("mkv");
                            let dest = build_dest_path(
                                &job.target,
                                &job.settings,
                                ext,
                                probed_res.as_deref(),
                            );
                            if let Err(e) = move_file_cross_device(&src_path, &dest) {
                                append_log("download", &format!("Move failed: {}", e));
                                return FinalizeOutcome::Failed;
                            }
                            remove_replaced_sibling_videos(
                                &job.target,
                                &dest,
                                probed_res.as_deref(),
                            );
                            remove_work_dir_with_retry(&job.work_dir);
                            if let Some(ref src_tor) = job.source_torrent_file {
                                let _ = fs::remove_file(src_tor);
                            }

                            // Write Kodi / Plex compatible .nfo sidecars beside the placed video
                            let nfos = match &job.target {
                                DownloadTarget::Episode {
                                    show,
                                    season,
                                    episode,
                                    episode_title,
                                    ..
                                } => nfo::write_episode_nfos(
                                    show,
                                    *season,
                                    *episode,
                                    Some(episode_title.as_str()),
                                    &dest,
                                ),
                                DownloadTarget::Movie { movie, .. } => {
                                    nfo::write_movie_nfos(movie, &dest, &job.settings)
                                }
                            };
                            if !nfos.is_empty() {
                                append_log(
                                    "nfo",
                                    &format!("Wrote {} NFO sidecar(s) for {}", nfos.len(), dest.display()),
                                );
                            }

                            let elapsed_s = job.started_at.elapsed().as_secs_f64().max(0.1);
                            let size_mb = file_bytes as f64 / MIB_TO_BYTES;
                            let avg_mb_s = size_mb / elapsed_s;
                            job.item.status = "done".into();
                            job.item.progress = 1.0;
                            job.item.download_speed = 0.0;
                            job.item.save_path = dest.to_string_lossy().to_string();
                            append_log(
                                "download",
                                &format!(
                                    "Completed: {}{} ({:.1} MB in {:.1}s, avg {:.2} MB/s)",
                                    dest.display(),
                                    probed_res
                                        .as_deref()
                                        .map(|r| format!(" [{}]", r))
                                        .unwrap_or_default(),
                                    size_mb,
                                    elapsed_s,
                                    avg_mb_s
                                ),
                            );
                            FinalizeOutcome::Completed {
                                item: job.item,
                                dest_path: dest.to_string_lossy().to_string(),
                                probed_resolution: probed_res,
                            }
                        })
                        .await
                        .unwrap_or(FinalizeOutcome::Failed);

                        match outcome {
                            FinalizeOutcome::Completed {
                                item,
                                dest_path,
                                probed_resolution,
                            } => {
                                let _ = ev_tx_c.send(EngineEvent::Completed {
                                    item,
                                    dest_path,
                                    probed_resolution,
                                });
                            }
                            FinalizeOutcome::Rejected {
                                item,
                                reason,
                                candidates,
                                tried_hashes,
                                target,
                                quality,
                            } => {
                                let _ = ev_tx_c.send(EngineEvent::Rejected {
                                    item,
                                    reason,
                                    candidates,
                                    tried_hashes,
                                    target,
                                    quality,
                                    burn_hash: true,
                                });
                            }
                            FinalizeOutcome::Failed => {}
                        }
                    });
                    changed = true;
                }

                if changed {
                    let list: Vec<DownloadItem> = jobs
                        .lock()
                        .unwrap()
                        .values()
                        .map(|j| j.item.clone())
                        .collect();
                    let _ = ev_tx.send(EngineEvent::Updated(list));
                }
            }
        });
    }
}

fn find_largest_video_in(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(u64, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.is_file() {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if is_valid_video(name) {
                        let sz = ent.metadata().map(|m| m.len()).unwrap_or(0);
                        if best.as_ref().map(|b| sz > b.0).unwrap_or(true) {
                            best = Some((sz, p));
                        }
                    }
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn find_existing_partial_work_dir_resumes_unclaimed_partial_and_skips_active() {
        let tmp = std::env::temp_dir().join("nightfeed-rs-partial-resume-test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let dir_old = tmp.join("nf-movie-1-1000");
        let dir_active = tmp.join("nf-movie-1-2000");
        fs::create_dir_all(&dir_old).unwrap();
        fs::create_dir_all(&dir_active).unwrap();
        fs::write(dir_old.join("Movie.2026.2160p.mkv"), vec![1u8; 4096]).unwrap();
        fs::write(dir_active.join("Movie.2026.2160p.mkv"), vec![1u8; 8192]).unwrap();

        // Active dir is protected -> must find `dir_old` instead
        let found = find_existing_partial_work_dir(
            &tmp.to_string_lossy(),
            "Movie.2026.2160p.mkv",
            &[dir_active.clone()],
        );
        assert_eq!(found, Some(dir_old.clone()));

        // When both are protected -> returns None
        let none = find_existing_partial_work_dir(
            &tmp.to_string_lossy(),
            "Movie.2026.2160p.mkv",
            &[dir_active, dir_old],
        );
        assert_eq!(none, None);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn job_id_suffix_is_unique_even_within_same_millisecond() {
        let a = next_job_id_suffix();
        let b = next_job_id_suffix();
        let c = next_job_id_suffix();
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
    }

    #[test]
    fn rqbit_speed_converts_mib_per_sec_to_bytes_per_sec() {
        assert_eq!(rqbit_mbps_to_bps(1.0), 1_048_576.0);
        assert_eq!(rqbit_mbps_to_bps(10.0), 10_485_760.0);
        assert_eq!(rqbit_mbps_to_bps(0.0), 0.0);
        assert_eq!(rqbit_mbps_to_bps(-5.0), 0.0);
        assert_eq!(rqbit_mbps_to_bps(f64::NAN), 0.0);
    }

    #[test]
    fn widescreen_cinemascope_dimensions_classify_accurately() {
        // 2.39:1 cinemascope 1080p YTS/WEB-DL movie is 1920x800 -> must be 1080p, NOT 720p!
        assert_eq!(classify_video_dimensions(1920, 800).as_deref(), Some("1080p"));
        assert_eq!(classify_video_dimensions(1920, 1080).as_deref(), Some("1080p"));
        assert_eq!(classify_video_dimensions(3840, 1600).as_deref(), Some("2160p"));
        assert_eq!(classify_video_dimensions(1280, 534).as_deref(), Some("720p"));
        assert_eq!(classify_video_dimensions(720, 480).as_deref(), Some("480p"));
    }

    #[test]
    fn manual_override_clears_all_quality_and_size_floors() {
        let mut s = AppSettings::default();
        s.minimum_resolution = "1080p".into();
        s.min_size_mb_movie_1080p = 4000;
        let q = QualityRules::for_movie(&s, None).manual_override();
        assert!(q.manual_override);
        assert_eq!(q.minimum, "any");
        assert_eq!(q.min_size_mb_720p, 0);
        assert_eq!(q.min_size_mb_1080p, 0);
        assert_eq!(q.min_size_mb_2160p, 0);
        assert!(meets_min_resolution(Some("480p"), &q.minimum));
    }

    #[test]
    fn stall_tracker_ignores_initializing_hash_check_and_protects_manual_downloads() {
        let t0 = Instant::now();
        let mut last_prog = 0u64;
        let mut last_fetch = 0u64;
        let mut last_at = t0;
        let mb = 1024 * 1024;

        // Resumed 28 GB download hash-checks up to 25 GB during state=initializing:
        assert!(!update_stall_tracker(
            false, false, 25_392 * mb, 0, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(30)
        ));
        assert_eq!(last_prog, 0, "initializing hash-check must not poison last_progress_bytes");

        // Enters live state at 1,229 MB verified:
        assert!(!update_stall_tracker(
            true, false, 1_229 * mb, 7 * mb, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(45)
        ));
        assert_eq!(last_prog, 1_229 * mb);

        // Downloads steadily over 61 minutes (would have tripped old poisoned high-water mark!):
        assert!(!update_stall_tracker(
            true, false, 18_605 * mb, 20_168 * mb, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(3700)
        ));

        // Even if piece completion pauses while chunks are still arriving in fetched_bytes, NOT stalled:
        assert!(!update_stall_tracker(
            true, false, 18_605 * mb, 20_203 * mb, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(7500)
        ));

        // Auto-hunt download with 0 new verified AND 0 new fetched bytes for 60+ min -> stalled:
        assert!(update_stall_tracker(
            true, false, 18_605 * mb, 20_203 * mb, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(7500 + STUCK_NO_PROGRESS_SECS)
        ));

        // Manual download NEVER auto-abandons even after 60+ min idle:
        assert!(!update_stall_tracker(
            true, true, 18_605 * mb, 20_203 * mb, &mut last_prog, &mut last_fetch, &mut last_at, t0 + Duration::from_secs(7500 + STUCK_NO_PROGRESS_SECS * 2)
        ));
    }

    #[test]
    fn movie_multi_resolution_keeps_both_1080p_and_4k_files() {
        let tmp = std::env::temp_dir().join("nightfeed-rs-multi-res-movie-test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let movie = Movie {
            tmdb_id: 1,
            title: "The Hunger Games Sunrise on the Reaping".into(),
            release_year: Some(2026),
            ..Default::default()
        };
        let mut settings = AppSettings::default();
        settings.movie_library_root = tmp.to_string_lossy().to_string();
        settings.movie_library_roots = vec![settings.movie_library_root.clone()];

        let target = DownloadTarget::Movie {
            movie,
            movie_root: settings.movie_library_root.clone(),
        };

        let p1080 = build_dest_path(&target, &settings, "mp4", Some("1080p"));
        let p2160 = build_dest_path(&target, &settings, "mkv", Some("2160p"));
        assert_ne!(p1080, p2160);
        assert!(p1080.file_name().unwrap().to_string_lossy().ends_with(" - 1080p.mp4"));
        assert!(p2160.file_name().unwrap().to_string_lossy().ends_with(" - 2160p.mkv"));

        fs::create_dir_all(p1080.parent().unwrap()).unwrap();
        let legacy = p1080.parent().unwrap().join("The Hunger Games Sunrise on the Reaping (2026).mp4");
        fs::write(&legacy, b"legacy").unwrap();
        fs::write(&p1080, b"1080p-mp4").unwrap();
        fs::write(&p2160, b"4k-mkv").unwrap();

        // Finishing 2160p must NOT delete 1080p or legacy copy:
        remove_replaced_sibling_videos(&target, &p2160, Some("2160p"));
        assert!(p2160.exists());
        assert!(p1080.exists());
        assert!(legacy.exists());

        // Replacing 1080p .mp4 with a new 1080p .mkv replaces ONLY the 1080p .mp4, keeping 2160p + legacy:
        let p1080_mkv = build_dest_path(&target, &settings, "mkv", Some("1080p"));
        fs::write(&p1080_mkv, b"1080p-mkv").unwrap();
        remove_replaced_sibling_videos(&target, &p1080_mkv, Some("1080p"));
        assert!(!p1080.exists());
        assert!(p1080_mkv.exists());
        assert!(p2160.exists());
        assert!(legacy.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cleanup_orphaned_work_dirs_removes_stale_nf_dirs_and_protects_active_and_other_dirs() {
        let tmp = std::env::temp_dir().join("nightfeed-rs-orphan-sweep-test");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let orphan1 = tmp.join("nf-movie-12345");
        let orphan2 = tmp.join("nf-68803-S1E1");
        let active = tmp.join("nf-movie-99999-active");
        let unrelated = tmp.join("MyOtherFolder");

        for d in [&orphan1, &orphan2, &active, &unrelated] {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("data.bin"), vec![0u8; 4096]).unwrap();
        }

        let (removed, freed) = cleanup_orphaned_work_dirs(
            &tmp.to_string_lossy(),
            &[active.clone()],
        );
        assert_eq!(removed, 2);
        assert!(freed >= 8192);
        assert!(!orphan1.exists());
        assert!(!orphan2.exists());
        assert!(active.exists(), "active download work_dir must be preserved");
        assert!(unrelated.exists(), "non-nf-* folder must never be touched");

        let _ = fs::remove_dir_all(&tmp);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn librqbit_session_binds_windows_device_by_ipv4() {
        let tmp = std::env::temp_dir().join("nightfeed-rs-bind-test");
        let _ = fs::create_dir_all(&tmp);
        let opts = SessionOptions {
            bind_device_name: Some("127.0.0.1".into()),
            ipv4_only: true,
            listen: Some(ListenerOptions {
                mode: ListenerMode::TcpAndUtp,
                ipv4_only: true,
                ..Default::default()
            }),
            connect: Some(ConnectionOptions {
                enable_tcp: true,
                peer_opts: Some(PeerConnectionOptions {
                    connect_timeout: Some(Duration::from_secs(3)),
                    read_write_timeout: Some(Duration::from_secs(30)),
                    max_request_window: Some(256),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            dht: None,
            disable_local_service_discovery: true,
            persistence: None,
            ..Default::default()
        };
        let sess = Session::new_with_opts(tmp.clone(), opts)
            .await
            .expect("Windows BindDevice should bind 127.0.0.1 with IP_UNICAST_IF");
        sess.stop().await;
        let _ = fs::remove_dir_all(&tmp);
    }

    /// Live network test: `NF_BIND=<adapter ip/name> cargo test live_bound -- --ignored --nocapture`
    /// Probes egress public IP and connects to real peers of the Ubuntu server ISO swarm
    /// with exactly the production VPN-bound SessionOptions.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn live_bound_peer_connectivity() {
        let bind = std::env::var("NF_BIND").expect("set NF_BIND");
        println!("egress probe: {:?}", probe_bound_egress(&bind).await);

        let tmp = std::env::temp_dir().join("nightfeed-rs-live-test");
        let _ = fs::remove_dir_all(&tmp);
        let _ = fs::create_dir_all(&tmp);
        let opts = SessionOptions {
            bind_device_name: Some(bind.clone()),
            ipv4_only: true,
            disable_local_service_discovery: true,
            trackers: default_trackers(),
            persistence: None,
            ..Default::default()
        };
        let sess = Session::new_with_opts(tmp.clone(), opts).await.expect("session");
        let url = "https://releases.ubuntu.com/noble/ubuntu-24.04.5-live-server-amd64.iso.torrent";
        let resp = sess
            .add_torrent(
                AddTorrent::from_url(url),
                Some(AddTorrentOptions {
                    overwrite: true,
                    ..Default::default()
                }),
            )
            .await
            .expect("add torrent");
        let handle = match resp {
            AddTorrentResponse::Added(_, h) | AddTorrentResponse::AlreadyManaged(_, h) => h,
            _ => panic!("unexpected response"),
        };
        let mut best_live = 0u32;
        for i in 0..45 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let st = handle.stats();
            if let Some(l) = st.live.as_ref() {
                let p = &l.snapshot.peer_stats;
                best_live = best_live.max(p.live);
                if i % 5 == 4 {
                    println!(
                        "t={}s live={} seen={} connecting={} dead={} bytes={}",
                        i + 1,
                        p.live,
                        p.seen,
                        p.connecting,
                        p.dead,
                        l.snapshot.fetched_bytes
                    );
                }
                if p.live >= 3 && l.snapshot.fetched_bytes > 0 {
                    break;
                }
            }
        }
        println!("BEST_LIVE_PEERS={best_live}");
        let _ = sess.delete(librqbit::api::TorrentIdOrHash::Id(handle.id()), true).await;
        sess.stop().await;
        let _ = fs::remove_dir_all(&tmp);
    }
}
