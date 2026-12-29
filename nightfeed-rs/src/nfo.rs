//! Kodi / Plex compatible `.nfo` sidecar XML generator (mirrors `electron/services/nfo.ts`).

use crate::store::TvRootIndex;
use crate::types::{AppSettings, Episode, Movie, Show};
use anyhow::Result;
use std::fs;
use std::path::{Path, PathBuf};

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

fn year_from_date(d: Option<&str>) -> Option<&str> {
    let s = d?.trim();
    if s.len() >= 4 && s[0..4].chars().all(|c| c.is_ascii_digit()) {
        Some(&s[0..4])
    } else {
        None
    }
}

fn find_episode<'a>(show: &'a Show, season_number: i32, episode_number: i32) -> Option<&'a Episode> {
    show.seasons
        .iter()
        .find(|s| s.season_number == season_number)
        .and_then(|s| {
            s.episodes
                .iter()
                .find(|e| e.episode_number == episode_number)
        })
}

fn push_unique_id(lines: &mut Vec<String>, kind: &str, value: &str, is_default: bool) {
    let v = value.trim();
    if v.is_empty() {
        return;
    }
    let def = if is_default { " default=\"true\"" } else { "" };
    lines.push(format!(
        "  <uniqueid type=\"{}\"{}>{}</uniqueid>",
        escape_xml(kind),
        def,
        escape_xml(v)
    ));
}

/// Show root folder for an on-disk episode file: `.../Show/Season XX/file.mkv` -> `.../Show`.
pub fn show_root_from_episode_file(video_path: &Path) -> Option<PathBuf> {
    video_path.parent()?.parent().map(|p| p.to_path_buf())
}

pub fn build_tvshow_nfo_xml(show: &Show) -> String {
    let imdb = show
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut parts: Vec<String> = vec![
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>".into(),
        "<tvshow>".into(),
        format!(
            "  <title>{}</title>",
            escape_xml(if show.name.trim().is_empty() {
                "Unknown"
            } else {
                &show.name
            })
        ),
    ];
    if !show.overview.trim().is_empty() {
        parts.push(format!("  <plot>{}</plot>", escape_xml(&show.overview)));
    }
    if let Some(ref premiered) = show.first_air_date {
        if !premiered.trim().is_empty() {
            parts.push(format!("  <premiered>{}</premiered>", escape_xml(premiered)));
        }
    }
    if let Some(y) = year_from_date(show.first_air_date.as_deref()) {
        parts.push(format!("  <year>{}</year>", escape_xml(y)));
    }
    if !show.status.trim().is_empty() {
        parts.push(format!("  <status>{}</status>", escape_xml(&show.status)));
    }
    if let Some(im) = imdb {
        push_unique_id(&mut parts, "imdb", im, true);
    }
    if show.tmdb_id > 0 {
        push_unique_id(&mut parts, "tvmaze", &show.tmdb_id.to_string(), imdb.is_none());
    }
    if let Some(ref poster) = show.poster_path {
        if !poster.trim().is_empty() {
            parts.push(format!("  <thumb>{}</thumb>", escape_xml(poster)));
        }
    }
    if let Some(ref backdrop) = show.backdrop_path {
        if !backdrop.trim().is_empty() {
            parts.push(format!(
                "  <fanart><thumb>{}</thumb></fanart>",
                escape_xml(backdrop)
            ));
        }
    }
    parts.push("</tvshow>".into());
    parts.push(String::new());
    parts.join("\n")
}

pub fn build_episode_nfo_xml(
    show: &Show,
    season_number: i32,
    episode_number: i32,
    episode_title: Option<&str>,
) -> String {
    let ep = find_episode(show, season_number, episode_number);
    let title = episode_title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| ep.map(|e| e.name.trim()).filter(|s| !s.is_empty()))
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("Episode {}", episode_number));
    let plot = ep.map(|e| e.overview.trim()).unwrap_or("");
    let air_date = ep.and_then(|e| e.air_date.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let imdb = show
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let maze_id = ep
        .map(|e| e.id)
        .filter(|&id| id > 0)
        .or_else(|| (show.tmdb_id > 0).then_some(show.tmdb_id));

    let mut parts: Vec<String> = vec![
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>".into(),
        "<episodedetails>".into(),
        format!("  <title>{}</title>", escape_xml(&title)),
        format!(
            "  <showtitle>{}</showtitle>",
            escape_xml(if show.name.trim().is_empty() {
                "Unknown"
            } else {
                &show.name
            })
        ),
        format!("  <season>{}</season>", season_number),
        format!("  <episode>{}</episode>", episode_number),
    ];
    if !plot.is_empty() {
        parts.push(format!("  <plot>{}</plot>", escape_xml(plot)));
    }
    if let Some(ad) = air_date {
        parts.push(format!("  <aired>{}</aired>", escape_xml(ad)));
    }
    if let Some(im) = imdb {
        push_unique_id(&mut parts, "imdb", im, true);
    }
    if let Some(mid) = maze_id {
        push_unique_id(&mut parts, "tvmaze", &mid.to_string(), imdb.is_none());
    }
    if let Some(still) = ep.and_then(|e| e.still_path.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(format!("  <thumb>{}</thumb>", escape_xml(still)));
    }
    parts.push("</episodedetails>".into());
    parts.push(String::new());
    parts.join("\n")
}

