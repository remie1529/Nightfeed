use crate::types::{UpdateInfo, APP_VERSION};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use semver::Version;
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const REPO: &str = "remie1529/Nightfeed";

#[derive(Debug, Clone)]
pub enum UpdateCheckResult {
    UpToDate { latest_version: String, channel: String },
    Available(UpdateInfo),
}

fn parse_yml_field(yml: &str, key: &str) -> Option<String> {
    for line in yml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(&format!("{}:", key)) {
            let val = rest.trim().trim_matches('\'').trim_matches('"');
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn parse_update_yml(yml: &str, tag: &str, channel: &str) -> Result<UpdateInfo> {
    let version = parse_yml_field(yml, "version").ok_or_else(|| anyhow!("Missing version in update manifest"))?;
    let path = parse_yml_field(yml, "path")
        .or_else(|| parse_yml_field(yml, "url"))
        .ok_or_else(|| anyhow!("Missing installer path in update manifest"))?;
    let sha512 = parse_yml_field(yml, "sha512").unwrap_or_default();
    let size = parse_yml_field(yml, "size")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let download_url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        REPO,
        urlencoding::encode(tag),
        urlencoding::encode(&path)
    );
    Ok(UpdateInfo {
        version,
        installer_name: path,
        download_url,
        sha512,
        size,
        channel: channel.to_string(),
    })
}

/// Check GitHub Releases for the selected channel:
/// - `stable`: fetches the latest non-prerelease (`latest.yml`) — lets a Beta user switch back to Stable Electron anytime!
/// - `beta`: checks the latest GitHub pre-release (`beta.yml`, e.g. `v3.0.0-beta.x`) for newer Rust beta builds.
pub async fn check_for_updates(channel: &str) -> Result<UpdateCheckResult> {
    let channel = if channel == "stable" { "stable" } else { "beta" };
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("Nightfeed-Updater/3.0")
        .build()?;

    let current = Version::parse(APP_VERSION).unwrap_or_else(|_| Version::new(3, 0, 0));

    if channel == "stable" {
        let api_url = format!("https://api.github.com/repos/{}/releases/latest", REPO);
        let rel: Value = client
            .get(&api_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let tag = rel
            .get("tag_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("Missing tag_name on latest release"))?;
        let yml_url = format!(
            "https://github.com/{}/releases/download/{}/latest.yml",
            REPO,
            urlencoding::encode(tag)
        );
        let yml = client.get(&yml_url).send().await?.error_for_status()?.text().await?;
        let info = parse_update_yml(&yml, tag, "stable")?;
        // Switching from Rust Beta back to Stable Electron is ALWAYS offered even though 2.4.x < 3.0.0-beta.x!
        return Ok(UpdateCheckResult::Available(info));
    }

    // Beta channel: GitHub's /releases API can sort tags lexicographically ("beta.9" before "beta.10"),
    // so scan all recent beta prereleases and pick the highest semver version with a valid `beta.yml`.
    let api_url = format!("https://api.github.com/repos/{}/releases?per_page=30", REPO);
    let releases: Vec<Value> = client
        .get(&api_url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let mut candidates: Vec<(Option<Version>, String)> = Vec::new();
    for rel in releases {
        if rel.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let is_pre = rel.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false);
        let Some(tag) = rel.get("tag_name").and_then(|v| v.as_str()) else {
            continue;
        };
        if !is_pre || !tag.to_ascii_lowercase().contains("beta") {
            continue;
        }
        let ver = Version::parse(tag.trim_start_matches('v')).ok();
        candidates.push((ver, tag.to_string()));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0));

    for (_, tag) in candidates {
        let yml_url = format!(
            "https://github.com/{}/releases/download/{}/beta.yml",
            REPO,
            urlencoding::encode(&tag)
        );
        let Ok(resp) = client.get(&yml_url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let yml = resp.text().await?;
        let info = parse_update_yml(&yml, &tag, "beta")?;
        if let Ok(remote) = Version::parse(&info.version) {
            if remote > current {
                return Ok(UpdateCheckResult::Available(info));
            }
            return Ok(UpdateCheckResult::UpToDate {
                latest_version: info.version,
                channel: "beta".into(),
            });
        }
        return Ok(UpdateCheckResult::Available(info));
    }

    Ok(UpdateCheckResult::UpToDate {
        latest_version: APP_VERSION.to_string(),
        channel: "beta".into(),
    })
}

pub async fn download_and_verify_installer(
    info: &UpdateInfo,
    on_progress: impl Fn(u8) + Send + 'static,
) -> Result<PathBuf> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .user_agent("Nightfeed-Updater/3.0")
        .build()?;
    let mut resp = client
        .get(&info.download_url)
        .send()
        .await?
        .error_for_status()?;

    let total = resp.content_length().unwrap_or(info.size);
    let temp_dir = std::env::temp_dir().join("nightfeed-updates");
    fs::create_dir_all(&temp_dir)?;
    let safe_name: String = info
        .installer_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let dest = temp_dir.join(if safe_name.is_empty() {
        "Nightfeed-Setup.exe".to_string()
    } else {
        safe_name
    });

    let mut file = fs::File::create(&dest).with_context(|| format!("Create {}", dest.display()))?;
    let mut hasher = Sha512::new();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 255;

    use std::io::Write;
    while let Some(chunk) = resp.chunk().await? {
        file.write_all(&chunk)?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;
        if total > 0 {
            let pct = ((downloaded.saturating_mul(100)) / total).min(100) as u8;
            if pct != last_pct {
                last_pct = pct;
                on_progress(pct);
            }
        }
    }
    file.flush()?;

    if !info.sha512.trim().is_empty() {
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        if actual != info.sha512.trim() {
            let _ = fs::remove_file(&dest);
            return Err(anyhow!("Installer SHA-512 checksum mismatch"));
        }
    }
    on_progress(100);
    Ok(dest)
}

pub fn launch_installer_and_exit(installer_path: &PathBuf) -> Result<()> {
    Command::new(installer_path)
        .spawn()
        .with_context(|| format!("Failed to launch {}", installer_path.display()))?;
    // Clear session.lock before exiting so the crash watchdog knows this is an intentional update restart.
    crate::sys_win::clear_session_lock();
    std::process::exit(0);
}
