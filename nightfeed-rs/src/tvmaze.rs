use crate::types::{Episode, Season, Show, TvSearchResult};
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::Deserialize;
use std::collections::BTreeMap;

const TVMAZE_BASE: &str = "https://api.tvmaze.com";

#[derive(Deserialize)]
struct SearchWrapper {
    show: MazeShow,
}

#[derive(Deserialize)]
struct MazeImage {
    medium: Option<String>,
    original: Option<String>,
}

#[derive(Deserialize)]
struct MazeExternals {
    imdb: Option<String>,
}

#[derive(Deserialize)]
struct MazeEpisode {
    id: i64,
    season: Option<i32>,
    number: Option<i32>,
    name: Option<String>,
    airdate: Option<String>,
    summary: Option<String>,
    image: Option<MazeImage>,
}

#[derive(Deserialize)]
struct MazeEmbedded {
    #[serde(default)]
    episodes: Vec<MazeEpisode>,
}

#[derive(Deserialize)]
struct MazeShow {
    id: i64,
    name: String,
    summary: Option<String>,
    premiered: Option<String>,
    status: Option<String>,
    image: Option<MazeImage>,
    externals: Option<MazeExternals>,
    #[serde(rename = "_embedded")]
    embedded: Option<MazeEmbedded>,
}

fn strip_html(s: Option<String>) -> String {
    let raw = s.unwrap_or_default();
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

pub async fn search_shows(query: &str) -> Result<Vec<TvSearchResult>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let url = format!("{}/search/shows?q={}", TVMAZE_BASE, urlencoding::encode(q));
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("TVMaze search HTTP {}", resp.status()));
    }
    let items: Vec<SearchWrapper> = resp.json().await?;
    Ok(items
        .into_iter()
        .take(20)
        .map(|w| {
            let poster = w
                .show
                .image
                .as_ref()
                .and_then(|i| i.medium.clone().or_else(|| i.original.clone()));
            TvSearchResult {
                id: w.show.id,
                name: w.show.name,
                overview: strip_html(w.show.summary),
                poster_url: poster,
                first_air_date: w.show.premiered,
                status: w.show.status.unwrap_or_default(),
            }
        })
        .collect())
}

pub async fn fetch_show_with_episodes(maze_id: i64) -> Result<Show> {
    let url = format!("{}/shows/{}?embed=episodes", TVMAZE_BASE, maze_id);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("Nightfeed/3.0")
        .build()?;
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("TVMaze show {} HTTP {}", maze_id, resp.status()));
    }
    let data: MazeShow = resp.json().await?;
    let mut by_season: BTreeMap<i32, Vec<Episode>> = BTreeMap::new();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if let Some(emb) = data.embedded {
        for ep in emb.episodes {
            let s = ep.season.unwrap_or(0);
            let n = ep.number.unwrap_or(0);
            if s <= 0 || n <= 0 {
                continue;
            }
            let status = match ep.airdate.as_deref() {
                Some(ad) if !ad.is_empty() && ad > today.as_str() => "upcoming",
                _ => "missing",
            };
            by_season.entry(s).or_default().push(Episode {
                id: ep.id,
                season_number: s,
                episode_number: n,
                name: ep.name.unwrap_or_else(|| format!("Episode {}", n)),
                air_date: ep.airdate,
                overview: strip_html(ep.summary),
                still_path: ep
                    .image
                    .and_then(|i| i.medium.or(i.original)),
                status: status.into(),
                local_path: None,
                downloaded_resolution: None,
                extra: Default::default(),
            });
        }
    }
    let seasons: Vec<Season> = by_season
        .into_iter()
        .map(|(num, mut eps)| {
            eps.sort_by_key(|e| e.episode_number);
            Season {
                season_number: num,
                name: format!("Season {}", num),
                episodes: eps,
                extra: Default::default(),
            }
        })
        .collect();
    let poster = data
        .image
        .as_ref()
        .and_then(|i| i.medium.clone().or_else(|| i.original.clone()));
    let backdrop = data
        .image
        .as_ref()
        .and_then(|i| i.original.clone().or_else(|| i.medium.clone()));
    Ok(Show {
        id: data.id,
        tmdb_id: data.id,
        imdb_id: data.externals.and_then(|e| e.imdb),
        name: data.name,
        overview: strip_html(data.summary),
        poster_path: poster,
        backdrop_path: backdrop,
        first_air_date: data.premiered,
        status: data.status.unwrap_or_default(),
        preferred_resolution: None,
        minimum_resolution: None,
        min_size_mb_720p: None,
        min_size_mb_1080p: None,
        min_size_mb_2160p: None,
        library_path: None,
        monitored: Some(true),
        seasons,
        added_at: Utc::now().to_rfc3339(),
        extra: Default::default(),
    })
}
