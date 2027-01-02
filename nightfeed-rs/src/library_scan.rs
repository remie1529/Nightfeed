//! Read-only library folder scanner & mass importer (mirrors `electron/services/library-scan.ts`)
//! plus manual magnet URI & `.torrent` file parser (mirrors `electron/services/manual-torrent.ts`).

use crate::imdb;
use crate::nfo;
use crate::search::{build_magnet, extract_info_hash};
use crate::store::{episode_key, refresh_show_local_statuses};
use crate::tvmaze;
use crate::types::{AppSettings, Movie, Show};
use anyhow::{anyhow, Result};
use regex::Regex;
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const VIDEO_EXTS: &[&str] = &["mkv", "mp4", "avi", "m4v", "mov", "wmv", "ts", "flv", "webm"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanScope {
    Tv,
    Movies,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMatchStatus {
    WillAdd,
    AlreadyInLibrary,
    NoMatch,
    Ambiguous,
}

#[derive(Debug, Clone)]
pub struct ScanAltMatch {
    pub id: i64,
    pub name: String,
    pub year: Option<i32>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct FolderScanCandidate {
    pub id: String,
    pub is_movie: bool,
    pub folder_name: String,
    pub folder_path: String,
    pub parsed_title: String,
    pub parsed_year: Option<i32>,
    pub status: ScanMatchStatus,
    pub note: String,
    pub match_id: Option<i64>,
    pub match_name: Option<String>,
    pub match_year: Option<i32>,
    pub alternatives: Vec<ScanAltMatch>,
    pub is_loose_file: bool,
    pub selected: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct FolderScanPreview {
    pub scope: ScanScope,
    pub candidates: Vec<FolderScanCandidate>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FolderScanImportOutcome {
    pub added_shows: Vec<Show>,
    pub added_movies: Vec<Movie>,
    pub new_overrides: HashMap<String, String>,
    pub skipped: usize,
    pub failed: usize,
    pub errors: Vec<String>,
}

fn norm_title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_sp = true;
    for ch in s.chars() {
        match ch {
            '\'' | '\u{2019}' | '\u{2018}' => continue,
            '&' => {
                if !prev_sp {
                    out.push(' ');
                }
                out.push_str("and ");
                prev_sp = true;
            }
            c if c.is_alphanumeric() => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
                prev_sp = false;
            }
            _ => {
                if !prev_sp {
                    out.push(' ');
                    prev_sp = true;
                }
            }
        }
    }
    out.trim().to_string()
}

fn norm_path(p: &str) -> String {
    p.trim().trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn is_season_folder(name: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^(?:season|seizoen|staffel|series|s)\s*0*\d+$").unwrap())
        .is_match(name.trim())
}

fn is_video(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| VIDEO_EXTS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn parse_movie_folder_name(raw: &str) -> (String, Option<i32>) {
    static RE_PAREN: OnceLock<Regex> = OnceLock::new();
    static RE_TRAIL: OnceLock<Regex> = OnceLock::new();
    let bare = Path::new(raw)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(raw)
        .trim();
    if let Some(c) = RE_PAREN
        .get_or_init(|| Regex::new(r"^(.*?)\s*[\(\[](\d{4})[\)\]]\s*$").unwrap())
        .captures(bare)
    {
        if let Ok(y) = c[2].parse::<i32>() {
            if (1900..=2100).contains(&y) {
                return (c[1].replace(['.', '_'], " ").trim().to_string(), Some(y));
            }
        }
    }
    if let Some(c) = RE_TRAIL
        .get_or_init(|| Regex::new(r"^(.*?)[.\s_-]+(\d{4})(?:\b.*)?$").unwrap())
        .captures(bare)
    {
        if let Ok(y) = c[2].parse::<i32>() {
            if (1900..=2100).contains(&y) && !c[1].trim().is_empty() {
                return (c[1].replace(['.', '_'], " ").trim().to_string(), Some(y));
            }
        }
    }
    (bare.replace(['.', '_'], " ").trim().to_string(), None)
}

fn score_title_match(want_norm: &str, cand_name: &str, want_year: Option<i32>, cand_year: Option<i32>) -> i32 {
    let cn = norm_title(cand_name);
    let mut score = if cn == want_norm {
        100
    } else if cn.starts_with(want_norm) || want_norm.starts_with(&cn) {
        80
    } else if cn.contains(want_norm) || want_norm.contains(&cn) {
        60
    } else {
        20
    };
    if let (Some(wy), Some(cy)) = (want_year, cand_year) {
        if wy == cy {
            score += 25;
        } else if (wy - cy).abs() == 1 {
            score += 5;
        } else {
            score -= 30;
        }
    }
    score
}

fn unique_roots(list: &[String], primary: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for r in list.iter().map(|s| s.as_str()).chain(std::iter::once(primary)) {
        let t = r.trim();
        if t.is_empty() {
            continue;
        }
        if seen.insert(norm_path(t)) {
            out.push(t.to_string());
        }
    }
    out
}

pub async fn scan_library_folders(
    scope: ScanScope,
    settings: AppSettings,
    existing_shows: Vec<Show>,
    existing_movies: Vec<Movie>,
    on_progress: impl Fn(String) + Send + 'static,
) -> FolderScanPreview {
    let mut candidates = Vec::new();
    let mut errors = Vec::new();
    let mut cid_counter = 1usize;

    // 1. Scan TV roots
    if scope == ScanScope::Tv || scope == ScanScope::Both {
        let tv_roots = unique_roots(&settings.library_roots, &settings.library_root);
        let mut tv_folders: Vec<(String, String)> = Vec::new();
        let mut seen_norm = HashSet::new();
        for root in &tv_roots {
            match fs::read_dir(root) {
                Ok(entries) => {
                    for ent in entries.flatten() {
                        let p = ent.path();
                        if !p.is_dir() {
                            continue;
                        }
                        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                            continue;
                        };
                        if name.starts_with('.') || is_season_folder(name) {
                            continue;
                        }
                        let key = norm_title(name);
                        if !key.is_empty() && seen_norm.insert(key) {
                            tv_folders.push((name.to_string(), p.to_string_lossy().to_string()));
                        }
                    }
                }
                Err(e) => errors.push(format!("Could not read TV folder {}: {}", root, e)),
            }
        }

        let total = tv_folders.len();
        for (idx, (fname, fpath)) in tv_folders.into_iter().enumerate() {
            on_progress(format!("Scanning TV folders ({}/{})… {}", idx + 1, total, fname));
            let (parsed_title, parsed_year) = parse_movie_folder_name(&fname);
            let want_norm = norm_title(&parsed_title);
            let tracked = existing_shows.iter().find(|s| {
                s.library_path
                    .as_deref()
                    .map(|lp| norm_path(lp) == norm_path(&fpath))
                    .unwrap_or(false)
                    || norm_title(&s.name) == want_norm
                    || norm_title(&s.name) == norm_title(&fname)
            });

            let cid = format!("tv-{}", cid_counter);
            cid_counter += 1;
            if let Some(s) = tracked {
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: false,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: ScanMatchStatus::AlreadyInLibrary,
                    note: "Already tracked".into(),
                    match_id: Some(s.tmdb_id),
                    match_name: Some(s.name.clone()),
                    match_year: s
                        .first_air_date
                        .as_deref()
                        .and_then(|d| d.get(0..4))
                        .and_then(|y| y.parse().ok()),
                    alternatives: Vec::new(),
                    is_loose_file: false,
                    selected: false,
                });
                continue;
            }

            let hits = tvmaze::search_shows(&parsed_title).await.unwrap_or_default();
            tokio::time::sleep(std::time::Duration::from_millis(110)).await;
            let mut scored: Vec<(i32, ScanAltMatch)> = hits
                .into_iter()
                .map(|h| {
                    let yr = h
                        .first_air_date
                        .as_deref()
                        .and_then(|d| d.get(0..4))
                        .and_then(|y| y.parse::<i32>().ok());
                    let sc = score_title_match(&want_norm, &h.name, parsed_year, yr);
                    (
                        sc,
                        ScanAltMatch {
                            id: h.id,
                            name: h.name,
                            year: yr,
                        },
                    )
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0));

            if let Some((best_sc, best)) = scored.first().cloned() {
                let second_sc = scored.get(1).map(|x| x.0).unwrap_or(-999);
                let is_ambiguous = best_sc < 95 || (best_sc - second_sc) < 15;
                let alts: Vec<ScanAltMatch> =
                    scored.into_iter().take(5).map(|(_, a)| a).collect();
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: false,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: if is_ambiguous {
                        ScanMatchStatus::Ambiguous
                    } else {
                        ScanMatchStatus::WillAdd
                    },
                    note: if is_ambiguous {
                        "Multiple close matches — confirm below".into()
                    } else {
                        "Exact TVMaze match".into()
                    },
                    match_id: Some(best.id),
                    match_name: Some(best.name),
                    match_year: best.year,
                    alternatives: alts,
                    is_loose_file: false,
                    selected: true,
                });
            } else {
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: false,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: ScanMatchStatus::NoMatch,
                    note: "No TVMaze match found".into(),
                    match_id: None,
                    match_name: None,
                    match_year: None,
                    alternatives: Vec::new(),
                    is_loose_file: false,
                    selected: false,
                });
            }
        }
    }

    // 2. Scan Movie roots (subfolders + loose video files)
    if scope == ScanScope::Movies || scope == ScanScope::Both {
        let movie_roots = unique_roots(&settings.movie_library_roots, &settings.movie_library_root);
        let mut movie_items: Vec<(String, String, bool)> = Vec::new();
        for root in &movie_roots {
            match fs::read_dir(root) {
                Ok(entries) => {
                    for ent in entries.flatten() {
                        let p = ent.path();
                        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                            continue;
                        };
                        if name.starts_with('.') {
                            continue;
                        }
                        if p.is_dir() {
                            movie_items.push((name.to_string(), p.to_string_lossy().to_string(), false));
                        } else if p.is_file() && is_video(&p) {
                            movie_items.push((name.to_string(), p.to_string_lossy().to_string(), true));
                        }
                    }
                }
                Err(e) => errors.push(format!("Could not read Movie folder {}: {}", root, e)),
            }
        }

        let total = movie_items.len();
        for (idx, (fname, fpath, is_loose)) in movie_items.into_iter().enumerate() {
            on_progress(format!("Scanning Movie folders ({}/{})… {}", idx + 1, total, fname));
            let (parsed_title, parsed_year) = parse_movie_folder_name(&fname);
            let want_norm = norm_title(&parsed_title);
            let tracked = existing_movies.iter().find(|m| {
                m.local_path
                    .as_deref()
                    .map(|lp| norm_path(lp) == norm_path(&fpath))
                    .unwrap_or(false)
                    || m.library_path
                        .as_deref()
                        .map(|lp| norm_path(lp) == norm_path(&fpath))
                        .unwrap_or(false)
                    || (norm_title(&m.title) == want_norm
                        && match (parsed_year, m.release_year) {
                            (Some(py), Some(my)) => (py - my).abs() <= 1,
                            _ => true,
                        })
            });

            let cid = format!("mov-{}", cid_counter);
            cid_counter += 1;
            if let Some(m) = tracked {
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: true,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: ScanMatchStatus::AlreadyInLibrary,
                    note: "Already tracked".into(),
                    match_id: Some(m.tmdb_id),
                    match_name: Some(m.title.clone()),
                    match_year: m.release_year,
                    alternatives: Vec::new(),
                    is_loose_file: is_loose,
                    selected: false,
                });
                continue;
            }

            let query = match parsed_year {
                Some(y) => format!("{} {}", parsed_title, y),
                None => parsed_title.clone(),
            };
            let hits = imdb::search_movies(&query).await.unwrap_or_default();
            tokio::time::sleep(std::time::Duration::from_millis(130)).await;
            let mut scored: Vec<(i32, ScanAltMatch)> = hits
                .into_iter()
                .map(|h| {
                    let sc = score_title_match(&want_norm, &h.title, parsed_year, h.release_year);
                    (
                        sc,
                        ScanAltMatch {
                            id: h.id,
                            name: h.title,
                            year: h.release_year,
                        },
                    )
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0));

            if let Some((best_sc, best)) = scored.first().cloned() {
                let second_sc = scored.get(1).map(|x| x.0).unwrap_or(-999);
                let is_ambiguous = best_sc < 95 || (best_sc - second_sc) < 15;
                let alts: Vec<ScanAltMatch> =
                    scored.into_iter().take(5).map(|(_, a)| a).collect();
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: true,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: if is_ambiguous {
                        ScanMatchStatus::Ambiguous
                    } else {
                        ScanMatchStatus::WillAdd
                    },
                    note: if is_ambiguous {
                        "Multiple close matches — confirm below".into()
                    } else {
                        "Exact IMDb match".into()
                    },
                    match_id: Some(best.id),
                    match_name: Some(best.name),
                    match_year: best.year,
                    alternatives: alts,
                    is_loose_file: is_loose,
                    selected: true,
                });
            } else {
                candidates.push(FolderScanCandidate {
                    id: cid,
                    is_movie: true,
                    folder_name: fname,
                    folder_path: fpath,
                    parsed_title,
                    parsed_year,
                    status: ScanMatchStatus::NoMatch,
                    note: "No IMDb match found".into(),
                    match_id: None,
                    match_name: None,
                    match_year: None,
                    alternatives: Vec::new(),
                    is_loose_file: is_loose,
                    selected: false,
                });
            }
        }
    }

    FolderScanPreview {
        scope,
        candidates,
        errors,
    }
}

