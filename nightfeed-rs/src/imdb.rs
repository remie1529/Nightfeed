use crate::types::{Movie, MovieSearchResult};
use anyhow::{anyhow, Result};
use chrono::Utc;
use serde_json::{json, Value};

const UA: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Nightfeed/3.0";

pub fn imdb_id_to_number(imdb_id: &str) -> Option<i64> {
    let trimmed = imdb_id.trim();
    let digits = trimmed
        .strip_prefix("tt")
        .or_else(|| trimmed.strip_prefix("TT"))
        .unwrap_or(trimmed);
    digits.parse::<i64>().ok().filter(|&n| n > 0)
}

pub fn number_to_imdb_id(id: i64) -> String {
    format!("tt{:07}", id)
}

pub async fn search_movies(query: &str) -> Result<Vec<MovieSearchResult>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let first = q
        .chars()
        .next()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_alphanumeric())
        .unwrap_or('x');
    let url = format!(
        "https://v3.sg.media-imdb.com/suggestion/{}/{}.json",
        first,
        urlencoding::encode(q)
    );
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(UA)
        .build()?;
    let resp = client.get(&url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("IMDb search HTTP {}", resp.status()));
    }
    let data: Value = resp.json().await?;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(arr) = data.get("d").and_then(|v| v.as_array()) {
        for hit in arr {
            let Some(id_str) = hit.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            if !id_str.starts_with("tt") {
                continue;
            }
            let qid = hit
                .get("qid")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let qtype = hit
                .get("q")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if qid == "tvseries" || qid == "tvminiseries" || qtype == "tv series" {
                continue;
            }
            let year = hit.get("y").and_then(|v| v.as_i64()).map(|y| y as i32);
            let ok = qid == "movie"
                || qtype == "feature"
                || qtype == "tv movie"
                || qtype == "video"
                || (qid.is_empty() && qtype.is_empty() && year.is_some());
            if !ok {
                continue;
            }
            let Some(num) = imdb_id_to_number(id_str) else {
                continue;
            };
            if !seen.insert(num) {
                continue;
            }
            let poster = hit
                .get("i")
                .and_then(|i| i.get("imageUrl").and_then(|u| u.as_str()).or_else(|| i.as_str()))
                .map(|s| s.to_string());
            let cast = hit
                .get("s")
                .and_then(|v| v.as_str())
                .map(|s| format!("Cast: {}", s))
                .unwrap_or_default();
            out.push(MovieSearchResult {
                id: num,
                imdb_id: id_str.to_string(),
                title: hit
                    .get("l")
                    .and_then(|v| v.as_str())
                    .unwrap_or(id_str)
                    .to_string(),
                overview: cast,
                poster_url: poster,
                release_year: year,
            });
            if out.len() >= 20 {
                break;
            }
        }
    }
    Ok(out)
}

const DETAIL_QUERY: &str = r#"query TitleMainPage($id: ID!) {
  title(id: $id) {
    id
    titleText { text }
    originalTitleText { text }
    releaseYear { year }
    releaseDate { year month day }
    runtime { seconds }
    plot { plotText { plainText } }
    primaryImage { url }
  }
}"#;

