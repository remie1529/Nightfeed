//! Built-in native Plex Media Server Control (mirrors bundled `nightfeed.plex-control` addon).

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Debug, Clone)]
pub struct PlexSession {
    pub user: String,
    pub title: String,
    pub state: String,
    pub player: String,
}

#[derive(Debug, Clone, Default)]
pub struct PlexStatus {
    pub found: bool,
    pub running: bool,
    pub exe_path: Option<String>,
    pub pid: Option<u32>,
    pub memory_mb: Option<f64>,
    pub process_count: usize,
    pub version: Option<String>,
    pub web_url: String,
    pub sessions: Vec<PlexSession>,
    pub error: Option<String>,
}

pub fn detect_plex_exe() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\Plex\Plex Media Server\Plex Media Server.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Plex\Plex Media Server\Plex Media Server.exe"),
    ];
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(
            PathBuf::from(local)
                .join("Plex Media Server")
                .join("Plex Media Server.exe"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub async fn query_plex_status(token: String) -> PlexStatus {
    let exe = detect_plex_exe();
    let mut status = PlexStatus {
        found: exe.is_some(),
        exe_path: exe.as_ref().map(|p| p.to_string_lossy().to_string()),
        web_url: "http://127.0.0.1:32400/web".into(),
        ..Default::default()
    };

    // Query running Plex processes off the async runtime
    let proc_info = tokio::task::spawn_blocking(|| -> (bool, Option<u32>, Option<f64>, usize) {
        #[cfg(windows)]
        {
            let script = r#"$p = @(Get-Process -Name 'Plex Media Server' -ErrorAction SilentlyContinue); if ($p.Count -gt 0) { $mem = ($p | Measure-Object WorkingSet64 -Sum).Sum; "$($p[0].Id)|$([math]::Round($mem/1MB,1))|$($p.Count)" }"#;
            if let Ok(out) = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
            {
                let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let mut parts = line.split('|');
                if let (Some(pid_s), Some(mem_s), Some(cnt_s)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    if let Ok(pid) = pid_s.parse::<u32>() {
                        return (
                            true,
                            Some(pid),
                            mem_s.parse::<f64>().ok(),
                            cnt_s.parse::<usize>().unwrap_or(1),
                        );
                    }
                }
            }
        }
        (false, None, None, 0)
    })
    .await
    .unwrap_or((false, None, None, 0));

    status.running = proc_info.0;
    status.pid = proc_info.1;
    status.memory_mb = proc_info.2;
    status.process_count = proc_info.3;

    if let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(4))
        .build()
    {
        if let Ok(resp) = client
            .get("http://127.0.0.1:32400/identity")
            .header("Accept", "application/json")
            .send()
            .await
        {
            if resp.status().is_success() {
                status.running = true;
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    status.version = val
                        .pointer("/MediaContainer/version")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                }
            }
        }

        let tok = token.trim();
        if status.running && !tok.is_empty() {
            let url = format!(
                "http://127.0.0.1:32400/status/sessions?X-Plex-Token={}",
                urlencoding::encode(tok)
            );
            if let Ok(resp) = client
                .get(&url)
                .header("Accept", "application/json")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(val) = resp.json::<serde_json::Value>().await {
                        if let Some(arr) = val
                            .pointer("/MediaContainer/Metadata")
                            .and_then(|v| v.as_array())
                        {
                            for item in arr {
                                let user = item
                                    .pointer("/User/title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("User")
                                    .to_string();
                                let gp = item
                                    .get("grandparentTitle")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let t = item
                                    .get("title")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Playing");
                                let title = if gp.is_empty() {
                                    t.to_string()
                                } else {
                                    format!("{} — {}", gp, t)
                                };
                                let state = item
                                    .pointer("/Player/state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("playing")
                                    .to_string();
                                let player = item
                                    .pointer("/Player/product")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                status.sessions.push(PlexSession {
                                    user,
                                    title,
                                    state,
                                    player,
                                });
                            }
                        }
                    }
                } else if resp.status().as_u16() == 401 {
                    status.error = Some("Plex token rejected (HTTP 401)".into());
                }
            }
        }
    }

    status
}

pub fn start_plex(exe_path: Option<&str>) -> Result<()> {
    let exe = exe_path
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(detect_plex_exe)
        .ok_or_else(|| anyhow!("Plex Media Server executable not found on this PC"))?;
    let mut cmd = std::process::Command::new(&exe);
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    cmd.spawn()?;
    Ok(())
}

pub fn stop_plex(force: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let mut args = vec!["/IM", "Plex Media Server.exe"];
        if force {
            args.push("/F");
            args.push("/T");
        }
        let out = std::process::Command::new("taskkill.exe")
            .args(&args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        if !out.status.success() && !force {
            let _ = std::process::Command::new("taskkill.exe")
                .args(["/IM", "Plex Media Server.exe", "/F", "/T"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = force;
        Err(anyhow!("Plex process control is Windows-only"))
    }
}

pub fn restart_plex(exe_path: Option<&str>) -> Result<()> {
    let _ = stop_plex(true);
    std::thread::sleep(std::time::Duration::from_millis(1200));
    start_plex(exe_path)
}

#[allow(dead_code)]
pub fn is_plex_path_valid(p: &Path) -> bool {
    p.is_file()
}