/// Import selected scan candidates (TV shows automatically mark missing past episodes as `ignored`
/// so historical episodes aren't mass-downloaded after import, matching Electron).
pub async fn import_scan_candidates(
    items: Vec<FolderScanCandidate>,
    settings: AppSettings,
    existing_overrides: HashMap<String, String>,
    on_progress: impl Fn(String) + Send + 'static,
) -> FolderScanImportOutcome {
    let mut added_shows = Vec::new();
    let mut added_movies = Vec::new();
    let mut new_overrides = HashMap::new();
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut errors = Vec::new();

    let selected: Vec<FolderScanCandidate> = items
        .into_iter()
        .filter(|c| c.selected && c.match_id.is_some())
        .collect();
    let total = selected.len();

    for (idx, c) in selected.into_iter().enumerate() {
        let Some(mid) = c.match_id else {
            skipped += 1;
            continue;
        };
        on_progress(format!(
            "Importing ({}/{})… {}",
            idx + 1,
            total,
            c.match_name.as_deref().unwrap_or(&c.folder_name)
        ));

        if !c.is_movie {
            match tvmaze::fetch_show_with_episodes(mid).await {
                Ok(mut show) => {
                    show.library_path = Some(c.folder_path.clone());
                    let mut combined_ov = existing_overrides.clone();
                    refresh_show_local_statuses(&mut show, &settings, &combined_ov);
                    // Mark already-aired episodes without local files as `ignored` (matches Electron)
                    for season in &mut show.seasons {
                        for ep in &mut season.episodes {
                            if ep.status == "missing" || ep.status == "aired" {
                                ep.status = "ignored".into();
                                let k = episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
                                new_overrides.insert(k.clone(), "ignored".into());
                                combined_ov.insert(k, "ignored".into());
                            }
                        }
                    }
                    let _ = nfo::ensure_tvshow_nfo(&show, &settings);
                    added_shows.push(show);
                }
                Err(e) => {
                    failed += 1;
                    errors.push(format!("{}: {}", c.folder_name, e));
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        } else {
            match imdb::fetch_movie_detail(mid, c.match_name.as_deref(), None, c.match_year).await {
                Ok(mut movie) => {
                    if c.is_loose_file {
                        movie.local_path = Some(c.folder_path.clone());
                        movie.status = "downloaded".into();
                    } else {
                        movie.library_path = Some(c.folder_path.clone());
                        if let Some(lp) = crate::store::find_local_movie(&movie, &settings) {
                            movie.local_path = Some(lp);
                            movie.status = "downloaded".into();
                        }
                    }
                    added_movies.push(movie);
                }
                Err(e) => {
                    failed += 1;
                    errors.push(format!("{}: {}", c.folder_name, e));
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        }
    }

    FolderScanImportOutcome {
        added_shows,
        added_movies,
        new_overrides,
        skipped,
        failed,
        errors,
    }
}

// ---------------------------------------------------------------------------
// Manual Magnet & `.torrent` File Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualMediaKind {
    Auto,
    TvShow,
    Movie,
}

#[derive(Debug, Clone)]
pub struct ParsedManualTorrent {
    pub display_name: String,
    /// False when a bare magnet link had no `&dn=` parameter and fell back to the raw infoHash.
    pub has_display_name: bool,
    pub magnet: String,
    pub torrent_bytes: Option<Vec<u8>>,
    pub source_torrent_file: Option<PathBuf>,
    pub parsed_title: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub year: Option<i32>,
}

impl ParsedManualTorrent {
    /// Populate metadata parsed from live torrent metadata (`list_only`) when a bare magnet
    /// had no `&dn=` parameter (or when a multi-file torrent's video filename has `SxxExx`).
    pub fn apply_metadata_name(&mut self, name: &str, file_names: &[String]) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.display_name = trimmed.to_string();
            self.has_display_name = true;
            let (title, s, e, y) = parse_release_title_metadata(trimmed);
            self.parsed_title = title;
            self.season = s;
            self.episode = e;
            self.year = y;
        }
        // If torrent name didn't expose SxxExx (e.g. generic folder name), scan video filenames.
        if self.season.is_none() || self.episode.is_none() {
            for fname in file_names {
                let (_, fs, fe, fy) = parse_release_title_metadata(fname);
                if fs.is_some() && fe.is_some() {
                    if self.parsed_title.is_empty() {
                        let (ft, _, _, _) = parse_release_title_metadata(fname);
                        if !ft.is_empty() {
                            self.parsed_title = ft;
                        }
                    }
                    if self.season.is_none() {
                        self.season = fs;
                    }
                    if self.episode.is_none() {
                        self.episode = fe;
                    }
                    break;
                }
                if self.year.is_none() && fy.is_some() {
                    self.year = fy;
                }
            }
        }
    }
}

fn strip_release_noise(raw: &str) -> String {
    static RE_NOISE: OnceLock<Regex> = OnceLock::new();
    let re = RE_NOISE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:2160p|1080p|720p|480p|4k|uhd|hdr10\+?|hdr|dv|dolby|web[- ]?dl|webrip|bluray|blu[- ]?ray|bdrip|brrip|hdrip|dvdrip|hdtv|remux|x264|x265|h\.?264|h\.?265|hevc|av1|aac|ddp|ac3|atmos|10bit|proper|repack|extended|unrated|directors\.?cut)\b.*$")
            .unwrap()
    });
    re.replace(raw, "")
        .trim()
        .trim_end_matches(['(', '[', '-', ' '])
        .trim()
        .to_string()
}