pub async fn fetch_movie_detail(movie_id: i64, fallback_title: Option<&str>, fallback_poster: Option<String>, fallback_year: Option<i32>) -> Result<Movie> {
    let imdb_id = number_to_imdb_id(movie_id);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent(UA)
        .build()?;
    let body = json!({
        "operationName": "TitleMainPage",
        "variables": { "id": imdb_id },
        "query": DETAIL_QUERY,
    });
    let resp = client
        .post("https://api.graphql.imdb.com/")
        .header("Origin", "https://www.imdb.com")
        .header("Referer", format!("https://www.imdb.com/title/{}/", imdb_id))
        .header("x-imdb-client-name", "imdb-web-app")
        .json(&body)
        .send()
        .await;

    if let Ok(r) = resp {
        if r.status().is_success() {
            if let Ok(parsed) = r.json::<Value>().await {
                if let Some(t) = parsed.pointer("/data/title") {
                    if !t.is_null() {
                        let title = t
                            .pointer("/titleText/text")
                            .or_else(|| t.pointer("/originalTitleText/text"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(fallback_title.unwrap_or(&imdb_id))
                            .to_string();
                        let year = t
                            .pointer("/releaseYear/year")
                            .or_else(|| t.pointer("/releaseDate/year"))
                            .and_then(|v| v.as_i64())
                            .map(|y| y as i32)
                            .or(fallback_year);
                        let release_date = if let Some(ry) = t.pointer("/releaseDate/year").and_then(|v| v.as_i64()) {
                            let rm = t.pointer("/releaseDate/month").and_then(|v| v.as_i64()).unwrap_or(1);
                            let rd = t.pointer("/releaseDate/day").and_then(|v| v.as_i64()).unwrap_or(1);
                            Some(format!("{:04}-{:02}-{:02}", ry, rm, rd))
                        } else {
                            year.map(|y| format!("{:04}-01-01", y))
                        };
                        let runtime = t
                            .pointer("/runtime/seconds")
                            .and_then(|v| v.as_i64())
                            .filter(|&s| s > 0)
                            .map(|s| ((s as f64) / 60.0).round() as i32);
                        let overview = t
                            .pointer("/plot/plotText/plainText")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let poster = t
                            .pointer("/primaryImage/url")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .or(fallback_poster);
                        return Ok(Movie {
                            id: movie_id,
                            tmdb_id: movie_id,
                            imdb_id: Some(imdb_id),
                            title,
                            overview,
                            poster_path: poster.clone(),
                            backdrop_path: poster,
                            release_date,
                            release_year: year,
                            runtime,
                            status: "missing".into(),
                            local_path: None,
                            library_path: None,
                            preferred_resolution: None,
                            downloaded_resolution: None,
                            monitored: Some(true),
                            added_at: Utc::now().to_rfc3339(),
                            extra: Default::default(),
                        });
                    }
                }
            }
        }
    }

    Ok(Movie {
        id: movie_id,
        tmdb_id: movie_id,
        imdb_id: Some(imdb_id.clone()),
        title: fallback_title.unwrap_or(&imdb_id).to_string(),
        overview: String::new(),
        poster_path: fallback_poster.clone(),
        backdrop_path: fallback_poster,
        release_date: fallback_year.map(|y| format!("{:04}-01-01", y)),
        release_year: fallback_year,
        runtime: None,
        status: "missing".into(),
        local_path: None,
        library_path: None,
        preferred_resolution: None,
        downloaded_resolution: None,
        monitored: Some(true),
        added_at: Utc::now().to_rfc3339(),
        extra: Default::default(),
    })
}

/// Fetch direct MP4 trailer playback URL from IMDb GraphQL (preferring 1080p -> 720p -> 480p -> SD),
/// falling back to the IMDb title page if no direct stream is published.
pub async fn fetch_trailer_url(imdb_id: &str) -> Result<String> {
    let id = imdb_id.trim();
    if id.is_empty() {
        return Err(anyhow!("No IMDb ID available for trailer lookup"));
    }
    let fallback = format!("https://www.imdb.com/title/{}/", id);
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .user_agent(UA)
        .build()?;
    let gql = json!({
        "query": "query TitleTrailer($id: ID!) { title(id: $id) { primaryVideos(first: 5) { edges { node { playbackURLs { url videoDefinition videoMimeType } } } } } }",
        "variables": { "id": id }
    });
    if let Ok(resp) = client
        .post("https://caching.graphql.imdb.com/")
        .header("content-type", "application/json")
        .json(&gql)
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(edges) = val
                    .pointer("/data/title/primaryVideos/edges")
                    .and_then(|v| v.as_array())
                {
                    let mut best: Option<(u8, String)> = None;
                    for edge in edges {
                        if let Some(urls) = edge
                            .pointer("/node/playbackURLs")
                            .and_then(|v| v.as_array())
                        {
                            for u in urls {
                                let mime = u
                                    .get("videoMimeType")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                if !mime.is_empty() && !mime.eq_ignore_ascii_case("MP4") {
                                    continue;
                                }
                                let Some(url) = u.get("url").and_then(|v| v.as_str()) else {
                                    continue;
                                };
                                if !url.starts_with("http") {
                                    continue;
                                }
                                let def = u
                                    .get("videoDefinition")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let rank = match def {
                                    "DEF_1080p" => 4,
                                    "DEF_720p" => 3,
                                    "DEF_480p" => 2,
                                    "DEF_SD" => 1,
                                    _ => 1,
                                };
                                if best.as_ref().map(|b| rank > b.0).unwrap_or(true) {
                                    best = Some((rank, url.to_string()));
                                }
                            }
                        }
                    }
                    if let Some((_, url)) = best {
                        return Ok(url);
                    }
                }
            }
        }
    }
    // Optional Webclaw TLS-fingerprinted fallback when IMDb GraphQL is blocked or empty
    if let Some(bin) = crate::webclaw::detect_webclaw("") {
        let page_url = format!("https://www.imdb.com/title/{}/", id);
        if let Ok(html) = crate::webclaw::fetch_raw_html(&bin, &page_url, 15).await {
            if let Ok(re) = regex::Regex::new(r#"(?i)https://imdb-video\.media-imdb\.com/[^"'\s\\]+\.mp4[^"'\s\\]*"#) {
                if let Some(m) = re.find(&html) {
                    return Ok(m.as_str().replace("\\u0026", "&").replace("&amp;", "&"));
                }
            }
        }
    }
    Ok(fallback)
}

/// Fetch alternate/international movie titles (AKAs) from IMDb GraphQL with a 6-hour in-memory cache.
pub async fn fetch_movie_akas(imdb_id: &str) -> Vec<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Vec<String>)>>> = OnceLock::new();
    let id = imdb_id.trim();
    if id.is_empty() {
        return Vec::new();
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(g) = cache.lock() {
        if let Some((at, list)) = g.get(id) {
            if at.elapsed() < Duration::from_secs(6 * 3600) {
                return list.clone();
            }
        }
    }

    let mut out = Vec::new();
    if let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(8))
        .user_agent(UA)
        .build()
    {
        let gql = json!({
            "query": "query TitleAkas($id: ID!) { title(id: $id) { originalTitleText { text } akas(first: 25) { edges { node { text } } } } }",
            "variables": { "id": id }
        });
        if let Ok(resp) = client
            .post("https://caching.graphql.imdb.com/")
            .header("content-type", "application/json")
            .json(&gql)
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(orig) = val
                        .pointer("/data/title/originalTitleText/text")
                        .and_then(|v| v.as_str())
                    {
                        let t = orig.trim();
                        if !t.is_empty() {
                            out.push(t.to_string());
                        }
                    }
                    if let Some(edges) = val
                        .pointer("/data/title/akas/edges")
                        .and_then(|v| v.as_array())
                    {
                        for e in edges {
                            if let Some(txt) = e.pointer("/node/text").and_then(|v| v.as_str()) {
                                let t = txt.trim();
                                if !t.is_empty() && !out.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                                    out.push(t.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut g) = cache.lock() {
        g.insert(id.to_string(), (Instant::now(), out.clone()));
    }
    out
}
