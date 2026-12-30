use crate::store::{app_data_dir, append_log};
use anyhow::{anyhow, Context, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const GITHUB_RELEASES_LATEST: &str = "https://api.github.com/repos/0xMassi/webclaw/releases/latest";

/// Default install location for Nightfeed-managed `webclaw.exe`.
pub fn managed_webclaw_path() -> PathBuf {
    #[cfg(windows)]
    {
        app_data_dir().join("webclaw").join("webclaw.exe")
    }
    #[cfg(not(windows))]
    {
        app_data_dir().join("webclaw").join("webclaw")
    }
}

/// Detect an installed `webclaw` binary from custom path, Nightfeed's managed folder,
/// Cargo bin dir, or system `PATH`.
pub fn detect_webclaw(custom_path: &str) -> Option<PathBuf> {
    let trimmed = custom_path.trim();
    if !trimmed.is_empty() {
        let p = PathBuf::from(trimmed);
        if p.is_file() {
            return Some(p);
        }
    }

    let managed = managed_webclaw_path();
    if managed.is_file() {
        return Some(managed);
    }

    if let Ok(profile) = std::env::var("USERPROFILE") {
        let cargo_bin = PathBuf::from(profile)
            .join(".cargo")
            .join("bin")
            .join("webclaw.exe");
        if cargo_bin.is_file() {
            return Some(cargo_bin);
        }
    }

    if let Ok(path_env) = std::env::var("PATH") {
        let bin_name = if cfg!(windows) {
            "webclaw.exe"
        } else {
            "webclaw"
        };
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join(bin_name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Probe `webclaw --version` without flashing a console window.
pub fn probe_webclaw_version(path: &Path) -> Option<String> {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--version");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next()?.trim();
    let ver = line
        .strip_prefix("webclaw")
        .map(str::trim)
        .unwrap_or(line);
    if ver.is_empty() {
        None
    } else {
        Some(ver.to_string())
    }
}

/// Parse a `SHA256SUMS` text manifest to find the expected lowercase hex SHA-256 for `filename`.
pub fn parse_sha256sums_for(manifest: &str, filename: &str) -> Option<String> {
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?.trim().to_ascii_lowercase();
        let name = parts.next()?.trim().trim_start_matches('*');
        if hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
            && (name.eq_ignore_ascii_case(filename)
                || name.ends_with(&format!("/{}", filename))
                || name.ends_with(&format!("\\{}", filename)))
        {
            return Some(hash);
        }
    }
    None
}

/// Validate that a URL uses http:// or https:// before passing it to the external CLI.
pub fn validate_http_url(url: &str) -> Result<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("URL is required"));
    }
    let parsed = reqwest::Url::parse(trimmed).context("Invalid URL")?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed.to_string()),
        other => Err(anyhow!("Unsupported URL scheme '{}'; only http/https allowed", other)),
    }
}