pub fn build_movie_nfo_xml(movie: &Movie) -> String {
    let year = movie
        .release_year
        .filter(|&y| y > 1800)
        .map(|y| y.to_string())
        .or_else(|| year_from_date(movie.release_date.as_deref()).map(|s| s.to_string()));
    let imdb = movie
        .imdb_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| (movie.tmdb_id > 0).then(|| format!("tt{}", movie.tmdb_id)));

    let mut parts: Vec<String> = vec![
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>".into(),
        "<movie>".into(),
        format!(
            "  <title>{}</title>",
            escape_xml(if movie.title.trim().is_empty() {
                "Unknown"
            } else {
                &movie.title
            })
        ),
    ];
    if !movie.overview.trim().is_empty() {
        parts.push(format!("  <plot>{}</plot>", escape_xml(&movie.overview)));
    }
    if let Some(ref rel) = movie.release_date {
        if !rel.trim().is_empty() {
            parts.push(format!("  <premiered>{}</premiered>", escape_xml(rel)));
        }
    }
    if let Some(y) = year {
        parts.push(format!("  <year>{}</year>", escape_xml(&y)));
    }
    if let Some(rt) = movie.runtime.filter(|&r| r > 0) {
        parts.push(format!("  <runtime>{}</runtime>", rt));
    }
    if let Some(im) = imdb {
        push_unique_id(&mut parts, "imdb", &im, true);
    }
    if let Some(ref poster) = movie.poster_path {
        if !poster.trim().is_empty() {
            parts.push(format!("  <thumb>{}</thumb>", escape_xml(poster)));
        }
    }
    if let Some(ref backdrop) = movie.backdrop_path {
        if !backdrop.trim().is_empty() {
            parts.push(format!(
                "  <fanart><thumb>{}</thumb></fanart>",
                escape_xml(backdrop)
            ));
        }
    }
    parts.push("</movie>".into());
    parts.push(String::new());
    parts.join("\n")
}

fn write_utf8(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content.as_bytes())?;
    Ok(())
}

/// Upsert `tvshow.nfo` in `show_root`.
pub fn write_tvshow_nfo(show: &Show, show_root: &Path) -> Result<PathBuf> {
    fs::create_dir_all(show_root)?;
    let nfo_path = show_root.join("tvshow.nfo");
    write_utf8(&nfo_path, &build_tvshow_nfo_xml(show))?;
    Ok(nfo_path)
}

/// Upsert `tvshow.nfo` into every existing show folder across configured TV roots (no-op if none exist yet).
pub fn ensure_tvshow_nfo_with_index(show: &Show, tv_index: &TvRootIndex) -> Vec<PathBuf> {
    let mut written = Vec::new();
    let dirs = tv_index.find_show_dirs(show);
    for dir in dirs {
        if let Ok(p) = write_tvshow_nfo(show, &dir) {
            written.push(p);
        }
    }
    if written.is_empty() {
        if let Some(ref lp) = show.library_path {
            let trimmed = lp.trim();
            if !trimmed.is_empty() {
                if let Ok(p) = write_tvshow_nfo(show, Path::new(trimmed)) {
                    written.push(p);
                }
            }
        }
    }
    written
}

pub fn ensure_tvshow_nfo(show: &Show, settings: &AppSettings) -> Vec<PathBuf> {
    let tv_index = TvRootIndex::scan(settings);
    ensure_tvshow_nfo_with_index(show, &tv_index)
}

/// Write `tvshow.nfo` in the show root + `{video_stem}.nfo` beside the placed episode video.
pub fn write_episode_nfos(
    show: &Show,
    season_number: i32,
    episode_number: i32,
    episode_title: Option<&str>,
    video_path: &Path,
) -> Vec<PathBuf> {
    let mut written = Vec::new();
    if let Some(show_root) = show_root_from_episode_file(video_path) {
        if let Ok(p) = write_tvshow_nfo(show, &show_root) {
            written.push(p);
        }
    }
    let ep_nfo = video_path.with_extension("nfo");
    let xml = build_episode_nfo_xml(show, season_number, episode_number, episode_title);
    if write_utf8(&ep_nfo, &xml).is_ok() {
        written.push(ep_nfo);
    }
    written
}