fn parse_release_title_metadata(raw_name: &str) -> (String, Option<i32>, Option<i32>, Option<i32>) {
    static RE_SE: OnceLock<Regex> = OnceLock::new();
    static RE_X: OnceLock<Regex> = OnceLock::new();
    static RE_SEASON_ONLY: OnceLock<Regex> = OnceLock::new();
    static RE_YEAR: OnceLock<Regex> = OnceLock::new();

    let clean = raw_name.replace(['.', '_', '+'], " ");
    if let Some(cap) = RE_SE
        .get_or_init(|| Regex::new(r"(?i)^(.*?)\bS(\d{1,2})E(\d{1,3})\b").unwrap())
        .captures(&clean)
    {
        let title = strip_release_noise(cap[1].trim().trim_end_matches('-').trim());
        let s = cap[2].parse::<i32>().ok();
        let e = cap[3].parse::<i32>().ok();
        return (title, s, e, None);
    }
    if let Some(cap) = RE_X
        .get_or_init(|| Regex::new(r"(?i)^(.*?)\b(\d{1,2})x(\d{1,3})\b").unwrap())
        .captures(&clean)
    {
        let title = strip_release_noise(cap[1].trim().trim_end_matches('-').trim());
        let s = cap[2].parse::<i32>().ok();
        let e = cap[3].parse::<i32>().ok();
        return (title, s, e, None);
    }
    if let Some(cap) = RE_SEASON_ONLY
        .get_or_init(|| Regex::new(r"(?i)^(.*?)\b(?:S(\d{1,2})|Season\s+(\d{1,2}))\b").unwrap())
        .captures(&clean)
    {
        let title = strip_release_noise(cap[1].trim().trim_end_matches('-').trim());
        let s = cap
            .get(2)
            .or_else(|| cap.get(3))
            .and_then(|m| m.as_str().parse::<i32>().ok());
        if !title.is_empty() && s.is_some() {
            return (title, s, None, None);
        }
    }
    if let Some(cap) = RE_YEAR
        .get_or_init(|| Regex::new(r"^(.*?)\b(19\d{2}|20\d{2})\b").unwrap())
        .captures(&clean)
    {
        let title = strip_release_noise(
            cap[1]
                .trim()
                .trim_end_matches(['(', '[', '-'])
                .trim(),
        );
        let y = cap[2].parse::<i32>().ok();
        if !title.is_empty() {
            return (title, None, None, y);
        }
    }
    (strip_release_noise(clean.trim()), None, None, None)
}