/// Download the official prebuilt Windows x64 `webclaw` archive from `0xMassi/webclaw`
/// GitHub Releases, verify SHA-256 against `SHA256SUMS` when available, and extract
/// `webclaw.exe` into `%APPDATA%\Nightfeed\webclaw\webclaw.exe`.
pub async fn download_and_install_webclaw(
    on_progress: impl Fn(u8) + Send + 'static,
) -> Result<PathBuf> {
    use futures::StreamExt;
    use tokio::io::AsyncWriteExt;

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .user_agent("Nightfeed/3.0")
        .build()?;

    let rel: serde_json::Value = client
        .get(GITHUB_RELEASES_LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("Failed to contact GitHub Releases for 0xMassi/webclaw")?
        .error_for_status()
        .context("GitHub API returned an error for 0xMassi/webclaw")?
        .json()
        .await?;

    let assets = rel
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow!("No release assets found for 0xMassi/webclaw"))?;

    let mut zip_asset: Option<(String, String)> = None;
    let mut sums_url: Option<String> = None;
    for a in assets {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let url = a
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if url.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("SHA256SUMS") {
            sums_url = Some(url.to_string());
        } else if name.ends_with("x86_64-pc-windows-msvc.zip") {
            zip_asset = Some((name.to_string(), url.to_string()));
        }
    }

    let (asset_name, download_url) = zip_asset
        .ok_or_else(|| anyhow!("No Windows x64 zip asset found in latest webclaw release"))?;

    let expected_sha = if let Some(ref su) = sums_url {
        match client.get(su).send().await {
            Ok(r) if r.status().is_success() => r
                .text()
                .await
                .ok()
                .and_then(|txt| parse_sha256sums_for(&txt, &asset_name)),
            _ => None,
        }
    } else {
        None
    };

    let dir = app_data_dir().join("webclaw");
    std::fs::create_dir_all(&dir)?;
    let zip_path = dir.join(&asset_name);

    let resp = client
        .get(&download_url)
        .send()
        .await
        .context("Failed to download webclaw release archive")?
        .error_for_status()
        .context("webclaw download returned an HTTP error")?;

    let total = resp.content_length().unwrap_or(0);
    let mut stream = resp.bytes_stream();
    let mut file = tokio::fs::File::create(&zip_path).await?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;

    while let Some(chunk) = stream.next().await {
        let b = chunk?;
        hasher.update(&b);
        file.write_all(&b).await?;
        downloaded = downloaded.saturating_add(b.len() as u64);
        if total > 0 {
            let pct = ((downloaded.saturating_mul(92)) / total).min(92) as u8;
            if pct != last_pct {
                last_pct = pct;
                on_progress(pct);
            }
        }
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = expected_sha {
        let actual = hex::encode(hasher.finalize());
        if actual != expected {
            let _ = std::fs::remove_file(&zip_path);
            return Err(anyhow!(
                "SHA-256 mismatch for {} (expected {}, got {})",
                asset_name,
                expected,
                actual
            ));
        }
    }

    on_progress(95);
    let zip_c = zip_path.clone();
    let dir_c = dir.clone();
    let installed = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
        #[cfg(windows)]
        {
            let script = r#"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$z = [System.IO.Compression.ZipFile]::OpenRead($env:NF_ZIP)
try {
  foreach ($e in $z.Entries) {
    $name = [System.IO.Path]::GetFileName($e.FullName)
    if ($name -eq 'webclaw.exe') {
      $dest = Join-Path $env:NF_DEST $name
      [System.IO.Compression.ZipFileExtensions]::ExtractToFile($e, $dest, $true)
    }
  }
} finally {
  $z.Dispose()
}
"#;
            let out = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("NF_ZIP", &zip_c)
                .env("NF_DEST", &dir_c)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .context("Failed launching PowerShell zip extractor")?;
            let _ = std::fs::remove_file(&zip_c);
            if !out.status.success() {
                let stderr = String::from_utf8_lossy(&out.stderr);
                return Err(anyhow!("Webclaw extraction failed: {}", stderr.trim()));
            }
            let bin = dir_c.join("webclaw.exe");
            if !bin.is_file() {
                return Err(anyhow!("webclaw.exe not found inside downloaded archive"));
            }
            Ok(bin)
        }
        #[cfg(not(windows))]
        {
            let _ = std::fs::remove_file(&zip_c);
            Err(anyhow!("Auto-install is Windows-only; install webclaw manually"))
        }
    })
    .await
    .map_err(|e| anyhow!("{}", e))??;

    on_progress(100);
    let ver = probe_webclaw_version(&installed).unwrap_or_else(|| "unknown".into());
    append_log(
        "webclaw",
        &format!("Installed webclaw {} to {}", ver, installed.display()),
    );
    Ok(installed)
}

async fn run_webclaw_cli(bin: &Path, args: &[String], timeout_secs: u64) -> Result<String> {
    let started = std::time::Instant::now();
    let target_url = args.first().map(String::as_str).unwrap_or("");
    let mut cmd = tokio::process::Command::new(bin);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let fut = cmd.output();
    let out = match tokio::time::timeout(Duration::from_secs(timeout_secs.saturating_add(5)), fut)
        .await
    {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => {
            let msg = format!("Failed to run {}: {}", bin.display(), e);
            append_log("webclaw", &format!("EXEC ERROR {}: {}", target_url, msg));
            return Err(anyhow!(msg));
        }
        Err(_) => {
            let msg = format!("webclaw timed out after {}s", timeout_secs);
            append_log("webclaw", &format!("TIMEOUT {}: {}", target_url, msg));
            return Err(anyhow!(msg));
        }
    };

    let elapsed_ms = started.elapsed().as_millis();
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr.trim();
        let detail = if msg.is_empty() { "unknown error" } else { msg };
        let short: String = detail.chars().take(240).collect();
        append_log(
            "webclaw",
            &format!(
                "FAILED {} ({}ms, {}): {}",
                target_url, elapsed_ms, out.status, short
            ),
        );
        return Err(anyhow!("webclaw exited with {}: {}", out.status, detail));
    }
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    append_log(
        "webclaw",
        &format!(
            "OK {} ({:.1} KB in {}ms)",
            target_url,
            stdout.len() as f64 / 1024.0,
            elapsed_ms
        ),
    );
    Ok(stdout)
}

