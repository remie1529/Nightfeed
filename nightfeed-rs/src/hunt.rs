use crate::search::{
    extract_info_hash, filter_quality_results, search_episode_torrents, search_movie_torrents,
};
use crate::store::append_log;
use crate::torrent_engine::{DownloadTarget, StartDownloadRequest};
use crate::types::{AppData, QualityRules, TorrentCandidate};
use chrono::Local;
use std::collections::HashSet;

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

/// Plan missing episode & movie downloads using the exact settings & tried hashes from `torrent-data.json`.
pub async fn plan_auto_hunt(
    data: AppData,
    busy_episodes: HashSet<(i64, i32, i32)>,
    busy_movies: HashSet<i64>,
) -> Vec<StartDownloadRequest> {
    let settings = &data.settings;
    let today = Local::now().format("%Y-%m-%d").to_string();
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

    let mut intents: Vec<StartDownloadRequest> = Vec::new();
    let max_per_run = 6usize;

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
                    if ep.status != "missing" && ep.status != "aired" {
                        continue;
                    }
                    if let Some(ref air) = ep.air_date {
                        if !air.is_empty() && air.as_str() > today.as_str() {
                            continue;
                        }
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
                        .into_iter()
                        .filter(|r| !tried_set.contains(&r.info_hash))
                        .collect();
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
            if movie.monitored == Some(false) || movie.status == "downloaded" {
                continue;
            }
            if busy_movies.contains(&movie.tmdb_id) {
                continue;
            }
            let rules = QualityRules::for_movie(settings, Some(movie));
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
                .into_iter()
                .filter(|r| !tried_set.contains(&r.info_hash))
                .collect();
            let healthy = filter_quality_results(&untried, true, &rules, false);
            if let Some(best) = healthy.first() {
                append_log(
                    "hunt",
                    &format!(
                        "Planned movie: {} -> {} ({} seeds)",
                        movie.title, best.title, best.seeders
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
                });
            }
        }
    }

    intents
}