pub fn parse_manual_magnet(magnet: &str) -> Result<ParsedManualTorrent> {
    let trimmed = magnet.trim();
    if !trimmed.to_ascii_lowercase().starts_with("magnet:?") {
        return Err(anyhow!("Magnet link must start with magnet:?"));
    }
    let hash = extract_info_hash(trimmed);
    if hash.is_empty() {
        return Err(anyhow!("Could not find an infoHash (btih) in magnet link"));
    }
    static RE_DN: OnceLock<Regex> = OnceLock::new();
    let decoded_dn = RE_DN
        .get_or_init(|| Regex::new(r"(?i)[?&]dn=([^&]+)").unwrap())
        .captures(trimmed)
        .and_then(|c| urlencoding::decode(&c[1]).ok().map(|s| s.into_owned()))
        .map(|s| s.replace('+', " ").trim().to_string())
        .filter(|s| !s.is_empty());
    let has_display_name = decoded_dn.is_some();
    let dn = decoded_dn.unwrap_or_else(|| hash.clone());
    let (parsed_title, season, episode, year) = if has_display_name {
        parse_release_title_metadata(&dn)
    } else {
        (String::new(), None, None, None)
    };
    Ok(ParsedManualTorrent {
        display_name: dn,
        has_display_name,
        magnet: trimmed.to_string(),
        torrent_bytes: None,
        source_torrent_file: None,
        parsed_title,
        season,
        episode,
        year,
    })
}

