use crate::search::{
    detect_resolution, extract_info_hash, filter_quality_results, resolution_rank,
    search_episode_torrents, search_movie_torrents, summarize_auto_rejects,
};
use crate::store::{append_log, scan_all_local_statuses};
use crate::torrent_engine::{DownloadTarget, StartDownloadRequest};
use crate::types::{AppData, Episode, Movie, QualityRules, TorrentCandidate};
use chrono::{Datelike, DateTime, Local, Utc};
use std::collections::HashSet;
use std::path::Path;

pub fn tried_episode_key(show_id: i64, season: i32, episode: i32) -> String {
    format!("ep:{}:{}:{}", show_id, season, episode)
}

pub fn tried_movie_key(movie_id: i64) -> String {
    format!("movie:{}", movie_id)
}

pub fn pick_next_candidate(
    candidates: &[TorrentCandidate],
    tried: &HashSet<String>,
    current_magnet: &str,
) -> Option<TorrentCandidate> {
    for c in candidates {
        if c.magnet.is_empty() {
            continue;
        }
        let h = c
            .info_hash
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| extract_info_hash(&c.magnet));
        if !h.is_empty() && tried.contains(&h) {
            continue;
        }
        if c.magnet == current_magnet {
            continue;
        }
        return Some(c.clone());
    }
    None
}

