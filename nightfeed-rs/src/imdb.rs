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
