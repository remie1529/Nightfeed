use crate::store::poster_cache_dir;
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::{mpsc, Semaphore};

const MAX_CONCURRENT: usize = 8;

/// Rewrite raw IMDb/Amazon print poster URLs (`._V1_.jpg`) to crisp CDN-resized variants
/// (~35–75 KB instead of 3–15 MB) so movie posters load fast and render cleanly.
pub fn size_poster_url(raw: &str, wide: bool) -> String {
    let url = raw.trim();
    let lower = url.to_ascii_lowercase();
    let is_amazon = lower.starts_with("https://m.media-amazon.com/images/")
        || lower.starts_with("http://m.media-amazon.com/images/")
        || lower.starts_with("https://ia.media-imdb.com/images/")
        || lower.starts_with("http://ia.media-imdb.com/images/");
    if !is_amazon {
        return url.to_string();
    }
    if let Some(v1_idx) = url.rfind("._V1_") {
        let tail = &url[v1_idx..];
        let ext = if let Some(dot) = tail.rfind('.') {
            let e = &tail[dot + 1..];
            e.split('?').next().unwrap_or("jpg")
        } else {
            "jpg"
        };
        let tier = if wide { "QL85_UX560" } else { "QL82_UX360" };
        return format!("{}._V1_{}_.{}", &url[..v1_idx], tier, ext);
    }
    url.to_string()
}

fn cache_file_for(url: &str) -> PathBuf {
    let mut hasher = Sha1::new();
    hasher.update(url.as_bytes());
    let hash = hex::encode(hasher.finalize());
    let ext = url
        .split('?')
        .next()
        .and_then(|u| u.rsplit('.').next())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp" | "gif"))
        .map(|e| if e == "jpeg" { "jpg".into() } else { e })
        .unwrap_or_else(|| "jpg".into());
    poster_cache_dir().join(format!("{}.{}", hash, ext))
}

struct LoadedPoster {
    key: String,
    image: Option<ColorImage>,
}

pub struct PosterCache {
    textures: HashMap<String, TextureHandle>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    tx: mpsc::UnboundedSender<LoadedPoster>,
    rx: mpsc::UnboundedReceiver<LoadedPoster>,
    client: reqwest::Client,
    sem: Arc<Semaphore>,
    rt: Handle,
}

impl PosterCache {
    pub fn new(rt: Handle) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(12))
            .user_agent("Nightfeed/3.0")
            .build()
            .unwrap_or_default();
        Self {
            textures: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            tx,
            rx,
            client,
            sem: Arc::new(Semaphore::new(MAX_CONCURRENT)),
            rt,
        }
    }

    /// Drain newly decoded posters from background workers into GPU textures.
    pub fn poll(&mut self, ctx: &Context) {
        let mut uploaded = 0;
        while uploaded < 12 {
            let Ok(item) = self.rx.try_recv() else {
                break;
            };
            self.in_flight.remove(&item.key);
            if let Some(img) = item.image {
                let tex = ctx.load_texture(item.key.clone(), img, TextureOptions::LINEAR);
                self.textures.insert(item.key, tex);
                uploaded += 1;
            } else {
                self.failed.insert(item.key);
            }
        }
    }

    pub fn invalidate(&mut self, raw_url: &str) {
        let sized = size_poster_url(raw_url, false);
        self.textures.remove(&sized);
        self.in_flight.remove(&sized);
        self.failed.remove(&sized);
        let sized_w = size_poster_url(raw_url, true);
        self.textures.remove(&sized_w);
        self.in_flight.remove(&sized_w);
        self.failed.remove(&sized_w);
    }

    pub fn get_or_request(&mut self, ctx: &Context, raw_url: &str, wide: bool) -> Option<&TextureHandle> {
        let sized = size_poster_url(raw_url, wide);
        if sized.is_empty() || self.failed.contains(&sized) {
            return None;
        }
        if self.textures.contains_key(&sized) {
            return self.textures.get(&sized);
        }
        if !self.in_flight.contains(&sized) {
            self.in_flight.insert(sized.clone());
            let tx = self.tx.clone();
            let client = self.client.clone();
            let sem = self.sem.clone();
            let key = sized.clone();
            let ctx_clone = ctx.clone();
            self.rt.spawn(async move {
                let image = fetch_or_load_image(client, sem, &key).await;
                let _ = tx.send(LoadedPoster { key, image });
                ctx_clone.request_repaint();
            });
        }
        None
    }
}

async fn fetch_or_load_image(
    client: reqwest::Client,
    sem: Arc<Semaphore>,
    url: &str,
) -> Option<ColorImage> {
    // Support local icon / artwork files directly (e.g. Live TV custom channel icons)
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        let path = PathBuf::from(url);
        let bytes = fs::read(&path).ok()?;
        return tokio::task::spawn_blocking(move || decode_poster(&bytes))
            .await
            .ok()
            .flatten();
    }
    let dest = cache_file_for(url);
    let bytes = if let Ok(b) = fs::read(&dest) {
        if b.len() > 40 {
            b
        } else {
            download_and_save(client, sem, url, &dest).await?
        }
    } else {
        download_and_save(client, sem, url, &dest).await?
    };

    tokio::task::spawn_blocking(move || decode_poster(&bytes))
        .await
        .ok()
        .flatten()
}

async fn download_and_save(
    client: reqwest::Client,
    sem: Arc<Semaphore>,
    url: &str,
    dest: &PathBuf,
) -> Option<Vec<u8>> {
    let _permit = sem.acquire().await.ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?.to_vec();
    if bytes.len() < 40 {
        return None;
    }
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(dest, &bytes);
    Some(bytes)
}

fn decode_poster(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > 480 {
        img.resize(420, 630, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_imdb_poster_urls() {
        let raw = "https://m.media-amazon.com/images/M/MV5BTEST._V1_.jpg";
        assert_eq!(
            size_poster_url(raw, false),
            "https://m.media-amazon.com/images/M/MV5BTEST._V1_QL82_UX360_.jpg"
        );
        assert_eq!(
            size_poster_url(raw, true),
            "https://m.media-amazon.com/images/M/MV5BTEST._V1_QL85_UX560_.jpg"
        );
    }
}