/// Minimal bencode scanner to extract `info` byte span (for SHA1 infoHash) and `info.name`.
fn skip_bencode(data: &[u8], pos: usize) -> Option<usize> {
    let &b = data.get(pos)?;
    match b {
        b'i' => {
            let rel = data[pos + 1..].iter().position(|&c| c == b'e')?;
            Some(pos + 1 + rel + 1)
        }
        b'l' => {
            let mut p = pos + 1;
            while *data.get(p)? != b'e' {
                p = skip_bencode(data, p)?;
            }
            Some(p + 1)
        }
        b'd' => {
            let mut p = pos + 1;
            while *data.get(p)? != b'e' {
                p = skip_bencode(data, p)?;
                p = skip_bencode(data, p)?;
            }
            Some(p + 1)
        }
        b'0'..=b'9' => {
            let colon = data[pos..].iter().position(|&c| c == b':')?;
            let len: usize = std::str::from_utf8(&data[pos..pos + colon]).ok()?.parse().ok()?;
            let end = pos + colon + 1 + len;
            if end <= data.len() { Some(end) } else { None }
        }
        _ => None,
    }
}

fn read_bencode_str(data: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let colon = data.get(pos..)?.iter().position(|&c| c == b':')?;
    let len: usize = std::str::from_utf8(&data[pos..pos + colon]).ok()?.parse().ok()?;
    let start = pos + colon + 1;
    let end = start.checked_add(len)?;
    if end <= data.len() {
        Some((&data[start..end], end))
    } else {
        None
    }
}