/// Fetch raw HTML/XML/text for a URL using webclaw's Chrome TLS profile.
pub async fn fetch_raw_html(bin: &Path, url: &str, timeout_secs: u64) -> Result<String> {
    let safe_url = validate_http_url(url)?;
    let secs = timeout_secs.clamp(5, 60);
    let args = vec![
        safe_url,
        "--format".into(),
        "html".into(),
        "--raw-html".into(),
        "--url-encoded".into(),
        "--browser".into(),
        "chrome".into(),
        "--timeout".into(),
        secs.to_string(),
    ];
    run_webclaw_cli(bin, &args, secs).await
}

/// Scrape a URL into markdown, json, text, llm, or html using webclaw.
pub async fn scrape_page(
    bin: &Path,
    url: &str,
    format: &str,
    only_main_content: bool,
    timeout_secs: u64,
) -> Result<String> {
    let safe_url = validate_http_url(url)?;
    let fmt = match format.trim().to_ascii_lowercase().as_str() {
        "markdown" | "md" | "" => "markdown",
        "json" => "json",
        "text" => "text",
        "llm" => "llm",
        "html" => "html",
        other => return Err(anyhow!("Unsupported format '{}' (use markdown, json, text, llm, or html)", other)),
    };
    let secs = timeout_secs.clamp(5, 60);
    let mut args = vec![
        safe_url,
        "--format".into(),
        fmt.into(),
        "--url-encoded".into(),
        "--browser".into(),
        "chrome".into(),
        "--timeout".into(),
        secs.to_string(),
    ];
    if only_main_content {
        args.push("--only-main-content".into());
    }
    run_webclaw_cli(bin, &args, secs).await
}

/// Run CSS selector extraction (`--select` + optional `--field name=selector`) via webclaw.
pub async fn select_css(
    bin: &Path,
    url: &str,
    selector: &str,
    fields: &[(String, String)],
    timeout_secs: u64,
) -> Result<String> {
    let safe_url = validate_http_url(url)?;
    let sel = selector.trim();
    if sel.is_empty() {
        return Err(anyhow!("selector is required"));
    }
    let secs = timeout_secs.clamp(5, 60);
    let mut args = vec![
        safe_url,
        "--select".into(),
        sel.to_string(),
        "--url-encoded".into(),
        "--browser".into(),
        "chrome".into(),
        "--timeout".into(),
        secs.to_string(),
    ];
    for (name, expr) in fields {
        let n = name.trim();
        let e = expr.trim();
        if !n.is_empty() && !e.is_empty() {
            args.push("--field".into());
            args.push(format!("{}={}", n, e));
        }
    }
    run_webclaw_cli(bin, &args, secs).await
}

/// Extract HTML data tables as JSON via `webclaw --tables`.
pub async fn extract_tables(bin: &Path, url: &str, timeout_secs: u64) -> Result<String> {
    let safe_url = validate_http_url(url)?;
    let secs = timeout_secs.clamp(5, 60);
    let args = vec![
        safe_url,
        "--tables".into(),
        "--url-encoded".into(),
        "--browser".into(),
        "chrome".into(),
        "--timeout".into(),
        secs.to_string(),
    ];
    run_webclaw_cli(bin, &args, secs).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sha256sums_manifest_entries() {
        let manifest = "\
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  webclaw-v1.0.0-x86_64-pc-windows-msvc.zip\n\
fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210 *webclaw-v1.0.0-x86_64-unknown-linux-gnu.tar.gz\n";
        assert_eq!(
            parse_sha256sums_for(manifest, "webclaw-v1.0.0-x86_64-pc-windows-msvc.zip").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(parse_sha256sums_for(manifest, "missing.zip").is_none());
    }

    #[test]
    fn validates_http_urls_only() {
        assert!(validate_http_url("https://uindex.org/search.php?search=test").is_ok());
        assert!(validate_http_url("http://example.com").is_ok());
        assert!(validate_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
    }
}