fn norm_dir_key(p: &Path) -> String {
    p.to_string_lossy()
        .trim()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

/// Write `movie.nfo` (inside dedicated movie subfolders only, never loose in a top-level root)
/// plus `{video_stem}.nfo` beside the placed movie video.
pub fn write_movie_nfos(movie: &Movie, video_path: &Path, settings: &AppSettings) -> Vec<PathBuf> {
    let xml = build_movie_nfo_xml(movie);
    let mut written = Vec::new();
    let Some(movie_dir) = video_path.parent() else {
        return written;
    };
    let dir_key = norm_dir_key(movie_dir);
    let is_top_root = settings
        .movie_library_roots
        .iter()
        .chain(std::iter::once(&settings.movie_library_root))
        .any(|r| !r.trim().is_empty() && norm_dir_key(Path::new(r.trim())) == dir_key);

    let movie_nfo = if !is_top_root {
        let p = movie_dir.join("movie.nfo");
        if write_utf8(&p, &xml).is_ok() {
            written.push(p.clone());
        }
        Some(p)
    } else {
        None
    };

    let base_nfo = video_path.with_extension("nfo");
    let same_as_movie_nfo = movie_nfo
        .as_ref()
        .map(|m| norm_dir_key(m) == norm_dir_key(&base_nfo))
        .unwrap_or(false);
    if !same_as_movie_nfo && write_utf8(&base_nfo, &xml).is_ok() {
        written.push(base_nfo);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Season;

    #[test]
    fn generates_valid_kodi_nfo_sidecars_for_tv_and_movies() {
        let show = Show {
            id: 100,
            tmdb_id: 100,
            imdb_id: Some("tt1234567".into()),
            name: "Law & Order: <Test>".into(),
            overview: "A \"crime\" & drama show.".into(),
            first_air_date: Some("2024-09-12".into()),
            status: "Running".into(),
            poster_path: Some("https://img.example/poster.jpg".into()),
            backdrop_path: Some("https://img.example/fanart.jpg".into()),
            seasons: vec![Season {
                season_number: 1,
                name: "Season 1".into(),
                episodes: vec![Episode {
                    id: 555,
                    season_number: 1,
                    episode_number: 2,
                    name: "Pilot & After".into(),
                    air_date: Some("2024-09-19".into()),
                    overview: "Episode plot.".into(),
                    still_path: Some("https://img.example/still.jpg".into()),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };

        let tv_xml = build_tvshow_nfo_xml(&show);
        assert!(tv_xml.contains("<tvshow>"));
        assert!(tv_xml.contains("<title>Law &amp; Order: &lt;Test&gt;</title>"));
        assert!(tv_xml.contains("<year>2024</year>"));
        assert!(tv_xml.contains("<uniqueid type=\"imdb\" default=\"true\">tt1234567</uniqueid>"));
        assert!(tv_xml.contains("<uniqueid type=\"tvmaze\">100</uniqueid>"));

        let ep_xml = build_episode_nfo_xml(&show, 1, 2, None);
        assert!(ep_xml.contains("<episodedetails>"));
        assert!(ep_xml.contains("<title>Pilot &amp; After</title>"));
        assert!(ep_xml.contains("<season>1</season>"));
        assert!(ep_xml.contains("<episode>2</episode>"));
        assert!(ep_xml.contains("<aired>2024-09-19</aired>"));
        assert!(ep_xml.contains("<uniqueid type=\"tvmaze\">555</uniqueid>"));

        let base = std::env::temp_dir().join(format!(
            "nf_nfo_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ep_video = base.join("Show").join("Season 01").join("Show - S01E02.mkv");
        fs::create_dir_all(ep_video.parent().unwrap()).unwrap();
        let written = write_episode_nfos(&show, 1, 2, None, &ep_video);
        assert_eq!(written.len(), 2);
        assert!(base.join("Show").join("tvshow.nfo").is_file());
        assert!(ep_video.with_extension("nfo").is_file());

        let movie = Movie {
            id: 1375666,
            tmdb_id: 1375666,
            imdb_id: Some("tt1375666".into()),
            title: "Inception".into(),
            release_year: Some(2010),
            runtime: Some(148),
            overview: "Dreams.".into(),
            ..Default::default()
        };
        let mut settings = AppSettings::default();
        settings.movie_library_roots = vec![base.join("Movies").to_string_lossy().to_string()];
        let movie_video = base
            .join("Movies")
            .join("Inception (2010)")
            .join("Inception (2010).mkv");
        fs::create_dir_all(movie_video.parent().unwrap()).unwrap();
        let mw = write_movie_nfos(&movie, &movie_video, &settings);
        assert_eq!(mw.len(), 2);
        assert!(movie_video.parent().unwrap().join("movie.nfo").is_file());
        assert!(movie_video.with_extension("nfo").is_file());

        let _ = fs::remove_dir_all(&base);
    }
}