fn extract_torrent_info_hash_and_name(data: &[u8]) -> Option<(String, Option<String>)> {
    if data.first() != Some(&b'd') {
        return None;
    }
    let mut p = 1usize;
    while *data.get(p)? != b'e' {
        let (key, val_start) = read_bencode_str(data, p)?;
        let val_end = skip_bencode(data, val_start)?;
        if key == b"info" {
            let info_slice = &data[val_start..val_end];
            let mut hasher = Sha1::new();
            hasher.update(info_slice);
            let hash = hex::encode(hasher.finalize());
            // Extract `name` inside `info` dict
            let mut name_opt = None;
            if info_slice.first() == Some(&b'd') {
                let mut ip = 1usize;
                while ip < info_slice.len() && info_slice[ip] != b'e' {
                    let Some((ik, iv_start)) = read_bencode_str(info_slice, ip) else {
                        break;
                    };
                    let Some(iv_end) = skip_bencode(info_slice, iv_start) else {
                        break;
                    };
                    if ik == b"name" {
                        if let Some((nb, _)) = read_bencode_str(info_slice, iv_start) {
                            name_opt = Some(String::from_utf8_lossy(nb).to_string());
                        }
                        break;
                    }
                    ip = iv_end;
                }
            }
            return Some((hash, name_opt));
        }
        p = val_end;
    }
    None
}