/// Resolve known resolution from stored `downloaded_resolution` (ffprobe) or filename.
fn known_local_resolution(stored: Option<&str>, local_path: Option<&str>) -> Option<String> {
    if let Some(s) = stored.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    local_path
        .and_then(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
        .and_then(detect_resolution)
}

/// True when an already-downloaded file has a known resolution strictly lower than `preferred`.
fn needs_quality_upgrade(current_res: Option<&str>, preferred: &str) -> bool {
    let cur_rank = resolution_rank(current_res);
    let pref_rank = resolution_rank(Some(preferred));
    cur_rank > 0 && cur_rank < pref_rank
}

/// Returns true if an episode has aired AND passed `auto_download_delay_minutes` (when an
/// `airStamp` / `airstamp` RFC3339 timestamp is available from TVMaze/Electron).
fn episode_ready_for_hunt(ep: &Episode, today: &str, delay_minutes: u64) -> bool {
    if ep.status != "missing" && ep.status != "aired" {
        return false;
    }
    if let Some(ref air) = ep.air_date {
        if !air.is_empty() && air.as_str() > today {
            return false;
        }
    }
    if delay_minutes > 0 {
        let stamp_opt = ep
            .extra
            .get("airStamp")
            .or_else(|| ep.extra.get("airstamp"))
            .and_then(|v| v.as_str());
        if let Some(stamp) = stamp_opt {
            if let Ok(aired_at) = DateTime::parse_from_rfc3339(stamp) {
                let ready_at = aired_at.with_timezone(&Utc)
                    + chrono::Duration::minutes(delay_minutes as i64);
                if Utc::now() < ready_at {
                    return false;
                }
            }
        }
    }
    true
}

/// Returns true if a movie has already been released (so future/upcoming theatrical movies
/// like a 2027 film in 2026 are never auto-hunted).
fn movie_ready_for_hunt(movie: &Movie, today: &str, current_year: i32) -> bool {
    if let Some(ref rel) = movie.release_date {
        let t = rel.trim();
        if t.len() >= 10 && t > today {
            return false;
        }
    }
    if let Some(y) = movie.release_year {
        if y > current_year {
            return false;
        }
    }
    true
}

/// Plan missing episode & movie downloads using the exact settings & tried hashes from `torrent-data.json`.
pub async fn plan_auto_hunt(
    mut data: AppData,
    busy_episodes: HashSet<(i64, i32, i32)>,
    busy_movies: HashSet<i64>,
) -> Vec<StartDownloadRequest> {
    let now_local = Local::now();
    let today = now_local.format("%Y-%m-%d").to_string();
    let current_year = now_local.year();

    // Refresh local statuses on a blocking thread (fast 1-pass across ALL configured TV & movie
    // library roots) so episodes that aired today flip `upcoming` -> `missing` and files already
    // on disk are never re-downloaded.
    let data = tokio::task::spawn_blocking(move || {
        scan_all_local_statuses(
            &mut data.shows,
            &mut data.movies,
            &data.settings,
            &data.episode_overrides,
        );
        data
    })
    .await
    .unwrap_or_default();

    let settings = &data.settings;
    let delay_min = settings.auto_download_delay_minutes;
    let tv_root = settings
        .library_roots
        .first()
        .cloned()
        .unwrap_or_else(|| settings.library_root.clone());
    let movie_root = settings
        .movie_library_roots
        .first()
        .cloned()
        .unwrap_or_else(|| settings.movie_library_root.clone());

    let missing_ep_count: usize = data
        .shows
        .iter()
        .filter(|s| s.monitored != Some(false))
        .flat_map(|s| s.seasons.iter().flat_map(|se| se.episodes.iter()))
        .filter(|ep| episode_ready_for_hunt(ep, &today, delay_min))
        .count();
    let missing_movie_count: usize = data
        .movies
        .iter()
        .filter(|m| {
            m.monitored != Some(false)
                && m.status != "downloaded"
                && movie_ready_for_hunt(m, &today, current_year)
        })
        .count();
    append_log(
        "hunt",
        &format!(
            "Auto hunt start: {} show(s) ({} missing episode(s)), {} missing movie(s)",
            data.shows.len(),
            missing_ep_count,
            missing_movie_count
        ),
    );

    let mut intents: Vec<StartDownloadRequest> = Vec::new();
    let max_per_run = 8usize;

    if !tv_root.trim().is_empty() {
        'shows: for show in &data.shows {
            if show.monitored == Some(false) {
                continue;
            }
            let rules = QualityRules::for_episode(settings, Some(show));
            for season in &show.seasons {
                for ep in &season.episodes {
                    if intents.len() >= max_per_run {
                        break 'shows;
                    }
                    if !episode_ready_for_hunt(ep, &today, delay_min) {
                        continue;
                    }
                    if busy_episodes.contains(&(show.tmdb_id, ep.season_number, ep.episode_number)) {
                        continue;
                    }
                    let tkey = tried_episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
                    let tried_list = data.tried_torrents.get(&tkey).cloned().unwrap_or_default();
                    let tried_set: HashSet<String> =
                        tried_list.iter().map(|h| h.to_ascii_lowercase()).collect();

                    let results = search_episode_torrents(
                        settings,
                        &show.name,
                        ep.season_number,
                        ep.episode_number,
                        &rules.preferred,
                        show.imdb_id.as_deref(),
                    )
                    .await;
                    let untried: Vec<_> = results
                        .iter()
                        .filter(|r| !tried_set.contains(&r.info_hash))
                        .cloned()
                        .collect();
                    let tried_skipped = results.len().saturating_sub(untried.len());
                    let healthy = filter_quality_results(&untried, false, &rules, false);
                    if let Some(best) = healthy.first() {
                        append_log(
                            "hunt",
                            &format!(
                                "Planned episode: {} S{:02}E{:02} -> {} ({} seeds)",
                                show.name, ep.season_number, ep.episode_number, best.title, best.seeders
                            ),
                        );
                        let candidates = healthy
                            .iter()
                            .map(|r| TorrentCandidate {
                                magnet: r.magnet.clone(),
                                info_hash: Some(r.info_hash.clone()),
                                title: Some(r.title.clone()),
                            })
                            .collect();
                        intents.push(StartDownloadRequest {
                            magnet: best.magnet.clone(),
                            target: DownloadTarget::Episode {
                                show: show.clone(),
                                season: ep.season_number,
                                episode: ep.episode_number,
                                episode_title: ep.name.clone(),
                                library_root: tv_root.clone(),
                            },
                            quality: rules.clone(),
                            candidates,
                            tried_hashes: tried_list,
                            resume_work_dir: None,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                    } else if results.is_empty() {
                        append_log(
                            "hunt",
                            &format!(
                                "No torrent results: {} S{:02}E{:02}",
                                show.name, ep.season_number, ep.episode_number
                            ),
                        );
                    } else {
                        let summary = summarize_auto_rejects(&untried, false, &rules, false, tried_skipped);
                        append_log(
                            "hunt",
                            &format!(
                                "Skipped {} S{:02}E{:02}: {} ({} raw hit(s))",
                                show.name,
                                ep.season_number,
                                ep.episode_number,
                                summary,
                                results.len()
                            ),
                        );
                    }
                }
            }
        }
    }

    // Quality upgrade hunting for already-downloaded TV episodes below preferred resolution
    // (opt-in via Settings -> Downloads & Auto -> "Auto-upgrade lower-resolution downloads")
    if settings.auto_upgrade_enabled && !tv_root.trim().is_empty() && intents.len() < max_per_run {
        'upgrade_shows: for show in &data.shows {
            if show.monitored == Some(false) {
                continue;
            }
            let rules = QualityRules::for_episode(settings, Some(show));
            for season in &show.seasons {
                for ep in &season.episodes {
                    if intents.len() >= max_per_run {
                        break 'upgrade_shows;
                    }
                    if ep.status != "downloaded" {
                        continue;
                    }
                    let ek = crate::store::episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
                    if data.episode_overrides.get(&ek).map(|s| s.as_str()) == Some("ignored") {
                        continue;
                    }
                    let cur_res = known_local_resolution(
                        ep.downloaded_resolution.as_deref(),
                        ep.local_path.as_deref(),
                    );
                    if !needs_quality_upgrade(cur_res.as_deref(), &rules.preferred) {
                        continue;
                    }
                    if busy_episodes.contains(&(show.tmdb_id, ep.season_number, ep.episode_number)) {
                        continue;
                    }
                    let tkey = tried_episode_key(show.tmdb_id, ep.season_number, ep.episode_number);
                    let tried_list = data.tried_torrents.get(&tkey).cloned().unwrap_or_default();
                    let tried_set: HashSet<String> =
                        tried_list.iter().map(|h| h.to_ascii_lowercase()).collect();

                    let results = search_episode_torrents(
                        settings,
                        &show.name,
                        ep.season_number,
                        ep.episode_number,
                        &rules.preferred,
                        show.imdb_id.as_deref(),
                    )
                    .await;
                    let untried: Vec<_> = results
                        .iter()
                        .filter(|r| !tried_set.contains(&r.info_hash))
                        .cloned()
                        .collect();
                    let healthy = filter_quality_results(&untried, false, &rules, true);
                    if let Some(best) = healthy.first() {
                        append_log(
                            "hunt",
                            &format!(
                                "Planned episode upgrade: {} S{:02}E{:02} ({} -> {}) via {} ({} seeds)",
                                show.name,
                                ep.season_number,
                                ep.episode_number,
                                cur_res.as_deref().unwrap_or("?"),
                                rules.preferred,
                                best.title,
                                best.seeders
                            ),
                        );
                        let candidates = healthy
                            .iter()
                            .map(|r| TorrentCandidate {
                                magnet: r.magnet.clone(),
                                info_hash: Some(r.info_hash.clone()),
                                title: Some(r.title.clone()),
                            })
                            .collect();
                        intents.push(StartDownloadRequest {
                            magnet: best.magnet.clone(),
                            target: DownloadTarget::Episode {
                                show: show.clone(),
                                season: ep.season_number,
                                episode: ep.episode_number,
                                episode_title: ep.name.clone(),
                                library_root: tv_root.clone(),
                            },
                            quality: rules.clone(),
                            candidates,
                            tried_hashes: tried_list,
                            resume_work_dir: None,
                            torrent_bytes: None,
                            source_torrent_file: None,
                        });
                    }
                }
            }
        }
    }

    if !movie_root.trim().is_empty() && intents.len() < max_per_run {
        for movie in &data.movies {
            if intents.len() >= max_per_run {
                break;
            }
            if movie.monitored == Some(false) {
                continue;
            }
            if !movie_ready_for_hunt(movie, &today, current_year) {
                continue;
            }
            let rules = QualityRules::for_movie(settings, Some(movie));
            let is_upgrade = if movie.status == "downloaded" {
                if !settings.auto_upgrade_enabled {
                    continue;
                }
                let cur_res = known_local_resolution(
                    movie.downloaded_resolution.as_deref(),
                    movie.local_path.as_deref(),
                );
                if !needs_quality_upgrade(cur_res.as_deref(), &rules.preferred) {
                    continue;
                }
                true
            } else {
                false
            };
            if busy_movies.contains(&movie.tmdb_id) {
                continue;
            }
            let tkey = tried_movie_key(movie.tmdb_id);
            let tried_list = data.tried_torrents.get(&tkey).cloned().unwrap_or_default();
            let tried_set: HashSet<String> =
                tried_list.iter().map(|h| h.to_ascii_lowercase()).collect();

            let results = search_movie_torrents(
                settings,
                &movie.title,
                movie.release_year,
                &rules.preferred,
                movie.imdb_id.as_deref(),
            )
            .await;
            let untried: Vec<_> = results
                .iter()
                .filter(|r| !tried_set.contains(&r.info_hash))
                .cloned()
                .collect();
            let tried_skipped = results.len().saturating_sub(untried.len());
            let healthy = filter_quality_results(&untried, true, &rules, is_upgrade);
            if let Some(best) = healthy.first() {
                append_log(
                    "hunt",
                    &format!(
                        "Planned movie{}: {} -> {} ({} seeds)",
                        if is_upgrade { " upgrade" } else { "" },
                        movie.title,
                        best.title,
                        best.seeders
                    ),
                );
                let candidates = healthy
                    .iter()
                    .map(|r| TorrentCandidate {
                        magnet: r.magnet.clone(),
                        info_hash: Some(r.info_hash.clone()),
                        title: Some(r.title.clone()),
                    })
                    .collect();
                intents.push(StartDownloadRequest {
                    magnet: best.magnet.clone(),
                    target: DownloadTarget::Movie {
                        movie: movie.clone(),
                        movie_root: movie_root.clone(),
                    },
                    quality: rules,
                    candidates,
                    tried_hashes: tried_list,
                    resume_work_dir: None,
                    torrent_bytes: None,
                    source_torrent_file: None,
                });
            } else if !is_upgrade && !results.is_empty() {
                let summary = summarize_auto_rejects(&untried, true, &rules, false, tried_skipped);
                append_log(
                    "hunt",
                    &format!(
                        "Skipped movie {}: {} ({} raw hit(s))",
                        movie.title,
                        summary,
                        results.len()
                    ),
                );
            }
        }
    }

    append_log(
        "hunt",
        &format!("Auto hunt done: planned {} download(s)", intents.len()),
    );
    intents
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::refresh_show_local_statuses;
    use crate::types::{AppSettings, Season, Show};
    use std::collections::HashMap;

    #[test]
    fn newly_aired_upcoming_episode_flips_to_missing_and_is_hunt_ready() {
        let today = Local::now().format("%Y-%m-%d").to_string();
        let mut show = Show {
            tmdb_id: 99999,
            name: "Test Show".into(),
            seasons: vec![Season {
                season_number: 1,
                episodes: vec![
                    Episode {
                        id: 1,
                        season_number: 1,
                        episode_number: 1,
                        name: "Aired Today".into(),
                        air_date: Some(today.clone()),
                        status: "upcoming".into(), // stale status saved yesterday!
                        ..Default::default()
                    },
                    Episode {
                        id: 2,
                        season_number: 1,
                        episode_number: 2,
                        name: "Ignored".into(),
                        air_date: Some(today.clone()),
                        status: "upcoming".into(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut overrides = HashMap::new();
        overrides.insert(crate::store::episode_key(99999, 1, 2), "ignored".into());
        refresh_show_local_statuses(&mut show, &AppSettings::default(), &overrides);
        assert_eq!(show.seasons[0].episodes[0].status, "missing");
        assert!(episode_ready_for_hunt(&show.seasons[0].episodes[0], &today, 0));
        assert_eq!(show.seasons[0].episodes[1].status, "ignored");
        assert!(!episode_ready_for_hunt(&show.seasons[0].episodes[1], &today, 0));
    }

    #[test]
    fn quality_upgrade_check_only_upgrades_known_lower_resolution() {
        assert!(needs_quality_upgrade(Some("720p"), "1080p"));
        assert!(needs_quality_upgrade(Some("1080p"), "2160p"));
        assert!(!needs_quality_upgrade(Some("1080p"), "1080p"));
        assert!(!needs_quality_upgrade(Some("2160p"), "1080p"));
        assert!(!needs_quality_upgrade(None, "1080p"));
        assert_eq!(
            known_local_resolution(None, Some("F:\\TV\\Show - S01E01 720p.mkv")).as_deref(),
            Some("720p")
        );
        assert_eq!(
            known_local_resolution(Some("1080p"), Some("F:\\TV\\Show - S01E01 720p.mkv")).as_deref(),
            Some("1080p")
        );
    }

    #[test]
    fn future_unreleased_movie_is_skipped_by_auto_hunt() {
        let mut m = Movie::default();
        m.title = "The Rescue".into();
        m.release_year = Some(2027);
        m.release_date = Some("2027-01-29".into());
        assert!(!movie_ready_for_hunt(&m, "2026-12-31", 2026));
        assert!(!movie_ready_for_hunt(&m, "2027-01-15", 2027));
        assert!(movie_ready_for_hunt(&m, "2027-01-29", 2027));

        let mut year_only = Movie::default();
        year_only.release_year = Some(2027);
        assert!(!movie_ready_for_hunt(&year_only, "2026-12-31", 2026));
        assert!(movie_ready_for_hunt(&year_only, "2027-01-01", 2027));
    }
}