pub fn parse_manual_torrent_file(path: &Path) -> Result<ParsedManualTorrent> {
    let bytes = fs::read(path).map_err(|e| anyhow!("Could not read .torrent file: {}", e))?;
    let (hash, name_opt) = extract_torrent_info_hash_and_name(&bytes)
        .ok_or_else(|| anyhow!("Invalid .torrent file (could not parse info dictionary)"))?;
    let display_name = name_opt
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| hash.clone());
    let magnet = build_magnet(&hash, &display_name);
    let (parsed_title, season, episode, year) = parse_release_title_metadata(&display_name);
    Ok(ParsedManualTorrent {
        display_name,
        has_display_name: true,
        magnet,
        torrent_bytes: Some(bytes),
        source_torrent_file: Some(path.to_path_buf()),
        parsed_title,
        season,
        episode,
        year,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manual_magnet_and_bencode_torrent_file() {
        let m = parse_manual_magnet(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Bad.Monkey.S02E05.1080p.WEB-DL.mkv",
        )
        .unwrap();
        assert!(m.has_display_name);
        assert_eq!(m.parsed_title, "Bad Monkey");
        assert_eq!(m.season, Some(2));
        assert_eq!(m.episode, Some(5));

        // Bare magnet without &dn= falls back cleanly to metadata preview
        let mut bare = parse_manual_magnet(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567",
        )
        .unwrap();
        assert!(!bare.has_display_name);
        assert!(bare.parsed_title.is_empty());
        bare.apply_metadata_name(
            "Bad.Monkey.S02.1080p.WEB-DL",
            &["Bad.Monkey.S02E05.1080p.WEB-DL.mkv".to_string()],
        );
        assert!(bare.has_display_name);
        assert_eq!(bare.parsed_title, "Bad Monkey");
        assert_eq!(bare.season, Some(2));
        assert_eq!(bare.episode, Some(5));

        // Quality-tagged movie without explicit year strips release noise
        let m2 = parse_manual_magnet(
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=The.Matrix.1080p.BluRay.x264-GROUP",
        )
        .unwrap();
        assert_eq!(m2.parsed_title, "The Matrix");
        assert_eq!(m2.season, None);
        assert_eq!(m2.episode, None);

        // Minimal valid bencode: d4:infod4:name26:Inception.2010.1080p.mkv12:piece lengthi16384eee
        let bencode = b"d4:infod4:name24:Inception.2010.1080p.mkv12:piece lengthi16384eee";
        let (hash, name) = extract_torrent_info_hash_and_name(bencode).unwrap();
        assert_eq!(hash.len(), 40);
        assert_eq!(name.as_deref(), Some("Inception.2010.1080p.mkv"));
        let (title, s, e, y) = parse_release_title_metadata(name.as_deref().unwrap());
        assert_eq!(title, "Inception");
        assert_eq!(s, None);
        assert_eq!(e, None);
        assert_eq!(y, Some(2010));
    }
}
